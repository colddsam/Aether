//! The panel that tests the game on virtual devices. The application runs the tests and tells how
//! they are going through [`LabView`].

use std::collections::VecDeque;

use aether_game::telemetry::{Sample, Summary};
use egui::{
    Align2, Button, DragValue, FontId, Grid, Modal, ProgressBar, RichText, ScrollArea, Sense,
    Shape, Stroke, Ui, pos2, vec2,
};

use crate::state::{EditorState, UiAction, UiContext};
use crate::theme;

/// A virtual device.
#[derive(Clone, Debug, Default)]
pub struct LabProfile {
    pub id: &'static str,
    pub name: &'static str,
    /// Its hardware in a few words.
    pub about: String,
    /// Why it cannot be used, with what to do about it.
    pub problem: Option<String>,
    /// What has to be installed first, which happens by itself.
    pub setup: Option<LabSetup>,
    pub min_fps: f32,
    pub max_ram_mb: f32,
    /// Average frame times of earlier tests in milliseconds, the oldest first.
    pub history: Vec<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LabSetup {
    /// Names and bytes. Devices can share them.
    pub downloads: Vec<(String, u64)>,
    /// The user has to accept Google's terms.
    pub licence: bool,
    /// Windows will ask for permission to change something.
    pub permission: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LabPhase {
    #[default]
    Waiting,
    SettingUp,
    Building,
    Testing,
    Passed,
    /// Passed, but frames take longer than they used to.
    Slower,
    Failed,
}

/// The test on one device.
#[derive(Clone, Default)]
pub struct LabRun {
    pub profile: &'static str,
    pub phase: LabPhase,
    /// One for each second.
    pub samples: Vec<Sample>,
    pub summary: Option<Summary>,
    pub failures: Vec<String>,
    /// Compares with earlier tests, and tells what is special about the device.
    pub notes: Vec<String>,
    pub screenshot: Option<egui::TextureHandle>,
}

#[derive(Clone, Default)]
pub struct LabView {
    /// Empty until the tools were looked for.
    pub profiles: Vec<LabProfile>,
    pub runs: Vec<LabRun>,
    /// What is happening right now.
    pub status: String,
    pub log: VecDeque<String>,
    pub is_running: bool,
    /// True while a game is exported, which has to end first.
    pub is_blocked: bool,
    /// Why nothing could be tested.
    pub error: Option<String>,
    /// Bytes that a setup has downloaded, of all that it needs.
    pub progress: Option<(u64, u64)>,
    /// Google's terms once they were loaded, or why they cannot be.
    pub licence: Option<Result<String, String>>,
    /// Bytes on the disk that installed tools take.
    pub installed: u64,
    /// Devices to go on with after a restart of the computer.
    pub go_on: Vec<&'static str>,
}

/// What the user chose.
#[derive(Clone, Debug)]
pub(crate) struct LabForm {
    profiles: Vec<&'static str>,
    seconds: u32,
    /// The device whose results are shown.
    shown: usize,
    has_asked: bool,
    question: Option<Question>,
    /// Whether the devices from before a restart were chosen again.
    has_gone_on: bool,
}

/// What a window over the panel asks.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Question {
    /// Whether the user accepts Google's terms. Then the test starts.
    Licence {
        profiles: Vec<&'static str>,
        seconds: u32,
    },
    Remove,
}

impl Default for LabForm {
    fn default() -> Self {
        Self {
            profiles: Vec::new(),
            seconds: 20,
            shown: 0,
            has_asked: false,
            question: None,
            has_gone_on: false,
        }
    }
}

pub(crate) fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let Some(view) = cx.lab else {
        ui.label("Tests on virtual devices need the desktop editor.");
        return;
    };
    if !std::mem::replace(&mut state.lab.has_asked, true) {
        state.actions.push(UiAction::CheckLab);
    }
    let height = ui.available_height();
    ui.horizontal_top(|ui| {
        ui.allocate_ui(vec2(270.0, height), |ui| {
            ui.vertical(|ui| {
                ui.set_width(270.0);
                if !view.profiles.is_empty() {
                    controls(ui, state, view);
                }
                let area = ScrollArea::vertical().id_salt("lab devices").auto_shrink([false; 2]);
                area.show(ui, |ui| devices(ui, state, view));
            });
        });
        ui.separator();
        ui.vertical(|ui| results(ui, state, view, cx));
    });
    ask(ui, state, view);
}

