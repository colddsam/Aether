//! Selection tools. The flags of the active mode are authoritative; the others follow them.

use std::collections::HashSet;

use glam::Vec3;
use serde::{Deserialize, Serialize};
use slotmap::{Key, SlotMap};

use crate::mesh::*;
use crate::ops::DccError;

/// How a selection tool combines with the current selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    #[default]
    Replace,
    Add,
    Remove,
    Toggle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SelectAction {
    /// Switch between vertex, edge and face selection, converting the current selection.
    Mode {
        mode: SelectMode,
    },
    All,
    None,
    Invert,
    /// Extend to the neighbours.
    Grow,
    /// Drop the outermost elements.
    Shrink,
    /// Select by index. Elements of other kinds are converted to the active mode.
    Elements {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        vertices: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        edges: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        faces: Vec<u32>,
        #[serde(default)]
        combine: Combine,
    },
    /// The line of edges that continues an edge across 4-way vertices, along a border, or around
    /// a cap with more than four corners.
    EdgeLoop {
        edge: u32,
        #[serde(default)]
        combine: Combine,
    },
    /// The edges opposite each other across a strip of quads.
    EdgeRing {
        edge: u32,
        #[serde(default)]
        combine: Combine,
    },
    /// Elements that lie completely inside a box in the mesh's local space.
    Bounds {
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        min: Vec3,
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        max: Vec3,
        #[serde(default)]
        combine: Combine,
    },
    /// Faces that point along a local direction, or their edges and vertices.
    Normal {
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        direction: Vec3,
        #[serde(default = "default_angle")]
        max_angle_degrees: f32,
        #[serde(default)]
        combine: Combine,
    },
}

const fn default_angle() -> f32 {
    30.0
}

impl SelectAction {
    /// Selects single elements of the active mode, as clicks and box selection do.
    pub fn pick(mode: SelectMode, indices: Vec<u32>, combine: Combine) -> Self {
        let (mut vertices, mut edges, mut faces) = (Vec::new(), Vec::new(), Vec::new());
        *match mode {
            SelectMode::Vertex => &mut vertices,
            SelectMode::Edge => &mut edges,
            SelectMode::Face => &mut faces,
        } = indices;
        Self::Elements { vertices, edges, faces, combine }
    }
}

/// The exact selection of a mesh, by element index.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SelectionState {
    pub mode: SelectMode,
    pub vertices: Vec<u32>,
    pub edges: Vec<u32>,
    pub faces: Vec<u32>,
}

/// Finds elements by their index.
pub(crate) fn resolve<K: Key, T>(
    arena: &SlotMap<K, T>,
    indices: &[u32],
    kind: &str,
) -> Result<Vec<K>, DccError> {
    if indices.is_empty() {
        return Ok(Vec::new());
    }
    let missing = |i: u32| DccError::Refused(format!("{kind} {i} does not exist"));
    // Slot numbers never exceed the capacity, so the table stays small whatever is asked for.
    let highest = indices.iter().copied().max().unwrap_or(0);
    if highest as usize > arena.capacity() {
        return Err(missing(highest));
    }
    let mut keys = vec![None; highest as usize + 1];
    for key in arena.keys() {
        if let Some(found) = keys.get_mut(index_of(key) as usize) {
            *found = Some(key);
        }
    }
    indices.iter().map(|&i| keys[i as usize].ok_or_else(|| missing(i))).collect()
}

