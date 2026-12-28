//! Pieces of the surface that are flattened on their own.

use std::collections::HashMap;

use glam::{Vec2, Vec3};
use slotmap::SecondaryMap;

use crate::mesh::*;
use crate::render_mesh::for_each_triangle;

/// A connected set of faces with its own copy of every vertex, split along seams.
pub struct Chart {
    /// Vertex of each corner.
    corners: Vec<(LoopId, u32)>,
    pub positions: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub triangles: Vec<[u32; 3]>,
    /// Vertices on the outline.
    pub border: Vec<u32>,
    edges: usize,
    faces: usize,
}

struct Union(Vec<u32>);

impl Union {
    fn root(&mut self, mut i: u32) -> u32 {
        while self.0[i as usize] != i {
            self.0[i as usize] = self.0[self.0[i as usize] as usize];
            i = self.0[i as usize];
        }
        i
    }
    fn join(&mut self, a: u32, b: u32) {
        let (a, b) = (self.root(a), self.root(b));
        // The lower number wins, so the result does not depend on the order of joins.
        self.0[a.max(b) as usize] = a.min(b);
    }
}

/// The loop on the other side of an edge that the unwrapping may flatten across.
fn across(mesh: &BMesh, l: LoopId) -> Option<LoopId> {
    let here = &mesh.loops[l];
    let other = here.radial_next;
    let there = &mesh.loops[other];
    let joined = other != l
        && there.radial_next == l
        && there.vert != here.vert
        && !mesh.edges[here.edge].seam;
    joined.then_some(other)
}

/// Splits faces into connected groups with equal keys, in the order of `faces`.
pub fn split<K: PartialEq + Copy>(
    mesh: &BMesh,
    faces: &[FaceId],
    key: impl Fn(FaceId) -> K,
) -> Vec<(Vec<FaceId>, K)> {
    let mut open: SecondaryMap<FaceId, ()> = faces.iter().map(|&f| (f, ())).collect();
    let mut groups = Vec::new();
    let mut stack = Vec::new();
    for &start in faces {
        if open.remove(start).is_none() {
            continue;
        }
        let k = key(start);
        let mut group = Vec::new();
        stack.push(start);
        while let Some(f) = stack.pop() {
            group.push(f);
            for l in mesh.face_loops(f) {
                if let Some(other) = across(mesh, l).map(|l| mesh.loops[l].face)
                    && open.contains_key(other)
                    && key(other) == k
                {
                    open.remove(other);
                    stack.push(other);
                }
            }
        }
        groups.push((group, k));
    }
    groups
}

/// Number of pieces that are connected in UV space.
pub fn split_by_uv(mesh: &BMesh) -> usize {
    let mut open: SecondaryMap<FaceId, ()> = mesh.faces.keys().map(|f| (f, ())).collect();
    let mut stack = Vec::new();
    let mut count = 0;
    for start in mesh.faces.keys() {
        if open.remove(start).is_none() {
            continue;
        }
        count += 1;
        stack.push(start);
        while let Some(f) = stack.pop() {
            for l in mesh.face_loops(f) {
                let here = &mesh.loops[l];
                let there = &mesh.loops[here.radial_next];
                let next = |l: &Loop| mesh.loops[l.next].uv;
                let close = |a: Vec2, b: Vec2| a.abs_diff_eq(b, 1e-6);
                if close(here.uv, next(there))
                    && close(next(here), there.uv)
                    && open.remove(there.face).is_some()
                {
                    stack.push(there.face);
                }
            }
        }
    }
    count
}

/// Assigns every face to one of the six sides of a box. Small islands and jagged outlines are
/// absorbed by their surroundings where the faces still point clearly to that side.
pub fn box_sides(mesh: &BMesh, faces: &[FaceId]) -> SecondaryMap<FaceId, u8> {
    let along = |normal: Vec3, side: u8| {
        let value = normal[usize::from(side / 2)];
        if side & 1 == 0 { value } else { -value }
    };
    let mut normals = SecondaryMap::new();
    let mut sides = SecondaryMap::new();
    for &f in faces {
        let normal = mesh.face_normal(f);
        // Ties, as on a chamfered cube, always go to the first side.
        let best = (1..6u8).fold(0, |best, side| {
            if along(normal, side) > along(normal, best) + 1e-4 { side } else { best }
        });
        normals.insert(f, normal);
        sides.insert(f, best);
    }
    for _ in 0..4 {
        let mut changed = false;
        for &f in faces {
            let mut votes = [0u32; 6];
            for l in mesh.face_loops(f) {
                if let Some(&side) = across(mesh, l).and_then(|l| sides.get(mesh.loops[l].face)) {
                    votes[usize::from(side)] += 1;
                }
            }
            let own = sides[f];
            for side in 0..6u8 {
                // At 60 degrees the projection compresses the face to half its size.
                if votes[usize::from(side)] > votes[usize::from(sides[f])]
                    && along(normals[f], side) > 0.5
                {
                    sides[f] = side;
                }
            }
            changed |= sides[f] != own;
        }
        if !changed {
            break;
        }
    }
    sides
}

