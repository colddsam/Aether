//! Plain-data components stored in the ECS.

use std::sync::Arc;

use aether_asset::{BakedMesh, Ties, TriangleMesh};
#[cfg(feature = "editing")]
use aether_dcc::{BMesh, Shape};
use glam::{Affine3A, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::animation::{Animator, Attachment, BlendTree, Ik, Morphs, Skinned};
use crate::audio::{AudioListener, AudioSettings, AudioSource};
use crate::layers::UsdPrim;
use crate::materials::GraphId;
use crate::physics::{Body, Character, Joint, PhysicsSettings, SoftBody};
use crate::scripts::ScriptId;
use crate::splats::SplatId;

/// Stable identifier of an entity. Unlike ECS handles it survives undo, redo and save/load.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct EntityId(pub u64);

impl std::fmt::Display for EntityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Local transform relative to the parent. Y is up; -Z is forward.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    /// Position in metres, `[x, y, z]`.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub translation: Vec3,
    /// Unit quaternion, `[x, y, z, w]`.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 4]"))]
    pub rotation: Quat,
    /// Scale factor per axis, `[x, y, z]`.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self =
        Self { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };

    pub fn from_translation(translation: Vec3) -> Self {
        Self { translation, ..Self::IDENTITY }
    }

    pub fn with_rotation(mut self, rotation: Quat) -> Self {
        self.rotation = rotation;
        self
    }

    pub fn with_scale(mut self, scale: Vec3) -> Self {
        self.scale = scale;
        self
    }

    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    pub fn affine(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Decomposes a matrix. Shear (from non-uniformly scaled, rotated parents) is dropped.
    pub fn from_affine(affine: &Affine3A) -> Self {
        let (scale, rotation, translation) = affine.to_scale_rotation_translation();
        Self { translation, rotation, scale }
    }
}

/// World-space transform, derived from the hierarchy by [`crate::Scene::update_world_transforms`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldTransform(pub Affine3A);

/// Built-in procedural mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Primitive {
    Cube,
    Sphere,
    Plane,
    Cylinder,
    Cone,
    Torus,
    Capsule,
}

impl Primitive {
    pub const ALL: [Self; 7] = [
        Self::Cube,
        Self::Sphere,
        Self::Plane,
        Self::Cylinder,
        Self::Cone,
        Self::Torus,
        Self::Capsule,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Cube => "Cube",
            Self::Sphere => "Sphere",
            Self::Plane => "Plane",
            Self::Cylinder => "Cylinder",
            Self::Cone => "Cone",
            Self::Torus => "Torus",
            Self::Capsule => "Capsule",
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    #[cfg(feature = "editing")]
    /// The shape this mesh is made from, and becomes when it is edited.
    pub const fn shape(self) -> Shape {
        match self {
            Self::Cube => Shape::CUBE,
            Self::Sphere => Shape::UvSphere { radius: 0.5, segments: 48, rings: 24 },
            Self::Plane => Shape::PLANE,
            Self::Cylinder => Shape::Cylinder { radius: 0.5, height: 1.0, segments: 48 },
            Self::Cone => Shape::Cone { radius: 0.5, height: 1.0, segments: 48 },
            Self::Torus => Shape::TORUS,
            Self::Capsule => Shape::CAPSULE,
        }
    }
}

/// What an entity's mesh is made of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged, expecting = "a primitive name such as \"cube\", or a mesh object")]
pub enum MeshSource {
    /// A shared built-in mesh.
    Primitive(Primitive),
    /// The entity's own editable mesh. Copies share it until one of them is edited.
    #[cfg(feature = "editing")]
    Custom(Arc<BMesh>),
    /// A mesh of an exported game. Scene files never have one.
    #[serde(skip)]
    Baked(Arc<BakedMesh>),
}

impl MeshSource {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Primitive(p) => p.name(),
            #[cfg(feature = "editing")]
            Self::Custom(_) => "Editable mesh",
            Self::Baked(_) => "Baked mesh",
        }
    }
    #[cfg(feature = "editing")]
    pub fn custom(&self) -> Option<&Arc<BMesh>> {
        match self {
            Self::Custom(mesh) => Some(mesh),
            _ => None,
        }
    }
    /// Changes with the shape. Primitives have none, since theirs never does.
    pub fn stamp(&self) -> Option<u64> {
        match self {
            Self::Primitive(_) => None,
            #[cfg(feature = "editing")]
            Self::Custom(mesh) => Some(mesh.shape_stamp()),
            Self::Baked(mesh) => Some(mesh.triangles.stamp),
        }
    }
    /// The mesh as exported games store it, if it was prepared for one.
    pub fn baked(&self) -> Option<&Arc<BakedMesh>> {
        match self {
            Self::Primitive(p) => Some(crate::mesh::primitive_baked(*p)),
            #[cfg(feature = "editing")]
            Self::Custom(_) => None,
            Self::Baked(mesh) => Some(mesh),
        }
    }
    /// The triangles in their original shape, and for each vertex the number of its corner:
    /// vertices with the same number only differ in shading or UVs.
    pub fn triangulate(&self) -> (Arc<TriangleMesh>, Vec<u32>) {
        match self {
            #[cfg(feature = "editing")]
            Self::Custom(mesh) => {
                let mesh = aether_dcc::RenderMesh::new(mesh);
                (Arc::new(TriangleMesh::clone(&mesh)), mesh.point_of())
            }
            Self::Primitive(p) => {
                let mesh = crate::mesh::primitive_baked(*p);
                (mesh.triangles.clone(), mesh.point_of.clone())
            }
            Self::Baked(mesh) => (mesh.triangles.clone(), mesh.point_of.clone()),
        }
    }
    /// What bones and shapes do to the points, if the mesh itself knows. Otherwise its skin does.
    pub fn ties(&self) -> Option<Ties> {
        match self {
            Self::Primitive(_) => None,
            #[cfg(feature = "editing")]
            Self::Custom(mesh) => mesh.ties(),
            Self::Baked(mesh) => mesh.ties.clone(),
        }
    }
    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Self::Primitive(_) => 0,
            #[cfg(feature = "editing")]
            Self::Custom(mesh) => mesh.heap_bytes(),
            Self::Baked(mesh) => mesh.heap_bytes(),
        }
    }
    pub fn primitive(&self) -> Option<Primitive> {
        match self {
            Self::Primitive(p) => Some(*p),
            _ => None,
        }
    }
}

