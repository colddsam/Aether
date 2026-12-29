//! What exported games report about themselves while they are tested: one JSON object per line.

use serde::{Deserialize, Serialize};

/// Precedes every line where other text is printed to the same place, such as Android's log.
pub const MARK: &str = "AETHER_TELEMETRY ";

/// One line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Line {
    Device {
        device: Device,
    },
    /// Comes last, if the game ended as planned.
    Summary {
        summary: Summary,
    },
    Sample(Sample),
}

/// Where the game runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub adapter: String,
    pub backend: String,
    /// Such as `x86_64` or `aarch64`.
    pub processor: String,
    pub system: String,
    pub tier: u32,
    pub resolution: [u32; 2],
}

/// The last second.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub tick: u64,
    pub fps: f32,
    pub frame_ms_p99: f32,
    /// 0 where it cannot be measured.
    pub ram_mb: f32,
    /// What the renderer has allocated: graphics drivers do not tell more.
    pub vram_mb: f32,
    pub draw_calls: u32,
    /// Average work per frame, which also shows where the screen limits the frame rate. The
    /// second is 0 where the device cannot measure it.
    #[serde(default)]
    pub cpu_ms: f32,
    #[serde(default)]
    pub gpu_ms: f32,
    #[serde(default)]
    pub panics: Vec<String>,
    /// Errors of scripts and other problems that the game goes on after.
    #[serde(default)]
    pub errors: Vec<String>,
}

/// The whole test, without the first moments in which shaders and meshes are still prepared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub seconds: f32,
    pub frames: u32,
    pub avg_fps: f32,
    /// Frames per second during the slowest 1% of the frames.
    pub low_fps: f32,
    pub frame_ms_avg: f32,
    pub frame_ms_p99: f32,
    pub ram_mb_peak: f32,
    pub vram_mb_peak: f32,
    #[serde(default)]
    pub cpu_ms: f32,
    #[serde(default)]
    pub gpu_ms: f32,
}

impl Line {
    /// Reads a line, with or without [`MARK`] and whatever is in front of it.
    pub fn parse(text: &str) -> Option<Self> {
        let json = text.split_once(MARK).map_or(text, |(_, json)| json).trim();
        json.starts_with('{').then(|| serde_json::from_str(json).ok()).flatten()
    }

