//! Menus, mode switcher, play controls and the status bar.

use aether_core::{EngineCommand, EntityId};
use aether_interchange::Format;
use egui::{
    Align, Button, Key, KeyboardShortcut, Layout, Modifiers, ProgressBar, RichText, Ui, UiBuilder,
};

use crate::export_window::ExportState;
use crate::state::{EditorMode, EditorState, ModelExport, PendingStep, UiAction, UiContext};
use crate::{export_window, outliner, script_editor, studio, theme, viewport};
use aether_game::PlayState;

const CTRL: Modifiers = Modifiers::COMMAND;
const CTRL_SHIFT: Modifiers = Modifiers { shift: true, ..Modifiers::COMMAND };
const NEW: KeyboardShortcut = KeyboardShortcut::new(CTRL, Key::N);
const OPEN: KeyboardShortcut = KeyboardShortcut::new(CTRL, Key::O);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(CTRL, Key::S);
const SAVE_AS: KeyboardShortcut = KeyboardShortcut::new(CTRL_SHIFT, Key::S);
const UNDO: KeyboardShortcut = KeyboardShortcut::new(CTRL, Key::Z);
const REDO: KeyboardShortcut = KeyboardShortcut::new(CTRL_SHIFT, Key::Z);
const REDO_ALTERNATIVE: KeyboardShortcut = KeyboardShortcut::new(CTRL, Key::Y);
const DUPLICATE: KeyboardShortcut = KeyboardShortcut::new(CTRL, Key::D);
const DELETE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::Delete);
const FOCUS: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F);

pub fn shortcuts(ctx: &egui::Context, state: &mut EditorState, cx: &UiContext<'_>) {
    if state.confirm.is_some() || state.show_export {
        return;
    }
    let pressed = |shortcut| ctx.input_mut(|i| i.consume_shortcut(&shortcut));
    // Shortcuts with Shift come first: the plain ones would match them too.
    for (shortcut, action) in [
        (SAVE_AS, UiAction::SaveAs),
        (SAVE, UiAction::Save),
        (OPEN, UiAction::Request(PendingStep::OpenScene)),
        (NEW, UiAction::Request(PendingStep::NewScene)),
    ] {
        if pressed(shortcut) {
            state.actions.push(action);
        }
    }
    // While text is edited or the camera flies, the remaining keys mean something else.
    if ctx.egui_wants_keyboard_input() || state.flying || state.gizmo.is_dragging() {
        return;
    }
    if state.game_keys || script_editor::shortcuts(ctx, state, cx) {
        return;
    }
    if state.mode == EditorMode::Studio && studio::shortcuts(ctx, state, cx) {
        return;
    }
    if pressed(REDO) || pressed(REDO_ALTERNATIVE) {
        state.command(EngineCommand::Redo);
    }
    if pressed(UNDO) {
        state.command(EngineCommand::Undo);
    }
    if pressed(DUPLICATE) {
        state.duplicate_selection(cx.bus);
    }
    if pressed(DELETE) {
        state.delete_selection();
    }
    if pressed(FOCUS) {
        state.focus_selection(cx.bus);
    }
    // The studio uses these keys for its own tools.
    if state.mode == EditorMode::Studio {
        return;
    }
    use crate::gizmo::{GizmoSpace, GizmoTool};
    for (key, tool) in [
        (Key::Q, GizmoTool::Select),
        (Key::W, GizmoTool::Translate),
        (Key::E, GizmoTool::Rotate),
        (Key::R, GizmoTool::Scale),
    ] {
        if pressed(KeyboardShortcut::new(Modifiers::NONE, key)) {
            state.tool = tool;
        }
    }
    if pressed(KeyboardShortcut::new(Modifiers::NONE, Key::X)) {
        state.space = match state.space {
            GizmoSpace::World => GizmoSpace::Local,
            GizmoSpace::Local => GizmoSpace::World,
        };
    }
}

fn item(ui: &mut Ui, text: impl Into<String>, shortcut: KeyboardShortcut, enabled: bool) -> bool {
    let keys = ui.ctx().format_shortcut(&shortcut);
    ui.add_enabled(enabled, Button::new(text.into()).shortcut_text(keys)).clicked()
}

