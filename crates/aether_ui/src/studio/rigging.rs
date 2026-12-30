//! Skeletons and weights in the studio.

use std::sync::Arc;

use aether_core::asset::Rig;
use aether_core::dcc::rigging::{
    NewBone, PaintWeights, RigEdit, WeightEdit, WeightStroke, edit_rig,
};
use aether_core::dcc::sculpt::{Bvh, Falloff};
use aether_core::glam::{Affine3A, EulerRot, Quat, Vec3};
use aether_core::{EditWeights, EngineCommand, EntityId, RigId, Scene};
use egui::{
    Align2, Button, Color32, ComboBox, DragValue, FontId, Key, Modifiers, Pos2, Response,
    ScrollArea, Slider, Stroke, TextEdit, Ui,
};

use super::pose::{self, PoseTools};
use super::scene_tools::ring;
use super::shelf::{heading, option, pair, tool};
use super::tying::{self, Tying};
use crate::animation_section::bone_choice;
use crate::gizmo::{Projector, on_plane};
use crate::state::EditorState;
use crate::theme;

const REACH: f32 = 12.0;
const BONE: Color32 = Color32::from_rgb(255, 235, 150);

/// A joint that follows the pointer.
struct Drag {
    bone: u16,
    /// Plane on which it moves, in the world.
    plane: (Vec3, Vec3),
    /// From where the pointer took hold to the joint.
    offset: Vec3,
    gesture: u64,
}

/// The mesh that is painted on, for finding what is under the pointer.
struct Surface {
    entity: EntityId,
    positions: Vec<Vec3>,
    indices: Vec<u32>,
    bvh: Bvh,
}

/// What the tools of the rig mode work on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Bones,
    Weights,
    Pose,
}

pub(super) struct RigTools {
    /// The one that tools work on. It can be out of range after bones were removed.
    bone: u16,
    pub tab: Tab,
    pub pose: PoseTools,
    keep_children: bool,
    drag: Option<Drag>,
    /// The name while it is typed.
    name: Option<(u16, String)>,

    brush: PaintWeights,
    /// In world units.
    radius: f32,
    strength: f32,
    falloff: Falloff,
    weight: f32,
    surface: Option<Surface>,
    stroke: Option<(u64, Vec<Vec3>)>,
    /// Automatic weights that are being worked out.
    pub tying: Option<Tying>,
    /// Which scene is open, by [`aether_core::CommandBus::scenes_opened`].
    pub scene: u64,
}

impl Default for RigTools {
    fn default() -> Self {
        Self {
            bone: 0,
            tab: Tab::Bones,
            pose: PoseTools::default(),
            keep_children: false,
            drag: None,
            name: None,
            brush: PaintWeights::Add,
            radius: 0.15,
            strength: 0.5,
            falloff: Falloff::Smooth,
            weight: 1.0,
            surface: None,
            stroke: None,
            tying: None,
            scene: 0,
        }
    }
}

impl RigTools {
    /// Lets go of everything that belongs to the mesh.
    pub fn leave(&mut self) {
        (self.drag, self.stroke, self.surface, self.name) = (None, None, None, None);
        self.pose.leave();
    }

    pub fn choose(&mut self, bone: u16) {
        (self.bone, self.name) = (bone, None);
    }

    pub fn is_stroking(&self) -> bool {
        self.stroke.is_some() || self.drag.is_some() || self.pose.is_dragging()
    }
}

/// The skeleton that moves a mesh.
pub(super) struct Skeleton {
    pub id: RigId,
    pub rig: Arc<Rig>,
    /// From the model to the world while the mesh rests.
    pub world: Affine3A,
    pub places: Vec<Affine3A>,
}

impl Skeleton {
    pub fn of(scene: &Scene, id: EntityId) -> Option<Self> {
        let skinned = scene.skin(id)?;
        let rig = scene.rig(skinned.rig)?.rig.clone();
        let to_mesh = rig.skins.get(skinned.skin as usize)?.to_mesh;
        let world = scene.world_transform(id)? * to_mesh;
        let places = rig.rest_places();
        Some(Self { id: skinned.rig, rig, world, places })
    }

    pub fn at(&self, bone: usize) -> Vec3 {
        (self.world * self.places[bone]).translation.into()
    }

