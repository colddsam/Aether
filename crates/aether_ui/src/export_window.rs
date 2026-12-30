//! The window that exports the scene as a game. The application builds it in the background and
//! tells how it is going through [`ExportView`].

use std::collections::VecDeque;

use egui::{Button, Grid, Modal, RichText, ScrollArea, TextEdit, Ui};

use crate::state::{EditorState, UiAction, UiContext};
use crate::theme;

/// A platform that games can be exported to.
#[derive(Clone, Debug, Default)]
pub struct ExportTarget {
    pub id: &'static str,
    pub name: &'static str,
    /// What the export consists of.
    pub result: &'static str,
    /// Missing tools with the commands that install them.
    pub missing: Vec<(String, String)>,
    /// Why this computer can never do it.
    pub obstacle: Option<String>,
    /// The player came with the editor, so nothing has to be compiled.
    pub has_player: bool,
}

impl ExportTarget {
    pub fn is_ready(&self) -> bool {
        self.obstacle.is_none() && self.missing.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ExportState {
    #[default]
    Idle,
    Running {
        /// Name of the platform.
        target: &'static str,
        seconds: f32,
    },
    Done {
        artifact: String,
        bytes: u64,
    },
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct ExportView {
    /// Empty until the tools were looked for.
    pub targets: Vec<ExportTarget>,
    pub state: ExportState,
    /// The latest messages of the build.
    pub log: VecDeque<String>,
}

impl ExportView {
    const LINES: usize = 200;

    pub fn say(&mut self, line: String) {
        if self.log.len() == Self::LINES {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, ExportState::Running { .. })
    }
}

/// What the user entered.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportForm {
    pub target: &'static str,
    pub title: String,
    pub version: String,
    /// Empty to derive it from the title.
    pub app_id: String,
    pub release: bool,
    pub telemetry: bool,
}

/// Opens the window, with what was entered the last time.
pub(crate) fn open(state: &mut EditorState, cx: &UiContext<'_>) {
    let title = cx.file_name.trim_end_matches(".aether");
    let form = state.export.get_or_insert_with(|| ExportForm {
        target: "",
        title: String::new(),
        version: "1.0".to_owned(),
        app_id: String::new(),
        release: true,
        telemetry: false,
    });
    if state.export_title_of != title {
        form.title = title.to_owned();
        state.export_title_of = title.to_owned();
    }
    state.show_export = true;
    state.actions.push(UiAction::CheckExportTools);
}

pub(crate) fn show(ctx: &egui::Context, state: &mut EditorState, cx: &UiContext<'_>) {
    if !state.show_export {
        return;
    }
    let Some(mut form) = state.export.take() else { return };
    let modal = Modal::new(egui::Id::unique("export project")).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.label(RichText::new("Export project").size(17.0).color(theme::TEXT_STRONG));
        ui.add_space(8.0);
        let Some(view) = cx.export else {
            ui.label(
                "Exports need the desktop editor. A browser cannot write the files of a game.",
            );
            ui.add_space(12.0);
            return ui.button("Close").clicked();
        };
        ui.add_enabled_ui(!view.is_running(), |ui| settings(ui, &mut form, view));
        progress(ui, view);
        ui.add_space(12.0);
        buttons(ui, state, &form, view)
    });
    if modal.should_close() || modal.inner {
        state.show_export = false;
    }
    state.export = Some(form);
}

