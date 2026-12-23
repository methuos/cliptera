//! How well Speaker View does on recordings somebody wrote down: who spoke
//! when, when each camera started and who it films. It prints numbers for
//! docs/speaker-view.md and judges nothing, so it is ignored unless asked.
//!
//! - `CLIPTERA_DIRECTOR_MODELS`: the folder with the installed models.
//! - `CLIPTERA_DIRECTOR_CAMERAS`: the files, separated by `;`, the one with
//!   the sound first.
//! - `CLIPTERA_DIRECTOR_TRUTH`: a text file. `start A 4.37` is when the
//!   camera numbered by its letter starts, in seconds of the first one;
//!   `films B Sara` who it shows alone; `12.5 14.2 Sara` that they speak;
//!   `face A 13.2 0.83 0.45 Sara` whose face is at that place of camera A's
//!   picture 13.2 seconds into its file.
//! - `CLIPTERA_DIRECTOR_REEL`: where a video of it goes, if one is wanted.
//! - `CLIPTERA_DIRECTOR_KEPT`: a folder to keep the analysis in; the next time
//!   only people and shots are decided again.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cliptera::domain::director::{
    Analysis, DirectorSettings, FaceTrack, Project, Rhythm, Shot, View, Why,
};
use cliptera::infrastructure::director::Director;
use cliptera::services::background::{Background, ServiceEvent, ServiceEvents};
use cliptera::services::director::{
    AnalyzeRequest, DirectorService, DirectorUpdate, RenderRequest, Tools,
};

const STEP: f64 = 0.01;

#[derive(Default)]
struct Truth {
    starts: BTreeMap<usize, f64>,
    films: BTreeMap<usize, String>,
    said: Vec<(f64, f64, String)>,
    /// Camera, its own time, a place in its picture, and whose face is there.
    faces: Vec<(usize, f64, (f32, f32), String)>,
}

impl Truth {
    fn read(text: &str) -> Self {
        let mut truth = Self::default();
        let camera = |letter: &str| usize::from(letter.as_bytes()[0] - b'A');
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words[..] {
                ["start", letter, at] => {
                    truth.starts.insert(camera(letter), at.parse().unwrap());
                }
                ["films", letter, who] => {
                    truth.films.insert(camera(letter), who.into());
                }
                ["face", letter, at, x, y, who] => truth.faces.push((
                    camera(letter),
                    at.parse().unwrap(),
                    (x.parse().unwrap(), y.parse().unwrap()),
                    who.into(),
                )),
                [from, to, who] => {
                    let said = (from.parse().unwrap(), to.parse().unwrap(), who.into());
                    truth.said.push(said);
                }
                _ => panic!("{line}"),
            }
        }
        truth
    }

    fn names(&self) -> Vec<&str> {
        let mut names: Vec<_> = self.said.iter().map(|s| s.2.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        names
    }
}

fn next(service: &mut DirectorService, events: &ServiceEvents) -> DirectorUpdate {
    loop {
        match events.recv_timeout(Duration::from_secs(1800)) {
            Some(ServiceEvent::Director(event)) if service.admit(&event) => return event.update,
            Some(_) => {}
            None => panic!("nothing came"),
        }
    }
}

/// Missed, wrongly heard and confused time, and all of it, in steps; steps
/// nearer than `collar` to where someone starts or stops don't count.
fn diarization(
    truth: &[Vec<bool>],
    heard: &[Vec<bool>],
    edges: &[f64],
    collar: f64,
) -> (usize, usize, usize, usize) {
    let steps = truth[0].len();
    let counts: Vec<bool> = (0..steps)
        .map(|at| {
            let time = at as f64 * STEP;
            let near = edges.partition_point(|e| *e < time - collar);
            collar == 0.0 || edges.get(near).is_none_or(|e| *e > time + collar)
        })
        .collect();
    let mut both = vec![vec![0usize; heard.len()]; truth.len()];
    for (row, said) in both.iter_mut().zip(truth) {
        for (cell, voice) in row.iter_mut().zip(heard) {
            *cell = (0..steps)
                .filter(|at| counts[*at] && said[*at] && voice[*at])
                .count();
        }
    }
    // The best way to call each voice by one name.
    fn best(both: &[Vec<usize>], used: &mut Vec<bool>) -> usize {
        let Some((row, rest)) = both.split_first() else {
            return 0;
        };
        let mut most = best(rest, used);
        for voice in 0..row.len() {
            if !used[voice] {
                used[voice] = true;
                most = most.max(row[voice] + best(rest, used));
                used[voice] = false;
            }
        }
        most
    }
    let right = best(&both, &mut vec![false; heard.len()]);
    let (mut missed, mut wrong, mut matched, mut all) = (0, 0, 0, 0);
    for at in (0..steps).filter(|at| counts[*at]) {
        let said = truth.iter().filter(|t| t[at]).count();
        let told = heard.iter().filter(|h| h[at]).count();
        missed += said.saturating_sub(told);
        wrong += told.saturating_sub(said);
        matched += said.min(told);
        all += said;
    }
    (missed, wrong, matched - right, all)
}

