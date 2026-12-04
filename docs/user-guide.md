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
- [Auto Cut](#auto-cut)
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
| Cut | Clips of local files: Auto (copies where that is exact, else encodes), Fast Copy, Accurate |

Each of these is on the page it applies to, and lasts until Cliptera closes.
**Settings** (at the bottom of the sidebar, or Ctrl+,) holds the theme and what
applies everywhere: the name on 9:16 clips, the output location, decoding on the
graphics card and the update check. Only these are kept between starts.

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

## Saving, cancelling and working side by side

- **Side by side.** Clips, downloads, a recording, Auto Cut and Edit's export each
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
  footage stays on disk and is saved the next time Cliptera starts.
- **Download** is for finished videos. An active live link is refused with a
  message pointing to Record, and no live preview runs on the Download tab.
- **Live Clip / 9:16:** on Clip, a live stream has no Clip Range: type how many
  minutes to keep in the box and press Enter (`1` is the last minute up to what
  is playing; `2.5`, `90s` and `1:30` work too) and it is saved at once. Any
  length is taken: online media is kept on disk while it plays, in
  `~/.cache/cliptera/live` (or `CLIPTERA_CACHE_DIR`), so the box reaches back to
  when the stream began playing without a break, up to about twenty hours. The
  file grows with the stream (about 3.5 GB an hour at 1080p60) and is deleted
  when the stream is closed or reloaded; with less than 8 GB free, a few
  minutes are kept in memory instead. Asked for more than there is, Cliptera
  saves what there is and says how long it was. Gaps are never bridged. Files
  and finished online videos keep the Clip Range.
  9:16 exports the selected webcam above gameplay at 1080×1920.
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
│ Cliptera     │ Clip  Download  Record ●  9:16  Auto Cut  Edit ②    │
│ NAVIGATION   │ Create New Clip                          ┌ notices ─┐ │
│              │ [🔗 https://…             ][Paste][Validate][Open]     │
│              │ ● Platform: …                                          │
│              │ ┌preview┐ Source title · meta · player · options       │
│ ⚙ Settings   │ Clip Range ──●════════════════════════●──   Duration  │
│ ● Status     │ Start [..]   End [..]   Output filename [..]           │
│              ├───────────────────────────────────────────────────────┤
│              │ [▶ Start Clip] [✕ Stop / Cancel]     Saved x.mp4 [📂] │
└──────────────┴───────────────────────────────────────────────────────┘
  A live stream shows "Clip the last [ 1 ] minutes" instead of the Clip
  Range and the Start/End fields.
```

- **Starting.** Cliptera opens on a loading screen while it checks the media
  tools it works with. It stays at least about a second, so it doesn't just
  flash by, and goes as soon as they have answered; the window then works as
  usual. A tool that doesn't answer within 15 seconds is left to finish behind
  the open window, and the status at the bottom of the sidebar says how it went.

- **Modes.** The sidebar navigation and the top tabs both show and set a
  single `mode` in `AppState`, so the two can't disagree.
- **Clip Range** is the main control: a purple START handle, a green END
  handle, a purple → blue → green selection, ticks, and time labels computed
  from the real duration. Handles, exact fields and I/O keyboard marks are
  active. A live source has no fixed end, so it is clipped by typed minutes
  instead.
- **Each page has its own source.** A file or link opened on Clip, Download, Record,
  9:16 or Auto Cut stays on that page and is not shown on the others; it is there,
  where it was left, when its page is shown again. Edit gets every video saved
  anywhere. A link that is still being checked is checked again when its page
  is back.
- **Open again.** Without a source, a page that opens links lists the links opened
  since Cliptera started (not files from this computer). **Clear list** forgets
  them.
- **Action bar.** A page's buttons, its progress and its last result stay in view at
  the bottom of the page, however small the window is.
- **Preview slot.** The source card has a picture on its left; Clip's larger one
  takes the height that is left. A local file plays there: libmpv renders
  in software into Cliptera's own window (no separate mpv window), and the
  card's controls play/pause (or click the video), seek, mute and set the
  volume. Position always comes from mpv. It never shows a fake frame.
- **Layout.** The window resizes down to 480×360, so it can be tiled to half or
  a quarter of the screen. Below 1100 px wide the sidebar starts hidden; pages
  scroll when they don't fit.
- **Shortcuts.** F1 lists them. Ctrl+1…6 switch pages, Ctrl+, opens Settings and Esc
  goes back from it, Ctrl+O opens or adds a video (from Settings, on Clip),
  Ctrl+B toggles the sidebar, F11 is full screen. On Clip and 9:16: Space plays, I and O mark, P plays the clip, the
  arrows seek 5 s (with Shift 1 s), M mutes. Moving the window left or right
  uses the desktop's own shortcut (Super+Left / Super+Right on GNOME, Win+Left /
  Win+Right on Windows); Wayland does not let apps position themselves.

## 9:16

On first launch Cliptera asks for your username (you can skip it). It is written vertically on the left of the facecam in 9:16 exports, with the Cliptera logo and name on the right. The facecam keeps its size; if it fills the width, the names are drawn over its edges. Without a username neither is drawn. Change or remove it with **Username** in Settings.

9:16 works on the stream, online video or file open in Cliptera; it does not capture the user's webcam or desktop. Drag a crop box over the streamer's face-cam, move or resize it with the corner handles or press **Adjust webcam** for a frozen full-resolution picture with zoom, single-pixel arrow keys (Shift moves 10) and **Snap to edges**, which pulls each side onto the closest clear straight border. The last box is used again until Cliptera closes. Of a live stream, step the range box (15s, 30s, 1m, 2m or 3m) and save the latest footage of that length; of a video, choose any part of it on the Clip Range. The result is a 1080×1920 MP4. FFmpeg preserves the complete selected webcam crop without stretching, fits it into the top quarter, places a centered gameplay crop below it, and keeps the stream's audio. Live previews also provide a reconnect button that reloads the current live edge. If the live playback clock stops changing for 30 seconds while playing, Cliptera automatically reconnects (three times at most, counted anew once it has played for a minute; after that the preview says so and offers to try again). Automatic recovery waits while paused or exporting. Reconnecting clears the old cache and selection; select a new range after playback resumes. This handles a stalled preview but cannot repair corrupt packets supplied by a stream.

## Edit

A small editor. Every video saved in Cliptera (clips, downloads, recordings,
9:16 and Auto Cut) appears in its media list by itself; **Add video** and dropping
files add others. Nothing is moved or changed: edits are rendered to a new file,
next to the first clip or in Output Location. The edit lasts until Cliptera
closes.

- Split, trim, reorder, duplicate, undo; speed, volume, filters, colours, fades,
  rotate and flip; texts (Arabic too) dragged on the video; music under it; 16:9,
  9:16, 1:1 or 4:5 with bars, fill or blur; 720p, 1080p or 4K.
- Space plays, S splits, I / O cut away what is before / after the playhead, Del
  deletes, arrows step a frame, Ctrl+Z / Ctrl+Shift+Z undo and redo, Ctrl+D copies,
  Ctrl+E exports.
- A file on the timeline can be deleted from its folder without breaking the edit:
  Edit holds a hard link to it (`edit_media` in the data folder, emptied when
  Cliptera closes), which takes no space while the original exists. Removing the video from the media list lets go
  of it and takes its clips off the timeline. On another drive no link is possible, and the file has to stay.
- The preview uses its own player. A live stream open on the page left for Edit
  or Settings keeps running, muted, so its recent footage can still be clipped.

## Auto Cut

Open a video that is already on this computer and press **Auto cut**. The result
is saved as `<name>_edited.mp4`; the original is never changed.

- **Cut: Quiet pauses.** Every pause of half a second or more is cut, from start to end. Quiet
  is judged against the video's own loud parts, so constant game sound or music
  is kept, and a video without pauses stays whole.
- **Cut: By time.** The whole video is split into parts of the length you type
  (`90` or `1:30`) in a `<name>_parts` folder. Nothing is removed: every frame is
  in exactly one part, and what is left over becomes a shorter last part.
- **Cut: Subtitles only.** Nothing is cut: the whole video is saved with its
  subtitles as `<name>_subtitled.mp4` (**Save with subtitles**).
- **With or without subtitles.** They (Clean, Bold or Karaoke) are burned into the picture, for Arabic or
  English speech, detected automatically or chosen. With **Auto** a video can have both: what is said in
  English stays English. The transcript is kept while the video is open, so changing the
  look doesn't transcribe it again.
- **Check the words.** No speech recognition is right every time, least of all for
  singing over music. **Write subtitles** transcribes the video without cutting it
  and lists every line with its time; correct any word that was misheard, or clear a
  line to show nothing there, and the next cut uses your words. Words you leave
  keep the time they were said at, a corrected word takes the time of the one it
  replaces, and a word that was missed fills the pause it was said in. The list also
  appears after a cut, to correct and cut again without transcribing again.
- **Real words.** Subtitles not right? Paste or type the real words (the lyrics or
  the script) in the **Real words** box, shown whenever subtitles are on: the video
  shows exactly these words, every one, and the voice only gives their times. Each
  word is matched with the heard ones across the whole video, so a word heard right
  or misheard keeps its time and the others share the time around it; each line of
  your text is a subtitle line of its own, shown whole when it fits. What a lyrics
  page adds is left out and listed under the box: section names such as `[Chorus]`,
  the "You might also like" suggestions, credits, "Embed". A chorus the page only
  names is sung again in full, and a line marked "(x2)" twice. Once the subtitles
  are written, **Check the words** shows your words with their times as soon as you
  paste them; otherwise the cut times them. Empty the box to go back to what was
  heard.
- **Layout** keeps the original shape or makes 9:16 blur / fill. **Level audio**
  brings the sound to −14 LUFS.

**Set up subtitles** downloads the speech recognition into Cliptera's private tools
folder, once. It can be cancelled and goes on later. No audio or video leaves the
computer. What it downloads depends on the computer:

| | Linux x86_64, NVIDIA card with 3 GB or more, driver 525 or newer | Anything else |
| --- | --- | --- |
| Program | whisper.cpp for CUDA (conda-forge, 800 MB) | whisper.cpp (conda-forge, 46 MB) |
| Models (checksummed) | large-v3 (1.1 GB), base (60 MB) to tell languages apart | small (190 MB) |
| Words that differ from a careful human transcript, Syrian dialect | about 24 %, a third of them by one letter | about 52 % |
| Time for an 11-minute video, all included | about 6½ minutes (Quadro P1000), more when sound plays throughout | longer than the video lasts |

The portable package for processors doesn't use AVX2. A `whisper-cli` built for the
machine is used instead of it when it is on `PATH`; with a card, the accurate one is
always used. Everything with sound is transcribed: speech, singing, and shouting over a
game. Only silence is skipped, and with the accurate one words get their exact times.
What a model writes over music without words is dropped by its low confidence.
Subtitle credits and other sentences that such models are known to make up, and
phrases they repeat by mistake, are taken out. Lines end at pauses and clauses, stay
long enough to read, and are set in a bundled font (Almarai ExtraBold, SIL Open Font
License) that is equally bold in Arabic and Latin. Check the words before posting.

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

- **Drag and drop on Wayland.** Slint 1.18 receives OS file drops only
  through winit 0.30, which doesn't support them on Wayland, so Cliptera
  doesn't offer a drop target there. It uses Slint's `unstable-winit-030`
  feature, which is why Slint is pinned to `~1.18`.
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