/// Returns true if the panel layout should be reset.
pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) -> bool {
    let mut reset_layout = false;
    let mut bar = ui.available_rect_before_wrap();
    // The panel fits its content, so the content must not fill the panel.
    bar.set_height(28.0);
    egui::MenuBar::new().ui(ui, |ui| {
        ui.label(RichText::new("Aether").strong().size(15.0).color(theme::ACCENT));
        ui.add_space(6.0);
        ui.menu_button("File", |ui| file_menu(ui, state, cx));
        ui.menu_button("Edit", |ui| edit_menu(ui, state, cx));
        ui.menu_button("Add", |ui| outliner::add_menu(ui, state));
        ui.menu_button("View", |ui| {
            viewport::view_options(ui, state, cx.bus);
            ui.separator();
            reset_layout = ui.button("Reset panel layout").clicked();
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| mcp_status(ui, state, cx));
    });

    // Centred independently of the menus on either side.
    let center = egui::Rect::from_center_size(bar.center(), egui::vec2(450.0, bar.height()));
    if center.left() > bar.left() + 270.0 {
        let builder =
            UiBuilder::new().max_rect(center).layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(builder, |ui| mode_and_play(ui, state, cx));
    } else {
        ui.horizontal(|ui| mode_and_play(ui, state, cx));
    }
    reset_layout
}

fn file_menu(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    for (text, shortcut, action) in [
        ("New scene", NEW, UiAction::Request(PendingStep::NewScene)),
        ("Open\u{2026}", OPEN, UiAction::Request(PendingStep::OpenScene)),
        ("Save", SAVE, UiAction::Save),
        ("Save as\u{2026}", SAVE_AS, UiAction::SaveAs),
    ] {
        if item(ui, text, shortcut, true) {
            state.actions.push(action);
        }
    }
    ui.separator();
    if ui.button("Import 3D file\u{2026}").clicked() {
        state.actions.push(UiAction::ImportModel);
    }
    if ui.button("Import Gaussian splats (.ply, .splat)\u{2026}").clicked() {
        state.actions.push(UiAction::ImportSplats);
    }
    if cx.blender.available && ui.button("Import and keep linked\u{2026}").clicked() {
        state.actions.push(UiAction::LinkFile);
    }
    if ui.button("Blender link\u{2026}").clicked() {
        state.show_blender = true;
    }
    ui.menu_button("Export scene as", |ui| export_formats(ui, state, None));
    let selected = state.selection;
    ui.add_enabled_ui(selected.is_some(), |ui| {
        ui.menu_button("Export selection as", |ui| export_formats(ui, state, selected));
    });
    ui.separator();
    if ui.button("Export project\u{2026}").clicked() {
        export_window::open(state, cx);
    }
    if cfg!(not(target_arch = "wasm32")) {
        ui.separator();
        if ui.button("Quit").clicked() {
            state.actions.push(UiAction::Request(PendingStep::Quit));
        }
    }
}

fn export_formats(ui: &mut Ui, state: &mut EditorState, root: Option<EntityId>) {
    for format in Format::ALL.into_iter().filter(|f| f.can_export()) {
        let text = format!("{} (.{})\u{2026}", format.name(), format.extensions()[0]);
        if ui.button(text).clicked() {
            state.actions.push(UiAction::ExportModel { root, format, for_unreal: false });
        }
    }
    // Browsers can only save one file.
    if cfg!(not(target_arch = "wasm32")) {
        ui.separator();
        let tip = "A .glb file, and notes beside it with which the connector keeps what you changed \
                   in Unreal";
        if ui.button("For the Unreal connector (.glb)\u{2026}").on_hover_text(tip).clicked() {
            let (format, for_unreal) = (Format::Glb, true);
            state.actions.push(UiAction::ExportModel { root, format, for_unreal });
        }
    }
}

fn edit_menu(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let labelled = |verb: &str, label: Option<String>| match label {
        Some(label) => (format!("{verb}: {label}"), true),
        None => (verb.to_owned(), false),
    };
    let (text, enabled) = labelled("Undo", cx.bus.undo_label());
    if item(ui, text, UNDO, enabled) {
        state.command(EngineCommand::Undo);
    }
    let (text, enabled) = labelled("Redo", cx.bus.redo_label());
    if item(ui, text, REDO, enabled) {
        state.command(EngineCommand::Redo);
    }
    ui.separator();
    let selected = state.selection.is_some();
    if item(ui, "Duplicate", DUPLICATE, selected) {
        state.duplicate_selection(cx.bus);
    }
    if item(ui, "Delete", DELETE, selected) {
        state.delete_selection();
    }
    if item(ui, if selected { "Focus selection" } else { "Focus scene" }, FOCUS, true) {
        state.focus_selection(cx.bus);
    }
}

fn mode_and_play(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    egui::Frame::new().fill(theme::BACKGROUND).corner_radius(6).inner_margin(2).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for mode in EditorMode::ALL {
            ui.selectable_value(&mut state.mode, mode, mode.name());
        }
    });
    ui.add_space(12.0);
    let (icon, text, next, hint) = match cx.play {
        PlayState::Playing => (Icon::Pause, "Pause", PlayState::Paused, "Pause the clock"),
        PlayState::Paused => (Icon::Play, "Resume", PlayState::Playing, "Continue playing"),
        PlayState::Stopped => (
            Icon::Play,
            "Play",
            PlayState::Playing,
            "Start the clock. Changes made while playing are undone when you stop",
        ),
    };
    if icon_button(ui, icon, text, theme::GOOD).on_hover_text(hint).clicked() {
        state.actions.push(UiAction::SetPlay(next));
    }
    if cx.play != PlayState::Playing
        && icon_button(ui, Icon::Step, "Step", theme::TEXT)
            .on_hover_text("Go on by one tick, a 60th of a second")
            .clicked()
    {
        state.actions.push(UiAction::Step(1));
    }
    if cx.play != PlayState::Stopped
        && icon_button(ui, Icon::Stop, "Stop", theme::BAD)
            .on_hover_text("Stop and restore the scene")
            .clicked()
    {
        state.actions.push(UiAction::SetPlay(PlayState::Stopped));
    }
}

