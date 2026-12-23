//! Edit on real tools: ffprobe reads files, FFmpeg takes thumbnails and
//! renders the timeline.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;

use super::auto_edit::{execute, filter_path, rendered_seconds};
use super::cutout::{self, Scene};
use super::encoder::{Tries, VideoEncoder};
use super::output::{self, OutputWorkspace};
use super::process::{self, ProcessSpec};
use super::session;
use crate::domain::editor::{
    placed, texts_ass, Asset, AssetKind, BlurBox, EditClip, EditProject, Entrance, Layer, Part,
    MIN_LENGTH, MUSIC_FADE,
};
use crate::domain::media::{file_name_lossy, has_image_extension, is_gif, Rational};
use crate::services::background::BoxFuture;
use crate::services::editor::{
    EditorBackend, ExportReporter, ExportRequest, ImportRequest, MediaKeeper, Pictures,
    PicturesRequest, ThumbsRequest,
};
use crate::services::playback::VideoFrame;

const THUMB: (u32, u32) = (128, 72);
/// Every clip of a part is an open decoder.
const CLIPS_PER_PART: usize = 8;
const THUMB_TIMEOUT: Duration = Duration::from_secs(20);
const RENDER_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, Default)]
pub struct Editor;

impl EditorBackend for Editor {
    fn import(&self, request: ImportRequest) -> BoxFuture<Result<Asset, String>> {
        Box::pin(async move { import(&request).await })
    }

    fn thumb(&self, request: &ThumbsRequest, index: usize) -> BoxFuture<Option<VideoFrame>> {
        let request = request.clone();
        Box::pin(async move { thumb(&request, index).await })
    }

    fn pictures(&self, request: PicturesRequest) -> BoxFuture<Option<Pictures>> {
        Box::pin(async move { pictures(&request).await })
    }

    fn export(
        &self,
        request: ExportRequest,
        report: ExportReporter,
    ) -> BoxFuture<Result<PathBuf, String>> {
        Box::pin(async move { export(&request, &report).await })
    }
}

#[derive(Deserialize)]
struct Shape {
    #[serde(default)]
    streams: Vec<ShapeStream>,
}
#[derive(Deserialize)]
struct ShapeStream {
    sample_aspect_ratio: Option<String>,
    #[serde(default)]
    side_data_list: Vec<ShapeSide>,
    #[serde(default)]
    disposition: ShapeDisposition,
}
#[derive(Deserialize)]
struct ShapeSide {
    rotation: Option<f64>,
}
#[derive(Deserialize, Default)]
struct ShapeDisposition {
    #[serde(default)]
    attached_pic: u8,
}

pub async fn import(request: &ImportRequest) -> Result<Asset, String> {
    if !tokio::fs::metadata(&request.path)
        .await
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("not a file".into());
    }
    if has_image_extension(&request.path) {
        return picture(request).await;
    }
    let media = output::probe(&request.ffprobe, &request.path).await?;
    let duration = media
        .duration
        .map(|d| d.as_secs_f64())
        .filter(|d| *d >= MIN_LENGTH)
        .ok_or("its duration is unknown")?;
    let size = match media.resolution().filter(|(w, h)| *w > 0 && *h > 0) {
        Some(size) => shown_size(request, size).await,
        None => None,
    };
    if size.is_none() && !media.has_audio() {
        return Err("it has no video or sound".into());
    }
    Ok(Asset {
        id: request.id,
        path: request.path.clone(),
        name: file_name_lossy(&request.path),
        duration,
        kind: AssetKind::Video,
        size,
        frame_rate: media.frame_rate().filter(|_| size.is_some()),
        has_audio: media.has_audio(),
        kept: None,
    })
}

#[derive(Deserialize)]
struct PictureProbe {
    #[serde(default)]
    streams: Vec<PictureStream>,
    format: Option<PictureFormat>,
}
#[derive(Deserialize)]
struct PictureStream {
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
}
#[derive(Deserialize)]
struct PictureFormat {
    duration: Option<String>,
}

/// A picture, or a GIF, which moves: what goes on top of the video.
async fn picture(request: &ImportRequest) -> Result<Asset, String> {
    let spec = ProcessSpec::new(&request.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg("stream=width,height,avg_frame_rate:format=duration")
        .args(["-of", "json"])
        .arg(&request.path);
    let out = process::run(&spec, Duration::from_secs(30))
        .await
        .map_err(|e| e.to_string())?;
    let probe: PictureProbe = serde_json::from_slice(&out.stdout)
        .ok()
        .filter(|_| out.status.success())
        .ok_or("it is not a picture")?;
    let stream = probe
        .streams
        .into_iter()
        .next()
        .ok_or("it is not a picture")?;
    let size = stream
        .width
        .zip(stream.height)
        .filter(|(w, h)| *w > 0 && *h > 0)
        .ok_or("it is not a picture")?;
    let duration = probe
        .format
        .and_then(|f| f.duration)
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d >= MIN_LENGTH);
    // A GIF of one picture is still.
    let (kind, duration) = match duration {
        Some(duration) if is_gif(&request.path) => (AssetKind::Gif, duration),
        _ => (AssetKind::Image, 0.0),
    };
    let frame_rate = stream
        .avg_frame_rate
        .and_then(|rate| Rational::parse(&rate))
        .filter(|rate| kind == AssetKind::Gif && (1.0..=120.0).contains(&rate.as_f64()));
    Ok(Asset {
        id: request.id,
        path: request.path.clone(),
        name: file_name_lossy(&request.path),
        duration,
        kind,
        size: Some(size),
        frame_rate,
        has_audio: false,
        kept: None,
    })
}

