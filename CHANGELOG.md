# Changelog

All notable changes to Cliptera are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and Cliptera uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0] - 2026-12-23

A page whose picture follows who speaks in a podcast, an Edit with projects and a
timeline to work on with the mouse, webcams without their background, and clearer
names.

### Added

- **Speaker View: the picture follows who speaks.** A new page between Cuts &
  Subtitles and Edit (Ctrl+6). Add a conversation filmed with one camera, or with several that
  started at different times, and Cliptera lines them up, works out who speaks from
  the voice and the face together, and makes a video that shows them, framed for
  9:16, 4:5, 1:1 or 16:9. Where it isn't sure, it shows the whole scene instead of
  guessing and marks the part for you. Who is heard and who is only seen are listed
  apart, with how sure each match of a voice and a face is. Every shot says why it was
  chosen, and can be changed on the timeline, with undo. The first time, it downloads about 37 MB (60 MB if **Remove background**
  was never used); after that it all happens on your computer. See
  [how it works and how well it does](docs/speaker-view.md).
- **Only the streamer, without what is behind them.** On Vertical, **Remove
  background** over the video cuts the streamer out of the selected webcam, as
  if filmed before a green screen: a real person in a room, or a character
  drawn over the game. They stand on the gameplay, at the bottom of the frame.
  Each webcam has its own switch, off at first. The first time, Cliptera
  downloads about 100 MB; after that it all happens on your computer, and saving
  such a clip takes longer.
- **Open a file in Edit.** **Open file** in the empty preview, or Ctrl+O at any
  time, puts a video from your computer on the timeline and shows it.
- **Cut a part out of the video in Edit, and put it elsewhere.** Right-click the
  video, choose **Cut out a part of the video…** and draw a box round a webcam or anything else: that
  part comes on top of the video, to drag and resize, always in step with it,
  through cuts and changes of speed. **Remove background** leaves only the
  person in it, as on Vertical.
- **Save only that part.** **Save only this part** makes a video of it alone, in
  the size it has in the original and with the sound: as MP4, and without its
  background as a see-through MOV for video editors or on green as MP4.
- **Blur in Edit.** **Add blur** in the right-click menu blurs a part of the video, such as
  a face, for as long as you like. Drag it over what to hide and resize it by its
  corners; its panel sets how strong it is. The preview shows it as it is saved.
- **Projects in Edit.** Save an edit (Ctrl+S) and open it again another day, with
  everything as it was: clips, texts, blurs, what is on top, the hook, music, fonts
  and settings. The button with the project's name has **New project**, **Open project…**
  (Ctrl+Shift+O), **Recent projects**, **Save project** and **Save project as…**, and says whether it
  is saved. A double-click on a saved project opens it in Cliptera, on Windows and Linux.
  Your videos aren't copied: the project knows where they are, also when
  its folder is moved with them.
- **Unsaved work isn't lost.** Cliptera asks before a new project, another one or
  closing would lose it, and keeps a copy on the side while you work: after a crash
  the next start offers to restore it.
- **Missing files are found again.** A video that was moved is marked in Edit's
  media list; **Find** asks where it is now, and finds others beside it too.
- **Copy and paste in Edit.** Right-click a text, a blur or what is on top of the
  video to copy, paste, duplicate or delete it, or the picture to paste there.
  Ctrl+C and Ctrl+V do it too. The copy is as large and as long as the first.
  Clips are cut, copied and pasted too (Ctrl+X), with their speed and look.
- **A right-click menu for each clip in Edit,** with what editors use most:
  cut, copy, paste, duplicate and delete; split and trim at the playhead; move
  earlier or later; speed from 0.25× to 4×; filters; mute, fade in and out,
  rotate and mirror; reset; and **Colour, sound and more…** for its settings.
  A right-click selects what it is on first, so the menu is always about it.
- **A toolbar over Edit's timeline:** Select and Split (a click on a clip splits
  it there; V and B), trim to the playhead, Text, Blur, On top, Music and Hook,
  the selected clip's Effects, a **⋯** menu for the rest, and the timeline's
  zoom with a bar and Fit (+, − and 0).
- **A clip's effects have a row on Edit's timeline.** A block under the clip names
  them; a click shows them in the panel, and Delete, in its right-click menu or with
  Del, takes them off and leaves the clip.
- **Texts, blurs, what is on top and the hook's moments are timed with the mouse on
  Edit's timeline.** Each is a block with its own colour and name: drag it to move
  it, drag its left or right edge to trim it. While you drag, its times are shown over it
  and the preview shows the frame it starts or ends on. Esc puts it back, and
  each drag is one step of undo.
