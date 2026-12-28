//! Logic graphs on the node canvas.

use aether_core::dcc::NodeId;
use aether_core::dcc::material_graph::SocketId;
use aether_core::logic_graph::{
    CompareOp, LogicEdit, LogicGraph, LogicKind, LogicNode, LogicOp, LogicType, LogicValue, MathOp,
    VectorOp,
};
use aether_core::{EngineCommand, Primitive, Scene, ScriptId, SynthPreset};
use egui::{Color32, ComboBox, DragValue, TextEdit, Ui};

use crate::node_canvas::{CanvasGraph, SocketInfo};
use crate::state::EditorState;

pub(crate) struct Logic<'a> {
    pub id: ScriptId,
    pub graph: &'a LogicGraph,
    pub scene: &'a Scene,
}

const fn type_color(ty: LogicType) -> Color32 {
    match ty {
        LogicType::Flow => Color32::from_rgb(240, 240, 245),
        LogicType::Number => Color32::from_rgb(120, 200, 190),
        LogicType::Vector => Color32::from_rgb(225, 200, 90),
        LogicType::Bool => Color32::from_rgb(225, 110, 110),
        LogicType::Text => Color32::from_rgb(200, 135, 220),
        LogicType::Entity => Color32::from_rgb(110, 160, 240),
    }
}

fn choice<T: Copy + PartialEq + 'static>(
    ui: &mut Ui,
    value: &mut T,
    all: &[T],
    name: impl Fn(T) -> &'static str,
) {
    let salt = std::any::type_name::<T>();
    let width = ui.available_width() - 8.0;
    ComboBox::from_id_salt(salt).width(width).selected_text(name(*value)).show_ui(ui, |ui| {
        for &option in all {
            ui.selectable_value(value, option, name(option));
        }
    });
}

/// A text field whose value counts once it is left, so half a name never does.
fn text_field(ui: &mut Ui, salt: &str, value: &str, hint: &str) -> Option<String> {
    let id = ui.make_persistent_id(salt);
    let mut text = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| value.to_owned());
    let width = ui.available_width() - 4.0;
    let field = ui.add(TextEdit::singleline(&mut text).id(id).hint_text(hint).desired_width(width));
    if field.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
        return None;
    }
    ui.data_mut(|d| d.remove::<String>(id));
    (field.lost_focus() && text != value).then_some(text)
}

fn text_setting(ui: &mut Ui, value: &mut String, hint: &str) {
    if let Some(new) = text_field(ui, "text setting", value, hint) {
        *value = new;
    }
}

fn settings(ui: &mut Ui, scene: &Scene, kind: &mut LogicKind) {
    match kind {
        LogicKind::Math { operation } => choice(ui, operation, MathOp::ALL, MathOp::name),
        LogicKind::Compare { operation } => choice(ui, operation, CompareOp::ALL, CompareOp::name),
        LogicKind::Logic { operation } => choice(ui, operation, LogicOp::ALL, LogicOp::name),
        LogicKind::VectorMath { operation } => {
            choice(ui, operation, VectorOp::ALL, VectorOp::name);
        }
        LogicKind::GetVariable { variable, value_type }
        | LogicKind::SetVariable { variable, value_type } => {
            text_setting(ui, variable, "Name of the variable");
            choice(ui, value_type, &LogicType::VALUES, LogicType::name);
        }
        LogicKind::OnKeyPressed { key } | LogicKind::IsKeyDown { key } => {
            text_setting(ui, key, "a, space, enter, up\u{2026}");
        }
        LogicKind::InputAxis { axis } => {
            let is_horizontal = axis != "vertical";
            let mut chosen = is_horizontal;
            choice(ui, &mut chosen, &[true, false], |h| {
                if h { "Horizontal (A, D)" } else { "Vertical (W, S)" }
            });
            if chosen != is_horizontal {
                *axis = if chosen { "horizontal" } else { "vertical" }.to_owned();
            }
        }
        LogicKind::PlaySound { sound } => {
            let width = ui.available_width() - 8.0;
            let shown = if sound.is_empty() { "No sound" } else { sound.as_str() }.to_owned();
            ComboBox::from_id_salt("sound").width(width).selected_text(shown).truncate().show_ui(
                ui,
                |ui| {
                    for (_, asset) in scene.sounds() {
                        ui.selectable_value(sound, asset.name.clone(), &asset.name);
                    }
                    if scene.sounds().next().is_none() {
                        ui.weak("Add a sound file to an audio source first.");
                    }
                },
            );
        }
        LogicKind::PlaySynth { preset } => {
            choice(ui, preset, &SynthPreset::ALL, SynthPreset::name);
        }
        LogicKind::Spawn { shape, falls } => {
            choice(ui, shape, &Primitive::ALL, Primitive::name);
            ui.checkbox(falls, "Falls");
        }
        _ => {}
    }
}

