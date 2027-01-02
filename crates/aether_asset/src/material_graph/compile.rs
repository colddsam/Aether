//! Turns a graph into WGSL.
//!
//! The code depends only on the structure of the graph. Constants are read from a parameter
//! buffer, so changing them needs no new shader. The generated function relies on the
//! helpers and bindings in `/shaders/graph_library.wgsl`.
//!
//! There are two versions of the code, which differ in how they find out how a value changes
//! across the screen. Bump mapping and image sampling need that. When a mesh is drawn, the GPU
//! compares neighbouring pixels. In the visibility buffer those may show something else, so
//! that version evaluates the relevant part of the graph again, one pixel to the side.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::*;

/// Vectors in the parameter buffer.
pub const MAX_PARAMETERS: usize = 256;
/// Textures that one material can use.
pub const MAX_TEXTURES: usize = 8;

/// A texture slot: an image and how its values are read.
pub type TextureUse = (ImageId, ColorSpace);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Compiled {
    /// The function `material`, to be placed after the shader library.
    pub wgsl: String,
    /// The same for shading from a visibility buffer.
    pub resolve_wgsl: String,
    pub parameters: Vec<[f32; 4]>,
    pub textures: Vec<TextureUse>,
    #[serde(default, skip_serializing_if = "SurfaceMode::is_opaque")]
    pub surface: SurfaceMode,
}

struct Compiler<'a> {
    graph: &'a MaterialGraph,
    code: String,
    resolve_code: String,
    /// The part of `resolve_code` that belongs to each node.
    snippets: BTreeMap<NodeId, String>,
    /// Functions that `resolve_code` calls.
    helpers: String,
    parameters: Vec<[f32; 4]>,
    textures: Vec<TextureUse>,
}

