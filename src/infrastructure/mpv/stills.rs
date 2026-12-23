//! Small pictures along a video, for the Clip Range: a player of their own that
//! never plays, goes where it is asked to and hands over what is there.
//!
//! The video stays open and its decoder ready, so a picture takes a seek and
//! what has to be decoded for it, not a program started for each.

use super::*;
use crate::services::thumbnails::{Footage, Online, Thumbnail, ThumbnailReader};

/// The longer side of a picture, twice as large as it is shown: sharp on a
/// dense screen, and good enough to stand in for the preview while it is on
/// its way.
pub(super) const LARGEST: (i64, i64) = (320, 320);

/// Decoder threads: a quarter of the processor, so that the window and the
/// preview keep the rest. Twice as many are only 10 to 40 % faster.
pub(super) fn threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    (cores / 4).clamp(1, 4)
}

/// The picture of the seek to `target` is there: hands it to `sink`.
pub(super) fn take(core: &Core, frames: &Frames, target: &Target, sink: &EventSink) {
    // Asked for, not awaited: the first picture of a file may be there before
    // its size is reported.
    for (name, side) in [
        (c"dwidth", &frames.video_width),
        (c"dheight", &frames.video_height),
    ] {
        if let Some(size) = core.number(name) {
            side.store(size as i64, Ordering::Relaxed);
        }
    }
    let at = core.number(c"time-pos").unwrap_or(0.0).max(0.0);
    let at = Timecode::from_secs_f64(at).unwrap_or_default();
    let (sink, ticket) = (sink.clone(), target.ticket);
    *lock(&frames.capture) = Some(Box::new(move |frame| {
        sink.send_now(ServiceEvent::Thumbnail(Thumbnail { ticket, at, frame }));
    }));
    frames.wake();
}

/// There will be no picture for `target`.
pub(super) fn fail(target: &Target, sink: &EventSink) {
    sink.send_now(ServiceEvent::Thumbnail(Thumbnail {
        ticket: target.ticket,
        at: Timecode::ZERO,
        frame: None,
    }));
}

pub struct MpvStills {
    events: EventSink,
    hardware: bool,
    near: MpvPlayer,
    /// Of an outline: where its very frames come from, and the player that
    /// takes them once one is wanted. It reads that if it has `far_open`.
    online: Option<Online>,
    far: Option<MpvPlayer>,
    far_open: bool,
}

impl MpvStills {
    /// Pictures and failures are reported to `events`.
    pub fn new(events: EventSink) -> Result<Self, PlaybackError> {
        Ok(Self {
            near: Self::player(&events)?,
            events,
            hardware: false,
            online: None,
            far: None,
            far_open: false,
        })
    }

    fn player(events: &EventSink) -> Result<MpvPlayer, PlaybackError> {
        let mut player = MpvPlayer::start(events.clone(), None, Role::Stills)?;
        // Only what is asked for is drawn.
        player.hide_picture(true, true);
        Ok(player)
    }

    fn far(&mut self, online: &Online) -> Result<&MpvPlayer, PlaybackError> {
        let far = match &mut self.far {
            Some(far) => far,
            none => {
                let mut far = Self::player(&self.events)?;
                far.set_hardware_decoding(self.hardware);
                none.insert(far)
            }
        };
        if !self.far_open {
            far.load_small(online)?;
            self.far_open = true;
        }
        Ok(far)
    }
}

impl ThumbnailReader for MpvStills {
    fn open(&mut self, footage: &Footage) -> Result<(), PlaybackError> {
        let online = match footage {
            Footage::Outline { online, .. } => Some(online.clone()),
            _ => None,
        };
        if online.is_none() || self.online != online {
            self.far_open = false;
            if let Some(far) = &mut self.far {
                far.stop()?;
            }
        }
        self.online = online;
        match footage {
            Footage::File(path) | Footage::Outline { file: path, .. } => self.near.load(path),
            Footage::Online(online) => self.near.load_small(online),
        }
    }

    fn take(&mut self, at: Timecode, exact: bool, ticket: u64) -> Result<(), PlaybackError> {
        match self.online.clone().filter(|_| exact) {
            Some(online) => self.far(&online)?.seek_to(at, exact, false, ticket),
            None => self.near.seek_to(at, exact, false, ticket),
        }
    }

