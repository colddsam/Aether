//! Dockable panels, one arrangement per mode, and the unsaved-changes prompt.

use egui::{CentralPanel, Frame, Margin, Modal, Panel, RichText, Ui};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};

use crate::state::{EditorMode, EditorState, PendingStep, UiAction, UiContext};
use crate::studio::{StudioMode, nodes, shelf, uv_editor};
use crate::{
    assets, console, export_window, inspector, lab_panel, outliner, profiler, script_editor, theme,
    top_bar, viewport,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tab {
    Viewport,
    Outliner,
    Inspector,
    Assets,
    Console,
    AgentActivity,
    ShaderNodes,
    UvEditor,
    Renderer,
    Script,
    Lab,
}

impl Tab {
    const fn title(self) -> &'static str {
        match self {
            Self::Viewport => "Viewport",
            Self::Outliner => "Outliner",
            Self::Inspector => "Inspector",
            Self::Assets => "Assets",
            Self::Console => "Console",
            Self::AgentActivity => "Agent activity",
            Self::ShaderNodes => "Shader nodes",
            Self::UvEditor => "UV editor",
            Self::Renderer => "Renderer",
            Self::Script => "Script",
            Self::Lab => "Device & VM Lab",
        }
    }
}

fn manual_layout() -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let tree = dock.main_surface_mut();
    let [center, _] =
        tree.split_right(NodeIndex::root(), 0.77, vec![Tab::Inspector, Tab::Renderer]);
    let [center, _] = tree.split_left(center, 0.22, vec![Tab::Outliner]);
    tree.split_below(
        center,
        0.7,
        vec![Tab::Assets, Tab::Console, Tab::Script, Tab::AgentActivity, Tab::Lab],
    );
    dock
}

fn agent_layout() -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let tree = dock.main_surface_mut();
    let [center, side] = tree.split_right(NodeIndex::root(), 0.66, vec![Tab::AgentActivity]);
    tree.split_below(side, 0.55, vec![Tab::Outliner, Tab::Inspector, Tab::Renderer]);
    tree.split_below(center, 0.76, vec![Tab::Console, Tab::Assets, Tab::Script, Tab::Lab]);
    dock
}

fn studio_layout() -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let tree = dock.main_surface_mut();
    let [center, side] =
        tree.split_right(NodeIndex::root(), 0.78, vec![Tab::Inspector, Tab::Renderer]);
    tree.split_below(side, 0.62, vec![Tab::Outliner]);
    tree.split_below(
        center,
        0.62,
        vec![Tab::ShaderNodes, Tab::UvEditor, Tab::Script, Tab::Console],
    );
    dock
}

struct Viewer<'a> {
    state: &'a mut EditorState,
    cx: &'a UiContext<'a>,
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::unique(*tab)
    }
    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        tab.title().into()
    }
    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        match tab {
            Tab::Viewport => viewport::show(ui, self.state, self.cx),
            Tab::Outliner => outliner::show(ui, self.state, self.cx),
            Tab::Inspector => inspector::show(ui, self.state, self.cx),
            Tab::Assets => assets::show(ui, self.state, self.cx),
            Tab::Console => console::show(ui, self.state, self.cx),
            Tab::AgentActivity => console::agent_activity(ui, self.state, self.cx),
            Tab::ShaderNodes => nodes::show(ui, self.state, self.cx),
            Tab::UvEditor => uv_editor::show(ui, self.state, self.cx),
            Tab::Renderer => profiler::show(ui, self.state, self.cx),
            Tab::Script => script_editor::show(ui, self.state, self.cx),
            Tab::Lab => lab_panel::show(ui, self.state, self.cx),
        }
    }
    fn is_closeable(&self, _: &Tab) -> bool {
        false
    }
    fn scroll_bars(&self, _: &Tab) -> [bool; 2] {
        // Panels scroll their own content.
        [false, false]
    }
    fn tab_style_override(
        &self,
        tab: &Tab,
        global: &egui_dock::TabStyle,
    ) -> Option<egui_dock::TabStyle> {
        (*tab == Tab::Viewport).then(|| {
            let mut style = global.clone();
            style.tab_body.inner_margin = Margin::ZERO;
            style
        })
    }
}

