//! Brush settings and strokes as serializable values.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::data::packed;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BrushKind {
    /// Raise the surface along its average normal.
    #[default]
    Draw,
    /// Fill up to a plane above the surface, building flat layers.
    Clay,
    /// Drag the area under the brush.
    Grab,
    /// Even out bumps by moving vertices towards their neighbours.
    Smooth,
    /// Pinch into a sharp groove.
    Crease,
    /// Push every vertex out along its own normal.
    Inflate,
}

impl BrushKind {
    pub const ALL: [Self; 6] =
        [Self::Draw, Self::Clay, Self::Grab, Self::Smooth, Self::Crease, Self::Inflate];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Draw => "Draw",
            Self::Clay => "Clay",
            Self::Grab => "Grab",
            Self::Smooth => "Smooth",
            Self::Crease => "Crease",
            Self::Inflate => "Inflate",
        }
    }

    pub(crate) const fn stroke_label(self) -> &'static str {
        match self {
            Self::Draw => "Sculpt draw",
            Self::Clay => "Sculpt clay",
            Self::Grab => "Sculpt grab",
            Self::Smooth => "Sculpt smooth",
            Self::Crease => "Sculpt crease",
            Self::Inflate => "Sculpt inflate",
        }
    }
}

/// How the effect fades from the centre of the brush to its rim.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Falloff {
    /// Smoothstep: flat at the centre and at the rim.
    #[default]
    Smooth,
    /// A narrow peak.
    Cubic,
    Linear,
    /// Round like a dome, with a steep rim.
    Sphere,
    /// The full effect everywhere.
    Constant,
}

impl Falloff {
    pub const ALL: [Self; 5] =
        [Self::Smooth, Self::Cubic, Self::Linear, Self::Sphere, Self::Constant];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Smooth => "Smooth",
            Self::Cubic => "Cubic",
            Self::Linear => "Linear",
            Self::Sphere => "Sphere",
            Self::Constant => "Constant",
        }
    }

    /// Weight at a distance from the centre, given as a fraction of the radius.
    pub fn weight(self, distance: f32) -> f32 {
        let x = (1.0 - distance).clamp(0.0, 1.0);
        match self {
            Self::Smooth => x * x * (3.0 - 2.0 * x),
            Self::Cubic => x * x * x,
            Self::Linear => x,
            Self::Sphere => (x * (2.0 - x)).sqrt(),
            Self::Constant => f32::from(distance <= 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Brush {
    pub kind: BrushKind,
    /// In the mesh's local units.
    pub radius: f32,
    /// From 0 to 1.
    #[serde(default = "default_strength")]
    pub strength: f32,
    #[serde(default)]
    pub falloff: Falloff,
    /// Dig instead of raise. Grab and smooth ignore it.
    #[serde(default)]
    pub invert: bool,
    /// Repeat the stroke mirrored across the local X, Y and Z planes.
    #[serde(default)]
    pub symmetry: [bool; 3],
}

const fn default_strength() -> f32 {
    0.5
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            kind: BrushKind::Draw,
            radius: 0.2,
            strength: default_strength(),
            falloff: Falloff::Smooth,
            invert: false,
            symmetry: [false; 3],
        }
    }
}

impl Brush {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.radius.is_finite() || self.radius <= 0.0 {
            return Err("the brush radius must be greater than 0");
        }
        if !(0.0..=1.0).contains(&self.strength) {
            return Err("the brush strength must be between 0 and 1");
        }
        Ok(())
    }

    /// Sign vectors of the dab and its mirror images; the first is the dab itself.
    pub(crate) fn mirrors(&self) -> impl Iterator<Item = Vec3> + use<> {
        let symmetry = self.symmetry;
        (0..8u32).filter(move |m| (0..3).all(|i| symmetry[i] || m & (1 << i) == 0)).map(|m| {
            Vec3::from_array([0, 1, 2].map(|i| if m & (1 << i) == 0 { 1.0 } else { -1.0 }))
        })
    }
}

/// A brush moved along a path over the surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BrushPath {
    pub brush: Brush,
    /// Local positions on the surface. Dabs are placed evenly along the lines between them.
    /// Grab takes hold at the first point and drags to the last.
    #[cfg_attr(feature = "schema", schemars(with = "Vec<[f32; 3]>"))]
    pub points: Vec<Vec3>,
}

/// The result of a stroke: the vertices it moved and where to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SculptStroke {
    pub brush: BrushKind,
    /// Vertex indices, as numbers or as base64 of little-endian 32-bit values.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub vertices: Vec<u32>,
    /// `x, y, z` of each vertex, stored in the same way.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<f32>"))]
    pub positions: Vec<f32>,
}