    fn set_hardware_decoding(&mut self, on: bool) {
        self.hardware = on;
        for player in std::iter::once(&mut self.near).chain(&mut self.far) {
            player.set_hardware_decoding(on);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc;

    use super::super::files_fixture::FileServer;
    use super::*;
    use crate::services::background::{Background, ServiceEvents};
    use crate::services::playback::{Pieces, PreviewMedia};
    use crate::services::source::CopyReady;

    /// 12 s at 25 frames a second with a keyframe every 4 s. Each frame has
    /// its number written on it, in bars: white is a one, the first bar the
    /// lowest. `false` without the tools for it.
    fn numbered(path: &Path, sound: bool) -> bool {
        let required = std::env::var("CLIPTERA_REQUIRE_MPV").is_ok_and(|v| v == "1");
        let bars = "geq=lum='if(mod(floor(N/pow(2,floor(X/32))),2),235,16)':cb=128:cr=128";
        let mut ffmpeg = std::process::Command::new("ffmpeg");
        ffmpeg.args(["-v", "error", "-f", "lavfi", "-i"]);
        ffmpeg.arg(format!("color=black:s=320x180:r=25:d=12,{bars}"));
        if sound {
            ffmpeg.args(["-f", "lavfi", "-i", "sine=440:r=48000:d=12", "-c:a", "aac"]);
        }
        ffmpeg.args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "100"]);
        ffmpeg.args(["-keyint_min", "100", "-sc_threshold", "0", "-bf", "2"]);
        ffmpeg.args(["-pix_fmt", "yuv420p"]).arg(path);
        match ffmpeg.status() {
            Ok(status) if status.success() => true,
            other => {
                assert!(!required, "FFmpeg: {other:?}");
                false
            }
        }
    }

    fn file(path: &Path) -> Footage {
        Footage::File(path.to_owned())
    }

    /// The number written on `frame`, whatever its size.
    fn number(frame: &VideoFrame) -> u32 {
        let (width, row) = (frame.width as usize, frame.height as usize / 2);
        (0..9)
            .map(|bar| {
                let x = (bar * 32 + 16) * width / 320;
                let bright = frame.rgba[(row * width + x) * 4];
                assert!(!(90..=165).contains(&bright), "bar {bar} is {bright}");
                u32::from(bright > 128) << bar
            })
            .sum()
    }

    fn at(millis: u64) -> Timecode {
        Timecode::from_millis(millis)
    }

    struct Bench {
        _runtime: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
        background: Background,
        events: ServiceEvents,
        /// Two videos; the frames of the second are the same.
        videos: [PathBuf; 2],
    }

    /// `None` without libmpv or FFmpeg, unless they are required.
    fn bench() -> Option<Bench> {
        let required = std::env::var("CLIPTERA_REQUIRE_MPV").is_ok_and(|v| v == "1");
        if let Err(error) = Api::load() {
            assert!(!required, "{error}");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let videos = ["a.mp4", "b.mkv"].map(|name| dir.path().join(name));
        for (video, sound) in videos.iter().zip([true, false]) {
            if !numbered(video, sound) {
                return None;
            }
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (background, events) = Background::new(runtime.handle().clone());
        Some(Bench {
            _runtime: runtime,
            _dir: dir,
            background,
            events,
            videos,
        })
    }

    impl Bench {
        fn answer(&self) -> Thumbnail {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                assert!(Instant::now() < deadline, "no picture came");
                let event = self.events.recv_timeout(Duration::from_millis(200));
                if let Some(ServiceEvent::Thumbnail(answer)) = event {
                    return answer;
                }
            }
        }

        fn nothing_more(&self) {
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                let event = self.events.recv_timeout(Duration::from_millis(50));
                assert!(!matches!(event, Some(ServiceEvent::Thumbnail(_))));
            }
        }
    }