/// The whole editor window.
pub struct EditorUi {
    manual: DockState<Tab>,
    agent: DockState<Tab>,
    studio: DockState<Tab>,
    /// To bring the UV editor to the front when UV mode starts.
    last_mode: StudioMode,
}

impl Default for EditorUi {
    fn default() -> Self {
        Self {
            manual: manual_layout(),
            agent: agent_layout(),
            studio: studio_layout(),
            last_mode: StudioMode::default(),
        }
    }
}

impl EditorUi {
    /// Shows the interface and queues what the user did in `state.actions`.
    pub fn show(&mut self, ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
        let ctx = ui.ctx().clone();
        state.begin_frame(&ctx);
        state.selection = state.selection.filter(|&id| cx.bus.scene().contains(id));
        state.begin_studio_frame(&ctx, cx.bus);
        script_editor::finish_before_saving(&ctx, state);
        top_bar::shortcuts(&ctx, state, cx);

        let bar = Frame::new().fill(theme::PANEL).inner_margin(Margin::symmetric(8, 4));
        let reset = Panel::top("top bar")
            .frame(bar)
            .show_separator_line(false)
            .show(ui, |ui| top_bar::show(ui, state, cx))
            .inner;
        Panel::bottom("status bar")
            .frame(bar.inner_margin(Margin::symmetric(8, 2)))
            .show_separator_line(false)
            .show(ui, |ui| top_bar::status_bar(ui, state, cx));
        if reset {
            *self = Self::default();
        }

        if state.mode == EditorMode::Studio {
            let mode = state.studio_mode();
            if mode == StudioMode::Uv
                && self.last_mode != mode
                && let Some(tab) = self.studio.find_tab(&Tab::UvEditor)
            {
                // Fails only if the tab vanished since it was found.
                let _ = self.studio.set_active_tab(tab);
            }
            self.last_mode = mode;
            Panel::left("tool shelf")
                .exact_size(212.0)
                .resizable(false)
                .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::same(8)))
                .show(ui, |ui| shelf::show(ui, state, cx));
        }
        let (id, dock) = match state.mode {
            EditorMode::Manual => ("manual", &mut self.manual),
            EditorMode::Studio => ("studio", &mut self.studio),
            EditorMode::AgentFirst => ("agent", &mut self.agent),
        };
        if std::mem::take(&mut state.show_script)
            && let Some(tab) = dock.find_tab(&Tab::Script)
        {
            // Fails only if the tab vanished since it was found.
            let _ = dock.set_active_tab(tab);
        }
        CentralPanel::no_frame().show(ui, |ui| {
            let style = theme::dock(ui.style());
            DockArea::new(dock)
                .id(egui::Id::unique(id))
                .style(style)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut Viewer { state, cx });
        });
        export_window::show(&ctx, state, cx);
        crate::blender_section::window(&ctx, state, cx);
        confirm(&ctx, state, cx);
    }
}

fn confirm(ctx: &egui::Context, state: &mut EditorState, cx: &UiContext<'_>) {
    let Some(step) = state.confirm else { return };
    let modal = Modal::new(egui::Id::unique("unsaved changes")).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.label(
            RichText::new(format!("Save changes to {}?", cx.file_name))
                .size(17.0)
                .color(theme::TEXT_STRONG),
        );
        ui.add_space(4.0);
        ui.label("If you don't save, your latest changes are lost.");
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let save = egui::Button::new(RichText::new("Save").color(theme::BACKGROUND))
                .fill(theme::ACCENT);
            let mut answer = None;
            if ui.add(save).clicked() {
                answer = Some(UiAction::SaveThen(step));
            }
            let discard = match step {
                PendingStep::Quit => "Quit without saving",
                PendingStep::NewScene | PendingStep::OpenScene => "Don't save",
            };
            if ui.button(discard).clicked() {
                answer = Some(UiAction::DiscardThen(step));
            }
            let cancel = ui.button("Cancel").clicked();
            if cancel || answer.is_some() {
                state.confirm = None;
            }
            state.actions.extend(answer);
        });
    });
    if modal.should_close() {
        state.confirm = None;
    }
}
