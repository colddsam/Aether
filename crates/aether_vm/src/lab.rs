//! Builds and tests in the background, one job at a time: jobs would slow each other down and
//! spoil what is measured. The editor, agents and the command line all use this.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use aether_build::{BuildTarget, ExportConfig, ExportError, Exported};
use aether_core::SceneDocument;
use aether_game::telemetry::Sample;
use aether_setup::{News, size};

use crate::history::{Entry, History};
use crate::setup::{self, Outcome, Readiness};
use crate::{DeviceProfile, Event, Game, Test, TestResult, VmRunner, run_test};

/// Lines that are kept of what a job prints.
const LINES: usize = 200;

/// What to test, and on what.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Where the scene is saved.
    pub file: PathBuf,
    pub title: String,
    pub profiles: Vec<&'static DeviceProfile>,
    /// How long each device measures.
    pub seconds: u32,
}

impl Plan {
    fn config(&self, target: BuildTarget) -> ExportConfig {
        let mut config = ExportConfig::new(target, &self.title, &self.file);
        // These report what they do, so they must not get mixed up with games for players.
        config.telemetry = true;
        config.out = config.cache.join("test-builds");
        config
    }

    /// Where the results are remembered.
    pub fn history(&self) -> PathBuf {
        self.file.with_file_name(".aether").join("benchmarks.json")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Waiting,
    /// Its tools are being installed.
    SettingUp,
    Building,
    Testing,
    Finished,
}

/// The test on one device.
#[derive(Clone, Debug)]
pub struct Run {
    pub profile: &'static DeviceProfile,
    pub phase: Phase,
    /// One for each second so far.
    pub samples: Vec<Sample>,
    pub result: Option<TestResult>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    /// What is happening, for people.
    pub status: String,
    /// Bytes that a setup has downloaded, of all that it needs.
    pub progress: Option<(u64, u64)>,
    /// Something that was turned on needs a restart of the computer.
    pub needs_restart: bool,
    /// The latest lines that programs and devices printed.
    pub log: VecDeque<String>,
    pub runs: Vec<Run>,
    /// The result of an export.
    pub exported: Option<Exported>,
    pub end: Option<End>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Export(BuildTarget),
    Test,
    /// Only installs the tools for tests.
    Setup,
}

struct Shared {
    id: u32,
    kind: Kind,
    since: Instant,
    cancel: AtomicBool,
    state: Mutex<State>,
    /// Grows with every change of the state.
    revision: AtomicU32,
    /// Hears every line and status.
    listener: Option<Listener>,
}

/// Hears what a job says.
type Listener = Box<dyn Fn(&str) + Send + Sync>;

/// A job that runs or has ended. Copies are about the same job.
#[derive(Clone)]
pub struct Job(Arc<Shared>);

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Job").field(&self.0.id).finish()
    }
}

impl Job {
    pub fn new(kind: Kind, listener: Option<Listener>) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Self(Arc::new(Shared {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            kind,
            since: Instant::now(),
            cancel: AtomicBool::new(false),
            state: Mutex::default(),
            revision: AtomicU32::new(0),
            listener,
        }))
    }

    pub fn id(&self) -> u32 {
        self.0.id
    }

    pub fn kind(&self) -> Kind {
        self.0.kind
    }

    pub fn seconds(&self) -> f32 {
        self.0.since.elapsed().as_secs_f32()
    }

    pub fn cancel(&self) {
        self.0.cancel.store(true, Ordering::Relaxed);
    }

    fn is_cancelled(&self) -> bool {
        self.0.cancel.load(Ordering::Relaxed)
    }

    /// Looks at how it is going.
    pub fn read<T>(&self, look: impl FnOnce(&State) -> T) -> T {
        // Every change leaves the state in order, so a panic elsewhere does not matter.
        look(&self.0.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.0.state.lock().unwrap_or_else(PoisonError::into_inner));
        self.0.revision.fetch_add(1, Ordering::Release);
    }

    /// Another number means that there is something new to read.
    pub fn revision(&self) -> u32 {
        self.0.revision.load(Ordering::Acquire)
    }

    pub fn has_ended(&self) -> bool {
        self.read(|s| s.end.is_some())
    }

    fn say(&self, line: &str) {
        if let Some(listener) = &self.0.listener {
            listener(line);
        }
        self.change(|s| {
            if s.log.len() == LINES {
                s.log.pop_front();
            }
            s.log.push_back(line.to_owned());
        });
    }

    fn status(&self, status: impl Into<String>) {
        let status = status.into();
        self.say(&status);
        self.change(|s| s.status = status);
    }
}

