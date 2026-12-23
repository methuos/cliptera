//! Taking the background away behind the people in webcams: whether it is
//! set up, setting it up, and what a webcam looks like without it.

use std::sync::Arc;

use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, EventSink, ServiceEvent};
use crate::domain::StudioCrop;

/// A picture, red, green, blue and opacity for each pixel.
#[derive(Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

/// The person in one webcam, or nobody.
#[derive(Debug, Clone, PartialEq)]
pub struct Still {
    pub crop: StudioCrop,
    pub person: Option<Picture>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CutoutEvent {
    Progress { text: String, fraction: Option<f32> },
    SetUp(Result<(), String>),
    Stills(Result<Vec<Still>, String>),
}

/// Reports how far a setup is.
#[derive(Clone)]
pub struct CutoutReporter(EventSink);

impl CutoutReporter {
    pub fn progress(&self, text: &str, fraction: Option<f32>) {
        let text = text.to_owned();
        self.0.send(ServiceEvent::Cutout(CutoutEvent::Progress {
            text,
            fraction,
        }));
    }
}

pub trait CutoutBackend: Send + Sync {
    /// Whether it is set up. Must not block.
    fn ready(&self) -> bool;
    fn set_up(&self, report: CutoutReporter) -> BoxFuture<Result<(), String>>;
    /// The people in these parts of `picture`.
    fn stills(
        &self,
        picture: Picture,
        crops: Vec<StudioCrop>,
    ) -> BoxFuture<Result<Vec<Still>, String>>;
    /// Frees what [`Self::stills`] keeps for the next time.
    fn rest(&self) {}
}

pub struct CutoutService {
    backend: Arc<dyn CutoutBackend>,
    background: Background,
    setup: Option<AbortHandle>,
    looking: Option<AbortHandle>,
}

impl CutoutService {
    pub fn new(backend: Arc<dyn CutoutBackend>, background: Background) -> Self {
        Self {
            backend,
            background,
            setup: None,
            looking: None,
        }
    }

    pub fn ready(&self) -> bool {
        self.backend.ready()
    }

    pub fn setting_up(&self) -> bool {
        self.setup.is_some()
    }

    pub fn set_up(&mut self) {
        if self.setup.is_some() {
            return;
        }
        let sink = self.background.sink();
        let task = self.backend.set_up(CutoutReporter(sink.clone()));
        self.setup = Some(self.background.spawn(async move {
            let result = task.await;
            sink.send(ServiceEvent::Cutout(CutoutEvent::SetUp(result)));
        }));
    }

    /// Whether the setup that ended is the one running, and not one that was
    /// cancelled.
    pub fn finish_setup(&mut self) -> bool {
        self.setup.take().is_some()
    }

    /// What was downloaded so far is kept for the next time.
    pub fn cancel_setup(&mut self) {
        if let Some(task) = self.setup.take() {
            task.abort();
        }
    }

    pub fn looking(&self) -> bool {
        self.looking.is_some()
    }

    pub fn look(&mut self, picture: Picture, crops: Vec<StudioCrop>) {
        if self.looking.is_some() {
            return;
        }
        let sink = self.background.sink();
        let task = self.backend.stills(picture, crops);
        self.looking = Some(self.background.spawn(async move {
            let result = task.await;
            sink.send(ServiceEvent::Cutout(CutoutEvent::Stills(result)));
        }));
    }

    pub fn finish_look(&mut self) {
        self.looking = None;
    }

    pub fn rest(&mut self) {
        self.backend.rest();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// Sets up at once, or fails to, and finds someone in every webcam.
    #[derive(Default)]
    pub(crate) struct FakeCutout {
        pub ready: AtomicBool,
        pub offline: bool,
    }

    impl CutoutBackend for FakeCutout {
        fn ready(&self) -> bool {
            self.ready.load(Ordering::SeqCst)
        }
        fn set_up(&self, report: CutoutReporter) -> BoxFuture<Result<(), String>> {
            report.progress("Downloading", Some(0.5));
            let result = match self.offline {
                true => Err("offline".into()),
                false => {
                    self.ready.store(true, Ordering::SeqCst);
                    Ok(())
                }
            };
            Box::pin(async move { result })
        }
        fn stills(
            &self,
            picture: Picture,
            crops: Vec<StudioCrop>,
        ) -> BoxFuture<Result<Vec<Still>, String>> {
            let still = |crop| Still {
                crop,
                person: Some(picture.clone()),
            };
            let stills = crops.into_iter().map(still).collect();
            Box::pin(async move { Ok(stills) })
        }
    }
}
