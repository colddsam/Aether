//! Splits a mesh with hollows into convex pieces.
//!
//! The mesh becomes a lattice of points that are inside or outside. How concave a piece is, is
//! the number of points outside of the mesh but inside the convex hull of the piece. The most
//! concave piece is cut in two along the plane that leaves the least of that, until little is
//! left. The final hulls come from the triangles themselves, so flat sides stay exact.

#[cfg(feature = "editing")]
use aether_core::dcc::{BMesh, RenderMesh};
use glam::{Mat3, Vec3};

use crate::hull::Hull;

/// Points of the lattice along the longest side.
const RESOLUTION: f32 = 36.0;
/// Pieces are convex enough once this share of the mesh's volume is wrong.
const TOLERANCE: f32 = 0.01;
/// Planes that are tried along each axis before looking closer at the best.
const TRIES: usize = 8;

/// Splits a mesh into at most `max_pieces` convex hulls that cover it together.
#[cfg(feature = "editing")]
pub fn decompose(mesh: &BMesh, max_pieces: usize) -> Vec<Hull> {
    let mesh = RenderMesh::new(mesh);
    decompose_triangles(&mesh.positions, &mesh.indices, max_pieces)
}

/// The same for plain triangles.
pub fn decompose_triangles(positions: &[Vec3], indices: &[u32], max_pieces: usize) -> Vec<Hull> {
    let triangles = indices.as_chunks::<3>().0;
    let whole = || Hull::new(positions).into_iter().collect();
    if max_pieces <= 1 || triangles.is_empty() {
        return whole();
    }
    // Cuts run along the large flat sides.
    let axes = main_directions(positions, triangles);
    let points: Vec<Vec3> = positions.iter().map(|&p| axes.transpose() * p).collect();
    let Some(lattice) = Lattice::new(&points, triangles) else { return whole() };
    let total = lattice.solid.iter().filter(|s| **s).count();
    if total == 0 {
        return whole();
    }

    let first = Piece { min: [0; 3], max: lattice.size, concavity: 0, done: false };
    let concavity = lattice.concavity(&first);
    let mut pieces = vec![Piece { concavity, ..first }];
    let enough = (total as f32 * TOLERANCE) as usize;
    while pieces.len() < max_pieces {
        let worst = (0..pieces.len())
            .filter(|&i| !pieces[i].done && pieces[i].concavity > enough)
            .max_by_key(|&i| pieces[i].concavity);
        let Some(i) = worst else { break };
        match lattice.best_cut(&pieces[i]) {
            Some([a, b]) => {
                pieces[i] = a;
                pieces.push(b);
            }
            None => pieces[i].done = true,
        }
    }

    let mut hulls = Vec::with_capacity(pieces.len());
    let mut inside = Vec::new();
    for piece in &pieces {
        inside.clear();
        let min: [f32; 3] = std::array::from_fn(|k| lattice.edge(k, piece.min[k]));
        let max: [f32; 3] = std::array::from_fn(|k| lattice.edge(k, piece.max[k]));
        for t in triangles {
            clip(t.map(|i| points[i as usize]), Vec3::from(min), Vec3::from(max), &mut inside);
        }
        inside.iter_mut().for_each(|p| *p = axes * *p);
        hulls.extend(Hull::new(&inside));
    }
    if hulls.is_empty() { whole() } else { hulls }
}

/// Three perpendicular directions: that with the most area facing it first.
fn main_directions(positions: &[Vec3], triangles: &[[u32; 3]]) -> Mat3 {
    let mut sides: Vec<(Vec3, f32)> = Vec::new();
    for t in triangles {
        let [a, b, c] = t.map(|i| positions[i as usize]);
        let cross = (b - a).cross(c - a);
        let Some(normal) = cross.try_normalize() else { continue };
        let known = sides.iter_mut().find(|(n, _)| n.dot(normal).abs() > 0.999);
        if let Some((_, area)) = known {
            *area += cross.length();
        } else if sides.len() < 256 {
            // Round meshes have no main direction, so more are of no use.
            sides.push((normal, cross.length()));
        }
    }
    let largest = |sides: &mut dyn Iterator<Item = &(Vec3, f32)>| {
        sides.max_by(|a, b| a.1.total_cmp(&b.1)).map(|s| s.0)
    };
    let x = largest(&mut sides.iter()).unwrap_or(Vec3::X);
    let y = largest(&mut sides.iter().filter(|(n, _)| n.dot(x).abs() < 0.01));
    let y = y.unwrap_or_else(|| x.any_orthonormal_vector());
    let y = y.reject_from_normalized(x).normalize();
    Mat3::from_cols(x, y, x.cross(y))
}

