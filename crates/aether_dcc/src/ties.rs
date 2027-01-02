//! What moves the vertices of a skinned mesh whose topology was edited: bone weights and shapes.
//! Until then only the rig has them. Operators say what each new vertex is made of, and it gets
//! a mixture of the same.

use aether_asset::rig::{PointWeights, Shift, Ties};
use glam::Vec3;
use slotmap::{SecondaryMap, SparseSecondaryMap};

use crate::mesh::*;

#[derive(Clone, Debug, Default)]
pub(crate) struct VertTies {
    /// `None` if the whole mesh follows one bone.
    weights: Option<SecondaryMap<VertId, PointWeights>>,
    /// The number of each shape and the vertices that it moves.
    shifts: Vec<(u16, SparseSecondaryMap<VertId, Vec3>)>,
}

impl VertTies {
    fn new(verts: &[VertId], ties: &Ties) -> Self {
        let weights = (!ties.weights.is_empty())
            .then(|| verts.iter().copied().zip(ties.weights.iter().copied()).collect());
        let shift = |s: &Shift| {
            let points = s.points.iter().map(|&p| verts[p as usize]);
            (s.morph, points.zip(s.by.iter().copied()).collect())
        };
        Self { weights, shifts: ties.shifts.iter().map(shift).collect() }
    }

    fn flat(&self, verts: impl Iterator<Item = VertId> + Clone) -> Ties {
        let weights = self.weights.as_ref().map_or_else(Vec::new, |w| {
            verts.clone().map(|v| PointWeights::or_first(w.get(v))).collect()
        });
        let shift = |(morph, by): &(u16, SparseSecondaryMap<VertId, Vec3>)| {
            let moved = (0..).zip(verts.clone()).filter_map(|(i, v)| Some((i, *by.get(v)?)));
            let (points, by) = moved.filter(|(_, by)| *by != Vec3::ZERO).unzip();
            Shift { morph: *morph, points, by }
        };
        Ties { weights, shifts: self.shifts.iter().map(shift).collect() }
    }

    /// Gives `to` a mixture of what `from` has. Shares may add up to anything above zero.
    fn mix(&mut self, source: Option<&Self>, to: VertId, from: &[(VertId, f32)]) {
        let sum: f32 = from.iter().map(|(_, share)| share.max(0.0)).sum();
        if sum <= 0.0 {
            return;
        }
        let shares = || from.iter().map(|&(v, share)| (v, share.max(0.0) / sum));
        let source = source.unwrap_or(self);
        let weights = source.weights.as_ref().map(|weights| {
            let mut influences: Vec<(u16, f32)> = Vec::with_capacity(4 * from.len());
            let mut most = 4;
            for (v, share) in shares() {
                let w = PointWeights::or_first(weights.get(v));
                most = most.max(w.count());
                for (&bone, &weight) in w.bones.iter().zip(&w.weights).filter(|(_, w)| **w > 0) {
                    let weight = f32::from(weight) * share;
                    match influences.iter_mut().find(|i| i.0 == bone) {
                        Some(known) => known.1 += weight,
                        None => influences.push((bone, weight)),
                    }
                }
            }
            PointWeights::strongest(&mut influences, most)
        });
        let shifts: Vec<Vec3> = source
            .shifts
            .iter()
            .map(|(_, by)| shares().filter_map(|(v, share)| Some(*by.get(v)? * share)).sum())
            .collect();
        if let (Some(all), Some(new)) = (&mut self.weights, weights) {
            all.insert(to, new);
        }
        for ((_, by), new) in self.shifts.iter_mut().zip(shifts) {
            if new != Vec3::ZERO {
                by.insert(to, new);
            }
        }
    }

    pub fn heap_bytes(&self) -> usize {
        let weights =
            self.weights.as_ref().map_or(0, |w| w.capacity() * (size_of::<PointWeights>() + 4));
        weights + self.shifts.iter().map(|(_, by)| by.len() * 24).sum::<usize>()
    }
}

