//! Animators and skins in the inspector, and the preview of clips while the scene is edited.

use aether_core::asset::Rig;
use aether_core::{
    Animator, Attachment, EngineCommand, EntityId, Ik, Morphs, RigId, Scene, Transform,
};
use aether_game::PlayState;
use egui::{ComboBox, DragValue, Slider, Ui};

use crate::blend_section;
use crate::inspector::{check, properties, section, slider};
use crate::state::{EditorMode, EditorState, UiContext};

/// Shows an animator's clip in the viewport. The scene itself does not change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipPreview {
    pub entity: EntityId,
    /// The moment of the clip.
    pub seconds: f32,
    pub running: bool,
}

impl EditorState {
    /// Lets the previewed clip, or the one that is posed in the studio, run on. Ends the preview if there is nothing left to show, or if
    /// the mesh is about to be edited.
    pub fn advance_preview(&mut self, scene: &Scene, seconds: f32) {
        self.advance_posing(scene, seconds);
        let Some(mut preview) = self.preview.take() else { return };
        let Some(animator) = scene.animator(preview.entity) else { return };
        let seconds_now = moving_seconds(scene, preview.entity, animator);
        let (Some(length), true) = (seconds_now, self.mode != EditorMode::Studio) else { return };
        if preview.running {
            let time = preview.seconds + seconds * animator.speed;
            // Blend trees always start over.
            let looped = (animator.looped || animator.clip.is_none()) && length > 0.0;
            preview.seconds = if looped { time.rem_euclid(length) } else { time };
            // Without a loop it stops at the end, or at the start if it runs backwards.
            preview.running = looped || (0.0..length).contains(&time);
        }
        preview.seconds = preview.seconds.clamp(0.0, length);
        self.preview = Some(preview);
    }
}

/// Seconds of what an animator plays from the start: its clip, or else its blend tree.
fn moving_seconds(scene: &Scene, id: EntityId, animator: Animator) -> Option<f32> {
    let rig = &scene.rig(animator.rig)?.rig;
    match animator.clip {
        Some(clip) => Some(rig.clips.get(clip as usize)?.seconds()),
        None => Some(aether_animation::tree_seconds(&scene.blend_tree(id)?, rig)),
    }
}

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>, id: EntityId) {
    let scene = cx.bus.scene();
    if let Some(animator) = scene.animator(id)
        && let Some(asset) = scene.rig(animator.rig)
    {
        let rig = &asset.rig;
        section(ui, "Animator", |ui| animator_section(ui, state, cx, id, animator, rig));
        if !rig.morphs.is_empty() {
            section(ui, "Shapes", |ui| shapes_section(ui, state, scene, id, rig));
        }
        if let Some(tree) = scene.blend_tree(id) {
            section(ui, "Blend tree", |ui| blend_section::show(ui, state, id, tree, rig));
        }
    }
    if let Some(skinned) = scene.skin(id)
        && let Some(asset) = scene.rig(skinned.rig)
        && let Some(skin) = asset.rig.skins.get(skinned.skin as usize)
    {
        section(ui, "Skin", |ui| {
            ui.label(&skin.name);
            let bones = skin.bones.len();
            ui.weak(format!("Follows {bones} {}", if bones == 1 { "bone" } else { "bones" }));
            if scene.animator_of(id, skinned).is_none() {
                ui.weak("Rests, because no animator with this rig is above it.");
            }
            if ui.small_button("Remove skin").clicked() {
                state.command(EngineCommand::SetSkin { id, skin: None });
            }
        });
    }
    if let Some(attachment) = scene.attachment(id)
        && let Some(asset) = scene.rig(attachment.rig)
    {
        section(ui, "On a bone", |ui| {
            let mut bone = Some(attachment.bone);
            properties(ui, "attachment", |ui| {
                ui.label("Bone");
                if bone_choice(ui, "attachment bone", &mut bone, &asset.rig, None)
                    && let Some(bone) = bone
                {
                    let attachment = Some(Attachment { bone, ..attachment });
                    state.command(EngineCommand::SetAttachment { id, attachment });
                }
                ui.end_row();
            });
            if scene.holder_of(id, attachment).is_none() {
                ui.weak("Hangs on nothing, because no animator with this rig is above it.");
            }
            if ui.small_button("Take off the bone").clicked() {
                state.command(EngineCommand::SetAttachment { id, attachment: None });
            }
        });
    }
    if let Some(ik) = scene.ik(id) {
        section(ui, "Pulls a bone", |ui| pull_section(ui, state, scene, id, ik));
    }
}

