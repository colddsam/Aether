//! Turns a scene into a game: prepares its assets and builds a player for each platform.
#![cfg(not(target_arch = "wasm32"))]

mod apk;
mod archive;
pub mod cook;
mod export;
mod player;
pub mod targets;
mod tools;

pub use export::{ExportConfig, ExportError, Exported, export};
pub use player::build_players;
pub use targets::BuildTarget;
pub use tools::{Tool, ToolchainStatus, Tools, check_toolchain, user_folder};
