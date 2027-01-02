//! Splits meshes into small clusters of triangles ("meshlets"), and arranges simplified
//! versions of them in a hierarchy, so the GPU can pick detail cluster by cluster.
//!
//! Neighbouring meshlets are simplified in groups whose outer border stays fixed. All meshlets
//! of a group switch to the simplified ones together, which is why no cracks can appear
//! between regions drawn with different detail.

mod gpu;
mod simplify;
mod store;

use std::collections::HashMap;

use aether_core::asset::bytes::{Damaged, Decoder, Encoder};
use aether_core::asset::{BakedMesh, Ties, TriangleMesh};
use aether_core::glam::{Vec3, Vec4};
use bytemuck::{Pod, Zeroable};

use crate::gpu_types::{MoreVertex, Vertex};
use simplify::{Movement, Simplifier};

pub(crate) use gpu::*;
pub(crate) use store::{Arena, MeshletStore, Placed};

/// Fits into the shared memory of a compute workgroup, and into 7 bits.
pub const MAX_VERTICES: usize = 64;
pub const MAX_TRIANGLES: usize = 124;
/// Meshlets that are simplified together.
const GROUP_SIZE: usize = 8;

/// Mirrors `Meshlet` in `/shaders/meshlet_common.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Meshlet {
    /// Centre and radius.
    pub sphere: [f32; 4],
    /// Average normal, and the sine of the widest angle to it. 1 means it faces everywhere.
    pub cone: [f32; 4],
    /// The region that `error` was measured in: the same for all meshlets made from one group.
    pub lod_sphere: [f32; 4],
    pub parent_sphere: [f32; 4],
    /// How far the surface may be from the original.
    pub error: f32,
    /// The same for the meshlets that replace this one. Infinite if there are none.
    pub parent_error: f32,
    pub vertex_offset: u32,
    pub triangle_offset: u32,
    pub vertex_count: u32,
    pub triangle_count: u32,
    /// 0 is the original mesh.
    pub level: u32,
    pub padding: u32,
}

/// A mesh as meshlets. Those of the original mesh come first.
#[derive(Clone, Debug, Default)]
pub struct MeshletMesh {
    pub vertices: Vec<Vertex>,
    /// Second UVs and colours, one for each of `vertices` or none at all.
    pub more: Vec<MoreVertex>,
    /// Indices into `vertices`, by meshlet.
    pub vertex_indices: Vec<u32>,
    /// Three 8-bit indices into the vertices of the meshlet.
    pub triangles: Vec<u32>,
    pub meshlets: Vec<Meshlet>,
    /// How many meshlets make up the original mesh.
    pub full_detail: usize,
    /// No edge is open, so the back of a surface is never visible from outside.
    pub closed: bool,
}

impl MeshletMesh {
    /// The form in which exported games store meshlets.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Encoder::default();
        out.list(&self.vertices).list(&self.more);
        out.list(&self.vertex_indices).list(&self.triangles);
        out.list(&self.meshlets).number(self.full_detail as u32).number(self.closed.into());
        out.finish()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Damaged> {
        let mut from = Decoder::new(bytes);
        let mesh = Self {
            vertices: from.list()?,
            more: from.list()?,
            vertex_indices: from.list()?,
            triangles: from.list()?,
            meshlets: from.list()?,
            full_detail: from.number()? as usize,
            closed: from.number()? != 0,
        };
        from.finish()?;
        let within = |first: u32, count: u32, len: usize, most: usize| {
            (1..=most).contains(&(count as usize)) && first as usize + count as usize <= len
        };
        let is_valid = mesh.full_detail <= mesh.meshlets.len()
            && (mesh.more.is_empty() || mesh.more.len() == mesh.vertices.len())
            && mesh.vertex_indices.iter().all(|&i| (i as usize) < mesh.vertices.len())
            && mesh.meshlets.iter().all(|m| {
                let (vertices, triangles) = (mesh.vertex_indices.len(), mesh.triangles.len());
                within(m.vertex_offset, m.vertex_count, vertices, MAX_VERTICES)
                    && within(m.triangle_offset, m.triangle_count, triangles, MAX_TRIANGLES)
                    && mesh.triangles[m.triangle_offset as usize..][..m.triangle_count as usize]
                        .iter()
                        .all(|t| [0, 8, 16].iter().all(|s| (t >> s & 0xff) < m.vertex_count))
            });
        if is_valid { Ok(mesh) } else { Err(Damaged) }
    }

