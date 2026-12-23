//! The small pictures of the Clip Range: what is under the pointer, or where
//! the mark or a handle is dragged to.
//!
//! A [`ThumbnailReader`] takes them, one at a time and without blocking. The
//! pointer asks for hundreds of places a second; only where it is now counts:
//!
//! * One picture is on its way at most. What was passed meanwhile is never
//!   asked for, so nothing queues up.
//! * Far from what is known, the keyframe before the place comes first: it
//!   takes a fraction of the time. The very frame follows.
//! * An exact picture still on its way for a place the pointer has left far
//!   behind is ended by the next.
//! * The preview goes first: while it is on its way somewhere no exact picture
//!   is taken, as both would decode at once and each wait for the other.
//! * Every picture is kept, by its video and its place on a grid of
//!   [`PLACES`], until [`KEPT_BYTES`] are full: the one not used for the
//!   longest goes first.
//!
//! An online video has them, too, from the smallest version its site offers:
//! read over the network at first, then from a [`SmallCopy`]. Its preview may
//! take seconds to get somewhere, so there the small picture goes first and
//! stands in ([`Thumbnails::go`]). A live stream has none.
//!
//! Neighbours aren't fetched in advance: each would cost a decoded group of
//! pictures, and a keyframe is there within a few hundredths of a second.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::playback::{PlaybackError, VideoFrame};
use crate::domain::{Media, Timecode};

/// A video has pictures at so many places: about one for each pixel of the
/// track, never more than one for each of its frames.
const PLACES: u64 = 1000;
/// All pictures kept, about two hundred.
const KEPT_BYTES: usize = 48 << 20;
/// A picture stands in for a place at most this far from it, as a share of
/// the video and in time, until the right one comes.
const NEAR_SHARE: u64 = 40;
const NEAR: Timecode = Timecode::from_millis(10_000);
/// A picture that hasn't come after this long won't.
const LOST: Duration = Duration::from_secs(10);
/// Unused for this long, the reader gives back its memory and its decoder.
const IDLE: Duration = Duration::from_secs(20);
/// The preview is given way for this long at most: it may never get there.
const WAY: Duration = Duration::from_secs(3);
/// A very frame that comes over the network is asked for once the pointer has
/// rested this long: a drag would start a download for every place passed.
const REST: Duration = Duration::from_millis(120);

/// What a [`ThumbnailReader`] answers.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumbnail {
    /// As it was asked for.
    pub ticket: u64,
    /// The time of the frame it is of.
    pub at: Timecode,
    /// `None` if the video can't be read.
    pub frame: Option<VideoFrame>,
}

/// Takes small pictures of one video. Nothing blocks: each answer arrives as
/// a [`Thumbnail`] event.
pub trait ThumbnailReader: Send {
    /// Opens `footage` in place of the video before.
    fn open(&mut self, footage: &Footage) -> Result<(), PlaybackError>;
    /// Asks for the frame at `at` (`exact`), or for the keyframe before it.
    /// What was asked for before and hasn't come may never come.
    fn take(&mut self, at: Timecode, exact: bool, ticket: u64) -> Result<(), PlaybackError>;
    fn set_hardware_decoding(&mut self, _on: bool) {}
}

/// Makes a reader once the first picture is wanted, and again after the last
/// one was let go.
pub type ThumbnailFactory =
    Box<dyn FnMut() -> Result<Box<dyn ThumbnailReader>, PlaybackError> + Send>;

/// Where a video is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Footage {
    File(PathBuf),
    Online(Online),
    /// A keyframe every few seconds in `file`, there at once; the very frames
    /// come from `online`.
    Outline {
        file: PathBuf,
        online: Online,
    },
}

/// Over the network: a picture takes from a tenth of a second to a few.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Online {
    pub url: String,
    pub headers: Vec<String>,
    /// The site slows down whoever asks for all that follows at once, as
    /// YouTube does: it is asked for a little at a time.
    pub by_piece: bool,
}

impl Footage {
    /// Whether the very frames come over the network.
    fn far(&self) -> bool {
        !matches!(self, Self::File(_))
    }
}

/// A small version of an online video on this computer, with which its
/// pictures take milliseconds. It is deleted when nobody uses it any more.
#[derive(Debug)]
pub struct SmallCopy {
    footage: Footage,
    _folder: Arc<tempfile::TempDir>,
}

impl SmallCopy {
    /// The files of `footage` are in `folder`, which goes with the last copy
    /// in it.
    pub fn new(footage: Footage, folder: Arc<tempfile::TempDir>) -> Self {
        Self {
            footage,
            _folder: folder,
        }
    }

    pub fn footage(&self) -> Footage {
        self.footage.clone()
    }
}

impl PartialEq for SmallCopy {
    fn eq(&self, other: &Self) -> bool {
        self.footage == other.footage
    }
}

/// A video that has pictures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Video {
    footage: Arc<Footage>,
    /// Tells it from others, and from what was at the same path before. The
    /// same wherever an online video is read from: its pictures are, too.
    id: u64,
    length: Timecode,
    /// Between two places.
    step: Timecode,
}

impl Video {
    /// `None` without a picture or a length.
    pub fn of(media: &Media) -> Option<Self> {
        let length = media.duration.filter(|length| *length > Timecode::ZERO)?;
        if !media.has_video() {
            return None;
        }
        let mut id = DefaultHasher::new();
        (&media.path, media.size_bytes, length).hash(&mut id);
        let rate = media.frame_rate().map(|rate| rate.as_f64());
        let footage = Footage::File(media.path.clone());
        Some(Self::new(id.finish(), length, rate, footage))
    }

