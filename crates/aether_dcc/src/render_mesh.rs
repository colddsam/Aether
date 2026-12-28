//! Triangles for the GPU and for ray casts, rebuilt from the topology when it changes.

use glam::{Vec2, Vec3};

use crate::mesh::*;

/// A triangulated mesh. Vertices are split between smoothing groups and where UVs differ.
/// Positions never affect the splits, so moving vertices keeps the layout of all buffers.
#[derive(Clone, Debug, Default)]
pub struct RenderMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
    /// The face each triangle came from.
    pub triangle_faces: Vec<FaceId>,
    /// The mesh vertex behind each render vertex.
    pub sources: Vec<VertId>,
    /// [`BMesh::shape_stamp`] of the mesh this was built from.
    pub stamp: u64,
    /// The first render vertex with the same shading: itself, unless only the UV differs.
    pub(crate) shading: Vec<u32>,
    scratch: Scratch,
}

#[derive(Clone, Debug, Default)]
struct Scratch {
    corner_vertex: slotmap::SecondaryMap<LoopId, u32>,
    face_normals: slotmap::SecondaryMap<FaceId, Vec3>,
    fan: Vec<Corner>,
    around: Vec<VertId>,
    cutter: Cutter,
}

/// Reused lists of the triangulation.
#[derive(Clone, Debug, Default)]
struct Cutter {
    polygon: Vec<LoopId>,
    flat: Vec<Vec2>,
    ring: Vec<usize>,
}

#[derive(Clone, Copy, Debug)]
struct Corner {
    id: LoopId,
    /// Representative of the smoothing group, an index into the fan.
    group: usize,
    /// Face normal times the corner's angle.
    weighted: Vec3,
    normal: Vec3,
    render: u32,
}

impl RenderMesh {
    pub fn new(mesh: &BMesh) -> Self {
        let mut out = Self::default();
        out.rebuild(mesh);
        out
    }

    /// Brings the triangles up to date, reusing the existing buffers. If only some vertices
    /// moved since the last call, only their surroundings are updated.
    pub fn rebuild(&mut self, mesh: &BMesh) {
        let (from, moved) = &mesh.moved;
        if self.stamp == *from && *from != 0 && moved.len() * 3 < mesh.vert_count() {
            self.follow_moves(mesh, moved);
            return;
        }
        self.positions.clear();
        self.normals.clear();
        self.uvs.clear();
        self.indices.clear();
        self.triangle_faces.clear();
        self.sources.clear();
        self.shading.clear();
        self.stamp = mesh.shape_stamp();
        let mut scratch = std::mem::take(&mut self.scratch);
        // Undo brings back older keys, which a secondary map refuses to put over newer ones.
        scratch.corner_vertex.clear();
        scratch.face_normals.clear();
        for f in mesh.faces.keys() {
            scratch.face_normals.insert(f, mesh.face_normal(f));
        }
        for v in mesh.verts.keys() {
            self.add_vertex(mesh, v, &mut scratch);
        }
        for f in mesh.faces.keys() {
            let normal = scratch.face_normals[f];
            triangulate(mesh, f, normal, &mut scratch.cutter, |t| {
                self.indices.extend(t.map(|l| scratch.corner_vertex[l]));
                self.triangle_faces.push(f);
            });
        }
        self.scratch = scratch;
    }