/// The size as shown: phones store turned pictures, some recordings have
/// pixels that aren't square. `None` for a song's cover picture.
async fn shown_size(request: &ImportRequest, (w, h): (u32, u32)) -> Option<(u32, u32)> {
    let spec = ProcessSpec::new(&request.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg("stream=sample_aspect_ratio:stream_disposition=attached_pic:stream_side_data=rotation")
        .args(["-of", "json"])
        .arg(&request.path);
    let shape = process::run(&spec, Duration::from_secs(30))
        .await
        .ok()
        .and_then(|out| serde_json::from_slice::<Shape>(&out.stdout).ok())
        .and_then(|shape| shape.streams.into_iter().next());
    let Some(shape) = shape else {
        return Some((w, h));
    };
    if shape.disposition.attached_pic == 1 {
        return None;
    }
    let ratio = shape
        .sample_aspect_ratio
        .and_then(|text| Rational::parse(&text.replace(':', "/")))
        .map_or(1.0, Rational::as_f64);
    let w = ((f64::from(w) * ratio).round() as u32).max(2);
    let turned = shape
        .side_data_list
        .iter()
        .find_map(|side| side.rotation)
        .is_some_and(|r| (r.abs() / 90.0).round() as i64 % 2 == 1);
    Some(if turned { (h, w) } else { (w, h) })
}

pub async fn thumb(request: &ThumbsRequest, index: usize) -> Option<VideoFrame> {
    let (w, h) = THUMB;
    let spec = ffmpeg(&request.ffmpeg)
        // Keyframes are close enough and much faster.
        .args(["-noaccurate_seek", "-ss", &seconds(request.time(index))])
        .arg("-i")
        .arg(&request.path)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf"])
        .arg(format!(
            "scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"
        ))
        .args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
    let out = process::run(&spec, THUMB_TIMEOUT).await.ok()?;
    (out.status.success() && out.stdout.len() == (w * h * 4) as usize).then_some(VideoFrame {
        width: w,
        height: h,
        rgba: out.stdout,
    })
}

/// A picture's frames for the preview, see-through where it is: one, or a
/// GIF's at a steady rate.
pub async fn pictures(request: &PicturesRequest) -> Option<Pictures> {
    let (w, h) = request.shown_size();
    let (rate, count) = request.frames();
    let filter = match request.kind {
        AssetKind::Gif => format!("fps={rate:.6},scale={w}:{h}"),
        _ => format!("scale={w}:{h}"),
    };
    let spec = ffmpeg(&request.ffmpeg)
        .arg("-i")
        .arg(&request.path)
        .args(["-map", "0:v:0", "-frames:v", &count.to_string(), "-vf"])
        .arg(filter)
        .args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
    let out = process::run(&spec, THUMB_TIMEOUT).await.ok()?;
    let size = (w * h * 4) as usize;
    if !out.status.success() || out.stdout.len() < size {
        return None;
    }
    let frames = out
        .stdout
        .chunks_exact(size)
        .map(|rgba| VideoFrame {
            width: w,
            height: h,
            rgba: rgba.to_vec(),
        })
        .collect();
    Some(Pictures { rate, frames })
}

/// Seconds that sum up without drift: each clip gets the whole frames between
/// where it starts and where it ends.
struct Piece<'a> {
    clip: &'a EditClip,
    asset: &'a Asset,
    frames: u64,
    /// The hook's flash that opens it.
    entrance: Option<Entrance>,
    /// The parts of its picture put on top of the video, lowest layer first.
    parts: Vec<PiecePart>,
    /// Its file says its colours are HD's: see [`EditClip::look`].
    hd: bool,
}

/// A part of one piece's picture.
struct PiecePart {
    /// Its layer's place among the export's.
    layer: usize,
    part: Part,
    /// The frames of the piece it shows in: from, and up to.
    frames: (u64, u64),
    /// Where the person in it is, as a video, once that was found out.
    mask: Option<PathBuf>,
}