impl Chart {
    pub fn new(mesh: &BMesh, faces: &[FaceId]) -> Self {
        let loops: Vec<LoopId> = faces.iter().flat_map(|&f| mesh.face_loops(f)).collect();
        let number: SecondaryMap<LoopId, u32> =
            loops.iter().enumerate().map(|(i, &l)| (l, i as u32)).collect();
        // Corners belong together if the surface continues between them.
        let mut union = Union((0..loops.len() as u32).collect());
        let mut inner_edges = 0;
        let mut outline = Vec::new();
        for (i, &l) in loops.iter().enumerate() {
            let next = |l: LoopId| mesh.loops[l].next;
            match across(mesh, l).filter(|&other| number.contains_key(other)) {
                Some(other) => {
                    union.join(i as u32, number[next(other)]);
                    union.join(number[next(l)], number[other]);
                    inner_edges += 1;
                }
                None => outline.extend([i as u32, number[next(l)]]),
            }
        }
        let mut vertex_of_root = HashMap::new();
        let mut positions = Vec::new();
        let corners: Vec<(LoopId, u32)> = loops
            .iter()
            .enumerate()
            .map(|(i, &l)| {
                let vertex = *vertex_of_root.entry(union.root(i as u32)).or_insert_with(|| {
                    positions.push(mesh.position(mesh.loops[l].vert));
                    positions.len() as u32 - 1
                });
                (l, vertex)
            })
            .collect();
        let mut border: Vec<u32> = outline.into_iter().map(|i| corners[i as usize].1).collect();
        let border_edges = border.len() / 2;
        border.sort_unstable();
        border.dedup();
        let mut triangles = Vec::new();
        for_each_triangle(mesh, faces, |_, t| {
            triangles.push(t.map(|l| corners[number[l] as usize].1));
        });
        Self {
            uvs: vec![Vec2::ZERO; positions.len()],
            corners,
            positions,
            triangles,
            border,
            edges: inner_edges / 2 + border_edges,
            faces: faces.len(),
        }
    }

    /// True if the chart can be laid flat without tearing: one outline and no handles.
    pub fn is_disk(&self) -> bool {
        self.positions.len() as i64 - self.edges as i64 + self.faces as i64 == 1
    }

    /// Projects onto a side of a box, without mirroring.
    pub fn project(&mut self, side: u8) {
        let [u, v] = match side {
            0 => [Vec3::NEG_Z, Vec3::Y],
            1 => [Vec3::Z, Vec3::Y],
            2 => [Vec3::X, Vec3::NEG_Z],
            3 => [Vec3::X, Vec3::Z],
            4 => [Vec3::X, Vec3::Y],
            _ => [Vec3::NEG_X, Vec3::Y],
        };
        for (uv, p) in self.uvs.iter_mut().zip(&self.positions) {
            *uv = Vec2::new(p.dot(u), p.dot(v));
        }
    }

    /// Scales the UVs so that charts cover the square in proportion to their real size.
    pub fn match_surface_area(&mut self) {
        let (mut surface, mut flat) = (0.0, 0.0);
        for t in &self.triangles {
            let [a, b, c] = t.map(|i| self.positions[i as usize]);
            surface += (b - a).cross(c - a).length();
            let [a, b, c] = t.map(|i| self.uvs[i as usize]);
            flat += (b - a).perp_dot(c - a).abs();
        }
        if flat > 0.0 && surface > 0.0 {
            let scale = (surface / flat).sqrt();
            self.uvs.iter_mut().for_each(|uv| *uv *= scale);
        }
    }

    /// Turns the chart to the smallest upright rectangle around it, lying on its longer side,
    /// with its lower left corner at the origin.
    pub fn align(&mut self) {
        let hull = convex_hull(&self.uvs);
        let bounds = |turn: Vec2, points: &[Vec2]| {
            points.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(min, max), p| {
                let p = turn.rotate(*p);
                (min.min(p), max.max(p))
            })
        };
        // The smallest rectangle has a side along an edge of the hull. The unturned chart is
        // tried first and kept unless another direction is clearly better.
        let mut best = (f32::INFINITY, Vec2::X);
        let edges = hull.iter().zip(hull.iter().cycle().skip(1)).map(|(a, b)| *b - *a);
        for direction in std::iter::once(Vec2::X).chain(edges) {
            let Some(direction) = direction.try_normalize() else { continue };
            let turn = Vec2::new(direction.x, -direction.y);
            let (min, max) = bounds(turn, &hull);
            let area = (max - min).element_product();
            if area < best.0 * 0.999 {
                best = (area, turn);
            }
        }
        let (min, max) = bounds(best.1, &hull);
        let upright = max.y - min.y > (max.x - min.x) * 1.001;
        for uv in &mut self.uvs {
            let p = best.1.rotate(*uv) - min;
            *uv = if upright { Vec2::new(max.y - min.y - p.y, p.x) } else { p };
        }
    }

    pub fn size(&self) -> Vec2 {
        self.uvs.iter().fold(Vec2::ZERO, |max, uv| max.max(*uv))
    }

    pub fn store(&self, mesh: &mut BMesh) {
        for &(l, vertex) in &self.corners {
            mesh.loops[l].uv = self.uvs[vertex as usize];
        }
    }
}

/// Andrew's monotone chain, counter-clockwise.
fn convex_hull(points: &[Vec2]) -> Vec<Vec2> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    sorted.dedup();
    if sorted.len() < 3 {
        return sorted;
    }
    let mut hull: Vec<Vec2> = Vec::new();
    let mut half = |points: &mut dyn Iterator<Item = &Vec2>| {
        let start = hull.len();
        for &p in points {
            while let [.., a, b] = hull[start..]
                && (b - a).perp_dot(p - a) <= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    };
    half(&mut sorted.iter());
    half(&mut sorted.iter().rev());
    hull
}
