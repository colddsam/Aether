//! MaterialX documents. Read are the surfaces OpenPBR, Standard Surface, glTF PBR, USD Preview
//! Surface and unlit ones; written is OpenPBR.
//!
//! <https://github.com/AcademySoftwareFoundation/MaterialX/tree/main/documents/Specification>

use std::fmt::Write;
use std::sync::Arc;

use aether_asset::SurfaceMode;
use aether_core::{MeshSource, Primitive};
use aether_dcc::glb::GlbMaterial;
use roxmltree::{Document, Node as Xml};

use crate::model::{Mesh, Node, Surface};
use crate::obj::ImageFiles;
use crate::shading::{Input, Network, SURFACES, ShaderNode};
use crate::text::{Names, decode, plain};
use crate::{Error, Images, Model, Source};

/// Reads all materials of a document into the model, and gives their names.
pub(crate) fn read_into(
    text: &str,
    folder: &str,
    images: &mut Images<'_>,
    model: &mut Model,
) -> Result<Vec<(String, usize)>, Error> {
    let document = Document::parse(text).map_err(Error::damaged)?;
    let root = document.root_element();
    if root.tag_name().name() != "materialx" {
        return Err(Error::damaged("it is not a MaterialX document"));
    }
    let mut network = Network::default();
    let prefix = root.attribute("fileprefix").unwrap_or("");
    let prefix = if folder.is_empty() { prefix.to_owned() } else { format!("{folder}/{prefix}") };
    collect(root, "", &prefix, &mut network);
    network.uv_sets = (1..8).map(|set| (format!("st{set}"), set)).collect();
    let mut out = Vec::new();
    let elements = || root.children().filter(Xml::is_element);
    let mut found: Vec<(&str, &str)> = Vec::new();
    for material in elements().filter(|e| e.tag_name().name() == "surfacematerial") {
        let name = material.attribute("name").unwrap_or("Material");
        let shader = material
            .children()
            .find(|i| i.attribute("name") == Some("surfaceshader"))
            .and_then(|i| i.attribute("nodename"));
        match shader {
            Some(shader) => found.push((shader, name)),
            None => model.warnings.push(format!("the material {name} has no surface")),
        }
    }
    if found.is_empty() {
        // Some documents only have shaders.
        let shaders = elements().filter(|e| SURFACES.contains(&e.tag_name().name()));
        found.extend(shaders.filter_map(|e| e.attribute("name")).map(|n| (n, n)));
    }
    for (shader, name) in found {
        out.push((name.to_owned(), network.surface(shader, name, images, model)));
    }
    warn_lost(&mut network, model);
    if out.is_empty() { Err(Error::damaged("it has no materials")) } else { Ok(out) }
}

pub(crate) fn warn_lost(network: &mut Network, model: &mut Model) {
    network.lost.sort();
    network.lost.dedup();
    if !network.lost.is_empty() {
        model.warnings.push(format!(
            "parts of materials cannot be translated, so usual values were used: {}",
            network.lost.join(", ")
        ));
    }
    network.lost.clear();
}

/// Puts the nodes of a group into the network. Names of groups come first, with a `/`.
fn collect(group: Xml<'_, '_>, path: &str, prefix: &str, network: &mut Network) {
    let full = |name: &str| {
        if path.is_empty() { name.to_owned() } else { format!("{path}/{name}") }
    };
    for e in group.children().filter(Xml::is_element) {
        let Some(name) = e.attribute("name") else { continue };
        let kind = e.tag_name().name();
        if matches!(kind, "input" | "nodedef" | "implementation" | "look" | "surfacematerial") {
            continue;
        }
        let link = |i: Xml<'_, '_>| {
            let output = i.attribute("output").unwrap_or("out").to_owned();
            // A group is named with the output that is meant.
            if let Some(graph) = i.attribute("nodegraph") {
                return Some(Input::Link(graph.to_owned(), output));
            }
            if let Some(input) = i.attribute("interfacename") {
                return Some(Input::Link(path.to_owned(), input.to_owned()));
            }
            i.attribute("nodename").map(|n| Input::Link(full(n), output))
        };
        if kind == "output" {
            if let (Some(link), Some(group)) = (link(e), network.nodes.get_mut(path)) {
                group.inputs.insert(name.to_owned(), link);
            }
            continue;
        }
        let mut node = ShaderNode {
            kind: if kind == "nodegraph" { String::new() } else { kind.to_owned() },
            ..ShaderNode::default()
        };
        for i in e.children().filter(|i| i.is_element() && i.tag_name().name() == "input") {
            let Some(input) = i.attribute("name") else { continue };
            let Some(value) = link(i).or_else(|| value_of(i, prefix)) else { continue };
            node.inputs.insert(input.to_owned(), value);
        }
        network.nodes.insert(full(name), node);
        if kind == "nodegraph" {
            collect(e, &full(name), prefix, network);
        }
    }
}