    #[test]
    fn real_mpv_hands_over_the_frame_asked_for() {
        let Some(bench) = bench() else { return };
        let mut reader = MpvStills::new(bench.background.sink()).unwrap();
        reader.open(&file(&bench.videos[0])).unwrap();
        let mut ticket = 0;
        for (millis, exact, wanted) in [
            // The first is asked for while the file is still opening.
            (5_000, true, 125),
            (0, true, 0),
            (3_960, true, 99),
            (4_000, true, 100),
            // Between two frames: the next, as FFmpeg cuts.
            (7_050, true, 177),
            (11_960, true, 299),
            // The keyframe before it.
            (7_050, false, 100),
            (3_000, false, 0),
            (11_000, false, 200),
            // There is nothing past the end but the last frame.
            (12_000, true, 299),
            (90_000, true, 299),
            (40, true, 1),
        ] {
            ticket += 1;
            reader.take(at(millis), exact, ticket).unwrap();
            let answer = bench.answer();
            assert_eq!(answer.ticket, ticket);
            let frame = answer.frame.expect("a picture");
            assert_eq!(number(&frame), wanted, "at {millis} ms, exact: {exact}");
            assert_eq!((frame.width, frame.height), (320, 180));
            let told = answer.at.as_micros().abs_diff(u64::from(wanted) * 40_000);
            assert!(told < 21_000, "{millis}: {:?}", answer.at);
        }
        bench.nothing_more();
    }

    /// An online video: its small version is read over the network, and then
    /// from the copy.
    #[test]
    fn real_mpv_takes_the_same_pictures_over_the_network() {
        let Some(bench) = bench() else { return };
        let server = FileServer::new(bench._dir.path(), Some(400_000));
        let mut reader = MpvStills::new(bench.background.sink()).unwrap();
        let online = Footage::Online(Online {
            url: format!("{}/a.mp4", server.address),
            headers: vec!["User-Agent: Cliptera".into()],
            by_piece: true,
        });
        let mut ticket = 0;
        for footage in [online, file(&bench.videos[0])] {
            reader.open(&footage).unwrap();
            for (millis, exact, wanted) in [
                (7_050, false, 100),
                (7_050, true, 177),
                (3_960, true, 99),
                (11_000, false, 200),
                (0, true, 0),
            ] {
                ticket += 1;
                reader.take(at(millis), exact, ticket).unwrap();
                let answer = bench.answer();
                assert_eq!(answer.ticket, ticket);
                let frame = answer.frame.expect("a picture");
                assert_eq!(number(&frame), wanted, "at {millis} ms of {footage:?}");
            }
        }
        // The site refuses: told, and nothing hangs.
        let gone = Footage::Online(Online {
            url: format!("{}/gone.mp4", server.address),
            headers: Vec::new(),
            by_piece: false,
        });
        reader.open(&gone).unwrap();
        reader.take(at(1_000), true, 99).unwrap();
        let answer = bench.answer();
        assert_eq!((answer.ticket, answer.frame), (99, None));
        bench.nothing_more();
    }

    /// The first number of the version of the FFmpeg that mpv is made with.
    fn ffmpeg_version(player: &MpvPlayer) -> Option<u32> {
        let core = &player.core;
        let mut text: *mut c_char = std::ptr::null_mut();
        // SAFETY: valid handle and name; mpv writes one string, which this
        // test doesn't give back.
        let version = unsafe {
            let name = c"ffmpeg-version".as_ptr();
            let into = (&raw mut text).cast();
            let code = (core.api.get_property)(core.handle, name, ffi::FORMAT_STRING, into);
            if code < 0 || text.is_null() {
                return None;
            }
            CStr::from_ptr(text).to_string_lossy()
        };
        let number = version.trim_start_matches(['n', 'v']).split('.').next()?;
        number.parse().ok()
    }

