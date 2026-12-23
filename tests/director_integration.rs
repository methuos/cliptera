//! Speaker View on real FFmpeg: files are read, shots become a video whose
//! pictures, sound and length are checked to the frame. With
//! `CLIPTERA_DIRECTOR_MODELS` (a folder with the models) and
//! `CLIPTERA_DIRECTOR_FOOTAGE` (a conversation of two people) the whole
//! analysis runs too. Cameras made from one recording are synthetic: they
//! test the work, not how well real cameras line up.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cliptera::domain::director::{
    area_at, Analysis, Area, Camera, Cast, Clock, DirectorSettings, FaceTrack, Key, Look, Project,
    Quality, Seen, Shape, Shot, Synced, Turn, View, Why,
};
use cliptera::infrastructure::director::Director;
use cliptera::services::background::{Background, ServiceEvent, ServiceEvents};
use cliptera::services::director::{
    AnalyzeRequest, DirectorService, DirectorUpdate, Found, RenderRequest, Stage, Tools, Work,
};

fn available() -> bool {
    let encoder = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"));
    let available = encoder && Command::new("ffprobe").arg("-version").output().is_ok();
    assert!(
        available || std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none(),
        "FFmpeg with libx264 and ffprobe required"
    );
    available
}

fn tools() -> Tools {
    Tools {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
    }
}

fn run(args: &[&str], out: &Path) {
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(out)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{said}");
}

/// The service on the real backend.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    service: DirectorService,
    events: ServiceEvents,
    _kept: tempfile::TempDir,
}

impl Rig {
    fn new(models: Option<PathBuf>) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let kept = tempfile::tempdir().unwrap();
        let (background, events) = Background::new(runtime.handle().clone());
        let backend = Director::in_folders(models, Some(kept.path().join("kept")));
        Self {
            _runtime: runtime,
            service: DirectorService::new(Arc::new(backend), background),
            events,
            _kept: kept,
        }
    }

    /// The next thing that still counts.
    fn next(&mut self, patience: u64) -> DirectorUpdate {
        let until = Instant::now() + Duration::from_secs(patience);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Some(ServiceEvent::Director(event)) if self.service.admit(&event) => {
                    return event.update;
                }
                Some(_) => {}
                None => panic!("nothing came in {patience} s"),
            }
        }
    }

    fn inspect(&mut self, path: &Path) -> Result<Camera, String> {
        self.service.inspect(tools(), path.to_owned());
        match self.next(30) {
            DirectorUpdate::Inspected { camera, .. } => camera.map(|camera| *camera),
            other => panic!("{other:?}"),
        }
    }

    fn render(&mut self, request: RenderRequest) -> Result<PathBuf, String> {
        self.service.render(request);
        let mut last = 0.0;
        loop {
            match self.next(120) {
                DirectorUpdate::Rendering { fraction, .. } => {
                    assert!(fraction >= last, "{fraction} after {last}");
                    last = fraction;
                }
                DirectorUpdate::Rendered(result) => return result,
                other => panic!("{other:?}"),
            }
        }
    }

    fn analyze(&mut self, request: AnalyzeRequest) -> Result<Found, String> {
        self.service.analyze(request);
        let mut stages = Vec::new();
        loop {
            match self.next(600) {
                DirectorUpdate::Progress { stage, fraction } => {
                    assert!(fraction.is_none_or(|f| (0.0..=1.0).contains(&f)));
                    if !stages.contains(&stage) {
                        stages.push(stage);
                    }
                }
                DirectorUpdate::Analyzed(result) => {
                    assert!(result.is_err() || stages.contains(&Stage::Faces));
                    return result.map(|found| *found);
                }
                other => panic!("{other:?}"),
            }
        }
    }
}

