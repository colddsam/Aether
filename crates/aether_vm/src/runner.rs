//! What all runners have in common: they start a device, let a game play by itself and pass on
//! what it reports. The time limit is enforced here, for every runner alike.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aether_build::{BuildTarget, ExportConfig, Exported};
use aether_game::telemetry::{Line, Sample};
use aether_platform::process::{Process, Stream};
use async_trait::async_trait;
use thiserror::Error;
use tokio::time::{Instant, sleep, timeout};

use crate::{DeviceProfile, TestResult};

const PATIENCE: Duration = Duration::from_millis(20);
/// Slow devices need long for the first frames, which are not measured.
const WARM_UP: Duration = Duration::from_secs(90);
/// Lines that a result keeps.
const LOG_LINES: usize = 200;
const MOST_ERRORS: usize = 50;

#[derive(Debug, Error)]
pub enum VmError {
    /// The device cannot be used on this computer as it is.
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Failed(String),
    #[error("The test took longer than {} seconds and was stopped", .0.as_secs())]
    TimedOut(Duration),
    #[error("The test was cancelled")]
    Cancelled,
}

impl VmError {
    pub(crate) fn failed(what: &str) -> impl FnOnce(std::io::Error) -> Self {
        move |error| Self::Failed(format!("{what}: {error}"))
    }
}

/// An exported game.
#[derive(Clone, Debug)]
pub struct Game {
    pub target: BuildTarget,
    pub title: String,
    pub app_id: String,
    /// The file for players.
    pub artifact: PathBuf,
    /// The same, unpacked.
    pub folder: PathBuf,
}

