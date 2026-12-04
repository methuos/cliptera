<p align="center">
  <img src="assets/icon.svg" width="96" height="96" alt="Cliptera logo">
</p>

<h1 align="center">Cliptera</h1>

<p align="center">
  <b>Clip, download, record and edit videos and live streams on your own computer.</b><br>
  A free desktop app for streamers and video creators, for Windows and Linux.
</p>

<p align="center">
  <a href="https://github.com/methuos/cliptera/releases"><img src="https://img.shields.io/github/v/release/methuos/cliptera?label=version" alt="Latest version"></a>
  <a href="https://github.com/methuos/cliptera/actions/workflows/ci.yml"><img src="https://github.com/methuos/cliptera/actions/workflows/ci.yml/badge.svg" alt="Build and tests"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-informational" alt="Windows and Linux">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue" alt="License: GPL-3.0"></a>
</p>

<p align="center">
  <a href="https://github.com/methuos/cliptera/releases"><b>Download</b></a> ·
  <a href="#install">Install</a> ·
  <a href="docs/user-guide.md">User guide</a> ·
  <a href="CHANGELOG.md">What's new</a> ·
  <a href="https://github.com/methuos/cliptera/issues/new?template=bug-report.yml">Report a problem</a>
</p>

<p align="center">
  <img src="docs/images/clip.png" width="860" alt="The Clip page: a video, with the part to keep marked between a start and an end handle">
</p>

## What you can do

- **Clip:** save the best part of a video or a live stream. Mark the start and
  the end, or, on a live stream, type how many minutes to keep, such as the
  last 2.
- **Download:** save a whole video, or only its sound, in the quality you choose.
- **Record:** record a live stream to your computer. If the stream or your
  internet drops, Cliptera reconnects and keeps recording.
- **9:16:** make vertical videos for TikTok, YouTube Shorts and Instagram Reels,
  with the streamer's webcam on top and the game below.
- **Auto Cut:** remove the silent pauses from a video, add Arabic or English
  subtitles, or split a long video into parts of the length you choose.
- **Edit:** trim and join clips, add text and music, and export in 16:9, 9:16,
  1:1 or 4:5.

Cliptera works with links from **YouTube, Twitch, Kick, TikTok, Instagram,
Facebook** and many other sites, and with video files on your computer.

### Why Cliptera

- **Sets itself up.** On first start, Cliptera downloads the media tools it needs
  (FFmpeg, yt-dlp and the mpv player) by itself.
- **Ready when it opens.** A short loading screen checks the media tools first,
  so the window is ready to use as soon as it is gone.
- **Several jobs at once.** Record a stream on one page while you clip or cut a
  video on another.
- **Recordings are not lost.** After a crash or a power cut, the footage is
  saved the next time Cliptera starts.
- **Light on your computer.** Videos are decoded on the graphics card, which
  leaves the processor mostly free.
- **Starts fresh.** Every start is clean: nothing from last time is left open
  or left behind on your disk. Only your Settings are kept.
- **Private.** No account and no uploads. Even subtitles are made on your
  computer.
- **Updates itself.** New versions install from inside the app, on Windows and
  Linux.
- **Your look.** Light, Dark and four colour themes.

## Install

