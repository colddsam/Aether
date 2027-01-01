//! Commands that build rigs and tie meshes to them. Each is worked out into simpler commands,
//! which run as one step, so that undoing is exact.

use std::sync::Arc;

use aether_asset::Rig;
use aether_asset::rig::{Bone, BonePose, PointWeights, Skin, Ties};
use aether_dcc::rigging::{
    ClipEdit, Home, NewBone, RigEdit, WeightEdit, WeightJob, bone_lines,
    edit_clips as edit_all_clips, edit_rig as edit, edit_weights, new_rig,
};
use aether_dcc::{BMesh, DccOp};
use glam::{Affine3A, Vec3};
use serde::{Deserialize, Serialize};

use crate::EntityId;
use crate::RigId;
use crate::animation::*;
use crate::command::EngineCommand;
use crate::components::Transform;
use crate::components::{EntityDesc, MeshSource};
use crate::links::{LinkedItem, LinkedKind};
use crate::physics::check;
use crate::scene::{Scene, SceneError};

/// Changes how much a bone moves the vertices of the entity's mesh.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct EditWeights {
    pub id: EntityId,
    /// Index of the bone in the rig of the entity's skin.
    pub bone: u16,
    pub change: WeightEdit,
}

impl BlendNode {
    /// Follows bones to their new numbers.
    fn renumber(&mut self, homes: &[Home]) {
        match self {
            Self::Clip { .. } => {}
            Self::Line { points, .. } => points.iter_mut().for_each(|p| p.node.renumber(homes)),
            Self::Plane { points, .. } => points.iter_mut().for_each(|p| p.node.renumber(homes)),
            Self::Layer { base, over, bone, .. } => {
                if let Some(bone) = bone {
                    *bone = homes.get(usize::from(*bone)).map_or(*bone, |h| h.bone);
                }
                base.renumber(homes);
                over.renumber(homes);
            }
        }
    }
}

/// Gives the clips of a blend tree their new numbers. Returns false if one of them is gone.
fn renumber_clips(node: &mut BlendNode, homes: &[Option<u32>]) -> bool {
    match node {
        BlendNode::Clip { clip, .. } => {
            let home = homes.get(*clip as usize).copied().flatten();
            *clip = home.unwrap_or(*clip);
            home.is_some()
        }
        BlendNode::Line { points, .. } => {
            points.iter_mut().all(|p| renumber_clips(&mut p.node, homes))
        }
        BlendNode::Plane { points, .. } => {
            points.iter_mut().all(|p| renumber_clips(&mut p.node, homes))
        }
        BlendNode::Layer { base, over, .. } => {
            renumber_clips(base, homes) && renumber_clips(over, homes)
        }
    }
}

/// Name of the only bone of rigs that move one light or camera.
pub const LAMP_BONE: &str = "Lamp";

/// Puts a light or camera on the first bone of a new entity, which takes its place and plays the
/// clips of `rig`.
pub fn hold(
    scene: &Scene,
    lamp: EntityId,
    holder: EntityId,
    rig: RigId,
    name: String,
) -> Vec<EngineCommand> {
    let parent = scene.parent(lamp);
    let position = |ids: &[EntityId]| ids.iter().position(|e| *e == lamp);
    let index = match parent {
        Some(parent) => scene.children(parent).and_then(|c| position(&c)),
        None => position(scene.roots()),
    };
    let entity = EntityDesc::empty(name);
    let mut commands = vec![
        EngineCommand::Spawn { id: Some(holder), parent, index, entity },
        EngineCommand::SetAnimator { id: holder, animator: Some(Animator::new(rig)) },
    ];
    let attachment = scene.attachment(lamp);
    if attachment.is_some() {
        commands.push(EngineCommand::SetAttachment { id: holder, attachment });
    }
    commands.extend([
        EngineCommand::Reparent {
            id: lamp,
            parent: Some(holder),
            index: None,
            keep_world_transform: false,
        },
        EngineCommand::SetTransform { id: lamp, transform: Transform::IDENTITY },
        EngineCommand::SetAttachment { id: lamp, attachment: Some(Attachment { rig, bone: 0 }) },
    ]);
    commands
}

/// The entity that plays the clips of a light or camera, and the bone that it hangs on.
pub fn mover_of(scene: &Scene, lamp: EntityId) -> Option<(EntityId, Attachment)> {
    let is_lamp = scene.light(lamp).is_some() || scene.camera(lamp).is_some();
    let attachment = scene.attachment(lamp).filter(|_| is_lamp)?;
    Some((scene.holder_of(lamp, attachment)?, attachment))
}

