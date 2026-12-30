//! Bones and shapes are posed by hand and kept as keys of a clip. A pose is only shown until it is keyed:
//! the scene changes through commands alone.

use std::collections::BTreeMap;

use aether_animation::pose;
use aether_core::asset::Rig;
use aether_core::asset::rig::{BonePose, Channel, Clip, Morph, Property};
use aether_core::dcc::rigging::{BoneKey, ClipEdit, SAME_MOMENT, ShapeKey, key_times};
use aether_core::glam::{Affine3A, EulerRot, Mat3A, Quat, Vec3};
use aether_core::{Animator, EngineCommand, EntityId, Scene};
use egui::{
    Align2, Button, Color32, ComboBox, DragValue, FontId, Key, Modifiers, Pos2, Rect, Response,
    Sense, Slider, Stroke, TextEdit, Ui, pos2, vec2,
};

use super::rigging::{Skeleton, Tab, vector_row};
use super::shelf::{heading, pair, tool};
use crate::gizmo::{Projector, on_plane};
use crate::state::{EditorMode, EditorState};
use crate::theme;

/// Keys that are made here are at whole frames.
const FRAMES: f32 = 30.0;
/// Keys between recorded moments that are at most this many frames apart are recorded over.
const RECORDED_GAP: u32 = 6;
const TIMELINE_HEIGHT: f32 = 64.0;

/// A pose for [`aether_animation::Animations::preview_pose`].
#[derive(Clone, Debug, PartialEq)]
pub struct Posing {
    /// The one with the animator.
    pub entity: EntityId,
    pub clip: Option<u32>,
    pub seconds: f32,
    /// Bones that are not as in the clip, relative to their parents.
    pub bones: Vec<(u16, BonePose)>,
    /// Shapes that show more or less than in the clip.
    pub shapes: Vec<(u16, f32)>,
}

#[derive(Clone, Copy)]
enum Way {
    /// Turn the bone so that a joint below it points at the pointer.
    Reach { joint: usize, plane: (Vec3, Vec3), offset: Vec3 },
    /// Move a bone without a parent.
    Move { plane: (Vec3, Vec3), offset: Vec3 },
    /// Turn the bone around the direction of view.
    Roll { center: Pos2, start: f32, axis: Vec3 },
}

/// A bone that follows the pointer.
struct Drag {
    bone: u16,
    way: Way,
    /// How all was when it began.
    places: Vec<Affine3A>,
    pose: BonePose,
    gesture: u64,
}

pub(super) struct PoseTools {
    clip: Option<u32>,
    seconds: f32,
    running: bool,
    auto_key: bool,
    /// The timeline has at least this many seconds.
    length: f32,
    /// Bones that have no key for how they are now.
    changes: Vec<(u16, BonePose)>,
    /// The same for shapes.
    weights: Vec<(u16, f32)>,
    /// The shape that was changed last. The timeline shows its keys.
    shape: Option<u16>,
    drag: Option<Drag>,
    /// How the dragged bone was at each frame while the clip ran.
    recording: BTreeMap<u32, BonePose>,
    /// Keys that are dragged along the timeline: the gesture, and where they were.
    moving: Option<(u64, f32)>,
    /// The name of the clip while it is typed.
    name: Option<(u32, String)>,
    /// Where the timeline covers the viewport.
    covered: Rect,
}

impl Default for PoseTools {
    fn default() -> Self {
        Self {
            clip: None,
            seconds: 0.0,
            running: false,
            auto_key: true,
            length: 2.0,
            changes: Vec::new(),
            weights: Vec::new(),
            shape: None,
            drag: None,
            recording: BTreeMap::new(),
            moving: None,
            name: None,
            covered: Rect::NOTHING,
        }
    }
}

impl PoseTools {
    /// Lets go of what belongs to one mesh.
    pub fn leave(&mut self) {
        let Self { auto_key, length, .. } = *self;
        *self = Self { auto_key, length, ..Self::default() };
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some() || self.moving.is_some()
    }

    fn go_to(&mut self, seconds: f32) {
        let seconds = (seconds.max(0.0) * FRAMES).round() / FRAMES;
        if seconds != self.seconds {
            // An unsaved pose belongs to its moment.
            self.forget();
            self.seconds = seconds;
        }
    }

    /// Drops what has no key.
    fn forget(&mut self) {
        self.changes.clear();
        self.weights.clear();
    }

    fn change(&mut self, bone: u16, pose: BonePose) {
        self.changes.retain(|(b, _)| *b != bone);
        self.changes.push((bone, pose));
    }
}