    /// A long video in pieces, as Twitch (with headers) and Kick send them:
    /// keyframes from its outline, the very frames from the site.
    #[test]
    fn real_mpv_takes_keyframes_from_an_outline_and_frames_from_the_site() {
        use crate::infrastructure::ytdlp::outline;
        let Some(bench) = bench() else { return };
        let site = bench._dir.path();
        for (kind, name) in [("fmp4", "twitch"), ("mpegts", "kick")] {
            let made = std::process::Command::new("ffmpeg")
                .current_dir(site)
                .args(["-v", "error", "-i", "a.mp4", "-c", "copy", "-f", "hls"])
                .args(["-hls_time", "4", "-hls_playlist_type", "vod"])
                .args(["-hls_segment_type", kind, "-hls_fmp4_init_filename"])
                .args([format!("{name}-init.mp4"), format!("{name}.m3u8")])
                .status();
            assert!(made.unwrap().success());
            let server = FileServer::new(site, None);
            let list = Online {
                url: format!("{}/{name}.m3u8", server.address),
                headers: Vec::new(),
                by_piece: false,
            };
            let video = Pieces {
                list,
                bytes_a_second: 1,
            };
            let copies = std::sync::Arc::new(Mutex::new(Vec::new()));
            let ready = copies.clone();
            let folder = tempfile::tempdir().unwrap();
            let copying = async {
                let ready: CopyReady = Box::new(move |copy| lock(&ready).push(copy));
                outline::copy_into(folder, &video, &ready).await
            };
            bench._runtime.block_on(copying).unwrap();
            let copies = std::mem::take(&mut *lock(&copies));
            let [rough, whole] = &copies[..] else {
                panic!("{copies:?}")
            };

            let mut reader = MpvStills::new(bench.background.sink()).unwrap();
            // Older ones can't seek in pieces with headers at all.
            if name == "twitch" && ffmpeg_version(&reader.near).is_some_and(|n| n < 8) {
                eprintln!("Skipping {name}: FFmpeg before 8");
                continue;
            }
            let mut ticket = 0;
            let mut take = |reader: &mut MpvStills, millis, exact| {
                ticket += 1;
                reader.take(at(millis), exact, ticket).unwrap();
                let answer = bench.answer();
                assert_eq!(answer.ticket, ticket);
                number(&answer.frame.expect("a picture"))
            };
            // At first there is only the beginning.
            reader.open(&rough.footage()).unwrap();
            assert_eq!(take(&mut reader, 9_000, false), 0, "{name}");
            reader.open(&whole.footage()).unwrap();
            for (millis, wanted) in [(9_000, 200), (100, 0), (5_000, 100), (11_900, 200)] {
                assert_eq!(take(&mut reader, millis, false), wanted, "{name} {millis}");
            }
            assert!(reader.far.is_none(), "nothing came from the site");
            for (millis, exact, wanted) in [
                (7_050, true, 177),
                (7_050, false, 100),
                (3_960, true, 99),
                (9_000, false, 200),
            ] {
                // FFmpeg's pieces begin up to a frame later than the file.
                let came = take(&mut reader, millis, exact);
                assert!(came.abs_diff(wanted) <= 1, "{name} {millis}: {came}");
            }
            // Another video: neither goes on with this one.
            reader.open(&file(&bench.videos[1])).unwrap();
            assert_eq!(take(&mut reader, 7_050, true), 177);
            bench.nothing_more();
        }
    }

    #[test]
    fn real_mpv_gives_only_the_last_of_many_and_changes_videos_midway() {
        let Some(bench) = bench() else { return };
        let mut reader = MpvStills::new(bench.background.sink()).unwrap();
        reader.open(&file(&bench.videos[0])).unwrap();
        // As they are asked for when the pointer crosses the track.
        for n in 0..60 {
            let exact = n % 2 == 1;
            reader.take(at(n * 190), exact, n).unwrap();
            std::thread::sleep(Duration::from_millis(n % 7));
        }
        reader.take(at(6_000), true, 999).unwrap();
        loop {
            let answer = bench.answer();
            let frame = answer.frame.expect("a picture");
            if answer.ticket == 999 {
                assert_eq!(number(&frame), 150);
                break;
            }
            // What came before is what was asked for by that ticket.
            let asked = answer.ticket * 190;
            let wanted = match answer.ticket % 2 {
                1 => asked.div_ceil(40),
                _ => asked / 4_000 * 100,
            };
            assert_eq!(u64::from(number(&frame)), wanted, "#{}", answer.ticket);
        }
        bench.nothing_more();

        // Another video while a picture of the first is on its way.
        reader.take(at(3_900), true, 1_000).unwrap();
        reader.open(&file(&bench.videos[1])).unwrap();
        reader.take(at(8_000), true, 1_001).unwrap();
        let answer = std::iter::repeat_with(|| bench.answer())
            .find(|answer| answer.ticket == 1_001)
            .unwrap();
        assert_eq!(number(&answer.frame.unwrap()), 200);

        // One that isn't there: told, and the reader goes on.
        reader.open(&file(Path::new("/nowhere/c.mp4"))).unwrap();
        reader.take(at(1_000), true, 1_002).unwrap();
        let answer = bench.answer();
        assert_eq!((answer.ticket, answer.frame), (1_002, None));
        reader.open(&file(&bench.videos[0])).unwrap();
        reader.take(at(1_000), true, 1_003).unwrap();
        let answer = bench.answer();
        assert_eq!(answer.ticket, 1_003);
        assert_eq!(number(&answer.frame.unwrap()), 25);

        // Ended with one on its way, nothing hangs and nothing comes.
        reader.take(at(11_000), true, 1_004).unwrap();
        let ending = Instant::now();
        drop(reader);
        assert!(ending.elapsed() < Duration::from_secs(3));
        while bench
            .events
            .recv_timeout(Duration::from_millis(50))
            .is_some()
        {}
        bench.nothing_more();
    }

