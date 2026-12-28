//! Turns a graph into WGSL.
//!
//! The code depends only on the structure of the graph. Constants are read from a parameter
//! buffer, so changing them needs no new shader. The generated function relies on the
//! helpers and bindings in `/shaders/graph_library.wgsl`.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::*;

/// Vectors in the parameter buffer.
pub const MAX_PARAMETERS: usize = 256;
/// Textures that one material can use.
pub const MAX_TEXTURES: usize = 8;

/// A texture slot: an image and how its values are read.
pub type TextureUse = (ImageId, ColorSpace);

#[derive(Clone, Debug, PartialEq)]
pub struct Compiled {
    /// The function `material`, to be placed after the shader library.
    pub wgsl: String,
    pub parameters: Vec<[f32; 4]>,
    pub textures: Vec<TextureUse>,
}

struct Compiler<'a> {
    graph: &'a MaterialGraph,
    code: String,
    parameters: Vec<[f32; 4]>,
    textures: Vec<TextureUse>,
}

/// Code that converts an expression to another type.
fn convert(expression: &str, from: ValueType, to: ValueType) -> String {
    use ValueType::{Float, Vec2, Vec3, Vec4};
    match (from, to) {
        (Float, Vec2) => format!("vec2<f32>({expression})"),
        (Float, Vec3) => format!("vec3<f32>({expression})"),
        (Float, Vec4) => format!("vec4<f32>({expression})"),
        (Vec3, Vec4) => format!("vec4<f32>({expression}, 1.0)"),
        (Vec4, Vec3) => format!("{expression}.rgb"),
        _ => expression.to_owned(),
    }
}

impl MaterialGraph {
    /// Generates the shader code. The same graph always gives the same code.
    pub fn compile(&self) -> Result<Compiled, GraphError> {
        let output =
            self.output_node().ok_or(GraphError::Invalid("the graph has no Principled BSDF"))?;
        let mut compiler = Compiler {
            graph: self,
            code: String::from("fn material(in: MaterialInput) -> MaterialValues {\n"),
            parameters: Vec::new(),
            textures: Vec::new(),
        };
        for id in self.sorted(output) {
            compiler.emit(id)?;
        }
        compiler.code.push_str("}\n");
        if compiler.parameters.len() > MAX_PARAMETERS {
            return Err(GraphError::Invalid("the material uses more than 256 constants"));
        }
        if compiler.textures.len() > MAX_TEXTURES {
            return Err(GraphError::Invalid("a material can use at most 8 different images"));
        }
        Ok(Compiled {
            wgsl: compiler.code,
            parameters: compiler.parameters,
            textures: compiler.textures,
        })
    }

    /// The nodes that a node depends on, each before those that use it, ending with itself.
    fn sorted(&self, output: NodeId) -> Vec<NodeId> {
        // Counts how many needed nodes still wait for each node.
        let mut waiting: BTreeMap<NodeId, usize> = BTreeMap::from([(output, 0)]);
        let mut open = vec![output];
        while let Some(id) = open.pop() {
            for (_, source) in self.inputs_of(id) {
                let users = waiting.entry(source.node).or_insert_with(|| {
                    open.push(source.node);
                    0
                });
                *users += 1;
            }
        }
        let mut order = Vec::with_capacity(waiting.len());
        let mut ready = vec![output];
        while let Some(id) = ready.pop() {
            order.push(id);
            for (_, source) in self.inputs_of(id) {
                if let Some(users) = waiting.get_mut(&source.node) {
                    *users -= 1;
                    if *users == 0 {
                        ready.push(source.node);
                    }
                }
            }
        }
        order.reverse();
        order
    }
}