fn value_of(input: Xml<'_, '_>, prefix: &str) -> Option<Input> {
    let text = input.attribute("value")?;
    let ty = input.attribute("type")?;
    if matches!(ty, "filename" | "string") {
        let prefix =
            if ty == "filename" { input.attribute("fileprefix").unwrap_or(prefix) } else { "" };
        return Some(Input::Text(format!("{prefix}{text}")));
    }
    let numbers: Vec<f32> = text.split(',').map_while(|v| v.trim().parse().ok()).collect();
    let mut value = match *numbers.as_slice() {
        [v] => [v; 4],
        [x, y] => [x, y, 0.0, 1.0],
        [x, y, z] => [x, y, z, 1.0],
        [x, y, z, w, ..] => [x, y, z, w],
        [] => return None,
    };
    if input.attribute("colorspace") == Some("srgb_texture") && ty.starts_with("color") {
        value[..3].iter_mut().for_each(|v| *v = crate::textures::decode_srgb(*v));
    }
    Some(Input::Value(value))
}

/// Shows each material on a ball.
pub(crate) fn read(source: &Source<'_>) -> Result<Model, Error> {
    let mut model = Model::default();
    let mut images = Images::new(source);
    let all = read_into(&decode(source.data), "", &mut images, &mut model)?;
    let ball = ball();
    for (i, (name, material)) in all.into_iter().enumerate() {
        let mut node = Node::new(name, None);
        node.pose.translation.x = i as f32 * 1.25;
        node.mesh = Some(ball.clone());
        node.materials = vec![Some(material)];
        model.nodes.push(node);
    }
    Ok(model)
}

fn ball() -> Arc<Mesh> {
    Arc::new(crate::model::polygons(&MeshSource::Primitive(Primitive::Sphere)))
}

pub(crate) fn write_files(model: &Model, stem: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    if model.materials.is_empty() {
        return Err(Error::unsupported("there are no materials to export"));
    }
    let mut images = ImageFiles::new(model, stem);
    let mut names = Names::default();
    let named: Vec<(String, &Surface)> =
        model.materials.iter().map(|m| (names.free(identifier(&m.name)), m)).collect();
    let all: Vec<(&str, &Surface)> = named.iter().map(|(n, m)| (n.as_str(), *m)).collect();
    let out = write(&all, &mut images);
    let mut files = vec![(format!("{stem}.mtlx"), out.into_bytes())];
    files.extend(images.files);
    Ok(files)
}