impl From<Primitive> for MeshSource {
    fn from(primitive: Primitive) -> Self {
        Self::Primitive(primitive)
    }
}

#[cfg(feature = "editing")]
impl From<Arc<BMesh>> for MeshSource {
    fn from(mesh: Arc<BMesh>) -> Self {
        Self::Custom(mesh)
    }
}
#[cfg(feature = "editing")]
impl From<BMesh> for MeshSource {
    fn from(mesh: BMesh) -> Self {
        Self::Custom(Arc::new(mesh))
    }
}

/// Metallic-roughness PBR material. Colours are linear RGB.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Material {
    /// Linear RGB, each 0 to 1.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub base_color: Vec3,
    /// 0 (dielectric) to 1 (metal).
    pub metallic: f32,
    /// 0 (mirror) to 1 (matte).
    pub roughness: f32,
    /// Linear RGB emission colour.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub emissive: Vec3,
    /// Multiplier applied to `emissive`.
    pub emissive_strength: f32,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            base_color: Vec3::splat(0.8),
            metallic: 0.0,
            roughness: 0.5,
            emissive: Vec3::ZERO,
            emissive_strength: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", tag = "type", deny_unknown_fields)]
pub enum LightKind {
    /// Sun light shining along the entity's -Z axis. Only the first visible one is used.
    Directional,
    /// Point light that fades to zero at `range` metres.
    Point { range: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Light {
    pub kind: LightKind,
    /// Linear RGB, each 0 to 1.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub color: Vec3,
    /// Relative brightness. About 3 suits a sun, about 20 a point light.
    pub intensity: f32,
}

impl Light {
    pub const SUN: Self =
        Self { kind: LightKind::Directional, color: Vec3::new(1.0, 0.95, 0.87), intensity: 3.5 };
    pub const POINT: Self =
        Self { kind: LightKind::Point { range: 10.0 }, color: Vec3::ONE, intensity: 20.0 };
}

/// Perspective camera looking along the entity's -Z axis.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    /// Vertical field of view in degrees.
    pub fov_y_degrees: f32,
    /// Near plane distance in metres. The far plane is infinite.
    pub near: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self { fov_y_degrees: 50.0, near: 0.1 }
    }
}

