//! What Aether and another program hand each other: JSON whose long lists are base64 strings of
//! little-endian 32-bit values, as in scene files. Lengths are metres and Y is up.

use std::collections::{BTreeMap, HashSet};

use aether_asset::rig::{Interpolation, Property};
use aether_asset::{ImageFile, SurfaceMode};
use aether_core::{
    AudioListener, Body, Camera, Character, Driven, EntityId, Light, LinkedPart, SoftBody,
    Transform,
};
use aether_dcc::MeshDocument;
use aether_dcc::data::packed;
use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::gameplay::{JointInfo, ScriptInfo, SoundInfo, SourceInfo};
use crate::Error;

/// Raised when older programs could not understand a package.
pub const FORMAT: u32 = 6;
/// The oldest one that is still read. Who sends it gets answers that it understands.
pub const OLDEST_FORMAT: u32 = 4;
/// The first one that says something about bodies. Before, not to mention them was no news.
const WITH_BODIES: u32 = 5;
/// The first one with opacity, colours of vertices, further sets of UVs, up to eight bones for
/// each point, and with joints, soft bodies, characters, sounds and scripts.
const WITH_CORNERS: u32 = 6;
/// Largest package that is read, in bytes.
pub const MAX_BYTES: usize = 1 << 30;
const MAX_THINGS: usize = 100_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Package {
    pub format: u32,
    /// The program that wrote it, for messages.
    pub app: String,
    pub file: FileInfo,
    pub collections: Vec<Collection>,
    pub images: Vec<Image>,
    pub materials: Vec<Material>,
    pub rigs: Vec<Skeleton>,
    pub objects: Vec<Object>,
    /// Sound files that objects play. Not in packages before format 6.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<SoundInfo>,
    /// Scripts of objects. Not in packages before format 6.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<ScriptInfo>,
    /// IDs of everything in the file, if known. Whatever was shared and is missing here was
    /// deleted there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub present: Option<Vec<String>>,
    /// IDs of what was deleted on this side.
    pub removed: Vec<String>,
    /// What the receiver sends back with the result, so that both sides know what they agree on.
    pub receipts: BTreeMap<String, Receipt>,
    pub warnings: Vec<String>,
    /// Fields that it says nothing about, such as `body`, although its format could.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub silent: Vec<String>,
    /// Fields that it may have nothing for, because nobody asked it before. That is no news as
    /// long as both sides never agreed on anything. Only for files without links.
    #[serde(skip)]
    pub shy: Vec<String>,
    /// Decisions about what both sides changed, in requests.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub choices: super::Choices,
    /// What to answer with, in requests.
    #[serde(skip_serializing_if = "Request::is_usual")]
    pub wanted: Request,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// What both sides know already.
    #[default]
    Shared,
    /// Also what is selected here.
    Selection,
    /// The whole scene.
    All,
}

