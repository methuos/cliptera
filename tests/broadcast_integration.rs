//! Parts of a broadcast that is still live, cut to the frame, from stand-ins
//! for how Twitch, Kick and YouTube keep one. Every frame has its number
//! drawn in it.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cliptera::domain::{source::SourceUrl, BroadcastInfo, TimeRange, Timecode, VideoQuality};
use cliptera::infrastructure::ytdlp::{export_cached, Shape, YtDlpBackend};
use cliptera::services::background::Background;
use cliptera::services::operation::{CachedCut, Operation, OperationControl};
use cliptera::services::source::{BroadcastClipRequest, OnlineSourceBackend, SourceError};

const RATE: u32 = 30;

/// Some FFmpeg builds (such as Fedora's `ffmpeg-free`) leave libx264 out.
fn tools() -> bool {
    let there = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"));
    assert!(
        there || std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none(),
        "FFmpeg with libx264 is required"
    );
    there
}

fn ffmpeg(args: &[&str]) {
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
}

/// `seconds` of video whose frames count from `first`, as ten black or white
/// bars, and a tone.
fn picture(first: u32) -> String {
    format!(
        "color=black:s=320x64:r={RATE},format=yuv420p,\
         geq=lum='if(mod(floor((N+{first})/pow(2,floor(X/32))),2),235,16)':cb=128:cr=128"
    )
}

/// The numbers of a file's frames.
fn numbers(file: &Path) -> Vec<u32> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(["-fps_mode", "passthrough", "-vf", "scale=320:64"])
        .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .output()
        .unwrap();
    assert!(!out.stdout.is_empty(), "no frames");
    out.stdout
        .as_chunks::<{ 320 * 64 }>()
        .0
        .iter()
        .map(|frame| {
            (0..10)
                .filter(|bit| frame[320 * 32 + bit * 32 + 16] > 128)
                .map(|bit| 1 << bit)
                .sum()
        })
        .collect()
}

/// One piece a second in `dir`, their times from `offset` on.
fn pieces(dir: &Path, name: &str, first: u32, seconds: u32, offset: &str) {
    let gop = RATE.to_string();
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &picture(first),
        "-f",
        "lavfi",
        "-i",
        "sine=440:sample_rate=48000",
        "-t",
        &seconds.to_string(),
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        &gop,
        "-keyint_min",
        &gop,
        "-sc_threshold",
        "0",
        "-c:a",
        "aac",
        "-output_ts_offset",
        offset,
        "-f",
        "hls",
        "-hls_time",
        "1",
        "-hls_list_size",
        "0",
        "-hls_segment_filename",
        dir.join(format!("{name}%d.ts")).to_str().unwrap(),
        dir.join(format!("{name}.m3u8")).to_str().unwrap(),
    ]);
}

type Answer = Box<dyn Fn(&str) -> Option<(String, Vec<u8>)> + Send + Sync>;

/// Serves what `answer` gives: extra headers and a body.
fn serve(answer: Answer) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let answer = answer.clone();
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut request = Vec::new();
                let mut buffer = [0; 2048];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buffer[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&request).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                let head = match answer(path) {
                    Some((headers, body)) => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\n\
                             Connection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(&body);
                        return;
                    }
                    None => {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                };
                let _ = stream.write_all(head.as_bytes());
            });
        }
    });
    address
}