/// Procedural sky, ambient light, exposure, physics and audio for the whole scene.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Environment {
    /// Linear RGB at the top of the sky.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub zenith: Vec3,
    /// Linear RGB at the horizon.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub horizon: Vec3,
    /// Linear RGB below the horizon.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub ground: Vec3,
    /// Ambient light multiplier.
    pub ambient: f32,
    /// Exposure in stops (EV).
    pub exposure: f32,
    /// Shown by Tier 2.
    pub fog: Fog,
    pub physics: PhysicsSettings,
    pub audio: AudioSettings,
}

/// Fog that scatters the light of the sun, lamps and sky, with visible shafts of light.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Fog {
    /// Share of the light that is lost per metre, roughly. 0 turns fog off; 0.02 is haze and
    /// 0.2 is thick.
    pub density: f32,
    /// How quickly fog thins out above `base_height`, per metre. 0 means it is the same
    /// everywhere.
    pub height_falloff: f32,
    /// Height in metres up to which the fog has its full density.
    pub base_height: f32,
    /// From -1 to 1. Positive values scatter light forward, which makes a halo around the sun.
    pub anisotropy: f32,
    /// Linear RGB of the light that is scattered instead of absorbed.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub color: Vec3,
}

impl Default for Fog {
    fn default() -> Self {
        Self {
            density: 0.0,
            height_falloff: 0.1,
            base_height: 0.0,
            anisotropy: 0.5,
            color: Vec3::splat(0.9),
        }
    }
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            zenith: Vec3::new(0.09, 0.2, 0.46),
            horizon: Vec3::new(0.5, 0.6, 0.72),
            ground: Vec3::new(0.13, 0.13, 0.14),
            ambient: 0.7,
            exposure: 0.0,
            fog: Fog::default(),
            physics: PhysicsSettings::default(),
            audio: AudioSettings::default(),
        }
    }
}

const fn default_true() -> bool {
    true
}

/// Everything needed to create an entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct EntityDesc {
    pub name: String,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<MeshSource>,
    /// Used only when `mesh` is set; a mesh without one renders with the default material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<Material>,
    /// A node material that replaces `material`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_graph: Option<GraphId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<Light>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<Camera>,
    /// A capture made of Gaussian splats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splats: Option<SplatId>,
    /// Takes part in physics as a rigid body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Body>,
    /// Ties the body to another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joint: Option<Joint>,
    /// Makes the mesh bend like cloth or jelly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft_body: Option<SoftBody>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character: Option<Character>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_source: Option<AudioSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_listener: Option<AudioListener>,
    /// The script that the entity runs while the scene plays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<ScriptId>,
    /// Plays the clips of a rig on the meshes below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animator: Option<Animator>,
    /// Lets the mesh follow the bones of a rig.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<Skinned>,
    /// Hangs the entity on a bone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<Attachment>,
    /// How much of each shape the animator shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub morphs: Option<Morphs>,
    /// Mixes clips of the animator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend_tree: Option<BlendTree>,
    /// Pulls a bone to the entity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ik: Option<Ik>,
    /// The prim of an OpenUSD file that the entity was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<UsdPrim>,
}

impl EntityDesc {
    pub fn empty(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transform: Transform::IDENTITY,
            visible: true,
            mesh: None,
            material: None,
            material_graph: None,
            light: None,
            camera: None,
            splats: None,
            body: None,
            joint: None,
            soft_body: None,
            character: None,
            audio_source: None,
            audio_listener: None,
            script: None,
            animator: None,
            skin: None,
            attachment: None,
            morphs: None,
            blend_tree: None,
            ik: None,
            usd: None,
        }
    }

    pub fn mesh(primitive: Primitive, material: Material) -> Self {
        Self {
            mesh: Some(primitive.into()),
            material: Some(material),
            ..Self::empty(primitive.name())
        }
    }

    #[cfg(feature = "editing")]
    pub fn custom_mesh(name: impl Into<String>, mesh: BMesh, material: Material) -> Self {
        Self { mesh: Some(mesh.into()), material: Some(material), ..Self::empty(name) }
    }

    pub fn light(name: impl Into<String>, light: Light) -> Self {
        Self { light: Some(light), ..Self::empty(name) }
    }

    pub fn with_body(mut self, body: Body) -> Self {
        self.body = Some(body);
        self
    }

    pub fn at(mut self, transform: Transform) -> Self {
        self.transform = transform;
        self
    }

    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }
}

/// An entity plus its place in the hierarchy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EntityRecord {
    pub id: EntityId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<EntityId>,
    /// Position among its siblings.
    pub index: usize,
    #[serde(flatten)]
    pub entity: EntityDesc,
}
