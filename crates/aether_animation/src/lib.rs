//! Plays the clips of skinned models: works out where their bones are, bends the meshes that
//! hang on them, and moves what else does. The bent triangles take the same way to the screen as
//! those of soft bodies. See `engineering/adr/0004-skinning-on-the-processor.md`.

mod ground;
mod ik;
mod player;
pub mod pose;
mod tree;

use std::collections::BTreeMap;
use std::sync::Arc;

use aether_core::asset::rig::{BonePose, Property};
use aether_core::asset::{Rig, Ties};
use aether_core::glam::{Affine3A, Vec3};
use aether_core::{
    Animator, Attachment, BlendTree, CommandBus, CommandError, EntityId, Ik, Scene, Skinned,
};

pub use ground::Ground;
use ik::Goal;
use player::Player;

/// Seconds of one round of a blend tree that nothing plays yet.
pub fn tree_seconds(tree: &BlendTree, rig: &Rig) -> f32 {
    tree::Tree::new(tree, rig).seconds(rig)
}

/// A mesh that hangs on the bones of an animator.
struct Bound {
    skin: Skinned,
    rig: Arc<Rig>,
    animator: EntityId,
    /// Stamp of the mesh that `points` are from.
    stamp: u64,
    /// What moves the points, if the mesh has other ones than when it was imported.
    ties: Option<Ties>,
    /// The mesh in its own shape.
    points: Vec<Vec3>,
    point_of: Vec<u32>,
    alive: bool,
}

impl Bound {
    /// `None` if nobody knows what moves the points of the mesh.
    fn new(scene: &Scene, id: EntityId, skin: Skinned, animator: EntityId) -> Option<Self> {
        let rig = scene.rig(skin.rig)?.rig.clone();
        let mesh = scene.mesh(id)?;
        let stamp = mesh.stamp()?;
        let (triangles, point_of) = mesh.triangulate();
        let count = point_of.iter().max().map_or(0, |&last| last as usize + 1);
        let hold = rig.skins.get(skin.skin as usize)?;
        let ties = mesh.ties();
        let fits =
            ties.as_ref().unwrap_or(&hold.ties).fits(count, hold.bones.len(), rig.morphs.len());
        if count == 0 || !fits {
            return None;
        }
        let mut points = vec![Vec3::ZERO; count];
        for (&point, &position) in point_of.iter().zip(&triangles.positions) {
            points[point as usize] = position;
        }
        Some(Self { skin, rig, animator, stamp, ties, points, point_of, alive: true })
    }

    fn ties(&self) -> &Ties {
        self.ties.as_ref().unwrap_or(&self.rig.skins[self.skin.skin as usize].ties)
    }
}

/// Something that pulls a bone.
struct Puller {
    id: EntityId,
    ik: Ik,
    /// That of the component, or what a script has set.
    weight: f32,
}

/// Something that hangs on a bone.
struct Held {
    id: EntityId,
    animator: EntityId,
    bone: usize,
    /// Clips change its light or camera.
    has_settings: bool,
}

/// What is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    /// The scene plays.
    #[default]
    Play,
    /// One animator, while the scene is edited.
    Preview(EntityId),
    /// One animator whose bones are posed by hand. Nothing else pulls them.
    Pose(EntityId),
    /// Only shapes, while the scene is edited. Bones rest.
    Rest,
}

/// Plays the animators of a scene, or shows one of them while the scene is edited.
#[derive(Default)]
pub struct Animations {
    players: BTreeMap<EntityId, Player>,
    meshes: BTreeMap<EntityId, Bound>,
    /// In the order of their entities.
    pullers: Vec<Puller>,
    held: Vec<Held>,
    /// Whether anything that hangs on a bone has a body, itself or below it.
    holds_bodies: bool,
    /// [`CommandBus::edits`] of the last [`Self::sync`].
    edits: Option<u64>,
    mode: Mode,
    /// Meshes have to be bent again, even if no bone moved.
    is_stale: bool,
    /// Meshes that no longer hang on bones.
    released: Vec<EntityId>,
    /// Meshes and pullers that do not fit, by what was wrong with them.
    unfit: BTreeMap<EntityId, u64>,
    problems: Vec<String>,
    ids: Vec<EntityId>,
    moved: Vec<EntityId>,
    work: pose::Work,
    places: Vec<Affine3A>,
}

