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
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::task::AbortHandle;

use super::auto_edit::AutoEditEvent;
use super::editor::EditorEvent;
use super::media::MediaEvent;
use super::playback::PlaybackEvent;
use super::render::RenderEvent;
use super::source::SourceEvent;
use super::tools::ToolEvent;
use super::update::UpdateEvent;

/// A boxed, sendable future, used by the object-safe service ports.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Results of background work, delivered to the UI thread.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceEvent {
    AutoEdit(AutoEditEvent),
    Editor(EditorEvent),
    /// The preview player of Edit.
    EditPlayback(PlaybackEvent),
    Media(MediaEvent),
    Playback(PlaybackEvent),
    Render(RenderEvent),
    Source(SourceEvent),
    Tool(ToolEvent),
    /// Updates of Cliptera itself.
    Update(UpdateEvent),
}

/// Sending half of the service event channel. Cheap to clone and `Send`.
#[derive(Debug, Clone)]
pub struct EventSink(Sender<ServiceEvent>);

impl EventSink {
    /// Sends an event. If the UI has shut down the event is dropped.
    pub fn send(&self, event: ServiceEvent) {
        let _ = self.0.send(event);
    }
}

/// Receiving half of the service event channel, owned by the UI thread.
pub struct ServiceEvents(Receiver<ServiceEvent>);

impl ServiceEvents {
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
        (
            Self {
                runtime,
                sink: EventSink(sender),
            },
            ServiceEvents(receiver),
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