/// A yt-dlp that answers `json` to everything.
fn tool(dir: &Path, json: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("yt-dlp");
    std::fs::write(&path, format!("#!/bin/sh\ncat <<'JSON'\n{json}\nJSON\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

struct Site {
    dir: tempfile::TempDir,
    runtime: tokio::runtime::Runtime,
    backend: YtDlpBackend,
    link: &'static str,
    tool: PathBuf,
    /// Pieces there are by now.
    sent: Arc<AtomicU64>,
    /// A piece that can't be had.
    broken: Arc<AtomicU64>,
    /// The oldest YouTube still gives.
    oldest: Arc<AtomicU64>,
}

impl Site {
    fn find(&self) -> Result<BroadcastInfo, SourceError> {
        self.runtime.block_on(self.backend.find_broadcast(
            &self.tool,
            &SourceUrl::parse(self.link).unwrap(),
            VideoQuality::Best,
        ))
    }

    fn clip(&self, id: u64, from: f64, to: f64, vertical: bool) -> Result<PathBuf, SourceError> {
        let (background, _events) = Background::new(self.runtime.handle().clone());
        let (_stop, control) = OperationControl::new(Operation::Live(1), background.sink());
        self.runtime.block_on(self.backend.clip_broadcast(
            id,
            BroadcastClipRequest {
                range: TimeRange::new(at(from), at(to)).unwrap(),
                output: self.dir.path().join("out").join("clip.mp4"),
                vertical,
                ffmpeg: "ffmpeg".into(),
                ffprobe: "ffprobe".into(),
            },
            control,
        ))
    }

    /// Cuts that part and checks every frame of it.
    fn check(&self, id: u64, from: f64, to: f64) {
        let saved = self
            .clip(id, from, to, false)
            .unwrap_or_else(|e| panic!("{from} to {to}: {e}"));
        let got = numbers(&saved);
        assert_eq!(got, within(from, to), "{from} to {to}");
    }
}

/// The frames from the first that starts in that part to the last.
fn within(from: f64, to: f64) -> Vec<u32> {
    (0..1024)
        .filter(|n| {
            let time = f64::from(*n) / f64::from(RATE);
            time >= from - 0.000_5 && time < to - 0.001_5
        })
        .collect()
}

fn at(seconds: f64) -> Timecode {
    Timecode::from_secs_f64(seconds).unwrap()
}

/// Twitch's and, with `joined`, Kick's after the streamer's connection
/// dropped at 12 s: timestamps begin anew there.
fn listed(joined: bool, sent: u64) -> Site {
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    if joined {
        pieces(&media, "a", 0, 12, "72");
        pieces(&media, "b", 12 * RATE, 12, "72");
    } else {
        pieces(&media, "a", 0, 24, "62.033");
    }
    let (count, broken) = (
        Arc::new(AtomicU64::new(sent)),
        Arc::new(AtomicU64::new(999)),
    );
    let (shown, missing) = (count.clone(), broken.clone());
    let address = serve(Box::new(move |path| {
        let name = path.trim_start_matches('/');
        if name != "list.m3u8" {
            let gone = format!("a{}.ts", missing.load(Ordering::Relaxed));
            return (name != gone)
                .then(|| std::fs::read(media.join(name)).ok())?
                .map(|bytes| (String::new(), bytes));
        }
        let mut text = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:EVENT\n".to_owned();
        for n in 0..shown.load(Ordering::Relaxed) {
            if joined && n == 12 {
                text.push_str("#EXT-X-DISCONTINUITY\n");
            }
            let piece = match joined && n >= 12 {
                true => format!("b{}.ts", n - 12),
                false => format!("a{n}.ts"),
            };
            text.push_str(&format!("#EXTINF:1.000,\n{piece}\n"));
        }
        Some((String::new(), text.into_bytes()))
    }));
    let video = format!(
        r#"{{"live_status":"is_live","url":"{address}/list.m3u8","vcodec":"h264","acodec":"aac","http_headers":{{}}}}"#
    );
    let json = match joined {
        true => format!(r#"{{"_type":"playlist","entries":[{video}]}}"#),
        false => video,
    };
    Site {
        runtime: tokio::runtime::Runtime::new().unwrap(),
        backend: YtDlpBackend::default(),
        link: if joined {
            "https://kick.com/teststreamer"
        } else {
            "https://www.twitch.tv/teststreamer"
        },
        tool: tool(dir.path(), &json),
        dir,
        sent: count,
        broken,
        oldest: Arc::default(),
    }
}

/// YouTube's, which gives its pieces by their number from `first` on.
fn numbered(first: u64, sent: u64) -> Site {
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    let gop = RATE.to_string();
    for (kind, source, codec) in [
        (
            "video",
            picture(0),
            ["-c:v", "libx264", "-preset", "ultrafast"],
        ),
        (
            "audio",
            "sine=440:sample_rate=48000".to_owned(),
            ["-c:a", "aac", "-b:a", "128k"],
        ),
    ] {
        let mut args = vec!["-f", "lavfi", "-i", &source, "-t", "24"];
        args.extend(codec);
        if kind == "video" {
            args.extend(["-g", &gop, "-keyint_min", &gop, "-sc_threshold", "0"]);
        }
        let init = format!("{kind}.mp4");
        let names = media.join(format!("{kind}%d.m4s"));
        let list = media.join(format!("{kind}.m3u8"));
        args.extend(["-f", "hls", "-hls_segment_type", "fmp4"]);
        args.extend(["-hls_fmp4_init_filename", &init]);
        args.extend(["-hls_time", "1", "-hls_list_size", "0"]);
        args.extend(["-hls_segment_filename", names.to_str().unwrap()]);
        args.push(list.to_str().unwrap());
        ffmpeg(&args);
    }
    let (count, broken) = (
        Arc::new(AtomicU64::new(sent)),
        Arc::new(AtomicU64::new(999)),
    );
    let (shown, missing) = (count.clone(), broken.clone());
    let oldest = Arc::new(AtomicU64::new(first));
    let first = oldest.clone();
    let address = serve(Box::new(move |path| {
        let first = first.load(Ordering::Relaxed);
        let kind = match path.starts_with("/audio") {
            true => "audio",
            false => "video",
        };
        let newest = shown.load(Ordering::Relaxed) - 1;
        let number = match path.split_once("&sq=") {
            Some((_, number)) => number.parse().ok()?,
            None => newest,
        };
        if number < first || number > newest || number == missing.load(Ordering::Relaxed) {
            return None;
        }
        // Each is whole by itself.
        let mut piece = std::fs::read(media.join(format!("{kind}.mp4"))).ok()?;
        piece.extend(std::fs::read(media.join(format!("{kind}{number}.m4s"))).ok()?);
        Some((format!("X-Sequence-Num: {number}\r\n"), piece))
    }));
    let json = format!(
        r#"{{"live_status":"is_live","requested_formats":[
            {{"url":"{address}/video?x=1","vcodec":"avc1.4d","acodec":"none"}},
            {{"url":"{address}/audio?x=1","vcodec":"none","acodec":"mp4a.40.2"}}]}}"#
    );
    Site {
        runtime: tokio::runtime::Runtime::new().unwrap(),
        backend: YtDlpBackend::default(),
        link: "https://www.youtube.com/watch?v=abcdefghijk",
        tool: tool(dir.path(), &json),
        dir,
        sent: count,
        broken,
        oldest,
    }
}

#[test]
fn a_twitch_broadcast_is_cut_to_the_frame_from_its_very_start() {
    if !tools() {
        return;
    }
    let site = listed(false, 20);
    let info = site.find().unwrap();
    assert_eq!(info.first, Timecode::ZERO);
    assert_eq!(info.end, at(20.0));
    // The live preview's clock: its timestamps, which are the recording's.
    let shown = info.live.broadcast_at(at(62.033 + 1.4 + 5.0));
    let off = shown.as_secs_f64() - 5.0;
    assert!((-0.05..1.45).contains(&off), "{shown}");
    site.check(info.id, 0.0, 2.5);
    site.check(info.id, 7.37, 11.12);
    site.check(info.id, 13.0, 13.4);
}

#[test]
fn a_kick_broadcast_goes_on_after_the_connection_dropped() {
    if !tools() {
        return;
    }
    let site = listed(true, 24);
    let info = site.find().unwrap();
    assert_eq!((info.first, info.end), (Timecode::ZERO, at(24.0)));
    site.check(info.id, 10.4, 11.9);
    site.check(info.id, 10.43, 14.61);
    site.check(info.id, 15.25, 18.0);
}

#[test]
fn a_youtube_broadcast_is_found_as_far_back_as_it_is_given() {
    if !tools() {
        return;
    }
    let whole = numbered(0, 22);
    let info = whole.find().unwrap();
    assert_eq!((info.first, info.end), (Timecode::ZERO, at(22.0)));
    whole.check(info.id, 0.0, 1.0);
    whole.check(info.id, 8.21, 12.96);
    let later = whole
        .runtime
        .block_on(whole.backend.refresh_broadcast(info.id));
    assert_eq!(later.unwrap().end, at(22.0));
    whole.sent.store(24, Ordering::Relaxed);
    let later = whole
        .runtime
        .block_on(whole.backend.refresh_broadcast(info.id));
    assert_eq!(later.unwrap().end, at(24.0));
}

#[test]
fn what_youtube_drops_meanwhile_is_left_out() {
    if !tools() {
        return;
    }
    let site = numbered(6, 22);
    let info = site.find().unwrap();
    let first = info.first.as_secs_f64();
    assert!((6.0..8.0).contains(&first), "{first}");
    // New pieces come as the oldest go.
    site.oldest.store(10, Ordering::Relaxed);
    site.sent.store(23, Ordering::Relaxed);
    let later = site
        .runtime
        .block_on(site.backend.refresh_broadcast(info.id));
    let first = later.unwrap().first.as_secs_f64();
    assert!((10.0..14.0).contains(&first), "{first}");
    site.oldest.store(12, Ordering::Relaxed);
    site.sent.store(24, Ordering::Relaxed);
    let watched = site
        .runtime
        .block_on(site.backend.watch_broadcast(info.id, at(15.5)));
    assert_eq!(watched.unwrap().1.broadcast, at(15.0));
    site.check(info.id, 15.25, 18.5);
}

#[test]
fn the_end_of_a_clip_is_waited_for_until_the_site_keeps_it() {
    if !tools() {
        return;
    }
    let site = listed(false, 10);
    let info = site.find().unwrap();
    let sent = site.sent.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2_500));
        sent.store(14, Ordering::Relaxed);
    });
    site.check(info.id, 8.5, 12.25);
}