/// Where [`Animations`] writes to: a scene that plays, or a preview.
trait Stage {
    fn deform(&mut self, id: EntityId, points: &[Vec3], point_of: &[u32]);
    fn restore(&mut self, id: EntityId);
    fn attach(&mut self, id: EntityId, place: Affine3A);
    fn light(&mut self, id: EntityId, settings: impl Iterator<Item = (Property, [f32; 4])>);
}

impl Stage for aether_core::Simulated<'_> {
    fn deform(&mut self, id: EntityId, points: &[Vec3], point_of: &[u32]) {
        self.deform(id, points, point_of);
    }
    fn restore(&mut self, id: EntityId) {
        self.restore(id);
    }
    fn attach(&mut self, id: EntityId, place: Affine3A) {
        self.attach(id, place);
    }
    fn light(&mut self, id: EntityId, settings: impl Iterator<Item = (Property, [f32; 4])>) {
        self.light(id, settings);
    }
}

impl Stage for aether_core::Preview<'_> {
    fn deform(&mut self, id: EntityId, points: &[Vec3], point_of: &[u32]) {
        self.deform(id, points, point_of);
    }
    fn restore(&mut self, id: EntityId) {
        self.restore(id);
    }
    fn attach(&mut self, id: EntityId, place: Affine3A) {
        self.attach(id, Some(place));
    }
    fn light(&mut self, id: EntityId, settings: impl Iterator<Item = (Property, [f32; 4])>) {
        self.light(id, settings);
    }
}

/// What pulls the bones of an animator, one after the other, as seen from the model.
fn goals<'a>(
    scene: &'a Scene,
    pullers: &'a [Puller],
    animator: EntityId,
    bones: usize,
) -> impl FnMut(usize, &[Affine3A]) -> Option<Goal> + 'a {
    let mut own =
        pullers.iter().filter(move |p| p.ik.animator == animator && usize::from(p.ik.bone) < bones);
    move |_, places| {
        own.find_map(|p| {
            let place = scene.place_in(p.id, animator, places)?;
            let pole = p.ik.pole.and_then(|pole| scene.place_in(pole, animator, places));
            Some(Goal {
                bone: p.ik.bone,
                turning: p.ik.turning,
                place: place.translation.into(),
                rotation: p.ik.align.then(|| place.to_scale_rotation_translation().1),
                pole: pole.map(|p| p.translation.into()),
                weight: p.weight,
            })
        })
    }
}

impl Animations {
    /// Prepares a scene that has just begun to play.
    pub fn start(&mut self, bus: &CommandBus) {
        self.stop();
        self.sync(bus);
    }

    /// Forgets the scene.
    pub fn stop(&mut self) {
        self.players.clear();
        self.meshes.clear();
        self.pullers.clear();
        self.held.clear();
        self.released.clear();
        self.unfit.clear();
        self.problems.clear();
        (self.edits, self.mode) = (None, Mode::Play);
    }

