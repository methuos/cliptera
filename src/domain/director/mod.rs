//! The director: who is seen and heard in recordings of a conversation, and
//! what of it the viewer should see.

pub mod cast;
pub mod crop;
mod face;
pub mod measures;
pub mod project;
pub mod settings;
pub mod shots;
pub mod synchronization;
mod tracking;
pub mod voices;

pub use cast::{Basis, Cast, Clock, FaceTrack, Given, Link, Look, Onlooker, Seen, Speaker};
pub use crop::{area_at, Composed, Key, Pane, View};
pub use face::{Area, Face};
pub use measures::{Coverage, Doubt, Level, Measures, Restless, Sighting, Summary};
pub use project::{Analysis, Camera, Change, Project};
pub use settings::{DirectorSettings, Framing, Quality, Rhythm, Shape};
pub use shots::{Facts, Shot, Why};
pub use synchronization::Synced;
pub use tracking::{Glimpse, Track, Tracker};
pub use voices::Turn;
