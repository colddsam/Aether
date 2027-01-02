//! The shader node editor.

use std::sync::Arc;

use aether_core::dcc::glb::GlbMaterial;
use aether_core::dcc::material_graph::{
    ColorSpace, GraphEdit, InputSpec, MAX_RAMP_STOPS, MathOperation, MixMode, Node, NoiseBasis,
    RampInterpolation, RampStop, SocketId, SocketValue, ValueType,
};
use aether_core::dcc::{MaterialGraph, NodeId, NodeKind, SurfaceMode};
use aether_core::{EngineCommand, EntityId, GraphId, Scene};
use egui::{Color32, ComboBox, DragValue, Sense, Ui, pos2, vec2};

use crate::node_canvas::{CanvasGraph, NodeCanvas, SocketInfo, centered, tools};
use crate::state::{EditorState, UiAction, UiContext};
use crate::theme;

#[derive(Default)]
pub(crate) struct NodeEditor {
    canvas: NodeCanvas,
    shown: Option<GraphId>,
}

const fn type_color(ty: ValueType) -> Color32 {
    match ty {
        ValueType::Float => Color32::from_rgb(165, 170, 180),
        ValueType::Vec2 => Color32::from_rgb(120, 200, 190),
        ValueType::Vec3 => Color32::from_rgb(225, 200, 90),
        ValueType::Vec4 => Color32::from_rgb(200, 135, 220),
    }
}

/// Gives an entity a node material that looks like its plain one.
pub(crate) fn create_material(scene: &Scene, entity: EntityId) -> EngineCommand {
    let id = GraphId(scene.next_asset_id());
    let plain = GlbMaterial::from(scene.material(entity).unwrap_or_default());
    let name =
        scene.name(entity).map_or_else(|| "Material".to_owned(), |n| format!("{} material", &*n));
    EngineCommand::Batch {
        label: "Create node material".to_owned(),
        commands: vec![
            EngineCommand::CreateGraph {
                id: Some(id),
                name,
                graph: Arc::new(aether_core::dcc::graph_from_glb(&plain, |_| None)),
            },
            EngineCommand::AssignGraph { id: entity, graph: Some(id) },
        ],
    }
}

/// Chooses which node material an entity uses.
pub(crate) fn material_choice(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    let current = scene.material_graph(id);
    let name = |graph: Option<GraphId>| match graph.and_then(|g| scene.graph(g)) {
        Some(asset) => asset.name.clone(),
        None => "Plain material".to_owned(),
    };
    let mut chosen = current;
    ComboBox::from_id_salt("node material").selected_text(name(current)).show_ui(ui, |ui| {
        ui.selectable_value(&mut chosen, None, name(None));
        for (graph, asset) in scene.graphs() {
            ui.selectable_value(&mut chosen, Some(graph), &asset.name);
        }
    });
    if chosen != current {
        state.command(EngineCommand::AssignGraph { id, graph: chosen });
    }
}

pub(crate) fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let mut editor = std::mem::take(&mut state.studio.nodes);
    editor.show(ui, state, cx);
    state.studio.nodes = editor;
}

struct Shown<'a> {
    id: GraphId,
    graph: &'a MaterialGraph,
    scene: &'a Scene,
}