/// The skeleton of a mesh with the clip that is worked on.
struct Subject {
    skeleton: Skeleton,
    animator: EntityId,
    clip: Option<u32>,
    /// How much of each shape shows where the clip has no keys for it.
    weights: Vec<f32>,
}

impl Subject {
    fn of(state: &EditorState, scene: &Scene, id: EntityId) -> Option<Self> {
        let skeleton = Skeleton::of(scene, id)?;
        let animator = scene.animator_of(id, scene.skin(id)?)?;
        let count = skeleton.rig.clips.len() as u32;
        let own = scene.animator(animator).and_then(|a| a.clip);
        let clip = state.studio.rig.pose.clip.or(own).unwrap_or(0);
        let clip = count.checked_sub(1).map(|last| clip.min(last));
        let set = scene.morphs(animator).unwrap_or_default();
        let weight = |m: &Morph| set.0.get(&m.name).copied().unwrap_or(m.rest);
        let weights = skeleton.rig.morphs.iter().map(weight).collect();
        Some(Self { skeleton, animator, clip, weights })
    }

    fn rig(&self) -> &Rig {
        &self.skeleton.rig
    }

    fn clip(&self) -> Option<&Clip> {
        self.rig().clips.get(self.clip? as usize)
    }

    /// Bones and shapes as the clip has them.
    fn keyed(&self, seconds: f32) -> pose::Pose {
        let mut pose = pose::Pose::default();
        pose::sample(self.rig(), self.clip, seconds, &self.weights, &mut pose);
        pose
    }

    /// Bones and shapes as they are shown.
    fn shown(&self, tools: &PoseTools) -> pose::Pose {
        let mut shown = self.keyed(tools.seconds);
        for (bone, pose) in &tools.changes {
            if let Some(bone) = shown.bones.get_mut(usize::from(*bone)) {
                *bone = *pose;
            }
        }
        for (shape, weight) in &tools.weights {
            if let Some(shape) = shown.morphs.get_mut(usize::from(*shape)) {
                *shape = *weight;
            }
        }
        shown
    }

    fn edit(&self, edits: Vec<ClipEdit>) -> EngineCommand {
        EngineCommand::EditClips { id: self.skeleton.id, edits }
    }

    fn end(&self, tools: &PoseTools) -> f32 {
        self.clip().map_or(0.0, Clip::seconds).max(tools.length)
    }
}

impl EditorState {
    /// The pose that the viewport has to show instead of the meshes at rest, if bones are being
    /// posed in the studio.
    pub fn posing(&self, scene: &Scene) -> Option<Posing> {
        let is_posing = self.mode == EditorMode::Studio
            && self.studio.mode == super::StudioMode::Rig
            && self.studio.rig.tab == Tab::Pose;
        let subject = Subject::of(self, scene, self.selection.filter(|_| is_posing)?)?;
        let tools = &self.studio.rig.pose;
        Some(Posing {
            entity: subject.animator,
            clip: subject.clip,
            seconds: tools.seconds,
            bones: tools.changes.clone(),
            shapes: tools.weights.clone(),
        })
    }

    /// Lets the clip that is being posed run on.
    pub(crate) fn advance_posing(&mut self, scene: &Scene, seconds: f32) {
        let Some(id) = self.selection.filter(|_| self.studio.rig.pose.running) else { return };
        let subject = Subject::of(self, scene, id);
        let tools = &mut self.studio.rig.pose;
        match subject.filter(|s| s.clip.is_some()) {
            Some(subject) => {
                tools.seconds = (tools.seconds + seconds).rem_euclid(subject.end(tools));
                // Only what is being recorded stays as it is.
                let held = tools.drag.as_ref().map(|d| d.bone);
                tools.changes.retain(|(bone, _)| Some(*bone) == held);
                tools.weights.clear();
            }
            None => tools.running = false,
        }
    }
}

// ---- viewport ------------------------------------------------------------------------