    /// The joint under the pointer.
    pub fn nearest(&self, projector: &Projector, pointer: Pos2) -> Option<usize> {
        let far = |bone: usize| {
            let at = projector.screen_position(self.at(bone))?;
            Some((at.distance(pointer), bone))
        };
        let all = (0..self.places.len()).filter_map(far);
        all.min_by(|a, b| a.0.total_cmp(&b.0)).filter(|(far, _)| *far <= REACH).map(|n| n.1)
    }

    fn above(&self, bone: u16) -> Affine3A {
        let parent = self.rig.bones[usize::from(bone)].parent;
        parent.map_or(Affine3A::IDENTITY, |p| self.places[usize::from(p)])
    }

    pub fn chosen(&self, state: &EditorState) -> u16 {
        state.studio.rig.bone.min(self.rig.bones.len() as u16 - 1)
    }

    fn edit(&self, edit: RigEdit) -> EngineCommand {
        EngineCommand::EditRig { id: self.id, edits: vec![edit] }
    }

    /// A name that no bone has yet.
    fn free_name(&self) -> String {
        let names = std::iter::once("Bone".to_owned()).chain((2..).map(|i| format!("Bone {i}")));
        names.into_iter().find(|n| self.rig.bone_named(n).is_none()).unwrap_or_default()
    }
}

/// The bone whose weights the viewport shows.
pub(super) fn shown_bone(state: &EditorState, scene: &Scene, id: EntityId) -> Option<u16> {
    let skeleton = Skeleton::of(scene, id).filter(|_| state.studio.rig.tab == Tab::Weights)?;
    Some(skeleton.chosen(state))
}

// ---- viewport ------------------------------------------------------------------------

pub(super) fn viewport(
    ui: &Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    response: &Response,
    projector: &Projector,
    pressed: bool,
) {
    let Some(mut skeleton) = Skeleton::of(scene, id) else { return };
    match state.studio.rig.tab {
        Tab::Bones => move_joints(ui, state, &skeleton, response, projector, pressed),
        Tab::Weights => {
            paint(ui, state, scene, id, response, projector, pressed, skeleton.chosen(state));
        }
        Tab::Pose => {
            let posed = pose::viewport(ui, state, scene, id, response, projector, pressed);
            skeleton = posed.unwrap_or(skeleton);
        }
    }
    draw(ui, state, &skeleton, projector);
}

fn move_joints(
    ui: &Ui,
    state: &mut EditorState,
    skeleton: &Skeleton,
    response: &Response,
    projector: &Projector,
    pressed: bool,
) {
    let (held, latest, alt) =
        ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos(), i.modifiers.alt));
    let Some(pointer) = latest else { return };
    let ray = projector.ray(pointer);
    if !held {
        state.studio.rig.drag = None;
    }
    if let Some(drag) = &state.studio.rig.drag {
        state.interacting = true;
        let bone = drag.bone;
        // Undo from elsewhere may have taken the bone away.
        if usize::from(bone) >= skeleton.places.len()
            || !ui.input(|i| i.pointer.is_decidedly_dragging())
        {
            return;
        }
        let Some(at) = on_plane(&ray, drag.plane.0, drag.plane.1) else { return };
        let to_parent = (skeleton.world * skeleton.above(bone)).inverse();
        let translation = to_parent.transform_point3(at + drag.offset);
        if translation.is_finite() {
            let gesture = drag.gesture;
            let edit = RigEdit::SetRest {
                bone,
                translation: Some(translation),
                rotation: None,
                scale: None,
                keep_children: state.studio.rig.keep_children,
            };
            state.gesture_command(skeleton.edit(edit), gesture);
        }
        return;
    }
    if !(pressed && response.contains_pointer() && !alt) {
        return;
    }
    let Some(bone) = skeleton.nearest(projector, pointer) else { return };
    let joint = skeleton.at(bone);
    let plane = (joint, projector.view.forward());
    let offset = on_plane(&ray, plane.0, plane.1).map_or(Vec3::ZERO, |hold| joint - hold);
    let gesture = state.new_gesture();
    state.studio.rig.bone = bone as u16;
    state.studio.rig.drag = Some(Drag { bone: bone as u16, plane, offset, gesture });
}

