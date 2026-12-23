//! The whole of a broadcast that is still live, as its site keeps it.
//!
//! Twitch and Kick keep a playlist of every piece since the start, which
//! grows with the stream; YouTube numbers its pieces, and gives any of them
//! for as long as its viewers may rewind. Either way a [`Window`] of it, from
//! any moment on, is served on 127.0.0.1 as one HLS stream whose timestamps
//! count from that window's first piece: the preview plays it, FFmpeg cuts
//! it, and both agree with the broadcast's own time to the frame.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use reqwest::blocking::{Client, Response};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RANGE};
use serde_json::Value;

use super::stamps::{self, TICKS, WRAP};
use super::{
    processing_start, refuses_headers, video_options, BEFORE_FRAME, LONGEST_FRAME,
    SOCKET_TIMEOUT_SECS,
};
use crate::domain::source::{SourcePlatform, SourceUrl};
use crate::domain::{Anchor, BroadcastInfo, Timecode, VideoQuality};
use crate::infrastructure::encoder::Tries;
use crate::infrastructure::ffprobe::{parse_output, Ffprobe};
use crate::infrastructure::job_process;
use crate::infrastructure::local_http::{self, Reply};
use crate::infrastructure::output::{self, OutputWorkspace};
use crate::infrastructure::process::{self, ProcessError, ProcessSpec};
use crate::services::operation::OperationControl;
use crate::services::playback::PreviewMedia;
use crate::services::source::{BroadcastClipRequest, SourceError};

/// A window's first picture is shown this many seconds into it: what is
/// decoded or heard just before it has a time too.
const LEAD: f64 = 10.0;
/// A piece is up to ten seconds of 1080p60.
const PIECE_TIMEOUT: Duration = Duration::from_secs(60);
/// Times a piece is asked for, and how much longer is waited each time.
const TRIES: u32 = 4;
const AGAIN_AFTER: Duration = Duration::from_millis(400);
/// The beginning of a piece, with its first timestamps.
const BEGINNING: u64 = 256 * 1024;
const MP4_BEGINNING: u64 = 8 * 1024;
/// A playlist asked for by a player is read anew after this long.
const FRESH: Duration = Duration::from_secs(4);
/// This much of a playlist's end that was read before is read again.
const OVERLAP: u64 = 4 * 1024;
/// A player is told of this many pieces after the last it asked for: of a long
/// stream it would otherwise read them all again and again.
const TOLD: u64 = 30;
/// A broadcast or a window nobody asked for in this long is forgotten. A
/// paused preview asks for nothing.
const FORGOTTEN_AFTER: Duration = Duration::from_secs(6 * 60 * 60);
/// YouTube drops the oldest pieces while one looks: these many seconds of
/// them are left out.
const FADING: f64 = 120.0;
/// Pieces asked for at once to find the oldest given.
const ASKED: u64 = 16;
/// The oldest is found to within this many seconds, or this share of what is
/// kept.
const NEAR: f64 = 60.0;
const NEAR_SHARE: f64 = 0.002;
/// YouTube gives a piece at once, but takes many seconds to say that one is
/// gone: what hasn't come after this long is taken for gone.
const PATIENCE: Duration = Duration::from_millis(2_500);
/// The end of a clip may not be kept yet; it comes within seconds.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const CLIP_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Never dropped, as an async thread may not drop one.
fn http() -> Result<&'static Client, String> {
    static HTTP: OnceLock<Result<Client, String>> = OnceLock::new();
    HTTP.get_or_init(|| {
        Client::builder()
            .timeout(PIECE_TIMEOUT)
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// Where a site keeps a broadcast.
#[derive(Debug, PartialEq)]
struct Place {
    video: String,
    /// The sound, where it comes apart: the pieces are then numbered.
    audio: Option<String>,
    headers: Vec<(String, String)>,
}

/// Asks yt-dlp where the broadcast behind a live link is kept. `None` for
/// sites that keep none.
fn command(tool: &Path, url: &SourceUrl, quality: VideoQuality) -> Option<ProcessSpec> {
    let mut link = url.as_str().to_owned();
    let mut format = quality.mpv_live_format().to_owned();
    let mut extra = vec!["--no-playlist", "--live-from-start"];
    match url.platform() {
        SourcePlatform::Twitch => {}
        SourcePlatform::YouTube => {
            let height = match quality {
                VideoQuality::P480p => 480,
                VideoQuality::P720p => 720,
                _ => 1080,
            };
            format = format!(
                "bv[height<={height}][vcodec^=avc1]+ba[ext=m4a]/\
                 bv[height<={height}][ext=mp4]+ba[ext=m4a]/bv[ext=mp4]+ba[ext=m4a]"
            );
        }
        SourcePlatform::Kick => {
            let parsed = url::Url::parse(&link).ok()?;
            let parts: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
            if let [channel] = parts[..] {
                // The newest of the channel's videos is the one being made.
                link = format!("https://kick.com/{channel}/videos");
                extra = vec!["--playlist-items", "1"];
            }
        }
        _ => return None,
    }
    Some(
        super::program(tool)
            .args([
                "--ignore-config",
                "--dump-single-json",
                "--skip-download",
                "--no-warnings",
                "--no-progress",
                "--socket-timeout",
                SOCKET_TIMEOUT_SECS,
            ])
            .args(extra)
            .args(["--format", &format, "--"])
            .arg(link),
    )
}

fn parse(stdout: &[u8]) -> Result<Place, SourceError> {
    let invalid = |what: &str| SourceError::InvalidOutput(what.into());
    let root: Value = serde_json::from_slice(stdout).map_err(|_| invalid("invalid JSON"))?;
    let root = match root["entries"].as_array() {
        Some(entries) => entries.first().ok_or_else(|| invalid("no videos"))?,
        None => &root,
    };
    if root["is_live"].as_bool() != Some(true) && root["live_status"] != "is_live" {
        return Err(SourceError::NotLive(
            "the site's newest video isn't the stream".into(),
        ));
    }
    let link = |value: &Value| {
        value["url"]
            .as_str()
            .filter(|link| web_link(link))
            .map(str::to_owned)
            .ok_or_else(|| invalid("no media link"))
    };
    let formats = root["requested_formats"].as_array();
    let (video, audio) = match formats {
        Some(formats) => {
            let with = |has: &str, not: &str| {
                formats
                    .iter()
                    .find(|f| f[has].as_str().is_some_and(|c| c != "none") && f[not] == "none")
                    .ok_or_else(|| invalid("not a picture and a sound"))
            };
            (
                with("vcodec", "acodec")?,
                Some(link(with("acodec", "vcodec")?)?),
            )
        }
        None => (root, None),
    };
    let address = link(video)?;
    let headers = video["http_headers"]
        .as_object()
        .filter(|_| !refuses_headers(&address))
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
        .collect();
    Ok(Place {
        video: address,
        audio,
        headers,
    })
}

fn web_link(link: &str) -> bool {
    url::Url::parse(link)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
}

/// A piece in a playlist of the whole broadcast.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    /// Seconds into the broadcast.
    start: f64,
    length: f64,
    /// As the playlist has it: there can be tens of thousands of them.
    link: Box<str>,
    /// Pieces of one run have timestamps that go on from one to the next;
    /// after the streamer's connection dropped another run begins.
    run: u32,
}

/// Reads a playlist's lines into pieces.
struct Lines<'a> {
    base: &'a url::Url,
    /// Where the next piece starts, and its run.
    start: f64,
    run: u32,
    /// There are pieces before these.
    goes_on: bool,
    length: Option<f64>,
    parts: Vec<Part>,
}

