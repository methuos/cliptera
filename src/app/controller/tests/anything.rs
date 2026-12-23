//! Edit, used at random. Whatever is done, in whatever order, the timeline
//! makes sense, a project saved then is the same when it is opened, and undo
//! leads all the way back.
//!
//! `CLIPTERA_ANYTHING=5000 cargo test --lib anything` tries many more.

use super::*;
use crate::app::editor::{EditAction as E, EditParam, Selected, MAX_UNDO, ZOOM};
use crate::domain::editor::{
    Aspect, AssetKind, Filter, Fit, Id, Quality, TextStyle, Timeline, BLUR_SIDE, LAYER_SIZE,
    MAX_FADE, MAX_VOLUME, SPEED, TEXT_SIZE,
};
use crate::domain::fonts::Fonts;
use crate::domain::media::tests::with_picture;
use crate::domain::media::AudioStream;
use crate::domain::project::{decode, encode, Project};
use crate::domain::studio::{Arrangement, Place, StudioBox, MAX_CAMS};
use crate::domain::timing::{Grip, Timed};
use crate::domain::{Anchor, BroadcastInfo, StudioCrop};
use crate::utils::dice::Dice;

fn ids(timeline: &Timeline) -> [Vec<Id>; 5] {
    [
        timeline.clips.iter().map(|c| c.id).collect(),
        timeline.texts.iter().map(|t| t.id).collect(),
        timeline.layers.iter().map(|l| l.id).collect(),
        timeline.blurs.iter().map(|b| b.id).collect(),
        timeline.hook.iter().map(|m| m.id).collect(),
    ]
}

