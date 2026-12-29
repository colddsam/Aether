//! Exports and tests that run in the background, for the interface and for agents.

use std::path::Path;
use std::sync::mpsc::{Receiver, channel};

use aether_build::{BuildTarget, ExportConfig, Tools};
use aether_core::SceneDocument;
use aether_core::asset::ImageFile;
use aether_setup::Licence;
use aether_ui::{
    ExportForm, ExportState, ExportTarget, ExportView, LabPhase, LabProfile, LabRun, LabSetup,
    LabView,
};
use aether_vm::lab::{End, Job, Kind, Lab, Phase, Plan, Run};
use aether_vm::setup::{self, Readiness, readiness};
use aether_vm::{DeviceKind, DeviceProfile};
use eframe::egui;

/// Tests that a chart of earlier ones shows.
const SHOWN_HISTORY: usize = 40;

const NOT_SAVED: &str = "Save the scene first. The results are stored in a folder next to it.";

/// What the interface shows, and the jobs behind it.
#[derive(Default)]
pub struct LabService {
    pub lab: Lab,
    pub export: ExportView,
    pub tests: LabView,
    /// The job that the views show, its last known revision, and whether its end was reported.
    shown: Option<(u32, u32, bool)>,
    targets: Option<Receiver<Vec<ExportTarget>>>,
    devices: Option<Receiver<Devices>>,
    loading: Option<Receiver<Result<Vec<Licence>, String>>>,
    /// Google's terms that the user sees.
    licences: Vec<Licence>,
    removal: Option<Receiver<Result<(), String>>>,
}

/// What was found out about virtual devices.
struct Devices {
    profiles: Vec<LabProfile>,
    installed: u64,
    go_on: Vec<&'static str>,
}

/// Does something slow on another thread.
fn ask<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (sender, answer) = channel();
    // The window may be gone when it is done.
    std::thread::spawn(move || drop(sender.send(work())));
    answer
}

fn find_targets() -> Vec<ExportTarget> {
    let tools = Tools::find();
    let about = |target: BuildTarget| {
        let status = tools.status(target);
        ExportTarget {
            id: target.id(),
            name: target.name(),
            result: target.result(),
            missing: status.missing().map(|t| (t.name.clone(), t.install.clone())).collect(),
            obstacle: status.obstacle,
            has_player: tools.player(target, false).is_some(),
        }
    };
    BuildTarget::ALL.map(about).to_vec()
}

fn find_devices() -> Devices {
    let about = |profile: &DeviceProfile| {
        let [width, height] = profile.resolution;
        let hardware = match (profile.kind, profile.ram_limit_mb) {
            (DeviceKind::Web, _) if profile.cpu_slowdown > 1 => {
                format!("This computer, {} times slower", profile.cpu_slowdown)
            }
            (DeviceKind::Web, _) => "This computer".to_owned(),
            (_, ram) => format!("{} cores, {} MiB", profile.cpus, ram.unwrap_or_default()),
        };
        let (problem, setup) = match readiness(profile) {
            Readiness::Ready => (None, None),
            Readiness::Obstacle(problem) => (Some(problem), None),
            Readiness::NeedsSetup(needs) => {
                let (licence, permission) = (needs.licence, needs.virtualization);
                (None, Some(LabSetup { downloads: needs.downloads, licence, permission }))
            }
        };
        LabProfile {
            id: profile.id,
            name: profile.name,
            about: format!("{hardware}, {width} x {height}"),
            problem,
            setup,
            min_fps: profile.thresholds.min_avg_fps,
            max_ram_mb: profile.thresholds.max_ram_mb,
            history: Vec::new(),
        }
    };
    let mut profiles: Vec<_> = DeviceProfile::ALL.iter().map(about).collect();
    // Those that can be used come first.
    profiles.sort_by_key(|p| p.problem.is_some());
    let installed = setup::store(&Tools::find()).map_or(0, |s| s.used());
    let go_on = setup::remembered().iter().map(|p| p.id).collect();
    Devices { profiles, installed, go_on }
}

fn load_licences() -> Result<Vec<Licence>, String> {
    let store = setup::store(&Tools::find()).ok_or("There is no folder for programs")?;
    store.licences().map_err(|e| e.to_string())
}

fn remove_tools() -> Result<(), String> {
    let store = setup::store(&Tools::find()).ok_or("There is no folder for programs")?;
    store.remove_all().map_err(|e| e.to_string())
}

impl LabService {
    /// Looks for the tools that exports need. That starts programs, so it takes a moment.
    pub fn check_targets(&mut self) {
        self.targets = Some(ask(find_targets));
    }

    pub fn check_profiles(&mut self) {
        self.devices = Some(ask(find_devices));
    }

