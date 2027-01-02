//! Edge and vertex bevel.
//!
//! Every affected vertex is replaced by a ring of points around it: one where each unbevelled
//! edge leaves, and one inside each corner between two bevelled edges. A bevelled edge becomes
//! a strip between the rings of its two ends, and a ring with three or more points is filled
//! with a patch.

use std::collections::{HashMap, HashSet};
use std::f32::consts::{FRAC_PI_2, LN_2};

use glam::Vec3;

use super::{BevelAffect, DccError, near_corner};
use crate::corners::Corner;
use crate::mesh::*;
use crate::ties::shares_in_corner;

/// The faces and edges around a vertex, counter-clockwise seen from outside.
struct Fan {
    /// `edges[i]` and `edges[i + 1]` bound corner `i`. An open fan has one edge more than
    /// corners; in a closed one the last corner ends at `edges[0]`.
    edges: Vec<EdgeId>,
    corners: Vec<LoopId>,
    closed: bool,
}

/// Movement of a ring point away from the vertex, per unit of bevel width.
type Slide = Vec3;

struct Plan {
    vert: VertId,
    fan: Fan,
    origin: Vec3,
    bevelled: Vec<bool>,
    /// For each unbevelled edge.
    edge_slide: Vec<Slide>,
    /// For each corner between two bevelled edges.
    corner_slide: Vec<Slide>,
}

/// Part of a ring between two successive points, both included.
struct Side {
    verts: Vec<VertId>,
    /// Follows the rounded profile instead of being a straight edge.
    curved: bool,
}

/// What replaces one vertex.
#[derive(Default)]
struct Ring {
    /// Replacement for each corner, in the face's winding order.
    corners: HashMap<LoopId, Vec<VertId>>,
    /// For each bevelled edge, its end points counter-clockwise around this vertex.
    ends: HashMap<EdgeId, Vec<VertId>>,
    /// The hole to fill, empty if the ring leaves none.
    patch: Vec<Side>,
}