#[test]
fn a_clip_of_a_broadcast_can_be_vertical() {
    if !tools() {
        return;
    }
    let site = listed(false, 10);
    let info = site.find().unwrap();
    let saved = site.clip(info.id, 3.0, 5.0, true).unwrap();
    let size = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v", "-show_entries"])
        .args(["stream=width,height,nb_frames", "-of", "csv=p=0"])
        .arg(saved)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&size.stdout).trim(), "1080,1920,60");
}

#[test]
fn a_clip_with_a_hole_is_never_saved() {
    if !tools() {
        return;
    }
    for site in [listed(false, 20), numbered(0, 20)] {
        let info = site.find().unwrap();
        site.broken.store(9, Ordering::Relaxed);
        let error = site.clip(info.id, 7.5, 11.5, false).unwrap_err();
        assert!(error.to_string().contains("couldn't be had"), "{error}");
        let left = std::fs::read_dir(site.dir.path().join("out"))
            .unwrap()
            .count();
        assert_eq!(left, 0);
    }
}

/// Where a site keeps nothing, the clip comes from the player's own copy.
#[test]
fn footage_copied_from_the_player_is_cut_to_the_frame() {
    if !tools() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("copy.mkv");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &picture(0),
        "-f",
        "lavfi",
        "-i",
        "sine=440:sample_rate=48000",
        "-t",
        "10",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-c:a",
        "aac",
        copy.to_str().unwrap(),
    ]);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, _events) = Background::new(runtime.handle().clone());
    for (from, to) in [(3.37, 5.12), (0.0, 1.0), (7.25, 9.0)] {
        let part = TimeRange::new(at(from), at(to)).unwrap();
        let (_stop, mut control) = OperationControl::new(Operation::Live(1), background.sink());
        control.expected_duration = Some(part.duration());
        let copied = TimeRange::new(Timecode::ZERO, at(10.0)).unwrap();
        control.cut = CachedCut::new(copied, part);
        let saved = runtime
            .block_on(export_cached(
                Path::new("ffmpeg"),
                Path::new("ffprobe"),
                copy.clone(),
                dir.path().join("clip.mp4"),
                Shape::Exact,
                &control,
            ))
            .unwrap();
        assert_eq!(numbers(&saved), within(from, to), "{from} to {to}");
    }
}

#[test]
fn a_playlist_of_the_newest_pieces_only_is_not_a_broadcast() {
    let dir = tempfile::tempdir().unwrap();
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let address = serve(Box::new(move |_| {
        *count.lock().unwrap() += 1;
        let text = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:812\n#EXTINF:2.0,\na.ts\n";
        Some((String::new(), text.into()))
    }));
    let tool = tool(
        dir.path(),
        &format!(r#"{{"live_status":"is_live","url":"{address}/live.m3u8"}}"#),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let found = runtime.block_on(YtDlpBackend::default().find_broadcast(
        &tool,
        &SourceUrl::parse("https://www.twitch.tv/teststreamer").unwrap(),
        VideoQuality::Best,
    ));
    assert!(found.is_err(), "{found:?}");
    assert_eq!(*asked.lock().unwrap(), 1);
}