impl Lines<'_> {
    fn read<'t>(&mut self, lines: impl Iterator<Item = &'t str>) -> Result<(), String> {
        for line in lines.map(str::trim) {
            if let Some(value) = line.strip_prefix("#EXTINF:") {
                self.length = value
                    .split(',')
                    .next()
                    .and_then(|n| n.trim().parse::<f64>().ok())
                    .filter(|n| n.is_finite() && *n >= 0.0);
            } else if line == "#EXT-X-DISCONTINUITY" {
                self.run += u32::from(self.goes_on || !self.parts.is_empty());
            } else if line.starts_with("#EXT-X-MAP")
                || line.starts_with("#EXT-X-BYTERANGE")
                || (line.starts_with("#EXT-X-KEY") && !line.contains("METHOD=NONE"))
            {
                return Err("its pieces are of another kind".into());
            } else if !line.is_empty() && !line.starts_with('#') {
                let length = self.length.take().ok_or("a piece without a length")?;
                let link = self.base.join(line).map_err(|e| e.to_string())?;
                if !matches!(link.scheme(), "http" | "https") {
                    return Err("a piece that isn't on the web".into());
                }
                self.parts.push(Part {
                    start: self.start,
                    length,
                    link: line.into(),
                    run: self.run,
                });
                self.start += length;
            }
        }
        Ok(())
    }
}

/// Every piece since the start of the broadcast.
fn listed(text: &str, base: &url::Url) -> Result<Vec<Part>, String> {
    let mut whole = false;
    for line in text.lines().map(str::trim) {
        if let Some(kind) = line.strip_prefix("#EXT-X-PLAYLIST-TYPE:") {
            whole = matches!(kind.trim(), "EVENT" | "VOD");
        } else if let Some(first) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            if first.trim() != "0" {
                return Err("the playlist doesn't begin with the stream".into());
            }
        } else if line.starts_with("#EXTINF:") {
            break;
        }
    }
    let mut lines = Lines {
        base,
        start: 0.0,
        run: 0,
        goes_on: false,
        length: None,
        parts: Vec::new(),
    };
    lines.read(text.lines())?;
    if !whole || lines.parts.is_empty() {
        return Err("the playlist doesn't keep the whole stream".into());
    }
    Ok(lines.parts)
}

/// The pieces that came after `known`, from the end of the playlist. `None`
/// if that doesn't reach back to them.
fn added(end: &str, base: &url::Url, known: &[Part]) -> Result<Option<Vec<Part>>, String> {
    let Some(last) = known.last() else {
        return Ok(None);
    };
    // Its first line may have lost its beginning.
    let lines: Vec<&str> = end.lines().skip(1).collect();
    if let Some(at) = lines.iter().rposition(|line| line.trim() == &*last.link) {
        let mut more = Lines {
            base,
            start: last.start + last.length,
            run: last.run,
            goes_on: true,
            length: None,
            parts: Vec::new(),
        };
        more.read(lines[at + 1..].iter().copied())?;
        return Ok(Some(more.parts));
    }
    // An older copy from another of the site's servers has nothing new.
    let newest = lines
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| !line.is_empty() && !line.starts_with('#'));
    let older = newest.is_some_and(|link| known.iter().rev().take(50).any(|p| &*p.link == link));
    Ok(older.then(Vec::new))
}

/// Twitch's and Kick's: a playlist of every piece.
struct Listed {
    link: url::Url,
    parts: Mutex<Arc<Vec<Part>>>,
    /// How long the playlist was, in bytes.
    size: Mutex<u64>,
    /// The first timestamp of each run, in ticks.
    runs: Mutex<HashMap<u32, u64>>,
}

