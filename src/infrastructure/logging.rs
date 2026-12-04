//! Structured logging.
//!
//! All application code logs through `tracing`. [`init`] prints it on
//! stderr, so a Cliptera started from a terminal shows its log there
//! (filter via `RUST_LOG`).

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

/// winit's warnings are about the desktop, not about Cliptera.
const DEFAULT_FILTER: &str = "warn,cliptera=info,winit=error,sctk=error,calloop=error";

#[derive(Debug, thiserror::Error)]
#[error("could not install the log subscriber: {0}")]
pub struct LoggingInitError(String);

/// What is logged: `RUST_LOG` if it is set, else Cliptera's own default.
pub fn filter() -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER))
}

/// Installs the global `tracing` subscriber. Call once, at startup.
pub fn init() -> Result<(), LoggingInitError> {
    // Colours only for a terminal: a log file, or the Windows installer
    // showing the tool setup, would show their codes as text.
    let colours = std::io::IsTerminal::is_terminal(&std::io::stderr());
    tracing_subscriber::registry()
        .with(filter())
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(colours),
        )
        .try_init()
        .map_err(|err| LoggingInitError(err.to_string()))
}
