//! Keeps a scene and a file of another program, such as Blender, the same from both sides.
//!
//! A [`Package`] says what the other program has. [`receive`] takes over what changed there,
//! [`send`] collects what changed here, and [`confirm`] notes that it arrived. The scene
//! remembers what both sides had when they last agreed (`aether_core::Link`), so it is known who
//! changed what. If both did, nothing is overwritten until somebody decides.

mod files;
mod gameplay;
mod package;
mod receive;
mod send;
mod shape;
mod state;

pub use files::{from_file, to_package};
pub use gameplay::{JointInfo, Played, RenderSound, ScriptInfo, SoundInfo, SourceInfo};
pub use package::*;
pub use receive::{Choices, Conflict, Received, Report, Side, link_of, receive};
pub use send::{Sent, Wanted, confirm, count_changes, send};
pub(crate) use state::sum;
