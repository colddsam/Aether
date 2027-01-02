//! glTF 2.0 binary (`.glb`) import and export of meshes, hierarchy, PBR values and images, and
//! import of skins and animations. Lights and cameras come and go as well.

use std::collections::HashMap;
use std::f32::consts::FRAC_PI_2;

use glam::{Quat, Vec2, Vec3, Vec4};
use serde_json::{Value, json};
use thiserror::Error;

use crate::corners::{Corner, CornerLayers, MAX_UV_SETS};
use crate::glb_motion::{Lamp, Motion, POINTER};
use crate::glb_rig::{Numbers, Pointers, Skeleton, Visited, WeldKey, pose_of, weld_key};
use crate::mesh::*;
use aether_asset::rig::{BonePose, PointWeights, Rig, Shift, Ties};
use aether_asset::{ImageFile, SurfaceMode};

#[derive(Debug, Error)]
pub enum GlbError {
    #[error("this is not a readable glTF file: {0}")]
    Read(#[from] gltf::Error),
    #[error("could not write the file: {0}")]
    Write(#[from] serde_json::Error),
    #[error("{0}")]
    Unsupported(&'static str),
    #[error(transparent)]
    Topology(#[from] TopologyError),
}

/// Images of a material, as indices into [`GlbFile::images`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlbTextures {
    pub base_color: Option<usize>,
    /// Roughness in the green channel, metallic in the blue one.
    pub metallic_roughness: Option<usize>,
    pub normal: Option<usize>,
    pub emissive: Option<usize>,
    /// In the red channel.
    pub occlusion: Option<usize>,
    /// Which of them lie on the second set of UVs.
    pub on_second: SecondUvs,
}

/// Images of a material that use the second set of UVs of the mesh instead of the first.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SecondUvs {
    pub base_color: bool,
    pub metallic_roughness: bool,
    pub normal: bool,
    pub emissive: bool,
    pub occlusion: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlbImage {
    pub name: String,
    pub file: ImageFile,
}

/// The content of a file.
#[derive(Clone, Debug)]
pub struct GlbFile<M> {
    /// Parents come before their children.
    pub nodes: Vec<GlbNode<M>>,
    pub images: Vec<GlbImage>,
    /// Bones, shapes and clips, if anything moves. Not written: see [`export_animated`].
    pub rig: Option<Rig>,
    /// What was changed on the way in.
    pub warnings: Vec<String>,
}

/// A light that shines along -Z, in the units of Aether: watts per square metre from far away,
/// and watts per steradian from a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlbLight {
    /// Each 0 to 1.
    pub color: Vec3,
    pub intensity: f32,
    pub kind: GlbLightKind,
    /// glTF says nothing about shadows, so files hold this and the radius just for Aether.
    pub casts_shadow: bool,
    /// Size of a point or spot light in metres.
    pub radius: f32,
}

/// Lights that are not directional end at their range, and all but points shine along -Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GlbLightKind {
    Directional,
    Point {
        range: f32,
    },
    Spot {
        range: f32,
        /// The whole cone, 1 to 180.
        angle_degrees: f32,
        /// How much of the cone its soft edge takes, 0 to 1.
        blend: f32,
    },
    /// glTF has none, so files hold a spot that shines to all of one side, and this next to it for
    /// Aether.
    Area {
        range: f32,
        width: f32,
        height: f32,
        round: bool,
    },
}

/// A camera that looks along -Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlbCamera {
    pub fov_y_degrees: f32,
    pub near: f32,
    pub far: Option<f32>,
    /// Metres from the bottom to the top of an orthographic view. Those need `far`.
    pub ortho_height: Option<f32>,
}

impl GlbCamera {
    fn json(&self, name: &str) -> Value {
        let mut out = match self.ortho_height {
            Some(height) => {
                let (x, y) = (height * 0.5 * 16.0 / 9.0, height * 0.5);
                json!({"type": "orthographic",
                    "orthographic": {"xmag": x, "ymag": y, "znear": self.near, "zfar": self.far}})
            }
            None => json!({"type": "perspective",
                "perspective": {"yfov": self.fov_y_degrees.to_radians(), "znear": self.near}}),
        };
        if let (None, Some(far)) = (self.ortho_height, self.far) {
            out["perspective"]["zfar"] = json!(far);
        }
        out["name"] = json!(name);
        out
    }
}

/// glTF measures light as the eye sees it. This many lumens are one watt, also in Blender.
pub(crate) const LUMENS_PER_WATT: f32 = 683.0;
/// Lights without a range end where they are this weak, as in Blender.
const FAINT: f32 = 0.01;

