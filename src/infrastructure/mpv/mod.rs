//! Embedded playback with libmpv.
//!
//! libmpv is loaded at runtime ([`ffi`]) and renders with its software
//! render API into memory, so video appears inside Cliptera's own window
//! (no separate mpv window) on any windowing system. Two threads serve the
//! player:
//!
//! * the event thread waits on mpv's event queue and reports property
//!   changes (position, duration, pause, volume, …) as
//!   [`ServiceEvent::Playback`];
//! * the render thread renders a frame whenever mpv says one is due and
//!   hands it to the [`FrameSink`].
//!
//! Commands are sent asynchronously, so no call blocks the UI thread.

mod ffi;
#[cfg(test)]
#[path = "../../../tests/support/files.rs"]
mod files_fixture;
#[cfg(test)]
#[path = "../../../tests/support/http.rs"]
mod http_fixture;
mod seeks;
mod stills;

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::session;
use crate::domain::{TimeRange, Timecode, VideoQuality};
use crate::services::background::{EventSink, ServiceEvent};
use crate::services::playback::{
    BackendInfo, CaptureSink, FrameSink, PlaybackBackend, PlaybackError, PlaybackEvent,
    SequenceCut, Standing, VideoFrame,
};
use crate::services::thumbnails::Online;

use ffi::Api;
use seeks::{Seeks, Target};
pub use stills::MpvStills;

/// Largest frame rendered for the preview. Rendering is done on the CPU, so
/// the preview is rendered small and scaled by the UI.
const MAX_FRAME: (i64, i64) = (640, 360);
/// Shrinks these small frames. Alone it is coarser than "bilinear", but a
/// 640×360 frame made with it looks as good in the window as a 512×288 one
/// made with the other, and costs half as much (measured on a 1080p60
/// stream, 2026-12-18).
const SMALL_FRAME_SCALER: (&str, &str) = ("sws-scaler", "fast-bilinear");
/// Edit's preview is larger and may be upright; its filters already make the
/// picture small, also where they draw the clip's whole picture beside it.
const MAX_EDIT_FRAME: (i64, i64) = (1920, 1920);
/// And before its size is known.
const FIRST_EDIT_FRAME: (i64, i64) = (640, 360);
/// How the filters of Edit's preview shrink its picture; an export has its
/// own. Their default, bicubic split over every core, made a 1080p60 video
/// cost a whole core, and two with the blurred background. This way, on one
/// thread, it costs about a fifth of one (measured 2026-12-18). It puts what it
/// shrinks up to a fifth of a percent of the picture's width off; where it
/// would enlarge, `editor::ENLARGING` takes its place.
const EDIT_SCALER: &str = "sws_flags=fast_bilinear;";
/// Largest still captured for precise editing.
const MAX_CAPTURE: (i64, i64) = (1920, 1080);
/// The dashboard does not benefit from copying 60 decoded RGBA frames every
/// second. Throttling UI frame copies to ~30 FPS leaves decoding/network work
/// more headroom while saved clips still use the original cached stream.
const PREVIEW_FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// Position updates are sent at most this often while playing.
const POSITION_INTERVAL: Duration = Duration::from_millis(100);
const DUMP_CACHE_REPLY: u64 = 10_001;
/// Replies of the steps that find out what a cache dump will copy. They may
/// fail (older mpv) without failing the dump.
const ALIGN_REPLY: u64 = 10_002;
const ALIGNED_START_REPLY: u64 = 10_003;
const ALIGNED_END_REPLY: u64 = 10_004;
/// mpv has taken a file to open.
const LOAD_REPLY: u64 = 10_005;
/// Of an option that not every mpv has: a refusal is nobody's concern.
const TRY_REPLY: u64 = 10_006;
/// mpv has taken a seek that is followed: this and its number.
const SEEK_REPLY: u64 = 1 << 32;

/// Rendering through the render API needs this; failing to set it is fatal.
const REQUIRED_OPTION: (&str, &str) = ("vo", "libmpv");
/// libavformat's options for a source.
const LAVF: &str = "fflags=+discardcorrupt";
/// How much is asked for at a time (see `ask_by_piece`): 4 MB is there in a
/// moment and plays for half a minute.
const BY_PIECE: &[u8] = b"request_size=4194304";
/// What is kept in memory of what has played: a file can be read again.
const LOCAL_BACK_BYTES: &str = "384MiB";
/// With the cache on disk mpv counts only each packet's bookkeeping against
/// this, about 100 MB an hour of 60 fps video, not the footage: about twenty
/// hours of a live stream can be clipped.
const ONLINE_BACK_BYTES: &str = "2GiB";
/// The disk cache grows with the stream (about 3.5 GB an hour at 8 Mb/s)
/// until it closes; with less room than this, it isn't used.
const DISK_CACHE_MIN_FREE: u64 = 8 << 30;
/// YouTube's live pieces are short: started a few from the newest, playback
/// would stop for every late one.
const LAVF_WHOLE_PLAYLIST: &str = "fflags=+discardcorrupt,live_start_index=-10";
/// An earlier part of a broadcast plays from its beginning.
const LAVF_FROM_START: &str = "fflags=+discardcorrupt,live_start_index=0";

/// Keep mpv a plain embedded player: no user config, scripts, on-screen
/// controls or key bindings. Some names differ between mpv versions, so an
/// option mpv doesn't know is skipped.
const OPTIONS: &[(&str, &str)] = &[
    // Decoding starts on the processor; Settings' choice of the graphics
    // card is applied with `set_hardware_decoding`. A card's decoder that
    // fails on a frame, as damaged live segments around Twitch's ad breaks
    // can make one, hands the video back to the processor after a few.
    ("hwdec", "no"),
    ("hwdec-software-fallback", "3"),
    // Do not ask libavcodec to surface frames it already recognises as
    // corrupt around HLS/ad discontinuities.
    ("vd-lavc-show-all", "no"),
    ("vd-lavc-threads", "4"),
    // Twitch live playlists can cross ad/discontinuity boundaries with
    // damaged packets. Ask libavformat to drop packets already marked
    // corrupt instead of feeding them into the decoder.
    ("demuxer-lavf-o", LAVF),
    ("framedrop", "vo"),
    // The preview frames are small (see MAX_FRAME). mpv's default scaler,
    // Lanczos with full chroma interpolation, made shrinking each frame of a
    // 1080p60 live stream cost a third of a CPU core, more than any other
    // part but decoding. A plain bilinear scaler looks the same at this size
    // and costs about 70 % less. zimg takes these over where mpv has it.
    ("sws-scaler", "bilinear"),
    ("sws-fast", "yes"),
    ("zimg-scaler", "bilinear"),
    ("zimg-fast", "yes"),
    // The A-B points are only used to ask what a cache dump copies.
    ("ab-loop-count", "0"),
    ("config", "no"),
    ("load-scripts", "no"),
    ("load-stats-overlay", "no"),
    ("load-osd-console", "no"),
    ("load-console", "no"),
    ("load-auto-profiles", "no"),
    ("load-select", "no"),
    ("load-commands", "no"),
    ("load-positioning", "no"),
    ("osc", "no"),
    // Cliptera resolves webpages asynchronously through its own yt-dlp service.
    // Package builds without Lua cannot run mpv's bundled ytdl_hook script.
    ("ytdl", "no"),
    // A small network buffer prevents the start/stop cycle seen on live HLS
    // streams. The first frame waits briefly for data, then playback should
    // stay continuous through short network jitter.
    ("cache", "yes"),
    ("cache-secs", "30"),
    ("cache-pause", "yes"),
    ("cache-pause-initial", "yes"),
    ("cache-pause-wait", "1"),
    ("demuxer-max-bytes", "192MiB"),
    // Do not force libavformat's generic HTTP range-reconnect options here.
    // Some live CDNs ignore byte-range resume and restart at offset 0, which
    // causes repeated "Unexpected offset" errors and can stall playback.
    // HLS/DASH segment refresh is handled by the demuxer itself.
    // Keep enough already-played preview packets for a creator to save roughly
    // the previous five minutes without starting a second downloader.
    ("demuxer-max-back-bytes", LOCAL_BACK_BYTES),
    ("terminal", "no"),
    ("input-default-bindings", "no"),
    ("input-vo-keyboard", "no"),
    ("idle", "yes"),
    ("keep-open", "yes"),
    ("pause", "yes"),
    ("audio-client-name", "Cliptera"),
];

// Observed properties, identified by their reply id.
const PROPERTIES: &[(u64, &str, c_int)] = &[
    (1, "time-pos", ffi::FORMAT_DOUBLE),
    (2, "duration", ffi::FORMAT_DOUBLE),
    (3, "pause", ffi::FORMAT_FLAG),
    (4, "eof-reached", ffi::FORMAT_FLAG),
    (5, "volume", ffi::FORMAT_DOUBLE),
    (6, "mute", ffi::FORMAT_FLAG),
    (7, "dwidth", ffi::FORMAT_INT64),
    (8, "dheight", ffi::FORMAT_INT64),
    (9, "current-ao", ffi::FORMAT_STRING),
    (10, "demuxer-cache-state", ffi::FORMAT_NODE),
    (11, "hwdec-current", ffi::FORMAT_STRING),
];

/// The mpv instance. libmpv's client API is thread-safe; the render context
/// is only used by the render thread until it has been joined.
struct Core {
    api: &'static Api,
    handle: *mut ffi::Handle,
    render: *mut ffi::RenderContext,
}

// SAFETY: see `Core`.
unsafe impl Send for Core {}
unsafe impl Sync for Core {}

/// What a player is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Source,
    /// The edited sequence.
    Edit,
    /// Music under the edited sequence: sound only, reports nothing.
    Music,
    /// A video on top of the edited sequence: small frames, reports
    /// nothing; Edit moves it along with the playhead.
    Layer,
    /// Speaker View's cameras, cut from one to the next, with one sound.
    Directed,
    /// Small pictures along a file, for the Clip Range: no sound, nothing
    /// played, one picture for each seek.
    Stills,
}

impl Role {
    /// Set after [`OPTIONS`].
    fn options(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Source => &[SMALL_FRAME_SCALER],
            // Local files need no network buffering, and the last frame of a
            // trim has to be exact.
            Self::Directed => &[
                SMALL_FRAME_SCALER,
                ("hr-seek", "yes"),
                ("cache", "no"),
                ("demuxer-max-bytes", "64MiB"),
                ("demuxer-max-back-bytes", "32MiB"),
            ],
            Self::Edit => &[
                ("hr-seek", "yes"),
                ("cache", "no"),
                ("volume-max", "1000"),
                ("demuxer-max-bytes", "64MiB"),
                ("demuxer-max-back-bytes", "32MiB"),
            ],
            Self::Layer => &[
                SMALL_FRAME_SCALER,
                ("hr-seek", "yes"),
                ("cache", "no"),
                ("volume-max", "1000"),
                ("demuxer-max-bytes", "32MiB"),
                ("demuxer-max-back-bytes", "16MiB"),
            ],
            Self::Music => &[
                ("vid", "no"),
                ("hr-seek", "yes"),
                ("cache", "no"),
                ("volume-max", "1000"),
                ("demuxer-max-bytes", "16MiB"),
                ("demuxer-max-back-bytes", "16MiB"),
            ],
            // It goes from place to place: reading ahead would be for nothing.
            Self::Stills => &[
                SMALL_FRAME_SCALER,
                ("aid", "no"),
                ("sid", "no"),
                ("cache", "no"),
                ("demuxer-readahead-secs", "0"),
                ("demuxer-max-bytes", "16MiB"),
                ("demuxer-max-back-bytes", "0"),
            ],
        }
    }

    /// The largest picture it makes.
    fn largest(self) -> (i64, i64) {
        match self {
            Self::Edit => MAX_EDIT_FRAME,
            Self::Stills => stills::LARGEST,
            _ => MAX_FRAME,
        }
    }

    fn event(self, event: PlaybackEvent) -> Option<ServiceEvent> {
        match self {
            Self::Source => Some(ServiceEvent::Playback(event)),
            Self::Edit => Some(ServiceEvent::EditPlayback(event)),
            Self::Directed => Some(ServiceEvent::DirectorPlayback(event)),
            Self::Music | Self::Layer | Self::Stills => None,
        }
    }
}

/// State shared with the render thread and mpv's update callback.
#[derive(Default)]
struct Frames {
    due: Mutex<bool>,
    wake: Condvar,
    /// mpv handed over a frame since the render thread last looked.
    handed: AtomicBool,
    quit: AtomicBool,
    sink: Mutex<Option<FrameSink>>,
    capture: Mutex<Option<CaptureSink>>,
    video_width: AtomicI64,
    video_height: AtomicI64,
    card: CardMark,
    opening: Mutex<Opening>,
    /// Its page isn't shown: nothing is drawn.
    hidden: AtomicBool,
    /// Draw the frame being shown once more, as when its page is back.
    redraw: AtomicBool,
    /// Parked behind another page's player: nothing is reported.
    quiet: AtomicBool,
    standing: Mutex<Standing>,
    /// What is loaded isn't a live stream: its seeks are followed, and only
    /// the picture of the last one is shown.
    followed: AtomicBool,
    seeks: Mutex<Seeks>,
    /// The picture of the last seek is there, and is to be drawn at once.
    arrived: AtomicBool,
    /// Another place was asked for since the render thread last looked, and
    /// what it may be drawing isn't wanted any more.
    overtaken: AtomicBool,
}