/// Every picture has a grey of its own for fifty pictures, over `base`. One
/// second of tone begins after two seconds.
fn counted(dir: &Path, name: &str, rate: &str, seconds: f64, hue: &str) -> PathBuf {
    let path = dir.join(name);
    let picture = format!(
        "color=black:s=640x360:r={rate}:d={seconds},format=yuv420p,\
         geq=lum='30+4*mod(N,50)':cb='{hue}':cr=128"
    );
    let tone = format!("sine=1000:r=48000:d={seconds},volume='between(t,2,3)':eval=frame");
    run(
        &[
            "-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &tone, "-c:v", "libx264", "-g",
            "90", "-crf", "8", "-pix_fmt", "yuv420p", "-c:a", "aac",
        ],
        &path,
    );
    path
}

/// The brightness and the blue of each picture's middle.
fn middles(video: &Path) -> Vec<(u8, u8)> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(video)
        .args([
            "-vf",
            "crop=32:32,scale=2:2:flags=area,format=yuv444p",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    out.stdout
        .as_chunks::<12>()
        .0
        .iter()
        .map(|p| (p[0], p[4]))
        .collect()
}

fn someone(x: f32, length: f64, talks: (f64, f64)) -> FaceTrack {
    let looks = (0..(length / 0.2) as usize).map(|n| Look {
        at: n as f64 * 0.2,
        area: Area {
            x,
            y: 0.25,
            width: 0.1,
            height: 0.2,
        },
        sure: 0.9,
        frontal: 0.9,
        speaks: match (talks.0..talks.1).contains(&(n as f64 * 0.2)) {
            true => 0.9,
            false => 0.05,
        },
    });
    FaceTrack {
        looks: looks.collect(),
    }
}

fn shot(id: u32, start: f64, end: f64, camera: usize) -> Shot {
    Shot {
        id,
        start,
        end,
        camera,
        view: View::Whole,
        sure: 0.9,
        why: Why::ByHand,
        keys: None,
        glide: false,
    }
}

fn project(cameras: Vec<Camera>, shots: Vec<Shot>) -> Project {
    let mut project = Project::default();
    for camera in cameras {
        let synced = (camera.clock, camera.synced, camera.sync_sure);
        project.add(camera);
        let last = project.cameras.last_mut().unwrap();
        if synced.1 != Synced::Waiting {
            (last.clock, last.synced, last.sync_sure) = synced;
        }
    }
    project.analysis = Some(Analysis {
        turns: Vec::new(),
        seen: vec![Seen::default(); project.cameras.len()],
        cast: Cast::default(),
    });
    project.shots = shots;
    project
}

/// The processor, so that the numbers are the same on every computer.
fn on_the_processor() {
    cliptera::services::encoding::allow_card(false);
}

fn small() -> DirectorSettings {
    DirectorSettings {
        short: 360,
        ..DirectorSettings::default()
    }
}

/// Which of its fifty a grey stands for.
fn number(grey: u8) -> i32 {
    (f64::from(i32::from(grey) - 30) / 4.0).round() as i32
}

#[test]
fn every_shot_shows_exactly_its_own_pictures() {
    if !available() {
        return;
    }
    on_the_processor();
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(None);
    let one = counted(dir.path(), "it's one; #1.mp4", "30", 8.0, "90");
    let two = counted(dir.path(), "two.mp4", "30", 8.0, "170");
    let one = rig.inspect(&one).unwrap();
    let mut two = rig.inspect(&two).unwrap();
    assert_eq!((one.size, one.duration.round()), ((640, 360), 8.0));
    // The second camera started 1.2 s later.
    two.clock = Clock {
        start: 1.2,
        pace: 1.0,
    };
    two.synced = Synced::ByHand;
    // Bounds that lie between pictures, too.
    let shots = vec![
        shot(1, 0.0, 2.35, 0),
        shot(2, 2.35, 4.017, 1),
        shot(3, 4.017, 4.4, 0),
        shot(4, 4.4, 8.0, 1),
    ];
    let mut project = project(vec![one, two], shots);
    project.range = Some((0.5, 7.0));
    let settings = DirectorSettings {
        reframe: false,
        ..small()
    };
    let output = dir.path().join("out é.mp4");
    let made = rig.render(RenderRequest {
        tools: tools(),
        project: project.clone(),
        settings,
        output: output.clone(),
    });
    assert_eq!(made, Ok(output.clone()));
    let shown = middles(&output);
    assert_eq!(shown.len(), 195);
    for (at, (grey, blue)) in shown.iter().enumerate() {
        let time = 0.5 + at as f64 / 30.0;
        let from = project.shots.iter().rfind(|s| {
            // A shot begins with the picture nearest to its start.
            ((s.start.max(0.5) - 0.5) * 30.0).round() as usize <= at
        });
        let camera = from.unwrap().camera;
        assert_eq!(*blue > 128, camera == 1, "camera at {time:.3}");
        let own = project.cameras[camera].clock.camera(time);
        let expected = (own * 30.0).round() as i32 % 50;
        assert_eq!(
            number(*grey),
            expected,
            "picture {at} at {time:.3} of camera {camera}"
        );
    }
    // The tone of the first camera begins at 2 s: 1.5 s into the video.
    let tone = tone_starts(&output);
    assert!((tone - 1.5).abs() < 0.03, "{tone}");
    // Nothing else is left behind.
    let files = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(files, 3);
}

/// When the tone is first heard.
fn tone_starts(video: &Path) -> f64 {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(video)
        .args(["-ac", "1", "-ar", "8000", "-f", "s16le", "-"])
        .output()
        .unwrap();
    let samples = out.stdout.as_chunks::<2>().0.iter();
    let loud = |b: &[u8; 2]| i16::from_le_bytes(*b).unsigned_abs() > 800;
    samples.clone().position(loud).unwrap() as f64 / 8000.0
}

#[test]
fn other_rates_end_up_at_the_right_time() {
    if !available() {
        return;
    }
    on_the_processor();
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(None);
    let one = counted(dir.path(), "one.mp4", "25", 6.0, "90");
    let two = counted(dir.path(), "two.mp4", "30000/1001", 6.0, "170");
    let one = rig.inspect(&one).unwrap();
    let mut two = rig.inspect(&two).unwrap();
    // It runs a little fast, besides.
    two.clock = Clock {
        start: 0.0,
        pace: 1.0005,
    };
    two.synced = Synced::Sound;
    let project = project(
        vec![one, two],
        vec![shot(1, 0.0, 2.0, 0), shot(2, 2.0, 6.0, 1)],
    );
    let output = dir.path().join("out.mp4");
    let made = rig.render(RenderRequest {
        tools: tools(),
        project,
        settings: DirectorSettings {
            rate: 60,
            reframe: false,
            quality: Quality::Small,
            shape: Shape::Wide,
            ..small()
        },
        output: output.clone(),
    });
    made.unwrap();
    let shown = middles(&output);
    assert_eq!(shown.len(), 360);
    for (at, (grey, _)) in shown.iter().enumerate() {
        let time = at as f64 / 60.0;
        let (own, rate) = match time < 2.0 {
            true => (time, 25.0),
            false => (time / 1.0005, 30_000.0 / 1001.0),
        };
        // Never off by more than the one picture that rounding is worth.
        let off = (own * rate - f64::from(number(*grey))).rem_euclid(50.0);
        assert!(!(1.6..=48.9).contains(&off), "{at}: {grey} is off by {off}");
    }
}

#[test]
fn crops_glide_stack_and_stay_within_the_picture() {
    if !available() {
        return;
    }
    on_the_processor();
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(None);
    // A ramp from dark to bright, left to right: what is shown says where.
    let path = dir.path().join("ramp.mp4");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=black:s=1280x720:r=25:d=6,format=yuv420p,geq=lum='20+200*X/W':cb=128:cr=128",
            "-f",
            "lavfi",
            "-i",
            "sine=300:d=6",
            "-c:v",
            "libx264",
            "-crf",
            "8",
            "-c:a",
            "aac",
        ],
        &path,
    );
    let camera = rig.inspect(&path).unwrap();
    let ratio = 9.0 / 16.0 * 720.0 / 1280.0;
    let area = |x: f32, height: f32| Area {
        x,
        y: 0.0,
        width: ratio * height,
        height,
    };
    let key = |at, area, glide| Key { at, area, glide };
    // Moves at 1 s for a second, then also comes closer at 3 s.
    let moves = Shot {
        keys: Some(vec![
            key(0.0, area(0.0, 1.0), 0.0),
            key(1.0, area(0.5, 1.0), 1.0),
        ]),
        ..shot(1, 0.0, 3.0, 0)
    };
    let closer = Shot {
        keys: Some(vec![
            key(3.0, area(0.5, 1.0), 0.0),
            key(3.2, area(0.6, 0.5), 0.8),
        ]),
        ..shot(2, 3.0, 5.0, 0)
    };
    let mut project = project(vec![camera], vec![moves, closer, shot(3, 5.0, 6.0, 0)]);
    let analysis = project.analysis.as_mut().unwrap();
    analysis.seen[0].faces = vec![
        someone(0.05, 6.0, (0.0, 3.0)),
        someone(0.85, 6.0, (3.0, 6.0)),
    ];
    analysis.turns = vec![
        Turn {
            voice: 0,
            start: 0.0,
            end: 3.0,
            sure: 0.9,
        },
        Turn {
            voice: 1,
            start: 3.0,
            end: 6.0,
            sure: 0.9,
        },
    ];
    project.recast();
    let people: Vec<u32> = project.cast().unwrap().ids().collect();
    assert_eq!(people.len(), 2);
    project.shots[2].view = View::Group(people);
    let output = dir.path().join("out.mp4");
    let settings = small();
    let composed = project.composed(&project.shots[2], &settings).unwrap();
    assert_eq!(composed.panes.len(), 2, "two far apart get half each");
    let kept = project.clone();
    rig.render(RenderRequest {
        tools: tools(),
        project,
        settings,
        output: output.clone(),
    })
    .unwrap();
    let shown = middles(&output);
    assert_eq!(shown.len(), 150);
    // Where in the camera's picture the middle of the video is: at every
    // moment where the preview says.
    for (at, middle) in shown.iter().enumerate().take(124) {
        let time = at as f64 / 25.0;
        let keys = kept.shot_at(time).unwrap().keys.as_ref().unwrap();
        let wanted = f64::from(area_at(keys, time).center().0);
        let place = (f64::from(middle.0) - 20.0) / 200.0;
        assert!(
            (place - wanted).abs() < 0.015,
            "{at}: {place} is not {wanted}"
        );
    }
    for pair in shown[25..50].windows(2) {
        assert!(pair[1].0 >= pair[0].0, "it never goes back");
        assert!(pair[1].0 - pair[0].0 <= 10, "nor jumps");
    }
    // The last shot: the left person above, the right one below.
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", "5.5", "-i"])
        .arg(&output)
        .args(["-frames:v", "1", "-vf", "scale=1:2:flags=area,format=gray"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(
        out.stdout[0] < 60 && out.stdout[1] > 170,
        "{:?}",
        out.stdout
    );
}

/// In every shape the video shows, point for point, what the preview draws
/// from the same frames: nothing is stretched, moved or cut differently.
#[test]
fn the_video_is_what_the_preview_shows_in_every_shape() {
    if !available() {
        return;
    }
    on_the_processor();
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(None);
    // Its brightness says how far to the right a point is, its blue how far
    // down.
    let path = dir.path().join("places.mp4");
    let picture = "color=black:s=1280x720:r=25:d=3,format=yuv444p,\
                   geq=lum='20+200*X/W':cb='30+190*Y/H':cr=128,format=yuv420p";
    let encoded = ["-c:v", "libx264", "-crf", "8", "-c:a", "aac"];
    let input = ["-f", "lavfi", "-i"];
    let sound = [&input[..], &["sine=300:d=3"]].concat();
    run(&[&input[..], &[picture], &sound, &encoded].concat(), &path);
    let camera = rig.inspect(&path).unwrap();
    let shots = (0..3).map(|n| shot(n + 1, f64::from(n), f64::from(n + 1), 0));
    let mut project = project(vec![camera], shots.collect());
    let analysis = project.analysis.as_mut().unwrap();
    analysis.seen[0].faces = vec![someone(0.2, 3.0, (0.0, 1.5)), someone(0.7, 3.0, (1.5, 3.0))];
    analysis.turns = [(0, 0.0, 1.5), (1, 1.5, 3.0)]
        .map(|(voice, start, end)| Turn {
            voice,
            start,
            end,
            sure: 0.9,
        })
        .to_vec();
    project.recast();
    let people: Vec<u32> = project.cast().unwrap().ids().collect();
    project.shots[0].view = View::One(people[0]);
    project.shots[1].view = View::Group(people);
    for shape in Shape::ALL {
        let settings = DirectorSettings { shape, ..small() };
        let output = dir.path().join(format!("{shape:?}.mp4"));
        rig.render(RenderRequest {
            tools: tools(),
            project: project.clone(),
            settings,
            output: output.clone(),
        })
        .unwrap();
        let (width, height) = shape.size(settings.short);
        assert_eq!(rig.inspect(&output).unwrap().size, (width, height));
        for shot in &project.shots {
            let at = shot.start + 0.5;
            let out = Command::new("ffmpeg")
                .args(["-v", "error", "-ss", &at.to_string(), "-i"])
                .arg(&output)
                .args(["-frames:v", "1", "-pix_fmt", "yuv444p"])
                .args(["-f", "rawvideo", "-"])
                .output()
                .unwrap();
            let plane = (width * height) as usize;
            assert_eq!(out.stdout.len(), plane * 3);
            let composed = project.composed(shot, &settings).unwrap();
            for pane in &composed.panes {
                let crop = area_at(&pane.keys, at);
                for (x, y) in
                    (0..81).map(|n| ((n % 9 + 1) as f32 / 10.0, (n / 9 + 1) as f32 / 10.0))
                {
                    let across = (pane.place.x + x * pane.place.width) * width as f32;
                    let down = (pane.place.y + y * pane.place.height) * height as f32;
                    let point = down as usize * width as usize + across as usize;
                    let shown = (
                        (f32::from(out.stdout[point]) - 20.0) / 200.0,
                        (f32::from(out.stdout[plane + point]) - 30.0) / 190.0,
                    );
                    let wanted = (crop.x + x * crop.width, crop.y + y * crop.height);
                    let off = (shown.0 - wanted.0).abs().max((shown.1 - wanted.1).abs());
                    assert!(
                        off < 0.02,
                        "{shape:?}, {:?}: {shown:?} is not {wanted:?}",
                        shot.view
                    );
                }
            }
        }
    }
}

#[test]
fn a_cancelled_or_failed_video_leaves_nothing() {
    if !available() {
        return;
    }
    on_the_processor();
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(None);
    let path = counted(dir.path(), "one.mp4", "25", 20.0, "90");
    let camera = rig.inspect(&path).unwrap();
    let project = project(
        vec![camera],
        vec![shot(1, 0.0, 10.0, 0), shot(2, 10.0, 20.0, 0)],
    );
    let request = RenderRequest {
        tools: tools(),
        project,
        settings: DirectorSettings::default(),
        output: dir.path().join("out.mp4"),
    };
    rig.service.render(request.clone());
    while !matches!(rig.next(60), DirectorUpdate::Rendering { fraction, .. } if fraction > 0.05) {}
    rig.service.cancel(Work::Render);
    let names = || {
        let names = std::fs::read_dir(dir.path()).unwrap().flatten();
        let mut names: Vec<_> = names
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let until = Instant::now() + Duration::from_secs(10);
    while names() != ["one.mp4"] && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(names(), ["one.mp4"]);
    // Never over the file it is made from.
    let over = RenderRequest {
        output: path.clone(),
        ..request.clone()
    };
    assert!(rig.render(over).unwrap_err().contains("replace"));
    // A file that is gone is named.
    let mut gone = request;
    gone.project.cameras[0].path = dir.path().join("gone.mp4");
    assert!(rig.render(gone).unwrap_err().contains("gone.mp4"));
    assert_eq!(names(), ["one.mp4"]);
}

/// How many times a second the sound of a file swings.
fn pitch(path: &Path) -> f64 {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-ac", "1", "-ar", "48000", "-f", "s16le", "-"])
        .output()
        .unwrap();
    let samples = out.stdout.as_chunks::<2>().0.iter();
    let samples: Vec<i16> = samples.map(|b| i16::from_le_bytes(*b)).collect();
    let swings = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
    swings as f64 * 48_000.0 / samples.len() as f64
}

#[test]
fn every_sound_track_chosen_has_a_file_of_its_own() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(None);
    // Cameras name their files alike.
    let film = |folder: &str, tones: [&str; 2]| {
        let folder = dir.path().join(folder);
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("C0001.mp4");
        let [first, second] = tones.map(|tone| format!("sine={tone}:d=2"));
        run(
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=64x64:r=25:d=2",
                "-f",
                "lavfi",
                "-i",
                &first,
                "-f",
                "lavfi",
                "-i",
                &second,
                "-map",
                "0",
                "-map",
                "1",
                "-map",
                "2",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
            ],
            &path,
        );
        path
    };
    let (one, two) = (film("a", ["200", "400"]), film("b", ["600", "800"]));
    let mut sound = |path: &Path, track: usize| {
        rig.service.sound(tools(), path.to_owned(), track);
        match rig.next(30) {
            DirectorUpdate::Sound(result) => result.unwrap(),
            other => panic!("{other:?}"),
        }
    };
    let first = sound(&one, 1);
    let heard = [&first, &sound(&two, 1), &sound(&two, 0)].map(|path| pitch(path));
    for (heard, tone) in heard.into_iter().zip([400.0, 800.0, 600.0]) {
        assert!((heard - tone).abs() < 5.0, "{heard} and not {tone}");
    }
    // Chosen again it is there: nothing is written over what is playing.
    let written = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
    let before = written(&first);
    assert_eq!(sound(&one, 1), first);
    assert_eq!(written(&first), before);
}

