//! Keys of lights and cameras: their place and settings at moments of a clip. While they are
//! edited, the viewport and the inspector show the chosen moment, and what is changed there gets
//! a key.

use std::sync::Arc;

use aether_animation::pose;
use aether_core::asset::Rig;
use aether_core::asset::rig::{BonePose, Clip};
use aether_core::dcc::rigging::{
    BoneKey, BoneSetting, Chosen, ClipEdit, Keyed, SAME_MOMENT, SettingKey, chosen_times,
};
use aether_core::glam::{Affine3A, Vec3};
use aether_core::{
    Camera, EngineCommand, EntityId, Light, LightKind, RigId, Scene, Transform, mover_of,
};
use egui::{ComboBox, Rect, Sense, Stroke, Ui, vec2};

use crate::gizmo::Target;
use crate::state::{EditorMode, EditorState};
use crate::studio::Posing;
use crate::theme;
use crate::timeline::{self, Times, Track, diamond};

/// Settings with their values.
type Settings = Vec<(Keyed, Vec<f32>)>;

const PLACE: [Keyed; 3] = [Keyed::Translation, Keyed::Rotation, Keyed::Scale];

#[derive(Default)]
pub(crate) struct LampKeys {
    /// The timeline is there for every light and camera that has a clip.
    open: bool,
    clip: Option<u32>,
    /// The one that the clip and the moment belong to.
    of: Option<EntityId>,
    time: Times,
}

/// A light or camera with the clip that is worked on.
pub(crate) struct Subject {
    lamp: EntityId,
    holder: EntityId,
    rig_id: RigId,
    rig: Arc<Rig>,
    bone: u16,
    clip: Option<u32>,
    seconds: f32,
}

impl Subject {
    fn of(state: &EditorState, scene: &Scene, lamp: EntityId) -> Option<Self> {
        let (holder, on) = mover_of(scene, lamp)?;
        let rig = scene.rig(on.rig)?.rig.clone();
        let keys = &state.lamp_keys;
        let is_known = keys.of == Some(lamp);
        let chosen = keys.clip.filter(|_| is_known);
        let playing = scene.animator(holder)?.clip;
        let count = rig.clips.len() as u32;
        let clip = count.checked_sub(1).map(|last| chosen.or(playing).unwrap_or(0).min(last));
        let seconds = if is_known { keys.time.seconds } else { 0.0 };
        Some(Self { lamp, holder, rig_id: on.rig, rig, bone: on.bone, clip, seconds })
    }

    fn clip(&self) -> Option<&Clip> {
        self.rig.clips.get(self.clip? as usize)
    }

    fn times(&self, settings: &[Keyed]) -> Vec<f32> {
        let bone = self.bone;
        let settings: Vec<_> = settings.iter().map(|&s| BoneSetting { bone, setting: s }).collect();
        let chosen = Chosen { bones: &[], shapes: &[], settings: &settings };
        self.clip().map(|c| chosen_times(c, chosen)).unwrap_or_default()
    }

    fn edit(&self, edit: ClipEdit) -> EngineCommand {
        EngineCommand::EditClips { id: self.rig_id, edits: vec![edit] }
    }

    fn set(&self, bones: Vec<BoneKey>, settings: Vec<SettingKey>) -> Option<EngineCommand> {
        let (clip, time) = (self.clip?, self.seconds);
        Some(self.edit(ClipEdit::SetKeys { clip, time, bones, shapes: Vec::new(), settings }))
    }

    /// The bone at this moment, relative to its parent.
    fn pose(&self) -> BonePose {
        let mut shown = pose::Pose::default();
        pose::sample(&self.rig, self.clip, self.seconds, &[], &mut shown);
        shown.bones.get(usize::from(self.bone)).copied().unwrap_or(BonePose::IDENTITY)
    }

