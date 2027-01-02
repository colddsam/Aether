//! The node types: their settings, typed sockets and defaults.

use serde::{Deserialize, Serialize};

/// Identifies an image stored in the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ImageId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    Float,
    Vec2,
    Vec3,
    Vec4,
}

impl ValueType {
    pub const fn components(self) -> usize {
        match self {
            Self::Float => 1,
            Self::Vec2 => 2,
            Self::Vec3 => 3,
            Self::Vec4 => 4,
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Float => "float",
            Self::Vec2 => "vec2",
            Self::Vec3 => "vec3",
            Self::Vec4 => "vec4",
        }
    }
    /// Whether an output of this type may feed an input of another. Numbers spread to all
    /// components; colours with and without alpha convert; nothing else is lost silently.
    pub fn converts_to(self, to: Self) -> bool {
        self == to
            || matches!(
                (self, to),
                (Self::Float, _) | (Self::Vec3, Self::Vec4) | (Self::Vec4, Self::Vec3)
            )
    }
}

/// What becomes of the light behind a surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", tag = "type", deny_unknown_fields)]
pub enum SurfaceMode {
    /// Nothing shines through, whatever the opacity is.
    #[default]
    Opaque,
    /// The surface is cut out: it is only there where its opacity is at least `cutoff`.
    Mask {
        /// 0 to 1.
        #[serde(default = "half")]
        cutoff: f32,
    },
    /// Whatever is behind it shines through as far as it is not opaque. Such surfaces are drawn
    /// from back to front, each object as a whole, so those that pass through each other can look
    /// wrong. They cast no shadow.
    Blend,
}

const fn half() -> f32 {
    0.5
}

impl SurfaceMode {
    pub fn is_opaque(&self) -> bool {
        *self == Self::Opaque
    }
    pub fn is_valid(&self) -> bool {
        !matches!(self, Self::Mask { cutoff } if !(0.0..=1.0).contains(cutoff))
    }
}

