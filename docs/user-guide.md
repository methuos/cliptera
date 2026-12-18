# Cliptera user guide

Everything Cliptera does, page by page. To download and install Cliptera, see
the [README](../README.md#install).

## Contents

- [Honest by design](#honest-by-design)
- [Pages and settings](#pages-and-settings)
- [Saving, cancelling and working side by side](#saving-cancelling-and-working-side-by-side)
- [The window and shortcuts](#the-window-and-shortcuts)
- [9:16](#916)
- [Edit](#edit)
- [Convey](#convey)
- [Settings](#settings)
- [Themes](#themes)
- [Where Cliptera keeps its files](#where-cliptera-keeps-its-files)
- [Linux desktop](#linux-desktop)
- [Known limitations](#known-limitations)

## Honest by design

Nothing is faked. Controls without a backend are disabled or clearly marked,
the loading screen's bar never runs ahead of the real checks, and values a tool
doesn't report are shown as unavailable, never guessed. Validating a URL never invents metadata: it
either shows what yt-dlp reported or the real error.

## Pages and settings

| Setting | Applies to |
| --- | --- |
| Quality | Online preview, VOD clips, downloads and recording |
| Audio only | Download and Record |
| Vertical | Download, Record and live Clip; 9:16 always composes 9:16 |
| Watch the stream | Record: plays the live stream there; off, it uses less data and power |
| Cut | Clips of local files: Auto (copies where that is exact, else encodes), Fast Copy, Accurate |

Each of these is on the page it applies to, and lasts until Cliptera closes.
**Settings** (at the bottom of the sidebar, or Ctrl+,) holds what applies
everywhere (the output location, decoding and encoding on the graphics card, the
theme and the update check) and a section of its own for 9:16, Edit and Convey:
see [Settings](#settings). Only these are kept between starts.

- **Every start is clean.** Cliptera opens as new: no video or link from last
  time, an empty Edit, the pages' choices and the window as they first were.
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
- **Exports on the graphics card.** Clips, 9:16 videos, Convey and Edit's
  exports are encoded on the graphics card too where it works (NVIDIA NVENC;
  on Windows Intel Quick Sync and AMD AMF, on Linux VA-API for Intel and AMD),
  which is several times faster and leaves the processor free. The quality is
  about the same as the processor's; files can be somewhat larger. The first
  export of a session tries the card with a one-second test video. If the card
  fails an export, the processor makes it again by itself, and keeps doing the
  exports until Cliptera closes. **Encode video on the graphics card** in
  Settings switches it off. Every export keeps the frame rate of its source.

## Saving, cancelling and working side by side

- **Side by side.** Clips, downloads, a recording, Convey and Edit's export each
  keep the source and settings they started with. Switching pages, opening
  another video or starting something else never stops them; a dot marks the
  pages that are busy. Closing the window asks first when something is running,
  and can save the recording before it closes.
- **No sleep while working.** While something runs, Cliptera asks the desktop
  not to put the computer to sleep by itself: a recording or download would break
  off, and a graphics card loses what it was working on. GNOME is asked the way a
  file copy asks (`gnome-session-inhibit`), other Linux desktops through
  `systemd-inhibit`, Windows through `SetThreadExecutionState`. If the computer sleeps anyway, a
  recording reconnects afterwards and subtitles start the part they were on again.
- **Record:** Start Recording copies a single HTTP(S) live stream selected by
  yt-dlp straight to disk (no decoding) while it plays. When the stream or the
  network drops it reconnects for up to ten minutes and goes on. **Stop & Save**
  joins what was captured into an MP4 without re-encoding (seconds, not minutes);
  only 9:16 output or non-AAC audio-only output is encoded. **Cancel recording**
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
- **Live Clip:** on Clip, a live stream's Clip Range is the whole broadcast,
  from its start to now, whenever the link was opened, and it grows with the
  stream. Twitch, Kick and YouTube keep a stream while it is live; the start
  is found within seconds. Click the track to see any moment, use the bar under
  the picture or the arrow keys, or type a time of the broadcast
  and press Enter: the picture there is shown. Only digits are typed; the
  colons and the point are already there (`010203250` is 01:02:03.250). **−** and **+** move the start or the end by a tenth of a second.
  Without an end the clip goes up to now. **Start Clip** saves exactly that
  part, from its first frame to its last; **Go to live** shows the newest
  picture, without loading the stream again unless an earlier part is shown. A
  part that has only just happened is saved as soon as the site keeps it, some
  seconds later. Where the site keeps nothing (TikTok, Instagram,
  Facebook, a Twitch channel that saves no past broadcasts), or where it drops
  the oldest part of a very long stream, the range says so and begins with what
  there is: at worst, when the link was opened.
- **The last minutes / 9:16:** type how many minutes to keep in the box and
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
  9:16 exports the webcams and the gameplay as they are arranged, at 1080×1920.
  The cache is copied from keyframe to keyframe; 9:16 and vertical clips are cut
  from that copy to the exact selection. Clips saved without re-encoding keep the
  extra seconds around it.
- Downloads, online VOD clips and 9:16 display progress reported by the tools
  and name the connecting, processing and verifying phases. An unknown total is
  shown as a phase without an invented percentage. 9:16 has **Cancel export**.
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
┌──────────────┬───────────────────────────────────────────────────────┐
│ Cliptera     │ Clip  Download  Record ●  9:16  Convey  Edit ②      │
│ NAVIGATION   │ Create New Clip  [🔗 https://…  ][Paste][Validate][Open]│
│              │ ● Platform: …                            ┌ notices ─┐ │
│              │ ┌────── preview ──────┐ Source title · meta · options  │
│              │ │                     │                                │
│ ⚙ Settings   │ └─────────────────────┘ Output filename [..]           │
│ ● Status     │ ▶ 0:05 / 0:12 ───●─── 🔊                               │
│              │ Clip Range                        [Play clip] 0:03.000 │
│              │ START 00:00:02 ──●══════════●── 00:00:05 END          │
│              ├───────────────────────────────────────────────────────┤
│              │ [▶ Start Clip] [✕ Stop / Cancel]     Saved x.mp4 [📂] │
└──────────────┴───────────────────────────────────────────────────────┘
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

- **Modes.** The sidebar navigation and the top tabs both show and set a
  single `mode` in `AppState`, so the two can't disagree.
- **Clip Range** is the main control, two short rows under the picture:
  **Play clip** and the clip's length, then the track between START and END, each
  shown to the millisecond. Click the track to see that moment: the time under
  the pointer is shown, and a mark is where the picture is. That never changes
  the clip; drag a handle, or press I or O to move the start or the
  end to the mark. A live stream's is its broadcast so
  far; on 9:16 a live stream has none.
- **Each page has its own source.** A file or link opened on Clip, Record, 9:16
  or Convey stays on that page and is not shown on the others; it is there,
  where it was left, when its page is shown again. Download and Settings show no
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
- **Preview slot.** On Clip, Record and 9:16 the page's title and its link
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
  a quarter of the screen. Below 1100 px wide the sidebar starts hidden; pages
  scroll when they don't fit.
- **Shortcuts.** F1 lists them. Ctrl+1…6 switch pages, Ctrl+, opens Settings and Esc
  goes back from it, Ctrl+O opens or adds a video (from Settings, on Clip),
  Ctrl+B toggles the sidebar, F11 is full screen. Wherever a video plays (every
  page but Edit, which has keys of its own): Space plays or pauses, the arrows
  seek 5 s (with Shift 1 s), M mutes. On Clip and 9:16, where there is a Clip
  Range (on 9:16 not for a live stream), I starts the clip
  here, O ends it here and P plays it. The letters are keys: with an Arabic keyboard
  layout the same keys work (I where it writes ه, Ctrl+Z where it writes ئ).
  Moving the window left or right uses the
  desktop's own shortcut (Super+Left / Super+Right on GNOME, Win+Left /
  Win+Right on Windows); Wayland does not let apps position themselves.

## 9:16

9:16 makes a vertical 1080×1920 video of the stream, online video or file open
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
   sharp or rounded corners: **Settings → 9:16**, or the gear beside the
   layouts.
3. **Choose the range.** Of a live stream, step the range box (15s, 30s, 1m,
   2m or 3m) and save the latest footage of that length; of a video, choose any
   part of it on the Clip Range.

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
9:16 and Convey) appears in its media list by itself; **Add media** and dropping
files add others: videos, and pictures (PNG, JPG, WebP, BMP) and GIFs to put on
top of the video. Nothing is moved or changed: edits are rendered to a new file,
next to the first clip or in Output Location. The edit lasts until Cliptera
closes.

- Split, trim, reorder, duplicate, undo; speed, volume, filters, colours, fades,
  rotate and flip; texts (Arabic too) dragged on the video; music under it.
- **Video: shape and quality.** While a video is on the timeline, the top of the
  settings panel shows its shape (Original, 16:9, 9:16, 1:1 or 4:5), how clips of
  another shape fit (bars, fill or blur) and the quality (720p, 1080p or 4K),
  whatever is selected below it. The arrow beside **Video** folds them away and
  opens them again.
- **On top of the video.** Another video (a face cam, a reaction), a picture or
  a GIF over the video, for as long as you like. **On top** over the timeline
  asks for files and puts them there at the playhead; a picture or GIF added with
  **Add media** while a video is on the timeline goes there too, and the layers
  button beside a video in the media list puts that one there. Each is a pink
  block on the rows above the clips: drag it to time it, its edges to trim it (a
  video starts later in its file and never runs past its end). On the preview,
  drag it to place it and its corner to make it larger or smaller (nothing is
  drawn round it: the pointer turns into arrows over the corner). Its panel has
  its size, opacity and, for a video with sound, its volume, plus **Centre**,
  **Fill** (as large as the picture), Copy and Delete. A GIF repeats as long as
  it shows; see-through parts of a PNG or GIF stay see-through. Later ones are
  on top of earlier ones, and texts on top of them all; like texts, they come
  after the hook in the export.
- **Hook.** The best moments of the video, played before it so viewers stay for
  the rest. There is no menu: it is all done on the purple **Hook** row under
  the video. Drag across the row under a part of the video, and that part
  appears under it, outlined, picked. Drag it to the start of the row: it is in
  the hook, solid and numbered. Pick as many as you like, from anywhere in the
  video, and drag each to the start; where you drop one among the others is
  its place, and dragging one again changes it. One dragged back along the
  row, away from the start, is only picked again. The video itself stays as it
  is. The export plays the hook's moments first, in the order of their
  numbers, then the whole video, with a white flash between moments and
  before the video; the first moment starts at once. Each moment plays with its
  clip's look and sound, and the video's texts and music stay with the video,
  after the hook. The **Hook** button over the timeline plays the hook as the
  export will, then the video, and turns orange when it runs over 10 s, longer
  than viewers wait. Del takes out a selected moment; trimming, splitting or
  deleting a clip changes the moments taken from it with it.
- **Room for the preview.** The buttons at either end of the preview's
  controls close the media and the settings panels, and open them again. The
  full-screen button (or F, or a double-click on the picture) fills the screen
  with the preview; Esc leaves it.
- **Texts** are drawn in the fonts chosen in **Settings → Edit**: one for
  English and one for Arabic, each text in the one for its letters. The preview
  shows them as the export draws them. A new text starts in the colour chosen
  there; the text panel offers ten colours (white, black and eight bright
  ones), outlined, in a box or plain. Its **Change** button opens the
  settings.
- Space plays, S splits, F fills the screen, I / O cut away what is before / after the playhead, Del
  deletes, arrows step a frame, Ctrl+Z / Ctrl+Shift+Z undo and redo, Ctrl+D copies,
  Ctrl+E exports.
- A file on the timeline can be deleted from its folder without breaking the edit:
  Edit holds a hard link to it (`edit_media` in the data folder, emptied when
  Cliptera closes), which takes no space while the original exists. Removing the video from the media list lets go
  of it and takes its clips off the timeline. On another drive no link is possible, and the file has to stay.
- The preview uses its own player. A video playing on the page left for Edit
  or Settings plays on, sound only, until the preview is played.

## Convey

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
- **How they look** is set in **Settings → Convey**, shown on the page with a
  **Change** button: a background (**None**: outlined letters; **Dark**: light
  text on a dark box; **Light**: dark text on a light box), a text colour and
  an English and an Arabic font, each line in the one for its letters.
- **Text colour.** Chosen in **Settings → Convey**, like Edit's in Settings →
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

## Settings

Settings has a section for what applies everywhere and one for each page with
choices of its own. Each section shows what its choices look like as they are
made. Only Settings is kept between starts.

| Section | What it sets |
| --- | --- |
| General | The window's language (**English** or **العربية**); output location; decoding and encoding video on the graphics card; the keyboard shortcuts |
| Appearance | The theme (see [Themes](#themes)) |
| 9:16 | Webcam corners: **Sharp** or **Rounded**, on the frame and in the saved clip |
| Edit | The English font and the Arabic font of texts, and the colour new texts start in: one of ten, or any typed as `#RRGGBB` |
| Convey | The subtitles' background (**None**, **Dark**, **Light**), their colour (Automatic, one of ten, or any typed as `#RRGGBB`), and their English and Arabic fonts |
| About | Feedback, and checking for updates |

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
[automatic media tools](automatic-tools.md).

## Linux desktop

- **Linux file dialogs** use the XDG desktop portal, with `zenity` as the
  fallback. Saved files are shown through the file manager's D-Bus interface,
  with `xdg-open` as the fallback; notifications need `notify-send`.
- `cliptera FILE` and `cliptera LINK` open a video or a link.
- **Applications menu.** The `.deb` installs Cliptera's menu entry. The
  `.tar.gz` adds its own on its first start
  (`~/.local/share/applications/cliptera.desktop`, also used for **Open
  with**), so the dock shows Cliptera's name and icon. From a source tree,
  `bash packaging/install-user.sh` does the same for a build, for the current
  user only (`--remove` takes it out again).

## Known limitations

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
