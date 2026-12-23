//! Background execution and the event channel back to the UI thread.
//!
//! Services start work on the Tokio runtime through [`Background`]. Work
//! never touches application state: it reports results as
//! [`ServiceEvent`]s over a standard channel. The UI thread drains the
//! channel ([`ServiceEvents::drain`]) and hands each event to the
//! `AppController`, which is the only owner of state.

use std::future::Future;
use std::pin::Pin;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::task::AbortHandle;

use super::auto_edit::AutoEditEvent;
use super::cutout::CutoutEvent;
use super::director::DirectorEvent;
use super::editor::EditorEvent;
use super::media::MediaEvent;
use super::playback::PlaybackEvent;
use super::project::ProjectEvent;
use super::render::RenderEvent;
use super::source::SourceEvent;
use super::thumbnails::Thumbnail;
use super::tools::ToolEvent;
use super::update::UpdateEvent;

/// A boxed, sendable future, used by the object-safe service ports.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Results of background work, delivered to the UI thread.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceEvent {
    AutoEdit(AutoEditEvent),
    Cutout(CutoutEvent),
    Director(Box<DirectorEvent>),
    /// The preview player of Speaker View.
    DirectorPlayback(PlaybackEvent),
    Editor(EditorEvent),
    /// The preview player of Edit.
    EditPlayback(PlaybackEvent),
    Media(MediaEvent),
    Playback(PlaybackEvent),
    Project(Box<ProjectEvent>),
    Render(RenderEvent),
    Source(SourceEvent),
    /// A small picture for the Clip Range.
    Thumbnail(Thumbnail),
    Tool(ToolEvent),
    /// Updates of Cliptera itself.
    Update(UpdateEvent),
}

/// Has the UI thread take the events now, not when it next looks for them.
type Waker = Arc<OnceLock<Box<dyn Fn() + Send + Sync>>>;

/// Sending half of the service event channel. Cheap to clone and `Send`.
#[derive(Clone)]
pub struct EventSink(Sender<ServiceEvent>, Waker);

impl std::fmt::Debug for EventSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventSink")
    }
}

impl EventSink {
    /// Sends an event. If the UI has shut down the event is dropped.
    pub fn send(&self, event: ServiceEvent) {
        let _ = self.0.send(event);
    }

    /// Sends an event the user is waiting for: it is taken at once.
    pub fn send_now(&self, event: ServiceEvent) {
        self.send(event);
        if let Some(wake) = self.1.get() {
            wake();
        }
    }
}

/// Receiving half of the service event channel, owned by the UI thread.
pub struct ServiceEvents(Receiver<ServiceEvent>, Waker);

impl ServiceEvents {
    /// `wake` is called, on any thread, for events that are to be taken at
    /// once. Set once, by the window that takes them.
    pub fn on_urgent(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.1.set(Box::new(wake));
    }

    /// Returns every event received so far, without blocking.
    pub fn drain(&self) -> Vec<ServiceEvent> {
        self.0.try_iter().collect()
    }

    /// Blocks until an event arrives. Intended for tests and tools, never
    /// for the UI thread.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<ServiceEvent> {
        self.0.recv_timeout(timeout).ok()
    }
}

/// Spawns work on the Tokio runtime and gives it a way to report back.
#[derive(Debug, Clone)]
pub struct Background {
    runtime: Handle,
    sink: EventSink,
}

impl Background {
    pub fn new(runtime: Handle) -> (Self, ServiceEvents) {
        let (sender, receiver) = mpsc::channel();
        let waker = Waker::default();
        (
            Self {
                runtime,
                sink: EventSink(sender, waker.clone()),
            },
            ServiceEvents(receiver, waker),
        )
    }

    pub fn sink(&self) -> EventSink {
        self.sink.clone()
    }

    /// Runs `task` on the runtime. Never blocks the caller. Aborting the
    /// returned handle drops the task, which kills any child process it
    /// started (processes are spawned with kill-on-drop).
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
        self.runtime.spawn(task).abort_handle()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A runtime plus a [`Background`] bound to it, for service tests.
    pub(crate) fn background() -> (tokio::runtime::Runtime, Background, ServiceEvents) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (background, events) = Background::new(runtime.handle().clone());
        (runtime, background, events)
    }

    #[test]
    fn spawned_work_reports_through_the_channel() {
        let (_runtime, background, events) = background();
        let sink = background.sink();
        background.spawn(async move {
            sink.send(ServiceEvent::Tool(ToolEvent::test_event()));
        });
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Some(ServiceEvent::Tool(ToolEvent::test_event()))
        );
        assert!(events.drain().is_empty());
    }
}
