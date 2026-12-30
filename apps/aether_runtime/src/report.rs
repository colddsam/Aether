//! Prints telemetry. Without the `telemetry` feature nothing of it is left.

use aether_core::RenderTier;
use aether_game::telemetry::{Device, Line, MARK, Recorder};

use crate::gpu::Gpu;

pub struct Report {
    recorder: Recorder,
    since_sample: f32,
    errors: Vec<String>,
}

impl Report {
    /// `tier` is the one in use.
    pub fn new(gpu: &Gpu, tier: RenderTier) -> Self {
        let device = Device {
            adapter: gpu.info.name.clone(),
            backend: gpu.info.backend.to_string(),
            processor: std::env::consts::ARCH.to_owned(),
            system: if cfg!(target_arch = "wasm32") { "browser" } else { std::env::consts::OS }
                .to_owned(),
            tier: tier as u32,
            resolution: gpu.size(),
        };
        print(&Line::Device { device });
        Self { recorder: Recorder::default(), since_sample: 0.0, errors: Vec::new() }
    }

    pub fn error(&mut self, message: &str) {
        self.errors.push(message.to_owned());
    }

    /// What the last frame took, apart from waiting for the screen.
    pub fn worked(&mut self, seconds: f32, gpu_ms: f32) {
        self.recorder.worked(seconds, gpu_ms);
    }

    /// Leaves out what was measured so far.
    pub fn restart(&mut self) {
        self.recorder.restart();
        self.since_sample = 0.0;
    }

    pub fn frame(&mut self, seconds: f32, tick: u64, gpu: &Gpu) {
        self.recorder.frame(seconds);
        self.since_sample += seconds;
        if self.since_sample >= 1.0 {
            self.since_sample = 0.0;
            self.sample(tick, gpu);
        }
    }

    fn sample(&mut self, tick: u64, gpu: &Gpu) {
        let mib = |bytes: u64| bytes as f32 / (1 << 20) as f32;
        let ram = aether_platform::memory_in_use().map_or(0.0, mib);
        let mut sample = self.recorder.sample(ram, mib(gpu.memory()));
        sample.tick = tick;
        sample.draw_calls = gpu.stats.draw_calls;
        sample.errors = std::mem::take(&mut self.errors);
        print(&Line::Sample(sample));
    }

    pub fn finish(&mut self, tick: u64, gpu: &Gpu) {
        if !self.errors.is_empty() {
            self.sample(tick, gpu);
        }
        print(&Line::Summary { summary: self.recorder.summary() });
    }
}

/// Says why the game ends. Called while it panics, so this does as little as possible.
pub fn panicked(message: String) {
    let panics = vec![message];
    print(&Line::Sample(aether_game::telemetry::Sample { panics, ..Default::default() }));
}

fn print(line: &Line) {
    let json = line.to_json();
    #[cfg(target_arch = "wasm32")]
    web_sys::console::log_1(&format!("{MARK}{json}").into());
    #[cfg(target_os = "android")]
    log::info!("{MARK}{json}");
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        // Nobody may be listening.
        let _ = writeln!(out, "{MARK}{json}").and_then(|()| out.flush());
    }
}
