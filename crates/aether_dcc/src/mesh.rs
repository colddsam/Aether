//! The topology kernel: a radial-edge BMesh in generational arenas.
//!
//! Three intrusive cycles connect the elements, so no element owns a heap allocation:
//! - the *disk* cycle links the edges around a vertex,
//! - the *radial* cycle links the loops (face corners) that use an edge, any number of them,
//! - the *face* cycle links the loops of a face.

use aether_asset::next_stamp;
use glam::{Vec2, Vec3};
use slotmap::{Key, SlotMap, new_key_type};
use thiserror::Error;

use crate::corners::{Corner, MoreCorners};

new_key_type! {
    pub struct VertId;
    pub struct EdgeId;
    pub struct LoopId;
    pub struct FaceId;
}

/// The arena slot of a key: a short number, unique among the live elements of one kind.
pub fn index_of(key: impl Key) -> u32 {
    key.data().as_ffi() as u32
}

#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub position: Vec3,
    pub selected: bool,
    /// Any edge of the disk cycle; `None` for an isolated vertex.
    pub(crate) edge: Option<EdgeId>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DiskLink {
    pub prev: EdgeId,
    pub next: EdgeId,
}

#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub(crate) verts: [VertId; 2],
    /// Neighbours in the disk cycles of `verts[0]` and `verts[1]`.
    pub(crate) disk: [DiskLink; 2],
    /// Any loop of the radial cycle; `None` for a wire edge.
    pub(crate) radial: Option<LoopId>,
    pub selected: bool,
    /// Cut line for UV unwrapping.
    pub seam: bool,
    /// Splits smooth shading.
    pub sharp: bool,
}

impl Edge {
    pub fn verts(&self) -> [VertId; 2] {
        self.verts
    }
    pub fn other(&self, v: VertId) -> VertId {
        if self.verts[0] == v { self.verts[1] } else { self.verts[0] }
    }
    fn side(&self, v: VertId) -> usize {
        usize::from(self.verts[0] != v)
    }
}

/// A face corner. Its edge runs from its vertex to the vertex of the next loop.
#[derive(Clone, Copy, Debug)]
pub struct Loop {
    pub vert: VertId,
    pub edge: EdgeId,
    pub face: FaceId,
    pub next: LoopId,
    pub prev: LoopId,
    pub radial_next: LoopId,
    pub radial_prev: LoopId,
    /// The first set of UVs. [`BMesh::corner_values`] gives the rest.
    pub uv: Vec2,
}

#[derive(Clone, Copy, Debug)]
pub struct Face {
    pub(crate) first: LoopId,
    pub(crate) len: u32,
    pub selected: bool,
    pub smooth: bool,
}

impl Face {
    /// Number of corners.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.len as usize
    }
    pub fn first_loop(&self) -> LoopId {
        self.first
    }
}

#[derive(Clone, Debug, Error, PartialEq)]
pub enum TopologyError {
    #[error("an edge needs two different vertices")]
    DegenerateEdge,
    #[error("an edge between these vertices already exists")]
    DuplicateEdge,
    #[error("a face needs at least 3 different vertices")]
    DegenerateFace,
    #[error("a face with these vertices already exists")]
    DuplicateFace,
    #[error("the vertices are not two unconnected corners of one face")]
    CannotSplitFace,
    #[error("the element does not exist")]
    Missing,
    #[error("broken topology: {0}")]
    Invalid(&'static str),
}

/// What part of the mesh the selection tools work on.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SelectMode {
    #[default]
    Vertex,
    Edge,
    Face,
}

#[derive(Clone, Debug)]
pub struct BMesh {
    pub(crate) verts: SlotMap<VertId, Vertex>,
    pub(crate) edges: SlotMap<EdgeId, Edge>,
    pub(crate) loops: SlotMap<LoopId, Loop>,
    pub(crate) faces: SlotMap<FaceId, Face>,
    pub(crate) mode: SelectMode,
    pub(crate) shape_stamp: u64,
    pub(crate) topology_stamp: u64,
    pub(crate) selection_stamp: u64,
    /// The latest edit only moved these vertices, starting from this shape stamp.
    pub(crate) moved: (u64, Vec<VertId>),
    /// What moves the vertices, once the rig no longer fits the mesh.
    pub(crate) ties: Option<Box<crate::ties::VertTies>>,
    /// UVs beyond the first set, and colours, if there are any.
    pub(crate) more_corners: Option<Box<MoreCorners>>,
}