    /// The video of the link `page`, read from `footage`. `None` without a
    /// length, as a live stream is.
    pub fn online(
        page: &str,
        length: Option<Timecode>,
        rate: Option<f64>,
        footage: Footage,
    ) -> Option<Self> {
        let length = length.filter(|length| *length > Timecode::ZERO)?;
        let mut id = DefaultHasher::new();
        ("online", page, length).hash(&mut id);
        Some(Self::new(id.finish(), length, rate, footage))
    }

    fn new(id: u64, length: Timecode, rate: Option<f64>, footage: Footage) -> Self {
        let rate = rate.filter(|rate| rate.is_finite() && *rate >= 1.0);
        let frame = (1_000_000.0 / rate.unwrap_or(30.0)).round() as u64;
        Self {
            footage: Arc::new(footage),
            id,
            length,
            step: Timecode::from_micros((length.as_micros() / PLACES).max(frame)),
        }
    }

    /// The place nearest to `at`; what is past the end is the end.
    fn place(&self, at: Timecode) -> Place {
        let step = self.step.as_micros();
        let at = at.min(self.length).as_micros();
        let index = (at + step / 2) / step;
        Place {
            video: self.id,
            index,
            at: Timecode::from_micros(index * step).min(self.length),
        }
    }

    /// Whether a picture of `a` is one of `b`, too: at most a place beside it,
    /// as the frame shown for a time may be the next one.
    pub fn same_place(&self, a: Timecode, b: Timecode) -> bool {
        self.place(a).index.abs_diff(self.place(b).index) <= 1
    }

    fn near(&self) -> u64 {
        (self.length.as_micros() / NEAR_SHARE).min(NEAR.as_micros())
    }
}

/// Where a picture is of: the key it is kept by, and its time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    video: u64,
    index: u64,
    at: Timecode,
}

fn apart(a: Timecode, b: Timecode) -> u64 {
    a.as_micros().abs_diff(b.as_micros())
}

struct Picture {
    video: u64,
    /// The frame's time.
    at: Timecode,
    /// Its place, if it is the very frame there.
    index: Option<u64>,
    /// A keyframe: there is none between it and this.
    until: Timecode,
    frame: Arc<VideoFrame>,
    used: u64,
}

impl Picture {
    fn is_at(&self, place: Place) -> bool {
        self.video == place.video && self.index == Some(place.index)
    }

    /// Whether it can stand in for `place` until the right one comes.
    fn stands_in(&self, place: Place, near: u64) -> bool {
        self.video == place.video
            && (apart(self.at, place.at) <= near
                || (self.at <= place.at
                    && place.at.as_micros() <= self.until.as_micros().saturating_add(near)))
    }
}

/// The pictures kept, no more than fit.
struct Kept {
    pictures: Vec<Picture>,
    limit: usize,
    clock: u64,
}

impl Kept {
    fn bytes(&self) -> usize {
        self.pictures.iter().map(|p| p.frame.rgba.len()).sum()
    }

    fn put(&mut self, mut picture: Picture) {
        self.clock += 1;
        picture.used = self.clock;
        // A picture that is there already is replaced: a keyframe reaches as
        // far as both together.
        self.pictures.retain(|old| {
            let same = old.video == picture.video
                && old.index == picture.index
                && (old.index.is_some() || old.at == picture.at);
            if same {
                picture.until = picture.until.max(old.until);
            }
            !same
        });
        self.pictures.push(picture);
        let mut bytes = self.bytes();
        while bytes > self.limit && self.pictures.len() > 1 {
            let oldest = self.pictures.iter().enumerate().min_by_key(|(_, p)| p.used);
            let Some((at, _)) = oldest else { break };
            bytes -= self.pictures.swap_remove(at).frame.rgba.len();
        }
    }

    fn has(&self, place: Place) -> bool {
        self.pictures.iter().any(|p| p.is_at(place))
    }

    fn has_near(&self, place: Place, near: u64) -> bool {
        self.pictures.iter().any(|p| p.stands_in(place, near))
    }

    /// The very frame at `place`.
    fn exact(&mut self, place: Place) -> Option<Arc<VideoFrame>> {
        let found = self.pictures.iter_mut().find(|p| p.is_at(place))?;
        self.clock += 1;
        found.used = self.clock;
        Some(found.frame.clone())
    }

    /// The very frame at `place`, or the nearest there is meanwhile.
    fn best(&mut self, place: Place, near: u64) -> Option<Arc<VideoFrame>> {
        if let Some(exact) = self.exact(place) {
            return Some(exact);
        }
        let candidates = self.pictures.iter_mut();
        let nearest = candidates
            .filter(|p| p.stands_in(place, near))
            .min_by_key(|p| (apart(p.at, place.at), p.index.is_none()))?;
        self.clock += 1;
        nearest.used = self.clock;
        Some(nearest.frame.clone())
    }
}

/// The picture on its way.
struct Asked {
    ticket: u64,
    place: Place,
    exact: bool,
    since: Instant,
}

