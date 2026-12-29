//! Plays an exported game. It has no editor code in it, which a test checks.

#[cfg(target_os = "android")]
mod android;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
mod desktop;
mod gpu;
mod keys;
mod player;
#[cfg(feature = "telemetry")]
mod report;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub use desktop::main;
pub use player::Settings;

/// Reports panics together with the measurements.
fn report_panics() {
    #[cfg(feature = "telemetry")]
    {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            report::panicked(info.to_string());
            print(info);
        }));
    }
}