/// How far a point light reaches if nobody says so.
pub fn light_reach(intensity: f32) -> f32 {
    (intensity / FAINT).sqrt().clamp(1.0, 1000.0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlbMaterial {
    pub base_color: Vec3,
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: Vec3,
    pub emissive_strength: f32,
    pub normal_scale: f32,
    pub textures: GlbTextures,
    /// Multiplied with the alpha of the base colour image. Counts unless `surface` is opaque.
    pub opacity: f32,
    pub surface: SurfaceMode,
    /// The colours of the mesh are multiplied with base colour and opacity.
    pub vertex_colors: bool,
}

impl Default for GlbMaterial {
    fn default() -> Self {
        Self {
            base_color: Vec3::splat(0.8),
            metallic: 0.0,
            roughness: 0.5,
            emissive: Vec3::ZERO,
            emissive_strength: 1.0,
            normal_scale: 1.0,
            textures: GlbTextures::default(),
            opacity: 1.0,
            surface: SurfaceMode::Opaque,
            vertex_colors: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GlbNode<M> {
    pub name: String,
    /// Index of an earlier node.
    pub parent: Option<usize>,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub mesh: Option<(M, GlbMaterial)>,
    /// Index into [`Rig::skins`] or [`Motion::skins`], if bones or shapes move the mesh.
    pub skin: Option<u32>,
    pub light: Option<GlbLight>,
    pub camera: Option<GlbCamera>,
    /// The bone that the node hangs on. Its place is relative to that. Only read: bones that are
    /// written are nodes themselves.
    pub bone: Option<u16>,
}

impl<M> GlbNode<M> {
    /// A node without content.
    pub fn at(name: String, parent: Option<usize>, pose: BonePose) -> Self {
        let BonePose { translation, rotation, scale } = pose;
        Self {
            name,
            parent,
            translation,
            rotation,
            scale,
            mesh: None,
            skin: None,
            light: None,
            camera: None,
            bone: None,
        }
    }
}

/// Borrowed triangles to export.
#[derive(Clone, Copy, Debug)]
pub struct Triangles<'a> {
    pub positions: &'a [Vec3],
    pub normals: &'a [Vec3],
    pub uvs: &'a [Vec2],
    /// Further sets of UVs.
    pub more_uvs: &'a [Vec<Vec2>],
    /// Linear RGB and alpha, or empty.
    pub colors: &'a [Vec4],
    pub indices: &'a [u32],
}

/// Collects the binary buffer and the JSON objects that point into it.
#[derive(Default)]
pub(crate) struct Writer {
    pub bin: Vec<u8>,
    pub views: Vec<Value>,
    pub accessors: Vec<Value>,
}

pub(crate) const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;
pub(crate) const FLOAT: u32 = 5126;
pub(crate) const UNSIGNED_INT: u32 = 5125;

impl Writer {
    fn accessor<const N: usize>(
        &mut self,
        items: impl Iterator<Item = [u8; N]>,
        mut description: Value,
        target: u32,
    ) -> usize {
        let (view, count) = self.view(items, Some(target));
        description["bufferView"] = json!(view);
        description["count"] = json!(count);
        self.accessors.push(description);
        self.accessors.len() - 1
    }

    /// Stores items and returns the number of their view, and how many there are. Only what
    /// goes to the graphics card has a target.
    pub fn view<const N: usize>(
        &mut self,
        items: impl Iterator<Item = [u8; N]>,
        target: Option<u32>,
    ) -> (usize, usize) {
        let start = self.bin.len();
        let mut count = 0;
        for item in items {
            self.bin.extend(item);
            count += 1;
        }
        let mut view = json!({
            "buffer": 0, "byteOffset": start, "byteLength": self.bin.len() - start,
        });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.views.push(view);
        (self.views.len() - 1, count)
    }
}

pub(crate) fn bytes<const F: usize, const B: usize>(v: [f32; F]) -> [u8; B] {
    let mut out = [0; B];
    for (chunk, x) in out.chunks_mut(4).zip(v) {
        chunk.copy_from_slice(&x.to_le_bytes());
    }
    out
}

/// Writes a `.glb` file in which nothing moves.
pub fn export(file: &GlbFile<Triangles<'_>>) -> Result<Vec<u8>, GlbError> {
    export_animated(file, &Motion::default())
}

/// Writes a `.glb` file with bones, shapes and clips.
pub fn export_animated(
    file: &GlbFile<Triangles<'_>>,
    motion: &Motion,
) -> Result<Vec<u8>, GlbError> {
    let nodes = &file.nodes;
    let mut w = Writer::default();
    let (mut meshes, mut materials, mut out_nodes) = (Vec::new(), Vec::new(), Vec::new());
    let (mut lights, mut cameras) = (Vec::new(), Vec::new());
    let mut roots = Vec::new();
    let mut children = vec![Vec::new(); nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        match node.parent {
            Some(parent) => children[parent].push(i),
            None => roots.push(i),
        }
    }
    for (i, (node, children)) in nodes.iter().zip(children).enumerate() {
        let mut out = json!({
            "name": node.name,
            "translation": node.translation.to_array(),
            "rotation": node.rotation.to_array(),
            "scale": node.scale.to_array(),
        });
        if !children.is_empty() {
            out["children"] = json!(children);
        }
        if let Some(light) = &node.light {
            out["extensions"] = json!({LIGHTS: {"light": lights.len()}});
            lights.push(light_json(&node.name, light));
        }
        if let Some(camera) = &node.camera {
            out["camera"] = json!(cameras.len());
            cameras.push(camera.json(&node.name));
        }
        // glTF does not allow empty accessors.
        if let Some((t, m)) = node.mesh.as_ref().filter(|(t, _)| !t.indices.is_empty()) {
            let min = t.positions.iter().copied().fold(Vec3::INFINITY, Vec3::min);
            let max = t.positions.iter().copied().fold(Vec3::NEG_INFINITY, Vec3::max);
            let position = w.accessor::<12>(
                t.positions.iter().map(|p| bytes(p.to_array())),
                json!({"componentType": FLOAT, "type": "VEC3",
                    "min": min.to_array(), "max": max.to_array()}),
                ARRAY_BUFFER,
            );
            // Normals must have unit length; faces without area have none.
            let normals = t.normals.iter().map(|n| n.try_normalize().unwrap_or(Vec3::Y));
            let normal = w.accessor::<12>(
                normals.map(|n| bytes(n.to_array())),
                json!({"componentType": FLOAT, "type": "VEC3"}),
                ARRAY_BUFFER,
            );
            let mut attributes = json!({"POSITION": position, "NORMAL": normal});
            let sets = std::iter::once(t.uvs).chain(t.more_uvs.iter().map(Vec::as_slice));
            for (set, uvs) in sets.enumerate().filter(|(_, s)| s.len() == t.positions.len()) {
                // glTF puts the texture origin at the top left, Aether at the bottom left.
                let uv = w.accessor::<8>(
                    uvs.iter().map(|uv| bytes([uv.x, 1.0 - uv.y])),
                    json!({"componentType": FLOAT, "type": "VEC2"}),
                    ARRAY_BUFFER,
                );
                attributes[format!("TEXCOORD_{set}")] = json!(uv);
            }
            if t.colors.len() == t.positions.len() {
                let color = w.accessor::<16>(
                    t.colors.iter().map(|c| bytes(c.to_array())),
                    json!({"componentType": FLOAT, "type": "VEC4"}),
                    ARRAY_BUFFER,
                );
                // Every program tints materials with `COLOR_0`, so colours that the material does
                // not use go under a name of our own.
                let name = if m.vertex_colors { "COLOR_0" } else { UNUSED_COLORS };
                attributes[name] = json!(color);
            }
            let indices = w.accessor::<4>(
                t.indices.iter().map(|i| i.to_le_bytes()),
                json!({"componentType": UNSIGNED_INT, "type": "SCALAR"}),
                ELEMENT_ARRAY_BUFFER,
            );
            let mut primitive = json!({
                "attributes": attributes, "indices": indices, "material": materials.len(),
            });
            let mut mesh = json!({"name": node.name});
            if let Some(moved) = motion.meshes.get(&i) {
                moved.write(&mut w, t.positions.len(), &mut primitive, &mut mesh);
            }
            if let Some(skin) = node.skin {
                out["skin"] = json!(skin);
            }
            mesh["primitives"] = json!([primitive]);
            meshes.push(mesh);
            out["mesh"] = json!(meshes.len() - 1);
            materials.push(material_json(&node.name, m));
        }
        out_nodes.push(out);
    }
    let skins = motion.write_skins(&mut w);
    let (mut light, mut camera) = (0.., 0..);
    let lamps: Vec<Lamp<'_>> = (nodes.iter().enumerate())
        .map(|(i, node)| Lamp {
            nodes: [Some(i), node.parent],
            light: node.light.as_ref().and_then(|l| Some((light.next()?, l))),
            camera: node.camera.as_ref().and_then(|c| Some((camera.next()?, c))),
        })
        .filter(|l| l.light.is_some() || l.camera.is_some())
        .collect();
    let animations = motion.write_clips(&mut w, &lamps);
    let has_pointers = animations
        .iter()
        .flat_map(|a| a["channels"].as_array())
        .flatten()
        .any(|c| c["target"]["path"] == "pointer");
    let mut images = Vec::new();
    for image in &file.images {
        let start = w.bin.len();
        w.bin.extend(image.file.data());
        w.views.push(json!({
            "buffer": 0, "byteOffset": start, "byteLength": w.bin.len() - start,
        }));
        w.bin.resize(w.bin.len().next_multiple_of(4), 0);
        images.push(json!({
            "name": image.name,
            "mimeType": image.file.mime_type(),
            "bufferView": w.views.len() - 1,
        }));
    }
    let textures: Vec<Value> =
        (0..images.len()).map(|i| json!({"source": i, "sampler": 0})).collect();
    let samplers = if images.is_empty() {
        Vec::new()
    } else {
        vec![json!({"magFilter": 9729, "minFilter": 9987})]
    };
    let mut root = json!({
        "asset": {"version": "2.0", "generator": "Aether Engine"},
        "scene": 0,
        "scenes": [{"nodes": roots}],
    });
    for (key, list) in [
        ("nodes", out_nodes),
        ("cameras", cameras),
        ("meshes", meshes),
        ("skins", skins),
        ("animations", animations),
        ("accessors", w.accessors),
        ("bufferViews", w.views),
        ("images", images),
        ("textures", textures),
        ("samplers", samplers),
    ] {
        if !list.is_empty() {
            root[key] = Value::Array(list);
        }
    }
    let mut extensions = Vec::new();
    if materials.iter().any(|m| m.get("extensions").is_some()) {
        extensions.push(EMISSIVE_STRENGTH);
    }
    if !lights.is_empty() {
        extensions.push(LIGHTS);
        root["extensions"] = json!({LIGHTS: {"lights": lights}});
    }
    if has_pointers {
        extensions.push(POINTER);
    }
    if !extensions.is_empty() {
        root["extensionsUsed"] = json!(extensions);
    }
    if !materials.is_empty() {
        root["materials"] = Value::Array(materials);
    }
    if !w.bin.is_empty() {
        root["buffers"] = json!([{"byteLength": w.bin.len()}]);
    }
    let mut text = serde_json::to_vec(&root)?;
    text.resize(text.len().next_multiple_of(4), b' ');

    let mut chunks = vec![(*b"JSON", text)];
    if !w.bin.is_empty() {
        chunks.push((*b"BIN\0", w.bin));
    }
    let total = 12 + chunks.iter().map(|(_, data)| 8 + data.len()).sum::<usize>();
    let size = |n: usize| {
        u32::try_from(n).map_err(|_| GlbError::Unsupported("the file would exceed 4 GB"))
    };
    let mut out = Vec::with_capacity(total);
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend(size(total)?.to_le_bytes());
    for (kind, data) in chunks {
        out.extend(size(data.len())?.to_le_bytes());
        out.extend(kind);
        out.extend(data);
    }
    Ok(out)
}

/// Colours of a mesh whose material does not use them.
const UNUSED_COLORS: &str = "_COLOR_0";
const EMISSIVE_STRENGTH: &str = "KHR_materials_emissive_strength";
pub(crate) const LIGHTS: &str = "KHR_lights_punctual";

/// What files say about lights, apart from what other programs understand.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct LightExtras {
    #[serde(skip_serializing_if = "Option::is_none")]
    aether_area_light: Option<AreaShape>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aether_shadow: Option<ShadowExtras>,
}

/// Only for lights that are not as usual.
#[derive(serde::Serialize, serde::Deserialize)]
struct ShadowExtras {
    casts: bool,
    radius: f32,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct AreaShape {
    width: f32,
    height: f32,
    round: bool,
}

fn light_json(name: &str, light: &GlbLight) -> Value {
    // Colours above 1 are not allowed.
    let peak = light.color.max_element().max(1.0);
    let mut out = json!({
        "name": name,
        "color": (light.color / peak).to_array(),
        "intensity": light.intensity * peak * LUMENS_PER_WATT,
    });
    let mut extras = LightExtras::default();
    if !light.casts_shadow || light.radius != 0.0 {
        extras.aether_shadow =
            Some(ShadowExtras { casts: light.casts_shadow, radius: light.radius });
    }
    let (kind, range) = match light.kind {
        GlbLightKind::Directional => ("directional", None),
        GlbLightKind::Point { range } => ("point", Some(range)),
        GlbLightKind::Spot { range, angle_degrees, blend } => {
            let outer = (angle_degrees.to_radians() * 0.5).min(FRAC_PI_2);
            // The inner cone has to be smaller.
            let inner = outer * (1.0 - blend).clamp(0.0, 0.9999);
            out["spot"] = json!({"innerConeAngle": inner, "outerConeAngle": outer});
            ("spot", Some(range))
        }
        GlbLightKind::Area { range, width, height, round } => {
            out["spot"] = json!({"innerConeAngle": 0.0, "outerConeAngle": FRAC_PI_2});
            extras.aether_area_light = Some(AreaShape { width, height, round });
            ("spot", Some(range))
        }
    };
    out["type"] = json!(kind);
    if extras.aether_area_light.is_some() || extras.aether_shadow.is_some() {
        out["extras"] = json!(extras);
    }
    if let Some(range) = range {
        out["range"] = json!(range);
    }
    out
}

/// The lights of a file by their number. Those that make no sense are `None`.
fn read_lights(root: &gltf::json::Root) -> Vec<Option<GlbLight>> {
    use gltf::json::extensions::scene::khr_lights_punctual::Type;
    use gltf::json::validation::Checked;
    let lights = root.extensions.as_ref().and_then(|e| e.khr_lights_punctual.as_ref());
    let read = |light: &gltf::json::extensions::scene::khr_lights_punctual::Light| {
        let Checked::Valid(kind) = light.type_ else { return None };
        let color = Vec3::from(light.color).max(Vec3::ZERO);
        let peak = color.max_element().max(1.0);
        let intensity = light.intensity.max(0.0) / LUMENS_PER_WATT * peak;
        if !(color.is_finite() && intensity.is_finite()) {
            return None;
        }
        let range = light.range.filter(|r| r.is_finite() && *r > 0.0);
        let range = range.unwrap_or_else(|| light_reach(intensity));
        // Other programs may have put anything there.
        let extras = light.extras.as_ref();
        let extras = extras.and_then(|e| serde_json::from_str::<LightExtras>(e.get()).ok());
        let LightExtras { aether_area_light, aether_shadow } = extras.unwrap_or_default();
        let kind = match (kind, &light.spot) {
            (Type::Directional, _) => GlbLightKind::Directional,
            (Type::Spot, Some(spot)) => {
                let outer = spot.outer_cone_angle;
                let outer = if outer.is_finite() { outer.clamp(0.01, FRAC_PI_2) } else { 0.8 };
                let blend = 1.0 - spot.inner_cone_angle / outer;
                // Nearly sharp edges only come from files having to keep the cones apart.
                let blend = if blend > 2e-4 { blend.min(1.0) } else { 0.0 };
                let angle_degrees = (2.0 * outer).to_degrees().clamp(1.0, 180.0);
                match aether_area_light.filter(|_| angle_degrees > 179.9) {
                    Some(a) => GlbLightKind::Area {
                        range,
                        width: a.width.clamp(1e-4, 1e4),
                        height: a.height.clamp(1e-4, 1e4),
                        round: a.round,
                    },
                    None => GlbLightKind::Spot { range, angle_degrees, blend },
                }
            }
            _ => GlbLightKind::Point { range },
        };
        let (casts_shadow, radius) = aether_shadow.map_or((true, 0.0), |s| (s.casts, s.radius));
        let radius = if radius.is_finite() { radius.clamp(0.0, 100.0) } else { 0.0 };
        Some(GlbLight { color: color / peak, intensity, kind, casts_shadow, radius })
    };
    lights.map(|l| l.lights.iter().map(read).collect()).unwrap_or_default()
}

fn read_camera(camera: &gltf::Camera<'_>) -> GlbCamera {
    let (fov, near, far, height) = match camera.projection() {
        gltf::camera::Projection::Perspective(p) => {
            (p.yfov().to_degrees(), p.znear(), p.zfar(), None)
        }
        gltf::camera::Projection::Orthographic(o) => {
            let height = o.ymag().abs() * 2.0;
            let height = if height.is_finite() { height.clamp(1e-3, 1e6) } else { 5.0 };
            (50.0, o.znear(), Some(o.zfar()), Some(height))
        }
    };
    let fov_y_degrees = if fov.is_finite() { fov.clamp(1.0, 170.0) } else { 50.0 };
    let near = if near.is_finite() { near.max(0.001) } else { 0.1 };
    let far = far.filter(|far| far.is_finite() && *far > near);
    // Orthographic views always have an end.
    let far = far.or(height.map(|_| near + 1000.0));
    GlbCamera { fov_y_degrees, near, far, ortho_height: height }
}

fn material_json(name: &str, m: &GlbMaterial) -> Value {
    let [r, g, b] = m.base_color.to_array();
    // Emission above 1 needs the extension.
    let peak = m.emissive.max_element().max(1.0);
    let strength = m.emissive_strength * peak;
    let mut out = json!({
        "name": name,
        "doubleSided": true,
        "pbrMetallicRoughness": {
            "baseColorFactor": [r, g, b, m.opacity],
            "metallicFactor": m.metallic,
            "roughnessFactor": m.roughness,
        },
        "emissiveFactor": (m.emissive / peak).to_array(),
    });
    if m.emissive != Vec3::ZERO && strength != 1.0 {
        out["extensions"] = json!({EMISSIVE_STRENGTH: {"emissiveStrength": strength}});
    }
    match m.surface {
        SurfaceMode::Opaque => {}
        SurfaceMode::Mask { cutoff } => {
            out["alphaMode"] = json!("MASK");
            out["alphaCutoff"] = json!(cutoff);
        }
        SurfaceMode::Blend => out["alphaMode"] = json!("BLEND"),
    }
    let t = &m.textures;
    if let Some(i) = t.base_color {
        out["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": i});
    }
    if let Some(i) = t.metallic_roughness {
        out["pbrMetallicRoughness"]["metallicRoughnessTexture"] = json!({"index": i});
    }
    if let Some(i) = t.normal {
        out["normalTexture"] = json!({"index": i, "scale": m.normal_scale});
    }
    if let Some(i) = t.emissive {
        out["emissiveTexture"] = json!({"index": i});
    }
    if let Some(i) = t.occlusion {
        out["occlusionTexture"] = json!({"index": i});
    }
    let SecondUvs { base_color, metallic_roughness, normal, emissive, occlusion } = t.on_second;
    for (is_second, path) in [
        (base_color, "/pbrMetallicRoughness/baseColorTexture"),
        (metallic_roughness, "/pbrMetallicRoughness/metallicRoughnessTexture"),
        (normal, "/normalTexture"),
        (emissive, "/emissiveTexture"),
        (occlusion, "/occlusionTexture"),
    ] {
        if let Some(texture) = out.pointer_mut(path).filter(|_| is_second) {
            texture["texCoord"] = json!(1);
        }
    }
    out
}

/// Reads and checks the structure of a file. An accessor without data stands for zeros, which
/// Blender writes for shapes that turn no normals. The `gltf` crate takes that for an error. Lights
/// that make no sense are left out later, and are no reason to refuse the rest.
fn parse(data: &[u8]) -> Result<(gltf::Gltf, Pointers), gltf::Error> {
    use gltf::json::validation::{Error, Validate};
    let (data, pointers) = Pointers::take(data);
    let gltf = gltf::Gltf::from_slice_without_validation(&data)?;
    let root = gltf.as_json();
    let mut errors = Vec::new();
    root.validate(root, gltf::json::Path::new, &mut |path, error| {
        let path = path();
        let is_zeros = error == Error::Missing
            && path.as_str().starts_with("accessors[")
            && path.as_str().ends_with("].bufferView");
        if !is_zeros && !path.as_str().contains(".khrLightsPunctual.") {
            errors.push((path, error));
        }
    });
    if errors.is_empty() { Ok((gltf, pointers)) } else { Err(gltf::Error::Validation(errors)) }
}

/// Reads a `.glb` file. A glTF mesh with several materials becomes one child node per
/// material. Nodes that joints or clips move become bones of a rig instead of nodes, and their
/// meshes hang on it, like those with morph targets and moving lights and cameras. Images in
/// formats other than PNG and JPEG are skipped.
pub fn import(data: &[u8]) -> Result<GlbFile<BMesh>, GlbError> {
    let (gltf, pointers) = parse(data)?;
    let blob = gltf.blob.as_deref();
    if gltf.buffers().any(|b| !matches!(b.source(), gltf::buffer::Source::Bin)) {
        return Err(GlbError::Unsupported(
            "the file refers to other files; export it as a single .glb file",
        ));
    }
    let scene = gltf
        .default_scene()
        .or_else(|| gltf.scenes().next())
        .ok_or(GlbError::Unsupported("the file contains no scene"))?;
    // Unreadable images are left out; this maps the file's numbers to those that remain.
    let mut images = Vec::new();
    let mut numbers = Vec::new();
    for image in gltf.images() {
        let file = match image.source() {
            gltf::image::Source::View { view, .. } => blob
                .and_then(|b| b.get(view.offset()..view.offset().checked_add(view.length())?))
                .and_then(|bytes| ImageFile::new(bytes).ok()),
            gltf::image::Source::Uri { .. } => None,
        };
        numbers.push(file.as_ref().map(|_| images.len()));
        let name =
            image.name().map_or_else(|| format!("Image {}", image.index() + 1), str::to_owned);
        images.extend(file.map(|file| GlbImage { name, file }));
    }
    let mut nodes: Vec<Visited<'_>> = Vec::new();
    let mut stack: Vec<_> = scene.nodes().map(|node| Visited { node, parent: None }).collect();
    stack.reverse();
    while let Some(visited) = stack.pop() {
        if nodes.len() > 100_000 {
            return Err(GlbError::Unsupported("the file has too many nodes"));
        }
        let parent = Some(nodes.len());
        let children: Vec<_> =
            visited.node.children().map(|node| Visited { node, parent }).collect();
        stack.extend(children.into_iter().rev());
        nodes.push(visited);
    }
    let mut numbers_of = Numbers::new(blob);
    let mut skeleton = Skeleton::read(&gltf, &pointers, &nodes, &mut numbers_of)?;

    let kept = skeleton.as_ref().map_or_else(|| vec![true; nodes.len()], |s| s.kept_nodes(&nodes));
    let mut out: Vec<GlbNode<BMesh>> = Vec::new();
    let lights = read_lights(gltf.as_json());
    let mut warnings = pointers.warnings();
    let mut reduced = Vec::new();
    // Where each visited node went. Those that move have no node of their own.
    let mut places: Vec<Option<usize>> = Vec::with_capacity(nodes.len());
    for (i, Visited { node, parent }) in nodes.iter().enumerate() {
        let name = node.name().or_else(|| node.mesh().and_then(|m| m.name())).unwrap_or("Node");
        let joints = skeleton.as_ref().and_then(|s| s.joints(node));
        let moves = skeleton.as_ref().is_some_and(|s| s.moves[i]);
        let on_bones =
            moves || joints.is_some() || skeleton.as_ref().is_some_and(|s| s.has_shapes(node));
        let (mut parts, mut cut) = (Vec::new(), 0);
        for primitive in node.mesh().iter().flat_map(|m| m.primitives()) {
            let weights = match joints {
                Some(joints) => {
                    let (weights, more) = numbers_of.weights(&primitive, joints)?;
                    cut += more;
                    weights
                }
                None => Vec::new(),
            };
            let vertices = primitive.get(&gltf::Semantic::Positions).map_or(0, |p| p.count());
            let shifts = numbers_of.shifts(&primitive, vertices)?;
            if has_more_layers(&primitive) && reduced.last() != Some(&name) {
                reduced.push(name);
            }
            if let Some((mesh, ties)) = read_primitive(&primitive, blob, &weights, &shifts)? {
                let mut material = read_material(&primitive.material(), &numbers);
                material.vertex_colors = primitive.get(&gltf::Semantic::Colors(0)).is_some();
                parts.push(((mesh, material), ties));
            }
        }
        if cut > 0 {
            warnings.push(PointWeights::warning(name, cut));
        }
        places.push(kept[i].then_some(out.len()));
        if places[i].is_some() {
            let parent = parent.and_then(|p| places[p]);
            out.push(GlbNode::at(name.to_owned(), parent, pose_of(node)));
        }
        // Not `node.light()`, which looks through the whole list each time and panics.
        let light = light_number(gltf.as_json(), node).and_then(|i| *lights.get(i)?);
        let camera = node.camera().map(|c| read_camera(&c));
        if light.is_some() || camera.is_some() {
            let place = places[i].unwrap_or_else(|| {
                let bone = skeleton.as_ref().and_then(|s| s.bone(node));
                let new = GlbNode::at(name.to_owned(), None, BonePose::IDENTITY);
                out.push(GlbNode { bone, ..new });
                out.len() - 1
            });
            out[place].light = light;
            out[place].camera = camera;
        }
        let is_single = parts.len() == 1;
        for (part, (mesh, ties)) in parts.into_iter().enumerate() {
            let part_name =
                if is_single { name.to_owned() } else { format!("{name} part {}", part + 1) };
            if let (Some(skeleton), true) = (&mut skeleton, on_bones) {
                let (skin, pose) = skeleton.add_skin(node, &part_name, ties, &mut numbers_of)?;
                let new = GlbNode::at(part_name, None, pose);
                out.push(GlbNode { mesh: Some(mesh), skin: Some(skin), ..new });
            } else if let (Some(place), true) = (places[i], is_single) {
                out[place].mesh = Some(mesh);
            } else {
                let new = GlbNode::at(part_name, places[i], BonePose::IDENTITY);
                out.push(GlbNode { mesh: Some(mesh), ..new });
            }
        }
    }
    let rig = skeleton
        .map(|s| s.rig)
        .filter(|rig| !rig.skins.is_empty() || out.iter().any(|n| n.bone.is_some()));
    if let Some(Err(error)) = rig.as_ref().map(Rig::validate) {
        return Err(GlbError::Unsupported(error));
    }
    let places = |m: gltf::Material<'_>| {
        let pbr = m.pbr_metallic_roughness();
        let infos =
            [pbr.base_color_texture(), pbr.metallic_roughness_texture(), m.emissive_texture()];
        let others = [
            m.normal_texture().map(|t| t.tex_coord()),
            m.occlusion_texture().map(|t| t.tex_coord()),
        ];
        infos.into_iter().map(|t| t.map(|t| t.tex_coord())).chain(others).flatten().max()
    };
    if gltf.materials().filter_map(places).any(|set| set > 1) {
        warnings
            .push("images on the third set of UVs or a later one were put on the first".to_owned());
    }
    if !reduced.is_empty() {
        warnings.push(format!(
            "only the first {MAX_UV_SETS} sets of UVs and the first colours were kept of {}",
            reduced.join(", ")
        ));
    }
    Ok(GlbFile { nodes: out, images, rig, warnings })
}

/// Whether the corners have values that no mesh can hold.
fn has_more_layers(primitive: &gltf::Primitive<'_>) -> bool {
    use gltf::Semantic::{Colors, TexCoords};
    primitive.attributes().any(|(kind, _)| match kind {
        TexCoords(set) => set as usize >= MAX_UV_SETS,
        Colors(set) => set > 0,
        _ => false,
    })
}

/// Which of the lights of the file a node has.
pub(crate) fn light_number(root: &gltf::json::Root, node: &gltf::Node<'_>) -> Option<usize> {
    let extensions = root.nodes.get(node.index())?.extensions.as_ref()?;
    Some(extensions.khr_lights_punctual.as_ref()?.light.value())
}

fn read_material(m: &gltf::Material<'_>, images: &[Option<usize>]) -> GlbMaterial {
    let image = |t: gltf::Texture<'_>| images.get(t.source().index()).copied().flatten();
    let pbr = m.pbr_metallic_roughness();
    let [r, g, b, a] = pbr.base_color_factor();
    use gltf::material::AlphaMode;
    let surface = match m.alpha_mode() {
        AlphaMode::Opaque => SurfaceMode::Opaque,
        // Everything is cut away above 1.
        AlphaMode::Mask => {
            SurfaceMode::Mask { cutoff: m.alpha_cutoff().unwrap_or(0.5).clamp(0.0, 1.0) }
        }
        AlphaMode::Blend => SurfaceMode::Blend,
    };
    let on_second = SecondUvs {
        base_color: pbr.base_color_texture().is_some_and(|t| t.tex_coord() == 1),
        metallic_roughness: pbr.metallic_roughness_texture().is_some_and(|t| t.tex_coord() == 1),
        normal: m.normal_texture().is_some_and(|t| t.tex_coord() == 1),
        emissive: m.emissive_texture().is_some_and(|t| t.tex_coord() == 1),
        occlusion: m.occlusion_texture().is_some_and(|t| t.tex_coord() == 1),
    };
    GlbMaterial {
        base_color: Vec3::new(r, g, b).clamp(Vec3::ZERO, Vec3::ONE),
        metallic: pbr.metallic_factor().clamp(0.0, 1.0),
        roughness: pbr.roughness_factor().clamp(0.0, 1.0),
        emissive: Vec3::from(m.emissive_factor()).max(Vec3::ZERO),
        emissive_strength: m.emissive_strength().unwrap_or(1.0).max(0.0),
        normal_scale: m.normal_texture().map_or(1.0, |t| t.scale()),
        textures: GlbTextures {
            base_color: pbr.base_color_texture().and_then(|t| image(t.texture())),
            metallic_roughness: pbr.metallic_roughness_texture().and_then(|t| image(t.texture())),
            normal: m.normal_texture().and_then(|t| image(t.texture())),
            emissive: m.emissive_texture().and_then(|t| image(t.texture())),
            occlusion: m.occlusion_texture().and_then(|t| image(t.texture())),
            on_second,
        },
        // An opaque surface ignores it.
        opacity: if surface.is_opaque() { 1.0 } else { a.clamp(0.0, 1.0) },
        surface,
        vertex_colors: false,
    }
}

/// Rebuilds connected topology from a triangle list by welding equal positions. `weights` has
/// one entry for each vertex of the file, or none, and so has each of the `shifts`; the result
/// has one for each vertex of the mesh.
fn read_primitive(
    primitive: &gltf::Primitive<'_>,
    blob: Option<&[u8]>,
    weights: &[PointWeights],
    shifts: &[Vec<Vec3>],
) -> Result<Option<(BMesh, Ties)>, GlbError> {
    use gltf::mesh::Mode;
    let broken = || GlbError::Unsupported("the file has an index that points nowhere");
    let reader = primitive.reader(|_| blob);
    let Some(positions) = reader.read_positions() else { return Ok(None) };
    let positions: Vec<Vec3> = positions.map(Vec3::from).collect();
    if positions.iter().any(|p| !p.is_finite()) {
        return Err(GlbError::Unsupported("the file has vertex positions that are not finite"));
    }
    let normals: Option<Vec<Vec3>> = reader.read_normals().map(|n| n.map(Vec3::from).collect());
    let uvs: Vec<Option<Vec<Vec2>>> = (0..MAX_UV_SETS as u32)
        .map(|set| {
            let uvs = reader.read_tex_coords(set)?;
            Some(uvs.into_f32().map(|[u, v]| Vec2::new(u, 1.0 - v)).collect())
        })
        .collect();
    let colors: Option<Vec<Vec4>> =
        reader.read_colors(0).map(|c| c.into_rgba_f32().map(Vec4::from).collect());
    let colors = colors.or_else(|| {
        use gltf::accessor::{DataType::F32, Dimensions::Vec4 as Four, Iter};
        let (_, unused) = primitive.attributes().find(
            |(kind, _)| matches!(kind, gltf::Semantic::Extras(name) if name == &UNUSED_COLORS[1..]),
        )?;
        let fits = (unused.data_type(), unused.dimensions()) == (F32, Four);
        let all = fits.then(|| Iter::<[f32; 4]>::new(unused, |_| blob))??;
        Some(all.map(Vec4::from).collect())
    });
    let values = |i: usize| {
        let mut out = Corner::default();
        for (out, uvs) in out.uvs.iter_mut().zip(&uvs) {
            let uv = uvs.as_ref().and_then(|uvs| uvs.get(i)).filter(|uv| uv.is_finite());
            *out = uv.copied().unwrap_or_default();
        }
        let color = colors.as_ref().and_then(|c| c.get(i)).filter(|c| c.is_finite());
        out.color = color.map_or(Vec4::ONE, |c| c.max(Vec4::ZERO));
        out
    };
    let indices: Vec<u32> = match reader.read_indices() {
        Some(indices) => indices.into_u32().collect(),
        None => (0..positions.len() as u32).collect(),
    };
    let triangles: Vec<[u32; 3]> = match primitive.mode() {
        Mode::Triangles => indices.as_chunks::<3>().0.to_vec(),
        Mode::TriangleStrip => indices
            .windows(3)
            .enumerate()
            .map(|(i, t)| if i % 2 == 0 { [t[0], t[1], t[2]] } else { [t[1], t[0], t[2]] })
            .collect(),
        Mode::TriangleFan => indices.windows(2).skip(1).map(|t| [indices[0], t[0], t[1]]).collect(),
        // Points and lines have no surface to edit.
        _ => return Ok(None),
    };

    let mut mesh = BMesh::default();
    mesh.set_corner_layers(CornerLayers {
        uv_sets: uvs.iter().rposition(Option::is_some).map_or(1, |last| last + 1),
        colors: colors.is_some(),
    });
    let mut welded: HashMap<WeldKey, VertId> = HashMap::new();
    // The vertex of the file that each one of the mesh was made from.
    let mut origin: slotmap::SecondaryMap<VertId, usize> = slotmap::SecondaryMap::new();
    let verts: Vec<VertId> = positions
        .iter()
        .enumerate()
        .map(|(i, &p)| {
            let moved = shifts.iter().map(|s| s.get(i).copied().unwrap_or_default());
            *welded.entry(weld_key(p, weights.get(i), moved)).or_insert_with(|| {
                let v = mesh.make_vert(p);
                origin.insert(v, i);
                v
            })
        })
        .collect();
    let mut corner_normals: slotmap::SecondaryMap<LoopId, Vec3> = slotmap::SecondaryMap::new();
    for triangle in triangles {
        let mut corners = [(VertId::default(), Corner::default()); 3];
        for (corner, &i) in corners.iter_mut().zip(&triangle) {
            let i = i as usize;
            *corner = (*verts.get(i).ok_or_else(broken)?, values(i));
        }
        let f = match mesh.make_face_with(&corners) {
            Ok(f) => f,
            Err(TopologyError::DegenerateFace) => continue,
            Err(TopologyError::DuplicateFace) => {
                // The back of a two-sided sheet gets its own vertices.
                for corner in &mut corners {
                    let front = corner.0;
                    corner.0 = mesh.make_vert(mesh.position(front));
                    origin.insert(corner.0, origin[front]);
                }
                mesh.make_face_with(&corners)?
            }
            Err(error) => return Err(error.into()),
        };
        let Some(normals) = &normals else { continue };
        let flat = mesh.face_normal(f);
        let loops: Vec<LoopId> = mesh.face_loops(f).collect();
        for (l, &i) in loops.into_iter().zip(&triangle) {
            let normal = normals.get(i as usize).copied().unwrap_or(flat).normalize_or(flat);
            mesh.faces[f].smooth |= normal.dot(flat) < 0.9998;
            corner_normals.insert(l, normal);
        }
    }
    // Where the file's normals jump between two smooth faces, the edge is sharp.
    let sharp: Vec<EdgeId> = mesh
        .edges
        .iter()
        .filter(|(_, edge)| {
            let Some(l) = edge.radial else { return false };
            let (a, b) = (&mesh.loops[l], &mesh.loops[mesh.loops[l].radial_next]);
            let jump = |x, y| match (corner_normals.get(x), corner_normals.get(y)) {
                (Some(x), Some(y)) => x.dot(*y) < 0.999,
                _ => false,
            };
            let start = if a.vert == b.vert { a.radial_next } else { b.next };
            let end = if a.vert == b.vert { b.next } else { a.radial_next };
            jump(l, start) || jump(a.next, end)
        })
        .map(|(e, _)| e)
        .collect();
    sharp.into_iter().for_each(|e| mesh.edges[e].sharp = true);
    let used: Vec<VertId> =
        mesh.verts.iter().filter(|(_, v)| v.edge.is_none()).map(|(v, _)| v).collect();
    for v in used {
        mesh.kill_vert(v)?;
    }
    // In the order in which `RenderMesh::point_of` numbers them.
    let verts = || mesh.verts.keys().map(|v| origin[v]);
    let weights = if weights.is_empty() {
        Vec::new()
    } else {
        verts().map(|i| PointWeights::or_first(weights.get(i))).collect()
    };
    let shifts = (0..).zip(shifts).map(|(morph, all)| {
        let moved = (0..).zip(verts()).filter_map(|(point, i)| Some((point, *all.get(i)?)));
        let (points, by) = moved.filter(|(_, by)| *by != Vec3::ZERO).unzip();
        Shift { morph, points, by }
    });
    let ties = Ties { weights, shifts: shifts.collect() };
    Ok((mesh.face_count() > 0).then_some((mesh, ties)))
}
