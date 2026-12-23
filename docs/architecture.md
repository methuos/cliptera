# Cliptera architecture

How the code is organised. To build and test it, see [development](development.md).

## Layers

Dependencies point one way only. The UI never runs processes, touches the
filesystem, parses URLs or talks to the player.

```
┌─────────────────────────────────────────────────────────────┐
│ UI            ui/*.slint  +  src/ui (bridge, dialogs)       │
└──────────────┬──────────────────────────────────────────────┘
               │ Action                       ▲ Update
               ▼                              │
┌─────────────────────────────────────────────────────────────┐
│ Application   src/app  (AppState, Action, AppController)    │
└──────┬───────────────────────────────┬──────────────────────┘
       ▼                               ▼
┌──────────────────────┐   ┌──────────────────────────────────┐
│ Domain  src/domain   │◄──│ Services  src/services           │
│ pure types + rules   │   │ ports + background execution     │
└──────────────────────┘   └──────────────▲───────────────────┘
                                          │ implements
                           ┌──────────────┴───────────────────┐
                           │ Infrastructure src/infrastructure│
                           │ process runner, ffprobe, yt-dlp, │
                           │ ffmpeg, settings file, logging   │
                           └──────────────────────────────────┘
```

## Sources

```rust
enum MediaSource {
    Local(Media),                     // ffprobe
    Remote(RemoteMediaSource),        // yt-dlp
}

struct RemoteMediaSource {
    url: SourceUrl,                   // validated syntax + detected platform
    platform: SourcePlatform,         // from yt-dlp's extractor, else the URL
    metadata: RemoteMediaInfo,        // title, duration, live status, …
}
```

`MediaSource` exposes `title()`, `duration()` (`None` while live),
`resolution()`, `platform()` and `is_live()`. The source card and the Clip range
use only these, so they work the same for local and online sources.

```
Video link ─► SourceUrl::parse (offline) ─► SourcePlatform
          └─ Open link ─► SourceService ─► OnlineSourceBackend (YtDlpBackend)
                                  └─ background task ─► RemoteMediaInfo
Open File ─► MediaService ─► MediaProbe (FfprobeProbe) ─► Media
                    ... ─► ServiceEvent ─► AppController ─► Update ─► UI
```

**Platform detection** (`domain/source.rs`) is purely offline. `SourceUrl::parse`
does the following:
- trims the input, and treats a missing scheme as `https://`
- accepts only `http` and `https`
- requires a real host name
- matches the host against each platform's domains, or any subdomain of them:
  - `youtube.com`, `youtu.be`, `youtube-nocookie.com`
  - `twitch.tv`
  - `kick.com`
  - `tiktok.com`
  - `instagram.com`, `instagr.am`
  - `facebook.com`, `fb.watch`, `fb.com`

Lookalike hosts such as `notyoutube.com` or `youtube.com.evil.example` are
`Unknown`. Detection only names the platform. It never claims the video exists.

**Validation** runs:

```
yt-dlp --ignore-config --dump-single-json --skip-download --no-playlist
       --flat-playlist --no-warnings --no-progress --socket-timeout 20 -- <url>
```

- The command is a `ProcessSpec`: program plus discrete arguments, never a
  shell.
- `--ignore-config` keeps a user's yt-dlp config from changing the output.
- A TikTok channel's live page (`tiktok.com/@name/live`) is looked up first in
  TikTok's own room lookup (`ytdlp/tiktok.rs`): TikTok answers yt-dlp's visit to
  the channel with a challenge page, so yt-dlp would call a live channel "not
  currently live". yt-dlp is given the room (`m.tiktok.com/share/live/<id>`); a
  channel that isn't live is said to be so at once. The same happens before every
  preview and every recording reconnect, as a channel's room changes per stream.
- YouTube's live streams only come as separate video and audio. The live formats
  take a muxed stream first and the two together otherwise: the preview plays them
  as one mpv timeline (`edl://…!new_stream`), so the footage kept for a live clip
  has its sound, and a recording reads both into one file.
- The preview of a YouTube live stream goes through a relay on 127.0.0.1
  (`ytdlp/youtube_live.rs`). YouTube's playlists list the last hour in one-second
  pieces (5 MB, which the player would read again for every piece and can't keep
  up with), and the audio's timestamps run on another clock than the video's, so
  the player would wait forever for the two to meet. The relay reads YouTube's
  playlists once and gives the player short ones, making each piece's link (only
  its number differs) at the stream's pace. It moves the audio's ID3 timestamps
  onto the video's clock. Playback starts 10 pieces from the newest. If the relay
  can't be set up, the stream is played as YouTube gives it and the log says
  why.