- **Snapping on Edit's timeline.** What is dragged stops at the playhead, at clips and
  at other blocks, with a line where it stops. The magnet on the toolbar, or N,
  switches it off; Shift passes it.
- **Edit's timeline is resized from its top,** and fits its tracks again with a
  double-click. Each row has its name at its start, and the ruler stays in view
  for moving the playhead.
- **Edit's settings panel shows what is selected.** A click on a clip, text,
  blur, what is on top or the music shows its settings, with fields to type an
  exact place, width and a clip's length, a clip's rotation and Mirror, and a
  text's words.
- **The picture under the pointer on the Clip range.** With a video from your
  computer or from a link (YouTube, Twitch, Kick, TikTok and the others), on Clip and
  Vertical, the frame at the pointer is shown over the track with its time, and follows the
  pointer. Dragging a handle or the mark, the preview shows where it is. For a link,
  Cliptera fetches a small copy of the video for this, or of a long stream only its
  outline; both are deleted when the video is closed. Live streams show the time alone,
  as before.
- **A video its site stops sending goes on.** When the links of an open online video run
  out or are refused, Cliptera looks them up again and goes on at the same place, with
  the clip you chose. It used to stand still at its end without a word.
- **Settings → About tells about the media tools:** when they were last checked, and
  that they update by themselves.

### Changed

- **9:16 is now called Vertical, and Convey is Cuts & Subtitles.** The pages are where
  they were and work as before; in Settings, too, they have their new names.
- **Buttons and titles are clearer,** in English and Arabic: **Open link** was Validate,
  **Save clip** was Start Clip, and **Cancel** was Stop / Cancel. The title of each page
  is its name in the sidebar.
- **Moments in a video from your computer are shown sooner.** A click on the
  Clip range moves the mark at once, and I and O take it from there; the picture no
  longer waits for the one of an earlier click, and the old one isn't shown again.
- **Edit's right-click menus** are on the video, on the empty timeline, and on
  each clip, text, blur, item on top, the music and the hook's moments, beside
  the toolbar. After a choice in any of them, the keys work at once again.
- **No row of tabs over the pages.** The sidebar is the way between them; in a
  narrow window, or with Ctrl+B, it is a strip of icons instead of hiding.
- **Ctrl+6 opens Speaker View and Ctrl+7 Edit**, in the order of the sidebar.
- **Texts in Edit are typed in their box on the video.** **Add text** puts a box in
  the middle of the picture, ready to type in, in several lines if you like; a
  click on a selected text changes its words. Its corners make it larger or
  smaller; the panel has its words, size and place too.
- **What is on top of the video is resized from its corners.** Selected, it has
  a handle at each corner, and the opposite corner stays put; its exact place
  and width can be typed in the panel, where Opacity stays.
- **The Hook row shows only while it is used.** **Hook** on Edit's toolbar opens it,
  and plays the hook once it has moments. A moment has **Delete** in its
  right-click menu, and the row has **Delete the hook**.
- **The hook's moments can be made longer or shorter** by their edges, in the hook and
  where they were picked. A moment dropped on the first half of another goes before
  it, however long either is.
- **Long texts in Edit break where the preview breaks them.** An exported text
  used to share its words evenly between its lines, other than what was shown.
- **Lighter again while a video plays.** The page is no longer laid out and drawn anew
  each time the playhead's time changes, frames reach the graphics card in a quicker way,
  and shrinking and blurring them for the preview costs less.
- **Saving a clip of an online video no longer takes the whole processor.** It was read
  and encoded on every core, whatever Settings said; now the graphics card does it
  where it can, as with other exports. 15 seconds of a 4K YouTube video cost the
  processor 184 seconds of work and now about 1, for a file as good and about as large.
- **Exports let your other programs go first,** so the computer stays quick meanwhile.

### Fixed

- **An update of the media tools that is cut off no longer leaves them broken.** Switch
  the computer off in the middle of one, and Cliptera finishes it by itself. Everything
  new is also downloaded before anything installed is touched.
- **Old downloads of the media tools are deleted** after a week. They were kept for good,
  and could take more than 1 GB.
- **YouTube videos go where they are sent in a fraction of a second.** Each click or drag
  took one to four seconds, as YouTube slows a player that asks for all of a video at once;
  it is now asked for a little at a time.
- **TikTok videos play in Cliptera again.** TikTok refused their preview, as the cookies
  their page gives weren't sent back.
- **A text selected on Edit's timeline is shown.** The playhead goes to where it plays,
  if it isn't there already; the same for a blur and what is on top. Its timing stays.