/// Exports and passes on what the build prints.
fn export(scene: SceneDocument, config: &ExportConfig, job: &Job) -> Result<Exported, ExportError> {
    job.status(format!("Exporting for {}", config.target));
    let (sender, lines) = std::sync::mpsc::channel::<String>();
    std::thread::scope(|threads| {
        threads.spawn(move || lines.iter().for_each(|line| job.say(&line)));
        // The other thread ends when this has dropped the sender.
        let sender = sender;
        aether_build::export(scene, config, &sender, &job.0.cancel)
    })
}

/// Exports a game. Returns when the job has ended.
pub fn run_export(scene: SceneDocument, config: &ExportConfig, job: &Job) {
    let end = match export(scene, config, job) {
        Ok(exported) => {
            job.change(|s| s.exported = Some(exported));
            End::Done
        }
        Err(ExportError::Cancelled) => End::Cancelled,
        Err(error) => End::Failed(error.to_string()),
    };
    job.change(|s| s.end = Some(end));
}

/// Builds and tests a game on all devices of a plan. Returns when the job has ended.
pub fn run_tests(scene: &SceneDocument, plan: &Plan, job: &Job) {
    run_tests_with(scene, plan, job, &set_up, &crate::runner, &|scene, config, job| {
        let exported = export(scene.clone(), config, job)?;
        Ok(Game::new(config, &exported))
    });
}

type SetUp<'a> = dyn Fn(&DeviceProfile, &Job) -> Result<(), String> + 'a;
type Build<'a> = dyn Fn(&SceneDocument, &ExportConfig, &Job) -> Result<Game, ExportError> + 'a;

fn run_tests_with(
    scene: &SceneDocument,
    plan: &Plan,
    job: &Job,
    set_up: &SetUp<'_>,
    runner: &dyn Fn(&DeviceProfile) -> Box<dyn VmRunner>,
    build: &Build<'_>,
) {
    let waiting = |&profile: &&'static DeviceProfile| Run {
        profile,
        phase: Phase::Waiting,
        samples: Vec::new(),
        result: None,
    };
    job.change(|s| s.runs = plan.profiles.iter().map(waiting).collect());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => return job.change(|s| s.end = Some(End::Failed(error.to_string()))),
    };
    // All of them first: it may have questions, and the user is still here to answer.
    let mut problems = Vec::new();
    for (index, profile) in plan.profiles.iter().enumerate() {
        job.change(|s| s.runs[index].phase = Phase::SettingUp);
        problems.push(set_up(profile, job).err());
        job.change(|s| s.runs[index].phase = Phase::Waiting);
        if job.is_cancelled() {
            return job.change(|s| s.end = Some(End::Cancelled));
        }
    }
    if job.read(|s| s.needs_restart) {
        setup::remember(&plan.profiles);
    } else {
        setup::forget();
    }
    let mut games: Vec<Result<Game, (BuildTarget, String)>> = Vec::new();
    for (index, &profile) in plan.profiles.iter().enumerate() {
        let device = runner(profile);
        let target = profile.target();
        let fail = |reason: String| {
            let mut result = TestResult { profile: profile.id.to_owned(), ..TestResult::default() };
            result.failures.push(reason);
            result
        };
        let problem = problems[index].take().or_else(|| device.problem(profile));
        let result = if let Some(problem) = problem {
            // Known before the game is built, which takes long.
            fail(problem)
        } else {
            let is_for = |g: &&Result<Game, (BuildTarget, String)>| match g {
                Ok(game) => game.target == target,
                Err((failed, _)) => *failed == target,
            };
            if !games.iter().any(|g| is_for(&g)) {
                job.change(|s| s.runs[index].phase = Phase::Building);
                let built = build(scene, &plan.config(target), job);
                if job.is_cancelled() {
                    break;
                }
                games.push(built.map_err(|e| (target, e.to_string())));
            }
            match games.iter().find(is_for) {
                Some(Ok(game)) => {
                    let test =
                        Test { profile: *profile, game: game.clone(), seconds: plan.seconds };
                    job.change(|s| s.runs[index].phase = Phase::Testing);
                    runtime.block_on(measure(&*device, &test, plan, job, index))
                }
                Some(Err((_, reason))) => fail(reason.clone()),
                None => fail("The game was not built".to_owned()),
            }
        };
        if job.is_cancelled() {
            break;
        }
        let verdict = if result.passed { "passed" } else { "failed" };
        job.status(format!("{}: {verdict}", profile.name));
        job.change(|s| {
            s.runs[index].phase = Phase::Finished;
            s.runs[index].result = Some(result);
        });
    }
    let end = if job.is_cancelled() { End::Cancelled } else { End::Done };
    job.change(|s| s.end = Some(end));
}