impl Listed {
    fn address(&self, part: &Part) -> Result<String, String> {
        let link = self.link.join(&part.link).map_err(|e| e.to_string())?;
        Ok(link.into())
    }
}

/// YouTube's: pieces by their number, picture and sound apart.
struct Numbered {
    video: String,
    audio: String,
    /// Seconds in a piece, about: some are shorter.
    length: f64,
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    first: u64,
    /// The one last seen to be given as the first.
    seen: u64,
    newest: u64,
    /// When pieces start, as they say themselves.
    starts: BTreeMap<u64, f64>,
}

enum Pieces {
    Listed(Listed),
    Numbered(Numbered),
}

/// Why a request had no answer, and whether it may have one if asked again.
struct Failed {
    reason: String,
    passing: bool,
}

struct Recording {
    headers: HeaderMap,
    pieces: Pieces,
    refreshed: Mutex<Instant>,
    used: Mutex<Instant>,
}

impl Recording {
    /// Reads what the site keeps now. Takes a few requests.
    fn open(place: Place) -> Result<Self, String> {
        let mut headers = HeaderMap::new();
        for (name, value) in &place.headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                // Compressed answers aren't read.
                if name != reqwest::header::ACCEPT_ENCODING {
                    headers.insert(name, value);
                }
            }
        }
        let pieces = match place.audio {
            Some(audio) => Pieces::Numbered(Numbered {
                video: place.video,
                audio,
                length: 0.0,
                known: Mutex::default(),
            }),
            None => Pieces::Listed(Listed {
                link: url::Url::parse(&place.video).map_err(|e| e.to_string())?,
                parts: Mutex::default(),
                size: Mutex::new(0),
                runs: Mutex::default(),
            }),
        };
        let now = Instant::now();
        let mut recording = Self {
            headers,
            pieces,
            refreshed: Mutex::new(now),
            used: Mutex::new(now),
        };
        recording.refresh()?;
        recording.find_first()?;
        Ok(recording)
    }

    /// Asked again if the site or the network fails for a moment, which
    /// YouTube does now and then; not if it says that there is no such thing.
    fn get(&self, link: &str, range: Option<u64>) -> Result<Response, String> {
        let mut tried = 0;
        loop {
            tried += 1;
            match self.ask(link, range, PIECE_TIMEOUT) {
                Err(failed) if tried < TRIES && failed.passing => {
                    std::thread::sleep(AGAIN_AFTER * tried);
                }
                answer => return answer.map_err(|failed| failed.reason),
            }
        }
    }

    fn ask(&self, link: &str, range: Option<u64>, patience: Duration) -> Result<Response, Failed> {
        let client = http().map_err(|reason| Failed {
            reason,
            passing: false,
        })?;
        let mut request = client
            .get(link)
            .headers(self.headers.clone())
            .timeout(patience);
        if let Some(bytes) = range {
            request = request.header(RANGE, format!("bytes=0-{}", bytes - 1));
        }
        request
            .send()
            .and_then(Response::error_for_status)
            .map_err(|error| Failed {
                passing: error
                    .status()
                    .is_none_or(|status| !status.is_client_error() || status.as_u16() == 429),
                reason: error.without_url().to_string(),
            })
    }

    /// All of a piece, or its first `range` bytes, asked for a few times.
    fn bytes(&self, link: &str, range: Option<u64>) -> Result<Vec<u8>, String> {
        let mut tried = 0;
        loop {
            tried += 1;
            let got = self
                .ask(link, range, PIECE_TIMEOUT)
                .map_err(|failed| failed.reason)
                .and_then(|response| {
                    let bytes = response.bytes().map_err(|e| e.without_url().to_string())?;
                    Ok(bytes.to_vec())
                });
            match got {
                Err(_) if tried < TRIES => std::thread::sleep(AGAIN_AFTER * tried),
                got => return got,
            }
        }
    }

    /// Learns what has been added since.
    fn refresh(&self) -> Result<(), String> {
        match &self.pieces {
            Pieces::Listed(listing) => {
                if !self.read_end(listing)? {
                    let text = self
                        .get(listing.link.as_str(), None)?
                        .text()
                        .map_err(|e| e.without_url().to_string())?;
                    let parts = listed(&text, &listing.link)?;
                    let mut known = lock(&listing.parts);
                    // An older copy from another of the site's servers.
                    if parts.len() >= known.len() {
                        *known = Arc::new(parts);
                        *lock(&listing.size) = text.len() as u64;
                    }
                }
            }
            Pieces::Numbered(numbered) => {
                // Asked for no number, it gives the newest.
                let response = self.get(&numbered.video, Some(MP4_BEGINNING))?;
                let number = response
                    .headers()
                    .get("x-sequence-num")
                    .and_then(|n| n.to_str().ok()?.parse::<u64>().ok())
                    .ok_or("YouTube didn't number its pieces")?;
                let piece = response.bytes().map_err(|e| e.without_url().to_string())?;
                let start = stamps::mp4_time(&piece).ok_or("a piece without a time")?;
                let mut known = lock(&numbered.known);
                if number >= known.newest {
                    if known.first > 0 {
                        // The oldest are dropped as new ones come.
                        known.first += number - known.newest;
                    }
                    known.newest = number;
                    known.starts.insert(number, start);
                }
            }
        }
        *lock(&self.refreshed) = Instant::now();
        Ok(())
    }

    /// Reads only what came to the end of a playlist that was read before:
    /// all of a long stream's is over a megabyte. `false` if it has to be read
    /// as a whole.
    fn read_end(&self, listing: &Listed) -> Result<bool, String> {
        let size = *lock(&listing.size);
        let from = size.saturating_sub(OVERLAP);
        if from == 0 {
            return Ok(false);
        }
        let response = http()?
            .get(listing.link.clone())
            .headers(self.headers.clone())
            .timeout(PIECE_TIMEOUT)
            .header(RANGE, format!("bytes={from}-"))
            .send()
            .map_err(|e| e.without_url().to_string())?;
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Ok(false);
        }
        let end = response.bytes().map_err(|e| e.without_url().to_string())?;
        let mut known = lock(&listing.parts);
        let Some(more) = added(&String::from_utf8_lossy(&end), &listing.link, &known)? else {
            return Ok(false);
        };
        if !more.is_empty() {
            Arc::make_mut(&mut known).extend(more);
            *lock(&listing.size) = from + end.len() as u64;
        }
        Ok(true)
    }

    /// How far back YouTube gives its pieces, and how long they are.
    fn find_first(&mut self) -> Result<(), String> {
        let Pieces::Numbered(numbered) = &self.pieces else {
            return Ok(());
        };
        let newest = lock(&numbered.known).newest;
        let length = match newest {
            0 => 5.0,
            n => (self.start_of(n)? - self.start_of(n - 1)?).clamp(0.5, 20.0),
        };
        let first = self.first_given(newest, length);
        let Pieces::Numbered(numbered) = &mut self.pieces else {
            return Ok(());
        };
        numbered.length = length;
        lock(&numbered.known).first = first;
        Ok(())
    }

    /// The oldest piece YouTube still gives, or one not long after it.
    fn first_given(&self, newest: u64, length: f64) -> u64 {
        let near = (NEAR / length).max(1.0) as u64;
        let (mut gone, mut kept) = (None, newest);
        loop {
            // The first time from the very first piece on, which most
            // broadcasts still have.
            let from = gone.map_or(0, |gone| gone + 1);
            let enough = match gone {
                Some(_) => near.max(((newest - kept) as f64 * NEAR_SHARE) as u64),
                None => 0,
            };
            if kept.saturating_sub(from) <= enough {
                break;
            }
            let step = (kept - from).div_ceil(ASKED);
            let asked: Vec<u64> = (from..kept).step_by(step as usize).collect();
            let patience = match gone {
                Some(_) => PATIENCE,
                None => PATIENCE * 2,
            };
            let answers: Vec<bool> = std::thread::scope(|scope| {
                let asking: Vec<_> = asked
                    .iter()
                    .map(|number| {
                        scope.spawn(move || self.ask_start(*number, Some(patience)).is_ok())
                    })
                    .collect();
                asking
                    .into_iter()
                    .map(|answer| answer.join().unwrap_or(false))
                    .collect()
            });
            match answers.iter().position(|given| *given) {
                Some(at) => {
                    kept = asked[at];
                    if at > 0 {
                        gone = Some(asked[at - 1]);
                    }
                }
                None => gone = asked.last().copied(),
            }
        }
        match kept {
            0 => 0,
            // Not much of what is kept for a short while only.
            kept => kept + ((FADING / length).ceil() as u64).min((newest - kept) / 10),
        }
    }

    /// The oldest piece still given, and when it starts. Where the one known
    /// as that is gone by now, a later one.
    fn oldest(&self, numbered: &Numbered) -> Result<(u64, f64), String> {
        let mut gone = String::new();
        let most = (FADING / numbered.length.max(0.5)).ceil() as u64;
        for tried in 0..8 {
            let first = {
                let mut known = lock(&numbered.known);
                let first = known.first;
                if first != known.seen {
                    // It was given when it was looked for; is it still?
                    known.starts.remove(&first);
                }
                first
            };
            // The start of the stream itself isn't given up that easily.
            let start = match first {
                0 => self.start_of(0),
                first => self.ask_start(first, Some(PATIENCE * 2)),
            };
            match start {
                Ok(start) => {
                    lock(&numbered.known).seen = first;
                    return Ok((first, start));
                }
                Err(reason) => gone = reason,
            }
            let mut known = lock(&numbered.known);
            let step = most.min((known.newest - first) / 10).max(1) << tried;
            known.first = (first + step).min(known.newest);
        }
        Err(gone)
    }

    /// When a numbered piece starts. Its own word, as they aren't all of a
    /// length.
    fn start_of(&self, number: u64) -> Result<f64, String> {
        self.ask_start(number, None).map_err(|reason| {
            tracing::debug!("Piece {number} of the broadcast has no start: {reason}");
            reason
        })
    }

    /// With `patience` it is asked for once, and not waited for longer.
    fn ask_start(&self, number: u64, patience: Option<Duration>) -> Result<f64, String> {
        let Pieces::Numbered(numbered) = &self.pieces else {
            return Err("not numbered".into());
        };
        if let Some(start) = lock(&numbered.known).starts.get(&number) {
            return Ok(*start);
        }
        let link = format!("{}&sq={number}", numbered.video);
        let answer = match patience {
            Some(patience) => self
                .ask(&link, Some(MP4_BEGINNING), patience)
                .map_err(|failed| failed.reason)?,
            None => self.get(&link, Some(MP4_BEGINNING))?,
        };
        let beginning = answer.bytes().map_err(|e| e.without_url().to_string())?;
        let start = stamps::mp4_time(&beginning).ok_or("a piece without a time")?;
        lock(&numbered.known).starts.insert(number, start);
        Ok(start)
    }

    /// The piece that has the moment `at`, and when it starts.
    fn locate(&self, at: f64) -> Result<(u64, f64), String> {
        let numbered = match &self.pieces {
            Pieces::Listed(listing) => {
                let parts = lock(&listing.parts).clone();
                let after = parts.partition_point(|part| part.start <= at);
                let index = after.saturating_sub(1);
                return Ok((index as u64, parts[index].start));
            }
            Pieces::Numbered(numbered) => numbered,
        };
        let mut low = self.oldest(numbered)?;
        let newest = lock(&numbered.known).newest;
        let mut high = (newest, self.start_of(newest)?);
        if at >= high.1 {
            return Ok(high);
        }
        for step in 0.. {
            if at <= low.1 || high.0 - low.0 <= 1 {
                return Ok(low);
            }
            // Where it would be if all were of a length, which is close.
            let share = (at - low.1) / (high.1 - low.1).max(f64::MIN_POSITIVE);
            let mut guess = if step < 8 {
                low.0 + (share * (high.0 - low.0) as f64) as u64
            } else {
                (low.0 + high.0) / 2
            };
            guess = guess.clamp(low.0 + 1, high.0 - 1);
            let start = self.start_of(guess)?;
            if start <= at {
                low = (guess, start);
            } else {
                high = (guess, start);
            }
        }
        unreachable!("the two meet")
    }

    /// The number of the newest piece.
    fn newest(&self) -> u64 {
        match &self.pieces {
            Pieces::Listed(listing) => lock(&listing.parts).len().saturating_sub(1) as u64,
            Pieces::Numbered(numbered) => lock(&numbered.known).newest,
        }
    }

    /// From where to where it is kept, and the live preview's clock.
    fn info(&self, id: u64) -> Result<BroadcastInfo, String> {
        let (first, newest, length, ticks) = match &self.pieces {
            Pieces::Listed(listing) => {
                let parts = lock(&listing.parts).clone();
                let last = parts.last().ok_or("nothing is kept")?;
                let (run, begun) = self.run_of(&parts, last)?;
                let since = ((last.start - run) * TICKS).round() as u64;
                (0.0, last.start, last.length, (begun + since) % WRAP)
            }
            Pieces::Numbered(numbered) => {
                let (_, first) = self.oldest(numbered)?;
                let newest = lock(&numbered.known).newest;
                let start = self.start_of(newest)?;
                // Its live pieces count from the start of the broadcast too.
                let ticks = (start * TICKS).round() as u64 % WRAP;
                (first, start, numbered.length, ticks)
            }
        };
        Ok(BroadcastInfo {
            id,
            first: time(first),
            end: time(newest + length),
            live: Anchor {
                player: time(ticks as f64 / TICKS),
                broadcast: time(newest),
            },
        })
    }

    /// When the run of `part` started, and its first timestamp.
    fn run_of(&self, parts: &[Part], part: &Part) -> Result<(f64, u64), String> {
        let Pieces::Listed(listing) = &self.pieces else {
            return Err("not listed".into());
        };
        let first = &parts[parts.partition_point(|p| p.run < part.run)];
        if let Some(ticks) = lock(&listing.runs).get(&part.run) {
            return Ok((first.start, *ticks));
        }
        let beginning = self.bytes(&listing.address(first)?, Some(BEGINNING))?;
        let ticks = stamps::picture_time(&beginning).ok_or("a piece without a time")?;
        lock(&listing.runs).insert(part.run, ticks);
        Ok((first.start, ticks))
    }

    /// A piece with its times counted from `base`.
    fn piece(&self, number: u64, sound: bool, base: f64) -> Result<Vec<u8>, String> {
        match &self.pieces {
            Pieces::Listed(listing) => {
                let parts = lock(&listing.parts).clone();
                let part = usize::try_from(number)
                    .ok()
                    .and_then(|n| parts.get(n))
                    .ok_or("no such piece")?;
                let (run, begun) = self.run_of(&parts, part)?;
                let wanted = ((run - base + LEAD) * TICKS).round() as i64;
                let later = (wanted - begun as i64).rem_euclid(WRAP as i64) as u64;
                let mut piece = self.bytes(&listing.address(part)?, None)?;
                stamps::move_ts(&mut piece, later);
                Ok(piece)
            }
            Pieces::Numbered(numbered) => {
                let track = if sound {
                    &numbered.audio
                } else {
                    &numbered.video
                };
                let mut piece = self.bytes(&format!("{track}&sq={number}"), None)?;
                if !stamps::move_mp4(&mut piece, base - LEAD) {
                    return Err("a piece without a time".into());
                }
                Ok(piece)
            }
        }
    }
}