pub fn bevel(
    mesh: &mut BMesh,
    width: f32,
    segments: usize,
    profile: f32,
    affect: BevelAffect,
) -> Result<(), DccError> {
    let (edges, verts) = match affect {
        BevelAffect::Vertices => (Vec::new(), mesh.selected_verts().collect::<Vec<_>>()),
        BevelAffect::Edges => {
            let edges: Vec<EdgeId> = mesh.selected_edges().collect();
            let mut verts: Vec<VertId> = edges.iter().flat_map(|&e| mesh.edges[e].verts).collect();
            verts.sort_unstable();
            verts.dedup();
            (edges, verts)
        }
    };
    if verts.is_empty() {
        return Err("select edges or vertices to bevel".into());
    }
    if edges.iter().any(|&e| mesh.edge_face_count(e) != 2) {
        return Err("only edges between exactly two faces can be bevelled".into());
    }
    if (edges.len() + verts.len()).saturating_mul(segments * segments * 4) > super::MAX_LOOPS {
        return Err("the bevel would make the mesh too large".into());
    }
    let edge_set: HashSet<EdgeId> = edges.iter().copied().collect();
    let mut plans = Vec::with_capacity(verts.len());
    for &v in &verts {
        plans.push(plan(mesh, v, &edge_set)?);
    }
    let width = width.min(widest(mesh, &plans));
    if width < 1e-6 {
        return Err("there is no room for a bevel here".into());
    }

    let shape = Profile::new(segments, profile);
    let mut rings = Vec::with_capacity(plans.len());
    let round_corners = affect == BevelAffect::Vertices;
    for p in &plans {
        rings.push(ring(mesh, p, width, &shape, round_corners));
    }
    let replacement: HashMap<LoopId, &Vec<VertId>> =
        rings.iter().flat_map(|r| &r.corners).map(|(&l, v)| (l, v)).collect();

    // Record the changed faces, then rebuild them around the new points.
    let mut faces: Vec<FaceId> =
        plans.iter().flat_map(|p| p.fan.corners.iter().map(|&l| mesh.loops[l].face)).collect();
    faces.sort_unstable();
    faces.dedup();
    let mut values: HashMap<VertId, Corner> = HashMap::new();
    let mut rebuilt = Vec::with_capacity(faces.len());
    for &f in &faces {
        let mut corners: Vec<(VertId, Corner)> = Vec::new();
        // Flags of old edges that survive, shortened, between these new vertices.
        let mut kept = Vec::new();
        let ends = |l: LoopId| match replacement.get(&l) {
            Some(new) => (new[0], new[new.len() - 1]),
            None => (mesh.loops[l].vert, mesh.loops[l].vert),
        };
        for l in mesh.face_loops(f) {
            let here = &mesh.loops[l];
            match replacement.get(&l) {
                None => corners.push((here.vert, mesh.corner_values(l))),
                Some(new) => corners.extend(new.iter().map(|&v| {
                    let here = near_corner(mesh, l, mesh.position(v));
                    values.entry(v).or_insert(here);
                    (v, here)
                })),
            }
            if !edge_set.contains(&here.edge) {
                kept.push((ends(l).1, ends(here.next).0, mesh.edges[here.edge]));
            }
        }
        rebuilt.push((corners, mesh.faces[f], kept));
    }
    let strips: Vec<_> = edges.iter().map(|&e| (e, mesh.edges[e].verts)).collect();
    let ring_of: HashMap<VertId, usize> = verts.iter().enumerate().map(|(i, &v)| (v, i)).collect();
    for &v in &verts {
        mesh.kill_vert(v)?;
    }

    for (corners, old, kept) in rebuilt {
        let f = mesh.make_face_with(&corners)?;
        mesh.faces[f].smooth = old.smooth;
        for (a, b, flags) in kept {
            if let Some(e) = mesh.find_edge(a, b) {
                (mesh.edges[e].seam, mesh.edges[e].sharp) = (flags.seam, flags.sharp);
            }
        }
    }
    // Points on an arc get what lies between its ends. In a fixed order, as arcs share points.
    let arcs = rings.iter().zip(&plans).flat_map(|(r, p)| {
        let ends = p.fan.edges.iter().filter_map(|e| r.ends.get(e));
        ends.chain(r.patch.iter().map(|s| &s.verts))
    });
    for arc in arcs {
        let known = |v: &VertId| values.get(v).copied();
        let (Some(a), Some(b)) = (arc.first().and_then(known), arc.last().and_then(known)) else {
            continue;
        };
        for (i, &v) in arc.iter().enumerate() {
            let t = i as f32 / (arc.len() - 1).max(1) as f32;
            values.entry(v).or_insert_with(|| Corner::mix([(a, 1.0 - t), (b, t)]));
        }
    }
    let mut maker = Maker { values, made: Vec::new(), smooth: segments > 1 };
    for (e, [a, b]) in strips {
        let (near, far) = (&rings[ring_of[&a]].ends[&e], &rings[ring_of[&b]].ends[&e]);
        for j in 0..segments {
            let k = segments - j;
            maker.face(mesh, &[near[j], far[k], far[k - 1], near[j + 1]])?;
        }
    }
    for (r, p) in rings.iter().zip(&plans) {
        maker.fill(mesh, &r.patch, p, &shape)?;
    }
    mesh.select_only_faces(&maker.made);
    mesh.flush_selection();
    Ok(())
}

fn fan(mesh: &BMesh, v: VertId) -> Result<Fan, DccError> {
    let refuse = || {
        DccError::from(
            "bevel needs a clean surface around each vertex: no loose \
        edges, no edge with more than two faces, and consistent normals",
        )
    };
    let mut start = None;
    for e in mesh.vert_edges(v) {
        match mesh.edge_face_count(e) {
            2 => {}
            // Turning counter-clockwise, an open fan begins where the border edge leaves.
            1 => {
                if let Some(l) = mesh.edge_loops(e).find(|&l| mesh.loops[l].vert == v) {
                    start = Some(l);
                }
            }
            _ => return Err(refuse()),
        }
    }
    let first = start.or_else(|| mesh.vert_loops(v).next()).ok_or_else(refuse)?;
    let (mut edges, mut corners) = (Vec::new(), Vec::new());
    let mut l = first;
    let closed = loop {
        edges.push(mesh.loops[l].edge);
        corners.push(l);
        let incoming = mesh.loops[l].prev;
        let across = mesh.loops[incoming].radial_next;
        if across == incoming {
            edges.push(mesh.loops[incoming].edge);
            break false;
        }
        if mesh.loops[across].vert != v {
            return Err(refuse());
        }
        if across == first {
            break true;
        }
        l = across;
    };
    // Two surfaces that touch only in this vertex would leave corners unvisited.
    if corners.len() != mesh.vert_loops(v).count() {
        return Err(refuse());
    }
    Ok(Fan { edges, corners, closed })
}

