//! LogEvent: a single entry in Cliptera's live processing log, and a bounded
//! buffer that holds recent entries.

use std::collections::VecDeque;
use std::fmt;

use chrono::{DateTime, Local};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Trace => "TRACE",
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

/// Which part of the system produced a log entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogSource {
    App,
    Settings,
    Ffprobe,
    Ffmpeg,
    YtDlp,
    Playback,
}

impl LogSource {
    pub fn label(self) -> &'static str {
        match self {
            LogSource::App => "app",
            LogSource::Settings => "settings",
            LogSource::Ffprobe => "ffprobe",
            LogSource::Ffmpeg => "ffmpeg",
            LogSource::YtDlp => "yt-dlp",
            LogSource::Playback => "playback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEvent {
    pub timestamp: DateTime<Local>,
    pub level: LogLevel,
    pub source: LogSource,
    /// Original tracing target/module, matching terminal output.
    pub target: String,
    pub message: String,
}

impl LogEvent {
    pub fn new(level: LogLevel, source: LogSource, message: impl Into<String>) -> Self {
        Self::with_target(level, source, source.label(), message)
    }

    pub fn with_target(
        level: LogLevel,
        source: LogSource,
        target: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            timestamp: Local::now(),
            level,
            source,
            target: target.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for LogEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {:<5} {}: {}",
            self.timestamp
                .with_timezone(&chrono::Utc)
                .format("%Y-%m-%dT%H:%M:%S%.6fZ"),
            self.level.label(),
            self.target,
            self.message
        )
    }
}

/// Fixed-capacity ring buffer of log events; the oldest entry is dropped
/// when full, so memory stays bounded during long sessions.
#[derive(Debug, Clone)]
pub struct LogBuffer {
    events: VecDeque<LogEvent>,
    capacity: usize,
}

impl LogBuffer {
    pub const DEFAULT_CAPACITY: usize = 2_000;

    pub fn with_capacity(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            events: VecDeque::with_capacity(capacity.min(256)),
            capacity,
        }
    }

    /// Appends an event; returns `true` if the oldest event was evicted.
    pub fn push(&mut self, event: LogEvent) -> bool {
        let evicted = self.events.len() == self.capacity;
        if evicted {
            self.events.pop_front();
        }
        self.events.push_back(event);
        evicted
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn iter(&self) -> impl Iterator<Item = &LogEvent> {
        self.events.iter()
    }
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::with_capacity(Self::DEFAULT_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_evicts_oldest_when_full() {
        let mut buffer = LogBuffer::with_capacity(2);
        assert!(!buffer.push(LogEvent::new(LogLevel::Info, LogSource::App, "one")));
        assert!(!buffer.push(LogEvent::new(LogLevel::Info, LogSource::App, "two")));
        assert!(buffer.push(LogEvent::new(LogLevel::Info, LogSource::App, "three")));
        let messages: Vec<_> = buffer.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(messages, ["two", "three"]);
        buffer.clear();
        assert!(buffer.is_empty());
    }

    #[test]
    fn zero_capacity_is_raised_to_one() {
        assert_eq!(LogBuffer::with_capacity(0).capacity(), 1);
    }

    #[test]
    fn display_includes_level_source_and_message() {
        let event = LogEvent::new(LogLevel::Warn, LogSource::Ffprobe, "not found");
        let text = event.to_string();
        assert!(text.contains("WARN"));
        assert!(text.contains("ffprobe:"));
        assert!(text.ends_with("not found"));
    }
}