    /// The preview's player: pictures of a place left never come after a seek.
    #[test]
    fn real_mpv_shows_only_where_the_preview_was_sent_last() {
        let Some(bench) = bench() else { return };
        only_where_it_was_sent_last(&bench, |player| player.load(&bench.videos[0]));
    }

    /// The same of an online video, whose old picture used to stay and whose
    /// mark used to jump back until the new one was there.
    #[test]
    fn real_mpv_shows_only_where_an_online_preview_was_sent_last() {
        let Some(bench) = bench() else { return };
        let server = FileServer::new(bench._dir.path(), None);
        only_where_it_was_sent_last(&bench, |player| {
            player.load_resolved(&PreviewMedia {
                video_url: format!("{}/a.mp4", server.address),
                audio_url: None,
                headers: Vec::new(),
                live: false,
                whole_playlist: false,
                from_start: false,
                own_clock: false,
                by_piece: false,
                small: None,
            })
        });
    }

    fn only_where_it_was_sent_last(
        bench: &Bench,
        load: impl Fn(&mut MpvPlayer) -> Result<(), PlaybackError>,
    ) {
        let mut player =
            MpvPlayer::with_audio_output(bench.background.sink(), Some("null")).unwrap();
        let (sender, frames) = mpsc::channel();
        player.set_frame_sink(Box::new(move |frame| {
            let _ = sender.send((Instant::now(), number(&frame)));
        }));
        load(&mut player).unwrap();
        // The first that comes after `asked`, or the right one just before it.
        // The old one may have been on its way until then.
        let first = |asked: Instant, right: std::ops::RangeInclusive<u32>| loop {
            let (came, n) = frames.recv_timeout(Duration::from_secs(5)).unwrap();
            if came >= asked || right.contains(&n) {
                return n;
            }
        };
        assert_eq!(first(Instant::now(), 0..=0), 0);
        std::thread::sleep(Duration::from_millis(200));

        let mut now = 0;
        for (millis, wanted) in [(9_000, 225), (2_000, 50), (3_960, 99), (12_000, 299)] {
            player.seek(at(millis)).unwrap();
            // The very first that comes is the right one, not the old one.
            assert_eq!(first(Instant::now(), wanted..=wanted), wanted);
            std::thread::sleep(Duration::from_millis(150));
            assert!(frames.try_iter().all(|(_, n)| n == wanted));
            now = wanted;
        }

        // Clicks faster than it decodes: whatever comes was clicked, and the
        // last is there in the end.
        let clicks = [100, 11_000, 5_000, 7_800, 1_000, 10_000, 3_000, 6_520];
        for millis in clicks {
            player.seek(at(millis)).unwrap();
            std::thread::sleep(Duration::from_millis(6));
        }
        std::thread::sleep(Duration::from_millis(600));
        let seen: Vec<u32> = frames.try_iter().map(|(_, n)| n).collect();
        assert_eq!(seen.last(), Some(&163));
        let clicked = |n: &u32| *n == now || clicks.map(|m| m.div_ceil(40) as u32).contains(n);
        assert!(seen.iter().all(clicked), "{seen:?}");

        // Steps one after the other, as of a key held down: they are seen on
        // the way, in order, and the last is reached.
        for n in 1..=40 {
            player.step(at(n * 200)).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(600));
        let seen: Vec<u32> = frames.try_iter().map(|(_, n)| n).collect();
        assert_eq!(seen.last(), Some(&200));
        assert!(seen.len() >= 4, "nothing on the way: {seen:?}");
        assert!(seen.windows(2).all(|two| two[0] <= two[1]), "{seen:?}");

        // Playing, it goes on from where it was sent.
        player.play().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        player.seek(at(4_000)).unwrap();
        let there = first(Instant::now(), 100..=108);
        assert!((100..=108).contains(&there), "{there}");
        let (_, next) = frames.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!((there..=there + 12).contains(&next), "{there} {next}");
    }
}