/// A box of the lattice.
#[derive(Clone, Copy)]
struct Piece {
    min: [usize; 3],
    /// Not included.
    max: [usize; 3],
    concavity: usize,
    done: bool,
}

struct Lattice {
    size: [usize; 3],
    origin: Vec3,
    step: f32,
    solid: Vec<bool>,
    /// Coordinates of the mesh's vertices along each axis, sorted.
    levels: [Vec<f32>; 3],
}

impl Lattice {
    fn new(points: &[Vec3], triangles: &[[u32; 3]]) -> Option<Self> {
        let bounds =
            aether_core::Aabb::from_points(triangles.iter().flatten().map(|&i| points[i as usize]));
        let size = bounds.max - bounds.min;
        let step = size.max_element() / RESOLUTION;
        if !(step > 1e-9 && step.is_finite()) {
            return None;
        }
        let count = size.to_array().map(|s| ((s / step).ceil() as usize).max(1));
        // The lattice is centred, so that symmetric meshes are cut evenly.
        let extent = Vec3::from(count.map(|c| c as f32)) * step;
        let origin = bounds.center() - extent * 0.5;
        let levels = [0, 1, 2].map(|k| {
            let mut all: Vec<f32> = points.iter().map(|p| p[k]).collect();
            all.sort_by(f32::total_cmp);
            all.dedup_by(|a, b| (*a - *b).abs() < step * 0.01);
            all
        });
        let cells = count.iter().product();
        let mut out = Self { size: count, origin, step, solid: vec![false; cells], levels };
        if is_closed(points, triangles) {
            out.fill_closed(points, triangles);
        } else {
            out.fill_open(points, triangles);
        }
        Some(out)
    }

    fn index(&self, [x, y, z]: [usize; 3]) -> usize {
        (z * self.size[1] + y) * self.size[0] + x
    }

    fn center(&self, axis: usize, i: usize) -> f32 {
        self.origin[axis] + (i as f32 + 0.5) * self.step
    }

