//! The shader node editor: a canvas of nodes joined by wires.

use std::collections::HashMap;
use std::sync::Arc;

use aether_core::dcc::glb::GlbMaterial;
use aether_core::dcc::material_graph::{
    ColorSpace, GraphEdit, InputSpec, MAX_RAMP_STOPS, MathOperation, MixMode, Node, NoiseBasis,
    RampInterpolation, RampStop, SocketId, SocketValue, ValueType,
};
use aether_core::dcc::{MaterialGraph, NodeId, NodeKind};
use aether_core::{EngineCommand, EntityId, GraphId, Scene};
use egui::{
    Align, Button, Color32, ComboBox, DragValue, Key, KeyboardShortcut, Layout, Modifiers, Pos2,
    Rect, RichText, Sense, Shape, Stroke, TextEdit, Ui, UiBuilder, Vec2, epaint::CubicBezierShape,
    pos2, vec2,
};

use crate::state::{EditorState, UiAction, UiContext};
use crate::theme;

const NODE_WIDTH: f32 = 190.0;
/// How near to a socket a wire can be dropped.
const SOCKET_REACH: f32 = 16.0;

struct LinkDrag {
    /// The socket at the fixed end.
    end: SocketId,
    from_output: bool,
    /// The input that the wire was pulled off.
    detached: Option<SocketId>,
}

struct AddMenu {
    at: Pos2,
    canvas: Pos2,
    filter: String,
    fresh: bool,
}

#[derive(Default)]
pub(crate) struct NodeEditor {
    /// The visible part of the canvas; `None` fits all nodes into it.
    view: Option<Rect>,
    shown: Option<GraphId>,
    selected: Option<NodeId>,
    sizes: HashMap<NodeId, Vec2>,
    link: Option<LinkDrag>,
    menu: Option<AddMenu>,
    hovered: bool,
    /// Why the latest wire was refused.
    message: Option<String>,
}

struct Socket {
    id: SocketId,
    output: bool,
    ty: ValueType,
    at: Pos2,
}

fn type_color(ty: ValueType) -> Color32 {
    match ty {
        ValueType::Float => Color32::from_rgb(165, 170, 180),
        ValueType::Vec2 => Color32::from_rgb(120, 200, 190),
        ValueType::Vec3 => Color32::from_rgb(225, 200, 90),
        ValueType::Vec4 => Color32::from_rgb(200, 135, 220),
    }
}

/// `base_color` becomes `Base color`.
fn readable(name: &str) -> String {
    let mut chars = name.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).map(|c| if c == '_' { ' ' } else { c }).collect()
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
                graph: Arc::new(MaterialGraph::from_glb(&plain, |_| None)),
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