/// Whose each face track is: whoever most labels on it say. None without any.
fn owners(truth: &Truth, analysis: &Analysis) -> Vec<Vec<Option<String>>> {
    let seen = analysis.seen.iter().enumerate();
    seen.map(|(camera, seen)| {
        let of_track = |track: &FaceTrack| {
            let mut votes: BTreeMap<&str, usize> = BTreeMap::new();
            for (_, at, (x, y), who) in truth.faces.iter().filter(|f| f.0 == camera) {
                let Some(area) = track.at(*at).map(|look| look.area) else {
                    continue;
                };
                let (cx, cy) = area.center();
                let near = (cx - x).abs() < area.width / 2.0 && (cy - y).abs() < area.height / 2.0;
                if near {
                    *votes.entry(who).or_default() += 1;
                }
            }
            let most = votes.into_iter().max_by_key(|(_, count)| *count);
            most.map(|(who, _)| who.to_owned())
        };
        seen.faces.iter().map(of_track).collect()
    })
    .collect()
}

/// The name of the one who speaks with each voice.
fn voice_names<'a>(said: &[Vec<bool>], heard: &[Vec<bool>], names: &[&'a str]) -> Vec<&'a str> {
    let common = |a: &Vec<bool>, b: &Vec<bool>| a.iter().zip(b).filter(|(a, b)| **a && **b).count();
    let of_voice = |voice: &Vec<bool>| {
        let most = (0..names.len()).max_by_key(|n| common(&said[*n], voice));
        most.map_or("nobody", |n| names[n])
    };
    heard.iter().map(of_voice).collect()
}

/// How much of the time that a face was given to a voice it is its own.
fn linked(
    project: &Project,
    analysis: &Analysis,
    owners: &[Vec<Option<String>>],
    said: &[Vec<bool>],
    heard: &[Vec<bool>],
    names: &[&str],
) {
    if owners.iter().flatten().all(Option::is_none) {
        return;
    }
    let voices = voice_names(said, heard, names);
    let (mut all_right, mut all) = (0.0, 0.0);
    // The same for the links that aren't strong enough to be acted on.
    let (mut weak_right, mut weak) = (0.0, 0.0);
    for speaker in &analysis.cast.speakers {
        let voice = speaker.voice;
        let (mut right, mut wrong) = (0.0, 0.0);
        for link in &speaker.faces {
            let long = analysis.seen[link.camera].faces[link.track].looks.len() as f64 * 0.2;
            let Some(name) = &owners[link.camera][link.track] else {
                continue;
            };
            let own = *name == voices[voice];
            if !own {
                println!("  wrong: {link:?} is {name}, not {}", voices[voice]);
            }
            match (link.holds(), own) {
                (true, true) => right += long,
                (true, false) => wrong += long,
                (false, own) => {
                    weak += long;
                    weak_right += if own { long } else { 0.0 };
                }
            }
        }
        all_right += right;
        all += right + wrong;
        println!(
            "voice {voice} ({}): the faces it is linked to are its own for {right:.0} of {:.0} s",
            voices[voice],
            right + wrong,
        );
    }
    println!(
        "faces linked to a voice: right for {:.1} % of {all:.0} s; only possibly: {:.1} % of {weak:.0} s",
        100.0 * all_right / f64::max(all, 0.1),
        100.0 * weak_right / f64::max(weak, 0.1),
    );
    let measures = &project.measures;
    println!(
        "{} speakers, {} other people, {} faces seen briefly; separation {:.3?}, speaking {:.3?}, \
         association {:.3?}, coverage {:.3?}",
        analysis.cast.speakers.len(),
        analysis.cast.onlookers.len(),
        analysis.cast.brief.len(),
        measures.separation,
        measures.speaking,
        measures.association,
        measures.coverage,
    );
    for heard in &measures.speakers {
        println!("  {heard:.3?}");
    }
    let doubts = |why| {
        let own = measures.doubts.iter().filter(|d| d.why == why);
        own.map(|d| d.end - d.start).sum::<f64>()
    };
    let whys = [Why::Unsure, Why::Unseen, Why::Lost, Why::NoCamera];
    println!(
        "  uncertain: {} stretches, in seconds {:.1?}",
        measures.doubts.len(),
        whys.map(|why| (why, doubts(why)))
    );
}