/// Lets bones follow the pointer. Returns the skeleton as it is posed.
pub(super) fn viewport(
    ui: &Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    response: &Response,
    projector: &Projector,
    pressed: bool,
) -> Option<Skeleton> {
    let mut subject = Subject::of(state, scene, id)?;
    let shown = subject.shown(&state.studio.rig.pose).bones;
    pose::places(&subject.skeleton.rig, &shown, &mut subject.skeleton.places);
    let (held, latest, modifiers) =
        ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos(), i.modifiers));
    if !held {
        finish(state, &subject);
    }
    let Some(pointer) = latest else { return Some(subject.skeleton) };
    if state.studio.rig.pose.drag.is_some() {
        state.interacting = true;
        if ui.input(|i| i.pointer.is_decidedly_dragging()) {
            follow(state, &subject, projector, pointer);
            let shown = subject.shown(&state.studio.rig.pose).bones;
            pose::places(&subject.skeleton.rig, &shown, &mut subject.skeleton.places);
        }
        return Some(subject.skeleton);
    }
    let is_free = !state.studio.rig.pose.covered.contains(pointer);
    if pressed && response.contains_pointer() && !modifiers.alt && is_free {
        take_hold(state, &subject, projector, pointer, modifiers.command, &shown);
    }
    Some(subject.skeleton)
}

fn take_hold(
    state: &mut EditorState,
    subject: &Subject,
    projector: &Projector,
    pointer: Pos2,
    rolls: bool,
    shown: &[BonePose],
) {
    let skeleton = &subject.skeleton;
    let Some(joint) = skeleton.nearest(projector, pointer) else { return };
    if subject.clip.is_none() {
        state.studio.message = Some("Add a clip first, which will keep the poses.".to_owned());
        return;
    }
    let at = skeleton.at(joint);
    let plane = (at, projector.view.forward());
    let offset =
        on_plane(&projector.ray(pointer), plane.0, plane.1).map_or(Vec3::ZERO, |hold| at - hold);
    let parent = skeleton.rig.bones[joint].parent;
    // A joint that is where its parent is has no direction.
    let parent = parent.filter(|&p| skeleton.at(usize::from(p)).distance(at) > 1e-5);
    let center = projector.screen_position(at).unwrap_or(pointer);
    let (bone, way) = match parent {
        _ if rolls => {
            let start = (pointer - center).angle();
            (joint as u16, Way::Roll { center, start, axis: plane.1 })
        }
        Some(parent) => (parent, Way::Reach { joint, plane, offset }),
        None => (joint as u16, Way::Move { plane, offset }),
    };
    let gesture = state.new_gesture();
    let tools = &mut state.studio.rig;
    tools.choose(bone);
    tools.pose.recording.clear();
    tools.pose.drag = Some(Drag {
        bone,
        way,
        places: skeleton.places.clone(),
        pose: shown[usize::from(bone)],
        gesture,
    });
}

/// How a bone is once the pointer has taken it somewhere.
fn dragged(
    drag: &Drag,
    skeleton: &Skeleton,
    projector: &Projector,
    pointer: Pos2,
) -> Option<BonePose> {
    let bone = usize::from(drag.bone);
    let to_model = skeleton.world.inverse();
    let place = *drag.places.get(bone)?;
    let parent = skeleton.rig.bones.get(bone)?.parent;
    let above = parent.map_or(Affine3A::IDENTITY, |p| drag.places[usize::from(p)]);
    let target = |plane: (Vec3, Vec3), offset| {
        let at = on_plane(&projector.ray(pointer), plane.0, plane.1)?;
        Some(to_model.transform_point3(at + offset))
    };
    let center = Vec3::from(place.translation);
    let turn = match drag.way {
        Way::Move { plane, offset } => {
            let translation = above.inverse().transform_point3(target(plane, offset)?);
            return translation.is_finite().then_some(BonePose { translation, ..drag.pose });
        }
        Way::Reach { joint, plane, offset } => {
            let from = Vec3::from(drag.places.get(joint)?.translation) - center;
            let to = target(plane, offset)? - center;
            Quat::from_rotation_arc(from.try_normalize()?, to.try_normalize()?)
        }
        Way::Roll { center, start, axis } => {
            // Clockwise on the screen, as seen along the axis.
            let axis = to_model.transform_vector3(axis).try_normalize()?;
            Quat::from_axis_angle(axis, (pointer - center).angle() - start)
        }
    };
    let turned = Mat3A::from_quat(turn) * place.matrix3;
    let local = Affine3A { matrix3: above.matrix3.inverse() * turned, ..Affine3A::IDENTITY };
    let (_, rotation, _) = local.to_scale_rotation_translation();
    rotation.is_finite().then(|| BonePose { rotation: rotation.normalize(), ..drag.pose })
}

