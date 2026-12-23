//! What is saved of an edit: a project file's format, versions and checks.
//!
//! A project is one JSON file. It names the media it uses, it never holds
//! it: each file by its full path and by its path from the project's folder,
//! so that a folder with both can be moved. What is read is not trusted:
//! everything is checked and brought within Edit's limits before it is shown.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::editor::{
    clean_text, Asset, AssetKind, EditProject, Id, Timeline, LAYER_SIZE, MAX_FADE, MAX_VOLUME,
    MIN_LENGTH, SPEED, TEXT_SIZE,
};
use super::fonts::Fonts;
use super::media::Rational;
use super::studio::StudioCrop;

/// A project file's extension.
pub const EXTENSION: &str = "cliptera";
const FORMAT: &str = "cliptera-project";
/// Raised when an older Cliptera could no longer read what this one writes;
/// [`decode`] then brings older files up to it.
pub const VERSION: u32 = 1;
/// Larger than any real project: a file this size is something else.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
/// More clips, texts… than this in one project are not real either.
const MAX_ITEMS: usize = 20_000;
/// Files read again may be this much shorter than they were.
const SHORTER: f64 = 0.1;

/// An edit as it is saved and opened.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Project {
    pub edit: EditProject,
    /// The name typed for the export.
    pub output_name: String,
    /// The fonts its texts are set in.
    pub fonts: Fonts,
    /// Where the playhead is, in timeline seconds.
    pub position: f64,
}

/// Why a project can't be opened.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProjectError {
    #[error("it isn't a Cliptera project, or it is damaged")]
    NotAProject,
    /// What is wrong is for the log.
    #[error("the project is damaged")]
    Damaged(String),
    #[error("it was made with a newer Cliptera; update Cliptera to open it")]
    Newer(u32),
    #[error("the file is no longer there")]
    Gone,
    #[error("it can't be read: {0}")]
    Unreadable(String),
}

