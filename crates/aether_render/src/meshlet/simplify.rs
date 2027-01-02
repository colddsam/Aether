//! Edge collapse guided by quadric error metrics (Garland and Heckbert 1997). Vertices only
//! ever move onto others, so simplified meshlets can use the vertices of the original mesh.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use aether_core::asset::rig::PointWeights;
use aether_core::asset::{Ties, TriangleMesh};
use aether_core::glam::{DVec3, Vec2, Vec3, Vec4};

use super::Triangle;

/// Sum of squared distances to a set of planes, weighted by area.
#[derive(Clone, Copy, Default)]
struct Quadric {
    xx: f64,
    xy: f64,
    xz: f64,
    yy: f64,
    yz: f64,
    zz: f64,
    x: f64,
    y: f64,
    z: f64,
    c: f64,
    weight: f64,
}

impl Quadric {
    fn plane(normal: DVec3, point: DVec3, weight: f64) -> Self {
        let (n, d) = (normal, -normal.dot(point));
        Self {
            xx: n.x * n.x * weight,
            xy: n.x * n.y * weight,
            xz: n.x * n.z * weight,
            yy: n.y * n.y * weight,
            yz: n.y * n.z * weight,
            zz: n.z * n.z * weight,
            x: n.x * d * weight,
            y: n.y * d * weight,
            z: n.z * d * weight,
            c: d * d * weight,
            weight,
        }
    }

    fn add(&mut self, o: &Self) {
        self.xx += o.xx;
        self.xy += o.xy;
        self.xz += o.xz;
        self.yy += o.yy;
        self.yz += o.yz;
        self.zz += o.zz;
        self.x += o.x;
        self.y += o.y;
        self.z += o.z;
        self.c += o.c;
        self.weight += o.weight;
    }

    /// Mean squared distance of a point from the planes.
    fn error(&self, p: DVec3) -> f64 {
        let sum = p.x * (self.xx * p.x + 2.0 * (self.xy * p.y + self.xz * p.z + self.x))
            + p.y * (self.yy * p.y + 2.0 * (self.yz * p.z + self.y))
            + p.z * (self.zz * p.z + 2.0 * self.z)
            + self.c;
        if self.weight > 0.0 { sum.max(0.0) / self.weight } else { 0.0 }
    }
}

struct Collapse {
    /// Order of preference; `error` alone is the geometric part.
    cost: f64,
    error: f64,
    from: u32,
    to: u32,
    /// Versions of both ends when this was computed.
    versions: [u32; 2],
}

impl PartialEq for Collapse {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Collapse {}
impl PartialOrd for Collapse {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Collapse {
    /// The cheapest is the greatest, as `BinaryHeap` returns that first.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| (other.from, other.to).cmp(&(self.from, self.to)))
    }
}

/// How bones and shapes move each vertex.
pub struct Movement<'a> {
    ties: &'a Ties,
    point_of: &'a [u32],
    /// Shapes that move each point, in the order of their numbers, and how far.
    shifts: Vec<Vec<(u16, Vec3)>>,
}

impl<'a> Movement<'a> {
    /// `ties` must fit the points.
    pub fn new(ties: &'a Ties, point_of: &'a [u32]) -> Self {
        let mut shifts = Vec::new();
        if !ties.shifts.is_empty() {
            let count = point_of.iter().max().map_or(0, |&last| last as usize + 1);
            shifts.resize(count, Vec::new());
            for shift in &ties.shifts {
                for (&point, &by) in shift.points.iter().zip(&shift.by) {
                    shifts[point as usize].push((shift.morph, by));
                }
            }
            shifts.iter_mut().for_each(|s| s.sort_by_key(|(morph, _)| *morph));
        }
        Self { ties, point_of, shifts }
    }

    /// Whether two vertices always move alike.
    fn is_same(&self, a: u32, b: u32) -> bool {
        let [a, b] = [a, b].map(|v| self.point_of[v as usize] as usize);
        self.ties.weights.get(a) == self.ties.weights.get(b)
            && self.shifts.get(a) == self.shifts.get(b)
    }

