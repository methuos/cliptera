//! Edit on real tools: ffprobe reads files, FFmpeg takes thumbnails and
//! renders the timeline.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;

use super::auto_edit::{execute, filter_path, rendered_seconds};
use super::output::{self, OutputWorkspace};
use super::process::{self, ProcessSpec};
use crate::domain::editor::{texts_ass, Asset, EditClip, EditProject, MIN_LENGTH, MUSIC_FADE};
use crate::domain::media::{file_name_lossy, Rational};
use crate::services::background::BoxFuture;
use crate::services::editor::{
    EditorBackend, ExportReporter, ExportRequest, ImportRequest, ProjectStore, ThumbsRequest,
};
use crate::services::playback::VideoFrame;
use crate::utils::fs::atomic_write;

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
        size,
        frame_rate: media.frame_rate().filter(|_| size.is_some()),
        has_audio: media.has_audio(),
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

/// Seconds that sum up without drift: each clip gets the whole frames between
/// where it starts and where it ends.
struct Piece<'a> {
    clip: &'a EditClip,
    asset: &'a Asset,
    frames: u64,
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

pub async fn export(
    request: &ExportRequest,
    report: &(dyn Fn(String, f32) + Sync),
) -> Result<PathBuf, String> {
    let project = &request.project;
    let timeline = &project.timeline;
    let canvas = project.canvas();
    let rate = project.frame_rate();
    let fps = rate.as_f64();
    let mut pieces = Vec::new();
    for (clip, start) in timeline.clips.iter().zip(timeline.starts()) {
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
        });
    }
    if pieces.is_empty() {
        return Err("Put a video on the timeline first".into());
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

    let work = OutputWorkspace::new(request.output.parent().unwrap_or(Path::new(".")))?;
    // Outside the output folder, whose name is the user's and goes nowhere
    // near a filter graph.
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut list = String::from("ffconcat version 1.0\n");
    let mut done = 0u64;
    for (n, part) in pieces.chunks(CLIPS_PER_PART).enumerate() {
        let frames: u64 = part.iter().map(|p| p.frames).sum();
        let from = length(done);
        let texts = texts_ass(&timeline.texts, (from, from + length(frames)), canvas);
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
        let mut spec = ffmpeg(&request.ffmpeg).args(["-progress", "pipe:1", "-nostats"]);
        for piece in part {
            spec = spec
                .args(["-ss", &seconds(piece.start())])
                // A little more than needed; the graph cuts exactly.
                .args(["-t", &seconds(piece.clip.end - piece.clip.start + 0.5)])
                .arg("-i")
                .arg(piece.asset.file());
        }
        let name = format!("part{n}.mkv");
        let spec = spec
            .arg("-filter_complex")
            .arg(graph(project, part, rate, canvas, texts.as_deref()))
            .args(["-map", "[v]", "-map", "[a]"])
            .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18"])
            .args(output::keep_rate(Some(rate)))
            .args(["-pix_fmt", "yuv420p", "-c:a", "pcm_s16le"])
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
        let fade = if music.fade_out {
            let fade = MUSIC_FADE.min(total);
            format!(",afade=t=out:st={:.6}:d={fade:.6}", total - fade)
        } else {
            String::new()
        };
        sound.push_str(&format!(
            "[clips];[1:a:0]aresample=48000,aformat=channel_layouts=stereo,\
             volume={:.3},atrim=duration={total:.6}{fade}[music];\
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
}

/// Cuts, shapes and joins one part's clips and draws its texts.
fn graph(
    project: &EditProject,
    part: &[Piece],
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
    let (video, draw) = match texts {
        Some(path) => ("[j]", format!(";[j]ass=filename={}[v]", filter_path(path))),
        None => ("[v]", String::new()),
    };
    format!(
        "{graph}{joined}concat=n={}:v=1:a=1{video}[a]{draw}",
        part.len()
    )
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

/// The project as a JSON file next to the settings.
#[derive(Debug, Clone)]
pub struct JsonProjectStore {
    path: PathBuf,
    /// Holds the links to files on the timeline.
    media: PathBuf,
}

impl JsonProjectStore {
    pub fn new(path: PathBuf, media: PathBuf) -> Self {
        Self { path, media }
    }

    pub fn default_location() -> Option<Self> {
        directories::ProjectDirs::from("app", "Cliptera", "Cliptera").map(|dirs| {
            Self::new(
                dirs.config_dir().join("edit_project.json"),
                dirs.data_local_dir().join("edit_media"),
            )
        })
    }
}

impl ProjectStore for JsonProjectStore {
    fn load(&self) -> Result<Option<EditProject>, String> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| format!("{} is invalid: {e}", self.path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", self.path.display())),
        }
    }

    fn save(&self, project: &EditProject) -> Result<(), String> {
        let json = serde_json::to_vec(project).map_err(|e| e.to_string())?;
        atomic_write(&self.path, &json).map_err(|e| format!("{}: {e}", self.path.display()))
    }

    fn keep(&self, file: &Path) -> Option<PathBuf> {
        std::fs::create_dir_all(&self.media).ok()?;
        let extension = file.extension().map(|e| e.to_string_lossy().into_owned());
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        // A hard link takes no space; it needs the same drive.
        let kept = self
            .media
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
        if kept.parent() == Some(self.media.as_path()) {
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
    fn tempo_is_split_into_supported_steps() {
        assert_eq!(tempo(1.0), "");
        assert_eq!(tempo(1.5), ",atempo=1.500000");
        assert_eq!(tempo(4.0), ",atempo=2.0,atempo=2.000000");
        assert_eq!(tempo(0.25), ",atempo=0.5,atempo=0.500000");
    }

    #[test]
    fn projects_survive_a_restart_and_broken_files_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            JsonProjectStore::new(dir.path().join("sub/edit.json"), dir.path().join("media"));
        assert_eq!(store.load(), Ok(None));
        let project = EditProject {
            next_id: 7,
            ..Default::default()
        };
        store.save(&project).unwrap();
        assert_eq!(store.load(), Ok(Some(project)));
        std::fs::write(dir.path().join("sub/edit.json"), b"{").unwrap();
        assert!(store.load().is_err());
    }

    #[test]
    fn kept_files_outlive_their_deletion_and_only_own_links_are_released() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonProjectStore::new(dir.path().join("e.json"), dir.path().join("media"));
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