impl Piece<'_> {
    /// Just before the frame nearest to the cut. Frames then fall where the
    /// output's do; halfway between, rounding would double some and drop others.
    fn start(&self) -> f64 {
        let start = self.clip.start;
        self.asset.frame_rate.map_or(start, |rate| {
            ((start * rate.as_f64()).round() - 0.1).max(0.0) / rate.as_f64()
        })
    }

    /// What of its file is read: a little more than needed, as the graph cuts
    /// exactly.
    fn read(&self) -> (f64, f64) {
        (self.start(), self.clip.end - self.clip.start + 0.5)
    }

    /// Filters that make exactly its frames, still as they are in the file. A
    /// picture that ends early holds its last frame.
    fn pictures(&self, rate: Rational) -> String {
        let length = self.frames as f64 / rate.as_f64();
        format!(
            "setpts=PTS/{:.6},fps={}:start_time=0,\
             tpad=stop_mode=clone:stop_duration={length:.6},trim=end_frame={},\
             setpts=PTS-STARTPTS",
            self.clip.speed,
            rate.ratio(),
            self.frames
        )
    }

    fn picture_size(&self) -> (u32, u32) {
        self.clip
            .upright_size(self.asset.size.unwrap_or((1920, 1080)))
    }

    /// Its fades, after other filters: to black, or to nothing.
    fn fades(&self, rate: Rational, to_nothing: bool) -> String {
        let length = self.frames as f64 / rate.as_f64();
        let (fade_in, fade_out) = self.clip.fades();
        let alpha = if to_nothing { ":alpha=1" } else { "" };
        let mut fades = String::new();
        if fade_in > 0.0 {
            fades.push_str(&format!(",fade=t=in:st=0:d={fade_in:.6}{alpha}"));
        }
        if fade_out > 0.0 {
            let start = length - fade_out;
            fades.push_str(&format!(",fade=t=out:st={start:.6}:d={fade_out:.6}{alpha}"));
        }
        fades
    }

    /// The chain that makes its sound, `[a{i}]`, as long as its pictures.
    fn sound(&self, i: usize, rate: Rational) -> String {
        let length = self.frames as f64 / rate.as_f64();
        if !self.asset.has_audio {
            return format!(
                "anullsrc=r=48000:cl=stereo,atrim=duration={length:.6},\
                 aformat=sample_fmts=fltp[a{i}];"
            );
        }
        let (fade_in, fade_out) = self.clip.fades();
        let mut chain = format!(
            "[{i}:a:0]aresample=async=1:first_pts=0{},volume={:.3}",
            tempo(self.clip.speed),
            self.clip.volume
        );
        if fade_in > 0.0 {
            chain.push_str(&format!(",afade=t=in:st=0:d={fade_in:.6}"));
        }
        if fade_out > 0.0 {
            let start = length - fade_out;
            chain.push_str(&format!(",afade=t=out:st={start:.6}:d={fade_out:.6}"));
        }
        chain.push_str(&format!(
            ",aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,\
             apad=whole_dur={length:.6},atrim=duration={length:.6},\
             asetpts=PTS-STARTPTS[a{i}];"
        ));
        chain
    }

    /// Finds the person in each part shown without its background. Whether
    /// anybody was in all of them.
    async fn cut_out(
        &mut self,
        ffmpeg: &Path,
        rate: Rational,
        folder: &Path,
        number: usize,
        tell: &(impl Fn(Option<f32>) + Clone + Send + 'static),
    ) -> Result<bool, String> {
        let mut everywhere = true;
        for at in 0..self.parts.len() {
            let PiecePart { part, frames, .. } = self.parts[at];
            if !part.cut_out {
                continue;
            }
            let (from, to) = frames;
            let seconds =
                |frame: u64| self.clip.start + frame as f64 / rate.as_f64() * self.clip.speed;
            let (w, h) = self.picture_size();
            let upright = self.clip.upright();
            let scene = Scene {
                ffmpeg,
                input: self.asset.file(),
                part: Some(self.read()),
                pictures: format!(
                    "{},trim=start_frame={from}:end_frame={to},setpts=PTS-STARTPTS,{upright}",
                    self.pictures(rate)
                ),
                picture: format!("{upright},scale={w}:{h}"),
                resolution: (w, h),
                moments: cutout::spread(seconds(from), seconds(to) - seconds(from)),
                rate,
                frames: Some((to - from) as f64),
                crop: part.crop,
            };
            let path = folder.join(format!("person{number}-{at}.mkv"));
            if cutout::mask(&scene, &path, tell.clone()).await? {
                self.parts[at].mask = Some(path);
            } else {
                everywhere = false;
            }
        }
        Ok(everywhere)
    }
}

/// A layer's share of one part of the export.
struct PartLayer<'a> {
    /// Its place among the export's layers.
    index: usize,
    asset: &'a Asset,
    /// Where it starts in the part, and how long it shows there.
    offset: f64,
    length: f64,
    /// Where in its file that share begins.
    file_at: f64,
}

/// The layers shown within `from..to` of the export, lowest first.
fn part_layers<'a>(
    project: &'a EditProject,
    layers: &'a [Layer],
    (from, to): (f64, f64),
    frame: f64,
) -> Vec<PartLayer<'a>> {
    layers
        .iter()
        .enumerate()
        .filter(|(_, layer)| layer.part.is_none())
        .filter_map(|(index, layer)| {
            let asset = project.asset(layer.asset).filter(|a| a.has_video())?;
            let (a, b) = (layer.start.max(from), layer.end.min(to));
            // Less than a frame shows nothing.
            if b - a < frame {
                return None;
            }
            Some(PartLayer {
                index,
                asset,
                offset: a - from,
                length: b - a,
                file_at: layer.file_time(a, asset),
            })
        })
        .collect()
}

/// Whether a file says that its colours are HD's (BT.709).
async fn in_hd(ffprobe: &Path, path: &Path) -> bool {
    let spec = ProcessSpec::new(ffprobe)
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=color_space"])
        .args(["-of", "default=nw=1:nk=1"])
        .arg(path);
    let said = process::run(&spec, Duration::from_secs(30)).await;
    said.is_ok_and(|out| out.stdout.trim_ascii() == b"bt709")
}

