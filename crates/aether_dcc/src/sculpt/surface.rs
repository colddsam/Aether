//! The working copy of a mesh while it is sculpted: flat arrays that brushes change in place,
//! without allocating, and that renderers can upload piece by piece.

use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec3;
use slotmap::SecondaryMap;

use super::brush::*;
use super::bvh::Bvh;
use crate::mesh::*;
use crate::render_mesh::RenderMesh;

/// Lists of numbers, one per element, in one allocation.
#[derive(Clone, Debug, Default)]
struct Lists {
    starts: Vec<u32>,
    items: Vec<u32>,
}

impl Lists {
    /// Builds from `(list, item)` pairs.
    fn from_pairs(count: usize, pairs: impl Iterator<Item = (u32, u32)> + Clone) -> Self {
        let mut starts = vec![0u32; count + 1];
        pairs.clone().for_each(|(list, _)| starts[list as usize + 1] += 1);
        for i in 0..count {
            starts[i + 1] += starts[i];
        }
        let mut next = starts.clone();
        let mut items = vec![0; starts[count] as usize];
        for (list, item) in pairs {
            let slot = &mut next[list as usize];
            items[*slot as usize] = item;
            *slot += 1;
        }
        Self { starts, items }
    }
    fn get(&self, i: u32) -> &[u32] {
        let i = i as usize;
        &self.items[self.starts[i] as usize..self.starts[i + 1] as usize]
    }
}

/// Marks elements as seen. Starting over takes no time.
#[derive(Clone, Debug, Default)]
struct Marks {
    seen: Vec<u32>,
    round: u32,
}

impl Marks {
    fn new(count: usize) -> Self {
        Self { seen: vec![0; count], round: 1 }
    }
    fn restart(&mut self) {
        self.round = self.round.wrapping_add(1);
        if self.round == 0 {
            self.seen.fill(0);
            self.round = 1;
        }
    }
    /// True the first time an element is marked in this round.
    fn first(&mut self, i: u32) -> bool {
        let seen = &mut self.seen[i as usize];
        *seen != self.round && {
            *seen = self.round;
            true
        }
    }
}

/// A face corner as shading needs it.
#[derive(Clone, Copy, Debug, Default)]
struct Corner {
    prev: u32,
    next: u32,
    face: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Push {
    offset: Vec3,
    weight_sum: f32,
    weight_max: f32,
}

#[derive(Clone, Copy, Debug)]
struct Grip {
    vertex: u32,
    /// Weight times the mirror signs.
    pull: Vec3,
    weight: f32,
}

#[derive(Clone, Copy, Debug)]
struct Stroke {
    brush: Brush,
    start: Vec3,
    /// Position of the last dab.
    last: Vec3,
}

/// Render vertices are uploaded in blocks of this size.
pub const BLOCK: usize = 256;

#[derive(Clone, Debug)]
pub struct SculptSurface {
    /// Identifies this working copy, so a renderer notices when it is replaced.
    id: u64,
    topology_stamp: u64,
    shape_stamp: u64,
    slots: Vec<u32>,
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    /// Triangles over `positions`.
    triangles: Vec<u32>,
    bvh: Bvh,
    vert_triangles: Lists,
    vert_faces: Lists,
    neighbors: Lists,
    face_verts: Lists,
    /// Twice the area long.
    face_normals: Vec<Vec3>,

    render: RenderMesh,
    /// Render vertices of each vertex.
    copies: Lists,
    /// Corners that share the shading of each render vertex, listed at the first of those that
    /// differ only in UV.
    corner_starts: Vec<u32>,
    corners: Vec<Corner>,
    /// Version at which each block of render vertices last changed.
    block_versions: Vec<u64>,
    version: u64,

    stroke: Option<Stroke>,
    /// Vertices moved by the stroke, and where they were before it.
    touched: Vec<u32>,
    touched_marks: Marks,
    before: Vec<Vec3>,
    grips: Vec<Grip>,