fn constant(ui: &mut Ui, input: &str, value: &LogicValue) -> Option<LogicValue> {
    let number = |ui: &mut Ui, v: &mut f32| {
        let field = DragValue::new(v).speed(0.05).max_decimals(3);
        ui.add(field.update_while_editing(false)).changed()
    };
    match value.clone() {
        LogicValue::Bool(mut v) => ui.checkbox(&mut v, "").changed().then_some(LogicValue::Bool(v)),
        LogicValue::Number(mut v) => number(ui, &mut v).then_some(LogicValue::Number(v)),
        LogicValue::Vector(mut v) => {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().interact_size.x = 30.0;
            // The layout runs from right to left.
            let changed = v.iter_mut().rev().fold(false, |c, v| number(ui, v) | c);
            changed.then_some(LogicValue::Vector(v))
        }
        LogicValue::Text(v) => text_field(ui, input, &v, "").map(LogicValue::Text),
    }
}

impl CanvasGraph for Logic<'_> {
    type Edit = LogicEdit;

    fn nodes(&self) -> Vec<(NodeId, [f32; 2], &'static str)> {
        self.graph.nodes().map(|(id, node)| (id, node.position, node.kind.name())).collect()
    }

    fn links(&self) -> Vec<(SocketId, SocketId)> {
        self.graph.links().map(|(from, to)| (from.clone(), to.clone())).collect()
    }

    fn outputs(&self, id: NodeId) -> Vec<SocketInfo> {
        let outputs = self.graph.node(id).map_or(&[][..], |n| n.kind.outputs());
        let info = |o: &aether_core::logic_graph::LogicOutput| SocketInfo {
            name: o.name,
            color: type_color(o.ty),
            connectable: true,
        };
        outputs.iter().map(info).collect()
    }

    fn inputs(&self, id: NodeId) -> Vec<SocketInfo> {
        let Some(node) = self.graph.node(id) else { return Vec::new() };
        let used = node.kind.inputs().iter().filter(|i| !node.kind.ignores(i.name));
        used.map(|i| SocketInfo {
            name: i.name,
            color: type_color(i.default.logic_type()),
            connectable: true,
        })
        .collect()
    }

    fn settings(&self, ui: &mut Ui, _: &mut EditorState, id: NodeId) -> Option<LogicEdit> {
        let node = self.graph.node(id)?;
        let mut kind = node.kind.clone();
        settings(ui, self.scene, &mut kind);
        (kind != node.kind).then_some(LogicEdit::SetKind { id, kind })
    }

    fn constant(&self, ui: &mut Ui, id: NodeId, input: &str) -> Option<LogicEdit> {
        let node = self.graph.node(id)?;
        let spec = node.kind.inputs().iter().find(|i| i.name == input)?;
        let Some(value) = node.value(spec) else {
            if spec.default.logic_type() == LogicType::Entity {
                ui.weak("itself");
            }
            return None;
        };
        let value = constant(ui, input, &value)?;
        Some(LogicEdit::SetValue { input: SocketId::new(id, input), value })
    }

    fn can_connect(&self, from: &SocketId, to: &SocketId) -> Result<(), String> {
        self.graph.can_connect(from, to).map_err(|e| e.to_string())
    }

    fn kinds(&self) -> Vec<&'static str> {
        LogicKind::all().iter().map(LogicKind::name).collect()
    }

    fn add(&self, kind: usize, id: NodeId, position: [f32; 2]) -> Option<LogicEdit> {
        let kind = LogicKind::all().into_iter().nth(kind)?;
        let node = LogicNode { position, ..LogicNode::new(kind) };
        Some(LogicEdit::AddNode { id: Some(id), node })
    }
    fn remove(&self, id: NodeId) -> LogicEdit {
        LogicEdit::RemoveNode { id }
    }
    fn place(&self, id: NodeId, position: [f32; 2]) -> LogicEdit {
        LogicEdit::MoveNode { id, position }
    }
    fn connect(&self, from: SocketId, to: SocketId) -> LogicEdit {
        LogicEdit::Connect { from, to }
    }
    fn disconnect(&self, from: SocketId, to: SocketId) -> LogicEdit {
        LogicEdit::Disconnect { from, to }
    }
    fn command(&self, edits: Vec<LogicEdit>) -> EngineCommand {
        EngineCommand::EditScriptGraph { id: self.id, edits }
    }
}