/// Each frame runs the whole stroke so far again, in place of the one before.
#[expect(clippy::too_many_arguments, reason = "all are parts of one frame of input")]
fn paint(
    ui: &Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    response: &Response,
    projector: &Projector,
    pressed: bool,
    bone: u16,
) {
    let (Some(triangles), Some(world)) = (scene.render_mesh(id), scene.world_transform(id)) else {
        return;
    };
    let tools = &mut state.studio.rig;
    let is_known = tools.surface.as_ref().is_some_and(|s| {
        s.entity == id && s.positions == triangles.positions && s.indices == triangles.indices
    });
    if !is_known {
        let (positions, indices) = (triangles.positions.clone(), triangles.indices.clone());
        let bvh = Bvh::new(&positions, &indices);
        tools.surface = Some(Surface { entity: id, positions, indices, bvh });
    }
    let Some(surface) = &tools.surface else { return };
    let (modifiers, held, latest) =
        ui.input(|i| (i.modifiers, i.pointer.primary_down(), i.pointer.latest_pos()));
    let Some(pointer) = latest else { return };
    if !held {
        tools.stroke = None;
    }
    let to_local = world.inverse();
    let ray = projector.ray(pointer);
    let origin = to_local.transform_point3(ray.origin);
    let direction = to_local.transform_vector3(ray.direction).normalize();
    let (positions, indices) = (&surface.positions, &surface.indices);
    let hit = surface.bvh.raycast(positions, indices, origin, direction, f32::INFINITY);
    let radius = tools.radius * to_local.matrix3.determinant().abs().cbrt();
    let brush = match (modifiers.shift, modifiers.command, tools.brush) {
        (true, ..) => PaintWeights::Smooth,
        (_, true, PaintWeights::Add) => PaintWeights::Subtract,
        (_, true, PaintWeights::Subtract) => PaintWeights::Add,
        (.., brush) => brush,
    };
    if let Some(hit) = hit {
        let point = origin + direction * hit.t;
        let corners = &indices[hit.triangle as usize * 3..][..3];
        let [a, b, c] = [0, 1, 2].map(|i| positions[corners[i] as usize]);
        let normal = (b - a).cross(c - a).normalize_or(Vec3::Y);
        let subtracts = brush == PaintWeights::Subtract;
        ring(ui, projector, &world, point, normal, radius, subtracts);
        let starts = pressed && response.contains_pointer() && !modifiers.alt;
        let is_new = match &tools.stroke {
            // Close points would only make the stroke slow.
            Some((_, points)) => points.last().is_none_or(|p| p.distance(point) > radius * 0.15),
            None => starts,
        };
        if is_new {
            let (gesture, mut points) = match state.studio.rig.stroke.take() {
                Some(stroke) => stroke,
                None => (state.new_gesture(), Vec::new()),
            };
            points.push(point);
            let RigTools { strength, falloff, .. } = state.studio.rig;
            let stroke = WeightStroke { brush, radius, strength, falloff, points: points.clone() };
            let change = WeightEdit::Paint(stroke);
            let command = EngineCommand::EditWeights(EditWeights { id, bone, change });
            state.gesture_command(command, gesture);
            state.studio.rig.stroke = Some((gesture, points));
        }
    }
    state.interacting |= state.studio.rig.stroke.is_some();
}

/// A line from each bone to its parent, and a dot at each joint.
fn draw(ui: &Ui, state: &EditorState, skeleton: &Skeleton, projector: &Projector) {
    let painter = ui.painter_at(projector.rect);
    let chosen = usize::from(skeleton.chosen(state));
    let at = |bone: usize| projector.screen_position(skeleton.at(bone));
    let color = |is_chosen: bool| if is_chosen { theme::ACCENT } else { BONE };
    for (i, bone) in skeleton.rig.bones.iter().enumerate() {
        let Some(end) = at(i) else { continue };
        let parent = bone.parent.map(usize::from);
        if let Some(start) = parent.and_then(at) {
            // Wide where it starts, so that its direction shows.
            let side = (end - start).normalized().rot90() * 4.0;
            let shape = vec![start + side, end, start - side];
            let is_chosen = parent == Some(chosen);
            let fill = color(is_chosen).gamma_multiply(0.35);
            painter.add(egui::Shape::convex_polygon(
                shape,
                fill,
                Stroke::new(1.0, color(is_chosen)),
            ));
        }
    }
    let dot = |at: Pos2, is_chosen: bool| {
        painter.circle_filled(
            at,
            if is_chosen { 6.0 } else { 4.5 },
            Color32::from_black_alpha(180),
        );
        painter.circle_filled(at, if is_chosen { 4.5 } else { 3.0 }, color(is_chosen));
    };
    (0..skeleton.places.len()).filter_map(at).for_each(|p| dot(p, false));
    if let Some(p) = at(chosen) {
        dot(p, true);
        let name = &skeleton.rig.bones[chosen].name;
        let place = p + egui::vec2(9.0, -4.0);
        painter.text(place, Align2::LEFT_BOTTOM, name, FontId::proportional(12.0), theme::ACCENT);
    }
}

