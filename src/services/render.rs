//! Rendering one clip at a time with FFmpeg.
//!
//! [`RenderBackend`] is the port implemented by `infrastructure::ffmpeg`. It
//! reports progress and the final result on the event channel. A render
//! produces many events over time, so [`RenderService::start`] returns
//! immediately. Starting another render while one is active is rejected.

use std::path::{Path, PathBuf};

use thiserror::Error;
use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, EventSink, ServiceEvent};
use crate::domain::{Clip, JobId, Progress, RenderMode};

#[derive(Debug, Clone, PartialEq)]
pub enum RenderEvent {
    Started {
        job: JobId,
    },
    Progress {
        job: JobId,
        progress: Progress,
    },
    /// A line worth surfacing in the Live Log (e.g. an Auto fallback).
    Output {
        job: JobId,
        line: String,
    },
    Finished {
        job: JobId,
        output: PathBuf,
    },
    Failed {
        job: JobId,
        reason: String,
    },
    Cancelled {
        job: JobId,
    },
}

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("a render is already running")]
    Busy,
    #[error("job {0} is not running")]
    NotRunning(JobId),
}

/// Runs FFmpeg for one job. Must not block; reports everything (including
/// the final result) through `sink`, since progress arrives over time.
pub trait RenderBackend: Send + Sync {
    fn render(
        &self,
        ffmpeg: &Path,
        ffprobe: &Path,
        job: JobId,
        clip: Clip,
        mode: RenderMode,
        sink: EventSink,
    ) -> BoxFuture<()>;
}

pub struct RenderService {
    backend: std::sync::Arc<dyn RenderBackend>,
    background: Background,
    running: Option<(JobId, AbortHandle)>,
}

