# Debug audit — 29 September 2026 (Asia/Baghdad)

Baseline: `3bf6473d9fa2a8c1e515287a67f4a96c9915e69e` (earlier repository).
The local source files were compared with GitHub's
blob hashes before making changes. The baseline's Linux CI run succeeded.

## Confirmed defects corrected

- Local render cancellation now invalidates the job immediately. A queued
  completion cannot change a cancelled job back to Finished, and stale render
  messages cannot change a later job's state.
- Live recovery also handles EOF. Previously, an ended live playback clock
  could never reach the recovery path. Pauses and active exports still inhibit
  recovery; the three-attempt budget survives automatic reconnects.
- HTTP(S) source URLs left in legacy tool-path settings are ignored at load,
  allowing normal PATH discovery. Other preferences and valid custom paths
  remain intact. The removed tools dialog has not been restored.
- Concurrent settings saves use separate temporary files before atomic
  publication, preventing two app instances from sharing the same `.tmp` file.
- mpv diagnostic bursts are limited to five messages per second plus a
  suppression summary. Playback failure events still arrive independently.
  Local FFmpeg renders retain the last 30 diagnostic lines instead of an
  ever-growing list.

## Local verification

Environment: Ubuntu 24.04, Rust 1.95.0, FFmpeg/ffprobe 6.1.1, yt-dlp
2026.08.19, libmpv 0.37.0. Media tool tests were required, not silently skipped.

| Check | Result |
| --- | --- |
| `cargo fmt --check` | Passed |
| `cargo clippy --locked --all-targets -- -D warnings` | Passed |
| `cargo test --locked` | 200 passed, 0 failed |
| Unit tests | 181, including a real libmpv playback test |
| FFmpeg/yt-dlp export integration | 6 |
| ffprobe integration | 7 |
| UI interaction and software-rendered layout | 2 |
| yt-dlp inspection integration | 4 |
| `git diff --check` | Passed |

The new real-mpv test creates an H.264/AAC fixture, observes actual playback
progress and cache ranges, checks that rendered frames change, saves and
decodes a cache excerpt, seeks while paused, and shuts down the player.
It uses a null audio output so it can run on CI without audio hardware.
`CLIPTERA_REQUIRE_MPV=1` makes unavailable mpv a test failure in Linux CI.

Existing export tests cover loopback HTTP download and VOD clipping with real
yt-dlp, 1080×1920 Studio output with audio, graceful FFmpeg stop, cancellation
cleanup, invalid input, and preserving existing output files. UI tests cover
URL input, selection/crop dragging, stop/cancel callbacks and Studio layout at
1100×660, 1280×760 and 1920×1080.

Linux CI now additionally requires Clippy and the real mpv test before the
release build and packaging steps. Check the workflow associated with this
report's commit for its release-build and artifact results.

## Remaining validation limits

- This is not a guarantee that the app has no defects. Long live sessions,
  Twitch ad/discontinuity transitions, account/region restrictions and network
  reconnection on the user's connection have not been reproduced end to end.
- The real-mpv test checks decoding and the render API; it does not establish
  audible output through the user's PipeWire devices.
- Arch Linux/Hyprland/NVIDIA, Windows and macOS were not run in this environment.
- mpv cache cuts and stream-copy cuts remain keyframe dependent. The existing
  duration tolerance is not proof of frame-accurate content boundaries.
- Output publication requires a filesystem supporting hard links; unsupported
  destinations report an error. Power-loss durability and very long recording
  soak tests are outside this run.

On the target desktop, the remaining smoke check is a live session with sound,
a saved ordinary clip and Studio clip, a Stop & Save recording, and a cancelled
export. Check the resulting files in a separate player and confirm no overwrite.

## Automatic tools follow-up

The managed-runtime implementation was exercised locally on Ubuntu 24.04 with
conda-forge FFmpeg/ffprobe 9.0.2, yt-dlp 2026.08.19 and libmpv 0.41.0:

- 205 tests passed (186 unit and 19 integration), with all media tools required.
- Formatting, Clippy with warnings denied, and the development build passed.
- A fresh environment was provisioned, an explicit update completed, and
  offline reuse succeeded both before and after the daily check became due.
  Explicit forced updates correctly failed with the network unavailable.
- A loader conflict with an already-loaded system fontconfig was corrected by
  launching the GUI with managed library paths set before process startup.
- A native crash after player teardown was eliminated by retaining the loaded
  libmpv mapping for the process lifetime, so dependency thread-local cleanup
  cannot call unloaded code. Player handles and render contexts are still freed.

The native GitHub Actions matrix performs independent Windows/macOS/Linux
checks; consult the run for the exact commit for their results. Local results
above do not certify Windows/macOS desktop operation or audible output.