/// See the [module](self).
pub struct Thumbnails {
    make: ThumbnailFactory,
    hardware: bool,
    reader: Option<Box<dyn ThumbnailReader>>,
    /// The video the reader has open.
    open: Option<Video>,
    /// A video nothing could be had from; it isn't tried again, unless it can
    /// be read from elsewhere.
    unreadable: Option<Video>,
    kept: Kept,
    /// Where the user looks.
    looking: Option<(Video, Place)>,
    /// Since when.
    since: Instant,
    /// Where the preview goes in an online video, until it is there.
    going: Option<(Video, Place)>,
    asked: Option<Asked>,
    /// Until when the preview is given way.
    way: Option<Instant>,
    tickets: u64,
    used: Instant,
}

impl Thumbnails {
    pub fn new(make: ThumbnailFactory) -> Self {
        Self {
            make,
            hardware: false,
            reader: None,
            open: None,
            unreadable: None,
            kept: Kept {
                pictures: Vec::new(),
                limit: KEPT_BYTES,
                clock: 0,
            },
            looking: None,
            since: Instant::now(),
            going: None,
            asked: None,
            way: None,
            tickets: 0,
            used: Instant::now(),
        }
    }

    pub fn set_hardware_decoding(&mut self, on: bool) {
        self.hardware = on;
        if let Some(reader) = &mut self.reader {
            reader.set_hardware_decoding(on);
        }
    }

    /// The user looks at `at` in `video`. Returns the picture to show now, the
    /// best there is; a better one may [come](Self::came).
    pub fn look(&mut self, video: &Video, at: Timecode, now: Instant) -> Option<Arc<VideoFrame>> {
        self.used = now;
        let place = video.place(at);
        if self.looking.as_ref().is_none_or(|(_, was)| *was != place) {
            self.since = now;
        }
        self.looking = Some((video.clone(), place));
        self.go_on(now);
        self.best()
    }

    /// The preview goes somewhere: it gets the processor, or the card. An
    /// exact picture on its way is ended by a quick one.
    pub fn make_way(&mut self, now: Instant) {
        self.way = Some(now + WAY);
        let Some(asked) = self.asked.take_if(|asked| asked.exact) else {
            return;
        };
        let video = self.looking.as_ref().map(|(video, _)| video.clone());
        let video = video.filter(|video| {
            self.open.as_ref() == Some(video)
                && self.reader.is_some()
                && video.id == asked.place.video
        });
        match video {
            Some(video) => self.send(&video, asked.place, false, now),
            // Of a place nobody looks at any more: let come, it nearly is.
            None => self.asked = Some(asked),
        }
    }

    /// The preview goes to `at` in an online video, which may take it seconds.
    /// The small picture of there stands in: returned if it is known, and
    /// otherwise taken before any other, to be [had](Self::stand_in) then.
    pub fn go(&mut self, video: &Video, at: Timecode, now: Instant) -> Option<Arc<VideoFrame>> {
        self.used = now;
        self.going = Some((video.clone(), video.place(at)));
        self.go_on(now);
        self.stand_in()
    }

    /// The picture of where the preview goes, once it is known: the very
    /// frame, or one near it where that would take as long as the preview.
    pub fn stand_in(&mut self) -> Option<Arc<VideoFrame>> {
        let (video, place) = self.going.as_ref()?;
        match video.footage.far() {
            true => self.kept.best(*place, video.near()),
            false => self.kept.exact(*place),
        }
    }

    /// The preview is there: what is missing where the user looks is taken.
    pub fn way_clear(&mut self, now: Instant) {
        let went = self.going.take().is_some();
        if self.way.take().is_some() || went {
            self.go_on(now);
        }
    }

    /// The user looks elsewhere. What is on its way is still kept.
    pub fn look_away(&mut self) {
        self.looking = None;
    }

    /// The best picture there is of where the user looks.
    pub fn best(&mut self) -> Option<Arc<VideoFrame>> {
        let (video, place) = self.looking.as_ref()?;
        self.kept.best(*place, video.near())
    }

    /// Whether there are pictures where the user looks, though none may have
    /// come yet.
    pub fn has_pictures(&self) -> bool {
        let looking = self.looking.as_ref();
        looking.is_some_and(|(video, _)| self.unreadable.as_ref() != Some(video))
    }

    /// The very frame at `at` in `video`, if it is known.
    pub fn exact(&mut self, video: &Video, at: Timecode) -> Option<Arc<VideoFrame>> {
        self.kept.exact(video.place(at))
    }

    /// The reader answered. Whether [`Self::best`] may have changed.
    pub fn came(&mut self, answer: Thumbnail, now: Instant) -> bool {
        // Whatever isn't waited for any more, such as a picture of the video
        // before, is dropped.
        let Some(asked) = self.asked.take_if(|asked| asked.ticket == answer.ticket) else {
            return false;
        };
        let Some(frame) = answer.frame else {
            tracing::debug!("No pictures of this video for the Clip Range");
            self.unreadable = self.open.clone();
            // Where the preview goes may be in another one.
            self.go_on(now);
            return false;
        };
        self.kept.put(Picture {
            video: asked.place.video,
            at: match asked.exact {
                true => asked.place.at,
                // It is the one before, whatever its time says: after a break
                // in a stream that may be of another clock.
                false => answer.at.min(asked.place.at),
            },
            index: asked.exact.then_some(asked.place.index),
            until: match asked.exact {
                true => asked.place.at,
                false => asked.place.at,
            },
            frame: Arc::new(frame),
            used: 0,
        });
        self.go_on(now);
        true
    }