impl CanvasGraph for Shown<'_> {
    type Edit = GraphEdit;

    fn nodes(&self) -> Vec<(NodeId, [f32; 2], &'static str)> {
        self.graph.nodes().map(|(id, node)| (id, node.position, node.kind.name())).collect()
    }

    fn links(&self) -> Vec<(SocketId, SocketId)> {
        self.graph.links().map(|(from, to)| (from.clone(), to.clone())).collect()
    }

    fn outputs(&self, id: NodeId) -> Vec<SocketInfo> {
        let outputs = self.graph.node(id).map_or(&[][..], |n| n.kind.outputs());
        let info = |o: &aether_core::dcc::material_graph::OutputSpec| SocketInfo {
            name: o.name,
            color: type_color(o.ty),
            connectable: true,
        };
        outputs.iter().map(info).collect()
    }

    fn inputs(&self, id: NodeId) -> Vec<SocketInfo> {
        let Some(node) = self.graph.node(id) else { return Vec::new() };
        let unused = |name: &str| match &node.kind {
            NodeKind::Math { operation } => name == "b" && !operation.uses_b(),
            // A link stays visible, so that it can be taken away.
            NodeKind::PrincipledBsdf => {
                name == "opacity"
                    && self.graph.surface().is_opaque()
                    && self.graph.source(id, name).is_none()
            }
            _ => false,
        };
        let used = node.kind.inputs().iter().filter(|i| !unused(i.name));
        used.map(|i| SocketInfo {
            name: i.name,
            color: type_color(i.ty),
            connectable: i.connectable,
        })
        .collect()
    }

    fn settings(&self, ui: &mut Ui, state: &mut EditorState, id: NodeId) -> Option<GraphEdit> {
        let node = self.graph.node(id)?;
        if node.kind == NodeKind::PrincipledBsdf {
            let mut surface = self.graph.surface();
            let width = ui.available_width() - 8.0;
            let is_changed = surface_choice(ui, &mut surface, width);
            return is_changed.then_some(GraphEdit::SetSurface { surface });
        }
        let mut kind = node.kind.clone();
        settings(ui, state, self.scene, (self.id, id), &mut kind);
        (kind != node.kind).then_some(GraphEdit::SetKind { id, kind })
    }

    fn constant(&self, ui: &mut Ui, id: NodeId, input: &str) -> Option<GraphEdit> {
        let node = self.graph.node(id)?;
        let spec = node.kind.inputs().iter().find(|i| i.name == input)?;
        let value = constant(ui, spec, node.value(spec)?)?;
        Some(GraphEdit::SetValue { input: SocketId::new(id, input), value })
    }

    fn can_connect(&self, from: &SocketId, to: &SocketId) -> Result<(), String> {
        self.graph.can_connect(from, to).map_err(|e| e.to_string())
    }

    fn kinds(&self) -> Vec<&'static str> {
        NodeKind::all().iter().map(|k| k.name()).collect()
    }

    fn add(&self, kind: usize, id: NodeId, position: [f32; 2]) -> Option<GraphEdit> {
        let kind = NodeKind::all().into_iter().nth(kind)?;
        Some(GraphEdit::AddNode { id: Some(id), node: Node { position, ..Node::new(kind) } })
    }
    fn remove(&self, id: NodeId) -> GraphEdit {
        GraphEdit::RemoveNode { id }
    }
    fn place(&self, id: NodeId, position: [f32; 2]) -> GraphEdit {
        GraphEdit::MoveNode { id, position }
    }
    fn connect(&self, from: SocketId, to: SocketId) -> GraphEdit {
        GraphEdit::Connect { from, to }
    }
    fn disconnect(&self, _: SocketId, to: SocketId) -> GraphEdit {
        GraphEdit::Disconnect { to }
    }
    fn command(&self, edits: Vec<GraphEdit>) -> EngineCommand {
        EngineCommand::EditGraph { id: self.id, edits }
    }
}

impl NodeEditor {
    /// Keys that act on the canvas while the pointer is over it. Returns true if it is.
    pub(super) fn shortcuts(
        &mut self,
        ctx: &egui::Context,
        scene: &Scene,
        entity: Option<EntityId>,
        actions: &mut Vec<UiAction>,
    ) -> bool {
        let assigned = entity
            .and_then(|e| scene.material_graph(e))
            .and_then(|id| Some(Shown { id, graph: &scene.graph(id)?.graph, scene }));
        assigned.is_some_and(|graph| self.canvas.shortcuts(ctx, &graph, actions))
    }