fn follow(state: &mut EditorState, subject: &Subject, projector: &Projector, pointer: Pos2) {
    let tools = &mut state.studio.rig.pose;
    let Some(drag) = &tools.drag else { return };
    let Some(pose) = dragged(drag, &subject.skeleton, projector, pointer) else { return };
    let (bone, gesture) = (drag.bone, drag.gesture);
    let property = drag.property();
    tools.change(bone, pose);
    if tools.running {
        tools.recording.insert((tools.seconds * FRAMES).round() as u32, pose);
    } else if let Some(clip) = subject.clip.filter(|_| tools.auto_key) {
        let keys = ClipEdit::SetKeys {
            clip,
            time: tools.seconds,
            bones: vec![key(bone, &pose, property)],
            shapes: Vec::new(),
        };
        state.gesture_command(subject.edit(vec![keys]), gesture);
    }
}

impl Drag {
    /// What of the bone changes.
    fn property(&self) -> Property {
        match self.way {
            Way::Move { .. } => Property::Translation,
            _ => Property::Rotation,
        }
    }
}

fn key(bone: u16, pose: &BonePose, property: Property) -> BoneKey {
    BoneKey {
        bone,
        translation: (property == Property::Translation).then_some(pose.translation),
        rotation: (property == Property::Rotation).then_some(pose.rotation),
        scale: None,
    }
}

/// Ends a drag. What was recorded becomes keys, in one step.
fn finish(state: &mut EditorState, subject: &Subject) {
    let tools = &mut state.studio.rig.pose;
    let Some(drag) = tools.drag.take() else { return };
    let recording = std::mem::take(&mut tools.recording);
    if tools.running || tools.auto_key {
        // The clip has it now.
        tools.changes.retain(|(bone, _)| *bone != drag.bone);
    }
    if let (Some(clip), Some(number)) = (subject.clip(), subject.clip)
        && !recording.is_empty()
    {
        let edits = recorded(clip, number, drag.bone, drag.property(), &recording);
        state.command(subject.edit(edits));
    }
}

/// The keys of a recording. Older ones between its moments follow it, instead of pulling the bone
/// back for a moment.
fn recorded(
    clip: &Clip,
    number: u32,
    bone: u16,
    property: Property,
    recording: &BTreeMap<u32, BonePose>,
) -> Vec<ClipEdit> {
    let set = |time, pose: &BonePose| ClipEdit::SetKeys {
        clip: number,
        time,
        bones: vec![key(bone, pose, property)],
        shapes: Vec::new(),
    };
    let seconds = |frame: u32| frame as f32 / FRAMES;
    let mut edits: Vec<_> = recording.iter().map(|(&f, pose)| set(seconds(f), pose)).collect();
    let is_same = |c: &&Channel| (c.bone, c.property) == (bone, property);
    let old = clip.channels().iter().find(is_same).map_or(&[][..], |c| &c.times);
    for ((&from, a), (&to, b)) in recording.iter().zip(recording.iter().skip(1)) {
        if to - from > RECORDED_GAP {
            continue;
        }
        let (start, end) = (seconds(from), seconds(to));
        let between = old.iter().filter(|t| **t - start > SAME_MOMENT && end - **t > SAME_MOMENT);
        edits.extend(between.map(|&t| set(t, &a.blend(b, (t - start) / (end - start)))));
    }
    edits
}

/// Takes back what the pointer is doing. Returns the gesture to cancel, if it did anything.
pub(super) fn cancel(tools: &mut PoseTools) -> Option<u64> {
    tools.recording.clear();
    if let Some(drag) = tools.drag.take() {
        tools.changes.retain(|(bone, _)| *bone != drag.bone);
        return Some(drag.gesture);
    }
    let (gesture, from) = tools.moving.take()?;
    tools.seconds = from;
    Some(gesture)
}

// ---- keys ----------------------------------------------------------------------------

pub(super) fn shortcuts(
    state: &mut EditorState,
    scene: &Scene,
    pressed: &impl Fn(Modifiers, Key) -> bool,
) {
    let none = Modifiers::NONE;
    let [sets, plays, back, on] =
        [Key::K, Key::Space, Key::ArrowLeft, Key::ArrowRight].map(|key| pressed(none, key));
    let removes = pressed(none, Key::X) | pressed(none, Key::Delete);
    let Some(subject) = state.selection.and_then(|id| Subject::of(state, scene, id)) else {
        return;
    };
    if sets {
        set_key(state, &subject, false);
    }
    if removes {
        remove_key(state, &subject);
    }
    if plays {
        play(state, &subject);
    }
    if back || on {
        let tools = &mut state.studio.rig.pose;
        tools.running = false;
        tools.go_to(tools.seconds + if on { 1.0 } else { -1.0 } / FRAMES);
    }
}