    /// Where a cut before cell `i` is: at a vertex of the mesh if there is one close by.
    fn edge(&self, axis: usize, i: usize) -> f32 {
        if i == 0 {
            return f32::MIN;
        }
        if i == self.size[axis] {
            return f32::MAX;
        }
        let at = self.origin[axis] + i as f32 * self.step;
        let levels = &self.levels[axis];
        let k = levels.partition_point(|l| *l < at);
        let near = [k.checked_sub(1), Some(k)].into_iter().flatten().filter_map(|k| levels.get(k));
        let near = near.copied().min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()));
        near.filter(|l| (l - at).abs() < self.step * 0.75).unwrap_or(at)
    }

    /// Counts how often lines along X go into and out of the surface.
    fn fill_closed(&mut self, points: &[Vec3], triangles: &[[u32; 3]]) {
        let columns = self.size[1] * self.size[2];
        let mut crossings: Vec<Vec<(f32, i32)>> = vec![Vec::new(); columns];
        // Slightly off the centre, so that lines rarely meet an edge.
        let shift = [0.0, self.step * 0.013, self.step * 0.0071];
        for t in triangles {
            let [a, b, c] = t.map(|i| points[i as usize]);
            let normal = (b - a).cross(c - a);
            if normal.x == 0.0 {
                continue;
            }
            let (min, max) = (a.min(b).min(c), a.max(b).max(c));
            let range = |k: usize| {
                let of = |v: f32| (v - self.origin[k] - shift[k]) / self.step - 0.5;
                let first = of(min[k]).ceil().max(0.0) as usize;
                first..((of(max[k]).floor() + 1.0).max(0.0) as usize).min(self.size[k])
            };
            for z in range(2) {
                for y in range(1) {
                    let (py, pz) = (self.center(1, y) + shift[1], self.center(2, z) + shift[2]);
                    let side =
                        |p: Vec3, q: Vec3| (q.y - p.y) * (pz - p.z) - (q.z - p.z) * (py - p.y);
                    let sides = [side(a, b), side(b, c), side(c, a)];
                    if sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0) {
                        let x = a.x - (normal.y * (py - a.y) + normal.z * (pz - a.z)) / normal.x;
                        let turn = if normal.x < 0.0 { 1 } else { -1 };
                        crossings[z * self.size[1] + y].push((x, turn));
                    }
                }
            }
        }
        for (column, list) in crossings.iter_mut().enumerate() {
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut depth, mut next) = (0, 0);
            for x in 0..self.size[0] {
                let at = self.center(0, x);
                while next < list.len() && list[next].0 <= at {
                    depth += list[next].1;
                    next += 1;
                }
                self.solid[column * self.size[0] + x] = depth != 0;
            }
        }
    }

    /// Marks cells on the surface and those that cannot be reached from outside.
    fn fill_open(&mut self, points: &[Vec3], triangles: &[[u32; 3]]) {
        for t in triangles {
            let [a, b, c] = t.map(|i| points[i as usize]);
            let longest = (b - a).length().max((c - a).length()).max((c - b).length());
            let n = (longest / self.step * 2.0).ceil().clamp(1.0, 200.0) as usize;
            for i in 0..=n {
                for j in 0..=n - i {
                    let p = a + (b - a) * (i as f32 / n as f32) + (c - a) * (j as f32 / n as f32);
                    let cell = ((p - self.origin) / self.step).to_array();
                    let cell =
                        std::array::from_fn(|k| (cell[k].max(0.0) as usize).min(self.size[k] - 1));
                    let index = self.index(cell);
                    self.solid[index] = true;
                }
            }
        }
        let mut outside = vec![false; self.solid.len()];
        let mut open: Vec<[usize; 3]> = Vec::new();
        let mut visit = |cell: [usize; 3], open: &mut Vec<[usize; 3]>| {
            let index = self.index(cell);
            if !self.solid[index] && !outside[index] {
                outside[index] = true;
                open.push(cell);
            }
        };
        let [sx, sy, sz] = self.size;
        for z in 0..sz {
            for y in 0..sy {
                for x in 0..sx {
                    if x == 0 || y == 0 || z == 0 || x + 1 == sx || y + 1 == sy || z + 1 == sz {
                        visit([x, y, z], &mut open);
                    }
                }
            }
        }
        while let Some(cell) = open.pop() {
            for k in 0..3 {
                for up in [false, true] {
                    let mut next = cell;
                    if up && cell[k] + 1 < self.size[k] {
                        next[k] += 1;
                    } else if !up && cell[k] > 0 {
                        next[k] -= 1;
                    }
                    visit(next, &mut open);
                }
            }
        }
        for (solid, outside) in self.solid.iter_mut().zip(outside) {
            *solid = !outside;
        }
    }

    /// Points outside of the mesh but inside the hull of the part in a box.
    fn concavity(&self, piece: &Piece) -> usize {
        let mut ends = Vec::new();
        let mut solid = 0;
        for z in piece.min[2]..piece.max[2] {
            for y in piece.min[1]..piece.max[1] {
                let row = self.index([0, y, z]);
                let row = &self.solid[row + piece.min[0]..row + piece.max[0]];
                let Some(first) = row.iter().position(|s| *s) else { continue };
                let last = row.iter().rposition(|s| *s).unwrap_or(first);
                solid += row.iter().filter(|s| **s).count();
                let (y, z) = (y as f32, z as f32);
                ends.push(Vec3::new((piece.min[0] + first) as f32, y, z));
                if last != first {
                    ends.push(Vec3::new((piece.min[0] + last) as f32, y, z));
                }
            }
        }
        let Some(hull) = Hull::new(&ends) else { return 0 };
        let mut inside = 0;
        for z in piece.min[2]..piece.max[2] {
            for y in piece.min[1]..piece.max[1] {
                // Where the line along X runs through the hull.
                let (mut from, mut to) = (piece.min[0] as f32, piece.max[0] as f32 - 1.0);
                for f in &hull.faces {
                    let room = f.offset - f.normal.y * y as f32 - f.normal.z * z as f32 + 1e-3;
                    if f.normal.x > 1e-6 {
                        to = to.min(room / f.normal.x);
                    } else if f.normal.x < -1e-6 {
                        from = from.max(room / f.normal.x);
                    } else if room < 0.0 {
                        to = f32::MIN;
                    }
                }
                inside += ((to + 1e-3).floor() - (from - 1e-3).ceil() + 1.0).max(0.0) as usize;
            }
        }
        inside.saturating_sub(solid)
    }

    /// Cuts a piece where the least concavity is left. `None` if it is a single point.
    fn best_cut(&self, piece: &Piece) -> Option<[Piece; 2]> {
        let mut best: Option<(f32, usize, [Piece; 2])> = None;
        let mut attempt = |axis: usize, at: usize| {
            let (mut a, mut b) = (*piece, *piece);
            (a.max[axis], b.min[axis]) = (at, at);
            (a.concavity, b.concavity) = (self.concavity(&a), self.concavity(&b));
            // A ring only gets better with its second cut. Until then, and among equals, the
            // middle is best.
            let middle = (piece.min[axis] + piece.max[axis]) as f32 * 0.5;
            let half = (piece.max[axis] - piece.min[axis]) as f32 * 0.5;
            let off = (at as f32 - middle).abs() / half;
            let score = (a.concavity + b.concavity) as f32 + off * piece.concavity as f32 * 0.1;
            if best.as_ref().is_none_or(|b| score < b.0) {
                best = Some((score, at, [a, b]));
                return true;
            }
            false
        };
        let mut chosen = None;
        for axis in 0..3 {
            let (min, max) = (piece.min[axis], piece.max[axis]);
            let stride = (max - min).div_ceil(TRIES).max(1);
            for at in (min + 1..max).step_by(stride) {
                if attempt(axis, at) {
                    chosen = Some((axis, at, stride));
                }
            }
        }
        // Closer around the best one.
        let (axis, at, mut stride) = chosen?;
        let mut at = at;
        while stride > 1 {
            stride = stride.div_ceil(2);
            for next in [at.saturating_sub(stride), at + stride] {
                if next > piece.min[axis] && next < piece.max[axis] && attempt(axis, next) {
                    at = next;
                }
            }
            if stride == 1 {
                break;
            }
        }
        best.map(|(_, _, parts)| parts)
    }
}

