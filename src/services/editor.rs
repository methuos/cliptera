//! Work behind Edit: reading files put into it, their thumbnails, and
//! exporting the timeline.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, EventSink, ServiceEvent};
use super::playback::VideoFrame;
use crate::domain::editor::{Asset, AssetKind, EditProject, Id};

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

/// A picture or GIF put on top of the video, read for the preview.
#[derive(Debug, Clone, PartialEq)]
pub struct PicturesRequest {
    pub id: Id,
    pub path: PathBuf,
    pub ffmpeg: PathBuf,
    pub kind: AssetKind,
    pub duration: f64,
    pub size: (u32, u32),
}

/// The longer side of a picture as the preview shows it.
pub const PICTURE_SIDE: u32 = 480;
/// A GIF's frames for the preview: so many a second, at most so many.
pub const GIF_RATE: f64 = 15.0;
pub const GIF_FRAMES: usize = 150;

impl PicturesRequest {
    /// The size the preview reads it at, even, never larger than the file.
    pub fn shown_size(&self) -> (u32, u32) {
        let (w, h) = self.size;
        let side = match self.kind {
            AssetKind::Gif => PICTURE_SIDE * 2 / 3,
            _ => PICTURE_SIDE,
        };
        let scale = (f64::from(side) / f64::from(w.max(h).max(1))).min(1.0);
        let even = |v: u32| (((f64::from(v) * scale) / 2.0).floor() as u32 * 2).max(2);
        (even(w), even(h))
    }

    /// How many frames a second of a GIF are read, and how many in all.
    pub fn frames(&self) -> (f64, usize) {
        if self.kind != AssetKind::Gif || self.duration <= 0.0 {
            return (1.0, 1);
        }
        let rate = GIF_RATE.min(GIF_FRAMES as f64 / self.duration);
        (
            rate,
            ((self.duration * rate).ceil() as usize).clamp(1, GIF_FRAMES),
        )
    }
}

/// What the preview shows of a picture: one frame, or a GIF's frames, so
/// many a second.
#[derive(Debug, Clone, PartialEq)]
pub struct Pictures {
    pub rate: f64,
    pub frames: Vec<VideoFrame>,
}

impl Pictures {
    /// The frame shown `at` seconds into the file.
    pub fn at(&self, at: f64) -> Option<&VideoFrame> {
        let last = self.frames.len().checked_sub(1)?;
        let index = (at.max(0.0) * self.rate + 1e-6).floor() as usize;
        self.frames.get(index.min(last))
    }
}

#[derive(Debug, Clone)]
pub struct ExportRequest {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub project: EditProject,
    /// The fonts of its texts: Settings → Edit.
    pub fonts: crate::domain::fonts::Fonts,
    /// Only this part of the video, by itself.
    pub part: Option<Id>,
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
    /// A picture's or GIF's frames for the preview.
    Pictures { id: Id, pictures: Pictures },
    Progress {
        task: u64,
        text: String,
        fraction: f32,
    },
    /// What to know about the export once it is saved.
    Note { task: u64, text: String },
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

    pub fn note(&self, text: impl Into<String>) {
        self.sink.send(ServiceEvent::Editor(EditorEvent::Note {
            task: self.task,
            text: text.into(),
        }));
    }
}

pub trait EditorBackend: Send + Sync {
    fn import(&self, request: ImportRequest) -> BoxFuture<Result<Asset, String>>;
    /// One small picture, or `None` if it could not be taken.
    fn thumb(&self, request: &ThumbsRequest, index: usize) -> BoxFuture<Option<VideoFrame>>;
    /// A picture's frames, `None` if they could not be read.
    fn pictures(&self, request: PicturesRequest) -> BoxFuture<Option<Pictures>>;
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

    pub fn pictures(&mut self, request: PicturesRequest) {
        let (backend, sink, gate) = (
            self.backend.clone(),
            self.background.sink(),
            self.thumbs.clone(),
        );
        self.spawn(async move {
            let _turn = gate.acquire().await;
            let id = request.id;
            match backend.pictures(request).await {
                Some(pictures) => {
                    sink.send(ServiceEvent::Editor(EditorEvent::Pictures { id, pictures }));
                }
                None => tracing::warn!("Edit: the frames of a picture could not be read"),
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
/// when they are deleted meanwhile. A saved project names the files
/// themselves: these links go when Cliptera closes.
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

/// `my clip.mkv` → `my clip_part.mp4`, or `.mov` where it is see-through:
/// MP4 can't be.
pub fn part_name(first: &Path, see_through: bool) -> String {
    let name = export_name(first);
    let stem = name.strip_suffix("_edit.mp4").unwrap_or(&name);
    let stem = stem.strip_suffix("_part").unwrap_or(stem);
    let extension = if see_through { "mov" } else { "mp4" };
    format!("{stem}_part.{extension}")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::domain::editor::tests::asset;
    use crate::domain::media::{file_name_lossy, has_audio_extension, has_image_extension, is_gif};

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
                if has_image_extension(&request.path) {
                    asset.has_audio = false;
                    asset.size = Some((400, 200));
                    (asset.kind, asset.duration) = match is_gif(&request.path) {
                        true => (AssetKind::Gif, 2.0),
                        false => (AssetKind::Image, 0.0),
                    };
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
        fn pictures(&self, request: PicturesRequest) -> BoxFuture<Option<Pictures>> {
            Box::pin(async move {
                let (rate, count) = request.frames();
                Some(Pictures {
                    rate,
                    frames: (0..count)
                        .map(|n| VideoFrame {
                            width: 1,
                            height: 1,
                            rgba: vec![n as u8, 0, 0, 255],
                        })
                        .collect(),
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
        assert_eq!(
            part_name(Path::new("/v/my clip.mkv"), false),
            "my clip_part.mp4"
        );
        assert_eq!(part_name(Path::new("a_part.mp4"), true), "a_part.mov");
    }

    #[test]
    fn pictures_are_read_small_and_gifs_at_a_steady_rate() {
        let mut request = PicturesRequest {
            id: 1,
            path: "a.png".into(),
            ffmpeg: "ffmpeg".into(),
            kind: AssetKind::Image,
            duration: 0.0,
            size: (1920, 1080),
        };
        assert_eq!(request.shown_size(), (480, 270));
        assert_eq!(request.frames(), (1.0, 1));
        request.size = (101, 51);
        assert_eq!(request.shown_size(), (100, 50), "never larger, always even");
        request.kind = AssetKind::Gif;
        request.duration = 2.0;
        assert_eq!(request.frames(), (15.0, 30));
        request.duration = 60.0;
        assert_eq!(request.frames(), (2.5, GIF_FRAMES));
        let frame = |n: u8| VideoFrame {
            width: 1,
            height: 1,
            rgba: vec![n],
        };
        let pictures = Pictures {
            rate: 10.0,
            frames: vec![frame(0), frame(1), frame(2)],
        };
        assert_eq!(pictures.at(0.15).map(|f| f.rgba[0]), Some(1));
        assert_eq!(pictures.at(9.0).map(|f| f.rgba[0]), Some(2));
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