fn play(state: &mut EditorState, subject: &Subject) {
    let tools = &mut state.studio.rig.pose;
    tools.running = !tools.running && subject.clip.is_some();
    if !tools.running {
        tools.go_to(tools.seconds);
    }
}

/// Keeps the pose: what has changed, or else the chosen bone, or all bones.
fn set_key(state: &mut EditorState, subject: &Subject, all: bool) {
    let Some(clip) = subject.clip else { return };
    let chosen = subject.skeleton.chosen(state);
    let tools = &mut state.studio.rig.pose;
    let (keyed, shown) = (subject.keyed(tools.seconds), subject.shown(tools));
    let numbered = (0u16..).zip(keyed.bones.iter().zip(&shown.bones));
    let mut bones: Vec<BoneKey> = if all {
        shown.bones.iter().zip(0..).map(|(pose, bone)| BoneKey::whole(bone, pose)).collect()
    } else {
        numbered.filter_map(|(bone, (old, new))| BoneKey::between(bone, old, new)).collect()
    };
    let keys = |&(shape, weight): &(u16, f32)| ShapeKey { shape, weight };
    let shapes: Vec<_> = tools.weights.iter().map(keys).collect();
    if bones.is_empty() && shapes.is_empty() {
        bones.push(BoneKey::whole(chosen, &shown.bones[usize::from(chosen)]));
    }
    tools.forget();
    let time = tools.seconds;
    state.command(subject.edit(vec![ClipEdit::SetKeys { clip, time, bones, shapes }]));
}

fn remove_key(state: &mut EditorState, subject: &Subject) {
    let Some(clip) = subject.clip else { return };
    let bone = subject.skeleton.chosen(state);
    state.studio.rig.pose.forget();
    let time = state.studio.rig.pose.seconds;
    let (bones, shapes) = (vec![bone], Vec::new());
    state.command(subject.edit(vec![ClipEdit::RemoveKeys { clip, time, bones, shapes }]));
}

// ---- shelf ---------------------------------------------------------------------------

pub(super) fn settings(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    let Some(subject) = Subject::of(state, scene, id) else {
        ui.weak("Rests, because no animator with this rig is above it.");
        return;
    };
    clips(ui, state, scene, &subject);
    if subject.clip.is_none() {
        ui.weak("A clip keeps poses and plays what is between them.");
        return;
    }
    heading(ui, "Keys");
    if tool(ui, "Set key", "K") {
        set_key(state, &subject, false);
    }
    if tool(ui, "Key all bones", "") {
        set_key(state, &subject, true);
    }
    if tool(ui, "Remove key", "X") {
        remove_key(state, &subject);
    }
    ui.checkbox(&mut state.studio.rig.pose.auto_key, "Auto key")
        .on_hover_text("Each change of a bone or shape sets a key right away");
    let tools = &state.studio.rig.pose;
    if !(tools.changes.is_empty() && tools.weights.is_empty()) && !tools.is_dragging() {
        ui.colored_label(theme::ACCENT, "This pose has no key yet.");
    } else {
        // Always a line, or what is below would slip away from under the pointer.
        ui.weak("The clip has this pose.");
    }

    let bone = subject.skeleton.chosen(state);
    let mut pose = subject.shown(&state.studio.rig.pose).bones[usize::from(bone)];
    heading(ui, "Pose, from its parent");
    let (y, x, z) = pose.rotation.to_euler(EulerRot::YXZ);
    let mut degrees = Vec3::new(x, y, z).map(f32::to_degrees);
    if vector_row(ui, "Position", &mut pose.translation, 0.005) {
        change(state, &subject, bone, pose, Property::Translation);
    }
    if vector_row(ui, "Rotation", &mut degrees, 0.5) {
        let r = degrees.map(f32::to_radians);
        pose.rotation = Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z);
        change(state, &subject, bone, pose, Property::Rotation);
    }
    ui.weak(
        "Drag a joint to turn the bone above it, and with Ctrl to roll its own. Do this while \
         the clip plays to record it.",
    );
    shapes(ui, state, &subject);
}

