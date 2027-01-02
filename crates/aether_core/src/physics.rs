//! Components that make entities take part in the physics simulation. `aether_physics` reads
//! them while the scene plays.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::components::EntityId;
use crate::scene::SceneError;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    /// Never moves by itself, such as ground and walls.
    Static,
    /// Moved by gravity, collisions and joints.
    #[default]
    Dynamic,
    /// Moved only by scripts and pushes everything else, such as doors and lifts.
    Kinematic,
}

impl BodyKind {
    pub const ALL: [Self; 3] = [Self::Static, Self::Dynamic, Self::Kinematic];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Static => "Static",
            Self::Dynamic => "Dynamic",
            Self::Kinematic => "Kinematic",
        }
    }
}

/// Shape used for collisions. Sizes are in the entity's own units, before its scale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Collider {
    /// Fits the mesh: exact for simple shapes, `mesh` for static bodies and `decomposed` for
    /// all others.
    #[default]
    Auto,
    Sphere {
        radius: f32,
    },
    /// Half of the size along each axis.
    Box {
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        half_size: Vec3,
    },
    /// Stands along the Y axis. `half_height` leaves out the round caps.
    Capsule {
        radius: f32,
        half_height: f32,
    },
    /// The convex hull of the mesh, as if it were wrapped in foil.
    ConvexHull,
    /// Several convex hulls that follow the hollows of the mesh.
    Decomposed {
        /// From 1 to 64. More follow the mesh more closely and cost more.
        max_pieces: u32,
    },
    /// The triangles of the mesh. Only for static and kinematic bodies.
    Mesh,
}

impl Collider {
    pub const DECOMPOSED: Self = Self::Decomposed { max_pieces: 16 };

    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Sphere { .. } => "Sphere",
            Self::Box { .. } => "Box",
            Self::Capsule { .. } => "Capsule",
            Self::ConvexHull => "Convex hull",
            Self::Decomposed { .. } => "Convex pieces",
            Self::Mesh => "Mesh",
        }
    }
}

/// Rigid body.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Body {
    pub kind: BodyKind,
    pub collider: Collider,
    /// In kilograms. Omit it to use the collider's volume at 500 kg per cubic metre.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mass: Option<f32>,
    /// Grip while sliding: 0 is ice, 1 is rubber. Two touching bodies use the mean.
    pub friction: f32,
    /// Grip while at rest; at least `friction`.
    pub static_friction: f32,
    /// Bounciness from 0 to 1. Two touching bodies use the larger value.
    pub restitution: f32,
    /// Share of the speed lost per second, roughly.
    pub linear_damping: f32,
    /// Share of the spin lost per second, roughly.
    pub angular_damping: f32,
    /// Multiplier of the scene's gravity.
    pub gravity_scale: f32,
    /// Reports what touches it, but lets everything through.
    pub sensor: bool,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            kind: BodyKind::Dynamic,
            collider: Collider::Auto,
            mass: None,
            friction: 0.5,
            static_friction: 0.6,
            restitution: 0.0,
            linear_damping: 0.02,
            angular_damping: 0.05,
            gravity_scale: 1.0,
            sensor: false,
        }
    }
}

impl Body {
    pub fn fixed() -> Self {
        Self { kind: BodyKind::Static, ..Self::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum JointKind {
    /// Holds both bodies together as one.
    Fixed,
    /// A hinge.
    Revolute {
        /// Direction of the hinge in this entity's own space.
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        axis: Vec3,
        /// Smallest and largest angle in degrees, from how the scene starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<[f32; 2]>,
    },
    /// A ball in a socket: turns freely around the anchor.
    Spherical,
    /// Keeps the anchors a distance apart, like a rod, a rope or a spring.
    Distance {
        /// In metres. Omit it to keep the distance at the start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f32>,
        /// Only pulls, never pushes.
        #[serde(default)]
        rope: bool,
    },
}

impl JointKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fixed => "Fixed",
            Self::Revolute { .. } => "Hinge",
            Self::Spherical => "Ball",
            Self::Distance { rope: false, .. } => "Rod or spring",
            Self::Distance { rope: true, .. } => "Rope",
        }
    }
}