    /// Where the lamp is at this moment, and what that is relative to. Unlike its own transform,
    /// this includes what the clip does.
    fn target(&self, scene: &Scene) -> Option<Target> {
        let mut all = pose::Pose::default();
        pose::sample(&self.rig, self.clip, self.seconds, &[], &mut all);
        let mut places = Vec::new();
        pose::places(&self.rig, &all.bones, &mut places);
        let above = self.rig.bones.get(usize::from(self.bone))?.parent;
        let above = above.map_or(Affine3A::IDENTITY, |p| places[usize::from(p)]);
        let own = scene.transform(self.lamp)?.affine();
        let local = Transform::from_affine(&(self.pose().affine() * own));
        Some(Target { id: self.lamp, local, parent: scene.world_transform(self.holder)? * above })
    }
}

/// What a light has that can get keys.
fn light_settings(light: &Light) -> Settings {
    let mut all = vec![
        (Keyed::LightColor, light.color.to_array().to_vec()),
        (Keyed::LightIntensity, vec![light.intensity]),
    ];
    match light.kind {
        LightKind::Directional => {}
        LightKind::Point { range } => all.push((Keyed::LightRange, vec![range])),
        LightKind::Spot { range, angle_degrees, blend } => all.extend([
            (Keyed::LightRange, vec![range]),
            (Keyed::LightAngle, vec![angle_degrees]),
            (Keyed::LightBlend, vec![blend]),
        ]),
        LightKind::Area { range, width, height, .. } => all.extend([
            (Keyed::LightRange, vec![range]),
            (Keyed::LightWidth, vec![width]),
            (Keyed::LightHeight, vec![height]),
        ]),
    }
    all
}

fn set_light(light: &mut Light, setting: Keyed, value: &[f32]) {
    match (setting, &mut light.kind) {
        (Keyed::LightColor, _) => light.color = Vec3::from_slice(value),
        (Keyed::LightIntensity, _) => light.intensity = value[0],
        (
            Keyed::LightRange,
            LightKind::Point { range }
            | LightKind::Spot { range, .. }
            | LightKind::Area { range, .. },
        ) => *range = value[0],
        (Keyed::LightAngle, LightKind::Spot { angle_degrees, .. }) => *angle_degrees = value[0],
        (Keyed::LightBlend, LightKind::Spot { blend, .. }) => *blend = value[0],
        (Keyed::LightWidth, LightKind::Area { width, .. }) => *width = value[0],
        (Keyed::LightHeight, LightKind::Area { height, .. }) => *height = value[0],
        _ => {}
    }
}

fn camera_settings(camera: &Camera) -> Settings {
    let mut all = vec![match camera.ortho_height {
        Some(height) => (Keyed::CameraHeight, vec![height]),
        None => (Keyed::CameraAngle, vec![camera.fov_y_degrees]),
    }];
    all.push((Keyed::CameraNear, vec![camera.near]));
    all.extend(camera.far.map(|far| (Keyed::CameraFar, vec![far])));
    all
}

fn set_camera(camera: &mut Camera, setting: Keyed, value: &[f32]) {
    match setting {
        Keyed::CameraAngle => camera.fov_y_degrees = value[0],
        Keyed::CameraHeight => camera.ortho_height = camera.ortho_height.map(|_| value[0]),
        Keyed::CameraNear => camera.near = value[0],
        Keyed::CameraFar => camera.far = camera.far.map(|_| value[0]),
        _ => {}
    }
}

/// Splits what was changed: settings that the clip moves get keys, and the others change for all
/// of the time. `set` writes one into what is saved.
fn split<T: Copy + PartialEq>(
    subject: Option<&Subject>,
    [own, shown, new]: [T; 3],
    settings: fn(&T) -> Settings,
    set: fn(&mut T, Keyed, &[f32]),
) -> (Option<T>, Vec<SettingKey>) {
    let Some(subject) = subject else { return (Some(new), Vec::new()) };
    let (before, mut kept, mut keys) = (settings(&shown), new, Vec::new());
    for (setting, value) in settings(&new) {
        if subject.times(&[setting]).is_empty() {
            continue;
        }
        if let Some((_, old)) = settings(&own).iter().find(|(s, _)| *s == setting) {
            set(&mut kept, setting, old);
        }
        if before.iter().any(|(s, old)| *s == setting && *old != value) {
            keys.push(SettingKey { bone: subject.bone, setting, value });
        }
    }
    ((kept != own).then_some(kept), keys)
}

