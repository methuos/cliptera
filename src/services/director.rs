//! Speaker View's work outside the app's own thread: setting up its models,
//! looking into files, the analysis, and making the video. Every task has a
//! number, so that one that was cancelled or replaced changes nothing any
//! more.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, EventSink, ServiceEvent};
use super::playback::VideoFrame;
use crate::domain::director::{
    Analysis, Camera, Cast, Clock, DirectorSettings, Project, Seen, Synced, Turn,
};

/// Something dragged rests once it hasn't moved for so long.
const REST: Duration = Duration::from_millis(150);

/// FFmpeg and ffprobe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

/// The parts of an analysis. Voices and faces are looked for at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Sound,
    Syncing,
    Voices,
    Faces,
    Deciding,
}

impl Stage {
    pub const ALL: [Self; 5] = [
        Self::Sound,
        Self::Syncing,
        Self::Voices,
        Self::Faces,
        Self::Deciding,
    ];
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnalyzeRequest {
    pub tools: Tools,
    pub cameras: Vec<Camera>,
    pub master: usize,
    /// How many people speak; counted if 0.
    pub people: u8,
}

/// What an analysis found. Who is who follows from it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Found {
    pub synced: Vec<(Clock, Synced, f32)>,
    pub turns: Vec<Turn>,
    pub seen: Vec<Seen>,
}

impl From<Found> for Analysis {
    fn from(found: Found) -> Self {
        Self {
            turns: found.turns,
            seen: found.seen,
            cast: Cast::default(),
        }
    }
}