fn plan(mesh: &BMesh, v: VertId, bevelled: &HashSet<EdgeId>) -> Result<Plan, DccError> {
    let fan = fan(mesh, v)?;
    let origin = mesh.position(v);
    let n = fan.edges.len();
    let directions: Vec<Vec3> = fan
        .edges
        .iter()
        .map(|&e| (mesh.position(mesh.edges[e].other(v)) - origin).normalize_or_zero())
        .collect();
    let is_bevelled: Vec<bool> = fan.edges.iter().map(|e| bevelled.contains(e)).collect();
    let edge_slide = (0..n)
        .map(|i| {
            // Along the edge, far enough that the strip next to it has the requested width.
            let (mut sum, mut count) = (0.0, 0);
            for (corner_exists, j) in
                [(fan.closed || i > 0, (i + n - 1) % n), (fan.closed || i + 1 < n, (i + 1) % n)]
            {
                if corner_exists && is_bevelled[j] {
                    sum += 1.0 / directions[i].cross(directions[j]).length().max(0.2);
                    count += 1;
                }
            }
            directions[i] * if count == 0 { 1.0 } else { sum / count as f32 }
        })
        .collect();
    let corner_slide = fan
        .corners
        .iter()
        .enumerate()
        .map(|(i, &l)| {
            let normal = mesh.face_normal(mesh.loops[l].face);
            let out = normal.cross(directions[i]).normalize_or_zero();
            let into = directions[(i + 1) % n].cross(normal).normalize_or_zero();
            (out + into) / (1.0 + out.dot(into)).max(0.1)
        })
        .collect();
    Ok(Plan { vert: v, fan, origin, bevelled: is_bevelled, edge_slide, corner_slide })
}

impl Plan {
    /// Slides of the points where corner `i` meets its outgoing and its incoming edge.
    fn corner_slides(&self, i: usize) -> (Slide, Slide) {
        let j = (i + 1) % self.fan.edges.len();
        match (self.bevelled[i], self.bevelled[j]) {
            (true, true) => (self.corner_slide[i], self.corner_slide[i]),
            (true, false) => (self.edge_slide[j], self.edge_slide[j]),
            (false, true) => (self.edge_slide[i], self.edge_slide[i]),
            (false, false) => (self.edge_slide[i], self.edge_slide[j]),
        }
    }
}

/// The largest width at which no face edge shrinks to nothing.
fn widest(mesh: &BMesh, plans: &[Plan]) -> f32 {
    let mut slides: HashMap<LoopId, (Slide, Slide)> = HashMap::new();
    for p in plans {
        for (i, &l) in p.fan.corners.iter().enumerate() {
            slides.insert(l, p.corner_slides(i));
        }
    }
    let mut widest = f32::INFINITY;
    let mut check = |l: LoopId| {
        let here = &mesh.loops[l];
        let along = mesh.position(mesh.loops[here.next].vert) - mesh.position(here.vert);
        let start = slides.get(&l).map_or(Vec3::ZERO, |s| s.0);
        let end = slides.get(&here.next).map_or(Vec3::ZERO, |s| s.1);
        let length = along.length();
        let shrink = (start - end).dot(along) / length;
        if shrink > 1e-6 {
            widest = widest.min(length * 0.99 / shrink);
        }
    };
    for &l in slides.keys() {
        check(l);
        check(mesh.loops[l].prev);
    }
    widest
}

