//! The script panel: a code editor, or a canvas for scripts made as graphs.

use std::sync::Arc;

use aether_core::dcc::NodeId;
use aether_core::dcc::material_graph::SocketId;
use aether_core::logic_graph::{LogicEdit, LogicGraph, LogicKind, LogicNode};
use aether_core::{EngineCommand, EntityId, ScriptId, ScriptSource};
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, Color32, ComboBox, FontId, Frame, Key, Margin, Rect, ScrollArea, Shape, TextBuffer,
    TextEdit, Ui, pos2,
};

use crate::logic_nodes::Logic;
use crate::node_canvas::{NodeCanvas, centered, tools};
use crate::script_section;
use crate::state::{EditorState, UiAction, UiContext};
use crate::theme;

/// Seconds without typing after which a change counts.
const PAUSE: f64 = 0.4;
const FONT: FontId = FontId::monospace(13.0);
/// Room for the line numbers.
const GUTTER: i8 = 44;

#[derive(Default)]
pub(crate) struct ScriptEditor {
    shown: Option<ScriptId>,
    /// The entity that was selected last, to follow the selection only when it changes.
    followed: Option<EntityId>,
    text: String,
    /// The source that `text` started from.
    base: Arc<str>,
    /// When the text was changed last, until the change is passed on.
    changed: Option<f64>,
    canvas: NodeCanvas,
    /// Shows what a graph turns into.
    show_code: bool,
}

/// A graph to start from.
pub(crate) fn first_graph() -> LogicGraph {
    let mut graph = LogicGraph::default();
    let mut add = |id: u32, kind: LogicKind, x: f32| {
        let node = LogicNode { position: [x, 40.0], ..LogicNode::new(kind) };
        // These nodes and links are always valid.
        let _ = graph.apply(&LogicEdit::AddNode { id: Some(NodeId(id)), node });
    };
    add(1, LogicKind::OnStart, 0.0);
    add(2, LogicKind::Log, 260.0);
    let link = LogicEdit::Connect {
        from: SocketId::new(NodeId(1), "next"),
        to: SocketId::new(NodeId(2), "flow"),
    };
    let _ = graph.apply(&link);
    graph
}

pub(crate) fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let mut editor = std::mem::take(&mut state.script);
    editor.show(ui, state, cx);
    state.script = editor;
}

/// Passes on text that was typed just now, for example before the scene is saved.
pub(crate) fn finish(state: &mut EditorState) {
    let mut editor = std::mem::take(&mut state.script);
    editor.finish(state);
    state.script = editor;
}

/// Keys that act on the graph while the pointer is over it. Returns true if it is.
pub(crate) fn shortcuts(ctx: &egui::Context, state: &mut EditorState, cx: &UiContext<'_>) -> bool {
    let scene = cx.bus.scene();
    let Some(id) = state.script.shown else { return false };
    let source = scene.script_asset(id).map(|s| &s.source);
    let Some(ScriptSource::Graph { graph }) = source else { return false };
    let graph = Logic { id, graph, scene };
    state.script.canvas.shortcuts(ctx, &graph, &mut state.actions)
}

impl ScriptEditor {
    fn finish(&mut self, state: &mut EditorState) {
        if self.changed.take().is_none() {
            return;
        }
        let Some(id) = self.shown else { return };
        self.base = self.text.as_str().into();
        let source = ScriptSource::code(self.base.clone());
        state.command(EngineCommand::SetScriptSource { id, source });
    }

    fn open(&mut self, state: &mut EditorState, id: Option<ScriptId>) {
        self.finish(state);
        let followed = self.followed;
        *self = Self { shown: id, followed, ..Self::default() };
    }

