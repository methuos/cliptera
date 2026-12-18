//! Infrastructure: everything that touches the outside world (files,
//! processes, native libraries, the logging backend). Implements the ports
//! declared in `services`.

pub mod auto_edit;
pub mod desktop;
pub mod editor;
pub mod encoder;
pub mod ffmpeg;
pub mod ffprobe;
pub mod fonts;
mod local_http;
pub mod logging;
pub mod mpv;
pub mod process;
pub mod session;
pub mod settings_store;
pub mod signals;
pub mod speech;
pub mod tool_locator;
pub mod tool_verifier;
pub mod ytdlp;

pub mod job_process;
pub mod output;

pub mod app_update;
#[cfg(target_os = "linux")]
pub mod desktop_entry;
pub mod managed_tools;
