//! What the pointer and keyboard do in the viewport of the studio.

use aether_core::dcc::sculpt::{BrushKind, SculptSurface};
use aether_core::dcc::{
    Combine, DccOp, DeleteWhat, Picker, SelectAction, SelectMode, UnwrapMethod, index_of,
};
use aether_core::glam::{Affine3A, Vec2, Vec3};
use aether_core::{EntityId, Scene};
use egui::{
    Color32, Key, KeyboardShortcut, Modifiers, PointerButton, Pos2, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, Ui, pos2,
};

use super::modal::Progress;
use super::{StudioMode, Tool, rigging, screen_view, shelf};
use crate::gizmo::{Projector, on_plane};
use crate::state::{EditorState, UiContext};
use crate::theme;

const PICK_REACH: f32 = 12.0;

/// Handles the pointer. Returns false if the usual object tools shall do it.
pub(crate) fn viewport(
    ui: &Ui,
    state: &mut EditorState,
    cx: &UiContext<'_>,
    response: &Response,
    projector: &Projector,
) -> bool {
    let (primary, secondary, down) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.button_pressed(PointerButton::Secondary),
            i.pointer.any_down() || i.pointer.any_released(),
        )
    });
    if state.studio.modal.is_some() {
        run_modal(ui, state, response, projector, primary, secondary);
        return true;
    }
    if state.studio.press_used {
        // The click that ended an operator must not select anything.
        state.studio.press_used = down;
        return true;
    }
    let scene = cx.bus.scene();
    let Some(id) = state.studio_mesh() else { return false };
    let Some(world) = scene.world_transform(id) else { return false };
    if world.matrix3.determinant().abs() < 1e-12 {
        return true;
    }
    match state.studio.mode {
        StudioMode::Object => return false,
        StudioMode::Edit | StudioMode::Uv => {
            select(ui, state, scene, id, &world, response, projector);
        }
        StudioMode::Sculpt => sculpt(ui, state, scene, id, &world, response, projector, primary),
        StudioMode::Rig => rigging::viewport(ui, state, scene, id, response, projector, primary),
    }
    true
}

fn run_modal(
    ui: &Ui,
    state: &mut EditorState,
    response: &Response,
    projector: &Projector,
    primary: bool,
    secondary: bool,
) {
    state.interacting = true;
    let snap = ui.input(|i| i.modifiers.command);
    let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|p| projector.rect.contains(*p));
    let Some(modal) = &mut state.studio.modal else { return };
    let gesture = modal.gesture;
    if let Some(pointer) = pointer
        && let Some(command) = modal.update(projector, pointer, snap)
    {
        state.gesture_command(command, gesture);
    }
    let Some(modal) = &mut state.studio.modal else { return };
    let inside = response.contains_pointer();
    let progress = match pointer {
        Some(_) if secondary && inside => Progress::Cancelled,
        Some(pointer) if primary && inside => modal.click(pointer),
        _ => Progress::Running,
    };
    state.studio.press_used |= (primary || secondary) && inside;
    end_modal(state, progress);
}

fn end_modal(state: &mut EditorState, progress: Progress) {
    match progress {
        Progress::Running => {}
        Progress::Confirmed => state.finish_modal(),
        Progress::Cancelled => state.cancel_modal(),
    }
}

fn combine(modifiers: Modifiers, click: bool) -> Combine {
    match (modifiers.shift, modifiers.command) {
        (_, true) => Combine::Remove,
        (true, false) if click => Combine::Toggle,
        (true, false) => Combine::Add,
        _ => Combine::Replace,
    }
}