    pub fn load_licence(&mut self) {
        self.tests.licence = None;
        self.loading = Some(ask(load_licences));
    }

    /// The user has read what [`Self::load_licence`] found, and agrees.
    pub fn accept_licence(&mut self) {
        let accept = || {
            let store = setup::store(&Tools::find()).ok_or("There is no folder for programs")?;
            store.accept(&self.licences).map_err(|e| e.to_string())
        };
        if let Err(reason) = accept() {
            self.tests.error = Some(reason);
        }
    }

    pub fn remove_tools(&mut self) {
        if !self.lab.is_busy() {
            self.removal = Some(ask(remove_tools));
        }
    }

    pub fn cancel(&self) {
        if let Some(job) = self.lab.job() {
            job.cancel();
        }
    }

    /// `file` is where the scene is saved.
    pub fn start_export(&mut self, scene: SceneDocument, form: &ExportForm, file: Option<&Path>) {
        let Some(target) = BuildTarget::from_id(form.target) else { return };
        let result = file.ok_or_else(|| NOT_SAVED.to_owned()).and_then(|file| {
            let mut config = ExportConfig::new(target, &form.title, file);
            config.title = form.title.trim().to_owned();
            config.version = form.version.trim().to_owned();
            if !form.app_id.trim().is_empty() {
                config.app_id = form.app_id.trim().to_owned();
            }
            (config.release, config.telemetry) = (form.release, form.telemetry);
            self.lab.export(scene, config)
        });
        if let Err(reason) = result {
            self.export.state = ExportState::Failed(reason);
        }
    }

    pub fn start_tests(
        &mut self,
        scene: SceneDocument,
        profiles: &[&str],
        seconds: u32,
        file: Option<&Path>,
    ) {
        let result = file.ok_or_else(|| NOT_SAVED.to_owned()).and_then(|file| {
            let title = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let profiles = profiles.iter().filter_map(|id| DeviceProfile::from_id(id)).collect();
            self.lab.test(scene, Plan { file: file.to_owned(), title, profiles, seconds })
        });
        self.tests.error = result.err();
    }

    pub fn is_busy(&self) -> bool {
        self.lab.is_busy()
            || self.targets.is_some()
            || self.devices.is_some()
            || self.loading.is_some()
            || self.removal.is_some()
    }

    /// Takes over what the threads did. Returns a message for the console once a job ended, and
    /// whether it is about an error. `file` is where the scene is saved.
    pub fn update(&mut self, ctx: &egui::Context, file: Option<&Path>) -> Option<(String, bool)> {
        if let Some(Ok(targets)) = self.targets.as_ref().map(Receiver::try_recv) {
            self.export.targets = targets;
            self.targets = None;
        }
        if let Some(Ok(devices)) = self.devices.as_ref().map(Receiver::try_recv) {
            self.tests.profiles = devices.profiles;
            self.tests.installed = devices.installed;
            self.tests.go_on = devices.go_on;
            self.devices = None;
            self.read_history(file);
        }
        if let Some(Ok(licences)) = self.loading.as_ref().map(Receiver::try_recv) {
            self.loading = None;
            self.licences = licences.clone().unwrap_or_default();
            let texts = |all: Vec<Licence>| {
                all.into_iter().map(|l| l.text).collect::<Vec<_>>().join("\n\n")
            };
            self.tests.licence = Some(licences.map(texts));
        }
        if let Some(Ok(result)) = self.removal.as_ref().map(Receiver::try_recv) {
            self.removal = None;
            self.check_profiles();
            return Some(match result {
                Ok(()) => ("The tools for virtual devices were removed".to_owned(), false),
                Err(reason) => (reason, true),
            });
        }
        let job = self.lab.job()?.clone();
        // Read before the state, so that a change in between is seen the next time.
        let revision = job.revision();
        let (id, last, was_told) = self.shown.unwrap_or((0, 0, true));
        let is_same = id == job.id();
        if is_same && was_told {
            return None;
        }
        if is_same && last == revision {
            // Only the clock goes on.
            if let ExportState::Running { seconds, .. } = &mut self.export.state {
                *seconds = job.seconds();
            }
            return None;
        }
        let end = job.read(|s| s.end.clone());
        self.shown = Some((job.id(), revision, end.is_some()));
        match job.kind() {
            Kind::Export(target) => self.show_export(&job, target.name(), end.as_ref()),
            Kind::Test | Kind::Setup => {
                let message = self.show_tests(ctx, &job, end.as_ref());
                if end.is_some() {
                    self.read_history(file);
                    // More may be installed now.
                    self.check_profiles();
                }
                message
            }
        }
    }