/// Writes materials as OpenPBR.
pub(crate) fn write(materials: &[(&str, &Surface)], images: &mut ImageFiles<'_>) -> String {
    let mut out =
        "<?xml version=\"1.0\"?>\n<materialx version=\"1.39\" colorspace=\"lin_rec709\">\n"
            .to_owned();
    // Writing to a string cannot fail.
    for (name, surface) in materials {
        let m = &surface.values;
        let t = &m.textures;
        let mut graph = String::new();
        let mut inputs = String::new();
        let on = t.on_second;
        let alpha = t.base_color.filter(|_| !m.surface.is_opaque());
        let second = [
            on.base_color && t.base_color.is_some(),
            on.metallic_roughness && t.metallic_roughness.is_some(),
            on.emissive && t.emissive.is_some(),
            on.normal && t.normal.is_some(),
        ];
        if second.contains(&true) {
            graph.push_str(
                "    <texcoord name=\"second_places\" type=\"vector2\">\n      <input \
                 name=\"index\" type=\"integer\" value=\"1\" />\n    </texcoord>\n",
            );
        }
        let places = |is_second: bool| match is_second {
            true => {
                "\n      <input name=\"texcoord\" type=\"vector2\" nodename=\"second_places\" />"
            }
            false => "",
        };
        if m.vertex_colors {
            graph.push_str("    <geomcolor name=\"mesh_color\" type=\"color4\" />\n");
            graph.push_str(
                "    <convert name=\"mesh_rgb\" type=\"color3\">\n      <input name=\"in\" \
                 type=\"color4\" nodename=\"mesh_color\" />\n    </convert>\n",
            );
        }
        let e = m.emissive;
        for (input, ty, factor, image, channel, is_second) in [
            ("base_color", "color3", m.base_color.to_array(), t.base_color, None, on.base_color),
            (
                "base_metalness",
                "float",
                [m.metallic; 3],
                t.metallic_roughness,
                Some(2),
                on.metallic_roughness,
            ),
            (
                "specular_roughness",
                "float",
                [m.roughness; 3],
                t.metallic_roughness,
                Some(1),
                on.metallic_roughness,
            ),
            ("emission_color", "color3", e.to_array(), t.emissive, None, on.emissive),
        ] {
            let value = if ty == "float" {
                factor[0].to_string()
            } else {
                format!("{}, {}, {}", factor[0], factor[1], factor[2])
            };
            let is_tinted = m.vertex_colors && input == "base_color";
            let Some(file) = image.and_then(|i| images.add(i, None)) else {
                if is_tinted {
                    let _ = write!(
                        graph,
                        "    <multiply name=\"base_color_scaled\" type=\"color3\">\n      <input \
                         name=\"in1\" type=\"color3\" nodename=\"mesh_rgb\" />\n      <input \
                         name=\"in2\" type=\"color3\" value=\"{value}\" />\n    </multiply>\n    \
                         <output name=\"base_color_out\" type=\"color3\" \
                         nodename=\"base_color_scaled\" />\n"
                    );
                    let _ = writeln!(
                        inputs,
                        "    <input name=\"base_color\" type=\"color3\" \
                         nodegraph=\"{name}_graph\" output=\"base_color_out\" />"
                    );
                    continue;
                }
                let _ = writeln!(
                    inputs,
                    "    <input name=\"{input}\" type=\"{ty}\" value=\"{value}\" />"
                );
                continue;
            };
            let file = escape(&file);
            let (kind, space) = if channel.is_some() {
                ("vector3", "")
            } else {
                ("color3", " colorspace=\"srgb_texture\"")
            };
            let _ = write!(
                graph,
                "    <image name=\"{input}_image\" type=\"{kind}\">\n      <input name=\"file\" \
                 type=\"filename\" value=\"{file}\"{space} />{}\n    </image>\n",
                places(is_second)
            );
            let mut last = format!("{input}_image");
            if let Some(channel) = channel {
                let _ = write!(
                    graph,
                    "    <extract name=\"{input}_channel\" type=\"float\">\n      <input name=\"in\" \
                     type=\"vector3\" nodename=\"{last}\" />\n      <input name=\"index\" \
                     type=\"integer\" value=\"{channel}\" />\n    </extract>\n"
                );
                last = format!("{input}_channel");
            }
            if is_tinted {
                let _ = write!(
                    graph,
                    "    <multiply name=\"base_color_tinted\" type=\"color3\">\n      <input \
                     name=\"in1\" type=\"color3\" nodename=\"{last}\" />\n      <input \
                     name=\"in2\" type=\"color3\" nodename=\"mesh_rgb\" />\n    </multiply>\n"
                );
                last = "base_color_tinted".to_owned();
            }
            let _ = write!(
                graph,
                "    <multiply name=\"{input}_scaled\" type=\"{ty}\">\n      <input name=\"in1\" \
                 type=\"{ty}\" nodename=\"{last}\" />\n      <input name=\"in2\" type=\"{ty}\" \
                 value=\"{value}\" />\n    </multiply>\n    <output name=\"{input}_out\" type=\"{ty}\" \
                 nodename=\"{input}_scaled\" />\n"
            );
            let _ = writeln!(
                inputs,
                "    <input name=\"{input}\" type=\"{ty}\" nodegraph=\"{name}_graph\" \
                 output=\"{input}_out\" />"
            );
        }
        if e != glam::Vec3::ZERO {
            let _ = writeln!(
                inputs,
                "    <input name=\"emission_luminance\" type=\"float\" value=\"{}\" />",
                m.emissive_strength * 1000.0
            );
        }
        if let Some(file) = t.normal.and_then(|i| images.add(i, None)) {
            let _ = write!(
                graph,
                "    <image name=\"normal_image\" type=\"vector3\">\n      <input name=\"file\" \
                 type=\"filename\" value=\"{}\" />{}\n    </image>\n    <normalmap name=\"normal_map\" \
                 type=\"vector3\">\n      <input name=\"in\" type=\"vector3\" \
                 nodename=\"normal_image\" />\n      <input name=\"scale\" type=\"float\" \
                 value=\"{}\" />\n    </normalmap>\n    <output name=\"normal_out\" type=\"vector3\" \
                 nodename=\"normal_map\" />\n",
                escape(&file),
                places(on.normal),
                m.normal_scale
            );
            let _ = writeln!(
                inputs,
                "    <input name=\"geometry_normal\" type=\"vector3\" nodegraph=\"{name}_graph\" \
                 output=\"normal_out\" />"
            );
        }
        if !m.surface.is_opaque() {
            opacity(&mut graph, &mut inputs, name, m, |graph| {
                let file = escape(&images.add(alpha?, None)?);
                let _ = write!(
                    graph,
                    "    <image name=\"opacity_image\" type=\"color4\">\n      <input \
                     name=\"file\" type=\"filename\" value=\"{file}\" \
                     colorspace=\"srgb_texture\" />{}\n    </image>\n",
                    places(on.base_color)
                );
                Some("opacity_image")
            });
        }
        if !graph.is_empty() {
            let _ = write!(out, "  <nodegraph name=\"{name}_graph\">\n{graph}  </nodegraph>\n");
        }
        let _ = write!(
            out,
            "  <open_pbr_surface name=\"{name}_shader\" type=\"surfaceshader\">\n{inputs}  \
             </open_pbr_surface>\n  <surfacematerial name=\"{name}\" type=\"material\">\n    <input \
             name=\"surfaceshader\" type=\"surfaceshader\" nodename=\"{name}_shader\" />\n  \
             </surfacematerial>\n"
        );
    }
    out.push_str("</materialx>\n");
    out
}

