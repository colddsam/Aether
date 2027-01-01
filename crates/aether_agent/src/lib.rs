//! Agent-first control: tool requests, the queue that carries them to the main thread, and
//! (on desktop) the MCP server that exposes them over stdio and HTTP.

#[cfg(not(target_arch = "wasm32"))]
pub mod blender;
#[cfg(not(target_arch = "wasm32"))]
pub mod files;
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay;
pub mod inspect;
#[cfg(not(target_arch = "wasm32"))]
pub mod lab;
#[cfg(not(target_arch = "wasm32"))]
pub mod links;
pub mod protocol;
mod queue;
#[cfg(not(target_arch = "wasm32"))]
pub mod render;
#[cfg(not(target_arch = "wasm32"))]
pub mod server;
#[cfg(not(target_arch = "wasm32"))]
pub mod sources;
#[cfg(not(target_arch = "wasm32"))]
pub mod studio;

pub use queue::{AgentHandle, AgentQueue, PendingRequest, agent_queue};
#[cfg(not(target_arch = "wasm32"))]
pub use server::{HttpServer, StdioServer};
