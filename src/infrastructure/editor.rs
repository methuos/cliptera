//! Edit on real tools: ffprobe reads files, FFmpeg takes thumbnails and
//! renders the timeline.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;

use super::auto_edit::{execute, filter_path, rendered_seconds};
use super::encoder::{Tries, VideoEncoder};
use super::output::{self, OutputWorkspace};
use super::process::{self, ProcessSpec};
use super::session;
use crate::domain::editor::{
    texts_ass, Asset, AssetKind, EditClip, EditProject, Entrance, Layer, MIN_LENGTH, MUSIC_FADE,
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
        Box::pin(async move {
            export(&request, &|text, fraction| report.progress(text, fraction)).await
        })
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
}

/// A layer's share of one part of the export.
struct PartLayer<'a> {
    layer: &'a Layer,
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
        .filter_map(|layer| {
            let asset = project.asset(layer.asset).filter(|a| a.has_video())?;
            let (a, b) = (layer.start.max(from), layer.end.min(to));
            // Less than a frame shows nothing.
            if b - a < frame {
                return None;
            }
            Some(PartLayer {
                layer,
                asset,
                offset: a - from,
                length: b - a,
                file_at: layer.file_time(a, asset),
            })
        })
        .collect()
}

pub async fn export(
    request: &ExportRequest,
    report: &(dyn Fn(String, f32) + Sync),
) -> Result<PathBuf, String> {
    let project = &request.project;
    let timeline = &project.timeline;
    // The hook's moments, then the video.
    let exported = project.exported();
    let canvas = project.canvas();
    let rate = project.frame_rate();
    let fps = rate.as_f64();
    let mut pieces = Vec::new();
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
        let first = (start * fps).round();
        let last = ((start + clip.length()) * fps).round();
        pieces.push(Piece {
            clip,
            asset,
            frames: (last - first).max(1.0) as u64,
            entrance: exported.entrances[index],
        });
    }
    if pieces.is_empty() {
        return Err("Put a video on the timeline first".into());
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
        report(
            format!("Rendering {:.0}%", fraction * 100.0),
            fraction as f32,
        );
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
            let texts = texts_ass(&exported.texts, shown, canvas, request.fonts);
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
                spec = spec
                    .args(["-ss", &seconds(piece.start())])
                    // A little more than needed; the graph cuts exactly.
                    .args(["-t", &seconds(piece.clip.end - piece.clip.start + 0.5)])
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
            let name = format!("part{n}.mkv");
            let mut filters = graph(project, part, &layers, rate, canvas, texts.as_deref());
            let video = encoder.finish_graph(&mut filters);
            let spec = spec
                .arg("-filter_complex")
                .arg(filters)
                .args(["-map", video, "-map", "[a]"])
                .args(encoder.codec_args())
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

        report("Finishing".into(), 1.0);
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
            .args(["-movflags", "+faststart", "edited.mp4"]);
        let mut command = Command::from(spec.to_command());
        command.current_dir(work.directory.path());
        execute(&mut command, RENDER_TIMEOUT, |_| {}).await?;

        let staged = work.path("edited.mp4");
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

/// Cuts, shapes and joins one part's clips, puts its layers on top, then
/// draws its texts.
fn graph(
    project: &EditProject,
    part: &[Piece],
    layers: &[PartLayer],
    rate: Rational,
    canvas: (u32, u32),
    texts: Option<&Path>,
) -> String {
    let fps = rate.ratio();
    let mut graph = String::new();
    let mut joined = String::new();
    for (
        i,
        Piece {
            clip,
            asset,
            frames,
            entrance,
        },
    ) in part.iter().enumerate()
    {
        let length = *frames as f64 / rate.as_f64();
        let speed = clip.speed;
        let (fade_in, fade_out) = clip.fades();
        // A picture that ends early holds its last frame.
        graph.push_str(&format!(
            "[{i}:v:0]setpts=PTS/{speed:.6},fps={fps}:start_time=0,\
             tpad=stop_mode=clone:stop_duration={length:.6},trim=end_frame={frames},\
             setpts=PTS-STARTPTS,{}",
            clip.picture(canvas, project.timeline.fit, &i.to_string())
        ));
        if fade_in > 0.0 {
            graph.push_str(&format!(",fade=t=in:st=0:d={fade_in:.6}"));
        }
        if fade_out > 0.0 {
            let start = length - fade_out;
            graph.push_str(&format!(",fade=t=out:st={start:.6}:d={fade_out:.6}"));
        }
        if let Some(entrance) = entrance {
            graph.push_str(&entrance_filter(entrance));
        }
        graph.push_str(&format!("[v{i}];"));
        if asset.has_audio {
            graph.push_str(&format!(
                "[{i}:a:0]aresample=async=1:first_pts=0{},volume={:.3}",
                tempo(speed),
                clip.volume
            ));
            if fade_in > 0.0 {
                graph.push_str(&format!(",afade=t=in:st=0:d={fade_in:.6}"));
            }
            if fade_out > 0.0 {
                let start = length - fade_out;
                graph.push_str(&format!(",afade=t=out:st={start:.6}:d={fade_out:.6}"));
            }
            graph.push_str(&format!(
                ",aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,\
                 apad=whole_dur={length:.6},atrim=duration={length:.6},\
                 asetpts=PTS-STARTPTS[a{i}];"
            ));
        } else {
            graph.push_str(&format!(
                "anullsrc=r=48000:cl=stereo,atrim=duration={length:.6},\
                 aformat=sample_fmts=fltp[a{i}];"
            ));
        }
        joined.push_str(&format!("[v{i}][a{i}]"));
    }
    let mut on_top = String::new();
    let mut video = String::from("cv");
    let mut sounds = Vec::new();
    for (k, share) in layers.iter().enumerate() {
        let input = part.len() + k;
        let layer = share.layer;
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
        // Waits for its time; once over, the video goes on without it.
        on_top.push_str(&format!(
            ",setpts=PTS+{:.6}/TB[l{k}];[{video}][l{k}]overlay=x={x}:y={y}:eof_action=pass[o{k}]",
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
    format!(
        "{graph}{joined}concat=n={}:v=1:a=1[cv][ca]{on_top}{draw}{sound}",
        part.len()
    )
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
    ProcessSpec::new(program).args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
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
            })
            .collect();
        let flash = graph(&project, &pieces, &[], rate, (1920, 1080), None);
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