    /// Moves the vertices without a [`BMesh`]: render vertex `i` goes to `points[point_of[i]]`.
    /// Smoothing stays the same.
    pub fn deform(&mut self, points: &[Vec3], point_of: &[u32]) {
        for (position, &point) in self.positions.iter_mut().zip(point_of) {
            *position = points[point as usize];
        }
        self.normals.fill(Vec3::ZERO);
        for t in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| self.positions[i as usize]);
            let normal = (b - a).cross(c - a);
            for i in t {
                self.normals[self.shading[*i as usize] as usize] += normal;
            }
        }
        for i in 0..self.normals.len() {
            // Vertices come after the one whose shading they share.
            let shared = self.shading[i] as usize;
            self.normals[i] = if shared == i {
                self.normals[i].try_normalize().unwrap_or(Vec3::Y)
            } else {
                self.normals[shared]
            };
        }
        self.stamp = next_stamp();
    }

    fn follow_moves(&mut self, mesh: &BMesh, moved: &[VertId]) {
        self.stamp = mesh.shape_stamp();
        let mut s = std::mem::take(&mut self.scratch);
        s.around.clear();
        for &v in moved {
            for l in mesh.vert_loops(v) {
                let f = mesh.loops[l].face;
                s.face_normals.insert(f, mesh.face_normal(f));
                s.around.extend(mesh.face_verts(f));
            }
        }
        s.around.sort_unstable();
        s.around.dedup();
        for i in 0..s.around.len() {
            let v = s.around[i];
            Self::gather_fan(mesh, v, &mut s);
            for c in &s.fan {
                let render = s.corner_vertex[c.id] as usize;
                self.positions[render] = mesh.verts[v].position;
                self.normals[render] = c.normal;
            }
        }
        self.scratch = s;
    }

    /// Collects the corners at a vertex, with their smoothing groups and normals.
    fn gather_fan(mesh: &BMesh, v: VertId, s: &mut Scratch) {
        s.fan.clear();
        for id in mesh.vert_loops(v) {
            let l = &mesh.loops[id];
            let here = mesh.verts[v].position;
            let to_next = (mesh.verts[mesh.loops[l.next].vert].position - here).normalize_or_zero();
            let to_prev = (mesh.verts[mesh.loops[l.prev].vert].position - here).normalize_or_zero();
            let angle = to_next.dot(to_prev).clamp(-1.0, 1.0).acos();
            let normal = s.face_normals[l.face];
            let group = s.fan.len();
            s.fan.push(Corner { id, group, weighted: normal * angle, normal, render: 0 });
        }
        // Join corners across smooth edges. Vertices have few corners, so searching is cheap;
        // the loop at this vertex on the far side of an edge is found through the radial cycle.
        for i in 0..s.fan.len() {
            let l = &mesh.loops[s.fan[i].id];
            if !mesh.faces[l.face].smooth {
                continue;
            }
            for (edge, through) in [(l.edge, s.fan[i].id), (mesh.loops[l.prev].edge, l.prev)] {
                let other = mesh.loops[through].radial_next;
                let far = &mesh.loops[other];
                if mesh.edges[edge].sharp
                    || other == through
                    || far.radial_next != through
                    || !mesh.faces[far.face].smooth
                {
                    continue;
                }
                let other = if far.vert == v { other } else { far.next };
                if let Some(j) = s.fan.iter().position(|c| c.id == other) {
                    let (a, b) = (s.fan[i].group, s.fan[j].group);
                    if a != b {
                        s.fan.iter_mut().filter(|c| c.group == b).for_each(|c| c.group = a);
                    }
                }
            }
        }
        for i in 0..s.fan.len() {
            let group = s.fan[i].group;
            let (mut sum, mut members) = (Vec3::ZERO, 0);
            for c in s.fan.iter().filter(|c| c.group == group) {
                sum += c.weighted;
                members += 1;
            }
            if members > 1 {
                s.fan[i].normal = sum.try_normalize().unwrap_or(s.fan[i].normal);
            }
        }
    }

    /// Creates the render vertices of one mesh vertex: one per smoothing group and UV.
    fn add_vertex(&mut self, mesh: &BMesh, v: VertId, s: &mut Scratch) {
        Self::gather_fan(mesh, v, s);
        for i in 0..s.fan.len() {
            let group = s.fan[i].group;
            let uv = mesh.loops[s.fan[i].id].uv;
            let same = s.fan[..i].iter().find(|c| c.group == group && mesh.loops[c.id].uv == uv);
            let render = match same {
                Some(c) => c.render,
                None => {
                    self.positions.push(mesh.verts[v].position);
                    self.normals.push(s.fan[i].normal);
                    self.uvs.push(uv);
                    self.sources.push(v);
                    let new = self.positions.len() as u32 - 1;
                    let twin = s.fan[..i].iter().find(|c| c.group == group);
                    self.shading.push(twin.map_or(new, |c| self.shading[c.render as usize]));
                    new
                }
            };
            s.fan[i].render = render;
            s.corner_vertex.insert(s.fan[i].id, render);
        }
    }

    /// The render vertex of a face corner.
    pub(crate) fn corner_vertex(&self, l: LoopId) -> u32 {
        self.scratch.corner_vertex[l]
    }

    pub fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.triangle_indices().map(|t| t.map(|i| self.positions[i]))
    }

    pub fn triangle_indices(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        self.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| i as usize))
    }
}