    found: Vec<u32>,
    found_marks: Marks,
    active: Vec<u32>,
    pushes: Vec<Push>,
    face_list: Vec<u32>,
    face_marks: Marks,
    shaded: Vec<u32>,
    shaded_marks: Marks,
    /// Vertices whose render vertices are out of date.
    stale: Vec<u32>,
    stale_marks: Marks,
}

impl SculptSurface {
    /// `triangles` must have been built from `mesh`.
    pub fn new(mesh: &BMesh, triangles: &RenderMesh) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let mut numbers: SecondaryMap<VertId, u32> = SecondaryMap::with_capacity(mesh.vert_count());
        for (i, v) in mesh.verts.keys().enumerate() {
            numbers.insert(v, i as u32);
        }
        let mut face_numbers: SecondaryMap<FaceId, u32> =
            SecondaryMap::with_capacity(mesh.face_count());
        let mut face_verts = Lists { starts: vec![0], items: Vec::new() };
        for (i, f) in mesh.faces.keys().enumerate() {
            face_numbers.insert(f, i as u32);
            face_verts.items.extend(mesh.face_verts(f).map(|v| numbers[v]));
            face_verts.starts.push(face_verts.items.len() as u32);
        }
        let (vert_count, face_count) = (mesh.vert_count(), mesh.face_count());
        let vert_faces = Lists::from_pairs(
            vert_count,
            (0..face_count as u32).flat_map(|f| face_verts.get(f).iter().map(move |&v| (v, f))),
        );

        let mut on_border = vec![false; vert_count];
        for edge in mesh.edges.values() {
            if edge.radial.is_none_or(|l| mesh.loops[l].radial_next == l) {
                edge.verts.iter().for_each(|&v| on_border[numbers[v] as usize] = true);
            }
        }
        // Border vertices only follow the border, so smoothing does not shrink open meshes.
        let border = &on_border;
        let ends: Vec<[u32; 2]> = mesh
            .edges
            .values()
            .map(|e| (e.verts.map(|v| numbers[v]), e.radial))
            .filter(|(_, radial)| radial.is_some())
            .map(|(v, _)| v)
            .collect();
        let neighbors = Lists::from_pairs(
            vert_count,
            ends.iter()
                .flat_map(|&[a, b]| [(a, b), (b, a)])
                .filter(|&(v, other)| !border[v as usize] || border[other as usize]),
        );

        let sources: Vec<u32> = triangles.sources.iter().map(|&v| numbers[v]).collect();
        let indices: Vec<u32> = triangles.indices.iter().map(|&i| sources[i as usize]).collect();
        let vert_triangles = Lists::from_pairs(
            vert_count,
            indices.iter().enumerate().map(|(i, &v)| (v, i as u32 / 3)),
        );
        let copies = Lists::from_pairs(
            vert_count,
            sources.iter().enumerate().map(|(render, &v)| (v, render as u32)),
        );
        let corner_lists = Lists::from_pairs(
            triangles.positions.len(),
            mesh.loops
                .keys()
                .enumerate()
                .map(|(i, l)| (triangles.shading[triangles.corner_vertex(l) as usize], i as u32)),
        );
        let loops: Vec<Corner> = mesh
            .loops
            .values()
            .map(|l| Corner {
                prev: numbers[mesh.loops[l.prev].vert],
                next: numbers[mesh.loops[l.next].vert],
                face: face_numbers[l.face],
            })
            .collect();
        let corners = corner_lists.items.iter().map(|&i| loops[i as usize]).collect();

