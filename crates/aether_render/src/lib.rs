//! Clustered forward+ PBR renderer on `wgpu`, for desktop and WebGPU browsers.
//!
//! [`Renderer`] owns pipelines and per-frame buffers; [`ViewTarget`] owns the textures of
//! one view, so the viewport and offscreen captures can have different sizes.

mod camera;
#[cfg(not(target_arch = "wasm32"))]
mod capture;
mod extract;
mod gpu_types;
mod graph_store;
mod mesh_store;
mod overlay;
mod renderer;
mod target;

pub use camera::{CameraView, EditorCamera};
#[cfg(not(target_arch = "wasm32"))]
pub use capture::{CaptureError, Image, capture};
pub use gpu_types::{MAX_CLUSTER_LIGHTS, MAX_POINT_LIGHTS};
pub use overlay::EditOverlay;
pub use renderer::{FrameInput, FrameStats, Renderer, UnsupportedDevice};
pub use target::{Msaa, ViewTarget};
pub use wgpu;