/// Writes the opacity of a surface: its number, times the alpha of an image and of the mesh, and
/// perhaps cut off. `image` writes the node of the image and gives its name.
fn opacity(
    graph: &mut String,
    inputs: &mut String,
    name: &str,
    m: &GlbMaterial,
    image: impl FnOnce(&mut String) -> Option<&'static str>,
) {
    let factors = [image(graph), m.vertex_colors.then_some("mesh_color")];
    // A graph without nodes that read something would not be worth it.
    let mut last: Option<String> = None;
    for (i, node) in factors.into_iter().flatten().enumerate() {
        let _ = write!(
            graph,
            "    <extract name=\"alpha_{i}\" type=\"float\">\n      <input name=\"in\" \
             type=\"color4\" nodename=\"{node}\" />\n      <input name=\"index\" type=\"integer\" \
             value=\"3\" />\n    </extract>\n"
        );
        let with = match last {
            Some(last) => format!("nodename=\"{last}\""),
            None => format!("value=\"{}\"", m.opacity),
        };
        let _ = write!(
            graph,
            "    <multiply name=\"opacity_{i}\" type=\"float\">\n      <input name=\"in1\" \
             type=\"float\" nodename=\"alpha_{i}\" />\n      <input name=\"in2\" type=\"float\" \
             {with} />\n    </multiply>\n"
        );
        last = Some(format!("opacity_{i}"));
    }
    if let SurfaceMode::Mask { cutoff } = m.surface {
        let what = match last {
            Some(last) => format!("nodename=\"{last}\""),
            None => format!("value=\"{}\"", m.opacity),
        };
        let _ = write!(
            graph,
            "    <ifgreatereq name=\"opacity_cut\" type=\"float\">\n      <input name=\"value1\" \
             type=\"float\" {what} />\n      <input name=\"value2\" type=\"float\" \
             value=\"{cutoff}\" />\n      <input name=\"in1\" type=\"float\" value=\"1\" />\n      \
             <input name=\"in2\" type=\"float\" value=\"0\" />\n    </ifgreatereq>\n"
        );
        last = Some("opacity_cut".to_owned());
    }
    let Some(last) = last else {
        let _ = writeln!(
            inputs,
            "    <input name=\"geometry_opacity\" type=\"float\" value=\"{}\" />",
            m.opacity
        );
        return;
    };
    let _ =
        writeln!(graph, "    <output name=\"opacity_out\" type=\"float\" nodename=\"{last}\" />");
    let _ = writeln!(
        inputs,
        "    <input name=\"geometry_opacity\" type=\"float\" nodegraph=\"{name}_graph\" \
         output=\"opacity_out\" />"
    );
}

