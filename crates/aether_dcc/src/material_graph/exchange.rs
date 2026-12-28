//! Conversion between graphs and the fixed set of maps that glTF materials have.

use glam::Vec3;

use super::*;
use crate::glb::{GlbMaterial, GlbTextures};

impl MaterialGraph {
    /// Builds a graph that looks like an imported material. `image` gives the scene's ID for
    /// an image of the file.
    pub fn from_glb(m: &GlbMaterial, image: impl Fn(usize) -> Option<ImageId>) -> Self {
        let mut graph = Self::default();
        let surface = NodeId(1);
        let mut row = 0.0;
        let mut add = |graph: &mut Self, kind: NodeKind, column: f32| {
            let position = [300.0 - 260.0 * column, 80.0 + 190.0 * row];
            if column == 2.0 {
                row += 1.0;
            }
            let id = graph.next_id();
            graph.nodes.insert(id, Node { position, ..Node::new(kind) });
            id
        };
        let set = |graph: &mut Self, node, input: &str, value| {
            let input = SocketId::new(node, input);
            let edit = GraphEdit::SetValue { input, value };
            let applied = graph.apply(&edit);
            debug_assert!(applied.is_ok(), "{applied:?}");
        };
        let link = |graph: &mut Self, from, output: &str, to, input: &str| {
            let edit = GraphEdit::Connect {
                from: SocketId::new(from, output),
                to: SocketId::new(to, input),
            };
            let applied = graph.apply(&edit);
            debug_assert!(applied.is_ok(), "{applied:?}");
        };
        let color = |c: Vec3| SocketValue::Vec3(c.to_array());
        let t = &m.textures;
        let picture = |slot: Option<usize>, color_space| {
            slot.and_then(&image)
                .map(|image| NodeKind::ImageTexture { image: Some(image), color_space })
        };

        // Colour maps are multiplied by the material's factor.
        for (slot, factor, input) in
            [(t.base_color, m.base_color, "base_color"), (t.emissive, m.emissive, "emissive")]
        {
            let Some(kind) = picture(slot, ColorSpace::Srgb) else {
                set(&mut graph, surface, input, color(factor));
                continue;
            };
            let texture = add(&mut graph, kind, 2.0);
            if factor == Vec3::ONE {
                link(&mut graph, texture, "color", surface, input);
            } else {
                let mix = add(&mut graph, NodeKind::Mix { mode: MixMode::Multiply }, 1.0);
                set(&mut graph, mix, "factor", SocketValue::Float(1.0));
                set(&mut graph, mix, "b", color(factor));
                link(&mut graph, texture, "color", mix, "a");
                link(&mut graph, mix, "color", surface, input);
            }
        }
        set(&mut graph, surface, "emissive_strength", SocketValue::Float(m.emissive_strength));
        let packed = picture(t.metallic_roughness, ColorSpace::Linear)
            .map(|kind| add(&mut graph, kind, 2.0));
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
            let map = add(&mut graph, NodeKind::NormalMap, 1.0);
            set(&mut graph, map, "strength", SocketValue::Float(m.normal_scale));
            link(&mut graph, texture, "color", map, "color");
            link(&mut graph, map, "normal", surface, "normal");
        }
        if let Some(kind) = picture(t.occlusion, ColorSpace::Linear) {
            let texture = add(&mut graph, kind, 2.0);
            link(&mut graph, texture, "red", surface, "ambient_occlusion");
        }
        graph
    }

    /// The closest material that glTF can store: constants and directly connected images.
    /// `image` gives the number of an image in the file. The second value names inputs whose
    /// nodes had to be left out.
    pub fn to_glb(
        &self,
        mut image: impl FnMut(ImageId) -> usize,
    ) -> (GlbMaterial, Vec<&'static str>) {
        let mut out = GlbMaterial::default();
        let mut lost = Vec::new();
        let Some(id) = self.output_node() else { return (out, vec!["surface"]) };
        let constant = |node: NodeId, name: &str| -> Option<[f32; 4]> {
            if self.source(node, name).is_some() {
                return None;
            }
            let node = self.node(node)?;
            Some(node.value(node.kind.input(name)?)?.components())
        };
        // An image, by the output that is used.
        let picture = |node: NodeId, name: &str| -> Option<(ImageId, &str)> {
            let source = self.source(node, name)?;
            let NodeKind::ImageTexture { image, .. } = self.node(source.node)?.kind else {
                return None;
            };
            // Only the mesh's own UVs can be described.
            if self.source(source.node, "uv").is_some() {
                return None;
            }
            Some((image?, source.socket.as_str()))
        };
        // Finds `image` or `image * constant`.
        let scaled = |name: &str| -> Option<(ImageId, &str, [f32; 4])> {
            if let Some((image, output)) = picture(id, name) {
                return Some((image, output, [1.0; 4]));
            }
            let source = self.source(id, name)?;
            let full = matches!(
                self.node(source.node)?.kind,
                NodeKind::Math { operation: MathOperation::Multiply }
            ) || matches!(
                self.node(source.node)?.kind,
                NodeKind::Mix { mode: MixMode::Multiply }
            ) && constant(source.node, "factor").is_some_and(|f| f[0] >= 1.0);
            let (image, output) = picture(source.node, "a").filter(|_| full)?;
            Some((image, output, constant(source.node, "b")?))
        };
        let vec3 = |[x, y, z, _]: [f32; 4]| Vec3::new(x, y, z);
        for name in ["base_color", "emissive"] {
            let (factor, texture) = match name {
                "emissive" => (&mut out.emissive, &mut out.textures.emissive),
                _ => (&mut out.base_color, &mut out.textures.base_color),
            };
            if let Some(value) = constant(id, name) {
                *factor = vec3(value);
            } else if let Some((picture, "color", value)) = scaled(name) {
                (*factor, *texture) = (vec3(value), Some(image(picture)));
            } else {
                lost.push(name);
            }
        }
        match constant(id, "emissive_strength") {
            Some(value) => out.emissive_strength = value[0],
            None => lost.push("emissive_strength"),
        }
        // glTF packs both into one image.
        let maps = (scaled("metallic"), scaled("roughness"));
        if let (Some((a, "blue", metallic)), Some((b, "green", roughness))) = maps
            && a == b
        {
            (out.metallic, out.roughness) = (metallic[0], roughness[0]);
            out.textures.metallic_roughness = Some(image(a));
        } else {
            for (name, value) in
                [("metallic", &mut out.metallic), ("roughness", &mut out.roughness)]
            {
                match constant(id, name) {
                    Some(constant) => *value = constant[0],
                    None => lost.push(name),
                }
            }
        }
        if let Some(source) = self.source(id, "normal") {
            let is_map = self.node(source.node).is_some_and(|n| n.kind == NodeKind::NormalMap);
            match (picture(source.node, "color"), constant(source.node, "strength")) {
                (Some((picture, "color")), Some(strength)) if is_map => {
                    out.textures.normal = Some(image(picture));
                    out.normal_scale = strength[0];
                }
                _ => lost.push("normal"),
            }
        }
        match picture(id, "ambient_occlusion") {
            Some((picture, "red")) => out.textures.occlusion = Some(image(picture)),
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
}

impl GlbTextures {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}