/// Visits the corners of every triangle of some faces.
pub(crate) fn for_each_triangle(
    mesh: &BMesh,
    faces: &[FaceId],
    mut visit: impl FnMut(FaceId, [LoopId; 3]),
) {
    let mut cutter = Cutter::default();
    for &f in faces {
        triangulate(mesh, f, mesh.face_normal(f), &mut cutter, |t| visit(f, t));
    }
}

/// Cuts a face into triangles of its corners.
fn triangulate(
    mesh: &BMesh,
    f: FaceId,
    normal: Vec3,
    s: &mut Cutter,
    mut emit: impl FnMut([LoopId; 3]),
) {
    s.polygon.clear();
    s.polygon.extend(mesh.face_loops(f));
    let position = |l: LoopId| mesh.verts[mesh.loops[l].vert].position;
    if let [a, b, c] = *s.polygon {
        emit([a, b, c]);
        return;
    }
    let area = |a, b, c| {
        let (a, b, c) = (position(a), position(b), position(c));
        (b - a).cross(c - a).dot(normal)
    };
    if let [a, b, c, d] = *s.polygon {
        // Cut along the shorter diagonal, unless only the other one stays inside.
        let ac = area(a, b, c).min(area(a, c, d));
        let bd = area(b, c, d).min(area(b, d, a));
        let ac_shorter =
            position(a).distance_squared(position(c)) <= position(b).distance_squared(position(d));
        if (ac > 0.0 && bd > 0.0 && ac_shorter) || (ac > 0.0 && bd <= 0.0) || ac >= bd {
            emit([a, b, c]);
            emit([a, c, d]);
        } else {
            emit([b, c, d]);
            emit([b, d, a]);
        }
        return;
    }
    // Project along the normal, then fan convex polygons and clip ears of concave ones.
    let (u, v) = normal.try_normalize().unwrap_or(Vec3::Y).any_orthonormal_pair();
    let origin = position(s.polygon[0]);
    s.flat.clear();
    s.flat.extend(s.polygon.iter().map(|&l| {
        let p = position(l) - origin;
        Vec2::new(p.dot(u), p.dot(v))
    }));
    let n = s.polygon.len();
    let turn = |a: Vec2, b: Vec2, c: Vec2| (b - a).perp_dot(c - b);
    let convex = (0..n).all(|i| turn(s.flat[i], s.flat[(i + 1) % n], s.flat[(i + 2) % n]) > 0.0);
    if convex {
        for i in 1..n - 1 {
            emit([s.polygon[0], s.polygon[i], s.polygon[i + 1]]);
        }
        return;
    }
    s.ring.clear();
    s.ring.extend(0..n);
    while s.ring.len() > 3 {
        let m = s.ring.len();
        let corner = |i: usize| (s.ring[(i + m - 1) % m], s.ring[i], s.ring[(i + 1) % m]);
        let is_ear = |i: usize| {
            let (a, b, c) = corner(i);
            let (pa, pb, pc) = (s.flat[a], s.flat[b], s.flat[c]);
            turn(pa, pb, pc) > 0.0
                && s.ring.iter().all(|&k| {
                    let p = s.flat[k];
                    k == a
                        || k == b
                        || k == c
                        || turn(pa, pb, p) < 0.0
                        || turn(pb, pc, p) < 0.0
                        || turn(pc, pa, p) < 0.0
                })
        };
        // The ear with the shortest cut gives the best-shaped triangles, but comparing them
        // all is only affordable for small polygons.
        let cut = |i: usize| {
            let (a, _, c) = corner(i);
            s.flat[a].distance_squared(s.flat[c])
        };
        let mut ears = (0..m).filter(|&i| is_ear(i));
        let ear =
            if m > 64 { ears.next() } else { ears.min_by(|&a, &b| cut(a).total_cmp(&cut(b))) };
        // A self-intersecting polygon may have no ear; clip anything so the loop ends.
        let ear = ear.unwrap_or(0);
        let (a, b, c) = corner(ear);
        emit([a, b, c].map(|i| s.polygon[i]));
        s.ring.remove(ear);
    }
    if let [a, b, c] = *s.ring {
        emit([a, b, c].map(|i| s.polygon[i]));
    }
}
