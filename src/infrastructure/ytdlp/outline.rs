//! The outline of a long online video that comes in pieces, as Twitch's and
//! Kick's do: the beginning of each piece, which has a keyframe. Copied whole,
//! even the smallest version of a stream of hours is hundreds of megabytes; its
//! outline is there in seconds, and has a picture for every place on the track.
//!
//! It is written down as a playlist of its own, whose pieces end early.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RANGE};
use reqwest::{Client, Response};
use tokio::task::JoinSet;

use super::small::{failed, folder};
use crate::services::playback::Pieces;
use crate::services::source::{CopyReady, SourceError};
use crate::services::thumbnails::{Footage, SmallCopy};

/// More places than a track has pixels are of no use.
const MOST: usize = 1000;
/// Every so many of them come first, so that there soon is something of
/// everywhere.
const ROUGHLY: usize = 8;
/// A second of the video holds its first keyframe a few times over; at least
/// and at most so much is asked for.
const LEAST_BYTES: u64 = 32 << 10;
const MOST_BYTES: u64 = 256 << 10;
/// Asked for at once.
const AT_ONCE: usize = 8;
/// A site sometimes leaves a request unanswered: it is asked again soon.
const PATIENCE: Duration = Duration::from_secs(5);
const TRIES: u32 = 3;
/// The playlist of a day is a few megabytes.
const LONGEST_LIST: u64 = 32 << 20;

fn client() -> Result<&'static Client, SourceError> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let client = Client::builder().connect_timeout(PATIENCE);
            client.build().map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(failed)
}

/// One piece of the video.
#[derive(Debug, Clone, PartialEq)]
struct Piece {
    link: url::Url,
    /// Seconds.
    start: f64,
    length: f64,
    /// Which of the headers its container needs in front of it.
    header: Option<usize>,
}

#[derive(Debug, Default, PartialEq)]
struct List {
    pieces: Vec<Piece>,
    headers: Vec<url::Url>,
}

/// Reads a playlist. An error if its pieces can't be cut short like this.
fn read(text: &str, base: &url::Url) -> Result<List, String> {
    let link = |text: &str| {
        let link = base.join(text).map_err(|error| error.to_string())?;
        match link.scheme() {
            "http" | "https" => Ok(link),
            _ => Err("a piece that isn't on the web".to_owned()),
        }
    };
    let mut list = List::default();
    let (mut start, mut length, mut header) = (0.0, None, None);
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("#EXTINF:") {
            let value = value.split(',').next().unwrap_or_default().trim();
            let value = value.parse::<f64>().ok();
            length = value.filter(|n| n.is_finite() && *n >= 0.0);
        } else if let Some(value) = line.strip_prefix("#EXT-X-MAP:") {
            let uri = value.split_once("URI=\"").map(|(_, rest)| rest);
            let (uri, _) = uri
                .and_then(|rest| rest.split_once('"'))
                .ok_or("a header without a link")?;
            if value.contains("BYTERANGE") {
                return Err("its pieces share a file".into());
            }
            let uri = link(uri)?;
            let known = list.headers.iter().position(|known| *known == uri);
            header = Some(known.unwrap_or_else(|| {
                list.headers.push(uri);
                list.headers.len() - 1
            }));
        } else if line.starts_with("#EXT-X-BYTERANGE") {
            return Err("its pieces share a file".into());
        } else if line.starts_with("#EXT-X-KEY") && !line.contains("METHOD=NONE") {
            return Err("its pieces are locked".into());
        } else if line.starts_with("#EXT-X-STREAM-INF") {
            return Err("it is a list of versions".into());
        } else if !line.is_empty() && !line.starts_with('#') {
            let length = length.take().ok_or("a piece without a length")?;
            list.pieces.push(Piece {
                link: link(line)?,
                start,
                length,
                header,
            });
            start += length;
        }
    }
    match list.pieces.is_empty() {
        true => Err("there is nothing in its playlist".into()),
        false => Ok(list),
    }
}

