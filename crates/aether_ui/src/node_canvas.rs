//! A canvas of nodes joined by wires, for every kind of graph.

use std::collections::HashMap;

use aether_core::EngineCommand;
use aether_core::dcc::NodeId;
use aether_core::dcc::material_graph::SocketId;
use egui::{
    Align, Button, Color32, Key, KeyboardShortcut, Layout, Modifiers, Pos2, Rect, RichText, Sense,
    Shape, Stroke, TextEdit, Ui, UiBuilder, Vec2, epaint::CubicBezierShape, pos2, vec2,
};

use crate::state::{EditorState, UiAction};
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

pub(crate) struct SocketInfo {
    pub name: &'static str,
    pub color: Color32,
    pub connectable: bool,
}

/// What the canvas needs to know of a graph, and how it changes it.
pub(crate) trait CanvasGraph {
    type Edit;

    /// Every node with its place and title.
    fn nodes(&self) -> Vec<(NodeId, [f32; 2], &'static str)>;
    /// Every link, from output to input.
    fn links(&self) -> Vec<(SocketId, SocketId)>;
    fn outputs(&self, id: NodeId) -> Vec<SocketInfo>;
    fn inputs(&self, id: NodeId) -> Vec<SocketInfo>;
    /// Controls for what makes up the node itself.
    fn settings(&self, ui: &mut Ui, state: &mut EditorState, id: NodeId) -> Option<Self::Edit>;
    /// A field for what an input uses while nothing is connected.
    fn constant(&self, ui: &mut Ui, id: NodeId, input: &str) -> Option<Self::Edit>;
    fn can_connect(&self, from: &SocketId, to: &SocketId) -> Result<(), String>;
    /// Names for the "Add node" menu.
    fn kinds(&self) -> Vec<&'static str>;

    fn add(&self, kind: usize, id: NodeId, position: [f32; 2]) -> Option<Self::Edit>;
    fn remove(&self, id: NodeId) -> Self::Edit;
    fn place(&self, id: NodeId, position: [f32; 2]) -> Self::Edit;
    fn connect(&self, from: SocketId, to: SocketId) -> Self::Edit;
    fn disconnect(&self, from: SocketId, to: SocketId) -> Self::Edit;
    fn command(&self, edits: Vec<Self::Edit>) -> EngineCommand;
}

#[derive(Default)]
pub(crate) struct NodeCanvas {
    /// The visible part of the canvas; `None` fits all nodes into it.
    view: Option<Rect>,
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
    color: Color32,
    at: Pos2,
}

/// `base_color` becomes `Base color`.
fn readable(name: &str) -> String {
    let mut chars = name.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).map(|c| if c == '_' { ' ' } else { c }).collect()
}

pub(crate) fn centered(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.35);
        add(ui);
    });
}

/// Buttons that go above the canvas.
pub(crate) fn tools(
    ui: &mut Ui,
    canvas: &mut NodeCanvas,
    state: &mut EditorState,
    graph: &impl CanvasGraph,
) {
    let add = ui.button("Add node").on_hover_text("Also: right-click the canvas, or Shift+A");
    if add.clicked() {
        canvas.open_menu(add.rect.left_bottom(), None);
    }
    let delete = ui.add_enabled(canvas.selected.is_some(), Button::new("Delete node"));
    if delete.on_hover_text("X or Delete").clicked()
        && let Some(node) = canvas.selected.take()
    {
        state.command(graph.command(vec![graph.remove(node)]));
    }
    if ui.button("Show all").clicked() {
        canvas.view = None;
    }
}

impl NodeCanvas {
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Call it when nothing is shown.
    pub fn leave(&mut self) {
        self.hovered = false;
    }