    fn show_export(
        &mut self,
        job: &Job,
        target: &'static str,
        end: Option<&End>,
    ) -> Option<(String, bool)> {
        let view = &mut self.export;
        self.tests.is_blocked = end.is_none();
        let exported = job.read(|s| {
            view.log.clone_from(&s.log);
            s.exported.clone()
        });
        let (state, message) = match (end, exported) {
            (None, _) => (ExportState::Running { target, seconds: job.seconds() }, None),
            (Some(End::Done), Some(done)) => {
                let artifact = done.artifact.display().to_string();
                let message = format!("Exported for {target}: {artifact}");
                (ExportState::Done { artifact, bytes: done.bytes }, Some((message, false)))
            }
            (Some(End::Failed(reason)), _) => {
                let message = format!("Could not export for {target}: {reason}");
                (ExportState::Failed(reason.clone()), Some((message, true)))
            }
            (Some(End::Done | End::Cancelled), _) => {
                let message = format!("The export for {target} was cancelled");
                (ExportState::Idle, Some((message, false)))
            }
        };
        view.state = state;
        message
    }

    fn show_tests(
        &mut self,
        ctx: &egui::Context,
        job: &Job,
        end: Option<&End>,
    ) -> Option<(String, bool)> {
        let view = &mut self.tests;
        view.is_running = end.is_none();
        view.error = None;
        view.progress = job.read(|s| s.progress);
        let mut old = std::mem::take(&mut view.runs);
        job.read(|state| {
            view.status.clone_from(&state.status);
            view.log.clone_from(&state.log);
            // Finished runs do not change any more, and their pictures are big.
            view.runs = state
                .runs
                .iter()
                .enumerate()
                .map(|(index, run)| {
                    let known = old.get_mut(index).filter(|o| {
                        o.profile == run.profile.id && o.summary.is_some() && run.result.is_some()
                    });
                    known.map_or_else(|| about(ctx, run), std::mem::take)
                })
                .collect();
        });
        let failed = view.runs.iter().filter(|r| r.phase == LabPhase::Failed).count();
        let slower = view.runs.iter().filter(|r| r.phase == LabPhase::Slower).count();
        Some(match end? {
            End::Cancelled => ("The tests were cancelled".to_owned(), false),
            End::Failed(reason) => {
                view.error = Some(reason.clone());
                (format!("The tests could not be run: {reason}"), true)
            }
            End::Done if job.kind() == Kind::Setup => {
                ("The virtual devices are set up".to_owned(), false)
            }
            End::Done => {
                let count = view.runs.len();
                let mut text = format!("Tested on {count} devices: {} passed", count - failed);
                if slower > 0 {
                    text += &format!(", {slower} of them slower than usual");
                }
                (text, failed > 0)
            }
        })
    }

    fn read_history(&mut self, file: Option<&Path>) {
        let Some(file) = file else { return };
        // The next test says why it cannot be read.
        let Ok(history) = aether_vm::lab::history(file) else { return };
        let scene = file.file_name().unwrap_or_default().to_string_lossy();
        for profile in &mut self.tests.profiles {
            let times: Vec<_> = history.of(&scene, profile.id).map(|e| e.frame_ms_avg).collect();
            profile.history = times[times.len().saturating_sub(SHOWN_HISTORY)..].to_vec();
        }
    }
}

fn about(ctx: &egui::Context, run: &Run) -> LabRun {
    let mut view = LabRun {
        profile: run.profile.id,
        phase: match run.phase {
            Phase::Waiting => LabPhase::Waiting,
            Phase::SettingUp => LabPhase::SettingUp,
            Phase::Building => LabPhase::Building,
            Phase::Testing | Phase::Finished => LabPhase::Testing,
        },
        samples: run.samples.clone(),
        ..LabRun::default()
    };
    let Some(result) = &run.result else { return view };
    view.summary = result.summary;
    view.failures.clone_from(&result.failures);
    if let Some(c) = &result.comparison {
        let (change, usual, runs) = (c.change_percent, c.usual_ms, c.runs);
        view.notes.push(format!(
            "Frame time {change:+.1}% compared with {usual:.2} ms, the median of earlier \
             tests ({runs})"
        ));
    }
    view.notes.extend(result.notes.iter().cloned());
    view.phase = match (result.passed, &result.comparison) {
        (false, _) => LabPhase::Failed,
        (true, Some(c)) if c.is_slower => LabPhase::Slower,
        (true, _) => LabPhase::Passed,
    };
    view.screenshot = result.screenshot.as_ref().and_then(|png| {
        // A picture that cannot be shown is no reason to hide the numbers.
        let image = ImageFile::new(png.as_slice()).ok()?;
        let size = image.size().map(|s| s as usize);
        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, &image.decode().ok()?);
        Some(ctx.load_texture(run.profile.id, pixels, egui::TextureOptions::LINEAR))
    });
    view
}