Download the newest version from the
**[Releases page](https://github.com/methuos/cliptera/releases)**. Open
**Assets** under the version and choose the file for your system.

### Windows 10 and 11 (64-bit)

1. Download `Cliptera-<version>-windows-x64-setup.exe` and open it.
2. Windows may say **"Windows protected your PC"**, because Cliptera is new and
   not signed yet. Click **More info**, then **Run anyway**.
3. Follow the installer. It downloads the media tools Cliptera needs, so keep the
   internet connected; this can take a few minutes.

No administrator rights are needed. Later versions install from inside the app.

### Ubuntu, Debian and Linux Mint

1. Download `cliptera_<version>_amd64.deb`.
2. Open a terminal and run these two commands (change `~/Downloads` if you
   saved the file somewhere else):

   ```sh
   cd ~/Downloads
   sudo apt install ./cliptera_*_amd64.deb
   ```

3. Start Cliptera from your applications menu. The first time, it downloads its
   media tools, so keep the internet connected for a few minutes.

### Fedora, Arch, openSUSE and other Linux

1. Download `cliptera-<version>-linux-x86_64.tar.gz`.
2. Open a terminal and run these three commands (change `~/Downloads` if you
   saved the file somewhere else):

   ```sh
   mkdir -p ~/Applications/cliptera
   tar -xzf ~/Downloads/cliptera-*-linux-x86_64.tar.gz -C ~/Applications/cliptera --strip-components=1
   ~/Applications/cliptera/bin/cliptera
   ```

3. Cliptera opens and adds itself to your applications menu with its name and
   icon. From now on, start it from the menu. The first time, it downloads its
   media tools, so keep the internet connected for a few minutes.

Keep only one `cliptera-*-linux-x86_64.tar.gz` in `~/Downloads`, or `tar`
stops with "Not found in archive". To remove Cliptera, delete the
`~/Applications/cliptera` folder and the file
`~/.local/share/applications/cliptera.desktop`.

### Check a download

Each file has a `.sha256` file next to it. Download both into the same folder
and check that the file arrived complete and unchanged:

```sh
sha256sum -c cliptera_*_amd64.deb.sha256
```

On Windows, `Get-FileHash .\Cliptera-*-setup.exe` in PowerShell prints the
SHA-256 to compare with the `.sha256` file.

Every file is built by GitHub Actions from the released source code. With the
[GitHub CLI](https://cli.github.com) you can check that it came from there:

```sh
gh attestation verify cliptera_*_amd64.deb --repo methuos/cliptera
```

## How to use

1. **Open a video.** Paste a link into the box at the top and press **Validate**,
   or press **Open local file** to choose a video on your computer.
2. **Choose a page** at the top: Clip, Download, Record, 9:16, Auto Cut or Edit.
3. **Press the main button** at the bottom of the page, such as **Start Clip**
   or **Start Recording**.

Cliptera shows the progress and tells you when the file is saved. The message
has buttons to show the file in its folder or to open it in Edit.

Clips of files on your computer are saved next to the original, and online
videos go to your Downloads folder. To choose another folder, open
**Settings → Output location**. Press **F1** to see all keyboard shortcuts.

## Screenshots

**9:16.** Draw a box around the streamer's webcam. Cliptera places it above the
game in a vertical video.

![The 9:16 page: a box around the webcam on the left, and the vertical video it makes on the right](docs/images/vertical.png)

**Auto Cut.** Choose what to cut and how the subtitles look.

![The Auto Cut page: choices for cutting, layout, subtitle style and language](docs/images/auto-cut.png)

**Edit.** Clips, text and music on a timeline. Arabic text works too.

![The Edit page: a timeline with three clips, two texts and a song](docs/images/edit.png)

## Updates

Cliptera checks for a new version when it starts, at most once a day. When one
is out, a message appears in the window:

1. Press **Update**. Cliptera downloads the new version and checks that it
   arrived complete. You can keep working meanwhile.
2. Press **Restart to update**. Cliptera installs the new version and starts
   again. Your settings and tools are kept.

On Ubuntu, Debian and Linux Mint, Cliptera asks for your password before it
installs, because the `.deb` is installed for the whole computer. The
`.tar.gz` version updates its own folder and needs no password.

To check now, or to turn the automatic check off, open **Settings → About**.
The [changelog](CHANGELOG.md) lists what each version changed.

## Privacy

Cliptera runs on your computer. It has no account and no ads, and it collects no
data about you. It goes online only to:

- open the links you give it,
- download its media tools and, when you set up subtitles, the speech
  recognition,
- check for a new version (you can turn this off).

Subtitles are made on your computer. Your videos and their sound are never
uploaded.

## System requirements

- **Windows:** Windows 10 or 11, 64-bit.
- **Linux:** 64-bit Ubuntu 24.04, Linux Mint 22, Debian 13, Fedora 40 or newer,
  or another system with glibc 2.39 or later.
- **Internet** the first time, to download the media tools, and for online
  videos.
- **Disk space:** about 1 GB for the media tools. Subtitles need up to 3 GB more.
- **For the most accurate subtitles:** Linux with an NVIDIA graphics card with
  3 GB of memory or more. Without one, subtitles still work, but they are less
  accurate and take longer.

## Feedback and help

Found a problem? In Cliptera, open **Settings → About → Send feedback**. It
opens the [bug report form](https://github.com/methuos/cliptera/issues/new?template=bug-report.yml)
on GitHub with your version already filled in. No GitHub account? The same place
in the app shows an email address. Ideas are welcome as a
[feature request](https://github.com/methuos/cliptera/issues/new?template=feature-request.yml).
Please report security problems privately, as [SECURITY.md](SECURITY.md)
explains.

If you started Cliptera from a terminal, paste what it printed there into the
form's **Log** box. It helps find the cause.

The [user guide](docs/user-guide.md) explains every page in detail, and its
[known limitations](docs/user-guide.md#known-limitations) section lists what
doesn't work yet.

## Documentation

| Guide | What's inside |
| --- | --- |
| [User guide](docs/user-guide.md) | Every page and setting in detail |
| [Media tools](docs/automatic-tools.md) | What Cliptera downloads, from where, and how it works offline |
| [Development](docs/development.md) | Building from source, tests and publishing a release |
| [Architecture](docs/architecture.md) | How the code is organised |
| [Changelog](CHANGELOG.md) | What each version changed |
| [Security policy](SECURITY.md) | How to report a security problem |

## Build from source

You need [Rust](https://rustup.rs) 1.92 or newer. On Ubuntu or Debian, first
install the build tools and libraries:

```sh
sudo apt install build-essential pkg-config libfontconfig-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libx11-dev libxcb-shape0-dev libxcb-xfixes0-dev libssl-dev
```

Then build and start Cliptera:

```sh
git clone https://github.com/methuos/cliptera.git
cd cliptera
cargo run --release
```

The [development guide](docs/development.md) covers Fedora, the tests and the
Windows installer.

## Built with

Cliptera is written in [Rust](https://www.rust-lang.org) with the
[Slint](https://slint.dev) interface toolkit. It uses
[FFmpeg](https://ffmpeg.org) to cut and convert video,
[yt-dlp](https://github.com/yt-dlp/yt-dlp) to read online videos,
[mpv](https://mpv.io) to play them and
[whisper.cpp](https://github.com/ggml-org/whisper.cpp) to write subtitles.
Icons come from [Lucide](https://lucide.dev) and
[Simple Icons](https://simpleicons.org), and subtitles use the
[Almarai](https://fonts.google.com/specimen/Almarai) font.

## License

Cliptera is free software under the
[GNU General Public License, version 3 or later](LICENSE). The bundled font
(Almarai, SIL Open Font License) and icons keep their own licenses; see
[`assets/`](assets). The Rust libraries Cliptera is built with keep theirs too:
`THIRD-PARTY-LICENSES.txt`, installed with Cliptera, lists them all. FFmpeg,
yt-dlp, mpv and whisper.cpp are separate programs under their own licenses.