impl Game {
    pub fn new(config: &ExportConfig, exported: &Exported) -> Self {
        Self {
            target: exported.target,
            title: config.title.clone(),
            app_id: config.app_id.clone(),
            artifact: exported.artifact.clone(),
            folder: exported.folder.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Test {
    pub profile: DeviceProfile,
    pub game: Game,
    /// How long the game is measured.
    pub seconds: u32,
}

/// News from a running test.
#[derive(Clone, Debug)]
pub enum Event {
    /// What the runner is doing.
    Status(String),
    /// A line that the device printed.
    Log(String),
    Sample(Sample),
    /// A PNG file.
    Screenshot(Vec<u8>),
}

type Listener<'a> = dyn Fn(Event) + Send + Sync + 'a;

/// Where runners put what they hear from the device.
pub struct Output<'a> {
    result: Mutex<TestResult>,
    listener: &'a Listener<'a>,
}

impl<'a> Output<'a> {
    fn new(profile: &DeviceProfile, listener: &'a Listener<'a>) -> Self {
        let result = TestResult { profile: profile.id.to_owned(), ..TestResult::default() };
        Self { result: Mutex::new(result), listener }
    }

    fn result(&self) -> MutexGuard<'_, TestResult> {
        // It is consistent after every change, so a panic elsewhere does not matter.
        self.result.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn status(&self, message: impl Into<String>) {
        (self.listener)(Event::Status(message.into()));
    }

    /// Something that people should know when they read the result.
    pub fn note(&self, note: impl Into<String>) {
        let note = note.into();
        self.status(note.clone());
        self.result().notes.push(note);
    }

    /// A line that the device printed, which may be telemetry.
    pub fn line(&self, text: &str) {
        match Line::parse(text) {
            Some(Line::Device { device }) => self.result().device = Some(device),
            Some(Line::Summary { summary }) => self.result().summary = Some(summary),
            Some(Line::Sample(sample)) => {
                for error in sample.panics.iter().chain(&sample.errors) {
                    self.error(error);
                }
                self.result().samples.push(sample.clone());
                (self.listener)(Event::Sample(sample));
            }
            None => {
                let mut result = self.result();
                if result.log.len() == LOG_LINES {
                    result.log.remove(0);
                }
                result.log.push(text.to_owned());
                drop(result);
                (self.listener)(Event::Log(text.to_owned()));
            }
        }
    }

    pub fn error(&self, error: &str) {
        let mut result = self.result();
        // Something that goes wrong in every frame should not hide the rest.
        if result.errors.len() < MOST_ERRORS && !result.errors.iter().any(|e| e == error) {
            result.errors.push(error.to_owned());
        }
    }

    pub fn screenshot(&self, png: Vec<u8>) {
        self.result().screenshot = Some(png.clone());
        (self.listener)(Event::Screenshot(png));
    }

    /// How many seconds were measured so far.
    pub fn samples(&self) -> usize {
        self.result().samples.len()
    }

    /// True once the game has sent its summary, which is the last thing it does.
    pub fn is_complete(&self) -> bool {
        self.result().summary.is_some()
    }
}

/// Starts virtual devices of one kind.
#[async_trait]
pub trait VmRunner: Send + Sync {
    /// Why it cannot run this profile here, with what to do about it.
    fn problem(&self, profile: &DeviceProfile) -> Option<String>;

    /// The most that the device may take until the game starts.
    fn start_limit(&self) -> Duration;

    /// Runs the game until its test is over. The future may be dropped at any time, and must not
    /// leave programs behind.
    async fn run(&self, test: &Test, output: &Output<'_>) -> Result<(), VmError>;
}

/// Runs a test with a time limit. Whatever happens, the result says so.
pub async fn run_test(
    runner: &dyn VmRunner,
    test: &Test,
    listener: &(dyn Fn(Event) + Send + Sync),
    cancel: &AtomicBool,
) -> TestResult {
    let output = Output::new(&test.profile, listener);
    let start = Instant::now();
    let limit = runner.start_limit() + WARM_UP + 2 * Duration::from_secs(test.seconds.into());
    let end = if let Some(problem) = runner.problem(&test.profile) {
        Err(VmError::Unavailable(problem))
    } else {
        // Whatever is not finished gets dropped, which stops its programs.
        tokio::select! {
            end = timeout(limit, runner.run(test, &output)) => {
                end.unwrap_or(Err(VmError::TimedOut(limit)))
            }
            () = cancelled(cancel) => Err(VmError::Cancelled),
        }
    };
    let mut result = output.result.into_inner().unwrap_or_else(PoisonError::into_inner);
    result.seconds = start.elapsed().as_secs_f32();
    result.judge(&test.profile, end);
    result
}

async fn cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        sleep(PATIENCE).await;
    }
}

/// The next line of a program, or `None` once it has ended.
pub(crate) async fn next_line(process: &mut Process) -> Option<(Stream, String)> {
    let mut ended: Option<Instant> = None;
    loop {
        if let Some(line) = process.line(Duration::ZERO) {
            return Some(line);
        }
        if ended.is_some_and(|e| e.elapsed() > 10 * PATIENCE) {
            return None;
        }
        if ended.is_none() && process.status().is_some() {
            // Its last lines may still be on their way.
            ended = Some(Instant::now());
        }
        sleep(PATIENCE).await;
    }
}

/// Runs a program that should end soon, and returns what it printed.
pub(crate) async fn run_program(command: &mut Command, limit: Duration) -> Result<String, VmError> {
    let name = command.get_program().to_owned();
    let name = std::path::Path::new(&name).file_stem().unwrap_or_default().to_string_lossy();
    let failed = |reason: &str| VmError::Failed(format!("{name} failed: {reason}"));
    let mut process = Process::start(command).map_err(|e| failed(&e.to_string()))?;
    let mut text = String::new();
    let all = async {
        while let Some((_, line)) = next_line(&mut process).await {
            text += &line;
            text.push('\n');
        }
    };
    if timeout(limit, all).await.is_err() {
        return Err(failed("it took too long"));
    }
    match process.status() {
        Some(status) if status.success() => Ok(text),
        _ => Err(failed(text.trim())),
    }
}

/// An empty folder that vanishes with this value.
pub(crate) struct TempFolder(pub PathBuf);

impl TempFolder {
    pub fn new() -> Result<Self, VmError> {
        use std::sync::atomic::AtomicU32;
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let all = std::env::temp_dir();
        remove_forgotten(&all);
        let folder = all.join(format!("{TEMP_PREFIX}{}-{number}", std::process::id()));
        std::fs::create_dir_all(&folder)
            .map_err(VmError::failed("No temporary folder can be made"))?;
        Ok(Self(folder))
    }
}

const TEMP_PREFIX: &str = "aether-test-";

/// Removes folders of tests that never ended, because the editor or the computer was turned off.
fn remove_forgotten(all: &Path) {
    let is_old = |entry: &std::fs::DirEntry| {
        let changed = entry.metadata().and_then(|m| m.modified()).ok();
        let age = changed.and_then(|t| t.elapsed().ok());
        age.is_some_and(|a| a > Duration::from_secs(24 * 60 * 60))
    };
    for entry in std::fs::read_dir(all).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(TEMP_PREFIX) && is_old(&entry) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        // Files of a program that was just stopped can stay locked. A virtual phone takes seconds
        // to end, and leaves 5 GB.
        let start = std::time::Instant::now();
        while std::fs::remove_dir_all(&self.0).is_err()
            && self.0.exists()
            && start.elapsed() < Duration::from_secs(30)
        {
            std::thread::sleep(PATIENCE);
        }
    }
}

/// Plays back what a device would say. For tests of everything around the runners.
#[derive(Clone, Debug, Default)]
pub struct MockVmRunner {
    pub problem: Option<String>,
    /// How long to wait before each line, and the line.
    pub lines: Vec<(Duration, String)>,
    pub screenshot: Option<Vec<u8>>,
    /// Never ends, like a device that hangs.
    pub hangs: bool,
}

#[async_trait]
impl VmRunner for MockVmRunner {
    fn problem(&self, _: &DeviceProfile) -> Option<String> {
        self.problem.clone()
    }

    fn start_limit(&self) -> Duration {
        Duration::from_secs(10)
    }