impl Frames {
    /// Keeps up with where the player stands, reported or not.
    fn note(&self, event: &PlaybackEvent) {
        let mut standing = lock(&self.standing);
        match event {
            PlaybackEvent::Position(position) => standing.position = *position,
            PlaybackEvent::Paused(paused) => standing.paused = *paused,
            PlaybackEvent::EndReached(ended) => standing.ended = *ended,
            _ => {}
        }
    }

    /// Hands over a frame, unless its page was left while it was drawn.
    fn show(&self, frame: VideoFrame) {
        let sink = lock(&self.sink);
        if self.hidden.load(Ordering::SeqCst) {
            return;
        }
        if let Some(sink) = sink.as_ref() {
            sink(frame);
        }
    }

    /// Hidden, no frame comes any more once this is done.
    fn hide(&self, hidden: bool) {
        self.hidden.store(hidden, Ordering::SeqCst);
        // One may be on its way.
        drop(lock(&self.sink));
    }

    /// Wakes the render thread.
    fn wake(&self) {
        *lock(&self.due) = true;
        self.wake.notify_one();
    }

    /// What mpv draws now is of another place than the one asked for.
    fn elsewhere(&self) -> bool {
        lock(&self.seeks).waiting(Instant::now())
    }
}

/// A file being opened, and where to go once it is: mpv refuses to seek in
/// a file that is still opening, as Edit's preview is each time its
/// timeline changes.
#[derive(Default)]
struct Opening {
    since: Option<Instant>,
    seek: Option<Target>,
    /// Files asked for that mpv has yet to take: until it has, what it says
    /// is about the file before.
    asked: u32,
}

/// After this a file that never said it opened is taken as open: a seek is
/// never held back for good.
const OPENING_PATIENCE: Duration = Duration::from_secs(10);

impl Opening {
    /// Another file is asked for.
    fn ask(&mut self) {
        self.since = Some(Instant::now());
        self.seek = None;
        self.asked += 1;
    }

    /// mpv took one of the files asked for, or refused it.
    fn taken(&mut self, well: bool) {
        self.asked = self.asked.saturating_sub(1);
        if !well && self.asked == 0 {
            self.done();
        }
    }

    /// A file opened, or failed to: where to go now, if anywhere. Nowhere
    /// yet when it is not the last one asked for.
    fn opened(&mut self) -> Option<Target> {
        match self.asked {
            0 => self.done(),
            _ => None,
        }
    }

    /// Keeps `target` for when the file is open; `false` if it is open.
    fn hold(&mut self, target: &Target) -> bool {
        match self.since {
            Some(since) if since.elapsed() < OPENING_PATIENCE => {
                self.seek = Some(target.clone());
                true
            }
            _ => {
                self.since = None;
                false
            }
        }
    }

    /// Nothing is opening any more.
    fn done(&mut self) -> Option<Target> {
        self.since = None;
        self.seek.take()
    }
}

/// Whether this player counts towards the session's mark that video is
/// decoded on the graphics card: from loading a video with the card's
/// decoder allowed until it is closed or decoded on the processor.
#[derive(Default)]
struct CardMark(Mutex<bool>);

impl CardMark {
    fn set(&self, on: bool) {
        let mut marked = lock(&self.0);
        if *marked != on {
            *marked = on;
            session::card_decoding(on);
        }
    }
}

