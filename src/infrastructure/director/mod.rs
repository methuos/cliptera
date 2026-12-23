//! Speaker View on real tools: FFmpeg reads and makes the videos, ONNX
//! Runtime runs the models.

mod analysis;
mod checkpoint;
mod inspect;
mod lrasd;
mod models;
mod onnx;
pub mod render;
mod store;
mod tones;
mod voices;
mod watcher;
mod yunet;

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::auto_edit::StopWhenDropped;
use super::cutout::gently;
use super::process::{self, ProcessSpec};
use super::session;
use super::speech::Setup;
use crate::domain::director::{Camera, DirectorSettings, Project};
use crate::services::background::BoxFuture;
use crate::services::director::{
    AnalyzeRequest, DirectorBackend, DirectorReporter, DirectorUpdate, Found, LookRequest,
    LookedAt, RenderRequest, ThumbsRequest, Tools,
};
use crate::services::playback::VideoFrame;

const NOT_READY: &str = "Speaker View isn't installed yet. Press Install now first.";
const THUMB: (u32, u32) = (128, 72);
const THUMB_PATIENCE: Duration = Duration::from_secs(20);

pub struct Director {
    /// Where the models are, and where analyses are kept.
    models: Option<PathBuf>,
    analyses: Option<PathBuf>,
    kept: Arc<Mutex<analysis::Kept>>,
    /// Sound tracks put into files of their own. Removed with this.
    sounds: Arc<Mutex<Option<tempfile::TempDir>>>,
    /// Where they are put: too large for the temporary folder, which is often
    /// in memory.
    room: fn() -> Option<PathBuf>,
}

impl Default for Director {
    fn default() -> Self {
        Self {
            room: super::online_cache_dir,
            ..Self::in_folders(models::home(), store::home())
        }
    }
}

impl Director {
    pub fn in_folders(models: Option<PathBuf>, analyses: Option<PathBuf>) -> Self {
        Self {
            models,
            analyses,
            kept: Arc::default(),
            sounds: Arc::default(),
            room: || None,
        }
    }

    fn files(&self) -> Option<models::Files> {
        models::files_in(self.models.as_deref()?)
    }
}

impl DirectorBackend for Director {
    fn ready(&self) -> bool {
        self.files().is_some()
    }

    fn download_size(&self) -> u32 {
        self.models.as_deref().map_or(0, models::size)
    }

    fn set_up(&self, report: DirectorReporter) -> BoxFuture<Result<(), String>> {
        let home = self.models.clone();
        Box::pin(async move {
            let home = home.ok_or("Cannot locate the per-user data folder")?;
            let stop = StopWhenDropped::default();
            let stopped = stop.0.clone();
            gently(move || {
                let progress = |text: &str, fraction: Option<f32>| {
                    let text = text.to_owned();
                    report.send(DirectorUpdate::SettingUp { text, fraction });
                };
                let setup = Setup {
                    progress: &progress,
                    stop: &stopped,
                };
                models::install(&home, &setup)
            })
            .await
        })
    }

    fn inspect(&self, tools: Tools, path: PathBuf) -> BoxFuture<Result<Camera, String>> {
        Box::pin(async move { inspect::inspect(&tools, &path).await })
    }

    fn analyze(
        &self,
        request: AnalyzeRequest,
        report: DirectorReporter,
    ) -> BoxFuture<Result<Found, String>> {
        let (files, kept) = (self.files(), self.kept.clone());
        blocking(move |stop| {
            let files = files.ok_or(NOT_READY)?;
            analysis::analyze(&files, &request, &kept, &report, stop)
        })
    }

    fn look_again(
        &self,
        request: LookRequest,
        report: DirectorReporter,
    ) -> BoxFuture<Result<Vec<LookedAt>, String>> {
        let files = self.files();
        blocking(move |stop| {
            let files = files.ok_or(NOT_READY)?;
            analysis::look_again(&files, &request, &report, stop)
        })
    }

    fn render(
        &self,
        request: RenderRequest,
        report: DirectorReporter,
    ) -> BoxFuture<Result<PathBuf, String>> {
        Box::pin(async move { render::render(&request, &report).await })
    }