    /// Asks for what is missing where the user looks, if anything.
    fn go_on(&mut self, now: Instant) {
        if self.go_ahead(now) {
            return;
        }
        let Some((video, place)) = self.looking.clone() else {
            return;
        };
        if self.unreadable.as_ref() == Some(&video) || self.kept.has(place) {
            return;
        }
        let near = video.near();
        let exact = match &self.asked {
            None => self.kept.has_near(place, near),
            // Lost, or for a place left far behind: a keyframe ends it.
            Some(asked)
                if now.duration_since(asked.since) >= LOST
                    || self.open.as_ref() != Some(&video)
                    || (asked.exact && apart(asked.place.at, place.at) > near) =>
            {
                false
            }
            Some(_) => return,
        };
        if exact && self.way.is_some_and(|until| now < until) {
            return;
        }
        let rests = now.duration_since(self.since) >= REST;
        if exact && video.footage.far() && (!rests || self.going.is_some()) {
            return;
        }
        self.send(&video, place, exact, now);
    }

    /// Asks for the picture where the preview goes, ending whatever else is on
    /// its way. Whether it is still to come.
    fn go_ahead(&mut self, now: Instant) -> bool {
        let Some((video, place)) = self.going.clone() else {
            return false;
        };
        // The very frame, unless the preview is there as soon.
        let exact = !video.footage.far();
        let known = match exact {
            true => self.kept.has(place),
            false => self.kept.has_near(place, video.near()),
        };
        if known || self.unreadable.as_ref() == Some(&video) {
            return false;
        }
        let comes = self.asked.as_ref().is_some_and(|asked| {
            asked.exact == exact
                && asked.place == place
                && self.open.as_ref() == Some(&video)
                && now.duration_since(asked.since) < LOST
        });
        if !comes {
            self.send(&video, place, exact, now);
        }
        self.asked.is_some()
    }

    fn send(&mut self, video: &Video, place: Place, exact: bool, now: Instant) {
        self.tickets += 1;
        let ticket = self.tickets;
        match self.ask(video, place, exact, ticket) {
            Ok(()) => {
                self.asked = Some(Asked {
                    ticket,
                    place,
                    exact,
                    since: now,
                });
            }
            Err(error) => {
                tracing::warn!("No pictures for the Clip Range: {error}");
                self.asked = None;
                self.unreadable = Some(video.clone());
            }
        }
    }

    fn ask(
        &mut self,
        video: &Video,
        place: Place,
        exact: bool,
        ticket: u64,
    ) -> Result<(), PlaybackError> {
        let reader = match &mut self.reader {
            Some(reader) => reader,
            none => {
                let mut reader = (self.make)()?;
                reader.set_hardware_decoding(self.hardware);
                self.open = None;
                none.insert(reader)
            }
        };
        if self.open.as_ref() != Some(video) {
            self.open = None;
            reader.open(&video.footage)?;
            self.open = Some(video.clone());
        }
        reader.take(place.at, exact, ticket)
    }

    /// `video` was opened, perhaps anew: what is kept of it may be of what
    /// the file was before.
    pub fn renew(&mut self, video: &Video) {
        self.kept.pictures.retain(|p| p.video != video.id);
        self.unreadable.take_if(|other| other.id == video.id);
        self.look_away();
        self.going = None;
        self.asked = None;
        self.open.take_if(|other| other.id == video.id);
    }

    /// Asks for what the pointer has rested for, and gives back what isn't
    /// used: called a few times a second.
    pub fn tend(&mut self, now: Instant) {
        self.go_on(now);
        if self.looking.is_none() && self.going.is_none() && now.duration_since(self.used) >= IDLE {
            self.rest();
        }
    }

    /// Lets the reader go, with its file, decoder and memory. The pictures
    /// stay, and the next one wanted makes a new reader.
    pub fn rest(&mut self) {
        self.look_away();
        self.going = None;
        self.asked = None;
        self.open = None;
        if let Some(reader) = self.reader.take() {
            // Its decoder may take a moment to end, which the window hasn't.
            let ending = std::thread::Builder::new().name("cliptera-stills-end".into());
            if let Err(error) = ending.spawn(move || drop(reader)) {
                tracing::debug!("The thumbnail reader ended here: {error}");
            }
        }
    }

    /// Cliptera, or the video, is closed: nothing is kept.
    pub fn close(&mut self) {
        self.rest();
        self.kept.pictures.clear();
        self.unreadable = None;
    }

    /// Cliptera closes, and nothing may be left running.
    pub fn shutdown(&mut self) {
        // Ended here, before the tools' library and folders go.
        self.reader = None;
        self.close();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Mutex, MutexGuard};

    use super::*;
    use crate::domain::media::tests::{bare_media, with_picture};
    use crate::domain::media::Rational;

    /// What a [`FakeReader`] was told, shared with its test.
    #[derive(Clone, Default)]
    pub(crate) struct Told(Arc<Mutex<Vec<String>>>);

