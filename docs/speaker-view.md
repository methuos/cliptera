# Speaker View

Speaker View turns a recorded conversation, filmed with one camera or with
several, into a video that follows who speaks: it works out who that is, decides
what the viewer should see at each moment, and frames it. This page explains how
to use it, how it works, where its models come from, how well it did on real
recordings, and what it can't do.

- [Using it](#using-it)
- [Who is heard and who is seen](#who-is-heard-and-who-is-seen)
- [How sure it is](#how-sure-it-is)
- [Rhythm and shots](#rhythm-and-shots)
- [The timeline](#the-timeline)
- [Several cameras](#several-cameras)
- [Exporting](#exporting)
- [What it needs](#what-it-needs)
- [How it works](#how-it-works)
- [Models and licences](#models-and-licences)
- [How well it does](#how-well-it-does)
- [Limitations](#limitations)
- [When something goes wrong](#when-something-goes-wrong)

## Using it

Speaker View is a page of its own, between Cuts & Subtitles and Edit (Ctrl+6). It has its
own videos: nothing opened on the other pages appears here.

1. **Add the recording.** Choose **One camera** or **Several cameras**, then
   **Add video** (or Ctrl+O, or drop the files on the window). These are files on
   your computer; links aren't taken here. One camera may show two people or
   more, also with cuts already in it.
2. **Install the models**, the first time: **Install now** downloads about 37 MB,
   and ONNX Runtime (about 23 MB) if **Remove background** hasn't brought it
   already. After that, everything works without the internet.
3. **Choose how it looks:** the aspect ratio (9:16, 4:5, 1:1 or 16:9) and size, how
   often the picture changes (**Calm**, **Natural**, **Lively**), how near people
   are (**Near**, **Medium**, **Far**), and how long someone speaks before they
   are shown. **Speaker detection** off keeps the whole scene; **Auto reframing**
   off shows each camera's whole picture. **Smart transitions**, how many people
   speak and how long it waits are under **More options**. Changed later, these
   decide the shots anew at once, without another analysis.
4. **Analyse video.** Each step shows how far it really is: taking the sound
   out, lining up the cameras, telling voices apart, finding faces and who of
   them speaks, deciding the shots. A step whose length isn't known shows none.
   **Cancel analysis** stops all of it. If you know how many people speak, say so
   under **More options**, **Speakers**: it helps in noisy recordings.
5. **Look at the result.** **Original** is the camera with its faces marked,
   **Result** the video that is made. Both play from the original files; nothing is
   rendered for it, and the export uses the same frames. Drag the line between
   them to give one more room; a double click puts it back. In a narrow window
   one is under the other.
6. **Export.**

What was found is kept for 30 days in Cliptera's data folder (`director/`), with
the changes you made. Open the same unchanged files again and it is all there.

## Who is heard and who is seen

A voice and a face are two different findings, and the **Results** tab keeps them
apart:

- **Audio speakers** are the voices that were told apart, as Speaker A, Speaker B
  and so on. Each says how often and how long it speaks, how clearly its voice
  stood out, how strong the match with a face is, and for how much of what it
  says that face is known. A voice may have no face.
- **Detected people** counts everyone seen for more than a moment: the speakers
  whose faces are known, and the others.
- **Other detected faces**, closed at first, lists those who are seen but not
  heard, as Face C, Face D and so on. A listener is never called a speaker, never
  gets speech, and the picture never goes to them by itself; you can still show them by
  hand. Faces seen for less than 3 seconds, or 2 % of the recording, are only
  counted.

Type a name over any of them; it stays in this project. Speaker View doesn't
recognize anyone and doesn't look anyone up.

A face goes to a voice when its mouth moves while that voice is heard alone, and
clearly less while others are heard. Where that is too weak to be acted on, the
picture says **Maybe Speaker B** and nobody is framed for it. If you know better,
open the **Shot** tab and say **whose face it is**: that counts more than anything
found, and the shots are decided again, except those made by hand.

## How sure it is

Four things are measured separately. None of them says how often Speaker View is
right: that takes somebody who knows the answers, as [below](#how-well-it-does).
They say how clear the evidence was. The page shows a word; a click on a measure
shows its number and what it means.

| Measure | What it is |
| --- | --- |
| **Voice separation** | The share of overlapping windows of sound that agree on who speaks, over all speech. By sound alone |
| **Speaking-face detection** | How far from a coin toss the model was about each mouth seen while someone was heard: the mean of \|2p − 1\|, where p is how likely that mouth makes the sound |
| **Voice-to-face association** | How strong the evidence is that the faces given to the speakers are theirs, over the time these are seen. It grows with how long a face is seen speaking, so short shots keep it low although every face may be right |
| **Association coverage** | The share of all speech during which the speaker's face is in a usable picture and known well enough to be framed |

With several cameras, **Cameras in time** says how well the one that fits least fits
the master sound.

| Word | From | What Speaker View does |
| --- | --- | --- |
| High | 0.75 | Frames the person |
| Moderate | 0.5 | Frames the person |
| Low | 0.35 | Frames the person, but a surer picture is worth more |
| Unresolved | below, or nothing to go by | Frames nobody: the whole scene is shown |

What can't be measured, such as the match of a voice without a face, is shown as
missing and not as 0.

**Uncertain parts** are where somebody speaks who can't be framed: no face goes with
the voice, the face isn't in the picture, it isn't sure enough whose it is, or only
a camera shows it that can't be used. They are counted under Results and marked in
amber on the timeline. **Check the next one** goes from one to the next.

## Rhythm and shots

Speaker View rates every possible picture ten times a second and takes the best way
through the whole recording. A change has a price, so nobody is cut to for a short
"yes", and a new speaker is shown once they really take over.

| Rhythm | Its own changes are apart by | Price of a change |
| --- | --- | --- |
| Calm | 5 s or more | 3.0 |
| Natural | 3 s or more | 1.8 |
| Lively | 1.4 s or more | 0.6 |

(The price is in seconds of a better picture.) All three follow the same rules about
who may be framed.

- **Where the recording itself cuts,** the viewer sees another picture anyway. A
  change there costs 0.35 of the price, and staying with the same person nothing.
  Only between two such cuts may a shot be shorter than the rhythm allows.
- **Shots are merged** when one follows another with the same camera, the same
  people and nearly the same frame (its middle within 8 % of its size, its height
  within 12 %). A change of speaker or camera is never merged away, nor is a shot
  changed by hand.
- **A change is a glide** only within one uncut picture that keeps somebody in it.

**Shots in numbers** gives their average, median and shortest length, changes a
minute, how many show the whole scene or several people, and how many changes are the
recording's own cuts. If many shots are short, a line says whether that comes from the
recording or from the rhythm.

## The timeline

Four rows: who speaks, which camera is shown, who is framed, and how each shot
begins (a thin line is a cut, faint where the recording itself cuts, a wide one a
glide). Shots of several people and of the whole scene have a sign and a colour of
their own. Click a shot to select it; the **Shot** tab says when it starts and ends,
why it was chosen, how sure that is, what of the picture is shown and how it begins.
Rest the pointer on a shot, however short, and the same is told in brief.

**Ctrl and the wheel** zoom where the pointer is, the wheel alone moves along. Two
buttons show the selected shot (or the marked part) and the whole recording. The
names of the rows stay where they are.

**Automatic** decides every shot. **Allow manual edits** unlocks them, and the
first change by hand switches to **Manual**:

- another camera, one person, several, or the **Whole scene**
- **Split** (S), **Merge** with the next shot, and where a shot starts or ends,
  dragged or typed
- a cut or a glide
- the frame itself: drag it on the left picture, its corner to come closer, and
  let it move from the playhead on
- **Look again**, which analyses only the selected shot, or the marked part, anew
- **Reset**, which brings back the automatic shots

Every change can be undone and redone (Ctrl+Z, Ctrl+Shift+Z). I and O mark the
part to export, Shift+Left and Shift+Right go from shot to shot. **Make another
version** decides everything again in another rhythm; undo brings the last one
back.

## Several cameras

Add two files or more; there is no fixed number. Their names and order don't
matter, and they may have started and stopped at different times. One of them is
the master: its sound is the video's, and its time the project's. Choose another
one with **Use its sound**.

The others are lined up with it, in this order:

1. **Time code** in the files, checked with the sound where there is some.
2. **Sound.** Loudness gives the rough place, the waveform itself the exact one,
   compared at nine places along the recording. If one clock runs a little faster
   than the other, that shows there, and is corrected for the whole length.
3. **By hand:** type when the camera starts, in seconds of the master.

A camera that can't be lined up surely is said to be so and **isn't shown** until
you set its start. Nothing is guessed. Cameras without sound and time code
always need step 3.

## Exporting

**Export** renders the marked part, or everything, as H.264 and AAC in MP4,
through the same encoding as the rest of Cliptera: on the graphics card where that
works, else on the processor, which also takes over if the card fails. Shape,
resolution, frame rate, **Best** or **Smaller file**, loudness, name and folder can
be chosen. The sound is one unbroken track of the master, so it can't shift at a
cut. When it is done, the file is checked with ffprobe (size, length, sound), and
only then given its name. A cancelled or failed export leaves nothing behind.

Then: **Show in folder**, **Open in Edit**, or **Make another version**.

There is no estimate of the file's size: it is encoded for a quality, and how
large that gets depends on the pictures.

## What it needs

- **Processor:** any the rest of Cliptera runs on. All models run on it.
- **Graphics card:** not needed. It is used to play, decode and encode video as
  everywhere in Cliptera, not for the analysis; see
  [below](#why-the-analysis-runs-on-the-processor).
- **Memory:** 0.5 GB for a recording of five minutes with one camera, 0.8 GB with
  five, measured; FFmpeg's own comes on top. An hour of sound
  adds about 0.1 GB.
- **Disk:** 37 MB for the models, 23 MB (to download) for ONNX Runtime. Analyses
  are small: 0.3 to 1 MB for five minutes.

## How it works

All of it is Rust. FFmpeg and ffprobe, which Cliptera has anyway, decode and
encode. No other language or program takes part.

```
sound ──► who speaks when ─────────────┐
      └─► cameras in time ──┐          ├─► people ──► shots ──► frames ──► video
pictures ► faces ► tracks ──┴► speaks? ┘  (voice + face)
```

| Step | What happens | Where |
| --- | --- | --- |
| Voices | Windows of ten seconds, one every two seconds; in each, up to three people, two of them at once. Every voice becomes a vector; these are grouped (agglomerative clustering, then VBx over PLDA) into people. Overlapping speech is kept as such | `domain/director/voices.rs`, `infrastructure/director/voices.rs` |
| Cameras | Cross-correlation of loudness, then of the waveform | `domain/director/synchronization.rs` |
| Faces | Found five times a second, followed from one look to the next, never across a cut. A cut is located to the very frame | `infrastructure/director/watcher.rs`, `domain/director/tracking.rs` |
| Who speaks | LR-ASD sees the mouth at 25 pictures a second together with the sound of the same moment, and says how likely it is that this face makes it. Moving lips alone don't count | `infrastructure/director/{lrasd,watcher}.rs` |
| People | A voice gets the face that speaks when it is heard alone, on each camera by itself; the cameras have to agree. A face that keeps still while a voice is heard never gets it, nor does one whose mouth moves the same whoever speaks. Every face of a voice has a certainty of its own | `domain/director/cast.rs` |
| Measures | [How sure it is](#how-sure-it-is), from the same findings the shots are decided from | `domain/director/measures.rs` |
| Shots | Every possible picture is rated ten times a second; dynamic programming finds the best way through the whole recording, where each change has a price and a shot a least length | `domain/director/shots.rs` |
| Frames | The crop stays still until somebody really moves, then glides. Hair, chin and shoulders stay inside, with the eyes a little above the middle. Two people who sit far apart get half of the picture each | `domain/director/crop.rs` |

**Nobody is chosen on a guess.** Where it isn't sure enough who speaks, where that
person isn't seen, or where several speak at once, the whole scene or the group
is shown, and the shot says why.

The page, its controller and its state don't know the models:
`services/director.rs` has the `DirectorBackend` port, `infrastructure/director`
implements it. `AutoEdit` of Cuts & Subtitles and Edit know nothing of it.

Libraries it adds: none beside [`ort`](https://ort.pyke.io) 2.0.0-rc.15
(MIT or Apache-2.0), which **Remove background** uses too. It loads ONNX
Runtime 1.32.0 (MIT) when the first analysis or setup starts, not when Cliptera
does. LR-ASD is published as PyTorch weights; `checkpoint.rs` reads that file
without running anything in it, and `lrasd.rs` builds the network from it.

### Why the analysis runs on the processor

A graphics card was looked into on a Quadro P1000 (4 GB, Pascal). ONNX Runtime
1.32 for CUDA 12.9 from conda-forge, the source Cliptera uses, needs cuDNN 9.29,
whose package asks for an architecture of 7.5 or newer (Turing, such as RTX 20);
the P1000 has 6.1. It would also be a download of well over a gigabyte, against
60 MB. So it was not built in, and nothing was measured on the card. The analysis
is written so that it needs none.

## Models and licences

Cliptera neither contains these files nor passes them on. **Install now** gets
each from those who publish it, always the same version, over HTTPS, and checks
it against a SHA-256 written into Cliptera. They are in `tools/director/`, beside
a `MODELS.txt` with the source, licence and checksum of each.

| Model | For | Size | Licence | By |
| --- | --- | --- | --- | --- |
| [YuNet](https://huggingface.co/opencv/face_detection_yunet) (2023mar) | Finding faces | 0.2 MB | MIT | Shiqi Yu and others, OpenCV |
| [LR-ASD](https://github.com/Junhua-Liao/LR-ASD) (`pretrain_AVA`) | Whose mouth goes with the voice | 3.4 MB | MIT | Junhua Liao and others |
| [pyannote segmentation 3.0](https://huggingface.co/pyannote/segmentation-3.0), as ONNX | When how many speak | 5.9 MB | MIT | Hervé Bredin and others, CNRS |
| [WeSpeaker ResNet34-LM](https://github.com/wenet-e2e/wespeaker), as ONNX | Telling voices apart | 26.9 MB | CC BY 4.0 | WeSpeaker |
| [pyannote community-1](https://huggingface.co/pyannote/speaker-diarization-community-1) PLDA | How much voices differ | 0.3 MB | CC BY 4.0 | Hervé Bredin and others |

The ONNX files of the last three are those of
[speakrs-models](https://huggingface.co/avencera/speakrs-models), at a pinned
commit.

**Data they were trained on.** LR-ASD's weights were trained on
[AVA-ActiveSpeaker](https://research.google.com/ava/download.html) by Google,
whose annotations are under CC BY 4.0; they describe films on YouTube that belong
to others. WeSpeaker's were trained on VoxCeleb (CC BY 4.0). LR-ASD's repository
is under MIT and holds the weights, and states no other terms for them. Whoever
wants to pass the weights on, rather than have them downloaded as here, should
clear that with their authors first.

Please cite, when you publish work that rests on them:

- J. Liao, H. Duan, K. Feng, W. Zhao, Y. Yang, L. Chen, Y. Chen: *LR-ASD:
  Lightweight and Robust Network for Active Speaker Detection*, IJCV 2025.
- J. Roth, S. Chaudhuri, O. Klejch and others: *AVA-ActiveSpeaker: An
  Audio-Visual Dataset for Active Speaker Detection*, ICASSP 2020.
- A. Plaquet, H. Bredin: *Powerset multi-class cross entropy loss for neural speaker
  diarization*, Interspeech 2023.
- H. Bredin: *pyannote.audio 2.1 speaker diarization pipeline: principle, benchmark,
  and recipe*, Interspeech 2023.
- H. Wang and others: *WeSpeaker: A Research and Production oriented Speaker
  Embedding Learning Toolkit*, ICASSP 2023.
- W. Wu, H. Peng, S. Yu: *YuNet: A Tiny Millisecond-level Face Detector*,
  Machine Intelligence Research 2023.

## How well it does

Measured in December 2026 on one laptop: Core i7-8850H (6 cores), 32 GB,
Quadro P1000, Fedora 45, Cliptera built with optimisation. These are few
recordings. They show that it works and where it doesn't; they are no benchmark.
`tests/director_evaluation.rs` prints most of these numbers for any recording with
a text file that says who spoke when.

**Recordings**

| | What | Genuine? |
| --- | --- | --- |
| A | An edited interview in English, 276 s, 1080p, one file with about 75 shots, two people and a third voice for a moment | Yes |
| B | A meeting in English from the [AMI corpus](https://groups.inf.ed.ac.uk/ami/corpus/) (ES2002a, CC BY 4.0), 300 s: four people, one camera for the room and one for each of them, 352×288 pictures | Yes, with real cameras and microphones. **Their start times were made** by cutting each file at a known moment |
| C | Two Arabic recordings, 38 and 93 s | Yes |
| D | The second camera of A, made from its own picture | **Synthetic:** for testing the steps, never counted below as synchronization |

**Voices** (diarization error: the share of speech that is missed, invented or
given to the wrong voice)

| Recording | Error | Against |
| --- | --- | --- |
| A | 1.2 % | Another diarization program's answer, not a person's |
| B, by a microphone on the table | 22.7 %; 16.6 % if 0.25 s around each change don't count | The corpus's own annotations |

In B, three voices were told apart, not four: the fourth person speaks for eight
seconds in five minutes. Of 12.6 seconds of laughter without words, 2.5 were taken
for speech.

**Who of those seen speaks** (picture by picture)

| Recording | Precision | Recall | Pictures |
| --- | --- | --- | --- |
| A, close-ups | 0.92 | 0.90 | 3,341, labelled by hand |
| A, two people at once | 0.80 | 0.83 | 2,462, labelled by hand |
| B, the two close-ups with enough speech | 0.63 and 0.93 | 0.64 and 0.50 | 1,383 and 872 looks |

Photographs shown while somebody speaks over them (C) were never taken for
speakers.

**The right voice for the right face.** In A, the faces that were sure enough to be
framed belonged to the voice for 98.6 % of the 231 s they are seen. Of the 75 s of
faces marked only as possible, 82.6 % were right; nobody is framed for these. In both
Arabic recordings with people in the picture, each voice got its own face.

**What is shown while exactly one person speaks and can be seen** (A for 155 s, B for
94 s)

| Recording | That person | The whole scene | Somebody else |
| --- | --- | --- | --- |
| A, Calm | 81.1 % | 13.6 % | 5.2 % |
| A, Natural | 81.8 % | 16.6 % | 1.6 % |
| A, Lively | 81.6 % | 17.4 % | 1.0 % |
| B, Natural | 91.7 % | 8.3 % | 0 % |

An earlier version framed people on weaker evidence. With the same labels, it showed
the speaker of A for 88.8 % of the time and somebody else for 3.7 % (Natural): fewer
wrong pictures now cost more wide ones. Calm stays on a listener a little longer rather
than cut away and back.

In B the face of whoever speaks was found on their own camera for 94 of the 197
seconds in which one person speaks; the rest of the time they look down or away, or
their camera isn't used, and the room is shown.

**Shots**

| | Calm | Natural | Lively |
| --- | --- | --- | --- |
| A, with 72 cuts of its own | 53 (5.2 s on average) | 63 (4.4 s) | 66 (4.2 s) |
| B, never cut | 9 | 9 | 17 |
| A generated talk of three people, 60 turns of 1 to 9 s | 34 | 52 | 60 |

An edited recording leaves the rhythm little to decide: nearly every change in A is
at one of its own cuts.

**Cameras in time**, B, real microphones: two of the four close-ups were 3.2 and
3.3 ms off. For the other two Cliptera said that it wasn't sure, and left them out:
their microphones belong to people who hardly speak or are hard to hear from the
table. A drift of one clock against the other was tested only with generated
recordings.

**Frames and rendering**, generated recordings: at 81 points of each picture the
video shows the same place as the preview, within 2 % of the camera's picture, in all
four shapes, for one person, two people and the whole scene. While a crop glides it is
within 1.5 % at every frame. Cuts are on the exact frame, and the sound is within
0.03 s.

**Speed**

| | Took |
| --- | --- |
| Analysing A (276 s, one 1080p camera) | 105 to 131 s: 0.4 to 0.5 of its length |
| Analysing B (300 s, five small pictures) | 168 s: 0.56 of its length (329 s with four threads for each model) |
| Deciding all shots of an hour again, and measuring them | about 0.1 s |
| A 12 s reel in 1080×1920 with NVENC | 4.5 s |
| 60 s of A as 1080×1920 | 21 to 27 s |
| Memory of Cliptera at most | 470 MB (A), 840 MB (B) |
| Memory of the graphics card for the analysis | none |
| The page with an hour on its timeline (960 shots) | 34 ms a picture, against 25 ms with a minute and 52 ms with three hours, drawn by the processor in 1920×1080 |

The laptop gets hot and then slows itself down, so the same analysis took
between 92 and 182 s. With three threads for each model instead of four it was
both faster and cooler; that is what Cliptera uses on such a processor.

**Tests.** Two and three speakers with one camera, several cameras, other starts,
drift, cameras without sound, overlapping speech, long pauses, noise, music,
laughter, somebody leaving or hidden, low certainty, missing or broken models,
cancelling, a broken render and the check of the output are covered by tests with
generated recordings or data.

**Not validated with genuine recordings:** a produced podcast with several modern
cameras, cameras with time code, clocks that drift, music under speech, more than four people, and anything longer than five minutes.

## Limitations

- **A microphone far away** makes voices harder to tell apart. Choose the best
  sound as the master.
- **Somebody who speaks only for a few seconds** may be taken for someone else.
- **Recordings cut every few seconds** give each face little time to be matched, so
  more of them stay unresolved and more wide pictures are shown. Say whose face it is,
  or choose the shot by hand.
- **Shots changed by hand are never decided again** by themselves. To get those of a
  newer version or another rhythm, choose **Automatic** or **Reset**.
- **Small, dark or turned faces** are often not found; then the whole scene is
  shown.
- **The same person on two cameras** is recognized by voice alone. Who never
  speaks is listed once for each camera.
- **Overlapping speech:** at most two at a time are heard.
- It knows nothing of what is said, and doesn't look for the best moments.
- Glides are only within one uncut shot of one camera, and at most two people are
  shown beside each other.
- HDR recordings are treated like any others by the export.

## When something goes wrong

| What you see | What to do |
| --- | --- |
| **Not sure when it starts: set it yourself** | Type the camera's start in seconds. To find it, look for a clap or a word on both |
| The wrong person is shown | Choose the number of speakers and analyse again, or correct the shot by hand |
| One person appears as two | The same: choose the number of speakers |
| Nearly always the whole scene | **How sure it is** and the uncertain parts tell why: no face found, or voices that couldn't be matched to faces |
| A face has the wrong name | Select its shot and say **whose face it is** |
| Too many cuts, or too few | **Calm** or **Lively** |
| Speaker View isn't installed, or a model is broken | **Install now** gets what is missing. A file that fails its check is never used |
| The analysis is slow | Close other heavy programs. Cancelling and starting again goes through the recording anew |

Back to the [user guide](user-guide.md) or the [README](../README.md).