    fn show(&mut self, ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
        self.canvas.leave();
        let scene = cx.bus.scene();
        let Some(entity) = state.selection.filter(|&id| scene.has_mesh(id)) else {
            centered(ui, |ui| {
                ui.weak("Select an object with a mesh to see its material.");
            });
            return;
        };
        let assigned = scene.material_graph(entity).and_then(|g| Some((g, scene.graph(g)?)));
        let Some((id, asset)) = assigned else {
            centered(ui, |ui| {
                ui.label("This object uses a plain material.");
                ui.add_space(6.0);
                if ui.button("Create node material").clicked() {
                    state.command(create_material(scene, entity));
                }
                if scene.graphs().next().is_some() {
                    ui.weak("or use an existing one:");
                    material_choice(ui, state, scene, entity);
                }
            });
            return;
        };
        if self.shown != Some(id) {
            *self = Self { shown: Some(id), ..Self::default() };
        }
        let graph = Shown { id, graph: &asset.graph, scene };
        ui.horizontal(|ui| {
            material_choice(ui, state, scene, entity);
            tools(ui, &mut self.canvas, state, &graph);
            if let Some(error) = cx.graph_error {
                ui.colored_label(theme::BAD, format!("Shown in magenta: {error}"));
            } else if let Some(message) = self.canvas.message() {
                ui.colored_label(theme::BAD, message);
            }
        });
        self.canvas.show(ui, state, &graph);
    }
}

/// A field for the constant of an input. Returns the new value if it changed.
fn constant(ui: &mut Ui, input: &InputSpec, value: SocketValue) -> Option<SocketValue> {
    let mut v = value.components();
    let changed = match input.ty {
        ValueType::Float => {
            let [low, high] = input.range;
            let field = DragValue::new(&mut v[0]).speed((high - low) * 0.004).max_decimals(3);
            ui.add(field.update_while_editing(false)).changed()
        }
        // All constant vectors are colours.
        ValueType::Vec3 | ValueType::Vec4 => {
            let mut rgb = [v[0], v[1], v[2]];
            let changed = ui.color_edit_button_rgb(&mut rgb).changed();
            v[..3].copy_from_slice(&rgb.map(|c| c.clamp(0.0, 1.0)));
            changed
        }
        ValueType::Vec2 => {
            let y = ui.add(DragValue::new(&mut v[1]).speed(0.01)).changed();
            ui.add(DragValue::new(&mut v[0]).speed(0.01)).changed() || y
        }
    };
    changed.then(|| SocketValue::from_components(input.ty, v))
}

fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    all: impl IntoIterator<Item = T>,
    name: impl Fn(T) -> &'static str,
) {
    let salt = std::any::type_name::<T>();
    let width = ui.available_width() - 8.0;
    ComboBox::from_id_salt(salt).width(width).selected_text(name(*value)).show_ui(ui, |ui| {
        for option in all {
            ui.selectable_value(value, option, name(option));
        }
    });
}

/// Chooses what becomes of the light behind a surface. Returns whether it changed.
pub(crate) fn surface_choice(ui: &mut Ui, surface: &mut SurfaceMode, width: f32) -> bool {
    let before = *surface;
    let name = |s: SurfaceMode| match s {
        SurfaceMode::Opaque => "Opaque",
        SurfaceMode::Mask { .. } => "Cut out",
        SurfaceMode::Blend => "See-through",
    };
    ComboBox::from_id_salt("surface").width(width).selected_text(name(before)).show_ui(ui, |ui| {
        for option in [SurfaceMode::Opaque, SurfaceMode::Mask { cutoff: 0.5 }, SurfaceMode::Blend] {
            if ui.selectable_label(name(option) == name(before), name(option)).clicked()
                && name(option) != name(before)
            {
                *surface = option;
            }
        }
    });
    if let SurfaceMode::Mask { cutoff } = surface {
        let field = DragValue::new(cutoff).speed(0.005).range(0.0..=1.0).prefix("Cutoff ");
        ui.add(field.update_while_editing(false));
    }
    *surface != before
}