    /// Takes over what has been edited since the last call. Costs nothing if there is nothing.
    pub fn sync(&mut self, bus: &CommandBus) {
        if self.edits == Some(bus.edits()) {
            return;
        }
        self.edits = Some(bus.edits());
        // An edit may have built the triangles of a mesh anew.
        self.is_stale = true;
        let scene = bus.scene();
        let mut ids = std::mem::take(&mut self.ids);

        let mode = self.mode;
        let is_shown = |id| match mode {
            Mode::Preview(only) | Mode::Pose(only) => only == id,
            Mode::Play | Mode::Rest => true,
        };
        let animator = |id| scene.animator(id).filter(|_| is_shown(id));
        self.players.retain(|&id, _| animator(id).is_some());
        scene.collect_with::<Animator>(&mut ids);
        for &id in &ids {
            let Some(animator) = animator(id) else { continue };
            let Some(asset) = scene.rig(animator.rig) else { continue };
            match self.players.get_mut(&id) {
                Some(player) if Arc::ptr_eq(&player.rig, &asset.rig) => player.follow(animator),
                _ => drop(self.players.insert(id, Player::new(asset.rig.clone(), animator))),
            }
            if let Some(player) = self.players.get_mut(&id) {
                player.follow_parts(scene.morphs(id), scene.blend_tree(id));
            }
        }

        self.meshes.values_mut().for_each(|m| m.alive = false);
        scene.collect_with::<Skinned>(&mut ids);
        for &id in &ids {
            // Cloth is moved by physics.
            if let Some(skin) = scene.skin(id).filter(|_| scene.soft_body(id).is_none()) {
                self.bind(scene, id, skin);
            }
        }
        let released = &mut self.released;
        self.meshes.retain(|&id, m| {
            if !m.alive {
                released.push(id);
            }
            m.alive
        });

        scene.collect_with::<Ik>(&mut ids);
        if matches!(mode, Mode::Rest | Mode::Pose(_)) {
            ids.clear();
        }
        self.sync_pullers(scene, &ids);
        self.held.clear();
        self.holds_bodies = false;
        scene.collect_with::<Attachment>(&mut ids);
        for &id in ids.iter().filter(|_| mode != Mode::Rest) {
            let Some(attachment) = scene.attachment(id) else { continue };
            let Some(animator) = scene.holder_of(id, attachment) else { continue };
            if let Some(player) = self.players.get(&animator) {
                let bone = usize::from(attachment.bone);
                let has_settings = (scene.light(id).is_some() || scene.camera(id).is_some())
                    && player.shown_settings.iter().any(|s| usize::from(s.bone) == bone);
                self.held.push(Held { id, animator, bone, has_settings });
                self.holds_bodies |= has_body(scene, id);
            }
        }
        self.ids = ids;
    }

    fn sync_pullers(&mut self, scene: &Scene, ids: &[EntityId]) {
        let old = std::mem::take(&mut self.pullers);
        for &id in ids {
            let Some(ik) = scene.ik(id) else { continue };
            let known = old.iter().find(|p| p.id == id && p.ik.weight == ik.weight);
            self.pullers.push(Puller { id, ik, weight: known.map_or(ik.weight, |p| p.weight) });
            let Some(rig) = scene.animator(ik.animator).and_then(|a| scene.rig(a.rig)) else {
                self.complain(scene, id, 1, "pulls nothing: the animator that it needs is gone");
                continue;
            };
            if usize::from(ik.bone) >= rig.rig.bones.len() {
                self.complain(scene, id, 2, "pulls nothing: the rig has no such bone");
            } else {
                self.unfit.remove(&id);
            }
        }
    }

    fn complain(&mut self, scene: &Scene, id: EntityId, reason: u64, message: &str) {
        if self.unfit.insert(id, reason) != Some(reason) {
            let name = scene.name(id).map(|n| n.to_string()).unwrap_or_default();
            self.problems.push(format!("{name} {message}"));
        }
    }

