//! Services: the ports the application layer depends on, and thin services
//! built on them.
//!
//! Traits here ([`settings::SettingsStore`], [`tools::ExecutableLocator`],
//! [`tools::ToolVerifier`], [`media::MediaProbe`], [`source::OnlineSourceBackend`],
//! [`playback::PlaybackBackend`], [`render::RenderBackend`]) are implemented
//! in `infrastructure`, which keeps the application layer testable with
//! in-memory fakes.
//!
//! Long-running work is started through [`background::Background`] and
//! reported back as [`background::ServiceEvent`]s.

pub mod auto_edit;
pub mod background;
pub mod cutout;
pub mod desktop;
pub mod director;
pub mod editor;
pub mod encoding;
pub mod media;
pub mod playback;
pub mod project;
pub mod render;
pub mod settings;
pub mod source;
pub mod thumbnails;
pub mod tools;
pub mod update;

pub mod operation;