impl EditorState {
    /// The light or camera whose keys are edited now.
    pub(crate) fn keyed_lamp(&self, scene: &Scene, id: EntityId) -> Option<Subject> {
        let is_open = self.lamp_keys.open && self.mode != EditorMode::Studio;
        let is_chosen = self.selection == Some(id);
        let is_free = is_open && is_chosen && !scene.is_led_elsewhere(id);
        Subject::of(self, scene, id).filter(|s| is_free && s.clip.is_some())
    }

    pub(crate) fn lamp_posing(&self, scene: &Scene) -> Option<Posing> {
        let subject = self.keyed_lamp(scene, self.selection?)?;
        let (bones, shapes) = (Vec::new(), Vec::new());
        let Subject { holder, clip, seconds, .. } = subject;
        Some(Posing { entity: holder, clip, seconds, bones, shapes })
    }

    pub(crate) fn advance_lamp(&mut self, scene: &Scene, seconds: f32) {
        if !self.lamp_keys.time.running {
            return;
        }
        let subject = self.selection.and_then(|id| self.keyed_lamp(scene, id));
        let time = &mut self.lamp_keys.time;
        match subject {
            Some(subject) => {
                time.seconds = (time.seconds + seconds).rem_euclid(time.end(subject.clip()));
            }
            None => time.running = false,
        }
    }

    /// True if the pointer is over the timeline and not over the scene.
    pub(crate) fn timeline_covers(&self, at: egui::Pos2) -> bool {
        self.lamp_keys.time.covered.contains(at)
    }

    /// Where the gizmo and the inspector have an entity.
    pub(crate) fn target(&self, scene: &Scene, id: EntityId) -> Option<Target> {
        if let Some(subject) = self.keyed_lamp(scene, id) {
            return subject.target(scene);
        }
        Some(Target { id, local: scene.transform(id)?, parent: scene.base_transform(id) })
    }

    /// What puts an entity somewhere: its transform, or a key if those are edited.
    pub(crate) fn place(&self, scene: &Scene, id: EntityId, new: Transform) -> EngineCommand {
        let plain = EngineCommand::SetTransform { id, transform: new };
        let Some(subject) = self.keyed_lamp(scene, id) else { return plain };
        let own = scene.transform(id).unwrap_or(Transform::IDENTITY).affine();
        let Transform { translation, rotation, scale } =
            Transform::from_affine(&(new.affine() * own.inverse()));
        let old = subject.pose();
        let turned = old.rotation.angle_between(rotation) > 1e-4;
        let moved = !old.translation.abs_diff_eq(translation, 1e-5);
        let grown = !old.scale.abs_diff_eq(scale, 1e-5);
        let key = BoneKey {
            bone: subject.bone,
            translation: moved.then_some(translation),
            rotation: turned.then_some(rotation),
            scale: grown.then_some(scale),
        };
        subject.set(vec![key], Vec::new()).unwrap_or(plain)
    }

    /// Takes over what the inspector changed of a light: `shown` is how it was there.
    pub(crate) fn change_light(&mut self, scene: &Scene, id: EntityId, shown: Light, new: Light) {
        let subject = self.keyed_lamp(scene, id);
        let own = scene.light(id).unwrap_or(shown);
        let (kept, keys) = split(subject.as_ref(), [own, shown, new], light_settings, set_light);
        if let Some(light) = kept {
            self.edit(EngineCommand::SetLight { id, light: Some(light) });
        }
        self.set_keys(subject, keys);
    }

    pub(crate) fn change_camera(
        &mut self,
        scene: &Scene,
        id: EntityId,
        shown: Camera,
        new: Camera,
    ) {
        let subject = self.keyed_lamp(scene, id);
        let own = scene.camera(id).unwrap_or(shown);
        let (kept, keys) = split(subject.as_ref(), [own, shown, new], camera_settings, set_camera);
        if let Some(camera) = kept {
            self.edit(EngineCommand::SetCamera { id, camera: Some(camera) });
        }
        self.set_keys(subject, keys);
    }

