//! Automatic editing of one local video, one task at a time.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, EventSink, ServiceEvent};
use crate::domain::media::Rational;
use crate::domain::{AutoEditSettings, CaptionLook, SubtitleLanguage, Word};

/// A local whisper.cpp command line tool and its model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechTools {
    pub binary: PathBuf,
    pub model: PathBuf,
    pub precise: Option<PreciseTools>,
}

/// What comes with an accurate model on a graphics card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreciseTools {
    /// The model's name where exact word times are computed.
    pub word_times: &'static str,
    /// A small model that tells languages apart.
    pub language_model: PathBuf,
}

/// What setting up subtitles takes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpeechSetup {
    /// To be downloaded, e.g. `240 MB`.
    pub size: String,
    /// It replaces simpler recognition of an earlier version.
    pub better: bool,
}

/// Where the subtitle words come from.
#[derive(Debug, Clone)]
pub enum Subtitles {
    Off,
    Transcribe(SpeechTools),
    /// Transcribed, then the words really said, pasted by the user, are
    /// fitted in place of the heard ones.
    Fit {
        tools: SpeechTools,
        text: String,
    },
    /// Words already transcribed from this source, in source time.
    Ready(Vec<Word>),
}

#[derive(Debug, Clone)]
pub struct EditRequest {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub source: PathBuf,
    /// Seconds.
    pub duration: f64,
    pub resolution: Option<(u32, u32)>,
    pub frame_rate: Option<Rational>,
    pub has_audio: bool,
    pub settings: AutoEditSettings,
    pub subtitles: Subtitles,
    /// How subtitles look: Settings → Cuts & Subtitles.
    pub look: CaptionLook,
    /// A file, or a new folder when cutting by time.
    pub output: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditSummary {
    pub output: PathBuf,
    /// Every video made.
    pub files: Vec<PathBuf>,
    /// Pauses cut, or parts made when cutting by time.
    pub cuts: usize,
    /// Seconds.
    pub before: f64,
    pub after: f64,
    /// `None` when subtitles are off.
    pub words: Option<usize>,
}

/// Words in source time.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub requested: SubtitleLanguage,
    /// What was spoken; never `Auto`.
    pub spoken: SubtitleLanguage,
    /// Some of it was in the other language.
    pub mixed: bool,
    pub words: Vec<Word>,
}