/// Whether every edge has a triangle on both sides.
fn is_closed(points: &[Vec3], triangles: &[[u32; 3]]) -> bool {
    let key = |i: u32| points[i as usize].to_array().map(|v| (v + 0.0).to_bits());
    let mut edges = Vec::with_capacity(triangles.len() * 3);
    for &[a, b, c] in triangles {
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let (p, q) = (key(p), key(q));
            edges.push(if p < q { (p, q, true) } else { (q, p, false) });
        }
    }
    edges.sort_unstable();
    edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).all(|same| {
        let forward = same.iter().filter(|e| e.2).count();
        forward * 2 == same.len()
    })
}

/// Adds the corners of the part of a triangle that is inside a box.
fn clip(triangle: [Vec3; 3], min: Vec3, max: Vec3, out: &mut Vec<Vec3>) {
    let mut ring = [Vec3::ZERO; 12];
    ring[..3].copy_from_slice(&triangle);
    let mut count = 3;
    for axis in 0..3 {
        for (sign, limit) in [(1.0, min[axis]), (-1.0, -max[axis])] {
            let height = |p: Vec3| p[axis] * sign - limit;
            let mut next = [Vec3::ZERO; 12];
            let mut kept = 0;
            for i in 0..count {
                let (p, q) = (ring[i], ring[(i + 1) % count]);
                let (from, to) = (height(p), height(q));
                if from >= 0.0 {
                    next[kept] = p;
                    kept += 1;
                }
                if (from >= 0.0) != (to >= 0.0) {
                    let mut cut = p + (q - p) * (from / (from - to));
                    cut[axis] = limit * sign;
                    next[kept] = cut;
                    kept += 1;
                }
            }
            (ring, count) = (next, kept);
            if count == 0 {
                return;
            }
        }
    }
    // What only touches a cut belongs to the other side of it.
    let touches = |axis: usize, limit: f32| {
        let near = 1e-5 * limit.abs().max(1.0);
        ring[..count].iter().all(|p| (p[axis] - limit).abs() <= near)
    };
    if !(0..3).any(|axis| touches(axis, min[axis]) || touches(axis, max[axis])) {
        out.extend_from_slice(&ring[..count]);
    }
}