/// A name of ASCII letters, digits and `_`, which does not begin with a digit.
pub(crate) fn identifier(name: &str) -> String {
    let name = plain(name).replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    if name.starts_with(|c: char| c.is_ascii_digit()) { format!("_{name}") } else { name }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
}

/// The images that a document names.
pub(crate) fn files_of(text: &str) -> Vec<String> {
    let Ok(document) = Document::parse(text) else { return Vec::new() };
    let prefix = document.root_element().attribute("fileprefix").unwrap_or("");
    let files = document.descendants().filter(|e| e.attribute("type") == Some("filename"));
    files
        .filter_map(|e| {
            let prefix = e.attribute("fileprefix").unwrap_or(prefix);
            Some(format!("{prefix}{}", e.attribute("value")?))
        })
        .collect()
}

/// Writes a document as a layer, the way OpenUSD's own plugin shows it: materials are below
/// `/MaterialX/Materials`. Each has a copy of all nodes, since references take nothing else.
pub(crate) fn to_usda(text: &str) -> Result<String, Error> {
    let document = Document::parse(text).map_err(Error::damaged)?;
    let root = document.root_element();
    let prefix = root.attribute("fileprefix").unwrap_or("");
    let mut out = "#usda 1.0\n(\n    defaultPrim = \"MaterialX\"\n)\n\ndef \"MaterialX\"\n{\ndef \
                   Scope \"Materials\"\n{\n"
        .to_owned();
    for material in root.children().filter(|e| e.tag_name().name() == "surfacematerial") {
        let Some(name) = material.attribute("name").map(identifier) else { continue };
        let path = format!("/MaterialX/Materials/{name}");
        let _ = writeln!(out, "def Material \"{name}\"\n{{");
        let shader = material
            .children()
            .find(|i| i.attribute("name") == Some("surfaceshader"))
            .and_then(|i| i.attribute("nodename"));
        if let Some(shader) = shader.map(identifier) {
            let _ =
                writeln!(out, "token outputs:mtlx:surface.connect = <{path}/{shader}.outputs:out>");
        }
        write_nodes(root, &path, &path, prefix, &mut out);
        out.push_str("}\n");
    }
    out.push_str("}\n}\n");
    Ok(out)
}