#[test]
fn files_that_are_no_videos_and_missing_models_are_said_so() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(Some(dir.path().join("no models")));
    assert!(!rig.service.ready() && rig.service.download_size() > 30);
    let text = dir.path().join("text.mp4");
    std::fs::write(&text, "not a video").unwrap();
    assert!(rig.inspect(&text).unwrap_err().contains("isn't a video"));
    assert!(rig
        .inspect(&dir.path().join("none.mp4"))
        .unwrap_err()
        .contains("exist"));
    let sound = dir.path().join("sound.m4a");
    run(
        &["-f", "lavfi", "-i", "sine=300:d=2", "-c:a", "aac"],
        &sound,
    );
    assert!(rig.inspect(&sound).unwrap_err().contains("no picture"));
    let path = counted(dir.path(), "one.mp4", "25", 2.0, "90");
    let camera = rig.inspect(&path).unwrap();
    let found = rig.analyze(AnalyzeRequest {
        tools: tools(),
        cameras: vec![camera],
        master: 0,
        people: 0,
    });
    assert!(found.unwrap_err().contains("installed"));
}

fn models() -> Option<PathBuf> {
    let models = std::env::var_os("CLIPTERA_DIRECTOR_MODELS").map(PathBuf::from);
    if models.is_none() {
        eprintln!("Skipping: CLIPTERA_DIRECTOR_MODELS names no models");
    }
    models
}