/// A stretch of one camera to be looked at again, in its own time.
#[derive(Debug, Clone, PartialEq)]
pub struct LookRequest {
    pub tools: Tools,
    pub cameras: Vec<Camera>,
    pub master: usize,
    /// For each camera that is shown then.
    pub spans: Vec<(usize, (f64, f64))>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderRequest {
    pub tools: Tools,
    pub project: Project,
    pub settings: DirectorSettings,
    pub output: PathBuf,
}

/// Small pictures for the timeline: a camera's file and a time in it.
#[derive(Debug, Clone, PartialEq)]
pub struct ThumbsRequest {
    pub ffmpeg: PathBuf,
    pub wanted: Vec<(u32, PathBuf, f64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DirectorUpdate {
    SettingUp {
        text: String,
        fraction: Option<f32>,
    },
    SetUp(Result<(), String>),
    /// A camera's file, as it was asked for.
    Inspected {
        path: PathBuf,
        camera: Result<Box<Camera>, String>,
    },
    /// An analysis made before of these files.
    Recalled(Option<Box<(Project, DirectorSettings)>>),
    Progress {
        stage: Stage,
        fraction: Option<f32>,
    },
    Analyzed(Result<Box<Found>, String>),
    LookedAgain(Result<Vec<LookedAt>, String>),
    Rendering {
        text: String,
        fraction: f32,
    },
    Rendered(Result<PathBuf, String>),
    Thumb {
        shot: u32,
        frame: VideoFrame,
    },
    /// The sound of a track that isn't a file's first, alone in a file.
    Sound(Result<PathBuf, String>),
    /// What was dragged rests.
    Rests,
}

/// What one camera saw when it was looked at again.
#[derive(Debug, Clone, PartialEq)]
pub struct LookedAt {
    pub camera: usize,
    pub span: (f64, f64),
    pub seen: Seen,
}

/// Which work an event is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Setup,
    /// One for each file added.
    Inspection,
    Recall,
    Analysis,
    Render,
    Thumbs,
    Sound,
    /// Something is dragged.
    Drag,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DirectorEvent {
    pub work: Work,
    pub task: u64,
    pub update: DirectorUpdate,
}

/// Reports what a task does.
#[derive(Clone)]
pub struct DirectorReporter {
    work: Work,
    task: u64,
    sink: EventSink,
}

impl DirectorReporter {
    pub fn send(&self, update: DirectorUpdate) {
        self.sink
            .send(ServiceEvent::Director(Box::new(DirectorEvent {
                work: self.work,
                task: self.task,
                update,
            })));
    }

    pub fn progress(&self, stage: Stage, fraction: Option<f32>) {
        self.send(DirectorUpdate::Progress { stage, fraction });
    }
}

pub trait DirectorBackend: Send + Sync {
    /// Whether the models are there. Must not block.
    fn ready(&self) -> bool;
    /// Megabytes to download before it is.
    fn download_size(&self) -> u32 {
        0
    }
    fn set_up(&self, report: DirectorReporter) -> BoxFuture<Result<(), String>>;
    fn inspect(&self, tools: Tools, path: PathBuf) -> BoxFuture<Result<Camera, String>>;
    fn analyze(
        &self,
        request: AnalyzeRequest,
        report: DirectorReporter,
    ) -> BoxFuture<Result<Found, String>>;
    fn look_again(
        &self,
        request: LookRequest,
        report: DirectorReporter,
    ) -> BoxFuture<Result<Vec<LookedAt>, String>>;
    fn render(
        &self,
        request: RenderRequest,
        report: DirectorReporter,
    ) -> BoxFuture<Result<PathBuf, String>>;
    /// Sends a [`DirectorUpdate::Thumb`] for each.
    fn thumbs(&self, request: ThumbsRequest, report: DirectorReporter) -> BoxFuture<()>;
    /// The sound track `track` of a file, alone in a file.
    fn sound(
        &self,
        tools: Tools,
        path: PathBuf,
        track: usize,
    ) -> BoxFuture<Result<PathBuf, String>>;
    /// What was found in these files before.
    fn recall(&self, _cameras: Vec<Camera>) -> BoxFuture<Option<(Project, DirectorSettings)>> {
        Box::pin(async { None })
    }
    /// Keeps what was found, for when the same files are opened again.
    fn keep(&self, _project: Project, _settings: DirectorSettings) -> BoxFuture<()> {
        Box::pin(async {})
    }
}

/// A task that runs, and its number.
type Running = Option<(u64, AbortHandle)>;

pub struct DirectorService {
    backend: Arc<dyn DirectorBackend>,
    background: Background,
    next: u64,
    setup: Running,
    inspections: Vec<(u64, AbortHandle)>,
    recall: Running,
    analysis: Running,
    render: Running,
    thumbs: Running,
    sound: Running,
    drag: Running,
}

impl DirectorService {
    pub fn new(backend: Arc<dyn DirectorBackend>, background: Background) -> Self {
        Self {
            backend,
            background,
            next: 0,
            setup: None,
            inspections: Vec::new(),
            recall: None,
            analysis: None,
            render: None,
            thumbs: None,
            sound: None,
            drag: None,
        }
    }

    pub fn ready(&self) -> bool {
        self.backend.ready()
    }

    pub fn download_size(&self) -> u32 {
        self.backend.download_size()
    }

    fn slot(&mut self, work: Work) -> Option<&mut Running> {
        Some(match work {
            Work::Setup => &mut self.setup,
            Work::Inspection => return None,
            Work::Recall => &mut self.recall,
            Work::Analysis => &mut self.analysis,
            Work::Render => &mut self.render,
            Work::Thumbs => &mut self.thumbs,
            Work::Sound => &mut self.sound,
            Work::Drag => &mut self.drag,
        })
    }

    /// Starts a task, in place of the one of its kind that runs.
    fn start(
        &mut self,
        work: Work,
        run: impl FnOnce(&dyn DirectorBackend, DirectorReporter) -> BoxFuture<DirectorUpdate>,
    ) {
        self.cancel(work);
        self.next += 1;
        let task = self.next;
        let report = DirectorReporter {
            work,
            task,
            sink: self.background.sink(),
        };
        let running = run(self.backend.as_ref(), report.clone());
        let handle = self.background.spawn(async move {
            let ended = running.await;
            report.send(ended);
        });
        match self.slot(work) {
            Some(slot) => *slot = Some((task, handle)),
            None => self.inspections.push((task, handle)),
        }
    }

    pub fn set_up(&mut self) {
        self.start(Work::Setup, |backend, report| {
            let work = backend.set_up(report);
            Box::pin(async { DirectorUpdate::SetUp(work.await) })
        });
    }

    pub fn inspect(&mut self, tools: Tools, path: PathBuf) {
        self.start(Work::Inspection, |backend, _| {
            let work = backend.inspect(tools, path.clone());
            Box::pin(async {
                DirectorUpdate::Inspected {
                    path,
                    camera: work.await.map(Box::new),
                }
            })
        });
    }

    pub fn recall(&mut self, cameras: Vec<Camera>) {
        self.start(Work::Recall, |backend, _| {
            let work = backend.recall(cameras);
            Box::pin(async { DirectorUpdate::Recalled(work.await.map(Box::new)) })
        });
    }

    /// Goes on when another project is opened.
    pub fn keep(&self, project: Project, settings: DirectorSettings) {
        self.background.spawn(self.backend.keep(project, settings));
    }

    pub fn analyze(&mut self, request: AnalyzeRequest) {
        self.start(Work::Analysis, |backend, report| {
            let work = backend.analyze(request, report);
            Box::pin(async { DirectorUpdate::Analyzed(work.await.map(Box::new)) })
        });
    }

    pub fn look_again(&mut self, request: LookRequest) {
        self.start(Work::Analysis, |backend, report| {
            let work = backend.look_again(request, report);
            Box::pin(async { DirectorUpdate::LookedAgain(work.await) })
        });
    }

    pub fn render(&mut self, request: RenderRequest) {
        self.start(Work::Render, |backend, report| {
            let work = backend.render(request, report);
            Box::pin(async { DirectorUpdate::Rendered(work.await) })
        });
    }

    pub fn thumbs(&mut self, request: ThumbsRequest) {
        self.cancel(Work::Thumbs);
        self.next += 1;
        let report = DirectorReporter {
            work: Work::Thumbs,
            task: self.next,
            sink: self.background.sink(),
        };
        let task = self.background.spawn(self.backend.thumbs(request, report));
        self.thumbs = Some((self.next, task));
    }

    pub fn sound(&mut self, tools: Tools, path: PathBuf, track: usize) {
        self.start(Work::Sound, |backend, _| {
            let work = backend.sound(tools, path, track);
            Box::pin(async { DirectorUpdate::Sound(work.await) })
        });
    }

    /// Something was dragged a little further: tells once it rests.
    pub fn dragged(&mut self) {
        self.start(Work::Drag, |_, _| {
            Box::pin(async {
                tokio::time::sleep(REST).await;
                DirectorUpdate::Rests
            })
        });
    }

    /// Stops a task and everything it started. What it already reported is
    /// no longer current.
    pub fn cancel(&mut self, work: Work) {
        if let Some((_, handle)) = self.slot(work).and_then(Option::take) {
            handle.abort();
        }
    }

    pub fn runs(&mut self, work: Work) -> bool {
        match self.slot(work) {
            Some(slot) => slot.is_some(),
            None => !self.inspections.is_empty(),
        }
    }

    /// Everything but the setup, which other projects need as well.
    pub fn forget_project(&mut self) {
        for work in [
            Work::Recall,
            Work::Analysis,
            Work::Render,
            Work::Thumbs,
            Work::Sound,
            Work::Drag,
        ] {
            self.cancel(work);
        }
        for (_, handle) in self.inspections.drain(..) {
            handle.abort();
        }
    }

    pub fn shutdown(&mut self) {
        self.forget_project();
        self.cancel(Work::Setup);
    }

    /// Whether an event is from a task that still counts. One that says that
    /// its task ended is the last of it.
    pub fn admit(&mut self, event: &DirectorEvent) -> bool {
        let ends = !matches!(
            event.update,
            DirectorUpdate::SettingUp { .. }
                | DirectorUpdate::Progress { .. }
                | DirectorUpdate::Rendering { .. }
                | DirectorUpdate::Thumb { .. }
        );
        match self.slot(event.work) {
            Some(slot) => {
                let current = slot.as_ref().is_some_and(|(task, _)| *task == event.task);
                if current && ends {
                    *slot = None;
                }
                current
            }
            None => {
                let at = self.inspections.iter().position(|(t, _)| *t == event.task);
                if let Some(at) = at {
                    self.inspections.remove(at);
                }
                at.is_some()
            }
        }
    }
}

/// `talk.mp4` → `talk_speaker_view.mp4`.
pub fn output_name(source: &std::path::Path) -> String {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let stem: String = stem.chars().take(60).collect();
    format!("{}_speaker_view.mp4", stem.trim())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::domain::director::{Area, FaceTrack, Look};
    use crate::domain::media::Rational;
    use crate::services::background::tests::background;

    /// Two people who speak for ten seconds each, in every video.
    #[derive(Default)]
    pub(crate) struct FakeDirector {
        pub ready: AtomicBool,
        /// The analysis waits for ever.
        pub slow: bool,
        pub fails: bool,
        pub unsure: bool,
    }

    fn face(x: f32, talks: (f64, f64)) -> FaceTrack {
        let looks = (0..100).map(|n| {
            let at = f64::from(n) * 0.2;
            let talks = at >= talks.0 && at < talks.1;
            Look {
                at,
                area: Area {
                    x,
                    y: 0.25,
                    width: 0.1,
                    height: 0.2,
                },
                sure: 0.9,
                frontal: 0.9,
                speaks: if talks { 0.95 } else { 0.05 },
            }
        });
        FaceTrack {
            looks: looks.collect(),
        }
    }

    impl DirectorBackend for FakeDirector {
        fn ready(&self) -> bool {
            self.ready.load(Ordering::SeqCst)
        }
        fn download_size(&self) -> u32 {
            37
        }
        fn set_up(&self, report: DirectorReporter) -> BoxFuture<Result<(), String>> {
            report.send(DirectorUpdate::SettingUp {
                text: "Downloading".into(),
                fraction: Some(0.5),
            });
            let result = match self.fails {
                true => Err("offline".to_owned()),
                false => {
                    self.ready.store(true, Ordering::SeqCst);
                    Ok(())
                }
            };
            Box::pin(async { result })
        }
        fn inspect(&self, _: Tools, path: PathBuf) -> BoxFuture<Result<Camera, String>> {
            let silent = path.to_string_lossy().contains("silent");
            let camera = Camera {
                id: 0,
                duration: 20.0,
                size: (1920, 1080),
                rate: Rational::new(25, 1).unwrap(),
                sounds: match silent {
                    true => Vec::new(),
                    false => vec!["1".into(), "2".into()],
                },
                track: 0,
                timecode: None,
                clock: Clock::default(),
                synced: Synced::Waiting,
                sync_sure: 0.0,
                enabled: true,
                path,
            };
            let broken = camera.path.to_string_lossy().contains("broken");
            Box::pin(async move {
                match broken {
                    true => Err("This isn't a video".into()),
                    false => Ok(camera),
                }
            })
        }
        fn analyze(
            &self,
            request: AnalyzeRequest,
            report: DirectorReporter,
        ) -> BoxFuture<Result<Found, String>> {
            report.progress(Stage::Voices, Some(0.5));
            let (slow, fails, unsure) = (self.slow, self.fails, self.unsure);
            Box::pin(async move {
                if slow {
                    std::future::pending::<()>().await;
                }
                if fails {
                    return Err("the sound can't be read".into());
                }
                let turn = |voice, start, end| Turn {
                    voice,
                    start,
                    end,
                    sure: 0.9,
                };
                let synced = |n: usize| match (n == request.master, unsure) {
                    (true, _) => (Clock::default(), Synced::Master, 1.0),
                    (_, true) => (Clock::default(), Synced::Unsure, 0.2),
                    _ => (Clock::default(), Synced::Sound, 0.9),
                };
                Ok(Found {
                    synced: (0..request.cameras.len()).map(synced).collect(),
                    turns: vec![turn(0, 0.0, 10.0), turn(1, 10.0, 20.0)],
                    seen: vec![
                        Seen {
                            faces: vec![face(0.1, (0.0, 10.0)), face(0.7, (10.0, 20.0))],
                            cuts: Vec::new(),
                        };
                        request.cameras.len()
                    ],
                })
            })
        }
        fn look_again(
            &self,
            request: LookRequest,
            _: DirectorReporter,
        ) -> BoxFuture<Result<Vec<LookedAt>, String>> {
            let looked = |(camera, span)| LookedAt {
                camera,
                span,
                seen: Seen::default(),
            };
            let looked = request.spans.into_iter().map(looked).collect();
            Box::pin(async { Ok(looked) })
        }
        fn render(
            &self,
            request: RenderRequest,
            report: DirectorReporter,
        ) -> BoxFuture<Result<PathBuf, String>> {
            report.send(DirectorUpdate::Rendering {
                text: "Rendering 50%".into(),
                fraction: 0.5,
            });
            let result = match self.fails {
                true => Err("the disk is full".into()),
                false => Ok(request.output),
            };
            Box::pin(async { result })
        }
        fn thumbs(&self, _: ThumbsRequest, _: DirectorReporter) -> BoxFuture<()> {
            Box::pin(async {})
        }
        fn sound(
            &self,
            _: Tools,
            path: PathBuf,
            track: usize,
        ) -> BoxFuture<Result<PathBuf, String>> {
            Box::pin(async move { Ok(path.with_extension(format!("{track}.mka"))) })
        }
    }

    fn tools() -> Tools {
        Tools {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
        }
    }

    fn request() -> AnalyzeRequest {
        AnalyzeRequest {
            tools: tools(),
            cameras: Vec::new(),
            master: 0,
            people: 0,
        }
    }

    #[test]
    fn what_an_older_task_reports_no_longer_counts() {
        let (_runtime, background, events) = background();
        let mut service = DirectorService::new(Arc::new(FakeDirector::default()), background);
        service.analyze(request());
        let next = || match events.recv_timeout(Duration::from_secs(5)) {
            Some(ServiceEvent::Director(event)) => *event,
            other => panic!("{other:?}"),
        };
        let (progress, ended) = (next(), next());
        // Analyzed again before the first one's events were read.
        service.analyze(request());
        assert!(!service.admit(&progress) && !service.admit(&ended));
        assert!(service.runs(Work::Analysis));
        let (progress, ended) = (next(), next());
        assert!(service.admit(&progress));
        assert!(service.runs(Work::Analysis));
        assert!(service.admit(&ended));
        assert!(!service.runs(Work::Analysis));
        // Its end counts once.
        assert!(!service.admit(&ended));
    }

    #[test]
    fn a_cancelled_task_stops_and_the_setup_outlives_the_project() {
        let (_runtime, background, events) = background();
        let slow = FakeDirector {
            slow: true,
            ..FakeDirector::default()
        };
        let mut service = DirectorService::new(Arc::new(slow), background);
        service.analyze(request());
        service.set_up();
        service.forget_project();
        assert!(!service.runs(Work::Analysis) && service.runs(Work::Setup));
        let mut set_up = false;
        while let Some(ServiceEvent::Director(event)) =
            events.recv_timeout(Duration::from_millis(300))
        {
            assert!(!service.admit(&event) || event.work == Work::Setup);
            set_up |= matches!(event.update, DirectorUpdate::SetUp(Ok(())));
        }
        assert!(set_up);
    }

    #[test]
    fn the_video_is_named_after_the_first_file() {
        let name = |path: &str| output_name(std::path::Path::new(path));
        assert_eq!(name("/v/my talk.mkv"), "my talk_speaker_view.mp4");
        assert_eq!(name("بودكاست.mp4"), "بودكاست_speaker_view.mp4");
        assert!(name(&"x".repeat(250)).len() < 80);
    }
}