/// A weight for each shape, and whether the clip has a key for it at this moment.
fn shapes(ui: &mut Ui, state: &mut EditorState, subject: &Subject) {
    let (Some(clip), Some(number)) = (subject.clip(), subject.clip) else { return };
    if subject.rig().morphs.is_empty() {
        return;
    }
    heading(ui, "Shapes");
    let time = state.studio.rig.pose.seconds;
    let shown = subject.shown(&state.studio.rig.pose).morphs;
    for ((shape, morph), mut weight) in (0u16..).zip(&subject.rig().morphs).zip(shown) {
        let is_chosen = state.studio.rig.pose.shape == Some(shape);
        let times = key_times(clip, &[], &[shape]);
        let has_key = times.iter().any(|t| (t - time).abs() < SAME_MOMENT);
        ui.horizontal(|ui| {
            let mark = if has_key { "Unkey" } else { "Key" };
            let hint = if has_key { "Remove the key of this shape" } else { "Set a key for it" };
            let mark = Button::new(mark).min_size(vec2(46.0, 20.0)).selected(has_key);
            if ui.add(mark).on_hover_text(hint).clicked() {
                state.studio.rig.pose.shape = Some(shape);
                state.studio.rig.pose.weights.retain(|(s, _)| *s != shape);
                let edit = if has_key {
                    let (bones, shapes) = (Vec::new(), vec![shape]);
                    ClipEdit::RemoveKeys { clip: number, time, bones, shapes }
                } else {
                    let (bones, shapes) = (Vec::new(), vec![ShapeKey { shape, weight }]);
                    ClipEdit::SetKeys { clip: number, time, bones, shapes }
                };
                state.command(subject.edit(vec![edit]));
            }
            if ui.selectable_label(is_chosen, &morph.name).clicked() {
                state.studio.rig.pose.shape = Some(shape);
            }
        });
        ui.spacing_mut().slider_width = (ui.available_width() - 66.0).max(60.0);
        // Other weights can be typed.
        let slider = Slider::new(&mut weight, 0.0..=1.0)
            .clamping(egui::SliderClamping::Never)
            .update_while_editing(false)
            .max_decimals(3);
        if ui.add(slider).changed() {
            change_shape(state, subject, number, shape, weight.clamp(-10.0, 10.0));
        }
    }
}

fn change_shape(state: &mut EditorState, subject: &Subject, clip: u32, shape: u16, weight: f32) {
    let tools = &mut state.studio.rig.pose;
    if tools.running {
        // The clip would take the weight back at once.
        play(state, subject);
    }
    let tools = &mut state.studio.rig.pose;
    tools.shape = Some(shape);
    tools.weights.retain(|(s, _)| *s != shape);
    if tools.auto_key {
        let (time, shapes) = (tools.seconds, vec![ShapeKey { shape, weight }]);
        state.edit(subject.edit(vec![ClipEdit::SetKeys { clip, time, bones: Vec::new(), shapes }]));
    } else {
        tools.weights.push((shape, weight));
    }
}

fn change(
    state: &mut EditorState,
    subject: &Subject,
    bone: u16,
    pose: BonePose,
    property: Property,
) {
    let tools = &mut state.studio.rig.pose;
    match subject.clip {
        Some(clip) if tools.auto_key && !tools.running => {
            let (time, bones) = (tools.seconds, vec![key(bone, &pose, property)]);
            let shapes = Vec::new();
            state.edit(subject.edit(vec![ClipEdit::SetKeys { clip, time, bones, shapes }]));
        }
        _ => tools.change(bone, pose),
    }
}

/// A name that no clip has yet.
fn free_name(rig: &Rig, wanted: &str) -> String {
    let names = std::iter::once(wanted.to_owned()).chain((2..).map(|i| format!("{wanted} {i}")));
    names.into_iter().find(|n| rig.clip_named(n).is_none()).unwrap_or_default()
}

