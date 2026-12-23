//! Keeps what was found in videos, so that opening them again doesn't start
//! from nothing. Only numbers are kept, no pictures and no sound, and only
//! for a month after they were last used.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::domain::director::{Camera, Cast, DirectorSettings, Project, Speaker, View};

/// Another number means that what was kept is found anew, but for
/// [`WITH_PEOPLE`], which can be read.
const VERSION: u32 = 2;
/// Speakers and faces without a voice were one list, "people".
const WITH_PEOPLE: u32 = 1;
const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    files: Vec<File>,
    project: Project,
    settings: DirectorSettings,
}

/// A video as it was when it was looked through.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct File {
    path: PathBuf,
    size: u64,
    changed: u64,
}

pub fn home() -> Option<PathBuf> {
    let tools = crate::infrastructure::managed_tools::tools_root().ok()?;
    Some(tools.parent()?.join("director"))
}

fn files(cameras: &[Camera]) -> Option<Vec<File>> {
    let file = |camera: &Camera| {
        let about = std::fs::metadata(&camera.path).ok()?;
        let changed = about.modified().ok()?;
        Some(File {
            path: std::path::absolute(&camera.path).ok()?,
            size: about.len(),
            changed: changed
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()?
                .as_secs(),
        })
    };
    cameras.iter().map(file).collect()
}

/// The same for the same videos, in any order.
fn name(files: &[File]) -> String {
    let mut files = files.to_vec();
    files.sort();
    let mut hash = Sha256::new();
    for file in &files {
        hash.update(file.path.as_os_str().as_encoded_bytes());
        hash.update(file.size.to_le_bytes());
        hash.update(file.changed.to_le_bytes());
    }
    let hash = hash.finalize();
    let text: String = hash.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("{text}.json")
}