    /// Keys that act on the canvas while the pointer is over it. Returns true if it is.
    pub fn shortcuts(
        &mut self,
        ctx: &egui::Context,
        graph: &impl CanvasGraph,
        actions: &mut Vec<UiAction>,
    ) -> bool {
        if !self.hovered {
            return false;
        }
        let pressed = |modifiers, key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
        };
        if (pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::X))
            && let Some(node) = self.selected.take()
        {
            let command = Box::new(graph.command(vec![graph.remove(node)]));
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

    pub fn show(&mut self, ui: &mut Ui, state: &mut EditorState, graph: &impl CanvasGraph) {
        self.hovered = false;
        let nodes = graph.nodes();
        self.selected = self.selected.filter(|&n| nodes.iter().any(|(id, ..)| *id == n));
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
            .show(ui, &mut view, |ui| self.canvas(ui, state, graph));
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
        self.add_menu(ui, state, graph);
    }

    /// The part of the canvas that shows every node, no larger than life.
    fn fit(&self, graph: &impl CanvasGraph, outer: Rect) -> Rect {
        let bounds = graph
            .nodes()
            .into_iter()
            .map(|(id, position, _)| {
                let size = self.sizes.get(&id).copied().unwrap_or(vec2(NODE_WIDTH, 230.0));
                Rect::from_min_size(position.into(), size)
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::from_min_size(Pos2::ZERO, outer.size()))
            .expand(24.0);
        let scale = (bounds.size() / outer.size()).max_elem().max(1.0);
        Rect::from_center_size(bounds.center(), outer.size() * scale)
    }

    fn canvas(&mut self, ui: &mut Ui, state: &mut EditorState, graph: &impl CanvasGraph) {
        // The wires lie below the nodes, but where they end is known only afterwards.
        let wires = ui.painter().add(Shape::Noop);
        let mut sockets = Vec::new();
        let links = graph.links();
        for node in graph.nodes() {
            self.node(ui, state, graph, node, &links, &mut sockets);
        }
        let position = |id: &SocketId, output: bool| {
            sockets.iter().find(|s| s.output == output && s.id == *id)
        };
        let mut shapes: Vec<Shape> = Vec::new();
        for (from, to) in &links {
            let moving = self
                .link
                .as_ref()
                .is_some_and(|l| l.detached.as_ref() == Some(to) && l.end == *from);
            if let (Some(a), Some(b)) = (position(from, true), position(to, false))
                && !moving
            {
                shapes.push(wire(a.at, b.at, a.color));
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
                let source = links.iter().find(|(_, to)| !socket.output && *to == socket.id);
                self.link = Some(match source {
                    Some((source, _)) => LinkDrag {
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
            ui.painter().circle(socket.at, radius, socket.color, outline);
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
                    self.drop_link(state, graph, target.map(|s| &s.id));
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
        graph: &impl CanvasGraph,
        target: Option<&SocketId>,
    ) {
        let Some(link) = self.link.take() else { return };
        let source = link.end.clone();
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
                self.message = Some(crate::studio::sentence(&error));
                return;
            }
            edits.push(graph.connect(from, to));
        }
        if let Some(to) = link.detached {
            edits.insert(0, graph.disconnect(source, to));
        }
        if !edits.is_empty() {
            state.command(graph.command(edits));
        }
    }

    fn node(
        &mut self,
        ui: &mut Ui,
        state: &mut EditorState,
        graph: &impl CanvasGraph,
        (id, position, title): (NodeId, [f32; 2], &'static str),
        links: &[(SocketId, SocketId)],
        sockets: &mut Vec<Socket>,
    ) {
        let size = self.sizes.get(&id).copied().unwrap_or(vec2(NODE_WIDTH, 60.0));
        let place = Rect::from_min_size(position.into(), size);
        // Below the controls of the node, so it catches only what they leave.
        let body = ui.interact(place, ui.scope_id().with(("node", id)), Sense::click_and_drag());
        if body.clicked() || body.drag_started() {
            self.selected = Some(id);
        }
        if body.dragged_by(egui::PointerButton::Primary) && body.drag_delta() != Vec2::ZERO {
            let position = (place.min + body.drag_delta()).into();
            state.edit(graph.command(vec![graph.place(id, position)]));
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
                    let title = RichText::new(title).strong().color(theme::TEXT_STRONG);
                    ui.add(egui::Label::new(title).selectable(false));
                    for output in graph.outputs(id) {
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
                            color: output.color,
                            at: pos2(place.left() + NODE_WIDTH, row.response.rect.center().y),
                        });
                    }
                    edits.extend(graph.settings(ui, state, id));
                    for input in graph.inputs(id) {
                        let linked =
                            links.iter().any(|(_, to)| to.node == id && to.socket == input.name);
                        let row = ui.horizontal(|ui| {
                            ui.set_min_height(20.0);
                            ui.add(egui::Label::new(readable(input.name)).selectable(false));
                            if !linked {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    edits.extend(graph.constant(ui, id, input.name));
                                });
                            }
                        });
                        if input.connectable {
                            sockets.push(Socket {
                                id: SocketId::new(id, input.name),
                                output: false,
                                color: input.color,
                                at: pos2(place.left(), row.response.rect.center().y),
                            });
                        }
                    }
                });
        });
        self.sizes.insert(id, shown.response.rect.size());
        for edit in edits {
            state.edit(graph.command(vec![edit]));
        }
    }

    /// A list of node types with a search field.
    fn add_menu(&mut self, ui: &Ui, state: &mut EditorState, graph: &impl CanvasGraph) {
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
                    for (kind, name) in graph.kinds().into_iter().enumerate() {
                        if !name.to_lowercase().contains(&wanted) {
                            continue;
                        }
                        let button = Button::new(name).frame_when_inactive(false);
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
            let next = graph.nodes().iter().map(|(id, ..)| id.0).max().unwrap_or(0) + 1;
            if let Some(edit) = graph.add(kind, NodeId(next), position) {
                state.command(graph.command(vec![edit]));
            }
            self.selected = Some(NodeId(next));
        }
        if close {
            self.menu = None;
        }
    }
}

fn wire(a: Pos2, b: Pos2, color: Color32) -> Shape {
    let reach = ((b.x - a.x).abs() * 0.5).clamp(24.0, 120.0);
    let points = [a, a + vec2(reach, 0.0), b - vec2(reach, 0.0), b];
    let stroke = Stroke::new(2.0, color);
    CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke).into()
}
