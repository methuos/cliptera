//! Operation identities reject stale events after cancellation or replacement.
use super::background::{EventSink, ServiceEvent};
use super::source::SourceEvent;
use crate::domain::{JobId, TimeRange, Timecode};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Transfer(u64),
    /// A live recording; separate from downloads so each can be stopped or
    /// cancelled without touching the other.
    Record(u64),
    Clip(JobId),
    Live(u64),
}
/// Position of a selection inside a keyframe-aligned copy, or in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedCut {
    /// From the copy's first video frame to the selection's start.
    pub lead: Timecode,
    /// Length of the copy.
    pub copied: Timecode,
    /// Not a copy: `lead` is a position in a file of the user's.
    pub of_file: bool,
}
impl CachedCut {
    pub fn of_file(duration: Timecode, selection: TimeRange) -> Self {
        Self {
            lead: selection.start(),
            copied: duration,
            of_file: true,
        }
    }

    /// `None` when the copy does not contain the selection.
    pub fn new(copied: TimeRange, selection: TimeRange) -> Option<Self> {
        Some(Self {
            lead: selection.start().checked_sub(copied.start())?,
            copied: copied.duration(),
            of_file: false,
        })
    }
}
#[derive(Clone)]
pub struct OperationControl {
    pub operation: Operation,
    pub stop: watch::Receiver<bool>,
    pub expected_duration: Option<Timecode>,
    /// Where the expected part lies in a copy that is longer than it.
    pub cut: Option<CachedCut>,
    /// The user cancelled: what was captured so far is not wanted.
    pub discard: Arc<AtomicBool>,
    sink: EventSink,
}
impl OperationControl {
    pub fn new(operation: Operation, sink: EventSink) -> (watch::Sender<bool>, Self) {
        let (stop, receiver) = watch::channel(false);
        (
            stop,
            Self {
                operation,
                stop: receiver,
                sink,
                expected_duration: None,
                cut: None,
                discard: Arc::default(),
            },
        )
    }
    /// Something to know about what is being made, said once it is saved.
    pub fn note(&self, text: impl Into<String>) {
        self.sink.send(ServiceEvent::Source(SourceEvent::Note {
            operation: self.operation,
            text: text.into(),
        }));
    }
    pub fn report(&self, phase: impl Into<String>, fraction: Option<f32>) {
        self.sink.send(ServiceEvent::Source(SourceEvent::Progress {
            operation: self.operation,
            phase: phase.into(),
            fraction: fraction
                .filter(|n| n.is_finite())
                .map(|n| n.clamp(0.0, 1.0)),
        }));
    }
}