- **A text of several lines in a box is one box in the exported video,** as in the
  preview. It used to be a box for each line.
- **With Fill, the preview shows the same part of the picture as the export.** It was
  up to 1 % to the side.
- **"Saved" no longer covers Edit's preview.** What was saved, or went wrong, is said in
  the line over it.
- **Export stays in view in a narrow window.** Edit's top row used to end past the
  window's edge with both side panels open.
- **Edit's media list shows the whole name and length** of each file in a narrow list,
  too, and the playhead no longer hides the ruler's times.
- **Edit's preview looks more like the exported video.** The blurred background
  was about three times too blurred in it, and the lines of a text stood closer
  together than in the export. While the hook plays, the preview no longer
  shows the texts and fades that the exported hook leaves out.
- **Texts, blurs and what is on top start and end on the very frame the timeline
  shows** in the exported video, after a hook too. They could be a frame off.
- **Edit's preview stands on the frame the export has there.** Between two frames it
  used to show the next one.
- After several quick changes in Edit, the preview could stay at another moment
  than the playhead's.
- On a busy computer a preview could go on showing the place before a jump, or
  nothing after a video was opened, until it was played.
- A picture of the video on the page just left could be shown on the next page, and stay
  there.
- **A very short clip in Edit can't be made so fast that nothing is left of it.** Less than a
  frame long, it moved the texts after it off by a frame in the exported video.
- Warm, Cool and Vintage in Edit keep an HD video's right colours in the export with
  FFmpeg 6 too. Only those who use their system's own FFmpeg had it.
- With a system's own mpv 0.36 or older, a live stream opens without a false "Playback
  error" and is kept on disk again, not in memory.
- **The boxes in Edit's panel always show how the clip is.** After a click on **Mute**,
  **Mirror** and the others, a box kept its own tick through an undo, a move of the
  volume or the choice of another clip.
- **The end of a long video has its pictures and times on Edit's timeline** when it is seen
  closely. They stopped partway; only those in view are made now, which is lighter too.
- **More of Cliptera is in Arabic:** what is going on and what went wrong, notices on the
  desktop, the windows in which files are chosen, and what is wrong with a file name.
- **Recordings and clips say in plain words why they failed.** The tools' own words go to
  the log.
- **A name that is too long is refused while it is typed,** not when the clip is saved, as
  happened with long Arabic names; so are the few names Windows keeps for itself, such as
  con.
- **Ctrl+, opens Settings with an Arabic keyboard,** too.
- **A colour picked in Settings takes the place of one half typed.**
- **Screen readers can press Cliptera's buttons,** boxes and tabs.
- Linux: **Open video** lists files whose ending is in capitals, as cameras name them
  (`GX010042.MP4`).
- **Cliptera works for Windows users with an Arabic name,** or any with more than plain
  English letters, such as José. Its media tools could not be installed for them. Videos
  also go into a folder with an Arabic name, not into another one beside it.
- Windows: a download whose name has accents or Arabic letters is no longer reported as
  failed.
- On a slow or busy computer yt-dlp has more time to start before it counts as missing.
- Cliptera opens with a file whose name is damaged, and a tool that writes damaged text no
  longer ends a recording or an export.

## [0.3.3] - 2026-12-18

Clip any part of a live stream, and a lighter Cliptera while a video plays.

### Added

- **Clip any part of a live stream, from its start on, to the split second.**
  On Clip a live stream now has the Clip Range too, and it is the whole
  broadcast, not only what has played since the link was opened; it goes on
  with the stream. Drag it, press I and O, or type the start and the end to
  the millisecond, with digits alone; − and + move them by a tenth of a
  second, the picture there is shown, and the clip has exactly the frames
  chosen. It works with Twitch, Kick and YouTube; where a site keeps nothing of
  a live stream, the range is what has played since it was opened.
- The bar under a live picture on Clip and the arrow keys move through the
  whole broadcast, and **Go to live** returns to the newest picture.

### Changed

- **Clicking the Clip Range's track shows that moment**, with its time over the
  pointer and a mark where the picture is. It used to move the nearest
  handle, and the clip with it; the handles now move only when dragged.
- The Clip Range no longer has the Start here and End here buttons. The keys I
  and O still do that.
- On a live stream **Go to live** takes the place of the button that loaded the
  stream again: it goes straight to the newest picture.
- The minutes box also takes what came before the link was opened, where the
  site keeps it.
- **Lighter while a video plays.** The window draws only what changed, not all
  of it for every frame, frames are put into the same place on the graphics
  card again and again, and shrinking them for the preview costs half as much.
  The preview is also a little larger inside: 640×360 instead of 512×288.
  Edit's preview prepares its picture in a far lighter way too, most of all
  with the blurred background; exported videos are made as before.

