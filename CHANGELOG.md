# Changelog

All notable changes to Cliptera are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and Cliptera uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-05

The first release of Cliptera, for Windows 10 and 11 (64-bit) and Linux.

### Added

- **Clip:** save part of a video or a live stream. Mark a start and an end,
  or, on a live stream, keep the last few minutes while it is still live.
- **Download:** save a whole video, or only its sound, in the quality you
  choose.
- **Record:** record a live stream. Cliptera reconnects and keeps recording
  when the stream or the internet drops, and a recording cut short by a crash
  or a power cut is saved the next time it starts.
- **9:16:** vertical videos for TikTok, YouTube Shorts and Instagram Reels:
  up to four of the streamer's webcams and the game, each a box placed and
  sized anywhere on the frame, snapping to its edges and to each other, with
  sharp or rounded corners.
- **Convey:** remove silent pauses or split a long video into parts, and burn
  in subtitles made on your computer: a song's lyrics, pasted and timed to the
  voice, or what is said in a podcast, in Arabic or English, the language
  found part by part. Every subtitle line can be corrected before the video is
  saved.
- **Edit:** trim and join clips, add text (Arabic too) and music, and export
  in 16:9, 9:16, 1:1 or 4:5.
- **Fonts of reels:** six English and six Arabic fonts popular on reels and
  clips are built in, for Edit's texts and Convey's subtitles, each chosen in
  Settings, with the colour of new texts and the subtitles' background (none,
  dark or light).
- **Settings** has a section for each page with choices of its own (9:16,
  Edit, Convey) beside General, Appearance and About, each showing its choices
  as they are made.
- Links from YouTube, Twitch, Kick, TikTok, Instagram, Facebook and many other
  sites, and video files on your computer.
- Several jobs at once: a recording, clips, downloads and exports keep going
  while you work on another page.
- Sets itself up: FFmpeg, yt-dlp and the mpv player are downloaded on first
  start, and kept up to date.
- Video is decoded and exported on the graphics card where it can (NVIDIA,
  Intel and AMD), which leaves the processor mostly free; an export the card
  fails is made again on the processor by itself. Settings has a switch for
  each.
- The most accurate subtitles run on NVIDIA graphics cards, on Windows and
  Linux.
- Updates itself from inside the app, on Windows and Linux, and checks every
  download against the SHA-256 that GitHub publishes for it.
- Private: no account, no ads, and nothing about you is collected.
- Every start is clean: nothing from last time is left open or left behind
  on disk; only Settings are kept.
- A loading screen while the media tools are checked, Light, Dark and four
  colour themes, and keyboard shortcuts for every page (F1 lists them).
- A Windows installer for the current user (no administrator rights needed),
  a `.deb` for Ubuntu, Debian and Linux Mint, and a `.tar.gz` for other Linux
  systems.

[Unreleased]: https://github.com/methuos/cliptera/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/methuos/cliptera/releases/tag/v0.1.0