    /// The meshlets that a mesh was exported with, or new ones if it has none.
    pub fn of_baked(mesh: &BakedMesh) -> Self {
        Self::from_bytes(&mesh.meshlets).unwrap_or_else(|_| build(&mesh.triangles))
    }

    /// The vertices of a meshlet's triangles.
    pub fn corners_of(&self, meshlet: &Meshlet) -> impl Iterator<Item = [u32; 3]> {
        let first = meshlet.triangle_offset as usize;
        let vertices = &self.vertex_indices[meshlet.vertex_offset as usize..];
        self.triangles[first..first + meshlet.triangle_count as usize]
            .iter()
            .map(move |t| [0, 8, 16].map(|shift| vertices[(t >> shift & 0xff) as usize]))
    }
}

type Triangle = [u32; 3];

struct Cluster {
    triangles: Vec<Triangle>,
    lod_sphere: Vec4,
    error: f32,
}

/// The mesh that is being processed, and working memory.
struct Builder<'a> {
    points: &'a [Vec3],
    normals: &'a [Vec3],
    /// The first vertex at the same place, for each vertex.
    places: Vec<u32>,
    /// Scratch by vertex; `u32::MAX` when not in use.
    local: Vec<u32>,
}

pub fn build(mesh: &TriangleMesh) -> MeshletMesh {
    build_with(mesh, None)
}

/// The same for a mesh that bones or shapes move. Keeps detail where neighbouring points move
/// apart. `point_of` tells which point of `ties` each vertex is.
pub fn build_moving(mesh: &TriangleMesh, ties: &Ties, point_of: &[u32]) -> MeshletMesh {
    let points = point_of.iter().max().map_or(0, |&last| last as usize + 1);
    let fits = point_of.len() == mesh.positions.len() && ties.fits(points, usize::MAX, usize::MAX);
    build_with(mesh, fits.then(|| Movement::new(ties, point_of)))
}

fn build_with(mesh: &TriangleMesh, movement: Option<Movement<'_>>) -> MeshletMesh {
    let count = mesh.positions.len();
    let mut first_at = HashMap::with_capacity(count);
    let places = (0..)
        .zip(&mesh.positions)
        .map(|(i, p)| *first_at.entry((*p + 0.0).to_array().map(f32::to_bits)).or_insert(i))
        .collect();
    let mut builder = Builder {
        points: &mesh.positions,
        normals: &mesh.normals,
        places,
        local: vec![u32::MAX; count],
    };
    let triangles: Vec<Triangle> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .filter(|t| {
            let [a, b, c] = t.map(|i| builder.places[i as usize]);
            a != b && b != c && a != c
        })
        .collect();

    let mut out = MeshletMesh {
        vertices: crate::mesh_store::vertices(mesh).collect(),
        more: crate::mesh_store::more_vertices(mesh).collect(),
        closed: is_closed(&triangles, &builder.places, &mesh.positions),
        ..MeshletMesh::default()
    };
    let mut simplifier = Simplifier::new(mesh, movement);
    // Places next to meshlets that nothing replaces must not move any more.
    let mut frozen = vec![false; count];
    let mut current: Vec<Cluster> = builder
        .split(&triangles)
        .into_iter()
        .map(|triangles| {
            let lod_sphere = builder.sphere(&triangles);
            Cluster { triangles, lod_sphere, error: 0.0 }
        })
        .collect();
    let mut level = 0;
    while !current.is_empty() {
        let mut next = Vec::new();
        let groups = builder.groups(&current);
        let mut locked = frozen.clone();
        builder.lock_borders(&current, &groups, &mut locked);
        for group in &groups {
            let merged: Vec<Triangle> =
                group.iter().flat_map(|&c| current[c].triangles.iter().copied()).collect();
            let simplified = (current.len() > 1)
                .then(|| simplifier.reduce(&merged, &builder.places, &locked, merged.len() / 2))
                .filter(|(triangles, _)| {
                    !triangles.is_empty() && triangles.len() * 20 <= merged.len() * 17
                });
            let (parent_sphere, parent_error) = match &simplified {
                Some((_, added)) => {
                    let members = group.iter().map(|&c| &current[c]);
                    let error = members.clone().map(|c| c.error).fold(0.0, f32::max) + added;
                    let sphere = members.map(|c| c.lod_sphere).reduce(around_both);
                    (sphere.unwrap_or_default(), error)
                }
                None => (Vec4::ZERO, f32::INFINITY),
            };
            for &c in group {
                builder.emit(&mut out, &current[c], parent_sphere, parent_error, level);
                if simplified.is_none() {
                    for &v in current[c].triangles.iter().flatten() {
                        frozen[builder.places[v as usize] as usize] = true;
                    }
                }
            }
            if let Some((triangles, _)) = simplified {
                next.extend(builder.split(&triangles).into_iter().map(|triangles| Cluster {
                    triangles,
                    lod_sphere: parent_sphere,
                    error: parent_error,
                }));
            }
        }
        if level == 0 {
            out.full_detail = out.meshlets.len();
        }
        level += 1;
        current = next;
    }
    out
}