    fn thumbs(&self, request: ThumbsRequest, report: DirectorReporter) -> BoxFuture<()> {
        Box::pin(async move {
            for (shot, path, at) in request.wanted {
                if let Some(frame) = thumb(&request.ffmpeg, &path, at).await {
                    report.send(DirectorUpdate::Thumb { shot, frame });
                }
            }
        })
    }

    fn sound(
        &self,
        tools: Tools,
        path: PathBuf,
        track: usize,
    ) -> BoxFuture<Result<PathBuf, String>> {
        let (sounds, room) = (self.sounds.clone(), self.room);
        Box::pin(async move {
            let output = {
                let mut folder = sounds.lock().unwrap_or_else(|p| p.into_inner());
                if folder.is_none() {
                    let new = match room() {
                        Some(room) => session::scratch_in(&room),
                        None => session::scratch(),
                    };
                    *folder = Some(new.map_err(|e| e.to_string())?);
                }
                let folder = folder.as_ref().ok_or("No folder for the sound")?;
                folder.path().join(sound_name(&path, track))
            };
            // Chosen before.
            if tokio::fs::try_exists(&output).await.unwrap_or(false) {
                return Ok(output);
            }
            let unfinished = output.with_extension("part.mka");
            let spec = ProcessSpec::new(&tools.ffmpeg)
                .args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-i"])
                .arg(&path)
                .args(["-map", &format!("0:a:{track}"), "-vn", "-sn", "-af"])
                .arg("aresample=async=1:first_pts=0,aformat=sample_fmts=s16:channel_layouts=stereo")
                .args(["-c:a", "flac"])
                .arg(&unfinished);
            let out = process::run(&spec, Duration::from_secs(60 * 60))
                .await
                .map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err(format!(
                    "This sound track can't be read: {}",
                    out.stderr_text()
                ));
            }
            tokio::fs::rename(&unfinished, &output)
                .await
                .map_err(|e| e.to_string())?;
            Ok(output)
        })
    }

    fn recall(&self, cameras: Vec<Camera>) -> BoxFuture<Option<(Project, DirectorSettings)>> {
        let home = self.analyses.clone();
        Box::pin(async move {
            let read = move || store::recall(&home?, &cameras);
            tokio::task::spawn_blocking(read).await.ok().flatten()
        })
    }

    fn keep(&self, project: Project, settings: DirectorSettings) -> BoxFuture<()> {
        let home = self.analyses.clone();
        Box::pin(async move {
            let write = move || match home {
                Some(home) => store::keep(&home, &project, settings),
                None => Ok(()),
            };
            let written = tokio::task::spawn_blocking(write).await;
            if let Ok(Err(error)) = written {
                tracing::warn!("The analysis could not be kept: {error}");
            }
        })
    }
}

/// The name of the file for one sound track of `path`, as `path` is now.
/// Cameras often name their files alike.
fn sound_name(path: &Path, track: usize) -> String {
    let file = std::fs::metadata(path).ok();
    let changed = file.as_ref().and_then(|file| file.modified().ok());
    let mut name = std::hash::DefaultHasher::new();
    (path, file.map(|file| file.len()), changed, track).hash(&mut name);
    format!("{:016x}.mka", name.finish())
}

/// Runs `work` on a thread of its own, and tells it to stop when nobody
/// waits for it any more.
fn blocking<T: Send + 'static>(
    work: impl FnOnce(&AtomicBool) -> Result<T, String> + Send + 'static,
) -> BoxFuture<Result<T, String>> {
    Box::pin(async move {
        let stop = StopWhenDropped::default();
        let stopped = stop.0.clone();
        gently(move || work(&stopped)).await
    })
}

async fn thumb(ffmpeg: &Path, path: &Path, at: f64) -> Option<VideoFrame> {
    let (width, height) = THUMB;
    let spec = ProcessSpec::new(ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .args(["-ss", &format!("{:.3}", at.max(0.0)), "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf"])
        .arg(format!(
            "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}"
        ))
        .args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
    let out = process::run(&spec, THUMB_PATIENCE).await.ok()?;
    let whole = out.stdout.len() == (width * height * 4) as usize;
    (out.status.success() && whole).then_some(VideoFrame {
        width,
        height,
        rgba: out.stdout,
    })
}
