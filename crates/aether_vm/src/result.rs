//! What a test found out, and whether that is good enough.

use aether_game::telemetry::{Device, Sample, Summary};
use serde::Serialize;

use crate::history::Comparison;
use crate::{DeviceProfile, Thresholds, VmError};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TestResult {
    /// Id of the profile.
    pub profile: String,
    pub passed: bool,
    /// Why it did not pass.
    pub failures: Vec<String>,
    /// How the device differs from what its profile promises.
    pub notes: Vec<String>,
    pub device: Option<Device>,
    pub summary: Option<Summary>,
    /// One for each second.
    pub samples: Vec<Sample>,
    /// Crashes and errors that the game or the browser reported.
    pub errors: Vec<String>,
    /// The latest lines that the device printed.
    pub log: Vec<String>,
    /// A PNG file.
    #[serde(skip)]
    pub screenshot: Option<Vec<u8>>,
    /// The frame time next to that of earlier tests, if there are any.
    pub comparison: Option<Comparison>,
    /// How long all of it took.
    pub seconds: f32,
}

impl TestResult {
    /// Decides whether the test passed. `end` is how the runner ended.
    pub(crate) fn judge(&mut self, profile: &DeviceProfile, end: Result<(), VmError>) {
        self.failures.clear();
        if let Err(error) = end {
            self.failures.push(error.to_string());
        } else if self.summary.is_none() {
            self.failures.push("The game ended before the test was over".to_owned());
        }
        if let Some(summary) = &self.summary {
            self.failures.extend(misses(summary, &profile.thresholds));
        }
        match self.errors.as_slice() {
            [] => {}
            [error] => self.failures.push(format!("The game reported an error: {error}")),
            [error, ..] => {
                let count = self.errors.len();
                self.failures.push(format!("The game reported {count} errors, first: {error}"));
            }
        }
        self.passed = self.failures.is_empty();
    }
}

fn misses(summary: &Summary, limits: &Thresholds) -> Vec<String> {
    let mut misses = Vec::new();
    // Written so that a value that is not a number counts as a miss.
    let is_fast = summary.avg_fps >= limits.min_avg_fps;
    if !is_fast {
        misses.push(format!(
            "{:.1} FPS on average, but at least {} are needed",
            summary.avg_fps, limits.min_avg_fps
        ));
    }
    let is_smooth = summary.frame_ms_p99 <= limits.max_p99_ms;
    if !is_smooth {
        misses.push(format!(
            "1% of the frames took {:.1} ms or longer, but {} ms is the limit",
            summary.frame_ms_p99, limits.max_p99_ms
        ));
    }
    let is_small = summary.ram_mb_peak <= limits.max_ram_mb;
    if !is_small {
        misses.push(format!(
            "The game used {:.0} MiB of memory, but {} MiB is the limit",
            summary.ram_mb_peak, limits.max_ram_mb
        ));
    }
    misses
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_decide_what_passes() {
        let limits = Thresholds { min_avg_fps: 30.0, max_p99_ms: 50.0, max_ram_mb: 100.0 };
        let good =
            Summary { avg_fps: 30.0, frame_ms_p99: 50.0, ram_mb_peak: 100.0, ..Summary::default() };
        assert!(misses(&good, &limits).is_empty());
        for (bad, reason) in [
            (Summary { avg_fps: 29.9, ..good }, "FPS"),
            (Summary { avg_fps: f32::NAN, ..good }, "FPS"),
            (Summary { frame_ms_p99: 50.1, ..good }, "ms"),
            (Summary { ram_mb_peak: 100.6, ..good }, "MiB"),
        ] {
            let misses = misses(&bad, &limits);
            assert!(misses.len() == 1 && misses[0].contains(reason), "{misses:?}");
        }
    }
}