/// True if every edge joins exactly two triangles that agree on which side is outside.
fn is_closed(triangles: &[Triangle], places: &[u32], points: &[Vec3]) -> bool {
    let mut edges: HashMap<(u32, u32), i32> = HashMap::with_capacity(triangles.len() * 2);
    let mut volume = 0.0;
    for t in triangles {
        let t = t.map(|i| places[i as usize]);
        let [a, b, c] = t.map(|i| points[i as usize].as_dvec3());
        volume += a.dot(b.cross(c));
        for (from, to) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let count = edges.entry((from, to)).or_insert(0);
            *count += 1;
            if *count > 1 {
                return false;
            }
        }
    }
    volume > 0.0 && edges.keys().all(|(from, to)| edges.contains_key(&(*to, *from)))
}

/// The smallest sphere around two spheres.
fn around_both(a: Vec4, b: Vec4) -> Vec4 {
    let offset = b.truncate() - a.truncate();
    let distance = offset.length();
    if distance + b.w <= a.w {
        return a;
    }
    if distance + a.w <= b.w {
        return b;
    }
    let radius = (distance + a.w + b.w) * 0.5;
    let center = a.truncate() + offset * ((radius - a.w) / distance);
    // Rounding must not leave anything outside.
    center.extend(radius * 1.00001)
}