/// Clicks and rectangles select mesh elements.
fn select(
    ui: &Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    world: &Affine3A,
    response: &Response,
    projector: &Projector,
) {
    let (Some(mesh), Some(triangles)) = (scene.editable_mesh(id), scene.render_mesh(id)) else {
        return;
    };
    let modifiers = ui.input(|i| i.modifiers);
    let local = |p: Pos2| {
        let p = p - projector.rect.min;
        Vec2::new(p.x, p.y)
    };
    if response.drag_started_by(PointerButton::Primary) && !modifiers.alt {
        state.studio.box_start = ui.input(|i| i.pointer.press_origin());
    }
    let end = response.interact_pointer_pos();
    let area = state.studio.box_start.zip(end).map(|(a, b)| Rect::from_two_pos(a, b));
    if let Some(area) = area {
        state.interacting = true;
        ui.painter_at(projector.rect).rect(
            area,
            0.0,
            theme::ACCENT.gamma_multiply(0.12),
            Stroke::new(1.0, theme::ACCENT),
            StrokeKind::Inside,
        );
    }
    let boxed = area.filter(|_| response.drag_stopped_by(PointerButton::Primary));
    let clicked = response.interact_pointer_pos().filter(|_| response.clicked());
    if !ui.input(|i| i.pointer.primary_down()) {
        state.studio.box_start = None;
    }
    if boxed.is_none() && clicked.is_none() {
        return;
    }

    let view = screen_view(projector, world);
    if !matches!(&state.studio.picker, Some((of, p)) if *of == id && p.matches(&triangles)) {
        state.studio.picker = Some((id, Picker::new(&triangles)));
    }
    let Some((_, picker)) = &state.studio.picker else { return };
    let x_ray = state.studio.x_ray;
    let action = if let Some(area) = boxed {
        let corners = [local(area.min), local(area.max)];
        let found = picker.elements_in(&mesh, &triangles, &view, corners, x_ray);
        SelectAction::pick(mesh.mode(), found, combine(modifiers, false))
    } else {
        let Some(pointer) = clicked.map(local) else { return };
        let how = combine(modifiers, true);
        if modifiers.alt {
            // A loop of edges, whatever is being selected.
            let edge = picker.edge_at(&mesh, &triangles, &view, pointer, PICK_REACH, x_ray);
            match edge {
                Some(edge) => SelectAction::EdgeLoop { edge, combine: how },
                None => return,
            }
        } else {
            match picker.element_at(&mesh, &triangles, &view, pointer, PICK_REACH, x_ray) {
                Some(found) => SelectAction::pick(mesh.mode(), vec![found], how),
                None if how == Combine::Replace => SelectAction::None,
                None => return,
            }
        }
    };
    drop((mesh, triangles));
    state.edit_mesh(DccOp::Select(action));
}

/// The brush follows the surface while the button is held; the stroke becomes one command.
#[expect(clippy::too_many_arguments, reason = "all are parts of one frame of input")]
fn sculpt(
    ui: &Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    world: &Affine3A,
    response: &Response,
    projector: &Projector,
    pressed: bool,
) {
    let (Some(mesh), Some(triangles)) = (scene.editable_mesh(id), scene.render_mesh(id)) else {
        return;
    };
    let studio = &mut state.studio;
    // Undo and other edits change the mesh behind the working copy.
    let usable = match &mut studio.surface {
        Some((of, surface)) => {
            *of == id && (surface.is_stroking() || surface.matches(&mesh) || surface.sync(&mesh))
        }
        None => false,
    };
    if !usable {
        studio.surface = Some((id, SculptSurface::new(&mesh, &triangles)));
    }
    let Some((_, surface)) = &mut studio.surface else { return };

    let to_local = world.inverse();
    let (modifiers, held, latest) =
        ui.input(|i| (i.modifiers, i.pointer.primary_down(), i.pointer.latest_pos()));
    let Some(pointer) = latest else { return };
    let ray = projector.ray(pointer);
    let origin = to_local.transform_point3(ray.origin);
    let direction = to_local.transform_vector3(ray.direction).normalize();
    let plane_normal = (world.matrix3.transpose() * projector.view.forward()).normalize();
    let scale = to_local.matrix3.determinant().abs().cbrt();
    let mut brush = studio.brush;
    brush.radius *= scale;
    if modifiers.shift {
        brush.kind = BrushKind::Smooth;
    }
    brush.invert ^= modifiers.command;

    let mut stroke = None;
    if surface.is_stroking() {
        if held {
            let point = match studio.grab_plane {
                Some((at, normal)) => {
                    let ray = aether_core::picking::Ray { origin, direction };
                    on_plane(&ray, at, normal)
                }
                None => surface.raycast(origin, direction).map(|t| origin + direction * t),
            };
            if let Some(point) = point {
                surface.extend(point);
            }
        } else {
            stroke = surface.finish();
            studio.grab_plane = None;
        }
        state.interacting = true;
    } else if pressed
        && response.contains_pointer()
        && !modifiers.alt
        && let Some(t) = surface.raycast(origin, direction)
    {
        let point = origin + direction * t;
        studio.grab_plane = (brush.kind == BrushKind::Grab).then_some((point, plane_normal));
        if let Err(message) = surface.begin(brush, point) {
            studio.message = Some(super::sentence(message));
        }
    }

    // The ring lies on the surface under the pointer.
    if response.contains_pointer() || state.interacting {
        let hit = surface.raycast(origin, direction).map(|t| origin + direction * t);
        if let Some(point) = hit {
            let normal = surface.normal_near(point, brush.radius * 0.4).normalize_or(Vec3::Y);
            ring(ui, projector, world, point, normal, brush.radius, brush.invert);
        }
    }
    drop((mesh, triangles));
    if let Some(stroke) = stroke {
        state.command(aether_core::EngineCommand::Dcc(aether_core::DccCommand {
            id,
            op: DccOp::SculptStroke(stroke),
        }));
    }
}

