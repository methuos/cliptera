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

## Seven tools in one window

<table>
  <tr>
    <td width="33%" valign="top">
      <b>Clip</b><br>
      Save the best part of a video or a live stream, to the split second.
      A live stream is there from its very start; or type how many minutes
      to keep, such as the last 2.
    </td>
    <td width="33%" valign="top">
      <b>Download</b><br>
      Save whole videos, or only their sound, in the quality you choose:
      up to three at once, each from its own link box.
    </td>
    <td width="33%" valign="top">
      <b>Record</b><br>
      Record a live stream to your computer. If the stream or your internet
      drops, Cliptera reconnects and keeps recording.
    </td>
  </tr>
  <tr>
    <td valign="top">
      <b>Vertical</b><br>
      Make vertical videos for TikTok, YouTube Shorts and Instagram Reels: up
      to four webcams from the stream and the game, each placed and sized
      anywhere on the frame.
    </td>
    <td valign="top">
      <b>Cuts &amp; Subtitles</b><br>
      Remove the silent pauses from a video, or split a long one into parts,
      and add subtitles: a song's lyrics or what is said in a podcast, in
      Arabic or English.
    </td>
    <td valign="top">
      <b>Speaker View</b><br>
      Turn a podcast filmed with one camera or several into a video that
      follows who speaks, framed for 9:16, 4:5, 1:1 or 16:9.
    </td>
  </tr>
  <tr>
    <td valign="top">
      <b>Edit</b><br>
      Trim and join clips, add text in the fonts of reels (Arabic too) and
      music, and export in 16:9, 9:16, 1:1 or 4:5.
    </td>
  </tr>
</table>

Cliptera works with links from **YouTube, Twitch, Kick, TikTok, Instagram,
Facebook** and many other sites, and with video files on your computer.

## A closer look

### Vertical: videos for phones, from a stream

Draw a box around each webcam on the video. On the vertical frame beside it,
move and resize the webcams and the game. Each webcam keeps its shape, and its
corners can be sharp or rounded. **Remove background** leaves only the streamer,
a person or a character, without what is behind them.

### Cuts & Subtitles: remove the pauses, show the words

Choose what to cut and which subtitles the video gets, in one of six styles.
For a song, paste the lyrics: each line is timed to the voice and shown just
as you wrote it. For a podcast, Cliptera writes down what is said. Before the
video is cut, you can read every line and correct any word. The page can also
make the video vertical and even out quiet and loud voices.

### Speaker View: the picture follows who speaks

Add a conversation filmed with one camera, or the files of several. Cliptera lines
the cameras up, works out who speaks by their voice and their face together, and
shows them, framed for the shape you choose. Where it isn't sure, it shows the whole
scene instead of guessing, and every shot says why it was chosen. Change any of them
on the timeline, then save the video or go on in Edit. [How it works, and how well it
does](docs/speaker-view.md).

### Edit: clips, text and music on a timeline

Put clips in order, trim and split them, and change their speed, sound and
colours. Add music, and texts in English or Arabic, each with its own colour
and style. Put another video, a picture or a GIF on top of the video, placed and
sized with the mouse, or cut a webcam out of the video itself, put it elsewhere,
with or without its background, and save just that. Build a **hook**: drag under the
best moments of the video, then drag them to the start, and they play first, as its
intro, with a flash between them. Then export for any platform: 16:9, 9:16, 1:1 or
4:5. Save it as a **project** and open it with a double-click another day; what wasn't
saved is offered again after a crash.

### Settings: make it yours

Choose one of six themes, English or Arabic, the fonts and colour of texts and
subtitles, and sharp or rounded corners for webcams.

## Why Cliptera

- **Sets itself up.** On first start, Cliptera downloads the media tools it needs
  (FFmpeg, yt-dlp and the mpv player) by itself.
- **Ready when it opens.** A short loading screen checks the media tools first,
  so the window is ready to use as soon as it fades.
- **Several jobs at once.** Record a stream on one page while you clip or cut a
  video on another.
- **Recordings are not lost.** After a crash or a power cut, the footage is
  saved the next time Cliptera starts.
- **Light on your computer.** Videos are decoded and exported on the graphics
  card, which leaves the processor mostly free.
- **Starts fresh.** Every start is clean: nothing from last time is left open
  or left behind on your disk. Only your Settings are kept.
- **Private.** No account and no uploads. Even subtitles are made on your
  computer.
- **Updates itself.** New versions install from inside the app, on Windows and
  Linux, and the media tools keep themselves up to date.
- **Your look.** Light, Dark and four colour themes.
- **English or Arabic.** The whole window in either, switched in Settings at
  once.

## Install