impl Default for BMesh {
    fn default() -> Self {
        Self {
            verts: SlotMap::with_key(),
            edges: SlotMap::with_key(),
            loops: SlotMap::with_key(),
            faces: SlotMap::with_key(),
            mode: SelectMode::default(),
            shape_stamp: next_stamp(),
            topology_stamp: next_stamp(),
            selection_stamp: next_stamp(),
            moved: (0, Vec::new()),
            ties: None,
            more_corners: None,
        }
    }
}

impl BMesh {
    // ---- queries -------------------------------------------------------------------

    pub fn vert_count(&self) -> usize {
        self.verts.len()
    }
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }
    pub fn loop_count(&self) -> usize {
        self.loops.len()
    }
    pub fn mode(&self) -> SelectMode {
        self.mode
    }
    /// Changes with any edit that affects rendering. Equal stamps mean equal shapes.
    pub fn shape_stamp(&self) -> u64 {
        self.shape_stamp
    }
    /// Changes when elements are added, removed or reconnected.
    pub fn topology_stamp(&self) -> u64 {
        self.topology_stamp
    }
    pub fn selection_stamp(&self) -> u64 {
        self.selection_stamp
    }
    /// Approximate heap size, for budgeting undo snapshots.
    pub fn heap_bytes(&self) -> usize {
        // Each arena slot also stores a 4-byte version.
        self.verts.capacity() * (size_of::<Vertex>() + 4)
            + self.edges.capacity() * (size_of::<Edge>() + 4)
            + self.loops.capacity() * (size_of::<Loop>() + 4)
            + self.faces.capacity() * (size_of::<Face>() + 4)
            + self.moved.1.capacity() * size_of::<VertId>()
            + self.ties.as_ref().map_or(0, |t| t.heap_bytes())
            + self.more_corners.as_ref().map_or(0, |m| m.heap_bytes())
    }

    pub fn verts(&self) -> impl Iterator<Item = (VertId, &Vertex)> {
        self.verts.iter()
    }
    pub fn edges(&self) -> impl Iterator<Item = (EdgeId, &Edge)> {
        self.edges.iter()
    }
    pub fn faces(&self) -> impl Iterator<Item = (FaceId, &Face)> {
        self.faces.iter()
    }
    pub fn vert(&self, v: VertId) -> Option<&Vertex> {
        self.verts.get(v)
    }
    pub fn edge(&self, e: EdgeId) -> Option<&Edge> {
        self.edges.get(e)
    }
    pub fn face(&self, f: FaceId) -> Option<&Face> {
        self.faces.get(f)
    }
    pub fn corner(&self, l: LoopId) -> Option<&Loop> {
        self.loops.get(l)
    }

    pub fn position(&self, v: VertId) -> Vec3 {
        self.verts[v].position
    }

    /// The loops of a face, in winding order.
    pub fn face_loops(&self, f: FaceId) -> impl Iterator<Item = LoopId> + '_ {
        let first = self.faces[f].first;
        cycle(first, move |l| self.loops[l].next)
    }
    pub fn face_verts(&self, f: FaceId) -> impl Iterator<Item = VertId> + '_ {
        self.face_loops(f).map(|l| self.loops[l].vert)
    }
    /// The loops that use an edge.
    pub fn edge_loops(&self, e: EdgeId) -> impl Iterator<Item = LoopId> + '_ {
        let first = self.edges[e].radial;
        first.into_iter().flat_map(move |first| cycle(first, move |l| self.loops[l].radial_next))
    }
    pub fn edge_faces(&self, e: EdgeId) -> impl Iterator<Item = FaceId> + '_ {
        self.edge_loops(e).map(|l| self.loops[l].face)
    }
    /// The edges around a vertex, in no particular order.
    pub fn vert_edges(&self, v: VertId) -> impl Iterator<Item = EdgeId> + '_ {
        let first = self.verts[v].edge;
        first.into_iter().flat_map(move |first| {
            cycle(first, move |e| {
                let edge = &self.edges[e];
                edge.disk[edge.side(v)].next
            })
        })
    }
    /// The face corners at a vertex, each exactly once.
    pub fn vert_loops(&self, v: VertId) -> impl Iterator<Item = LoopId> + '_ {
        self.vert_edges(v)
            .flat_map(|e| self.edge_loops(e))
            .filter(move |&l| self.loops[l].vert == v)
    }

    pub fn find_edge(&self, a: VertId, b: VertId) -> Option<EdgeId> {
        self.vert_edges(a).find(|&e| self.edges[e].other(a) == b)
    }

    /// A face using exactly these vertices, in any order.
    pub fn find_face(&self, verts: &[VertId]) -> Option<FaceId> {
        let [a, b, ..] = *verts else { return None };
        self.edge_faces(self.find_edge(a, b)?).find(|&f| {
            self.faces[f].len() == verts.len() && self.face_verts(f).all(|v| verts.contains(&v))
        })
    }

    /// Number of faces that use the edge: 2 on a closed surface, 1 on a border.
    pub fn edge_face_count(&self, e: EdgeId) -> usize {
        self.edge_loops(e).count()
    }

    /// Newell's method: robust for concave and slightly non-planar faces. The length is
    /// twice the face's area.
    pub fn face_area_normal(&self, f: FaceId) -> Vec3 {
        let origin = self.verts[self.loops[self.faces[f].first].vert].position;
        let mut sum = Vec3::ZERO;
        for l in self.face_loops(f) {
            let l = &self.loops[l];
            let a = self.verts[l.vert].position - origin;
            let b = self.verts[self.loops[l.next].vert].position - origin;
            sum += a.cross(b);
        }
        sum
    }
    pub fn face_normal(&self, f: FaceId) -> Vec3 {
        self.face_area_normal(f).normalize_or_zero()
    }
    pub fn face_center(&self, f: FaceId) -> Vec3 {
        let sum: Vec3 = self.face_verts(f).map(|v| self.verts[v].position).sum();
        sum / self.faces[f].len as f32
    }
    /// Area-weighted average of the surrounding face normals.
    pub fn vert_normal(&self, v: VertId) -> Vec3 {
        let sum: Vec3 = self.vert_loops(v).map(|l| self.face_area_normal(self.loops[l].face)).sum();
        sum.normalize_or_zero()
    }

    /// `V - E + F`: 2 for a closed surface without holes, `2 - 2g` with `g` holes.
    pub fn euler_characteristic(&self) -> i64 {
        self.verts.len() as i64 - self.edges.len() as i64 + self.faces.len() as i64
    }
    /// True if every edge joins exactly two faces with matching orientation.
    pub fn is_closed_manifold(&self) -> bool {
        self.edges.values().all(|edge| {
            edge.radial.is_some_and(|l| {
                let here = &self.loops[l];
                let across = &self.loops[here.radial_next];
                here.radial_next != l && across.radial_next == l && across.vert != here.vert
            })
        })
    }

    // ---- Euler operators -----------------------------------------------------------

    /// Records that only these vertices moved.
    pub(crate) fn touch_positions(&mut self, moved: &[VertId]) {
        self.moved.0 = self.shape_stamp;
        self.moved.1.clear();
        self.moved.1.extend_from_slice(moved);
        self.shape_stamp = next_stamp();
    }
    pub(crate) fn touch_topology(&mut self) {
        self.shape_stamp = next_stamp();
        self.topology_stamp = self.shape_stamp;
        self.selection_stamp = self.shape_stamp;
    }
    pub(crate) fn touch_selection(&mut self) {
        self.selection_stamp = next_stamp();
    }

    pub fn make_vert(&mut self, position: Vec3) -> VertId {
        self.verts.insert(Vertex { position, selected: false, edge: None })
    }

    /// Creates an edge between two unconnected vertices.
    pub fn make_edge(&mut self, a: VertId, b: VertId) -> Result<EdgeId, TopologyError> {
        if a == b {
            return Err(TopologyError::DegenerateEdge);
        }
        if !self.verts.contains_key(a) || !self.verts.contains_key(b) {
            return Err(TopologyError::Missing);
        }
        if self.find_edge(a, b).is_some() {
            return Err(TopologyError::DuplicateEdge);
        }
        let null = DiskLink { prev: EdgeId::null(), next: EdgeId::null() };
        let e = self.edges.insert(Edge {
            verts: [a, b],
            disk: [null; 2],
            radial: None,
            selected: false,
            seam: false,
            sharp: false,
        });
        self.disk_insert(e, a);
        self.disk_insert(e, b);
        Ok(e)
    }

    /// Returns the edge between two vertices, creating it if needed.
    pub fn ensure_edge(&mut self, a: VertId, b: VertId) -> Result<EdgeId, TopologyError> {
        match self.find_edge(a, b) {
            Some(e) => Ok(e),
            None => self.make_edge(a, b),
        }
    }

    /// Creates a face through the given vertices, creating missing edges.
    pub fn make_face(&mut self, verts: &[VertId]) -> Result<FaceId, TopologyError> {
        if verts.len() < 3 || has_duplicates(verts) {
            return Err(TopologyError::DegenerateFace);
        }
        if verts.iter().any(|&v| !self.verts.contains_key(v)) {
            return Err(TopologyError::Missing);
        }
        if self.find_face(verts).is_some() {
            return Err(TopologyError::DuplicateFace);
        }
        let face = self.faces.insert(Face {
            first: LoopId::null(),
            len: verts.len() as u32,
            selected: false,
            smooth: false,
        });
        let mut first = LoopId::null();
        let mut previous = LoopId::null();
        for (i, &vert) in verts.iter().enumerate() {
            let edge = self.ensure_edge(vert, verts[(i + 1) % verts.len()])?;
            let l = self.loops.insert(Loop {
                vert,
                edge,
                face,
                next: LoopId::null(),
                prev: previous,
                radial_next: LoopId::null(),
                radial_prev: LoopId::null(),
                uv: Vec2::ZERO,
            });
            self.radial_insert(l, edge);
            if i == 0 {
                first = l;
            } else {
                self.loops[previous].next = l;
            }
            previous = l;
        }
        self.loops[previous].next = first;
        self.loops[first].prev = previous;
        self.faces[face].first = first;
        Ok(face)
    }

    /// Removes a face but keeps its edges and vertices.
    pub fn kill_face(&mut self, f: FaceId) -> Result<(), TopologyError> {
        let face = self.faces.remove(f).ok_or(TopologyError::Missing)?;
        let mut l = face.first;
        for _ in 0..face.len {
            self.radial_remove(l);
            let next = self.loops[l].next;
            self.loops.remove(l);
            if let Some(more) = &mut self.more_corners {
                more.remove(l);
            }
            l = next;
        }
        Ok(())
    }

    /// Removes an edge and the faces that use it.
    pub fn kill_edge(&mut self, e: EdgeId) -> Result<(), TopologyError> {
        let edge = *self.edges.get(e).ok_or(TopologyError::Missing)?;
        while let Some(l) = self.edges[e].radial {
            self.kill_face(self.loops[l].face)?;
        }
        self.disk_remove(e, edge.verts[0]);
        self.disk_remove(e, edge.verts[1]);
        self.edges.remove(e);
        Ok(())
    }

    /// Removes a vertex with all its edges and faces.
    pub fn kill_vert(&mut self, v: VertId) -> Result<(), TopologyError> {
        while let Some(e) = self.verts.get(v).ok_or(TopologyError::Missing)?.edge {
            self.kill_edge(e)?;
        }
        self.verts.remove(v);
        Ok(())
    }

    /// Inserts a vertex on an edge, `t` of the way from `verts()[0]`. The edge keeps its first
    /// vertex; the new edge connects the new vertex to the old second one.
    pub fn split_edge(&mut self, e: EdgeId, t: f32) -> Result<(VertId, EdgeId), TopologyError> {
        let edge = *self.edges.get(e).ok_or(TopologyError::Missing)?;
        let [a, b] = edge.verts;
        let middle = self.make_vert(self.position(a).lerp(self.position(b), t));
        self.verts[middle].selected = edge.selected;
        self.mix_ties(middle, &[(a, 1.0 - t), (b, t)]);
        self.disk_remove(e, b);
        self.edges[e].verts[1] = middle;
        self.disk_insert(e, middle);
        let new_edge = self.make_edge(middle, b)?;
        let created = &mut self.edges[new_edge];
        (created.selected, created.seam, created.sharp) = (edge.selected, edge.seam, edge.sharp);

        // Every loop on the edge becomes two; collect them first because the cycle changes.
        let mut l = edge.radial;
        let count = l.map_or(0, |first| cycle(first, |l| self.loops[l].radial_next).count());
        for _ in 0..count {
            let Some(old) = l else { break };
            let following = self.loops[old].radial_next;
            let Loop { vert, face, next, .. } = self.loops[old];
            let forward = vert == a;
            let t = if forward { t } else { 1.0 - t };
            let ends = [(self.corner_values(old), 1.0 - t), (self.corner_values(next), t)];
            let new = self.loops.insert(Loop {
                vert: middle,
                edge: e,
                face,
                next,
                prev: old,
                radial_next: LoopId::null(),
                radial_prev: LoopId::null(),
                uv: Vec2::ZERO,
            });
            self.set_corner_values(new, Corner::mix(ends));
            self.loops[old].next = new;
            self.loops[next].prev = new;
            self.faces[face].len += 1;
            if forward {
                // a -> middle stays on `e`, middle -> b uses the new edge.
                self.radial_insert(new, new_edge);
            } else {
                // b -> middle uses the new edge, middle -> a uses `e`.
                self.radial_remove(old);
                self.radial_insert(old, new_edge);
                self.radial_insert(new, e);
            }
            l = Some(following);
        }
        Ok((middle, new_edge))
    }

    /// Splits a face by a new edge between two of its corners that are not neighbours. The old
    /// face keeps the corners from `a` to `b`; the new one gets those from `b` to `a`.
    pub fn split_face(
        &mut self,
        f: FaceId,
        a: VertId,
        b: VertId,
    ) -> Result<(FaceId, EdgeId), TopologyError> {
        let face = *self.faces.get(f).ok_or(TopologyError::Missing)?;
        let find = |v| self.face_loops(f).find(|&l| self.loops[l].vert == v);
        let (Some(la), Some(lb)) = (find(a), find(b)) else {
            return Err(TopologyError::CannotSplitFace);
        };
        if a == b || self.loops[la].next == lb || self.loops[lb].next == la {
            return Err(TopologyError::CannotSplitFace);
        }
        let e = self.make_edge(a, b)?;
        let new_face = self.faces.insert(Face { first: lb, ..face });
        let (before_a, before_b) = (self.loops[la].prev, self.loops[lb].prev);
        let corner = |vert, face, prev, next| Loop {
            vert,
            edge: e,
            face,
            next,
            prev,
            radial_next: LoopId::null(),
            radial_prev: LoopId::null(),
            uv: Vec2::ZERO,
        };
        // Old face: la .. before_b, then a new corner at b that returns to a.
        let at_b = self.loops.insert(corner(b, f, before_b, la));
        let at_a = self.loops.insert(corner(a, new_face, before_a, lb));
        self.set_corner_values(at_b, self.corner_values(lb));
        self.set_corner_values(at_a, self.corner_values(la));
        self.loops[before_b].next = at_b;
        self.loops[la].prev = at_b;
        self.loops[before_a].next = at_a;
        self.loops[lb].prev = at_a;
        self.radial_insert(at_b, e);
        self.radial_insert(at_a, e);
        let mut moved = 0;
        let mut l = lb;
        loop {
            self.loops[l].face = new_face;
            moved += 1;
            l = self.loops[l].next;
            if l == lb {
                break;
            }
        }
        self.faces[new_face].len = moved;
        self.faces[f].len = face.len + 2 - moved;
        self.faces[f].first = la;
        Ok((new_face, e))
    }

    /// Replaces a face by one through other vertices, keeping its flags. `corners` gives the
    /// vertex and values of each new corner.
    pub(crate) fn replace_face(
        &mut self,
        f: FaceId,
        corners: &[(VertId, Corner)],
    ) -> Result<FaceId, TopologyError> {
        let old = *self.faces.get(f).ok_or(TopologyError::Missing)?;
        self.kill_face(f)?;
        let new = self.make_face_with(corners)?;
        let face = &mut self.faces[new];
        (face.selected, face.smooth) = (old.selected, old.smooth);
        Ok(new)
    }

    /// Creates a face whose corners have these values, or just UVs.
    pub(crate) fn make_face_with(
        &mut self,
        corners: &[(VertId, impl Into<Corner> + Copy)],
    ) -> Result<FaceId, TopologyError> {
        let verts: Vec<VertId> = corners.iter().map(|c| c.0).collect();
        let f = self.make_face(&verts)?;
        let mut l = self.faces[f].first;
        for &(_, values) in corners {
            self.set_corner_values(l, values.into());
            l = self.loops[l].next;
        }
        Ok(f)
    }

    /// The vertex and values of each corner of a face.
    pub(crate) fn corners(&self, f: FaceId) -> Vec<(VertId, Corner)> {
        self.face_loops(f).map(|l| (self.loops[l].vert, self.corner_values(l))).collect()
    }

    /// Removes edges that no face uses, then vertices that no edge uses, among the given ones.
    pub(crate) fn remove_loose(
        &mut self,
        verts: impl IntoIterator<Item = VertId>,
    ) -> Result<(), TopologyError> {
        for v in verts {
            if !self.verts.contains_key(v) {
                continue;
            }
            let loose: Vec<EdgeId> =
                self.vert_edges(v).filter(|&e| self.edges[e].radial.is_none()).collect();
            for e in loose {
                self.kill_edge(e)?;
            }
            if self.verts[v].edge.is_none() {
                self.verts.remove(v);
            }
        }
        Ok(())
    }

    // ---- cycle maintenance -----------------------------------------------------------

    fn disk_insert(&mut self, e: EdgeId, v: VertId) {
        let side = self.edges[e].side(v);
        match self.verts[v].edge {
            None => {
                self.edges[e].disk[side] = DiskLink { prev: e, next: e };
                self.verts[v].edge = Some(e);
            }
            Some(first) => {
                let first_side = self.edges[first].side(v);
                let last = self.edges[first].disk[first_side].prev;
                self.edges[e].disk[side] = DiskLink { prev: last, next: first };
                self.edges[first].disk[first_side].prev = e;
                let last_side = self.edges[last].side(v);
                self.edges[last].disk[last_side].next = e;
            }
        }
    }

    fn disk_remove(&mut self, e: EdgeId, v: VertId) {
        let DiskLink { prev, next } = self.edges[e].disk[self.edges[e].side(v)];
        if next == e {
            self.verts[v].edge = None;
            return;
        }
        let side = self.edges[prev].side(v);
        self.edges[prev].disk[side].next = next;
        let side = self.edges[next].side(v);
        self.edges[next].disk[side].prev = prev;
        self.verts[v].edge = Some(next);
    }

    fn radial_insert(&mut self, l: LoopId, e: EdgeId) {
        self.loops[l].edge = e;
        match self.edges[e].radial {
            None => {
                self.loops[l].radial_next = l;
                self.loops[l].radial_prev = l;
                self.edges[e].radial = Some(l);
            }
            Some(first) => {
                let last = self.loops[first].radial_prev;
                self.loops[l].radial_next = first;
                self.loops[l].radial_prev = last;
                self.loops[first].radial_prev = l;
                self.loops[last].radial_next = l;
            }
        }
    }

    fn radial_remove(&mut self, l: LoopId) {
        let Loop { edge, radial_next, radial_prev, .. } = self.loops[l];
        if radial_next == l {
            self.edges[edge].radial = None;
            return;
        }
        self.loops[radial_prev].radial_next = radial_next;
        self.loops[radial_next].radial_prev = radial_prev;
        self.edges[edge].radial = Some(radial_next);
    }

    // ---- validation --------------------------------------------------------------------

    /// Checks every invariant of the data structure.
    pub fn validate_topology(&self) -> Result<(), TopologyError> {
        use TopologyError::Invalid;
        let check = |ok: bool, message| if ok { Ok(()) } else { Err(Invalid(message)) };

        let mut disk_total = 0;
        for (v, vert) in &self.verts {
            check(vert.position.is_finite(), "a vertex position is not finite")?;
            let Some(first) = vert.edge else { continue };
            let mut e = first;
            loop {
                let edge = self.edges.get(e).ok_or(Invalid("a disk cycle has a dead edge"))?;
                check(edge.verts.contains(&v), "a disk cycle has an edge of another vertex")?;
                let next = edge.disk[edge.side(v)].next;
                let next_edge =
                    self.edges.get(next).ok_or(Invalid("a disk cycle has a dead edge"))?;
                check(next_edge.verts.contains(&v), "a disk cycle leaves its vertex")?;
                check(next_edge.disk[next_edge.side(v)].prev == e, "a disk cycle is one-way")?;
                disk_total += 1;
                check(disk_total <= 2 * self.edges.len(), "a disk cycle does not close")?;
                e = next;
                if e == first {
                    break;
                }
            }
        }
        check(disk_total == 2 * self.edges.len(), "an edge is missing from a disk cycle")?;

        let mut pairs = std::collections::HashSet::with_capacity(self.edges.len());
        let mut radial_total = 0;
        for (e, edge) in &self.edges {
            let [a, b] = edge.verts;
            check(a != b, "an edge joins a vertex to itself")?;
            check(pairs.insert((a.min(b), a.max(b))), "two edges join the same vertices")?;
            let Some(first) = edge.radial else { continue };
            let mut l = first;
            loop {
                let here = self.loops.get(l).ok_or(Invalid("a radial cycle has a dead loop"))?;
                check(here.edge == e, "a radial cycle has a loop of another edge")?;
                let next =
                    self.loops.get(here.radial_next).ok_or(Invalid("a radial link is dead"))?;
                check(next.radial_prev == l, "a radial cycle is one-way")?;
                radial_total += 1;
                check(radial_total <= self.loops.len(), "a radial cycle does not close")?;
                l = here.radial_next;
                if l == first {
                    break;
                }
            }
        }
        check(radial_total == self.loops.len(), "a loop is missing from a radial cycle")?;

        let mut loop_total = 0;
        let mut verts = Vec::new();
        for (f, face) in &self.faces {
            check(face.len >= 3, "a face has fewer than 3 corners")?;
            verts.clear();
            let mut l = face.first;
            for _ in 0..face.len {
                let here = self.loops.get(l).ok_or(Invalid("a face has a dead loop"))?;
                check(here.face == f, "a face cycle has a loop of another face")?;
                let next = self.loops.get(here.next).ok_or(Invalid("a loop link is dead"))?;
                check(next.prev == l, "a face cycle is one-way")?;
                let ends = self.edges.get(here.edge).ok_or(Invalid("a loop has a dead edge"))?;
                check(
                    ends.verts == [here.vert, next.vert] || ends.verts == [next.vert, here.vert],
                    "a loop's edge does not join its corners",
                )?;
                check(here.uv.is_finite(), "a UV coordinate is not finite")?;
                verts.push(here.vert);
                loop_total += 1;
                l = here.next;
            }
            check(l == face.first, "a face cycle has the wrong length")?;
            check(!has_duplicates(&verts), "a face visits a vertex twice")?;
        }
        check(loop_total == self.loops.len(), "a loop belongs to no face")
    }
}

fn cycle<K: Copy + PartialEq>(first: K, next: impl Fn(K) -> K) -> impl Iterator<Item = K> {
    std::iter::successors(Some(first), move |&k| Some(next(k)).filter(|&n| n != first))
}

pub(crate) fn has_duplicates<T: Copy + Ord>(items: &[T]) -> bool {
    if items.len() <= 16 {
        return items.iter().enumerate().any(|(i, a)| items[..i].contains(a));
    }
    let mut sorted = items.to_vec();
    sorted.sort_unstable();
    sorted.windows(2).any(|w| w[0] == w[1])
}