fn centered(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.35);
        add(ui);
    });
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
        let Some(id) = entity.and_then(|e| scene.material_graph(e)).filter(|_| self.hovered) else {
            return false;
        };
        let pressed = |modifiers, key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
        };
        if (pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::X))
            && let Some(node) = self.selected.take()
        {
            let command = Box::new(remove(id, node));
            actions.push(UiAction::Command { command, gesture: None, from_console: false });
        }
        if pressed(Modifiers::SHIFT, Key::A)
            && let Some(at) = ctx.input(|i| i.pointer.latest_pos())
        {
            self.open_menu(at, None);
        }
        true
    }

    /// `canvas` is where the node goes; by default the middle of the view.
    fn open_menu(&mut self, at: Pos2, canvas: Option<Pos2>) {
        let middle = self.view.map_or(Pos2::ZERO, |v| v.center());
        let canvas = canvas.unwrap_or(middle);
        self.menu = Some(AddMenu { at, canvas, filter: String::new(), fresh: true });
    }

    fn show(&mut self, ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
        self.hovered = false;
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
        let graph = &*asset.graph;
        if self.shown != Some(id) {
            *self = Self { shown: Some(id), ..Self::default() };
        }
        self.selected = self.selected.filter(|&n| graph.node(n).is_some());

        ui.horizontal(|ui| {
            material_choice(ui, state, scene, entity);
            let add =
                ui.button("Add node").on_hover_text("Also: right-click the canvas, or Shift+A");
            if add.clicked() {
                self.open_menu(add.rect.left_bottom(), None);
            }
            let delete = ui.add_enabled(self.selected.is_some(), Button::new("Delete node"));
            if delete.on_hover_text("X or Delete").clicked()
                && let Some(node) = self.selected.take()
            {
                state.command(remove(id, node));
            }
            if ui.button("Show all").clicked() {
                self.view = None;
            }
            if let Some(error) = cx.graph_error {
                ui.colored_label(theme::BAD, format!("Shown in magenta: {error}"));
            } else if let Some(message) = &self.message {
                ui.colored_label(theme::BAD, message);
            }
        });

        let outer = ui.available_rect_before_wrap();
        if outer.width() < 20.0 || outer.height() < 20.0 {
            return;
        }
        ui.painter().rect_filled(outer, 4.0, theme::BACKGROUND);
        let mut view = self.view.unwrap_or_else(|| self.fit(graph, outer));
        // Keep the zoom when the panel is resized.
        if self.view.is_some() {
            view = Rect::from_center_size(
                view.center(),
                outer.size() * (view.width() / outer.width()).max(view.height() / outer.height()),
            );
        }
        let canvas = egui::Scene::new()
            .zoom_range(0.2..=1.5)
            .max_inner_size(Vec2::splat(1.0e5))
            .scroll_zooms(true)
            .show(ui, &mut view, |ui| self.canvas(ui, state, scene, id, graph));
        self.view = Some(view);
        let background = canvas.response;
        self.hovered = ui.rect_contains_pointer(outer);
        if background.clicked() {
            self.selected = None;
            self.message = None;
        }
        if background.secondary_clicked()
            && let Some(at) = ui.input(|i| i.pointer.latest_pos())
        {
            self.open_menu(at, background.interact_pointer_pos());
        }
        self.add_menu(ui, state, id, graph);
    }

    /// The part of the canvas that shows every node, no larger than life.
    fn fit(&self, graph: &MaterialGraph, outer: Rect) -> Rect {
        let bounds = graph
            .nodes()
            .map(|(id, node)| {
                let size = self.sizes.get(&id).copied().unwrap_or(vec2(NODE_WIDTH, 230.0));
                Rect::from_min_size(node.position.into(), size)
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::from_min_size(Pos2::ZERO, outer.size()))
            .expand(24.0);
        let scale = (bounds.size() / outer.size()).max_elem().max(1.0);
        Rect::from_center_size(bounds.center(), outer.size() * scale)
    }

    fn canvas(
        &mut self,
        ui: &mut Ui,
        state: &mut EditorState,
        scene: &Scene,
        id: GraphId,
        graph: &MaterialGraph,
    ) {
        // The wires lie below the nodes, but where they end is known only afterwards.
        let wires = ui.painter().add(Shape::Noop);
        let mut sockets = Vec::new();
        for (node_id, node) in graph.nodes() {
            self.node(ui, state, scene, (id, graph), (node_id, node), &mut sockets);
        }
        let position = |id: &SocketId, output: bool| {
            sockets.iter().find(|s| s.output == output && s.id == *id)
        };
        let mut shapes: Vec<Shape> = Vec::new();
        for (from, to) in graph.links() {
            let moving = self.link.as_ref().is_some_and(|l| l.detached.as_ref() == Some(to));
            if let (Some(a), Some(b)) = (position(from, true), position(to, false))
                && !moving
            {
                shapes.push(wire(a.at, b.at, type_color(a.ty)));
            }
        }

        // Dragging from a socket pulls a wire.
        let mut drop_at = None;
        for socket in &sockets {
            let area = Rect::from_center_size(socket.at, Vec2::splat(SOCKET_REACH));
            let widget = ui.scope_id().with((&socket.id, socket.output));
            let response = ui.interact(area, widget, Sense::drag());
            if response.drag_started_by(egui::PointerButton::Primary) {
                self.message = None;
                let source = graph.source(socket.id.node, &socket.id.socket);
                self.link = Some(match source.filter(|_| !socket.output) {
                    Some(source) => LinkDrag {
                        end: source.clone(),
                        from_output: true,
                        detached: Some(socket.id.clone()),
                    },
                    None => LinkDrag {
                        end: socket.id.clone(),
                        from_output: socket.output,
                        detached: None,
                    },
                });
            }
            if response.dragged() || response.drag_stopped() {
                drop_at = response.interact_pointer_pos().map(|p| (p, response.drag_stopped()));
            }
            let active = response.hovered() || response.dragged();
            let radius = if active { 6.0 } else { 4.5 };
            let outline = Stroke::new(1.5, theme::BACKGROUND);
            ui.painter().circle(socket.at, radius, type_color(socket.ty), outline);
        }
        match (&self.link, drop_at) {
            (Some(link), Some((pointer, dropped))) => {
                let target = sockets
                    .iter()
                    .filter(|s| s.output != link.from_output)
                    .map(|s| (s.at.distance(pointer), s))
                    .filter(|(d, _)| *d <= SOCKET_REACH)
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, s)| s);
                if let Some(end) = position(&link.end, link.from_output) {
                    let tip = target.map_or(pointer, |s| s.at);
                    let (a, b) = if link.from_output { (end.at, tip) } else { (tip, end.at) };
                    ui.painter().add(wire(a, b, theme::ACCENT));
                }
                if dropped {
                    self.drop_link(state, id, graph, target.map(|s| &s.id));
                }
            }
            // The node at the other end is gone, or the button was released elsewhere.
            _ => self.link = None,
        }
        ui.painter().set(wires, Shape::Vec(shapes));
    }

    fn drop_link(
        &mut self,
        state: &mut EditorState,
        id: GraphId,
        graph: &MaterialGraph,
        target: Option<&SocketId>,
    ) {
        let Some(link) = self.link.take() else { return };
        let mut edits = Vec::new();
        if let Some(target) = target {
            let (from, to) = if link.from_output {
                (link.end, target.clone())
            } else {
                (target.clone(), link.end)
            };
            if link.detached.as_ref() == Some(&to) {
                return;
            }
            if let Err(error) = graph.can_connect(&from, &to) {
                self.message = Some(super::sentence(&error.to_string()));
                return;
            }
            edits.push(GraphEdit::Connect { from, to });
        }
        if let Some(to) = link.detached {
            edits.insert(0, GraphEdit::Disconnect { to });
        }
        if !edits.is_empty() {
            state.command(EngineCommand::EditGraph { id, edits });
        }
    }

    fn node(
        &mut self,
        ui: &mut Ui,
        state: &mut EditorState,
        scene: &Scene,
        (graph_id, graph): (GraphId, &MaterialGraph),
        (id, node): (NodeId, &Node),
        sockets: &mut Vec<Socket>,
    ) {
        let size = self.sizes.get(&id).copied().unwrap_or(vec2(NODE_WIDTH, 60.0));
        let place = Rect::from_min_size(node.position.into(), size);
        // Below the controls of the node, so it catches only what they leave.
        let body = ui.interact(place, ui.scope_id().with(("node", id)), Sense::click_and_drag());
        if body.clicked() || body.drag_started() {
            self.selected = Some(id);
        }
        if body.dragged_by(egui::PointerButton::Primary) && body.drag_delta() != Vec2::ZERO {
            let position = (place.min + body.drag_delta()).into();
            let edits = vec![GraphEdit::MoveNode { id, position }];
            state.edit(EngineCommand::EditGraph { id: graph_id, edits });
        }

        let mut edits = Vec::new();
        let border = if self.selected == Some(id) { theme::ACCENT } else { theme::BORDER };
        let max = Rect::from_min_size(place.min, vec2(NODE_WIDTH, f32::INFINITY));
        let builder = UiBuilder::new().id_salt(("node", id)).max_rect(max);
        let shown = ui.scope_builder(builder.layout(Layout::top_down(Align::Min)), |ui| {
            egui::Frame::new()
                .fill(theme::PANEL)
                .stroke(Stroke::new(1.0, border))
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(NODE_WIDTH - 22.0);
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    let title = RichText::new(node.kind.name()).strong().color(theme::TEXT_STRONG);
                    ui.add(egui::Label::new(title).selectable(false));
                    for output in node.kind.outputs() {
                        let layout = Layout::right_to_left(Align::Center);
                        let row = ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 18.0),
                            layout,
                            |ui| {
                                ui.add(egui::Label::new(readable(output.name)).selectable(false));
                            },
                        );
                        sockets.push(Socket {
                            id: SocketId::new(id, output.name),
                            output: true,
                            ty: output.ty,
                            at: pos2(place.left() + NODE_WIDTH, row.response.rect.center().y),
                        });
                    }
                    let mut kind = node.kind.clone();
                    settings(ui, state, scene, (graph_id, id), &mut kind);
                    if kind != node.kind {
                        edits.push(GraphEdit::SetKind { id, kind });
                    }
                    for input in node.kind.inputs() {
                        let unused = matches!(&node.kind, NodeKind::Math { operation }
                            if input.name == "b" && !operation.uses_b());
                        if unused {
                            continue;
                        }
                        let linked = graph.source(id, input.name).is_some();
                        let row = ui.horizontal(|ui| {
                            ui.set_min_height(20.0);
                            ui.add(egui::Label::new(readable(input.name)).selectable(false));
                            if !linked && let Some(value) = node.value(input) {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(value) = constant(ui, input, value) {
                                        let input = SocketId::new(id, input.name);
                                        edits.push(GraphEdit::SetValue { input, value });
                                    }
                                });
                            }
                        });
                        if input.connectable {
                            sockets.push(Socket {
                                id: SocketId::new(id, input.name),
                                output: false,
                                ty: input.ty,
                                at: pos2(place.left(), row.response.rect.center().y),
                            });
                        }
                    }
                });
        });
        self.sizes.insert(id, shown.response.rect.size());
        for edit in edits {
            state.edit(EngineCommand::EditGraph { id: graph_id, edits: vec![edit] });
        }
    }

    /// A list of node types with a search field.
    fn add_menu(&mut self, ui: &Ui, state: &mut EditorState, id: GraphId, graph: &MaterialGraph) {
        let Some(menu) = &mut self.menu else { return };
        let mut chosen = None;
        let area = egui::Area::new(ui.scope_id().with("add node"))
            .order(egui::Order::Foreground)
            .fixed_pos(menu.at)
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(180.0);
                    let hint = TextEdit::singleline(&mut menu.filter).hint_text("Search nodes");
                    let search = ui.add(hint.desired_width(f32::INFINITY));
                    if menu.fresh {
                        search.request_focus();
                    }
                    let enter = search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    let wanted = menu.filter.trim().to_lowercase();
                    let mut any = false;
                    for kind in NodeKind::all() {
                        if !kind.name().to_lowercase().contains(&wanted) {
                            continue;
                        }
                        let button = Button::new(kind.name()).frame_when_inactive(false);
                        let size = vec2(ui.available_width(), 20.0);
                        if ui.add(button.min_size(size)).clicked() || (enter && !any) {
                            chosen = Some(kind);
                        }
                        any = true;
                    }
                    if !any {
                        ui.weak("No node has this name.");
                    }
                });
            });
        let outside = ui.input(|i| {
            i.key_pressed(Key::Escape)
                || (i.pointer.any_pressed()
                    && i.pointer.latest_pos().is_some_and(|p| !area.response.rect.contains(p)))
        });
        let close = (outside && !menu.fresh) || chosen.is_some();
        menu.fresh = false;
        let position = menu.canvas.into();
        if let Some(kind) = chosen {
            let next = graph.nodes().map(|(id, _)| id.0).max().unwrap_or(0) + 1;
            let node = Node { position, ..Node::new(kind) };
            let edits = vec![GraphEdit::AddNode { id: Some(NodeId(next)), node }];
            state.command(EngineCommand::EditGraph { id, edits });
            self.selected = Some(NodeId(next));
        }
        if close {
            self.menu = None;
        }
    }
}

fn remove(graph: GraphId, node: NodeId) -> EngineCommand {
    EngineCommand::EditGraph { id: graph, edits: vec![GraphEdit::RemoveNode { id: node }] }
}

fn wire(a: Pos2, b: Pos2, color: Color32) -> Shape {
    let reach = ((b.x - a.x).abs() * 0.5).clamp(24.0, 120.0);
    let points = [a, a + vec2(reach, 0.0), b - vec2(reach, 0.0), b];
    let stroke = Stroke::new(2.0, color);
    CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke).into()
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