/// A stretch of a broadcast, served as a stream of its own.
struct Window {
    recording: Arc<Recording>,
    from: u64,
    /// The last piece; without one it grows with the broadcast.
    until: Option<u64>,
    /// When its first piece starts, in seconds.
    base: f64,
    /// The last piece the player asked for.
    asked: AtomicU64,
    /// Why a piece of it couldn't be had.
    missing: Mutex<Option<String>>,
    /// The first piece, which is read a few times for a clip.
    first: Mutex<Option<Vec<u8>>>,
    used: Mutex<Instant>,
}

/// Closes a window that served a clip.
struct Closing(u64);

impl Drop for Closing {
    fn drop(&mut self) {
        lock(&registry().windows).remove(&self.0);
    }
}

impl Window {
    /// What a piece is asked for by.
    fn name(&self, number: u64, sound: bool) -> String {
        match (&self.recording.pieces, sound) {
            (Pieces::Listed(_), _) => format!("video/{number}.ts"),
            (Pieces::Numbered(_), false) => format!("video/{number}.mp4"),
            (Pieces::Numbered(_), true) => format!("audio/{number}.mp4"),
        }
    }

    /// The last piece a player that watches needs to know of.
    fn told(&self) -> u64 {
        self.asked.load(Ordering::Relaxed) + TOLD
    }

