//! Gameplay scripts in Rhai, as text or as graphs of nodes.
//!
//! [`Scripts`] compiles the scripts of a scene, swaps in changed ones without stopping the
//! game, and runs them for each entity. Scripts are shut in: they can only do what
//! `api.rs` offers, and those that run too long are stopped.

mod api;
mod input;
mod runtime;
mod variables;
pub mod visual_graph;

pub use api::DebugRay;
pub use input::Input;
pub use runtime::{ScriptError, ScriptStatus, Scripts, check};