impl Transcript {
    pub fn serves(&self, language: SubtitleLanguage) -> bool {
        language == self.requested || (language == self.spoken && !self.mixed)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AutoEditUpdate {
    Progress {
        text: String,
        fraction: Option<f32>,
    },
    /// Sent before rendering, so a later run needn't transcribe again.
    Transcribed(Transcript),
    Finished(Result<EditSummary, String>),
    /// Subtitles written to be checked, without cutting: how many words.
    Written(Result<usize, String>),
    SpeechInstalled(Result<(), String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutoEditEvent {
    pub task: u64,
    pub update: AutoEditUpdate,
}

/// Reports one task's updates.
#[derive(Clone)]
pub struct AutoEditReporter {
    task: u64,
    sink: EventSink,
}

impl AutoEditReporter {
    pub fn new(task: u64, sink: EventSink) -> Self {
        Self { task, sink }
    }

    pub fn send(&self, update: AutoEditUpdate) {
        self.sink.send(ServiceEvent::AutoEdit(AutoEditEvent {
            task: self.task,
            update,
        }));
    }

    pub fn progress(&self, text: impl Into<String>, fraction: Option<f32>) {
        self.send(AutoEditUpdate::Progress {
            text: text.into(),
            fraction,
        });
    }
}

pub trait AutoEditBackend: Send + Sync {
    /// The installed speech tools, if any. Must not block.
    fn speech(&self) -> Option<SpeechTools>;
    fn speech_setup(&self) -> SpeechSetup {
        SpeechSetup::default()
    }
    fn edit(&self, request: EditRequest, report: AutoEditReporter) -> BoxFuture<()>;
    /// Only transcribes `request`'s source, so its words can be checked
    /// before it is cut: `Transcribed`, then `Written`.
    fn transcribe(&self, request: EditRequest, report: AutoEditReporter) -> BoxFuture<()>;
    fn install_speech(&self, report: AutoEditReporter) -> BoxFuture<()>;
}

pub struct AutoEditService {
    backend: Arc<dyn AutoEditBackend>,
    background: Background,
    next: u64,
    running: Option<(u64, AbortHandle)>,
}

impl AutoEditService {
    pub fn new(backend: Arc<dyn AutoEditBackend>, background: Background) -> Self {
        Self {
            backend,
            background,
            next: 0,
            running: None,
        }
    }

    pub fn speech_setup(&self) -> SpeechSetup {
        self.backend.speech_setup()
    }

    pub fn speech(&self) -> Option<SpeechTools> {
        self.backend.speech()
    }

    pub fn edit(&mut self, request: EditRequest) {
        self.start(|backend, report| backend.edit(request, report));
    }

    pub fn transcribe(&mut self, request: EditRequest) {
        self.start(|backend, report| backend.transcribe(request, report));
    }

    pub fn install_speech(&mut self) {
        self.start(|backend, report| backend.install_speech(report));
    }

    fn start(&mut self, run: impl FnOnce(&dyn AutoEditBackend, AutoEditReporter) -> BoxFuture<()>) {
        self.cancel();
        self.next += 1;
        let report = AutoEditReporter::new(self.next, self.background.sink());
        let task = run(self.backend.as_ref(), report);
        self.running = Some((self.next, self.background.spawn(task)));
    }

    /// Stops the running task and kills its processes. Events it already
    /// queued are no longer current.
    pub fn cancel(&mut self) {
        if let Some((_, handle)) = self.running.take() {
            handle.abort();
        }
    }

    pub fn finish(&mut self) {
        self.running = None;
    }

    pub fn is_current(&self, task: u64) -> bool {
        self.running.as_ref().is_some_and(|(id, _)| *id == task)
    }
}

// Titles of downloaded videos can be near the file name limit.
fn short_stem(source: &Path) -> String {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let stem: String = stem.chars().take(60).collect();
    stem.trim().to_owned()
}

/// `my vod.mkv` → `my vod_edited.mp4`.
pub fn output_name(source: &Path) -> String {
    format!("{}_edited.mp4", short_stem(source))
}

/// `my vod.mkv` → `my vod_subtitled.mp4`: the whole video with subtitles.
pub fn subtitled_name(source: &Path) -> String {
    format!("{}_subtitled.mp4", short_stem(source))
}

/// `my vod.mkv` → `my vod_parts`, the folder for parts cut by time.
pub fn parts_folder(source: &Path) -> String {
    format!("{}_parts", short_stem(source))
}

/// `my vod_03.mp4`, sorted correctly by name.
pub fn part_name(source: &Path, number: usize, total: usize) -> String {
    let digits = total.to_string().len().max(2);
    format!("{}_{number:0digits$}.mp4", short_stem(source))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Transcribes one word and "succeeds" without writing files.
    #[derive(Default)]
    pub(crate) struct FakeAutoEdit {
        pub speech: bool,
        /// The words each edit was given ready, or fitted, in order.
        pub given: std::sync::Mutex<Vec<Vec<Word>>>,
    }

    impl FakeAutoEdit {
        pub(crate) fn with_speech() -> Self {
            Self {
                speech: true,
                ..Self::default()
            }
        }

        fn heard(request: &EditRequest) -> Transcript {
            Transcript {
                requested: request.settings.language,
                spoken: SubtitleLanguage::English,
                mixed: false,
                words: vec![Word {
                    text: "hi".into(),
                    start: 0.0,
                    end: 1.0,
                }],
            }
        }
    }

    impl AutoEditBackend for FakeAutoEdit {
        fn speech(&self) -> Option<SpeechTools> {
            self.speech.then(|| SpeechTools {
                binary: "whisper-cli".into(),
                model: "model.bin".into(),
                precise: None,
            })
        }
        fn edit(&self, request: EditRequest, report: AutoEditReporter) -> BoxFuture<()> {
            match &request.subtitles {
                Subtitles::Ready(words) => self.given.lock().unwrap().push(words.clone()),
                Subtitles::Fit { text, .. } => {
                    let heard = Self::heard(&request).words;
                    let span = (0.0, request.duration);
                    let real = crate::domain::correction::timed(&heard, text, span);
                    self.given.lock().unwrap().push(real.words);
                }
                _ => {}
            }
            Box::pin(async move {
                let words = match &request.subtitles {
                    Subtitles::Off => None,
                    Subtitles::Ready(words) => Some(words.len()),
                    Subtitles::Transcribe(_) | Subtitles::Fit { .. } => {
                        report.send(AutoEditUpdate::Transcribed(Self::heard(&request)));
                        Some(1)
                    }
                };
                report.send(AutoEditUpdate::Finished(Ok(EditSummary {
                    files: vec![request.output.clone()],
                    output: request.output,
                    cuts: 3,
                    before: request.duration,
                    after: request.duration - 4.0,
                    words,
                })));
            })
        }
        fn transcribe(&self, request: EditRequest, report: AutoEditReporter) -> BoxFuture<()> {
            Box::pin(async move {
                report.send(AutoEditUpdate::Transcribed(Self::heard(&request)));
                report.send(AutoEditUpdate::Written(Ok(1)));
            })
        }
        fn install_speech(&self, report: AutoEditReporter) -> BoxFuture<()> {
            Box::pin(async move {
                report.send(AutoEditUpdate::SpeechInstalled(Err("offline".into())));
            })
        }
    }

    #[test]
    fn output_names_follow_the_source_and_are_bounded() {
        assert_eq!(output_name(Path::new("/v/my vod.mkv")), "my vod_edited.mp4");
        assert_eq!(output_name(Path::new("بث.mp4")), "بث_edited.mp4");
        let source = Path::new("/v/my vod.mkv");
        assert_eq!(parts_folder(source), "my vod_parts");
        assert_eq!(subtitled_name(source), "my vod_subtitled.mp4");
        assert_eq!(part_name(source, 3, 8), "my vod_03.mp4");
        assert_eq!(part_name(source, 3, 120), "my vod_003.mp4");
        assert!(output_name(Path::new(&"x".repeat(250))).len() < 80);
    }
}
