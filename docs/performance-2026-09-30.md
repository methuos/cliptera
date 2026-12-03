# Performance measurements — 30 September 2026

Environment: cloud container, 4 vCPU (no GPU), Ubuntu 24.04, Xvfb, FFmpeg 6.1.1,
libmpv 0.37, `--release` builds. Baseline: `54c2ff2`. CPU percentages are for
one core (100% = one fully used core; more than 100% means several cores).
None of this was run on the target Arch/Hyprland/NVIDIA laptop.

| Scenario | Before | After |
| --- | --- | --- |
| Stop & Save of a 60 s 1080p30 H.264/AAC capture | 18.2 s wall, 60.9 CPU-s (libx264 re-encode) | 0.24 s wall, 0.37 CPU-s (remux, same codecs) |
| Preview of a 1080p60 H.264 file, 15 s window (real libmpv + frame sink) | 57.9% avg (3 runs) | 48.1% avg (3 runs), same 30 fps delivered |
| Idle window, 15 s | 0.2–0.4% | 0.2–0.3% |
| Launch to window (system tools) | 160–220 ms | 150–190 ms |
| Release build of the app crate after a source change (deps cached) | — | ~125–170 s |

Notes:

- `cargo run --release` compiles first (`lto = "thin"`, `codegen-units = 1`);
  that CPU belongs to rustc, not Cliptera. Build once, then launch
  `target/release/cliptera` directly.
- With managed tools, a due daily update previously ran `micromamba update`
  (package solve + downloads) before the window opened. It is now deferred
  to a detached, lowest-priority process after the app exits when a working
  runtime exists. This path was not timed here (no managed runtime installed).
- Remaining preview cost is software H.264 decoding. Hardware decoding stays
  off by default; `CLIPTERA_HWDEC=auto-copy-safe` opts in for local files only
  (untested on real GPUs here). Online/live media always decodes in software.
- The preview figure came from a temporary benchmark (not committed) that
  played the file through `MpvPlayer` with a null audio output and a frame
  sink making the same RGBA copy as the UI bridge.