/// Entries of the "Add component" menu.
pub fn add_menu(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    if scene.rigs().next().is_none() {
        return;
    }
    ui.separator();
    if let Some(animator) = scene.animator(id) {
        let clips = scene.rig(animator.rig).map_or(0, |asset| asset.rig.clips.len());
        if scene.blend_tree(id).is_none() && clips > 0 && ui.button("Blend tree").clicked() {
            let blend_tree = Some(blend_section::first(clips as u32));
            state.command(EngineCommand::SetBlendTree { id, blend_tree });
        }
    }
    let mut above = std::iter::successors(scene.parent(id), |&id| scene.parent(id));
    let holder = above.find_map(|id| scene.animator(id)).map(|a| a.rig);
    if let Some(rig) = holder.filter(|_| scene.attachment(id).is_none()) {
        bone_menu(ui, "Hang on a bone", scene, rig, |bone| {
            let attachment = Some(Attachment { rig, bone });
            state.command(EngineCommand::SetAttachment { id, attachment });
        });
    }
    let mut animators = Vec::new();
    scene.collect_with::<Animator>(&mut animators);
    if scene.ik(id).is_none() && !animators.is_empty() {
        ui.menu_button("Pull a bone", |ui| {
            for animator in animators {
                let Some(rig) = scene.animator(animator).map(|a| a.rig) else { continue };
                let name = scene.name(animator).map(|n| n.to_string()).unwrap_or_default();
                bone_menu(ui, &name, scene, rig, |bone| {
                    let ik = Some(Ik::new(animator, bone));
                    state.command(EngineCommand::SetIk { id, ik });
                });
            }
        });
    }
    if scene.animator(id).is_some() {
        return;
    }
    ui.menu_button("Animator", |ui| {
        for (rig, asset) in scene.rigs() {
            if ui.button(&asset.name).clicked() {
                let animator = Some(Animator::new(rig));
                state.command(EngineCommand::SetAnimator { id, animator });
            }
        }
    });
}

fn bone_menu(ui: &mut Ui, title: &str, scene: &Scene, rig: RigId, mut choose: impl FnMut(u16)) {
    let Some(asset) = scene.rig(rig) else { return };
    ui.menu_button(title, |ui| {
        egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
            for (i, bone) in asset.rig.bones.iter().enumerate() {
                if ui.button(&bone.name).clicked() {
                    choose(i as u16);
                    ui.close();
                }
            }
        });
    });
}

/// A choice of a bone. `none` names the choice of none, if that is allowed.
pub(crate) fn bone_choice(
    ui: &mut Ui,
    salt: &str,
    value: &mut Option<u16>,
    rig: &Rig,
    none: Option<&str>,
) -> bool {
    let name = |bone: Option<u16>| {
        let bone = bone.and_then(|b| rig.bones.get(usize::from(b)));
        bone.map_or(none.unwrap_or_default(), |b| b.name.as_str())
    };
    let mut changed = false;
    ComboBox::from_id_salt(salt).selected_text(name(*value)).show_ui(ui, |ui| {
        let all = (0..rig.bones.len() as u16).map(Some);
        for bone in none.map(|_| None).into_iter().chain(all) {
            changed |= ui.selectable_value(value, bone, name(bone)).changed();
        }
    });
    changed
}

fn shapes_section(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId, rig: &Rig) {
    let mut morphs = scene.morphs(id).unwrap_or_default();
    let mut changed = false;
    properties(ui, "shapes", |ui| {
        for morph in &rig.morphs {
            let mut weight = morphs.0.get(&morph.name).copied().unwrap_or(morph.rest);
            if slider(ui, &morph.name, &mut weight, 0.0..=1.0) {
                morphs.0.insert(morph.name.clone(), weight);
                changed = true;
            }
        }
    });
    if changed {
        state.edit(EngineCommand::SetMorphs { id, morphs: Some(morphs) });
    }
    if scene.morphs(id).is_some() && ui.small_button("Reset shapes").clicked() {
        state.command(EngineCommand::SetMorphs { id, morphs: None::<Morphs> });
    }
}

fn pull_section(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId, current: Ik) {
    let name = |id: EntityId| scene.name(id).map(|n| n.to_string()).unwrap_or_default();
    let mut new = current;
    let mut changed = false;
    let asset = scene.animator(current.animator).and_then(|a| scene.rig(a.rig));
    ui.weak(format!("Of {}", name(current.animator)));
    properties(ui, "pull", |ui| {
        if let Some(asset) = asset {
            ui.label("Bone");
            let mut bone = Some(new.bone);
            if bone_choice(ui, "pulled bone", &mut bone, &asset.rig, None) {
                new.bone = bone.unwrap_or(new.bone);
                changed = true;
            }
            ui.end_row();
        }
        ui.label("Bones that turn");
        let turning = DragValue::new(&mut new.turning).range(1..=Ik::MOST_TURNING);
        changed |= ui.add(turning).on_hover_text("Two for an arm or a leg").changed();
        ui.end_row();
        changed |= slider(ui, "Weight", &mut new.weight, 0.0..=1.0);
        changed |= check(ui, "Align", &mut new.align, "Also gives the bone this rotation");
        ui.label("Bends towards");
        let shown = new.pole.map_or("Nothing".to_owned(), name);
        ComboBox::from_id_salt("pole").selected_text(shown).show_ui(ui, |ui| {
            changed |= ui.selectable_value(&mut new.pole, None, "Nothing").changed();
            let mut others = Vec::new();
            scene.collect_with::<Transform>(&mut others);
            for other in others.into_iter().filter(|other| *other != id) {
                let label = format!("{} ({other})", name(other));
                changed |= ui.selectable_value(&mut new.pole, Some(other), label).changed();
            }
        });
        ui.end_row();
    });
    if changed {
        state.edit(EngineCommand::SetIk { id, ik: Some(new) });
    }
    if ui.small_button("Stop pulling").clicked() {
        state.command(EngineCommand::SetIk { id, ik: None });
    }
}