    fn playlist(&self, sound: bool) -> String {
        let last = self
            .until
            .unwrap_or_else(|| self.recording.newest().min(self.told()));
        let parts = match &self.recording.pieces {
            Pieces::Listed(listing) => lock(&listing.parts).clone(),
            Pieces::Numbered(_) => Arc::default(),
        };
        let length = |number: u64| match &self.recording.pieces {
            Pieces::Listed(_) => parts.get(number as usize).map_or(0.0, |part| part.length),
            Pieces::Numbered(numbered) => numbered.length,
        };
        let numbers = self.from..=last;
        let longest = numbers.clone().map(length).fold(1.0, f64::max).ceil();
        let mut text = format!(
            "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:{longest:.0}\n\
             #EXT-X-MEDIA-SEQUENCE:{}\n#EXT-X-PLAYLIST-TYPE:EVENT\n",
            self.from
        );
        for number in numbers {
            text.push_str(&format!(
                "#EXTINF:{:.3},\n{}\n",
                length(number),
                self.name(number, sound)
            ));
        }
        if self.until.is_some() {
            text.push_str("#EXT-X-ENDLIST\n");
        }
        text
    }

    fn answer(&self, what: &str) -> Reply {
        let now = Instant::now();
        *lock(&self.used) = now;
        *lock(&self.recording.used) = now;
        // Far from what is live there is nothing new to know.
        let near = self.told() >= self.recording.newest();
        if what.ends_with(".m3u8") && self.until.is_none() && near {
            let stale = now.duration_since(*lock(&self.recording.refreshed)) >= FRESH;
            if stale {
                if let Err(error) = self.recording.refresh() {
                    tracing::debug!("The broadcast's playlist wasn't read again: {error}");
                }
            }
        }
        let numbered = matches!(self.recording.pieces, Pieces::Numbered(_));
        let text = match what {
            "main.m3u8" if numbered => "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"sound\",\
                 NAME=\"Sound\",DEFAULT=YES,AUTOSELECT=YES,URI=\"audio.m3u8\"\n\
                 #EXT-X-STREAM-INF:BANDWIDTH=8000000,AUDIO=\"sound\"\nvideo.m3u8\n"
                .to_owned(),
            "main.m3u8" | "video.m3u8" => self.playlist(false),
            "audio.m3u8" if numbered => self.playlist(true),
            _ => {
                let (kind, name) = what.split_once('/')?;
                let number = name.split('.').next()?.parse().ok()?;
                let sound = match kind {
                    "video" => false,
                    "audio" if numbered => true,
                    _ => return None,
                };
                self.asked.fetch_max(number, Ordering::Relaxed);
                let keep = number == self.from && !sound && self.until.is_some();
                if let Some(piece) = lock(&self.first).clone().filter(|_| keep) {
                    return Some((local_http::PIECE, piece));
                }
                return match self.recording.piece(number, sound, self.base) {
                    Ok(piece) => {
                        if keep {
                            *lock(&self.first) = Some(piece.clone());
                        }
                        Some((local_http::PIECE, piece))
                    }
                    Err(error) => {
                        tracing::warn!("Piece {number} of the broadcast is missing: {error}");
                        *lock(&self.missing) = Some(error);
                        None
                    }
                };
            }
        };
        Some((local_http::PLAYLIST, text.into_bytes()))
    }
}