/// Runs a test and compares it with earlier ones. If it is slower, it is repeated once, because
/// the computer may just have been busy.
async fn measure(
    device: &dyn VmRunner,
    test: &Test,
    plan: &Plan,
    job: &Job,
    index: usize,
) -> TestResult {
    let path = plan.history();
    let scene = plan.file.file_name().unwrap_or_default().to_string_lossy();
    let mut history = History::load(&path);
    let listener = |event| match event {
        Event::Status(status) => job.status(status),
        Event::Log(line) => job.say(&line),
        Event::Sample(sample) => job.change(|s| s.runs[index].samples.push(sample)),
        // It is part of the result.
        Event::Screenshot(_) => {}
    };
    let mut is_repeated = false;
    let (mut result, entry) = loop {
        job.change(|s| s.runs[index].samples.clear());
        job.status(format!("Testing on {}", test.profile.name));
        let mut result = run_test(device, test, &listener, &job.0.cancel).await;
        let entry = Entry::new(&scene, &result);
        if let (Ok(history), Some(entry)) = (&history, &entry) {
            result.comparison = history.compare(entry);
        }
        let is_slower = result.comparison.is_some_and(|c| c.is_slower);
        if !is_slower || is_repeated || !result.passed {
            break (result, entry);
        }
        job.status("Slower than usual. Testing again, to rule out that the computer was busy");
        is_repeated = true;
    };
    if is_repeated {
        result.notes.push("Tested twice, because the first time was slower than usual".to_owned());
    }
    let saved = match (&mut history, entry) {
        (Ok(history), Some(entry)) if !job.is_cancelled() => {
            history.add(entry);
            history.save(&path)
        }
        (Err(error), _) => Err(error.clone()),
        _ => Ok(()),
    };
    if let Err(error) = saved {
        result.notes.push(format!("The result was not remembered: {error}"));
    }
    result
}

/// Runs jobs on a thread of their own.
#[derive(Default)]
pub struct Lab {
    job: Option<Job>,
    thread: Option<JoinHandle<()>>,
}

impl Lab {
    /// The latest job, which may have ended.
    pub fn job(&self) -> Option<&Job> {
        self.job.as_ref()
    }

    pub fn is_busy(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !j.has_ended())
    }

    fn start(
        &mut self,
        kind: Kind,
        work: impl FnOnce(&Job) + Send + 'static,
    ) -> Result<Job, String> {
        if self.is_busy() {
            return Err("Another export or test is still running".to_owned());
        }
        let job = Job::new(kind, None);
        let own = job.clone();
        self.thread = Some(std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&own)));
            if result.is_err() {
                let reason = "It failed unexpectedly. The console window may say why".to_owned();
                own.change(|s| s.end = Some(End::Failed(reason)));
            }
        }));
        self.job = Some(job.clone());
        Ok(job)
    }

    pub fn export(&mut self, scene: SceneDocument, config: ExportConfig) -> Result<Job, String> {
        config.check().map_err(|e| e.to_string())?;
        self.start(Kind::Export(config.target), move |job| run_export(scene, &config, job))
    }

    pub fn test(&mut self, scene: SceneDocument, plan: Plan) -> Result<Job, String> {
        plan.config(BuildTarget::WebWasm).check().map_err(|e| e.to_string())?;
        if plan.profiles.is_empty() {
            return Err("Choose at least one device".to_owned());
        }
        self.start(Kind::Test, move |job| run_tests(&scene, &plan, job))
    }

    pub fn set_up(&mut self, profiles: Vec<&'static DeviceProfile>) -> Result<Job, String> {
        if profiles.is_empty() {
            return Err("Choose at least one device".to_owned());
        }
        self.start(Kind::Setup, move |job| run_setup(&profiles, job))
    }
}

