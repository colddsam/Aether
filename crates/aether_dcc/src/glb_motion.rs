//! Writes skins, morph targets and animations of `.glb` files.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;

use aether_asset::rig::{Channel, Interpolation, PointWeights, Property};
use glam::{Affine3A, Mat4, Vec3};
use serde_json::{Value, json};

use crate::glb::{
    ARRAY_BUFFER, FLOAT, GlbCamera, GlbLight, GlbLightKind, LIGHTS, LUMENS_PER_WATT, UNSIGNED_INT,
    Writer, bytes,
};

const UNSIGNED_SHORT: u32 = 5123;
pub(crate) const POINTER: &str = "KHR_animation_pointer";

/// What moves in a file. Nodes are meant by their numbers.
#[derive(Clone, Debug, Default)]
pub struct Motion {
    pub skins: Vec<GlbSkin>,
    /// By the node that has the mesh.
    pub meshes: BTreeMap<usize, MovedMesh>,
    pub clips: Vec<GlbClip>,
}

#[derive(Clone, Debug)]
pub struct GlbSkin {
    pub name: String,
    /// Nodes that move the mesh.
    pub joints: Vec<usize>,
    /// For each of them, the way from the mesh to the joint.
    pub binds: Vec<Affine3A>,
}

/// How bones and shapes move the vertices of a mesh.
#[derive(Clone, Debug, Default)]
pub struct MovedMesh {
    /// One for each vertex, or empty.
    pub weights: Vec<PointWeights>,
    pub shapes: Vec<GlbShape>,
}

#[derive(Clone, Debug)]
pub struct GlbShape {
    pub name: String,
    /// How much of it shows at rest.
    pub weight: f32,
    /// Vertices that it moves, growing, and how far.
    pub moved: Vec<(u32, Vec3)>,
}

#[derive(Clone, Debug)]
pub struct GlbClip {
    pub name: String,
    /// Keys and the nodes that they move.
    pub channels: Vec<(usize, Channel)>,
    /// Keys of all shapes of a node, in their order. Each is a constant or a channel.
    pub weights: Vec<(usize, Vec<Result<Channel, f32>>)>,
}

impl MovedMesh {
    pub(crate) fn write(
        &self,
        w: &mut Writer,
        vertices: usize,
        primitive: &mut Value,
        mesh: &mut Value,
    ) {
        if self.weights.len() == vertices {
            let sets = [
                ("JOINTS_0", false, 0),
                ("WEIGHTS_0", true, 0),
                ("JOINTS_1", false, 4),
                ("WEIGHTS_1", true, 4),
            ];
            let used = PointWeights::width(&self.weights) / 2;
            for &(name, normalized, first) in &sets[..used] {
                let four = |p: &PointWeights| -> [u8; 8] {
                    let all = if normalized { p.weights } else { p.bones };
                    std::array::from_fn(|i| all[first + i / 2].to_le_bytes()[i % 2])
                };
                let (view, count) = w.view(self.weights.iter().map(four), Some(ARRAY_BUFFER));
                let mut accessor = json!({
                    "bufferView": view, "componentType": UNSIGNED_SHORT, "count": count,
                    "type": "VEC4",
                });
                if normalized {
                    accessor["normalized"] = json!(true);
                }
                w.accessors.push(accessor);
                primitive["attributes"][name] = json!(w.accessors.len() - 1);
            }
        }
        if self.shapes.is_empty() {
            return;
        }
        let targets: Vec<Value> =
            self.shapes.iter().map(|s| json!({"POSITION": s.write(w, vertices)})).collect();
        primitive["targets"] = json!(targets);
        mesh["weights"] = self.shapes.iter().map(|s| json!(s.weight)).collect();
        let names: Vec<&str> = self.shapes.iter().map(|s| s.name.as_str()).collect();
        mesh["extras"] = json!({"targetNames": names});
    }
}

impl GlbShape {
    /// Only what moves is stored, unless that takes more room because of its numbers.
    fn write(&self, w: &mut Writer, vertices: usize) -> usize {
        let start = if self.moved.len() < vertices { Vec3::ZERO } else { Vec3::INFINITY };
        let min = self.moved.iter().fold(start, |a, (_, b)| a.min(*b));
        let start = if self.moved.len() < vertices { Vec3::ZERO } else { Vec3::NEG_INFINITY };
        let max = self.moved.iter().fold(start, |a, (_, b)| a.max(*b));
        let mut accessor = json!({
            "componentType": FLOAT, "type": "VEC3", "count": vertices,
            "min": min.to_array(), "max": max.to_array(),
        });
        let numbered = self.moved.len() * (size_of::<u32>() + size_of::<Vec3>());
        if numbered > vertices * size_of::<Vec3>() {
            let mut all = vec![Vec3::ZERO; vertices];
            for &(vertex, by) in &self.moved {
                if let Some(place) = all.get_mut(vertex as usize) {
                    *place = by;
                }
            }
            let (view, _) = w.view(all.iter().map(|v| bytes::<3, 12>(v.to_array())), None);
            accessor["bufferView"] = json!(view);
        } else if !self.moved.is_empty() {
            let (indices, count) = w.view(self.moved.iter().map(|(i, _)| i.to_le_bytes()), None);
            let values = self.moved.iter().map(|(_, by)| bytes::<3, 12>(by.to_array()));
            let (values, _) = w.view(values, None);
            accessor["sparse"] = json!({
                "count": count,
                "indices": {"bufferView": indices, "componentType": UNSIGNED_INT},
                "values": {"bufferView": values},
            });
        }
        w.accessors.push(accessor);
        w.accessors.len() - 1
    }
}