/// The window with a question, if there is one.
fn ask(ui: &mut Ui, state: &mut EditorState, view: &LabView) {
    let Some(question) = state.lab.question.clone() else { return };
    let modal = Modal::new(egui::Id::unique("lab question")).show(ui.ctx(), |ui| {
        ui.set_width(560.0);
        match &question {
            Question::Licence { .. } => ask_for_licence(ui, view),
            Question::Remove => {
                ui.label(heading("Remove the tools for virtual devices?"));
                ui.add_space(8.0);
                let size = size(view.installed);
                ui.label(format!("This frees {size}. The next test downloads them again."));
                ui.add_space(12.0);
                answer(ui, "Remove", true)
            }
        }
    });
    if modal.inner == Some(true) {
        match question {
            Question::Licence { profiles, seconds } => {
                state.actions.push(UiAction::AcceptLicence);
                state.actions.push(UiAction::RunLab { profiles, seconds });
            }
            Question::Remove => state.actions.push(UiAction::RemoveTools),
        }
    }
    if modal.inner.is_some() || modal.should_close() {
        state.lab.question = None;
    }
}

fn heading(text: &str) -> RichText {
    RichText::new(text).size(17.0).color(theme::TEXT_STRONG)
}

fn ask_for_licence(ui: &mut Ui, view: &LabView) -> Option<bool> {
    ui.label(heading("Google's terms for the Android tools"));
    ui.add_space(4.0);
    ui.label("The virtual phone is made by Google. You have to accept these terms to use it.");
    ui.add_space(8.0);
    match &view.licence {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading the terms");
            });
        }
        Some(Ok(text)) => {
            let area = ScrollArea::vertical().id_salt("licence").max_height(320.0);
            area.show(ui, |ui| ui.label(RichText::new(text).size(12.0)));
        }
        Some(Err(reason)) => {
            ui.colored_label(theme::BAD, reason);
        }
    }
    ui.add_space(12.0);
    answer(ui, "Accept", matches!(view.licence, Some(Ok(_))))
}

/// The buttons of a question. Returns what was chosen.
fn answer(ui: &mut Ui, yes: &str, is_ready: bool) -> Option<bool> {
    ui.horizontal(|ui| {
        let button = Button::new(RichText::new(yes).color(theme::BACKGROUND)).fill(theme::ACCENT);
        if ui.add_enabled(is_ready, button).clicked() {
            return Some(true);
        }
        ui.button("Not now").clicked().then_some(false)
    })
    .inner
}

/// A number of bytes, for people.
fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1e6;
    if megabytes >= 1000.0 {
        format!("{:.1} GB", megabytes / 1000.0)
    } else {
        format!("{megabytes:.0} MB")
    }
}

fn devices(ui: &mut Ui, state: &mut EditorState, view: &LabView) {
    let form = &mut state.lab;
    if view.profiles.is_empty() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Looking for virtual devices");
        });
        return;
    }
    ui.add_enabled_ui(!view.is_running, |ui| {
        for profile in &view.profiles {
            let mut chosen = form.profiles.contains(&profile.id);
            let checkbox = egui::Checkbox::new(&mut chosen, profile.name);
            let is_usable = profile.problem.is_none();
            let response = ui.add_enabled(is_usable, checkbox).on_hover_text(&profile.about);
            if response.changed() {
                form.profiles.retain(|&id| id != profile.id);
                if chosen {
                    form.profiles.push(profile.id);
                }
            }
            if let Some(problem) = &profile.problem {
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    let text = RichText::new(problem).size(11.0).color(theme::TEXT_WEAK);
                    ui.add(egui::Label::new(text).truncate()).on_hover_text(problem);
                });
            } else if let Some(setup) = &profile.setup {
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    let bytes = setup.downloads.iter().map(|d| d.1).sum();
                    let mut text = "Sets itself up the first time".to_owned();
                    if bytes > 0 {
                        text += &format!(": {}", size(bytes));
                    }
                    let names: Vec<_> = setup.downloads.iter().map(|d| d.0.as_str()).collect();
                    let mut hint = format!("Downloads {}", names.join(", "));
                    if setup.permission {
                        hint += ". Windows will ask for permission to turn on its hypervisor";
                    }
                    let text = RichText::new(text).size(11.0).color(theme::TEXT_WEAK);
                    ui.add(egui::Label::new(text).truncate()).on_hover_text(hint);
                });
            }
        }
        if view.installed > 0 {
            ui.add_space(8.0);
            let button = Button::new(format!("Remove tools ({})", size(view.installed))).small();
            let hint = "Deletes what was downloaded for virtual devices";
            if ui.add(button).on_hover_text(hint).clicked() {
                form.question = Some(Question::Remove);
            }
        }
    });
}