    fn set_keys(&mut self, subject: Option<Subject>, keys: Vec<SettingKey>) {
        if let Some(subject) = subject.filter(|_| !keys.is_empty()) {
            // The clip would go on from under the pointer.
            self.lamp_keys.time.running = false;
            if let Some(command) = subject.set(Vec::new(), keys) {
                self.edit(command);
            }
        }
    }
}

// ---- inspector -----------------------------------------------------------------------

/// The name of a setting, with a button for its key while keys are edited.
pub(crate) fn label(
    ui: &mut Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    text: &str,
    setting: Keyed,
) {
    let Some(subject) = state.keyed_lamp(scene, id) else {
        ui.label(text);
        return;
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if key_button(ui, &subject, text, &[setting]) {
            let light = scene.shown_light(id).map(|l| light_settings(&l));
            let camera = scene.shown_camera(id).map(|c| camera_settings(&c));
            let mut all = light.into_iter().chain(camera).flatten();
            let value = all.find(|(s, _)| *s == setting).map(|(_, value)| value);
            let bone = subject.bone;
            let keys = value.map(|value| SettingKey { bone, setting, value });
            toggle(state, &subject, &[setting], Vec::new(), keys.into_iter().collect());
        }
        ui.label(text);
    });
}

/// A diamond: full if there is a key at this moment, and an outline if there are others.
fn key_button(ui: &mut Ui, subject: &Subject, name: &str, settings: &[Keyed]) -> bool {
    let times = subject.times(settings);
    let is_here = has(&times, subject.seconds);
    let (rect, response) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::click());
    let color = match (is_here, times.is_empty()) {
        (true, _) => theme::ACCENT,
        (false, false) => theme::TEXT_STRONG,
        _ => theme::TEXT_WEAK,
    };
    let color = if response.hovered() { theme::ACCENT } else { color };
    let fill = if is_here { color } else { egui::Color32::TRANSPARENT };
    ui.painter().add(diamond(rect.center(), 4.0, fill, Stroke::new(1.3, color)));
    let hint = if is_here { "Remove the key of" } else { "Set a key for" };
    let hint = format!("{hint} {name} at {:.2} s", subject.seconds);
    let info = || egui::WidgetInfo::labeled(egui::Role::Button, true, &hint);
    response.widget_info(info);
    response.on_hover_text(hint.as_str()).clicked()
}

fn has(times: &[f32], seconds: f32) -> bool {
    times.iter().any(|t| (t - seconds).abs() < SAME_MOMENT)
}

/// Sets keys at this moment, or removes them if there are any.
fn toggle(
    state: &mut EditorState,
    subject: &Subject,
    settings: &[Keyed],
    bones: Vec<BoneKey>,
    keys: Vec<SettingKey>,
) {
    state.lamp_keys.time.running = false;
    let command = if has(&subject.times(settings), subject.seconds) {
        let bone = subject.bone;
        let settings = settings.iter().map(|&setting| BoneSetting { bone, setting }).collect();
        subject.clip.map(|clip| {
            let (bones, shapes) = (Vec::new(), Vec::new());
            let time = subject.seconds;
            subject.edit(ClipEdit::RemoveKeys { clip, time, bones, shapes, settings })
        })
    } else {
        subject.set(bones, keys)
    };
    if let Some(command) = command {
        state.command(command);
    }
}