/// What a rhythm makes of the recording, and what is seen while exactly one
/// person speaks.
fn rhythm_of(
    project: &Project,
    settings: &DirectorSettings,
    owners: &[Vec<Option<String>>],
    said: &[Vec<bool>],
    names: &[&str],
) {
    let shots = &project.shots;
    let mut lengths: Vec<f64> = shots.iter().map(Shot::length).collect();
    lengths.sort_by(f64::total_cmp);
    let mean = lengths.iter().sum::<f64>() / lengths.len().max(1) as f64;
    let facts = project.facts().unwrap();
    let own_cut = |shot: &Shot| {
        let camera = &project.cameras[shot.camera];
        let cuts = facts.seen[shot.camera].cuts.iter();
        let mut cuts = cuts.map(|cut| camera.clock.project(*cut));
        cuts.any(|cut| (cut - shot.start).abs() < 0.06)
    };
    let given = shots.iter().skip(1).filter(|shot| own_cut(shot)).count();
    let same = |pair: &[Shot]| (pair[0].camera, &pair[0].view) == (pair[1].camera, &pair[1].view);
    println!(
        "{:?}: {} shots, {given} of the {} changes at the recording's own cuts, {} between equal views; \
         mean {mean:.2} s, median {:.2}, shortest {:.2}, under 2 s: {}",
        settings.rhythm,
        shots.len(),
        shots.len().saturating_sub(1),
        shots.windows(2).filter(|pair| same(pair)).count(),
        lengths[lengths.len() / 2],
        lengths[0],
        lengths.iter().filter(|length| **length < 2.0).count()
    );
    let mut whys = BTreeMap::new();
    for shot in shots {
        *whys.entry(format!("{:?}", shot.why)).or_insert(0.0) += shot.length();
    }
    println!("   why, in seconds: {whys:.0?}");
    println!("   {:?}", project.summary());
    let odd = |shot: &Shot| shot.length() < 1.3 || shot.why == Why::Kept;
    for (n, shot) in shots.iter().enumerate().filter(|(_, s)| odd(s)) {
        println!(
            "   short or kept: {n} {:.2} to {:.2} {:?} {:?}, at a cut: {}",
            shot.start,
            shot.end,
            shot.view,
            shot.why,
            own_cut(shot)
        );
    }
    if owners.iter().flatten().all(Option::is_none) {
        return;
    }
    let (mut right, mut both, mut whole, mut wrong, mut all) = (0, 0, 0, 0, 0);
    for step in (0..said[0].len()).step_by(10) {
        let at = step as f64 * STEP;
        let mut speaking = (0..names.len()).filter(|n| said[*n][step]);
        let (Some(who), None) = (speaking.next(), speaking.next()) else {
            continue;
        };
        let there = |camera: usize, at: f64| {
            let own = project.cameras[camera].clock.camera(at);
            let faces = facts.seen[camera].faces.iter().zip(&owners[camera]);
            let here = faces.filter_map(move |(face, name)| Some((face.at(own)?.area, name)));
            here.collect::<Vec<_>>()
        };
        let is_who = |name: &Option<String>| name.as_deref() == Some(names[who]);
        let usable = (0..project.cameras.len()).filter(|c| project.cameras[*c].synced.usable());
        if !usable
            .clone()
            .any(|c| there(c, at).iter().any(|f| is_who(f.1)))
        {
            continue;
        }
        let Some(shot) = project.shot_at(at) else {
            continue;
        };
        all += 1;
        if shot.view == View::Whole {
            whole += 1;
            continue;
        }
        // Whose faces those shown are, by the labels and not by what was found.
        let shown: Vec<_> = there(shot.camera, at)
            .into_iter()
            .filter(|(area, _)| {
                let mut people = shot.view.people().iter();
                people.any(|person| {
                    let look = project.look(shot.camera, *person, at);
                    look.is_some_and(|look| look.area.shared(area) > 0.6)
                })
            })
            .map(|(_, name)| name)
            .collect();
        match shown.iter().filter(|name| is_who(name)).count() {
            0 => wrong += 1,
            _ if shown.len() > 1 => both += 1,
            _ => right += 1,
        }
    }
    let share = |n: i32| 100.0 * f64::from(n) / f64::from(all.max(1));
    println!(
        "   while one person speaks and is seen ({:.0} s): them {:.1} %, them and another {:.1} %, \
         the whole scene {:.1} %, somebody else {:.1} %",
        f64::from(all) / 10.0,
        share(right),
        share(both),
        share(whole),
        share(wrong)
    );
}