/// Stays in view above the list of devices.
fn controls(ui: &mut Ui, state: &mut EditorState, view: &LabView) {
    let form = &mut state.lab;
    if form.profiles.is_empty() && !form.has_gone_on && !view.go_on.is_empty() {
        form.profiles.clone_from(&view.go_on);
        form.has_gone_on = true;
    }
    if form.has_gone_on && !view.go_on.is_empty() && !view.is_running {
        ui.colored_label(theme::GOOD, "The computer has restarted. You can go on.");
    }
    ui.horizontal(|ui| {
        ui.label("Measure for");
        ui.add(DragValue::new(&mut form.seconds).range(5..=600).suffix(" s"));
    });
    ui.add_space(6.0);
    // In the order of the list, whatever was clicked first.
    let ids = view.profiles.iter().filter(|p| p.problem.is_none()).map(|p| p.id);
    let profiles: Vec<_> = ids.filter(|id| form.profiles.contains(id)).collect();
    let seconds = form.seconds;
    ui.horizontal(|ui| {
        if view.is_running {
            if ui.button("Cancel test").clicked() {
                state.actions.push(UiAction::CancelExport);
            }
            return;
        }
        let chosen = view.profiles.iter().filter(|p| profiles.contains(&p.id));
        let setups: Vec<_> = chosen.filter_map(|p| p.setup.as_ref()).collect();
        let mut downloads: Vec<_> = setups.iter().flat_map(|s| &s.downloads).collect();
        downloads.sort();
        downloads.dedup();
        let bytes = downloads.iter().map(|d| d.1).sum::<u64>();
        let text = match bytes {
            _ if setups.is_empty() => "Build & Test".to_owned(),
            0 => "Set up & Test".to_owned(),
            _ => format!("Set up & Test ({})", size(bytes)),
        };
        let text = RichText::new(text).color(theme::BACKGROUND);
        let button = Button::new(text).fill(theme::ACCENT);
        let is_ready = !profiles.is_empty() && !view.is_blocked;
        let response = ui.add_enabled(is_ready, button);
        let hint = if view.is_blocked { "An export is running" } else { "Choose a device first" };
        if response.on_disabled_hover_text(hint).clicked() {
            state.lab.shown = 0;
            if setups.iter().any(|s| s.licence) {
                state.lab.question = Some(Question::Licence { profiles, seconds });
                state.actions.push(UiAction::LoadLicence);
            } else {
                state.actions.push(UiAction::RunLab { profiles, seconds });
            }
        }
        if ui.button("Check again").on_hover_text("Look for tools again").clicked() {
            state.actions.push(UiAction::CheckLab);
        }
    });
    ui.add_space(6.0);
}

fn results(ui: &mut Ui, state: &mut EditorState, view: &LabView, cx: &UiContext<'_>) {
    if let Some(error) = &view.error {
        ui.colored_label(theme::BAD, error);
    }
    if view.runs.is_empty() {
        ui.weak("Choose devices and press Build & Test. The game plays by itself on each of them.");
        return;
    }
    let shown = &mut state.lab.shown;
    *shown = (*shown).min(view.runs.len() - 1);
    ui.horizontal_wrapped(|ui| {
        for (index, run) in view.runs.iter().enumerate() {
            let name = view.profiles.iter().find(|p| p.id == run.profile).map_or("", |p| p.name);
            ui.selectable_value(shown, index, name);
            badge(ui, run.phase);
            ui.add_space(8.0);
        }
    });
    if view.is_running {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak(&view.status);
        });
        if let Some((done, total)) = view.progress {
            let text = format!("{} of {}", size(done), size(total));
            let bar = ProgressBar::new(done as f32 / total.max(1) as f32).fill(theme::SELECTED);
            ui.add(bar.desired_width(300.0).desired_height(16.0).corner_radius(2).text(text));
        }
    }
    let run = &view.runs[*shown];
    let profile = view.profiles.iter().find(|p| p.id == run.profile);
    ui.add_space(4.0);
    let area = ScrollArea::vertical().id_salt("lab results").auto_shrink([false; 2]);
    area.show(ui, |ui| {
        for failure in &run.failures {
            ui.colored_label(theme::BAD, failure);
        }
        for note in &run.notes {
            ui.weak(note);
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(300.0);
                measurements(ui, run, profile, cx);
            });
            if let Some(texture) = &run.screenshot {
                let size = texture.resolution_vec2();
                let scale = (360.0 / size.x).min(220.0 / size.y);
                ui.image((texture.id(), size * scale)).on_hover_ui(|ui| {
                    let scale = (900.0 / size.x).min(1.0);
                    ui.image((texture.id(), size * scale));
                });
            }
        });
        egui::CollapsingHeader::new("Log").default_open(true).show(ui, |ui| {
            let area = ScrollArea::vertical().id_salt("lab log").stick_to_bottom(true);
            area.max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
                for line in &view.log {
                    ui.label(RichText::new(line).monospace().size(11.0).color(theme::TEXT_WEAK));
                }
            });
        });
    });
}