/// Whether a light or camera moves, and its clips.
pub(crate) fn section(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    if scene.is_led_elsewhere(id) {
        ui.weak("Blender moves it. Take over below to set keys here.");
        return;
    }
    let Some(subject) = Subject::of(state, scene, id) else {
        ui.weak("It stands still. With keys, its place and settings change over time.");
        let hint = "Gives it a clip that plays by itself";
        if ui.button("Add keys").on_hover_text(hint).clicked() {
            state.command(EngineCommand::AnimateLamp { id, holder: None, rig: None, clip: None });
            state.lamp_keys = LampKeys { open: true, of: Some(id), ..LampKeys::default() };
        }
        return;
    };
    if state.lamp_keys.of != Some(id) {
        state.lamp_keys.of = Some(id);
        state.lamp_keys.clip = None;
        state.lamp_keys.time = Times::default();
    }
    if scene.links().any(|(_, l)| l.link.item_of(id).is_some_and(|(_, i)| i.holder.is_none())) {
        ui.weak(
            "It hangs on a bone of an armature. Keys of its settings stay in Aether, because \
             Blender cannot keep them in the action of an armature.",
        );
    }
    clip_choice(ui, state, &subject);
    if subject.clip.is_none() {
        return;
    }
    let open = state.lamp_keys.open;
    let text = if open { "Done with keys" } else { "Edit keys" };
    if ui.selectable_label(open, text).clicked() {
        state.lamp_keys.open = !open;
        state.lamp_keys.time.running = false;
    }
    let Some(subject) = state.keyed_lamp(scene, id) else { return };
    ui.horizontal(|ui| {
        if key_button(ui, &subject, "the place", &PLACE) {
            let key = BoneKey { scale: None, ..BoneKey::whole(subject.bone, &subject.pose()) };
            toggle(state, &subject, &PLACE, vec![key], Vec::new());
        }
        ui.label(format!("Place at {:.2} s", subject.seconds));
    });
    let has_any = {
        let times = subject
            .clip()
            .map(|c| chosen_times(c, Chosen { bones: &[subject.bone], ..Chosen::default() }));
        has(&times.unwrap_or_default(), subject.seconds)
    };
    let button = ui.add_enabled(has_any, egui::Button::new("Remove keys here").small());
    if button.clicked()
        && let Some(clip) = subject.clip
    {
        let (bones, shapes, settings) = (vec![subject.bone], Vec::new(), Vec::new());
        let time = subject.seconds;
        state.command(subject.edit(ClipEdit::RemoveKeys { clip, time, bones, shapes, settings }));
    }
    ui.weak(
        "Moving it sets a key at this moment. So does changing a setting that has keys; others \
         change for all of the time. Drag keys along the timeline to move them.",
    );
}

fn clip_choice(ui: &mut Ui, state: &mut EditorState, subject: &Subject) {
    let clips = &subject.rig.clips;
    ui.horizontal(|ui| {
        if let (Some(clip), Some(number)) = (subject.clip(), subject.clip) {
            let mut chosen = number;
            ComboBox::from_id_salt("keyed clip").selected_text(&clip.name).show_ui(ui, |ui| {
                for (i, clip) in (0u32..).zip(clips) {
                    ui.selectable_value(&mut chosen, i, &clip.name);
                }
            });
            if chosen != number {
                state.lamp_keys.clip = Some(chosen);
                state.lamp_keys.time.seconds = 0.0;
            }
        }
        if ui.small_button("New clip").clicked() {
            let mut names = (1..).map(|i| format!("Clip {i}"));
            let name = names.find(|n| clips.iter().all(|c| c.name != *n)).unwrap_or_default();
            state.command(subject.edit(ClipEdit::AddClip { name, copy: None }));
            state.lamp_keys.clip = Some(clips.len() as u32);
            state.lamp_keys.time.seconds = 0.0;
        }
    });
}

// ---- viewport ------------------------------------------------------------------------

/// The keys of the chosen light or camera, at the lower end of the viewport.
pub(crate) fn timeline(ui: &mut Ui, state: &mut EditorState, scene: &Scene, rect: Rect) {
    state.lamp_keys.time.covered = Rect::NOTHING;
    let Some(subject) = state.selection.and_then(|id| state.keyed_lamp(scene, id)) else { return };
    let (Some(clip), Some(number)) = (subject.clip(), subject.clip) else { return };
    let marked = Chosen { bones: &[subject.bone], ..Chosen::default() };
    let track = Track { rig: subject.rig_id, clip, number, marked, records: false };
    timeline::show(ui, state, |state| &mut state.lamp_keys.time, &track, rect);
}