// ---- keys ----------------------------------------------------------------------------

pub(super) fn shortcuts(
    state: &mut EditorState,
    scene: &Scene,
    pressed: &impl Fn(Modifiers, Key) -> bool,
) {
    let none = Modifiers::NONE;
    if state.studio.rig.tab == Tab::Pose {
        return pose::shortcuts(state, scene, pressed);
    }
    let radius = &mut state.studio.rig.radius;
    if pressed(none, Key::OpenBracket) {
        *radius = (*radius / 1.15).max(0.001);
    }
    if pressed(none, Key::CloseBracket) {
        *radius = (*radius * 1.15).min(100.0);
    }
    // Delete would remove the whole object, which nobody expects here.
    let [adds, removes] =
        [pressed(none, Key::E), pressed(none, Key::X) | pressed(none, Key::Delete)];
    let skeleton = state.selection.and_then(|id| Skeleton::of(scene, id));
    if let Some(skeleton) = skeleton.filter(|_| state.studio.rig.tab == Tab::Bones) {
        if adds {
            add_bone(state, &skeleton);
        } else if removes {
            remove_bone(state, &skeleton);
        }
    }
}

/// Takes back what the pointer is doing. Returns whether it did anything.
pub(super) fn cancel(state: &mut EditorState) -> bool {
    let tools = &mut state.studio.rig;
    let drag = tools.drag.take().map(|d| d.gesture);
    let gesture = drag.or(tools.stroke.take().map(|s| s.0)).or(pose::cancel(&mut tools.pose));
    let Some(gesture) = gesture else { return false };
    state.actions.push(crate::state::UiAction::CancelGesture(gesture));
    state.studio.press_used = true;
    true
}

/// Goes on from the chosen bone in its direction.
fn add_bone(state: &mut EditorState, skeleton: &Skeleton) {
    let parent = skeleton.chosen(state);
    let place = skeleton.places[usize::from(parent)];
    let along = match skeleton.rig.bones[usize::from(parent)].parent {
        Some(p) => Vec3::from(place.translation - skeleton.places[usize::from(p)].translation),
        None => Vec3::Y * 0.25,
    };
    let translation = place.inverse().transform_vector3(along);
    let new = NewBone {
        name: skeleton.free_name(),
        parent: Some(parent),
        translation: if translation.is_finite() { translation } else { Vec3::Y },
        rotation: Quat::IDENTITY,
    };
    state.command(skeleton.edit(RigEdit::AddBone(new)));
    state.studio.rig.bone = skeleton.rig.bones.len() as u16;
    state.studio.rig.name = None;
}

fn remove_bone(state: &mut EditorState, skeleton: &Skeleton) {
    let bone = skeleton.chosen(state);
    state.command(skeleton.edit(RigEdit::RemoveBone { bone }));
    state.studio.rig.bone = skeleton.rig.bones[usize::from(bone)].parent.unwrap_or(0);
    state.studio.rig.name = None;
}

// ---- shelf ---------------------------------------------------------------------------

pub(super) fn shelf(ui: &mut Ui, state: &mut EditorState, scene: &Scene) {
    let Some(id) = state.selection else { return };
    let Some(skeleton) = Skeleton::of(scene, id) else {
        return without_skeleton(ui, state, scene, id);
    };
    ui.add_space(6.0);
    let tabs = [(Tab::Bones, "Bones"), (Tab::Weights, "Weights"), (Tab::Pose, "Pose")];
    ui.columns(3, |columns| {
        for (ui, (tab, name)) in columns.iter_mut().zip(tabs) {
            if option(ui, state.studio.rig.tab == tab, name).clicked() {
                state.studio.rig.tab = tab;
            }
        }
    });
    heading(ui, "Skeleton");
    list(ui, state, &skeleton);
    match state.studio.rig.tab {
        Tab::Bones => bone_settings(ui, state, &skeleton),
        Tab::Weights => paint_settings(ui, state, id, &skeleton),
        Tab::Pose => return pose::settings(ui, state, scene, id),
    }
    heading(ui, "Start over");
    if !progress(ui, state, id) && tool(ui, "Automatic weights", "") {
        tying::start(state, scene, id, tying::Skeleton::Known(skeleton.id));
    }
    ui.weak("Each bone takes the surface near it. This replaces painted weights.");
}