fn badge(ui: &mut Ui, phase: LabPhase) {
    let (text, color) = match phase {
        LabPhase::Waiting => ("waiting", theme::TEXT_WEAK),
        LabPhase::SettingUp => ("setting up", theme::TEXT),
        LabPhase::Building => ("building", theme::TEXT),
        LabPhase::Testing => ("testing", theme::TEXT),
        LabPhase::Passed => ("PASS", theme::GOOD),
        LabPhase::Slower => ("SLOWER", theme::ACCENT),
        LabPhase::Failed => ("FAIL", theme::BAD),
    };
    ui.label(RichText::new(text).size(11.0).strong().color(color));
}

fn measurements(ui: &mut Ui, run: &LabRun, profile: Option<&LabProfile>, cx: &UiContext<'_>) {
    let min_fps = profile.map_or(0.0, |p| p.min_fps);
    let fps = run.samples.iter().map(|s| s.fps);
    let latest = run.samples.last();
    let average = run.summary.map(|s| s.avg_fps).or(latest.map(|s| s.fps));
    let p99 = run.summary.map(|s| s.frame_ms_p99).or(latest.map(|s| s.frame_ms_p99));
    let text = |value: Option<f32>, unit: &str| {
        value.map_or("\u{2013}".to_owned(), |v| format!("{v:.1} {unit}"))
    };
    line(ui, &format!("Frames: {}", text(average, "FPS")), fps, Some(min_fps));
    Grid::new("lab memory").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
        let ram = run.summary.map(|s| s.ram_mb_peak).or(latest.map(|s| s.ram_mb));
        let vram = run.summary.map(|s| s.vram_mb_peak).or(latest.map(|s| s.vram_mb));
        let budget = cx.bus.render_settings().memory_budget as f32;
        for (name, used, limit) in [
            ("Memory", ram, profile.map_or(0.0, |p| p.max_ram_mb)),
            ("Graphics memory", vram, budget),
        ] {
            ui.label(name);
            let used = used.unwrap_or(0.0);
            let share = used / limit.max(1.0);
            let color = if share > 1.0 { theme::BAD } else { theme::SELECTED };
            let text = RichText::new(format!("{used:.0} of {limit:.0} MiB")).size(12.0);
            let bar = ProgressBar::new(share.min(1.0)).fill(color).corner_radius(2);
            ui.add(bar.desired_width(180.0).desired_height(16.0).text(text));
            ui.end_row();
        }
    });
    let times = run.samples.iter().map(|s| s.frame_ms_p99);
    line(ui, &format!("Slowest 1%: {}", text(p99, "ms")), times, None);
    if let Some(profile) = profile.filter(|p| p.history.len() > 1) {
        let latest = profile.history.last().copied();
        let title = format!("Earlier tests: {}", text(latest, "ms"));
        line(ui, &title, profile.history.iter().copied(), None);
    }
}

/// A small chart. Values below `limit` are bad.
fn line(ui: &mut Ui, title: &str, values: impl Iterator<Item = f32> + Clone, limit: Option<f32>) {
    ui.label(title);
    let (rect, _) = ui.allocate_exact_size(vec2(290.0, 34.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, theme::BACKGROUND);
    let count = values.clone().count();
    let highest = values.clone().chain(limit).fold(1.0f32, f32::max) * 1.1;
    let y = |value: f32| rect.bottom() - (value / highest).clamp(0.0, 1.0) * rect.height();
    if let Some(limit) = limit {
        painter.hline(rect.x_range(), y(limit), Stroke::new(1.0, theme::BORDER));
    }
    let step = rect.width() / (count.max(2) - 1) as f32;
    let points: Vec<_> =
        values.enumerate().map(|(i, v)| pos2(rect.left() + i as f32 * step, y(v))).collect();
    if points.len() > 1 {
        painter.add(Shape::line(points, Stroke::new(1.5, theme::ACCENT)));
    }
    let font = FontId::proportional(10.0);
    let top = rect.right_top() + vec2(-4.0, 2.0);
    painter.text(top, Align2::RIGHT_TOP, format!("{highest:.0}"), font, theme::TEXT_WEAK);
}