fn settings(ui: &mut Ui, form: &mut ExportForm, view: &ExportView) {
    if view.targets.is_empty() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Looking for the build tools");
        });
        return;
    }
    if form.target.is_empty() {
        form.target = view.targets.iter().find(|t| t.is_ready()).unwrap_or(&view.targets[0]).id;
    }
    Grid::new("platforms").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        for target in &view.targets {
            ui.radio_value(&mut form.target, target.id, target.name);
            if target.is_ready() {
                ui.weak(target.result);
            } else if target.obstacle.is_some() {
                ui.colored_label(theme::TEXT_WEAK, "Not possible on this computer");
            } else {
                ui.colored_label(theme::ACCENT, "Tools are missing");
            }
            ui.end_row();
        }
    });
    ui.add_space(8.0);
    if let Some(target) = view.targets.iter().find(|t| t.id == form.target) {
        if let Some(obstacle) = &target.obstacle {
            ui.label(obstacle);
            ui.add_space(8.0);
        } else if !target.missing.is_empty() {
            ui.label("Run these commands in a terminal, then check again:");
            for (name, command) in &target.missing {
                ui.horizontal(|ui| {
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(command.clone());
                    }
                    let text = RichText::new(command).monospace().color(theme::TEXT_STRONG);
                    ui.add(egui::Label::new(text).truncate()).on_hover_text(name);
                });
            }
            ui.add_space(8.0);
        }
    }
    Grid::new("settings").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
        ui.label("Title");
        ui.add(TextEdit::singleline(&mut form.title).desired_width(260.0));
        ui.end_row();
        ui.label("Version");
        ui.add(TextEdit::singleline(&mut form.version).desired_width(80.0));
        ui.end_row();
        if matches!(form.target, "android-apk" | "android-aab" | "ios-project" | "macos-universal")
        {
            ui.label("App ID");
            let field = TextEdit::singleline(&mut form.app_id).hint_text("com.example.game");
            ui.add(field.desired_width(260.0))
                .on_hover_text("Tells apps apart. Leave it empty to derive it from the title");
            ui.end_row();
        }
    });
    ui.add_space(4.0);
    if !view.targets.iter().any(|t| t.id == form.target && t.has_player) {
        ui.checkbox(&mut form.release, "Optimise for players")
            .on_hover_text("Runs much faster and is smaller, but takes longer to build");
    }
    ui.checkbox(&mut form.telemetry, "Report performance")
        .on_hover_text("The game prints frame times, memory and errors. Leave it off for players");
}

fn progress(ui: &mut Ui, view: &ExportView) {
    if view.state == ExportState::Idle {
        return;
    }
    ui.add_space(8.0);
    ui.separator();
    match &view.state {
        ExportState::Idle => {}
        ExportState::Running { target, seconds } => {
            ui.horizontal(|ui| {
                ui.spinner();
                let seconds = *seconds as u32;
                ui.label(format!("Exporting for {target}, {}:{:02}", seconds / 60, seconds % 60));
            });
            if view.targets.iter().any(|t| t.name == *target && t.has_player) {
                ui.weak("You can close this window.");
            } else {
                ui.weak("The first export of a platform takes minutes. You can close this window.");
            }
        }
        ExportState::Done { artifact, bytes } => {
            let size = *bytes as f64 / f64::from(1 << 20);
            ui.colored_label(theme::GOOD, format!("Exported ({size:.1} MiB)"));
            ui.horizontal(|ui| {
                if ui.small_button("Copy path").clicked() {
                    ui.ctx().copy_text(artifact.clone());
                }
                ui.add(egui::Label::new(artifact).truncate()).on_hover_text(artifact);
            });
        }
        ExportState::Failed(reason) => {
            ScrollArea::vertical().id_salt("reason").max_height(150.0).show(ui, |ui| {
                ui.colored_label(theme::BAD, reason);
            });
        }
    }
    if view.is_running() {
        ui.add_space(4.0);
        let area = ScrollArea::vertical().id_salt("export log").stick_to_bottom(true);
        area.max_height(130.0).auto_shrink([false, true]).show(ui, |ui| {
            for line in &view.log {
                ui.label(RichText::new(line).monospace().size(11.0).color(theme::TEXT_WEAK));
            }
        });
    }
}

/// Returns true if the window should close.
fn buttons(ui: &mut Ui, state: &mut EditorState, form: &ExportForm, view: &ExportView) -> bool {
    ui.horizontal(|ui| {
        if view.is_running() {
            if ui.button("Cancel export").clicked() {
                state.actions.push(UiAction::CancelExport);
            }
        } else {
            let is_ready = view.targets.iter().any(|t| t.id == form.target && t.is_ready());
            let text = RichText::new("Export").color(theme::BACKGROUND);
            if ui.add_enabled(is_ready, Button::new(text).fill(theme::ACCENT)).clicked() {
                state.actions.push(UiAction::Export(Box::new(form.clone())));
            }
            if !view.targets.is_empty() && ui.button("Check tools again").clicked() {
                state.actions.push(UiAction::CheckExportTools);
            }
        }
        ui.button("Close").clicked()
    })
    .inner
}
