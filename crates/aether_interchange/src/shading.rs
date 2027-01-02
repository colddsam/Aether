//! Networks of shader nodes, as MaterialX and OpenUSD have them, translated to the values and
//! images that scenes know. What has no counterpart is reported.

use std::collections::HashMap;

use aether_asset::SurfaceMode;
use aether_dcc::glb::GlbMaterial;
use glam::Vec3;

use crate::model::Surface;
use crate::{Images, Model, textures};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Input {
    /// A number stands in all four places.
    Value([f32; 4]),
    Text(String),
    /// Output of a node, by the numbers of both.
    Link(String, String),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ShaderNode {
    /// Such as `multiply`, without types. Empty for groups, which only pass values on.
    pub kind: String,
    pub inputs: HashMap<String, Input>,
}

#[derive(Default)]
pub(crate) struct Network {
    pub nodes: HashMap<String, ShaderNode>,
    /// What could not be translated.
    pub lost: Vec<String>,
    /// Which set of UVs a name stands for, if not the first.
    pub uv_sets: HashMap<String, usize>,
}

/// A value, or an image times a value.
#[derive(Clone, Debug, Default, PartialEq)]
struct Term {
    factor: [f32; 4],
    image: Option<Picture>,
    /// Whether the colours of the mesh are multiplied with it.
    is_tinted: bool,
    /// What is less than this becomes 0, and the rest 1.
    cutoff: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
struct Picture {
    path: String,
    channel: Option<usize>,
    /// Whether it lies on the second set of UVs.
    is_second: bool,
}

const DEPTH: usize = 64;

/// The kind of a node from the name of its definition: `ND_multiply_color3FA` is `multiply`.
pub(crate) fn kind_of(definition: &str) -> String {
    if definition.starts_with("UsdPrimvarReader") {
        return "UsdPrimvarReader".to_owned();
    }
    let Some(name) = definition.strip_prefix("ND_") else { return definition.to_owned() };
    for known in SURFACES {
        if name.starts_with(known) {
            return known.to_owned();
        }
    }
    let known = NODES.iter().filter(|k| {
        name.strip_prefix(**k).is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
    });
    known.max_by_key(|k| k.len()).map_or(name, |k| k).to_owned()
}

pub(crate) const SURFACES: [&str; 5] =
    ["standard_surface", "open_pbr_surface", "gltf_pbr", "UsdPreviewSurface", "surface_unlit"];

const NODES: [&str; 32] = [
    "constant",
    "image",
    "tiledimage",
    "gltf_image",
    "gltf_colorimage",
    "gltf_normalmap",
    "UsdUVTexture",
    "multiply",
    "add",
    "subtract",
    "divide",
    "mix",
    "power",
    "invert",
    "clamp",
    "min",
    "max",
    "extract",
    "separate2",
    "separate3",
    "separate4",
    "swizzle",
    "convert",
    "dot",
    "normalmap",
    "combine3",
    "geomcolor",
    "geompropvalue",
    "ifgreatereq",
    "texcoord",
    "UsdPrimvarReader",
    "UsdTransform2d",
];

fn channel_of(output: &str) -> Option<usize> {
    match output {
        "r" | "outr" | "outx" | "x" => Some(0),
        "g" | "outg" | "outy" | "y" => Some(1),
        "b" | "outb" | "outz" | "z" => Some(2),
        "a" | "outa" | "outw" | "w" => Some(3),
        _ => None,
    }
}

fn value(factor: [f32; 4]) -> Option<Term> {
    Some(Term { factor, image: None, is_tinted: false, cutoff: None })
}

impl Term {
    /// Whether it is nothing but a value.
    fn is_plain(&self) -> bool {
        self.image.is_none() && !self.is_tinted && self.cutoff.is_none()
    }
}

/// Takes one channel of a term.
fn pick(term: Term, channel: usize) -> Term {
    let image = term.image.map(|i| Picture { channel: i.channel.or(Some(channel)), ..i });
    Term { factor: [term.factor[channel]; 4], image, ..term }
}

impl Network {
    /// Follows links until there is a node or a value.
    fn input(&mut self, node: &str, name: &str, depth: usize) -> Option<Term> {
        let input = self.nodes.get(node)?.inputs.get(name)?.clone();
        match input {
            Input::Value(v) => value(v),
            Input::Text(_) => None,
            Input::Link(..) if depth >= DEPTH => None,
            Input::Link(node, output) => self.term(&node, &output, depth + 1),
        }
    }

    fn text(&self, node: &str, names: &[&str]) -> Option<String> {
        for name in names {
            let (mut node, mut name) = (node.to_owned(), (*name).to_owned());
            for _ in 0..DEPTH {
                match self.nodes.get(&node).and_then(|n| n.inputs.get(&name)) {
                    Some(Input::Text(text)) if !text.is_empty() => return Some(text.clone()),
                    Some(Input::Link(n, o)) => (node, name) = (n.clone(), o.clone()),
                    _ => break,
                }
            }
        }
        None
    }

    /// Whether an image lies on the second set of UVs. Others than these two are reported.
    fn is_on_second(&mut self, node: &str) -> bool {
        let mut at = node.to_owned();
        let mut set = 0;
        for _ in 0..DEPTH {
            let Some(found) = self.nodes.get(&at) else { break };
            if found.kind == "texcoord" {
                if let Some(Input::Value(v)) = found.inputs.get("index") {
                    set = v[0].max(0.0) as usize;
                }
                break;
            }
            if let Some(name) = self.text(&at, &["varname", "geomprop"]) {
                set = self.uv_sets.get(&name).copied().unwrap_or(0);
                break;
            }
            let places = ["st", "texcoord", "in"].iter().find_map(|n| match found.inputs.get(*n) {
                Some(Input::Link(node, output)) => Some((node.clone(), output.clone())),
                _ => None,
            });
            let Some((next, output)) = places else { break };
            // Groups pass it on.
            at = match self.nodes.get(&next).and_then(|n| n.inputs.get(&output)) {
                Some(Input::Link(inner, _)) if self.nodes[&next].kind.is_empty() => inner.clone(),
                _ => next,
            };
        }
        if set > 1 {
            self.lost.push("images on the third set of UVs or a later one".to_owned());
        }
        set == 1
    }

    fn term(&mut self, node: &str, output: &str, depth: usize) -> Option<Term> {
        let kind = self.nodes.get(node)?.kind.clone();
        let mut input = |name: &str| self.input(node, name, depth);
        // Works on numbers alone, or on an image where nothing changes.
        let two = |a: Option<Term>, b: Option<Term>, work: fn(f32, f32) -> f32| {
            let (a, b) = (a?, b?);
            (a.is_plain() && b.is_plain())
                .then(|| std::array::from_fn(|i| work(a.factor[i], b.factor[i])))
                .and_then(value)
        };
        let plain = |v: f32| Term { factor: [v; 4], image: None, is_tinted: false, cutoff: None };
        let (zero, one) = (plain(0.0), plain(1.0));
        let result = match kind.as_str() {
            "" => input(output),
            "constant" => input("value"),
            "image" | "tiledimage" | "gltf_image" | "gltf_colorimage" | "UsdUVTexture" => {
                let factor = input("scale")
                    .filter(|_| kind == "UsdUVTexture")
                    .or_else(|| input("factor"))
                    .or_else(|| input("color"))
                    .map_or([1.0; 4], |t| t.factor);
                let path = self.text(node, &["file"])?;
                let channel = channel_of(output);
                // Normal maps are stretched to -1 to 1 there; here that is done by the renderer.
                let is_normal = self.nodes[node]
                    .inputs
                    .get("bias")
                    .is_some_and(|b| matches!(b, Input::Value(v) if v[0] < 0.0));
                // The strength is what is left of the usual scale of 2.
                let factor = if is_normal { [factor[0] / 2.0; 4] } else { factor };
                let is_second = self.is_on_second(node);
                let image = Some(Picture { path, channel: None, is_second });
                let term = Term { factor, image, ..one };
                Some(channel.map_or(term.clone(), |c| pick(term, c)))
            }
            "multiply" => {
                let (a, b) = (input("in1").unwrap_or(zero), input("in2").unwrap_or(one));
                match (&a.image, &b.image) {
                    (Some(_), Some(_)) => None,
                    _ if a.is_tinted && b.is_tinted => None,
                    _ => Some(Term {
                        factor: std::array::from_fn(|i| a.factor[i] * b.factor[i]),
                        image: a.image.or(b.image),
                        is_tinted: a.is_tinted || b.is_tinted,
                        cutoff: a.cutoff.or(b.cutoff),
                    }),
                }
            }
            "add" => match (input("in1"), input("in2")) {
                (Some(a), Some(b)) if b == zero => Some(a),
                (Some(a), Some(b)) if a == zero => Some(b),
                (a, b) => two(a, b, |a, b| a + b),
            },
            "subtract" => two(input("in1"), input("in2"), |a, b| a - b),
            "divide" => two(input("in1"), input("in2"), |a, b| if b == 0.0 { 0.0 } else { a / b }),
            "power" => two(input("in1"), input("in2"), f32::powf),
            "min" => two(input("in1"), input("in2"), f32::min),
            "max" => two(input("in1"), input("in2"), f32::max),
            "invert" => two(Some(input("amount").unwrap_or(one)), input("in"), |a, b| a - b),
            "clamp" => {
                let low = two(input("in"), Some(input("low").unwrap_or(zero)), f32::max);
                two(low, Some(input("high").unwrap_or(one)), f32::min)
            }
            "mix" => {
                let (a, b) = (input("bg").unwrap_or(zero.clone()), input("fg").unwrap_or(zero));
                match input("mix").map_or((0.0, false), |m| (m.factor[0], m.image.is_some())) {
                    (_, true) => None,
                    (0.0, _) => Some(a),
                    (1.0, _) => Some(b),
                    (m, _) => (a.is_plain() && b.is_plain())
                        .then(|| {
                            std::array::from_fn(|i| a.factor[i] + (b.factor[i] - a.factor[i]) * m)
                        })
                        .and_then(value),
                }
            }
            "extract" => {
                let index = input("index").map_or(0.0, |i| i.factor[0]).clamp(0.0, 3.0);
                input("in").map(|t| pick(t, index as usize))
            }
            "separate2" | "separate3" | "separate4" => {
                input("in").map(|t| pick(t, channel_of(output).unwrap_or(0)))
            }
            "swizzle" => {
                let of = input("in");
                let channels = self.text(node, &["channels"]).unwrap_or_default();
                match channels.as_str() {
                    "" | "rgb" | "xyz" | "rgba" => of,
                    c if c.chars().all(|x| c.starts_with(x)) => {
                        of.map(|t| pick(t, channel_of(&c[..1]).unwrap_or(0)))
                    }
                    _ => None,
                }
            }
            "convert" | "dot" => input("in"),
            "combine3" => {
                let parts = ["in1", "in2", "in3"].map(|n| input(n).unwrap_or(zero.clone()));
                let [a, b, c] = &parts;
                if parts.iter().all(Term::is_plain) {
                    value([a.factor[0], b.factor[0], c.factor[0], 1.0])
                } else {
                    None
                }
            }
            "normalmap" | "gltf_normalmap" => {
                let strength = input("scale").map_or(1.0, |s| s.factor[0]);
                if kind == "gltf_normalmap" {
                    let path = self.text(node, &["file"])?;
                    let is_second = self.is_on_second(node);
                    let image = Some(Picture { path, channel: None, is_second });
                    Some(Term { factor: [strength; 4], image, ..one })
                } else {
                    input("in").map(|t| Term { factor: [strength; 4], ..t })
                }
            }
            "geomcolor" => Some(Term { is_tinted: true, ..one }),
            "geompropvalue" | "UsdPrimvarReader" => {
                let name = self.text(node, &["varname", "geomprop"]);
                let is_color = matches!(name.as_deref(), Some("displayColor" | "displayOpacity"));
                is_color.then_some(Term { is_tinted: true, ..one })
            }
            "ifgreatereq" => {
                let (cutoff, yes, no) = (input("value2"), input("in1"), input("in2"));
                let (yes, no) = (yes.unwrap_or(zero.clone()), no.unwrap_or(zero.clone()));
                let is_cut = (yes.factor[0], no.factor[0]) == (1.0, 0.0);
                let what = input("value1").filter(|_| is_cut && yes.is_plain() && no.is_plain());
                let cutoff = cutoff.filter(Term::is_plain).map(|c| c.factor[0]);
                what.map(|t| Term { cutoff: cutoff.or(Some(0.0)), ..t })
            }
            _ => None,
        };
        if result.is_none() {
            let what = if kind.is_empty() { "an input without a value" } else { kind.as_str() };
            self.lost.push(what.to_owned());
        }
        result
    }

    /// How a surface lets light through, and its opacity.
    fn surface_mode(&mut self, node: &str, kind: &str) -> (SurfaceMode, Option<Term>) {
        let name = match kind {
            "open_pbr_surface" => "geometry_opacity",
            "gltf_pbr" => "alpha",
            _ => "opacity",
        };
        let opacity = self.input(node, name, 0);
        let mut number = |name: &str| self.input(node, name, 0).map(|t| t.factor[0]);
        let cut = |v: f32| SurfaceMode::Mask { cutoff: v.clamp(0.0, 1.0) };
        let usual = match &opacity {
            Some(Term { cutoff: Some(cutoff), .. }) => cut(*cutoff),
            Some(t) if !t.is_plain() || t.factor[0] < 1.0 => SurfaceMode::Blend,
            _ => SurfaceMode::Opaque,
        };
        let surface = match kind {
            "UsdPreviewSurface" => match number("opacityThreshold") {
                Some(v) if v > 0.0 => cut(v),
                _ => usual,
            },
            "gltf_pbr" => match number("alpha_mode").map(|v| v as i32) {
                Some(1) => cut(number("alpha_cutoff").unwrap_or(0.5)),
                Some(2) => SurfaceMode::Blend,
                Some(_) => SurfaceMode::Opaque,
                None => usual,
            },
            _ => usual,
        };
        (surface, opacity)
    }

    /// Translates the surface shader `node`.
    pub fn surface(
        &mut self,
        node: &str,
        name: &str,
        images: &mut Images<'_>,
        model: &mut Model,
    ) -> usize {
        let kind = self.nodes.get(node).map_or("", |n| &n.kind).to_owned();
        // Weight, colour, metal, roughness, light weight, its colour, normal and shade, with
        // what they are when the file does not say.
        let (names, usual): ([&str; 8], [f32; 6]) = match kind.as_str() {
            "standard_surface" => (
                [
                    "base",
                    "base_color",
                    "metalness",
                    "specular_roughness",
                    "emission",
                    "emission_color",
                    "normal",
                    "",
                ],
                [1.0, 0.8, 0.0, 0.2, 0.0, 1.0],
            ),
            "open_pbr_surface" => (
                [
                    "base_weight",
                    "base_color",
                    "base_metalness",
                    "specular_roughness",
                    "emission_luminance",
                    "emission_color",
                    "geometry_normal",
                    "",
                ],
                [1.0, 0.8, 0.0, 0.3, 0.0, 1.0],
            ),
            "gltf_pbr" => (
                [
                    "",
                    "base_color",
                    "metallic",
                    "roughness",
                    "emissive_strength",
                    "emissive",
                    "normal",
                    "occlusion",
                ],
                [1.0, 1.0, 1.0, 1.0, 1.0, 0.0],
            ),
            "UsdPreviewSurface" => (
                [
                    "",
                    "diffuseColor",
                    "metallic",
                    "roughness",
                    "",
                    "emissiveColor",
                    "normal",
                    "occlusion",
                ],
                [1.0, 0.18, 0.0, 0.5, 1.0, 0.0],
            ),
            "surface_unlit" => (
                ["", "", "", "", "emission", "emission_color", "", ""],
                [1.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            ),
            _ => {
                self.lost.push(format!("the shader {kind:?}"));
                model.materials.push(Surface { name: name.into(), values: GlbMaterial::default() });
                return model.materials.len() - 1;
            }
        };
        let mut terms: Vec<Option<Term>> = Vec::with_capacity(8);
        for name in names {
            terms.push(self.input(node, name, 0));
        }
        let get = |i: usize| terms[i].clone().or_else(|| value([usual[i]; 4])).unwrap_or_default();
        let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        let color = |t: &Term| Vec3::new(t.factor[0], t.factor[1], t.factor[2]);
        let (weight, base, metal, rough, glow, glow_color) =
            (get(0), get(1), get(2), get(3), get(4), get(5));
        let mut m = GlbMaterial {
            base_color: (color(&base) * weight.factor[0]).map(unit),
            metallic: unit(metal.factor[0]),
            roughness: unit(rough.factor[0]),
            ..GlbMaterial::default()
        };
        let (surface, opacity) = self.surface_mode(node, &kind);
        m.surface = surface;
        m.opacity = opacity.as_ref().map_or(1.0, |t| unit(t.factor[0]));
        m.vertex_colors = base.is_tinted;
        if surface != SurfaceMode::Opaque
            && opacity.as_ref().is_some_and(|t| t.is_tinted) != base.is_tinted
        {
            // Both are one setting here.
            self.lost.push("colours of vertices in only one of colour and opacity".to_owned());
        }
        // OpenPBR counts candelas per square metre; its own translation takes 1000 as 1.
        let scale = if kind == "open_pbr_surface" { 0.001 } else { 1.0 };
        let glow_color_value =
            color(&glow_color).map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
        let peak = glow_color_value.max_element().max(1.0);
        let strength = (glow.factor[0] * scale * peak).max(0.0);
        m.emissive = if strength > 0.0 { glow_color_value / peak } else { Vec3::ZERO };
        m.emissive_strength = if m.emissive == Vec3::ZERO { 1.0 } else { strength };
        let mut load = |model: &mut Model, term: &Term| {
            term.image.as_ref().and_then(|i| images.load(model, &i.path))
        };
        let second = |t: &Term| t.image.as_ref().is_some_and(|i| i.is_second);
        let places = &mut m.textures.on_second;
        places.base_color = second(&base);
        places.emissive = second(&glow_color);
        places.metallic_roughness = second(if rough.image.is_some() { &rough } else { &metal });
        places.normal = terms[6].as_ref().is_some_and(second);
        places.occlusion = terms[7].as_ref().is_some_and(second);
        m.textures.base_color = load(model, &base);
        let is_apart = opacity.as_ref().is_some_and(|t| t.image.is_some())
            && base.image.is_some()
            && opacity.as_ref().is_some_and(&second) != second(&base);
        if is_apart {
            self.lost.push("opacity on other UVs than the base colour".to_owned());
        } else if base.image.is_none() {
            m.textures.on_second.base_color = opacity.as_ref().is_some_and(second);
        }
        let mask = opacity.filter(|_| !is_apart && surface != SurfaceMode::Opaque);
        let mask = mask.and_then(|t| {
            let channel = t.image.as_ref()?.channel.unwrap_or(0);
            Some((load(model, &t)?, channel))
        });
        if strength > 0.0 {
            m.textures.emissive = load(model, &glow_color);
        }
        if let Some(normal) = &terms[6] {
            m.textures.normal = load(model, normal);
            m.normal_scale = if normal.image.is_some() { normal.factor[0] } else { 1.0 };
        }
        // Scenes read shade from the red channel.
        let shade = terms[7].as_ref().filter(|t| t.image.is_some());
        m.textures.occlusion = shade.and_then(|t| {
            let image = load(model, t)?;
            let channel = t.image.as_ref().and_then(|i| i.channel).unwrap_or(0);
            grey(model, image, channel)
        });
        let number = model.materials.len();
        let maps: Vec<Option<(usize, usize)>> = [&rough, &metal]
            .map(|t| {
                let channel = t.image.as_ref().and_then(|i| i.channel).unwrap_or(0);
                Some((load(model, t)?, channel))
            })
            .to_vec();
        let (roughness, metallic) = (m.roughness, m.metallic);
        model.materials.push(Surface { name: name.to_owned(), values: m });
        model.join_opacity(number, mask);
        match (maps[0], maps[1]) {
            (Some((a, 1)), Some((b, 2))) if a == b => {
                model.materials[number].values.textures.metallic_roughness = Some(a);
            }
            (rough, metal) => {
                let mut one = |map: Option<(usize, usize)>| {
                    map.and_then(|(image, channel)| grey(model, image, channel))
                };
                let (rough, metal) = (one(rough), one(metal));
                model.join_maps(number, rough, metal);
                let values = &mut model.materials[number].values;
                (values.roughness, values.metallic) = (roughness, metallic);
            }
        }
        number
    }
}

/// The image with one channel of another in its red channel.
fn grey(model: &mut Model, image: usize, channel: usize) -> Option<usize> {
    if channel == 0 {
        return Some(image);
    }
    let from = &model.images[image];
    let name = format!("{} {}", from.name, ["red", "green", "blue", "alpha"][channel.min(3)]);
    if let Some(known) = model.images.iter().position(|i| i.name == name) {
        return Some(known);
    }
    let file = textures::channel(&from.file, channel.min(3)).ok()?;
    model.images.push(aether_dcc::glb::GlbImage { name, file });
    Some(model.images.len() - 1)
}
