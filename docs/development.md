# Developing Cliptera

How to build Cliptera from source, run its tests and publish a release. For
how the code is organised, see [architecture](architecture.md).

## Build and run

```sh
cargo run            # debug
cargo run --release  # optimised
cargo test           # unit tests, integration tests, headless UI test
```

`cargo run --release` compiles before launching and that compile is CPU heavy.
After one build, start `target/release/cliptera` directly. Video is decoded on
the graphics card where it can be (Settings → General, mpv's `auto-copy-safe`);
`CLIPTERA_HWDEC` overrides the decoder for testing, e.g. `no`, `vaapi-copy` or
`nvdec-copy`. The log says which one each video got. While a card
decodes, a mark in the data folder (`decoding-<pid>`, holding the boot and login,
or the Windows sign-in) tells the next start whether Cliptera stopped without
closing in the same run of the system; if so, the switch goes off
(`infrastructure/session.rs`).

Cliptera logs to stderr only: start it from a terminal to see its log. Set
`RUST_LOG` to change what goes there. The default is
`warn,cliptera=info`; with `cliptera=debug`, each ffprobe and yt-dlp command
line is logged too.

## Requirements

- **Rust** 1.95 or newer (required by Slint 1.19).
- **Media tools install automatically on first launch** into Cliptera's private
  per-user folder, while a small window says so. An internet connection is
  needed for the initial download.
  No separate FFmpeg, ffprobe, yt-dlp or libmpv installation is required.
  They update themselves at most once a day, after Cliptera closes.
  See [automatic media tools](automatic-tools.md) for supported architectures,
  sources, offline behavior and the system-tools opt-out.
- Existing valid custom executable paths in `settings.json` still override
  automatic tool discovery.
- **Linux:** the windowing backend loads `libxkbcommon-x11` (X11),
  `libwayland-client` (Wayland), `fontconfig` and `freetype` at runtime. On
  Debian/Ubuntu:
  `sudo apt install libxkbcommon-x11-0 libfontconfig1 libfreetype6`.
  Building from source on Debian/Ubuntu additionally needs (the same list CI
  installs) `sudo apt install build-essential pkg-config libfontconfig-dev
  libfreetype-dev libxkbcommon-dev libwayland-dev libx11-dev libxcb-shape0-dev
  libxcb-xfixes0-dev libssl-dev`.
  Fedora (runtime): `sudo dnf install libxkbcommon-x11 fontconfig freetype
  libwayland-client`. Building from source on Fedora additionally needs
  `sudo dnf install gcc pkgconf-pkg-config fontconfig-devel freetype-devel
  libxkbcommon-devel wayland-devel libX11-devel libxcb-devel openssl-devel`
  and Rust 1.95+ from [rustup](https://rustup.rs). Do not install Fedora's
  `ffmpeg-free` for Cliptera: it lacks H.264/AAC. The automatic media tools
  (conda-forge FFmpeg, yt-dlp, libmpv) are used instead and need no `dnf`
  packages or RPM Fusion.
- **libmpv** (client API 2.x) is provisioned automatically and loaded at
  runtime for playback. If provisioning and system fallback both fail, the preview says
  "Playback unavailable" and the log gives the reason.

## Tests

The test suite contains:
- `tests/export_integration.rs` uses real FFmpeg/ffprobe to verify graceful
  recording stop, vertical audio and picture output, collision safety and failure cleanup.
- `tests/cutout_integration.rs`, `tests/app_cutout.rs` and `tests/app_edit_cutout.rs` are ignored: they set up
  and run the real model on a clip of a stream given by the environment, by itself
  and in the whole application.
- `tests/director_integration.rs` renders Speaker View's videos with real FFmpeg and checks
  every picture and the sound, and `tests/app_director.rs` uses the page in the whole
  application. What needs the models runs when `CLIPTERA_DIRECTOR_MODELS` names the
  folder they are in (such as `~/.local/share/cliptera/tools/director`), and the whole
  way when `CLIPTERA_DIRECTOR_FOOTAGE` names a recorded conversation of a minute or
  more. `tests/director_evaluation.rs` is ignored: it prints how well Speaker View
  does on a recording somebody annotated; the top of the file says how.
- `tests/auto_edit_integration.rs` cuts pauses from a generated video and renders
  every layout; an ignored test installs and runs real transcription.
- `tests/record_integration.rs` records a local live stream that freezes, drops,
  ends and is interrupted, and checks that no footage is lost.
- `tests/app_local.rs`, `app_online.rs`, `app_live.rs` and `app_edit.rs` run the whole
  application in the test process, with real FFmpeg, yt-dlp and libmpv, and use it
  with the mouse and the keyboard. `app_edit_workspace.rs` does the same with
  Edit's toolbar, settings panel, right-click menus and timeline height.
  `app_edit_timeline.rs` drags and trims texts, blurs, what is on top and the
  hook's moments on the timeline.
  `app_edit_match.rs` compares Edit's preview with its export, picture by picture.
  `app_edit_project.rs` saves a real project and opens it in another Cliptera, a
  process of its own: after closing, after a crash, and with its videos moved. The sites they use are folders on this
  computer; there is no display and no sound.
- `tests/ui_layout.rs` renders every page from 480×360 to 1920×1080 and
  checks that nothing is pushed outside the window, and that a page isn't laid out
  again for each new time while a video plays.
- `src/app/controller/tests/anything.rs` does anything in any order, on Edit and on
  the other pages, and checks after each step that it still makes sense; Speaker View's
  shots have the same test. The same tries are made every time;
  `CLIPTERA_ANYTHING=2000 cargo test --lib whatever` makes more.
- `tests/ffprobe_integration.rs` runs the real ffprobe against the tiny
  fixtures in `tests/fixtures`.
- `tests/ytdlp_integration.rs` runs the real yt-dlp offline. It inspects a
  fixture through a `file://` URL (test only), checks that Cliptera's own
  arguments refuse `file://` URLs, and checks yt-dlp's real error for an
  invalid URL.
- `tests/ui_headless.rs` drives the real Slint UI with Slint's testing backend.
  It clicks and types into the link field, presses Open link, checks that
  actions without a backend are disabled, switches modes from the
  sidebar and its strip of icons, opens Edit's right-click menus, drags a webcam's box on Vertical, and exercises separate save/cancel
  buttons and custom-tool reset.

The tool tests skip themselves when the tool isn't on `PATH`; export tests that
need H.264 also skip when FFmpeg lacks `libx264`. The UI tests are ignored in
release builds, which have no element debug info. In CI, set
`CLIPTERA_REQUIRE_FFMPEG=1`, `CLIPTERA_REQUIRE_FFPROBE=1`, `CLIPTERA_REQUIRE_MPV=1` and
`CLIPTERA_REQUIRE_YT_DLP=1` to turn a missing tool or encoder into a failure. To use
the app's own tools, put `~/.local/share/cliptera/tools/env/bin` first on `PATH` and
set `CLIPTERA_MPV_LIBRARY` to its `lib/libmpv.so.2`.

## Windows installer

The Windows installer is cross-compiled on Linux with MinGW and packed with
NSIS. GitHub Actions builds it for every push (the `windows-installer` job in
`ci.yml`), and releases use that build. To build it here:

```sh
sudo dnf install mingw64-gcc mingw64-winpthreads-static mingw32-nsis   # once; Ubuntu: gcc-mingw-w64-x86-64 nsis
rustup target add x86_64-pc-windows-gnu                                # once
cargo install --locked cargo-about --features cli                      # once, for the third-party licenses
bash packaging/windows/build-windows.sh                                # writes dist/
```

`dist/Cliptera-<version>-windows-x64-setup.exe` installs Cliptera for the
current user, without administrator rights, into
`%LOCALAPPDATA%\Programs\Cliptera`. It adds Cliptera to the Start menu and to
**Open with** for videos, and runs `cliptera --prepare-tools`, so FFmpeg,
ffprobe, yt-dlp and libmpv are downloaded during the installation. Beside the
program it puts `LICENSE.txt` and `THIRD-PARTY-LICENSES.txt`. The installer is
unsigned, so SmartScreen asks once. **Settings → About → Send feedback** opens
the [bug report form](../.github/ISSUE_TEMPLATE/bug-report.yml) with the
version filled in. Windows 10/11 x64 only. Every CI run installs the newest
published release on a Windows runner, updates it with the new installer the
way Cliptera updates itself (`/S /UPDATE`), checks the result and uninstalls
it.

## Updates and releases

**Updates.** Cliptera looks for a newer
[GitHub release](https://github.com/methuos/cliptera/releases) when it starts,
at most once a day (Settings → About switches this off), and offers it in a
card. **Update** downloads the release's file for the way this Cliptera was
installed (`app_update::installation`) and checks it against the SHA-256
GitHub publishes for it:

| Installed with | File | Installed by |
| --- | --- | --- |
| The Windows installer | `Cliptera-<version>-windows-x64-setup.exe` | Itself, silently, as Cliptera closes (`setup.exe /S /UPDATE`, plus `/RESTART` after **Restart to update**) |
| The `.deb` (dpkg lists the running `/usr/bin/cliptera`) | `cliptera_<version>_amd64.deb` | **Restart to update**: `pkexec apt-get install` asks for the password, then the new program starts |
| The `.tar.gz` (a `.cliptera-archive` file beside `bin/`, in a folder the user can write) | `cliptera-<version>-linux-x86_64.tar.gz` | **Restart to update**: unpacked inside the folder and moved over it file by file, the program last; then it starts |

Settings, tools and shortcuts are kept, and the new program starts without the
environment the old one added for its tools. Anywhere else (a build from
source, a folder the user can't write to, a Linux without pkexec) the card
opens the release page instead. A Linux update that fails to install stays
downloaded, and a notice says why.

**Releases.** To publish a version:

1. Raise `version` in `Cargo.toml` and add its dated section to
   [CHANGELOG.md](../CHANGELOG.md). Commit and push.
2. Run `bash packaging/release.sh`. It waits for the CI run of that commit
   (Linux build and tests, the Windows installer and its install test, the
   dependency check), downloads the installer and the Linux `.deb` and
   `.tar.gz` it built, checks their build attestations, and creates a **draft**
   release with the changelog section as its notes. Cliptera passes over
   drafts, so nobody is offered it yet.
3. Try the draft's files (`gh release download v<version>`), then run
   `bash packaging/release.sh --publish`. From then on every Cliptera on an
   older version offers the update.

A version with a suffix, such as `0.2.0-rc.1`, is published as a pre-release.

See [packaging/README.md](../packaging/README.md) for the Linux packages and the
installer in detail.

## Continuous integration

`ci.yml` ("Build and tests") runs on every push:

- **linux:** formatting, Clippy, the unit, integration and UI tests with the
  media tools required, a release build, the `.tar.gz` and `.deb`, an install
  of the `.deb` over the newest published one, and build attestations.
- **windows-installer:** the Windows program, cross-compiled with MinGW, and
  its NSIS installer, attested.
- **windows-install-test:** on Windows Server 2022, the newest published
  release is installed, updated with the new installer, checked and
  uninstalled. The media tools are also set up in a folder with an Arabic name.
- **dependencies:** `cargo deny` ([deny.toml](../deny.toml)) fails on known
  vulnerabilities and on licenses that can't be combined with GPL-3.0-or-later.

`managed-tools.yml` builds natively on Linux and Windows, installs the managed
tools, exercises real playback/export, checks offline reuse, and updates the tools for
real, also after an update that was cut off (`.github/scripts/test-tool-updates.py`).
See [packaging/README.md](../packaging/README.md) for install/build steps.

Before a public release, manually check current YouTube/Twitch/Kick sources,
reconnection, long recordings, and installation on a clean desktop. Offline tests
do not establish compatibility with every site's current extractor behavior.

## Implementation status

| Area | Status |
| --- | --- |
| Loading screen until the media tools have been checked; sidebar (brand, navigation, Settings, status; a strip of icons when narrow), Clip workspace | ✅ Implemented |
| Settings page: Light, Dark and four gradient themes (Crimson, Neon, Obsidian, Emerald), persisted | ✅ Implemented |
| Links with offline platform detection (YouTube, Twitch, Kick, TikTok, Instagram, Facebook) | ✅ Implemented |
| Open link: real yt-dlp inspection in the background (title, duration, live state, resolution…) | ✅ Implemented |
| Open a local file (native dialog or drag and drop), with ffprobe inspection | ✅ Implemented (Phase 2) |
| Clip range: draggable handles, timeline click, the picture under the pointer (files and links), a Play clip button and the I, O and P keys; on a live stream the whole broadcast, with typed times | ✅ Implemented (Phase 4) |
| Output Location (folder picker, persisted) and optional output filename with validation | ✅ Implemented |
| FFmpeg / ffprobe / yt-dlp detection, each verified by running it | ✅ Implemented |
| Sidebar status reflecting real state (Ready / Loading / Inspecting / Missing dependency / Error) | ✅ Implemented |
| Real FFmpeg clipping: Fast copy, Accurate and Auto (copy with a verified fallback), live progress, cancel, output verification | ✅ Implemented (Phase 5) |
| Download mode (yt-dlp) and live Record mode that reconnects by itself | ✅ Implemented |
| Vertical (9:16) from live streams, online videos and files: up to four webcams and the gameplay, each a box moved and resized anywhere on the frame, sharp or rounded corners, with or without its background | ✅ Implemented |
| Everything runs side by side; one place for progress, one for notices | ✅ Implemented |
| Cuts & Subtitles: pause cutting and cutting by time; Song (lyrics timed to the voice) and Podcast (Arabic and English speech) subtitles; vertical layouts | ✅ Implemented |
| Speaker View: one camera or several, who speaks by voice and face, shots and frames, a timeline to change them, export | ✅ Implemented; not yet tried with a produced podcast of several cameras ([evaluation](speaker-view.md#how-well-it-does)) |
| Built-in fonts of reels for Edit's texts and subtitles; Settings sections for Vertical, Edit and Cuts & Subtitles | ✅ Implemented |
| Edit: a small video editor for local and saved videos | ✅ Implemented |
| Edit's projects: save, open, recent ones, unsaved work after a crash, missing media | ✅ Implemented |
| Video Quality, Audio only, Vertical (9:16) | ✅ Persisted; quality applies to online preview/live clips/transfers, vertical applies to live clips/transfers |
| libmpv playback of local files in the preview slot (play/pause, seek, volume, mute) | ✅ Implemented (Phase 3) |
| Playback of validated online sources through embedded libmpv/yt-dlp | ✅ Implemented |

Back to the [README](../README.md).