    /// Roughly how far off a vertex is if three others with these shares stand in for it, when
    /// bones turn by a radian or a shape shows in full. `size` is how far away those are.
    fn off(&self, vertex: u32, corners: [(u32, f32); 3], size: f32) -> f32 {
        let point = |v: u32| self.point_of[v as usize] as usize;
        let parts = corners.map(|(v, share)| (point(v), share));
        let all = parts.into_iter().chain([(point(vertex), -1.0)]);
        let mut turned = 0.0;
        if !self.ties.weights.is_empty() {
            // Of four points.
            let mut sums = [(0u16, 0.0f32); 4 * PointWeights::MOST];
            let mut count = 0;
            for (p, share) in all.clone() {
                let w = &self.ties.weights[p];
                for (&bone, &weight) in w.bones.iter().zip(&w.weights).take(w.count()) {
                    let known = sums[..count].iter().position(|(b, _)| *b == bone);
                    let slot = known.unwrap_or(count);
                    count = count.max(slot + 1);
                    sums[slot] = (bone, sums[slot].1 + share * f32::from(weight) / 65535.0);
                }
            }
            // What one bone gains, others lose.
            turned = sums[..count].iter().map(|(_, sum)| sum.abs()).sum::<f32>() * 0.5 * size;
        }
        let mut shifted = 0.0f32;
        if !self.shifts.is_empty() {
            for &(morph, _) in all.clone().flat_map(|(p, _)| &self.shifts[p]) {
                let of = |(p, share): (usize, f32)| {
                    let list = &self.shifts[p];
                    let by = list.binary_search_by_key(&morph, |(m, _)| *m);
                    by.map_or(Vec3::ZERO, |i| list[i].1 * share)
                };
                shifted = shifted.max(all.clone().map(of).sum::<Vec3>().length());
            }
        }
        turned.max(shifted)
    }
}

/// Shares of the corners at the place in a triangle that is closest to a point
/// (Ericson 2005, 5.1.5).
fn closest([a, b, c]: [Vec3; 3], p: Vec3) -> [f32; 3] {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [1.0 - v, v, 0.0];
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 >= d3 && d5 >= d6 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, 1.0 - w, w];
    }
    let scale = 1.0 / (va + vb + vc);
    [1.0 - (vb + vc) * scale, vb * scale, vc * scale]
}

/// Reduces small sets of triangles. A "place" is a position, which can have several vertices
/// with different normals or UVs.
pub struct Simplifier<'a> {
    points: &'a [Vec3],
    normals: &'a [Vec3],
    uvs: &'a [Vec2],
    /// Empty if the mesh has none.
    colors: &'a [Vec4],
    movement: Option<Movement<'a>>,
    /// Local index of each place, or `u32::MAX`.
    local: Vec<u32>,
    places: Vec<u32>,
    quadrics: Vec<Quadric>,
    /// Planes through open edges. Kept apart, so that large areas do not outweigh them.
    borders: Vec<Quadric>,
    /// Places that are gone, by the triangle that is there now. Only for meshes that move.
    inside: Vec<Vec<u32>>,
    /// The same between calls, by the vertices of the triangle.
    gone: HashMap<Triangle, Vec<u32>>,
    versions: Vec<u32>,
    /// Living triangles around each local place.
    around: Vec<Vec<u32>>,
    heap: BinaryHeap<Collapse>,
}

impl<'a> Simplifier<'a> {
    pub fn new(mesh: &'a TriangleMesh, movement: Option<Movement<'a>>) -> Self {
        Self {
            points: &mesh.positions,
            normals: &mesh.normals,
            uvs: &mesh.uvs,
            colors: &mesh.colors,
            movement,
            local: vec![u32::MAX; mesh.positions.len()],
            places: Vec::new(),
            quadrics: Vec::new(),
            borders: Vec::new(),
            inside: Vec::new(),
            gone: HashMap::new(),
            versions: Vec::new(),
            around: Vec::new(),
            heap: BinaryHeap::new(),
        }
    }