- The whole of a broadcast that is still live comes from `ytdlp/broadcast.rs`.
  Twitch (`--live-from-start`) and Kick (the newest of the channel's videos) give
  a playlist of every piece; YouTube gives numbered pieces (`&sq=`), each with its
  time in the broadcast. Any part is served on 127.0.0.1 as an HLS stream of its
  own, the timestamps in its pieces moved (`ytdlp/stamps.rs`) to count from that
  part's first piece; mpv plays it and FFmpeg cuts it. The live preview on Clip
  keeps the stream's own timestamps (`rebase-start-time=no`), which are the
  recording's too, so a position is a moment of the broadcast
  (`domain::Anchor`). A cut starts at the time of its first frame: between two
  frames FFmpeg would show the first one twice. A piece that can't be had fails
  the clip rather than leaving a hole in it.
- `--` ensures the URL is never read as an option.
- Nothing is downloaded.
- The inspection is killed after 90 s.
- The JSON is parsed leniently into `RemoteMediaInfo`. A playlist or channel
  is reported as not a single video.
- Errors are classified from yt-dlp's `ERROR:` line: unsupported, unavailable,
  network, or failed.
- `file://` URLs are refused.

**One open source at a time.** Opening a local file cancels a running yt-dlp
inspection: the task is aborted, and `kill_on_drop` kills the process.
Validating a URL clears the local file; if ffprobe is still running, its
result is ignored as stale. Each request carries an id, so a result that
arrives after it was superseded is ignored.

## Event flow

1. The user acts in the UI, and a Slint callback fires on the `UiState`
   global.
2. The bridge turns it into an `Action`, e.g. `UrlEdited`, `ValidateUrl`,
   `OpenMedia`, `SetMode` or `SetOutputDirectory`.
3. `AppController::dispatch` updates `AppState` and starts background work
   through services.
4. Background work reports `ServiceEvent`s over a channel. A 50 ms pump on
   the UI thread dispatches them as `Action::Service`.
5. The bridge refreshes only what the returned `Update` affects.

An event the user waits for (`EventSink::send_now`) wakes the UI thread instead
of waiting for the pump.

Only the controller mutates state, and only on the UI thread. Shared ownership
there is plain `Rc`/`RefCell`. There is no `Arc<Mutex<_>>` around app state.

## Going through a video

A video has two readers, each a libmpv of its own that keeps
its file open and its decoder ready:

- **The player** shows the preview. `infrastructure/mpv/seeks.rs` follows each
  seek from mpv's reply over `SEEK` to `PLAYBACK_RESTART`, which says that the
  picture is there. Until then nothing is drawn, as mpv may draw the picture of
  before once more; then the right one is drawn at once, past the limit of 30
  frames a second. mpv lets an exact seek finish before it begins the next, so
  an outdated one is ended by a seek to a keyframe first. Steps with an arrow key
  aren't ended: each is seen, and only the last asked for meanwhile follows.
- **The stills** (`infrastructure/mpv/stills.rs`) are 320 pixels wide at most, without
  sound, for the Clip range. `services/thumbnails.rs` decides what is asked for: one
  picture at a time, always for where the pointer is now; the keyframe before the
  place first where nothing near is known, then the very frame. While the player is
  on its way somewhere it gets the decoder to itself: the exact picture being taken is
  ended, and none is begun. Where the preview stands still, its own picture is the
  one shown over the track. An answer whose
  ticket isn't the one waited for is dropped, which covers what was overtaken and
  a video closed meanwhile. Pictures are kept by the video (its path, size and
  length) and the place, of which a video has a thousand at most, up to 48 MiB; the
  one not used for the longest goes first. Nothing is written to the disk. The
  reader ends when its page is left or its video closed, and after 20 s without use.

While a handle or the mark is dragged, only stills are asked for, and they are the
preview; the player goes once to where it is let go. Its position is taken as
reached at once, for the mark and for I and O.

An online video is gone through the same way, with these differences:

- **Its stills come from a small version.** `ytdlp/preview.rs` picks the smallest one
  with a shorter side of 200 pixels or more from what yt-dlp lists. It is read over
  the network until there is a copy of it in the cache of online videos, made by
  `ytdlp/small.rs`: whole, by yt-dlp, up to 128 MB. A long video in pieces (Twitch,
  Kick) gets an outline instead (`ytdlp/outline.rs`): the first second of up to a
  thousand pieces, every eighth of them first, behind a playlist of its own. Each has
  a keyframe, so a place in hours of video takes milliseconds; the very frame comes
  over the network, once the pointer has rested for 120 ms. The controller
  (`controller/look.rs`) keeps the copy as long as a page has the video open.
- **The small picture goes first.** The player may take seconds to get somewhere, so
  the still of there is taken before any other and stands in for the preview.
- **YouTube is asked for 4 MB at a time** (`request_size`, FFmpeg 8 or later). It slows
  a request for all that follows down to about 180 KB/s, which made each seek take
  one to four seconds; in pieces it takes a few tenths. yt-dlp's `http_chunk_size` says
  which links need it.
- **Refused links are looked up again.** When a site refuses a link that has run out,
  mpv reports the end of the video. `controller/online.rs` tells this from a real end,
  has yt-dlp find the links again, once, and goes on at the same place; so it does if
  the first links are refused. Refused again, the preview says so and offers **Try again**.

A live stream has no stills, and its seeks are sent as they are: it shows what it has
meanwhile.

## Module map

```
src/
  main.rs                   composition root (runtime, services, UI)
  app/        state.rs      AppState, AppMode, MediaStatus, RemoteStatus, UrlField, SystemStatus
              action.rs     Action, Update
              controller.rs AppController
  domain/     source.rs     SourcePlatform, SourceUrl, RemoteMediaInfo, MediaSource
              media.rs      Media (ffprobe), streams, Rational
              clip.rs       Clip, RenderMode, output-name rules
              time.rs       Timecode (µs), TimeRange
              job.rs playback.rs settings.rs
              studio.rs     Vertical: webcams and gameplay as boxes on the frame,
                            hit testing, dragging, snapping, the filter graph
              director/     Speaker View: voices, faces' tracks, cameras in
                            time, who is heard and who is seen, how sure that
                            is, shots, crops, the project and its changes by
                            hand
              cutout.rs     which shape in a webcam is the streamer, and the
                            masks' sizes
              editor.rs     Edit's project: media, timeline, changes, the preview's
                            and the export's filters
              timing.rs     Edit's frames, and what is dragged on its timeline:
                            how far it goes, what it snaps to
              project.rs    a project's file: its versions, what is accepted
                            from one, where its media may be
              fonts.rs      the built-in fonts, sized by their letters
              transcript.rs correction.rs captions.rs lyrics.rs
                            the subtitles of Cuts & Subtitles: languages, lines, corrections,
                            a song's lyrics, captions and their look
  services/   background.rs Background, ServiceEvent channel
              source.rs     OnlineSourceBackend port, SourceService, SourceError
              media.rs      MediaProbe port, MediaService, MediaLoadError
              tools.rs      ExecutableLocator + ToolVerifier ports, ToolService
              cutout.rs     CutoutBackend port, CutoutService
              director.rs   DirectorBackend port, DirectorService
              project.rs    ProjectStore port, ProjectService: opening, saving and
                            keeping unsaved work, off the UI thread
              thumbnails.rs ThumbnailReader port, Thumbnails: the Clip range's
                            pictures, which is asked for next and which are kept
              settings.rs playback.rs render.rs
  infrastructure/
              ytdlp/        yt-dlp command, YtDlpBackend, JSON + error parsing
              ffprobe/      ffprobe command, FfprobeProbe, JSON parsing
              process.rs    ProcessSpec + async run (timeout, kill-on-drop)
              tool_locator.rs tool_verifier.rs settings_store.rs logging.rs
              desktop.rs    file manager and notifications; signals.rs
              desktop_entry.rs  Linux archive's applications-menu entry
              ffmpeg/
              mpv/          the players; seeks.rs follows seeks, stills.rs takes
                            the Clip range's pictures
              encoder.rs    export encoding: graphics card (NVENC, QSV, AMF,
                            VA-API) or libx264, tested once, redone on failure
              speech.rs     whisper.cpp, set up on request (conda-forge,
                            checksummed models)
              cutout.rs     webcams and Edit's parts without their background:
                            set up on request, masks for an export, stills for the page
              director/     Speaker View's models and their setup, the analysis,
                            the render, and what is kept of a project
              onnx_runtime.rs  ONNX Runtime, for cutout.rs and director/
              fonts.rs      the fonts' files, written where libass reads them
              projects.rs   projects on the disk, the recent ones, and unsaved
                            work for after a crash
  ui/         bridge.rs     callbacks ↔ actions, event pump, drag and drop;
                            bridge/: edit.rs, project.rs, director.rs and director_results.rs,
                            studio.rs (Vertical's boxes),
                            people.rs (streamers cut out while a video
                            plays) and sections.rs (Settings' sections)
              frame_textures.rs  a video's frames, in textures filled again
              soften.rs     a frame blurred, for Edit's preview
              convert.rs    AppState → view structs (unit tested)
              dialogs.rs    native file / folder dialogs
              setup.rs      the window of the first start
              loading.rs    the loading screen: when it goes, what it says
              waiting.rs    the loading screen while the tools are updated,
                            before Cliptera can start with them
  utils/      format.rs fs.rs

ui/
  app-window.slint          layout root, exports types to Rust
  theme.slint state.slint   design tokens + themes; view state and callbacks
  components/               sidebar, dock, notice, dialogs, options,
                            source-section, source-card, clip-range,
                            clip-fields, loading-screen, controls, icons, …
  pages/                    one per mode, and Settings

assets/icons/ assets/platforms/   bundled icons (see their READMEs)
assets/fonts/                     fonts of texts and subtitles, licenses
tests/                            integration + headless UI tests, fixtures
```

## Speaker View

A pipeline of its own, beside `AutoEdit` of Cuts & Subtitles and Edit's project; neither knows
it. `domain/director` decides, without files or models, from what
`infrastructure/director` saw and heard. `DirectorService` runs one task at a time
(setup, analysis, render), each with a number: what an older one still reports is
dropped. The preview gives libmpv the shots as one timeline (an `edl://` of the
cameras with the master's sound) and the page draws the crops, so nothing is rendered
for it. See [Speaker View](speaker-view.md).

## Projects

A project's file is JSON (`.cliptera`, UTF-8):

```json
{
  "format": "cliptera-project",
  "version": 1,
  "cliptera": "0.4.0",
  "export_name": "summer",
  "fonts": { "latin": "anton", "arabic": "cairo" },
  "playhead": 2.0,
  "media": [{ "id": 1, "name": "a.mp4", "path": "/films/a.mp4", "relative_path": "a.mp4", "…": "…" }],
  "timeline": { "clips": [], "texts": [], "layers": [], "blurs": [], "hook": [], "music": null, "…": "…" }
}
```

- **Reading.** `format` and `version` are looked at first: a newer version is refused
  by name, and only then is the rest read. Everything in it is checked
  (`domain/project.rs`): numbers used twice, clips of a file that isn't there or
  has no picture and parts that never show are refused as damage; values are kept within what
  Edit allows. A field that is missing has its default, and one that isn't known
  is passed over, so a small addition needs no new version. A change
  that older versions would misread does: raise `VERSION` and convert the older form in `decode`.
  The file of version 1 in the tests must open for good.
- **Media** has its full place and, on the same drive, the way to it from the project's
  folder. `MediaPlace::candidates` tries the second first. Nothing but a local
  file is ever looked for.
- **Saving** encodes the project, decodes it again as a check, writes it beside
  the old file and puts it in its place in one step (`utils::fs::atomic_write`).
  A save that fails leaves the old file as it was.
- **Unsaved** is a comparison, not a flag: the project against what was last saved
  (`app/project.rs`, `Saved`), so undoing back to it is saved again.
- **Unsaved work** is written at most every 1.5 s to `recovery/<session>.unsaved`
  in the data folder, never to the project's file, and removed once it is saved or
  given up. A lock file beside it is held while its Cliptera runs: the next
  start offers only what nobody holds.
- **Opening** gives everything new numbers above all used before, so that work still
  going on for the last project (stills, imports) can't land in this one.

## Errors

Each layer has precise `thiserror` types. `SourceError` covers:
- an invalid URL
- a missing yt-dlp
- launch failure or timeout
- an unsupported link
- a link that is not a single video
- an unavailable video
- a network error
- a failed run, or output that can't be parsed

`MediaLoadError` and `ProbeError` cover local files. Each has a plain
`user_message()` for the UI and a technical `Display` for the log and
diagnostics.

## Icons

Platform marks come from [Simple Icons](https://simpleicons.org) (CC0). UI
icons come from [Lucide](https://lucide.dev) (ISC). Both are bundled in
`assets/` and compiled into the binary, so nothing is downloaded at runtime.
See `assets/platforms/README.md` and `assets/icons/README.md`. The icon for a
source is chosen in Rust from `SourcePlatform` and passed to the UI as a
`PlatformKind`. Slint never looks at URL text.

Back to the [README](../README.md).