impl BMesh {
    pub fn selected_verts(&self) -> impl Iterator<Item = VertId> + '_ {
        self.verts.iter().filter(|(_, v)| v.selected).map(|(k, _)| k)
    }
    pub fn selected_edges(&self) -> impl Iterator<Item = EdgeId> + '_ {
        self.edges.iter().filter(|(_, e)| e.selected).map(|(k, _)| k)
    }
    pub fn selected_faces(&self) -> impl Iterator<Item = FaceId> + '_ {
        self.faces.iter().filter(|(_, f)| f.selected).map(|(k, _)| k)
    }
    /// Average position of the selected vertices.
    pub fn selection_center(&self) -> Option<Vec3> {
        let (sum, count) = self
            .selected_verts()
            .fold((Vec3::ZERO, 0u32), |(s, n), v| (s + self.verts[v].position, n + 1));
        (count > 0).then(|| sum / count as f32)
    }
    /// Average normal of the selected faces, or else of the selected vertices.
    pub fn selection_normal(&self) -> Vec3 {
        let faces: Vec3 = self.selected_faces().map(|f| self.face_area_normal(f)).sum();
        faces.try_normalize().unwrap_or_else(|| {
            let verts: Vec3 = self.selected_verts().map(|v| self.vert_normal(v)).sum();
            verts.normalize_or_zero()
        })
    }

    pub fn selection_state(&self) -> SelectionState {
        SelectionState {
            mode: self.mode,
            vertices: self.selected_verts().map(index_of).collect(),
            edges: self.selected_edges().map(index_of).collect(),
            faces: self.selected_faces().map(index_of).collect(),
        }
    }

    pub(crate) fn set_selection_state(&mut self, s: &SelectionState) -> Result<(), DccError> {
        let verts = resolve(&self.verts, &s.vertices, "vertex")?;
        let edges = resolve(&self.edges, &s.edges, "edge")?;
        let faces = resolve(&self.faces, &s.faces, "face")?;
        self.mode = s.mode;
        self.clear_selection();
        verts.into_iter().for_each(|v| self.verts[v].selected = true);
        edges.into_iter().for_each(|e| self.edges[e].selected = true);
        faces.into_iter().for_each(|f| self.faces[f].selected = true);
        self.touch_selection();
        Ok(())
    }

    pub(crate) fn clear_selection(&mut self) {
        self.verts.values_mut().for_each(|v| v.selected = false);
        self.edges.values_mut().for_each(|e| e.selected = false);
        self.faces.values_mut().for_each(|f| f.selected = false);
    }

    /// Selects exactly these faces with their edges and vertices, whatever the mode.
    pub(crate) fn select_only_faces(&mut self, faces: &[FaceId]) {
        self.clear_selection();
        for &f in faces {
            if let Some(face) = self.faces.get_mut(f) {
                face.selected = true;
                self.select_face_border(f);
            }
        }
    }

    fn select_face_border(&mut self, f: FaceId) {
        let mut l = self.faces[f].first;
        for _ in 0..self.faces[f].len {
            let here = self.loops[l];
            self.verts[here.vert].selected = true;
            self.edges[here.edge].selected = true;
            l = here.next;
        }
    }

    /// Recomputes the flags of the other kinds from those of the active mode.
    pub(crate) fn flush_selection(&mut self) {
        if self.mode != SelectMode::Vertex {
            self.verts.values_mut().for_each(|v| v.selected = false);
        }
        if self.mode == SelectMode::Face {
            self.edges.values_mut().for_each(|e| e.selected = false);
            let selected: Vec<FaceId> = self.selected_faces().collect();
            selected.into_iter().for_each(|f| self.select_face_border(f));
            return;
        }
        for edge in self.edges.values_mut() {
            if self.mode == SelectMode::Vertex {
                edge.selected = edge.verts.iter().all(|&v| self.verts[v].selected);
            } else if edge.selected {
                edge.verts.iter().for_each(|&v| self.verts[v].selected = true);
            }
        }
        for face in self.faces.values_mut() {
            let mut l = face.first;
            face.selected = (0..face.len).all(|_| {
                let here = &self.loops[l];
                l = here.next;
                match self.mode {
                    SelectMode::Vertex => self.verts[here.vert].selected,
                    _ => self.edges[here.edge].selected,
                }
            });
        }
    }

    pub(crate) fn select(&mut self, action: &SelectAction) -> Result<(), DccError> {
        // Resolve first: a failed action must leave the selection as it was.
        match action {
            SelectAction::Mode { mode } => self.mode = *mode,
            SelectAction::All => self.map_active(|_| true),
            SelectAction::None => self.map_active(|_| false),
            SelectAction::Invert => self.map_active(|selected| !selected),
            SelectAction::Grow => self.grow(true),
            SelectAction::Shrink => {
                self.map_active(|s| !s);
                self.flush_selection();
                self.grow(false);
                self.map_active(|s| !s);
            }
            SelectAction::Elements { vertices, edges, faces, combine } => {
                let v = resolve(&self.verts, vertices, "vertex")?;
                let e = resolve(&self.edges, edges, "edge")?;
                let f = resolve(&self.faces, faces, "face")?;
                self.combine(&v, &e, &f, *combine);
            }
            SelectAction::EdgeLoop { edge, combine } => {
                let start = resolve(&self.edges, &[*edge], "edge")?[0];
                let edges = self.edge_loop(start);
                self.combine(&[], &edges, &[], *combine);
            }
            SelectAction::EdgeRing { edge, combine } => {
                let start = resolve(&self.edges, &[*edge], "edge")?[0];
                let edges: Vec<_> = self.edge_ring(start).0.iter().map(|r| r.edge).collect();
                self.combine(&[], &edges, &[], *combine);
            }
            SelectAction::Bounds { min, max, combine } => {
                if !min.is_finite() || !max.is_finite() {
                    return Err("the box must have finite corners".into());
                }
                let inside = |v: VertId| {
                    let p = self.verts[v].position;
                    p.cmpge(*min).all() && p.cmple(*max).all()
                };
                let v: Vec<_> = self.verts.keys().filter(|&v| inside(v)).collect();
                let e: Vec<_> = self
                    .edges
                    .iter()
                    .filter(|(_, e)| e.verts.iter().all(|&v| inside(v)))
                    .map(|(k, _)| k)
                    .collect();
                let f: Vec<_> =
                    self.faces.keys().filter(|&f| self.face_verts(f).all(inside)).collect();
                match self.mode {
                    SelectMode::Vertex => self.combine(&v, &[], &[], *combine),
                    SelectMode::Edge => self.combine(&[], &e, &[], *combine),
                    SelectMode::Face => self.combine(&[], &[], &f, *combine),
                }
            }
            SelectAction::Normal { direction, max_angle_degrees, combine } => {
                let direction = direction
                    .try_normalize()
                    .ok_or_else(|| DccError::from("the direction must not be zero"))?;
                if !(0.0..=180.0).contains(max_angle_degrees) {
                    return Err("max_angle_degrees must be between 0 and 180".into());
                }
                // A little slack keeps an angle of 0 usable.
                let limit = max_angle_degrees.to_radians().cos() - 1e-5;
                let f: Vec<_> = self
                    .faces
                    .keys()
                    .filter(|&f| self.face_normal(f).dot(direction) >= limit)
                    .collect();
                self.combine(&[], &[], &f, *combine);
            }
        }
        self.flush_selection();
        self.touch_selection();
        Ok(())
    }

    fn map_active(&mut self, change: impl Fn(bool) -> bool) {
        match self.mode {
            SelectMode::Vertex => {
                self.verts.values_mut().for_each(|v| v.selected = change(v.selected));
            }
            SelectMode::Edge => {
                self.edges.values_mut().for_each(|e| e.selected = change(e.selected));
            }
            SelectMode::Face => {
                self.faces.values_mut().for_each(|f| f.selected = change(f.selected));
            }
        }
    }

    /// Adds neighbours. Faces grow across shared vertices, or only across edges when shrinking
    /// a corner-connected selection would otherwise eat too much.
    fn grow(&mut self, across_corners: bool) {
        match self.mode {
            SelectMode::Vertex => {
                let add: Vec<VertId> = self
                    .edges
                    .values()
                    .filter_map(|e| {
                        let [a, b] = e.verts;
                        match (self.verts[a].selected, self.verts[b].selected) {
                            (true, false) => Some(b),
                            (false, true) => Some(a),
                            _ => None,
                        }
                    })
                    .collect();
                add.into_iter().for_each(|v| self.verts[v].selected = true);
            }
            SelectMode::Edge => {
                for edge in self.edges.values_mut() {
                    edge.selected |= edge.verts.iter().any(|&v| self.verts[v].selected);
                }
            }
            SelectMode::Face => {
                let add: Vec<FaceId> = self
                    .faces
                    .keys()
                    .filter(|&f| {
                        self.face_loops(f).any(|l| {
                            let l = &self.loops[l];
                            if across_corners {
                                self.verts[l.vert].selected
                            } else {
                                self.edges[l.edge].selected
                            }
                        })
                    })
                    .collect();
                add.into_iter().for_each(|f| self.faces[f].selected = true);
            }
        }
    }

    /// Applies elements of any kind to the active mode's flags.
    fn combine(&mut self, v: &[VertId], e: &[EdgeId], f: &[FaceId], how: Combine) {
        match self.mode {
            SelectMode::Vertex => {
                let mut set: HashSet<VertId> = v.iter().copied().collect();
                set.extend(e.iter().flat_map(|&e| self.edges[e].verts));
                set.extend(f.iter().flat_map(|&f| self.face_verts(f)));
                apply(self.verts.iter_mut().map(|(k, x)| (k, &mut x.selected)), &set, how);
            }
            SelectMode::Edge => {
                let mut set: HashSet<EdgeId> = e.iter().copied().collect();
                set.extend(f.iter().flat_map(|&f| self.face_loops(f)).map(|l| self.loops[l].edge));
                if !v.is_empty() {
                    let v: HashSet<VertId> = v.iter().copied().collect();
                    let within = |e: &Edge| e.verts.iter().all(|x| v.contains(x));
                    set.extend(self.edges.iter().filter(|(_, e)| within(e)).map(|(k, _)| k));
                }
                apply(self.edges.iter_mut().map(|(k, x)| (k, &mut x.selected)), &set, how);
            }
            SelectMode::Face => {
                let mut set: HashSet<FaceId> = f.iter().copied().collect();
                if !v.is_empty() || !e.is_empty() {
                    let v: HashSet<VertId> = v.iter().copied().collect();
                    let e: HashSet<EdgeId> = e.iter().copied().collect();
                    set.extend(self.faces.keys().filter(|&f| {
                        (!v.is_empty() && self.face_verts(f).all(|x| v.contains(&x)))
                            || self.face_loops(f).all(|l| e.contains(&self.loops[l].edge))
                    }));
                }
                apply(self.faces.iter_mut().map(|(k, x)| (k, &mut x.selected)), &set, how);
            }
        }
    }

    /// The edge loop through `start`: straight on across vertices with four quads, along the
    /// border when `start` is a border edge, or around the cap of a cylinder or cone.
    pub fn edge_loop(&self, start: EdgeId) -> Vec<EdgeId> {
        let mut out = vec![start];
        let mut seen: HashSet<EdgeId> = HashSet::from([start]);
        let border = self.edge_face_count(start) == 1;
        for mut v in self.edges[start].verts {
            let mut e = start;
            loop {
                let next = if border {
                    let mut borders =
                        self.vert_edges(v).filter(|&x| x != e && self.edge_face_count(x) == 1);
                    borders.next().filter(|_| borders.next().is_none())
                } else {
                    self.opposite_edge(e, v)
                };
                let Some(next) = next.filter(|&n| seen.insert(n)) else { break };
                out.push(next);
                v = self.edges[next].other(v);
                e = next;
            }
        }
        if out.len() == 1
            && !border
            && let Some(cap) = self.cap_beside(start)
        {
            return self.face_loops(cap).map(|l| self.loops[l].edge).collect();
        }
        out
    }

    /// The only face with more than four corners at an edge.
    fn cap_beside(&self, e: EdgeId) -> Option<FaceId> {
        let mut caps = self.edge_faces(e).filter(|&f| self.faces[f].len() > 4);
        caps.next().filter(|_| caps.next().is_none())
    }

    /// At a regular 4-way vertex, the edge that shares no face with `e`.
    fn opposite_edge(&self, e: EdgeId, v: VertId) -> Option<EdgeId> {
        if self.vert_edges(v).count() != 4
            || self.vert_edges(v).any(|x| self.edge_face_count(x) != 2)
        {
            return None;
        }
        let touches = |x: EdgeId| self.edge_faces(x).any(|f| self.edge_faces(e).any(|g| f == g));
        self.vert_edges(v).find(|&x| x != e && !touches(x))
    }

    /// Walks from edge to opposite edge across quads. Returns the ring in order and how it
    /// closes: `None` if it has two ends.
    pub(crate) fn edge_ring(&self, start: EdgeId) -> (Vec<RingEdge>, Option<RingClosure>) {
        let from = self.edges[start].verts[0];
        let first = RingEdge { edge: start, from, face: None };
        let mut ring = vec![first];
        let mut used: HashSet<FaceId> = HashSet::new();
        let mut closure = None;
        let sides: Vec<LoopId> = self.edge_loops(start).collect();
        if sides.len() <= 2 {
            for (side, &l) in sides.iter().enumerate() {
                let mut here = first;
                let mut l = l;
                loop {
                    let f = self.loops[l].face;
                    if self.faces[f].len != 4 || !used.insert(f) {
                        break;
                    }
                    let opposite = self.loops[self.loops[l].next].next;
                    let far = &self.loops[opposite];
                    // Side edges of the quad join `from` ends to `from` ends.
                    let from = if self.loops[l].vert == here.from {
                        self.loops[far.next].vert
                    } else {
                        far.vert
                    };
                    if far.edge == start {
                        closure = Some(RingClosure { face: f, twisted: from != first.from });
                        break;
                    }
                    let next = RingEdge { edge: far.edge, from, face: Some(f) };
                    if side == 0 {
                        ring.push(next);
                    } else {
                        // Walking backwards: the face belongs to the edge that follows it.
                        if let Some(head) = ring.first_mut() {
                            head.face = Some(f);
                        }
                        ring.insert(0, RingEdge { face: None, ..next });
                    }
                    if self.edge_face_count(far.edge) != 2 {
                        break;
                    }
                    here = next;
                    l = far.radial_next;
                }
                if closure.is_some() {
                    break;
                }
            }
        }
        (ring, closure)
    }
}

/// One edge of a ring, directed so that all `from` ends lie on the same side.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RingEdge {
    pub edge: EdgeId,
    pub from: VertId,
    /// The quad between the previous ring edge and this one.
    pub face: Option<FaceId>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RingClosure {
    /// The quad between the last and the first ring edge.
    pub face: FaceId,
    /// The strip is a Moebius band: `from` meets `to`.
    pub twisted: bool,
}

fn apply<'a, K: Copy + Eq + std::hash::Hash>(
    items: impl Iterator<Item = (K, &'a mut bool)>,
    set: &HashSet<K>,
    how: Combine,
) {
    for (key, selected) in items {
        let hit = set.contains(&key);
        *selected = match how {
            Combine::Replace => hit,
            Combine::Add => *selected || hit,
            Combine::Remove => *selected && !hit,
            Combine::Toggle => *selected != hit,
        };
    }
}