#[derive(Clone, Copy)]
enum Icon {
    Play,
    Pause,
    Step,
    Stop,
}

/// A button with a painted icon: the bundled fonts lack these symbols.
fn icon_button(ui: &mut Ui, icon: Icon, text: &str, color: egui::Color32) -> egui::Response {
    use egui::{Rect, Shape, Stroke, vec2};
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 10.0;
        // Leading no-break spaces leave room for the icon.
        let label = RichText::new(format!("\u{a0}\u{a0}\u{a0}\u{a0}{text}")).color(color);
        let button = ui.add(Button::new(label));
        let c = button.rect.left_center() + vec2(14.0, 0.0);
        let bar = |x: f32, width: f32| Rect::from_center_size(c + vec2(x, 0.0), vec2(width, 9.0));
        match icon {
            Icon::Play => {
                let points = vec![c + vec2(-3.5, -5.0), c + vec2(5.0, 0.0), c + vec2(-3.5, 5.0)];
                ui.painter().add(Shape::convex_polygon(points, color, Stroke::NONE));
            }
            Icon::Pause => {
                ui.painter().rect_filled(bar(-2.5, 3.0), 0.5, color);
                ui.painter().rect_filled(bar(2.5, 3.0), 0.5, color);
            }
            Icon::Step => {
                let points = [(-4.0, -4.5), (2.0, 0.0), (-4.0, 4.5)];
                let points = points.map(|(x, y)| c + vec2(x, y)).to_vec();
                ui.painter().add(Shape::convex_polygon(points, color, Stroke::NONE));
                ui.painter().rect_filled(bar(3.5, 2.0), 0.5, color);
            }
            Icon::Stop => {
                ui.painter().rect_filled(bar(0.0, 9.0), 1.0, color);
            }
        }
        button
    })
    .inner
}

fn mcp_status(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let on = cx.mcp.stdio || cx.mcp.http_url.is_some();
    let (text, color) = if on { ("MCP on", theme::GOOD) } else { ("MCP off", theme::TEXT_WEAK) };
    let label = ui
        .add(Button::new(RichText::new(text).color(color)).frame(false))
        .on_hover_text("Open the agent workspace");
    if label.clicked() {
        state.mode = EditorMode::AgentFirst;
    }
}

/// How far an export for another program is, and a way to stop it.
fn model_export(ui: &mut Ui, state: &mut EditorState, export: ModelExport<'_>) {
    let more = match export.waiting {
        0 => String::new(),
        count => format!(" ({count} more)"),
    };
    if export.stopping {
        ui.label(format!("Cancelling export of {}\u{2026}{more}", export.name));
        return;
    }
    ui.label(format!("Exporting {}\u{2026}{more}", export.name));
    // Others are over at once.
    if export.share > 0.0 {
        let text = format!("{:.0}%", export.share * 100.0);
        let bar = ProgressBar::new(export.share).fill(theme::SELECTED).corner_radius(2);
        ui.add(bar.desired_width(120.0).desired_height(14.0).text(text))
            .on_hover_text("Soft bodies are simulated, so that they can be played elsewhere");
        if ui.small_button("Cancel").clicked() {
            state.actions.push(UiAction::CancelModelExport);
        }
    }
}

pub fn status_bar(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    ui.horizontal(|ui| {
        let marker = if cx.bus.is_dirty() { " (unsaved changes)" } else { "" };
        ui.label(format!("{}{marker}", cx.file_name));
        ui.separator();
        let name = state.selection.and_then(|id| cx.bus.scene().name(id));
        ui.weak(match name {
            Some(name) => format!("{} selected", &*name),
            None => format!("{} entities", cx.bus.scene().len()),
        });
        // The export window may be closed while a game is built.
        if let Some(ExportState::Running { target, .. }) = cx.export.map(|e| &e.state) {
            ui.separator();
            if ui.link(format!("Exporting for {target}\u{2026}")).clicked() {
                state.show_export = true;
            }
        }
        if let Some(export) = cx.model_export {
            ui.separator();
            model_export(ui, state, export);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !cx.adapter.is_empty() {
                ui.weak(cx.adapter);
                ui.separator();
            }
            if ui.available_width() > 420.0 {
                ui.weak("Right-drag + WASD fly \u{b7} Middle or Alt-drag orbit \u{b7} Scroll zoom");
            }
        });
    });
}