/// What an input uses while nothing is connected to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputDefault {
    /// A value that can be edited on the node.
    Constant([f32; 4]),
    SurfaceNormal,
    ObjectPosition,
    Uv,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputSpec {
    pub name: &'static str,
    pub ty: ValueType,
    pub default: InputDefault,
    /// Sensible range for sliders.
    pub range: [f32; 2],
    /// False for settings that only take a value.
    pub connectable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputSpec {
    pub name: &'static str,
    pub ty: ValueType,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum NoiseBasis {
    #[default]
    Perlin,
    Simplex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MixMode {
    #[default]
    Lerp,
    Multiply,
    Add,
    Overlay,
}

impl MixMode {
    pub const ALL: [Self; 4] = [Self::Lerp, Self::Multiply, Self::Add, Self::Overlay];
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lerp => "Mix",
            Self::Multiply => "Multiply",
            Self::Add => "Add",
            Self::Overlay => "Overlay",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MathOperation {
    #[default]
    Add,
    Subtract,
    Multiply,
    /// 0 where the divisor is 0.
    Divide,
    /// Of the absolute value of `a`.
    Power,
    Minimum,
    Maximum,
    Modulo,
    /// 1 where `a` is greater than `b`, else 0.
    Greater,
    /// The remaining operations use only `a`.
    Sine,
    Cosine,
    Absolute,
    Fraction,
    Floor,
    SquareRoot,
    /// `1 - a`.
    Invert,
    /// Limit to the range from 0 to 1.
    Clamp,
}

impl MathOperation {
    pub const ALL: [Self; 17] = [
        Self::Add,
        Self::Subtract,
        Self::Multiply,
        Self::Divide,
        Self::Power,
        Self::Minimum,
        Self::Maximum,
        Self::Modulo,
        Self::Greater,
        Self::Sine,
        Self::Cosine,
        Self::Absolute,
        Self::Fraction,
        Self::Floor,
        Self::SquareRoot,
        Self::Invert,
        Self::Clamp,
    ];
    pub const fn name(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Multiply => "Multiply",
            Self::Divide => "Divide",
            Self::Power => "Power",
            Self::Minimum => "Minimum",
            Self::Maximum => "Maximum",
            Self::Modulo => "Modulo",
            Self::Greater => "Greater than",
            Self::Sine => "Sine",
            Self::Cosine => "Cosine",
            Self::Absolute => "Absolute",
            Self::Fraction => "Fraction",
            Self::Floor => "Floor",
            Self::SquareRoot => "Square root",
            Self::Invert => "Invert",
            Self::Clamp => "Clamp",
        }
    }
    pub const fn uses_b(self) -> bool {
        matches!(
            self,
            Self::Add
                | Self::Subtract
                | Self::Multiply
                | Self::Divide
                | Self::Power
                | Self::Minimum
                | Self::Maximum
                | Self::Modulo
                | Self::Greater
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
    /// Colours, such as base colour and emission.
    #[default]
    Srgb,
    /// Data, such as roughness and normal maps.
    Linear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RampInterpolation {
    #[default]
    Linear,
    Smooth,
    Constant,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RampStop {
    /// From 0 to 1.
    pub position: f32,
    /// Linear RGB.
    pub color: [f32; 3],
}

pub const MAX_RAMP_STOPS: usize = 16;

fn default_stops() -> Vec<RampStop> {
    vec![RampStop { position: 0.0, color: [0.0; 3] }, RampStop { position: 1.0, color: [1.0; 3] }]
}

/// The type of a node with the settings that shape its code.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NodeKind {
    /// The finished surface. The one with the lowest ID is used.
    PrincipledBsdf,
    TextureCoordinate,
    /// The colours that belong to the mesh. White if it has none.
    VertexColor,
    /// Fractal noise from 0 to 1.
    #[serde(rename = "noise_3d")]
    Noise3d {
        #[serde(default)]
        basis: NoiseBasis,
    },
    /// Cells around scattered points.
    Voronoi,
    ColorRamp {
        /// 2 to 16 stops in ascending order.
        #[serde(default = "default_stops")]
        stops: Vec<RampStop>,
        #[serde(default)]
        interpolation: RampInterpolation,
    },
    Mix {
        #[serde(default)]
        mode: MixMode,
    },
    Math {
        #[serde(default)]
        operation: MathOperation,
    },
    /// Share of light that is reflected at the viewing angle.
    Fresnel,
    /// Tilt the normal by the slope of a height value.
    BumpToNormal,
    /// Use a tangent-space normal map.
    NormalMap,
    ImageTexture {
        #[serde(default)]
        image: Option<ImageId>,
        #[serde(default)]
        color_space: ColorSpace,
    },
    Value,
    Color,
}

const fn input(name: &'static str, ty: ValueType, default: InputDefault) -> InputSpec {
    InputSpec { name, ty, default, range: [0.0, 1.0], connectable: true }
}
const fn float(name: &'static str, default: f32, range: [f32; 2]) -> InputSpec {
    let default = InputDefault::Constant([default, 0.0, 0.0, 0.0]);
    InputSpec { name, ty: ValueType::Float, default, range, connectable: true }
}
const fn color(name: &'static str, default: [f32; 3]) -> InputSpec {
    let [r, g, b] = default;
    input(name, ValueType::Vec3, InputDefault::Constant([r, g, b, 1.0]))
}
const fn setting(spec: InputSpec) -> InputSpec {
    InputSpec { connectable: false, ..spec }
}
const fn output(name: &'static str, ty: ValueType) -> OutputSpec {
    OutputSpec { name, ty }
}

const NORMAL: InputSpec = input("normal", ValueType::Vec3, InputDefault::SurfaceNormal);
const VECTOR: InputSpec = input("vector", ValueType::Vec3, InputDefault::ObjectPosition);

impl NodeKind {
    /// One of each type with default settings, in menu order.
    pub fn all() -> [Self; 14] {
        [
            Self::PrincipledBsdf,
            Self::TextureCoordinate,
            Self::VertexColor,
            Self::ImageTexture { image: None, color_space: ColorSpace::Srgb },
            Self::Noise3d { basis: NoiseBasis::Perlin },
            Self::Voronoi,
            Self::ColorRamp { stops: default_stops(), interpolation: RampInterpolation::Linear },
            Self::Mix { mode: MixMode::Lerp },
            Self::Math { operation: MathOperation::Add },
            Self::Fresnel,
            Self::BumpToNormal,
            Self::NormalMap,
            Self::Value,
            Self::Color,
        ]
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::PrincipledBsdf => "Principled BSDF",
            Self::TextureCoordinate => "Texture coordinate",
            Self::VertexColor => "Vertex color",
            Self::Noise3d { .. } => "Noise 3D",
            Self::Voronoi => "Voronoi",
            Self::ColorRamp { .. } => "Color ramp",
            Self::Mix { .. } => "Mix",
            Self::Math { .. } => "Math",
            Self::Fresnel => "Fresnel",
            Self::BumpToNormal => "Bump to normal",
            Self::NormalMap => "Normal map",
            Self::ImageTexture { .. } => "Image texture",
            Self::Value => "Value",
            Self::Color => "Color",
        }
    }

    pub const fn inputs(&self) -> &'static [InputSpec] {
        match self {
            Self::PrincipledBsdf => {
                const {
                    &[
                        color("base_color", [0.8; 3]),
                        float("metallic", 0.0, [0.0, 1.0]),
                        float("roughness", 0.5, [0.0, 1.0]),
                        NORMAL,
                        color("emissive", [0.0; 3]),
                        float("emissive_strength", 1.0, [0.0, 20.0]),
                        float("ambient_occlusion", 1.0, [0.0, 1.0]),
                        float("opacity", 1.0, [0.0, 1.0]),
                    ]
                }
            }
            Self::TextureCoordinate | Self::VertexColor => &[],
            Self::Noise3d { .. } => {
                const {
                    &[
                        VECTOR,
                        float("scale", 5.0, [0.0, 50.0]),
                        setting(float("octaves", 4.0, [1.0, 10.0])),
                        float("roughness", 0.5, [0.0, 1.0]),
                        float("lacunarity", 2.0, [1.0, 4.0]),
                    ]
                }
            }
            Self::Voronoi => {
                const {
                    &[
                        VECTOR,
                        float("scale", 5.0, [0.0, 50.0]),
                        float("randomness", 1.0, [0.0, 1.0]),
                    ]
                }
            }
            Self::ColorRamp { .. } => const { &[float("factor", 0.5, [0.0, 1.0])] },
            Self::Mix { .. } => {
                const { &[float("factor", 0.5, [0.0, 1.0]), color("a", [0.0; 3]), color("b", [1.0; 3])] }
            }
            Self::Math { .. } => {
                const { &[float("a", 0.5, [-10.0, 10.0]), float("b", 0.5, [-10.0, 10.0])] }
            }
            Self::Fresnel => const { &[float("ior", 1.45, [1.0, 3.0]), NORMAL] },
            Self::BumpToNormal => {
                const {
                    &[
                        float("height", 0.0, [0.0, 1.0]),
                        float("strength", 1.0, [0.0, 1.0]),
                        float("distance", 0.1, [0.0, 1.0]),
                        NORMAL,
                    ]
                }
            }
            Self::NormalMap => {
                const { &[color("color", [0.5, 0.5, 1.0]), float("strength", 1.0, [0.0, 2.0])] }
            }
            Self::ImageTexture { .. } => {
                const { &[input("uv", ValueType::Vec2, InputDefault::Uv)] }
            }
            Self::Value => const { &[setting(float("value", 0.5, [0.0, 1.0]))] },
            Self::Color => const { &[setting(color("color", [0.8; 3]))] },
        }
    }

    pub const fn outputs(&self) -> &'static [OutputSpec] {
        use ValueType::{Float, Vec2, Vec3, Vec4};
        match self {
            Self::PrincipledBsdf => &[],
            Self::TextureCoordinate => {
                const {
                    &[
                        output("uv", Vec2),
                        output("object", Vec3),
                        output("world_position", Vec3),
                        output("normal", Vec3),
                        output("uv_2", Vec2),
                    ]
                }
            }
            Self::VertexColor => const { &[output("color", Vec3), output("alpha", Float)] },
            Self::Noise3d { .. } | Self::Math { .. } | Self::Value => {
                const { &[output("value", Float)] }
            }
            Self::Voronoi => const { &[output("distance", Float), output("color", Vec3)] },
            Self::ColorRamp { .. } => {
                const { &[output("color", Vec3), output("luminance", Float)] }
            }
            Self::Mix { .. } | Self::Color => const { &[output("color", Vec3)] },
            Self::Fresnel => const { &[output("factor", Float)] },
            Self::BumpToNormal | Self::NormalMap => const { &[output("normal", Vec3)] },
            Self::ImageTexture { .. } => {
                const {
                    &[
                        output("color", Vec4),
                        output("alpha", Float),
                        output("red", Float),
                        output("green", Float),
                        output("blue", Float),
                    ]
                }
            }
        }
    }

    pub fn input(&self, name: &str) -> Option<&'static InputSpec> {
        self.inputs().iter().find(|s| s.name == name)
    }
    pub fn output(&self, name: &str) -> Option<&'static OutputSpec> {
        self.outputs().iter().find(|s| s.name == name)
    }
}
