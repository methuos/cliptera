//! Application layer: state, actions, and the controller that applies them.
//! Knows nothing about Slint; depends on `domain` and `services` only.

pub mod action;
pub mod controller;
pub mod director;
pub mod editor;
mod live_recovery;
pub mod project;
pub mod state;

pub use action::{Action, Update};
pub use controller::{AppController, DirectorParts, EditPlayers, EditorParts};
pub use state::{AppState, MediaStatus, WorkflowStage};