/// Analyzes a picture without people under `sound`.
fn nobody(sound: &str) -> Option<(Found, Project)> {
    let models = models().filter(|_| available())?;
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(Some(models));
    let path = dir.path().join("nobody.mp4");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=640x360:r=25:d=12",
            "-f",
            "lavfi",
            "-i",
            sound,
            "-t",
            "12",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
        ],
        &path,
    );
    let camera = rig.inspect(&path).unwrap();
    let request = AnalyzeRequest {
        tools: tools(),
        cameras: vec![camera.clone()],
        master: 0,
        people: 0,
    };
    let found = rig.analyze(request).unwrap();
    assert!(found.seen[0].faces.is_empty());
    let mut project = project(vec![camera], Vec::new());
    project.analyzed(found.synced.clone(), found.clone().into(), &small());
    Some((found, project))
}

#[test]
fn noise_is_nobody_speaking() {
    if let Some((found, project)) = nobody("anoisesrc=color=pink:amplitude=0.1") {
        assert!(found.turns.is_empty(), "{:?}", found.turns);
        assert_eq!(project.shots.len(), 1);
        assert_eq!(project.shots[0].view, View::Whole);
    }
}

/// A tone may be taken for a voice; without a face it changes nothing.
#[test]
fn a_tone_moves_no_picture() {
    let tone = "aevalsrc='0.2*sin(2*PI*220*t)*(1+sin(2*PI*2*t))+0.1*sin(2*PI*330*t)'";
    if let Some((_, project)) = nobody(tone) {
        assert_eq!(project.shots.len(), 1);
        assert_eq!(project.shots[0].view, View::Whole);
    }
}