Download the newest version from the
**[Releases page](https://github.com/methuos/cliptera/releases)**. Open
**Assets** under the version and choose the file for your system:

| Your system | File to download |
| --- | --- |
| Windows 10 and 11 (64-bit) | `Cliptera-<version>-windows-x64-setup.exe` |
| Ubuntu, Debian and Linux Mint | `cliptera_<version>_amd64.deb` |
| Fedora, Arch, openSUSE and other Linux | `cliptera-<version>-linux-x86_64.tar.gz` |

### Windows 10 and 11

1. Open the `Cliptera-<version>-windows-x64-setup.exe` you downloaded.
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
`~/Applications/cliptera` folder and the files
`~/.local/share/applications/cliptera.desktop` and
`~/.local/share/mime/packages/cliptera.xml`.

<details>
<summary><b>Check a download</b> (optional)</summary>
<br>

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

</details>

## How to use

1. **Choose a page** in the sidebar on the left: Clip, Download, Record, Vertical,
   Cuts & Subtitles, Speaker View or Edit.
2. **Open a video.** Paste a link into the box at the top and press **Open link**,
   or press **Open local file** to choose a video on your computer.
3. **Press the main button** at the bottom of the page, such as **Save clip**
   or **Start recording**.

Cliptera shows the progress and tells you when the file is saved. The message
has buttons to show the file in its folder or to open it in Edit.

Clips of files on your computer are saved next to the original, and online
videos go to your Downloads folder. To choose another folder, open
**Settings → General → Output location**. Press **F1** to see all keyboard
shortcuts.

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
- download its media tools and, when you first use them, the speech recognition
  for subtitles, what removes a webcam's background and Speaker View's models,
- check for a new version (you can turn this off).

Subtitles are made, backgrounds removed and speakers found on your computer. Your
videos and their sound are never uploaded, and nobody in them is recognized.

## System requirements

| | What you need |
| --- | --- |
| **Windows** | Windows 10 or 11, 64-bit |
| **Linux** | 64-bit Ubuntu 24.04, Linux Mint 22, Debian 13, Fedora 40 or newer, or another system with glibc 2.39 or later |
| **Internet** | The first time, to download the media tools, and for online videos |
| **Disk space** | About 1 GB for the media tools. Subtitles need up to 3 GB more, removing a webcam's background about 170 MB, Speaker View about 40 MB (130 MB without that) |
| **Graphics card** | For the most accurate subtitles: an NVIDIA card with 3 GB of memory or more (on Windows, a GTX 10 series card or newer). Without one, subtitles still work, but they are less accurate and take longer |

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
| [Speaker View](docs/speaker-view.md) | How it works, its models and their licences, how well it does, its limits |
| [Media tools](docs/automatic-tools.md) | What Cliptera downloads, from where, and how it works offline |
| [Development](docs/development.md) | Building from source, tests and publishing a release |
| [Architecture](docs/architecture.md) | How the code is organised |
| [Changelog](CHANGELOG.md) | What each version changed |
| [Security policy](SECURITY.md) | How to report a security problem |

## Build from source

You need [Rust](https://rustup.rs) 1.95 or newer. On Ubuntu or Debian, first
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
[mpv](https://mpv.io) to play them,
[whisper.cpp](https://github.com/ggml-org/whisper.cpp) to write subtitles, and
[Cutie](https://github.com/hkchengrex/Cutie),
[EdgeTAM](https://github.com/facebookresearch/EdgeTAM) and
[Robust Video Matting](https://github.com/PeterL1n/RobustVideoMatting) with
[ONNX Runtime](https://onnxruntime.ai) to remove a webcam's background. Speaker View
uses [LR-ASD](https://github.com/Junhua-Liao/LR-ASD),
[YuNet](https://github.com/opencv/opencv_zoo),
[pyannote](https://github.com/pyannote/pyannote-audio) and
[WeSpeaker](https://github.com/wenet-e2e/wespeaker).
Icons come from [Lucide](https://lucide.dev) and
[Simple Icons](https://simpleicons.org). Texts and subtitles use fonts from
[Google Fonts](https://fonts.google.com): Montserrat, Poppins, TikTok Sans,
Bebas Neue, Anton and Luckiest Guy for English, and Almarai, Cairo, Tajawal,
Changa, Lalezar, El Messiri, Aref Ruqaa, Amiri, Reem Kufi, Lemonada,
Baloo Bhaijaan 2 and Rakkas for Arabic.

## License

Cliptera is free software under the
[GNU General Public License, version 3 or later](LICENSE). The bundled fonts
(SIL Open Font License, and Apache 2.0 for Luckiest Guy) and icons keep their
own licenses; see [`assets/`](assets) and
[`assets/fonts`](assets/fonts/README.md). The Rust libraries Cliptera is built
with keep theirs too: `THIRD-PARTY-LICENSES.txt`, installed with Cliptera,
lists them all with the fonts' licenses. FFmpeg, yt-dlp, mpv, whisper.cpp and
ONNX Runtime are separate programs under their own licenses, and the models keep
theirs.