impl Frames {
    fn resize(&self, side: &AtomicI64, value: i64) {
        if side.swap(value, Ordering::Relaxed) != value {
            *lock(&self.due) = true;
            self.wake.notify_one();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct MpvPlayer {
    core: Arc<Core>,
    frames: Arc<Frames>,
    quit_events: Arc<AtomicBool>,
    event_thread: Option<JoinHandle<()>>,
    render_thread: Option<JoinHandle<()>>,
    pending_dump: Arc<Mutex<Option<PathBuf>>>,
    role: Role,
    /// mpv's `hwdec`: which decoders it may use.
    decoder: String,
    /// mpv's `vid`: `no` while the picture is hidden and not decoded.
    vid: &'static str,
}

impl MpvPlayer {
    /// Loads libmpv and starts an idle player. Fails with a readable reason
    /// if libmpv is missing, too old, or cannot initialise.
    pub fn new(events: EventSink) -> Result<Self, PlaybackError> {
        Self::start(events, audio_output().as_deref(), Role::Source)
    }

    /// A second, independent player for the edited sequence.
    pub fn for_editing(events: EventSink) -> Result<Self, PlaybackError> {
        Self::start(events, audio_output().as_deref(), Role::Edit)
    }

    /// A sound-only player for the music under the edited sequence.
    pub fn for_music(events: EventSink) -> Result<Self, PlaybackError> {
        Self::start(events, audio_output().as_deref(), Role::Music)
    }

    /// A player for a video on top of the edited sequence.
    pub fn for_layer(events: EventSink) -> Result<Self, PlaybackError> {
        Self::start(events, audio_output().as_deref(), Role::Layer)
    }

    /// Speaker View's preview.
    pub fn for_directing(events: EventSink) -> Result<Self, PlaybackError> {
        Self::start(events, audio_output().as_deref(), Role::Directed)
    }

    #[cfg(test)]
    fn with_audio_output(events: EventSink, audio: Option<&str>) -> Result<Self, PlaybackError> {
        Self::start(events, audio, Role::Source)
    }

    fn start(events: EventSink, audio: Option<&str>, role: Role) -> Result<Self, PlaybackError> {
        let api = Api::load().map_err(PlaybackError::Unavailable)?;
        // SAFETY: plain constructor; null on failure.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err(PlaybackError::Unavailable("mpv_create failed".into()));
        }
        let mut core = Core {
            api,
            handle,
            render: std::ptr::null_mut(),
        };
        let started = audio
            .map_or(Ok(()), |driver| core.set_option("ao", driver))
            .and_then(|()| core.start(role));
        if let Err(err) = started {
            // SAFETY: the handle is valid and no render context exists.
            unsafe { (core.api.terminate_destroy)(core.handle) };
            return Err(err);
        }

        let core = Arc::new(core);
        let frames = Arc::new(Frames::default());
        // SAFETY: `frames` outlives the render context (freed in `drop`
        // before this Arc is released).
        unsafe {
            (core.api.render_context_set_update_callback)(
                core.render,
                Some(on_render_update),
                Arc::as_ptr(&frames) as *mut c_void,
            )
        };
        // Set, it is called once, before there is any frame.
        frames.handed.store(false, Ordering::SeqCst);
        let quit_events = Arc::new(AtomicBool::new(false));
        let pending_dump = Arc::new(Mutex::new(None));

        let render_thread = std::thread::Builder::new()
            .name("cliptera-mpv-render".into())
            .spawn({
                let (core, frames) = (core.clone(), frames.clone());
                move || render_loop(&core, &frames, role)
            })
            .map_err(|err| PlaybackError::Backend(err.to_string()))?;
        let event_thread = std::thread::Builder::new()
            .name("cliptera-mpv-events".into())
            .spawn({
                let (core, frames, quit, pending_dump) = (
                    core.clone(),
                    frames.clone(),
                    quit_events.clone(),
                    pending_dump.clone(),
                );
                move || {
                    let send = |event: PlaybackEvent| {
                        frames.note(&event);
                        if frames.quiet.load(Ordering::SeqCst) {
                            return;
                        }
                        if let Some(event) = role.event(event) {
                            events.send(event);
                        }
                    };
                    let stills = (role == Role::Stills).then_some(&events);
                    event_loop(&core, &frames, &quit, &send, stills, &pending_dump)
                }
            })
            .map_err(|err| PlaybackError::Backend(err.to_string()))?;

        Ok(Self {
            core,
            frames,
            quit_events,
            event_thread: Some(event_thread),
            render_thread: Some(render_thread),
            pending_dump,
            role,
            decoder: "no".into(),
            vid: "auto",
        })
    }

    fn command_with_reply(&self, reply_userdata: u64, args: &[&[u8]]) -> Result<(), PlaybackError> {
        self.core.command(reply_userdata, args)
    }

    fn command(&self, args: &[&[u8]]) -> Result<(), PlaybackError> {
        self.command_with_reply(0, args)
    }

    fn set_string_list(&self, name: &CStr, values: &[String]) -> Result<(), PlaybackError> {
        let strings = values
            .iter()
            .map(|s| CString::new(s.as_bytes()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| PlaybackError::Backend("Media option contains NUL".into()))?;
        let mut nodes = strings
            .iter()
            .map(|s| ffi::Node {
                value: ffi::NodeValue {
                    string: s.as_ptr() as *mut c_char,
                },
                format: ffi::FORMAT_STRING,
            })
            .collect::<Vec<_>>();
        let mut list = ffi::NodeList {
            count: nodes.len() as c_int,
            values: nodes.as_mut_ptr(),
            keys: std::ptr::null_mut(),
        };
        let mut node = ffi::Node {
            value: ffi::NodeValue { list: &mut list },
            format: ffi::FORMAT_NODE_ARRAY,
        };
        // SAFETY: mpv copies the complete node before returning.
        self.core.check(unsafe {
            (self.core.api.set_property_async)(
                self.core.handle,
                0,
                name.as_ptr(),
                ffi::FORMAT_NODE,
                (&raw mut node).cast(),
            )
        })
    }

    fn set_flag(&self, name: &CStr, value: bool) -> Result<(), PlaybackError> {
        let mut flag = c_int::from(value);
        // SAFETY: mpv copies the value before returning.
        let code = unsafe {
            (self.core.api.set_property_async)(
                self.core.handle,
                0,
                name.as_ptr(),
                ffi::FORMAT_FLAG,
                (&raw mut flag).cast(),
            )
        };
        self.core.check(code)
    }
}

impl Core {
    /// Sends a command without waiting for it; its reply carries
    /// `reply_userdata`. Callable from any thread.
    fn command(&self, reply_userdata: u64, args: &[&[u8]]) -> Result<(), PlaybackError> {
        let owned = args
            .iter()
            .map(|arg| CString::new(*arg))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| PlaybackError::Backend("argument contains a NUL byte".into()))?;
        let mut pointers: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        pointers.push(std::ptr::null());
        // SAFETY: a null-terminated array of valid strings; mpv copies them.
        let code =
            unsafe { (self.api.command_async)(self.handle, reply_userdata, pointers.as_mut_ptr()) };
        self.check(code)
    }

    /// Goes to `target`. In a file the seek is followed: see [`Seeks`].
    fn go_to(&self, frames: &Frames, target: Target) -> Result<(), PlaybackError> {
        if !frames.followed.load(Ordering::SeqCst) {
            return self.seek(0, &target);
        }
        let mut seeks = lock(&frames.seeks);
        let seek = seeks.ask(target, Instant::now());
        self.send(&mut seeks, seek)
    }

    /// Sends `seek`, if there is one. `seeks` stays locked until mpv has it
    /// (it isn't waited for): they reach mpv in the order they were asked for,
    /// whichever thread sends them.
    fn send(&self, seeks: &mut Seeks, seek: Option<seeks::Seek>) -> Result<(), PlaybackError> {
        let Some(seek) = seek else { return Ok(()) };
        let sent = self.seek(SEEK_REPLY + seek.number, &seek.to);
        if sent.is_err() {
            seeks.forget();
        }
        sent
    }

    fn seek(&self, reply_userdata: u64, to: &Target) -> Result<(), PlaybackError> {
        let how: &[u8] = match to.exact {
            true => b"absolute+exact",
            false => b"absolute+keyframes",
        };
        self.command(reply_userdata, &[b"seek", to.seconds.as_bytes(), how])
    }

    /// A number mpv knows by `name`, read from its core: not for the UI or the
    /// render thread, which must not wait for it.
    fn number(&self, name: &CStr) -> Option<f64> {
        let mut value = 0.0_f64;
        // SAFETY: valid handle and string; mpv writes one double.
        let code = unsafe {
            (self.api.get_property)(
                self.handle,
                name.as_ptr(),
                ffi::FORMAT_DOUBLE,
                (&raw mut value).cast(),
            )
        };
        (code >= 0 && value.is_finite()).then_some(value)
    }

    fn check(&self, code: c_int) -> Result<(), PlaybackError> {
        if code < 0 {
            Err(PlaybackError::Backend(self.api.error_text(code)))
        } else {
            Ok(())
        }
    }

    fn set_option(&self, name: &str, value: &str) -> Result<(), PlaybackError> {
        let (name, value) = (cstring(name), cstring(value));
        // SAFETY: valid handle and strings; mpv copies them.
        self.check(unsafe {
            (self.api.set_option_string)(self.handle, name.as_ptr(), value.as_ptr())
        })
    }

    /// Sets options, initialises mpv and creates the render context.
    fn start(&mut self, role: Role) -> Result<(), PlaybackError> {
        let (name, value) = REQUIRED_OPTION;
        self.set_option(name, value).map_err(|err| {
            PlaybackError::Unavailable(format!("cannot set mpv option {name}={value}: {err}"))
        })?;
        let set = |name: &str, value: &str| {
            if let Err(err) = self.set_option(name, value) {
                tracing::debug!(target: "cliptera::playback", "mpv option {name}={value} skipped: {err}");
            }
        };
        for (name, value) in OPTIONS.iter().chain(role.options()) {
            set(name, value);
        }
        if role == Role::Stills {
            set("vd-lavc-threads", &stills::threads().to_string());
        }
        // SAFETY: valid, not yet initialised handle.
        self.check(unsafe { (self.api.initialize)(self.handle) })
            .map_err(|err| PlaybackError::Unavailable(format!("mpv failed to start: {err}")))?;

        let mut api_type = *b"sw\0";
        let mut params = [
            ffi::RenderParam {
                kind: ffi::RENDER_PARAM_API_TYPE,
                data: api_type.as_mut_ptr().cast(),
            },
            ffi::RenderParam {
                kind: ffi::RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: valid handle and a terminated parameter list.
        let code = unsafe {
            (self.api.render_context_create)(&mut self.render, self.handle, params.as_mut_ptr())
        };
        self.check(code).map_err(|err| {
            PlaybackError::Unavailable(format!("mpv cannot render into Cliptera: {err}"))
        })?;
        if self.render.is_null() {
            return Err(PlaybackError::Unavailable(
                "mpv returned a null render context".into(),
            ));
        }

        for (id, name, format) in PROPERTIES {
            let name = cstring(name);
            // SAFETY: valid handle and string.
            unsafe { (self.api.observe_property)(self.handle, *id, name.as_ptr(), *format) };
        }
        // Decoder warnings can arrive hundreds of times per second for a
        // damaged live segment. Feeding every one into Slint's Live Log can
        // stall the UI even though mpv is still playing, so only surface
        // mpv errors here. Fatal/load errors are also reported as
        // PlaybackEvent::Error below.
        let level = cstring("error");
        // SAFETY: valid handle and string.
        unsafe { (self.api.request_log_messages)(self.handle, level.as_ptr()) };
        Ok(())
    }
}

/// One mpv timeline that plays `video` and `audio` together.
fn together(video: &str, audio: &str) -> String {
    let stream = |url: &str| format!("!no_clip;!no_chapters;%{}%{url}", url.len());
    format!("edl://{};!new_stream;{}", stream(video), stream(audio))
}

impl PlaybackBackend for MpvPlayer {
    fn needs_resolved_preview(&self) -> bool {
        true
    }

    fn load_resolved(
        &mut self,
        media: &crate::services::playback::PreviewMedia,
    ) -> Result<(), PlaybackError> {
        self.set_string_list(c"http-header-fields", &media.headers)?;
        let lavf = match (media.from_start, media.whole_playlist) {
            (true, _) => LAVF_FROM_START,
            (false, true) => LAVF_WHOLE_PLAYLIST,
            (false, false) => LAVF,
        };
        self.count_from_start(!media.own_clock)?;
        self.ask_by_piece(media.by_piece);
        match (&media.audio_url, media.live) {
            // Played as one, so the footage kept of a live stream has its
            // sound: an audio file of its own isn't kept with it.
            (Some(audio), true) => {
                self.set_string_list(c"audio-files", &[])?;
                self.open_url(&together(&media.video_url, audio), lavf, true)
            }
            _ => {
                self.set_string_list(
                    c"audio-files",
                    &media.audio_url.iter().cloned().collect::<Vec<_>>(),
                )?;
                self.open_url(&media.video_url, lavf, media.live)
            }
        }
    }

    fn info(&self) -> BackendInfo {
        let version = self.core.api.version;
        BackendInfo {
            library: (&self.core.api.library_name).into(),
            version: format!("client API {}.{}", version >> 16, version & 0xffff),
        }
    }

    fn set_frame_sink(&mut self, sink: FrameSink) {
        *lock(&self.frames.sink) = Some(sink);
    }

    fn hide_picture(&mut self, hidden: bool, keep_decoding: bool) {
        self.frames.hide(hidden);
        let vid = if hidden && !keep_decoding {
            "no"
        } else {
            "auto"
        };
        if vid != self.vid {
            // mpv turns the video track off and on in place; the sound goes on.
            match self.command(&[b"set", b"vid", vid.as_bytes()]) {
                Ok(()) => self.vid = vid,
                Err(error) => tracing::warn!(
                    target: "cliptera::playback",
                    "Could not set the video track to {vid}: {error}"
                ),
            }
        }
        if !hidden {
            // Paused, no new frame would come.
            self.frames.redraw.store(true, Ordering::SeqCst);
            self.frames.wake();
        }
    }

    fn set_quiet(&mut self, quiet: bool) {
        self.frames.quiet.store(quiet, Ordering::SeqCst);
    }

    fn standing(&self) -> Option<Standing> {
        Some(*lock(&self.frames.standing))
    }

    fn capture_frame(&mut self, sink: CaptureSink) -> Result<(), PlaybackError> {
        if self.frames.video_width.load(Ordering::Relaxed) <= 0 {
            return Err(PlaybackError::Backend("no video is showing".into()));
        }
        *lock(&self.frames.capture) = Some(sink);
        *lock(&self.frames.due) = true;
        self.frames.wake.notify_one();
        Ok(())
    }

    fn load(&mut self, path: &Path) -> Result<(), PlaybackError> {
        *lock(&self.frames.capture) = None;
        self.set_string_list(c"http-header-fields", &[])?;
        self.set_string_list(c"audio-files", &[])?;
        self.set_flag(c"pause", true)?;
        self.count_from_start(true)?;
        self.keep_on_disk(false);
        let follows = matches!(self.role, Role::Source | Role::Stills);
        self.follow_seeks(follows.then_some(seeks::PATIENCE));
        self.open(&path_bytes(path))
    }

    fn set_hardware_decoding(&mut self, on: bool) {
        let decoder = decoder(on);
        if decoder == self.decoder {
            return;
        }
        // mpv changes the decoder of what is playing in place.
        match self.command(&[b"set", b"hwdec", decoder.as_bytes()]) {
            Ok(()) => {
                if decoder == "no" {
                    self.frames.card.set(false);
                }
                self.decoder = decoder;
            }
            Err(error) => tracing::warn!(
                target: "cliptera::playback",
                "This mpv cannot decode with {decoder}, so the processor decodes: {error}"
            ),
        }
    }

    fn set_online_quality(
        &mut self,
        quality: VideoQuality,
        live: bool,
    ) -> Result<(), PlaybackError> {
        let format = if live {
            quality.mpv_live_format()
        } else {
            quality.mpv_vod_format()
        };
        self.command(&[b"set", b"ytdl-format", format.as_bytes()])
    }

    fn set_ytdlp_path(&mut self, path: Option<&Path>) -> Result<(), PlaybackError> {
        let text = path.map(path_bytes).unwrap_or_default();
        let value = CString::new(text)
            .map_err(|_| PlaybackError::Backend("Tool path contains NUL".into()))?;
        let mut keys = [
            c"ytdl_hook-ytdl_path".as_ptr() as *mut c_char,
            c"ytdl_hook-try_ytdl_first".as_ptr() as *mut c_char,
        ];
        let mut values = [
            ffi::Node {
                value: ffi::NodeValue {
                    string: value.as_ptr() as *mut c_char,
                },
                format: ffi::FORMAT_STRING,
            },
            ffi::Node {
                value: ffi::NodeValue {
                    string: c"yes".as_ptr() as *mut c_char,
                },
                format: ffi::FORMAT_STRING,
            },
        ];
        let mut list = ffi::NodeList {
            count: 2,
            values: values.as_mut_ptr(),
            keys: keys.as_mut_ptr(),
        };
        let mut node = ffi::Node {
            value: ffi::NodeValue { list: &mut list },
            format: ffi::FORMAT_NODE_MAP,
        };
        // SAFETY: mpv copies the node and strings before returning. Config
        // loading is disabled; these are Cliptera's complete script options.
        let code = unsafe {
            (self.core.api.set_property_async)(
                self.core.handle,
                0,
                c"script-opts".as_ptr(),
                ffi::FORMAT_NODE,
                (&raw mut node).cast(),
            )
        };
        self.core.check(code)
    }
    fn load_url(&mut self, url: &str) -> Result<(), PlaybackError> {
        self.count_from_start(true)?;
        self.ask_by_piece(false);
        // mpv looks it up itself, and may find a live stream.
        self.open_url(url, LAVF, true)
    }

    fn save_cached_range(
        &mut self,
        start: Timecode,
        end: Timecode,
        output: &Path,
    ) -> Result<(), PlaybackError> {
        if end <= start {
            return Err(PlaybackError::Backend(
                "live clip end must be after start".into(),
            ));
        }
        {
            let mut pending = lock(&self.pending_dump);
            if pending.is_some() {
                return Err(PlaybackError::Backend(
                    "a live clip is already being saved".into(),
                ));
            }
            *pending = Some(output.to_path_buf());
        }

        let start = format!("{:.6}", start.as_secs_f64());
        let end = format!("{:.6}", end.as_secs_f64());
        let path = path_bytes(output);
        // A dump can only start and end at keyframes and its timestamps start
        // at zero. Ask mpv which range it is going to copy, so the exact
        // selection can be cut out of it. Replies arrive in this order.
        for args in [
            &[b"set".as_slice(), b"ab-loop-a", start.as_bytes()][..],
            &[b"set", b"ab-loop-b", end.as_bytes()],
            &[b"ab-loop-align-cache"],
        ] {
            let _ = self.command_with_reply(ALIGN_REPLY, args);
        }
        for (reply, name) in [
            (ALIGNED_START_REPLY, c"ab-loop-a"),
            (ALIGNED_END_REPLY, c"ab-loop-b"),
        ] {
            // SAFETY: valid handle and string.
            unsafe {
                (self.core.api.get_property_async)(
                    self.core.handle,
                    reply,
                    name.as_ptr(),
                    ffi::FORMAT_DOUBLE,
                )
            };
        }
        if let Err(err) = self.command_with_reply(
            DUMP_CACHE_REPLY,
            &[b"dump-cache", start.as_bytes(), end.as_bytes(), &path],
        ) {
            *lock(&self.pending_dump) = None;
            return Err(err);
        }
        Ok(())
    }

    fn cancel_cached_range(&mut self) -> Result<(), PlaybackError> {
        // SAFETY: handle remains alive; userdata identifies our asynchronous dump.
        unsafe {
            (self.core.api.abort_async_command)(self.core.handle, DUMP_CACHE_REPLY);
        }
        Ok(())
    }
    fn stop(&mut self) -> Result<(), PlaybackError> {
        *lock(&self.frames.capture) = None;
        lock(&self.frames.opening).done();
        lock(&self.frames.seeks).forget();
        self.frames.card.set(false);
        self.command(&[b"stop"])
    }

    fn play(&mut self) -> Result<(), PlaybackError> {
        self.set_flag(c"pause", false)
    }

    fn pause(&mut self) -> Result<(), PlaybackError> {
        self.set_flag(c"pause", true)
    }

    fn seek(&mut self, position: Timecode) -> Result<(), PlaybackError> {
        self.seek_to(position, true, false, 0)
    }

    fn step(&mut self, position: Timecode) -> Result<(), PlaybackError> {
        self.seek_to(position, true, true, 0)
    }

    fn set_volume(&mut self, volume: f32) -> Result<(), PlaybackError> {
        let mut value = f64::from(volume.clamp(0.0, 1.0)) * 100.0;
        // SAFETY: mpv copies the value before returning.
        let code = unsafe {
            (self.core.api.set_property_async)(
                self.core.handle,
                0,
                c"volume".as_ptr(),
                ffi::FORMAT_DOUBLE,
                (&raw mut value).cast(),
            )
        };
        self.core.check(code)
    }

    fn set_muted(&mut self, muted: bool) -> Result<(), PlaybackError> {
        self.set_flag(c"mute", muted)
    }

    fn load_sequence(&mut self, cuts: &[SequenceCut], start: f64) -> Result<(), PlaybackError> {
        // Lengths are counted in bytes, so no file name can end its entry.
        let mut list = b"edl://".to_vec();
        for cut in cuts {
            let path = path_bytes(&cut.path);
            list.extend(format!("%{}%", path.len()).into_bytes());
            list.extend(path);
            list.extend(format!(",{:.6},{:.6};", cut.start, cut.length).into_bytes());
        }
        self.load_at(&list, start)
    }

    fn load_directed(
        &mut self,
        cuts: &[SequenceCut],
        sound: Option<&Path>,
        start: f64,
    ) -> Result<(), PlaybackError> {
        self.command(&[b"change-list", b"audio-files", b"clr", b""])?;
        if let Some(sound) = sound {
            // Appended, a name is taken as it is, whatever is in it.
            self.command(&[
                b"change-list",
                b"audio-files",
                b"append",
                &path_bytes(sound),
            ])?;
        }
        self.load_sequence(cuts, start)
    }

    fn load_loop(&mut self, path: &Path, start: f64) -> Result<(), PlaybackError> {
        self.command(&[b"set", b"loop-file", b"inf"])?;
        self.load_at(&path_bytes(path), start)
    }

    fn set_speed(&mut self, speed: f64) -> Result<(), PlaybackError> {
        self.command(&[b"set", b"speed", format!("{speed:.4}").as_bytes()])
    }

    fn set_gain(&mut self, gain: f64) -> Result<(), PlaybackError> {
        // mpv's volume is cubic.
        let volume = gain.max(0.0).cbrt() * 100.0;
        self.command(&[b"set", b"volume", format!("{volume:.3}").as_bytes()])
    }

    fn set_video_filter(&mut self, graph: &str) -> Result<(), PlaybackError> {
        let filter = match graph {
            "" => String::new(),
            graph => {
                // One that chose its own scaler keeps it: `editor::ENLARGING`.
                let scaler = match graph.starts_with("sws_flags=") {
                    true => "",
                    false => EDIT_SCALER,
                };
                let graph = format!("{scaler}{graph}");
                format!("lavfi=graph=%{}%{graph}:o=%9%threads=1", graph.len())
            }
        };
        self.command(&[b"set", b"vf", filter.as_bytes()])
    }
}

impl MpvPlayer {
    /// Goes to `position` once the file is open.
    fn seek_to(
        &self,
        position: Timecode,
        exact: bool,
        patient: bool,
        ticket: u64,
    ) -> Result<(), PlaybackError> {
        let target = Target {
            seconds: format!("{:.6}", position.as_secs_f64()),
            exact,
            patient,
            ticket,
        };
        if lock(&self.frames.opening).hold(&target) {
            return Ok(());
        }
        if !patient {
            // Of the place left: it isn't wanted any more.
            self.frames.arrived.store(false, Ordering::SeqCst);
            self.frames.overtaken.store(true, Ordering::SeqCst);
        }
        self.core.go_to(&self.frames, target)
    }

    /// Whether the seeks of what is loaded next are followed, and for how
    /// long a picture is waited for. A live stream's aren't: what it shows
    /// meanwhile is shown.
    fn follow_seeks(&self, patience: Option<Duration>) {
        let mut seeks = lock(&self.frames.seeks);
        seeks.forget();
        seeks.wait_for(patience.unwrap_or(seeks::PATIENCE));
        drop(seeks);
        self.frames.arrived.store(false, Ordering::SeqCst);
        self.frames
            .followed
            .store(patience.is_some(), Ordering::SeqCst);
    }

    /// Whether positions count from where what is loaded next starts, or are
    /// its own timestamps.
    fn count_from_start(&self, on: bool) -> Result<(), PlaybackError> {
        let value: &[u8] = if on { b"yes" } else { b"no" };
        self.command(&[b"set", b"rebase-start-time", value])
    }

    /// Loads online media paused, read with the libavformat options `lavf`.
    fn open_url(&self, url: &str, lavf: &str, live: bool) -> Result<(), PlaybackError> {
        *lock(&self.frames.capture) = None;
        self.set_flag(c"pause", true)?;
        self.command(&[b"set", b"demuxer-lavf-o", lavf.as_bytes()])?;
        self.keep_on_disk(true);
        self.follow_seeks((!live).then_some(seeks::ONLINE_PATIENCE));
        self.open(url.as_bytes())
    }

    /// Whether what is loaded next over the network is asked for a few
    /// megabytes at a time. YouTube slows a request for all that follows down
    /// to twice the speed it plays at: a seek took seconds. FFmpeg before 8
    /// can't, and mpv then only says so.
    fn ask_by_piece(&self, on: bool) {
        self.try_set(b"stream-lavf-o", if on { BY_PIECE } else { b"" });
    }

    /// Opens a small version of an online video, to take pictures of it. What
    /// it reads isn't kept.
    fn load_small(&self, small: &Online) -> Result<(), PlaybackError> {
        *lock(&self.frames.capture) = None;
        self.set_string_list(c"http-header-fields", &small.headers)?;
        self.ask_by_piece(small.by_piece);
        self.set_flag(c"pause", true)?;
        self.count_from_start(true)?;
        self.follow_seeks(Some(seeks::ONLINE_PATIENCE));
        self.open(small.url.as_bytes())
    }

    /// Opens `media` with the options already set.
    fn open(&self, media: &[u8]) -> Result<(), PlaybackError> {
        // Starting a card's decoder is when a driver is likeliest to fail.
        self.frames.card.set(self.decoder != "no");
        lock(&self.frames.opening).ask();
        let opened = self.command_with_reply(LOAD_REPLY, &[b"loadfile", media]);
        if opened.is_err() {
            lock(&self.frames.opening).taken(false);
        }
        opened
    }

    /// Online media is kept on disk, in a file mpv deletes when playback
    /// closes, so a live stream can be clipped as far back as it has
    /// played. Files, and a disk or an mpv that can't, keep a few minutes in
    /// memory.
    fn keep_on_disk(&self, online: bool) {
        let on_disk = online
            && online_cache_dir().is_some_and(|dir| {
                let dir = path_bytes(&dir);
                // Its name before mpv 0.37, and since. Each mpv refuses one.
                self.try_set(b"cache-dir", &dir)
                    && self.try_set(b"demuxer-cache-dir", &dir)
                    && self.try_set(b"cache-on-disk", b"yes")
            });
        if !on_disk {
            self.try_set(b"cache-on-disk", b"no");
        }
        let back = if on_disk {
            ONLINE_BACK_BYTES
        } else {
            LOCAL_BACK_BYTES
        };
        self.try_set(b"demuxer-max-back-bytes", back.as_bytes());
    }

    /// Whether mpv was asked: it says later, in the log, if it refuses.
    fn try_set(&self, name: &[u8], value: &[u8]) -> bool {
        self.command_with_reply(TRY_REPLY, &[b"set", name, value])
            .inspect_err(|error| {
                tracing::debug!(target: "cliptera::playback", "mpv {}: {error}", String::from_utf8_lossy(name))
            })
            .is_ok()
    }

    /// Loads media paused at `start` seconds.
    fn load_at(&self, media: &[u8], start: f64) -> Result<(), PlaybackError> {
        *lock(&self.frames.capture) = None;
        self.set_flag(c"pause", true)?;
        self.keep_on_disk(false);
        self.command(&[
            b"set",
            b"start",
            format!("{:.6}", start.max(0.0)).as_bytes(),
        ])?;
        self.open(media)
    }
}

impl Drop for MpvPlayer {
    /// Stops both threads, then releases the render context and mpv, in the
    /// order libmpv requires.
    fn drop(&mut self) {
        self.frames.quit.store(true, Ordering::SeqCst);
        *lock(&self.frames.due) = true;
        self.frames.wake.notify_all();
        if let Some(thread) = self.render_thread.take() {
            let _ = thread.join();
        }
        // SAFETY: the render thread has stopped. Detach the callback before
        // freeing the context so libmpv cannot race a late callback against
        // teardown.
        if !self.core.render.is_null() {
            unsafe {
                (self.core.api.render_context_set_update_callback)(
                    self.core.render,
                    None,
                    std::ptr::null_mut(),
                );
                (self.core.api.render_context_free)(self.core.render);
            }
        }

        self.quit_events.store(true, Ordering::SeqCst);
        // SAFETY: valid handle.
        unsafe { (self.core.api.wakeup)(self.core.handle) };
        if let Some(thread) = self.event_thread.take() {
            let _ = thread.join();
        }
        // SAFETY: both threads have stopped and the render context is gone.
        unsafe { (self.core.api.terminate_destroy)(self.core.handle) };
        self.frames.card.set(false);
        tracing::debug!(target: "cliptera::playback", "Player released");
    }
}

/// Called by mpv (from any thread) when a new frame may be due.
unsafe extern "C" fn on_render_update(context: *mut c_void) {
    if context.is_null() {
        return;
    }
    // SAFETY: non-null `context` is the `Frames` registered in
    // `MpvPlayer::new`.
    let frames = unsafe { &*(context as *const Frames) };
    frames.handed.store(true, Ordering::SeqCst);
    frames.wake();
}

/// 64-byte aligned storage, as mpv's software renderer prefers.
#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct Block([u8; 64]);

fn render_loop(core: &Core, frames: &Frames, role: Role) {
    let mut target: Vec<Block> = Vec::new();
    let mut last_render: Option<Instant> = None;
    let mut last_size = None;
    let mut skipped = false;
    let max = role.largest();
    loop {
        // A skipped frame that turns out to be the last one, as at the end of
        // a seek, is drawn after all.
        let mut late = false;
        {
            let mut due = lock(&frames.due);
            while !*due {
                if !skipped {
                    due = frames.wake.wait(due).unwrap_or_else(|p| p.into_inner());
                    continue;
                }
                let (next, waited) = frames
                    .wake
                    .wait_timeout(due, 2 * PREVIEW_FRAME_INTERVAL)
                    .unwrap_or_else(|p| p.into_inner());
                due = next;
                if waited.timed_out() && !*due {
                    late = true;
                    break;
                }
            }
            *due = false;
        }
        if frames.quit.load(Ordering::SeqCst) {
            return;
        }
        let handed = frames.handed.swap(false, Ordering::SeqCst);
        // SAFETY: the render context is valid until this thread is joined.
        let flags = unsafe { (core.api.render_context_update)(core.render) };
        if frames.hidden.load(Ordering::SeqCst) && lock(&frames.capture).is_none() {
            // Its page isn't shown: the frame is passed over, not drawn.
            if flags & ffi::RENDER_UPDATE_FRAME != 0 {
                skip_frame(core);
            }
            skipped = false;
            continue;
        }
        frames.overtaken.store(false, Ordering::SeqCst);
        let arrived = frames.arrived.swap(false, Ordering::SeqCst);
        if !arrived && frames.elsewhere() {
            // Of the place left, or of one nobody wants any more. The right
            // one is asked for once mpv says it is there.
            if flags & ffi::RENDER_UPDATE_FRAME != 0 {
                skip_frame(core);
            }
            skipped = false;
            continue;
        }
        let forced = frames.redraw.swap(false, Ordering::SeqCst) || arrived;
        let video = (
            frames.video_width.load(Ordering::Relaxed),
            frames.video_height.load(Ordering::Relaxed),
        );
        let capture = lock(&frames.capture).take();
        if let Some(capture) = capture {
            // Without a new frame (paused) mpv draws the current one again.
            let largest = match role {
                Role::Stills => max,
                _ => MAX_CAPTURE,
            };
            let size = frame_size(video.0, video.1, largest);
            capture(render_frame(core, &mut target, size));
            if role == Role::Stills {
                // Nothing else is drawn of them.
                continue;
            }
            // The preview keeps its small buffer.
            target = Vec::new();
        }
        let size = match role {
            Role::Edit if video.0 <= 0 || video.1 <= 0 => {
                frame_size(video.0, video.1, FIRST_EDIT_FRAME)
            }
            _ => frame_size(video.0, video.1, max),
        };
        // The first frame arrives before its size is known; paused, there
        // would be no second one.
        let resized = matches!(role, Role::Edit | Role::Layer | Role::Directed)
            && video.0 > 0
            && video.1 > 0
            && last_size.is_some_and(|last| last != size);
        if flags & ffi::RENDER_UPDATE_FRAME == 0 && !late && !resized && !forced {
            // mpv waits 0.2 s for this thread to take a frame, then goes past
            // it, as on a busy computer. It may be the last one, too.
            skipped |= handed;
            continue;
        }
        let redraw = late || resized || forced;
        let emit_frame =
            redraw || last_render.is_none_or(|last| last.elapsed() >= PREVIEW_FRAME_INTERVAL);
        if !emit_frame {
            // The UI shows at most ~30 frames per second. mpv still needs every
            // frame "rendered" to keep A/V timing, but SKIP_RENDERING advances
            // it without running the CPU scaler/colour conversion for a frame
            // that would be thrown away. On a 60 fps stream this halves the
            // software rendering work.
            skip_frame(core);
            skipped = true;
            continue;
        }
        skipped = false;
        last_render = Some(Instant::now());
        last_size = Some(size);

        let frame = render_frame(core, &mut target, size);
        // Locked until it is shown: once another place is asked for, no
        // picture of the one left comes any more.
        let seeks = lock(&frames.seeks);
        let unwanted = !arrived || frames.overtaken.load(Ordering::SeqCst);
        if unwanted && seeks.waiting(Instant::now()) {
            // Another place was asked for while it was drawn.
            continue;
        }
        if let Some(frame) = frame {
            frames.show(frame);
        }
    }
}

/// Lets mpv go past a frame without drawing it.
fn skip_frame(core: &Core) {
    let mut skip: c_int = 1;
    let mut params = [
        ffi::RenderParam {
            kind: ffi::RENDER_PARAM_SKIP_RENDERING,
            data: (&raw mut skip).cast(),
        },
        ffi::RenderParam {
            kind: ffi::RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];
    // SAFETY: a terminated parameter list; no target surface is needed when
    // skipping.
    unsafe { (core.api.render_context_render)(core.render, params.as_mut_ptr()) };
}

/// Renders the current frame at `width`×`height` into `target` and packs it.
fn render_frame(
    core: &Core,
    target: &mut Vec<Block>,
    (width, height): (usize, usize),
) -> Option<VideoFrame> {
    let row = width * 4;
    let stride = row.next_multiple_of(64);
    // libmpv requires size_t*, not int*. On 64-bit hosts an int
    // lets mpv read past this value and calculate an invalid row address.
    let mut stride_param: usize = stride;
    target.resize((stride * height).div_ceil(64), Block([0; 64]));
    let mut size = [width as c_int, height as c_int];
    // FFmpeg turns video into this order of colours in half the time it
    // takes for the other (measured 2026-12-22), and as exactly.
    let mut format = *b"bgr0\0";
    let mut params = [
        ffi::RenderParam {
            kind: ffi::RENDER_PARAM_SW_SIZE,
            data: size.as_mut_ptr().cast(),
        },
        ffi::RenderParam {
            kind: ffi::RENDER_PARAM_SW_FORMAT,
            data: format.as_mut_ptr().cast(),
        },
        ffi::RenderParam {
            kind: ffi::RENDER_PARAM_SW_STRIDE,
            data: (&raw mut stride_param).cast(),
        },
        ffi::RenderParam {
            kind: ffi::RENDER_PARAM_SW_POINTER,
            data: target.as_mut_ptr().cast(),
        },
        ffi::RenderParam {
            kind: ffi::RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];
    // SAFETY: the target holds `stride * height` bytes.
    let code = unsafe { (core.api.render_context_render)(core.render, params.as_mut_ptr()) };
    if code < 0 {
        tracing::debug!(target: "cliptera::playback", "Frame not rendered: {}", core.api.error_text(code));
        return None;
    }
    // SAFETY: `Block` is plain bytes.
    let bytes =
        unsafe { std::slice::from_raw_parts(target.as_ptr().cast::<u8>(), target.len() * 64) };
    Some(VideoFrame {
        width: width as u32,
        height: height as u32,
        rgba: pack_rgba(bytes, stride, row, height),
    })
}

/// mpv's audio driver from `CLIPTERA_AUDIO_OUTPUT` (such as `pulse`, `alsa` or
/// `null` for none), for machines where the automatic choice is wrong.
fn audio_output() -> Option<String> {
    std::env::var("CLIPTERA_AUDIO_OUTPUT")
        .ok()
        .filter(|name| !name.is_empty())
        .filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

/// mpv's `hwdec` for decoding on the graphics card (`card`) or the
/// processor. On the card only through decoders that copy each frame back,
/// as the software preview needs, and among those only the ones mpv knows
/// to be safe: NVDEC, VA-API, D3D11VA, DXVA2. Where none can decode a video
/// (no card that can, or a codec it can't, like AV1 on older cards), the
/// processor does. `CLIPTERA_HWDEC` chooses for testing, e.g. `no` or
/// `vaapi-copy`.
fn decoder(card: bool) -> String {
    const ALLOWED: &[&str] = &[
        "no",
        "auto-copy-safe",
        "auto-copy",
        "vaapi-copy",
        "nvdec-copy",
        "cuda-copy",
        "d3d11va-copy",
        "dxva2-copy",
    ];
    std::env::var("CLIPTERA_HWDEC")
        .ok()
        .filter(|value| ALLOWED.contains(&value.as_str()))
        .unwrap_or_else(|| if card { "auto-copy-safe" } else { "no" }.to_owned())
}

/// Copies `height` rows of `row` bytes out of a strided "bgr0" surface in a
/// single pass: red first, and the undefined fourth byte made opaque.
fn pack_rgba(bytes: &[u8], stride: usize, row: usize, height: usize) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(row * height);
    for line in bytes.chunks_exact(stride).take(height) {
        let (pixels, _) = line[..row].as_chunks::<4>();
        rgba.extend(pixels.iter().flat_map(|[b, g, r, _]| [*r, *g, *b, 255]));
    }
    rgba
}

/// Fits the video's display size into a maximum, keeping its aspect.
fn frame_size(video_width: i64, video_height: i64, (max_w, max_h): (i64, i64)) -> (usize, usize) {
    if video_width <= 0 || video_height <= 0 {
        return (max_w as usize, max_h as usize);
    }
    let scale = f64::min(
        1.0,
        f64::min(
            max_w as f64 / video_width as f64,
            max_h as f64 / video_height as f64,
        ),
    );
    let w = ((video_width as f64 * scale).round() as usize).max(2);
    let h = ((video_height as f64 * scale).round() as usize).max(2);
    (w, h)
}

/// Bound diagnostic bursts from corrupt streams without slowing decoding.
/// How often damaged-packet diagnostics are summarised in the log.
const CORRUPT_SUMMARY_INTERVAL: Duration = Duration::from_secs(30);

/// Decoder/demuxer messages that only describe damaged input packets. mpv
/// conceals or drops the affected frames; they are not actionable per line.
fn is_corrupt_packet_diagnostic(prefix: &str, body: &str) -> bool {
    const NEEDLES: &[&str] = &[
        "no frame",
        "error while decoding",
        "reference overflow",
        "reference count overflow",
        "Missing reference picture",
        "co located POCs unavailable",
        "chroma_log2_weight_denom",
        "illegal memory management control operation",
        "illegal reordering_of_pic_nums_idc",
        "illegal modification_of_pic_nums_idc",
        "deblocking_filter_idc",
        "deblocking filter parameters",
        "top block unavailable",
        "left block unavailable",
        "cabac_init_idc",
        "Unexpected offset",
        "out of range",
        "decode_slice_header error",
        "non-existing PPS",
        "non-existing SPS",
        "concealing",
        "Invalid NAL unit",
        "slice type",
        "negative number of zero coeffs",
        "cabac decode of qscale diff failed",
        "mb_type",
        "Frame num gap",
        "number of reference frames",
        "missing picture in access unit",
        "corrupt decoded frame",
        "Packet corrupt",
        "PES packet size mismatch",
    ];
    matches!(
        prefix,
        "ffmpeg" | "ffmpeg/video" | "ffmpeg/demuxer" | "vd" | "lavf"
    ) && NEEDLES.iter().any(|needle| body.contains(needle))
}

/// Counts damaged-packet diagnostics and yields a total once per interval.
struct CorruptPacketSummary {
    since: Instant,
    count: u64,
}
impl CorruptPacketSummary {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            count: 0,
        }
    }
    /// Records one diagnostic; returns the count to report when the
    /// interval has elapsed.
    fn record(&mut self, now: Instant) -> Option<u64> {
        self.count += 1;
        if now.duration_since(self.since) < CORRUPT_SUMMARY_INTERVAL {
            return None;
        }
        let count = std::mem::take(&mut self.count);
        self.since = now;
        Some(count)
    }
}

struct LogBudget {
    since: Instant,
    count: u64,
}
impl LogBudget {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            count: 0,
        }
    }
    fn admit(&mut self, now: Instant) -> (bool, u64) {
        let mut suppressed = 0;
        if now.duration_since(self.since) >= Duration::from_secs(1) {
            suppressed = self.count.saturating_sub(5);
            self.count = 0;
            self.since = now;
        }
        self.count = self.count.saturating_add(1);
        (self.count <= 5, suppressed)
    }
}

fn event_loop(
    core: &Core,
    frames: &Frames,
    quit: &AtomicBool,
    send: &dyn Fn(PlaybackEvent),
    stills: Option<&EventSink>,
    pending_dump: &Mutex<Option<PathBuf>>,
) {
    let mut paused = true;
    let mut last_position = Instant::now();
    let mut pending_position = None;
    let mut last_poll = Instant::now();
    let mut log_budget = LogBudget::new(Instant::now());
    let mut corrupt_packets = CorruptPacketSummary::new(Instant::now());
    let mut aligned_start = None;
    let mut aligned_end = None;
    let mut decoded_by: Option<String> = None;

    loop {
        // SAFETY: valid handle; the event stays valid until the next call.
        let event_ptr = unsafe { (core.api.wait_event)(core.handle, 0.1) };
        if event_ptr.is_null() {
            tracing::error!(target: "cliptera::playback", "mpv returned a null event pointer");
            return;
        }
        // SAFETY: checked non-null above.
        let event = unsafe { &*event_ptr };
        if quit.load(Ordering::SeqCst) || event.event_id == ffi::EVENT_SHUTDOWN {
            return;
        }
        if last_poll.elapsed() >= Duration::from_secs(1) {
            send(PlaybackEvent::Poll);
            last_poll = Instant::now();
        }
        match event.event_id {
            ffi::EVENT_PROPERTY_CHANGE => {
                if event.data.is_null() {
                    tracing::debug!(target: "cliptera::playback", "mpv property event had no data");
                    continue;
                }
                // SAFETY: checked non-null; PROPERTY_CHANGE carries an
                // mpv_event_property.
                let property = unsafe { &*(event.data as *const ffi::EventProperty) };
                if event.reply_userdata == 10 {
                    send(PlaybackEvent::CacheRanges(cached_ranges(property)));
                    continue;
                }
                let value = PropertyValue::read(property);
                match (event.reply_userdata, value) {
                    (1, PropertyValue::Double(_)) if lock(&frames.seeks).ahead(Instant::now()) => {
                        // Of the place left; the new one is told next.
                        pending_position = None;
                    }
                    (1, PropertyValue::Double(secs)) => {
                        if let Ok(position) = Timecode::from_secs_f64(secs.max(0.0)) {
                            if paused || last_position.elapsed() >= POSITION_INTERVAL {
                                send(PlaybackEvent::Position(position));
                                last_position = Instant::now();
                                pending_position = None;
                            } else {
                                pending_position = Some(position);
                            }
                        }
                    }
                    (2, PropertyValue::Double(secs)) => {
                        if let Ok(duration) = Timecode::from_secs_f64(secs) {
                            send(PlaybackEvent::Duration(duration));
                        }
                    }
                    (3, PropertyValue::Flag(value)) => {
                        paused = value;
                        if let Some(position) = pending_position.take() {
                            send(PlaybackEvent::Position(position));
                        }
                        send(PlaybackEvent::Paused(value));
                    }
                    (4, PropertyValue::Flag(value)) => send(PlaybackEvent::EndReached(value)),
                    (5, PropertyValue::Double(volume)) => send(PlaybackEvent::Volume(
                        (volume / 100.0).clamp(0.0, 1.0) as f32,
                    )),
                    (6, PropertyValue::Flag(value)) => send(PlaybackEvent::Muted(value)),
                    (7, value) => frames.resize(&frames.video_width, value.int()),
                    (8, value) => frames.resize(&frames.video_height, value.int()),
                    (9, PropertyValue::Text(name)) => send(PlaybackEvent::AudioOutput(Some(name))),
                    (9, PropertyValue::None) => send(PlaybackEvent::AudioOutput(None)),
                    // Which decoder the video got: "no" is the processor.
                    (11, PropertyValue::Text(name)) => {
                        if decoded_by.as_deref() != Some(name.as_str()) {
                            if name == "no" {
                                tracing::info!(target: "cliptera::playback", "Video is decoded on the processor");
                            } else {
                                tracing::info!(target: "cliptera::playback", "Video is decoded on the graphics card ({name})");
                            }
                        }
                        frames.card.set(name != "no");
                        decoded_by = Some(name);
                    }
                    _ => {}
                }
            }
            ffi::EVENT_FILE_LOADED => {
                // A seek asked for while it was opening.
                let seek = lock(&frames.opening).opened();
                if let Some(target) = seek {
                    if let Err(error) = core.go_to(frames, target) {
                        tracing::warn!(target: "cliptera::playback", "Seek after opening failed: {error}");
                    }
                }
            }
            ffi::EVENT_SEEK => {
                let mut seeks = lock(&frames.seeks);
                let next = seeks.began();
                if let Err(error) = core.send(&mut seeks, next) {
                    tracing::warn!(target: "cliptera::playback", "Seek failed: {error}");
                }
            }
            ffi::EVENT_PLAYBACK_RESTART => {
                let arrived = lock(&frames.seeks).arrived();
                match (arrived, stills) {
                    (Some(target), Some(sink)) => stills::take(core, frames, &target, sink),
                    // Only sound has no picture to draw.
                    (Some(_), None) if core.number(c"dwidth").is_some_and(|w| w > 0.0) => {
                        // Drawn now, not when a next one comes.
                        frames.arrived.store(true, Ordering::SeqCst);
                        frames.wake();
                    }
                    _ => {}
                }
                let mut seeks = lock(&frames.seeks);
                let later = seeks.later(Instant::now());
                if let Err(error) = core.send(&mut seeks, later) {
                    tracing::warn!(target: "cliptera::playback", "Seek failed: {error}");
                }
            }
            ffi::EVENT_END_FILE => {
                if event.data.is_null() {
                    tracing::debug!(target: "cliptera::playback", "mpv end-file event had no data");
                    continue;
                }
                // SAFETY: checked non-null; END_FILE carries an
                // mpv_event_end_file.
                let end = unsafe { &*(event.data as *const ffi::EventEndFile) };
                if end.reason == ffi::END_FILE_REASON_ERROR {
                    let held = lock(&frames.opening).opened();
                    let asked = lock(&frames.seeks).forget();
                    if let (Some(sink), Some(target)) = (stills, held.or(asked)) {
                        stills::fail(&target, sink);
                    }
                    send(PlaybackEvent::Failed(core.api.error_text(end.error)));
                }
            }
            ffi::EVENT_GET_PROPERTY_REPLY => {
                let time = if event.error < 0 || event.data.is_null() {
                    None
                } else {
                    // SAFETY: checked non-null; GET_PROPERTY_REPLY carries an
                    // mpv_event_property.
                    match PropertyValue::read(unsafe {
                        &*(event.data as *const ffi::EventProperty)
                    }) {
                        PropertyValue::Double(secs) => Timecode::from_secs_f64(secs.max(0.0)).ok(),
                        _ => None,
                    }
                };
                match event.reply_userdata {
                    ALIGNED_START_REPLY => aligned_start = time,
                    ALIGNED_END_REPLY => aligned_end = time,
                    _ => {}
                }
            }
            ffi::EVENT_COMMAND_REPLY if event.reply_userdata == LOAD_REPLY => {
                lock(&frames.opening).taken(event.error >= 0);
                if event.error < 0 {
                    send(PlaybackEvent::Error(core.api.error_text(event.error)));
                }
            }
            ffi::EVENT_COMMAND_REPLY if event.reply_userdata >= SEEK_REPLY => {
                if event.error >= 0 {
                    lock(&frames.seeks).taken(event.reply_userdata - SEEK_REPLY);
                    continue;
                }
                let error = core.api.error_text(event.error);
                let refused = lock(&frames.seeks).refused(event.reply_userdata - SEEK_REPLY);
                match (stills, refused) {
                    (Some(sink), Some(target)) => stills::fail(&target, sink),
                    (None, Some(_)) => send(PlaybackEvent::Error(error)),
                    (_, None) => {}
                }
            }
            ffi::EVENT_COMMAND_REPLY if event.reply_userdata == ALIGN_REPLY => {
                if event.error < 0 {
                    tracing::debug!(target: "cliptera::playback", "Cache range not aligned: {}", core.api.error_text(event.error));
                }
            }
            ffi::EVENT_COMMAND_REPLY if event.reply_userdata == DUMP_CACHE_REPLY => {
                let output = lock(pending_dump).take();
                let copied = aligned_start
                    .take()
                    .zip(aligned_end.take())
                    .and_then(|(start, end)| TimeRange::new(start, end).ok());
                if event.error < 0 {
                    send(PlaybackEvent::CacheDumpFailed(
                        core.api.error_text(event.error),
                    ));
                } else if let Some(output) = output {
                    send(PlaybackEvent::CacheDumpFinished { output, copied });
                }
            }
            ffi::EVENT_COMMAND_REPLY if event.reply_userdata == TRY_REPLY => {
                if event.error < 0 {
                    let error = core.api.error_text(event.error);
                    tracing::debug!(target: "cliptera::playback", "mpv doesn't have an option: {error}");
                }
            }
            ffi::EVENT_COMMAND_REPLY | ffi::EVENT_SET_PROPERTY_REPLY if event.error < 0 => {
                send(PlaybackEvent::Error(core.api.error_text(event.error)));
            }
            ffi::EVENT_LOG_MESSAGE => {
                if event.data.is_null() {
                    continue;
                }
                // SAFETY: checked non-null; LOG_MESSAGE carries an
                // mpv_event_log_message.
                let message = unsafe { &*(event.data as *const ffi::EventLogMessage) };
                let text = |p: *const c_char| {
                    if p.is_null() {
                        return String::new();
                    }
                    // SAFETY: checked non-null; mpv's strings are valid until
                    // the next event.
                    unsafe { CStr::from_ptr(p) }
                        .to_string_lossy()
                        .trim()
                        .to_owned()
                };
                let prefix = text(message.prefix);
                let body = text(message.text);
                let now = Instant::now();
                if is_corrupt_packet_diagnostic(&prefix, &body) {
                    // Damaged stream data (typically around live ad or
                    // discontinuity boundaries): libavcodec reports one line
                    // per bad slice, hundreds per second. Keep the detail at
                    // debug level and report a single periodic summary.
                    tracing::debug!(target: "cliptera::playback", "mpv [{prefix}]: {body}");
                    if let Some(count) = corrupt_packets.record(now) {
                        tracing::warn!(
                            target: "cliptera::playback",
                            "Skipped {count} damaged video packets in the last {}s (corrupt data from the stream, e.g. around ads); playback continues",
                            CORRUPT_SUMMARY_INTERVAL.as_secs()
                        );
                    }
                    continue;
                }
                let (admit, suppressed) = log_budget.admit(now);
                if suppressed > 0 {
                    tracing::warn!(target: "cliptera::playback", "Suppressed {suppressed} repeated mpv diagnostics in the last burst");
                }
                if admit {
                    tracing::warn!(target: "cliptera::playback", "mpv [{prefix}]: {body}");
                }
            }
            _ => {
                if let Some(position) = pending_position.take() {
                    if last_position.elapsed() >= POSITION_INTERVAL {
                        send(PlaybackEvent::Position(position));
                        last_position = Instant::now();
                    } else {
                        pending_position = Some(position);
                    }
                }
            }
        }
    }
}

enum PropertyValue {
    None,
    Flag(bool),
    Int(i64),
    Double(f64),
    Text(String),
}

impl PropertyValue {
    fn read(property: &ffi::EventProperty) -> Self {
        if property.data.is_null() {
            return Self::None;
        }
        // SAFETY: `data` points to a value of the announced format.
        unsafe {
            match property.format {
                ffi::FORMAT_FLAG => Self::Flag(*(property.data as *const c_int) != 0),
                ffi::FORMAT_INT64 => Self::Int(*(property.data as *const i64)),
                ffi::FORMAT_DOUBLE => Self::Double(*(property.data as *const f64)),
                ffi::FORMAT_STRING => {
                    let text = *(property.data as *const *const c_char);
                    if text.is_null() {
                        Self::None
                    } else {
                        Self::Text(CStr::from_ptr(text).to_string_lossy().into_owned())
                    }
                }
                _ => Self::None,
            }
        }
    }

    fn int(&self) -> i64 {
        match self {
            Self::Int(value) => *value,
            _ => 0,
        }
    }
}

fn cstring(text: &str) -> CString {
    CString::new(text).expect("constant without NUL bytes")
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

/// Where online media is kept while it plays: `CLIPTERA_CACHE_DIR` or the
/// user's cache folder. mpv removes each file as soon as it has opened it,
/// so nothing is left behind. `None` without enough room.
pub(crate) fn online_cache_dir() -> Option<PathBuf> {
    let base = match std::env::var_os("CLIPTERA_CACHE_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        // Unit tests never write to the user's folders.
        None if cfg!(test) => return None,
        None => directories::ProjectDirs::from("app", "Cliptera", "Cliptera")?
            .cache_dir()
            .to_path_buf(),
    };
    let dir = base.join("live");
    std::fs::create_dir_all(&dir).ok()?;
    match fs2::available_space(&dir) {
        Ok(free) if free < DISK_CACHE_MIN_FREE => {
            tracing::warn!(
                target: "cliptera::playback",
                "Only {} GB free in {}: online videos are kept in memory, a few minutes of them",
                free >> 30,
                dir.display()
            );
            None
        }
        _ => Some(dir),
    }
}

// Read and copy mpv-owned nodes only while the property event is alive.
fn cached_ranges(property: &ffi::EventProperty) -> Vec<crate::domain::TimeRange> {
    if property.format != ffi::FORMAT_NODE || property.data.is_null() {
        return Vec::new();
    }
    // SAFETY: FORMAT_NODE property data is an mpv_node, owned until the next wait_event.
    unsafe {
        let node = &*(property.data as *const ffi::Node);
        let Some(ranges) = node_field(node, "seekable-ranges") else {
            return Vec::new();
        };
        if ranges.format != ffi::FORMAT_NODE_ARRAY || ranges.value.list.is_null() {
            return Vec::new();
        }
        let list = &*ranges.value.list;
        if list.count <= 0 || list.values.is_null() {
            return Vec::new();
        }
        std::slice::from_raw_parts(list.values, list.count as usize)
            .iter()
            .filter_map(|range| {
                let start = node_field(range, "start")?;
                let end = node_field(range, "end")?;
                if start.format != ffi::FORMAT_DOUBLE || end.format != ffi::FORMAT_DOUBLE {
                    return None;
                }
                let start = Timecode::from_secs_f64(start.value.double.max(0.0)).ok()?;
                let end = Timecode::from_secs_f64(end.value.double).ok()?;
                crate::domain::TimeRange::new(start, end).ok()
            })
            .collect()
    }
}
unsafe fn node_field<'a>(node: &'a ffi::Node, key: &str) -> Option<&'a ffi::Node> {
    // SAFETY: caller provides a live mpv-owned node. The tag and pointers are checked.
    unsafe {
        if node.format != ffi::FORMAT_NODE_MAP || node.value.list.is_null() {
            return None;
        }
        let list = &*node.value.list;
        if list.count <= 0 || list.values.is_null() || list.keys.is_null() {
            return None;
        }
        for i in 0..list.count as usize {
            let name = *list.keys.add(i);
            if !name.is_null() && CStr::from_ptr(name).to_bytes() == key.as_bytes() {
                return Some(&*list.values.add(i));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seek_waits_for_the_last_file_asked_for() {
        let to = |seconds: &str| Target {
            seconds: seconds.into(),
            exact: true,
            patient: false,
            ticket: 0,
        };
        let mut opening = Opening::default();
        assert!(!opening.hold(&to("1")), "nothing is opening");
        opening.ask();
        opening.taken(true);
        opening.ask();
        assert!(opening.hold(&to("2")));
        // The first one opened: the second is still to.
        assert_eq!(opening.opened(), None);
        assert!(opening.hold(&to("3")));
        opening.taken(true);
        assert_eq!(opening.opened(), Some(to("3")));
        assert!(!opening.hold(&to("4")));
        // Refused: nothing is opening.
        opening.ask();
        opening.taken(false);
        assert!(!opening.hold(&to("5")));
    }

    #[test]
    fn damaged_h264_packets_are_summarised_not_logged_per_line() {
        for body in [
            "h264: QP 4294966043 out of range",
            "h264: decode_slice_header error",
            "h264: non-existing PPS 0 referenced",
            "h264: error while decoding MB 12 3",
        ] {
            assert!(is_corrupt_packet_diagnostic("ffmpeg/video", body), "{body}");
        }
        assert!(!is_corrupt_packet_diagnostic(
            "ao",
            "Failed to initialize audio driver"
        ));
        assert!(!is_corrupt_packet_diagnostic(
            "ffmpeg/video",
            "Unsupported codec"
        ));

        let start = Instant::now();
        let mut summary = CorruptPacketSummary::new(start);
        // 170 errors every 2 s for a minute, like the reported Twitch log.
        let reports: Vec<u64> = (0..30u64)
            .flat_map(|tick| std::iter::repeat_n(tick, 170))
            .filter_map(|tick| summary.record(start + Duration::from_secs(tick * 2)))
            .collect();
        assert_eq!(reports.len(), 1, "one line per 30 s instead of ~2 per 2 s");
        assert_eq!(reports[0], 15 * 170 + 1);
    }

    #[test]
    fn corrupt_stream_diagnostics_cannot_flood_the_ui() {
        let now = Instant::now();
        let mut budget = LogBudget::new(now);
        let admitted = (0..1000).filter(|_| budget.admit(now).0).count();
        assert_eq!(admitted, 5);
        assert_eq!(budget.admit(now + Duration::from_secs(1)), (true, 995));
    }

    #[test]
    fn real_webpage_preview_without_mpv_scripts() {
        use crate::infrastructure::{tool_locator::PathLocator, ytdlp::YtDlpBackend};
        use crate::services::background::tests::background;
        use crate::services::source::OnlineSourceBackend;
        use crate::services::tools::ExecutableLocator;
        let Some(tool) = PathLocator::from_env().locate("yt-dlp", None) else {
            assert!(std::env::var_os("CLIPTERA_REQUIRE_YT_DLP").is_none());
            return;
        };
        let (runtime, background, events) = background();
        let mut player = match MpvPlayer::with_audio_output(background.sink(), Some("null")) {
            Ok(player) => player,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                return;
            }
        };
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/video_audio.mp4");
        let server = super::http_fixture::FixtureServer::new(&source);
        let page = server.url.replace("/video.mp4", "/watch");
        let url = crate::domain::source::SourceUrl::parse(&page).unwrap();
        let media = runtime
            .block_on(YtDlpBackend::default().resolve_preview(
                &tool,
                &url,
                VideoQuality::Best,
                false,
            ))
            .unwrap();
        assert_eq!(media.video_url, server.url);
        let (sender, frames) = std::sync::mpsc::channel();
        player.set_frame_sink(Box::new(move |frame| {
            let _ = sender.send(frame);
        }));
        player.load_resolved(&media).unwrap();
        player.play().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut advanced = false;
        let mut audio = false;
        while !advanced || !audio {
            assert!(
                Instant::now() < deadline,
                "resolved webpage did not play video and audio"
            );
            match events.recv_timeout(Duration::from_millis(100)) {
                Some(ServiceEvent::Playback(PlaybackEvent::Position(p))) => {
                    advanced |= p.as_secs_f64() > 0.2
                }
                Some(ServiceEvent::Playback(PlaybackEvent::AudioOutput(Some(driver)))) => {
                    audio |= driver == "null"
                }
                Some(ServiceEvent::Playback(PlaybackEvent::Error(error))) => panic!("{error}"),
                _ => {}
            }
        }
        let frame = frames.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!frame.rgba.is_empty());

        // Adaptive sources can carry audio in a separate URL. Exercise the
        // real audio-files option as well as the muxed webpage above.
        drop(player);
        events.drain();
        let video_server = super::http_fixture::FixtureServer::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/video_only.mkv"),
        );
        let audio_server = super::http_fixture::FixtureServer::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/audio_only.mp3"),
        );
        let mut player = MpvPlayer::with_audio_output(background.sink(), Some("null")).unwrap();
        player
            .load_resolved(&crate::services::playback::PreviewMedia {
                video_url: video_server.url.clone(),
                audio_url: Some(audio_server.url.clone()),
                headers: vec![],
                live: false,
                whole_playlist: false,
                from_start: false,
                own_clock: false,
                by_piece: false,
                small: None,
            })
            .unwrap();
        player.play().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut advanced = false;
        let mut audio = false;
        while !advanced || !audio {
            assert!(Instant::now() < deadline, "separate audio did not play");
            match events.recv_timeout(Duration::from_millis(100)) {
                Some(ServiceEvent::Playback(PlaybackEvent::Position(p))) => {
                    advanced |= p.as_secs_f64() > 0.2
                }
                Some(ServiceEvent::Playback(PlaybackEvent::AudioOutput(Some(driver)))) => {
                    audio |= driver == "null"
                }
                Some(ServiceEvent::Playback(PlaybackEvent::Error(error))) => panic!("{error}"),
                _ => {}
            }
        }

        // A live stream's, played as one timeline.
        drop(player);
        events.drain();
        let mut player = MpvPlayer::with_audio_output(background.sink(), Some("null")).unwrap();
        player
            .load_resolved(&crate::services::playback::PreviewMedia {
                video_url: video_server.url.clone(),
                audio_url: Some(audio_server.url.clone()),
                headers: vec![],
                live: true,
                whole_playlist: false,
                from_start: false,
                own_clock: false,
                by_piece: false,
                small: None,
            })
            .unwrap();
        player.play().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let (mut advanced, mut audio) = (false, false);
        while !advanced || !audio {
            assert!(
                Instant::now() < deadline,
                "a live stream's audio did not play"
            );
            match events.recv_timeout(Duration::from_millis(100)) {
                Some(ServiceEvent::Playback(PlaybackEvent::Position(p))) => {
                    advanced |= p.as_secs_f64() > 0.2
                }
                Some(ServiceEvent::Playback(PlaybackEvent::AudioOutput(Some(driver)))) => {
                    audio |= driver == "null"
                }
                Some(ServiceEvent::Playback(PlaybackEvent::Error(error))) => panic!("{error}"),
                _ => {}
            }
        }
    }