/// A superellipse arc between two points.
struct Profile {
    segments: usize,
    exponent: f32,
}

impl Profile {
    fn new(segments: usize, profile: f32) -> Self {
        // 0.5 gives exponent 2 (a circle) and 0.25 gives 1 (a straight line).
        let exponent = -LN_2 / profile.clamp(1e-6, 0.9999).sqrt().ln();
        Self { segments, exponent: exponent.clamp(0.05, 100.0) }
    }

    /// Inner points of the arc from `a` to `b` that bends towards `control`.
    fn points(&self, a: Vec3, b: Vec3, control: Vec3) -> impl Iterator<Item = Vec3> {
        let center = a + b - control;
        let (n, p) = (self.segments, self.exponent);
        (1..n).map(move |i| {
            let (sin, cos) = (i as f32 / n as f32 * FRAC_PI_2).sin_cos();
            let scale = (cos.powf(p) + sin.powf(p)).powf(-1.0 / p);
            center + (a - center) * (cos * scale) + (b - center) * (sin * scale)
        })
    }

    /// How far the middle of a corner patch rises from the flat centre towards the original
    /// vertex. Exact for a cube corner, where the patch is part of a (super)sphere.
    fn rise(&self) -> f32 {
        (3f32.powf(-1.0 / self.exponent) - 1.0 / 3.0) * 1.5
    }
}

/// Creates the vertices that replace one vertex.
fn ring(mesh: &mut BMesh, p: &Plan, width: f32, shape: &Profile, round_corners: bool) -> Ring {
    let n = p.fan.edges.len();
    // A point between the vertex and the far ends of the edges `i` and `j`.
    let mut place = |slide: Slide, i: usize, j: usize| {
        let position = p.origin + slide * width;
        let new = mesh.make_vert(position);
        let [a, b] = [i, j].map(|i| mesh.edges[p.fan.edges[i]].other(p.vert));
        let shares = if i == j {
            let along = mesh.position(a) - p.origin;
            let t = (position - p.origin).dot(along) / along.length_squared().max(1e-12);
            [1.0 - t.clamp(0.0, 1.0), t.clamp(0.0, 1.0), 0.0]
        } else {
            shares_in_corner(p.origin, mesh.position(a), mesh.position(b), position)
        };
        mesh.mix_ties(new, &[(p.vert, shares[0]), (a, shares[1]), (b, shares[2])]);
        new
    };
    let on_edge: Vec<Option<VertId>> =
        (0..n).map(|i| (!p.bevelled[i]).then(|| place(p.edge_slide[i], i, i))).collect();
    let in_corner: Vec<Option<VertId>> = (0..p.fan.corners.len())
        .map(|i| {
            let j = (i + 1) % n;
            (p.bevelled[i] && p.bevelled[j]).then(|| place(p.corner_slide[i], i, j))
        })
        .collect();
    // The point where a corner touches one of its bevelled edges.
    let corner_point = |i: usize| in_corner[i].or(on_edge[i]).or(on_edge[(i + 1) % n]);

    // Walk around the vertex: across each bevelled edge and across each untouched corner.
    #[derive(Clone, Copy)]
    enum Part {
        Edge(usize),
        Corner(usize),
    }
    let mut parts = Vec::new();
    for i in 0..n {
        if p.bevelled[i] {
            let before = (i + n - 1) % n;
            if let (Some(a), Some(b)) = (corner_point(before), corner_point(i)) {
                parts.push((Part::Edge(i), a, b));
            }
        } else if i < p.fan.corners.len()
            && let (Some(a), Some(b)) = (on_edge[i], on_edge[(i + 1) % n])
        {
            parts.push((Part::Corner(i), a, b));
        }
    }
    let mut sides: Vec<Side> = Vec::with_capacity(parts.len());
    // Two sides between the same two points are one and the same line, so they share it.
    let shared = p.fan.closed && parts.len() == 2;
    for &(part, a, b) in &parts {
        let (curved, control) = match part {
            Part::Corner(_) => (round_corners, p.origin),
            Part::Edge(_) if shared => (true, p.origin),
            Part::Edge(i) => {
                let end = mesh.edges[p.fan.edges[i]];
                let along = end.verts.map(|v| mesh.position(v));
                let along = (along[0] - along[1]).normalize_or_zero();
                let middle = (mesh.position(a) + mesh.position(b)) * 0.5;
                (true, p.origin + along * (middle - p.origin).dot(along))
            }
        };
        let mut verts = vec![a];
        if a == b {
            verts.resize(shape.segments, a);
        } else if curved && !(shared && sides.iter().any(|s| s.curved)) {
            let points: Vec<Vec3> =
                shape.points(mesh.position(a), mesh.position(b), control).collect();
            for (i, q) in (1..).zip(points) {
                let new = mesh.make_vert(q);
                let t = i as f32 / shape.segments as f32;
                mesh.mix_ties(new, &[(a, 1.0 - t), (b, t)]);
                verts.push(new);
            }
        }
        verts.push(b);
        sides.push(Side { verts, curved });
    }
    if shared {
        // The first curved side has the points; an untouched corner has none of its own.
        let master = usize::from(!sides[0].curved);
        let mut line = sides[master].verts.clone();
        line.reverse();
        sides[1 - master].verts = line;
    }

    let mut out = Ring::default();
    for (&(part, ..), side) in parts.iter().zip(&sides) {
        match part {
            Part::Edge(i) => {
                out.ends.insert(p.fan.edges[i], side.verts.clone());
            }
            Part::Corner(i) => {
                let mut verts = side.verts.clone();
                verts.reverse();
                out.corners.insert(p.fan.corners[i], verts);
            }
        }
    }
    for (i, &l) in p.fan.corners.iter().enumerate() {
        if let (false, Some(v)) = (out.corners.contains_key(&l), corner_point(i)) {
            out.corners.insert(l, vec![v]);
        }
    }
    if sides.len() >= if p.fan.closed { 3 } else { 2 } {
        out.patch = sides;
    }
    out
}

