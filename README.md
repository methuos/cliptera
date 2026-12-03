# Cliptera

Cliptera is a native desktop tool for streamers: clip, download, record, and
edit long videos automatically. You give it a source, choose a range and render,
or let Auto Cut cut the pauses and add subtitles.

It is built with Rust and [Slint](https://slint.dev). Online sources are
inspected with yt-dlp, local files with ffprobe, clips are rendered with FFmpeg,
and libmpv handles playback. There is no web runtime, database, cloud
backend or plugin system.

## Status: release hardening

| Area | Status |
| --- | --- |
| Sidebar (brand, navigation, Settings, status), mode tabs, Clip workspace, Live Terminal (Download, Record, Auto Cut) | ✅ Implemented |
| Settings page: Light, Dark and four gradient themes (Crimson, Neon, Obsidian, Emerald), persisted | ✅ Implemented |
| Source URL with offline platform detection (YouTube, Twitch, Kick, TikTok, Instagram, Facebook) | ✅ Implemented |
| Validate: real yt-dlp inspection in the background (title, duration, live state, resolution…) | ✅ Implemented |
| Open a local file (native dialog or drag and drop), with ffprobe inspection | ✅ Implemented (Phase 2) |
| Clip Range: draggable handles, timeline click and typed HH:MM:SS.mmm fields, Start here / End here / Play clip buttons and keys | ✅ Implemented (Phase 4) |
| Output Location (folder picker, persisted) and optional output filename with validation | ✅ Implemented |
| FFmpeg / ffprobe / yt-dlp detection, each verified by running it | ✅ Implemented |
| Sidebar status reflecting real state (Ready / Loading / Inspecting / Missing dependency / Error) | ✅ Implemented |
| Real FFmpeg clipping: Fast Copy, Accurate Encode and Auto (copy with a verified fallback), live progress, cancel, output verification | ✅ Implemented (Phase 5) |
| Download mode (yt-dlp) and live Record mode that reconnects by itself | ✅ Implemented |
| 9:16 from live streams, online videos and files | ✅ Implemented |
| Everything runs side by side; one place for progress, one for notices | ✅ Implemented |
| Auto Cut: pause cutting, Arabic and English subtitles, vertical layouts | ✅ Implemented |
| Edit: a small video editor for local and saved videos | ✅ Implemented |
| Video Quality, Audio only, Vertical (9:16) | ✅ Persisted; quality applies to online preview/live clips/transfers, vertical applies to live clips/transfers |
| libmpv playback of local files in the preview slot (play/pause, seek, volume, mute) | ✅ Implemented (Phase 3) |
| Playback of validated online sources through embedded libmpv/yt-dlp | ✅ Implemented |

Nothing is faked. Controls without a backend are disabled or clearly marked,
every Live Terminal row is a real event, and values a tool doesn't report are shown
as unavailable, never guessed. Validating a URL never invents metadata: it
either shows what yt-dlp reported or the real error.

## Saving and cancellation

- **Side by side.** Clips, downloads, a recording, Auto Cut and Edit's export each
  keep the source and settings they started with. Switching pages, opening
  another video or starting something else never stops them; a dot marks the
  pages that are busy. Closing the window asks first when something is running,
  and can save the recording before it closes.
- **No sleep while working.** While something runs, Cliptera asks the desktop
  not to put the computer to sleep by itself: a recording or download would break
  off, and a graphics card loses what it was working on. GNOME is asked the way a
  file copy asks (`gnome-session-inhibit`), other Linux desktops through
  `systemd-inhibit`, macOS through `caffeinate`. If the computer sleeps anyway, a
  recording reconnects afterwards and subtitles start the part they were on again.
- **Record:** Start Recording copies a single HTTP(S) live stream selected by
  yt-dlp straight to disk (no decoding) while it plays. When the stream or the
  network drops it reconnects for up to ten minutes and goes on. **Stop & Save**
  joins what was captured into an MP4 without re-encoding (seconds, not minutes);
  only 9:16 output or non-AAC audio-only output is encoded. **Cancel recording**
  asks before it deletes the footage. After a crash, a power cut or a failure the
  footage stays on disk and is saved the next time Cliptera starts.
- **Download** is for finished videos. An active live link is refused with a
  message pointing to Record, and no live preview runs on the Download tab.
- **Live Clip / 9:16:** on Clip, a live stream has no Clip Range: type how many
  minutes to keep in the box and press Enter (`1` is the last minute up to what
  is playing; `2.5`, `90s` and `1:30` work too) and it is saved at once. Any
  length is taken: online media is kept on disk while it plays, in
  `~/.cache/cliptera/live` (or `CLIPTERA_CACHE_DIR`), so the box reaches back to
  when the stream began playing without a break, up to about twenty hours. The
  file grows with the stream (about 3.5 GB an hour at 1080p60) and is deleted
  when the stream is closed or reloaded; with less than 8 GB free, a few
  minutes are kept in memory instead. Asked for more than there is, Cliptera
  saves what there is and says how long it was. Gaps are never bridged. Files
  and finished online videos keep the Clip Range.
  9:16 exports the selected webcam above gameplay at 1080×1920.
  The cache is copied from keyframe to keyframe; 9:16 and vertical clips are cut
  from that copy to the exact selection. Clips saved without re-encoding keep the
  extra seconds around it.
- Downloads, online VOD clips and 9:16 display progress reported by the tools
  and name the connecting, processing and verifying phases. An unknown total is
  shown as a phase without an invented percentage. 9:16 has **Cancel export**.
- **Frame rate:** whatever is encoded keeps the source's frame rate; no option or
  edit changes it. Clips of different rates joined in Edit use the fastest one.
  A lower quality can only be as fast as the site offers it.
- Every export uses a private job directory. Verified output is published without
  replacing existing files: a collision becomes `name (1).mp4`, then `(2)`, etc.
  Cancellation, failure and application exit remove unpublished job files, except
  a recording's footage. Verification checks streams, duration and requested
  vertical dimensions with ffprobe; it does not decode every frame.
- A notice names every saved file and leads to it in the file manager or in Edit.
  What fails says why, on whatever page is open, and as a desktop notification
  when Cliptera isn't in front.

| Setting | Applies to |
| --- | --- |
| Quality | Online preview, VOD clips, downloads and recording |
| Audio only | Download and Record |
| Vertical | Download, Record and live Clip; 9:16 always composes 9:16 |
| Cut | Clips of local files: Auto (copies where that is exact, else encodes), Fast Copy, Accurate |

Each of these is on the page it applies to. **Settings** (at the bottom of the
sidebar, or Ctrl+,) holds the theme and what applies
everywhere: the name on 9:16 clips and the output location.

### Themes

Settings shows each theme as a small picture of the window; a click applies it
at once and it is remembered.

| Theme | Look |
| --- | --- |
| Light | Soft grey-white |
| Dark | Near-black charcoal (the default) |
| Crimson | Gradient from deep red `#8E0E00` to warm black `#1F1C18` |
| Neon | Gradient from ocean blue `#3494E6` to pink `#EC6EAD` |
| Obsidian | Gradient from black `#000000` to graphite `#434343` |
| Emerald | Gradient from jade `#00BF8F` to deep green `#001510` |

The gradient themes paint the whole window, with the sidebar, the bars and the
cards as tinted smoked glass above it, and take their accent from the gradient.
Where a gradient colour is too bright behind white text (Neon's blue and pink,
Emerald's green), the window uses a deeper shade of it; the logo and the swatch
in Settings show it exactly. Every page keeps its own colour in every theme.
Settings saved when "System" was still a choice open in Dark.

## Download

Every version is on the [releases page](https://github.com/methuos/cliptera/releases).
On first start Cliptera downloads its media tools (FFmpeg, yt-dlp, mpv), so
keep the internet on for a few minutes.

- **Windows 10/11 (64-bit):** `Cliptera-<version>-windows-x64-setup.exe`.
  Unsigned for now: at "Windows protected your PC" choose **More info → Run
  anyway**. Later versions install themselves from inside the app.
- **Ubuntu, Debian and Linux Mint:** `cliptera_<version>_amd64.deb`, installed
  with `sudo apt install ./cliptera_<version>_amd64.deb`, then start Cliptera
  from the applications menu.
- **Other Linux (Fedora, Arch, openSUSE…):**
  `cliptera-<version>-linux-x86_64.tar.gz`. Unpack it and run `bin/cliptera`;
  `INSTALL.md` inside lists the system libraries it needs.

The Linux packages are built on Ubuntu 24.04 and need glibc 2.39 or newer
(Ubuntu 24.04, Debian 13, Fedora 40 and later). Each file has a `.sha256`
beside it. On Linux, Cliptera says when a new version is out and opens its
page; download it the same way.

## Building and running

```sh
cargo run            # debug
cargo run --release  # optimised
cargo test           # unit tests, integration tests, headless UI test
```

`cargo run --release` compiles before launching and that compile is CPU heavy.
After one build, start `target/release/cliptera` directly. Hardware decoding is
off by default (live streams can carry corrupt segments); set
`CLIPTERA_HWDEC=auto-copy-safe` to try GPU decoding for local files only. See
[performance measurements](docs/performance-2026-09-30.md).

Set `RUST_LOG` to change what goes to stderr. The default is
`warn,cliptera=info`; with `cliptera=debug`, each ffprobe and yt-dlp command
line is logged too.

The test suite contains:
- `tests/export_integration.rs` uses real FFmpeg/ffprobe to verify graceful
  recording stop, 9:16 audio and picture output, collision safety and failure cleanup.
- `tests/auto_edit_integration.rs` cuts pauses from a generated video and renders
  every layout; an ignored test installs and runs real transcription.
- `tests/record_integration.rs` records a local live stream that freezes, drops,
  ends and is interrupted, and checks that no footage is lost.
- `tests/app_local.rs`, `app_online.rs`, `app_live.rs` and `app_edit.rs` run the whole
  application in the test process, with real FFmpeg, yt-dlp and libmpv, and use it
  with the mouse and the keyboard. The sites they use are folders on this
  computer; there is no display and no sound.
- `tests/ui_layout.rs` renders every page from 480×360 to 1920×1080 and
  checks that nothing is pushed outside the window.
- `tests/ffprobe_integration.rs` runs the real ffprobe against the tiny
  fixtures in `tests/fixtures`.
- `tests/ytdlp_integration.rs` runs the real yt-dlp offline. It inspects a
  fixture through a `file://` URL (test only), checks that Cliptera's own
  arguments refuse `file://` URLs, and checks yt-dlp's real error for an
  invalid URL.
- `tests/ui_headless.rs` drives the real Slint UI with Slint's testing backend.
  It clicks and types into the Source URL field, presses Validate, checks that
  actions without a backend are disabled, and switches modes from both the
  sidebar and the tabs, drags the 9:16 crop, and exercises separate save/cancel
  buttons and custom-tool reset.

The tool tests skip themselves when the tool isn't on `PATH`; export tests that
need H.264 also skip when FFmpeg lacks `libx264`. The UI tests are ignored in
release builds, which have no element debug info. In CI, set
`CLIPTERA_REQUIRE_FFMPEG=1`, `CLIPTERA_REQUIRE_FFPROBE=1`, `CLIPTERA_REQUIRE_MPV=1` and
`CLIPTERA_REQUIRE_YT_DLP=1` to turn a missing tool or encoder into a failure. To use
the app's own tools, put `~/.local/share/cliptera/tools/env/bin` first on `PATH` and
set `CLIPTERA_MPV_LIBRARY` to its `lib/libmpv.so.2`.

### System requirements

- **Rust** 1.92 or newer (required by Slint 1.18).
- **Media tools install automatically on first launch** into Cliptera's private
  per-user folder, while a small window says so. An internet connection is
  needed for the initial download.
  No separate FFmpeg, ffprobe, yt-dlp or libmpv installation is required.
  A daily startup check installs newer compatible packages when available.
  See [automatic media tools](docs/automatic-tools.md) for supported architectures,
  sources, offline behavior and the system-tools opt-out.
- Existing valid custom executable paths in `settings.json` still override
  automatic tool discovery.
- **Linux:** the windowing backend loads `libxkbcommon-x11` (X11),
  `libwayland-client` (Wayland), `fontconfig` and `freetype` at runtime. On
  Debian/Ubuntu:
  `sudo apt install libxkbcommon-x11-0 libfontconfig1 libfreetype6`.
  Fedora (runtime): `sudo dnf install libxkbcommon-x11 fontconfig freetype
  libwayland-client`. Building from source on Fedora additionally needs
  `sudo dnf install gcc pkgconf-pkg-config fontconfig-devel freetype-devel
  libxkbcommon-devel wayland-devel libX11-devel libxcb-devel openssl-devel`
  and Rust 1.92+ from [rustup](https://rustup.rs). Do not install Fedora's
  `ffmpeg-free` for Cliptera: it lacks H.264/AAC. The automatic media tools
  (conda-forge FFmpeg, yt-dlp, libmpv) are used instead and need no `dnf`
  packages or RPM Fusion.
- **Linux file dialogs** use the XDG desktop portal, with `zenity` as the
  fallback. Saved files are shown through the file manager's D-Bus interface,
  with `xdg-open` as the fallback; notifications need `notify-send`.
- `cliptera FILE` and `cliptera LINK` open a video or a link.
  `bash packaging/install-user.sh` puts Cliptera into the applications menu and
  **Open with**, for the current user only (`--remove` takes it out again).
- **libmpv** (client API 2.x) is provisioned automatically and loaded at
  runtime for playback. If provisioning and system fallback both fail, the preview says
  "Playback unavailable" and the Live Terminal gives the reason.

Settings are saved as JSON in the platform config directory:

| OS | Path |
| --- | --- |
| Linux | `$XDG_CONFIG_HOME/cliptera/settings.json` (usually `~/.config/…`) |
| macOS | `~/Library/Application Support/app.Cliptera.Cliptera/settings.json` |
| Windows | `%APPDATA%\Cliptera\Cliptera\config\settings.json` |

### Windows (beta)

Cliptera 0.1.0 Beta 1 has a Windows installer, built on Linux:

```sh
sudo dnf install mingw64-gcc mingw64-winpthreads-static mingw32-nsis   # once
rustup target add x86_64-pc-windows-gnu                                # once
bash packaging/windows/build-windows.sh                                # writes dist/
```

`dist/Cliptera-<version>-windows-x64-setup.exe` installs Cliptera for the
current user, without administrator rights, into
`%LOCALAPPDATA%\Programs\Cliptera`. It adds Cliptera to the Start menu and to
**Open with** for videos, and runs `cliptera --prepare-tools`, so FFmpeg,
ffprobe, yt-dlp and libmpv are downloaded during the installation. The
installer is unsigned, so SmartScreen asks once. Testers find the install
steps, how to send feedback and the known limits in
`packaging/windows/BETA-NOTES.txt`; **Settings → About → Send feedback** opens
the [beta feedback form](.github/ISSUE_TEMPLATE/beta-feedback.yml) with the
version filled in. Windows 10/11 x64 only. The Windows build is compiled and
packaged on Linux and still needs testing on real Windows.

**Updates.** Cliptera looks for a newer
[GitHub release](https://github.com/methuos/cliptera/releases) when it starts,
at most once a day (Settings → About switches this off), and offers it in a
card. On Windows, **Update** downloads the installer and checks it against the
SHA-256 GitHub publishes for it; it installs silently as Cliptera closes
(`setup.exe /S /UPDATE`, plus `/RESTART` after **Restart to update**), keeping
settings, tools and shortcuts. On other systems the card opens the release
page. To publish a version: raise `version` in `Cargo.toml`, commit and push,
then run `bash packaging/release.sh [notes.md]`. It builds the installer,
waits for GitHub's Linux build and tests of the same commit, and creates the
release (a pre-release for betas) with the installer and the Linux `.deb` and
`.tar.gz` attached.

### Known limitations

- **Drag and drop on Wayland.** Slint 1.18 receives OS file drops only
  through winit 0.30, which doesn't support them on Wayland, so Cliptera
  doesn't offer a drop target there. It uses Slint's `unstable-winit-030`
  feature, which is why Slint is pinned to `~1.18`.
- **yt-dlp and the network.** yt-dlp depends on each site's current behaviour
  and on network access. Cliptera reports its errors as it received them:
  unsupported link, unavailable video, network error, or timeout.
- **Playlists and channels** are rejected. Paste a link to a single video.
- **Thumbnails** are recorded (the URL) but not downloaded or shown yet.
- **Zenity fallback.** Without a desktop portal, rfd's zenity fallback ignores
  the starting folder.
- **Windows sleep.** On Windows, Cliptera keeps the computer awake through
  PowerShell. Where PowerShell is locked down, as on some company PCs, the
  computer may still go to sleep by itself during long work.

## The interface

```
┌──────────────┬───────────────────────────────────────────────────────┐
│ Cliptera     │ Clip  Download  Record ●  9:16  Auto Cut  Edit ②    │
│ NAVIGATION   │ Create New Clip                          ┌ notices ─┐ │
│              │ [🔗 https://…             ][Paste][Validate][Open]     │
│              │ ● Platform: …                                          │
│              │ ┌preview┐ Source title · meta · player · options       │
│ ⚙ Settings   │ Clip Range ──●════════════════════════●──   Duration  │
│ ● Status     │ Start [..]   End [..]   Output filename [..]           │
│              ├───────────────────────────────────────────────────────┤
│              │ [▶ Start Clip] [✕ Stop / Cancel]     Saved x.mp4 [📂] │
└──────────────┴───────────────────────────────────────────────────────┘
  A live stream shows "Clip the last [ 1 ] minutes" instead of the Clip
  Range and the Start/End fields. Download, Record and Auto Cut have the
  Live Terminal along the bottom.
```

- **Modes.** The sidebar navigation and the top tabs both show and set a
  single `mode` in `AppState`, so the two can't disagree.
- **Clip Range** is the main control: a purple START handle, a green END
  handle, a purple → blue → green selection, ticks, and time labels computed
  from the real duration. Handles, exact fields and I/O keyboard marks are
  active. A live source has no fixed end, so it is clipped by typed minutes
  instead.
- **Each page has its own source.** A file or link opened on Clip, Download, Record,
  9:16 or Auto Cut stays on that page and is not shown on the others; it is there,
  where it was left, when its page is shown again. Edit gets every video saved
  anywhere. A link that is still being checked is checked again when its page
  is back.
- **Open again.** Without a source, a page that opens links lists the links opened
  before (not files from this computer). They are kept in the settings file;
  **Clear list** forgets them.
- **Action bar.** A page's buttons, its progress and its last result stay in view at
  the bottom of the page, however small the window is.
- **Preview slot.** The source card has a picture on its left; Clip's larger one
  takes the height that is left. A local file plays there: libmpv renders
  in software into Cliptera's own window (no separate mpv window), and the
  card's controls play/pause (or click the video), seek, mute and set the
  volume. Position always comes from mpv. It never shows a fake frame.
- **Layout.** The window resizes down to 480×360, so it can be tiled to half or
  a quarter of the screen. Below 1100 px wide the sidebar starts hidden; pages
  scroll when they don't fit. The Live Terminal's top edge can be dragged, and a
  double-click lets it fit by itself again. Size, terminal and volume are
  remembered.
- **Shortcuts.** F1 lists them. Ctrl+1…6 switch pages, Ctrl+, opens Settings and Esc
  goes back from it, Ctrl+O opens or adds a video (from Settings, on Clip),
  Ctrl+B and Ctrl+J toggle the sidebar and the Live Terminal (not shown on Clip, 9:16,
  Edit and Settings), F11 is full screen. On Clip and 9:16: Space plays, I and O mark, P plays the clip, the
  arrows seek 5 s (with Shift 1 s), M mutes. Moving the window left or right
  uses the desktop's own shortcut (Super+Left / Super+Right on GNOME, Win+Left /
  Win+Right on Windows); Wayland does not let apps position themselves.

### Icons

Platform marks come from [Simple Icons](https://simpleicons.org) (CC0). UI
icons come from [Lucide](https://lucide.dev) (ISC). Both are bundled in
`assets/` and compiled into the binary, so nothing is downloaded at runtime.
See `assets/platforms/README.md` and `assets/icons/README.md`. The icon for a
source is chosen in Rust from `SourcePlatform` and passed to the UI as a
`PlatformKind`. Slint never looks at URL text.

## 9:16

On first launch Cliptera asks for your username (you can skip it). It is written vertically on the left of the facecam in 9:16 exports, with the Cliptera logo and name on the right. The facecam keeps its size; if it fills the width, the names are drawn over its edges. Without a username neither is drawn. Change or remove it with **Username** in Settings.

9:16 works on the stream, online video or file open in Cliptera; it does not capture the user's webcam or desktop. Drag a crop box over the streamer's face-cam, move or resize it with the corner handles or press **Adjust webcam** for a frozen full-resolution picture with zoom, single-pixel arrow keys (Shift moves 10) and **Snap to edges**, which pulls each side onto the closest clear straight border. The last box is remembered. Of a live stream, step the range box (15s, 30s, 1m, 2m or 3m) and save the latest footage of that length; of a video, choose any part of it on the Clip Range. The result is a 1080×1920 MP4. FFmpeg preserves the complete selected webcam crop without stretching, fits it into the top quarter, places a centered gameplay crop below it, and keeps the stream's audio. Live previews also provide a reconnect button that reloads the current live edge. If the live playback clock stops changing for 30 seconds while playing, Cliptera automatically reconnects (three times at most, counted anew once it has played for a minute; after that the preview says so and offers to try again). Automatic recovery waits while paused or exporting. Reconnecting clears the old cache and selection; select a new range after playback resumes. This handles a stalled preview but cannot repair corrupt packets supplied by a stream.

## Edit

A small editor. Every video saved in Cliptera (clips, downloads, recordings,
9:16 and Auto Cut) appears in its media list by itself; **Add video** and dropping
files add others. Nothing is moved or changed: edits are rendered to a new file,
next to the first clip or in Output Location. The edit is kept between sessions.

- Split, trim, reorder, duplicate, undo; speed, volume, filters, colours, fades,
  rotate and flip; texts (Arabic too) dragged on the video; music under it; 16:9,
  9:16, 1:1 or 4:5 with bars, fill or blur; 720p, 1080p or 4K.
- Space plays, S splits, I / O cut away what is before / after the playhead, Del
  deletes, arrows step a frame, Ctrl+Z / Ctrl+Shift+Z undo and redo, Ctrl+D copies,
  Ctrl+E exports.
- A file on the timeline can be deleted from its folder without breaking the edit:
  Edit holds a hard link to it (`edit_media` in the data folder), which takes no
  space while the original exists. Removing the video from the media list lets go
  of it and takes its clips off the timeline. On another drive no link is possible, and the file has to stay.
- The preview uses its own player. A live stream open on the page left for Edit
  or Settings keeps running, muted, so its recent footage can still be clipped.

## Auto Cut

Open a video that is already on this computer and press **Auto cut**. The result
is saved as `<name>_edited.mp4`; the original is never changed.

- **Cut: Quiet pauses.** Every pause of half a second or more is cut, from start to end. Quiet
  is judged against the video's own loud parts, so constant game sound or music
  is kept, and a video without pauses stays whole.
- **Cut: By time.** The whole video is split into parts of the length you type
  (`90` or `1:30`) in a `<name>_parts` folder. Nothing is removed: every frame is
  in exactly one part, and what is left over becomes a shorter last part.
- **Cut: Subtitles only.** Nothing is cut: the whole video is saved with its
  subtitles as `<name>_subtitled.mp4` (**Save with subtitles**).
- **With or without subtitles.** They (Clean, Bold or Karaoke) are burned into the picture, for Arabic or
  English speech, detected automatically or chosen. With **Auto** a video can have both: what is said in
  English stays English. The transcript is kept while the video is open, so changing the
  look doesn't transcribe it again.
- **Check the words.** No speech recognition is right every time, least of all for
  singing over music. **Write subtitles** transcribes the video without cutting it
  and lists every line with its time; correct any word that was misheard, or clear a
  line to show nothing there, and the next cut uses your words. Words you leave
  keep the time they were said at, a corrected word takes the time of the one it
  replaces, and a word that was missed fills the pause it was said in. The list also
  appears after a cut, to correct and cut again without transcribing again.
- **Real words.** Subtitles not right? Paste or type the real words (the lyrics or
  the script) in the **Real words** box, shown whenever subtitles are on: the video
  shows exactly these words, every one, and the voice only gives their times. Each
  word is matched with the heard ones across the whole video, so a word heard right
  or misheard keeps its time and the others share the time around it; each line of
  your text is a subtitle line of its own, shown whole when it fits. What a lyrics
  page adds is left out and listed under the box: section names such as `[Chorus]`,
  the "You might also like" suggestions, credits, "Embed". A chorus the page only
  names is sung again in full, and a line marked "(x2)" twice. Once the subtitles
  are written, **Check the words** shows your words with their times as soon as you
  paste them; otherwise the cut times them. Empty the box to go back to what was
  heard.
- **Layout** keeps the original shape or makes 9:16 blur / fill. **Level audio**
  brings the sound to −14 LUFS.

**Set up subtitles** downloads the speech recognition into Cliptera's private tools
folder, once. It can be cancelled and goes on later. No audio or video leaves the
computer. What it downloads depends on the computer:

| | Linux x86_64, NVIDIA card with 3 GB or more, driver 525 or newer | Anything else |
| --- | --- | --- |
| Program | whisper.cpp for CUDA (conda-forge, 800 MB) | whisper.cpp (conda-forge, 46 MB) |
| Models (checksummed) | large-v3 (1.1 GB), base (60 MB) to tell languages apart | small (190 MB) |
| Words that differ from a careful human transcript, Syrian dialect | about 24 %, a third of them by one letter | about 52 % |
| Time for an 11-minute video, all included | about 6½ minutes (Quadro P1000), more when sound plays throughout | longer than the video lasts |

The portable package for processors doesn't use AVX2. A `whisper-cli` built for the
machine is used instead of it when it is on `PATH`; with a card, the accurate one is
always used. Everything with sound is transcribed: speech, singing, and shouting over a
game. Only silence is skipped, and with the accurate one words get their exact times.
What a model writes over music without words is dropped by its low confidence.
Subtitle credits and other sentences that such models are known to make up, and
phrases they repeat by mistake, are taken out. Lines end at pauses and clauses, stay
long enough to read, and are set in a bundled font (Almarai ExtraBold, SIL Open Font
License) that is equally bold in Arabic and Latin. Check the words before posting.

## Architecture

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

### Sources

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
  can't be set up, the stream is played as YouTube gives it and the Live Terminal
  says why.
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

### Event flow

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

### Module map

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
              job.rs playback.rs log.rs settings.rs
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
              ffmpeg/ mpv/
  ui/         bridge.rs     callbacks ↔ actions, event pump, drag and drop
              convert.rs    AppState → view structs (unit tested)
              dialogs.rs    native file / folder dialogs
              setup.rs      the window of the first start
  utils/      format.rs fs.rs

ui/
  app-window.slint          layout root, exports types to Rust
  theme.slint state.slint   design tokens + themes; view state and callbacks
  components/               sidebar, mode-tabs, dock, notice, dialogs, options,
                            source-section, source-card, clip-range,
                            clip-fields, log-panel, controls, icons, …
  pages/                    one per mode, and Settings

assets/icons/ assets/platforms/   bundled icons (see their READMEs)
tests/                            integration + headless UI tests, fixtures
```

### Errors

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

## Release validation

GitHub Actions checks formatting, runs unit and integration tests with required
media tools, builds a release binary, and uploads Linux `.tar.gz` and `.deb`
packages. A separate native matrix builds on Linux, Windows and macOS, installs
the managed tools, exercises real playback/export, and checks offline reuse.
See [packaging/README.md](packaging/README.md) for install/build steps.

Before a public release, manually check current YouTube/Twitch/Kick sources,
reconnection, long recordings, and installation on a clean desktop. Offline tests
do not establish compatibility with every site's current extractor behavior.

## License

Cliptera is free software under the GNU General Public License, version 3 or
(at your option) any later version (`GPL-3.0-or-later`). See [LICENSE](LICENSE).
The bundled font (Almarai, SIL Open Font License) and icons keep their own
licenses; see `assets/`. The media tools Cliptera downloads (FFmpeg, yt-dlp,
libmpv) are separate programs under their own licenses.

Latest verification: [1 December 2026 audit](docs/audit-2026-12-01.md).
