//! Auto Edit on real FFmpeg: cuts pauses, keeps sound and picture together and
//! renders every layout.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use cliptera::domain::{
    AutoEditSettings, CaptionStyle, ClipLayout, CutMode, SubtitleLanguage, Word,
};
use cliptera::infrastructure::auto_edit::edit;
use cliptera::infrastructure::{output, speech};
use cliptera::services::auto_edit::{AutoEditReporter, AutoEditUpdate, EditRequest, Subtitles};
use cliptera::services::background::{Background, ServiceEvent};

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

/// 80 s in which every 4 s hold 2 s of tone and white picture, then 2 s of
/// near silence and black picture.
fn fixture(dir: &Path) -> PathBuf {
    // Awkward on purpose: paths must never be parsed as filter syntax.
    let path = dir.join("my stream, it's [live]; 1.mkv");
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("color=black:size=320x180:rate=20,drawbox=color=white:t=fill:enable='lt(mod(t,4),2)'")
        .args(["-f", "lavfi", "-i"])
        .arg("aevalsrc='sin(2*PI*440*t)*if(lt(mod(t,4),2),0.5,0.0005)':s=48000")
        .args(["-t", "80", "-c:v", "libx264", "-preset", "ultrafast"])
        .args(["-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    path
}

fn request(source: &Path, duration: f64, output: PathBuf) -> EditRequest {
    EditRequest {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
        source: source.into(),
        duration,
        resolution: Some((320, 180)),
        frame_rate: cliptera::domain::media::Rational::new(20, 1),
        has_audio: true,
        settings: AutoEditSettings {
            subtitles: false,
            normalize_audio: false,
            ..Default::default()
        },
        subtitles: Subtitles::Off,
        look: Default::default(),
        output,
    }
}

/// Seconds of sound below -45 dB, and seconds of black picture.
fn quiet_and_black(path: &Path) -> (f64, f64) {
    let run = Command::new("ffmpeg")
        .args(["-hide_banner", "-i"])
        .arg(path)
        .args(["-af", "silencedetect=n=-45dB:d=0.02"])
        .args(["-vf", "blackdetect=d=0.02:pix_th=0.1"])
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&run.stderr).into_owned();
    let sum = |key: &str| -> f64 {
        log.split(key)
            .skip(1)
            .filter_map(|rest| rest.split_whitespace().next()?.parse::<f64>().ok())
            .sum()
    };
    (sum("silence_duration: "), sum("black_duration:"))
}

#[test]
fn cuts_pauses_in_step_and_renders_every_layout() {
    if !available() {
        eprintln!("skipped: FFmpeg with libx264 is not on PATH");
        return;
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, _events) = Background::new(runtime.handle().clone());
    let report = AutoEditReporter::new(1, background.sink());
    let dir = tempfile::tempdir().unwrap();
    let source = fixture(dir.path());
    let probe = |path: &Path| {
        runtime
            .block_on(output::probe(Path::new("ffprobe"), path))
            .unwrap()
    };

    // 20 tones of 2 s, each with up to 0.15 s of pause kept on both sides.
    // More than one part, so the seams are covered too.
    let cut = runtime
        .block_on(edit(
            request(&source, 80.0, dir.path().join("out #live/cut.mp4")),
            &report,
        ))
        .unwrap();
    assert_eq!(cut.cuts, 20);
    assert!((cut.after - 46.0).abs() < 1.0, "{cut:?}");
    let media = probe(&cut.output);
    assert!((media.duration.unwrap().as_secs_f64() - cut.after).abs() < 1.0);
    assert_eq!(media.resolution(), Some((320, 180)));
    let (quiet, black) = quiet_and_black(&cut.output);
    // Sound and picture lost the same time.
    assert!((4.0..8.0).contains(&quiet), "{quiet}");
    assert!((quiet - black).abs() < 1.5, "{quiet} {black}");

    let words = ["Wait,", "what?", "{no}", "كيف", "حالكم"];
    let words: Vec<Word> = words
        .iter()
        .zip([0.2, 0.8, 1.2, 4.2, 4.8])
        .map(|(text, start)| Word {
            text: (*text).into(),
            start,
            end: start + 0.4,
        })
        .collect();
    // Every style, each layout twice.
    for (i, captions) in CaptionStyle::ALL.into_iter().enumerate() {
        let layout = ClipLayout::ALL[i % ClipLayout::ALL.len()];
        let mut request = request(
            &source,
            80.0,
            dir.path().join(format!("out/{captions:?}-{layout:?}.mp4")),
        );
        request.settings.layout = layout;
        request.settings.subtitles = true;
        request.settings.captions = captions;
        request.settings.normalize_audio = true;
        request.subtitles = Subtitles::Ready(words.clone());
        let result = runtime.block_on(edit(request, &report)).unwrap();
        assert_eq!(result.words, Some(5), "{captions:?} {layout:?}");
        let media = probe(&result.output);
        assert_eq!(media.resolution(), Some(layout.size(Some((320, 180)))));
        assert!(media.has_audio());
    }
}

fn frames(path: &Path) -> u32 {
    let run = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&run.stdout).into_owned();
    text.trim().trim_end_matches(',').parse().unwrap()
}

