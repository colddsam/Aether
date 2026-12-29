//! The devices that games are tested on.

use aether_build::BuildTarget;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceKind {
    /// A virtual PC in QEMU.
    Linux,
    /// A virtual phone in Android's emulator.
    Android,
    /// Chromium on this computer.
    Web,
}

/// What draws the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GpuBackend {
    /// The processor, as on a device without a usable graphics card.
    Software,
    /// The graphics card of this computer, which the virtual one passes Vulkan calls on to.
    Venus,
    /// The graphics card of this computer.
    Host,
}

/// What a device has to achieve to pass.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Thresholds {
    pub min_avg_fps: f32,
    pub max_p99_ms: f32,
    /// Memory of the game itself, in MiB.
    pub max_ram_mb: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct DeviceProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: DeviceKind,
    /// Processor cores. Browsers use those of this computer.
    pub cpus: u32,
    /// How many times slower a browser runs its main thread.
    pub cpu_slowdown: u32,
    /// Memory of the device in MiB. Browsers are not limited.
    pub ram_limit_mb: Option<u32>,
    pub gpu: GpuBackend,
    pub resolution: [u32; 2],
    pub thresholds: Thresholds,
}

impl DeviceProfile {
    pub const ALL: [Self; 5] = [
        Self {
            id: "linux-low-end-4gb",
            name: "Linux, low end, 4 GB",
            kind: DeviceKind::Linux,
            cpus: 4,
            cpu_slowdown: 1,
            ram_limit_mb: Some(4096),
            gpu: GpuBackend::Software,
            resolution: [1280, 720],
            // The coin game reached 10 to 15 FPS on a Core i7-14650HX.
            thresholds: Thresholds { min_avg_fps: 7.0, max_p99_ms: 200.0, max_ram_mb: 512.0 },
        },
        Self {
            id: "linux-mid-venus-vulkan",
            name: "Linux, mid range, Vulkan",
            kind: DeviceKind::Linux,
            cpus: 6,
            cpu_slowdown: 1,
            ram_limit_mb: Some(8192),
            gpu: GpuBackend::Venus,
            resolution: [1920, 1080],
            thresholds: Thresholds { min_avg_fps: 55.0, max_p99_ms: 25.0, max_ram_mb: 1024.0 },
        },
        Self {
            id: "android-mid-arm64",
            name: "Android, mid range",
            kind: DeviceKind::Android,
            cpus: 4,
            cpu_slowdown: 1,
            ram_limit_mb: Some(4096),
            gpu: GpuBackend::Host,
            resolution: [2400, 1080],
            thresholds: Thresholds { min_avg_fps: 30.0, max_p99_ms: 50.0, max_ram_mb: 1024.0 },
        },
        Self {
            id: "web-desktop-webgpu",
            name: "Web, desktop",
            kind: DeviceKind::Web,
            cpus: 0,
            cpu_slowdown: 1,
            ram_limit_mb: None,
            gpu: GpuBackend::Host,
            resolution: [1920, 1080],
            thresholds: Thresholds { min_avg_fps: 55.0, max_p99_ms: 25.0, max_ram_mb: 512.0 },
        },
        Self {
            id: "web-mobile-throttled",
            name: "Web, phone with a slow processor",
            kind: DeviceKind::Web,
            cpus: 0,
            cpu_slowdown: 4,
            ram_limit_mb: None,
            gpu: GpuBackend::Host,
            resolution: [844, 390],
            thresholds: Thresholds { min_avg_fps: 30.0, max_p99_ms: 50.0, max_ram_mb: 512.0 },
        },
    ];

    pub fn from_id(id: &str) -> Option<&'static Self> {
        Self::ALL.iter().find(|p| p.id == id)
    }

    /// The build of a game that the device runs.
    pub const fn target(&self) -> BuildTarget {
        match self.kind {
            DeviceKind::Linux => BuildTarget::LinuxX64,
            DeviceKind::Android => BuildTarget::AndroidApk,
            DeviceKind::Web => BuildTarget::WebWasm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_found_by_their_ids() {
        for profile in &DeviceProfile::ALL {
            assert_eq!(DeviceProfile::from_id(profile.id), Some(profile));
        }
        assert_eq!(DeviceProfile::from_id("toaster"), None);
    }
}