pub(super) fn ring(
    ui: &Ui,
    projector: &Projector,
    world: &Affine3A,
    center: Vec3,
    normal: Vec3,
    radius: f32,
    inverted: bool,
) {
    const STEPS: usize = 48;
    let (u, v) = normal.any_orthonormal_pair();
    let point = |i: usize| {
        let (sin, cos) = (i as f32 / STEPS as f32 * std::f32::consts::TAU).sin_cos();
        projector.screen_position(world.transform_point3(center + (u * cos + v * sin) * radius))
    };
    let Some(points) = (0..STEPS).map(point).collect::<Option<Vec<Pos2>>>() else { return };
    let color = if inverted { theme::AXES[2] } else { theme::ACCENT };
    let painter = ui.painter_at(projector.rect);
    painter
        .add(Shape::closed_line(points.clone(), Stroke::new(3.0, Color32::from_black_alpha(90))));
    painter.add(Shape::closed_line(points, Stroke::new(1.6, color)));
    let tip = world.transform_point3(center + normal * radius * 0.35);
    if let (Some(a), Some(b)) =
        (projector.screen_position(world.transform_point3(center)), projector.screen_position(tip))
    {
        painter.line_segment([a, b], Stroke::new(1.6, color));
        painter.circle_filled(a, 2.0, color);
    }
}

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::COMMAND;

/// Returns true if no other shortcut may run.
pub(super) fn shortcuts(ctx: &egui::Context, state: &mut EditorState, cx: &UiContext<'_>) -> bool {
    if let Some(modal) = &mut state.studio.modal {
        let progress = modal.keys(ctx);
        end_modal(state, progress);
        return true;
    }
    let scene = cx.bus.scene();
    let pressed = |modifiers, key| {
        ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
    };
    if state.sculpted().is_some_and(|(_, s)| s.is_stroking()) {
        if pressed(NONE, Key::Escape)
            && let Some((_, surface)) = &mut state.studio.surface
        {
            surface.cancel();
            state.studio.press_used = true;
        }
        return true;
    }
    if state.studio.rig.is_stroking() {
        if pressed(NONE, Key::Escape) {
            rigging::cancel(state);
        }
        return true;
    }
    if state.studio.nodes.shortcuts(ctx, scene, state.selection, &mut state.actions) {
        return false;
    }
    if pressed(NONE, Key::Tab) {
        // Otherwise the key also moves the focus between widgets.
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        let mode = match state.studio.mode {
            StudioMode::Edit => StudioMode::Object,
            _ => StudioMode::Edit,
        };
        state.set_studio_mode(mode, scene);
        return false;
    }
    match state.studio.mode {
        StudioMode::Object => {
            for (key, tool) in [(Key::G, Tool::Grab), (Key::R, Tool::Rotate), (Key::S, Tool::Scale)]
            {
                if pressed(NONE, key) {
                    state.start_tool(tool, scene);
                }
            }
            if pressed(Modifiers::SHIFT, Key::D) {
                state.duplicate_selection(cx.bus);
            }
            if pressed(NONE, Key::X) {
                state.delete_selection();
            }
        }
        StudioMode::Sculpt => {
            let brush = &mut state.studio.brush;
            if pressed(NONE, Key::OpenBracket) {
                brush.radius = (brush.radius / 1.15).max(0.001);
            }
            if pressed(NONE, Key::CloseBracket) {
                brush.radius = (brush.radius * 1.15).min(100.0);
            }
            // Delete would remove the whole object, which nobody expects here.
            pressed(NONE, Key::Delete);
        }
        StudioMode::Edit | StudioMode::Uv => edit_shortcuts(state, scene, &pressed),
        StudioMode::Rig => rigging::shortcuts(state, scene, &pressed),
    }
    false
}

fn edit_shortcuts(
    state: &mut EditorState,
    scene: &Scene,
    pressed: &impl Fn(Modifiers, Key) -> bool,
) {
    // Combinations come before the plain keys, which would match them too.
    for (modifiers, key, tool) in [
        (CTRL, Key::B, Tool::Bevel),
        (CTRL, Key::R, Tool::LoopCut),
        (NONE, Key::G, Tool::Grab),
        (NONE, Key::R, Tool::Rotate),
        (NONE, Key::S, Tool::Scale),
        (NONE, Key::E, Tool::Extrude),
        (NONE, Key::I, Tool::Inset),
    ] {
        if pressed(modifiers, key) {
            state.start_tool(tool, scene);
        }
    }
    for (modifiers, key, action) in [
        (NONE, Key::Num1, SelectAction::Mode { mode: SelectMode::Vertex }),
        (NONE, Key::Num2, SelectAction::Mode { mode: SelectMode::Edge }),
        (NONE, Key::Num3, SelectAction::Mode { mode: SelectMode::Face }),
        (Modifiers::ALT, Key::A, SelectAction::None),
        (NONE, Key::A, SelectAction::All),
        (CTRL, Key::I, SelectAction::Invert),
        (CTRL, Key::Plus, SelectAction::Grow),
        (CTRL, Key::Equals, SelectAction::Grow),
        (CTRL, Key::Minus, SelectAction::Shrink),
    ] {
        if pressed(modifiers, key) {
            state.edit_mesh(DccOp::Select(action));
        }
    }
    if pressed(Modifiers::ALT, Key::Z) {
        state.studio.x_ray = !state.studio.x_ray;
    }
    if pressed(Modifiers::SHIFT, Key::N) {
        state.edit_mesh(DccOp::RecalculateNormals);
    }
    if pressed(NONE, Key::M) {
        state.edit_mesh(DccOp::MergeByDistance { distance: 0.001 });
    }
    if pressed(NONE, Key::U) {
        let (method, margin) = (UnwrapMethod::Seams, state.studio.margin);
        state.edit_mesh(DccOp::Unwrap { method, margin, uv_set: state.studio.uv_set });
    }
    if pressed(NONE, Key::X) || pressed(NONE, Key::Delete) {
        delete_selected(state, scene);
    }
}