const HEADER: &str = "fn material(in: MaterialInput) -> MaterialValues {\n";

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
            code: HEADER.to_owned(),
            resolve_code: HEADER.to_owned(),
            snippets: BTreeMap::new(),
            helpers: String::new(),
            parameters: Vec::new(),
            textures: Vec::new(),
        };
        for id in self.sorted(output) {
            compiler.emit(id)?;
        }
        compiler.code.push_str("}\n");
        compiler.resolve_code.push_str("}\n");
        compiler.resolve_code.push_str(&compiler.helpers);
        if compiler.parameters.len() > MAX_PARAMETERS {
            return Err(GraphError::Invalid("the material uses more than 256 constants"));
        }
        if compiler.textures.len() > MAX_TEXTURES {
            return Err(GraphError::Invalid("a material can use at most 8 different images"));
        }
        Ok(Compiled {
            wgsl: compiler.code,
            resolve_wgsl: compiler.resolve_code,
            parameters: compiler.parameters,
            textures: compiler.textures,
            surface: self.surface,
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
            let unused = match node.kind {
                NodeKind::Math { operation } => spec.name == "b" && !operation.uses_b(),
                NodeKind::PrincipledBsdf => {
                    spec.name == "opacity" && graph.surface == SurfaceMode::Opaque
                }
                _ => false,
            };
            if !unused {
                inputs.insert(spec.name, self.input(id, node, spec.name)?);
            }
        }
        let get = |name: &str| inputs.get(name).map_or("0.0", String::as_str);
        let mut code = String::new();
        // Code for the visibility buffer, where it is different.
        let mut resolve_code = None;
        let define = |code: &mut String, output: &str, expression: String| {
            // Writing to a string cannot fail.
            let _ = writeln!(code, "    let n{}_{output} = {expression};", id.0);
        };
        match &node.kind {
            NodeKind::PrincipledBsdf => {
                let opacity = inputs.get("opacity").map_or("1.0", String::as_str);
                let _ = write!(
                    code,
                    "    var out: MaterialValues;\n    out.base_color = {};\n    \
                     out.metallic = {};\n    out.roughness = {};\n    out.normal = {};\n    \
                     out.emissive = {} * {};\n    out.occlusion = {};\n    \
                     out.opacity = {opacity};\n    return out;\n",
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
                    ("uv_2", "uv_2"),
                ] {
                    define(&mut code, output, format!("in.{field}"));
                }
            }
            NodeKind::VertexColor => {
                define(&mut code, "color", "in.color.rgb".to_owned());
                define(&mut code, "alpha", "in.color.a".to_owned());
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
                define(&mut code, "value", call);
            }
            NodeKind::Voronoi => {
                let call =
                    format!("voronoi({} * {}, {})", get("vector"), get("scale"), get("randomness"));
                define(&mut code, "cell", call);
                define(&mut code, "distance", format!("n{}_cell.w", id.0));
                define(&mut code, "color", format!("n{}_cell.xyz", id.0));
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
                define(&mut code, "color", call);
                define(&mut code, "luminance", format!("luminance(n{}_color)", id.0));
            }
            NodeKind::Mix { mode } => {
                let function = match mode {
                    MixMode::Lerp => "mix_lerp",
                    MixMode::Multiply => "mix_multiply",
                    MixMode::Add => "mix_add",
                    MixMode::Overlay => "mix_overlay",
                };
                let call = format!("{function}({}, {}, {})", get("a"), get("b"), get("factor"));
                define(&mut code, "color", call);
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
                define(&mut code, "value", expression);
            }
            NodeKind::Fresnel => {
                let call = format!("fresnel({}, {}, in.view)", get("ior"), get("normal"));
                define(&mut code, "factor", call);
            }
            NodeKind::BumpToNormal => {
                let height = get("height");
                let call = |across: [String; 2]| {
                    format!(
                        "bump({}, vec2<f32>({}, {}) * ({} * {}), in)",
                        get("normal"),
                        across[0],
                        across[1],
                        get("strength"),
                        get("distance"),
                    )
                };
                let screen = ["dpdx", "dpdy"].map(|f| format!("{f}({height})"));
                define(&mut code, "normal", call(screen));
                self.probe(id, "f32", height);
                let beside =
                    ["x", "y"].map(|a| format!("probe_{}(beside_{a}(in)) - {height}", id.0));
                let mut other = String::new();
                define(&mut other, "normal", call(beside));
                resolve_code = Some(other);
            }
            NodeKind::NormalMap => {
                let call = format!("normal_map({}, {}, in)", get("color"), get("strength"));
                define(&mut code, "normal", call);
            }
            NodeKind::ImageTexture { image, color_space } => {
                let mut sample_across = None;
                let sample = match image {
                    Some(image) => {
                        let wanted = (*image, *color_space);
                        let known = self.textures.iter().position(|t| *t == wanted);
                        let slot = known.unwrap_or_else(|| {
                            self.textures.push(wanted);
                            self.textures.len() - 1
                        });
                        let uv = get("uv");
                        let [x, y] = if uv == "in.uv" {
                            ["in.uv_dx".to_owned(), "in.uv_dy".to_owned()]
                        } else {
                            self.probe(id, "vec2<f32>", uv);
                            ["x", "y"].map(|a| format!("probe_{}(beside_{a}(in)) - {uv}", id.0))
                        };
                        sample_across =
                            Some(format!("sample_image_across(texture_{slot}, {uv}, {x}, {y})"));
                        format!("sample_image(texture_{slot}, {uv})")
                    }
                    // No image chosen yet.
                    None => "vec4<f32>(1.0, 0.0, 1.0, 1.0)".to_owned(),
                };
                let write = |code: &mut String, sample| {
                    define(code, "color", sample);
                    for (output, field) in
                        [("alpha", "a"), ("red", "r"), ("green", "g"), ("blue", "b")]
                    {
                        define(code, output, format!("n{}_color.{field}", id.0));
                    }
                };
                write(&mut code, sample);
                resolve_code = sample_across.map(|sample| {
                    let mut other = String::new();
                    write(&mut other, sample);
                    other
                });
            }
            NodeKind::Value => define(&mut code, "value", get("value").to_owned()),
            NodeKind::Color => define(&mut code, "color", get("color").to_owned()),
        }
        self.code.push_str(&code);
        let resolve_code = resolve_code.unwrap_or(code);
        self.resolve_code.push_str(&resolve_code);
        self.snippets.insert(id, resolve_code);
        Ok(())
    }

    /// Adds a function that computes an input of a node for any point of the surface.
    fn probe(&mut self, id: NodeId, ty: &str, expression: &str) {
        let _ = writeln!(self.helpers, "fn probe_{}(in: MaterialInput) -> {ty} {{", id.0);
        for source in self.graph.sorted(id).into_iter().filter(|source| *source != id) {
            // Everything a node depends on has been emitted before it.
            self.helpers.push_str(self.snippets.get(&source).map_or("", String::as_str));
        }
        let _ = writeln!(self.helpers, "    return {expression};\n}}");
    }
}