/// Blocking.
pub fn keep(home: &Path, project: &Project, settings: DirectorSettings) -> Result<(), String> {
    let files = files(&project.cameras).ok_or("a video is gone")?;
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let path = home.join(name(&files));
    let saved = Saved {
        version: VERSION,
        files,
        project: project.clone(),
        settings,
    };
    // Written beside and then moved: it is never half there.
    let new = tempfile::NamedTempFile::new_in(home).map_err(|e| e.to_string())?;
    let mut writer = std::io::BufWriter::new(&new);
    serde_json::to_writer(&mut writer, &saved).map_err(|e| e.to_string())?;
    std::io::Write::flush(&mut writer).map_err(|e| e.to_string())?;
    drop(writer);
    new.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Blocking. Also puts away what wasn't used for a month.
pub fn recall(home: &Path, cameras: &[Camera]) -> Option<(Project, DirectorSettings)> {
    forget_old(home, SystemTime::now());
    let files = files(cameras)?;
    let path = home.join(name(&files));
    let saved = read(&std::fs::read(&path).ok()?)?;
    let mut known = saved.files.clone();
    let mut now = files;
    known.sort();
    now.sort();
    if known != now {
        return None;
    }
    // Used again: kept for another month.
    let used = std::fs::File::options().write(true).open(&path);
    let _ = used.and_then(|file| file.set_modified(SystemTime::now()));
    Some((saved.project, saved.settings.sound()))
}

fn read(text: &[u8]) -> Option<Saved> {
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    match serde_json::from_slice::<Version>(text).ok()?.version {
        VERSION => {
            let mut saved: Saved = serde_json::from_slice(text).ok()?;
            saved.project.measure();
            Some(saved)
        }
        WITH_PEOPLE => with_people(text),
        _ => None,
    }
}

/// Who was in the one list of people, before speakers and faces were kept
/// apart.
#[derive(Deserialize)]
struct Person {
    id: u32,
    voice: Option<usize>,
    name: Option<String>,
    /// Cameras and their tracks.
    faces: Vec<(usize, usize)>,
}

/// A project from before. What was found in the video is still true: only who
/// the faces belong to is told anew. Shots made by hand stay as they were.
fn with_people(text: &[u8]) -> Option<Saved> {
    let mut saved: serde_json::Value = serde_json::from_slice(text).ok()?;
    let mut people: Vec<Person> = Vec::new();
    if let Some(analysis) = saved.pointer_mut("/project/analysis") {
        if let Some(analysis) = analysis.as_object_mut() {
            people = serde_json::from_value(analysis.remove("people")?).ok()?;
            let speakers = people.iter().filter_map(|person| {
                Some(Speaker {
                    id: person.id,
                    voice: person.voice?,
                    name: person.name.clone(),
                    faces: Vec::new(),
                })
            });
            let cast = Cast {
                speakers: speakers.collect(),
                highest: people.iter().map(|p| p.id).max().unwrap_or(0),
                ..Cast::default()
            };
            analysis.insert("cast".into(), serde_json::to_value(cast).ok()?);
        }
    }
    let mut saved: Saved = serde_json::from_value(saved).ok()?;
    let (project, settings) = (&mut saved.project, saved.settings);
    project.recast();
    if !project.by_hand {
        project.direct(&settings);
        return Some(saved);
    }
    // The faces that go with no voice have other numbers now.
    let now = |id: u32| {
        let person = people.iter().find(|p| p.id == id)?;
        if person.voice.is_some() {
            return Some(id);
        }
        let mut owners = person.faces.iter().filter_map(|(camera, track)| {
            let owner = project.cast()?.owner(*camera, *track);
            owner.map(|(id, _)| id)
        });
        owners.next()
    };
    let views = project.shots.iter().map(|shot| match &shot.view {
        View::Whole => Some(View::Whole),
        View::One(person) => now(*person).map(View::One),
        View::Group(people) => {
            let people: Option<Vec<u32>> = people.iter().map(|p| now(*p)).collect();
            people.map(View::Group)
        }
    });
    let views: Vec<View> = views.map(|view| view.unwrap_or(View::Whole)).collect();
    for (shot, view) in project.shots.iter_mut().zip(views) {
        shot.view = view;
    }
    project.explain_all(&settings);
    Some(saved)
}

fn forget_old(home: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(home) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let own = path.extension().is_some_and(|e| e == "json");
        let used = entry.metadata().and_then(|about| about.modified());
        let old =
            used.is_ok_and(|used| now.duration_since(used).is_ok_and(|since| since > KEPT_FOR));
        if own && old {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domain::director::{Clock, Shot, Synced, Why};
    use crate::domain::media::Rational;

    fn project(path: &Path) -> Project {
        let camera = Camera {
            id: 1,
            path: path.to_owned(),
            duration: 10.0,
            size: (1920, 1080),
            rate: Rational::new(25, 1).unwrap(),
            sounds: vec!["1".into()],
            track: 0,
            timecode: None,
            clock: Clock::default(),
            synced: Synced::Master,
            sync_sure: 1.0,
            enabled: true,
        };
        let mut project = Project::default();
        project.cameras = vec![camera];
        project.shots = vec![Shot {
            id: 1,
            start: 0.0,
            end: 10.0,
            camera: 0,
            view: View::Whole,
            sure: 0.5,
            why: Why::Quiet,
            keys: None,
            glide: false,
        }];
        project
    }

    #[test]
    fn the_same_video_finds_its_analysis_and_a_changed_one_does_not() {
        let home = tempfile::tempdir().unwrap();
        let video = home.path().join("video.mp4");
        std::fs::write(&video, b"one").unwrap();
        let kept = home.path().join("kept");
        let project = project(&video);
        assert!(recall(&kept, &project.cameras).is_none());
        keep(&kept, &project, DirectorSettings::default()).unwrap();
        let (found, _) = recall(&kept, &project.cameras).unwrap();
        assert_eq!(found.shots, project.shots);
        std::fs::write(&video, b"another one").unwrap();
        assert!(recall(&kept, &project.cameras).is_none());
    }

    /// What version 1 wrote: one list of people, two with a voice.
    #[test]
    fn a_project_from_before_keeps_its_names_and_the_shots_made_by_hand() {
        let home = tempfile::tempdir().unwrap();
        let video = home.path().join("video.mp4");
        std::fs::write(&video, b"one").unwrap();
        let old = |by_hand: bool| {
            let files = serde_json::to_value(files(&project(&video).cameras).unwrap()).unwrap();
            let look = |at: usize, x: f32, speaks: f32| {
                let area = json!({"x": x, "y": 0.3, "width": 0.1, "height": 0.18});
                json!({"at": at as f64 * 0.2, "area": area, "sure": 0.9, "frontal": 0.9,
                    "speaks": speaks})
            };
            let face = |x: f32, from: usize, to: usize| {
                let speaks = |at: usize| if (from..to).contains(&at) { 0.95 } else { 0.05 };
                let looks: Vec<_> = (0..50).map(|at| look(at, x, speaks(at))).collect();
                json!({ "looks": looks })
            };
            let sure = json!({"voice": 0.9, "face": 0.9, "both": 0.9});
            let person = |id: u32, voice: Option<usize>, name: Option<&str>, track: usize| {
                json!({"id": id, "voice": voice, "name": name, "faces": [[0, track]],
                    "sure": sure})
            };
            let shot = |id: u32, start: f64, end: f64, view: serde_json::Value| {
                json!({"id": id, "start": start, "end": end, "camera": 0, "view": view,
                    "sure": 0.9, "why": "speaks", "keys": null, "glide": false})
            };
            let project = json!({
                "cameras": project(&video).cameras,
                "master": 0,
                "analysis": {
                    "turns": [
                        {"voice": 0, "start": 0.0, "end": 5.0, "sure": 0.9},
                        {"voice": 1, "start": 5.0, "end": 10.0, "sure": 0.9},
                    ],
                    "seen": [{
                        "faces": [face(0.1, 0, 25), face(0.4, 0, 0), face(0.7, 25, 50)],
                        "cuts": [],
                    }],
                    "people": [
                        person(1, Some(0), Some("Sara"), 0),
                        person(2, Some(1), None, 2),
                        person(3, None, None, 1),
                    ],
                },
                "shots": [
                    shot(1, 0.0, 2.0, json!({"one": 1})),
                    shot(2, 2.0, 6.0, json!({"group": [2, 3]})),
                    shot(3, 6.0, 10.0, json!({"one": 3})),
                ],
                "range": null,
                "by_hand": by_hand,
            });
            let saved = json!({"version": 1, "files": files, "project": project,
                "settings": DirectorSettings::default()});
            serde_json::to_vec(&saved).unwrap()
        };
        let cameras = project(&video).cameras;
        let path = home.path().join(name(&files(&cameras).unwrap()));
        std::fs::write(&path, old(true)).unwrap();
        let (found, _) = recall(home.path(), &cameras).unwrap();
        let cast = found.cast().unwrap();
        assert_eq!((cast.speakers.len(), cast.onlookers.len()), (2, 1));
        assert_eq!(found.called(1).unwrap(), "Sara");
        assert_eq!(cast.speakers[1].faces[0].track, 2);
        // The listener, whatever number they have now.
        let listener = cast.onlookers[0].id;
        let views: Vec<_> = found.shots.iter().map(|s| s.view.clone()).collect();
        let (both, alone) = (View::Group(vec![2, listener]), View::One(listener));
        assert_eq!(views, [View::One(1), both, alone]);
        assert_eq!(found.measures.speakers.len(), 2);
        // Decided by the director, they are decided again.
        std::fs::write(&path, old(false)).unwrap();
        let (found, _) = recall(home.path(), &cameras).unwrap();
        let views: Vec<_> = found.shots.iter().map(|s| s.view.clone()).collect();
        assert_eq!(views, [View::One(1), View::One(2)]);
        // Kept again, it is as new.
        keep(home.path(), &found, DirectorSettings::default()).unwrap();
        let (again, _) = recall(home.path(), &cameras).unwrap();
        assert_eq!(again.called(1).unwrap(), "Sara");
        assert_eq!(again.measures, found.measures);
    }

    #[test]
    fn a_damaged_file_is_as_good_as_none_and_old_ones_go() {
        let home = tempfile::tempdir().unwrap();
        let video = home.path().join("video.mp4");
        std::fs::write(&video, b"one").unwrap();
        let project = project(&video);
        keep(home.path(), &project, DirectorSettings::default()).unwrap();
        let path = home.path().join(name(&files(&project.cameras).unwrap()));
        std::fs::write(&path, b"{\"version\": 1").unwrap();
        assert!(recall(home.path(), &project.cameras).is_none());
        let later = SystemTime::now() + KEPT_FOR + Duration::from_secs(60);
        forget_old(home.path(), later);
        assert!(!path.exists());
        // Only its own files.
        assert!(video.exists());
    }
}