/// What it takes to give a light or camera keys.
pub(crate) fn animate(
    scene: &Scene,
    lamp: EntityId,
    holder: EntityId,
    rig: RigId,
    clip: Option<&str>,
) -> Result<Vec<EngineCommand>, SceneError> {
    let place = scene.transform(lamp).ok_or(SceneError::NotFound(lamp))?;
    let is_lamp = scene.light(lamp).is_some() || scene.camera(lamp).is_some();
    check(is_lamp, "only lights and cameras can get keys this way")?;
    check(
        !scene.is_led_elsewhere(lamp),
        "another program moves it; take over its movement with lead_movement first",
    )?;
    check(mover_of(scene, lamp).is_none(), "it hangs on a bone already, whose clips can move it")?;
    check(
        scene.body(lamp).is_none() && scene.character(lamp).is_none(),
        "physics moves it, which clips cannot do at the same time",
    )?;
    let name = scene.name(lamp).map(|n| n.to_string()).unwrap_or_default();
    let clip = clip.unwrap_or(&name).to_owned();
    let Transform { translation, rotation, scale } = place;
    let rest = BonePose { translation, rotation, scale };
    let bones = vec![Bone { name: LAMP_BONE.to_owned(), parent: None, rest }];
    // An empty one; what the name may be is checked like for other clips.
    let empty = Rig { bones, ..Rig::default() };
    let edited = edit_all_clips(&empty, &[ClipEdit::AddClip { name: clip, copy: None }])?;
    let new = Arc::new(edited.rig);
    let mut commands = vec![EngineCommand::AddRig { id: Some(rig), name: name.clone(), rig: new }];
    let short: String = name.chars().take(100).collect();
    commands.extend(hold(scene, lamp, holder, rig, format!("{short} movement")));
    let animator = Some(Animator { clip: Some(0), ..Animator::new(rig) });
    commands.push(EngineCommand::SetAnimator { id: holder, animator });
    // The other program has to know whose clips these are.
    let linked = scene.links().find_map(|(link, asset)| {
        let (id, item) = asset.link.item_of(lamp)?;
        (item.entity == Some(lamp)).then(|| (link, asset, id.to_owned()))
    });
    if let Some((id, asset, item)) = linked {
        let mut link = (*asset.link).clone();
        if let Some(item) = link.items.get_mut(&item) {
            item.holder = Some(holder);
        }
        let of_rig = LinkedItem { asset: Some(rig.0), ..LinkedItem::new(LinkedKind::Rig) };
        link.items.insert(format!("{item}/rig"), of_rig);
        commands.push(EngineCommand::SetLink { id, link: Arc::new(link) });
    }
    Ok(commands)
}

/// What changing the clips of a rig does to it and to everything that plays them.
pub(crate) fn edit_clips(
    scene: &Scene,
    id: RigId,
    edits: &[ClipEdit],
) -> Result<Vec<EngineCommand>, SceneError> {
    let old = &scene.rig(id).ok_or(SceneError::NoRig(id))?.rig;
    let edited = edit_all_clips(old, edits)?;
    let mut commands = vec![EngineCommand::SetRig { id, rig: Arc::new(edited.rig) }];
    if edited.homes.iter().zip(0..).all(|(home, old)| *home == Some(old)) {
        return Ok(commands);
    }
    let mut users = Vec::new();
    scene.collect_with::<Animator>(&mut users);
    // Old numbers have to fit as long as they are in use, so users change to none first.
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for id_user in users {
        let Some(animator) = scene.animator(id_user).filter(|a| a.rig == id) else { continue };
        let set = |clip| EngineCommand::SetAnimator {
            id: id_user,
            animator: Some(Animator { clip, ..animator }),
        };
        if let Some(clip) = animator.clip {
            let home = edited.homes.get(clip as usize).copied().flatten();
            if home != Some(clip) {
                before.push(set(None));
                after.extend(home.map(|clip| set(Some(clip))));
            }
        }
        if let Some(tree) = scene.blend_tree(id_user) {
            let mut new = tree.clone();
            let is_whole = renumber_clips(&mut new.root, &edited.homes);
            check(is_whole, "a blend tree plays this clip: take it out of there first")?;
            if new != tree {
                before.push(EngineCommand::SetBlendTree { id: id_user, blend_tree: None });
                after.push(EngineCommand::SetBlendTree { id: id_user, blend_tree: Some(new) });
            }
        }
    }
    before.append(&mut commands);
    before.append(&mut after);
    Ok(before)
}