pub(crate) fn write_nodes(
    group: Xml<'_, '_>,
    path: &str,
    top: &str,
    prefix: &str,
    out: &mut String,
) {
    for e in group.children().filter(Xml::is_element) {
        let kind = e.tag_name().name();
        let Some(name) = e.attribute("name").map(identifier) else { continue };
        if matches!(kind, "nodedef" | "implementation" | "look" | "surfacematerial") {
            continue;
        }
        let link = |i: Xml<'_, '_>| {
            let output = identifier(i.attribute("output").unwrap_or("out"));
            if let Some(graph) = i.attribute("nodegraph") {
                return Some(format!("{top}/{}.outputs:{output}", identifier(graph)));
            }
            if let Some(input) = i.attribute("interfacename") {
                return Some(format!("{path}.inputs:{}", identifier(input)));
            }
            Some(format!("{path}/{}.outputs:{output}", identifier(i.attribute("nodename")?)))
        };
        if matches!(kind, "input" | "output") {
            // Inputs and outputs of the group itself.
            if path == top {
                continue;
            }
            let ty = layer_type(e.attribute("type").unwrap_or("float"));
            if let Some(link) = link(e) {
                let _ = writeln!(out, "{ty} {kind}s:{name}.connect = <{link}>");
            } else if let Some(value) = value_text(e, prefix) {
                let _ = writeln!(out, "{ty} {kind}s:{name} = {value}");
            }
            continue;
        }
        if kind == "nodegraph" {
            let _ = writeln!(out, "def NodeGraph \"{name}\"\n{{");
            write_nodes(e, &format!("{path}/{name}"), top, prefix, out);
            out.push_str("}\n");
            continue;
        }
        let ty = e.attribute("type").unwrap_or("float");
        let inputs = || e.children().filter(|i| i.is_element() && i.tag_name().name() == "input");
        let type_of = |name: &str| {
            let input = inputs().find(|i| i.attribute("name") == Some(name));
            input.and_then(|i| i.attribute("type"))
        };
        // Definitions are mostly called after what comes out, but some after what goes in.
        let both;
        let of = match kind {
            "extract" | "separate2" | "separate3" | "separate4" => type_of("in").unwrap_or(ty),
            "convert" => {
                both = format!("{}_{ty}", type_of("in").unwrap_or(ty));
                &both
            }
            "normalmap" => type_of("scale").unwrap_or("float"),
            _ => ty,
        };
        let _ = writeln!(
            out,
            "def Shader \"{name}\"\n{{\nuniform token info:id = \"ND_{}_{}\"\n{} outputs:out",
            identifier(kind),
            identifier(of),
            layer_type(ty)
        );
        for i in inputs() {
            let Some(input) = i.attribute("name").map(identifier) else { continue };
            let ty = layer_type(i.attribute("type").unwrap_or("float"));
            if let Some(link) = link(i) {
                let _ = writeln!(out, "{ty} inputs:{input}.connect = <{link}>");
            } else if let Some(value) = value_text(i, prefix) {
                let _ = writeln!(out, "{ty} inputs:{input} = {value}");
            }
        }
        out.push_str("}\n");
    }
}

/// The type of an attribute for a type of MaterialX.
fn layer_type(ty: &str) -> &'static str {
    match ty {
        "color3" => "color3f",
        "color4" => "color4f",
        "vector2" => "float2",
        "vector3" => "float3",
        "vector4" => "float4",
        "integer" => "int",
        "boolean" => "bool",
        "string" => "string",
        "filename" => "asset",
        "surfaceshader" | "displacementshader" | "volumeshader" | "material" => "token",
        _ => "float",
    }
}

/// The value of an input as text of a layer.
fn value_text(input: Xml<'_, '_>, prefix: &str) -> Option<String> {
    let ty = input.attribute("type")?;
    if ty == "boolean" {
        return Some(input.attribute("value")?.trim().eq_ignore_ascii_case("true").to_string());
    }
    match value_of(input, prefix)? {
        Input::Text(text) if ty == "filename" => {
            Some(format!("@{}@", text.replace(['@', '\n', '\r'], "")))
        }
        Input::Text(text) => Some(crate::usd::quoted(&text)),
        Input::Value([x, y, z, w]) if [x, y, z, w].iter().all(|v| v.is_finite()) => {
            Some(match layer_type(ty) {
                "color3f" | "float3" => format!("({x}, {y}, {z})"),
                "color4f" | "float4" => format!("({x}, {y}, {z}, {w})"),
                "float2" => format!("({x}, {y})"),
                "int" => (x as i64).to_string(),
                "float" => x.to_string(),
                _ => return None,
            })
        }
        Input::Value(_) | Input::Link(..) => None,
    }
}
