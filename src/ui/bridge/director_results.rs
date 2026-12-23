//! What Speaker View found, in the words of its panels: who is heard and who
//! is seen, how sure that is, and the shots in numbers.

use slint::SharedString;

use super::director::{called, tone, unnamed, who};
use super::edit::clock;
use crate::domain::director::cast::UNSURE;
use crate::domain::director::measures::linked;
use crate::domain::director::{
    Composed, Coverage, DirectorSettings, Level, Measures, Project, Restless, Shot, Sighting, View,
    Why,
};
use crate::ui::generated as ui;
use crate::ui::i18n::{self, Translate};

pub(super) fn level(value: Option<f32>) -> (ui::DirectorLevel, SharedString) {
    let (level, word) = match Level::of(value) {
        Level::High => (ui::DirectorLevel::High, "High"),
        Level::Moderate => (ui::DirectorLevel::Moderate, "Moderate"),
        Level::Low => (ui::DirectorLevel::Low, "Low"),
        Level::Unresolved => (ui::DirectorLevel::Unresolved, "Unresolved"),
    };
    (level, word.tr())
}

fn percent(share: f32) -> String {
    format!("{:.0}%", share.clamp(0.0, 1.0) * 100.0)
}

fn number(value: Option<f32>) -> SharedString {
    value.map_or("–".into(), |value| format!("{value:.2}").into())
}

pub(super) fn fact(label: &str, value: impl Into<SharedString>) -> ui::DirectorFactView {
    ui::DirectorFactView {
        label: label.tr(),
        value: value.into(),
    }
}

/// Speakers, people seen, cameras and shots.
pub(super) fn counts(project: &Project) -> Vec<ui::DirectorFactView> {
    let Some(cast) = project.cast() else {
        return Vec::new();
    };
    let count =
        |n: usize, one: &str, many: &str| fact(if n == 1 { one } else { many }, format!("{n}"));
    vec![
        count(cast.speakers.len(), "speaker", "speakers"),
        count(cast.detected(), "detected person", "detected people"),
        count(project.cameras.len(), "camera", "cameras"),
        count(project.shots.len(), "shot", "shots"),
    ]
}

fn seen(sighting: &Sighting) -> String {
    match sighting.tracks {
        0 => "never seen".tr().into(),
        _ => i18n::translate(&format!("seen for {}", clock(sighting.seen))),
    }
}

fn detection(sighting: &Sighting) -> String {
    let shown = |value: Option<f32>| number(value).to_string();
    i18n::translate(&format!(
        "Face detection {} · tracking {}",
        shown(sighting.detection),
        shown(sighting.tracking)
    ))
}

/// Everyone who is heard. `shown`: who is in the selected shot.
pub(super) fn speakers(project: &Project, shown: &[u32]) -> Vec<ui::DirectorSpeakerView> {
    let Some(cast) = project.cast() else {
        return Vec::new();
    };
    let all: f64 = project.measures.speakers.iter().map(|s| s.spoken).sum();
    let views = project.measures.speakers.iter().map(|heard| {
        let id = heard.id;
        let share = percent((heard.spoken / all.max(1e-6)) as f32);
        let long = clock(heard.spoken);
        let detail = match heard.turns {
            1 => format!("Speaks once, {long} · {share} of all speech"),
            count => format!("Speaks {count} times, {long} · {share} of all speech"),
        };
        let (voice, voice_word) = level(heard.separation);
        let (mut matched, mut match_word) = level(heard.association);
        let coverage = &heard.coverage;
        let known = coverage.share().unwrap_or(0.0);
        let speaker = cast.speaker(id);
        let any = |sure: bool| {
            let mut links = speaker.iter().flat_map(|s| &s.faces);
            links.any(|link| !sure || link.holds())
        };
        let face = match (any(true), any(false)) {
            (true, _) => format!(
                "Their face is known for {} of what they say",
                percent(known)
            ),
            (false, true) => "A face might be theirs, but it isn't sure enough to be framed".into(),
            (false, false) => "No face was matched to this voice".into(),
        };
        if !any(false) {
            (matched, match_word) = (ui::DirectorLevel::Unresolved, "No face".tr());
        }
        let numbers = i18n::translate(&format!(
            "Voice separation {} · match {}",
            number(heard.separation),
            number(heard.association)
        ));
        ui::DirectorSpeakerView {
            id: id as i32,
            name: cast.name(id).unwrap_or_default().into(),
            placeholder: unnamed(cast, id),
            tone: tone(project, id),
            detail: i18n::tr(detail),
            voice,
            voice_word,
            r#match: matched,
            match_word,
            face: i18n::tr(face),
            asks: known < 0.5,
            numbers: format!("{numbers}\n{}", detection(&heard.sighting)).into(),
            shown: shown.contains(&id),
        }
    });
    views.collect()
}

