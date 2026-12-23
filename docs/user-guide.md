# Cliptera user guide

Everything Cliptera does, page by page. To download and install Cliptera, see
the [README](../README.md#install).

## Contents

- [Honest by design](#honest-by-design)
- [Pages and settings](#pages-and-settings)
- [Saving, cancelling and working side by side](#saving-cancelling-and-working-side-by-side)
- [The window and shortcuts](#the-window-and-shortcuts)
- [Vertical](#vertical)
- [Edit](#edit)
- [Cuts & Subtitles](#cuts--subtitles)
- [Speaker View](#speaker-view)
- [Settings](#settings)
- [Themes](#themes)
- [Where Cliptera keeps its files](#where-cliptera-keeps-its-files)
- [Linux desktop](#linux-desktop)
- [Known limitations](#known-limitations)

## Honest by design

Nothing is faked. Controls without a backend are disabled or clearly marked,
the loading screen's bar never runs ahead of the real checks, and values a tool
doesn't report are shown as unavailable, never guessed. Opening a link never invents
details: it either shows what yt-dlp reported or the real error.

## Pages and settings

| Setting | Applies to |
| --- | --- |
| Quality | Online preview, VOD clips, downloads and recording |
| Audio only | Download and Record |
| Vertical | Download, Record and live Clip; the page Vertical always makes 9:16 |
| Watch the stream | Record: plays the live stream there; off, it uses less data and power |
| Cut | Clips of local files: Auto (copies where that is exact, else encodes), Fast copy, Accurate |

Each of these is on the page it applies to, and lasts until Cliptera closes.
**Settings** (at the bottom of the sidebar, or Ctrl+,) holds what applies
everywhere (the output location, decoding and encoding on the graphics card, the
theme and the update check) and a section of its own for Vertical, Edit and
Cuts & Subtitles: see [Settings](#settings). Only these are kept between starts.

- **Every start is clean.** Cliptera opens as new: no video or link from last
  time, an empty Edit (open a [project](#projects) to go on), the pages' choices and
  the window as they first were.
  What a session used (Edit's links to its files, the cache of online videos,
  scratch folders) is removed when Cliptera closes, and what a crash left is
  removed at the next start. A recording that was cut short is still saved to
  the output folder first. With two Cliptera windows open, the one that closes
  last clears.
- **Graphics card.** Videos are decoded on the graphics card where it can
  (NVIDIA, Intel, AMD; on Windows any card with Direct3D 11), which leaves the
  processor mostly free: decoding a 1080p60 stream takes about a tenth of a
  core instead of most of one. Where the card can't (no such card, or a codec
  it doesn't know, like AV1 on older cards), the processor decodes, as it does
  with **Decode video on the graphics card** switched off in Settings. If
  Cliptera ever stops unexpectedly while the card decodes, the next start
  switches to the processor and says so. A shutdown or a power cut doesn't
  count.
- **Exports on the graphics card.** Clips, vertical videos, and what Cuts &
  Subtitles, Speaker View and Edit save are encoded on the graphics card too where it works (NVIDIA NVENC;
  on Windows Intel Quick Sync and AMD AMF, on Linux VA-API for Intel and AMD),
  which is several times faster and leaves the processor free. The quality is
  about the same as the processor's; files can be somewhat larger. The first
  export of a session tries the card with a one-second test video. If the card
  fails an export, the processor makes it again by itself, and keeps doing the
  exports until Cliptera closes. **Encode video on the graphics card** in
  Settings switches it off. A clip of a YouTube video is also read on the card (NVIDIA,
  and Intel or AMD on Linux), so the processor has next to nothing to do, in 4K too.
  A WebM clip is always encoded on the processor. Whatever does the work, exports
  let your other programs go first. Every export keeps the frame rate of its source.

## Saving, cancelling and working side by side

- **Side by side.** Clips, downloads, a recording, Cuts & Subtitles, Speaker View
  and Edit's export each keep the source and settings they started with. Switching pages, opening
  another video or starting something else never stops them; a dot marks the
  pages that are busy. Closing the window asks first when something is running,
  and can save the recording before it closes.
- **No sleep while working.** While something runs, Cliptera asks the desktop
  not to put the computer to sleep by itself: a recording or download would break
  off, and a graphics card loses what it was working on. GNOME is asked the way a
  file copy asks (`gnome-session-inhibit`), other Linux desktops through
  `systemd-inhibit`, Windows through `SetThreadExecutionState`. If the computer sleeps anyway, a
  recording reconnects afterwards and subtitles start the part they were on again.
- **Record:** **Start recording** copies a single HTTP(S) live stream selected by
  yt-dlp straight to disk (no decoding) while it plays. When the stream or the
  network drops it reconnects for up to ten minutes and goes on. **Stop and save**
  joins what was captured into an MP4 without re-encoding (seconds, not minutes);
  only vertical output or non-AAC audio-only output is encoded. **Cancel recording**
  asks before it deletes the footage. After a crash, a power cut or a failure the
  footage stays on disk and is saved the next time Cliptera starts. **Watch the
  stream** plays it on Record as well, before and while it is recorded; it is off
  until it is turned on, and turning it off stops only the picture, never the
  recording.
- **Download** is for finished videos, up to three at once: the page has three
  link boxes, each with its own **Download** button. Paste a link into a box
  (or press its paste button) and press its Download, or Enter; **Download
  all** at the bottom starts every box that has a link. The box checks the
  link, then shows the video's title and how far it is, with a **Cancel** that
  stops only it (its link stays, to start again). A saved video empties its
  box for the next link and is listed under **Done** with **Show in folder**
  until Cliptera closes (**Clear list** takes them off); one that failed keeps
  its link and says why. A live stream is refused with a message pointing to
  Record, and the same video isn't downloaded in two boxes at once. Quality,
  Audio only and Vertical apply to each download as it starts.
- **Live Clip:** on Clip, a live stream's Clip range is the whole broadcast,
  from its start to now, whenever the link was opened, and it grows with the
  stream. Twitch, Kick and YouTube keep a stream while it is live; the start
  is found within seconds. Click the track to see any moment, use the bar under
  the picture or the arrow keys, or type a time of the broadcast
  and press Enter: the picture there is shown. Only digits are typed; the
  colons and the point are already there (`010203250` is 01:02:03.250). **−** and **+** move the start or the end by a tenth of a second.
  Without an end the clip goes up to now. **Save clip** saves exactly that
  part, from its first frame to its last; **Go to live** shows the newest
  picture, without loading the stream again unless an earlier part is shown. A
  part that has only just happened is saved as soon as the site keeps it, some
  seconds later. Where the site keeps nothing (TikTok, Instagram,
  Facebook, a Twitch channel that saves no past broadcasts), or where it drops
  the oldest part of a very long stream, the range says so and begins with what
  there is: at worst, when the link was opened.
- **The last minutes, and Vertical:** type how many minutes to keep in the box and
  press Enter (`1` is the last minute up to what
  is playing; `2.5`, `90s` and `1:30` work too) and it is saved at once. Any
  length is taken: online media is kept on disk while it plays, in
  `~/.cache/cliptera/live` (or `CLIPTERA_CACHE_DIR`), from when the stream began
  playing without a break, up to about twenty hours; what is older comes from
  the broadcast, where the site keeps it. The
  file grows with the stream (about 3.5 GB an hour at 1080p60) and is deleted
  when the stream is closed or reloaded; with less than 8 GB free, a few
  minutes are kept in memory instead. Asked for more than there is, Cliptera
  saves what there is and says how long it was. Gaps are never bridged.
  Vertical saves the webcams and the gameplay as they are arranged, at 1080×1920.
  The cache is copied from keyframe to keyframe; vertical clips are cut
  from that copy to the exact selection. Clips saved without re-encoding keep the
  extra seconds around it.
- Downloads, clips of online videos and Vertical display progress reported by the tools
  and name the connecting, processing and verifying phases. An unknown total is
  shown as a phase without an invented percentage. Vertical has **Cancel export**.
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

## The window and shortcuts

```
┌─────────────────────┬──────────────────────────────────────────────────────────────┐
│ Cliptera          < │ Clip  [ https://…          ] [Paste] [Open link] [Open file] │
│                     │ YouTube · Ready                                              │
│ Clip                │ ┌─────── preview ───────┐  Title of the video                │
│ Download            │ │                       │  its length, size and sound        │
│ Record  (dot: busy) │ │                       │                                    │
│ Vertical            │ │                       │  File name [ my_clip.mp4 ]         │
│ Cuts & Subtitles    │ └───────────────────────┘                                    │
│ Speaker View        │ ▶ 0:05 / 0:12 ────●──────────── volume                       │
│ Edit                │ Clip range                     [Play clip]  0:03.000         │
│                     │ START 00:00:02 ───●═══════════●─── 00:00:05 END              │
│ Settings            ├──────────────────────────────────────────────────────────────┤
│ Status: ready       │ [Save clip] [Cancel]           Saved my_clip.mp4 [Show]      │
└─────────────────────┴──────────────────────────────────────────────────────────────┘
  On a live stream START and END are fields to type in, with − and +, and
  "Clip the last [ 1 ] minutes" is under them.
```

- **Starting.** Cliptera opens on a loading screen while it checks the media
  tools it works with, and it goes as soon as they have answered, often in a
  fraction of a second; the window works while it fades out. A tool that
  doesn't answer within 15 seconds is left to finish behind the open window,
  and the status at the bottom of the sidebar says how it went.
  Opened while its media tools are being updated (at most once a day, after
  Cliptera closes), it shows the loading screen at once, saying so, and opens
  as soon as they are ready.

- **Pages.** The sidebar on the left switches between the pages, and so do
  Ctrl+1…7. Its button beside the name, or Ctrl+B, narrows it to a strip of icons
  (each named when the pointer rests on it) and widens it again.
- **Clip range** is the main control, two short rows under the picture:
  **Play clip** and the clip's length, then the track between START and END, each
  shown to the millisecond. Click the track to see that moment: the time under
  the pointer is shown, and a mark is where the picture is. That never changes
  the clip; drag a handle, or press I or O to move the start or the
  end to the mark. A video, from your computer or from a link, also shows its
  picture under the pointer, over the track, and in the preview while a handle or
  the mark is dragged. For a link Cliptera fetches a small copy of the video first
  (up to about 130 MB, usually far less), so the pictures get quicker a few
  seconds after it opens; the copy is deleted when the video is closed. After a
  drag the small picture stays until the full one has come from the site. Live
  streams show the time alone. If the site stops sending a video, Cliptera looks
  it up again and goes on where it was. A live stream's
  Clip range is its broadcast so far; on Vertical a live stream has none.
- **Each page has its own source.** A file or link opened on Clip, Record, Vertical
  or Cuts & Subtitles, or a file on Speaker View, stays on that page and is not
  shown on the others; it is there, where it was left, when its page is shown again. Download and Settings show no
  video: a file opened there (Ctrl+O, or dropped on the window) opens on Clip.
  Edit gets every video saved anywhere. A link that is still being checked is
  checked again when its page is back.
- **Left playing, a video plays on.** Each page has its own player. A page left
  while its video plays (Edit's preview too) goes on playing it with the sound
  only: its picture is neither drawn nor decoded (a live stream's still is, so
  its recent footage can be clipped), which saves the work of showing it. Back
  on the page, the picture is where the sound is: nothing is loaded again and
  no time is lost. Only one sound plays at a time: when another video starts,
  the one playing elsewhere pauses, and it plays on when its page is back. A
  video paused by hand stays paused.
- **Open again.** Without a source, a page that opens links lists the links opened
  since Cliptera started (not files from this computer). **Clear list** forgets
  them.
- **Action bar.** A page's buttons, its progress and its last result stay in view at
  the bottom of the page, however small the window is.
- **Preview slot.** On Clip, Record and Vertical the page's title and its link
  box share one row, so the picture below has the height. The source card has
  the picture on its left; on Clip and Record it takes the height that is left
  and all of the width but a column beside it, with the source's details and
  what the page asks for: the output file name on Clip, the quality, Audio only,
  Vertical and the recording's state on Record. That column keeps its width
  (a long title is cut, ending in "…"); on a wide window the picture gets the
  rest. A local file plays there:
  libmpv renders in software into Cliptera's own window (no separate mpv
  window), and the controls under the picture play/pause (or click the video),
  seek, mute and set the volume. Position always comes from mpv. It never shows a fake frame.
- **Layout.** The window resizes down to 480×360, so it can be tiled to half or
  a quarter of the screen. Below 1100 px wide the sidebar starts as a strip of icons; pages
  scroll when they don't fit.
- **Shortcuts.** F1 lists them. Ctrl+1…7 switch pages (6 is Speaker View, 7 is
  Edit), Ctrl+, opens Settings and Esc goes back from it, Ctrl+O opens or adds a video (from Settings, on Clip),
  Ctrl+B narrows or widens the sidebar, F11 is full screen. Wherever a video plays (every
  page but Speaker View and Edit, which have keys of their own): Space plays or
  pauses, the arrows seek 5 s (with Shift 1 s), M mutes. On Clip and Vertical, where
  there is a Clip range (on Vertical not for a live stream), I starts the clip
  here, O ends it here and P plays it. The letters are keys: with an Arabic keyboard
  layout the same keys work (I where it writes ه, Ctrl+Z where it writes ئ).
  Moving the window left or right uses the
  desktop's own shortcut (Super+Left / Super+Right on GNOME, Win+Left /
  Win+Right on Windows); Wayland does not let apps position themselves.

## Vertical

Makes a vertical 9:16 video (1080×1920) of the stream, online video or file open
on the page; it does not capture the user's webcam or desktop. It has three
steps.

1. **Pick the webcams.** Up to four: each has a chip with its number and colour
   above the video. **Add webcam** adds one beside the last; the × on a chip
   takes one away. On the video, drag inside a box to move it, drag a corner of
   the selected one to resize it, and drag where there is no box to draw the
   selected webcam anew. A click on a box only selects it. **Adjust** opens a
   frozen full-resolution picture of the selected webcam with zoom,
   single-pixel arrow keys (Shift moves 10) and **Snap to edges**, which pulls
   each side onto the closest clear straight border.
2. **Arrange the clip.** The frame beside the video shows the clip as it will
   be saved: the gameplay and every webcam, each a box that can be moved
   anywhere and resized by its corners. No edges are drawn round them, only
   each webcam's number: the pointer turns into arrows over a corner. A webcam keeps its picture's shape; the
   gameplay fills its box and is cut at the sides or top as needed. Edges snap
   to the frame's edges and middle and to the other boxes, and a pink line
   shows the one they snapped to; a label gives the box's size in pixels of the
   clip. Later webcams are drawn over earlier ones, and what no box covers is
   black. **Split** puts the webcams side by side across the top with the
   gameplay below them (how it starts); **Overlay** fills the frame with the
   gameplay and puts the webcams small across its top. Until a box is moved by
   hand, adding or changing a webcam lays them out again that way. Webcams have
   sharp or rounded corners: **Settings → Vertical**, or the gear beside the
   layouts. **Remove background**, over the video, leaves only the streamer in
   the selected webcam, standing on the gameplay; see below.
3. **Choose the range.** Of a live stream, step the range box (15s, 30s, 1m,
   2m or 3m) and save the latest footage of that length; of a video, choose any
   part of it on the Clip range.

**Remove background.** It cuts out a person in a room, and a character drawn over
the game. The first time, Cliptera downloads about 100 MB, with its progress in
the bar at the bottom; a clip can be saved once that is done, and pressing the
button again stops it. Until the layout is arranged by hand, the gameplay then
fills the frame and the streamer stands at its bottom. Draw the webcam's box
round the whole streamer, a hat included, with a little room on every side. The
frame shows them moving as the video plays; when they turn round suddenly they
stand still for a moment, until they are found again, and the saved clip is more
exact. Something held close, such as a microphone, may stay. Where
nobody is found in a clip, the background stays, and Cliptera says so when it is
saved. All of it happens on the processor of your computer; saving takes longer,
for each webcam about
three times the clip's length.

The layout is used again until Cliptera closes. The clip keeps the stream's
audio and frame rate. Live previews also provide a reconnect button that reloads
the current live edge. If the live playback clock stops changing for 30 seconds
while playing, Cliptera automatically reconnects (three times at most, counted
anew once it has played for a minute; after that the preview says so and offers
to try again). Automatic recovery waits while paused or exporting. Reconnecting
clears the old cache and selection; select a new range after playback resumes.
This handles a stalled preview but cannot repair corrupt packets supplied by a
stream.

## Edit

A small editor. Every video saved in Cliptera (clips, downloads, recordings,
vertical videos and what Cuts & Subtitles makes) appears in its media list by itself; **Open file**
in the empty preview (or Ctrl+O at any time) puts a video from your computer on the timeline, after
what is there, and shows it; **Add media** and dropping files add others: videos, and pictures (PNG, JPG, WebP, BMP) and GIFs to put on
top of the video. Nothing is moved or changed: edits are rendered to a new file,
next to the first clip or in Output Location. To go on another day, save it as
a [project](#projects).

- Split, trim, reorder, duplicate, undo; speed, volume, filters, colours, fades,
  rotate and flip; text boxes (Arabic too) typed in on the video; blurs; music
  under it.
- **The layout.** The media list on the left, the preview in the middle, the
  settings panel on the right, and under them the toolbar and the timeline.
  Drag the grip over the toolbar up or down to make the timeline taller or
  shorter (the preview keeps its room); double-click it and the timeline is as
  tall as its tracks again. Each row of the timeline has its name at its start:
  On top, Video, Effects, Hook, Text, Blur and Music. A row shows only while
  it is used. The ruler stays at the top: press or drag along it to move the
  playhead.
- **The toolbar.** **Select** (V) is the usual pointer. With **Split** (B) on,
  a click on a clip splits it where you click; Esc or V goes back to Select. The
  next two trim the selected clip's start or end to the playhead (I and O).
  Then what can be added: **Text** and **Blur** at the playhead, **On top**
  (a video, picture or GIF over the video) and **Music**; and **Hook**, which
  opens the Hook row to pick moments, and plays the hook once it has some.
  **Effects** is the selected clip's speed, filter, mute, fades, rotation,
  mirror and reset. **⋯** holds what is done less often: cut out a part, play
  the hook, move the clip earlier or later, clear the timeline and remove
  unused media. At the right end, the timeline's zoom: the bar, − and + (or the
  − and + keys) and **Fit** (0), the whole video in view. In a narrow window
  the toolbar keeps every button, as icons, each with its tooltip.
- **A click selects, and the panel shows it.** Click a clip, a text, a blur,
  what is on top or the music, and the settings panel shows what can be changed
  about it, under the video's shape and quality. A clip: when it starts, its
  length (typed in), speed, volume and Mute, fades, filter, brightness,
  contrast and saturation, rotation (0°, 90°, 180° or 270°) and Mirror, Reset
  and Duplicate. A text: its words, size, style (outlined, in a box or plain),
  colour and fonts, and its place (X and Y, as a percentage of the picture). A
  blur: its strength, place, width and height. What is on top: its place and
  width, Centre and Fill, opacity, and volume for a video with sound. The
  music: its volume and fading out at the end. When texts, blurs, what is on
  top and the hook's moments show is set on the timeline, with the mouse. Type a number or a time (`75`, `1:15` or `1:15.5`) and press
  Enter or leave the field; Esc leaves it as it was, and a red border means it
  can't be read. Ctrl+Z undoes it like anything else. With nothing
  selected the panel says what is on the timeline. The trash button at the top
  of a selected item's panel deletes it.
- **Effects have a row of their own.** Once a clip has any, a pink block under it
  names them: its filter, speed, sound, fades, rotation and Mirror. Click the
  block to change them in the panel; right-click it for the same menu as
  **Effects** on the toolbar, and **Delete**. Deleting it, there or with Del,
  leaves the clip as it was cut, without effects. The block goes where its clip
  goes, so it isn't dragged.
- **Drag on the timeline to say when.** Texts (amber), blurs (blue), what is on
  top (teal) and the hook's moments (purple) are blocks on rows of their own.
  Drag a block's middle to move it: it stays as long as it was. Drag its left
  or right edge to change when it starts or ends: the other end stays. The
  pointer shows which it will be, and a selected block has handles; one too
  short for them on it has them beside it. While you drag, its start, end and
  length are over it, and the preview shows its first frame, or its last one
  when you drag the end; the playhead stays where it is. Every time is on a
  frame of the video. **Esc** puts it back as it was, and each drag is one step of
  Ctrl+Z. A block dragged to the side of the window takes the timeline along.
- **Snapping.** What is dragged stops at the playhead, at the start and end of
  clips and of the video, and at the edges of the other blocks and moments
  when it is a few pixels from them; a pink line shows where. Closer in (zoom),
  the same few pixels are less time. The magnet on the toolbar, or N, switches
  it off and on; hold Shift to pass it once.
- **Right-click for more.** A right-click selects what it is on first, so the
  menu is always about the item under the pointer. A clip's menu has Cut,
  Copy, Paste, Duplicate and Delete; Split, Trim start and Trim end at the
  playhead; Move earlier or later; **Speed** (0.25× to 4×, less
  for a clip so short that under a tenth of a second would be left) and **Filter**, with
  a tick by the one it has; Mute, Fade in, Fade out, Rotate 90° and Mirror;
  **Colour, sound and more…**, which opens the settings panel if it was
  closed; and Reset clip. Right-click the video or the empty timeline to paste,
  split, add a text or a blur, put something on top, cut out a part, add or
  change the music, add media or play the hook. Right-click a text, a blur,
  what is on top, the music or one of the hook's moments for what fits it.
  Ctrl+X, Ctrl+C and Ctrl+V cut, copy and paste what is selected; a clip is
  pasted after the selected one.
- **Video: aspect ratio and quality.** While a video is on the timeline, the top of
  the settings panel shows its aspect ratio (Original, 16:9, 9:16, 1:1 or 4:5), how
  clips of another shape fit (bars, fill or blur) and the quality (720p, 1080p or 4K),
  whatever is selected below it. The arrow beside **Video** folds them away and
  opens them again.
- **On top of the video.** Another video (a face cam, a reaction), a picture or
  a GIF over the video, for as long as you like. **Put a video, picture or GIF
  on top…** in the right-click menu of the video or the timeline (or **On top**
  on the toolbar) asks for files and puts them there at the playhead; a picture or GIF added with
  **Add media** while a video is on the timeline goes there too, and the layers
  button beside a video in the media list puts that one there. Each is a teal
  block on the rows above the clips: drag it to time it, its edges to trim it (a
  video starts later in its file and never runs past its end). On the preview,
  drag it to place it; selected, it has a handle at each corner: drag one to
  make it larger or smaller, keeping its shape, while the opposite corner stays
  where it is. The outline and handles are only in the preview, never in the
  export. Its panel has its place, width, opacity and, for a video with sound,
  its volume, plus **Centre**, **Fill** (as large as the picture)
  and Duplicate. A GIF repeats as long as
  it shows; see-through parts of a PNG or GIF stay see-through. Later ones are
  on top of earlier ones, and texts on top of them all; like texts, they come
  after the hook in the export.
- **Cut out a part of the video.** A webcam in the corner, a score, a chat: stop
  where it can be seen, right-click the video, choose **Cut out a part of the
  video…** and draw a box round
  it on the whole picture (Esc cancels). The part comes on top of the video for
  as long as that file plays there, and is placed, sized, timed and deleted like
  anything on top. It shows what the video shows at that moment, whatever is
  cut, moved or sped up under it, and is hidden over clips of other files. The
  original stays where it is: crop it away with another shape and **Fill**, or
  cover it. **Change its box** draws the box again. **Remove background** leaves
  only the person in it, as on [Vertical](#vertical): draw the box round the whole person.
- **Save only this part**, in the same panel, makes a video of that part alone,
  without the rest of the video, texts or music: in the size it has in the
  original, for the time it is on the timeline, with the video's sound. It is
  saved as `<name>_part.mp4`. Without its background it is `<name>_part.mov`
  with nothing behind the person (ProRes 4444, a large file that video editors
  read), or, with **Save it see-through** off, an MP4 with green behind them.
- **Hook.** The best moments of the video, played before it so viewers stay for
  the rest. Press **Hook** on the toolbar and its purple row opens under the
  video; pressed again while it is empty, it closes. Drag across the row under a part of the video, and that part
  appears under it, outlined, picked. Drag it to the start of the row: it is in
  the hook, solid and numbered. Pick as many as you like, from anywhere in the
  video, and drag each to the start; where you drop one among the others is
  its place, and dragging one again changes it. One dragged back along the
  row, away from the start, is only picked again. A moment's edges are dragged
  too, picked or in the hook: it plays longer or shorter, up to the ends of its
  clip or the next moment. One picked further along moves to another part of the
  video when it is dragged there. The video itself stays as it
  is. The export plays the hook's moments first, in the order of their
  numbers, then the whole video, with a white flash between moments and
  before the video; the first moment starts at once. Each moment plays with its
  clip's look and sound, and the video's texts and music stay with the video,
  after the hook. **Play the hook**, in the right-click menu of the video, the
  timeline, the Hook row or a moment, plays the hook as the export will, then
  the video; so does the **Hook** button. Keep it under 10 s: longer, and
  viewers don't wait. A moment's menu also plays it earlier or later in the
  hook, and has **Delete**, as Del does for a selected moment. **Delete the
  hook**, in the row's own menu, deletes all of them. With the last one gone
  the row closes. Trimming, splitting or deleting a clip changes the moments
  taken from it with it.
- **Room for the preview.** The buttons at either end of the preview's
  controls close the media and the settings panels, and open them again. The
  full-screen button (or F, or a double-click on the picture) fills the screen
  with the preview; Esc leaves it.
- **Texts.** **Text** on the toolbar, or **Add text** in the right-click menu
  of the video or the timeline, puts a box in the middle of the video at
  the playhead, ready to type in: type there, Enter starts a new line (up to
  8), and Esc or a click outside the box ends the typing. A box left empty goes
  away. Click a text once to select it, and again (or double-click it) to
  change its words. Drag it to move it; selected, a handle at each corner makes
  the letters larger or smaller. Right-click a text, a blur or what is on top
  of the video, on the picture or on its row, for **Cut**, **Copy**, **Paste**,
  **Duplicate**, **Delete**, and to start or end it at the playhead (a text
  also has **Edit text**, what is on top **Put in the middle** and **Fill the
  picture**); right-click the picture elsewhere to paste there. Ctrl+C and Ctrl+V do the same for what is
  selected, and paste the copy beside the first, as large and as long, at the
  playhead. While you type, Ctrl+C, Ctrl+V and the right-click menu copy and
  paste the words themselves.
- Texts are drawn in the fonts chosen in **Settings → Edit**: one for English
  and one for Arabic, each text in the one for its letters. The preview shows
  them as the export draws them. A new text starts in the colour chosen there;
  the text panel offers ten colours (white, black and eight bright ones),
  outlined, in a box or plain. Its **Change** button opens the settings.
- **Blur** on the toolbar, or **Add blur** in the right-click menu of the
  video or the timeline, blurs a part of the video, such as a face or a
  number plate, for five seconds from the playhead. Drag it over what to hide;
  selected, its corners resize it to any shape. **Strength** in its panel goes
  from a light blur to one that hides everything. It is a blue block on its own
  row under the texts: drag it to time it, its edges to trim it. A blur blurs
  the video only: what is on top of the video and the texts stay sharp over
  it.
- Space plays, S splits, V and B choose the Select and Split tools, F fills the
  screen, I / O cut away what is before / after the playhead, Del deletes,
  arrows step a frame, + / − / 0 zoom the timeline in, out and to fit, N switches
  snapping, Esc puts back what is being dragged, Ctrl+Z /
  Ctrl+Shift+Z undo and redo, Ctrl+D duplicates, Ctrl+X / Ctrl+C / Ctrl+V cut,
  copy and paste a clip, text, blur or what is on top, Ctrl+E exports.
- A file on the timeline can be deleted from its folder without breaking the edit:
  Edit holds a hard link to it (`edit_media` in the data folder, emptied when
  Cliptera closes), which takes no space while the original exists. Removing the video from the media list lets go
  of it and takes its clips off the timeline. On another drive no link is possible, and the file has to stay.
- The preview uses its own player. A video playing on the page left for Edit
  or Settings plays on, sound only, until the preview is played.

### Projects

A project keeps everything in Edit: the media list, the clips with their cuts,
speed, sound and colours, what is on top, texts, blurs, the hook, the music, the
shape and quality, the fonts and the export name. The button with its name, at the
top of the page, says whether it is saved and opens its menu.

- **Save project** (Ctrl+S) asks for a place the first time, and writes to it from
  then on. **Save project as…** (Ctrl+Shift+S) makes another one.
- **Open project…** (Ctrl+Shift+O) and **Recent projects** open a saved one in place of
  what is there. That is not **Open file** or **Add media**, which put a video into the project
  that is open. A double-click on a project's file opens it in Cliptera; it can also be
  dropped on the window. Undo starts afresh in a project that was opened.
- **Nothing unsaved goes without asking.** Before a new project, another project
  or closing Cliptera, it asks: **Save**, **Don't save** or **Cancel**. Videos that came
  to Edit by themselves, from the other pages, are no reason to ask.
- **After a crash.** While something is unsaved, Cliptera keeps a copy of it, a
  second or two after each change, in a folder of its own: never in the project's
  file. If it ends without closing, the next start offers to **Restore** it. A
  computer that shuts down with Cliptera open counts as that, too.
- **Your videos stay where they are.** A project (a `.cliptera` file of a few
  kilobytes) holds where they are, not the videos. It knows them by the way from its
  own folder first, so a folder with the project and its videos can be moved or
  copied to another computer as one, and by their full place next.
- **A file that isn't there** is marked in the media list, and everything made with it
  stays. **Find** beside it asks where it is now; other missing files
  in the same folder are found with it. A file that can't be the one, such as
  a shorter one, is refused, and says why. Export waits until the files on the
  timeline are there.
- A project of a newer Cliptera is not opened; it says so. A damaged one isn't
  either, and what is open stays as it is.

## Cuts & Subtitles

Open a video that is already on this computer, choose how to cut it and which
subtitles it gets, and press the button at the bottom (**Cut pauses**, **Cut
video** or **Save with subtitles**). The original is never changed.

- **Cut: Quiet pauses.** Every pause of half a second or more is cut, from start
  to end, and the video is saved as `<name>_edited.mp4`. Quiet is judged against
  the video's own loud parts, so constant game sound or music is kept, and a
  video without pauses stays whole.
- **Cut: By time.** The whole video is split into parts of the length you type
  (`90` or `1:30`) in a `<name>_parts` folder. Nothing is removed: every frame is
  in exactly one part, and what is left over becomes a shorter last part.
- **Cut: Subtitles only.** Nothing is cut: the whole video is saved with its
  subtitles as `<name>_subtitled.mp4`.
- **Subtitles: Without, Song or Podcast.** Subtitles are burned into the
  picture, in one of six styles: **Clean**; **Bold** (large capitals);
  **Karaoke** (the word being said in colour); **Pop** (short lines, the word
  being said in colour and larger); **One word** (one large word at a time,
  each popping in as it is said); **Neon** (white letters glowing in the text
  colour, pink if it is Automatic, each word lighting up as it is said; it
  draws no box). **Podcast** writes what is said, in Arabic
  or English; the language is found part by part, so a video can have both.
  **Song** shows the song's lyrics: paste or type them in the **Lyrics** box
  that appears, and the video shows exactly these words, every one, with the
  voice giving only their times. Each word is matched with the heard ones
  across the whole video, so a word heard right or misheard keeps its time and
  the others share the time around it; each line of the lyrics is a subtitle
  line of its own, shown whole when it fits. What a lyrics page adds is left
  out and listed under the box: section names such as `[Chorus]`, the "You
  might also like" suggestions, credits, "Embed". A chorus the page only names
  is sung again in full, and a line marked "(x2)" twice. Without lyrics, a song
  shows the words heard. The lyrics belong to the open video; switching to
  Podcast keeps them for when Song is chosen again.
- **How they look** is set in **Settings → Cuts & Subtitles**, shown on the page with a
  **Change** button: a background (**None**: outlined letters; **Dark**: light
  text on a dark box; **Light**: dark text on a light box), a text colour and
  an English and an Arabic font, each line in the one for its letters.
- **Text colour.** Chosen in **Settings → Cuts & Subtitles**, like Edit's in Settings →
  Edit: **Automatic** (white, or dark on the light box), one of the colours of
  reels, or any other typed as `#RRGGBB`. In Karaoke and Pop the word being said stands out in a
  colour of its own, which changes when the text's is too close to it. Neon's
  letters stay white and glow in this colour (pink when Automatic), over any
  background chosen.
- **Check the words.** No speech recognition is right every time, least of all
  for singing over music. **Write subtitles** transcribes the video without
  cutting it and lists every line with its time: a song's lyrics as soon as
  they are pasted, a podcast's words as heard. Correct any word that was
  misheard, or clear a line to show nothing there, and the next cut uses your
  words. Words you leave keep the time they were said at, a corrected word
  takes the time of the one it replaces, and a word that was missed fills the
  pause it was said in. The list also appears after a cut, to correct and cut
  again without transcribing again. The transcript is kept while the video is
  open, so changing the look, the style or Song and Podcast doesn't transcribe
  it again.
- **Layout** keeps the original shape or makes 9:16 blur / fill. **Level audio**
  brings the sound to −14 LUFS.

**Set up subtitles** downloads the speech recognition into Cliptera's private tools
folder, once. It can be cancelled and goes on later: pressing it again finishes
what was downloaded, even when it was cancelled half way. No audio or video leaves the
computer. What it downloads depends on the computer:

| | NVIDIA card with 3 GB or more, driver 525 or newer (on Windows a GTX 10 series card or newer) | Anything else |
| --- | --- | --- |
| Program | whisper.cpp for CUDA (conda-forge, 800 MB; 740 MB on Windows) | whisper.cpp (conda-forge, 46 MB) |
| Models (checksummed) | large-v3 (1.1 GB), base (60 MB) to tell languages apart | small (190 MB) |
| Words that differ from a careful human transcript, Syrian dialect | about 24 %, a third of them by one letter | about 52 % |
| Time for an 11-minute video, all included | about 6½ minutes (Quadro P1000), more when sound plays throughout | longer than the video lasts |

The portable package for processors doesn't use AVX2. A `whisper-cli` built for the
machine is used instead of it when it is on `PATH`; with a card, the accurate one is
always used. Everything with sound is transcribed: speech, singing, and shouting over a
game. Only silence is skipped, and with the accurate one words get their exact times.
What a model writes over music without words is dropped by its low confidence.
Subtitle credits and other sentences that such models are known to make up, and
phrases they repeat by mistake, are taken out. Lines end at pauses and clauses and
stay long enough to read. Check the words before posting.

## Speaker View

Turns a conversation filmed with one camera or several into a video that follows who
speaks: it works out who that is, shows them, and frames them for 9:16, 4:5, 1:1 or
16:9.

1. **Add video**: one file, or with **Several cameras** all of them. They may have
   started at different times; they are lined up by their time code or sound.
2. The first time, **Install now** downloads the models it needs: about 37 MB, and
   23 MB more unless **Remove background** is already set up.
3. Choose the shape, how often the picture changes and how near people are, and
   press **Analyse video**. On a six-core laptop it took about half as long as the
   recording, with one camera and with five small ones.
4. The result plays beside the original; drag the line between them to give one more
   room. Each shot on the timeline says why it was chosen and how sure that is.
   Where it isn't sure who speaks, the whole scene is shown and the part is marked
   in amber. **Allow manual edits** lets you change any shot: who is shown, from
   which camera, when it starts and ends, and its frame.
5. **Export** saves it all, or the part marked with I and O, next to the
   recording. **Open in Edit** goes on with it there.

Who is heard and who is only seen are listed apart: voices as Speaker A, Speaker B…,
the faces of those who listen as Face C, Face D…, until you type a name; nobody is
recognized. **How sure it is** says how clear the evidence was, not how often it is
right.
Everything happens on your computer. What was found is kept for 30 days, so the same
recording opens again as you left it.

[The guide to Speaker View](speaker-view.md) has the rest: the timeline, several
cameras, how well it does on real recordings, and what it can't do.

## Settings

Settings has a section for what applies everywhere and one for each page with
choices of its own. Each section shows what its choices look like as they are
made. Only Settings is kept between starts.

| Section | What it sets |
| --- | --- |
| General | The window's language (**English** or **العربية**); output location; decoding and encoding video on the graphics card; the keyboard shortcuts |
| Appearance | The theme (see [Themes](#themes)) |
| Vertical | Webcam corners: **Sharp** or **Rounded**, on the frame and in the saved clip |
| Edit | The English font and the Arabic font of texts, and the colour new texts start in: one of ten, or any typed as `#RRGGBB` |
| Cuts & Subtitles | The subtitles' background (**None**, **Dark**, **Light**), their colour (Automatic, one of ten, or any typed as `#RRGGBB`), and their English and Arabic fonts |
| About | Feedback, checking for updates, and when the [media tools](automatic-tools.md), which update by themselves, were last checked |

The fonts are among the most used on reels and clips, and are built into
Cliptera, so a video looks the same on every computer. Each is drawn as tall as
the others at the same size, so changing the font doesn't change the size.

| English | Arabic |
| --- | --- |
| Montserrat ExtraBold (first) | Almarai ExtraBold (first) |
| Poppins ExtraBold | Cairo ExtraBold |
| TikTok Sans ExtraBold | Tajawal ExtraBold |
| Bebas Neue | Changa ExtraBold |
| Anton | Lalezar |
| Luckiest Guy | El Messiri Bold |
| | Aref Ruqaa Bold (Ruqaa calligraphy) |
| | Amiri Bold (classic Naskh) |
| | Reem Kufi Bold (geometric Kufi) |
| | Lemonada Bold (round) |
| | Baloo Bhaijaan 2 ExtraBold (heavy, round) |
| | Rakkas (bold display) |

All are under the SIL Open Font License 1.1, except Luckiest Guy (Apache 2.0);
see [`assets/fonts`](../assets/fonts/README.md).

## Themes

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

## Where Cliptera keeps its files

Settings are saved as JSON in the platform config directory. The file holds
only what the Settings page sets:

| OS | Path |
| --- | --- |
| Linux | `$XDG_CONFIG_HOME/cliptera/settings.json` (usually `~/.config/…`) |
| Windows | `%APPDATA%\Cliptera\Cliptera\config\settings.json` |

The media tools are kept in Cliptera's own data folder
(`~/.local/share/cliptera/tools` on Linux,
`%LOCALAPPDATA%\Cliptera\Cliptera\data\tools` on Windows). See
[automatic media tools](automatic-tools.md). Beside them are the list of recent projects
(`recent_projects.json`) and, while a project has unsaved work, a copy of it
(`recovery`). Projects themselves are only where you save them. Speaker View keeps what it found in
`director` beside it, for 30 days; the recordings themselves aren't copied.

## Linux desktop

- **Linux file dialogs** use the XDG desktop portal, with `zenity` as the
  fallback. Saved files are shown through the file manager's D-Bus interface,
  with `xdg-open` as the fallback; notifications need `notify-send`.
- `cliptera FILE` and `cliptera LINK` open a video or a link; a `.cliptera` file opens
  as the project it is.
- **Applications menu.** The `.deb` installs Cliptera's menu entry. The
  `.tar.gz` adds its own on its first start
  (`~/.local/share/applications/cliptera.desktop`, also used for **Open
  with**), so the dock shows Cliptera's name and icon. Both make saved projects a file
  type that opens in Cliptera (`~/.local/share/mime/packages/cliptera.xml`). From a source tree,
  `bash packaging/install-user.sh` does the same for a build, for the current
  user only (`--remove` takes it out again).

## Known limitations

- **Speaker View** has [a list of its own](speaker-view.md#limitations).
- **Edit's preview** uses a light scaler. A picture made smaller for it can be up to
  0.2 % of its width beside where the export puts it, a blurred background up to
  1 %. A text in a box whose line breaks by itself has more room at its sides in
  the preview than in the export; lines broken with Enter look the same in both.
- **Projects.** A file deleted from its folder while Edit is open can still be
  exported, but is missing when the project is opened again; saving says so. With
  one project open in two windows, the one saved last is what the file holds.
- **Drag and drop on Wayland.** Slint 1.19 receives OS file drops only
  through winit 0.30, which doesn't support them on Wayland, so Cliptera
  doesn't offer a drop target there. It uses Slint's `unstable-winit-030`
  feature, which is why Slint is pinned to `~1.19`.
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

Back to the [README](../README.md).