struct Maker {
    values: HashMap<VertId, Corner>,
    made: Vec<FaceId>,
    smooth: bool,
}

impl Maker {
    /// Makes a face, leaving out corners that coincide.
    fn face(&mut self, mesh: &mut BMesh, verts: &[VertId]) -> Result<(), TopologyError> {
        let mut polygon: Vec<(VertId, Corner)> = Vec::with_capacity(verts.len());
        for v in verts {
            if polygon.iter().all(|c| c.0 != *v) {
                polygon.push((*v, self.values.get(v).copied().unwrap_or_default()));
            }
        }
        if polygon.len() >= 3 {
            let f = mesh.make_face_with(&polygon)?;
            mesh.faces[f].smooth = self.smooth;
            self.made.push(f);
        }
        Ok(())
    }

    fn fill(
        &mut self,
        mesh: &mut BMesh,
        sides: &[Side],
        p: &Plan,
        shape: &Profile,
    ) -> Result<(), TopologyError> {
        let (n, s) = (sides.len(), shape.segments);
        if n < 3 || s < 2 || !p.fan.closed || sides.iter().any(|side| !side.curved) {
            // One polygon through all points.
            let outline: Vec<VertId> = sides.iter().flat_map(|side| side.verts.clone()).collect();
            return self.face(mesh, &outline);
        }

        // Each corner of the patch gets a square grid of `half` by `half` quads. With an even
        // segment count the grids meet in the middle; with an odd one, a strip runs between
        // neighbours and a small polygon sits in the centre.
        let half = s / 2;
        let odd = s % 2 == 1;
        let corner = |i: usize| mesh.position(sides[i].verts[0]);
        let flat = (0..n).map(corner).sum::<Vec3>() / n as f32;
        let up = p.origin - flat;
        let center = flat + up * shape.rise();
        // An arc rises by its chord squared over 8 radii; the radius of a round cube corner is
        // 0.866 times the length of `up`.
        let bulge = up / up.length_squared().max(1e-12) * (0.394 * shape.rise());
        // A line from the outline to the centre, bent like the surface.
        let bend = |a: Vec3, b: Vec3, t: f32| {
            a.lerp(b, t) + bulge * (a.distance_squared(b) * 4.0 * t * (1.0 - t))
        };
        let inner: Vec<Vec3> = (0..n)
            .map(|i| if odd { bend(center, corner(i), 1.0 / s as f32) } else { center })
            .collect();
        let mean = {
            let known: Vec<Corner> =
                sides.iter().filter_map(|x| self.values.get(&x.verts[0]).copied()).collect();
            let share = 1.0 / known.len() as f32;
            if known.is_empty() {
                Corner::default()
            } else {
                Corner::mix(known.into_iter().map(|c| (c, share)))
            }
        };

        let size = half + 1;
        // `grids[i][k * size + j]`: `j` runs along side `i`, `k` back along the side before it.
        let mut grids = vec![vec![VertId::default(); size * size]; n];
        let positions: Vec<Vec<Vec3>> = (0..n)
            .map(|i| {
                let (next, before) = (&sides[i].verts, &sides[(i + n - 1) % n].verts);
                let bottom = |j: usize| mesh.position(next[j]);
                let left = |k: usize| mesh.position(before[s - k]);
                let steps = half as f32;
                let (far, near) = (bottom(half), left(half));
                let middle = inner[i];
                (0..size * size)
                    .map(|at| {
                        let (j, k) = (at % size, at / size);
                        let (u, v) = (j as f32 / steps, k as f32 / steps);
                        // Coons patch between the two outline halves and the two inner lines.
                        let right = bend(far, middle, v);
                        let top = bend(near, middle, u);
                        bottom(j).lerp(top, v) + left(k).lerp(right, u)
                            - bottom(0).lerp(far, u).lerp(near.lerp(middle, u), v)
                    })
                    .collect()
            })
            .collect();
        let corners: Vec<(VertId, f32)> =
            sides.iter().map(|side| (side.verts[0], 1.0 / n as f32)).collect();
        let shared_center = (!odd).then(|| {
            let v = mesh.make_vert(center);
            mesh.mix_ties(v, &corners);
            v
        });
        for i in 0..n {
            for k in 0..size {
                for j in 0..size {
                    grids[i][k * size + j] = if k == 0 {
                        sides[i].verts[j]
                    } else if j == 0 {
                        sides[(i + n - 1) % n].verts[s - k]
                    } else if let Some(center) = shared_center.filter(|_| j == half && k == half) {
                        center
                    } else if !odd && k == half && i > 0 {
                        // The line towards the centre is shared with the grid before.
                        grids[i - 1][j * size + half]
                    } else if !odd && j == half && i == n - 1 {
                        grids[0][half * size + k]
                    } else {
                        let v = mesh.make_vert(positions[i][k * size + j]);
                        let (s, t) = (j as f32 / half as f32, k as f32 / half as f32);
                        let before = &sides[(i + n - 1) % n].verts;
                        let mut parts = vec![
                            (sides[i].verts[j], (1.0 - t) + 1e-3),
                            (before[sides[i].verts.len() - 1 - k], (1.0 - s) + 1e-3),
                        ];
                        parts.extend(corners.iter().map(|&(v, share)| (v, share * s * t)));
                        mesh.mix_ties(v, &parts);
                        self.values.insert(v, mean);
                        v
                    };
                }
            }
        }
        for grid in &grids {
            for k in 0..half {
                for j in 0..half {
                    let at = k * size + j;
                    self.face(
                        mesh,
                        &[grid[at], grid[at + 1], grid[at + size + 1], grid[at + size]],
                    )?;
                }
            }
        }
        if odd {
            for i in 0..n {
                let next = (i + 1) % n;
                for m in 0..half {
                    let (a, b) = (grids[i][m * size + half], grids[i][(m + 1) * size + half]);
                    let (c, d) = (grids[next][half * size + m], grids[next][half * size + m + 1]);
                    self.face(mesh, &[a, c, d, b])?;
                }
            }
            let middle: Vec<VertId> = grids.iter().map(|g| g[size * size - 1]).collect();
            self.face(mesh, &middle)?;
        }
        Ok(())
    }
}