pub async fn export(request: &ExportRequest, report: &ExportReporter) -> Result<PathBuf, String> {
    // Only a part of the video, or all of it.
    let alone = match request.part {
        Some(layer) => Some(
            request
                .project
                .alone(layer)
                .ok_or("This part is never shown: its video isn't under it")?,
        ),
        None => None,
    };
    let (project, alone) = match &alone {
        Some((project, part)) => (project, Some(*part)),
        None => (&request.project, None),
    };
    let timeline = &project.timeline;
    // The hook's moments, then the video.
    let exported = project.exported();
    let mut canvas = project.canvas();
    let rate = project.frame_rate();
    let fps = rate.as_f64();
    let mut pieces = Vec::new();
    let mut hd = HashMap::new();
    for (index, (clip, start)) in exported.clips.iter().zip(exported.starts()).enumerate() {
        let asset = project
            .asset(clip.asset)
            .ok_or("A clip's file is not in the project")?;
        if !tokio::fs::metadata(asset.file())
            .await
            .is_ok_and(|m| m.is_file())
        {
            return Err(format!("{} was deleted", asset.name));
        }
        if clip.filter.converts() && !hd.contains_key(&asset.id) {
            hd.insert(asset.id, in_hd(&request.ffprobe, asset.file()).await);
        }
        let first = (start * fps).round();
        let last = ((start + clip.length()) * fps).round();
        pieces.push(Piece {
            clip,
            asset,
            frames: (last - first).max(1.0) as u64,
            entrance: exported.entrances[index],
            parts: Vec::new(),
            hd: hd.get(&asset.id).copied().unwrap_or(false),
        });
    }
    if pieces.is_empty() {
        return Err("Put a video on the timeline first".into());
    }
    let mut start = 0;
    for (index, piece) in pieces.iter_mut().enumerate() {
        let (from, to) = (start, start + piece.frames);
        start = to;
        if let Some(part) = alone {
            piece.parts.push(PiecePart {
                layer: 0,
                part,
                frames: (0, piece.frames),
                mask: None,
            });
            continue;
        }
        // Nothing is on top of the hook.
        if index < exported.moments {
            continue;
        }
        for (number, layer) in exported.layers.iter().enumerate() {
            let Some(part) = layer.part.filter(|_| layer.asset == piece.clip.asset) else {
                continue;
            };
            let frame = |seconds: f64| (seconds * fps).round().max(0.0) as u64;
            let (a, b) = (frame(layer.start).max(from), frame(layer.end).min(to));
            if a < b {
                piece.parts.push(PiecePart {
                    layer: number,
                    part,
                    frames: (a - from, b - from),
                    mask: None,
                });
            }
        }
    }
    if let (Some(part), Some(first)) = (alone, pieces.first()) {
        let (w, h) = first.picture_size();
        let (_, _, w, h) = part.crop.pixels(w, h);
        canvas = (w.max(2), h.max(2));
    }
    for layer in &exported.layers {
        let asset = project
            .asset(layer.asset)
            .ok_or("A file on top of the video is not in the project")?;
        if !tokio::fs::metadata(asset.file())
            .await
            .is_ok_and(|m| m.is_file())
        {
            return Err(format!("{} was deleted", asset.name));
        }
    }
    let music = match &timeline.music {
        Some(music) => {
            let asset = project
                .asset(music.asset)
                .ok_or("The music is not in the project")?;
            Some((music, asset))
        }
        None => None,
    };
    let length = |frames: u64| frames as f64 / fps;
    let total = length(pieces.iter().map(|p| p.frames).sum());
    let show = |seconds: f64| {
        let fraction = (seconds / total).clamp(0.0, 1.0);
        report.progress(
            format!("Rendering {:.0}%", fraction * 100.0),
            fraction as f32,
        );
    };

    let people = session::scratch().map_err(|e| e.to_string())?;
    let count = |piece: &Piece| piece.parts.iter().filter(|p| p.part.cut_out).count();
    let wanted: usize = pieces.iter().map(count).sum();
    let (mut done, mut missing) = (0, false);
    for (number, piece) in pieces.iter_mut().enumerate() {
        let here = count(piece);
        if here == 0 {
            continue;
        }
        let (report, before) = (report.clone(), done);
        let tell = move |share: Option<f32>| {
            let share = (before as f32 + share.unwrap_or(0.0)) / wanted as f32;
            let text = format!("Removing the background {:.0}%", share * 100.0);
            report.progress(text, share);
        };
        let everywhere = piece
            .cut_out(&request.ffmpeg, rate, people.path(), number, &tell)
            .await?;
        missing |= !everywhere;
        done += here;
    }
    let found = pieces
        .iter()
        .flat_map(|p| &p.parts)
        .any(|p| p.mask.is_some());
    if alone.is_some_and(|part| part.cut_out) && !found {
        return Err("nobody was found in this part. Draw its box round the whole person".into());
    }
    if missing && alone.is_none() {
        report.note("Nobody was found in a part cut out, so its background stays there");
    }
    let see_through = alone.is_some_and(|part| part.cut_out && part.see_through);
    // MP4 can't be see-through.
    let (container, name) = match see_through {
        true => ("mov", "edited.mov"),
        false => ("mkv", "edited.mp4"),
    };

    let render = async |encoder: &VideoEncoder| -> Result<PathBuf, String> {
        let work = OutputWorkspace::new(request.output.parent().unwrap_or(Path::new(".")))?;
        // Outside the output folder, whose name is the user's and goes nowhere
        // near a filter graph.
        let scratch = session::scratch().map_err(|e| e.to_string())?;
        // The texts' two fonts, beside their documents.
        if !exported.texts.is_empty() {
            super::fonts::write(scratch.path(), &request.fonts.faces())
                .map_err(|e| format!("Cannot write the texts' fonts: {e}"))?;
        }
        let mut list = String::from("ffconcat version 1.0\n");
        let mut done = 0u64;
        for (n, part) in pieces.chunks(CLIPS_PER_PART).enumerate() {
            let frames: u64 = part.iter().map(|p| p.frames).sum();
            let from = length(done);
            let shown = (from, from + length(frames));
            // They begin and end between two frames: at a frame's own time
            // the rounding would decide whether it still shows them.
            let between = (shown.0 + 0.5 / fps, shown.1 + 0.5 / fps);
            let texts = texts_ass(&exported.texts, between, canvas, request.fonts);
            let texts = match texts {
                Some(doc) => {
                    let path = scratch.path().join(format!("{n}.ass"));
                    tokio::fs::write(&path, doc)
                        .await
                        .map_err(|e| e.to_string())?;
                    Some(path)
                }
                None => None,
            };
            let mut spec = ffmpeg(&request.ffmpeg).args(encoder.global_args()).args([
                "-progress",
                "pipe:1",
                "-nostats",
            ]);
            for piece in part {
                let (start, length) = piece.read();
                spec = spec
                    .args(["-ss", &seconds(start), "-t", &seconds(length)])
                    .arg("-i")
                    .arg(piece.asset.file());
            }
            let layers = part_layers(project, &exported.layers, shown, 1.0 / fps);
            for layer in &layers {
                let enough = seconds(layer.length + 0.5);
                spec = match layer.asset.kind {
                    AssetKind::Video => spec.args(["-ss", &seconds(layer.file_at)]),
                    // Repeated as long as it is shown.
                    AssetKind::Gif => spec
                        .args(["-stream_loop", "-1"])
                        .args(["-ss", &seconds(layer.file_at)]),
                    AssetKind::Image => spec.args(["-loop", "1", "-framerate", &rate.ratio()]),
                }
                .args(["-t", &enough])
                .arg("-i")
                .arg(layer.asset.file());
            }
            for mask in part
                .iter()
                .flat_map(|p| &p.parts)
                .filter_map(|p| p.mask.as_ref())
            {
                spec = spec.arg("-i").arg(mask);
            }
            let name = format!("part{n}.{container}");
            let mut filters = match alone {
                Some(shown) => part_graph(shown, part, rate, canvas),
                None => {
                    let on_top = OnTop {
                        all: &exported.layers,
                        files: &layers,
                    };
                    let blurs = blur_filters(&exported.blurs, between, canvas);
                    graph(
                        project,
                        part,
                        &on_top,
                        &blurs,
                        rate,
                        canvas,
                        texts.as_deref(),
                    )
                }
            };
            let (video, codec) = match see_through {
                true => ("[v]", SEE_THROUGH.map(String::from).to_vec()),
                false => (encoder.finish_graph(&mut filters), encoder.codec_args()),
            };
            let spec = spec
                .arg("-filter_complex")
                .arg(filters)
                .args(["-map", video, "-map", "[a]"])
                .args(codec)
                .args(output::keep_rate(Some(rate)))
                .args(["-c:a", "pcm_s16le"])
                .arg(work.path(&name));
            tracing::debug!(command = %spec.display(), "Rendering edit");
            execute(
                &mut Command::from(spec.to_command()),
                RENDER_TIMEOUT,
                |line| {
                    if let Some(seconds) = rendered_seconds(line) {
                        show(from + seconds);
                    }
                },
            )
            .await?;
            list.push_str(&format!("file {name}\n"));
            done += frames;
        }

        report.progress("Finishing", 1.0);
        tokio::fs::write(work.path("parts.txt"), list)
            .await
            .map_err(|e| e.to_string())?;
        // Run inside the folder with bare names: the concat reader treats its
        // list's path as a URL, so `#` or `?` in a folder name would break it.
        let mut spec = ffmpeg(&request.ffmpeg).args(["-f", "concat", "-i", "parts.txt"]);
        let mut sound = String::from("[0:a:0]aresample=async=1,aresample=48000");
        if let Some((music, asset)) = music {
            // Absolute, because the command runs in another folder.
            let path = std::path::absolute(asset.file()).map_err(|e| e.to_string())?;
            spec = spec.args(["-stream_loop", "-1", "-i"]).arg(path);
            // It comes in with the video, after the hook.
            let start = exported.music_start.min(total);
            let played = total - start;
            let mut fade = if music.fade_out {
                let fade = MUSIC_FADE.min(played);
                format!(",afade=t=out:st={:.6}:d={fade:.6}", played - fade)
            } else {
                String::new()
            };
            if start > 0.0 {
                fade.push_str(&format!(",adelay=delays={:.0}:all=1", start * 1000.0));
            }
            sound.push_str(&format!(
                "[clips];[1:a:0]aresample=48000,aformat=channel_layouts=stereo,\
             volume={:.3},atrim=duration={played:.6}{fade}[music];\
             [clips][music]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.95:level=0",
                music.volume
            ));
        }
        sound.push_str("[a]");
        let spec = spec
            .args(["-filter_complex", &sound])
            .args(["-map", "0:v:0", "-c:v", "copy", "-map", "[a]"])
            .args(["-c:a", "aac", "-b:a", "192k"])
            .args(["-movflags", "+faststart", name]);
        let mut command = Command::from(spec.to_command());
        command.current_dir(work.directory.path());
        execute(&mut command, RENDER_TIMEOUT, |_| {}).await?;

        let staged = work.path(name);
        let media = output::verify(&request.ffprobe, &staged, None, false).await?;
        if media.resolution() != Some(canvas) {
            return Err(format!(
                "The exported video is not {}×{} as requested",
                canvas.0, canvas.1
            ));
        }
        let actual = media.duration.map_or(0.0, |d| d.as_secs_f64());
        if (actual - total).abs() > 0.5 {
            return Err(format!(
                "The exported video is {actual:.1} s long, expected {total:.1} s"
            ));
        }
        work.publish(&staged, &request.output)
    };
    let mut tries = Tries::start(&request.ffmpeg).await;
    loop {
        let made = render(tries.encoder()).await;
        if !tries.again(&made) {
            break made;
        }
    }
}

