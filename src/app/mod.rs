//! Application layer: state, actions, and the controller that applies them.
//! Knows nothing about Slint; depends on `domain` and `services` only.

pub mod action;
pub mod controller;
pub mod editor;
mod live_recovery;
pub mod state;

pub use action::{Action, Update};
pub use controller::{AppController, EditPlayers, EditorParts};
pub use state::{AppState, MediaStatus, WorkflowStage};