    #[test]
    fn separate_streams_are_joined_with_their_lengths() {
        assert_eq!(
            super::together("https://v/a;b", "https://a/c"),
            "edl://!no_clip;!no_chapters;%13%https://v/a;b;!new_stream;!no_clip;!no_chapters;%11%https://a/c"
        );
    }

    /// An older mpv lacks some options, a newer one others.
    #[test]
    fn real_mpv_may_refuse_an_option_that_is_only_tried() {
        use crate::services::background::tests::background;
        let (_runtime, background, events) = background();
        let player = match MpvPlayer::with_audio_output(background.sink(), Some("null")) {
            Ok(player) => player,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                eprintln!("Skipping real mpv test: {error}");
                return;
            }
        };
        let errors = |wait: Duration| {
            let until = Instant::now() + wait;
            let mut found = 0;
            while Instant::now() < until && found == 0 {
                for event in events.drain() {
                    if let ServiceEvent::Playback(PlaybackEvent::Error(_)) = event {
                        found += 1;
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            found
        };
        assert!(player.try_set(b"no-such-option", b"yes"));
        player.keep_on_disk(true);
        assert_eq!(errors(Duration::from_millis(500)), 0);
        // One that has to work is reported.
        player
            .command(&[b"set", b"no-such-option", b"yes"])
            .unwrap();
        assert_eq!(errors(Duration::from_secs(5)), 1);
    }

    /// A page left while its video plays: the sound goes on and nothing is
    /// drawn or reported; back on the page, the picture is where the sound is.
    #[test]
    fn real_mpv_plays_on_unseen_and_shows_its_picture_again() {
        use crate::services::background::tests::background;
        let (_runtime, background, events) = background();
        let mut player = match MpvPlayer::with_audio_output(background.sink(), Some("null")) {
            Ok(player) => player,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                eprintln!("Skipping real mpv test: {error}");
                return;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("test.mp4");
        let encoded = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=30",
            ])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
            .args([
                "-t", "8", "-c:v", "libx264", "-g", "30", "-pix_fmt", "yuv420p",
            ])
            .args(["-c:a", "aac"])
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            encoded.status.success(),
            "{}",
            String::from_utf8_lossy(&encoded.stderr)
        );
        let (sender, frames) = std::sync::mpsc::channel();
        player.set_frame_sink(Box::new(move |frame| {
            let _ = sender.send(frame);
        }));
        let position = |player: &MpvPlayer| player.standing().unwrap().position.as_secs_f64();
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "waited too long for {what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        player.load(&source).unwrap();
        player.play().unwrap();
        wait("playback", &|| position(&player) > 0.5);
        frames
            .recv_timeout(Duration::from_secs(2))
            .expect("a frame");

        // Away: no frame, no event, and the sound's clock goes on.
        player.set_quiet(true);
        player.hide_picture(true, false);
        std::thread::sleep(Duration::from_millis(300));
        while frames.try_recv().is_ok() {}
        events.drain();
        let left = position(&player);
        std::thread::sleep(Duration::from_millis(1200));
        assert!(frames.try_recv().is_err(), "a frame was drawn while away");
        assert!(
            events.drain().is_empty(),
            "something was reported while away"
        );
        let standing = player.standing().unwrap();
        assert!(!standing.paused);
        assert!(
            standing.position.as_secs_f64() > left + 0.8,
            "the sound stopped: {left} → {:?}",
            standing.position
        );

        // Back: frames and reports again.
        player.set_quiet(false);
        player.hide_picture(false, false);
        frames
            .recv_timeout(Duration::from_secs(3))
            .expect("the picture came back");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(Instant::now() < deadline, "no report came back");
            if let Some(ServiceEvent::Playback(PlaybackEvent::Position(_))) =
                events.recv_timeout(Duration::from_millis(100))
            {
                break;
            }
        }