/// ProRes 4444, which video editors read with what is see-through in it.
const SEE_THROUGH: [&str; 8] = [
    "-c:v",
    "prores_ks",
    "-profile:v",
    "4444",
    "-pix_fmt",
    "yuva444p10le",
    "-vendor",
    "apl0",
];

/// Filters that bring the mask in input `mask` to the frames it was made for,
/// `size` large. Files round their frames' times, which would show one's mask
/// with the next.
fn mask_filter(mask: usize, rate: Rational, (w, h): (u32, u32)) -> String {
    format!(
        "[{mask}:v:0]settb={}/{},setpts=N,scale={w}:{h}:flags=bicubic,format=gray,setsar=1",
        rate.denominator, rate.numerator
    )
}

/// One part's clips, of which only `shown` is kept, at its own size: on
/// nothing or on green where its background is taken away.
fn part_graph(shown: Part, part: &[Piece], rate: Rational, size: (u32, u32)) -> String {
    let (w, h) = size;
    let mut graph = String::new();
    let mut joined = String::new();
    let mut mask = part.len();
    for (i, piece) in part.iter().enumerate() {
        let fades = piece.fades(rate, shown.cut_out);
        graph.push_str(&format!(
            "[{i}:v:0]{},{},{},scale={w}:{h}{}",
            piece.pictures(rate),
            piece.clip.upright(),
            shown.crop.crop_filter(),
            piece.clip.look(piece.hd),
        ));
        let found = piece.parts.iter().any(|p| p.mask.is_some());
        // Black, or the green that editors take away; a plane at a time, so
        // that the part's colours stay just as they are.
        let ground = match shown.see_through {
            true => "lutyuv=y=16:u=128:v=128",
            false => "lutyuv=y=173:u=42:v=26",
        };
        match (shown.cut_out, found) {
            (false, _) => graph.push_str(&format!("{fades}[v{i}];")),
            // Nobody in this clip.
            (true, false) => {
                let nothing = match shown.see_through {
                    true => ",format=yuva444p,lutyuv=a=0",
                    false => "",
                };
                graph.push_str(&format!(",format=yuv444p,{ground}{nothing}[v{i}];"));
            }
            (true, true) => {
                let person = mask_filter(mask, rate, size);
                mask += 1;
                // Players that don't know of it show the picture as it is:
                // black where nothing is to be seen, up to the very edge.
                let (hard, end) = match shown.see_through {
                    true => (
                        format!(
                            ",split=2[soft{i}][rough{i}];\
                             [rough{i}]lutyuv=y='if(gt(val,0),255,0)'[mask{i}]"
                        ),
                        format!("[flat{i}];[flat{i}][soft{i}]alphamerge{fades}"),
                    ),
                    false => (format!("[mask{i}]"), String::new()),
                };
                let soft_fades = if shown.see_through {
                    ""
                } else {
                    fades.as_str()
                };
                graph.push_str(&format!(
                    ",format=yuv444p,split=2[part{i}][under{i}];\
                     [under{i}]{ground}[ground{i}];\
                     {person}{hard};\
                     [part{i}][mask{i}]alphamerge{soft_fades}[person{i}];\
                     [ground{i}][person{i}]overlay=format=yuv444{end}[v{i}];"
                ));
            }
        }
        graph.push_str(&piece.sound(i, rate));
        joined.push_str(&format!("[v{i}][a{i}]"));
    }
    format!("{graph}{joined}concat=n={}:v=1:a=1[v][a]", part.len())
}

