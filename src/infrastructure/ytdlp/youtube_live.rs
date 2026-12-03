//! YouTube gives a live stream as separate picture and sound playlists that
//! a player can't use as they are:
//!
//! * each lists the whole last hour in one-second pieces: 5 MB that the
//!   player reads again for every new piece, and can't keep up with;
//! * the sound's timestamps run on another clock than the picture's, so the
//!   player waits forever for the two to meet.
//!
//! This relay, on 127.0.0.1, gives the player short playlists of the newest
//! pieces, and the sound moved onto the picture's clock. A piece's link
//! differs from the next one's only in its number, so the links are made
//! here at the stream's pace: YouTube's playlists are read once.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Pieces in a playlist given to the player.
const LISTED: u64 = 40;
/// A stream nobody asked for in this long is forgotten.
const FORGOTTEN_AFTER: Duration = Duration::from_secs(600);
/// How long a piece that isn't out yet is waited for.
const PIECE_WAIT: Duration = Duration::from_secs(12);
/// MPEG timestamps have 33 bits.
const WRAP: u64 = 1 << 33;
/// Owner of the ID3 frame that says when a piece of HLS sound starts.
const SOUND_TIME: &[u8] = b"com.apple.streaming.transportStreamTimestamp\0";

/// The links of one stream's pieces: `before`, the number, `after`.
#[derive(Debug, Clone, PartialEq)]
struct Pieces {
    before: String,
    after: String,
}

impl Pieces {
    fn link(&self, number: u64) -> String {
        format!("{}{number}{}", self.before, self.after)
    }
}

/// What a YouTube live playlist says.
#[derive(Debug, PartialEq)]
struct Listing {
    target: u64,
    /// Seconds.
    length: f64,
    first: u64,
    last: u64,
    pieces: Pieces,
}

/// `None` unless every piece's link is numbered as YouTube's are.
fn listing(text: &str) -> Option<Listing> {
    let (mut target, mut length, mut first, mut last) = (None, None, None, None);
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            target = value.parse::<u64>().ok();
        } else if let Some(value) = line.strip_prefix("#EXTINF:") {
            length = value.split(',').next()?.trim().parse::<f64>().ok();
        } else if !line.is_empty() && !line.starts_with('#') {
            let number = number_in(line)?;
            first.get_or_insert(number);
            last = Some((number, line));
        }
    }
    let (number, link) = last?;
    let marker = format!("/sq/{number}/");
    let at = link.find(&marker)? + "/sq/".len();
    Some(Listing {
        target: target?.max(1),
        length: length.filter(|length| *length > 0.0)?,
        first: first?,
        last: number,
        pieces: Pieces {
            before: link[..at].to_owned(),
            after: link[at + number.to_string().len()..].to_owned(),
        },
    })
}

/// The number in `…/sq/<number>/…`.
fn number_in(link: &str) -> Option<u64> {
    let rest = &link[link.find("/sq/")? + "/sq/".len()..];
    rest.split('/').next()?.parse().ok()
}

/// When the first picture of an MPEG-TS piece is shown, in 90 kHz ticks.
fn picture_time(piece: &[u8]) -> Option<u64> {
    piece
        .as_chunks::<188>()
        .0
        .iter()
        .filter(|packet| packet[0] == 0x47 && packet[1] & 0x40 != 0 && packet[3] & 0x10 != 0)
        .find_map(|packet| {
            let start = if packet[3] & 0x20 != 0 {
                5 + usize::from(packet[4])
            } else {
                4
            };
            let pes = packet.get(start..)?;
            let shown = pes.len() >= 14
                && pes[..3] == [0, 0, 1]
                && (0xE0..=0xEF).contains(&pes[3])
                && pes[7] & 0x80 != 0;
            shown.then(|| {
                let t = &pes[9..14];
                (u64::from(t[0] >> 1 & 0x07) << 30)
                    | (u64::from(t[1]) << 22)
                    | (u64::from(t[2] >> 1) << 15)
                    | (u64::from(t[3]) << 7)
                    | u64::from(t[4] >> 1)
            })
        })
}

