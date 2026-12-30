//! Writes skins, morph targets and animations of `.glb` files.

use std::collections::BTreeMap;

use aether_asset::rig::{Channel, Interpolation, PointWeights, Property};
use glam::{Affine3A, Mat4, Vec3};
use serde_json::{Value, json};

use crate::glb::{ARRAY_BUFFER, FLOAT, UNSIGNED_INT, Writer, bytes};

const UNSIGNED_SHORT: u32 = 5123;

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
            let short = |four: [u16; 4]| -> [u8; 8] {
                std::array::from_fn(|i| four[i / 2].to_le_bytes()[i % 2])
            };
            for (name, normalized) in [("JOINTS_0", false), ("WEIGHTS_0", true)] {
                let four = |p: &PointWeights| short(if normalized { p.weights } else { p.bones });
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
    /// Only what moves is stored.
    fn write(&self, w: &mut Writer, vertices: usize) -> usize {
        let start = if self.moved.len() < vertices { Vec3::ZERO } else { Vec3::INFINITY };
        let min = self.moved.iter().fold(start, |a, (_, b)| a.min(*b));
        let start = if self.moved.len() < vertices { Vec3::ZERO } else { Vec3::NEG_INFINITY };
        let max = self.moved.iter().fold(start, |a, (_, b)| a.max(*b));
        let mut accessor = json!({
            "componentType": FLOAT, "type": "VEC3", "count": vertices,
            "min": min.to_array(), "max": max.to_array(),
        });
        if !self.moved.is_empty() {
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
    // Different keys are brought together, with more in between for curves.
    let mut times: Vec<f32> = Vec::new();
    for c in shapes.iter().filter_map(|s| s.as_ref().ok()) {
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
    let values = times.iter().flat_map(|&t| {
        shapes.iter().map(move |s| s.as_ref().map_or_else(|rest| *rest, |c| c.value(t)[0]))
    });
    let values = values.collect();
    Some((times, values, Interpolation::Linear))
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

    pub(crate) fn write_clips(&self, w: &mut Writer) -> Vec<Value> {
        let mut out = Vec::new();
        for clip in &self.clips {
            let (mut samplers, mut channels) = (Vec::new(), Vec::new());
            let mut add = |node: usize, path, times: &[f32], values: &[f32], width, kind, how| {
                let input = numbers(w, times, 1, "SCALAR");
                let accessor = &mut w.accessors[input];
                accessor["min"] = json!([times.first()]);
                accessor["max"] = json!([times.last()]);
                let output = numbers(w, values, width, kind);
                channels.push(json!({
                    "sampler": samplers.len(), "target": {"node": node, "path": path},
                }));
                samplers.push(json!({
                    "input": input, "output": output, "interpolation": interpolation(how),
                }));
            };
            for (node, c) in &clip.channels {
                let (path, kind) = match c.property {
                    Property::Translation => ("translation", "VEC3"),
                    Property::Rotation => ("rotation", "VEC4"),
                    Property::Scale => ("scale", "VEC3"),
                    Property::Weight => continue,
                };
                if c.interpolation == Interpolation::Cubic && c.times.len() == 1 {
                    // glTF wants two keys for a curve.
                    let value = &c.values[c.width()..2 * c.width()];
                    add(*node, path, &c.times, value, c.width(), kind, Interpolation::Step);
                } else {
                    add(*node, path, &c.times, &c.values, c.width(), kind, c.interpolation);
                }
            }
            for (node, shapes) in &clip.weights {
                if let Some((times, values, how)) = join(shapes) {
                    add(*node, "weights", &times, &values, 1, "SCALAR", how);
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