/// What is on top of one part of the export.
struct OnTop<'a> {
    /// Every layer of the export, lowest first.
    all: &'a [Layer],
    /// Those of other files that show in this part.
    files: &'a [PartLayer<'a>],
}

/// Cuts, shapes and joins one part's clips, puts its layers on top, then
/// draws its texts.
fn graph(
    project: &EditProject,
    part: &[Piece],
    on_top_of: &OnTop,
    blurs: &[String],
    rate: Rational,
    canvas: (u32, u32),
    texts: Option<&Path>,
) -> String {
    let fps = rate.ratio();
    let mut graph = String::new();
    let mut joined = String::new();
    for (i, piece) in part.iter().enumerate() {
        let clip = piece.clip;
        let fit = project.timeline.fit;
        let (pictures, fades) = (piece.pictures(rate), piece.fades(rate, false));
        let tag = i.to_string();
        if piece.parts.is_empty() {
            let picture = clip.picture(canvas, fit, &tag, piece.hd);
            graph.push_str(&format!("[{i}:v:0]{pictures},{picture}{fades}"));
        } else {
            // Its whole picture again for each part of it.
            let copies: String = (0..piece.parts.len())
                .map(|k| format!("[whole{i}-{k}]"))
                .collect();
            graph.push_str(&format!(
                "[{i}:v:0]{pictures},{},split={}[onto{i}]{copies};[onto{i}]null{}{}{fades}",
                clip.upright(),
                piece.parts.len() + 1,
                placed(canvas, fit, &tag),
                clip.look(piece.hd),
            ));
        }
        if let Some(entrance) = &piece.entrance {
            graph.push_str(&entrance_filter(entrance));
        }
        graph.push_str(&format!("[v{i}];"));
        graph.push_str(&piece.sound(i, rate));
        joined.push_str(&format!("[v{i}][a{i}]"));
    }
    let mut on_top = String::new();
    let mut video = String::from("cv");
    // The blurs, on the video under everything put on top of it.
    for (k, blur) in blurs.iter().enumerate() {
        on_top.push_str(&format!(";[{video}]{blur}[bv{k}]"));
        video = format!("bv{k}");
    }
    let mut sounds = Vec::new();
    for (index, layer) in on_top_of.all.iter().enumerate() {
        if layer.part.is_some() {
            let size = project.layer_size(layer).unwrap_or(canvas);
            let place = layer.frame(size, canvas);
            let first_mask = part.len() + on_top_of.files.len();
            for chain in part_chains(part, index, layer, place, rate, first_mask) {
                let k = format!("p{}", on_top.len());
                on_top.push_str(&format!(
                    ";{chain}[{k}];[{video}][{k}]overlay=x={}:y={}:eof_action=pass[o{k}]",
                    place.0, place.1
                ));
                video = format!("o{k}");
            }
            continue;
        }
        let mut files = on_top_of.files.iter().enumerate();
        let Some((k, share)) = files.find(|(_, share)| share.index == index) else {
            continue;
        };
        let input = part.len() + k;
        let (x, y, w, h) = layer.frame(share.asset.size.unwrap_or(canvas), canvas);
        let length = share.length;
        on_top.push_str(&format!(
            ";[{input}:v:0]trim=duration={length:.6},setpts=PTS-STARTPTS,fps={fps},\
             scale={w}:{h},setsar=1,format=rgba"
        ));
        if layer.opacity < 1.0 {
            on_top.push_str(&format!(
                ",colorchannelmixer=aa={:.3}",
                layer.opacity.max(0.0)
            ));
        }
        // Waits for its time, on that very frame: unrounded, FFmpeg cuts it to
        // the one before. Once over, the video goes on without it.
        on_top.push_str(&format!(
            ",setpts=PTS+round({:.6}/TB)[l{k}];\
             [{video}][l{k}]overlay=x={x}:y={y}:eof_action=pass[o{k}]",
            share.offset
        ));
        video = format!("o{k}");
        if share.asset.has_audio && share.asset.kind == AssetKind::Video && layer.volume > 0.0 {
            on_top.push_str(&format!(
                ";[{input}:a:0]aresample=async=1:first_pts=0,volume={:.3},\
                 aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,\
                 atrim=duration={length:.6},asetpts=PTS-STARTPTS,\
                 adelay=delays={:.0}:all=1[s{k}]",
                layer.volume,
                share.offset * 1000.0
            ));
            sounds.push(format!("[s{k}]"));
        }
    }
    let draw = match texts {
        // The fonts lie beside the document.
        Some(path) => format!(
            ";[{video}]ass=filename={}:fontsdir={}[v]",
            filter_path(path),
            filter_path(path.parent().unwrap_or(Path::new(".")))
        ),
        None => format!(";[{video}]null[v]"),
    };
    let sound = match sounds.len() {
        0 => ";[ca]anull[a]".to_owned(),
        n => format!(
            ";[ca]{}amix=inputs={}:duration=first:normalize=0[a]",
            sounds.concat(),
            n + 1
        ),
    };
    // Joined, the video's times are in microseconds, a little off its frames:
    // counted in frames again, all that comes on it is on the very frame.
    format!(
        "{graph}{joined}concat=n={}:v=1:a=1[cj][ca];[cj]settb={}/{}[cv]{on_top}{draw}{sound}",
        part.len(),
        rate.denominator,
        rate.numerator
    )
}