/// Where the 8-byte start time of a piece of sound is, in its leading ID3 tag.
fn sound_time_at(piece: &[u8]) -> Option<usize> {
    if !piece.starts_with(b"ID3") {
        return None;
    }
    let head = &piece[..piece.len().min(512)];
    let at = head
        .windows(SOUND_TIME.len())
        .position(|window| window == SOUND_TIME)?
        + SOUND_TIME.len();
    (at + 8 <= piece.len()).then_some(at)
}

fn sound_time(piece: &[u8]) -> Option<u64> {
    let at = sound_time_at(piece)?;
    Some(u64::from_be_bytes(piece[at..at + 8].try_into().ok()?) % WRAP)
}

/// Moves a piece of sound `offset` 90 kHz ticks later.
fn retime(piece: &mut [u8], offset: u64) -> bool {
    let (Some(at), Some(time)) = (sound_time_at(piece), sound_time(piece)) else {
        return false;
    };
    piece[at..at + 8].copy_from_slice(&((time + offset) % WRAP).to_be_bytes());
    true
}

struct Stream {
    video: Pieces,
    /// The sound's pieces and how much later their timestamps are moved.
    audio: Option<(Pieces, u64)>,
    target: u64,
    length: f64,
    first: u64,
    newest: u64,
    since: Instant,
    used: Instant,
}

impl Stream {
    /// The newest piece out by `now`. YouTube's playlists trail the stream
    /// by several seconds, so counting on from theirs stays behind it.
    fn newest(&self, now: Instant) -> u64 {
        let pieces = now.saturating_duration_since(self.since).as_secs_f64() / self.length;
        self.newest + pieces as u64
    }

    fn playlist(&self, now: Instant, link: impl Fn(u64) -> String) -> String {
        let newest = self.newest(now);
        let start = newest.saturating_sub(LISTED - 1).max(self.first);
        let mut text = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:{start}\n",
            self.target
        );
        for number in start..=newest {
            text.push_str(&format!("#EXTINF:{:.3},\n{}\n", self.length, link(number)));
        }
        text
    }
}

struct Relay {
    address: SocketAddr,
    streams: Mutex<HashMap<u64, Stream>>,
    next: AtomicU64,
}