impl Drop for Lab {
    /// Stops the programs and devices that are still running.
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
        if let Some(thread) = self.thread.take() {
            // It has caught its panics.
            let _ = thread.join();
        }
    }
}

/// Installs what a device needs, if anything is missing.
fn set_up(profile: &DeviceProfile, job: &Job) -> Result<(), String> {
    let needs = match setup::readiness(profile) {
        Readiness::Ready => return Ok(()),
        Readiness::Obstacle(reason) => return Err(reason),
        Readiness::NeedsSetup(needs) => needs,
    };
    let told = AtomicU32::new(0);
    let news = |news| match news {
        News::Status(status) => job.status(status),
        News::Progress { done, total } => {
            job.change(|s| s.progress = Some((done, total)));
            // For those who only see lines.
            let tenth = (done * 10 / total.max(1)) as u32;
            if told.swap(tenth, Ordering::Relaxed) != tenth {
                job.say(&format!("{} of {}", size(done), size(total)));
            }
        }
    };
    job.status(format!("Setting up {}", profile.name));
    let end = setup::set_up(&needs, &news, &job.0.cancel);
    job.change(|s| s.progress = None);
    match end {
        Ok(Outcome::Done) => Ok(()),
        Ok(Outcome::NeedsRestart) => {
            job.change(|s| s.needs_restart = true);
            Err("Everything is set up, but Windows has to restart once. Restart the computer, \
                 then test again"
                .to_owned())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Installs what devices need, without testing anything. Returns when the job has ended.
pub fn run_setup(profiles: &[&'static DeviceProfile], job: &Job) {
    let problems: Vec<_> = profiles
        .iter()
        .filter(|_| !job.is_cancelled())
        .filter_map(|p| set_up(p, job).err().map(|e| format!("{}: {e}", p.name)))
        .collect();
    if job.read(|s| s.needs_restart) {
        setup::remember(profiles);
    }
    let end = if job.is_cancelled() {
        End::Cancelled
    } else if problems.is_empty() {
        End::Done
    } else {
        End::Failed(problems.join("\n"))
    };
    job.change(|s| s.end = Some(end));
}

/// Results of earlier tests of a scene.
pub fn history(file: &Path) -> Result<History, String> {
    History::load(&file.with_file_name(".aether").join("benchmarks.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MockVmRunner;
    use crate::runner::TempFolder;
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    fn says(frame_ms: f32) -> MockVmRunner {
        let summary = format!(
            r#"{{"summary":{{"seconds":5,"frames":300,"avg_fps":60,"low_fps":50,
            "frame_ms_avg":{frame_ms},"frame_ms_p99":18,"ram_mb_peak":100,"vram_mb_peak":60}}}}"#
        );
        MockVmRunner { lines: vec![(Duration::ZERO, summary)], ..MockVmRunner::default() }
    }

    fn plan(folder: &TempFolder, ids: &[&str]) -> Plan {
        Plan {
            file: folder.0.join("game.aether"),
            title: "Game".to_owned(),
            profiles: ids.iter().map(|id| DeviceProfile::from_id(id).unwrap()).collect(),
            seconds: 5,
        }
    }

    fn game(config: &ExportConfig) -> Game {
        let (artifact, folder) = (PathBuf::new(), PathBuf::new());
        let (title, app_id) = (config.title.clone(), config.app_id.clone());
        Game { target: config.target, title, app_id, artifact, folder }
    }

    #[test]
    fn each_platform_is_built_once() {
        let folder = TempFolder::new().unwrap();
        let ids = ["web-desktop-webgpu", "android-mid-arm64", "web-mobile-throttled"];
        let plan = plan(&folder, &ids);
        let built = RefCell::new(Vec::new());
        let job = Job::new(Kind::Test, None);
        let build = |_: &SceneDocument, config: &ExportConfig, _: &Job| {
            built.borrow_mut().push(config.target);
            assert!(config.telemetry && config.out.ends_with(".aether/test-builds"));
            if config.target == BuildTarget::AndroidApk {
                return Err(ExportError::Toolchain("no NDK".to_owned()));
            }
            Ok(game(config))
        };
        let runner = |_: &DeviceProfile| Box::new(says(16.0)) as Box<dyn VmRunner>;
        run_tests_with(&SceneDocument::empty("Game"), &plan, &job, &|_, _| Ok(()), &runner, &build);
        assert_eq!(built.into_inner(), [BuildTarget::WebWasm, BuildTarget::AndroidApk]);
        job.read(|s| {
            assert_eq!(s.end, Some(End::Done));
            let passed: Vec<_> = s.runs.iter().map(|r| r.result.as_ref().unwrap().passed).collect();
            assert_eq!(passed, [true, false, true]);
            assert_eq!(s.runs[1].result.as_ref().unwrap().failures, ["no NDK"]);
        });
        assert_eq!(history(&plan.file).unwrap().of("game.aether", ids[0]).count(), 1);
    }

    #[test]
    fn slower_games_are_tested_twice() {
        let folder = TempFolder::new().unwrap();
        let plan = plan(&folder, &["web-desktop-webgpu"]);
        // One device after the other says how long its frames take.
        let test = |times: &[f32]| {
            let next = Cell::new(0);
            let runner = |_: &DeviceProfile| {
                next.set(next.get() + 1);
                Box::new(Sequence(times.to_vec(), AtomicU32::new(0))) as Box<dyn VmRunner>
            };
            let job = Job::new(Kind::Test, None);
            let build = |_: &SceneDocument, config: &ExportConfig, _: &Job| Ok(game(config));
            run_tests_with(
                &SceneDocument::empty("Game"),
                &plan,
                &job,
                &|_, _| Ok(()),
                &runner,
                &build,
            );
            job.read(|s| s.runs[0].result.clone().unwrap())
        };
        assert_eq!(test(&[10.0]).comparison, None);
        let steady = test(&[10.5]);
        assert!(!steady.comparison.unwrap().is_slower && steady.notes.is_empty());
        let busy = test(&[15.0, 10.0]);
        assert!(!busy.comparison.unwrap().is_slower && busy.notes.len() == 1);
        let slower = test(&[15.0, 14.0]);
        assert!(slower.passed && slower.comparison.unwrap().is_slower);
        assert_eq!(history(&plan.file).unwrap().of("game.aether", plan.profiles[0].id).count(), 4);
    }

    /// Says something else each time it is used.
    struct Sequence(Vec<f32>, AtomicU32);

    #[async_trait::async_trait]
    impl VmRunner for Sequence {
        fn problem(&self, _: &DeviceProfile) -> Option<String> {
            None
        }
        fn start_limit(&self) -> Duration {
            Duration::from_secs(1)
        }
        async fn run(&self, test: &Test, output: &crate::Output<'_>) -> Result<(), crate::VmError> {
            let turn = self.1.fetch_add(1, Ordering::Relaxed) as usize;
            says(self.0[turn]).run(test, output).await
        }
    }

    #[test]
    fn jobs_run_one_at_a_time_and_can_be_cancelled() {
        let mut lab = Lab::default();
        let wait = |job: &Job| {
            while !job.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            job.change(|s| s.end = Some(End::Cancelled));
        };
        let job = lab.start(Kind::Test, wait).unwrap();
        assert!(lab.is_busy() && lab.start(Kind::Test, wait).is_err());
        job.cancel();
        while lab.is_busy() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let job = lab.start(Kind::Test, |_| panic!("on purpose")).unwrap();
        while lab.is_busy() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(job.read(|s| s.end.clone()), Some(End::Failed(_))));
        // Dropping it ends what is still running.
        lab.start(Kind::Test, wait).unwrap();
        drop(lab);
    }
}