/// A filter for each blur shown within `from..to` of a `canvas`: it blurs its
/// part of the picture, with what is around it as the preview does, while it
/// shows.
fn blur_filters(blurs: &[BlurBox], (from, to): (f64, f64), canvas: (u32, u32)) -> Vec<String> {
    let short = f64::from(canvas.0.min(canvas.1));
    let (cw, ch) = (canvas.0 & !1, canvas.1 & !1);
    let mut filters = Vec::new();
    for blur in blurs {
        let (start, end) = (blur.start.max(from) - from, blur.end.min(to) - from);
        if end - start < 0.01 {
            continue;
        }
        let Some((x, y, w, h)) = blur.frame(canvas) else {
            continue;
        };
        let sigma = blur.spread(short);
        let margin = ((sigma * 3.0).ceil() as u32 + 1) & !1;
        let (mx, my) = (x.saturating_sub(margin), y.saturating_sub(margin));
        let (mw, mh) = ((x + w + margin).min(cw) - mx, (y + h + margin).min(ch) - my);
        let k = filters.len();
        filters.push(format!(
            "split[bk{k}][bs{k}];[bs{k}]crop={mw}:{mh}:{mx}:{my},gblur=sigma={sigma:.2},\
             crop={w}:{h}:{}:{}[bb{k}];[bk{k}][bb{k}]overlay=x={x}:y={y}:\
             enable='between(t,{start:.3},{end:.3})'",
            x - mx,
            y - my,
        ));
    }
    filters
}

/// The chains that make layer `index`, a part of the video, from each piece it
/// shows in: placed, and in time with that piece. The masks of the pieces'
/// parts are the inputs from `first_mask` on.
fn part_chains(
    part: &[Piece],
    index: usize,
    layer: &Layer,
    (_, _, w, h): (i64, i64, u32, u32),
    rate: Rational,
    first_mask: usize,
) -> Vec<String> {
    let mut chains = Vec::new();
    let (mut start, mut mask) = (0, first_mask);
    for (i, piece) in part.iter().enumerate() {
        for (k, shown) in piece.parts.iter().enumerate() {
            let input = mask;
            mask += usize::from(shown.mask.is_some());
            if shown.layer != index {
                continue;
            }
            let (from, to) = shown.frames;
            let person = match shown.mask {
                Some(_) => format!(
                    ",format=yuva420p[part{i}-{k}];{}[mask{i}-{k}];\
                     [part{i}-{k}][mask{i}-{k}]alphamerge",
                    mask_filter(input, rate, (w, h))
                ),
                None => String::new(),
            };
            // Counted from the first frame it shows in, as its mask is; then
            // put where those frames are.
            let mut chain = format!(
                "[whole{i}-{k}]trim=start_frame={from}:end_frame={to},setpts=PTS-STARTPTS,\
                 {},scale={w}:{h}{}{person},setpts=PTS+{from},format=yuva420p{}",
                shown.part.crop.crop_filter(),
                piece.clip.look(piece.hd),
                piece.fades(rate, true),
            );
            if layer.opacity < 1.0 {
                chain.push_str(&format!(",lutyuv=a=val*{:.3}", layer.opacity.max(0.0)));
            }
            chain.push_str(&format!(",setpts=PTS+{start}"));
            chains.push(chain);
        }
        start += piece.frames;
    }
    chains
}

