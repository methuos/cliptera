# Automatic media tools

Cliptera prepares FFmpeg (including ffprobe), yt-dlp and libmpv automatically
before opening the main window. The first run needs internet access and can
take several minutes; allow 1–2 GB of disk space including the package cache. A small
window is shown meanwhile, with **Cancel**; if setup fails it says why and offers to
try again or to continue without. Details are written to the startup terminal/log. These packages are downloaded, not embedded in the
Cliptera executable. No administrator password or system-wide upgrade is used.
The Windows installer (`packaging/windows`) runs this setup
(`cliptera.exe --prepare-tools`) during the installation, so the first start
is ready at once.

## Platforms

| Native application target | Managed packages |
| --- | --- |
| Linux x86_64 / aarch64 | conda-forge FFmpeg GPL build, yt-dlp, mpv/libmpv |
| Windows x86_64 | yt-dlp, 7zip and the Vulkan loader (needed by libmpv) from conda-forge; FFmpeg-Builds (formerly BtbN) FFmpeg GPL shared build; shinchiro libmpv development archive |

Windows ARM64 and 32-bit targets do not yet have automatic provisioning.
Native GUI/system library requirements still apply. The cross-platform CI
workflow builds each native application, provisions an empty tools folder,
runs real media/player tests, and checks reuse without network access. See
its result for the commit you are using; code coverage is not desktop QA.

## Sources and integrity

The installer downloads micromamba from the official
`mamba-org/micromamba-releases` GitHub release API. Micromamba resolves the
media packages exclusively from conda-forge, with its package integrity checks.
The Windows shared library comes from `shinchiro/mpv-winbuild-cmake`, linked
by mpv.io's installation page; player-only Windows archives omit libmpv.
Windows FFmpeg comes from `FFmpeg-Builds/FFmpeg-Builds`, which was
`BtbN/FFmpeg-Builds` (the newest release-branch `win64-gpl-shared` build),
linked by ffmpeg.org: conda-forge's Windows FFmpeg is built without libass,
which subtitles, Edit texts and Studio names need. Every installation checks
that FFmpeg has the `ass` filter.
Bootstrap/release downloads must match the release asset's SHA-256 digest.
Release lookups use GitHub's API, which allows 60 anonymous requests an hour
per address; when `CLIPTERA_GITHUB_TOKEN` is set (CI does), it is sent to
`api.github.com` only, to use the token's allowance instead.
HTTPS certificate verification remains enabled and uses the OS trust store.
Package/archive license files are retained in the installed runtime.

## Updates and offline use

- The first installation (or repairing a broken runtime) happens before the
  window opens, because Cliptera cannot work without it.
- Routine checks for newer packages happen at most once every 24 hours and no
  longer delay startup: when a working runtime exists, the due check is
  deferred and runs after Cliptera closes, as a detached lowest-priority
  process (`cliptera --background-tool-update`, log in
  `tools/background-update.log`). It skips itself if another instance is
  running. There is no system service.
- Most days that check finds nothing to do and takes a second or two. It
  asks conda-forge for its newest yt-dlp, the tool that has to keep up with
  the sites, and updates the conda-forge packages (FFmpeg and mpv on Linux
  too) only when there is a newer one. The Windows builds of FFmpeg and
  libmpv, about 90 and 30 MB, come out nearly every day: the one installed
  is kept for 30 days before a newer one is looked for, and downloaded only
  if it differs. `--update-tools` looks for everything at once.
- Cliptera opened while that update runs can't start with the tools until it
  ends: it shows its loading screen at once, saying the media tools are being
  updated, and opens as soon as they are ready.
- "Latest" means the newest compatible version published by the selected
  source. conda-forge can lag upstream; Windows FFmpeg and libmpv use rolling
  builds.
  Internet availability, upstream packaging and API compatibility still matter.
- A process lock prevents updates while another managed Cliptera instance
  holds the runtime. The next eligible startup checks again.
- A first setup that was interrupted is continued the next time, or started over
  if that fails.
- If an update check cannot reach the network, an existing runtime is reused.
  First-time setup cannot succeed offline. If setup fails without a usable
  managed runtime, normal application startup tries existing system tools and
  reports the problem; explicit setup commands fail with an error.
- Existing custom executable paths in settings continue to take precedence.

To install/check tools without opening the UI:

```sh
cliptera --prepare-tools
```

To force a check immediately (close other Cliptera instances first):

```sh
cliptera --update-tools
```

## Speech recognition for subtitles

Convey's subtitles are not part of this setup: they are installed only when the
user presses **Set up subtitles**, into `tools/speech/`. On x86_64 with an
NVIDIA driver 525 or newer and a card of 3 GB or more (Maxwell or newer on Linux;
Pascal or newer on Windows, which is what that build is made for), that is
whisper.cpp 1.9.3 built for CUDA 12.9 from conda-forge
(`whisper.cpp=1.9.3=h45f7d0b_0` on Linux, about 800 MB;
`whisper.cpp=1.9.3=h4d4711a_0` on Windows, about 740 MB) in `speech/env-card`,
the large-v3 model and a base model that tells languages apart, both checksummed
and fetched from commits pinned on Hugging Face (downloads go on where they
stopped). The card is found through `/proc/driver/nvidia/version` on Linux and
`nvidia-smi.exe` in `System32` on Windows.
A short test on the card follows. If the card can't be used for good, the setup
says so once (`speech/without-card`, until another driver comes) and installs
the portable build for processors with the small model instead (`speech/env`).

Tools are stored under the per-user Cliptera data folder in `tools/`.
`CLIPTERA_TOOLS_DIR` selects a different private runtime location, useful in CI.
For distribution packages or troubleshooting, `CLIPTERA_SYSTEM_TOOLS=1`
disables automatic provisioning and uses normal PATH/custom settings instead.
Do not delete or move a managed environment while Cliptera is running.