#[test]
fn cutting_by_time_keeps_every_frame_once_and_the_short_rest() {
    if !available() {
        eprintln!("skipped: FFmpeg with libx264 is not on PATH");
        return;
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, _events) = Background::new(runtime.handle().clone());
    let report = AutoEditReporter::new(1, background.sink());
    let dir = tempfile::tempdir().unwrap();
    let source = fixture(dir.path());
    // Awkward sources: no sound, sound that stops early, NTSC frame rate.
    let derive = |name: &str, args: &[&str]| {
        let path = dir.path().join(name);
        let run = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&source)
            .args(args)
            .arg(&path)
            .output()
            .unwrap();
        assert!(run.status.success(), "{name}");
        path
    };
    let silent = derive("silent.mp4", &["-an", "-c:v", "copy"]);
    let short = derive("short.mp4", &["-af", "atrim=end=10", "-c:v", "copy"]);
    let ntsc = derive("ntsc.mp4", &["-r", "30000/1001", "-preset", "ultrafast"]);
    for (source, rate, has_audio, every, lengths) in [
        (&source, (20, 1), true, 25, vec![25.0, 25.0, 25.0, 5.0]),
        (&source, (20, 1), true, 40, vec![40.0, 40.0]),
        (&silent, (20, 1), false, 60, vec![60.0, 20.0]),
        (&short, (20, 1), true, 30, vec![30.0, 30.0, 20.0]),
        (&ntsc, (30_000, 1_001), true, 33, vec![33.0, 33.0, 14.0]),
    ] {
        // Windows names can't hold `?`.
        let folder = if cfg!(windows) {
            "o #1 &a=b%20 ＂x＂/shorts #2_parts"
        } else {
            "o #1 ?a=b%20 ＂x＂/shorts #2_parts"
        };
        let mut request = request(source, 80.0, dir.path().join(folder));
        request.settings.cut = CutMode::ByTime;
        request.settings.part_seconds = every;
        request.frame_rate = cliptera::domain::media::Rational::new(rate.0, rate.1);
        request.has_audio = has_audio;
        if has_audio {
            request.settings.captions = CaptionStyle::Clean;
            request.subtitles = Subtitles::Ready(vec![Word {
                text: "edge".into(),
                start: 24.8,
                end: 25.3,
            }]);
        }
        let result = runtime.block_on(edit(request, &report)).unwrap();
        assert_eq!(result.cuts, lengths.len(), "{source:?}");
        let mut files: Vec<_> = std::fs::read_dir(&result.output)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        assert_eq!(files.len(), lengths.len(), "{files:?}");
        for (file, length) in files.iter().zip(&lengths) {
            let media = runtime
                .block_on(output::probe(Path::new("ffprobe"), file))
                .unwrap();
            let seconds = media.duration.unwrap().as_secs_f64();
            assert!((seconds - length).abs() < 0.15, "{file:?} {seconds}");
            assert_eq!(media.has_audio(), has_audio);
        }
        let parts: u32 = files.iter().map(|f| frames(f)).sum();
        assert_eq!(parts, frames(source), "{source:?}");
    }
}