/// What changing the bones of a rig does to it and to everything that uses it.
pub(crate) fn edit_rig(
    scene: &Scene,
    id: RigId,
    edits: &[RigEdit],
) -> Result<Vec<EngineCommand>, SceneError> {
    let old = &scene.rig(id).ok_or(SceneError::NoRig(id))?.rig;
    let old_count = old.bones.len();
    let edited = edit(old, edits)?;
    let home = |bone: u16| edited.homes.get(usize::from(bone)).copied();
    let mut commands = Vec::new();
    let mut users = Vec::new();
    scene.collect_with::<Animator>(&mut users);
    users.retain(|&user| scene.animator(user).is_some_and(|a| a.rig == id));
    for &user in &users {
        let Some(animator) = scene.animator(user) else { continue };
        let moved = animator.root_motion.and_then(home).filter(|h| !h.removed).map(|h| h.bone);
        if moved != animator.root_motion {
            let animator = Some(Animator { root_motion: moved, ..animator });
            commands.push(EngineCommand::SetAnimator { id: user, animator });
        }
        if let Some(tree) = scene.blend_tree(user) {
            let mut new = tree.clone();
            new.root.renumber(&edited.homes);
            if new != tree {
                commands.push(EngineCommand::SetBlendTree { id: user, blend_tree: Some(new) });
            }
        }
    }
    let mut held = Vec::new();
    scene.collect_with::<Attachment>(&mut held);
    for id_held in held {
        let Some(old) = scene.attachment(id_held).filter(|a| a.rig == id) else { continue };
        let Some(home) = home(old.bone).filter(|h| h.removed || h.bone != old.bone) else {
            continue;
        };
        let attachment = Some(Attachment { bone: home.bone, ..old });
        commands.push(EngineCommand::SetAttachment { id: id_held, attachment });
        if home.removed {
            let local = scene.transform(id_held).unwrap_or_default().affine();
            let transform = Transform::from_affine(&(home.way * local));
            commands.push(EngineCommand::SetTransform { id: id_held, transform });
        }
    }
    let mut pulling = Vec::new();
    scene.collect_with::<Ik>(&mut pulling);
    for puller in pulling {
        let Some(old) = scene.ik(puller).filter(|ik| users.contains(&ik.animator)) else {
            continue;
        };
        let Some(home) = home(old.bone).filter(|h| h.removed || h.bone != old.bone) else {
            continue;
        };
        // Its parent is no hand or foot, so nothing takes the place of a removed one.
        let ik = (!home.removed).then_some(Ik { bone: home.bone, ..old });
        commands.push(EngineCommand::SetIk { id: puller, ik });
    }
    // Old and new numbers both have to fit while one after the other changes, so the rig with
    // more bones stays the longest.
    let at = if edited.rig.bones.len() < old_count { commands.len() } else { 0 };
    commands.insert(at, EngineCommand::SetRig { id, rig: Arc::new(edited.rig) });
    Ok(commands)
}

/// The entity's mesh as one that can be edited, which knows what moves its points.
pub(crate) fn own_mesh(scene: &Scene, id: EntityId) -> Result<BMesh, SceneError> {
    let mut mesh: BMesh = match scene.mesh(id).ok_or(SceneError::NoMesh(id))? {
        MeshSource::Custom(mesh) => mesh.as_ref().clone(),
        MeshSource::Primitive(p) => p.shape().build().map_err(SceneError::InvalidValue)?,
        MeshSource::Baked(_) => return Err(SceneError::NoMesh(id)),
    };
    if !mesh.has_ties()
        && let Some(skin) = scene.skin(id)
        && let Some(asset) = scene.rig(skin.rig)
        && let Some(skin) = asset.rig.skins.get(skin.skin as usize).filter(|s| !s.ties.is_empty())
    {
        mesh.set_ties(&skin.ties);
    }
    Ok(mesh)
}

/// What tying a mesh to all bones of a rig, as both are now, takes.
pub(crate) fn bind(
    scene: &mut Scene,
    id: EntityId,
    rig: RigId,
) -> Result<Vec<EngineCommand>, SceneError> {
    // Earlier commands in a batch may have moved something.
    scene.update_world_transforms();
    let mut job = SkinJob::new(scene, id, rig)?;
    while !job.advance() {}
    job.commands(scene)
}

/// What the weights of a mesh depend on.
#[derive(Clone, PartialEq)]
struct Setting {
    stamp: Option<u64>,
    rig: Arc<Rig>,
    to_mesh: Affine3A,
}