/// Deletes the kind of element that is being selected.
pub(super) fn delete_selected(state: &mut EditorState, scene: &Scene) {
    let mode = state.selection.and_then(|id| scene.editable_mesh(id)).map(|m| m.mode());
    let what = match mode {
        Some(SelectMode::Vertex) => DeleteWhat::Vertices,
        Some(SelectMode::Edge) => DeleteWhat::Edges,
        Some(SelectMode::Face) => DeleteWhat::Faces,
        None => return,
    };
    state.edit_mesh(DccOp::Delete { what });
}

/// Selects the loop or ring through the first selected edge.
pub(super) fn select_through_edge(state: &mut EditorState, scene: &Scene, ring: bool) {
    let Some(id) = state.selection else { return };
    let edge = scene.editable_mesh(id).and_then(|m| m.selected_edges().next().map(index_of));
    let combine = Combine::Add;
    match edge {
        Some(edge) if ring => {
            state.edit_mesh(DccOp::Select(SelectAction::EdgeRing { edge, combine }));
        }
        Some(edge) => state.edit_mesh(DccOp::Select(SelectAction::EdgeLoop { edge, combine })),
        None => state.studio.message = Some("Select an edge first.".to_owned()),
    }
}

/// Hint of the running operator, or why the last edit was refused.
pub(crate) fn hint(ui: &mut Ui, state: &mut EditorState, rect: Rect) {
    let (text, color) = match (&state.studio.modal, &state.studio.message) {
        (Some(modal), None) => (modal.hint(), theme::TEXT_STRONG),
        (Some(modal), Some(message)) => (format!("{}\n{message}", modal.hint()), theme::BAD),
        (None, Some(message)) => (message.clone(), theme::BAD),
        _ => return,
    };
    let painter = ui.painter_at(rect);
    let font = egui::FontId::proportional(13.0);
    let galley = painter.layout(text, font, color, rect.width() - 60.0);
    let at = pos2(rect.center().x, rect.top() + 52.0);
    let bounds = egui::Align2::CENTER_TOP.anchor_size(at, galley.size());
    let frame = bounds.expand2(egui::vec2(10.0, 5.0));
    painter.rect_filled(frame, 6.0, Color32::from_black_alpha(200));
    painter.galley(bounds.min, galley, color);
    if state.studio.modal.is_none()
        && ui.interact(frame, ui.scope_id().with("message"), Sense::click()).clicked()
    {
        state.studio.message = None;
    }
}

/// Panel with the settings of the latest operator.
pub(crate) fn adjust_panel(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>, rect: Rect) {
    let stale = state.studio.adjustable.as_ref().is_some_and(|a| a.revision != cx.bus.revision());
    if stale {
        state.studio.adjustable = None;
    }
    if state.studio.modal.is_some() || rect.height() < 260.0 {
        return;
    }
    let Some(adjustable) = &state.studio.adjustable else { return };
    let (entity, gesture) = (adjustable.entity, adjustable.gesture);
    let mut op = adjustable.op.clone();
    let area = Rect::from_min_max(
        pos2(rect.left() + 10.0, rect.bottom() - 190.0),
        pos2(rect.left() + 250.0, rect.bottom() - 10.0),
    );
    let layout = egui::Layout::bottom_up(egui::Align::Min);
    crate::viewport::overlay(ui, area, layout, |ui| {
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(220.0);
            ui.label(egui::RichText::new(op.label()).strong().color(theme::TEXT_STRONG));
            if shelf::operator_settings(ui, &mut op) {
                let command = aether_core::DccCommand { id: entity, op };
                state.gesture_command(aether_core::EngineCommand::Dcc(command), gesture);
            }
        });
    });
}