/// Everyone who is only seen.
pub(super) fn onlookers(project: &Project, shown: &[u32]) -> Vec<ui::DirectorOnlookerView> {
    let Some(cast) = project.cast() else {
        return Vec::new();
    };
    let views = cast.onlookers.iter().map(|onlooker| {
        let watched = project.measures.watched(onlooker.id);
        let sighting = watched.map(|w| w.sighting).unwrap_or_default();
        let detail = format!("{} · {}", "Not heard speaking".tr(), seen(&sighting));
        ui::DirectorOnlookerView {
            id: onlooker.id as i32,
            name: onlooker.name.clone().unwrap_or_default().into(),
            placeholder: unnamed(cast, onlooker.id),
            tone: tone(project, onlooker.id),
            detail: detail.into(),
            numbers: detection(&sighting).into(),
            shown: shown.contains(&onlooker.id),
        }
    });
    views.collect()
}

/// Faces that were seen too briefly to list each.
pub(super) fn brief(project: &Project) -> SharedString {
    match project.cast().map_or(0, |cast| cast.brief.len()) {
        0 => SharedString::new(),
        1 => "One more face was seen only for a moment".tr(),
        count => i18n::tr(format!("{count} more faces were seen only for a moment")),
    }
}

/// How sure it is, one thing after the other, each with what it means.
pub(super) fn measures(project: &Project) -> Vec<ui::DirectorMeasureView> {
    let Measures {
        separation,
        speaking,
        association,
        coverage,
        ..
    } = &project.measures;
    let measure = |label: &str, value: Option<f32>, about: &str| {
        let (level, word) = level(value);
        ui::DirectorMeasureView {
            label: label.tr(),
            level,
            word: if value.is_some() {
                word
            } else {
                "Nothing to go by".tr()
            },
            number: number(value),
            value: value.unwrap_or(-1.0),
            about: about.tr(),
        }
    };
    let mut all = vec![
        measure(
            "Voice separation",
            *separation,
            "How clearly the voices could be told apart, by their sound alone. It says nothing about faces.",
        ),
        measure(
            "Speaking-face detection",
            *speaking,
            "How clearly the mouths in the picture could be told to speak or not, while someone was heard. Zero is a coin toss.",
        ),
        measure(
            "Voice-to-face association",
            *association,
            "How strong the evidence is that the faces given to the speakers are theirs. Short shots give little evidence, so it can be low although every face is right.",
        ),
    ];
    let mut covered = measure(
        "Association coverage",
        coverage.share(),
        "For how much of all speech the speaker's face is known well enough to be framed. For the rest nobody is picked out.",
    );
    if let Some(share) = coverage.share() {
        covered.number = percent(share).into();
    }
    all.push(covered);
    if project.cameras.len() > 1 {
        let cameras = project.cameras.iter().enumerate();
        let others = cameras.filter(|(at, _)| *at != project.master);
        let least = others.map(|(_, camera)| camera.sync_sure).reduce(f32::min);
        all.push(measure(
            "Cameras in time",
            least,
            "How well the sound of the camera that fits least fits the master sound.",
        ));
    }
    all
}