    fn show(&mut self, ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
        self.canvas.leave();
        let scene = cx.bus.scene();
        if self.followed != state.selection {
            self.followed = state.selection;
            if let Some(id) = state.selection.and_then(|e| scene.script(e))
                && self.shown != Some(id)
            {
                self.open(state, Some(id));
            }
        }
        if state.open_script.is_some() {
            let id = state.open_script.take();
            if id != self.shown {
                self.open(state, id);
            }
        }
        if self.shown.is_some_and(|id| scene.script_asset(id).is_none()) {
            // Its text has nowhere to go.
            self.changed = None;
            self.open(state, None);
        }
        if self.shown.is_none()
            && let Some(id) = state.selection.and_then(|e| scene.script(e))
        {
            self.open(state, Some(id));
        }
        let Some((id, asset)) = self.shown.and_then(|id| Some((id, scene.script_asset(id)?)))
        else {
            self.nothing(ui, state, cx);
            return;
        };

        ui.horizontal(|ui| {
            let mut chosen = id;
            ComboBox::from_id_salt("open script").selected_text(&asset.name).show_ui(ui, |ui| {
                for (other, asset) in scene.scripts() {
                    ui.selectable_value(&mut chosen, other, &asset.name);
                }
            });
            if chosen != id {
                state.open_script = Some(chosen);
            }
            if let ScriptSource::Graph { graph } = &asset.source {
                ui.selectable_value(&mut self.show_code, false, "Graph");
                ui.selectable_value(&mut self.show_code, true, "Code");
                if self.show_code {
                    let code = cx.scripts.status(id).and_then(|s| s.generated.clone());
                    let hint = "Go on with this code instead of the graph";
                    if let Some(code) = code
                        && ui.button("Turn into a script").on_hover_text(hint).clicked()
                    {
                        let source = ScriptSource::code(code);
                        state.command(EngineCommand::SetScriptSource { id, source });
                    }
                } else {
                    tools(ui, &mut self.canvas, state, &Logic { id, graph, scene });
                }
            }
            if self.changed.is_some() {
                ui.weak("Typing\u{2026}");
            } else if let Some(message) = self.canvas.message() {
                ui.colored_label(theme::BAD, message);
            } else {
                script_section::status(ui, cx, id);
            }
        });
        let status = cx.scripts.status(id);
        let error = status.and_then(|s| s.compile_error.as_ref().or(s.runtime_error.as_ref()));
        let line = error.and_then(|e| e.line).filter(|_| self.changed.is_none());
        match &asset.source {
            ScriptSource::Graph { graph } if !self.show_code => {
                self.canvas.show(ui, state, &Logic { id, graph, scene });
            }
            ScriptSource::Graph { .. } => {
                let code = status.and_then(|s| s.generated.clone());
                let mut code = code.as_deref().unwrap_or("// The graph has an error.");
                code_field(ui, id, &mut code, line);
            }
            ScriptSource::Code { code } => {
                if self.changed.is_none() && *self.base != **code {
                    self.base = code.clone();
                    self.text = code.to_string();
                } else if self.changed.is_none() && self.text.is_empty() {
                    self.text = code.to_string();
                }
                let response = code_field(ui, id, &mut self.text, line);
                let now = ui.input(|i| i.time);
                if response.changed() {
                    self.changed = Some(now);
                }
                if let Some(at) = self.changed {
                    if response.lost_focus() || now - at >= PAUSE {
                        self.finish(state);
                    } else {
                        let wait = std::time::Duration::from_secs_f64(PAUSE - (now - at));
                        ui.ctx().request_repaint_after(wait);
                    }
                }
            }
        }
    }

    fn nothing(&mut self, ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
        let scene = cx.bus.scene();
        centered(ui, |ui| {
            let Some(entity) = state.selection else {
                ui.weak("Select an object to give it a script.");
                return;
            };
            ui.label("This object has no script.");
            ui.add_space(6.0);
            if ui.button("New script").clicked() {
                state.command(script_section::create(scene, entity, script_section::template()));
            }
            if ui.button("New logic graph").clicked() {
                let source = ScriptSource::graph(first_graph());
                state.command(script_section::create(scene, entity, source));
            }
            for (id, asset) in scene.scripts() {
                if ui.link(format!("Open {}", asset.name)).clicked() {
                    state.open_script = Some(id);
                }
            }
        });
    }
}