    /// Collapses edges until at most `target` triangles are left, or nothing more is possible.
    /// Returns the triangles and how far they may be from the given ones.
    pub fn reduce(
        &mut self,
        triangles: &[Triangle],
        place_of: &[u32],
        locked: &[bool],
        target: usize,
    ) -> (Vec<Triangle>, f32) {
        let mut triangles: Vec<Triangle> = triangles.to_vec();
        self.places.clear();
        self.heap.clear();
        for &v in triangles.iter().flatten() {
            let place = place_of[v as usize] as usize;
            if self.local[place] == u32::MAX {
                self.local[place] = self.places.len() as u32;
                self.places.push(place as u32);
            }
        }
        let count = self.places.len();
        self.quadrics.clear();
        self.quadrics.resize(count, Quadric::default());
        self.borders.clear();
        self.borders.resize(count, Quadric::default());
        self.versions.clear();
        self.versions.resize(count, 0);
        self.around.iter_mut().for_each(Vec::clear);
        self.around.resize_with(count.max(self.around.len()), Vec::new);

        if self.movement.is_some() {
            self.inside.iter_mut().for_each(Vec::clear);
            self.inside.resize_with(triangles.len().max(self.inside.len()), Vec::new);
            for (inside, t) in self.inside.iter_mut().zip(&triangles) {
                *inside = self.gone.remove(t).unwrap_or_default();
            }
        }

        // Coordinates near zero keep the quadrics precise.
        let origin = self.places.first().map_or(Vec3::ZERO, |&p| self.points[p as usize]);
        let at = |points: &[Vec3], place: u32| (points[place as usize] - origin).as_dvec3();
        let mut edges: Vec<(u32, u32, u32)> = Vec::with_capacity(triangles.len() * 3);
        for (i, t) in triangles.iter().enumerate() {
            let place = t.map(|v| self.local[place_of[v as usize] as usize]);
            let [a, b, c] = place.map(|p| at(self.points, self.places[p as usize]));
            let cross = (b - a).cross(c - a);
            let area = cross.length();
            for (n, &p) in place.iter().enumerate() {
                self.around[p as usize].push(i as u32);
                if area > 0.0 {
                    self.quadrics[p as usize].add(&Quadric::plane(cross / area, a, area));
                }
                let next = place[(n + 1) % 3];
                edges.push((p.min(next), p.max(next), i as u32));
            }
        }
        // Open edges get a plane across the surface, which keeps outlines in shape.
        edges.sort_unstable();
        for same in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let &[(p, q, triangle)] = same else { continue };
            let [a, b] = [p, q].map(|p| at(self.points, self.places[p as usize]));
            let corners =
                triangles[triangle as usize].map(|v| at(self.points, place_of[v as usize]));
            let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
            let side = normal.cross(b - a).normalize_or_zero();
            let plane = Quadric::plane(side, a, a.distance(b));
            self.borders[p as usize].add(&plane);
            self.borders[q as usize].add(&plane);
        }
        edges.dedup_by_key(|e| (e.0, e.1));
        for (p, q, _) in edges {
            self.consider(p, q, origin, &triangles, place_of, locked);
            self.consider(q, p, origin, &triangles, place_of, locked);
        }