/// Whether `path` is named as a project is.
pub fn is_project(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// `path` named as a project is.
pub fn with_extension(path: &Path) -> PathBuf {
    if is_project(path) {
        return path.to_path_buf();
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(EXTENSION);
    path.with_file_name(name)
}

/// A project's name: its file's, without the extension.
pub fn project_name(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// What every version begins with.
#[derive(Deserialize)]
struct Header {
    format: String,
    version: u32,
}

/// Version 1 of the file.
#[derive(Serialize, Deserialize)]
struct FileV1 {
    format: String,
    version: u32,
    /// The Cliptera that wrote it, for whoever reads the file.
    #[serde(default)]
    cliptera: String,
    #[serde(default)]
    export_name: String,
    #[serde(default)]
    fonts: Fonts,
    #[serde(default)]
    playhead: f64,
    media: Vec<MediaV1>,
    timeline: Timeline,
}

#[derive(Serialize, Deserialize)]
struct MediaV1 {
    id: Id,
    name: String,
    path: String,
    /// The path's bytes where it isn't text, as a name on Linux may not be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path_bytes: Option<Vec<u8>>,
    /// From the project's folder, with `/`; not on another drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relative_path: Option<String>,
    /// The file's size when the project was saved, to know it by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file_size: Option<u64>,
    kind: AssetKind,
    duration: f64,
    #[serde(default)]
    size: Option<(u32, u32)>,
    #[serde(default)]
    frame_rate: Option<Rational>,
    #[serde(default)]
    has_audio: bool,
}

/// Where a project says one of its files is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPlace {
    pub id: Id,
    pub relative: Option<String>,
    pub file_size: Option<u64>,
}

impl MediaPlace {
    /// Where to look for the file of a project in `folder`: beside the
    /// project first, then at `absolute`.
    pub fn candidates(&self, folder: &Path, absolute: &Path) -> Vec<PathBuf> {
        let beside = self.relative.as_deref().and_then(|r| join(folder, r));
        let mut all: Vec<PathBuf> = beside.into_iter().collect();
        if absolute.is_absolute() && !all.iter().any(|p| p == absolute) {
            all.push(absolute.to_path_buf());
        }
        all
    }
}

/// `relative` from `folder`, if it is nothing but folders and a name.
fn join(folder: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = folder.to_path_buf();
    for part in relative.split('/') {
        match part {
            ".." => {
                if !path.pop() {
                    return None;
                }
            }
            name => {
                let mut parts = Path::new(name).components();
                let (Some(Component::Normal(only)), None) = (parts.next(), parts.next()) else {
                    return None;
                };
                path.push(only);
            }
        }
    }
    Some(path)
}

/// `path` from `folder`, with `/` between its parts. `None` when they share
/// no root, or the path isn't text.
fn relative(folder: &Path, path: &Path) -> Option<String> {
    if !folder.is_absolute() || !path.is_absolute() {
        return None;
    }
    let (from, to): (Vec<_>, Vec<_>) = (folder.components().collect(), path.components().collect());
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    // On Windows each drive has a root of its own.
    let root = to
        .iter()
        .take_while(|c| !matches!(c, Component::Normal(_)))
        .count();
    if same < root {
        return None;
    }
    let mut parts = vec!["..".to_owned(); from.len() - same];
    for part in &to[same..] {
        parts.push(part.as_os_str().to_str()?.to_owned());
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(unix)]
fn bytes_of(path: &Path) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    path.to_str()
        .is_none()
        .then(|| path.as_os_str().as_bytes().to_vec())
}

#[cfg(not(unix))]
fn bytes_of(_: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(unix)]
fn from_bytes(bytes: Vec<u8>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Some(std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(not(unix))]
fn from_bytes(_: Vec<u8>) -> Option<PathBuf> {
    None
}

/// `project` as the file of a project in `folder`. `file_size` looks at a
/// file.
pub fn encode(
    project: &Project,
    folder: Option<&Path>,
    file_size: impl Fn(&Path) -> Option<u64>,
) -> Result<Vec<u8>, serde_json::Error> {
    let media = project.edit.assets.iter().map(|asset| MediaV1 {
        id: asset.id,
        name: asset.name.clone(),
        path: asset.path.to_string_lossy().into_owned(),
        path_bytes: bytes_of(&asset.path),
        relative_path: folder.and_then(|folder| relative(folder, &asset.path)),
        file_size: file_size(&asset.path),
        kind: asset.kind,
        duration: asset.duration,
        size: asset.size,
        frame_rate: asset.frame_rate,
        has_audio: asset.has_audio,
    });
    let file = FileV1 {
        format: FORMAT.into(),
        version: VERSION,
        cliptera: env!("CARGO_PKG_VERSION").into(),
        export_name: project.output_name.clone(),
        fonts: project.fonts,
        playhead: project.position,
        media: media.collect(),
        timeline: project.edit.timeline.clone(),
    };
    let mut bytes = serde_json::to_vec_pretty(&file)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Reads a project file. Its media is still where the file says; look for
/// each at its [`MediaPlace::candidates`].
pub fn decode(bytes: &[u8]) -> Result<(Project, Vec<MediaPlace>), ProjectError> {
    let header: Header = serde_json::from_slice(bytes).map_err(|_| ProjectError::NotAProject)?;
    if header.format != FORMAT {
        return Err(ProjectError::NotAProject);
    }
    let file: FileV1 = match header.version {
        // An older version is read as it was, then brought up to this one.
        1 => serde_json::from_slice(bytes).map_err(|e| ProjectError::Damaged(e.to_string()))?,
        0 => return Err(ProjectError::Damaged("version 0".into())),
        newer => return Err(ProjectError::Newer(newer)),
    };
    let mut places = Vec::new();
    let mut assets = Vec::new();
    for media in file.media {
        places.push(MediaPlace {
            id: media.id,
            relative: media.relative_path,
            file_size: media.file_size,
        });
        assets.push(Asset {
            id: media.id,
            path: media
                .path_bytes
                .and_then(from_bytes)
                .unwrap_or_else(|| media.path.into()),
            name: media.name,
            duration: media.duration,
            kind: media.kind,
            size: media.size,
            frame_rate: media.frame_rate,
            has_audio: media.has_audio,
            kept: None,
        });
    }
    let mut edit = EditProject {
        assets,
        timeline: file.timeline,
        next_id: 0,
    };
    settle(&mut edit).map_err(ProjectError::Damaged)?;
    let position = file.playhead.clamp(0.0, edit.timeline.length());
    let project = Project {
        edit,
        output_name: file.export_name.chars().take(255).collect(),
        fonts: file.fonts,
        position,
    };
    Ok((project, places))
}

/// Checks what was read and brings it within the limits Edit keeps to. What
/// can't be made sense of is an error: a project shown without some of its
/// clips would be saved without them.
fn settle(project: &mut EditProject) -> Result<(), String> {
    let timeline = &mut project.timeline;
    let counts = [
        project.assets.len(),
        timeline.clips.len(),
        timeline.texts.len(),
        timeline.layers.len(),
        timeline.blurs.len(),
        timeline.hook.len(),
    ];
    if counts.iter().any(|count| *count > MAX_ITEMS) {
        return Err(format!("too much in it: {counts:?}"));
    }

    let mut ids = BTreeSet::new();
    let mut known: BTreeMap<Id, (bool, bool, bool, f64)> = BTreeMap::new();
    for asset in &mut project.assets {
        if !ids.insert(asset.id) {
            return Err(format!("two files are number {}", asset.id));
        }
        let shown = asset
            .size
            .is_none_or(|(w, h)| (1..=65_536).contains(&w) && (1..=65_536).contains(&h));
        if !shown || !(0.0..=1e8).contains(&asset.duration) {
            return Err(format!("file {} can't be this size or length", asset.id));
        }
        asset.frame_rate = asset
            .frame_rate
            .and_then(|r| Rational::new(r.numerator, r.denominator));
        let facts = (
            asset.has_video(),
            asset.is_picture(),
            asset.has_audio,
            asset.duration,
        );
        known.insert(asset.id, facts);
    }

    let mut items = BTreeSet::new();
    let mut item = |id: Id| match items.insert(id) {
        true => Ok(()),
        false => Err(format!("two things are number {id}")),
    };
    for clip in &mut timeline.clips {
        item(clip.id)?;
        let Some(&(true, false, _, duration)) = known.get(&clip.asset) else {
            return Err(format!("clip {} has no video", clip.id));
        };
        clip.start = clip.start.max(0.0);
        clip.speed = clip.speed.clamp(SPEED.0, SPEED.1);
        if clip.end <= clip.start || clip.start >= duration + SHORTER {
            return Err(format!("clip {} is empty", clip.id));
        }
        clip.keep_within(duration);
        clip.volume = clip.volume.clamp(0.0, MAX_VOLUME);
        for look in [
            &mut clip.brightness,
            &mut clip.contrast,
            &mut clip.saturation,
        ] {
            *look = look.clamp(-1.0, 1.0);
        }
        clip.rotation %= 4;
        clip.fade_in = clip.fade_in.clamp(0.0, MAX_FADE);
        clip.fade_out = clip.fade_out.clamp(0.0, MAX_FADE);
    }
    // When something shows, in timeline seconds.
    let span = |id: Id, start: &mut f64, end: f64| {
        *start = start.max(0.0);
        match end > *start && end <= 1e9 {
            true => Ok(()),
            false => Err(format!("{id} never shows")),
        }
    };
    for text in &mut timeline.texts {
        item(text.id)?;
        span(text.id, &mut text.start, text.end)?;
        text.text = clean_text(&text.text);
        text.x = text.x.clamp(0.0, 1.0);
        text.y = text.y.clamp(0.0, 1.0);
        text.size = text.size.clamp(TEXT_SIZE.0, TEXT_SIZE.1);
        text.color &= 0xFF_FFFF;
    }
    for blur in &mut timeline.blurs {
        item(blur.id)?;
        span(blur.id, &mut blur.start, blur.end)?;
        blur.settle();
    }
    for layer in &mut timeline.layers {
        item(layer.id)?;
        span(layer.id, &mut layer.start, layer.end)?;
        let Some(&(true, picture, ..)) = known.get(&layer.asset) else {
            return Err(format!("{} on top has no picture", layer.id));
        };
        if let Some(part) = &mut layer.part {
            if picture {
                return Err(format!("{} is a part of a picture", layer.id));
            }
            let crop = part.crop;
            part.crop = StudioCrop::new(crop.x, crop.y, crop.width, crop.height);
        }
        layer.from = layer.from.max(0.0);
        // It may stand partly outside.
        layer.x = layer.x.clamp(-1.0, 2.0);
        layer.y = layer.y.clamp(-1.0, 2.0);
        layer.size = layer.size.clamp(LAYER_SIZE.0, LAYER_SIZE.1);
        layer.volume = layer.volume.clamp(0.0, MAX_VOLUME);
        layer.opacity = layer.opacity.clamp(0.0, 1.0);
    }
    for moment in &timeline.hook {
        item(moment.id)?;
    }
    if let Some(music) = &mut timeline.music {
        if !matches!(known.get(&music.asset), Some((_, _, true, _))) {
            return Err("the music has no sound".into());
        }
        music.volume = music.volume.clamp(0.0, MAX_VOLUME);
    }
    // A moment follows its clip.
    project.settle_hook();
    Ok(())
}

/// `project` with new numbers, all after `last`: what is still being read for
/// the project before it can't be taken for something in this one. Also the
/// new number of each file.
pub fn renumbered(mut project: EditProject, last: Id) -> (EditProject, BTreeMap<Id, Id>) {
    let mut next = last;
    let mut new = || {
        next += 1;
        next
    };
    let mut files = BTreeMap::new();
    for asset in &mut project.assets {
        let id = new();
        files.insert(asset.id, id);
        asset.id = id;
    }
    let file = |id: &mut Id| *id = files.get(id).copied().unwrap_or(0);
    let timeline = &mut project.timeline;
    let mut clips = BTreeMap::new();
    for clip in &mut timeline.clips {
        let id = new();
        clips.insert(clip.id, id);
        clip.id = id;
        file(&mut clip.asset);
    }
    for text in &mut timeline.texts {
        text.id = new();
    }
    for blur in &mut timeline.blurs {
        blur.id = new();
    }
    for layer in &mut timeline.layers {
        layer.id = new();
        file(&mut layer.asset);
    }
    for moment in &mut timeline.hook {
        moment.id = new();
        moment.clip = clips.get(&moment.clip).copied().unwrap_or(0);
    }
    if let Some(music) = &mut timeline.music {
        file(&mut music.asset);
    }
    project.next_id = next;
    (project, files)
}

/// Why `file` can't be the project's file `id` on any of `timelines`, if it
/// can't.
pub fn unfit(id: Id, file: &Asset, timelines: &[&Timeline]) -> Option<&'static str> {
    let clips = || {
        let all = timelines.iter().flat_map(|t| &t.clips);
        all.filter(|c| c.asset == id)
    };
    let layers = || {
        let all = timelines.iter().flat_map(|t| &t.layers);
        all.filter(|l| l.asset == id)
    };
    let heard = timelines
        .iter()
        .any(|t| t.music.as_ref().is_some_and(|m| m.asset == id));
    let clipped = clips().next().is_some() || layers().any(|l| l.part.is_some());
    if (clipped || layers().next().is_some()) && !file.has_video() {
        return Some("it has no picture");
    }
    if clipped && file.is_picture() {
        return Some("it isn't a video");
    }
    if heard && !file.has_audio {
        return Some("it has no sound");
    }
    let clips_end = clips().map(|c| c.end);
    let layers_end = layers()
        .filter(|l| l.part.is_none() && !file.is_picture())
        .map(|l| l.from + MIN_LENGTH);
    let needed = clips_end.chain(layers_end).fold(0.0, f64::max);
    (needed > file.duration + SHORTER).then_some("it is too short")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::domain::editor::tests::asset;
    use crate::domain::editor::{
        Aspect, BlurBox, EditClip, Filter, Fit, HookMoment, Layer, Music, Part, Quality, TextItem,
        TextStyle,
    };
    use crate::domain::fonts::{ArabicFont, LatinFont};

    /// A project with something of everything Edit has, every value its own.
    pub(crate) fn everything(folder: &Path) -> Project {
        let named = |id: Id, name: &str, kind: AssetKind, duration: f64| Asset {
            path: folder.join(name),
            name: name.into(),
            kind,
            duration,
            ..asset(id, duration, (1920, 1080))
        };
        let mut song = named(5, "song.m4a", AssetKind::Video, 200.0);
        song.size = None;
        song.frame_rate = None;
        let mut logo = named(6, "شعار.png", AssetKind::Image, 0.0);
        logo.has_audio = false;
        logo.frame_rate = None;
        let clip = EditClip {
            id: 11,
            asset: 1,
            start: 1.234_567_890_123,
            end: 6.1,
            speed: 1.5,
            volume: 0.35,
            filter: Filter::BlackWhite,
            brightness: 0.1,
            contrast: -0.2,
            saturation: 0.3,
            rotation: 3,
            flip: true,
            fade_in: 0.5,
            fade_out: 1.1,
        };
        let plain = EditClip {
            id: 12,
            asset: 2,
            end: 8.0,
            ..Default::default()
        };
        let layer = Layer {
            id: 31,
            asset: 2,
            part: None,
            start: 0.5,
            end: 3.0,
            from: 0.7,
            x: 0.2,
            y: 1.05,
            size: 0.33,
            volume: 0.8,
            opacity: 0.65,
        };
        let mut part = Part::new(StudioCrop::new(0.1, 0.2, 0.3, 0.4));
        part.cut_out = true;
        part.see_through = false;
        let text = |id, text: &str, style, color| TextItem {
            id,
            text: text.into(),
            start: 1.0,
            end: 2.5,
            x: 0.3,
            y: 0.7,
            size: 0.11,
            color,
            style,
        };
        let timeline = Timeline {
            clips: vec![clip, plain],
            texts: vec![
                text(21, "Two\nlines \"quoted\"", TextStyle::Box, 0xFF8800),
                text(22, "مرحبا", TextStyle::Plain, 0x112233),
                text(23, "Third", TextStyle::Outline, 0xFFFFFF),
            ],
            music: Some(Music {
                asset: 5,
                volume: 0.45,
                fade_out: false,
            }),
            aspect: Aspect::Portrait,
            fit: Fit::Blur,
            quality: Quality::P2160,
            hook: vec![HookMoment {
                id: 41,
                clip: 12,
                start: 2.0,
                end: 3.5,
                placed: true,
            }],
            layers: vec![
                layer.clone(),
                Layer {
                    id: 32,
                    asset: 6,
                    from: 0.0,
                    ..layer.clone()
                },
                Layer {
                    id: 33,
                    asset: 1,
                    part: Some(part),
                    ..layer
                },
            ],
            blurs: vec![BlurBox {
                id: 51,
                start: 0.25,
                end: 4.0,
                x: 0.4,
                y: 0.45,
                width: 0.2,
                height: 0.25,
                strength: 0.9,
            }],
        };
        Project {
            edit: EditProject {
                assets: vec![
                    named(1, "a.mp4", AssetKind::Video, 10.0),
                    named(2, "b.mkv", AssetKind::Video, 8.0),
                    song,
                    logo,
                ],
                timeline,
                next_id: 0,
            },
            output_name: "My film".into(),
            fonts: Fonts {
                latin: LatinFont::Anton,
                arabic: ArabicFont::Cairo,
            },
            position: 3.25,
        }
    }

    fn home() -> PathBuf {
        std::env::temp_dir().join("videos")
    }

    #[test]
    fn everything_in_a_project_comes_back() {
        let project = everything(&home());
        let bytes = encode(&project, Some(&home()), |_| Some(77)).unwrap();
        let (back, places) = decode(&bytes).unwrap();
        assert_eq!(back, project);
        assert_eq!(places.len(), 4);
        assert_eq!(places[3].relative.as_deref(), Some("شعار.png"));
        assert_eq!(places[0].file_size, Some(77));
        // Saved again it is the same file.
        assert_eq!(encode(&back, Some(&home()), |_| Some(77)).unwrap(), bytes);
        // An empty one too.
        let empty = Project::default();
        let bytes = encode(&empty, None, |_| None).unwrap();
        assert_eq!(decode(&bytes).unwrap(), (empty, Vec::new()));
    }

    /// A file as version 1 wrote it. It must open for good: when this fails,
    /// the format changed, which needs a new version and a way up from this.
    #[test]
    fn a_file_of_version_1_opens() {
        let file = r##"{
          "format": "cliptera-project", "version": 1, "cliptera": "0.3.3",
          "export_name": "film", "playhead": 1.5,
          "fonts": { "latin": "anton", "arabic": "cairo" },
          "media": [
            { "id": 1, "name": "a.mp4", "path": "/v/a.mp4", "relative_path": "../v/a.mp4",
              "file_size": 1234, "kind": "video", "duration": 10.0, "size": [1920, 1080],
              "frame_rate": { "numerator": 30000, "denominator": 1001 }, "has_audio": true },
            { "id": 2, "name": "l.gif", "path": "/v/l.gif", "kind": "gif", "duration": 2.0,
              "size": [200, 100] }
          ],
          "timeline": {
            "aspect": "tall", "fit": "fill", "quality": "p720",
            "clips": [ { "id": 3, "asset": 1, "start": 0.0, "end": 9.0, "speed": 2.0,
              "volume": 1.0, "filter": "black_white", "brightness": 0.0, "contrast": 0.0,
              "saturation": 0.0, "rotation": 1, "flip": false, "fade_in": 0.0, "fade_out": 1.0 } ],
            "texts": [ { "id": 4, "text": "Hi", "start": 0.0, "end": 2.0, "x": 0.5, "y": 0.5,
              "size": 0.09, "color": 16777215, "style": "box" } ],
            "music": { "asset": 1, "volume": 0.5, "fade_out": true },
            "hook": [ { "id": 5, "clip": 3, "start": 1.0, "end": 2.0, "placed": true } ],
            "layers": [ { "id": 6, "asset": 2, "part": null, "start": 0.0, "end": 2.0,
              "from": 0.0, "x": 0.5, "y": 0.5, "size": 0.4, "volume": 1.0, "opacity": 1.0 },
              { "id": 7, "asset": 1, "part": { "crop": { "x": 0.1, "y": 0.1, "width": 0.2,
              "height": 0.2 }, "cut_out": true, "see_through": true }, "start": 0.0, "end": 2.0,
              "from": 0.0, "x": 0.5, "y": 0.5, "size": 0.4, "volume": 0.0, "opacity": 1.0 } ],
            "blurs": [ { "id": 8, "start": 0.0, "end": 1.0, "x": 0.5, "y": 0.5, "width": 0.2,
              "height": 0.2, "strength": 0.5 } ]
          }
        }"##;
        let (project, places) = decode(file.as_bytes()).unwrap();
        let timeline = &project.edit.timeline;
        assert_eq!(timeline.clips[0].filter, Filter::BlackWhite);
        assert_eq!(timeline.quality, Quality::P720);
        assert_eq!(timeline.texts[0].style, TextStyle::Box);
        assert_eq!(project.edit.assets[1].kind, AssetKind::Gif);
        assert!(timeline.layers[1].part.unwrap().cut_out);
        assert_eq!(timeline.hook.len(), 1);
        assert_eq!(project.fonts.latin, LatinFont::Anton);
        assert_eq!(project.position, 1.5);
        assert_eq!(places[0].relative.as_deref(), Some("../v/a.mp4"));
    }

    #[test]
    fn what_is_no_project_or_too_new_is_refused() {
        let project = everything(&home());
        let bytes = encode(&project, None, |_| None).unwrap();
        for wrong in [
            &b""[..],
            b"\0\0\0 ftypisom",
            b"{}",
            b"[1]",
            &bytes[..bytes.len() / 2],
        ] {
            assert_eq!(decode(wrong), Err(ProjectError::NotAProject));
        }
        let text = String::from_utf8(bytes).unwrap();
        let other = text.replacen("cliptera-project", "another-app", 1);
        assert_eq!(decode(other.as_bytes()), Err(ProjectError::NotAProject));
        // A newer one says so, whatever else is in it.
        let newer = br#"{"format":"cliptera-project","version":9,"anything":[1,2]}"#;
        assert_eq!(decode(newer), Err(ProjectError::Newer(9)));
        let older = br#"{"format":"cliptera-project","version":0}"#;
        assert!(matches!(decode(older), Err(ProjectError::Damaged(_))));
        // A field this version doesn't know is no reason to refuse it.
        let more = text.replacen("\"media\"", "\"later\": 1, \"media\"", 1);
        assert_eq!(decode(more.as_bytes()).unwrap().0, project);
    }

    #[test]
    fn what_makes_no_sense_is_refused_and_the_rest_kept_within_limits() {
        type Harm = fn(&mut EditProject);
        let harms: [(&str, Harm); 9] = [
            ("a clip of no file", |p| p.timeline.clips[0].asset = 99),
            ("a clip of a song", |p| p.timeline.clips[0].asset = 5),
            ("a clip of a picture", |p| p.timeline.clips[0].asset = 6),
            ("an empty clip", |p| p.timeline.clips[0].end = 0.5),
            ("a layer of no file", |p| p.timeline.layers[0].asset = 99),
            ("music without sound", |p| {
                p.timeline.music.as_mut().unwrap().asset = 6;
            }),
            ("a number twice", |p| p.timeline.texts[1].id = 11),
            ("a file twice", |p| p.assets[1].id = 1),
            ("a text that never shows", |p| p.timeline.texts[0].end = 0.1),
        ];
        for (what, harm) in harms {
            let mut project = everything(&home());
            harm(&mut project.edit);
            let bytes = encode(&project, None, |_| None).unwrap();
            assert!(
                matches!(decode(&bytes), Err(ProjectError::Damaged(_))),
                "{what}"
            );
        }
        let mut project = everything(&home());
        let timeline = &mut project.edit.timeline;
        timeline.clips[0].speed = 1000.0;
        timeline.clips[0].volume = -4.0;
        timeline.clips[1].end = 5000.0;
        timeline.texts[0].size = 77.0;
        timeline.texts[0].text = "x".repeat(5000);
        project.position = 1e12;
        let bytes = encode(&project, None, |_| None).unwrap();
        let (back, _) = decode(&bytes).unwrap();
        let timeline = &back.edit.timeline;
        assert_eq!(timeline.clips[0].speed, SPEED.1);
        assert_eq!(timeline.clips[0].volume, 0.0);
        assert_eq!(timeline.clips[1].end, 8.0);
        assert_eq!(timeline.texts[0].size, TEXT_SIZE.1);
        assert_eq!(timeline.texts[0].text.len(), 400);
        assert_eq!(back.position, timeline.length());
        // Not a number, written by hand.
        let text = String::from_utf8(bytes).unwrap();
        let huge = text.replacen("\"speed\": 1000.0", "\"speed\": 1e999", 1);
        assert_ne!(huge, text);
        assert!(matches!(
            decode(huge.as_bytes()),
            Err(ProjectError::Damaged(_))
        ));
    }

    #[test]
    fn files_are_named_from_the_project_s_folder_too() {
        let root = std::env::temp_dir();
        let (films, videos) = (root.join("films/one"), root.join("videos"));
        let there = videos.join("a b.mp4");
        assert_eq!(
            relative(&films, &there).as_deref(),
            Some("../../videos/a b.mp4")
        );
        assert_eq!(relative(&videos, &there).as_deref(), Some("a b.mp4"));
        assert_eq!(relative(Path::new("films"), &there), None);
        let place = MediaPlace {
            id: 1,
            relative: Some("../../videos/a b.mp4".into()),
            file_size: None,
        };
        assert_eq!(
            place.candidates(&films, &there),
            std::slice::from_ref(&there)
        );
        // Moved together, the one beside the project comes first.
        let moved = root.join("disk/films/one");
        assert_eq!(
            place.candidates(&moved, &there),
            [root.join("disk/videos/a b.mp4"), there.clone()]
        );
        // Never anything but a file's path: no address, no root.
        for odd in ["http://x/a.mp4", "/etc/passwd", "a//b", "", "./a"] {
            let place = MediaPlace {
                relative: Some(odd.into()),
                ..place.clone()
            };
            assert_eq!(
                place.candidates(&films, Path::new("concat:/a.mp4")),
                Vec::<PathBuf>::new(),
                "{odd}"
            );
        }
        assert_eq!(join(&root, "a/../b"), Some(root.join("b")));
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_text_is_kept() {
        let odd = from_bytes(b"/videos/\xff\xfe.mp4".to_vec()).unwrap();
        let mut project = everything(&home());
        project.edit.assets[0].path = odd.clone();
        let bytes = encode(&project, Some(&home()), |_| None).unwrap();
        assert_eq!(decode(&bytes).unwrap().0.edit.assets[0].path, odd);
    }

    #[test]
    fn a_project_opened_shares_no_number_with_the_one_before() {
        let project = everything(&home()).edit;
        let (new, files) = renumbered(project.clone(), 100);
        assert_eq!(files[&5], new.timeline.music.as_ref().unwrap().asset);
        assert_eq!(new.next_id, 100 + 4 + 2 + 3 + 1 + 3 + 1);
        assert!(new.assets.iter().all(|a| a.id > 100));
        // The same project: its clips, files and hook belong together still.
        let timeline = &new.timeline;
        assert_eq!(timeline.hook[0].clip, timeline.clips[1].id);
        assert_eq!(timeline.layers[1].asset, files[&6]);
        assert_eq!(new.asset(timeline.clips[1].asset).unwrap().name, "b.mkv");
        assert_eq!(timeline.length(), project.timeline.length());
    }

    #[test]
    fn a_file_takes_another_s_place_only_if_it_fits() {
        let project = everything(&home()).edit;
        let timelines = [&project.timeline];
        let video = asset(90, 10.0, (640, 360));
        assert_eq!(unfit(1, &video, &timelines), None);
        let short = asset(90, 5.0, (640, 360));
        assert_eq!(unfit(1, &short, &timelines), Some("it is too short"));
        let mut sound = asset(90, 300.0, (640, 360));
        sound.size = None;
        assert_eq!(unfit(1, &sound, &timelines), Some("it has no picture"));
        assert_eq!(unfit(5, &sound, &timelines), None);
        let mut picture = asset(90, 0.0, (640, 360));
        picture.kind = AssetKind::Image;
        picture.has_audio = false;
        assert_eq!(unfit(1, &picture, &timelines), Some("it isn't a video"));
        assert_eq!(unfit(5, &picture, &timelines), Some("it has no sound"));
        assert_eq!(unfit(6, &picture, &timelines), None);
        assert_eq!(unfit(77, &picture, &timelines), None, "used nowhere");
    }

    #[test]
    fn a_file_a_little_shorter_leaves_every_clip_something_to_show() {
        // The last tenth of a second of the file, and all before it.
        let mut project = everything(&home());
        let timeline = &mut project.edit.timeline;
        timeline.hook.clear();
        (timeline.clips[0].start, timeline.clips[0].end) = (9.9, 10.0);
        timeline.clips[0].speed = 1.0;
        (timeline.clips[1].start, timeline.clips[1].end) = (0.0, 8.0);
        (
            project.edit.assets[0].duration,
            project.edit.assets[1].duration,
        ) = (9.9, 7.95);
        let bytes = encode(&project, None, |_| None).unwrap();
        let (back, _) = decode(&bytes).unwrap();
        let clips = &back.edit.timeline.clips;
        assert!((clips[0].start - 9.8).abs() < 1e-9, "{:?}", clips[0]);
        assert_eq!(clips[0].end, 9.9);
        assert_eq!((clips[1].start, clips[1].end), (0.0, 7.95));
        // Far past the end there is nothing to show instead.
        project.edit.assets[0].duration = 5.0;
        let bytes = encode(&project, None, |_| None).unwrap();
        assert!(matches!(decode(&bytes), Err(ProjectError::Damaged(_))));
    }

    #[test]
    fn projects_are_known_by_their_extension() {
        assert!(is_project(Path::new("/a/Film.CLIPTERA")));
        assert!(!is_project(Path::new("/a/cliptera")));
        assert_eq!(
            with_extension(Path::new("/a/v1.2 final")),
            Path::new("/a/v1.2 final.cliptera")
        );
        assert_eq!(
            with_extension(Path::new("/a/x.cliptera")),
            Path::new("/a/x.cliptera")
        );
        assert_eq!(
            project_name(Path::new("/a/v1.2 final.cliptera")),
            "v1.2 final"
        );
    }
}