    impl Told {
        pub(crate) fn lines(&self) -> MutexGuard<'_, Vec<String>> {
            self.0.lock().unwrap()
        }
        pub(crate) fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.lines())
        }
        fn add(&self, line: String) {
            self.lines().push(line);
        }
    }

    struct FakeReader(Told);

    impl ThumbnailReader for FakeReader {
        fn open(&mut self, footage: &Footage) -> Result<(), PlaybackError> {
            let name = match footage {
                Footage::File(path) => path.file_name().unwrap().to_string_lossy().into_owned(),
                Footage::Online(online) => online.url.clone(),
                Footage::Outline { .. } => "outline".into(),
            };
            self.0.add(format!("open {name}"));
            match name.starts_with("refused") {
                true => Err(PlaybackError::Backend("refused".into())),
                false => Ok(()),
            }
        }
        fn take(&mut self, at: Timecode, exact: bool, ticket: u64) -> Result<(), PlaybackError> {
            let what = if exact { "frame" } else { "key" };
            self.0
                .add(format!("{what} {} #{ticket}", at.as_micros() / 1000));
            Ok(())
        }
        fn set_hardware_decoding(&mut self, on: bool) {
            self.0.add(format!("card {on}"));
        }
    }

    impl Drop for FakeReader {
        fn drop(&mut self) {
            self.0.add("end".into());
        }
    }

    pub(crate) fn factory(told: &Told) -> ThumbnailFactory {
        let told = told.clone();
        Box::new(move || Ok(Box::new(FakeReader(told.clone()))))
    }

    /// A frame that can be told from others.
    pub(crate) fn frame(shade: u8) -> VideoFrame {
        VideoFrame {
            width: 2,
            height: 1,
            rgba: vec![shade; 8],
        }
    }

    /// 100 s at 25 frames a second: a place every 0.1 s, near is 2.5 s.
    fn video(name: &str) -> Video {
        Video::of(&with_picture(bare_media(name, 100_000), 25)).unwrap()
    }

    fn at(millis: u64) -> Timecode {
        Timecode::from_millis(millis)
    }

    struct Bench {
        thumbs: Thumbnails,
        told: Told,
        now: Instant,
    }

    impl Bench {
        fn new() -> Self {
            let told = Told::default();
            Self {
                thumbs: Thumbnails::new(factory(&told)),
                told,
                now: Instant::now(),
            }
        }
        /// The shade of the picture shown for `millis`, and what it asked for.
        fn look(&mut self, video: &Video, millis: u64) -> (Option<u8>, Vec<String>) {
            let shown = self.thumbs.look(video, at(millis), self.now);
            (shown.map(|frame| frame.rgba[0]), self.told.take())
        }
        fn came(&mut self, ticket: u64, millis: u64, shade: u8) -> (bool, Vec<String>) {
            let answer = Thumbnail {
                ticket,
                at: at(millis),
                frame: Some(frame(shade)),
            };
            (self.thumbs.came(answer, self.now), self.told.take())
        }
        fn best(&mut self) -> Option<u8> {
            self.thumbs.best().map(|frame| frame.rgba[0])
        }
    }

    #[test]
    fn a_time_is_put_on_the_nearest_place_within_the_video() {
        let long = video("a.mkv");
        assert_eq!(long.step, at(100));
        for (asked, index, time) in [
            (0, 0, 0),
            (49, 0, 0),
            (51, 1, 100),
            (12_340, 123, 12_300),
            (99_999, 1000, 100_000),
            // Past the end is the end.
            (100_000, 1000, 100_000),
            (7_000_000, 1000, 100_000),
        ] {
            let place = long.place(at(asked));
            assert_eq!((place.index, place.at), (index, at(time)), "{asked}");
        }
        // A short one has a place for each frame, not between them.
        let mut media = with_picture(bare_media("b.mkv", 2_000), 50);
        let short = Video::of(&media).unwrap();
        assert_eq!(short.step, at(20));
        assert_eq!(short.place(at(1_009)).at, at(1_000));
        assert_eq!(short.place(at(1_011)).at, at(1_020));

        // Without a length or a picture there is nothing to look at.
        media.duration = None;
        assert_eq!(Video::of(&media), None);
        media.duration = Some(Timecode::ZERO);
        assert_eq!(Video::of(&media), None);
        assert_eq!(Video::of(&bare_media("c.m4a", 5_000)), None);
        // A frame rate that can't be is no step of zero.
        let mut odd = with_picture(bare_media("d.mkv", 5_000), 25);
        odd.video[0].frame_rate = Some(Rational {
            numerator: 0,
            denominator: 0,
        });
        assert!(Video::of(&odd).unwrap().step > Timecode::ZERO);
    }

    #[test]
    fn the_keyframe_comes_first_then_the_very_frame_and_both_are_kept() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        let (shown, told) = b.look(&video, 50_000);
        assert_eq!(shown, None, "nothing is made up");
        assert_eq!(told, ["card false", "open a.mkv", "key 50000 #1"]);

        // The keyframe is 4 s before: shown until the very frame is there.
        assert_eq!(
            b.came(1, 46_000, 10),
            (true, vec!["frame 50000 #2".to_owned()])
        );
        assert_eq!(b.best(), Some(10));
        assert_eq!(b.came(2, 50_000, 20), (true, vec![]));
        assert_eq!(b.best(), Some(20));

        // Back there later: at once, and nothing is read again.
        b.thumbs.look_away();
        assert_eq!(b.best(), None);
        assert_eq!(b.look(&video, 50_000), (Some(20), vec![]));
        // The same place, a pixel's width beside it.
        assert_eq!(b.look(&video, 50_040), (Some(20), vec![]));
        assert_eq!(b.thumbs.exact(&video, at(50_010)).unwrap().rgba[0], 20);
        assert_eq!(b.thumbs.exact(&video, at(50_100)), None);

        // Next to it the nearest is shown, and only the frame is asked for.
        assert_eq!(
            b.look(&video, 50_300),
            (Some(20), vec!["frame 50300 #3".to_owned()])
        );
    }

    #[test]
    fn one_picture_is_on_its_way_however_often_it_is_asked_for() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        assert_eq!(b.look(&video, 50_000).1.len(), 3);
        for _ in 0..50 {
            assert_eq!(b.look(&video, 50_000), (None, vec![]));
        }
        // A thousand places passed ask for nothing more.
        for millis in 0..1000 {
            assert_eq!(b.look(&video, millis * 100).1, [] as [String; 0]);
        }
        // Only the last of them follows.
        assert_eq!(b.came(1, 48_000, 1).1, ["key 99900 #2"]);
    }

    #[test]
    fn a_place_left_far_behind_gives_way_and_never_comes_back() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        b.look(&video, 50_000);
        b.came(1, 49_000, 1);
        // The frame at 50 s is on its way. A little further it is let come:
        // it can stand in there.
        assert_eq!(b.look(&video, 51_000), (Some(1), vec![]));
        // Far away it is ended by the next, quick one.
        assert_eq!(
            b.look(&video, 90_000),
            (None, vec!["key 90000 #3".to_owned()])
        );
        // It comes after all: too late, and nothing changes.
        assert_eq!(b.came(2, 50_000, 2), (false, vec![]));
        assert_eq!(b.best(), None);
        assert_eq!(b.came(3, 88_000, 3).1, ["frame 90000 #4"]);
        assert_eq!(b.best(), Some(3));
        // An answer twice, or to nothing asked, is nothing.
        assert!(!b.came(3, 0, 9).0);
        assert!(!b.came(77, 0, 9).0);
        assert_eq!(b.best(), Some(3));
    }

    #[test]
    fn what_comes_late_is_shown_only_where_it_is_the_nearest() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        b.look(&video, 50_000);
        b.came(1, 50_000, 1);
        b.came(2, 50_000, 2);
        b.look(&video, 51_000);
        // On to 52 s while the frame at 51 s is on its way: it is nearer than
        // what is shown, and the one at 52 s follows.
        assert_eq!(b.look(&video, 52_000).0, Some(2));
        assert_eq!(b.came(3, 51_000, 3).1, ["frame 52000 #4"]);
        assert_eq!(b.best(), Some(3));
        // Back at 50 s when that one comes: it changes nothing there.
        assert_eq!(b.look(&video, 50_000).0, Some(2));
        b.came(4, 52_000, 4);
        assert_eq!(b.best(), Some(2));
    }

    #[test]
    fn the_preview_goes_first() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        b.look(&video, 50_000);
        assert_eq!(b.came(1, 46_000, 1).1, ["frame 50000 #2"]);
        // Pressed there: the exact one is ended, and none is asked for.
        b.thumbs.make_way(b.now);
        assert_eq!(b.told.take(), ["key 50000 #3"]);
        assert_eq!(b.came(2, 50_000, 2), (false, vec![]), "it was ended");
        assert_eq!(b.came(3, 46_000, 3), (true, vec![]));
        assert_eq!(b.best(), Some(3));
        assert_eq!(b.look(&video, 50_500).1, [] as [String; 0]);
        // Quick ones cost next to nothing.
        assert_eq!(b.look(&video, 90_000).1, ["key 90000 #4"]);
        assert_eq!(b.came(4, 88_000, 4), (true, vec![]));
        // The preview is there.
        b.thumbs.way_clear(b.now);
        assert_eq!(b.told.take(), ["frame 90000 #5"]);
        // Said for every frame of a video that plays, it asks for nothing.
        b.thumbs.way_clear(b.now);
        assert_eq!(b.told.take(), [] as [String; 0]);
        b.came(5, 90_000, 5);

        // A preview that never gets there isn't waited for for good.
        b.thumbs.make_way(b.now);
        assert_eq!(b.told.take(), [] as [String; 0], "nothing to end");
        assert_eq!(b.look(&video, 91_000).1, [] as [String; 0]);
        b.now += WAY;
        assert_eq!(b.look(&video, 91_000).1, ["frame 91000 #6"]);
    }

    #[test]
    fn a_keyframe_stands_in_as_far_as_it_reaches() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        // One keyframe for the first 30 s.
        b.look(&video, 30_000);
        assert_eq!(b.came(1, 0, 1).1, ["frame 30000 #2"]);
        b.came(2, 30_000, 2);
        // Asking for the keyframe again would bring the same one.
        assert_eq!(
            b.look(&video, 15_000),
            (Some(1), vec!["frame 15000 #3".to_owned()])
        );
    }

    #[test]
    fn another_video_never_gets_the_pictures_of_the_one_before() {
        let (mut b, first, second) = (Bench::new(), video("a.mkv"), video("b.mkv"));
        b.look(&first, 50_000);
        b.came(1, 50_000, 1);
        assert_eq!(b.best(), Some(1));
        // The frame of the first is on its way when the second is opened.
        let (shown, told) = b.look(&second, 50_000);
        assert_eq!(shown, None, "not the other's picture");
        assert_eq!(told, ["open b.mkv", "key 50000 #3"]);
        assert_eq!(b.came(2, 50_000, 2), (false, vec![]));
        assert_eq!(b.best(), None);
        b.came(3, 50_000, 3);
        assert_eq!(b.best(), Some(3));
        b.came(4, 50_000, 4);
        // Back to the first: what is known of it is still there.
        assert_eq!(b.look(&first, 50_000).0, Some(1));

        // Opened anew, the file may be another one.
        b.thumbs.renew(&first);
        let (shown, told) = b.look(&first, 50_000);
        assert_eq!(shown, None);
        assert_eq!(told.first().map(String::as_str), Some("open a.mkv"));
        assert_eq!(b.look(&second, 50_000).0, Some(4), "and only that one");
    }

    #[test]
    fn a_video_that_cannot_be_read_is_not_tried_again() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        b.look(&video, 50_000);
        let failed = Thumbnail {
            ticket: 1,
            at: Timecode::ZERO,
            frame: None,
        };
        assert!(b.thumbs.has_pictures(), "as far as is known");
        assert!(!b.thumbs.came(failed, b.now));
        assert!(!b.thumbs.has_pictures());
        for millis in [50_000, 60_000, 70_000] {
            assert_eq!(b.look(&video, millis), (None, vec![]));
        }
        // Refused outright, too. Another one is.
        let refused = self::video("refused.mkv");
        assert_eq!(b.look(&refused, 1_000).1, ["open refused.mkv"]);
        assert_eq!(b.look(&refused, 2_000).1, [] as [String; 0]);
        assert_eq!(b.look(&self::video("b.mkv"), 1_000).1.len(), 2);

        // No player at all: nothing is shown, and nothing breaks.
        let mut without = Thumbnails::new(Box::new(|| {
            Err(PlaybackError::Unavailable("no libmpv".into()))
        }));
        assert!(without.look(&video, at(5), b.now).is_none());
    }

    #[test]
    fn a_picture_that_never_comes_is_asked_for_again() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        b.look(&video, 50_000);
        b.now += LOST / 2;
        assert_eq!(b.look(&video, 50_000).1, [] as [String; 0]);
        b.now += LOST;
        assert_eq!(b.look(&video, 50_000).1, ["key 50000 #2"]);
    }

    #[test]
    fn no_more_is_kept_than_fits_and_the_oldest_goes_first() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        b.thumbs.kept.limit = 3 * 8;
        let mut ticket = 0;
        for (n, millis) in [10_000, 30_000, 50_000].into_iter().enumerate() {
            b.look(&video, millis);
            b.came(ticket + 1, millis, 100);
            b.came(ticket + 2, millis, n as u8);
            ticket += 2;
            assert!(b.thumbs.kept.bytes() <= 24);
        }
        // Used again, the frame at 30 s outlives those not looked at since.
        assert_eq!(b.look(&video, 30_000).0, Some(1));
        b.look(&video, 90_000);
        b.came(ticket + 1, 90_000, 100);
        b.came(ticket + 2, 90_000, 9);
        assert!(b.thumbs.kept.bytes() <= 24);
        assert!(b.thumbs.exact(&video, at(30_000)).is_some());
        assert!(b.thumbs.exact(&video, at(90_000)).is_some());
        assert!(b.thumbs.exact(&video, at(10_000)).is_none());
    }

    /// Waits for what another thread does.
    fn soon(done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_reader_goes_when_it_is_not_used_and_comes_back() {
        let (mut b, video) = (Bench::new(), video("a.mkv"));
        b.look(&video, 50_000);
        b.came(1, 50_000, 1);
        b.came(2, 50_000, 2);
        // Looked at, it stays, however long.
        b.thumbs.tend(b.now + IDLE * 9);
        assert!(b.told.take().is_empty());
        b.thumbs.look_away();
        b.thumbs.tend(b.now + IDLE / 2);
        assert!(b.thumbs.reader.is_some());
        b.thumbs.tend(b.now + IDLE);
        soon(|| *b.told.lines() == ["end"]);
        b.told.take();

        // What it took is still there; the next one needs a new reader.
        assert_eq!(b.look(&video, 50_000), (Some(2), vec![]));
        b.thumbs.set_hardware_decoding(true);
        assert_eq!(
            b.look(&video, 90_000).1,
            ["card true", "open a.mkv", "key 90000 #3"]
        );

        // Closed with a picture on its way: the reader ends, nothing is kept
        // and what still comes is dropped.
        b.thumbs.close();
        soon(|| *b.told.lines() == ["end"]);
        b.told.take();
        assert!(!b.came(3, 90_000, 3).0);
        assert_eq!(b.thumbs.kept.bytes(), 0);
        assert_eq!(b.best(), None);

        // Closing Cliptera ends it before going on.
        b.look(&video, 10_000);
        b.told.take();
        b.thumbs.shutdown();
        assert_eq!(b.told.take(), ["end"]);
    }
    /// The same online video, read over the network and from its copy.
    fn online() -> [Video; 2] {
        [Footage::Online(net()), Footage::File("small.mp4".into())].map(link)
    }

    pub(crate) fn net() -> Online {
        Online {
            url: "net".into(),
            headers: Vec::new(),
            by_piece: false,
        }
    }

    fn link(footage: Footage) -> Video {
        Video::online("https://a/b", Some(at(100_000)), Some(25.0), footage).unwrap()
    }

    #[test]
    fn over_the_network_only_a_pointer_at_rest_asks_for_the_very_frame() {
        let mut b = Bench::new();
        let video = link(Footage::Outline {
            file: "list.m3u8".into(),
            online: net(),
        });
        // A drag: a keyframe at each place, and no download for any of them.
        let mut ticket = 0;
        for n in 0..20 {
            let place = 10_000 + n * 4_000;
            b.now += Duration::from_millis(16);
            assert_eq!(
                b.look(&video, place).1.last(),
                Some(&format!("key {place} #{}", ticket + 1))
            );
            ticket += 1;
            // Of another clock, as after a break in the stream.
            assert_eq!(b.came(ticket, place + 50_000, n as u8).1, [] as [String; 0]);
            assert_eq!(b.best(), Some(n as u8));
            b.thumbs.tend(b.now);
            assert_eq!(b.told.take(), [] as [String; 0]);
        }
        b.now += REST;
        b.thumbs.tend(b.now);
        assert_eq!(b.told.take(), ["frame 86000 #21"]);
        b.thumbs.tend(b.now);
        assert_eq!(b.told.take(), [] as [String; 0], "once");
        b.came(21, 86_000, 99);
        assert_eq!(b.best(), Some(99));

        // Let go: what is near stands in, and nothing is downloaded beside
        // the preview.
        b.look(&video, 86_500);
        let near = b.thumbs.go(&video, at(86_500), b.now);
        assert_eq!(near.unwrap().rgba[0], 99);
        b.now += REST;
        b.thumbs.tend(b.now);
        assert_eq!(b.told.take(), [] as [String; 0]);
        // Pressed where nothing is known: quickly there, too.
        assert!(
            b.thumbs.go(&video, at(30_500), b.now).is_some(),
            "near 30 s"
        );
        assert!(b.thumbs.go(&video, at(2_000), b.now).is_none());
        assert_eq!(b.told.take(), ["key 2000 #22"]);
        b.came(22, 0, 5);
        assert_eq!(b.thumbs.stand_in().unwrap().rgba[0], 5);
        b.thumbs.way_clear(b.now);
        assert_eq!(b.told.take(), ["frame 86500 #23"]);
    }

    #[test]
    fn an_online_video_keeps_its_pictures_when_its_copy_is_there() {
        let (mut b, [net, copy]) = (Bench::new(), online());
        assert_eq!(net.id, copy.id);
        assert_eq!(
            b.look(&net, 50_000).1,
            ["card false", "open net", "key 50000 #1"]
        );
        b.came(1, 48_000, 1);
        b.now += REST;
        b.thumbs.tend(b.now);
        assert_eq!(b.told.take(), ["frame 50000 #2"]);
        // It is on its way when the copy comes: it isn't waited for.
        let (shown, told) = b.look(&copy, 50_000);
        assert_eq!(shown, Some(1), "what is known stays");
        assert_eq!(told, ["open small.mp4", "key 50000 #3"]);
        assert!(!b.came(2, 50_000, 9).0);
        assert_eq!(b.came(3, 48_000, 1).1, ["frame 50000 #4"]);
        b.came(4, 50_000, 4);
        assert_eq!(b.best(), Some(4));

        // Refused over the network, it can still be read from the copy.
        let mut b = Bench::new();
        b.look(&net, 50_000);
        let refused = Thumbnail {
            ticket: 1,
            at: Timecode::ZERO,
            frame: None,
        };
        b.thumbs.came(refused, b.now);
        assert!(!b.thumbs.has_pictures());
        b.told.take();
        assert_eq!(b.look(&net, 60_000).1, [] as [String; 0]);
        assert_eq!(
            b.look(&copy, 60_000).1,
            ["open small.mp4", "key 60000 #2"],
            "the copy is another chance"
        );
        assert!(b.thumbs.has_pictures());

        let endless = Footage::File("small.mp4".into());
        assert_eq!(Video::online("https://a/b", None, None, endless), None);
    }

    #[test]
    fn the_picture_where_an_online_preview_goes_comes_before_any_other() {
        let (mut b, [_, video]) = (Bench::new(), online());
        // Looked at elsewhere, and on its way.
        b.look(&video, 10_000);
        b.thumbs.go(&video, at(50_000), b.now);
        assert_eq!(b.told.take(), ["frame 50000 #2"], "no keyframe first");
        // The pointer goes on: it waits.
        assert_eq!(b.look(&video, 12_000).1, [] as [String; 0]);
        assert!(!b.came(1, 8_000, 1).0, "it was ended");
        assert_eq!(b.thumbs.stand_in(), None);
        assert_eq!(b.came(2, 50_000, 2), (true, vec!["key 12000 #3".into()]));
        assert_eq!(b.thumbs.stand_in().unwrap().rgba[0], 2);
        // It is there, and what is known is at once.
        b.thumbs.way_clear(b.now);
        assert_eq!(b.thumbs.stand_in(), None);
        let known = b.thumbs.go(&video, at(50_000), b.now);
        assert_eq!(known.unwrap().rgba[0], 2);
        // One that is lost is asked for again.
        b.told.take();
        b.thumbs.go(&video, at(70_000), b.now);
        assert_eq!(b.told.take(), ["frame 70000 #4"]);
        b.now += LOST;
        b.thumbs.go(&video, at(70_000), b.now);
        assert_eq!(b.told.take(), ["frame 70000 #5"]);
        // The reader stays for it, though nobody looks.
        b.thumbs.look_away();
        b.thumbs.tend(b.now + IDLE * 2);
        assert!(!b.told.take().contains(&"end".to_owned()));
        assert!(b.thumbs.reader.is_some());
    }
}