#[derive(Default)]
struct Registry {
    next: AtomicU64,
    recordings: Mutex<HashMap<u64, Arc<Recording>>>,
    windows: Mutex<HashMap<u64, Arc<Window>>>,
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Registry::default)
}

impl Registry {
    fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn recording(&self, id: u64) -> Result<Arc<Recording>, String> {
        let recording = lock(&self.recordings)
            .get(&id)
            .cloned()
            .ok_or("the broadcast was closed")?;
        *lock(&recording.used) = Instant::now();
        Ok(recording)
    }

    fn keep(&self, recording: Recording) -> Result<BroadcastInfo, String> {
        let id = self.id();
        let info = recording.info(id)?;
        let now = Instant::now();
        let mut recordings = lock(&self.recordings);
        recordings.retain(|_, r| now.duration_since(*lock(&r.used)) < FORGOTTEN_AFTER);
        recordings.insert(id, Arc::new(recording));
        Ok(info)
    }

    /// Serves `id` from the piece with `from` on, to the one with `until`.
    fn open(
        &self,
        id: u64,
        from: f64,
        until: Option<f64>,
    ) -> Result<(Arc<Window>, u64, String), String> {
        static ADDRESS: Mutex<Option<SocketAddr>> = Mutex::new(None);
        let recording = self.recording(id)?;
        let (mut first, mut base) = recording.locate(from)?;
        let until = until.map(|at| recording.locate(at)).transpose()?;
        if until.is_none() && first > 0 && first == recording.newest() {
            // One piece alone is too little to start playing.
            (first, base) = recording.locate(base - 0.001)?;
        }
        let address = {
            let mut address = lock(&ADDRESS);
            match *address {
                Some(address) => address,
                None => *address.insert(local_http::serve("broadcast", answer)?),
            }
        };
        let now = Instant::now();
        let window = Arc::new(Window {
            recording,
            from: first,
            until: until.map(|(number, _)| number),
            base,
            asked: AtomicU64::new(first),
            missing: Mutex::new(None),
            first: Mutex::new(None),
            used: Mutex::new(now),
        });
        let name = self.id();
        let mut windows = lock(&self.windows);
        windows.retain(|_, w| now.duration_since(*lock(&w.used)) < FORGOTTEN_AFTER);
        windows.insert(name, window.clone());
        let link = format!("http://{address}/{name}/main.m3u8");
        Ok((window, name, link))
    }
}

