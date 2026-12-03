//! Structured logging.
//!
//! All application code logs through `tracing`. [`init`] installs two
//! outputs:
//!
//! * a human-readable formatter on stderr (filter via `RUST_LOG`), and
//! * a [`UiLogLayer`] that mirrors the same filtered tracing events into
//!   domain [`LogEvent`]s for the Live Terminal.

use std::fmt::Write as _;
use std::sync::mpsc::{self, Receiver, Sender};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

use crate::domain::{LogEvent, LogLevel, LogSource};

/// winit's warnings are about the desktop, not about Cliptera.
const DEFAULT_FILTER: &str = "warn,cliptera=info,winit=error,sctk=error,calloop=error";

#[derive(Debug, thiserror::Error)]
#[error("could not install the log subscriber: {0}")]
pub struct LoggingInitError(String);

/// Receiving end of the UI log channel.
pub struct LogReceiver(Receiver<LogEvent>);

impl LogReceiver {
    /// Returns all events received since the last call, without blocking.
    pub fn drain(&self) -> Vec<LogEvent> {
        self.0.try_iter().collect()
    }
}

/// Installs the global `tracing` subscriber. Call once, at startup.
pub fn init() -> Result<LogReceiver, LoggingInitError> {
    let (layer, receiver) = UiLogLayer::channel();
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    // Colours only for a terminal: a log file, or the Windows installer
    // showing the tool setup, would show their codes as text.
    let colours = std::io::IsTerminal::is_terminal(&std::io::stderr());
    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(colours),
        )
        .with(layer)
        .try_init()
        .map_err(|err| LoggingInitError(err.to_string()))?;
    Ok(receiver)
}

/// Forwards events to the UI as [`LogEvent`]s.
pub struct UiLogLayer {
    sender: Sender<LogEvent>,
}

impl UiLogLayer {
    pub fn channel() -> (Self, LogReceiver) {
        let (sender, receiver) = mpsc::channel();
        (Self { sender }, LogReceiver(receiver))
    }
}

impl<S: Subscriber> Layer<S> for UiLogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let metadata = event.metadata();
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let log_event = LogEvent::with_target(
            level_from_tracing(*metadata.level()),
            source_from_target(metadata.target()),
            metadata.target(),
            visitor.finish(),
        );
        // The receiver is gone only during shutdown; nothing to do then.
        let _ = self.sender.send(log_event);
    }
}

fn level_from_tracing(level: Level) -> LogLevel {
    match level {
        Level::TRACE => LogLevel::Trace,
        Level::DEBUG => LogLevel::Debug,
        Level::INFO => LogLevel::Info,
        Level::WARN => LogLevel::Warn,
        Level::ERROR => LogLevel::Error,
    }
}

/// Maps a `tracing` target (module path or explicit target) to a source.
pub fn source_from_target(target: &str) -> LogSource {
    let module = target.rsplit("::").next().unwrap_or(target);
    if target.contains("::ffprobe") {
        LogSource::Ffprobe
    } else if target.contains("::ffmpeg") {
        LogSource::Ffmpeg
    } else if target.contains("::ytdlp") {
        LogSource::YtDlp
    } else if target.contains("::mpv") || module == "playback" {
        LogSource::Playback
    } else if module == "settings" || module == "settings_store" {
        LogSource::Settings
    } else {
        LogSource::App
    }
}

/// Collects the `message` field, then any other fields as `key=value`.
#[derive(Default)]
struct MessageVisitor {
    message: String,
    fields: String,
}

impl MessageVisitor {
    fn finish(self) -> String {
        match (self.message.is_empty(), self.fields.is_empty()) {
            (_, true) => self.message,
            (true, false) => self.fields,
            (false, false) => format!("{} {}", self.message, self.fields),
        }
    }
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            self.push_field(field, format_args!("{value}"));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            self.push_field(field, format_args!("{value:?}"));
        }
    }
}

impl MessageVisitor {
    fn push_field(&mut self, field: &Field, value: std::fmt::Arguments<'_>) {
        if !self.fields.is_empty() {
            self.fields.push(' ');
        }
        let _ = write!(self.fields, "{}={}", field.name(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_map_to_sources() {
        assert_eq!(
            source_from_target("cliptera::infrastructure::ffprobe"),
            LogSource::Ffprobe
        );
        assert_eq!(
            source_from_target("cliptera::infrastructure::ffmpeg::progress"),
            LogSource::Ffmpeg
        );
        assert_eq!(
            source_from_target("cliptera::infrastructure::ytdlp"),
            LogSource::YtDlp
        );
        assert_eq!(
            source_from_target("cliptera::infrastructure::mpv"),
            LogSource::Playback
        );
        assert_eq!(
            source_from_target("cliptera::settings"),
            LogSource::Settings
        );
        assert_eq!(
            source_from_target("cliptera::app::controller"),
            LogSource::App
        );
    }

    #[test]
    fn layer_forwards_events_with_fields() {
        let (layer, receiver) = UiLogLayer::channel();
        let subscriber = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(target: "cliptera::infrastructure::ffprobe", code = 1, "probe failed");
            tracing::info!(target: "some_other_crate", "ignored");
        });
        let events = receiver.drain();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].level, LogLevel::Warn);
        assert_eq!(events[0].source, LogSource::Ffprobe);
        assert_eq!(events[0].target, "cliptera::infrastructure::ffprobe");
        assert_eq!(events[0].message, "probe failed code=1");
        assert_eq!(events[1].target, "some_other_crate");
    }
}
