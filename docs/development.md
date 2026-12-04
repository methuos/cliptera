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
(`infrastructure/session.rs`). See
[performance measurements](performance-2026-09-30.md).

Cliptera logs to stderr only: start it from a terminal to see its log. Set
`RUST_LOG` to change what goes there. The default is
`warn,cliptera=info`; with `cliptera=debug`, each ffprobe and yt-dlp command
line is logged too.

## Requirements

- **Rust** 1.92 or newer (required by Slint 1.18).
- **Media tools install automatically on first launch** into Cliptera's private
  per-user folder, while a small window says so. An internet connection is
  needed for the initial download.
  No separate FFmpeg, ffprobe, yt-dlp or libmpv installation is required.
  A daily startup check installs newer compatible packages when available.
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
  and Rust 1.92+ from [rustup](https://rustup.rs). Do not install Fedora's
  `ffmpeg-free` for Cliptera: it lacks H.264/AAC. The automatic media tools
  (conda-forge FFmpeg, yt-dlp, libmpv) are used instead and need no `dnf`
  packages or RPM Fusion.
- **libmpv** (client API 2.x) is provisioned automatically and loaded at
  runtime for playback. If provisioning and system fallback both fail, the preview says
  "Playback unavailable" and the log gives the reason.

## Tests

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

## Windows installer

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
the [beta feedback form](../.github/ISSUE_TEMPLATE/beta-feedback.yml) with the
version filled in. Windows 10/11 x64 only. The Windows build is compiled and
packaged on Linux and still needs testing on real Windows.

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

**Releases.** To publish a version: raise `version` in `Cargo.toml`, commit and
push, then run `bash packaging/release.sh [notes.md]`. It builds the installer,
waits for GitHub's Linux build and tests of the same commit, and creates the
release (a pre-release for betas) with the installer and the Linux `.deb` and
`.tar.gz` attached.

See [packaging/README.md](../packaging/README.md) for the Linux packages and the
installer in detail.

## Continuous integration

GitHub Actions checks formatting, runs unit and integration tests with required
media tools, builds a release binary, and uploads Linux `.tar.gz` and `.deb`
packages. A separate native matrix builds on Linux and Windows, installs
the managed tools, exercises real playback/export, and checks offline reuse.
See [packaging/README.md](../packaging/README.md) for install/build steps.

Before a public release, manually check current YouTube/Twitch/Kick sources,
reconnection, long recordings, and installation on a clean desktop. Offline tests
do not establish compatibility with every site's current extractor behavior.

## Implementation status

| Area | Status |
| --- | --- |
| Loading screen until the media tools have been checked; sidebar (brand, navigation, Settings, status), mode tabs, Clip workspace | ✅ Implemented |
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

## Audits

- Latest verification: [1 December 2026 audit](audit-2026-12-01.md).
- [29 September 2026 debug audit](debug-audit-2026-09-29.md)
- [Performance measurements, 30 September 2026](performance-2026-09-30.md)

Back to the [README](../README.md).