/// Text with line numbers and colours. `line` is marked as wrong.
fn code_field(
    ui: &mut Ui,
    id: ScriptId,
    text: &mut dyn TextBuffer,
    line: Option<usize>,
) -> egui::Response {
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 4.0, theme::BACKGROUND);
    ScrollArea::both()
        .id_salt(("code", id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mark = ui.painter().add(Shape::Noop);
            let mut layouter = |ui: &Ui, text: &dyn TextBuffer, _: f32| {
                ui.fonts_mut(|f| f.layout_job(highlight(text.as_str())))
            };
            let output = TextEdit::multiline(text)
                .id(egui::Id::unique(("code field", id)))
                .code_editor()
                .char_limit(1 << 20)
                .frame(Frame::new().inner_margin(Margin {
                    left: GUTTER,
                    right: 8,
                    top: 4,
                    bottom: 4,
                }))
                .desired_width(ui.available_width().max(300.0))
                .min_size(egui::vec2(0.0, area.height() - 8.0))
                .layouter(&mut layouter)
                .show(ui);
            let left = output.galley_pos.x;
            let visible = ui.clip_rect().y_range();
            for (i, row) in output.galley.rows.iter().enumerate() {
                let rect = row.rect().translate(output.galley_pos.to_vec2());
                if !visible.intersects(rect.y_range()) {
                    continue;
                }
                let is_wrong = line == Some(i + 1);
                if is_wrong {
                    let wide = Rect::from_min_max(
                        pos2(ui.clip_rect().left(), rect.top()),
                        pos2(ui.clip_rect().right(), rect.bottom()),
                    );
                    let color = theme::BAD.gamma_multiply(0.25);
                    ui.painter().set(mark, Shape::rect_filled(wide, 0.0, color));
                }
                let color = if is_wrong { theme::BAD } else { theme::TEXT_WEAK };
                let at = pos2(left - 10.0, rect.center().y);
                ui.painter().text(at, Align2::RIGHT_CENTER, i + 1, FONT, color);
            }
            output.response.response
        })
        .inner
}

const KEYWORDS: &[&str] = &[
    "let", "const", "fn", "if", "else", "for", "in", "while", "loop", "do", "until", "break",
    "continue", "return", "switch", "this", "true", "false", "throw", "try", "catch", "private",
];
const NAMES: &[&str] = &["entity", "physics", "input", "audio", "scene", "log"];

/// Cuts code into pieces of one colour. The pieces together are the whole text.
fn pieces(code: &str) -> Vec<(&str, Color32)> {
    let comment = theme::TEXT_WEAK;
    let string = Color32::from_rgb(160, 205, 130);
    let number = Color32::from_rgb(225, 170, 110);
    let keyword = Color32::from_rgb(200, 145, 230);
    let name = Color32::from_rgb(120, 180, 240);
    let mut out = Vec::new();
    let mut rest = code;
    while let Some(first) = rest.chars().next() {
        let until = |end: Option<usize>| end.unwrap_or(rest.len());
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let (length, color) = if rest.starts_with("//") {
            (until(rest.find('\n')), comment)
        } else if rest.starts_with("/*") {
            (until(rest.find("*/").map(|i| i + 2)), comment)
        } else if matches!(first, '"' | '`' | '\'') {
            let mut escaped = false;
            let end = rest.char_indices().skip(1).find(|&(_, c)| {
                let is_end = c == first && !escaped;
                escaped = c == '\\' && !escaped && first != '`';
                is_end
            });
            (until(end.map(|(i, c)| i + c.len_utf8())), string)
        } else if first.is_ascii_digit() {
            (until(rest.find(|c| !word(c) && c != '.')), number)
        } else if word(first) {
            let end = until(rest.find(|c| !word(c)));
            let color = match &rest[..end] {
                w if KEYWORDS.contains(&w) => keyword,
                w if NAMES.contains(&w) => name,
                _ => theme::TEXT,
            };
            (end, color)
        } else {
            let special = |c: char| word(c) || matches!(c, '"' | '`' | '\'' | '/');
            (
                until(rest.char_indices().skip(1).find(|&(_, c)| special(c)).map(|(i, _)| i)),
                theme::TEXT,
            )
        };
        out.push((&rest[..length], color));
        rest = &rest[length..];
    }
    out
}

fn highlight(code: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    // Long lines are scrolled to, so that every row is a line.
    job.wrap.max_width = f32::INFINITY;
    for (piece, color) in pieces(code) {
        job.append(piece, 0.0, TextFormat::simple(FONT, color));
    }
    job
}

/// Ctrl+S has to save what was typed a moment ago, too.
pub(crate) fn finish_before_saving(ctx: &egui::Context, state: &mut EditorState) {
    let saves = ctx.input(|i| i.modifiers.command && i.key_pressed(Key::S));
    if saves || state.actions.iter().any(|a| matches!(a, UiAction::Save | UiAction::SaveAs)) {
        finish(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_cover_the_whole_text() {
        for code in [
            "let a = \"x\\\"y\"; // done\nfn on_start() { this.b = 1.5; }",
            "`open ${1}",
            "\"open",
            "/* open",
            "/ 5 /* a */ \u{e4}\u{f6} 'c'",
            "",
        ] {
            let all: String = pieces(code).iter().map(|(p, _)| *p).collect();
            assert_eq!(all, code);
        }
        let all = pieces("let \"a // b\" // c");
        assert_eq!(all.last().unwrap().0, "// c");
        assert_eq!(all.len(), 5);
    }
}