#[test]
#[ignore = "needs recordings and what is true of them"]
fn how_well_it_does() {
    let set = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let cameras = std::env::var("CLIPTERA_DIRECTOR_CAMERAS").expect("cameras");
    let truth = std::fs::read_to_string(set("CLIPTERA_DIRECTOR_TRUTH").expect("truth")).unwrap();
    let truth = Truth::read(&truth);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (background, events) = Background::new(runtime.handle().clone());
    let backend = Director::in_folders(
        set("CLIPTERA_DIRECTOR_MODELS"),
        set("CLIPTERA_DIRECTOR_KEPT"),
    );
    let mut service = DirectorService::new(Arc::new(backend), background);
    let tools = Tools {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
    };
    let mut project = Project::default();
    for path in cameras.split(';') {
        service.inspect(tools.clone(), path.into());
        match next(&mut service, &events) {
            DirectorUpdate::Inspected { camera, .. } => project.add(*camera.unwrap()),
            other => panic!("{other:?}"),
        };
    }
    let settings = DirectorSettings::default();
    let length = project.length();
    let filmed: f64 = project.cameras.iter().map(|c| c.duration).sum();
    service.recall(project.cameras.clone());
    let known = match next(&mut service, &events) {
        DirectorUpdate::Recalled(known) => known,
        other => panic!("{other:?}"),
    };
    if let Some(known) = known {
        project = known.0;
        project.recast();
        project.direct(&settings);
    } else {
        let begun = Instant::now();
        service.analyze(AnalyzeRequest {
            tools: tools.clone(),
            cameras: project.cameras.clone(),
            master: 0,
            people: 0,
        });
        let found = loop {
            match next(&mut service, &events) {
                DirectorUpdate::Analyzed(found) => break found.unwrap(),
                DirectorUpdate::Progress {
                    stage,
                    fraction: share,
                } => {
                    if share.is_none_or(|share| share == 0.0 || share == 1.0) {
                        let at = begun.elapsed().as_secs_f64();
                        println!(
                            "{at:.1} s: {stage:?} {}",
                            share.map_or("begins".into(), |s| format!("{:.0} %", s * 100.0))
                        );
                    }
                }
                other => panic!("{other:?}"),
            }
        };
        let took = begun.elapsed().as_secs_f64();
        println!(
            "analysis: {took:.1} s for {length:.1} s ({} cameras, {filmed:.0} s of pictures): \
             {:.2}x of real time",
            project.cameras.len(),
            took / length
        );
        let synced = found.synced.clone();
        project.analyzed(synced, Analysis::from(*found), &settings);
        service.keep(project.clone(), settings);
    }
    for (at, camera) in project.cameras.iter().enumerate().skip(1) {
        let (clock, synced, sure) = (camera.clock, camera.synced, camera.sync_sure);
        let off = truth
            .starts
            .get(&at)
            .map(|start| (clock.start - start) * 1000.0);
        println!(
            "sync: camera {} starts at {:.3} s, {synced:?}, sure {sure:.2}, off by {} ms, pace {:.6}",
            at + 1,
            clock.start,
            off.map_or("?".into(), |off| format!("{off:.1}")),
            clock.pace
        );
    }
    let analysis = project.analysis.clone().unwrap();

    let names = truth.names();
    let steps = (length / STEP) as usize;
    let paint = |spans: &mut dyn Iterator<Item = (f64, f64)>| {
        let mut row = vec![false; steps];
        for (from, to) in spans {
            let (from, to) = ((from / STEP) as usize, (to / STEP) as usize);
            row[from.min(steps)..to.min(steps)].fill(true);
        }
        row
    };
    let said: Vec<Vec<bool>> = names
        .iter()
        .map(|name| {
            let own = truth.said.iter().filter(|s| s.2 == *name);
            paint(&mut own.map(|s| (s.0, s.1)))
        })
        .collect();
    let voices = analysis
        .turns
        .iter()
        .map(|t| t.voice + 1)
        .max()
        .unwrap_or(0);
    let heard: Vec<Vec<bool>> = (0..voices)
        .map(|voice| {
            let own = analysis.turns.iter().filter(|t| t.voice == voice);
            paint(&mut own.map(|t| (t.start, t.end)))
        })
        .collect();
    println!("voices: {voices} heard, {} speak", names.len());
    for (voice, row) in heard.iter().enumerate() {
        let with = said.iter().zip(&names).map(|(said, name)| {
            let both = said.iter().zip(row).filter(|(a, b)| **a && **b).count();
            format!("{name} {:.0} s", both as f64 * STEP)
        });
        println!("voice {voice}: {}", with.collect::<Vec<_>>().join(", "));
    }
    let mut edges: Vec<f64> = truth.said.iter().flat_map(|s| [s.0, s.1]).collect();
    edges.sort_by(f64::total_cmp);
    if !said.is_empty() {
        for collar in [0.0, 0.25] {
            let (missed, wrong, confused, all) = diarization(&said, &heard, &edges, collar);
            let share = |n: usize| 100.0 * n as f64 / all.max(1) as f64;
            println!(
                "diarization error, collar {collar} s: {:.1} % (missed {:.1}, wrongly heard {:.1}, confused {:.1})",
                share(missed + wrong + confused),
                share(missed),
                share(wrong),
                share(confused)
            );
        }
    }

    // Does a face seem to speak when its own person does, and only then?
    for (camera, films) in &truth.films {
        let Some(who) = names.iter().position(|n| n == films) else {
            continue;
        };
        let clock = project.cameras[*camera].clock;
        let (mut speaks, mut silent) = (Vec::new(), Vec::new());
        let faces = &analysis.seen[*camera].faces;
        for look in faces.iter().flat_map(|f| &f.looks) {
            let at = (clock.project(look.at) / STEP) as usize;
            let others = (0..names.len()).any(|n| n != who && said[n].get(at) == Some(&true));
            match said[who].get(at) {
                Some(true) if !others => speaks.push(look.speaks),
                Some(false) => silent.push(look.speaks),
                _ => {}
            }
        }
        for (track, face) in faces.iter().enumerate() {
            let with = heard.iter().enumerate().filter_map(|(voice, row)| {
                let looks = face.looks.iter().filter(|look| {
                    let at = (clock.project(look.at) / STEP) as usize;
                    row.get(at) == Some(&true)
                });
                let all: Vec<f32> = looks.map(|look| look.speaks).collect();
                let mean = all.iter().sum::<f32>() / all.len().max(1) as f32;
                let long = all.len() as f64 * 0.2;
                (long > 1.0).then(|| format!("{mean:.2} for {long:.0} s of voice {voice}"))
            });
            println!(
                "  face {track}, {:.0} to {:.0} s at {:.2} {:.2}: {}",
                clock.project(face.start()),
                clock.project(face.end()),
                face.usual().center().0,
                face.usual().center().1,
                with.collect::<Vec<_>>().join(", ")
            );
        }
        let told = |all: &[f32]| all.iter().filter(|s| **s > 0.5).count() as f64;
        let mean = |all: &[f32]| all.iter().sum::<f32>() / all.len().max(1) as f32;
        let hits = told(&speaks);
        println!(
            "camera {} films {films}: {} faces, {} looks; while speaking {:.2}, else {:.2}; \
             precision {:.2}, recall {:.2}",
            camera + 1,
            faces.len(),
            speaks.len() + silent.len(),
            mean(&speaks),
            mean(&silent),
            hits / (hits + told(&silent)).max(1.0),
            hits / speaks.len().max(1) as f64
        );
    }

    for speaker in &analysis.cast.speakers {
        let alike = |said: &Vec<bool>| {
            let both = said.iter().zip(&heard[speaker.voice]);
            both.filter(|(a, b)| **a && **b).count()
        };
        let name = (0..names.len()).max_by_key(|n| alike(&said[*n]));
        let mut on: Vec<usize> = speaker.faces.iter().map(|f| f.camera + 1).collect();
        on.dedup();
        println!(
            "speaker {}: voice {} ({}), seen on cameras {on:?}",
            speaker.id,
            speaker.voice,
            name.map_or("nobody", |n| names[n]),
        );
    }
    let unheard = analysis.cast.onlookers.len();
    println!("people seen but not heard: {unheard}");

    // While exactly one person speaks: is it their camera?
    // Where their face is found at all, it could have been shown.
    let (mut right, mut whole, mut wrong, mut alone) = (0, 0, 0, 0);
    let mut unseen = 0;
    for at in (0..steps).step_by(10) {
        let mut speaking = (0..names.len()).filter(|n| said[*n][at]);
        let (Some(who), None) = (speaking.next(), speaking.next()) else {
            continue;
        };
        let Some(shot) = project.shot_at(at as f64 * STEP) else {
            continue;
        };
        let own = truth.films.iter().find(|(_, name)| **name == names[who]);
        let found = own.is_some_and(|(camera, _)| {
            let at = project.cameras[*camera].clock.camera(at as f64 * STEP);
            let usable = project.cameras[*camera].synced.usable();
            let mut faces = analysis.seen[*camera].faces.iter();
            usable && faces.any(|face| face.at(at).is_some())
        });
        if !found {
            unseen += 1;
            continue;
        }
        alone += 1;
        match truth.films.get(&shot.camera) {
            Some(name) if name == names[who] => right += 1,
            Some(_) if shot.view != View::Whole => wrong += 1,
            _ => whole += 1,
        }
    }
    if !truth.films.is_empty() {
        let share = |n: i32| 100.0 * f64::from(n) / f64::from(alone.max(1));
        println!(
            "of {:.0} s in which one person speaks, their face is found on their camera for {:.0} s; \
             then it shows their camera {:.1} %, a wide or undecided picture {:.1} %, someone else {:.1} %",
            f64::from(alone + unseen) / 10.0,
            f64::from(alone) / 10.0,
            share(right),
            share(whole),
            share(wrong)
        );
    }
    let owners = owners(&truth, &analysis);
    linked(&project, &analysis, &owners, &said, &heard, &names);
    for rhythm in Rhythm::ALL {
        let settings = DirectorSettings { rhythm, ..settings };
        project.by_hand = false;
        project.direct(&settings);
        rhythm_of(&project, &settings, &owners, &said, &names);
    }
    project.direct(&settings);

    if let Some(output) = set("CLIPTERA_DIRECTOR_REEL") {
        project.range = Some((0.0, length.min(60.0)));
        let begun = Instant::now();
        service.render(RenderRequest {
            tools,
            project: project.clone(),
            settings,
            output,
        });
        let saved = loop {
            match next(&mut service, &events) {
                DirectorUpdate::Rendered(saved) => break saved.unwrap(),
                DirectorUpdate::Rendering { .. } => {}
                other => panic!("{other:?}"),
            }
        };
        let took = begun.elapsed().as_secs_f64();
        println!(
            "video: {took:.1} s for {:.1} s, {}",
            length.min(60.0),
            saved.display()
        );
    }
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for line in status.lines().filter(|l| l.starts_with("VmHWM")) {
        println!(
            "memory of Cliptera at most: {}",
            line.trim_start_matches("VmHWM:").trim()
        );
    }
}