fn clips(ui: &mut Ui, state: &mut EditorState, scene: &Scene, subject: &Subject) {
    let rig = subject.rig();
    heading(ui, "Clip");
    if let (Some(current), Some(clip)) = (subject.clip, subject.clip()) {
        let mut chosen = current;
        ComboBox::from_id_salt("posed clip")
            .width(ui.available_width())
            .selected_text(&clip.name)
            .show_ui(ui, |ui| {
                for (i, clip) in (0u32..).zip(&rig.clips) {
                    ui.selectable_value(&mut chosen, i, &clip.name);
                }
            });
        if chosen != current {
            choose(state, chosen);
        }
        let mut name = match &state.studio.rig.pose.name {
            Some((of, name)) if *of == current => name.clone(),
            _ => clip.name.clone(),
        };
        let field = ui.add(TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
        if field.changed() {
            state.studio.rig.pose.name = Some((current, name.clone()));
        }
        if field.lost_focus() {
            state.studio.rig.pose.name = None;
            if name != clip.name {
                state.command(subject.edit(vec![ClipEdit::RenameClip { clip: current, name }]));
            }
        }
    }
    let count = rig.clips.len() as u32;
    let add = |state: &mut EditorState, name: String, copy| {
        let mut commands = vec![subject.edit(vec![ClipEdit::AddClip { name: name.clone(), copy }])];
        // The first one is most likely meant to play in the game.
        let animator = scene.animator(subject.animator).filter(|a| a.clip.is_none());
        if let Some(animator) = animator.filter(|_| scene.blend_tree(subject.animator).is_none()) {
            let animator = Some(Animator { clip: Some(count), ..animator });
            commands.push(EngineCommand::SetAnimator { id: subject.animator, animator });
        }
        state.command(EngineCommand::Batch { label: format!("Add clip {name}"), commands });
        choose(state, count);
    };
    match subject.clip() {
        None => {
            if tool(ui, "New clip", "") {
                add(state, free_name(rig, "Clip"), None);
            }
        }
        Some(clip) => {
            let [new, copy] = pair(ui, ["New clip", "Copy clip"]);
            if new {
                add(state, free_name(rig, "Clip"), None);
            } else if copy {
                add(state, free_name(rig, &format!("{} copy", clip.name)), subject.clip);
            }
            if tool(ui, "Remove clip", "")
                && let Some(clip) = subject.clip
            {
                state.command(subject.edit(vec![ClipEdit::RemoveClip { clip }]));
                choose(state, clip.saturating_sub(1));
            }
        }
    }
}

fn choose(state: &mut EditorState, clip: u32) {
    let tools = &mut state.studio.rig.pose;
    tools.leave();
    tools.clip = Some(clip);
}

// ---- timeline ------------------------------------------------------------------------

/// The moments of the clip, at the lower end of the viewport.
pub(super) fn timeline(ui: &mut Ui, state: &mut EditorState, scene: &Scene, rect: Rect) {
    state.studio.rig.pose.covered = Rect::NOTHING;
    let is_posing = state.posing(scene).is_some();
    let Some(id) = state.selection.filter(|_| is_posing && rect.height() > 160.0) else { return };
    let Some(subject) = Subject::of(state, scene, id) else { return };
    let (Some(clip), Some(number)) = (subject.clip(), subject.clip) else { return };
    let area = Rect::from_min_max(
        pos2(rect.left() + 10.0, rect.bottom() - 10.0 - TIMELINE_HEIGHT),
        pos2(rect.right() - 10.0, rect.bottom() - 10.0),
    );
    state.studio.rig.pose.covered = area;
    ui.painter_at(rect).rect_filled(area, 6.0, Color32::from_black_alpha(200));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let builder = egui::UiBuilder::new().max_rect(area.shrink(8.0)).layout(layout);
    ui.scope_builder(builder, |ui| {
        let is_running = state.studio.rig.pose.running;
        let label = if is_running { "Pause" } else { "Play" };
        if ui.add(Button::new(label).min_size(vec2(52.0, 24.0))).clicked() {
            play(state, &subject);
        }
        let mut end = subject.end(&state.studio.rig.pose);
        let track = vec2((ui.available_width() - 76.0).max(40.0), TIMELINE_HEIGHT - 16.0);
        let (track, response) = ui.allocate_exact_size(track, Sense::click_and_drag());
        let field = DragValue::new(&mut end).speed(0.05).range(0.1..=600.0).max_decimals(2);
        if ui.add(field.suffix(" s")).on_hover_text("Length of the timeline").changed() {
            state.studio.rig.pose.length = end;
        }
        let bone = subject.skeleton.chosen(state);
        scrub(ui, state, &subject, clip, number, track, &response);
        draw_track(ui, &state.studio.rig.pose, clip, bone, track, end);
    });
}

/// Room at both ends, so that the first and the last key can be taken hold of.
const EDGE: f32 = 8.0;

fn x_of(track: Rect, end: f32, seconds: f32) -> f32 {
    track.left() + EDGE + seconds / end * (track.width() - 2.0 * EDGE)
}

fn keys_at(track: Rect) -> f32 {
    track.bottom() - 10.0
}

fn scrub(
    ui: &Ui,
    state: &mut EditorState,
    subject: &Subject,
    clip: &Clip,
    number: u32,
    track: Rect,
    response: &Response,
) {
    let (origin, held) = ui.input(|i| (i.pointer.press_origin(), i.pointer.primary_down()));
    if !held {
        state.studio.rig.pose.moving = None;
    }
    let Some(pointer) = response.interact_pointer_pos() else { return };
    let end = subject.end(&state.studio.rig.pose);
    let share = (pointer.x - track.left() - EDGE) / (track.width() - 2.0 * EDGE).max(1.0);
    let seconds = share.clamp(0.0, 1.0) * end;
    if response.drag_started()
        && let Some(origin) = origin
        && origin.y > track.center().y
    {
        // Below the middle are the keys.
        let far = |time: &f32| (x_of(track, end, *time) - origin.x).abs();
        let times = key_times(clip, &[], &[]);
        let nearest = times.into_iter().min_by(|a, b| far(a).total_cmp(&far(b)));
        if let Some(from) = nearest.filter(|t| far(t) < 7.0) {
            state.studio.rig.pose.moving = Some((state.new_gesture(), from));
        }
    }
    let tools = &mut state.studio.rig.pose;
    tools.running = false;
    tools.go_to(seconds);
    if let Some((gesture, from)) = tools.moving {
        let (to, bones, shapes) = (tools.seconds, Vec::new(), Vec::new());
        let edit = ClipEdit::MoveKeys { clip: number, from, to, bones, shapes };
        state.gesture_command(subject.edit(vec![edit]), gesture);
    }
}

fn draw_track(ui: &Ui, tools: &PoseTools, clip: &Clip, bone: u16, track: Rect, end: f32) {
    let painter = ui.painter_at(track);
    let line = track.top() + 18.0;
    let faint = Stroke::new(1.0, theme::BORDER);
    painter.hline(track.x_range().shrink(EDGE), line, faint);
    // Not more names than there is room for.
    let steps = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0];
    let width = track.width() / end;
    let step = steps.into_iter().find(|s| s * width > 44.0).unwrap_or(300.0);
    for i in 0..=(end / step) as u32 {
        let time = i as f32 * step;
        let x = x_of(track, end, time);
        painter.vline(x, line - 4.0..=line, faint);
        let text = format!("{time:.2}").trim_end_matches('0').trim_end_matches('.').to_owned();
        let at = pos2(x, line - 5.0);
        painter.text(at, Align2::CENTER_BOTTOM, text, FontId::proportional(10.0), theme::TEXT_WEAK);
    }
    let y = keys_at(track);
    // Those of the chosen bone and shape stand out.
    let shape = tools.shape.as_slice();
    for (bones, shapes, color, size) in
        [(&[][..], &[][..], theme::TEXT_WEAK, 3.0), (&[bone][..], shape, theme::ACCENT, 4.0)]
    {
        for time in key_times(clip, bones, shapes) {
            let center = pos2(x_of(track, end, time), y);
            let corner = |x: f32, y: f32| center + vec2(x, y) * size;
            let shape =
                vec![corner(0.0, -1.4), corner(1.4, 0.0), corner(0.0, 1.4), corner(-1.4, 0.0)];
            painter.add(egui::Shape::convex_polygon(shape, color, Stroke::NONE));
        }
    }
    let x = x_of(track, end, tools.seconds);
    let color = if tools.running && tools.drag.is_some() { theme::BAD } else { theme::TEXT_STRONG };
    painter.vline(x, line - 2.0..=track.bottom(), Stroke::new(1.5, color));
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::asset::rig::Interpolation;

    #[test]
    fn older_keys_follow_a_recording() {
        let still =
            BonePose { rotation: Quat::IDENTITY, translation: Vec3::ZERO, scale: Vec3::ONE };
        let at = |x: f32| BonePose { translation: Vec3::X * x, ..still };
        let channel = Channel {
            bone: 0,
            property: Property::Translation,
            interpolation: Interpolation::Linear,
            // One key is where nothing was recorded, one between two moments, one at one.
            times: vec![0.0, 3.5 / FRAMES, 5.0 / FRAMES, 2.0],
            values: vec![9.0; 12],
        };
        let clip = Clip::new("C", vec![channel]);
        let recording = BTreeMap::from([(3, at(3.0)), (4, at(4.0)), (5, at(5.0)), (50, at(6.0))]);
        let edits = recorded(&clip, 0, 0, Property::Translation, &recording);
        let keys: Vec<(f32, f32)> = edits
            .iter()
            .filter_map(|e| match e {
                ClipEdit::SetKeys { time, bones, .. } => {
                    Some((*time * FRAMES, bones[0].translation?.x))
                }
                _ => None,
            })
            .collect();
        assert_eq!(keys.len(), 5);
        assert!(keys.iter().all(|(t, x)| (t - x).abs() < 1e-3 || *t > 49.0), "{keys:?}");
        assert!(keys.iter().any(|(t, _)| (t - 3.5).abs() < 1e-3));
    }
}