/// Four chords, each struck twice a second, a bass and a beat.
#[test]
fn music_is_nobody_speaking() {
    let note = |of: [f64; 4], loud: f64, fades: f64| {
        let [a, b, c, d] = of;
        let pitch =
            format!("if(lt(mod(t,8),2),{a},if(lt(mod(t,8),4),{b},if(lt(mod(t,8),6),{c},{d})))");
        // Plucked, with its first overtones.
        format!(
            "{loud}*exp(-{fades}*mod(t,0.5))*(sin(2*PI*({pitch})*t)\
             +0.5*sin(4*PI*({pitch})*t)+0.25*sin(6*PI*({pitch})*t))"
        )
    };
    let notes = [
        note([261.6, 220.0, 174.6, 196.0], 0.1, 4.0),
        note([329.6, 261.6, 220.0, 246.9], 0.1, 4.0),
        note([392.0, 329.6, 261.6, 293.7], 0.1, 4.0),
        note([65.4, 55.0, 43.7, 49.0], 0.2, 2.0),
        "0.1*(random(0)-0.5)*exp(-40*mod(t,0.25))".into(),
    ];
    if let Some((found, project)) = nobody(&format!("aevalsrc='{}'", notes.join("+"))) {
        assert!(found.turns.is_empty(), "{:?}", found.turns);
        assert_eq!(project.shots.len(), 1);
        assert_eq!(project.shots[0].view, View::Whole);
    }
}

