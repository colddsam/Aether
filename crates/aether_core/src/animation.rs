//! Rigs of the scene and the components that play their clips. `aether_animation` reads them
//! while the scene plays.

use std::collections::BTreeMap;
use std::sync::Arc;

use aether_asset::Rig;
use serde::{Deserialize, Serialize};

use crate::EntityId;
use crate::physics::check;
use crate::scene::{Scene, SceneError};

/// Identifies the bones, skins and clips of an imported model. Several entities can use them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct RigId(pub u64);

impl std::fmt::Display for RigId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug)]
pub struct RigAsset {
    pub name: String,
    pub rig: Arc<Rig>,
}

/// A rig as stored in scene files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RigRecord {
    pub id: RigId,
    pub name: String,
    pub rig: Arc<Rig>,
}

const fn one() -> f32 {
    1.0
}
const fn yes() -> bool {
    true
}
const fn usual_fade() -> f32 {
    0.2
}

/// Plays clips on the skinned meshes of the entity and of its descendants.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Animator {
    pub rig: RigId,
    /// Index of the clip that plays from the start, or null to rest. `scene_inspect` lists the
    /// clips of each rig.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<u32>,
    /// 1 is the original speed; negative values play backwards.
    #[serde(default = "one")]
    pub speed: f32,
    /// Start over at the end instead of holding the last pose.
    #[serde(default = "yes")]
    pub looped: bool,
    /// Seconds that it takes to go over to another clip.
    #[serde(default = "usual_fade")]
    pub fade: f32,
    /// Index of the bone, usually the hips, whose way over the ground moves the whole entity
    /// while the scene plays. Without one, clips move the model away from its entity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_motion: Option<u16>,
}

impl Animator {
    pub const MAX_SPEED: f32 = 10.0;
    pub const MAX_FADE: f32 = 10.0;

    pub fn new(rig: RigId) -> Self {
        Self { rig, clip: None, speed: one(), looped: yes(), fade: usual_fade(), root_motion: None }
    }

    pub(crate) fn validate(&self, scene: &Scene) -> Result<(), SceneError> {
        let rig = &scene.rig(self.rig).ok_or(SceneError::NoRig(self.rig))?.rig;
        let exists = self.clip.is_none_or(|clip| (clip as usize) < rig.clips.len());
        check(exists, "the rig has no clip with this number")?;
        check(self.root_motion.is_none_or(|b| has_bone(rig, b)), NO_BONE)?;
        check(self.speed.abs() <= Self::MAX_SPEED, "animation speed must be between -10 and 10")?;
        check(
            (0.0..=Self::MAX_FADE).contains(&self.fade),
            "animation fade must be between 0 and 10 seconds",
        )
    }
}

/// Lets the entity's mesh follow the bones of the nearest animator above it, or of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Skinned {
    pub rig: RigId,
    /// Index of the skin in the rig.
    pub skin: u32,
}

impl Skinned {
    pub(crate) fn validate(&self, scene: &Scene) -> Result<(), SceneError> {
        let rig = &scene.rig(self.rig).ok_or(SceneError::NoRig(self.rig))?.rig;
        check((self.skin as usize) < rig.skins.len(), "the rig has no skin with this number")
    }
}

const NO_BONE: &str = "the rig has no bone with this number";

fn has_bone(rig: &Rig, bone: u16) -> bool {
    usize::from(bone) < rig.bones.len()
}

/// Hangs the entity on a bone of the nearest animator above it with the same rig. Its transform
/// is then relative to the bone. If there is no such animator, it is relative to the parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub rig: RigId,
    /// Index of the bone in the rig.
    pub bone: u16,
}

impl Attachment {
    pub(crate) fn validate(&self, scene: &Scene) -> Result<(), SceneError> {
        let rig = &scene.rig(self.rig).ok_or(SceneError::NoRig(self.rig))?.rig;
        check(has_bone(rig, self.bone), NO_BONE)
    }
}

/// How much of each shape shows on the meshes of an animator, by the names of the shapes. Those
/// that are left out rest. Usually from 0 to 1. Clips that move a shape win over this.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Morphs(pub BTreeMap<String, f32>);

impl Morphs {
    pub const MOST: f32 = 10.0;

    pub(crate) fn validate(&self) -> Result<(), SceneError> {
        check(self.0.len() <= Rig::MAX_MORPHS, "there can be at most 4096 shapes")?;
        let is_fine = self.0.values().all(|v| v.abs() <= Self::MOST);
        check(is_fine, "weights of shapes must be between -10 and 10")
    }
}