fn anything(dice: &mut Dice, h: &Harness, files: &[PathBuf]) -> E {
    let edit = &h.controller.state.edit;
    let project = &edit.project;
    let total = project.timeline.length();
    let [clips, texts, layers, blurs, moments] = ids(&project.timeline);
    let assets: Vec<Id> = project.assets.iter().map(|a| a.id).collect();
    let timed = |dice: &mut Dice| match dice.below(4) {
        0 => Timed::Text(dice.id(&texts)),
        1 => Timed::Blur(dice.id(&blurs)),
        2 => Timed::Layer(dice.id(&layers)),
        _ => Timed::Moment(dice.id(&moments)),
    };
    // What is held goes on being dragged, mostly.
    if edit.drag.is_some() && !dice.one_in(6) {
        return match dice.below(8) {
            0 => E::Drop,
            1 => E::CancelDrag,
            _ => E::DragTo {
                at: dice.time(total),
                pixel: dice.of(&[0.001, 0.01, 0.1]),
                snap: dice.one_in(2),
            },
        };
    }
    match dice.below(58) {
        0 => E::AddFiles(vec![files[dice.below(files.len())].clone()]),
        1 => E::OpenFiles(vec![files[dice.below(files.len())].clone()]),
        2 => E::AddLayers(vec![files[dice.below(files.len())].clone()]),
        3 | 4 => E::Place(dice.id(&assets)),
        5 | 6 => E::PlaceLayer(dice.id(&assets)),
        7..=11 => E::Select(match dice.below(8) {
            0 => Selected::Nothing,
            1 => Selected::Music,
            2 => Selected::Text(dice.id(&texts)),
            3 => Selected::Layer(dice.id(&layers)),
            4 => Selected::Blur(dice.id(&blurs)),
            5 => Selected::Moment(dice.id(&moments)),
            6 => Selected::Effects(dice.id(&clips)),
            _ => Selected::Clip(dice.id(&clips)),
        }),
        12 => E::TogglePlay,
        13..=15 => E::Seek(dice.time(total)),
        16 => E::Step(dice.of(&[-10, -1, 1, 10])),
        17..=19 => E::Split,
        20 => E::Delete,
        21 => E::Duplicate,
        22 => E::Nudge(dice.one_in(2)),
        23 => E::MoveClip(dice.id(&clips), dice.time(total)),
        24..=26 => E::Trim(dice.id(&clips), dice.pull(), dice.pull()),
        27 => E::TrimToPlayhead(dice.one_in(2)),
        28..=31 => {
            let param = dice.of(&[
                EditParam::Speed,
                EditParam::Speed,
                EditParam::Volume,
                EditParam::Brightness,
                EditParam::Contrast,
                EditParam::Saturation,
                EditParam::FadeIn,
                EditParam::FadeOut,
                EditParam::MusicVolume,
                EditParam::LayerVolume,
                EditParam::LayerOpacity,
                EditParam::BlurStrength,
            ]);
            E::Set(param, dice.between(-2.0, 6.0))
        }
        32 => E::SetFilter(dice.of(&Filter::ALL)),
        33 => match dice.below(4) {
            0 => E::Rotate,
            1 => E::SetRotation(dice.below(9) as u8),
            2 => E::Flip,
            _ => E::ResetClip,
        },
        34 => E::AddText,
        35 => E::StartTyping(dice.id(&texts)),
        36 => E::TypeText(
            dice.id(&texts),
            dice.of(&[
                "",
                " ",
                "Wait for it",
                "أنا رايح\nعالبيت",
                "\u{0}a\r\n\n\n\nb{\\}",
            ])
            .into(),
        ),
        37 => match dice.below(3) {
            0 => E::StopTyping,
            1 => E::SetTextColor(dice.below(20)),
            _ => E::SetTextStyle(dice.of(&TextStyle::ALL)),
        },
        38 => {
            let (x, y) = (dice.between(-1.0, 2.0), dice.between(-1.0, 2.0));
            match dice.one_in(2) {
                true => E::MoveText(dice.id(&texts), x, y),
                false => E::SizeText(dice.id(&texts), x, y, dice.between(-0.5, 1.0)),
            }
        }
        39 => E::TimeText(dice.id(&texts), dice.time(total), dice.time(total)),
        40 => E::TimeLayer(dice.id(&layers), dice.time(total), dice.time(total)),
        41 => E::TimeBlur(dice.id(&blurs), dice.time(total), dice.time(total)),
        42 => E::MoveLayer(
            dice.id(&layers),
            dice.between(-1.0, 2.0),
            dice.between(-1.0, 2.0),
            dice.between(-0.5, 1.5),
        ),
        43 => E::AddBlur,
        44 => E::PlaceBlur(
            dice.id(&blurs),
            dice.between(-1.0, 2.0),
            dice.between(-1.0, 2.0),
            dice.between(-0.5, 2.0),
            dice.between(-0.5, 2.0),
        ),
        45 => E::Copy,
        46 => match dice.one_in(4) {
            true => E::Cut,
            false => E::Paste(None),
        },
        47 => E::Paste(Some((dice.between(-0.5, 1.5), dice.between(-0.5, 1.5)))),
        48 => match dice.below(4) {
            0 => E::PickPart(dice.one_in(2)),
            1 => E::StopPicking,
            2 => E::ArrangeLayer(dice.one_in(2)),
            _ => E::CutPart(StudioCrop::new(
                dice.between(-0.5, 1.5) as f32,
                dice.between(-0.5, 1.5) as f32,
                dice.between(-0.5, 1.5) as f32,
                dice.between(-0.5, 1.5) as f32,
            )),
        },
        49 => match dice.below(3) {
            0 => E::PickPart(false),
            1 => E::SetSeeThrough(dice.one_in(2)),
            _ => E::SetMusicFade(dice.one_in(2)),
        },
        50 | 51 => E::AddToHook(dice.time(total), dice.time(total)),
        52 => match dice.below(8) {
            0 => E::DeleteHook,
            1 => E::Hook,
            2 | 3 => E::PlayHook,
            _ => E::PlaceMoment(dice.id(&moments), dice.time(total), 0.5),
        },
        53 | 54 => {
            let grip = dice.of(&[Grip::Body, Grip::Start, Grip::End]);
            E::Grab(timed(dice), grip, dice.time(total))
        }
        55 => match dice.below(8) {
            0 => E::SetAspect(dice.of(&Aspect::ALL)),
            1 => E::SetFit(dice.of(&Fit::ALL)),
            2 => E::SetQuality(dice.of(&Quality::ALL)),
            3 => E::ToggleFullScreen,
            4 => E::Zoom(dice.between(-1.0, 40.0) as f32),
            5 => E::ToggleMute,
            6 => E::Export,
            _ => E::ClearTimeline,
        },
        56 => match dice.one_in(3) {
            true => E::Redo,
            false => E::Undo,
        },
        _ => match dice.below(3) {
            0 => E::RemoveAsset(dice.id(&assets)),
            1 => E::ClearUnused,
            _ => E::AddMusic(files[dice.below(files.len())].clone()),
        },
    }
}