    async fn run(&self, _: &Test, output: &Output<'_>) -> Result<(), VmError> {
        for (wait, line) in &self.lines {
            sleep(*wait).await;
            output.line(line);
        }
        if let Some(png) = &self.screenshot {
            output.screenshot(png.clone());
        }
        if self.hangs {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{"summary":{"seconds":5,"frames":300,"avg_fps":60,"low_fps":50,
        "frame_ms_avg":16.7,"frame_ms_p99":18,"ram_mb_peak":100,"vram_mb_peak":60}}"#;

    fn test() -> Test {
        let game = Game {
            target: BuildTarget::WebWasm,
            title: "Game".into(),
            app_id: "com.example.game".into(),
            artifact: PathBuf::new(),
            folder: PathBuf::new(),
        };
        let profile = *DeviceProfile::from_id("web-desktop-webgpu").unwrap();
        Test { profile, game, seconds: 5 }
    }

    fn says(lines: &[&str]) -> MockVmRunner {
        let line = |l: &&str| (Duration::from_secs(1), l.to_string());
        MockVmRunner { lines: lines.iter().map(line).collect(), ..MockVmRunner::default() }
    }

    async fn run(runner: &MockVmRunner) -> TestResult {
        run_test(runner, &test(), &|_| {}, &AtomicBool::new(false)).await
    }

    #[tokio::test(start_paused = true)]
    async fn telemetry_is_read_among_other_lines() {
        let sample = r#"I aether: AETHER_TELEMETRY {"tick":60,"fps":59.5,"frame_ms_p99":17,
            "ram_mb":80,"vram_mb":60,"draw_calls":9}"#;
        let mut runner = says(&["Booting", sample, "{ not telemetry", sample, GOOD]);
        runner.screenshot = Some(vec![1, 2]);
        let events = Mutex::new(Vec::new());
        let listener = |event| events.lock().unwrap().push(event);
        let result = run_test(&runner, &test(), &listener, &AtomicBool::new(false)).await;
        assert!(result.passed, "{:?}", result.failures);
        assert_eq!(result.samples.len(), 2);
        assert_eq!((result.samples[0].tick, result.samples[0].fps), (60, 59.5));
        assert_eq!(result.summary.unwrap().frames, 300);
        assert_eq!(result.log, ["Booting", "{ not telemetry"]);
        assert_eq!(result.screenshot, Some(vec![1, 2]));
        assert_eq!(result.seconds, 5.0);
        assert_eq!(events.into_inner().unwrap().len(), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn devices_that_hang_are_stopped_in_time() {
        let runner = MockVmRunner { hangs: true, ..says(&["Booting"]) };
        let result = run(&runner).await;
        assert!(!result.passed);
        // 10 to start, 90 to warm up and twice the length of the test.
        assert_eq!(result.seconds, 110.0);
        assert!(result.failures[0].contains("110 seconds"), "{:?}", result.failures);
        assert_eq!(result.log, ["Booting"], "what it said until then is kept");
    }

    #[tokio::test(start_paused = true)]
    async fn failures_have_reasons() {
        let error = r#"{"tick":1,"fps":60,"frame_ms_p99":17,"ram_mb":80,"vram_mb":60,
            "draw_calls":9,"panics":["index out of bounds"],"errors":[]}"#;
        let slow = GOOD.replace("\"avg_fps\":60", "\"avg_fps\":20");
        for (runner, reason) in [
            (says(&["Segmentation fault"]), "before the test was over"),
            (says(&[error, error, GOOD]), "an error: index out of bounds"),
            (says(&[&slow]), "20.0 FPS"),
            (MockVmRunner { problem: Some("Install QEMU".into()), ..says(&[]) }, "Install QEMU"),
        ] {
            let result = run(&runner).await;
            assert!(!result.passed);
            assert!(result.failures[0].contains(reason), "{:?}", result.failures);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn tests_can_be_cancelled() {
        let runner = MockVmRunner { hangs: true, ..says(&[]) };
        let result = run_test(&runner, &test(), &|_| {}, &AtomicBool::new(true)).await;
        assert!(result.failures[0].contains("cancelled") && result.seconds < 1.0);
    }

    #[tokio::test]
    async fn programs_are_followed_and_stopped() {
        let mut command = if cfg!(windows) { Command::new("cmd") } else { Command::new("sh") };
        let slash = if cfg!(windows) { "/c" } else { "-c" };
        command.args([slash, "echo one&& echo two"]);
        let text = run_program(&mut command, Duration::from_secs(20)).await.unwrap();
        assert_eq!(text, "one\ntwo\n");
        let mut command = if cfg!(windows) { Command::new("cmd") } else { Command::new("sh") };
        command.args([slash, "echo broken&& exit 3"]);
        let error = run_program(&mut command, Duration::from_secs(20)).await.unwrap_err();
        assert!(error.to_string().contains("broken"), "{error}");
        let mut command = if cfg!(windows) { Command::new("ping") } else { Command::new("sleep") };
        command.args(if cfg!(windows) { &["-n", "60", "127.0.0.1"][..] } else { &["60"] });
        let start = Instant::now();
        assert!(run_program(&mut command, Duration::from_millis(300)).await.is_err());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