/// Downloads about 2 GB with a suitable graphics card, 240 MB without. Run
/// with `CLIPTERA_TOOLS_DIR` (an empty folder) and `CLIPTERA_SPEECH_SAMPLE` (a
/// video with Arabic speech) set:
/// `cargo test --test auto_edit_integration -- --ignored`
#[test]
#[ignore = "downloads the speech model; needs a sample video"]
fn installs_speech_and_subtitles_a_video() {
    assert!(std::env::var_os("CLIPTERA_TOOLS_DIR").is_some());
    let source = PathBuf::from(std::env::var_os("CLIPTERA_SPEECH_SAMPLE").unwrap());
    speech::install(&speech::Setup {
        progress: &|phase, share| eprintln!("{phase} {share:?}"),
        stop: &AtomicBool::new(false),
    })
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, events) = Background::new(runtime.handle().clone());
    let report = AutoEditReporter::new(1, background.sink());
    let media = runtime
        .block_on(output::probe(Path::new("ffprobe"), &source))
        .unwrap();
    let out = std::env::var_os("CLIPTERA_UI_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| source.parent().unwrap().to_path_buf());
    let language = SubtitleLanguage::Auto;
    let mut request = request(
        &source,
        media.duration.unwrap().as_secs_f64(),
        out.join(format!("{language:?}.mp4")),
    );
    request.resolution = media.resolution();
    request.settings.captions = CaptionStyle::Clean;
    request.settings.language = language;
    request.subtitles = Subtitles::Transcribe(speech::locate().unwrap());
    let started = std::time::Instant::now();
    let result = runtime.block_on(edit(request, &report)).unwrap();
    eprintln!("{language:?} in {:?}: {result:?}", started.elapsed());
    assert!(result.words.unwrap() > 5);
    while let Some(event) = events.recv_timeout(std::time::Duration::from_millis(100)) {
        eprintln!("{event:?}");
    }
}

/// The real words of a video, pasted: every one is shown, each at the time it
/// is said. Uses the speech tools set up in the app (installs nothing); set
/// `CLIPTERA_SPEECH_SAMPLE` to a video and `CLIPTERA_REAL_WORDS` to a file of
/// the words it says:
/// `cargo test --test auto_edit_integration -- --ignored real_words`
#[test]
#[ignore = "needs the speech tools set up and a video with its words"]
fn real_words_are_shown_each_at_the_time_it_is_said() {
    let source = PathBuf::from(std::env::var_os("CLIPTERA_SPEECH_SAMPLE").unwrap());
    let words = std::env::var_os("CLIPTERA_REAL_WORDS").unwrap();
    let pasted = std::fs::read_to_string(words).unwrap();
    // As the app does: without what a lyrics page adds.
    let title = source.file_stem().unwrap().to_string_lossy().into_owned();
    let sung = cliptera::domain::lyrics::sung(&pasted, cliptera::domain::lyrics::artist(&title));
    eprintln!("Left out: {:?}", sung.left_out);
    let text = sung.text;
    let tools = speech::locate().expect("subtitles set up in the app");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, events) = Background::new(runtime.handle().clone());
    let report = AutoEditReporter::new(1, background.sink());
    let media = runtime
        .block_on(output::probe(Path::new("ffprobe"), &source))
        .unwrap();
    let duration = media.duration.unwrap().as_secs_f64();
    let out = std::env::var_os("CLIPTERA_UI_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| source.parent().unwrap().to_path_buf());
    let mut request = request(&source, duration, out.join("real-words.mp4"));
    request.resolution = media.resolution();
    request.settings.subtitles = true;
    request.settings.cut = CutMode::Whole;
    request.settings.captions = match std::env::var("CLIPTERA_CAPTION_STYLE").as_deref() {
        Ok("karaoke") => CaptionStyle::Karaoke,
        Ok("bold") => CaptionStyle::Bold,
        Ok("pop") => CaptionStyle::Pop,
        Ok("word") => CaptionStyle::Word,
        Ok("neon") => CaptionStyle::Neon,
        _ => CaptionStyle::Clean,
    };
    request.subtitles = Subtitles::Fit {
        tools,
        text: text.clone(),
    };
    let result = runtime.block_on(edit(request, &report)).unwrap();
    let mut heard = None;
    while let Some(event) = events.recv_timeout(std::time::Duration::from_millis(100)) {
        if let ServiceEvent::AutoEdit(event) = event {
            if let AutoEditUpdate::Transcribed(transcript) = event.update {
                heard = Some(transcript.words);
            }
        }
    }
    let heard = heard.expect("the video was heard");
    let real = cliptera::domain::correction::timed(&heard, &text, (0.0, duration));
    let say = |words: &[Word]| {
        for word in words {
            eprintln!(
                "{:7.2} {:7.2}  {}",
                word.start,
                word.end,
                word.text.trim_end()
            );
        }
    };
    eprintln!("Heard:");
    say(&heard);
    eprintln!("Shown ({} heard as written):", real.found);
    say(&real.words);
    let pasted = text.split_whitespace().count();
    assert_eq!(real.words.len(), pasted);
    assert_eq!(result.words, Some(pasted));
    for (word, typed) in real.words.iter().zip(text.split_whitespace()) {
        assert_eq!(word.text.trim_end(), typed);
    }
}
