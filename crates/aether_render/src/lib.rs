//! Clustered forward+ PBR renderer on `wgpu`, for desktop and WebGPU browsers.
//!
//! [`Renderer`] owns pipelines and per-frame buffers; [`ViewTarget`] owns the textures of
//! one view, so the viewport and offscreen captures can have different sizes.

mod camera;
#[cfg(not(target_arch = "wasm32"))]
mod capture;
mod extract;
mod gpu_types;
pub mod graph;
mod graph_store;
mod lamp_shadows;
mod light_passes;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod light_tests;
mod mesh_store;
pub mod meshlet;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod motion_tests;
#[cfg(feature = "editing")]
mod overlay;
mod pipelines;
mod present;
mod profiler;
mod rays;
mod readback;
mod renderer;
mod sdf;
mod shadows;
mod splats;
mod target;
mod tier;

pub use camera::{CameraView, EditorCamera};
#[cfg(not(target_arch = "wasm32"))]
pub use capture::{CaptureError, Image, capture, render_and_read};
pub use gpu_types::{MAX_CLUSTER_LIGHTS, MAX_POINT_LIGHTS};
pub use graph_store::check_shader;
#[cfg(feature = "editing")]
pub use overlay::{EditOverlay, WeightOverlay};
pub use present::Presenter;
pub use profiler::PassTime;
pub use renderer::{FrameInput, FrameStats, MemoryUse, Renderer, UnsupportedDevice};
pub use target::{Msaa, ViewSettings, ViewTarget};
pub use tier::{detect, device_descriptor};
pub use wgpu;
