//! Plain-data components stored in the ECS.

use std::sync::Arc;

use aether_asset::rig::Property;
use aether_asset::{BakedMesh, SurfaceMode, Ties, TriangleMesh};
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
    /// Whether an editable mesh has colours, more than one set of UVs, or points that more than
    /// four bones move.
    pub(crate) fn is_new_in_12(&self) -> bool {
        match self {
            #[cfg(feature = "editing")]
            Self::Custom(mesh) => {
                mesh.corner_layers() != aether_dcc::CornerLayers::default() || mesh.has_wide_ties()
            }
            _ => false,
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
    /// 0 (invisible) to 1. Only counts if `surface` is not opaque.
    #[serde(skip_serializing_if = "is_full")]
    pub opacity: f32,
    #[serde(skip_serializing_if = "SurfaceMode::is_opaque")]
    pub surface: SurfaceMode,
    /// Multiply base colour and opacity by the colours that the mesh has.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub vertex_colors: bool,
}

fn is_full(opacity: &f32) -> bool {
    *opacity == 1.0
}

impl Material {
    pub const PLAIN: Self = Self {
        base_color: Vec3::splat(0.8),
        metallic: 0.0,
        roughness: 0.5,
        emissive: Vec3::ZERO,
        emissive_strength: 1.0,
        opacity: 1.0,
        surface: SurfaceMode::Opaque,
        vertex_colors: false,
    };
}

impl Default for Material {
    fn default() -> Self {
        Self::PLAIN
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
    /// Shines into a cone around the entity's -Z axis, and fades to zero at `range` metres.
    Spot {
        range: f32,
        /// From one side of the cone to the other, 1 to 180.
        angle_degrees: f32,
        /// How much of the cone its soft edge takes, 0 to 1.
        blend: f32,
    },
    /// A flat surface across the entity's Z axis that shines towards -Z only. The entity's scale
    /// enlarges it.
    Area {
        /// Measured from its middle, in metres.
        range: f32,
        /// Along X, in metres.
        width: f32,
        /// Along Y, in metres.
        height: f32,
        /// An ellipse instead of a rectangle.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        round: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Light {
    pub kind: LightKind,
    /// Linear RGB, each 0 to 1.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub color: Vec3,
    /// Relative brightness. About 3 suits a sun, about 20 other lights. For a spot and an area it
    /// is that straight ahead, which their size does not change.
    pub intensity: f32,
    /// Whether things stand in its way. Without shadows, light also shines through walls.
    #[serde(default = "casts_shadow", skip_serializing_if = "Clone::clone")]
    pub casts_shadow: bool,
    /// Size of a point or spot light in metres, which makes the edges of its shadows soft. An
    /// area has its own size, and a sun none. Changes nothing but shadows.
    #[serde(default, skip_serializing_if = "is_sharp")]
    pub radius: f32,
}

fn casts_shadow() -> bool {
    true
}

fn is_sharp(radius: &f32) -> bool {
    *radius == 0.0
}

impl Light {
    /// The largest [`Light::radius`].
    pub const MAX_RADIUS: f32 = 100.0;
    pub const SUN: Self = Self {
        kind: LightKind::Directional,
        color: Vec3::new(1.0, 0.95, 0.87),
        intensity: 3.5,
        casts_shadow: true,
        radius: 0.0,
    };
    pub const POINT: Self = Self {
        kind: LightKind::Point { range: 10.0 },
        color: Vec3::ONE,
        intensity: 20.0,
        casts_shadow: true,
        radius: 0.0,
    };
    pub const SPOT: Self = Self {
        kind: LightKind::Spot { range: 10.0, angle_degrees: 45.0, blend: 0.15 },
        ..Self::POINT
    };
    pub const AREA: Self = Self {
        kind: LightKind::Area { range: 10.0, width: 1.0, height: 1.0, round: false },
        ..Self::POINT
    };
}

/// Part of a setting that a clip gives, with its share in the last place, over the own value.
fn mix(own: f32, [value, .., share]: [f32; 4]) -> f32 {
    let new = own * (1.0 - share) + value;
    if new.is_finite() { new } else { own }
}

impl Light {
    /// Changes one setting to what a clip gives: its value times its share, and that share in the
    /// last place. Settings that this kind of light does not have are left out.
    pub(crate) fn follow(&mut self, setting: Property, given: [f32; 4]) {
        let [r, g, b, share] = given;
        let size = |own| mix(own, given).clamp(1e-4, 1e4);
        match (setting, &mut self.kind) {
            (Property::LightColor, _) => {
                let new = self.color * (1.0 - share) + Vec3::new(r, g, b);
                if new.is_finite() {
                    self.color = new.max(Vec3::ZERO);
                }
            }
            (Property::LightIntensity, _) => {
                self.intensity = mix(self.intensity, given).max(0.0);
            }
            (
                Property::LightRange,
                LightKind::Point { range }
                | LightKind::Spot { range, .. }
                | LightKind::Area { range, .. },
            ) => *range = mix(*range, given).max(1e-3),
            (Property::LightAngle, LightKind::Spot { angle_degrees, .. }) => {
                *angle_degrees = mix(*angle_degrees, given).clamp(1.0, 180.0);
            }
            (Property::LightBlend, LightKind::Spot { blend, .. }) => {
                *blend = mix(*blend, given).clamp(0.0, 1.0);
            }
            (Property::LightWidth, LightKind::Area { width, .. }) => *width = size(*width),
            (Property::LightHeight, LightKind::Area { height, .. }) => *height = size(*height),
            _ => {}
        }
    }
}

impl Camera {
    /// Like [`Light::follow`].
    pub(crate) fn follow(&mut self, setting: Property, given: [f32; 4]) {
        match setting {
            Property::CameraAngle => {
                self.fov_y_degrees = mix(self.fov_y_degrees, given).clamp(1.0, 170.0);
            }
            Property::CameraHeight => {
                let height = self.ortho_height.as_mut();
                height.into_iter().for_each(|h| *h = mix(*h, given).clamp(1e-3, 1e6));
            }
            Property::CameraNear => self.near = mix(self.near, given).clamp(1e-3, 1e6),
            Property::CameraFar if given[3] > 0.0 => {
                let own = self.far.unwrap_or(given[0] / given[3]);
                self.far = Some(mix(own, given));
            }
            _ => {}
        }
        // Whatever was keyed, the view has to end after it begins.
        self.far = self.far.map(|far| far.max(self.near * 1.001));
    }
}

/// Camera looking along the entity's -Z axis, usually with perspective.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    /// Vertical field of view in degrees.
    pub fov_y_degrees: f32,
    /// Near plane distance in metres.
    pub near: f32,
    /// Far plane distance in metres. Without one the view has no end, or ends at
    /// [`Camera::FLAT_FAR`] if it is orthographic.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub far: Option<f32>,
    /// Makes the view orthographic: everything has the same size at any distance, and this many
    /// metres fit from the bottom to the top. `fov_y_degrees` has no effect then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ortho_height: Option<f32>,
}

impl Camera {
    /// Where orthographic views without a far plane end, in metres.
    pub const FLAT_FAR: f32 = 1000.0;
}

impl Default for Camera {
    fn default() -> Self {
        Self { fov_y_degrees: 50.0, near: 0.1, far: None, ortho_height: None }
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
