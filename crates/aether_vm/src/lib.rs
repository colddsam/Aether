//! Tests exported games on virtual devices and in browsers.
#![cfg(not(target_arch = "wasm32"))]

mod android;
pub mod history;
pub mod image;
pub mod lab;
mod profile;
mod qemu;
mod result;
mod runner;
pub mod setup;
mod web;

pub use android::AndroidAvdRunner;
pub use profile::{DeviceKind, DeviceProfile, GpuBackend, Thresholds};
pub use qemu::QemuRunner;
pub use result::TestResult;
pub use runner::{Event, Game, MockVmRunner, Output, Test, VmError, VmRunner, run_test};
pub use web::PlaywrightWebRunner;

/// What runs the tests of a profile.
pub fn runner(profile: &DeviceProfile) -> Box<dyn VmRunner> {
    match profile.kind {
        DeviceKind::Linux => Box::new(QemuRunner::find()),
        DeviceKind::Android => Box::new(AndroidAvdRunner::find()),
        DeviceKind::Web => Box::new(PlaywrightWebRunner::find()),
    }
}