## [0.3.2] - 2026-12-14

Cliptera opens at once while its media tools update, and faster every day.

### Changed

- **Cliptera opens faster.** Its loading screen stayed at least 1.5 seconds,
  and took no click or key until it had faded out. It now goes as soon as
  the media tools have been checked, often in a fraction of a second, and
  the window works while it fades out.
- **The daily update of the media tools is quicker.** It took about ten
  seconds even when there was nothing new, and on Windows it downloaded
  libmpv every day and FFmpeg nearly every day, about 120 MB. Most days it
  now finds nothing to do in a second or two: the packages are updated when
  a newer yt-dlp is out, and on Windows FFmpeg and libmpv are kept for 30
  days before a newer build is looked for. `--update-tools` still looks for
  everything.

### Fixed

- **Opening Cliptera while its media tools update.** The tools update at most
  once a day, after Cliptera closes. Cliptera opened again meanwhile showed
  no window until the update was done, about ten seconds or longer, as if it
  hadn't started. It now shows its loading screen at once, saying "Updating
  the media tools…", and opens as soon as they are ready.
- **Windows: the first setup's window stopped answering.** After it had set
  up the media tools, what was left of it stopped answering Windows until
  Cliptera closed, which could hold up signing out. It answers now.
- **Windows: FFmpeg comes from the new address of its builds.** BtbN's
  FFmpeg builds moved to `FFmpeg-Builds/FFmpeg-Builds`; Cliptera reached them
  only through GitHub's redirect.

## [0.3.1] - 2026-12-13

Downloads say when a site sends a video without sound.

### Fixed

- **Download: videos a site sends without sound say so.** Instagram sends
  some posts with no sound at all, only their picture; Cliptera saved them as
  silent videos and said only "Saved". Such a download now reads "Saved, but
  Instagram sends this video without sound", Clip and 9:16 show **No sound**
  among the video's details, and **Sound only** stops at once with why,
  instead of failing after the download.

## [0.3.0] - 2026-12-10

Videos, pictures and GIFs on top of Edit's video, three new subtitle styles,
three downloads at once, and videos that play on when their page is left.

### Added

- **Edit: videos, pictures and GIFs on top of the video.** Put a face cam or
  another video, a picture (PNG, JPG, WebP, BMP) or a GIF over the video with
  **On top**, from the media list, or by adding a picture while a video is on
  the timeline. They sit on rows above the clips, where they are moved and
  trimmed; on the preview they are dragged into place and resized by their
  corner. Each has a size, an opacity and, for a video with sound, a volume,
  with Centre and Fill. GIFs repeat, see-through parts stay see-through, and
  the export draws them as the preview shows them.
- **Convey: three new subtitle styles.** **Pop**: short lines, the word being
  said in colour and growing larger. **One word**: one large word at a time,
  each popping in as it is said. **Neon**: white letters glowing in the text
  colour chosen in Settings (pink when Automatic), each word lighting up as it
  is said. The Style choice now has two rows.
- **Three downloads at once.** Download has three link boxes, each with its
  own Download button: paste a link into each and press its button, or
  Download all. Each box shows its video's title, progress and its own
  Cancel; a saved video empties its box for the next link and is listed under
  Done with Show in folder. A live stream or a video already downloading in
  another box is refused, saying why.
- **Record: Watch the stream.** A switch beside the recording's choices plays
  the live stream on Record, before and while it is recorded. Off (as before),
  it uses less data and power; turning it off never stops the recording.

### Changed