impl Request {
    fn is_usual(&self) -> bool {
        *self == Self::Shared
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileInfo {
    /// Stays the same when the file is renamed.
    pub id: String,
    pub name: String,
    /// Empty if it was never saved.
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    /// What differs, in packages from Aether. Empty for new things.
    pub fields: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub name: String,
    pub file: ImageFile,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Material {
    pub id: String,
    pub name: String,
    pub base_color: Vec3,
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: Vec3,
    pub emissive_strength: f32,
    pub normal_scale: f32,
    /// Numbers of images, by `base_color`, `metallic_roughness`, `normal`, `occlusion` and
    /// `emissive`.
    pub textures: BTreeMap<String, usize>,
    // The rest is not in packages before format 6.
    #[serde(skip_serializing_if = "is_one")]
    pub opacity: f32,
    #[serde(skip_serializing_if = "SurfaceMode::is_opaque")]
    pub surface: SurfaceMode,
    /// The colours of the mesh are multiplied with base colour and opacity.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub vertex_colors: bool,
    /// Which of the textures lie on the second set of UVs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub second_uvs: Vec<String>,
    pub fields: Vec<String>,
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

impl Default for Material {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            base_color: Vec3::splat(0.8),
            metallic: 0.0,
            roughness: 0.5,
            emissive: Vec3::ZERO,
            emissive_strength: 1.0,
            normal_scale: 1.0,
            textures: BTreeMap::new(),
            opacity: 1.0,
            surface: SurfaceMode::Opaque,
            vertex_colors: false,
            second_uvs: Vec::new(),
            fields: Vec::new(),
        }
    }
}

/// The bones and clips of an object. A light or camera that moves has a single bone, which rests
/// where the object is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Skeleton {
    pub id: String,
    /// The object that they belong to.
    pub object: String,
    pub bones: Vec<BoneInfo>,
    pub clips: Vec<ClipInfo>,
    /// The clip that plays from the start in a new entity.
    pub active: Option<String>,
    pub fields: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BoneInfo {
    pub name: String,
    /// Number of an earlier bone.
    pub parent: Option<u16>,
    /// Relative to the parent.
    pub rest: Transform,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClipInfo {
    pub name: String,
    pub channels: Vec<ChannelInfo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelInfo {
    /// Name of the bone, or of the shape for `weight`.
    pub target: String,
    pub property: Moved,
    pub curve: Curve,
    #[serde(with = "packed")]
    pub times: Vec<f32>,
    #[serde(with = "packed")]
    pub values: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Moved {
    Translation,
    Rotation,
    Scale,
    Weight,
    // Settings of a light or camera.
    LightColor,
    LightIntensity,
    LightRange,
    LightAngle,
    LightBlend,
    LightWidth,
    LightHeight,
    CameraAngle,
    CameraHeight,
    CameraNear,
    CameraFar,
}

impl From<Property> for Moved {
    fn from(p: Property) -> Self {
        match p {
            Property::Translation => Self::Translation,
            Property::Rotation => Self::Rotation,
            Property::Scale => Self::Scale,
            Property::Weight => Self::Weight,
            Property::LightColor => Self::LightColor,
            Property::LightIntensity => Self::LightIntensity,
            Property::LightRange => Self::LightRange,
            Property::LightAngle => Self::LightAngle,
            Property::LightBlend => Self::LightBlend,
            Property::LightWidth => Self::LightWidth,
            Property::LightHeight => Self::LightHeight,
            Property::CameraAngle => Self::CameraAngle,
            Property::CameraHeight => Self::CameraHeight,
            Property::CameraNear => Self::CameraNear,
            Property::CameraFar => Self::CameraFar,
        }
    }
}

impl From<Moved> for Property {
    fn from(p: Moved) -> Self {
        match p {
            Moved::Translation => Self::Translation,
            Moved::Rotation => Self::Rotation,
            Moved::Scale => Self::Scale,
            Moved::Weight => Self::Weight,
            Moved::LightColor => Self::LightColor,
            Moved::LightIntensity => Self::LightIntensity,
            Moved::LightRange => Self::LightRange,
            Moved::LightAngle => Self::LightAngle,
            Moved::LightBlend => Self::LightBlend,
            Moved::LightWidth => Self::LightWidth,
            Moved::LightHeight => Self::LightHeight,
            Moved::CameraAngle => Self::CameraAngle,
            Moved::CameraHeight => Self::CameraHeight,
            Moved::CameraNear => Self::CameraNear,
            Moved::CameraFar => Self::CameraFar,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    Step,
    Linear,
    Cubic,
}

impl From<Interpolation> for Curve {
    fn from(i: Interpolation) -> Self {
        match i {
            Interpolation::Step => Self::Step,
            Interpolation::Linear => Self::Linear,
            Interpolation::Cubic => Self::Cubic,
        }
    }
}

impl From<Curve> for Interpolation {
    fn from(c: Curve) -> Self {
        match c {
            Curve::Step => Self::Step,
            Curve::Linear => Self::Linear,
            Curve::Cubic => Self::Cubic,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Object {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    /// The bone of the parent that it hangs on.
    pub bone: Option<String>,
    /// Relative to the parent or its bone.
    pub transform: Transform,
    pub visible: bool,
    pub collections: Vec<String>,
    /// By slot. Empty for slots without one.
    pub materials: Vec<String>,
    pub mesh: Option<Shape>,
    /// The mesh was left out because it is the same as at the last exchange.
    pub same_mesh: bool,
    /// ID of the skeleton that moves the mesh.
    pub rig: Option<String>,
    /// Shines along -Z of the object, as in scenes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light: Option<Light>,
    /// Looks along -Z of the object, as in scenes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<Camera>,
    /// How it takes part in the physics simulation. Not in packages before format 5.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<Body>,
    // These are not in packages before format 6.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<JointInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_body: Option<SoftBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character: Option<Character>,
    /// If `fields` says what changed, this and `script` are only here if they are in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_source: Option<SourceInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_listener: Option<AudioListener>,
    /// Its place in [`Package::scripts`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script: Option<usize>,
    /// What else than its clips moves it in Blender. From Aether: who is to move it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driven: Option<Driven>,
    pub fields: Vec<String>,
}

impl Default for Object {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            parent: None,
            bone: None,
            transform: Transform::IDENTITY,
            visible: true,
            collections: Vec::new(),
            materials: Vec::new(),
            mesh: None,
            same_mesh: false,
            rig: None,
            light: None,
            camera: None,
            body: None,
            joint: None,
            soft_body: None,
            character: None,
            audio_source: None,
            audio_listener: None,
            script: None,
            driven: None,
            fields: Vec::new(),
        }
    }
}

/// A mesh with everything that belongs to its points.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shape {
    /// Its ties name bones by their place in `joints`, and shapes by their place in `shapes`.
    pub data: MeshDocument,
    /// Material slot of each face, or empty if all have the first.
    #[serde(with = "packed")]
    pub slots: Vec<u32>,
    /// Names of bones. An empty name stands for points that no bone moves.
    pub joints: Vec<String>,
    pub shapes: Vec<ShapeInfo>,
    /// The way from the mesh to the object of the skeleton at rest, as three columns of a matrix
    /// and a translation.
    pub to_rig: Option<[f32; 12]>,
    /// Modifiers were applied, so that the result cannot replace the original.
    pub is_result: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShapeInfo {
    pub name: String,
    pub rest: f32,
}

/// What Aether had when it sent something.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Receipt {
    pub entity: Option<EntityId>,
    pub parts: Vec<LinkedPart>,
    pub asset: Option<u64>,
    pub ours: BTreeMap<String, String>,
    pub removed: bool,
}

impl Package {
    pub fn read(data: &[u8]) -> Result<Self, Error> {
        if data.len() > MAX_BYTES {
            return Err(Error::Limit("the package is too large (at most 1 GiB)"));
        }
        #[derive(Deserialize)]
        struct Head {
            format: u32,
        }
        let head: Head = serde_json::from_slice(data).map_err(Error::damaged)?;
        if !(OLDEST_FORMAT..=FORMAT).contains(&head.format) {
            let which = if head.format > FORMAT { "a newer" } else { "an older" };
            return Err(Error::unsupported(format!(
                "the package comes from {which} version of the connector (format {}, not \
                 {OLDEST_FORMAT} to {FORMAT})",
                head.format
            )));
        }
        let mut package: Self = serde_json::from_slice(data).map_err(Error::damaged)?;
        package.tidy()?;
        Ok(package)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        serde_json::to_vec(self).map_err(Error::damaged)
    }

    /// Whether it says something about a field.
    pub(super) fn knows(&self, field: &str) -> bool {
        self.format >= since(field) && !self.silent.iter().any(|f| f == field)
    }

    /// Whether more than four bones can move a point in it.
    pub(super) fn has_many_bones(&self) -> bool {
        self.format >= WITH_CORNERS
    }

    /// The same package with only one thing in it, which is known on both sides already.
    pub fn only(&self, id: &str) -> Self {
        let mut one = self.clone();
        one.collections.retain(|c| c.id == id);
        one.materials.retain(|m| m.id == id);
        // The clips of what something else moves are decided about together with it.
        let is_led = |o: &Object| o.id == id && o.driven.as_ref().is_some_and(Driven::is_led_there);
        let is_led = self.objects.iter().any(is_led);
        one.rigs.retain(|r| r.id == id || (is_led && r.object == id));
        one.objects.retain(|o| o.id == id);
        (one.present, one.removed) = (None, Vec::new());
        one.receipts.clear();
        one.warnings.clear();
        one
    }

    /// Checks what the merge relies on, and puts parents before their children.
    fn tidy(&mut self) -> Result<(), Error> {
        let counts = [
            self.collections.len(),
            self.images.len(),
            self.materials.len(),
            self.rigs.len(),
            self.objects.len(),
            self.receipts.len(),
            self.sounds.len(),
            self.scripts.len(),
        ];
        if counts.iter().any(|&n| n > MAX_THINGS) {
            return Err(Error::Limit("the package has too many things (at most 100000 of a kind)"));
        }
        if self.file.id.is_empty() || self.file.id.len() > 128 {
            return Err(Error::damaged("the file has no usable ID"));
        }
        for driven in self.objects.iter_mut().filter_map(|o| o.driven.as_mut()) {
            driven.by.truncate(Driven::MOST);
            for text in &mut driven.by {
                text.truncate(text.floor_char_boundary(Driven::MAX_TEXT));
            }
        }
        for m in &mut self.materials {
            if self.format < WITH_CORNERS {
                (m.opacity, m.surface, m.vertex_colors) = (1.0, SurfaceMode::Opaque, false);
                m.second_uvs.clear();
            }
            if !(0.0..=1.0).contains(&m.opacity) || !m.surface.is_valid() {
                return Err(Error::damaged(format!("{} has a broken opacity", m.name)));
            }
        }
        for o in &mut self.objects {
            if let Some(mesh) = o.mesh.as_mut().filter(|_| self.format < WITH_CORNERS) {
                mesh.data.more_uvs.clear();
                mesh.data.colors.clear();
            }
            if self.format < WITH_BODIES {
                o.body = None;
            }
            if let Some(Err(error)) = o.body.as_ref().map(Body::validate) {
                return Err(Error::damaged(format!("the body of {}: {error}", o.name)));
            }
        }
        super::gameplay::tidy(self, self.format >= WITH_CORNERS)?;
        let mut seen = HashSet::new();
        let ids = (self.collections.iter().map(|c| &c.id))
            .chain(self.materials.iter().map(|m| &m.id))
            .chain(self.rigs.iter().map(|r| &r.id))
            .chain(self.objects.iter().map(|o| &o.id));
        for id in ids {
            if id.is_empty() || id.len() > 128 || !seen.insert(id) {
                return Err(Error::damaged(format!("the ID \"{id}\" is unusable or not unique")));
            }
        }
        for rig in &self.rigs {
            let earlier = |(i, b): (usize, &BoneInfo)| b.parent.is_none_or(|p| usize::from(p) < i);
            if !rig.bones.iter().enumerate().all(earlier) {
                return Err(Error::damaged("bones have to come after their parents"));
            }
        }
        sort(&mut self.collections, |c| (&c.id, c.parent.as_ref()))?;
        sort(&mut self.objects, |o| (&o.id, o.parent.as_ref()))
    }
}

/// The first format that has a field, by the name of its checksum.
pub(super) fn since(field: &str) -> u32 {
    match field {
        super::state::BODY => WITH_BODIES,
        super::state::SURFACE | super::state::CORNERS => WITH_CORNERS,
        f if super::gameplay::FIELDS.contains(&f) => WITH_CORNERS,
        _ => OLDEST_FORMAT,
    }
}

/// Puts parents first, and otherwise keeps the order.
fn sort<T>(
    things: &mut Vec<T>,
    ids: impl Fn(&T) -> (&String, Option<&String>),
) -> Result<(), Error> {
    let number: BTreeMap<String, usize> =
        things.iter().enumerate().map(|(i, t)| (ids(t).0.clone(), i)).collect();
    let parent: Vec<Option<usize>> =
        things.iter().map(|t| number.get(ids(t).1?).copied()).collect();
    let mut depth: Vec<Option<usize>> = vec![None; things.len()];
    for start in 0..things.len() {
        let mut path = vec![start];
        while let Some(up) = parent[path[path.len() - 1]].filter(|&p| depth[p].is_none()) {
            if path.len() > things.len() {
                return Err(Error::damaged("something is its own parent"));
            }
            path.push(up);
        }
        for &i in path.iter().rev() {
            depth[i] = Some(parent[i].and_then(|p| depth[p]).map_or(0, |d| d + 1));
        }
    }
    let mut order: Vec<(usize, T)> =
        depth.into_iter().map(Option::unwrap_or_default).zip(things.drain(..)).collect();
    order.sort_by_key(|(depth, _)| *depth);
    things.extend(order.into_iter().map(|(_, t)| t));
    Ok(())
}