impl Setting {
    /// Also returns the animator, or `None` if the entity needs one of its own.
    fn of(
        scene: &Scene,
        id: EntityId,
        rig_id: RigId,
        new: Option<&NewRig>,
    ) -> Result<(Self, Option<EntityId>), SceneError> {
        let rig = match new {
            Some(new) => {
                check(scene.rig(rig_id).is_none(), "another rig has this number by now")?;
                new.rig.clone()
            }
            None => scene.rig(rig_id).ok_or(SceneError::NoRig(rig_id))?.rig.clone(),
        };
        let animator = scene.animator_of(id, Skinned { rig: rig_id, skin: 0 });
        let is_free = animator.is_some() || scene.animator(id).is_none();
        check(is_free, "the entity has an animator with another rig")?;
        let world = |id| scene.world_transform(id).ok_or(SceneError::NotFound(id));
        let to_mesh = world(id)?.inverse() * world(animator.unwrap_or(id))?;
        let stamp = scene.mesh(id).ok_or(SceneError::NoMesh(id))?.stamp();
        Ok((Self { stamp, rig, to_mesh }, animator))
    }
}

/// A rig that is added to the scene together with the first mesh on it.
struct NewRig {
    name: String,
    bones: Vec<NewBone>,
    rig: Arc<Rig>,
}

/// Does what [`EngineCommand::BindSkin`] does without holding up anything: works out automatic
/// weights in short steps, on any thread, and gives the command that ties the mesh in the end.
pub struct SkinJob {
    id: EntityId,
    rig: RigId,
    new: Option<NewRig>,
    setting: Setting,
    mesh: BMesh,
    /// What each bone spans, until the work begins.
    lines: Vec<Vec<[Vec3; 2]>>,
    work: Option<WeightJob>,
    weights: Option<Vec<PointWeights>>,
}

impl SkinJob {
    pub fn new(scene: &Scene, id: EntityId, rig: RigId) -> Result<Self, SceneError> {
        Self::begin(scene, id, rig, None)
    }

    /// Also adds the rig, in the same undo step.
    pub fn with_new_rig(
        scene: &Scene,
        id: EntityId,
        name: String,
        bones: Vec<NewBone>,
    ) -> Result<Self, SceneError> {
        let rig = Arc::new(new_rig(&bones)?);
        Self::begin(scene, id, RigId(scene.next_asset_id()), Some(NewRig { name, bones, rig }))
    }

    fn begin(
        scene: &Scene,
        id: EntityId,
        rig: RigId,
        new: Option<NewRig>,
    ) -> Result<Self, SceneError> {
        let (setting, _) = Setting::of(scene, id, rig, new.as_ref())?;
        let mesh = own_mesh(scene, id)?;
        let mut lines = bone_lines(&setting.rig);
        for end in lines.iter_mut().flatten().flatten() {
            *end = setting.to_mesh.transform_point3(*end);
        }
        Ok(Self { id, rig, new, setting, mesh, lines, work: None, weights: None })
    }

    pub fn entity(&self) -> EntityId {
        self.id
    }

    pub fn rig(&self) -> RigId {
        self.rig
    }

    /// Does the next piece of work, a few milliseconds for a usual mesh. Returns true once there
    /// is none left.
    pub fn advance(&mut self) -> bool {
        if self.weights.is_some() {
            return true;
        }
        match &mut self.work {
            None => {
                let lines = std::mem::take(&mut self.lines);
                self.work = Some(WeightJob::new(&self.mesh, lines));
            }
            Some(work) => {
                if work.advance() {
                    self.weights = self.work.take().map(WeightJob::finish);
                }
            }
        }
        self.weights.is_some()
    }

    /// About how much is done, from 0 to 1.
    pub fn progress(&self) -> f32 {
        if self.weights.is_some() { 1.0 } else { self.work.as_ref().map_or(0.0, |w| w.progress()) }
    }

    /// Whether the mesh, the bones and their places are still those that the job began with. If
    /// not, it has to start over.
    pub fn is_current(&self, scene: &Scene) -> bool {
        Setting::of(scene, self.id, self.rig, self.new.as_ref()).is_ok_and(|(now, _)| {
            Arc::ptr_eq(&now.rig, &self.setting.rig)
                && (now.stamp, now.to_mesh) == (self.setting.stamp, self.setting.to_mesh)
        })
    }

    /// The command that ties the mesh, one undo step. Does the rest of the work, if there is any.
    pub fn finish(mut self, scene: &Scene) -> Result<EngineCommand, SceneError> {
        check(self.is_current(scene), "the mesh or its bones changed in the meantime")?;
        while !self.advance() {}
        let label = match &self.new {
            Some(new) => format!("New skeleton {}", new.name),
            None => EngineCommand::BindSkin { id: self.id, rig: self.rig }.label(),
        };
        Ok(EngineCommand::Batch { label, commands: self.commands(scene)? })
    }