- **A video left playing plays on.** Each page has its own player now. Leave a
  page while its video plays (Edit's preview too) and it goes on with the sound
  only: the picture is neither drawn nor decoded, which saves the work of
  showing it. Back on the page, the picture is where the sound is, without the
  video loading again or losing its place. Only one sound plays at a time:
  when another video starts, the one playing elsewhere pauses, and it plays on
  when its page is back. A video paused by hand stays paused.
- **Edit: the video's shape and quality are always at hand.** While a video is
  on the timeline, Shape, Clips of another shape and Quality stay at the top of
  the settings panel, above whatever is selected (they used to show only with
  nothing selected). The arrow beside Video folds them away. **Add video** is
  now **Add media**.
- **Clip and Record: the picture gets the room.** The column beside it keeps
  its width however long the video's title is (that is cut, ending in "…"),
  so on a wide window the space goes to the picture, not to empty space
  beside it.
- **No edges on the boxes.** 9:16's webcams, on the video and on the frame,
  and what is on top of Edit's video are shown without the coloured edges and
  corner marks round them; they are still moved by dragging and resized by a
  corner, where the pointer turns into arrows. On the video each webcam is a
  light tint of its colour with its number; on the frame, only its number.
- **No tagline under the name.** "Precision clip cutting for streams & VODs"
  is gone from the sidebar and the loading screen, in English and Arabic.

### Fixed

- **Titles written right to left** (Arabic) that are too long for their place
  end in "…" where they are cut, instead of running over the player beside
  them. The same goes for every line of the Arabic interface. Cliptera now
  uses Slint 1.19.1.
- **Record:** in a small window the card is as tall as the choices beside its
  picture, and the page scrolls to them; the recording's state was cut off.
- **Arabic:** why a link can't be opened or downloaded (not supported, private
  or removed, yt-dlp couldn't read it…) is said in Arabic too.
- **Settings:** opening a video there, or dropping one on the window, while a
  live clip was still being copied could close Cliptera; it now says to wait
  a moment. A video opened while Download is shown opens on Clip, as from
  Settings.

## [0.2.0] - 2026-12-09

Cliptera in Arabic, a hook for Edit's videos, six Arabic fonts, and text that
is easier to read everywhere.

### Added

- **Arabic:** the whole window in Arabic, chosen in Settings → General →
  Language, at once and without restarting, progress and messages included.
  The keyboard shortcuts are the same keys with an Arabic keyboard: S splits
  whether it writes S or س.
- **Edit: Hook.** Drag in the Hook row under the video across its best
  moments: each appears under its part, then dragged to the start of the row it
  plays first, as the video's intro, in the order the moments are dropped there,
  with a white flash between them. The video follows untouched, its texts and
  music with it. No menu: it is all done on the row.
- **Edit:** the media and settings panels beside the preview close and open
  again, to give the preview more room, and the preview goes full screen
  (F, or double-click it; Esc leaves).
- **Arabic fonts:** Aref Ruqaa, Amiri, Reem Kufi, Lemonada, Baloo Bhaijaan 2
  and Rakkas, for Edit's texts and Convey's subtitles.
- **Convey:** subtitles in any colour, chosen in Settings → Convey like Edit's
  texts' in Settings → Edit; in Karaoke the word being said still stands out.

### Changed

- **Easier to read.** No text in the window is smaller than 12 pixels any
  more: the timeline's times and names, the hook's moments, badges, hints and
  labels were 9 to 11. Everything else is a step larger too, in the sizes of
  the window's own buttons and fields. The faint hints of the Light and Dark
  themes are clearer against what is behind them, white text on coloured
  buttons and badges stands out, and sentences that used to be cut off with
  "…" (Record's state, Settings' sections) are shown whole.
- **Clip:** what is known of the video opened beside the player (its size,
  length, sound and file size) takes a second line where it used to be cut
  off, and the choice of how it is cut puts its label above it where the
  column is narrow. A live stream's quality and 9:16 choices are one under
  the other: side by side they went past the card.
- The players of Clip, Record and 9:16 are much larger and grow with the
  window: the page's title and link box share one row, the Clip Range is two
  short rows, the player's controls sit under the picture, and the output file
  name (Clip) and the recording's options (Record) beside it.

### Fixed

- **Convey:** setting up subtitles again after cancelling the download no
  longer fails every time with "Tool setup exited with exit status: 1": what
  was downloaded is finished, or set up again if it can't be. Cancelling while
  the graphics card is checked stops at once, and a new setup waits for a
  cancelled one to put its things away.
- **Edit:** a click on the timeline right after an edit moves the preview
  there. It used to be lost while the changed timeline was still loading.
- **Convey on Windows:** subtitles are written when the Windows user's folder
  is named in Arabic, or in other letters that Windows' older programs can't
  read; the speech recognition used to find neither its model nor the sound.
- The third-party licenses that come with Cliptera include the license of its
  icons (Lucide), as that license asks.
- **9:16:** in a small box a webcam's name no longer runs under its number.

### Security

- serde_json, which reads what video sites and GitHub send to Cliptera, is
  updated past three security problems (RUSTSEC-2026-0649, RUSTSEC-2026-0650
  and RUSTSEC-2026-0659).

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

[Unreleased]: https://github.com/methuos/cliptera/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/methuos/cliptera/compare/v0.3.3...v0.4.0
[0.3.3]: https://github.com/methuos/cliptera/compare/v0.3.2...v0.3.3
[0.3.2]: https://github.com/methuos/cliptera/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/methuos/cliptera/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/methuos/cliptera/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/methuos/cliptera/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/methuos/cliptera/releases/tag/v0.1.0