/// `/<window>/main.m3u8` and what it names.
fn answer(path: &str) -> Reply {
    let (window, what) = path.trim_start_matches('/').split_once('/')?;
    let window = lock(&registry().windows)
        .get(&window.parse().ok()?)
        .cloned()?;
    window.answer(what)
}

fn time(seconds: f64) -> Timecode {
    Timecode::from_secs_f64(seconds.max(0.0)).unwrap_or(Timecode::ZERO)
}

/// Runs something that waits for the network off the async threads.
async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

/// Finds the broadcast behind a live link.
pub async fn find(
    tool: PathBuf,
    url: SourceUrl,
    quality: VideoQuality,
    timeout: Duration,
) -> Result<BroadcastInfo, SourceError> {
    let spec = command(&tool, &url, quality).ok_or_else(|| {
        SourceError::Unsupported("this site doesn't keep a stream that is live".into())
    })?;
    let output = process::run(&spec, timeout).await.map_err(|e| match e {
        ProcessError::TimedOut { timeout, .. } => SourceError::TimedOut(timeout.as_secs()),
        other => SourceError::Launch(other.to_string()),
    })?;
    if !output.status.success() {
        return Err(super::classify_error(
            &output.stderr_text(),
            output.status.code(),
        ));
    }
    let place = parse(&output.stdout)?;
    let info = aside(move || registry().keep(Recording::open(place)?))
        .await
        .map_err(SourceError::Transfer)?;
    tracing::info!("The broadcast is kept from {} to {}", info.first, info.end);
    Ok(info)
}

/// What is kept of it by now.
pub async fn refresh(id: u64) -> Result<BroadcastInfo, SourceError> {
    aside(move || {
        let recording = registry().recording(id)?;
        recording.refresh()?;
        recording.info(id)
    })
    .await
    .map_err(SourceError::Transfer)
}

/// The broadcast from `at` on, for the preview, and where its clock stands.
pub async fn watch(id: u64, at: Timecode) -> Result<(PreviewMedia, Anchor), SourceError> {
    let (window, _, link) = aside(move || registry().open(id, at.as_secs_f64(), None))
        .await
        .map_err(SourceError::Transfer)?;
    Ok((
        PreviewMedia {
            video_url: link,
            audio_url: None,
            headers: Vec::new(),
            live: true,
            whole_playlist: false,
            from_start: true,
            own_clock: true,
            by_piece: false,
            small: None,
        },
        Anchor {
            player: time(LEAD),
            broadcast: time(window.base),
        },
    ))
}

/// Saves exactly the asked part of a broadcast.
pub async fn clip(
    id: u64,
    request: BroadcastClipRequest,
    control: &OperationControl,
) -> Result<PathBuf, String> {
    let BroadcastClipRequest {
        range,
        output: target,
        vertical,
        ffmpeg,
        ffprobe,
    } = request;
    until_kept(id, range.end(), control).await?;
    control.report("Finding the selected part…", None);
    let (window, name, link) = aside(move || {
        registry().open(
            id,
            range.start().as_secs_f64(),
            Some(range.end().as_secs_f64()),
        )
    })
    .await?;
    let _closing = Closing(name);
    let inspected = process::run(
        &Ffprobe::new(ffprobe.clone()).inspect_link(&link),
        Duration::from_secs(90),
    )
    .await
    .map_err(|e| e.to_string())?;
    let media = parse_output(&inspected.stdout, Path::new(&link)).map_err(|e| e.to_string())?;
    let work = OutputWorkspace::new(target.parent().unwrap_or(Path::new(".")))?;
    let path = work.path(
        target
            .file_name()
            .unwrap_or_default()
            .to_str()
            .unwrap_or("clip.mp4"),
    );
    // From its first frame to its last, by the window's times.
    let wanted = range.start().as_secs_f64() - window.base + LEAD;
    let mut start = wanted - BEFORE_FRAME;
    // It may be in the next piece, when the part starts just before that one.
    for number in [window.from, window.from + 1] {
        let piece = link.replace("main.m3u8", &window.name(number, false));
        let frame = super::first_frame(&ffprobe, piece.as_ref(), wanted).await;
        if let Some(frame) = frame.filter(|frame| frame - wanted < LONGEST_FRAME) {
            start = frame - BEFORE_FRAME;
            break;
        }
    }
    let end = range.end().as_secs_f64() - window.base + LEAD - BEFORE_FRAME;
    let length = Timecode::from_secs_f64((end - start).max(0.01)).map_err(|e| e.to_string())?;
    let mut tries = Tries::start(&ffmpeg).await;
    loop {
        // By the stream's own times, not counted from its first sound. The
        // stream begins with the piece the part starts in, so it is read
        // from there: sent to a moment inside that piece, FFmpeg 6 would go
        // on to the next one and hold its first frame until then.
        let spec = processing_start(&ffmpeg)
            .args(["-copyts", "-i", &link])
            .args(["-ss", &format!("{start:.6}")])
            .args(["-t", &format!("{:.6}", length.as_secs_f64())]);
        let spec =
            video_options(spec, None, vertical, media.frame_rate(), tries.encoder()).arg(&path);
        // What a failed try left; FFmpeg never overwrites here.
        let _ = tokio::fs::remove_file(&path).await;
        let made = job_process::run(
            &spec,
            control,
            Some(length.as_secs_f64()),
            false,
            CLIP_TIMEOUT,
        )
        .await;
        // FFmpeg would go on without it, and the clip would have a hole.
        if let Some(reason) = lock(&window.missing).take() {
            return Err(format!(
                "A piece of the broadcast couldn't be had: {reason}"
            ));
        }
        if !tries.again(&made) {
            made?;
            break;
        }
    }
    control.report("Verifying output…", None);
    output::verify(&ffprobe, &path, Some(length), vertical).await?;
    work.publish(&path, &target)
}