/// Adds numbers that are not vertices.
fn numbers(w: &mut Writer, values: &[f32], width: usize, kind: &str) -> usize {
    let (view, _) = w.view(values.iter().map(|v| v.to_le_bytes()), None);
    w.accessors.push(json!({
        "bufferView": view, "componentType": FLOAT, "type": kind, "count": values.len() / width,
    }));
    w.accessors.len() - 1
}

fn interpolation(kind: Interpolation) -> &'static str {
    match kind {
        Interpolation::Step => "STEP",
        Interpolation::Linear => "LINEAR",
        Interpolation::Cubic => "CUBICSPLINE",
    }
}

/// One track for all shapes of a node, as glTF wants it.
fn join(shapes: &[Result<Channel, f32>]) -> Option<(Vec<f32>, Vec<f32>, Interpolation)> {
    let mut channels = shapes.iter().filter_map(|s| s.as_ref().ok());
    let first = channels.next()?;
    let is_same = |c: &Channel| c.times == first.times && c.interpolation == first.interpolation;
    if channels.all(is_same)
        && (first.interpolation != Interpolation::Cubic || first.times.len() > 1)
    {
        let mut values = Vec::new();
        for key in 0..first.times.len() {
            let parts = first.stride();
            for part in 0..parts {
                values.extend(shapes.iter().map(|s| match s {
                    Ok(channel) => channel.values[key * parts + part],
                    // Tangents of a constant are zero.
                    Err(rest) if parts == 1 || part == 1 => *rest,
                    Err(_) => 0.0,
                }));
            }
        }
        return Some((first.times.clone(), values, first.interpolation));
    }
    let times = all_times(shapes.iter().filter_map(|s| s.as_ref().ok()));
    let values = times.iter().flat_map(|&t| {
        shapes.iter().map(move |s| s.as_ref().map_or_else(|rest| *rest, |c| c.value(t)[0]))
    });
    let values = values.collect();
    Some((times, values, Interpolation::Linear))
}

/// Brings different keys together, with more in between for curves, so that straight lines will
/// do.
pub(crate) fn all_times<'a>(channels: impl Iterator<Item = &'a Channel>) -> Vec<f32> {
    let mut times: Vec<f32> = Vec::new();
    for c in channels {
        times.extend(&c.times);
        match c.interpolation {
            Interpolation::Linear => {}
            Interpolation::Step => {
                times.extend(c.times.iter().map(|t| t.next_down()).filter(|t| *t >= 0.0));
            }
            Interpolation::Cubic => {
                for pair in c.times.windows(2) {
                    let parts = ((pair[1] - pair[0]) * 30.0).ceil().clamp(1.0, 10_000.0);
                    times.extend(
                        (1..parts as u32).map(|i| pair[0] + (pair[1] - pair[0]) * i as f32 / parts),
                    );
                }
            }
        }
    }
    times.sort_unstable_by(f32::total_cmp);
    times.dedup();
    times
}

/// A light or camera of a file, for keys that change it.
pub(crate) struct Lamp<'a> {
    /// The node that has it and what that hangs on.
    pub nodes: [Option<usize>; 2],
    pub light: Option<(usize, &'a GlbLight)>,
    pub camera: Option<(usize, &'a GlbCamera)>,
}

impl Lamp<'_> {
    /// The keys of a clip for this lamp, by what they change in the file. Sizes of lights have no
    /// place there.
    fn tracks(&self, channels: &[(usize, Channel)]) -> Vec<(String, Channel)> {
        let own = |property: Property| {
            let is_it = |(node, c): &&(usize, Channel)| {
                self.nodes.contains(&Some(*node)) && c.property == property
            };
            channels.iter().find(is_it).map(|(_, c)| c)
        };
        let scaled = |property: Property, factor: f32| {
            let mut c = own(property)?.clone();
            c.values.iter_mut().for_each(|v| *v *= factor);
            Some(c)
        };
        let mut out = Vec::new();
        if let Some((number, light)) = self.light {
            let mut add = |name: &str, channel: Option<Channel>| {
                let path = format!("/extensions/{LIGHTS}/lights/{number}/{name}");
                out.extend(channel.map(|c| (path, c)));
            };
            add("color", scaled(Property::LightColor, 1.0));
            add("intensity", scaled(Property::LightIntensity, LUMENS_PER_WATT));
            if light.kind != GlbLightKind::Directional {
                add("range", scaled(Property::LightRange, 1.0));
            }
            if let GlbLightKind::Spot { angle_degrees, blend, .. } = light.kind {
                let half = |degrees: f32| (degrees.to_radians() * 0.5).clamp(0.0, FRAC_PI_2);
                let [angle, soft] = [Property::LightAngle, Property::LightBlend].map(own);
                let inner = |angle: f32, blend: f32| half(angle) * (1.0 - blend).clamp(0.0, 0.9999);
                add("spot/outerConeAngle", scaled(Property::LightAngle, 0.5f32.to_radians()));
                let inner = together([angle, soft], [angle_degrees, blend], inner);
                add("spot/innerConeAngle", inner);
            }
        }
        if let Some((number, camera)) = self.camera {
            let (kind, size) = match camera.ortho_height {
                None => ("perspective", ("yfov", Property::CameraAngle, 1f32.to_radians())),
                Some(_) => ("orthographic", ("ymag", Property::CameraHeight, 0.5)),
            };
            let planes = [("znear", Property::CameraNear, 1.0), ("zfar", Property::CameraFar, 1.0)];
            for (name, property, factor) in [size].into_iter().chain(planes) {
                let path = format!("/cameras/{number}/{kind}/{name}");
                out.extend(scaled(property, factor).map(|c| (path, c)));
            }
        }
        out
    }
}