/// The hook's flash, from white, at the start of a clip.
fn entrance_filter(entrance: &Entrance) -> String {
    format!(",fade=t=in:st=0:d={:.6}:color=white", entrance.length)
}

/// `atempo` steps within the range every FFmpeg version supports.
fn tempo(speed: f64) -> String {
    let mut left = speed;
    let mut out = String::new();
    while left < 0.5 {
        out.push_str(",atempo=0.5");
        left /= 0.5;
    }
    while left > 2.0 {
        out.push_str(",atempo=2.0");
        left /= 2.0;
    }
    if (left - 1.0).abs() > 1e-6 {
        out.push_str(&format!(",atempo={left:.6}"));
    }
    out
}

fn seconds(value: f64) -> String {
    format!("{:.6}", value.max(0.0))
}

fn ffmpeg(program: &Path) -> ProcessSpec {
    ProcessSpec::new(program).in_background().args([
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-y",
    ])
}

/// Links to the files on Edit's timeline, in a folder of their own that the
/// session empties when Cliptera closes.
#[derive(Debug, Clone)]
pub struct LinkFolder {
    folder: PathBuf,
}

impl LinkFolder {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }
}

impl MediaKeeper for LinkFolder {
    fn keep(&self, file: &Path) -> Option<PathBuf> {
        std::fs::create_dir_all(&self.folder).ok()?;
        let extension = file.extension().map(|e| e.to_string_lossy().into_owned());
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        // A hard link takes no space; it needs the same drive.
        let kept = self
            .folder
            .join(format!("{stamp}.{}", extension.as_deref().unwrap_or("mp4")));
        match std::fs::hard_link(file, &kept) {
            Ok(()) => Some(kept),
            Err(error) => {
                tracing::debug!("{} cannot be linked: {error}", file.display());
                None
            }
        }
    }

    fn release(&self, kept: &Path) {
        // Only ever one of our own links.
        if kept.parent() == Some(self.folder.as_path()) {
            if let Err(error) = std::fs::remove_file(kept) {
                tracing::debug!("{} was not removed: {error}", kept.display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hook_s_moments_and_the_video_after_them_open_with_a_flash() {
        use crate::domain::editor::tests::asset;
        let rate = Rational::new(30, 1).unwrap();
        let mut project = EditProject {
            assets: vec![asset(1, 10.0, (1920, 1080))],
            next_id: 1,
            ..Default::default()
        };
        project.append(1).unwrap();
        for (from, to) in [(6.0, 7.0), (2.0, 4.0)] {
            let picked = project.add_to_hook(from, to);
            let end = project.timeline.hook_length();
            project.timeline.place_moment(picked[0], end, 0.5);
        }
        let exported = project.exported();
        let pieces: Vec<Piece> = exported
            .clips
            .iter()
            .zip(&exported.entrances)
            .map(|(clip, entrance)| Piece {
                clip,
                asset: &project.assets[0],
                frames: (clip.length() * 30.0).round() as u64,
                entrance: *entrance,
                parts: Vec::new(),
                hd: false,
            })
            .collect();
        let flash = graph(
            &project,
            &pieces,
            &OnTop {
                all: &[],
                files: &[],
            },
            &[],
            rate,
            (1920, 1080),
            None,
        );
        // The second moment and the video; the first catches the eye at once.
        assert_eq!(
            flash
                .matches(",fade=t=in:st=0:d=0.250000:color=white")
                .count(),
            2,
            "{flash}"
        );
        let first = flash.split("[v0];").next().unwrap();
        assert!(!first.contains("fade"), "{first}");
        assert!(first.contains("[0:v:0]"), "{first}");
    }

    #[test]
    fn a_blur_blurs_its_part_with_what_is_around_it_while_it_shows() {
        let blur = BlurBox {
            id: 1,
            start: 4.0,
            end: 6.0,
            x: 0.1,
            y: 0.5,
            width: 0.2,
            height: 0.2,
            strength: 0.0,
        };
        // In the part from 5 s to 10 s, it shows for its first second.
        let filters = blur_filters(std::slice::from_ref(&blur), (5.0, 10.0), (1920, 1080));
        assert_eq!(
            filters,
            [
                "split[bk0][bs0];[bs0]crop=404:256:0:412,gblur=sigma=6.48,crop=384:216:0:20[bb0];\
              [bk0][bb0]overlay=x=0:y=432:enable='between(t,0.000,1.000)'"
            ]
        );
        assert!(blur_filters(&[blur], (6.0, 10.0), (1920, 1080)).is_empty());
    }

    #[test]
    fn tempo_is_split_into_supported_steps() {
        assert_eq!(tempo(1.0), "");
        assert_eq!(tempo(1.5), ",atempo=1.500000");
        assert_eq!(tempo(4.0), ",atempo=2.0,atempo=2.000000");
        assert_eq!(tempo(0.25), ",atempo=0.5,atempo=0.500000");
    }

    #[test]
    fn kept_files_outlive_their_deletion_and_only_own_links_are_released() {
        let dir = tempfile::tempdir().unwrap();
        let store = LinkFolder::new(dir.path().join("media"));
        let file = dir.path().join("clip.mp4");
        std::fs::write(&file, b"video").unwrap();
        let kept = store.keep(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(std::fs::read(&kept).unwrap(), b"video");
        assert_eq!(store.keep(&file), None);
        std::fs::write(&file, b"another").unwrap();
        store.release(&file);
        assert!(file.exists(), "not a link of ours");
        store.release(&kept);
        assert!(!kept.exists() && file.exists());
    }
}