/// The whole way on real footage, with a second camera cut out of the same
/// recording: it starts later, runs at another rate, is quieter and noisier.
#[test]
fn a_real_conversation_is_directed_from_two_synthetic_cameras() {
    let footage = std::env::var_os("CLIPTERA_DIRECTOR_FOOTAGE").map(PathBuf::from);
    let (Some(models), Some(footage)) = (models().filter(|_| available()), footage) else {
        return;
    };
    on_the_processor();
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(Some(models));
    let footage = footage.to_str().unwrap();
    let one = dir.path().join("one.mp4");
    let encode = ["-c:v", "libx264", "-preset", "veryfast", "-c:a", "aac"];
    let cut = [
        "-ss",
        "20",
        "-t",
        "36",
        "-i",
        footage,
        "-vf",
        "scale=1280:-2",
    ];
    run(&[&cut[..], &encode].concat(), &one);
    let two = dir.path().join("two.mp4");
    let late = ["-ss", "24.37", "-t", "28", "-i", footage];
    let other = [
        "-vf",
        "crop=iw*0.8:ih*0.8:iw*0.1:ih*0.1,scale=960:-2,fps=30",
        "-af",
        "volume=0.4,highpass=200,aeval=val(ch)+0.004*(random(0)-0.5):c=same",
    ];
    run(&[&late[..], &other, &encode].concat(), &two);
    let cameras = vec![rig.inspect(&one).unwrap(), rig.inspect(&two).unwrap()];
    let request = AnalyzeRequest {
        tools: tools(),
        cameras: cameras.clone(),
        master: 0,
        people: 0,
    };
    let began = Instant::now();
    let found = rig.analyze(request.clone()).unwrap();
    let first = began.elapsed();
    eprintln!("36 s from two cameras took {:.1} s", first.as_secs_f64());
    let (clock, synced, sure) = found.synced[1];
    eprintln!("second camera: {clock:?} {synced:?} {sure}");
    assert_eq!(synced, Synced::Sound);
    assert!((clock.start - 4.37).abs() < 0.04, "{clock:?}");
    // Again, nothing has to be looked at twice.
    let began = Instant::now();
    assert_eq!(rig.analyze(request).unwrap(), found);
    assert!(
        began.elapsed() < first / 3,
        "{:?} after {first:?}",
        began.elapsed()
    );
    let mut project = Project::default();
    cameras.into_iter().for_each(|camera| {
        project.add(camera);
    });
    let settings = DirectorSettings::default();
    project.analyzed(found.synced.clone(), found.into(), &settings);
    let cast = project.cast().unwrap();
    assert!(cast.speakers.len() >= 2, "{cast:?}");
    for shot in &project.shots {
        eprintln!(
            "{:6.2} – {:6.2} camera {} {:?} {:?} {:.2}",
            shot.start, shot.end, shot.camera, shot.view, shot.why, shot.sure
        );
    }
    let output = dir.path().join("out.mp4");
    let began = Instant::now();
    rig.render(RenderRequest {
        tools: tools(),
        project,
        settings,
        output: output.clone(),
    })
    .unwrap();
    eprintln!("its video took {:.1} s", began.elapsed().as_secs_f64());
    let made = rig.inspect(&output).unwrap();
    assert_eq!(made.size, (1080, 1920));
    assert!((made.duration - 36.0).abs() < 0.1);
}

