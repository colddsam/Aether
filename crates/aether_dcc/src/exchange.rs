//! Conversion between graphs and the fixed set of maps that glTF materials have.

use glam::Vec3;

use aether_asset::material_graph::*;

use crate::glb::{GlbMaterial, GlbTextures};

/// Builds a graph that looks like an imported material. `image` gives the scene's ID for
/// an image of the file.
pub fn graph_from_glb(m: &GlbMaterial, image: impl Fn(usize) -> Option<ImageId>) -> MaterialGraph {
    let mut graph = MaterialGraph::default();
    let surface = NodeId(1);
    let mut row = 0.0;
    let mut add = |graph: &mut MaterialGraph, kind: NodeKind, column: f32| {
        let position = [300.0 - 260.0 * column, 80.0 + 190.0 * row];
        if column == 2.0 {
            row += 1.0;
        }
        let id = graph.next_id();
        let node = Node { position, ..Node::new(kind) };
        let applied = graph.apply(&GraphEdit::AddNode { id: Some(id), node });
        debug_assert!(applied.is_ok(), "{applied:?}");
        id
    };
    let set = |graph: &mut MaterialGraph, node, input: &str, value| {
        let input = SocketId::new(node, input);
        let edit = GraphEdit::SetValue { input, value };
        let applied = graph.apply(&edit);
        debug_assert!(applied.is_ok(), "{applied:?}");
    };
    let link = |graph: &mut MaterialGraph, from, output: &str, to, input: &str| {
        let edit =
            GraphEdit::Connect { from: SocketId::new(from, output), to: SocketId::new(to, input) };
        let applied = graph.apply(&edit);
        debug_assert!(applied.is_ok(), "{applied:?}");
    };
    let color = |c: Vec3| SocketValue::Vec3(c.to_array());
    let t = &m.textures;
    let picture = |slot: Option<usize>, color_space| {
        slot.and_then(&image)
            .map(|image| NodeKind::ImageTexture { image: Some(image), color_space })
    };

    // Nodes that several parts use are only made once.
    let second = t.on_second;
    let any_second = [
        t.base_color.is_some() && second.base_color,
        t.metallic_roughness.is_some() && second.metallic_roughness,
        t.normal.is_some() && second.normal,
        t.emissive.is_some() && second.emissive,
        t.occlusion.is_some() && second.occlusion,
    ];
    let places =
        any_second.contains(&true).then(|| add(&mut graph, NodeKind::TextureCoordinate, 3.0));
    let on_second = |graph: &mut MaterialGraph, texture, is_second: bool| {
        if let Some(places) = places.filter(|_| is_second) {
            link(graph, places, "uv_2", texture, "uv");
        }
    };
    let tint = m.vertex_colors.then(|| add(&mut graph, NodeKind::VertexColor, 2.0));

    // Colour maps are multiplied by the material's factor.
    let mut base_image = None;
    for (slot, factor, input, is_second) in [
        (t.base_color, m.base_color, "base_color", second.base_color),
        (t.emissive, m.emissive, "emissive", second.emissive),
    ] {
        // The colours of the mesh come last.
        let (mut to, mut input) = (surface, input);
        if let Some(tint) = tint.filter(|_| input == "base_color") {
            let mix = add(&mut graph, NodeKind::Mix { mode: MixMode::Multiply }, 1.0);
            set(&mut graph, mix, "factor", SocketValue::Float(1.0));
            link(&mut graph, tint, "color", mix, "b");
            link(&mut graph, mix, "color", to, input);
            (to, input) = (mix, "a");
        }
        let Some(kind) = picture(slot, ColorSpace::Srgb) else {
            set(&mut graph, to, input, color(factor));
            continue;
        };
        let texture = add(&mut graph, kind, 2.0);
        on_second(&mut graph, texture, is_second);
        if slot == t.base_color && is_second == second.base_color {
            base_image = base_image.or(Some(texture));
        }
        if factor == Vec3::ONE {
            link(&mut graph, texture, "color", to, input);
        } else {
            let mix = add(&mut graph, NodeKind::Mix { mode: MixMode::Multiply }, 1.0);
            set(&mut graph, mix, "factor", SocketValue::Float(1.0));
            set(&mut graph, mix, "b", color(factor));
            link(&mut graph, texture, "color", mix, "a");
            link(&mut graph, mix, "color", to, input);
        }
    }
    if !m.surface.is_opaque() {
        let applied = graph.apply(&GraphEdit::SetSurface { surface: m.surface });
        debug_assert!(applied.is_ok(), "{applied:?}");
        let times = NodeKind::Math { operation: MathOperation::Multiply };
        let (mut to, mut input) = (surface, "opacity");
        if let Some(tint) = tint {
            let scale = add(&mut graph, times.clone(), 1.0);
            link(&mut graph, tint, "alpha", scale, "b");
            link(&mut graph, scale, "value", to, input);
            (to, input) = (scale, "a");
        }
        match base_image {
            Some(texture) if m.opacity == 1.0 => link(&mut graph, texture, "alpha", to, input),
            Some(texture) => {
                let scale = add(&mut graph, times, 1.0);
                set(&mut graph, scale, "b", SocketValue::Float(m.opacity));
                link(&mut graph, texture, "alpha", scale, "a");
                link(&mut graph, scale, "value", to, input);
            }
            None => set(&mut graph, to, input, SocketValue::Float(m.opacity)),
        }
    }
    set(&mut graph, surface, "emissive_strength", SocketValue::Float(m.emissive_strength));
    let packed =
        picture(t.metallic_roughness, ColorSpace::Linear).map(|kind| add(&mut graph, kind, 2.0));
    if let Some(texture) = packed {
        on_second(&mut graph, texture, second.metallic_roughness);
    }
    for (channel, factor, input) in
        [("blue", m.metallic, "metallic"), ("green", m.roughness, "roughness")]
    {
        let Some(texture) = packed else {
            set(&mut graph, surface, input, SocketValue::Float(factor));
            continue;
        };
        if factor == 1.0 {
            link(&mut graph, texture, channel, surface, input);
        } else {
            let operation = MathOperation::Multiply;
            let scale = add(&mut graph, NodeKind::Math { operation }, 1.0);
            set(&mut graph, scale, "b", SocketValue::Float(factor));
            link(&mut graph, texture, channel, scale, "a");
            link(&mut graph, scale, "value", surface, input);
        }
    }
    if let Some(kind) = picture(t.normal, ColorSpace::Linear) {
        let texture = add(&mut graph, kind, 2.0);
        on_second(&mut graph, texture, second.normal);
        let map = add(&mut graph, NodeKind::NormalMap, 1.0);
        set(&mut graph, map, "strength", SocketValue::Float(m.normal_scale));
        link(&mut graph, texture, "color", map, "color");
        link(&mut graph, map, "normal", surface, "normal");
    }
    if let Some(kind) = picture(t.occlusion, ColorSpace::Linear) {
        let texture = add(&mut graph, kind, 2.0);
        on_second(&mut graph, texture, second.occlusion);
        link(&mut graph, texture, "red", surface, "ambient_occlusion");
    }
    graph
}