const fn two() -> u8 {
    2
}

/// Pulls a bone of an animator to this entity, by turning the bones above it. This is called
/// inverse kinematics: a hand holds on to a rail, or a foot stands on a step.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Ik {
    /// The entity with the animator.
    pub animator: EntityId,
    /// Index of the bone that is pulled, such as a hand.
    pub bone: u16,
    /// How many bones above it turn: 2 for an arm or a leg.
    #[serde(default = "two")]
    pub turning: u8,
    /// Elbows and knees point towards this entity. Without one they keep the way that the clip
    /// gives them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pole: Option<EntityId>,
    /// From 0 (as the clip has it) to 1 (all the way).
    #[serde(default = "one")]
    pub weight: f32,
    /// Give the bone the rotation of this entity, too.
    #[serde(default)]
    pub align: bool,
}

impl Ik {
    pub const MOST_TURNING: u8 = 16;

    pub fn new(animator: EntityId, bone: u16) -> Self {
        Self { animator, bone, turning: two(), pole: None, weight: one(), align: false }
    }

    /// Whether the animator and the bone exist only shows while something moves, since either
    /// may be deleted at any time.
    pub(crate) fn validate(&self) -> Result<(), SceneError> {
        let turning = (1..=Self::MOST_TURNING).contains(&self.turning);
        check(turning, "from 1 to 16 bones can turn")?;
        check((0.0..=1.0).contains(&self.weight), "the weight must be between 0 and 1")
    }
}

/// Mixes clips by parameters such as speed, which scripts set. Belongs to the animator of the
/// same entity and plays whenever that has no clip of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BlendTree {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<BlendParameter>,
    pub root: BlendNode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BlendParameter {
    pub name: String,
    /// What it is until a script sets it.
    #[serde(default)]
    pub value: f32,
}