/// The playlist of the outline: `there` are the pieces it has, the first of all
/// among them. Each lasts until the next.
fn written(list: &List, there: &[usize]) -> String {
    let end = list
        .pieces
        .last()
        .map_or(0.0, |last| last.start + last.length);
    let start = |at: usize| there.get(at).map_or(end, |piece| list.pieces[*piece].start);
    let lasts: Vec<f64> = (0..there.len())
        .map(|at| start(at + 1) - start(at))
        .collect();
    let longest = lasts.iter().copied().fold(1.0, f64::max);
    let mut text = format!(
        "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:{:.0}\n\
         #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n",
        longest.ceil()
    );
    let mut header = None;
    for (piece, lasts) in there.iter().zip(lasts) {
        let needs = list.pieces[*piece].header;
        if let Some(needed) = needs.filter(|_| needs != header) {
            let _ = writeln!(text, "#EXT-X-MAP:URI=\"{}\"", header_name(needed));
        }
        header = needs;
        let name = piece_name(*piece, needs.is_some());
        let _ = writeln!(text, "#EXTINF:{lasts:.3},\n{name}");
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

fn header_name(header: usize) -> String {
    format!("header{header}.mp4")
}

fn piece_name(piece: usize, with_header: bool) -> String {
    let kind = if with_header { "mp4" } else { "ts" };
    format!("piece{piece}.{kind}")
}

fn headers(lines: &[String]) -> HeaderMap {
    let header = |line: &String| {
        let (name, value) = line.split_once(": ")?;
        let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
        Some((name, HeaderValue::from_str(value).ok()?))
    };
    lines.iter().filter_map(header).collect()
}

/// The first `most` bytes at `link`, or fewer if there aren't as many.
async fn first(link: &url::Url, headers: &HeaderMap, most: u64) -> Result<Vec<u8>, String> {
    let once = || async {
        let request = client().map_err(|error| error.to_string())?;
        let request = request.get(link.clone()).headers(headers.clone());
        let answer = request.header(RANGE, format!("bytes=0-{}", most - 1));
        let answer = answer.send().await.and_then(Response::error_for_status);
        let mut answer = answer.map_err(|error| error.without_url().to_string())?;
        let mut bytes = Vec::new();
        // A site may send more than was asked for.
        while (bytes.len() as u64) < most {
            match answer.chunk().await {
                Ok(Some(more)) => bytes.extend_from_slice(&more),
                Ok(None) => break,
                Err(error) => return Err(error.without_url().to_string()),
            }
        }
        bytes.truncate(most as usize);
        Ok(bytes)
    };
    let mut reason = String::new();
    for _ in 0..TRIES {
        match tokio::time::timeout(PATIENCE, once()).await {
            Ok(Ok(bytes)) => return Ok(bytes),
            Ok(Err(error)) => reason = error,
            Err(_) => reason = "no answer".into(),
        }
    }
    Err(reason)
}

/// Copies the beginnings of `pieces` into `folder`. Which of them are there.
async fn fetch(
    list: &List,
    pieces: impl Iterator<Item = usize>,
    asked_with: &HeaderMap,
    most: u64,
    folder: &Path,
) -> Vec<usize> {
    let mut pieces = pieces.peekable();
    let (mut running, mut there) = (JoinSet::new(), Vec::new());
    loop {
        while let Some(piece) = pieces.next_if(|_| running.len() < AT_ONCE) {
            let Piece { link, header, .. } = list.pieces[piece].clone();
            let path = folder.join(piece_name(piece, header.is_some()));
            let asked_with = asked_with.clone();
            running.spawn(async move {
                let bytes = first(&link, &asked_with, most).await?;
                let written = tokio::fs::write(path, bytes).await;
                written.map(|()| piece).map_err(|error| error.to_string())
            });
        }
        match running.join_next().await {
            Some(Ok(Ok(piece))) => there.push(piece),
            Some(Ok(Err(reason))) => tracing::debug!("A piece isn't there: {reason}"),
            Some(Err(_)) => {}
            None => return there,
        }
    }
}

/// Makes the outline of `video`: roughly at first, then with all it gets.
pub(super) async fn copy(video: &Pieces, ready: &CopyReady) -> Result<(), SourceError> {
    copy_into(folder()?, video, ready).await
}

pub(crate) async fn copy_into(
    folder: tempfile::TempDir,
    video: &Pieces,
    ready: &CopyReady,
) -> Result<(), SourceError> {
    let asked_with = headers(&video.list.headers);
    let link = url::Url::parse(&video.list.url).map_err(failed)?;
    let text = first(&link, &asked_with, LONGEST_LIST)
        .await
        .map_err(failed)?;
    let list = read(&String::from_utf8_lossy(&text), &link).map_err(failed)?;
    let folder = std::sync::Arc::new(folder);
    for (n, header) in list.headers.iter().enumerate() {
        let bytes = first(header, &asked_with, MOST_BYTES)
            .await
            .map_err(failed)?;
        let written = tokio::fs::write(folder.path().join(header_name(n)), bytes).await;
        written.map_err(failed)?;
    }
    let most = video.bytes_a_second.clamp(LEAST_BYTES, MOST_BYTES);
    let step = list.pieces.len().div_ceil(MOST);
    let wanted: Vec<usize> = (0..list.pieces.len()).step_by(step).collect();
    let mut there: Vec<usize> = Vec::new();
    for rough in [true, false] {
        let round = wanted.iter().enumerate();
        let round = round.filter(|(n, _)| (n % ROUGHLY == 0) == rough);
        let round: Vec<usize> = round.map(|(_, piece)| *piece).collect();
        let asked = round.len();
        let came = fetch(&list, round.into_iter(), &asked_with, most, folder.path()).await;
        // Without the first the others would be at wrong places, and with
        // many missing something else is wrong.
        if came.len() * 4 < asked * 3 || (rough && !came.contains(&0)) {
            return Err(failed("its pieces aren't given"));
        }
        there.extend(came);
        there.sort_unstable();
        let file = folder.path().join(format!("{}.m3u8", there.len()));
        let text = written(&list, &there);
        tokio::fs::write(&file, text).await.map_err(failed)?;
        let online = video.list.clone();
        ready(SmallCopy::new(
            Footage::Outline { file, online },
            folder.clone(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> url::Url {
        url::Url::parse("https://cdn.example/v/160p/index.m3u8?sig=1").unwrap()
    }

    #[test]
    fn a_long_playlist_is_read_and_written_down_shorter() {
        // As Twitch writes them.
        let text = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n\
            #EXT-X-PLAYLIST-TYPE:EVENT\n#EXT-X-MAP:URI=\"init-0.mp4\"\n\
            #EXT-X-PROGRAM-DATE-TIME:2026-12-02T18:55:26.832Z\n#EXTINF:10.000,\n0.mp4\n\
            #EXTINF:10.000,live\n1.mp4\n#EXTINF:4.5,\n2.mp4\n\
            #EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"init-1.mp4\"\n#EXTINF:10.000,\n3.mp4\n\
            #EXTINF:10.000,\n../other/4.mp4\n#EXT-X-ENDLIST\n";
        let list = read(text, &base()).unwrap();
        assert_eq!(list.headers.len(), 2);
        let last = list.pieces.last().unwrap();
        assert_eq!(last.link.as_str(), "https://cdn.example/v/other/4.mp4");
        assert_eq!((last.start, last.header), (34.5, Some(1)));
        // One was not given: the one before it lasts longer, and every other
        // stays at its time.
        assert_eq!(
            written(&list, &[0, 2, 3, 4]),
            "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:20\n\
             #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n\
             #EXT-X-MAP:URI=\"header0.mp4\"\n#EXTINF:20.000,\npiece0.mp4\n\
             #EXTINF:4.500,\npiece2.mp4\n\
             #EXT-X-MAP:URI=\"header1.mp4\"\n#EXTINF:10.000,\npiece3.mp4\n\
             #EXTINF:10.000,\npiece4.mp4\n#EXT-X-ENDLIST\n"
        );
        // As Kick writes them.
        let plain = read(
            "#EXTM3U\n#EXTINF:12.5,\n0.ts\n#EXTINF:12.5,\n1.ts\n",
            &base(),
        )
        .unwrap();
        let text = written(&plain, &[0, 1]);
        assert!(
            !text.contains("MAP") && text.contains("piece1.ts"),
            "{text}"
        );
    }

    #[test]
    fn what_cannot_be_cut_short_is_left() {
        for text in [
            "#EXTM3U\n",
            "#EXTM3U\n0.ts\n",
            "#EXTM3U\n#EXTINF:nan,\n0.ts\n",
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n160p.m3u8\n",
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:1,\n0.ts\n",
            "#EXTM3U\n#EXTINF:1,\n#EXT-X-BYTERANGE:10@0\n0.ts\n",
            "#EXTM3U\n#EXT-X-MAP:URI=\"i.mp4\",BYTERANGE=\"9@0\"\n#EXTINF:1,\n0.mp4\n",
            "#EXTM3U\n#EXTINF:1,\nfile:///etc/passwd\n",
        ] {
            assert!(read(text, &base()).is_err(), "{text}");
        }
    }
}
