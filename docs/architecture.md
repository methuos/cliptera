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
`resolution()`, `platform()` and `is_live()`. The source card and the Clip Range
use only these, so they work the same for local and online sources.

```
Source URL ─► SourceUrl::parse (offline) ─► SourcePlatform
          └─ Validate ─► SourceService ─► OnlineSourceBackend (YtDlpBackend)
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

Only the controller mutates state, and only on the UI thread. Shared ownership
there is plain `Rc`/`RefCell`. There is no `Arc<Mutex<_>>` around app state.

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
              studio.rs     9:16: webcams and gameplay as boxes on the frame,
                            hit testing, dragging, snapping, the filter graph
              fonts.rs      the built-in fonts, sized by their letters
              transcript.rs correction.rs captions.rs lyrics.rs
                            Convey's subtitles: languages, lines, corrections,
                            a song's lyrics, captions and their look
  services/   background.rs Background, ServiceEvent channel
              source.rs     OnlineSourceBackend port, SourceService, SourceError
              media.rs      MediaProbe port, MediaService, MediaLoadError
              tools.rs      ExecutableLocator + ToolVerifier ports, ToolService
              settings.rs playback.rs render.rs
  infrastructure/
              ytdlp/        yt-dlp command, YtDlpBackend, JSON + error parsing
              ffprobe/      ffprobe command, FfprobeProbe, JSON parsing
              process.rs    ProcessSpec + async run (timeout, kill-on-drop)
              tool_locator.rs tool_verifier.rs settings_store.rs logging.rs
              desktop.rs    file manager and notifications; signals.rs
              desktop_entry.rs  Linux archive's applications-menu entry
              ffmpeg/ mpv/
              encoder.rs    export encoding: graphics card (NVENC, QSV, AMF,
                            VA-API) or libx264, tested once, redone on failure
              speech.rs     whisper.cpp, set up on request (conda-forge,
                            checksummed models)
              fonts.rs      the fonts' files, written where libass reads them
  ui/         bridge.rs     callbacks ↔ actions, event pump, drag and drop;
                            bridge/: edit.rs, studio.rs (9:16's boxes) and
                            sections.rs (Settings' sections)
              frame_textures.rs  a video's frames, in textures filled again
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
  components/               sidebar, mode-tabs, dock, notice, dialogs, options,
                            source-section, source-card, clip-range,
                            clip-fields, loading-screen, controls, icons, …
  pages/                    one per mode, and Settings

assets/icons/ assets/platforms/   bundled icons (see their READMEs)
assets/fonts/                     fonts of texts and subtitles, licenses
tests/                            integration + headless UI tests, fixtures
```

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