        // Left paused, it is shown paused: its frame is drawn again.
        player.pause().unwrap();
        wait("the pause", &|| player.standing().unwrap().paused);
        player.hide_picture(true, false);
        std::thread::sleep(Duration::from_millis(400));
        while frames.try_recv().is_ok() {}
        player.hide_picture(false, false);
        frames
            .recv_timeout(Duration::from_secs(3))
            .expect("the paused picture came back");

        // A live stream's picture is still decoded while away.
        player.play().unwrap();
        player.hide_picture(true, true);
        std::thread::sleep(Duration::from_millis(300));
        while frames.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(600));
        assert!(frames.try_recv().is_err(), "a frame was drawn while away");
        player.hide_picture(false, false);
        frames
            .recv_timeout(Duration::from_secs(3))
            .expect("the picture came back");
    }

    #[test]
    fn real_mpv_renders_seeks_and_dumps_cached_media() {
        use crate::services::background::tests::background;
        let (_runtime, background, events) = background();
        let mut player = match MpvPlayer::with_audio_output(background.sink(), Some("null")) {
            Ok(player) => player,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                eprintln!("Skipping real mpv test: {error}");
                return;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("test.mp4");
        let encoded = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=1280x720:rate=30",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "4",
                "-c:v",
                "libx264",
                "-g",
                "30",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            encoded.status.success(),
            "{}",
            String::from_utf8_lossy(&encoded.stderr)
        );
        let (sender, frames) = std::sync::mpsc::channel();
        player.set_frame_sink(Box::new(move |frame| {
            let _ = sender.send(frame);
        }));
        player.load(&source).unwrap();
        player.play().unwrap();
        let mut cache_seen = false;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(Instant::now() < deadline, "mpv did not advance");
            match events.recv_timeout(Duration::from_millis(200)) {
                Some(ServiceEvent::Playback(PlaybackEvent::Position(p)))
                    if p.as_secs_f64() > 2.0 =>
                {
                    break
                }
                Some(ServiceEvent::Playback(PlaybackEvent::CacheRanges(ranges))) => {
                    cache_seen |= !ranges.is_empty()
                }
                Some(ServiceEvent::Playback(PlaybackEvent::Error(error))) => panic!("{error}"),
                _ => {}
            }
        }
        assert!(cache_seen, "actual cache ranges were not reported");
        let first = frames.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            first.rgba.len(),
            first.width as usize * first.height as usize * 4
        );
        assert!(
            frames.try_iter().any(|frame| frame.rgba != first.rgba),
            "rendered frames never changed"
        );
        // Full-resolution stills, playing and paused; previews stay small.
        for paused in [false, true] {
            if paused {
                player.pause().unwrap();
                std::thread::sleep(Duration::from_millis(300));
            }
            let (sender, still) = std::sync::mpsc::channel();
            player
                .capture_frame(Box::new(move |frame| {
                    let _ = sender.send(frame);
                }))
                .unwrap();
            let still = still
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .expect("still");
            let size = (
                player.frames.video_width.load(Ordering::Relaxed),
                player.frames.video_height.load(Ordering::Relaxed),
            );
            assert_eq!((i64::from(still.width), i64::from(still.height)), size);
            assert!(size.0 > MAX_FRAME.0, "the source must exceed the preview");
            assert!(still.rgba.iter().any(|b| *b != 0 && *b != 255));
        }
        player.seek(Timecode::from_millis(1200)).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(frames.try_iter().all(|f| i64::from(f.width) <= MAX_FRAME.0));
        let cache = dir.path().join("cache.mkv");
        player
            .save_cached_range(
                Timecode::from_millis(0),
                Timecode::from_millis(2000),
                &cache,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "cache dump did not finish");
            match events.recv_timeout(Duration::from_millis(200)) {
                Some(ServiceEvent::Playback(PlaybackEvent::CacheDumpFinished {
                    output,
                    copied,
                })) => {
                    assert_eq!(output, cache);
                    assert!(copied.is_some(), "mpv reports what it copies");
                    break;
                }
                Some(ServiceEvent::Playback(PlaybackEvent::CacheDumpFailed(error))) => {
                    panic!("{error}")
                }
                _ => {}
            }
        }
        assert!(std::fs::metadata(&cache).unwrap().len() > 0);
        let decoded = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&cache)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        events.drain();
        player.seek(Timecode::from_millis(500)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                Instant::now() < deadline,
                "seek did not report its new position"
            );
            if let Some(ServiceEvent::Playback(PlaybackEvent::Position(p))) =
                events.recv_timeout(Duration::from_millis(200))
            {
                if (p.as_secs_f64() - 0.5).abs() < 0.1 {
                    break;
                }
            }
        }
        player.stop().unwrap();
        drop(player);
    }

    /// mpv copies whole keyframe groups; the export must start at the exact
    /// selected frame wherever it lies in the group.
    /// Edit's preview: cuts of two files, the second without sound, played as
    /// one with a look, sought into, and replaced.
    #[test]
    fn real_mpv_plays_edited_sequences() {
        use crate::services::background::tests::background;
        let (_runtime, background, events) = background();
        let player = MpvPlayer::start(background.sink(), Some("null"), Role::Edit);
        let mut player = match player {
            Ok(player) => player,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                eprintln!("Skipping real mpv test: {error}");
                return;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, args: &[&str]| {
            let path = dir.path().join(name);
            let result = std::process::Command::new("ffmpeg")
                .args(["-v", "error"])
                .args(args)
                .args(["-c:v", "libx264", "-g", "250", "-pix_fmt", "yuv420p"])
                .arg(&path)
                .output()
                .unwrap();
            assert!(result.status.success());
            path
        };
        let red = make(
            "it's, 1; a.mp4",
            &[
                "-f",
                "lavfi",
                "-i",
                "color=red:s=640x360:r=30:d=4",
                "-f",
                "lavfi",
                "-i",
                "sine=440:duration=4",
            ],
        );
        let blue = make(
            "b.mp4",
            &["-f", "lavfi", "-i", "color=blue:s=180x320:r=25:d=4"],
        );
        let cut = |path: &Path, start, length| SequenceCut {
            path: path.to_owned(),
            start,
            length,
        };
        let (sender, frames) = std::sync::mpsc::channel();
        player.set_frame_sink(Box::new(move |frame| {
            let _ = sender.send(frame);
        }));
        // Waits for a frame of this shape whose middle has the colour.
        let shows = |colour: [u8; 3], size: (u32, u32)| {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut last = None;
            while let Ok(frame) =
                frames.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                let middle = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
                let seen = &frame.rgba[middle..middle + 3];
                let same = seen.iter().zip(colour).all(|(a, b)| a.abs_diff(b) < 45);
                if same && (frame.width, frame.height) == size {
                    return;
                }
                last = Some((seen.to_vec(), frame.width, frame.height));
            }
            panic!("never showed {colour:?} {size:?}, last {last:?}");
        };
        let clip = crate::domain::editor::EditClip::default();
        let look = clip.picture((640, 360), crate::domain::editor::Fit::Blur, "", false);
        player.set_video_filter(&look).unwrap();
        player.set_speed(2.0).unwrap();
        player.set_gain(1.5).unwrap();
        // Starts inside the second cut.
        player
            .load_sequence(&[cut(&red, 1.0, 1.5), cut(&blue, 2.0, 1.0)], 2.0)
            .unwrap();
        // Paused: a single frame, in the shape the look gives it.
        shows([0, 0, 255], (640, 360));
        player.seek(Timecode::from_millis(1_000)).unwrap();
        shows([255, 0, 0], (640, 360));
        player.play().unwrap();
        shows([0, 0, 255], (640, 360));
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut length = None;
        loop {
            assert!(Instant::now() < deadline, "the sequence did not end");
            match events.recv_timeout(Duration::from_millis(200)) {
                Some(ServiceEvent::EditPlayback(PlaybackEvent::EndReached(true))) => break,
                Some(ServiceEvent::EditPlayback(PlaybackEvent::Duration(d))) => {
                    length = Some(d.as_secs_f64())
                }
                Some(ServiceEvent::EditPlayback(PlaybackEvent::Error(error))) => panic!("{error}"),
                Some(ServiceEvent::Playback(_)) => panic!("not this player's event"),
                _ => {}
            }
        }
        assert!((length.unwrap() - 2.5).abs() < 0.1, "{length:?}");
        // Another look while paused redraws the frame; black and white blue
        // is dark grey.
        let clip = crate::domain::editor::EditClip {
            filter: crate::domain::editor::Filter::BlackWhite,
            ..clip
        };
        let look = clip.picture((360, 640), crate::domain::editor::Fit::Fill, "", false);
        player.set_video_filter(&look).unwrap();
        shows([29, 29, 29], (360, 640));
        // Every look can be drawn.
        for filter in crate::domain::editor::Filter::ALL {
            for fit in crate::domain::editor::Fit::ALL {
                let clip = crate::domain::editor::EditClip {
                    filter,
                    brightness: 0.1,
                    contrast: -0.5,
                    saturation: 1.0,
                    rotation: 1,
                    flip: true,
                    ..Default::default()
                };
                player
                    .set_video_filter(&clip.picture((360, 360), fit, "", false))
                    .unwrap();
            }
        }
        // Replaced by another timeline.
        player.set_video_filter("").unwrap();
        player.load_sequence(&[cut(&red, 0.0, 1.0)], 0.5).unwrap();
        shows([255, 0, 0], (640, 360));
        // Moved at once, while the changed timeline is still opening, as
        // a click on Edit's timeline right after an edit does.
        player
            .load_sequence(&[cut(&red, 0.0, 1.0), cut(&blue, 0.0, 1.0)], 0.2)
            .unwrap();
        player.seek(Timecode::from_millis(1_500)).unwrap();
        // Blue, at its own size: no look is set.
        shows([0, 0, 255], (180, 320));
        // Changed again and again, each while the one before is opening or
        // has just opened, and moved each time.
        for n in 0..40u64 {
            player
                .load_sequence(&[cut(&red, 0.0, 1.0), cut(&blue, 0.0, 1.0)], 0.2)
                .unwrap();
            player.seek(Timecode::from_millis(1_500)).unwrap();
            std::thread::sleep(Duration::from_millis(n));
            player.seek(Timecode::from_millis(1_400)).unwrap();
        }
        shows([0, 0, 255], (180, 320));
        let errors: Vec<_> = events
            .drain()
            .into_iter()
            .filter(|e| matches!(e, ServiceEvent::EditPlayback(PlaybackEvent::Error(_))))
            .collect();
        assert!(errors.is_empty(), "{errors:?}");

        let mut music = MpvPlayer::start(background.sink(), Some("null"), Role::Music).unwrap();
        music.set_gain(0.5).unwrap();
        music.load_loop(&red, 1.0).unwrap();
        music.play().unwrap();
        music.seek(Timecode::from_millis(500)).unwrap();
        std::thread::sleep(Duration::from_millis(300));
    }

    /// The cameras' pictures one after another, with one camera's sound all
    /// along, as Speaker View previews them.
    /// mpv waits 0.2 s for its frame to be drawn, then goes past it. While
    /// paused no other follows: it is shown all the same.
    #[test]
    fn real_mpv_shows_where_it_went_while_the_computer_was_busy() {
        use crate::services::background::tests::background;
        let (_runtime, background, _events) = background();
        let player = MpvPlayer::start(background.sink(), Some("null"), Role::Edit);
        let mut player = match player {
            Ok(player) => player,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                eprintln!("Skipping real mpv test: {error}");
                return;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("red, then blue.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(
                "color=red:s=320x180:r=30:d=1[a];color=blue:s=320x180:r=30:d=1[b];\
                 [a][b]concat[out0]",
            )
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&video)
            .output()
            .unwrap();
        assert!(made.status.success());
        let (sender, frames) = std::sync::mpsc::channel();
        let held_up = AtomicBool::new(false);
        player.set_frame_sink(Box::new(move |frame| {
            // Of the video's own size: no other of this place comes.
            let last = frame.width == 320;
            let _ = sender.send(frame);
            if last && !held_up.swap(true, Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(700));
            }
        }));
        let shows = |colour: usize| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while let Ok(frame) =
                frames.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                let middle = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
                if frame.width == 320 && frame.rgba[middle + colour] > 200 {
                    return true;
                }
            }
            false
        };
        let cut = SequenceCut {
            path: video,
            start: 0.0,
            length: 2.0,
        };
        player.load_sequence(&[cut], 1.5).unwrap();
        assert!(shows(2), "blue is where it starts");
        player.seek(Timecode::from_millis(500)).unwrap();
        assert!(shows(0), "red is where it went");
    }

    #[test]
    fn real_mpv_shows_one_camera_after_another_with_one_sound() {
        use crate::services::background::tests::background;
        let (_runtime, background, events) = background();
        let start = MpvPlayer::start(background.sink(), Some("null"), Role::Directed);
        let mut player = match start {
            Ok(player) => player,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                eprintln!("Skipping real mpv test: {error}");
                return;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, colour: &str, tone: u32| {
            let path = dir.path().join(name);
            let mut ffmpeg = std::process::Command::new("ffmpeg");
            ffmpeg.args(["-v", "error", "-f", "lavfi", "-i"]);
            ffmpeg.arg(format!("color={colour}:s=320x180:r=25:d=4"));
            ffmpeg.args(["-f", "lavfi", "-i", &format!("sine={tone}:r=48000:d=4")]);
            ffmpeg
                .args(["-c:a", "aac", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
                .arg(&path);
            ffmpeg.status().is_ok_and(|s| s.success()).then_some(path)
        };
        // Names with everything mpv might take for something else.
        let files = (
            make("a, b;c%3%d.mp4", "red", 440),
            make("قناة 2.mp4", "blue", 1_500),
        );
        let (Some(red), Some(blue)) = files else {
            assert!(std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none());
            return;
        };
        let (sender, frames) = std::sync::mpsc::channel();
        player.set_frame_sink(Box::new(move |frame| {
            let _ = sender.send(frame);
        }));
        let shows = |colour: usize| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while let Ok(frame) =
                frames.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                let middle = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
                if frame.rgba[middle + colour] > 200 && frame.rgba[middle + 2 - colour] < 60 {
                    return;
                }
            }
            panic!("never showed colour {colour}");
        };
        let cut = |path: &Path, start, length| SequenceCut {
            path: path.to_owned(),
            start,
            length,
        };
        let cuts = [
            cut(&red, 0.0, 1.0),
            cut(&blue, 0.5, 1.0),
            cut(&red, 2.0, 1.0),
        ];
        player.load_directed(&cuts, Some(&red), 1.4).unwrap();
        shows(2);
        player.seek(Timecode::from_millis(2_200)).unwrap();
        shows(0);
        let ends = |player: &mut MpvPlayer| {
            player.play().unwrap();
            loop {
                match events.recv_timeout(Duration::from_secs(10)) {
                    Some(ServiceEvent::DirectorPlayback(PlaybackEvent::EndReached(true))) => break,
                    Some(ServiceEvent::DirectorPlayback(PlaybackEvent::Error(e))) => panic!("{e}"),
                    Some(ServiceEvent::DirectorPlayback(_)) => {}
                    other => panic!("{other:?}"),
                }
            }
        };
        ends(&mut player);
        // The same with its own sound again.
        player
            .load_directed(&[cut(&red, 0.0, 4.0)], None, 0.5)
            .unwrap();
        shows(0);
        drop(player);

        // What is heard: the one sound all along, over the other camera too.
        let heard = dir.path().join("heard.raw");
        let mut player = MpvPlayer::start(background.sink(), Some("pcm"), Role::Directed).unwrap();
        player
            .command(&[b"set", b"ao-pcm-file", &path_bytes(&heard)])
            .unwrap();
        player
            .command(&[b"set", b"ao-pcm-waveheader", b"no"])
            .unwrap();
        player.command(&[b"set", b"audio-format", b"s16"]).unwrap();
        player
            .command(&[b"set", b"audio-channels", b"mono"])
            .unwrap();
        player
            .command(&[b"set", b"audio-samplerate", b"48000"])
            .unwrap();
        player.load_directed(&cuts, Some(&red), 0.0).unwrap();
        ends(&mut player);
        drop(player);
        let heard = std::fs::read(&heard).unwrap();
        let samples = heard
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| f64::from(i16::from_le_bytes(*s)));
        let samples: Vec<f64> = samples.collect();
        assert!(samples.len() > 48_000 * 5 / 2, "{}", samples.len());
        for (n, part) in samples.as_chunks::<24_000>().0.iter().enumerate() {
            let loud = |tone: f64| {
                let turn = std::f64::consts::TAU * tone / 48_000.0;
                let waves = part.iter().enumerate().map(|(i, s)| {
                    let (sin, cos) = (turn * i as f64).sin_cos();
                    (s * sin, s * cos)
                });
                let (a, b) = waves.fold((0.0, 0.0), |sum, w| (sum.0 + w.0, sum.1 + w.1));
                f64::hypot(a, b) / part.len() as f64
            };
            let (own, other) = (loud(440.0), loud(1_500.0));
            assert!(
                own > 500.0 && other < own / 20.0,
                "half second {n}: {own} {other}"
            );
        }
    }

    #[test]
    fn real_mpv_cache_copies_are_cut_to_the_exact_selection() {
        use crate::infrastructure::ytdlp::{export_cached, Shape};
        use crate::services::background::tests::background;
        use crate::services::operation::{CachedCut, Operation, OperationControl};
        let (runtime, background, events) = background();
        let mut player = match MpvPlayer::with_audio_output(background.sink(), Some("null")) {
            Ok(player) => player,
            Err(error) => {
                assert!(
                    std::env::var_os("CLIPTERA_REQUIRE_MPV").is_none(),
                    "{error}"
                );
                eprintln!("Skipping real mpv test: {error}");
                return;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("numbered.ts");
        let run = |args: &[&str], input: Option<&Path>, output: Option<&Path>| {
            let mut command = std::process::Command::new("ffmpeg");
            command.args(["-v", "error"]);
            if let Some(input) = input {
                command.arg("-i").arg(input);
            }
            command.args(args);
            match output {
                Some(output) => command.arg(output),
                None => command.arg("-"),
            };
            command.output().unwrap()
        };
        // The frame number in binary, one vertical bar per bit.
        let made = run(
            &[
                "-f",
                "lavfi",
                "-i",
                "color=black:s=320x568:r=30,geq=lum='16+219*mod(floor(N/pow(2,floor(X/32))),2)':cb=128:cr=128",
                "-f",
                "lavfi",
                "-i",
                "sine=sample_rate=48000",
                "-t",
                "20",
                "-c:v",
                "libx264",
                "-g",
                "60",
                "-keyint_min",
                "60",
                "-sc_threshold",
                "0",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ],
            None,
            Some(&source),
        );
        if !made.status.success() {
            assert!(
                std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none(),
                "{}",
                String::from_utf8_lossy(&made.stderr)
            );
            eprintln!("Skipping: FFmpeg with libx264 is needed");
            return;
        }
        let number = |path: &Path| {
            let frame = run(
                &[
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=320:568,format=gray",
                    "-f",
                    "rawvideo",
                ],
                Some(path),
                None,
            )
            .stdout;
            assert_eq!(frame.len(), 320 * 568);
            (0..10)
                .filter(|bit| frame[284 * 320 + bit * 32 + 16] > 128)
                .map(|bit| 1u32 << bit)
                .sum::<u32>()
        };
        player.load(&source).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "the file was not cached");
            if let Some(ServiceEvent::Playback(PlaybackEvent::CacheRanges(ranges))) =
                events.recv_timeout(Duration::from_millis(200))
            {
                if ranges.iter().any(|range| range.end().as_secs_f64() > 15.0) {
                    break;
                }
            }
        }
        for (start, length) in [
            (4_000, 6_000),
            (5_100, 6_000),
            (7_900, 5_000),
            (6_000, 4_245),
        ] {
            let selection = TimeRange::new(
                Timecode::from_millis(start),
                Timecode::from_millis(start + length),
            )
            .unwrap();
            let cache = dir.path().join(format!("{start}.mkv"));
            player
                .save_cached_range(selection.start(), selection.end(), &cache)
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let copied = loop {
                assert!(Instant::now() < deadline, "cache dump did not finish");
                match events.recv_timeout(Duration::from_millis(200)) {
                    Some(ServiceEvent::Playback(PlaybackEvent::CacheDumpFinished {
                        copied,
                        ..
                    })) => break copied.expect("aligned range"),
                    Some(ServiceEvent::Playback(PlaybackEvent::CacheDumpFailed(error))) => {
                        panic!("{error}")
                    }
                    _ => {}
                }
            };
            let (_stop, mut control) = OperationControl::new(Operation::Live(1), background.sink());
            control.expected_duration = Some(selection.duration());
            control.cut = CachedCut::new(copied, selection);
            let saved = runtime
                .block_on(export_cached(
                    Path::new("ffmpeg"),
                    Path::new("ffprobe"),
                    cache,
                    dir.path().join(format!("{start}.mp4")),
                    Shape::Vertical,
                    &control,
                ))
                .unwrap();
            let want = start as f64 * 0.03;
            let got = f64::from(number(&saved));
            assert!(
                (got - want).abs() <= 1.0,
                "{start}: frame {got}, wanted {want}"
            );
        }
    }

    #[test]
    fn no_frame_comes_once_its_page_was_left() {
        let frame = |width| VideoFrame {
            width,
            height: 1,
            rgba: Vec::new(),
        };
        let frames = Frames::default();
        let (sender, shown) = std::sync::mpsc::channel();
        let (begins, begun) = std::sync::mpsc::channel();
        *lock(&frames.sink) = Some(Box::new(move |frame| {
            begins.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(60));
            sender.send(frame.width).unwrap();
        }));
        std::thread::scope(|scope| {
            // One on its way is waited for.
            scope.spawn(|| frames.show(frame(1)));
            begun.recv().unwrap();
            frames.hide(true);
            assert_eq!(shown.try_recv(), Ok(1));
        });
        // One drawn until now is kept back.
        frames.show(frame(2));
        assert!(shown.try_recv().is_err());
        frames.hide(false);
        frames.show(frame(3));
        assert_eq!(shown.try_recv(), Ok(3));
    }

    #[test]
    fn frame_packing_is_red_first_opaque_and_drops_row_padding() {
        // 2x2 frame, 4-byte rows padded to an 8-byte stride.
        let bytes = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 7, 9, 9, 9, 9];
        assert_eq!(pack_rgba(&bytes, 8, 4, 2), vec![3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn frames_fit_the_preview_and_keep_their_aspect() {
        assert_eq!(frame_size(1920, 1080, MAX_FRAME), (640, 360));
        assert_eq!(frame_size(1080, 1920, MAX_FRAME), (203, 360));
        assert_eq!(frame_size(320, 240, MAX_FRAME), (320, 240));
        assert_eq!(frame_size(0, 0, MAX_FRAME), (640, 360));
        assert_eq!(frame_size(1920, 1080, MAX_CAPTURE), (1920, 1080));
        assert_eq!(frame_size(3840, 2160, MAX_CAPTURE), (1920, 1080));
    }
}
