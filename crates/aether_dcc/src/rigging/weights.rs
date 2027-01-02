//! Setting and painting how much bones move the vertices of a mesh.

use aether_asset::rig::PointWeights;
use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::heat::nearest;
use crate::data::packed;
use crate::mesh::*;
use crate::ops::DccError;
use crate::sculpt::Falloff;
use crate::select::resolve;

/// Exact weights of some vertices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct VertexWeights {
    /// Vertex indices, as numbers or as base64 of little-endian 32-bit values.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub vertices: Vec<u32>,
    /// Four numbers for each vertex, stored in the same way. The first two hold four indices
    /// into the bones of the skin, 16 bits each and the low half first; the others hold their
    /// weights, those of zero last, which add up to 65535. If more than four bones move some
    /// vertex, all have eight numbers: four for eight indices, and four for their weights.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub weights: Vec<u32>,
}

fn pack(all: &[PointWeights]) -> Vec<u32> {
    let width = PointWeights::width(all);
    let pair = |two: &[u16; 2]| u32::from(two[0]) | (u32::from(two[1]) << 16);
    let lists = all.iter().flat_map(|w| [&w.bones, &w.weights]);
    lists.flat_map(|list| list[..width].as_chunks::<2>().0).map(pair).collect()
}

fn unpack(words: &[u32]) -> PointWeights {
    let (bones, weights) = words.split_at(words.len() / 2);
    let all = |words: &[u32]| {
        std::array::from_fn(|i| words.get(i / 2).map_or(0, |w| (w >> (16 * (i % 2))) as u16))
    };
    PointWeights { bones: all(bones), weights: all(weights) }
}

/// What a weight brush does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PaintWeights {
    /// Give the bone more, and all others less.
    #[default]
    Add,
    /// Give the bone less, and those that already move the vertex more.
    Subtract,
    /// Even out the weights of all bones.
    Smooth,
}

impl PaintWeights {
    pub const ALL: [Self; 3] = [Self::Add, Self::Subtract, Self::Smooth];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Smooth => "Smooth",
        }
    }
}

const fn half() -> f32 {
    0.5
}

/// A weight brush moved along a path. Going over a place twice in one stroke does no more than
/// once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WeightStroke {
    #[serde(default)]
    pub brush: PaintWeights,
    /// In the mesh's local units.
    pub radius: f32,
    /// From 0 to 1.
    #[serde(default = "half")]
    pub strength: f32,
    #[serde(default)]
    pub falloff: Falloff,
    /// Local positions on the surface, which the brush passes in straight lines.
    #[cfg_attr(feature = "schema", schemars(with = "Vec<[f32; 3]>"))]
    pub points: Vec<Vec3>,
}

/// How to change the weights of one bone. Those of a vertex always add up to one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum WeightEdit {
    Paint(WeightStroke),
    /// Give the bone this weight, from 0 to 1, on the selected vertices, or on all if none is
    /// selected.
    Set {
        weight: f32,
    },
}

impl WeightStroke {
    const MOST_POINTS: usize = 10_000;

    fn check(&self) -> Result<(), DccError> {
        if !self.radius.is_finite() || self.radius <= 0.0 {
            return Err("the brush radius must be greater than 0".into());
        }
        if !(0.0..=1.0).contains(&self.strength) {
            return Err("the brush strength must be between 0 and 1".into());
        }
        if self.points.is_empty() || self.points.len() > Self::MOST_POINTS {
            return Err("a stroke needs from 1 to 10000 points".into());
        }
        if self.points.iter().any(|p| !p.is_finite()) {
            return Err("stroke points must be finite".into());
        }
        Ok(())
    }

    /// How much the stroke does at a place.
    fn amount(&self, p: Vec3) -> f32 {
        let far = |line: [Vec3; 2]| nearest(line, p).distance_squared(p);
        let start = self.points[0].distance_squared(p);
        let squared = self.points.windows(2).map(|w| far([w[0], w[1]])).fold(start, f32::min);
        if squared >= self.radius * self.radius {
            return 0.0;
        }
        self.strength * self.falloff.weight(squared.sqrt() / self.radius)
    }
}

/// The influences on a vertex as numbers from 0 to 1.
fn shares(w: &PointWeights) -> impl Iterator<Item = (u16, f32)> {
    let all = std::iter::zip(w.bones, w.weights);
    all.filter(|(_, w)| *w > 0).map(|(b, w)| (b, f32::from(w) / 65535.0))
}