/// Controls for what shapes the code of a node.
fn settings(
    ui: &mut Ui,
    state: &mut EditorState,
    scene: &Scene,
    (graph, id): (GraphId, NodeId),
    kind: &mut NodeKind,
) {
    match kind {
        NodeKind::Noise3d { basis } => {
            choice(ui, basis, [NoiseBasis::Perlin, NoiseBasis::Simplex], |b| match b {
                NoiseBasis::Perlin => "Perlin",
                NoiseBasis::Simplex => "Simplex",
            });
        }
        NodeKind::Mix { mode } => choice(ui, mode, MixMode::ALL, MixMode::name),
        NodeKind::Math { operation } => {
            choice(ui, operation, MathOperation::ALL, MathOperation::name);
        }
        NodeKind::ColorRamp { stops, interpolation } => ramp(ui, stops, interpolation),
        NodeKind::ImageTexture { image, color_space } => {
            let name = image.and_then(|i| scene.image(i)).map_or("No image", |i| i.name.as_str());
            let width = ui.available_width() - 8.0;
            ComboBox::from_id_salt("image").width(width).selected_text(name).truncate().show_ui(
                ui,
                |ui| {
                    for (id, asset) in scene.images() {
                        ui.selectable_value(image, Some(id), &asset.name);
                    }
                    if ui.button("Open PNG or JPEG\u{2026}").clicked() {
                        state.actions.push(UiAction::OpenImage { graph, node: id });
                    }
                },
            );
            choice(ui, color_space, [ColorSpace::Srgb, ColorSpace::Linear], |c| match c {
                ColorSpace::Srgb => "Colour (sRGB)",
                ColorSpace::Linear => "Data (linear)",
            });
        }
        _ => {}
    }
}

fn ramp(ui: &mut Ui, stops: &mut Vec<RampStop>, interpolation: &mut RampInterpolation) {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let color = |c: [f32; 3]| Color32::from(egui::Rgba::from_rgb(c[0], c[1], c[2]));
    let x = |t: f32| egui::lerp(bar.x_range(), t);
    let mut mesh = egui::Mesh::default();
    let mut slice = |from: f32, to: f32, a: Color32, b: Color32| {
        let first = mesh.vertices.len() as u32;
        for (t, c) in [(from, a), (to, b)] {
            mesh.colored_vertex(pos2(x(t), bar.top()), c);
            mesh.colored_vertex(pos2(x(t), bar.bottom()), c);
        }
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 2, first + 3);
    };
    if let (Some(first), Some(last)) = (stops.first(), stops.last()) {
        slice(0.0, first.position, color(first.color), color(first.color));
        slice(last.position, 1.0, color(last.color), color(last.color));
    }
    for pair in stops.windows(2) {
        let (a, b) = (color(pair[0].color), color(pair[1].color));
        let end = if *interpolation == RampInterpolation::Constant { a } else { b };
        slice(pair[0].position, pair[1].position, a, end);
    }
    ui.painter().add(mesh);

    choice(
        ui,
        interpolation,
        [RampInterpolation::Linear, RampInterpolation::Smooth, RampInterpolation::Constant],
        |i| match i {
            RampInterpolation::Linear => "Linear",
            RampInterpolation::Smooth => "Smooth",
            RampInterpolation::Constant => "Constant",
        },
    );
    let mut removed = None;
    let count = stops.len();
    for i in 0..count {
        // Stops stay in order.
        let low = if i > 0 { stops[i - 1].position } else { 0.0 };
        let high = if i + 1 < count { stops[i + 1].position } else { 1.0 };
        ui.horizontal(|ui| {
            let stop = &mut stops[i];
            let position = DragValue::new(&mut stop.position).speed(0.003).range(low..=high);
            ui.add(position.max_decimals(3).update_while_editing(false));
            if ui.color_edit_button_rgb(&mut stop.color).changed() {
                stop.color = stop.color.map(|c| c.clamp(0.0, 1.0));
            }
            if count > 2 && ui.small_button("Remove").clicked() {
                removed = Some(i);
            }
        });
    }
    if let Some(i) = removed {
        stops.remove(i);
    }
    if count < MAX_RAMP_STOPS && ui.small_button("Add stop").clicked() {
        // In the widest gap.
        let gap = |i: usize| stops[i + 1].position - stops[i].position;
        let widest = (0..stops.len() - 1).max_by(|&a, &b| gap(a).total_cmp(&gap(b)));
        if let Some(i) = widest {
            let (a, b) = (stops[i], stops[i + 1]);
            let color = std::array::from_fn(|c| (a.color[c] + b.color[c]) * 0.5);
            stops.insert(i + 1, RampStop { position: (a.position + b.position) * 0.5, color });
        }
    }
}
