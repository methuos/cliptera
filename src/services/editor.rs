//! Work behind Edit: reading files put into it, their thumbnails, and
//! exporting the timeline.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, EventSink, ServiceEvent};
use super::playback::VideoFrame;
use crate::domain::editor::{Asset, EditProject, Id};

/// Thumbnails along one file.
pub const MAX_THUMBS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRequest {
    pub id: Id,
    pub path: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThumbsRequest {
    pub id: Id,
    pub path: PathBuf,
    pub ffmpeg: PathBuf,
    pub duration: f64,
    pub count: usize,
}

impl ThumbsRequest {
    /// Where thumbnail `index` is taken: the middle of its share.
    pub fn time(&self, index: usize) -> f64 {
        (index as f64 + 0.5) * self.duration / self.count.max(1) as f64
    }
}

#[derive(Debug, Clone)]
pub struct ExportRequest {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub project: EditProject,
    /// The fonts of its texts: Settings → Edit.
    pub fonts: crate::domain::fonts::Fonts,
    pub output: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditorEvent {
    Imported {
        id: Id,
        path: PathBuf,
        result: Result<Asset, String>,
    },
    /// Thumbnail `index` of `count`.
    Thumb {
        id: Id,
        index: usize,
        count: usize,
        frame: VideoFrame,
    },
    Progress {
        task: u64,
        text: String,
        fraction: f32,
    },
    Exported {
        task: u64,
        result: Result<PathBuf, String>,
    },
}

/// Reports one export's progress.
#[derive(Clone)]
pub struct ExportReporter {
    task: u64,
    sink: EventSink,
}

impl ExportReporter {
    pub fn new(task: u64, sink: EventSink) -> Self {
        Self { task, sink }
    }

    pub fn progress(&self, text: impl Into<String>, fraction: f32) {
        self.sink.send(ServiceEvent::Editor(EditorEvent::Progress {
            task: self.task,
            text: text.into(),
            fraction,
        }));
    }
}

pub trait EditorBackend: Send + Sync {
    fn import(&self, request: ImportRequest) -> BoxFuture<Result<Asset, String>>;
    /// One small picture, or `None` if it could not be taken.
    fn thumb(&self, request: &ThumbsRequest, index: usize) -> BoxFuture<Option<VideoFrame>>;
    fn export(
        &self,
        request: ExportRequest,
        report: ExportReporter,
    ) -> BoxFuture<Result<PathBuf, String>>;
}

pub struct EditorService {
    backend: Arc<dyn EditorBackend>,
    background: Background,
    /// Files are read one after another, in the order they were added.
    imports: Arc<Semaphore>,
    thumbs: Arc<Semaphore>,
    pending: Vec<AbortHandle>,
    next: u64,
    running: Option<(u64, AbortHandle)>,
}

impl EditorService {
    pub fn new(backend: Arc<dyn EditorBackend>, background: Background) -> Self {
        Self {
            backend,
            background,
            imports: Arc::new(Semaphore::new(1)),
            thumbs: Arc::new(Semaphore::new(1)),
            pending: Vec::new(),
            next: 0,
            running: None,
        }
    }

    pub fn import(&mut self, request: ImportRequest) {
        let (backend, sink, gate) = (
            self.backend.clone(),
            self.background.sink(),
            self.imports.clone(),
        );
        self.spawn(async move {
            let _turn = gate.acquire().await;
            let (id, path) = (request.id, request.path.clone());
            let result = backend.import(request).await;
            sink.send(ServiceEvent::Editor(EditorEvent::Imported {
                id,
                path,
                result,
            }));
        });
    }

    pub fn thumbs(&mut self, request: ThumbsRequest) {
        let (backend, sink, gate) = (
            self.backend.clone(),
            self.background.sink(),
            self.thumbs.clone(),
        );
        self.spawn(async move {
            let _turn = gate.acquire().await;
            for index in 0..request.count {
                if let Some(frame) = backend.thumb(&request, index).await {
                    sink.send(ServiceEvent::Editor(EditorEvent::Thumb {
                        id: request.id,
                        index,
                        count: request.count,
                        frame,
                    }));
                }
            }
        });
    }

    fn spawn(&mut self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        self.pending.retain(|handle| !handle.is_finished());
        self.pending.push(self.background.spawn(task));
    }

    pub fn export(&mut self, request: ExportRequest) {
        self.cancel_export();
        self.next += 1;
        let task = self.next;
        let sink = self.background.sink();
        let work = self
            .backend
            .export(request, ExportReporter::new(task, sink.clone()));
        let handle = self.background.spawn(async move {
            let result = work.await;
            sink.send(ServiceEvent::Editor(EditorEvent::Exported { task, result }));
        });
        self.running = Some((task, handle));
    }

    /// Stops the export and kills its processes. Events it already queued are
    /// no longer current.
    pub fn cancel_export(&mut self) {
        if let Some((_, handle)) = self.running.take() {
            handle.abort();
        }
    }

    pub fn finish_export(&mut self) {
        self.running = None;
    }

    pub fn is_current(&self, task: u64) -> bool {
        self.running.as_ref().is_some_and(|(id, _)| *id == task)
    }

    pub fn shutdown(&mut self) {
        self.cancel_export();
        for handle in self.pending.drain(..) {
            handle.abort();
        }
    }
}

/// Keeps the files on Edit's timeline readable while Cliptera runs, even
/// when they are deleted meanwhile. Edit itself is never saved: every start
/// is clean.
pub trait MediaKeeper {
    /// Links to `file` so that it outlives its deletion, without copying it.
    /// `None` where that isn't possible.
    fn keep(&self, file: &Path) -> Option<PathBuf>;
    /// Gives up a link made by [`Self::keep`].
    fn release(&self, kept: &Path);
}

/// Keeps nothing: a file deleted meanwhile is gone from Edit too.
#[derive(Debug, Default)]
pub struct KeepNothing;

impl MediaKeeper for KeepNothing {
    fn keep(&self, _file: &Path) -> Option<PathBuf> {
        None
    }
    fn release(&self, _kept: &Path) {}
}

/// `my clip.mkv` → `my clip_edit.mp4`.
pub fn export_name(first: &Path) -> String {
    let stem = first.file_stem().unwrap_or_default().to_string_lossy();
    // Titles of downloaded videos can be near the file name limit.
    let stem: String = stem.chars().take(60).collect();
    let stem = stem.trim();
    // Editing an edit doesn't pile up suffixes.
    let stem = stem.strip_suffix("_edit").unwrap_or(stem);
    format!("{stem}_edit.mp4")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::domain::editor::tests::asset;
    use crate::domain::media::{file_name_lossy, has_audio_extension};

    /// Reads any file as a 10 s video (or sound), and "exports" at once.
    /// Names containing `bad` fail.
    pub(crate) struct FakeEditor;

    impl EditorBackend for FakeEditor {
        fn import(&self, request: ImportRequest) -> BoxFuture<Result<Asset, String>> {
            Box::pin(async move {
                let name = file_name_lossy(&request.path);
                if name.contains("bad") {
                    return Err("not a video".into());
                }
                let mut asset = asset(request.id, 10.0, (1920, 1080));
                if has_audio_extension(&request.path) {
                    asset.size = None;
                    asset.frame_rate = None;
                }
                Ok(Asset {
                    path: request.path,
                    name,
                    ..asset
                })
            })
        }
        fn thumb(&self, _: &ThumbsRequest, _: usize) -> BoxFuture<Option<VideoFrame>> {
            Box::pin(async {
                Some(VideoFrame {
                    width: 1,
                    height: 1,
                    rgba: vec![9, 9, 9, 255],
                })
            })
        }
        fn export(
            &self,
            request: ExportRequest,
            report: ExportReporter,
        ) -> BoxFuture<Result<PathBuf, String>> {
            Box::pin(async move {
                report.progress("Rendering 50%", 0.5);
                Ok(request.output)
            })
        }
    }

    #[test]
    fn export_names_follow_the_first_clip() {
        assert_eq!(export_name(Path::new("/v/my clip.mkv")), "my clip_edit.mp4");
        assert_eq!(export_name(Path::new("a_edit.mp4")), "a_edit.mp4");
        assert!(export_name(Path::new(&"x".repeat(250))).len() < 80);
    }

    #[test]
    fn thumbnails_are_spread_over_the_file() {
        let request = ThumbsRequest {
            id: 1,
            path: "a".into(),
            ffmpeg: "ffmpeg".into(),
            duration: 8.0,
            count: 4,
        };
        let times: Vec<f64> = (0..4).map(|i| request.time(i)).collect();
        assert_eq!(times, [1.0, 3.0, 5.0, 7.0]);
    }
}