impl Compiler<'_> {
    fn parameter(&mut self, value: [f32; 4]) -> usize {
        self.parameters.push(value);
        self.parameters.len() - 1
    }

    /// An expression for the value of an input.
    fn input(&mut self, id: NodeId, node: &Node, name: &str) -> Result<String, GraphError> {
        let input = find_input(&node.kind, name)?;
        if let Some(source) = self.graph.source(id, name) {
            let output = find_output(&self.graph.get(source.node)?.kind, &source.socket)?;
            let expression = format!("n{}_{}", source.node.0, source.socket);
            return Ok(convert(&expression, output.ty, input.ty));
        }
        Ok(match input.default {
            InputDefault::SurfaceNormal => "in.normal".to_owned(),
            InputDefault::ObjectPosition => "in.object".to_owned(),
            InputDefault::Uv => "in.uv".to_owned(),
            InputDefault::Constant(default) => {
                let value = node.value(input).map_or(default, SocketValue::components);
                let slot = self.parameter(value);
                let swizzle = match input.ty {
                    ValueType::Float => ".x",
                    ValueType::Vec2 => ".xy",
                    ValueType::Vec3 => ".xyz",
                    ValueType::Vec4 => "",
                };
                format!("parameters[{slot}]{swizzle}")
            }
        })
    }

    fn emit(&mut self, id: NodeId) -> Result<(), GraphError> {
        let graph = self.graph;
        let node = graph.get(id)?;
        let mut inputs = BTreeMap::new();
        for spec in node.kind.inputs() {
            // An input without effect must not take up a parameter.
            let unused = matches!(node.kind, NodeKind::Math { operation } if spec.name == "b" && !operation.uses_b());
            if !unused {
                inputs.insert(spec.name, self.input(id, node, spec.name)?);
            }
        }
        let get = |name: &str| inputs.get(name).map_or("0.0", String::as_str);
        let define = |code: &mut String, output: &str, expression: String| {
            // Writing to a string cannot fail.
            let _ = writeln!(code, "    let n{}_{output} = {expression};", id.0);
        };
        match &node.kind {
            NodeKind::PrincipledBsdf => {
                let _ = write!(
                    self.code,
                    "    var out: MaterialValues;\n    out.base_color = {};\n    \
                     out.metallic = {};\n    out.roughness = {};\n    out.normal = {};\n    \
                     out.emissive = {} * {};\n    out.occlusion = {};\n    return out;\n",
                    get("base_color"),
                    get("metallic"),
                    get("roughness"),
                    get("normal"),
                    get("emissive"),
                    get("emissive_strength"),
                    get("ambient_occlusion"),
                );
            }
            NodeKind::TextureCoordinate => {
                for (output, field) in [
                    ("uv", "uv"),
                    ("object", "object"),
                    ("world_position", "world"),
                    ("normal", "normal"),
                ] {
                    define(&mut self.code, output, format!("in.{field}"));
                }
            }
            NodeKind::Noise3d { basis } => {
                let function = match basis {
                    NoiseBasis::Perlin => "fractal_perlin",
                    NoiseBasis::Simplex => "fractal_simplex",
                };
                let call = format!(
                    "{function}({} * {}, {}, {}, {})",
                    get("vector"),
                    get("scale"),
                    get("octaves"),
                    get("roughness"),
                    get("lacunarity"),
                );
                define(&mut self.code, "value", call);
            }
            NodeKind::Voronoi => {
                let call =
                    format!("voronoi({} * {}, {})", get("vector"), get("scale"), get("randomness"));
                define(&mut self.code, "cell", call);
                define(&mut self.code, "distance", format!("n{}_cell.w", id.0));
                define(&mut self.code, "color", format!("n{}_cell.xyz", id.0));
            }
            NodeKind::ColorRamp { stops, interpolation } => {
                let first = self.parameters.len();
                for s in stops {
                    let [r, g, b] = s.color;
                    self.parameter([r, g, b, s.position]);
                }
                let shape = match interpolation {
                    RampInterpolation::Linear => 0,
                    RampInterpolation::Smooth => 1,
                    RampInterpolation::Constant => 2,
                };
                let call = format!("ramp({}, {first}u, {}u, {shape}u)", get("factor"), stops.len());
                define(&mut self.code, "color", call);
                define(&mut self.code, "luminance", format!("luminance(n{}_color)", id.0));
            }
            NodeKind::Mix { mode } => {
                let function = match mode {
                    MixMode::Lerp => "mix_lerp",
                    MixMode::Multiply => "mix_multiply",
                    MixMode::Add => "mix_add",
                    MixMode::Overlay => "mix_overlay",
                };
                let call = format!("{function}({}, {}, {})", get("a"), get("b"), get("factor"));
                define(&mut self.code, "color", call);
            }
            NodeKind::Math { operation } => {
                let (a, b) = (get("a"), get("b"));
                let expression = match operation {
                    MathOperation::Add => format!("{a} + {b}"),
                    MathOperation::Subtract => format!("{a} - {b}"),
                    MathOperation::Multiply => format!("{a} * {b}"),
                    MathOperation::Divide => format!("safe_divide({a}, {b})"),
                    MathOperation::Power => format!("safe_power({a}, {b})"),
                    MathOperation::Minimum => format!("min({a}, {b})"),
                    MathOperation::Maximum => format!("max({a}, {b})"),
                    MathOperation::Modulo => format!("safe_modulo({a}, {b})"),
                    MathOperation::Greater => format!("select(0.0, 1.0, {a} > {b})"),
                    MathOperation::Sine => format!("sin({a})"),
                    MathOperation::Cosine => format!("cos({a})"),
                    MathOperation::Absolute => format!("abs({a})"),
                    MathOperation::Fraction => format!("fract({a})"),
                    MathOperation::Floor => format!("floor({a})"),
                    MathOperation::SquareRoot => format!("sqrt(max({a}, 0.0))"),
                    MathOperation::Invert => format!("1.0 - {a}"),
                    MathOperation::Clamp => format!("saturate({a})"),
                };
                define(&mut self.code, "value", expression);
            }
            NodeKind::Fresnel => {
                let call = format!("fresnel({}, {}, in.view)", get("ior"), get("normal"));
                define(&mut self.code, "factor", call);
            }
            NodeKind::BumpToNormal => {
                let call = format!(
                    "bump({}, {}, {} * {}, in.world)",
                    get("normal"),
                    get("height"),
                    get("strength"),
                    get("distance"),
                );
                define(&mut self.code, "normal", call);
            }
            NodeKind::NormalMap => {
                let call = format!("normal_map({}, {}, in)", get("color"), get("strength"));
                define(&mut self.code, "normal", call);
            }
            NodeKind::ImageTexture { image, color_space } => {
                let sample = match image {
                    Some(image) => {
                        let wanted = (*image, *color_space);
                        let known = self.textures.iter().position(|t| *t == wanted);
                        let slot = known.unwrap_or_else(|| {
                            self.textures.push(wanted);
                            self.textures.len() - 1
                        });
                        format!("sample_image(texture_{slot}, {})", get("uv"))
                    }
                    // No image chosen yet.
                    None => "vec4<f32>(1.0, 0.0, 1.0, 1.0)".to_owned(),
                };
                define(&mut self.code, "color", sample);
                for (output, field) in [("alpha", "a"), ("red", "r"), ("green", "g"), ("blue", "b")]
                {
                    define(&mut self.code, output, format!("n{}_color.{field}", id.0));
                }
            }
            NodeKind::Value => define(&mut self.code, "value", get("value").to_owned()),
            NodeKind::Color => define(&mut self.code, "color", get("color").to_owned()),
        }
        Ok(())
    }
}