#[cfg(test)]
mod tests {
    use aether_core::Primitive;

    use super::*;

    /// An L of three unit cubes, turned so that no side lies along an axis.
    fn l_shape(turn: Mat3) -> (Vec<Vec3>, Vec<u32>) {
        let outline = [(0, 0), (2, 0), (2, 1), (1, 1), (1, 2), (0, 2)];
        let at = |i: usize, z: f32| {
            let (x, y) = outline[i % 6];
            turn * Vec3::new(x as f32, y as f32, z)
        };
        let points: Vec<Vec3> = (0..12).map(|i| at(i, (i / 6) as f32)).collect();
        let mut indices = Vec::new();
        for [a, b, c] in [[0u32, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 5]] {
            indices.extend([a, c, b, a + 6, b + 6, c + 6]);
        }
        for i in 0..6u32 {
            let j = (i + 1) % 6;
            indices.extend([i, j, j + 6, i, j + 6, i + 6]);
        }
        (points, indices)
    }

    #[test]
    fn an_l_becomes_two_boxes() {
        for turn in [Mat3::IDENTITY, Mat3::from_rotation_y(0.4) * Mat3::from_rotation_x(0.7)] {
            let (points, indices) = l_shape(turn);
            let hulls = decompose_triangles(&points, &indices, 16);
            assert_eq!(hulls.len(), 2);
            let volume: f32 = hulls.iter().map(Hull::volume).sum();
            assert!((volume - 3.0).abs() < 0.01, "{volume}");
            assert!(hulls.iter().all(|h| h.faces.len() == 6));
            // The notch stays free, and the rest is covered.
            let inside = |p: Vec3| hulls.iter().any(|h| h.height(turn * p).0 < 0.0);
            assert!(!inside(Vec3::new(1.1, 1.1, 0.5)));
            assert!(inside(Vec3::new(1.9, 0.9, 0.5)) && inside(Vec3::new(0.1, 1.9, 0.5)));
        }
    }

    #[test]
    fn convex_meshes_stay_whole_and_a_ring_keeps_its_hole() {
        for p in [Primitive::Cube, Primitive::Sphere, Primitive::Capsule, Primitive::Cone] {
            assert_eq!(decompose(&p.shape().build().unwrap(), 16).len(), 1, "{p:?}");
        }
        let torus = decompose(&Primitive::Torus.shape().build().unwrap(), 16);
        assert!((4..=16).contains(&torus.len()), "{}", torus.len());
        assert!(torus.iter().all(|h| h.height(Vec3::ZERO).0 > 0.1));
        let volume: f32 = torus.iter().map(Hull::volume).sum();
        let exact = 2.0 * std::f32::consts::PI.powi(2) * 0.375 * 0.125 * 0.125;
        assert!((0.9..1.5).contains(&(volume / exact)), "{}", volume / exact);
        // A box without its lid has no inside, but its floor and walls stay apart.
        let mut cup = Primitive::Cube.shape().build().unwrap();
        let top = cup.faces().map(|(f, _)| f).find(|f| cup.face_normal(*f).y > 0.9).unwrap();
        cup.kill_face(top).unwrap();
        let cup = decompose(&cup, 16);
        assert!(cup.iter().all(|h| h.height(Vec3::new(0.0, 0.2, 0.0)).0 > 0.2), "{}", cup.len());
    }
}