/// Whether two values written to a file are the same, but for the last digit
/// of their numbers.
fn same(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value as V;
    match (a, b) {
        (V::Number(a), V::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            (a - b).abs() <= 1e-9 * a.abs().max(1.0)
        }
        (V::Array(a), V::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (V::Object(a), V::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
        }
        _ => a == b,
    }
}

/// What must hold after anything done.
fn makes_sense(h: &Harness) -> Result<(), String> {
    let edit = &h.controller.state.edit;
    let project = &edit.project;
    let timeline = &project.timeline;
    let total = timeline.length();
    let must = |holds: bool, what: String| match holds {
        true => Ok(()),
        false => Err(what),
    };

    // Everything has a number of its own.
    let mut numbers: Vec<Id> = ids(timeline).concat();
    let count = numbers.len();
    numbers.sort_unstable();
    numbers.dedup();
    must(numbers.len() == count, format!("numbers {numbers:?}"))?;

    for clip in &timeline.clips {
        let asset = project.asset(clip.asset).ok_or("a clip without its file")?;
        must(
            asset.has_video() && !asset.is_picture(),
            format!("no video in {clip:?}"),
        )?;
        must(
            0.0 <= clip.start && clip.start < clip.end && clip.end <= asset.duration,
            format!("the part of its file: {clip:?}"),
        )?;
        let within = (SPEED.0..=SPEED.1).contains(&clip.speed)
            && (0.0..=MAX_VOLUME).contains(&clip.volume)
            && (0.0..=MAX_FADE).contains(&clip.fade_in)
            && (0.0..=MAX_FADE).contains(&clip.fade_out)
            && clip.rotation < 4;
        must(within, format!("{clip:?}"))?;
    }
    let shows = |start: f64, end: f64| 0.0 <= start && start < end && end.is_finite();
    for text in &timeline.texts {
        let placed = (0.0..=1.0).contains(&text.x) && (0.0..=1.0).contains(&text.y);
        let sized = (TEXT_SIZE.0..=TEXT_SIZE.1).contains(&text.size);
        must(
            shows(text.start, text.end) && placed && sized,
            format!("{text:?}"),
        )?;
    }
    for blur in &timeline.blurs {
        let mut settled = blur.clone();
        settled.settle();
        let sides = blur.width >= BLUR_SIDE && blur.height >= BLUR_SIDE;
        must(
            shows(blur.start, blur.end) && settled == *blur && sides,
            format!("{blur:?}"),
        )?;
    }
    for layer in &timeline.layers {
        let asset = project
            .asset(layer.asset)
            .ok_or("something on top without its file")?;
        let sized = (LAYER_SIZE.0..=LAYER_SIZE.1).contains(&layer.size);
        // A video plays no longer than its file, give or take a frame.
        let own = asset.kind == AssetKind::Video && layer.part.is_none();
        let lasts = !own || layer.from + layer.length() <= asset.duration + 0.05;
        must(
            shows(layer.start, layer.end) && layer.from >= 0.0 && sized && lasts,
            format!("{layer:?}"),
        )?;
    }
    for moment in &timeline.hook {
        let clip = project.clip(moment.clip).ok_or("a moment without a clip")?;
        must(
            clip.start <= moment.start && moment.start < moment.end && moment.end <= clip.end,
            format!("{moment:?} of {clip:?}"),
        )?;
    }

    must(
        (0.0..=total).contains(&edit.position),
        format!("the playhead at {} of {total}", edit.position),
    )?;
    must(
        (ZOOM.0..=ZOOM.1).contains(&edit.zoom) && edit.undo.len() <= MAX_UNDO,
        format!("zoom {}, {} steps", edit.zoom, edit.undo.len()),
    )?;
    let there = match edit.selected {
        Selected::Nothing => true,
        Selected::Clip(id) => project.clip(id).is_some(),
        Selected::Effects(id) => project.clip(id).is_some_and(|c| c.has_effects()),
        Selected::Text(id) => project.text(id).is_some(),
        Selected::Layer(id) => project.layer(id).is_some(),
        Selected::Blur(id) => project.blur(id).is_some(),
        Selected::Moment(id) => timeline.hook.iter().any(|m| m.id == id),
        Selected::Music => timeline.music.is_some(),
    };
    must(there, format!("selected: {:?}", edit.selected))?;

    // What is exported is the hook, then the video.
    let exported = project.exported();
    let expected = timeline.hook_length() + total;
    must(
        (exported.length() - expected).abs() < 1e-6,
        format!("exported {} of {expected}", exported.length()),
    )?;

    if edit.drag.is_none() {
        let saved = Project {
            edit: project.clone(),
            output_name: String::new(),
            fonts: Fonts::default(),
            position: edit.position,
        };
        let file = encode(&saved, None, |_| None).map_err(|e| e.to_string())?;
        let (opened, _) = decode(&file).map_err(|e| format!("can't be opened again: {e:?}"))?;
        let (was, now) = (
            serde_json::to_value(timeline).unwrap(),
            serde_json::to_value(&opened.edit.timeline).unwrap(),
        );
        must(
            same(&was, &now),
            format!("opened, it is another\n{was}\n{now}"),
        )?;
    }
    Ok(())
}

#[test]
fn whatever_is_done_in_edit_leaves_a_timeline_that_makes_sense() {
    let tries = std::env::var("CLIPTERA_ANYTHING").ok();
    let tries: u64 = tries.map_or(60, |n| n.parse().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = ["b.mp4", "c.mp4", "song.mp3", "logo.png", "cat.gif"]
        .map(|name| video_file(&dir, name))
        .to_vec();
    for number in 1..=tries {
        let mut dice = Dice::new(number);
        let mut h = editing::editing(&dir);
        h.edit(E::AddFiles(files.clone()));
        h.imported();
        let mut done: Vec<String> = Vec::new();
        let first = h.controller.state.edit.project.timeline.clone();
        // Undone as far as it goes, it is as it was at first, unless its
        // files are gone or there was more to undo than is kept.
        let (mut whole, mut steps) = (true, 0);
        h.controller.state.edit.undo.clear();
        for _ in 0..120 {
            let action = anything(&mut dice, &h, &files);
            whole &= !matches!(action, E::RemoveAsset(_) | E::ClearUnused);
            done.push(format!("{action:?}"));
            h.edit(action);
            // Now and then what was asked for comes in, and time goes on.
            while let Some(event) = h.events.recv_timeout(Duration::ZERO) {
                h.controller.dispatch(Action::Service(event));
            }
            if h.controller.state.edit.playing && dice.one_in(2) {
                let sequence = h.controller.state.edit.project.timeline.length();
                h.position((dice.between(0.0, sequence) * 1e3) as u64);
            }
            h.player();
            h.layer_player();
            steps = steps.max(h.controller.state.edit.undo.len());
            if let Err(what) = makes_sense(&h) {
                let last = &done[done.len().saturating_sub(12)..];
                panic!(
                    "try {number}, after {} things: {what}\n{last:#?}",
                    done.len()
                );
            }
        }
        h.edit(E::Drop);
        h.edit(E::StopTyping);
        let last = h.controller.state.edit.project.timeline.clone();
        let mut back = 0;
        while h.edit(E::Undo) != Update::Nothing {
            back += 1;
            if let Err(what) = makes_sense(&h) {
                panic!("try {number}, undone {back} times: {what}\n{done:#?}");
            }
        }
        if whole && steps < MAX_UNDO {
            assert_eq!(
                h.controller.state.edit.project.timeline, first,
                "try {number}, undone {back} times\n{done:#?}"
            );
            for _ in 0..back {
                h.edit(E::Redo);
            }
            assert_eq!(
                h.controller.state.edit.project.timeline, last,
                "try {number}, done again\n{done:#?}"
            );
        }
    }
}

const LINKS: [&str; 6] = [
    "",
    "not a link",
    "https://www.twitch.tv/somebody",
    "https://www.youtube.com/watch?v=abc",
    "https://kick.com/somebody",
    "https://www.tiktok.com/@somebody/video/1",
];

/// What is usual while a live stream plays: its last moments are saved.
fn the_last_moments(dice: &mut Dice) -> Vec<Action> {
    let ms = |seconds: f64| Timecode::from_millis((seconds * 1e3) as u64);
    let told = |event| Action::Service(ServiceEvent::Playback(event));
    let now = dice.between(5.0, 20.0);
    let kept = TimeRange::new(Timecode::ZERO, ms(now + 1.0)).unwrap();
    vec![
        Action::SetMode(dice.of(&[AppMode::Clip, AppMode::Clip, AppMode::Studio])),
        told(PlaybackEvent::CacheRanges(vec![kept])),
        told(PlaybackEvent::Position(ms(now))),
        match dice.one_in(2) {
            true => Action::ClipLast("2s".into()),
            false => Action::SelectRecent(3),
        },
        match dice.one_in(3) {
            true => Action::SaveStudioClip,
            false => Action::SaveLiveClip,
        },
    ]
}

/// Something done on any page but Edit and Speaker View, or something their
/// player tells. With links mostly, or with files.
fn on_a_page(dice: &mut Dice, files: &[PathBuf], links: bool) -> Action {
    let ms = |seconds: f64| Timecode::from_millis((seconds.max(0.0) * 1e3) as u64);
    let share = |dice: &mut Dice| dice.between(-0.2, 1.2) as f32;
    let typed = [
        "",
        "0",
        "1:30",
        "2.5",
        "90s",
        "0:00:01.250",
        "9:99",
        "x",
        "٣",
    ];
    match dice.below(62) {
        0..=5 => Action::SetMode(dice.of(&[
            AppMode::Clip,
            AppMode::Download,
            AppMode::Record,
            AppMode::Studio,
            AppMode::Auto,
            AppMode::Edit,
            AppMode::Settings,
        ])),
        6..=8 if links => Action::UrlEdited(dice.of(&LINKS[2..]).into()),
        9..=13 if links => Action::ValidateUrl,
        6 | 7 => Action::OpenMedia(files[dice.below(files.len())].clone()),
        8 => Action::OpenDroppedFiles(vec![files[dice.below(files.len())].clone()]),
        9 | 10 => Action::UrlEdited(dice.of(&LINKS).into()),
        11..=13 => Action::ValidateUrl,
        14 => Action::ClearSource,
        15 => Action::RecordLink,
        16 => Action::GoToLive,
        17 => Action::StartDownload,
        18 | 19 => Action::DownloadBoxEdited {
            slot: dice.below(3),
            text: dice.of(&LINKS).into(),
        },
        20 => Action::StartBox(dice.below(3)),
        21 => Action::CancelBox(dice.below(3)),
        22 | 56 => Action::StartRecording,
        23 => match dice.one_in(2) {
            true => Action::StopRecording,
            false => Action::CancelRecording,
        },
        24 => Action::CancelOnlineOperation,
        25 => Action::ClearDownloads,
        26 => Action::SetStudioCrop {
            cam: dice.below(5),
            crop: StudioCrop::new(share(dice), share(dice), share(dice), share(dice)),
        },
        27 => Action::PlaceStudioBox {
            which: match dice.below(5) {
                0 => StudioBox::Gameplay,
                cam => StudioBox::Cam(cam),
            },
            place: Place {
                x: share(dice),
                y: share(dice),
                width: share(dice),
                height: share(dice),
            },
        },
        28 => Action::AddStudioCam,
        29 => Action::RemoveStudioCam(dice.below(5)),
        30 => Action::ArrangeStudio(dice.of(&[Arrangement::Top, Arrangement::Over])),
        31 => Action::SetStudioSourceAspect(dice.of(&[0.0, 0.56, 1.0, 1.78, f32::NAN])),
        32 => Action::StepStudioRange(dice.one_in(2)),
        33 => Action::SaveStudioClip,
        34 => Action::OutputNameEdited(dice.of(&["", "clip", "con", "a/b", "مقطع"]).into()),
        35 | 36 => Action::TogglePlay,
        37 => Action::SeekTo(ms(dice.time(20.0))),
        38 => Action::SeekBy(dice.pull()),
        39 => Action::SetVolume(share(dice)),
        40 => Action::SeekFraction(share(dice)),
        41 => match dice.one_in(3) {
            true => Action::LookAway,
            false => Action::LookAt {
                fraction: share(dice),
                dragging: dice.one_in(2),
            },
        },
        42 => Action::SetSelectionStartFraction(share(dice)),
        43 => Action::SetSelectionEndFraction(share(dice)),
        44 => match dice.one_in(2) {
            true => Action::MarkSelectionStart,
            false => Action::MarkSelectionEnd,
        },
        45 => Action::TypeSelectionStart(dice.of(&typed).into()),
        46 => Action::TypeSelectionEnd(dice.of(&typed).into()),
        47 => Action::NudgeSelectionStart(dice.pull()),
        48 => Action::NudgeSelectionEnd(dice.pull()),
        49 => match dice.below(4) {
            0 => Action::ShowSelectionStart,
            1 => Action::ShowSelectionEnd,
            2 => Action::ResetSelection,
            _ => Action::PlaySelection,
        },
        50 => Action::SelectRecent(dice.of(&[0, 1, 30, 90_000])),
        51 => Action::ClipLast(dice.of(&typed).into()),
        52 | 57 => Action::SaveLiveClip,
        53 => Action::StartClip,
        54 => match dice.below(8) {
            0 => Action::CancelClip,
            1 => Action::CancelLiveClip,
            2 => Action::CancelAutoEdit,
            3 => Action::WriteSubtitles,
            _ => Action::StartAutoEdit,
        },
        55 => Action::RetryPreview,
        _ => {
            let end = dice.time(20.0).max(1.0);
            Action::Service(ServiceEvent::Playback(match dice.below(9) {
                0..=2 => PlaybackEvent::Position(ms(dice.between(0.0, 20.0))),
                3 => PlaybackEvent::Duration(ms(end)),
                4 => PlaybackEvent::Paused(dice.one_in(2)),
                5 => PlaybackEvent::EndReached(dice.one_in(2)),
                6 => {
                    let start = dice.of(&[0.0, 0.0, end / 2.0]);
                    let kept = TimeRange::new(ms(start), ms(end + 1.0)).unwrap();
                    PlaybackEvent::CacheRanges(vec![kept])
                }
                7 if dice.one_in(3) => PlaybackEvent::CacheDumpFailed("nothing kept".into()),
                7 => PlaybackEvent::Paused(false),
                _ if dice.one_in(4) => PlaybackEvent::Failed("the stream ended".into()),
                _ => PlaybackEvent::Muted(dice.one_in(2)),
            }))
        }
    }
}

fn pages_make_sense(h: &Harness) -> Result<(), String> {
    let state = h.controller.state();
    let must = |holds: bool, what: String| match holds {
        true => Ok(()),
        false => Err(what),
    };
    let mut parked: Vec<AppMode> = state.parked.iter().map(|(page, _)| *page).collect();
    must(
        !parked.contains(&state.source_page),
        format!("{:?} is open and put away", state.source_page),
    )?;
    let count = parked.len();
    parked.dedup();
    must(parked.len() == count, format!("put away twice: {parked:?}"))?;
    let both = state.loaded_media().is_some() && matches!(state.remote, RemoteStatus::Ready(_));
    must(!both, "a file and a link are open".into())?;
    if let Some(range) = state.selection {
        must(range.start() < range.end(), format!("{range:?}"))?;
        if let Some(media) = state.loaded_media() {
            let length = media.duration;
            let within = length.is_none_or(|length| range.end() <= length);
            must(within, format!("{range:?} of {length:?}"))?;
        }
    }
    let volume = state.playback.volume;
    must((0.0..=1.0).contains(&volume), format!("volume {volume}"))?;
    let layout = &state.settings.studio_layout;
    let cams = layout.cams.len();
    must((1..=MAX_CAMS).contains(&cams), format!("{cams} webcams"))?;
    let within = |a: f32, length: f32| a >= -1e-3 && length > 0.0 && a + length <= 1.0 + 1e-3;
    let places = layout.cams.iter().map(|cam| cam.place);
    for place in places.chain([layout.gameplay]) {
        let inside = within(place.x, place.width) && within(place.y, place.height);
        must(inside, format!("{place:?} of {layout:?}"))?;
    }
    for crop in layout.cams.iter().map(|cam| cam.crop) {
        let inside = within(crop.x, crop.width) && within(crop.y, crop.height);
        must(inside, format!("{crop:?}"))?;
    }
    let saved = serde_json::to_string(&state.settings).map_err(|e| e.to_string())?;
    let read: crate::domain::settings::Settings =
        serde_json::from_str(&saved).map_err(|e| format!("settings: {e}"))?;
    let again = serde_json::to_string(&read).map_err(|e| e.to_string())?;
    must(again == saved, format!("settings saved as {saved}"))
}

#[test]
fn whatever_is_done_on_the_other_pages_leaves_them_working() {
    let tries = std::env::var("CLIPTERA_ANYTHING").ok();
    let tries: u64 = tries.map_or(40, |n| n.parse().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = ["a.mp4", "b.mkv", "song.mp3", "notes.txt"]
        .map(|name| video_file(&dir, name))
        .to_vec();
    for number in 1..=tries {
        let mut dice = Dice::new(number);
        let mut media = with_picture(bare_media("ignored", 20_000), 30);
        media.audio.push(AudioStream {
            index: 1,
            codec: Some("aac".into()),
            codec_long_name: None,
            sample_rate: Some(48_000),
            channels: Some(2),
            channel_layout: None,
            bit_rate: None,
        });
        let mut info = sample_info();
        info.duration = Some(Timecode::from_millis(20_000));
        if dice.one_in(2) {
            info.live_status = crate::domain::source::LiveStatus::IsLive;
            info.duration = None;
        }
        let mut backend = match dice.below(8) {
            0 => FakeBackend::hanging(),
            1 => FakeBackend::returning(Err(SourceError::TimedOut(20))),
            _ => FakeBackend::returning(Ok(info)),
        };
        // Of some streams the site keeps the last hour.
        let hour = Timecode::from_millis(3_600_000);
        backend.broadcast = dice.one_in(2).then_some(BroadcastInfo {
            id: 7,
            first: Timecode::ZERO,
            end: hour,
            live: Anchor {
                player: Timecode::from_millis(20_000),
                broadcast: hour,
            },
        });
        let mut h = Harness::build(
            ALL_TOOLS.to_vec(),
            Ok(media),
            Box::new(MemorySettingsStore::new()),
            Arc::new(backend),
            Ok(Box::new(FakePlayer::default())),
            Arc::new(match dice.one_in(3) {
                true => FakeRenderBackend::hanging(),
                false => FakeRenderBackend::finishing(dir.path().join("out.mp4")),
            }),
        );
        h.settle_tools(3);
        // Nothing of a test goes anywhere else.
        let folder = Some(dir.path().to_path_buf());
        h.controller.dispatch(Action::SetOutputDirectory(folder));
        let mut done: Vec<String> = Vec::new();
        for _ in 0..150 {
            let actions = match dice.one_in(15) {
                true => the_last_moments(&mut dice),
                false => vec![on_a_page(&mut dice, &files, number % 2 == 0)],
            };
            for action in actions {
                done.push(format!("{action:?}"));
                h.controller.dispatch(action);
            }
            let patience = Duration::from_millis(dice.of(&[0, 0, 0, 2]));
            while let Some(event) = h.events.recv_timeout(patience) {
                h.controller.dispatch(Action::Service(event));
            }
            if let Err(what) = pages_make_sense(&h) {
                let last = &done[done.len().saturating_sub(15)..];
                panic!("try {number}: {what}\n{last:#?}");
            }
        }
        // Whatever runs can be stopped, and nothing stays busy for ever.
        for stop in [
            Action::CancelRecording,
            Action::CancelLiveClip,
            Action::CancelOnlineOperation,
            Action::CancelBox(0),
            Action::CancelBox(1),
            Action::CancelBox(2),
            Action::CancelClip,
            Action::CancelAutoEdit,
        ] {
            h.controller.dispatch(stop);
        }
        let failed = PlaybackEvent::CacheDumpFailed("stopped".into());
        h.controller
            .dispatch(Action::Service(ServiceEvent::Playback(failed)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Some(busy) = h.controller.state().unfinished() {
            let why = busy.reason();
            let late = Instant::now() > deadline;
            assert!(!late, "try {number}: still busy with {why}\n{done:#?}");
            if let Some(event) = h.events.recv_timeout(Duration::from_millis(20)) {
                h.controller.dispatch(Action::Service(event));
            }
        }
        h.controller.shutdown();
    }
}