/// One value made from two that have keys or stay as they are.
pub(crate) fn together(
    parts: [Option<&Channel>; 2],
    rests: [f32; 2],
    make: impl Fn(f32, f32) -> f32,
) -> Option<Channel> {
    let first = parts.into_iter().flatten().next()?;
    let mut all = parts.into_iter().flatten();
    let is_simple = first.interpolation != Interpolation::Cubic
        && all.all(|c| c.times == first.times && c.interpolation == first.interpolation);
    let (times, interpolation) = if is_simple {
        (first.times.clone(), first.interpolation)
    } else {
        (all_times(parts.into_iter().flatten()), Interpolation::Linear)
    };
    let value = |i: usize, t: f32| parts[i].map_or(rests[i], |c: &Channel| c.value(t)[0]);
    let values = times.iter().map(|&t| make(value(0, t), value(1, t))).collect();
    Some(Channel { bone: first.bone, property: first.property, interpolation, times, values })
}

impl Motion {
    pub(crate) fn write_skins(&self, w: &mut Writer) -> Vec<Value> {
        let write = |skin: &GlbSkin| {
            let matrices: Vec<f32> =
                skin.binds.iter().flat_map(|b| Mat4::from(*b).to_cols_array()).collect();
            json!({
                "name": skin.name,
                "joints": skin.joints,
                "inverseBindMatrices": numbers(w, &matrices, 16, "MAT4"),
            })
        };
        self.skins.iter().map(write).collect()
    }

    pub(crate) fn write_clips(&self, w: &mut Writer, lamps: &[Lamp<'_>]) -> Vec<Value> {
        let mut out = Vec::new();
        for clip in &self.clips {
            let (mut samplers, mut channels) = (Vec::new(), Vec::new());
            let mut add = |target: Value, times: &[f32], values: &[f32], width, kind, how| {
                let input = numbers(w, times, 1, "SCALAR");
                let accessor = &mut w.accessors[input];
                accessor["min"] = json!([times.first()]);
                accessor["max"] = json!([times.last()]);
                let output = numbers(w, values, width, kind);
                channels.push(json!({
                    "sampler": samplers.len(), "target": target,
                }));
                samplers.push(json!({
                    "input": input, "output": output, "interpolation": interpolation(how),
                }));
            };
            let of_nodes = clip.channels.iter().filter_map(|(node, c)| {
                let path = match c.property {
                    Property::Translation => "translation",
                    Property::Rotation => "rotation",
                    Property::Scale => "scale",
                    _ => return None,
                };
                Some((json!({"node": node, "path": path}), Cow::Borrowed(c)))
            });
            let of_lamps = lamps.iter().flat_map(|l| l.tracks(&clip.channels));
            let of_lamps = of_lamps.map(|(path, c)| {
                let target = json!({
                    "path": "pointer", "extensions": {POINTER: {"pointer": path}},
                });
                (target, Cow::Owned(c))
            });
            for (target, c) in of_nodes.chain(of_lamps) {
                let kind = match c.width() {
                    1 => "SCALAR",
                    3 => "VEC3",
                    _ => "VEC4",
                };
                if c.interpolation == Interpolation::Cubic && c.times.len() == 1 {
                    // glTF wants two keys for a curve.
                    let value = &c.values[c.width()..2 * c.width()];
                    add(target, &c.times, value, c.width(), kind, Interpolation::Step);
                } else {
                    add(target, &c.times, &c.values, c.width(), kind, c.interpolation);
                }
            }
            for (node, shapes) in &clip.weights {
                if let Some((times, values, how)) = join(shapes) {
                    let target = json!({"node": node, "path": "weights"});
                    add(target, &times, &values, 1, "SCALAR", how);
                }
            }
            // glTF does not allow empty animations.
            if !channels.is_empty() {
                out.push(json!({"name": clip.name, "samplers": samplers, "channels": channels}));
            }
        }
        out
    }
}
