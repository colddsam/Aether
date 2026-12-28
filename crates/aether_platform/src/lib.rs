//! Platform I/O: clock, background tasks, sound output and files. This is the only crate that
//! knows whether it runs on a desktop or in a browser.

mod audio;
mod files;
#[cfg(not(target_arch = "wasm32"))]
mod folder;

pub use audio::AudioOutput;
pub use files::{FileEvent, FileFilter, FileLocation, FileService};
#[cfg(not(target_arch = "wasm32"))]
pub use folder::TextFolder;
pub use web_time::Instant;

/// Runs a future to completion in the background: on a thread on desktop, on the
/// browser's event loop on the web.
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn(future: impl Future<Output = ()> + Send + 'static) {
    std::thread::spawn(move || pollster::block_on(future));
}

#[cfg(target_arch = "wasm32")]
pub fn spawn(future: impl Future<Output = ()> + 'static) {
    wasm_bindgen_futures::spawn_local(future);
}

/// True if saved files keep a path that can be written again without asking.
pub const HAS_FILE_PATHS: bool = cfg!(not(target_arch = "wasm32"));