    fn bind(&mut self, scene: &Scene, id: EntityId, skin: Skinned) {
        let Some(animator) = scene.animator_of(id, skin) else { return };
        let Some(player) = self.players.get(&animator) else { return };
        let Some(stamp) = scene.mesh(id).and_then(|m| m.stamp()) else { return };
        let is_same_rig =
            |rig: &Arc<Rig>| scene.rig(skin.rig).is_some_and(|r| Arc::ptr_eq(rig, &r.rig));
        let is_known = self
            .meshes
            .get(&id)
            .is_some_and(|old| (old.stamp, old.skin) == (stamp, skin) && is_same_rig(&old.rig));
        let new =
            if is_known { self.meshes.remove(&id) } else { Bound::new(scene, id, skin, animator) };
        let Some(new) = new else {
            let message = "cannot follow its bones: its points were added or removed since it \
                           was imported";
            return self.complain(scene, id, stamp, message);
        };
        // At rest, most meshes simply have their own shape.
        let shows = |s: &aether_core::asset::rig::Shift| player.morphs()[usize::from(s.morph)];
        if self.mode != Mode::Rest || new.ties().shifts.iter().any(|s| shows(s) != 0.0) {
            self.meshes.insert(id, Bound { alive: true, animator, ..new });
        } else if is_known {
            self.released.push(id);
        }
        self.unfit.remove(&id);
    }