    fn commands(self, scene: &Scene) -> Result<Vec<EngineCommand>, SceneError> {
        let Self { id, rig, new, mesh, weights, .. } = self;
        let now = Setting::of(scene, id, rig, new.as_ref())?;
        let mut commands = Vec::new();
        if let Some(NewRig { name, bones, .. }) = new {
            commands.push(EngineCommand::CreateRig { id: Some(rig), name, bones });
        }
        tie(scene, (id, rig), now, mesh, &weights.unwrap_or_default(), &mut commands)?;
        Ok(commands)
    }
}

/// Ties a mesh to all bones of a rig with these weights.
fn tie(
    scene: &Scene,
    (id, rig_id): (EntityId, RigId),
    (Setting { rig, to_mesh, .. }, animator): (Setting, Option<EntityId>),
    mut mesh: BMesh,
    weights: &[PointWeights],
    commands: &mut Vec<EngineCommand>,
) -> Result<(), SceneError> {
    if animator.is_none() {
        let animator = Some(Animator::new(rig_id));
        commands.push(EngineCommand::SetAnimator { id, animator });
    }
    let old = scene.skin(id);
    let to_model = to_mesh.inverse();
    let size = to_mesh.matrix3.determinant();
    let places = rig.rest_places();
    let binds: Vec<Affine3A> = places.iter().map(|p| p.inverse() * to_model).collect();
    let has_size = size.is_finite() && size != 0.0 && to_model.is_finite();
    check(
        has_size && binds.iter().all(Affine3A::is_finite),
        "the mesh, its animator and all bones need a size to be tied together",
    )?;

    let keeps_shapes = old.is_some_and(|s| s.rig == rig_id);
    mesh.set_weights(weights, keeps_shapes);
    commands.push(EngineCommand::SetMesh { id, mesh: Some(mesh.into()) });

    let skin = Skin {
        name: scene.name(id).map(|n| n.to_string()).unwrap_or_default(),
        bones: (0..rig.bones.len() as u16).collect(),
        binds,
        to_mesh,
        ties: Ties::default(),
    };
    let mut new = rig.as_ref().clone();
    // A skin that only this mesh uses is replaced instead of left behind.
    let mut others = Vec::new();
    scene.collect_with::<Skinned>(&mut others);
    let own = old.filter(|skin| {
        skin.rig == rig_id && !others.iter().any(|&o| o != id && scene.skin(o) == Some(*skin))
    });
    let index = match own {
        Some(own) => {
            new.skins[own.skin as usize] = skin;
            own.skin
        }
        None => {
            new.skins.push(skin);
            new.skins.len() as u32 - 1
        }
    };
    commands.push(EngineCommand::SetRig { id: rig_id, rig: Arc::new(new) });
    let skin = Some(Skinned { rig: rig_id, skin: index });
    commands.push(EngineCommand::SetSkin { id, skin });
    Ok(())
}

/// Works out new weights as an operator that sets them.
pub(crate) fn weights(scene: &Scene, edit: &EditWeights) -> Result<DccOp, SceneError> {
    let no_skin = SceneError::InvalidValue("tie the mesh to a rig with bind_skin first");
    let skinned = scene.skin(edit.id).ok_or(no_skin)?;
    let rig = &scene.rig(skinned.rig).ok_or(SceneError::NoRig(skinned.rig))?.rig;
    let skin = rig.skins.get(skinned.skin as usize);
    let skin = skin.ok_or(SceneError::InvalidValue("the rig has no skin with this number"))?;
    let slots = |bone: u16| (0u16..).zip(&skin.bones).filter(move |(_, b)| **b == bone);
    let own: Vec<u16> = slots(edit.bone).map(|(slot, _)| slot).collect();
    // The nearest bone above takes over what this one no longer moves, or else any other.
    let up = |&b: &u16| rig.bones.get(usize::from(b))?.parent;
    let mut above = std::iter::successors(up(&edit.bone), up);
    let other = above
        .find_map(|bone| slots(bone).map(|(slot, _)| slot).next())
        .or_else(|| (0..skin.bones.len() as u16).find(|slot| !own.contains(slot)));
    let run = |mesh: &BMesh| edit_weights(mesh, &own, other, &edit.change);
    let new = match scene.editable_mesh(edit.id) {
        Some(mesh) if mesh.has_weights() => run(&mesh)?,
        _ => run(&own_mesh(scene, edit.id)?)?,
    };
    Ok(DccOp::SetWeights(new))
}