/// Shows how far automatic weights are. Returns whether there are any on their way.
fn progress(ui: &mut Ui, state: &mut EditorState, id: EntityId) -> bool {
    let Some(tying) = state.studio.rig.tying.as_ref().filter(|t| t.entity == id) else {
        return false;
    };
    ui.add(egui::ProgressBar::new(tying.progress()).text("Finding weights"));
    if tool(ui, "Cancel", "") {
        state.studio.rig.tying = None;
    }
    true
}

fn without_skeleton(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    heading(ui, "Skeleton");
    ui.weak("This mesh has no skeleton yet.");
    if progress(ui, state, id) {
        return;
    }
    if tool(ui, "New skeleton", "") {
        let bounds = scene.render_mesh(id).map(|mesh| {
            let far = (Vec3::INFINITY, Vec3::NEG_INFINITY);
            mesh.positions.iter().fold(far, |(a, b), p| (a.min(*p), b.max(*p)))
        });
        let (min, max) = bounds.filter(|(a, b)| a.is_finite() && b.is_finite()).unwrap_or_default();
        let bone = |name: &str, parent, translation| NewBone {
            name: name.to_owned(),
            parent,
            translation,
            rotation: Quat::IDENTITY,
        };
        let up = Vec3::Y * (max.y - min.y) / 2.0;
        let root = ((min + max) / 2.0).with_y(min.y);
        let bones = vec![bone("Root", None, root), bone("Bone", Some(0), up)];
        let name = scene.name(id).map(|n| n.to_string()).unwrap_or_default();
        tying::start(state, scene, id, tying::Skeleton::New { name, bones });
    }
    if scene.rigs().next().is_some() {
        heading(ui, "Tie to a skeleton of the scene");
    }
    for (rig, asset) in scene.rigs() {
        if tool(ui, &asset.name, "") {
            tying::start(state, scene, id, tying::Skeleton::Known(rig));
        }
    }
}

/// Bones below their parents, with the depth of each.
fn tree(rig: &Rig) -> Vec<(u16, usize)> {
    let mut children = vec![Vec::new(); rig.bones.len()];
    let mut open: Vec<(u16, usize)> = Vec::new();
    for (i, bone) in (0u16..).zip(&rig.bones) {
        match bone.parent {
            Some(parent) => children[usize::from(parent)].push(i),
            None => open.push((i, 0)),
        }
    }
    open.reverse();
    let mut out = Vec::with_capacity(rig.bones.len());
    while let Some((bone, depth)) = open.pop() {
        out.push((bone, depth));
        open.extend(children[usize::from(bone)].iter().rev().map(|&b| (b, depth + 1)));
    }
    out
}

fn list(ui: &mut Ui, state: &mut EditorState, skeleton: &Skeleton) {
    let chosen = skeleton.chosen(state);
    let bones = tree(&skeleton.rig);
    egui::Frame::new().fill(theme::BACKGROUND).corner_radius(4).inner_margin(4).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let height = 18.0;
        ScrollArea::vertical().id_salt("bones").max_height(180.0).show_rows(
            ui,
            height,
            bones.len(),
            |ui, rows| {
                for &(bone, depth) in &bones[rows] {
                    ui.horizontal(|ui| {
                        ui.set_height(height);
                        ui.add_space(depth.min(10) as f32 * 9.0);
                        let name = &skeleton.rig.bones[usize::from(bone)].name;
                        let row = Button::selectable(bone == chosen, name).truncate();
                        if ui.add(row).clicked() {
                            state.studio.rig.bone = bone;
                            state.studio.rig.name = None;
                        }
                    });
                }
            },
        );
    });
}