impl BMesh {
    /// The vertices that faces use, in the order in which [`crate::RenderMesh::point_of`]
    /// numbers them.
    fn points(&self) -> impl Iterator<Item = VertId> + Clone + '_ {
        let has_face = |v: &VertId| self.vert_edges(*v).any(|e| self.edges[e].radial.is_some());
        self.verts.keys().filter(has_face)
    }

    pub fn has_ties(&self) -> bool {
        self.ties.is_some()
    }

    /// Whether the mesh itself knows of a point that more than four bones move.
    pub fn has_wide_ties(&self) -> bool {
        let weights = self.ties.as_ref().and_then(|t| t.weights.as_ref());
        weights.is_some_and(|w| w.values().any(|w| w.count() > 4))
    }

    /// What moves each point, if the mesh itself knows.
    pub fn ties(&self) -> Option<Ties> {
        self.ties.as_ref().map(|t| t.flat(self.points()))
    }

    /// Lets the mesh keep what moves its points while they are edited. Returns whether there is
    /// one entry for each point; otherwise nothing changes.
    pub fn set_ties(&mut self, ties: &Ties) -> bool {
        let points: Vec<VertId> = self.points().collect();
        let fits = ties.fits(points.len(), usize::MAX, usize::MAX);
        if fits {
            self.ties = Some(Box::new(VertTies::new(&points, ties)));
        }
        fits
    }

    /// Whether the mesh itself knows how much bones move each vertex.
    pub fn has_weights(&self) -> bool {
        self.ties.as_ref().is_some_and(|t| t.weights.is_some())
    }

    /// The bones that move a vertex.
    pub fn weights_of(&self, v: VertId) -> PointWeights {
        let known = self.ties.as_ref().and_then(|t| t.weights.as_ref()?.get(v));
        PointWeights::or_first(known)
    }

    /// Replaces the weights of all vertices, given in their order, and forgets the shapes of
    /// another rig unless they are kept.
    pub fn set_weights(&mut self, weights: &[PointWeights], keep_shapes: bool) {
        let ties = self.ties.get_or_insert_default();
        if !keep_shapes {
            ties.shifts.clear();
        }
        ties.weights = Some(self.verts.keys().zip(weights.iter().copied()).collect());
        self.touch_positions(&[]);
    }

    pub(crate) fn put_weights(&mut self, new: impl Iterator<Item = (VertId, PointWeights)>) {
        let ties = self.ties.get_or_insert_default();
        let weights = ties
            .weights
            .get_or_insert_with(|| self.verts.keys().map(|v| (v, PointWeights::FIRST)).collect());
        new.for_each(|(v, w)| {
            weights.insert(v, w);
        });
        // What is shown stays, but whoever bends the mesh has to look again.
        self.touch_positions(&[]);
    }

    /// Like [`Self::ties`], for all vertices.
    pub(crate) fn vert_ties(&self) -> Option<Ties> {
        self.ties.as_ref().map(|t| t.flat(self.verts.keys()))
    }

    pub(crate) fn set_vert_ties(&mut self, ties: &Ties) {
        let verts: Vec<VertId> = self.verts.keys().collect();
        self.ties = Some(Box::new(VertTies::new(&verts, ties)));
    }

    /// Takes over the kinds of ties of another mesh, for vertices that are still to be made.
    pub(crate) fn expect_ties_of(&mut self, other: &Self) {
        self.ties = other.ties.as_ref().map(|t| {
            let weights = t.weights.is_some().then(SecondaryMap::new);
            let shifts = t.shifts.iter().map(|(m, _)| (*m, SparseSecondaryMap::new())).collect();
            Box::new(VertTies { weights, shifts })
        });
    }

    /// Lets a new vertex move like a mixture of others.
    pub(crate) fn mix_ties(&mut self, to: VertId, from: &[(VertId, f32)]) {
        if let Some(ties) = &mut self.ties {
            ties.mix(None, to, from);
        }
    }

    /// The same with vertices of another mesh.
    pub(crate) fn mix_ties_of(&mut self, other: &Self, to: VertId, from: &[(VertId, f32)]) {
        if let (Some(ties), Some(other)) = (&mut self.ties, &other.ties) {
            ties.mix(Some(other), to, from);
        }
    }
}

/// How much of `origin`, `a` and `b` is in a point near the corner that they make.
pub(crate) fn shares_in_corner(origin: Vec3, a: Vec3, b: Vec3, p: Vec3) -> [f32; 3] {
    let (u, v, w) = (a - origin, b - origin, p - origin);
    let (uu, uv, vv) = (u.dot(u), u.dot(v), v.dot(v));
    let det = uu * vv - uv * uv;
    if det <= 1e-12 * uu * vv || det <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let s = ((w.dot(u) * vv - w.dot(v) * uv) / det).clamp(0.0, 1.0);
    let t = ((w.dot(v) * uu - w.dot(u) * uv) / det).clamp(0.0, 1.0);
    [(1.0 - s - t).max(0.0), s, t]
}