    pub fn to_json(&self) -> String {
        // Numbers and text always have a JSON form.
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Collects frame times. Its memory is reserved in advance.
pub struct Recorder {
    /// Milliseconds of each frame since the start and since the last sample.
    all: Vec<f32>,
    recent: Vec<f32>,
    sorted: Vec<f32>,
    ram_peak: f32,
    vram_peak: f32,
    all_work: Work,
    recent_work: Work,
}

/// Sums of milliseconds.
#[derive(Clone, Copy, Default)]
struct Work {
    frames: u32,
    cpu: f64,
    gpu: f64,
}

impl Work {
    fn add(&mut self, cpu: f32, gpu: f32) {
        self.frames += 1;
        self.cpu += f64::from(cpu);
        self.gpu += f64::from(gpu);
    }
    fn average(self) -> [f32; 2] {
        [self.cpu, self.gpu].map(|sum| (sum / f64::from(self.frames.max(1))) as f32)
    }
}

/// Enough for 10 minutes at 240 frames per second.
const MOST_FRAMES: usize = 144_000;

impl Default for Recorder {
    fn default() -> Self {
        Self {
            all: Vec::with_capacity(MOST_FRAMES),
            recent: Vec::with_capacity(2048),
            sorted: Vec::with_capacity(MOST_FRAMES),
            ram_peak: 0.0,
            vram_peak: 0.0,
            all_work: Work::default(),
            recent_work: Work::default(),
        }
    }
}

impl Recorder {
    pub fn frame(&mut self, seconds: f32) {
        let milliseconds = seconds * 1000.0;
        if self.all.len() < MOST_FRAMES {
            self.all.push(milliseconds);
        }
        if self.recent.len() < self.recent.capacity() {
            self.recent.push(milliseconds);
        }
    }

    /// What a frame took, without waiting for the screen.
    pub fn worked(&mut self, cpu_seconds: f32, gpu_ms: f32) {
        self.all_work.add(cpu_seconds * 1000.0, gpu_ms);
        self.recent_work.add(cpu_seconds * 1000.0, gpu_ms);
    }

    /// Forgets the frames so far.
    pub fn restart(&mut self) {
        self.all.clear();
        self.recent.clear();
        (self.all_work, self.recent_work) = Default::default();
    }

    /// Frames per second and the 99th percentile since the last call.
    pub fn sample(&mut self, ram_mb: f32, vram_mb: f32) -> Sample {
        self.ram_peak = self.ram_peak.max(ram_mb);
        self.vram_peak = self.vram_peak.max(vram_mb);
        let total: f32 = self.recent.iter().sum();
        let fps = if total > 0.0 { self.recent.len() as f32 * 1000.0 / total } else { 0.0 };
        let frame_ms_p99 = percentile_99(&mut self.sorted, &self.recent);
        self.recent.clear();
        let [cpu_ms, gpu_ms] = std::mem::take(&mut self.recent_work).average();
        Sample { fps, frame_ms_p99, ram_mb, vram_mb, cpu_ms, gpu_ms, ..Sample::default() }
    }

    pub fn summary(&mut self) -> Summary {
        let total: f32 = self.all.iter().sum();
        let frame_ms_p99 = percentile_99(&mut self.sorted, &self.all);
        let frames = self.all.len();
        if frames == 0 {
            return Summary::default();
        }
        let [cpu_ms, gpu_ms] = self.all_work.average();
        let slowest = &self.sorted[frames - frames.div_ceil(100)..];
        let slowest_ms = slowest.iter().sum::<f32>() / slowest.len() as f32;
        Summary {
            seconds: total / 1000.0,
            frames: frames as u32,
            avg_fps: frames as f32 * 1000.0 / total.max(1e-3),
            low_fps: 1000.0 / slowest_ms.max(1e-3),
            frame_ms_avg: total / frames as f32,
            frame_ms_p99,
            ram_mb_peak: self.ram_peak,
            vram_mb_peak: self.vram_peak,
            cpu_ms,
            gpu_ms,
        }
    }
}

fn percentile_99(sorted: &mut Vec<f32>, times: &[f32]) -> f32 {
    sorted.clear();
    sorted.extend_from_slice(times);
    sorted.sort_unstable_by(f32::total_cmp);
    sorted.get((times.len() * 99).div_ceil(100).saturating_sub(1)).copied().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_summed_up() {
        let mut recorder = Recorder::default();
        recorder.frame(5.0);
        recorder.restart();
        recorder.worked(0.002, 3.0);
        recorder.worked(0.004, 5.0);
        (0..198).for_each(|_| recorder.frame(0.010));
        (0..2).for_each(|_| recorder.frame(0.050));
        let sample = recorder.sample(100.0, 50.0);
        assert!((sample.fps - 200.0 / 2.08).abs() < 0.1, "{sample:?}");
        assert!((sample.frame_ms_p99 - 10.0).abs() < 0.01, "{sample:?}");
        assert_eq!((sample.cpu_ms, sample.gpu_ms), (3.0, 4.0));
        assert_eq!(recorder.sample(80.0, 60.0).fps, 0.0);
        let summary = recorder.summary();
        assert_eq!(summary.frames, 200);
        assert!((summary.low_fps - 20.0).abs() < 0.01, "{summary:?}");
        assert!((summary.frame_ms_avg - 10.4).abs() < 0.01, "{summary:?}");
        assert_eq!((summary.ram_mb_peak, summary.vram_mb_peak), (100.0, 60.0));
        assert_eq!(Recorder::default().summary(), Summary::default());
    }

    #[test]
    fn lines_survive_between_other_text() {
        let sample = Sample { tick: 60, fps: 59.5, panics: vec!["x".into()], ..Sample::default() };
        let lines = [
            Line::Sample(sample),
            Line::Device { device: Device { adapter: "GPU".into(), ..Device::default() } },
            Line::Summary { summary: Summary { frames: 3, ..Summary::default() } },
        ];
        for line in lines {
            let json = line.to_json();
            assert!(!json.contains('\n'));
            assert_eq!(Line::parse(&json), Some(line.clone()));
            assert_eq!(Line::parse(&format!("12-28 I aether: {MARK}{json}\r")), Some(line));
        }
        // Exactly what the specification lists is enough.
        let short = r#"{"tick":1,"fps":60,"frame_ms_p99":17,"ram_mb":1,"vram_mb":2,"draw_calls":3,"panics":[]}"#;
        assert!(matches!(Line::parse(short), Some(Line::Sample(Sample { draw_calls: 3, .. }))));
        for bad in ["", "hello", "{", "{}", r#"{"tick":1}"#, r#"{"fps":"fast"}"#] {
            assert_eq!(Line::parse(bad), None, "{bad}");
        }
    }
}