/// A part of a blend tree. Clips in the same `line` or `plane` keep in step: at any moment all
/// are at the same share of their length.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum BlendNode {
    /// Repeats one clip of the rig.
    Clip {
        clip: u32,
        #[serde(default = "one")]
        speed: f32,
    },
    /// Mixes the two neighbours of a parameter's value, for example from standing over walking to
    /// running.
    Line {
        parameter: String,
        /// Growing.
        points: Vec<LinePoint>,
    },
    /// Mixes by two parameters, for example the speed forwards and to the side.
    Plane { x: String, y: String, points: Vec<PlanePoint> },
    /// Lays one movement over another.
    Layer {
        base: Box<BlendNode>,
        over: Box<BlendNode>,
        /// Parameter that says how much of `over` shows, from 0 to 1. All of it without one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weight: Option<String>,
        /// Only this bone and those below it are covered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bone: Option<u16>,
        /// Add how `over` differs from the resting pose instead of replacing what is below.
        #[serde(default)]
        additive: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinePoint {
    pub at: f32,
    pub node: BlendNode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PlanePoint {
    pub at: [f32; 2],
    pub node: BlendNode,
}

impl BlendTree {
    pub const MOST_DEPTH: usize = 8;
    pub const MOST_NODES: usize = 256;
    pub const MOST_POINTS: usize = 32;

    /// What the tree has to be by itself.
    pub(crate) fn validate(&self) -> Result<(), SceneError> {
        check(self.parameters.len() <= 64, "a blend tree can have at most 64 parameters")?;
        for (i, p) in self.parameters.iter().enumerate() {
            let is_new = self.parameters[..i].iter().all(|other| other.name != p.name);
            let is_fine = !p.name.trim().is_empty() && p.name.chars().count() <= 128 && is_new;
            check(is_fine, "parameters need different names of 1 to 128 characters")?;
            check(p.value.is_finite(), "parameters must be finite")?;
        }
        let mut nodes = 0;
        self.check_node(&self.root, 1, &mut nodes)
    }

    fn check_node(
        &self,
        node: &BlendNode,
        depth: usize,
        nodes: &mut usize,
    ) -> Result<(), SceneError> {
        *nodes += 1;
        check(depth <= Self::MOST_DEPTH, "a blend tree can be at most 8 levels deep")?;
        check(*nodes <= Self::MOST_NODES, "a blend tree can have at most 256 parts")?;
        let known = |name: &String| {
            let exists = self.parameters.iter().any(|p| p.name == *name);
            check(exists, "the blend tree uses a parameter that it does not have")
        };
        let count = |points: usize| {
            check((1..=Self::MOST_POINTS).contains(&points), "a blend needs from 1 to 32 points")
        };
        match node {
            BlendNode::Clip { speed, .. } => {
                check((0.05..=10.0).contains(speed), "clips in a tree need a speed of 0.05 to 10")
            }
            BlendNode::Line { parameter, points } => {
                known(parameter)?;
                count(points.len())?;
                let grows = points.windows(2).all(|p| p[0].at < p[1].at);
                let is_finite = points.iter().all(|p| p.at.is_finite());
                check(grows && is_finite, "the points of a line must grow")?;
                points.iter().try_for_each(|p| self.check_node(&p.node, depth + 1, nodes))
            }
            BlendNode::Plane { x, y, points } => {
                known(x)?;
                known(y)?;
                count(points.len())?;
                let is_new = |i: usize| points[..i].iter().all(|p| p.at != points[i].at);
                let is_finite = points.iter().flat_map(|p| p.at).all(f32::is_finite);
                let is_fine = is_finite && (0..points.len()).all(is_new);
                check(is_fine, "the points of a plane must be finite and different")?;
                points.iter().try_for_each(|p| self.check_node(&p.node, depth + 1, nodes))
            }
            BlendNode::Layer { base, over, weight, .. } => {
                weight.as_ref().map_or(Ok(()), known)?;
                self.check_node(base, depth + 1, nodes)?;
                self.check_node(over, depth + 1, nodes)
            }
        }
    }

    /// Whether a rig has the clips and bones that the tree uses.
    pub(crate) fn check_rig(&self, scene: &Scene, animator: &Animator) -> Result<(), SceneError> {
        let rig = &scene.rig(animator.rig).ok_or(SceneError::NoRig(animator.rig))?.rig;
        self.root.check_rig(rig)
    }
}

impl BlendNode {
    fn check_rig(&self, rig: &Rig) -> Result<(), SceneError> {
        match self {
            Self::Clip { clip, .. } => {
                let exists = (*clip as usize) < rig.clips.len();
                check(exists, "the blend tree plays a clip that the rig does not have")
            }
            Self::Line { points, .. } => points.iter().try_for_each(|p| p.node.check_rig(rig)),
            Self::Plane { points, .. } => points.iter().try_for_each(|p| p.node.check_rig(rig)),
            Self::Layer { base, over, bone, .. } => {
                check(bone.is_none_or(|b| has_bone(rig, b)), NO_BONE)?;
                base.check_rig(rig)?;
                over.check_rig(rig)
            }
        }
    }
}

/// Adds clips of one rig to another.
#[cfg(feature = "editing")]
pub(crate) fn retarget(
    scene: &mut Scene,
    [from, to]: [RigId; 2],
    clips: &[u32],
    bones: &[[String; 2]],
) -> Result<Arc<Rig>, SceneError> {
    use aether_asset::retarget::{match_bones, retarget};
    let source = scene.rig(from).ok_or(SceneError::NoRig(from))?.rig.clone();
    let target = scene.rig(to).ok_or(SceneError::NoRig(to))?.rig.clone();
    check(from != to, "clips can only be copied to another rig")?;
    let matched = match_bones(&source, &target, bones).map_err(SceneError::Retarget)?;
    let all: Vec<u32> = (0..source.clips.len() as u32).collect();
    let mut new = target.as_ref().clone();
    for &clip in if clips.is_empty() { &all } else { clips } {
        let clip = source.clips.get(clip as usize);
        let clip = clip.ok_or(SceneError::InvalidValue("the rig has no clip with this number"))?;
        let mut clip = retarget(&source, &target, clip, &matched);
        // Scripts choose clips by name.
        let name = clip.name.clone();
        let mut names = std::iter::once(name.clone()).chain((2..).map(|i| format!("{name} {i}")));
        let is_free = |n: &String| new.clips.iter().all(|c| c.name != *n);
        clip.name = names.find(is_free).unwrap_or(name);
        new.clips.push(clip);
    }
    scene.set_rig(to, Arc::new(new))
}

impl Scene {
    /// The entity whose animator moves a skinned mesh: the nearest one with the same rig.
    pub fn animator_of(&self, id: EntityId, skin: Skinned) -> Option<EntityId> {
        std::iter::successors(Some(id), |&id| self.parent(id))
            .find(|&id| self.animator(id).is_some_and(|a| a.rig == skin.rig))
    }

    /// The entity on whose bones another one hangs.
    pub fn holder_of(&self, id: EntityId, attachment: Attachment) -> Option<EntityId> {
        std::iter::successors(self.parent(id), |&id| self.parent(id))
            .find(|&id| self.animator(id).is_some_and(|a| a.rig == attachment.rig))
    }
}