/// Ties this entity's body to another one, starting from how both are placed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Joint {
    pub kind: JointKind,
    /// The other body. Omit it to tie this one to the world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<EntityId>,
    /// Where the joint is, in this entity's own space.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub anchor: Vec3,
    /// Where a `distance` joint holds the other body, in its own space.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub other_anchor: Vec3,
    /// Metres it gives way per newton. 0 is rigid; 0.001 is a stiff spring.
    #[serde(default)]
    pub compliance: f32,
    /// How quickly a springy joint stops swinging, per second.
    #[serde(default)]
    pub damping: f32,
}

impl Joint {
    pub const fn new(kind: JointKind) -> Self {
        Self {
            kind,
            other: None,
            anchor: Vec3::ZERO,
            other_anchor: Vec3::ZERO,
            compliance: 0.0,
            damping: 0.0,
        }
    }
}

/// Which parts of a soft body stay where they are relative to the entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Pins {
    #[default]
    None,
    /// The points farthest along the two longest sides, such as the corners of a sheet.
    Corners,
    /// The points farthest in this direction, in the entity's own space.
    Side {
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        direction: Vec3,
    },
}

/// Lets the entity's mesh bend: cloth for open meshes, and jelly for closed ones, which keep
/// their volume.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SoftBody {
    /// Of the whole mesh, in kilograms.
    pub mass: f32,
    /// Metres each edge gives way per newton. 0 does not stretch.
    pub stretch: f32,
    /// The same for folding. Larger values make softer cloth.
    pub bend: f32,
    /// Distance in metres that it keeps from everything, including itself.
    pub thickness: f32,
    pub friction: f32,
    /// Share of the speed lost per second, roughly.
    pub damping: f32,
    /// For closed meshes: 1 keeps the volume, more inflates and 0 lets it collapse.
    pub pressure: f32,
    pub collide_with_self: bool,
    pub pins: Pins,
}

impl Default for SoftBody {
    fn default() -> Self {
        Self {
            mass: 1.0,
            stretch: 0.0,
            bend: 0.01,
            thickness: 0.02,
            friction: 0.4,
            damping: 0.2,
            pressure: 1.0,
            collide_with_self: true,
            pins: Pins::None,
        }
    }
}

/// A capsule that walks: scripts give it a velocity, and it slides along walls and climbs
/// steps. The entity's position is the middle of the capsule.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Character {
    pub radius: f32,
    /// Including both round ends.
    pub height: f32,
    /// Steepest ground it can stand on.
    pub max_slope_degrees: f32,
    /// Highest step it climbs without jumping.
    pub step_height: f32,
    /// Multiplier of the scene's gravity.
    pub gravity_scale: f32,
    /// Mass in kilograms with which it pushes dynamic bodies. 0 does not push.
    pub push_mass: f32,
}

impl Default for Character {
    fn default() -> Self {
        Self {
            radius: 0.3,
            height: 1.8,
            max_slope_degrees: 45.0,
            step_height: 0.3,
            gravity_scale: 1.0,
            push_mass: 30.0,
        }
    }
}

/// Physics settings of the whole scene.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct PhysicsSettings {
    /// Metres per second squared.
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub gravity: Vec3,
    /// Steps per tick of 1/60 s, from 1 to 32. More make stacks and joints stiffer.
    pub substeps: u32,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        Self { gravity: Vec3::new(0.0, -9.81, 0.0), substeps: 8 }
    }
}

pub(crate) fn check(ok: bool, message: &'static str) -> Result<(), SceneError> {
    if ok { Ok(()) } else { Err(SceneError::InvalidValue(message)) }
}

pub(crate) fn from_zero(values: &[f32], most: f32) -> bool {
    values.iter().all(|v| (0.0..=most).contains(v))
}

fn size(v: f32) -> bool {
    (1e-4..=1e5).contains(&v)
}