impl Builder<'_> {
    fn point(&self, vertex: u32) -> Vec3 {
        self.points[vertex as usize]
    }

    /// Ritter's bounding sphere, at most a few percent larger than necessary.
    fn sphere(&self, triangles: &[Triangle]) -> Vec4 {
        let points = || triangles.iter().flatten().map(|&v| self.point(v));
        let Some(start) = points().next() else { return Vec4::ZERO };
        let farthest = |from: Vec3| {
            points().fold(from, |best, p| {
                if p.distance_squared(from) > best.distance_squared(from) { p } else { best }
            })
        };
        let a = farthest(start);
        let b = farthest(a);
        let (mut center, mut radius) = ((a + b) * 0.5, a.distance(b) * 0.5);
        for p in points() {
            let distance = p.distance(center);
            if distance > radius {
                let grown = (radius + distance) * 0.5;
                center += (p - center) * ((grown - radius) / distance);
                radius = grown;
            }
        }
        center.extend(radius * 1.0001)
    }

    fn cone(&self, triangles: &[Triangle]) -> Vec4 {
        let normal = |t: &Triangle| {
            let [a, b, c] = t.map(|v| self.point(v));
            (b - a).cross(c - a).normalize_or_zero()
        };
        let axis = triangles.iter().map(normal).sum::<Vec3>().normalize_or_zero();
        let least = triangles.iter().map(|t| normal(t).dot(axis)).fold(1.0, f32::min);
        // Close to a hemisphere the test would never succeed.
        let sine = if least <= 0.1 { 1.0 } else { (1.0 - least * least).max(0.0).sqrt() };
        axis.extend(sine)
    }

    /// Collects triangles into clusters that respect both limits, growing each one around its
    /// centre.
    fn split(&mut self, triangles: &[Triangle]) -> Vec<Vec<Triangle>> {
        // The triangles around each place.
        let mut used = Vec::new();
        for &v in triangles.iter().flatten() {
            let place = self.places[v as usize];
            if self.local[place as usize] == u32::MAX {
                self.local[place as usize] = used.len() as u32;
                used.push(place);
            }
        }
        let place_of =
            |builder: &Self, v: u32| builder.local[builder.places[v as usize] as usize] as usize;
        let mut starts = vec![0u32; used.len() + 1];
        for &v in triangles.iter().flatten() {
            starts[place_of(self, v) + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut fill = starts.clone();
        let mut around = vec![0u32; triangles.len() * 3];
        for (i, t) in triangles.iter().enumerate() {
            for &v in t {
                let slot = &mut fill[place_of(self, v)];
                around[*slot as usize] = i as u32;
                *slot += 1;
            }
        }

        let center = |t: &Triangle| t.iter().map(|&v| self.point(v)).sum::<Vec3>() / 3.0;
        let normal = |t: &Triangle| {
            let [a, b, c] = t.map(|v| self.point(v));
            (b - a).cross(c - a).normalize_or_zero()
        };
        let mut clusters = Vec::new();
        // 0: free, otherwise 1 + the cluster whose candidate list it is on, or MAX once taken.
        let mut state = vec![0u32; triangles.len()];
        // Triangles not taken yet, by place.
        let mut left: Vec<u32> = starts.windows(2).map(|w| w[1] - w[0]).collect();
        let mut candidates: Vec<u32> = Vec::new();
        let mut vertices: Vec<u32> = Vec::with_capacity(MAX_VERTICES);
        let mut cursor = 0;
        loop {
            // Continue beside the previous cluster, which keeps the leftovers connected.
            // The one with the fewest neighbours would be the hardest to place later.
            let beside = candidates.iter().copied().min_by_key(|&t| {
                triangles[t as usize].iter().map(|&v| left[place_of(self, v)]).sum::<u32>()
            });
            let Some(seed) = beside.or_else(|| {
                while cursor < triangles.len() && state[cursor] == u32::MAX {
                    cursor += 1;
                }
                (cursor < triangles.len()).then_some(cursor as u32)
            }) else {
                break;
            };
            let mark = clusters.len() as u32 + 1;
            candidates.clear();
            candidates.push(seed);
            vertices.clear();
            let mut cluster: Vec<Triangle> = Vec::with_capacity(MAX_TRIANGLES);
            let (mut middle, mut facing) = (Vec3::ZERO, Vec3::ZERO);
            let mut size = 1e-12f32;
            while cluster.len() < MAX_TRIANGLES {
                let mean = middle / cluster.len().max(1) as f32;
                let direction = facing.normalize_or_zero();
                let mut best: Option<(f32, usize, usize)> = None;
                for (slot, &t) in candidates.iter().enumerate() {
                    let corners = &triangles[t as usize];
                    let new = corners.iter().filter(|v| !vertices.contains(v)).count();
                    if vertices.len() + new > MAX_VERTICES {
                        continue;
                    }
                    let away = center(corners).distance_squared(mean) / size;
                    let turned = 1.0 - normal(corners).dot(direction);
                    // Takes the last triangle at a corner along, instead of stranding it.
                    let last = corners.iter().filter(|&&v| left[place_of(self, v)] == 1).count();
                    let score = new as f32 + away * 1.5 + turned * 0.5 - last as f32;
                    if best.is_none_or(|(least, ..)| score < least) {
                        best = Some((score, slot, new));
                    }
                }
                let Some((_, slot, _)) = best else { break };
                let t = candidates.swap_remove(slot);
                state[t as usize] = u32::MAX;
                let corners = triangles[t as usize];
                for v in corners {
                    if !vertices.contains(&v) {
                        vertices.push(v);
                    }
                    let place = place_of(self, v);
                    left[place] -= 1;
                    for &other in &around[starts[place] as usize..starts[place + 1] as usize] {
                        let seen = &mut state[other as usize];
                        if *seen != u32::MAX && *seen != mark {
                            *seen = mark;
                            candidates.push(other);
                        }
                    }
                }
                middle += center(&corners);
                facing += normal(&corners);
                cluster.push(corners);
                let mean = middle / cluster.len() as f32;
                size = size.max(center(&corners).distance_squared(mean));
            }
            clusters.push(cluster);
        }
        for place in used {
            self.local[place as usize] = u32::MAX;
        }
        clusters
    }

    /// Collects neighbouring clusters into groups.
    fn groups(&self, clusters: &[Cluster]) -> Vec<Vec<usize>> {
        // Pairs of clusters by how many places they share.
        let mut uses: Vec<(u32, u32)> = Vec::new();
        for (i, cluster) in clusters.iter().enumerate() {
            let places = cluster.triangles.iter().flatten().map(|&v| self.places[v as usize]);
            uses.extend(places.map(|p| (p, i as u32)));
        }
        uses.sort_unstable();
        uses.dedup();
        let mut shared: HashMap<(u32, u32), u32> = HashMap::new();
        for users in uses.chunk_by(|a, b| a.0 == b.0) {
            for (n, &(_, a)) in users.iter().enumerate() {
                for &(_, b) in &users[n + 1..] {
                    *shared.entry((a, b)).or_default() += 1;
                }
            }
        }
        let mut neighbors: Vec<Vec<(usize, u32)>> = vec![Vec::new(); clusters.len()];
        for ((a, b), count) in shared {
            neighbors[a as usize].push((b as usize, count));
            neighbors[b as usize].push((a as usize, count));
        }
        // Hash maps have no fixed order, but the result must be the same every time.
        neighbors.iter_mut().for_each(|n| n.sort_unstable());

        let mut group_of = vec![usize::MAX; clusters.len()];
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for seed in 0..clusters.len() {
            if group_of[seed] != usize::MAX {
                continue;
            }
            let id = groups.len();
            group_of[seed] = id;
            let mut group = vec![seed];
            while group.len() < GROUP_SIZE {
                let mut best: Option<(u32, usize)> = None;
                for &(candidate, _) in group.iter().flat_map(|&c| &neighbors[c]) {
                    if group_of[candidate] != usize::MAX {
                        continue;
                    }
                    let links = neighbors[candidate].iter().filter(|(n, _)| group_of[*n] == id);
                    let weight = links.map(|(_, count)| count).sum();
                    if best.is_none_or(|(most, _)| weight > most) {
                        best = Some((weight, candidate));
                    }
                }
                let Some((_, next)) = best else { break };
                group_of[next] = id;
                group.push(next);
            }
            if group.len() == 1 {
                // A leftover joins the smallest group beside it.
                let beside = neighbors[seed]
                    .iter()
                    .map(|(n, _)| group_of[*n])
                    .filter(|&g| g != id && g != usize::MAX)
                    .min_by_key(|&g| groups[g].len());
                if let Some(other) = beside {
                    group_of[seed] = other;
                    groups[other].push(seed);
                    continue;
                }
            }
            groups.push(group);
        }
        groups
    }

    /// Marks the places that more than one group uses.
    fn lock_borders(&self, clusters: &[Cluster], groups: &[Vec<usize>], locked: &mut [bool]) {
        let mut owner = vec![usize::MAX; locked.len()];
        for (id, group) in groups.iter().enumerate() {
            for &v in group.iter().flat_map(|&c| clusters[c].triangles.iter().flatten()) {
                let place = self.places[v as usize] as usize;
                if owner[place] == usize::MAX {
                    owner[place] = id;
                } else if owner[place] != id {
                    locked[place] = true;
                }
            }
        }
    }

    fn emit(
        &self,
        out: &mut MeshletMesh,
        cluster: &Cluster,
        parent_sphere: Vec4,
        parent_error: f32,
        level: u32,
    ) {
        let vertex_offset = out.vertex_indices.len();
        let triangle_offset = out.triangles.len() as u32;
        for t in &cluster.triangles {
            let corners = t.map(|v| {
                let known = out.vertex_indices[vertex_offset..].iter().position(|&i| i == v);
                known.unwrap_or_else(|| {
                    out.vertex_indices.push(v);
                    out.vertex_indices.len() - 1 - vertex_offset
                }) as u32
            });
            out.triangles.push(corners[0] | corners[1] << 8 | corners[2] << 16);
        }
        out.meshlets.push(Meshlet {
            sphere: self.sphere(&cluster.triangles).to_array(),
            cone: self.cone(&cluster.triangles).to_array(),
            lod_sphere: cluster.lod_sphere.to_array(),
            parent_sphere: parent_sphere.to_array(),
            error: cluster.error,
            parent_error,
            vertex_offset: vertex_offset as u32,
            triangle_offset,
            vertex_count: (out.vertex_indices.len() - vertex_offset) as u32,
            triangle_count: cluster.triangles.len() as u32,
            level,
            padding: 0,
        });
        debug_assert_eq!(self.normals.len(), self.points.len());
    }
}

#[cfg(test)]
mod tests;