enum Answer {
    Text(String),
    Piece { link: String, sound: Option<u64> },
    Missing,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Relay {
    /// Started on first use; it runs as long as Cliptera does.
    fn get() -> Result<&'static Relay, String> {
        static RELAY: Mutex<Option<&'static Relay>> = Mutex::new(None);
        let mut slot = lock(&RELAY);
        if let Some(relay) = *slot {
            return Ok(relay);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        let relay: &'static Relay = Box::leak(Box::new(Relay {
            address: listener.local_addr().map_err(|e| e.to_string())?,
            streams: Mutex::default(),
            next: AtomicU64::new(1),
        }));
        std::thread::Builder::new()
            .name("youtube-live".into())
            .spawn(move || relay.serve(listener))
            .map_err(|e| e.to_string())?;
        *slot = Some(relay);
        Ok(relay)
    }

    fn serve(&'static self, listener: TcpListener) {
        let http = match reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
        {
            Ok(http) => http,
            Err(error) => {
                tracing::error!("YouTube live relay can't reach YouTube: {error}");
                return;
            }
        };
        for connection in listener.incoming().flatten() {
            let http = http.clone();
            let _ = std::thread::Builder::new()
                .name("youtube-live-piece".into())
                .spawn(move || {
                    if let Err(error) = self.answer(&http, connection) {
                        tracing::debug!("YouTube live relay: {error}");
                    }
                });
        }
    }

    fn answer(
        &self,
        http: &reqwest::blocking::Client,
        mut connection: TcpStream,
    ) -> std::io::Result<()> {
        connection.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut reader = BufReader::new(connection.try_clone()?);
        let mut request = String::new();
        reader.read_line(&mut request)?;
        // Nothing else in the request matters.
        let mut line = String::new();
        while reader.read_line(&mut line)? > 2 {
            line.clear();
        }
        let path = request.split_whitespace().nth(1).unwrap_or_default();
        let (status, kind, body) = match self.route(path, Instant::now()) {
            Answer::Text(text) => ("200 OK", "application/vnd.apple.mpegurl", text.into_bytes()),
            Answer::Piece { link, sound } => match fetch(http, &link) {
                Some(mut piece) => {
                    if let Some(offset) = sound {
                        retime(&mut piece, offset);
                    }
                    ("200 OK", "application/octet-stream", piece)
                }
                None => ("404 Not Found", "text/plain", Vec::new()),
            },
            Answer::Missing => ("404 Not Found", "text/plain", Vec::new()),
        };
        write!(
            connection,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Cache-Control: no-cache\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        connection.write_all(&body)?;
        connection.flush()
    }

    /// `/<stream>/video.m3u8`, `/<stream>/audio.m3u8`,
    /// `/<stream>/video/<number>.ts` and `/<stream>/audio/<number>.aac`.
    fn route(&self, path: &str, now: Instant) -> Answer {
        let mut parts = path.trim_start_matches('/').split('/');
        let (Some(id), Some(what)) = (
            parts.next().and_then(|id| id.parse::<u64>().ok()),
            parts.next(),
        ) else {
            return Answer::Missing;
        };
        let mut streams = lock(&self.streams);
        let Some(stream) = streams.get_mut(&id) else {
            return Answer::Missing;
        };
        stream.used = now;
        let local = |kind: &str, number: u64, extension: &str| {
            format!("http://{}/{id}/{kind}/{number}.{extension}", self.address)
        };
        let mut number = |extension: &str| {
            parts
                .next()
                .and_then(|name| name.strip_suffix(extension))
                .and_then(|number| number.parse::<u64>().ok())
        };
        match (what, &stream.audio) {
            ("video.m3u8", _) => Answer::Text(stream.playlist(now, |n| local("video", n, "ts"))),
            ("audio.m3u8", Some(_)) => {
                Answer::Text(stream.playlist(now, |n| local("audio", n, "aac")))
            }
            ("video", _) => match number(".ts") {
                Some(n) => Answer::Piece {
                    link: stream.video.link(n),
                    sound: None,
                },
                None => Answer::Missing,
            },
            ("audio", Some((pieces, offset))) => match number(".aac") {
                Some(n) => Answer::Piece {
                    link: pieces.link(n),
                    sound: Some(*offset),
                },
                None => Answer::Missing,
            },
            _ => Answer::Missing,
        }
    }
}