impl RenderService {
    pub fn new(backend: std::sync::Arc<dyn RenderBackend>, background: Background) -> Self {
        Self {
            backend,
            background,
            running: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    /// Starts rendering `job`. Returns immediately; progress and the result
    /// arrive as [`RenderEvent`]s.
    pub fn start(
        &mut self,
        job: JobId,
        clip: Clip,
        mode: RenderMode,
        ffmpeg: PathBuf,
        ffprobe: PathBuf,
    ) -> Result<(), RenderError> {
        if self.running.is_some() {
            return Err(RenderError::Busy);
        }
        let sink = self.background.sink();
        let backend = self.backend.clone();
        let handle = self.background.spawn(async move {
            backend
                .render(&ffmpeg, &ffprobe, job, clip, mode, sink)
                .await;
        });
        self.running = Some((job, handle));
        Ok(())
    }

    /// Kills the running job's FFmpeg process. Since the task is aborted
    /// mid-flight, it cannot report its own cancellation; this sends the
    /// [`RenderEvent::Cancelled`] event.
    pub fn cancel(&mut self, job: JobId) -> Result<(), RenderError> {
        match &self.running {
            Some((running, _)) if *running == job => {
                let (_, handle) = self.running.take().expect("checked above");
                handle.abort();
                self.background
                    .sink()
                    .send(ServiceEvent::Render(RenderEvent::Cancelled { job }));
                Ok(())
            }
            _ => Err(RenderError::NotRunning(job)),
        }
    }

    /// Call once a terminal [`RenderEvent`] (other than one from `cancel`)
    /// has been observed for `job`, so a new render can start.
    pub fn clear_finished(&mut self, job: JobId) {
        if matches!(&self.running, Some((running, _)) if *running == job) {
            self.running = None;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::domain::job::tests::sample_clip;
    use crate::services::background::tests::background;

    /// Sends a fixed sequence of events, or hangs until aborted.
    pub(crate) struct FakeBackend {
        pub events: Vec<RenderEvent>,
        pub hang: bool,
        pub calls: Arc<AtomicUsize>,
    }

    impl FakeBackend {
        pub(crate) fn finishing(output: PathBuf) -> Self {
            Self {
                events: vec![],
                hang: false,
                calls: Arc::new(AtomicUsize::new(0)),
            }
            .with_finish(output)
        }

        fn with_finish(mut self, output: PathBuf) -> Self {
            self.events.push(RenderEvent::Finished {
                job: JobId::new(0),
                output,
            });
            self
        }

        pub(crate) fn hanging() -> Self {
            Self {
                events: vec![],
                hang: true,
                calls: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl RenderBackend for FakeBackend {
        fn render(
            &self,
            _ffmpeg: &Path,
            _ffprobe: &Path,
            job: JobId,
            _clip: Clip,
            _mode: RenderMode,
            sink: EventSink,
        ) -> BoxFuture<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let events = self.events.clone();
            let hang = self.hang;
            Box::pin(async move {
                sink.send(ServiceEvent::Render(RenderEvent::Started { job }));
                if hang {
                    std::future::pending::<()>().await;
                }
                for event in events {
                    let event = match event {
                        RenderEvent::Finished { output, .. } => {
                            RenderEvent::Finished { job, output }
                        }
                        RenderEvent::Failed { reason, .. } => RenderEvent::Failed { job, reason },
                        other => other,
                    };
                    sink.send(ServiceEvent::Render(event));
                }
            })
        }
    }

    fn next_render_event(events: &crate::services::background::ServiceEvents) -> RenderEvent {
        match events.recv_timeout(Duration::from_secs(5)) {
            Some(ServiceEvent::Render(event)) => event,
            other => panic!("expected a render event, got {other:?}"),
        }
    }

    #[test]
    fn start_reports_progress_then_finishes() {
        let (_rt, background, events) = background();
        let backend = Arc::new(FakeBackend::finishing(PathBuf::from("out.mp4")));
        let mut service = RenderService::new(backend, background);
        let clip = sample_clip();
        service
            .start(
                JobId::new(1),
                clip,
                RenderMode::StreamCopy,
                PathBuf::from("ffmpeg"),
                PathBuf::from("ffprobe"),
            )
            .unwrap();
        assert_eq!(
            next_render_event(&events),
            RenderEvent::Started { job: JobId::new(1) }
        );
        assert_eq!(
            next_render_event(&events),
            RenderEvent::Finished {
                job: JobId::new(1),
                output: PathBuf::from("out.mp4"),
            }
        );
    }

    #[test]
    fn a_second_start_is_rejected_while_busy() {
        let (_rt, background, _events) = background();
        let backend = Arc::new(FakeBackend::hanging());
        let mut service = RenderService::new(backend, background);
        let clip = sample_clip();
        service
            .start(
                JobId::new(1),
                clip.clone(),
                RenderMode::StreamCopy,
                PathBuf::from("ffmpeg"),
                PathBuf::from("ffprobe"),
            )
            .unwrap();
        assert!(matches!(
            service.start(
                JobId::new(2),
                clip,
                RenderMode::StreamCopy,
                PathBuf::from("ffmpeg"),
                PathBuf::from("ffprobe"),
            ),
            Err(RenderError::Busy)
        ));
        service.clear_finished(JobId::new(1));
        assert!(!service.is_busy());
    }

    #[test]
    fn cancel_aborts_and_reports_the_running_job_only() {
        let (_rt, background, events) = background();
        let backend = Arc::new(FakeBackend::hanging());
        let mut service = RenderService::new(backend, background);
        service
            .start(
                JobId::new(1),
                sample_clip(),
                RenderMode::StreamCopy,
                PathBuf::from("ffmpeg"),
                PathBuf::from("ffprobe"),
            )
            .unwrap();
        assert_eq!(
            next_render_event(&events),
            RenderEvent::Started { job: JobId::new(1) }
        );
        assert!(matches!(
            service.cancel(JobId::new(2)),
            Err(RenderError::NotRunning(_))
        ));
        service.cancel(JobId::new(1)).unwrap();
        assert_eq!(
            next_render_event(&events),
            RenderEvent::Cancelled { job: JobId::new(1) }
        );
        assert!(!service.is_busy());
    }
}