/// For how many speakers a face is known.
pub(super) fn matched(project: &Project) -> (SharedString, ui::DirectorLevel) {
    let Some(cast) = project.cast() else {
        return Default::default();
    };
    let (found, all) = (linked(cast), cast.speakers.len());
    if all == 0 {
        return ("No speech was heard".tr(), ui::DirectorLevel::Unresolved);
    }
    let coverage: &Coverage = &project.measures.coverage;
    let text = i18n::tr(format!("Faces known for {found} of {all} speakers"));
    let value = coverage.share().filter(|_| found > 0);
    let (mut level, _) = level(value);
    if found < all {
        level = ui::DirectorLevel::Low;
    }
    (text, level)
}

/// What is left to be checked by the user.
pub(super) fn uncertain(project: &Project) -> SharedString {
    let (mut count, mut long) = (0, 0.0);
    for doubt in project.doubts() {
        count += 1;
        long += doubt.end - doubt.start;
    }
    match count {
        0 => SharedString::new(),
        1 => i18n::tr(format!("One uncertain part, {}", clock(long))),
        count => i18n::tr(format!("{count} uncertain parts, {} in all", clock(long))),
    }
}

/// All shots, in numbers, and a warning if there are too many short ones.
pub(super) fn shots(project: &Project) -> (Vec<ui::DirectorFactView>, SharedString) {
    let all = project.summary();
    if all.shots == 0 {
        return Default::default();
    }
    let seconds = |value: f64| i18n::tr(format!("{value:.1} s"));
    let count = |n: usize| SharedString::from(n.to_string());
    let changes = all.shots - 1;
    let mut facts = vec![
        fact("Average length", seconds(all.average)),
        fact("Median length", seconds(all.median)),
        fact("Shortest", seconds(all.shortest)),
        fact("Changes a minute", format!("{:.1}", all.per_minute)),
        fact("Shorter than 2 s", count(all.short)),
        fact("Whole scene", count(all.whole)),
        fact("Several people", count(all.groups)),
        fact(
            "At the recording's own cuts",
            i18n::tr(format!("{} of {changes} changes", all.own_cuts)),
        ),
    ];
    if project.cameras.len() > 1 {
        facts.push(fact("Changes of camera", count(all.cameras)));
    }
    let warning = match all.restless {
        None => SharedString::new(),
        Some(Restless::Recording) => {
            "Many shots are short because the recording itself is cut that often. A calmer rhythm changes little about it.".tr()
        }
        Some(Restless::Director) => "Many shots are short. Try a calmer rhythm.".tr(),
    };
    (facts, warning)
}

pub(super) fn reason(project: &Project, shot: &Shot) -> String {
    match shot.why {
        Why::Speaks => format!("{} speaks", who(project, &shot.view)),
        Why::TakesOver => format!("{} starts to speak", who(project, &shot.view)),
        Why::Together => "Several speak at once, or answer each other quickly".into(),
        Why::Quiet => "Nobody speaks, so the picture stays calm".into(),
        Why::Kept => {
            "The picture stays: others speak here, but too briefly to change it for them".into()
        }
        Why::OwnCut => format!(
            "The recording itself cuts to another picture here, still of {}",
            who(project, &shot.view)
        ),
        Why::Unseen => "No face could be matched to the voice heard here".into(),
        Why::Lost => "The face of who speaks isn't in the picture here".into(),
        Why::Unsure => {
            "It isn't sure enough whose face goes with the voice, so nobody is picked out".into()
        }
        Why::NoCamera => {
            "Only a camera that can't be used here shows who speaks, so nobody is picked out".into()
        }
        Why::NotFollowed => "Speaker detection is off, so the whole scene is shown".into(),
        Why::ByHand => "Chosen by you".into(),
    }
}

/// What the user should look at in a shot.
pub(super) fn warning(shot: &Shot) -> SharedString {
    let nobody = matches!(
        shot.why,
        Why::Unseen | Why::Lost | Why::Unsure | Why::NoCamera
    );
    if nobody && shot.view == View::Whole {
        return "The whole scene is shown to be safe. Pick someone under Shows if you know better."
            .tr();
    }
    match shot.view {
        View::Whole => SharedString::new(),
        _ if nobody || shot.sure < UNSURE => {
            "It isn't sure that who is shown is who speaks. Check it in the preview.".tr()
        }
        _ => SharedString::new(),
    }
}