        let positions: Vec<Vec3> = mesh.verts.values().map(|v| v.position).collect();
        let blocks = triangles.positions.len().div_ceil(BLOCK);
        let mut surface = Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            topology_stamp: mesh.topology_stamp(),
            shape_stamp: mesh.shape_stamp(),
            slots: mesh.verts.keys().map(index_of).collect(),
            normals: vec![Vec3::ZERO; vert_count],
            bvh: Bvh::new(&positions, &indices),
            triangles: indices,
            vert_triangles,
            vert_faces,
            neighbors,
            face_verts,
            face_normals: vec![Vec3::ZERO; face_count],
            render: triangles.clone(),
            copies,
            corner_starts: corner_lists.starts,
            corners,
            block_versions: vec![0; blocks],
            version: 0,
            stroke: None,
            touched: Vec::with_capacity(vert_count),
            touched_marks: Marks::new(vert_count),
            before: positions.clone(),
            grips: Vec::new(),
            found: Vec::with_capacity(vert_count),
            found_marks: Marks::new(vert_count),
            active: Vec::with_capacity(vert_count),
            pushes: vec![Push::default(); vert_count],
            face_list: Vec::with_capacity(face_count),
            face_marks: Marks::new(face_count),
            shaded: Vec::with_capacity(vert_count),
            shaded_marks: Marks::new(vert_count),
            stale: Vec::with_capacity(vert_count),
            stale_marks: Marks::new(vert_count),
            positions,
        };
        surface.reshade_all();
        surface
    }

    pub fn id(&self) -> u64 {
        self.id
    }
    /// The surface as it looks now. Its stamp is out of date.
    pub fn render_mesh(&self) -> &RenderMesh {
        &self.render
    }
    pub fn version(&self) -> u64 {
        self.version
    }
    /// Ranges of render vertices that changed after a version, merged where they touch.
    pub fn changed_since(&self, version: u64) -> impl Iterator<Item = std::ops::Range<usize>> {
        let mut blocks = self.block_versions.iter().map(move |&v| v > version).enumerate();
        let end = self.render.positions.len();
        std::iter::from_fn(move || {
            let (first, _) = blocks.find(|&(_, changed)| changed)?;
            let last = blocks.by_ref().take_while(|&(_, changed)| changed).last();
            let last = last.map_or(first, |(i, _)| i);
            Some(first * BLOCK..((last + 1) * BLOCK).min(end))
        })
    }

    /// Where a local ray hits the surface: the distance in units of `direction`.
    pub fn raycast(&self, origin: Vec3, direction: Vec3) -> Option<f32> {
        let hit =
            self.bvh.raycast(&self.positions, &self.triangles, origin, direction, f32::INFINITY)?;
        Some(hit.t)
    }

    /// Normal of the surface near a point, or zero if it is not near the surface.
    pub fn normal_near(&self, point: Vec3, radius: f32) -> Vec3 {
        let mut sum = Vec3::ZERO;
        self.bvh.for_each_near(point, radius, |t| {
            for &v in &self.triangles[t as usize * 3..][..3] {
                if self.positions[v as usize].distance_squared(point) <= radius * radius {
                    sum += self.normals[v as usize];
                }
            }
        });
        sum.normalize_or_zero()
    }

    /// Whether this is still a copy of the mesh.
    pub fn matches(&self, mesh: &BMesh) -> bool {
        self.shape_stamp == mesh.shape_stamp()
    }

    /// Takes over vertex positions that were changed elsewhere, such as by undo. Returns false
    /// if the topology differs, so a new surface is needed.
    pub fn sync(&mut self, mesh: &BMesh) -> bool {
        if self.topology_stamp != mesh.topology_stamp() {
            return false;
        }
        if self.shape_stamp != mesh.shape_stamp() {
            self.stroke = None;
            self.touched.clear();
            self.touched_marks.restart();
            for (p, vert) in self.positions.iter_mut().zip(mesh.verts.values()) {
                *p = vert.position;
            }
            self.shape_stamp = mesh.shape_stamp();
            self.bvh.mark_all();
            self.bvh.refit(&self.positions, &self.triangles);
            self.reshade_all();
        }
        true
    }

    /// Tells the surface that its finished stroke was applied to the mesh.
    pub fn committed(&mut self, mesh: &BMesh) {
        if self.topology_stamp == mesh.topology_stamp() {
            self.shape_stamp = mesh.shape_stamp();
        }
    }

    // ---- strokes ---------------------------------------------------------------------

    pub fn is_stroking(&self) -> bool {
        self.stroke.is_some()
    }

    /// Starts a stroke at a point on the surface.
    pub fn begin(&mut self, brush: Brush, point: Vec3) -> Result<(), &'static str> {
        brush.validate()?;
        if !point.is_finite() {
            return Err("stroke points must be finite");
        }
        self.cancel();
        self.touched_marks.restart();
        self.stroke = Some(Stroke { brush, start: point, last: point });
        if brush.kind == BrushKind::Grab {
            self.grips.clear();
            for signs in brush.mirrors() {
                self.find(point * signs, brush.radius);
                for &vertex in &self.found {
                    let distance = self.positions[vertex as usize].distance(point * signs);
                    let weight = brush.falloff.weight(distance / brush.radius);
                    if weight > 0.0 {
                        self.grips.push(Grip { vertex, pull: signs * weight, weight });
                    }
                }
            }
        } else {
            self.dab(&brush, point);
        }
        self.flush();
        Ok(())
    }

    /// Continues the stroke to a point. Does not allocate.
    pub fn extend(&mut self, point: Vec3) {
        let Some(mut stroke) = self.stroke.filter(|_| point.is_finite()) else { return };
        if stroke.brush.kind == BrushKind::Grab {
            self.drag(point - stroke.start, stroke.brush.strength);
            self.flush();
            return;
        }
        let spacing = stroke.brush.radius * 0.2;
        let distance = stroke.last.distance(point);
        // A jump across the whole mesh must not freeze the frame.
        let steps = (distance / spacing).min(512.0) as usize;
        if steps > 0 {
            let length = spacing.max(distance / 512.0);
            let step = (point - stroke.last) * (length / distance);
            let from = stroke.last;
            for i in 1..=steps {
                stroke.last = from + step * i as f32;
                self.dab(&stroke.brush, stroke.last);
            }
            self.stroke = Some(stroke);
            self.flush();
        }
    }

    /// Ends the stroke. `None` if it moved nothing.
    pub fn finish(&mut self) -> Option<SculptStroke> {
        let brush = self.stroke.take()?.brush.kind;
        let (positions, before) = (&self.positions, &self.before);
        self.touched.retain(|&v| positions[v as usize] != before[v as usize]);
        // Sorted, so equal strokes give equal commands.
        self.touched.sort_unstable();
        let stroke = SculptStroke {
            brush,
            vertices: self.touched.iter().map(|&v| self.slots[v as usize]).collect(),
            positions: self
                .touched
                .iter()
                .flat_map(|&v| positions[v as usize].to_array())
                .collect(),
        };
        self.touched.clear();
        (!stroke.vertices.is_empty()).then_some(stroke)
    }

    /// Ends the stroke and takes back what it did.
    pub fn cancel(&mut self) {
        if self.stroke.take().is_none() {
            return;
        }
        std::mem::swap(&mut self.active, &mut self.touched);
        for &v in &self.active {
            self.positions[v as usize] = self.before[v as usize];
        }
        self.after_move();
        self.flush();
        self.touched.clear();
    }

    /// Fills `found` with the vertices in a sphere.
    fn find(&mut self, center: Vec3, radius: f32) {
        let Self { bvh, triangles, positions, found, found_marks, .. } = self;
        found.clear();
        found_marks.restart();
        bvh.for_each_near(center, radius, |t| {
            for &v in &triangles[t as usize * 3..][..3] {
                if found_marks.first(v)
                    && positions[v as usize].distance_squared(center) <= radius * radius
                {
                    found.push(v);
                }
            }
        });
    }

    /// Applies the brush once, with all its mirror images.
    fn dab(&mut self, brush: &Brush, point: Vec3) {
        self.active.clear();
        self.shaded_marks.restart();
        for signs in brush.mirrors() {
            self.push(brush, point * signs);
        }
        for i in 0..self.active.len() {
            let v = self.active[i];
            let push = self.pushes[v as usize];
            // Where mirror images overlap, their average keeps the full strength without
            // doubling it, and is itself symmetric.
            let offset = push.offset * (push.weight_max / push.weight_sum);
            self.remember(v);
            self.positions[v as usize] += offset;
        }
        self.after_move();
    }

    fn remember(&mut self, v: u32) {
        if self.touched_marks.first(v) {
            self.before[v as usize] = self.positions[v as usize];
            self.touched.push(v);
        }
    }

    /// Adds the effect of one dab to `pushes`, reading only the state before all of them.
    fn push(&mut self, brush: &Brush, center: Vec3) {
        self.find(center, brush.radius);
        let weight_at = |p: Vec3| brush.falloff.weight(p.distance(center) / brush.radius);
        let (mut normal, mut middle, mut total) = (Vec3::ZERO, Vec3::ZERO, 0.0);
        for &v in &self.found {
            let p = self.positions[v as usize];
            let w = weight_at(p);
            normal += self.normals[v as usize] * w;
            middle += (p - center) * w;
            total += w;
        }
        if total <= 0.0 {
            return;
        }
        let up = if brush.invert { -1.0 } else { 1.0 };
        let normal = normal.normalize_or_zero();
        let middle = center + middle / total;
        let (radius, strength) = (brush.radius, brush.strength);
        for &v in &self.found {
            let i = v as usize;
            let p = self.positions[i];
            let w = weight_at(p);
            if w <= 0.0 {
                continue;
            }
            let offset = match brush.kind {
                BrushKind::Draw => normal * (up * w * strength * radius * 0.1),
                BrushKind::Inflate => self.normals[i] * (up * w * strength * radius * 0.1),
                BrushKind::Clay => {
                    let height = (p - middle).dot(normal) * up;
                    let gap = (radius * 0.2 * strength - height).clamp(0.0, radius * 0.2);
                    normal * (up * w * gap * 0.5)
                }
                BrushKind::Crease => {
                    let aside = (p - center) - normal * (p - center).dot(normal);
                    let w = w * w;
                    normal * (-up * w * strength * radius * 0.1) - aside * (w * strength * 0.2)
                }
                BrushKind::Smooth => {
                    let ring = self.neighbors.get(v);
                    if ring.is_empty() {
                        continue;
                    }
                    let sum: Vec3 = ring.iter().map(|&n| self.positions[n as usize]).sum();
                    (sum / ring.len() as f32 - p) * (w * strength)
                }
                BrushKind::Grab => continue,
            };
            // `shaded_marks` tells which entries of `pushes` belong to this dab.
            if self.shaded_marks.first(v) {
                self.active.push(v);
                self.pushes[i] = Push::default();
            }
            let push = &mut self.pushes[i];
            push.offset += offset;
            push.weight_sum += w;
            push.weight_max = push.weight_max.max(w);
        }
    }

    /// Moves the gripped vertices by an offset from where the stroke found them.
    fn drag(&mut self, offset: Vec3, strength: f32) {
        self.active.clear();
        self.shaded_marks.restart();
        for i in 0..self.grips.len() {
            let Grip { vertex, pull, weight } = self.grips[i];
            if self.shaded_marks.first(vertex) {
                self.active.push(vertex);
                self.pushes[vertex as usize] = Push::default();
                self.remember(vertex);
            }
            let push = &mut self.pushes[vertex as usize];
            push.offset += offset * pull * strength;
            push.weight_sum += weight;
            push.weight_max = push.weight_max.max(weight);
        }
        for &v in &self.active {
            let push = self.pushes[v as usize];
            let offset = push.offset * (push.weight_max / push.weight_sum);
            self.positions[v as usize] = self.before[v as usize] + offset;
        }
        self.after_move();
    }

    // ---- derived data ----------------------------------------------------------------

    /// Updates what brushes read and depends on the vertices in `active`.
    fn after_move(&mut self) {
        self.face_list.clear();
        self.face_marks.restart();
        self.shaded.clear();
        self.shaded_marks.restart();
        for &v in &self.active {
            self.vert_triangles.get(v).iter().for_each(|&t| self.bvh.mark(t));
            for &f in self.vert_faces.get(v) {
                if self.face_marks.first(f) {
                    self.face_list.push(f);
                }
            }
            if self.shaded_marks.first(v) {
                self.shaded.push(v);
            }
        }
        for i in 0..self.face_list.len() {
            let f = self.face_list[i];
            self.shade_face(f);
            for &v in self.face_verts.get(f) {
                if self.shaded_marks.first(v) {
                    self.shaded.push(v);
                }
            }
        }
        for i in 0..self.shaded.len() {
            let v = self.shaded[i];
            self.shade_vertex(v);
            if self.stale_marks.first(v) {
                self.stale.push(v);
            }
        }
        self.bvh.refit(&self.positions, &self.triangles);
    }

    fn reshade_all(&mut self) {
        self.version += 1;
        for f in 0..self.face_normals.len() {
            self.shade_face(f as u32);
        }
        for v in 0..self.positions.len() as u32 {
            self.shade_vertex(v);
            self.update_copies(v);
        }
    }

    fn shade_face(&mut self, f: u32) {
        let ring = self.face_verts.get(f);
        let origin = self.positions[ring[0] as usize];
        let mut sum = Vec3::ZERO;
        let mut a = self.positions[ring[1] as usize] - origin;
        for &v in &ring[2..] {
            let b = self.positions[v as usize] - origin;
            sum += a.cross(b);
            a = b;
        }
        self.face_normals[f as usize] = sum;
    }

    fn shade_vertex(&mut self, v: u32) {
        let faces = self.vert_faces.get(v);
        let sum: Vec3 = faces.iter().map(|&f| self.face_normals[f as usize]).sum();
        self.normals[v as usize] = sum.normalize_or_zero();
    }

    /// Updates the render vertices whose shading changed since the last call.
    fn flush(&mut self) {
        self.version += 1;
        for i in 0..self.stale.len() {
            self.update_copies(self.stale[i]);
        }
        self.stale.clear();
        self.stale_marks.restart();
    }

    fn update_copies(&mut self, v: u32) {
        let here = self.positions[v as usize];
        for &render in self.copies.get(v) {
            let r = render as usize;
            let first = self.render.shading[r] as usize;
            let normal = if first == r {
                let range = self.corner_starts[r] as usize..self.corner_starts[r + 1] as usize;
                self.shade_corners(v, &self.corners[range])
            } else {
                // Copies are listed in order, so the first one is up to date.
                self.render.normals[first]
            };
            self.render.positions[r] = here;
            if normal != Vec3::ZERO {
                self.render.normals[r] = normal;
            }
            self.block_versions[r / BLOCK] = self.version;
        }
    }

    /// The same weighting as in [`RenderMesh::rebuild`], so nothing jumps after a stroke.
    fn shade_corners(&self, v: u32, corners: &[Corner]) -> Vec3 {
        let normal = |c: &Corner| self.face_normals[c.face as usize].normalize_or_zero();
        if let [only] = corners {
            return normal(only);
        }
        let here = self.positions[v as usize];
        let to = |v: u32| (self.positions[v as usize] - here).normalize_or_zero();
        let angle = |c: &Corner| to(c.next).dot(to(c.prev)).clamp(-1.0, 1.0).acos();
        corners.iter().map(|c| normal(c) * angle(c)).sum::<Vec3>().normalize_or_zero()
    }
}