/// Moves the weight of a bone towards a value. `other` takes what no bone would have.
fn give(w: &PointWeights, bone: &[u16], other: Option<u16>, to: f32, amount: f32) -> PointWeights {
    let old: f32 = shares(w).filter(|(b, _)| bone.contains(b)).map(|(_, w)| w).sum();
    let new = old + (to - old) * amount;
    let left = 1.0 - old;
    let mut all: Vec<(u16, f32)> = shares(w).filter(|(b, _)| !bone.contains(b)).collect();
    if left > 1e-5 {
        all.iter_mut().for_each(|(_, w)| *w *= (1.0 - new) / left);
    } else if let Some(other) = other {
        all = vec![(other, 1.0 - new)];
    }
    all.push((bone[0], new));
    PointWeights::strongest(&mut all, w.count().max(4))
}

/// Works out new weights without changing the mesh. `bone` are the indices that a bone has in
/// the skin, and `other` is the one that takes over where nothing else moves a vertex.
pub fn edit_weights(
    mesh: &BMesh,
    bone: &[u16],
    other: Option<u16>,
    edit: &WeightEdit,
) -> Result<VertexWeights, DccError> {
    if bone.is_empty() {
        return Err("the skin does not know this bone".into());
    }
    let (mut vertices, mut weights) = (Vec::new(), Vec::new());
    let mut change = |v: VertId, new: PointWeights| {
        if new != mesh.weights_of(v) {
            vertices.push(index_of(v));
            weights.push(new);
        }
    };
    match edit {
        WeightEdit::Set { weight } => {
            if !(0.0..=1.0).contains(weight) {
                return Err("a weight must be between 0 and 1".into());
            }
            let all = mesh.selected_verts().next().is_none();
            for (v, _) in mesh.verts().filter(|(_, vert)| all || vert.selected) {
                change(v, give(&mesh.weights_of(v), bone, other, *weight, 1.0));
            }
        }
        WeightEdit::Paint(stroke) => {
            stroke.check()?;
            let mut reached = false;
            for (v, vert) in mesh.verts() {
                let amount = stroke.amount(vert.position);
                if amount <= 0.0 {
                    continue;
                }
                reached = true;
                let old = mesh.weights_of(v);
                let new = match stroke.brush {
                    PaintWeights::Add => give(&old, bone, other, 1.0, amount),
                    PaintWeights::Subtract => give(&old, bone, other, 0.0, amount),
                    PaintWeights::Smooth => even_out(mesh, v, &old, amount),
                };
                change(v, new);
            }
            if !reached && stroke.strength > 0.0 {
                return Err("no vertex is within reach of the brush: its points must lie on the \
                            mesh, in local space"
                    .into());
            }
        }
    }
    Ok(VertexWeights { vertices, weights: pack(&weights) })
}

/// Goes from the weights of a vertex towards the average of its neighbours.
fn even_out(mesh: &BMesh, v: VertId, old: &PointWeights, amount: f32) -> PointWeights {
    let mut all: Vec<(u16, f32)> = shares(old).map(|(b, w)| (b, w * (1.0 - amount))).collect();
    let across = |e: EdgeId| {
        let [a, b] = mesh.edges[e].verts;
        if a == v { b } else { a }
    };
    let count = mesh.vert_edges(v).count();
    if count == 0 {
        return *old;
    }
    let mut most = old.count().max(4);
    for next in mesh.vert_edges(v).map(across) {
        let near = mesh.weights_of(next);
        most = most.max(near.count());
        for (bone, weight) in shares(&near) {
            let weight = weight * amount / count as f32;
            match all.iter_mut().find(|i| i.0 == bone) {
                Some(known) => known.1 += weight,
                None => all.push((bone, weight)),
            }
        }
    }
    PointWeights::strongest(&mut all, most)
}

impl VertexWeights {
    /// Sets the weights and returns those before.
    pub(crate) fn apply(&self, mesh: &mut BMesh) -> Result<Self, DccError> {
        let count = self.vertices.len();
        let width = if self.weights.len() == 8 * count { 8 } else { 4 };
        if self.weights.len() != width * count || has_duplicates(&self.vertices) {
            return Err(
                "give four or eight numbers for each of a list of different vertices".into()
            );
        }
        let weights: Vec<PointWeights> = self.weights.chunks_exact(width).map(unpack).collect();
        // Whoever bends the mesh stops at the first weight of zero.
        let is_fine = |w: &PointWeights| {
            w.weights.windows(2).all(|w| w[0] > 0 || w[1] == 0)
                && w.weights.iter().map(|&w| u32::from(w)).sum::<u32>() == 65535
        };
        if !weights.iter().all(is_fine) {
            return Err("weights must add up to 65535, with those of zero at the end".into());
        }
        let verts = resolve(&mesh.verts, &self.vertices, "vertex")?;
        let before: Vec<_> = verts.iter().map(|&v| mesh.weights_of(v)).collect();
        mesh.put_weights(verts.iter().copied().zip(weights));
        Ok(Self { vertices: self.vertices.clone(), weights: pack(&before) })
    }
}