        let mut alive = triangles.len();
        let mut worst = 0.0f64;
        let mut beside = Vec::new();
        while alive > target {
            let Some(collapse) = self.heap.pop() else { break };
            let (from, to) = (collapse.from as usize, collapse.to as usize);
            if collapse.versions != [self.versions[from], self.versions[to]]
                || !self.is_safe(from, to, &triangles, place_of)
            {
                continue;
            }
            worst = worst.max(collapse.error);
            let moved = self.wedges(from, to, &triangles, place_of);
            let mut ring = std::mem::take(&mut self.around[from]);
            let mut gone = Vec::new();
            if self.movement.is_some() {
                gone.push(self.places[from]);
                ring.iter().for_each(|&t| gone.append(&mut self.inside[t as usize]));
            }
            for &t in &ring {
                let corners = &mut triangles[t as usize];
                let local = corners.map(|v| self.local[place_of[v as usize] as usize] as usize);
                if local.contains(&to) {
                    alive -= 1;
                    for p in local.into_iter().filter(|&p| p != from) {
                        self.around[p].retain(|&other| other != t);
                    }
                    *corners = [u32::MAX; 3];
                } else {
                    for corner in corners.iter_mut() {
                        if let Some((_, new)) = moved.iter().find(|(old, _)| old == corner) {
                            *corner = *new;
                        }
                    }
                    self.around[to].push(t);
                }
            }
            for place in gone {
                let left = ring.iter().filter(|&&t| triangles[t as usize][0] != u32::MAX);
                let of = |t: u32| triangles[t as usize].map(|v| place_of[v as usize]);
                let nearest = left
                    .map(|&t| (self.nearest(of(t), place).0, t))
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((_, t)) = nearest {
                    self.inside[t as usize].push(place);
                }
            }
            ring.clear();
            self.around[from] = ring;
            let quadric = self.quadrics[from];
            self.quadrics[to].add(&quadric);
            let border = self.borders[from];
            self.borders[to].add(&border);
            self.versions[from] = u32::MAX;
            self.versions[to] += 1;
            self.ring(to, &triangles, place_of, &mut beside);
            for &p in &beside {
                self.consider(p, to as u32, origin, &triangles, place_of, locked);
                self.consider(to as u32, p, origin, &triangles, place_of, locked);
            }
        }
        for &place in &self.places {
            self.local[place as usize] = u32::MAX;
        }
        for (inside, t) in self.inside.iter_mut().zip(&triangles) {
            if t[0] != u32::MAX && !inside.is_empty() {
                self.gone.entry(*t).or_default().append(inside);
            }
        }
        triangles.retain(|t| t[0] != u32::MAX);
        (triangles, worst.sqrt() as f32)
    }

    /// How far a place is from a triangle (squared), and the shares of the corners there.
    fn nearest(&self, corners: Triangle, place: u32) -> (f32, [f32; 3]) {
        let (at, p) = (corners.map(|c| self.points[c as usize]), self.points[place as usize]);
        let shares = closest(at, p);
        let found = at[0] * shares[0] + at[1] * shares[1] + at[2] * shares[2];
        (found.distance_squared(p), shares)
    }

    /// How far off the triangles around `from` are once it has become `to` and everything
    /// moves: the most at any vertex that is or was there.
    fn off_after(&self, from: usize, to: usize, triangles: &[Triangle], place_of: &[u32]) -> f32 {
        let Some(movement) = &self.movement else { return 0.0 };
        let [p, q] = [from, to].map(|i| self.places[i]);
        let around = || self.around[from].iter();
        let old = |t: u32| triangles[t as usize].map(|v| place_of[v as usize]);
        let gone = || around().flat_map(|&t| self.inside[t as usize].iter().copied()).chain([p]);
        let corners = around().flat_map(|&t| old(t));
        if corners.chain(gone()).all(|other| movement.is_same(p, other)) {
            return 0.0;
        }
        let new = |&t: &u32| {
            let corners = old(t);
            (!corners.contains(&q)).then(|| corners.map(|c| if c == p { q } else { c }))
        };
        let mut worst = 0.0f32;
        for place in gone() {
            let found = around().filter_map(new).map(|corners| {
                let (distance, shares) = self.nearest(corners, place);
                (distance, corners, shares)
            });
            if let Some((_, corners, shares)) = found.min_by(|a, b| a.0.total_cmp(&b.0)) {
                let at = self.points[place as usize];
                let away = corners.map(|c| self.points[c as usize].distance(at));
                let size = away.into_iter().fold(0.0, f32::max);
                let parts = std::array::from_fn(|i| (corners[i], shares[i]));
                worst = worst.max(movement.off(place, parts, size));
            }
        }
        worst
    }

    /// The places that share an edge with `place`.
    fn ring(&self, place: usize, triangles: &[Triangle], place_of: &[u32], out: &mut Vec<u32>) {
        out.clear();
        for &t in &self.around[place] {
            let corners = triangles[t as usize].map(|v| self.local[place_of[v as usize] as usize]);
            out.extend(corners.into_iter().filter(|&p| p as usize != place));
        }
        out.sort_unstable();
        out.dedup();
    }

    /// Which vertex at `to` replaces each vertex at `from`.
    fn wedges(
        &self,
        from: usize,
        to: usize,
        triangles: &[Triangle],
        place_of: &[u32],
    ) -> Vec<(u32, u32)> {
        let vertices_at = |place: usize| {
            let wanted = self.places[place];
            self.around[place]
                .iter()
                .flat_map(|&t| triangles[t as usize])
                .filter(move |&v| place_of[v as usize] == wanted)
        };
        let mut moved: Vec<(u32, u32)> = Vec::new();
        for old in vertices_at(from) {
            if moved.iter().any(|(known, _)| *known == old) {
                continue;
            }
            // Where a triangle has both, it says which belong together.
            let paired = self.around[from].iter().find_map(|&t| {
                let corners = triangles[t as usize];
                corners.contains(&old).then_some(())?;
                corners.into_iter().find(|&v| place_of[v as usize] == self.places[to])
            });
            let new = paired.or_else(|| {
                vertices_at(to).min_by(|&a, &b| {
                    self.difference(old, a).total_cmp(&self.difference(old, b)).then(a.cmp(&b))
                })
            });
            moved.push((old, new.unwrap_or(old)));
        }
        moved
    }

    /// How different two vertices are shaded, from 0 to about 3.
    fn difference(&self, a: u32, b: u32) -> f32 {
        let (a, b) = (a as usize, b as usize);
        1.0 - self.normals[a].dot(self.normals[b])
            + self.uvs[a].distance(self.uvs[b]).min(1.0) * 0.25
            + self.color_difference(a, b) * 0.5
    }

    /// From 0 to 1.
    fn color_difference(&self, a: usize, b: usize) -> f32 {
        let [Some(a), Some(b)] = [a, b].map(|i| self.colors.get(i)) else { return 0.0 };
        (*a - *b).abs().max_element().min(1.0)
    }

    fn consider(
        &mut self,
        from: u32,
        to: u32,
        origin: Vec3,
        triangles: &[Triangle],
        place_of: &[u32],
        locked: &[bool],
    ) {
        let (p, q) = (from as usize, to as usize);
        if locked[self.places[p] as usize] {
            return;
        }
        let [start, end] = [p, q].map(|i| self.points[self.places[i] as usize]);
        let mut sum = self.quadrics[p];
        sum.add(&self.quadrics[q]);
        let mut border = self.borders[p];
        border.add(&self.borders[q]);
        let place = (end - origin).as_dvec3();
        let mut error = sum.error(place).max(border.error(place));
        if self.movement.is_some() {
            let off = self.off_after(p, q, triangles, place_of);
            error = error.max(f64::from(off * off));
        }
        // Also avoids changes that only show in the shading, such as across a hard edge.
        let moved = self.wedges(p, q, triangles, place_of);
        let shading = moved.iter().map(|&(a, b)| self.difference(a, b)).fold(0.0, f32::max);
        let length = f64::from(start.distance_squared(end));
        // Paint moves as far as the vertex does, as much as the two differ.
        let paint = moved.iter().map(|&(a, b)| self.color_difference(a as usize, b as usize));
        let paint = f64::from(paint.fold(0.0, f32::max));
        error = error.max(length * paint * paint);
        let cost = error + length * f64::from(shading * shading) * 0.05 + length * 1e-6;
        let versions = [self.versions[p], self.versions[q]];
        self.heap.push(Collapse { cost, error, from, to, versions });
    }

    /// Whether the surface stays intact: nothing flips over, and no two sheets merge.
    fn is_safe(&self, from: usize, to: usize, triangles: &[Triangle], place_of: &[u32]) -> bool {
        let (mut near, mut far) = (Vec::new(), Vec::new());
        self.ring(from, triangles, place_of, &mut near);
        self.ring(to, triangles, place_of, &mut far);
        let common = near.iter().filter(|p| far.binary_search(p).is_ok()).count();
        let mut joined = 0;
        let target = self.points[self.places[to] as usize];
        for &t in &self.around[from] {
            let corners = triangles[t as usize].map(|v| place_of[v as usize]);
            if corners.contains(&self.places[to]) {
                joined += 1;
                continue;
            }
            let [a, b, c] = corners.map(|p| self.points[p as usize]);
            let before = (b - a).cross(c - a);
            let [a, b, c] = corners
                .map(|p| if p == self.places[from] { target } else { self.points[p as usize] });
            let after = (b - a).cross(c - a);
            if before.dot(after) <= 0.25 * before.length() * after.length() {
                return false;
            }
        }
        common == joined
    }
}