/// Downloads the models, only when asked to: into the folder that
/// `CLIPTERA_DIRECTOR_DOWNLOAD` names.
#[test]
fn the_models_are_downloaded_checked_and_made_whole_again() {
    let Some(home) = std::env::var_os("CLIPTERA_DIRECTOR_DOWNLOAD").map(PathBuf::from) else {
        return;
    };
    let set_up = |rig: &mut Rig| {
        rig.service.set_up();
        let mut last = None;
        loop {
            match rig.next(300) {
                DirectorUpdate::SettingUp { text, fraction } => last = Some((text, fraction)),
                DirectorUpdate::SetUp(result) => {
                    result.unwrap();
                    return last;
                }
                other => panic!("{other:?}"),
            }
        }
    };
    let mut rig = Rig::new(Some(home.clone()));
    let said = set_up(&mut rig);
    eprintln!("last said: {said:?}");
    assert!(rig.service.ready() && rig.service.download_size() == 0);
    assert!(home.join("MODELS.txt").is_file());
    // One that was cut short is fetched again, the others stay.
    let model = std::fs::read_dir(&home)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .contains("yunet")
        })
        .unwrap();
    let whole = std::fs::read(&model).unwrap();
    std::fs::write(&model, &whole[..1000]).unwrap();
    assert!(!rig.service.ready());
    set_up(&mut rig);
    assert!(rig.service.ready() && std::fs::read(&model).unwrap() == whole);
}