    /// Why meshes do not move, once for each.
    pub fn take_problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.problems)
    }

    /// Called at the start of each tick, before scripts.
    pub fn begin_tick(&mut self) {
        self.players.values_mut().for_each(Player::begin_tick);
    }

    /// Lets the clips go on.
    pub fn tick(&mut self, seconds: f32) {
        self.players.values_mut().for_each(|p| p.tick(seconds));
    }

    /// Hands out how far each animator with root motion went over the ground since the last
    /// call, as seen from its model.
    pub fn take_ways(&mut self, mut visit: impl FnMut(EntityId, Ground)) {
        for (&id, player) in &mut self.players {
            if player.animator.root_motion.is_some() {
                visit(id, player.take_way());
            }
        }
    }

    /// Puts whatever hangs on bones to where those are after the last tick, for physics and
    /// scripts. Returns whether bodies are among it.
    pub fn attach(&mut self, bus: &mut CommandBus) -> bool {
        let Self { players, pullers, held, places, .. } = self;
        for (&id, player) in players.iter_mut() {
            if held.iter().all(|h| h.animator != id) {
                continue;
            }
            let count = player.rig.bones.len();
            player.bones_now(goals(bus.scene(), pullers, id, count), places);
            for h in held.iter().filter(|h| h.animator == id) {
                bus.attach(h.id, places[h.bone]);
            }
        }
        self.holds_bodies
    }

    /// Bends the meshes of a playing scene to where their bones are, `share` of the way between
    /// the last two ticks.
    pub fn show(&mut self, bus: &mut CommandBus, share: f32) -> Result<(), CommandError> {
        self.sync(bus);
        if !self.place_bones(bus.scene(), share) {
            return Ok(());
        }
        bus.simulate(|scene| self.write(scene))
    }

    fn set_mode(&mut self, bus: &mut CommandBus, mode: Mode) -> Result<(), CommandError> {
        if self.mode != mode {
            self.end_preview(bus)?;
            (self.mode, self.edits) = (mode, None);
        }
        Ok(())
    }

    /// Shows a moment of the clip that an animator is set to, or of its blend tree, while the
    /// scene is edited.
    pub fn preview(
        &mut self,
        bus: &mut CommandBus,
        id: EntityId,
        seconds: f32,
    ) -> Result<(), CommandError> {
        self.set_mode(bus, Mode::Preview(id))?;
        self.sync(bus);
        if let Some(player) = self.players.get_mut(&id) {
            player.hold(player.animator.clip, seconds);
        }
        if self.place_bones(bus.scene(), 1.0) {
            bus.preview(|scene| self.write(scene))?;
        }
        Ok(())
    }

    /// Shows a moment of a clip while the scene is edited, with some bones posed by hand, relative
    /// to their parents, and some shapes weighted by hand. Shows the keys as they are: without root motion, and without what pulls
    /// bones.
    pub fn preview_pose(
        &mut self,
        bus: &mut CommandBus,
        id: EntityId,
        clip: Option<u32>,
        seconds: f32,
        bones: &[(u16, BonePose)],
        shapes: &[(u16, f32)],
    ) -> Result<(), CommandError> {
        self.set_mode(bus, Mode::Pose(id))?;
        self.sync(bus);
        if let Some(player) = self.players.get_mut(&id) {
            player.pose(clip, seconds, bones, shapes);
        }
        if self.place_bones(bus.scene(), 1.0) {
            bus.preview(|scene| self.write(scene))?;
        }
        Ok(())
    }

    /// Shows the scene as it is edited: bones rest, and only the shapes that are set show.
    pub fn show_rest(&mut self, bus: &mut CommandBus) -> Result<(), CommandError> {
        self.set_mode(bus, Mode::Rest)?;
        self.sync(bus);
        if self.is_stale {
            self.is_stale = false;
            self.moved.clear();
            self.moved.extend(self.players.keys());
            if !(self.released.is_empty() && self.meshes.is_empty()) {
                bus.preview(|scene| self.write(scene))?;
            }
        }
        Ok(())
    }

    /// Shows everything in its own shape again.
    pub fn end_preview(&mut self, bus: &mut CommandBus) -> Result<(), CommandError> {
        self.released.extend(self.meshes.keys());
        self.meshes.clear();
        if !(self.released.is_empty() && self.held.is_empty()) {
            let held = std::mem::take(&mut self.held);
            bus.preview(|scene| {
                self.write(scene);
                held.iter().for_each(|h| scene.attach(h.id, None));
            })?;
        }
        self.stop();
        Ok(())
    }

    /// Returns whether anything has to change.
    fn place_bones(&mut self, scene: &Scene, share: f32) -> bool {
        let Self { players, pullers, moved, .. } = self;
        moved.clear();
        for (&id, player) in players {
            let count = player.rig.bones.len();
            if player.place_bones(share, goals(scene, pullers, id, count)) || self.is_stale {
                moved.push(id);
            }
        }
        self.is_stale = false;
        let is_moved = |id| self.moved.binary_search(id).is_ok();
        !self.released.is_empty()
            || self.meshes.values().any(|m| is_moved(&m.animator))
            || self.held.iter().any(|h| is_moved(&h.animator))
            // `attach` has put these to the end of the tick.
            || (self.mode == Mode::Play && !self.held.is_empty())
    }

    fn write(&mut self, stage: &mut impl Stage) {
        for id in self.released.drain(..) {
            stage.restore(id);
        }
        for held in &self.held {
            if let Some(player) = self.players.get(&held.animator) {
                stage.attach(held.id, player.bones[held.bone]);
                if held.has_settings {
                    let own = player.shown_settings.iter();
                    let own = own.filter(|s| usize::from(s.bone) == held.bone);
                    stage.light(held.id, own.map(|s| (s.property, s.value)));
                }
            }
        }
        for (&id, mesh) in &self.meshes {
            if self.moved.binary_search(&mesh.animator).is_err() {
                continue;
            }
            let (Some(player), Some(skin)) =
                (self.players.get(&mesh.animator), mesh.rig.skins.get(mesh.skin.skin as usize))
            else {
                continue;
            };
            let (bones, morphs) = match self.mode {
                Mode::Rest => (None, player.morphs()),
                _ => (Some(&*player.bones), &*player.shown_morphs),
            };
            pose::bend(skin, mesh.ties(), bones, morphs, &mesh.points, &mut self.work);
            stage.deform(id, &self.work.points, &mesh.point_of);
        }
    }

    // ---- what scripts and tools ask -----------------------------------------------------------

    /// The animator that an entity means: its own, or else the first one below it.
    pub fn find(&self, scene: &Scene, id: EntityId) -> Option<EntityId> {
        if self.players.contains_key(&id) {
            return Some(id);
        }
        scene.children(id)?.iter().find_map(|&child| self.find(scene, child))
    }

    pub fn rig(&self, animator: EntityId) -> Option<&Arc<Rig>> {
        self.players.get(&animator).map(|p| &p.rig)
    }

    /// Goes over to a clip in `fade` seconds, or in the usual time of the animator. Does nothing
    /// if the clip already plays. Without a clip, the blend tree plays, or else all rests.
    pub fn play(&mut self, animator: EntityId, clip: Option<u32>, looped: bool, fade: Option<f32>) {
        if let Some(player) = self.players.get_mut(&animator) {
            player.play(clip, looped, fade.unwrap_or(player.animator.fade));
        }
    }

    pub fn set_speed(&mut self, animator: EntityId, speed: f32) {
        if let Some(player) = self.players.get_mut(&animator) {
            player.set_speed(speed);
        }
    }

    /// Changes a parameter of the blend tree. Returns whether there is one with this name.
    pub fn set_parameter(&mut self, animator: EntityId, name: &str, value: f32) -> bool {
        let tree = self.players.get_mut(&animator).and_then(Player::tree_mut);
        value.is_finite() && tree.is_some_and(|t| t.set(name, value))
    }

    pub fn parameter(&self, animator: EntityId, name: &str) -> Option<f32> {
        self.players.get(&animator)?.tree()?.get(name)
    }

    /// Seconds of one round of the blend tree as its parameters are now.
    pub fn tree_seconds(&self, animator: EntityId) -> Option<f32> {
        let player = self.players.get(&animator)?;
        Some(player.tree()?.seconds(&player.rig))
    }

    /// Changes how much of a shape shows. Returns whether there is one with this name.
    pub fn set_morph(&mut self, animator: EntityId, name: &str, weight: f32) -> bool {
        let player = self.players.get_mut(&animator);
        weight.is_finite() && player.is_some_and(|p| p.set_morph(name, weight))
    }

    pub fn morph(&self, animator: EntityId, name: &str) -> Option<f32> {
        self.players.get(&animator)?.morph(name)
    }

    /// Changes how much an entity pulls a bone, from 0 to 1. Returns whether it pulls one.
    pub fn set_pull(&mut self, id: EntityId, weight: f32) -> bool {
        let puller = self.pullers.iter_mut().find(|p| p.id == id);
        puller.map(|p| p.weight = weight.clamp(0.0, 1.0)).is_some()
    }

    /// The clip that plays, unless it has reached its end.
    pub fn playing(&self, animator: EntityId) -> Option<u32> {
        self.players.get(&animator).filter(|p| !p.is_finished())?.clip()
    }

    /// The moment of the current clip, in seconds.
    pub fn time(&self, animator: EntityId) -> Option<f32> {
        self.players.get(&animator).map(Player::time)
    }

    /// Where one bone is in the space of the animator after the last tick, whatever is shown.
    pub fn bone_now(&mut self, scene: &Scene, animator: EntityId, bone: usize) -> Option<Affine3A> {
        let Self { players, pullers, places, .. } = self;
        let player = players.get_mut(&animator)?;
        let count = player.rig.bones.len();
        player.bones_now(goals(scene, pullers, animator, count), places);
        places.get(bone).copied()
    }

    /// Where the bones of an animator are in its own space, as last shown.
    pub fn bones(&self, animator: EntityId) -> Option<&[Affine3A]> {
        let player = self.players.get(&animator).filter(|_| self.mode != Mode::Rest);
        player.map(|p| p.bones.as_slice())
    }

    /// Animators and the meshes that they move.
    pub fn counts(&self) -> (usize, usize) {
        (self.players.len(), self.meshes.len())
    }
}

fn has_body(scene: &Scene, id: EntityId) -> bool {
    scene.body(id).is_some()
        || scene.character(id).is_some()
        || scene.children(id).is_some_and(|c| c.iter().any(|&child| has_body(scene, child)))
}