fn animator_section(
    ui: &mut Ui,
    state: &mut EditorState,
    cx: &UiContext<'_>,
    id: EntityId,
    current: Animator,
    rig: &Rig,
) {
    let mut new = current;
    let mut changed = false;
    let has_tree = cx.bus.scene().blend_tree(id).is_some();
    let at_rest = if has_tree { "None (blend tree)" } else { "None (at rest)" };
    let name = |clip: Option<u32>| {
        clip.and_then(|c| rig.clips.get(c as usize)).map_or(at_rest, |c| c.name.as_str())
    };
    properties(ui, "animator", |ui| {
        ui.label("Clip");
        ComboBox::from_id_salt("clip").selected_text(name(new.clip)).show_ui(ui, |ui| {
            let all = std::iter::once(None).chain((0..rig.clips.len() as u32).map(Some));
            for clip in all {
                changed |= ui.selectable_value(&mut new.clip, clip, name(clip)).changed();
            }
        });
        ui.end_row();
        changed |= slider(ui, "Speed", &mut new.speed, -2.0..=4.0);
        changed |= check(ui, "Loop", &mut new.looped, "Starts over at the end");
        changed |= slider(ui, "Fade (s)", &mut new.fade, 0.0..=2.0);
        ui.label("Root motion")
            .on_hover_text("The bone whose way over the ground moves the entity while it plays");
        changed |= bone_choice(ui, "root motion", &mut new.root_motion, rig, Some("Off"));
        ui.end_row();
    });
    if changed {
        state.edit(EngineCommand::SetAnimator { id, animator: Some(new) });
    }
    if cx.play == PlayState::Stopped {
        let length = moving_seconds(cx.bus.scene(), id, current);
        if let Some(length) = length.filter(|_| state.mode != EditorMode::Studio) {
            preview_controls(ui, state, id, length);
        }
    } else if let Some(time) = cx.animations.time(id) {
        ui.weak(format!("Plays {}, at {time:.2} s", name(cx.animations.playing(id))));
    }
    ui.weak(format!("{} bones, {} clips", rig.bones.len(), rig.clips.len()));
    if ui.small_button("Remove animator").clicked() {
        state.command(EngineCommand::SetAnimator { id, animator: None });
    }
}

fn preview_controls(ui: &mut Ui, state: &mut EditorState, id: EntityId, length: f32) {
    let old = state.preview.filter(|p| p.entity == id);
    let mut new = old;
    ui.horizontal(|ui| {
        let is_running = old.is_some_and(|p| p.running);
        let label = if is_running { "Pause clip" } else { "Preview clip" };
        let hint = "Shows the clip in the viewport without changing the scene";
        if ui.button(label).on_hover_text(hint).clicked() {
            // One that has run to its end starts over.
            let seconds = old.map_or(0.0, |p| p.seconds);
            let seconds = if seconds < length { seconds } else { 0.0 };
            new = Some(ClipPreview { entity: id, seconds, running: !is_running });
        }
        if old.is_some() && ui.button("End preview").clicked() {
            new = None;
        }
    });
    if let Some(preview) = &mut new {
        ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(60.0);
        // Rounds only the text: a rounded value would count as a change and pause the clip.
        let slider = Slider::new(&mut preview.seconds, 0.0..=length)
            .custom_formatter(|seconds, _| format!("{seconds:.2}"))
            .suffix(" s");
        if ui.add(slider).changed() {
            preview.running = false;
        }
    }
    if new != old {
        state.preview = new;
    }
}

/// Rigs of the scene.
pub fn settings(ui: &mut Ui, state: &mut EditorState, scene: &Scene) {
    for (id, asset) in scene.rigs() {
        ui.horizontal(|ui| {
            ui.label(&asset.name);
            ui.weak(format!("{} clips", asset.rig.clips.len()));
            let hint = "Remove the rig from the scene. Nothing may use it any more";
            if ui.small_button("Remove").on_hover_text(hint).clicked() {
                state.command(EngineCommand::RemoveRig { id });
            }
        });
        let others = || scene.rigs().filter(|(o, a)| *o != id && !a.rig.clips.is_empty());
        if !asset.rig.bones.is_empty() && others().next().is_some() {
            ui.menu_button(format!("Copy clips to {} from", asset.name), |ui| {
                for (from, other) in others() {
                    if ui.button(&other.name).clicked() {
                        let (clips, bones) = (Vec::new(), Vec::new());
                        state.command(EngineCommand::RetargetClips { from, to: id, clips, bones });
                    }
                }
            })
            .response
            .on_hover_text("Bones are matched by their names");
        }
    }
}
