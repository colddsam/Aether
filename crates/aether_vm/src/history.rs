//! Remembers earlier tests, to notice when a game became slower.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::TestResult;

/// How much longer frames may take than before, in percent.
pub const TOLERANCE: f32 = 10.0;
/// Runs that make up the usual value.
const RECENT: usize = 5;
/// Older ones are dropped.
const MOST: usize = 1000;
const VERSION: u32 = 1;

/// One test of the past.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Seconds since 1970.
    pub time: u64,
    /// File name of the scene.
    pub scene: String,
    pub profile: String,
    pub computer: String,
    /// What drew the game and what helped the device: with something else, times say nothing
    /// about the game.
    pub setup: String,
    pub passed: bool,
    pub avg_fps: f32,
    pub low_fps: f32,
    pub frame_ms_avg: f32,
    pub frame_ms_p99: f32,
    pub cpu_ms: f32,
    pub gpu_ms: f32,
    pub ram_mb_peak: f32,
    pub vram_mb_peak: f32,
}

/// The frame time next to its usual value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Comparison {
    /// Median of the latest runs that passed, in milliseconds.
    pub usual_ms: f32,
    pub runs: usize,
    /// How much longer frames take now. Negative if they are faster.
    pub change_percent: f32,
    /// True if that is more than [`TOLERANCE`].
    pub is_slower: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    version: u32,
    runs: Vec<Entry>,
}

impl Entry {
    /// Nothing can be remembered of a test that measured nothing.
    pub fn new(scene: &str, result: &TestResult) -> Option<Self> {
        let s = result.summary?;
        let name = ["COMPUTERNAME", "HOSTNAME"].into_iter().find_map(|n| std::env::var(n).ok());
        let adapter = result.device.as_ref().map(|d| d.adapter.clone()).unwrap_or_default();
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        Some(Self {
            time: since.map_or(0, |t| t.as_secs()),
            scene: scene.to_owned(),
            profile: result.profile.clone(),
            computer: name.unwrap_or_default(),
            setup: std::iter::once(&adapter)
                .chain(&result.notes)
                .filter(|n| !n.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join("; "),
            passed: result.passed,
            avg_fps: s.avg_fps,
            low_fps: s.low_fps,
            frame_ms_avg: s.frame_ms_avg,
            frame_ms_p99: s.frame_ms_p99,
            cpu_ms: s.cpu_ms,
            gpu_ms: s.gpu_ms,
            ram_mb_peak: s.ram_mb_peak,
            vram_mb_peak: s.vram_mb_peak,
        })
    }

    fn is_like(&self, other: &Self) -> bool {
        self.scene == other.scene
            && self.profile == other.profile
            && self.computer == other.computer
            && self.setup == other.setup
    }
}

impl History {
    /// An unreadable file is an error, so that it does not get replaced.
    pub fn load(path: &Path) -> Result<Self, String> {
        let broken = |e: &dyn std::fmt::Display| format!("{} cannot be read: {e}", path.display());
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self { version: VERSION, runs: Vec::new() });
            }
            Err(e) => return Err(broken(&e)),
        };
        let history: Self = serde_json::from_str(&text).map_err(|e| broken(&e))?;
        if history.version > VERSION {
            return Err(broken(&"it comes from a newer version of Aether"));
        }
        Ok(history)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let write = || -> std::io::Result<()> {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            // Never leaves half a file.
            let draft = path.with_extension("draft");
            std::fs::write(&draft, serde_json::to_string_pretty(self)?)?;
            std::fs::rename(draft, path)
        };
        write().map_err(|e| format!("{} cannot be written: {e}", path.display()))
    }

    pub fn add(&mut self, entry: Entry) {
        self.runs.push(entry);
        let surplus = self.runs.len().saturating_sub(MOST);
        self.runs.drain(..surplus);
    }

    /// Compares with the latest runs like this one that passed, or returns `None` if there are
    /// none yet.
    pub fn compare(&self, entry: &Entry) -> Option<Comparison> {
        let like = self.runs.iter().rev().filter(|r| r.passed && r.is_like(entry));
        let mut times: Vec<f32> = like.take(RECENT).map(|r| r.frame_ms_avg).collect();
        times.sort_unstable_by(f32::total_cmp);
        let middle = times.len() / 2;
        let usual_ms = match times.len() {
            0 => return None,
            n if n % 2 == 0 => (times[middle - 1] + times[middle]) / 2.0,
            _ => times[middle],
        };
        let change_percent = (entry.frame_ms_avg / usual_ms.max(1e-6) - 1.0) * 100.0;
        let is_slower = change_percent > TOLERANCE;
        Some(Comparison { usual_ms, runs: times.len(), change_percent, is_slower })
    }

    /// Runs on a profile, the oldest first.
    pub fn of<'a>(&'a self, scene: &'a str, profile: &'a str) -> impl Iterator<Item = &'a Entry> {
        self.runs.iter().filter(move |r| r.scene == scene && r.profile == profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(frame_ms_avg: f32) -> Entry {
        let (scene, profile) = ("a.aether".to_owned(), "web".to_owned());
        Entry { scene, profile, passed: true, frame_ms_avg, ..Entry::default() }
    }

    #[test]
    fn slower_runs_are_noticed() {
        let mut history = History::default();
        assert_eq!(history.compare(&entry(10.0)), None);
        // Only the latest five count, and one outlier does not change the usual value.
        for ms in [90.0, 90.0, 10.0, 11.0, 40.0, 9.0, 10.0] {
            history.add(entry(ms));
        }
        history.add(Entry { passed: false, ..entry(99.0) });
        history.add(Entry { computer: "other".into(), ..entry(99.0) });
        history.add(Entry { setup: "other card".into(), ..entry(99.0) });
        let compare = |ms| history.compare(&entry(ms)).unwrap();
        assert_eq!((compare(10.9).usual_ms, compare(10.9).runs), (10.0, 5));
        assert!(!compare(10.9).is_slower && !compare(5.0).is_slower);
        assert!(compare(11.1).is_slower);
        assert!((compare(12.0).change_percent - 20.0).abs() < 0.01);
    }

    #[test]
    fn files_are_kept() {
        let folder = crate::runner::TempFolder::new().unwrap();
        let path = folder.0.join(".aether/benchmarks.json");
        let mut history = History::load(&path).unwrap();
        history.add(entry(10.0));
        history.save(&path).unwrap();
        assert_eq!(History::load(&path).unwrap(), history);
        assert_eq!(history.of("a.aether", "web").count(), 1);
        std::fs::write(&path, "{ damaged").unwrap();
        assert!(History::load(&path).is_err());
        (0..MOST + 5).for_each(|_| history.add(entry(1.0)));
        assert_eq!(history.runs.len(), MOST);
    }
}