/// What of a camera's picture is in the video, in its own pixels.
pub(super) fn crop(composed: &Composed, size: (u32, u32), at: f64) -> SharedString {
    if composed.blurred {
        return "The whole picture, with blurred edges".tr();
    }
    match &composed.panes[..] {
        [pane] => {
            let area = crate::domain::director::area_at(&pane.keys, at);
            let pixels = |share: f32, all: u32| (share * all as f32).round() as i32;
            format!(
                "{} × {} px, x {}, y {}",
                pixels(area.width, size.0),
                pixels(area.height, size.1),
                pixels(area.x, size.0),
                pixels(area.y, size.1)
            )
            .into()
        }
        _ => "Two pictures, one for each".tr(),
    }
}

/// How a shot begins.
pub(super) fn transition(project: &Project, shot: &Shot) -> SharedString {
    if shot.start <= 0.0 {
        return "Start of the recording".tr();
    }
    let facts = project.facts();
    let own = facts.is_some_and(|facts| facts.cuts_at(shot.camera, shot.start));
    let before = project
        .shots
        .iter()
        .rev()
        .find(|s| s.end <= shot.start + 1e-6);
    match before {
        _ if shot.glide => "Glide".tr(),
        Some(before) if before.camera != shot.camera => "Cut to another camera".tr(),
        _ if own => "A cut of the recording itself".tr(),
        _ => "A plain cut".tr(),
    }
}

/// What is made, as the export does it.
pub(super) fn output(project: &Project, settings: &DirectorSettings) -> Vec<ui::DirectorFactView> {
    if project.cameras.is_empty() {
        return Vec::new();
    }
    let (width, height) = settings.shape.size(settings.short);
    let rate = (project.rate(settings).as_f64() * 100.0).round() / 100.0;
    let (from, to) = project.span();
    let shots = project.shots.iter();
    let inside = shots.filter(|s| s.end > from && s.start < to).count();
    vec![
        fact(
            "Picture",
            format!("{width} × {height} ({})", settings.shape.label()),
        ),
        fact("Frame rate", format!("{rate} fps")),
        fact("Length", clock(to - from)),
        fact("Shots", inside.to_string()),
        fact("Format", "MP4 · H.264 · AAC"),
    ]
}

/// The properties of a shot that can't be typed.
pub(super) fn shot_facts(
    project: &Project,
    shot: &Shot,
    composed: Option<&Composed>,
) -> Vec<ui::DirectorFactView> {
    let camera = project.cameras.get(shot.camera);
    let mut facts = vec![
        fact("Length", i18n::tr(format!("{:.1} s", shot.length()))),
        fact("Shows", who(project, &shot.view)),
    ];
    if project.cameras.len() > 1 {
        facts.push(fact("Camera", format!("{}", shot.camera + 1)));
    }
    let crop = composed
        .zip(camera)
        .map(|(c, camera)| crop(c, camera.size, shot.start));
    facts.push(fact("Crop", crop.unwrap_or_default()));
    facts.push(fact("Begins with", transition(project, shot)));
    facts
}

/// For the pointer that rests on a shot of the timeline.
pub(super) fn about(project: &Project, shot: &Shot) -> SharedString {
    let camera = match project.cameras.len() > 1 {
        true => format!(" · {}", i18n::tr(format!("Camera {}", shot.camera + 1))),
        false => String::new(),
    };
    let (_, word) = level(Some(shot.sure));
    format!(
        "{}{camera} · {} – {}\n{}\n{}",
        who(project, &shot.view),
        clock(shot.start),
        clock(shot.end),
        i18n::tr(reason(project, shot)),
        i18n::tr(format!("Confidence: {word}"))
    )
    .into()
}

/// Everyone a face can be said to be: nobody who speaks, or a speaker.
pub(super) fn owners(project: &Project) -> Vec<SharedString> {
    let speakers = project.cast().into_iter().flat_map(|cast| &cast.speakers);
    let names = speakers.map(|speaker| called(project, speaker.id).into());
    std::iter::once("No speaker".tr()).chain(names).collect()
}