/// Three numbers side by side. Returns whether one has changed.
pub(super) fn vector_row(ui: &mut Ui, label: &str, values: &mut Vec3, speed: f32) -> bool {
    let mut changed = false;
    ui.label(label);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.columns(3, |columns| {
            for (ui, axis) in columns.iter_mut().zip(0..3) {
                let field = DragValue::new(&mut values[axis]).speed(speed).max_decimals(3);
                let size = egui::vec2(ui.available_width(), 20.0);
                changed |= ui.add_sized(size, field.update_while_editing(false)).changed();
            }
        });
    });
    changed
}

fn bone_settings(ui: &mut Ui, state: &mut EditorState, skeleton: &Skeleton) {
    let bone = skeleton.chosen(state);
    let current = &skeleton.rig.bones[usize::from(bone)];
    if tool(ui, "Add bone", "E") {
        add_bone(state, skeleton);
    }
    if tool(ui, "Remove bone", "X") {
        remove_bone(state, skeleton);
    }
    heading(ui, "Name and parent");
    let mut name = match &state.studio.rig.name {
        Some((of, name)) if *of == bone => name.clone(),
        _ => current.name.clone(),
    };
    let field = ui.add(TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
    if field.changed() {
        state.studio.rig.name = Some((bone, name.clone()));
    }
    if field.lost_focus() {
        state.studio.rig.name = None;
        if name != current.name {
            state.command(skeleton.edit(RigEdit::RenameBone { bone, name }));
        }
    }
    let mut parent = current.parent;
    if bone_choice(ui, "parent of bone", &mut parent, &skeleton.rig, Some("No parent")) {
        let edit = RigEdit::SetParent { bone, parent };
        // It can have another number afterwards.
        if let Ok(edited) = edit_rig(&skeleton.rig, std::slice::from_ref(&edit)) {
            state.studio.rig.bone = edited.homes[usize::from(bone)].bone;
        }
        state.studio.rig.name = None;
        state.command(skeleton.edit(edit));
    }
    heading(ui, "Place, from its parent");
    let mut translation = current.rest.translation;
    let (y, x, z) = current.rest.rotation.to_euler(EulerRot::YXZ);
    let mut degrees = Vec3::new(x, y, z).map(f32::to_degrees);
    let moved = vector_row(ui, "Position", &mut translation, 0.005);
    let turned = vector_row(ui, "Rotation", &mut degrees, 0.5);
    if moved || turned {
        let r = degrees.map(f32::to_radians);
        let rotation = turned.then(|| Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z));
        let edit = RigEdit::SetRest {
            bone,
            translation: moved.then_some(translation),
            rotation,
            scale: None,
            keep_children: state.studio.rig.keep_children,
        };
        state.edit(skeleton.edit(edit));
    }
    ui.checkbox(&mut state.studio.rig.keep_children, "Children stay")
        .on_hover_text("Otherwise bones below move along");
    ui.weak("Drag a joint in the viewport to move it.");
}

fn paint_settings(ui: &mut Ui, state: &mut EditorState, id: EntityId, skeleton: &Skeleton) {
    let bone = skeleton.chosen(state);
    let tools = &mut state.studio.rig;
    heading(ui, "Brush");
    ui.columns(3, |columns| {
        for (ui, brush) in columns.iter_mut().zip(PaintWeights::ALL) {
            if option(ui, tools.brush == brush, brush.name()).clicked() {
                tools.brush = brush;
            }
        }
    });
    ui.spacing_mut().slider_width = (ui.available_width() - 60.0).max(60.0);
    ui.label("Radius ([ and ])");
    ui.add(Slider::new(&mut tools.radius, 0.01..=2.0).logarithmic(true).max_decimals(3));
    ui.label("Strength");
    ui.add(Slider::new(&mut tools.strength, 0.0..=1.0).max_decimals(2));
    ComboBox::from_label("Falloff").selected_text(tools.falloff.name()).show_ui(ui, |ui| {
        for falloff in Falloff::ALL {
            ui.selectable_value(&mut tools.falloff, falloff, falloff.name());
        }
    });
    ui.weak("Ctrl inverts and Shift smooths while you paint. Esc cancels a stroke.");
    heading(ui, "Selected vertices, or all");
    ui.add(Slider::new(&mut tools.weight, 0.0..=1.0).max_decimals(2));
    let weight = tools.weight;
    let [set, clear] = pair(ui, ["Set weight", "Take away"]);
    if set || clear {
        let change = WeightEdit::Set { weight: if set { weight } else { 0.0 } };
        state.command(EngineCommand::EditWeights(EditWeights { id, bone, change }));
    }
}