/// The closest material that glTF can store: constants and directly connected images.
/// `image` gives the number of an image in the file. The second value names inputs whose
/// nodes had to be left out.
pub fn graph_to_glb(
    graph: &MaterialGraph,
    mut image: impl FnMut(ImageId) -> usize,
) -> (GlbMaterial, Vec<&'static str>) {
    let mut out = GlbMaterial::default();
    let mut lost = Vec::new();
    let Some(id) = graph.output_node() else { return (out, vec!["surface"]) };
    let constant = |node: NodeId, name: &str| -> Option<[f32; 4]> {
        if graph.source(node, name).is_some() {
            return None;
        }
        let node = graph.node(node)?;
        Some(node.value(node.kind.input(name)?)?.components())
    };
    // An image, by the output that is used, and whether it lies on the second set of UVs.
    let picture = |node: NodeId, name: &str| -> Option<(ImageId, &str, bool)> {
        let source = graph.source(node, name)?;
        let NodeKind::ImageTexture { image, .. } = graph.node(source.node)?.kind else {
            return None;
        };
        // Only the mesh's own UVs can be described.
        let is_second = match graph.source(source.node, "uv") {
            None => false,
            Some(uv) => {
                let kind = &graph.node(uv.node)?.kind;
                match (kind, uv.socket.as_str()) {
                    (NodeKind::TextureCoordinate, "uv") => false,
                    (NodeKind::TextureCoordinate, "uv_2") => true,
                    _ => return None,
                }
            }
        };
        Some((image?, source.socket.as_str(), is_second))
    };
    // The node behind an input, if it multiplies `a` by all of `b`.
    let product = |node: NodeId, name: &str| -> Option<NodeId> {
        let source = graph.source(node, name)?;
        let is_full = match graph.node(source.node)?.kind {
            NodeKind::Math { operation: MathOperation::Multiply } => true,
            NodeKind::Mix { mode: MixMode::Multiply } => {
                constant(source.node, "factor").is_some_and(|f| f[0] >= 1.0)
            }
            _ => false,
        };
        is_full.then_some(source.node)
    };
    // Finds `image` or `image * constant`.
    let scaled = |node: NodeId, name: &str| -> Option<(ImageId, &str, bool, [f32; 4])> {
        if let Some((image, output, is_second)) = picture(node, name) {
            return Some((image, output, is_second, [1.0; 4]));
        }
        let product = product(node, name)?;
        let (image, output, is_second) = picture(product, "a")?;
        Some((image, output, is_second, constant(product, "b")?))
    };
    // Looks behind a multiplication with the colours of the mesh, if there is one.
    let untinted = |name: &'static str| -> (NodeId, &'static str, bool) {
        let tinted = product(id, name).filter(|&node| {
            let source = graph.source(node, "b").and_then(|s| graph.node(s.node));
            source.is_some_and(|n| n.kind == NodeKind::VertexColor)
        });
        tinted.map_or((id, name, false), |node| (node, "a", true))
    };
    let vec3 = |[x, y, z, _]: [f32; 4]| Vec3::new(x, y, z);
    let mut base_image = None;
    for name in ["base_color", "emissive"] {
        let second = &mut out.textures.on_second;
        let (factor, texture, second) = match name {
            "emissive" => (&mut out.emissive, &mut out.textures.emissive, &mut second.emissive),
            _ => (&mut out.base_color, &mut out.textures.base_color, &mut second.base_color),
        };
        let (mut node, mut input) = (id, name);
        if name == "base_color" {
            (node, input, out.vertex_colors) = untinted(name);
        }
        if let Some(value) = constant(node, input) {
            *factor = vec3(value);
        } else if let Some((picture, "color", is_second, value)) = scaled(node, input) {
            (*factor, *texture, *second) = (vec3(value), Some(image(picture)), is_second);
            if name == "base_color" {
                base_image = Some((picture, is_second));
            }
        } else {
            lost.push(name);
        }
    }
    out.surface = graph.surface();
    if !out.surface.is_opaque() {
        let (node, input, is_tinted) = untinted("opacity");
        let opacity = match (constant(node, input), scaled(node, input)) {
            (Some(value), _) if base_image.is_none() => Some(value[0]),
            // Files take the opacity from the image of the base colour.
            (_, Some((picture, "alpha", is_second, value)))
                if base_image == Some((picture, is_second)) =>
            {
                Some(value[0])
            }
            _ => None,
        };
        out.opacity = opacity.unwrap_or(1.0).clamp(0.0, 1.0);
        if opacity.is_none() || is_tinted != out.vertex_colors {
            lost.push("opacity");
        }
    }
    match constant(id, "emissive_strength") {
        Some(value) => out.emissive_strength = value[0],
        None => lost.push("emissive_strength"),
    }
    // glTF packs both into one image.
    let maps = (scaled(id, "metallic"), scaled(id, "roughness"));
    if let (Some((a, "blue", on_a, metallic)), Some((b, "green", on_b, roughness))) = maps
        && (a, on_a) == (b, on_b)
    {
        (out.metallic, out.roughness) = (metallic[0], roughness[0]);
        out.textures.metallic_roughness = Some(image(a));
        out.textures.on_second.metallic_roughness = on_a;
    } else {
        for (name, value) in [("metallic", &mut out.metallic), ("roughness", &mut out.roughness)] {
            match constant(id, name) {
                Some(constant) => *value = constant[0],
                None => lost.push(name),
            }
        }
    }
    if let Some(source) = graph.source(id, "normal") {
        let is_map = graph.node(source.node).is_some_and(|n| n.kind == NodeKind::NormalMap);
        match (picture(source.node, "color"), constant(source.node, "strength")) {
            (Some((picture, "color", is_second)), Some(strength)) if is_map => {
                out.textures.normal = Some(image(picture));
                out.textures.on_second.normal = is_second;
                out.normal_scale = strength[0];
            }
            _ => lost.push("normal"),
        }
    }
    match picture(id, "ambient_occlusion") {
        Some((picture, "red", is_second)) => {
            out.textures.occlusion = Some(image(picture));
            out.textures.on_second.occlusion = is_second;
        }
        _ if constant(id, "ambient_occlusion").is_some_and(|v| v[0] == 1.0) => {}
        _ => lost.push("ambient_occlusion"),
    }
    out.base_color = out.base_color.clamp(Vec3::ZERO, Vec3::ONE);
    out.metallic = out.metallic.clamp(0.0, 1.0);
    out.roughness = out.roughness.clamp(0.0, 1.0);
    out.emissive = out.emissive.max(Vec3::ZERO);
    out.emissive_strength = out.emissive_strength.max(0.0);
    (out, lost)
}

impl GlbTextures {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}