impl Body {
    /// Whether `SetBody` would accept it.
    pub fn validate(&self) -> Result<(), SceneError> {
        let shape = match self.collider {
            Collider::Sphere { radius } => size(radius),
            Collider::Box { half_size } => half_size.to_array().into_iter().all(size),
            Collider::Capsule { radius, half_height } => {
                size(radius) && from_zero(&[half_height], 1e5)
            }
            Collider::Decomposed { max_pieces } => (1..=64).contains(&max_pieces),
            Collider::Auto | Collider::ConvexHull | Collider::Mesh => true,
        };
        check(shape, "collider sizes must be from 0.0001 to 100000 and max_pieces from 1 to 64")?;
        check(
            !(self.collider == Collider::Mesh && self.kind == BodyKind::Dynamic),
            "a mesh collider only works for static and kinematic bodies; use decomposed",
        )?;
        check(
            self.mass.is_none_or(|m| (1e-4..=1e8).contains(&m)),
            "mass must be from 0.0001 to 100000000",
        )?;
        check(
            from_zero(&[self.friction, self.static_friction], 10.0)
                && self.static_friction >= self.friction,
            "friction must be from 0 to 10, and static_friction at least friction",
        )?;
        check(from_zero(&[self.restitution], 1.0), "restitution must be from 0 to 1")?;
        check(
            from_zero(&[self.linear_damping, self.angular_damping], 100.0)
                && (-100.0..=100.0).contains(&self.gravity_scale),
            "damping must be from 0 to 100 and gravity_scale from -100 to 100",
        )
    }
}

impl Joint {
    /// Whether `SetJoint` would accept its numbers.
    pub fn validate(&self) -> Result<(), SceneError> {
        check(
            self.anchor.is_finite() && self.other_anchor.is_finite(),
            "joint anchors must be finite",
        )?;
        check(
            from_zero(&[self.compliance, self.damping], 1e4),
            "compliance and damping must be from 0 to 10000",
        )?;
        match self.kind {
            JointKind::Fixed | JointKind::Spherical => Ok(()),
            JointKind::Revolute { axis, limits } => {
                check(
                    axis.is_finite() && axis.length_squared() > 1e-6,
                    "the axis of a hinge must not be zero",
                )?;
                check(
                    limits.is_none_or(|[a, b]| -180.0 <= a && a <= b && b <= 180.0),
                    "hinge limits must be from -180 to 180 degrees, the smaller one first",
                )
            }
            JointKind::Distance { length, .. } => {
                check(length.is_none_or(|l| from_zero(&[l], 1e5)), "length must not be negative")
            }
        }
    }
}

impl SoftBody {
    /// Whether `SetSoftBody` would accept it.
    pub fn validate(&self) -> Result<(), SceneError> {
        check((1e-4..=1e6).contains(&self.mass), "mass must be from 0.0001 to 1000000")?;
        check(
            from_zero(&[self.stretch, self.bend, self.damping], 100.0)
                && from_zero(&[self.friction, self.pressure], 10.0),
            "soft body settings must not be negative, friction and pressure at most 10 and the \
             others at most 100",
        )?;
        check((1e-3..=1.0).contains(&self.thickness), "thickness must be from 0.001 to 1")?;
        check(
            !matches!(self.pins, Pins::Side { direction }
                if !direction.is_finite() || direction.length_squared() < 1e-6),
            "the direction of pins must not be zero",
        )
    }
}

impl Character {
    /// Whether `SetCharacter` would accept it.
    pub fn validate(&self) -> Result<(), SceneError> {
        check(
            (0.01..=100.0).contains(&self.radius)
                && (self.radius * 2.0..=1000.0).contains(&self.height),
            "a character's radius must be from 0.01 to 100 and its height at least twice that",
        )?;
        check(
            (0.0..=89.0).contains(&self.max_slope_degrees)
                && (0.0..=self.height * 0.5).contains(&self.step_height),
            "max_slope_degrees must be from 0 to 89 and step_height at most half the height",
        )?;
        check(
            (-100.0..=100.0).contains(&self.gravity_scale) && from_zero(&[self.push_mass], 1e6),
            "gravity_scale must be from -100 to 100 and push_mass not negative",
        )
    }
}

impl PhysicsSettings {
    pub(crate) fn validate(&self) -> Result<(), SceneError> {
        check(
            self.gravity.is_finite()
                && self.gravity.length() <= 1000.0
                && (1..=32).contains(&self.substeps),
            "gravity must be at most 1000 and substeps from 1 to 32",
        )
    }
}