/// The live preview is some seconds ahead of what the site keeps.
async fn until_kept(id: u64, end: Timecode, control: &OperationControl) -> Result<(), String> {
    let mut kept = Timecode::ZERO;
    let mut grown = Instant::now();
    loop {
        match refresh(id).await {
            Ok(info) if info.end >= end => return Ok(()),
            Ok(info) if info.end > kept => {
                kept = info.end;
                grown = Instant::now();
            }
            Ok(_) => {}
            Err(error) => tracing::debug!("The broadcast wasn't read again: {error}"),
        }
        if grown.elapsed() >= LONGEST_WAIT {
            return Err(match kept {
                Timecode::ZERO => "the site doesn't answer".into(),
                kept => format!("The site keeps the broadcast only up to {kept}"),
            });
        }
        control.report("Waiting for the site to keep the end of it…", None);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "#EXTM3U\n#EXT-X-PLAYLIST-TYPE:EVENT\n#EXT-X-MEDIA-SEQUENCE:0\n";

    fn pieces(numbers: std::ops::Range<u32>) -> String {
        numbers
            .map(|n| format!("#EXTINF:2.000,\n{n}.ts\n"))
            .collect()
    }

    #[test]
    fn what_came_to_a_playlist_is_read_from_its_end() {
        let base = url::Url::parse("https://cdn.example/a/list.m3u8").unwrap();
        let before = listed(&format!("{HEAD}{}", pieces(0..100)), &base).unwrap();
        let text = format!(
            "{HEAD}{}#EXT-X-DISCONTINUITY\n{}",
            pieces(0..102),
            pieces(102..105)
        );
        let whole = listed(&text, &base).unwrap();
        assert_eq!((whole.len(), whole[104].run), (105, 1));

        // From the middle of a line on, it comes to the same.
        let more = added(&text[text.len() - 300..], &base, &before).unwrap();
        let mut both = before.clone();
        both.extend(more.unwrap());
        assert_eq!(both, whole);
        // Nothing new, or a copy that is a little behind.
        let end = &text[text.len() - 200..];
        assert_eq!(added(end, &base, &whole).unwrap(), Some(vec![]));
        let behind = format!("{HEAD}{}", pieces(0..98));
        let end = &behind[behind.len() - 200..];
        assert_eq!(added(end, &base, &before).unwrap(), Some(vec![]));
        // It doesn't reach back to what is known: all of it has to be read.
        let end = &text[text.len() - 40..];
        assert_eq!(added(end, &base, &before).unwrap(), None);
        let other = pieces(500..505);
        assert_eq!(added(&other, &base, &before).unwrap(), None);
    }

    /// Answers each request with the next of `answers`, and counts them.
    fn site(answers: Vec<String>) -> (url::Url, Arc<AtomicU64>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/list.m3u8", listener.local_addr().unwrap());
        let asked = Arc::new(AtomicU64::new(0));
        let count = asked.clone();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                count.fetch_add(1, Ordering::Relaxed);
                let request = BufReader::new(stream.try_clone().unwrap());
                let lines = request.lines().map_while(Result::ok);
                lines.take_while(|line| !line.is_empty()).for_each(drop);
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        (url::Url::parse(&address).unwrap(), asked)
    }

    fn said(status: &str, body: &str) -> String {
        let length = body.len();
        format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
    }

    fn recording(link: url::Url) -> Recording {
        Recording {
            headers: HeaderMap::new(),
            pieces: Pieces::Listed(Listed {
                link,
                parts: Mutex::default(),
                size: Mutex::new(0),
                runs: Mutex::default(),
            }),
            refreshed: Mutex::new(Instant::now()),
            used: Mutex::new(Instant::now()),
        }
    }

    #[test]
    fn a_site_that_fails_for_a_moment_is_asked_again() {
        let failed = said("500 Internal Server Error", "");
        let (link, asked) = site(vec![failed.clone(), failed, said("200 OK", "here")]);
        let answer = recording(link.clone()).get(link.as_str(), None).unwrap();
        assert_eq!(answer.text().unwrap(), "here");
        assert_eq!(asked.load(Ordering::Relaxed), 3);
        // What isn't there isn't asked for again.
        let (link, asked) = site(vec![said("404 Not Found", ""); 2]);
        assert!(recording(link.clone()).get(link.as_str(), None).is_err());
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_long_playlist_is_read_whole_only_once() {
        let before = format!("{HEAD}{}", pieces(0..1000));
        let after = format!("{before}{}", pieces(1000..1003));
        let end = &after[before.len() - OVERLAP as usize..];
        let (link, asked) = site(vec![
            said("200 OK", &before),
            said("206 Partial Content", end),
            // A site that doesn't give parts gives it all.
            said("200 OK", &after),
            said("200 OK", &after),
        ]);
        let recording = recording(link);
        recording.refresh().unwrap();
        assert_eq!(recording.newest(), 999);
        recording.refresh().unwrap();
        assert_eq!(
            (recording.newest(), asked.load(Ordering::Relaxed)),
            (1002, 2)
        );
        recording.refresh().unwrap();
        assert_eq!(recording.newest(), 1002);
    }
}