/// A piece not out yet is asked for again until it is.
fn fetch(http: &reqwest::blocking::Client, link: &str) -> Option<Vec<u8>> {
    let deadline = Instant::now() + PIECE_WAIT;
    loop {
        let piece = http
            .get(link)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .and_then(|response| response.bytes());
        match piece {
            Ok(piece) => return Some(piece.to_vec()),
            Err(error) if Instant::now() >= deadline => {
                tracing::warn!("YouTube live piece unavailable: {error}");
                return None;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

async fn text(http: &reqwest::Client, link: &str) -> Result<String, String> {
    let response = http.get(link).send().await.map_err(|e| e.to_string())?;
    let response = response.error_for_status().map_err(|e| e.to_string())?;
    response.text().await.map_err(|e| e.to_string())
}

async fn bytes(http: &reqwest::Client, link: &str) -> Result<Vec<u8>, String> {
    let response = http.get(link).send().await.map_err(|e| e.to_string())?;
    let response = response.error_for_status().map_err(|e| e.to_string())?;
    Ok(response.bytes().await.map_err(|e| e.to_string())?.to_vec())
}

/// Local links for a YouTube live stream's picture playlist and, when it
/// comes separately, its sound's.
pub async fn relay(video: &str, audio: Option<&str>) -> Result<(String, Option<String>), String> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let (video_text, audio_text) = tokio::join!(text(&http, video), async {
        match audio {
            Some(link) => text(&http, link).await.map(Some),
            None => Ok(None),
        }
    });
    let unlike = "a playlist unlike YouTube's";
    let video = listing(&video_text?).ok_or(unlike)?;
    let audio = match audio_text? {
        Some(text) => Some(listing(&text).ok_or(unlike)?),
        None => None,
    };
    let newest = audio
        .as_ref()
        .map_or(video.last, |a| a.last.min(video.last));
    let first = audio
        .as_ref()
        .map_or(video.first, |a| a.first.max(video.first));
    let audio = match audio {
        Some(audio) => {
            let (picture, sound) = (video.pieces.link(newest), audio.pieces.link(newest));
            let (picture, sound) = tokio::join!(bytes(&http, &picture), bytes(&http, &sound));
            let picture = picture_time(&picture?).ok_or("no picture time")?;
            let sound = sound_time(&sound?).ok_or("no sound time")?;
            let offset = (picture + WRAP - sound) % WRAP;
            let shift = if offset > WRAP / 2 {
                offset as f64 - WRAP as f64
            } else {
                offset as f64
            };
            tracing::info!(
                "YouTube live sound moved {:+.3} s onto the picture's clock",
                shift / 90_000.0
            );
            Some((audio.pieces, offset))
        }
        None => None,
    };
    let separate = audio.is_some();
    let relay = Relay::get()?;
    let id = relay.next.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now();
    let mut streams = lock(&relay.streams);
    streams.retain(|_, stream| now.duration_since(stream.used) < FORGOTTEN_AFTER);
    streams.insert(
        id,
        Stream {
            video: video.pieces,
            audio,
            target: video.target,
            length: video.length,
            first,
            newest,
            since: now,
            used: now,
        },
    );
    let base = format!("http://{}/{id}", relay.address);
    Ok((
        format!("{base}/video.m3u8"),
        separate.then(|| format!("{base}/audio.m3u8")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts_piece(time: u64) -> Vec<u8> {
        let mut packet = vec![0x47, 0x41, 0x00, 0x10, 0, 0, 1, 0xE0, 0, 0, 0x80, 0x80, 5];
        packet.extend([
            0x21 | ((time >> 29) & 0x0E) as u8,
            (time >> 22) as u8,
            ((time >> 14) & 0xFE) as u8 | 1,
            (time >> 7) as u8,
            ((time << 1) & 0xFE) as u8 | 1,
        ]);
        packet.resize(188, 0xFF);
        let mut piece = vec![0x47, 0x40, 0x00, 0x10];
        piece.resize(188, 0xFF);
        piece.extend(packet);
        piece
    }

    fn sound_piece(time: u64) -> Vec<u8> {
        let mut piece = b"ID3\x03\x00\x00\x00\x00\x00\x3fPRIV\x00\x00\x00\x35\x00\x00".to_vec();
        piece.extend(SOUND_TIME);
        piece.extend(time.to_be_bytes());
        piece.extend([0xFF, 0xF1, 0x50, 0x80]);
        piece
    }

    fn playlist(link: &str, first: u64, last: u64, length: &str) -> String {
        let mut text = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{first}\n"
        );
        for n in first..=last {
            text.push_str(&format!(
                "#EXT-X-DATERANGE:ID=\"{n}\"\n#EXTINF:{length},\n{link}/sq/{n}/dur/1.000/file/seg.ts\n"
            ));
        }
        text
    }

    #[test]
    fn a_youtube_playlist_gives_the_links_of_every_piece() {
        let found = listing(&playlist(
            "https://rr1.googlevideo.com/videoplayback/id/x",
            7,
            9,
            "1.0",
        ));
        assert_eq!(
            found,
            Some(Listing {
                target: 1,
                length: 1.0,
                first: 7,
                last: 9,
                pieces: Pieces {
                    before: "https://rr1.googlevideo.com/videoplayback/id/x/sq/".into(),
                    after: "/dur/1.000/file/seg.ts".into(),
                },
            })
        );
        let pieces = found.unwrap().pieces;
        assert_eq!(
            pieces.link(12),
            "https://rr1.googlevideo.com/videoplayback/id/x/sq/12/dur/1.000/file/seg.ts"
        );
        assert_eq!(
            listing("#EXTM3U\n#EXTINF:1.0,\nhttps://cdn/seg-1.ts\n"),
            None
        );
    }

    #[test]
    fn the_player_is_given_the_newest_pieces_at_the_streams_pace() {
        let now = Instant::now();
        let stream = Stream {
            video: Pieces {
                before: "v/".into(),
                after: ".ts".into(),
            },
            audio: None,
            target: 1,
            length: 1.0,
            first: 100,
            newest: 102,
            since: now - Duration::from_millis(2500),
            used: now,
        };
        let text = stream.playlist(now, |n| format!("p{n}"));
        assert!(text.contains("#EXT-X-MEDIA-SEQUENCE:100\n"), "{text}");
        assert!(text.ends_with("p103\n#EXTINF:1.000,\np104\n"), "{text}");
        let later = stream.playlist(now + Duration::from_secs(100), |n| format!("p{n}"));
        assert!(later.contains("#EXT-X-MEDIA-SEQUENCE:165\n"), "{later}");
        assert_eq!(later.matches("#EXTINF").count(), LISTED as usize);
    }

    #[test]
    fn sound_is_moved_onto_the_pictures_clock() {
        assert_eq!(picture_time(&ts_piece(506_565_000)), Some(506_565_000));
        assert_eq!(picture_time(&ts_piece(WRAP - 1)), Some(WRAP - 1));
        assert_eq!(picture_time(&[0x47; 100]), None);

        let mut piece = sound_piece(1_978_767);
        assert_eq!(sound_time(&piece), Some(1_978_767));
        assert!(retime(&mut piece, 504_586_233));
        assert_eq!(sound_time(&piece), Some(506_565_000));
        assert!(retime(&mut piece, WRAP - 506_565_000 + 5));
        assert_eq!(sound_time(&piece), Some(5));
        assert!(!retime(&mut [0xFF, 0xF1, 0x50], 1));
    }

    /// A stand-in for YouTube: playlists, then pieces by their number.
    fn youtube() -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let links = base.clone();
        std::thread::spawn(move || {
            for mut connection in listener.incoming().flatten() {
                let mut request = String::new();
                let mut reader = BufReader::new(connection.try_clone().unwrap());
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let path = request.split_whitespace().nth(1).unwrap().to_owned();
                let n = number_in(&path).unwrap_or(0);
                let body = match path.as_str() {
                    // Long pieces: the newest stays the newest while tested.
                    "/v.m3u8" => playlist(&format!("{links}/v"), 40, 50, "30.0").into_bytes(),
                    "/a.m3u8" => playlist(&format!("{links}/a"), 41, 49, "30.0").into_bytes(),
                    p if p.starts_with("/v/") => ts_piece(90_000 * n + 450_000_000),
                    p if p.starts_with("/a/") => sound_piece(90_000 * n),
                    _ => Vec::new(),
                };
                let _ = write!(
                    connection,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = connection.write_all(&body);
            }
        });
        base
    }

    #[test]
    fn a_live_stream_is_relayed_with_its_sound_in_time() {
        let youtube = youtube();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (video, audio) = runtime
            .block_on(relay(
                &format!("{youtube}/v.m3u8"),
                Some(&format!("{youtube}/a.m3u8")),
            ))
            .unwrap();
        let audio = audio.unwrap();
        let get = |link: &str| {
            reqwest::blocking::get(link)
                .unwrap()
                .bytes()
                .unwrap()
                .to_vec()
        };
        let pictures = String::from_utf8(get(&video)).unwrap();
        let sounds = String::from_utf8(get(&audio)).unwrap();
        // Both end with the newest piece the two have.
        assert!(
            pictures.contains("#EXT-X-MEDIA-SEQUENCE:41\n"),
            "{pictures}"
        );
        assert!(pictures.trim_end().ends_with("/video/49.ts"), "{pictures}");
        assert!(sounds.trim_end().ends_with("/audio/49.aac"), "{sounds}");

        let picture = get(pictures.lines().last().unwrap());
        assert_eq!(picture_time(&picture), Some(90_000 * 49 + 450_000_000));
        let sound = get(sounds.lines().last().unwrap());
        assert_eq!(sound_time(&sound), picture_time(&picture));
        assert_eq!(
            get(&video.replace("video.m3u8", "nothing")),
            Vec::<u8>::new()
        );
    }
}
