//! Extrude and inset. Both cut a region of faces loose along its border and connect it back
//! with a wall of quads; they differ only in where the region then moves.

use std::collections::{HashMap, HashSet};

use glam::Vec3;

use super::{DccError, near_corner};
use crate::mesh::*;
use crate::ties::shares_in_corner;

/// A border edge of a region, directed as the region's face winds it.
struct Border {
    from: VertId,
    to: VertId,
    /// Points into the region, perpendicular to the edge and within the face.
    inward: Vec3,
}

struct Region {
    faces: Vec<FaceId>,
    /// All vertices of the region after it was cut loose.
    verts: Vec<VertId>,
    /// Border edges in terms of the new vertices.
    border: Vec<Border>,
    walls: Vec<FaceId>,
    /// Area-weighted average normal.
    normal: Vec3,
}

/// Groups faces that are connected through shared edges.
fn components(mesh: &BMesh, faces: &[FaceId]) -> Vec<Vec<FaceId>> {
    let mut left: HashSet<FaceId> = faces.iter().copied().collect();
    let mut out = Vec::new();
    for &start in faces {
        if !left.remove(&start) {
            continue;
        }
        let mut group = vec![start];
        let mut i = 0;
        while i < group.len() {
            for l in mesh.face_loops(group[i]) {
                for g in mesh.edge_faces(mesh.loops[l].edge) {
                    if left.remove(&g) {
                        group.push(g);
                    }
                }
            }
            i += 1;
        }
        out.push(group);
    }
    out
}

/// Cuts connected faces loose. Returns `None` for a closed surface, which has no border. With
/// `keep_base`, a region that is a whole open surface leaves a flipped copy behind, so that
/// extruding a plane gives a solid.
fn detach(mesh: &mut BMesh, faces: &[FaceId], keep_base: bool) -> Result<Option<Region>, DccError> {
    let set: HashSet<FaceId> = faces.iter().copied().collect();
    let normal = faces.iter().map(|&f| mesh.face_area_normal(f)).sum::<Vec3>().normalize_or_zero();

    let mut walls = Vec::new();
    let mut whole_surface = true;
    let mut old_edges = Vec::new();
    let mut seen = HashSet::new();
    for &f in faces {
        let face_normal = mesh.face_normal(f);
        for l in mesh.face_loops(f) {
            let here = &mesh.loops[l];
            if seen.insert(here.edge) {
                old_edges.push(here.edge);
            }
            let inside = mesh.edge_faces(here.edge).filter(|g| set.contains(g)).count();
            whole_surface &= mesh.edge_faces(here.edge).all(|g| set.contains(&g));
            if inside == 1 {
                let to = mesh.loops[here.next];
                let along = mesh.position(to.vert) - mesh.position(here.vert);
                let inward = face_normal.cross(along).normalize_or_zero();
                walls.push((
                    here.vert,
                    to.vert,
                    mesh.corner_values(l),
                    mesh.corner_values(here.next),
                    inward,
                    mesh.faces[f].smooth,
                ));
            }
        }
    }
    if walls.is_empty() {
        return Ok(None);
    }
    let base = (keep_base && whole_surface).then(|| {
        faces.iter().map(|&f| (mesh.corners(f), mesh.faces[f].smooth)).collect::<Vec<_>>()
    });

    // Border vertices are duplicated; inner ones simply move along with the region.
    let mut copies: HashMap<VertId, VertId> = HashMap::new();
    let mut verts = Vec::new();
    let mut visited = HashSet::new();
    for &f in faces {
        for v in mesh.face_verts(f).collect::<Vec<_>>() {
            if !visited.insert(v) {
                continue;
            }
            let inner = base.is_none()
                && mesh.vert_edges(v).all(|e| {
                    mesh.edge_face_count(e) >= 2 && mesh.edge_faces(e).all(|g| set.contains(&g))
                });
            if inner {
                verts.push(v);
            } else {
                let copy = mesh.make_vert(mesh.position(v));
                mesh.mix_ties(copy, &[(v, 1.0)]);
                copies.insert(v, copy);
                verts.push(copy);
            }
        }
    }
    let moved = |v: VertId| copies.get(&v).copied().unwrap_or(v);

    let mut new_faces = Vec::with_capacity(faces.len());
    for &f in faces {
        let mut corners = mesh.corners(f);
        if corners.iter().any(|(v, _)| copies.contains_key(v)) {
            corners.iter_mut().for_each(|c| c.0 = moved(c.0));
            new_faces.push(mesh.replace_face(f, &corners)?);
        } else {
            new_faces.push(f);
        }
    }
    for &e in &old_edges {
        let Edge { verts: [a, b], seam, sharp, .. } = mesh.edges[e];
        if let Some(copy) = mesh.find_edge(moved(a), moved(b)) {
            let edge = &mut mesh.edges[copy];
            (edge.seam, edge.sharp) = (seam, sharp);
        }
    }
    let (mut wall_faces, mut border) = (Vec::new(), Vec::new());
    for (a, b, at_a, at_b, inward, smooth) in walls {
        let (a2, b2) = (moved(a), moved(b));
        let wall = mesh.make_face_with(&[(a, at_a), (b, at_b), (b2, at_b), (a2, at_a)])?;
        mesh.faces[wall].smooth = smooth;
        wall_faces.push(wall);
        border.push(Border { from: a2, to: b2, inward });
    }
    for (mut corners, smooth) in base.into_iter().flatten() {
        corners.reverse();
        let f = mesh.make_face_with(&corners)?;
        mesh.faces[f].smooth = smooth;
    }
    // Inner edges that led to a border vertex now lead to its copy.
    for e in old_edges {
        if mesh.edges[e].radial.is_none() {
            mesh.kill_edge(e)?;
        }
    }
    // In a fixed order: redo must reuse the arena slots in the same way.
    let mut old_verts: Vec<VertId> = copies.keys().copied().collect();
    old_verts.sort_unstable();
    for v in old_verts {
        if mesh.verts[v].edge.is_none() {
            mesh.kill_vert(v)?;
        }
    }
    Ok(Some(Region { faces: new_faces, verts, border, walls: wall_faces, normal }))
}

fn detach_selected(
    mesh: &mut BMesh,
    individual: bool,
    keep_base: bool,
) -> Result<Vec<Region>, DccError> {
    let faces: Vec<FaceId> = mesh.selected_faces().collect();
    let groups = if individual {
        faces.iter().map(|&f| vec![f]).collect()
    } else {
        components(mesh, &faces)
    };
    let mut regions = Vec::new();
    for group in groups {
        regions.extend(detach(mesh, &group, keep_base)?);
    }
    if regions.is_empty() {
        return Err("the selection is a closed surface without a border; select part of it".into());
    }
    let tops: Vec<FaceId> = regions.iter().flat_map(|r| r.faces.iter().copied()).collect();
    mesh.select_only_faces(&tops);
    Ok(regions)
}

pub fn extrude(
    mesh: &mut BMesh,
    distance: f32,
    offset: Vec3,
    individual: bool,
) -> Result<(), DccError> {
    if mesh.selected_faces().next().is_some() {
        for region in detach_selected(mesh, individual, true)? {
            for v in region.verts {
                mesh.verts[v].position += region.normal * distance + offset;
            }
        }
        return Ok(());
    }
    let shift = mesh.selection_normal() * distance + offset;
    let edges: Vec<EdgeId> = mesh.selected_edges().collect();
    let verts: Vec<VertId> = if edges.is_empty() {
        mesh.selected_verts().collect()
    } else {
        let mut verts: Vec<VertId> = edges.iter().flat_map(|&e| mesh.edges[e].verts).collect();
        verts.sort_unstable();
        verts.dedup();
        verts
    };
    if verts.is_empty() {
        return Err("select something to extrude".into());
    }
    mesh.clear_selection();
    let mut copies: HashMap<VertId, VertId> = HashMap::new();
    for &v in &verts {
        let copy = mesh.make_vert(mesh.position(v) + shift);
        mesh.mix_ties(copy, &[(v, 1.0)]);
        copies.insert(v, copy);
    }
    copies.values().for_each(|&v| mesh.verts[v].selected = true);
    if edges.is_empty() {
        for v in verts {
            mesh.make_edge(v, copies[&v])?;
        }
        return Ok(());
    }
    for e in edges {
        // Wind the new quad opposite to the neighbouring face, so their normals agree.
        let (a, b) = match mesh.edges[e].radial {
            Some(l) => (mesh.loops[mesh.loops[l].next].vert, mesh.loops[l].vert),
            None => (mesh.edges[e].verts[0], mesh.edges[e].verts[1]),
        };
        mesh.make_face(&[a, b, copies[&b], copies[&a]])?;
        if let Some(top) = mesh.find_edge(copies[&a], copies[&b]) {
            mesh.edges[top].selected = true;
        }
    }
    Ok(())
}

pub fn inset(
    mesh: &mut BMesh,
    thickness: f32,
    depth: f32,
    individual: bool,
) -> Result<(), DccError> {
    if mesh.selected_faces().next().is_none() {
        return Err("select faces to inset".into());
    }
    for region in detach_selected(mesh, individual, false)? {
        let mut moves: HashMap<VertId, Vec<Vec3>> = HashMap::new();
        for b in &region.border {
            moves.entry(b.from).or_default().push(b.inward);
            moves.entry(b.to).or_default().push(b.inward);
        }
        let shift = |v: VertId| {
            let Some(inward) = moves.get(&v) else { return Vec3::ZERO };
            let sum: Vec3 = inward.iter().sum();
            // The miter point keeps the same distance to both edges. Needle-sharp corners are
            // limited, since their miter would run away.
            let along = sum.length_squared() / inward.len() as f32;
            sum * (thickness / along.max(0.1))
        };
        // Slide the UVs and colours along, so that they keep their place on the surface.
        let values: Vec<_> = region
            .faces
            .iter()
            .flat_map(|&f| mesh.face_loops(f))
            .map(|l| {
                let v = mesh.loops[l].vert;
                (l, near_corner(mesh, l, mesh.position(v) + shift(v)))
            })
            .collect();
        for (l, values) in values {
            mesh.set_corner_values(l, values);
        }
        for &wall in &region.walls {
            let loops: Vec<LoopId> = mesh.face_loops(wall).collect();
            // Corners 2 and 3 touch the region along the wall's upper edge.
            let across = mesh.loops[loops[2]].radial_next;
            let after = mesh.loops[across].next;
            mesh.set_corner_values(loops[3], mesh.corner_values(across));
            mesh.set_corner_values(loops[2], mesh.corner_values(after));
        }
        // What moves a vertex changes on its way across the surface, too.
        if mesh.has_ties() {
            let before = mesh.clone();
            for &v in moves.keys() {
                slide_ties(mesh, &before, v, before.position(v) + shift(v));
            }
        }
        for &v in &region.verts {
            let delta = shift(v) + region.normal * depth;
            mesh.verts[v].position += delta;
        }
    }
    Ok(())
}

/// Lets `v` move like the place that it slides to, on the best of the faces around it.
fn slide_ties(mesh: &mut BMesh, before: &BMesh, v: VertId, to: Vec3) {
    let origin = before.position(v);
    let corners = before.vert_loops(v).map(|l| {
        let l = &before.loops[l];
        let [a, b] = [l.next, l.prev].map(|l| before.loops[l].vert);
        let ends = [origin, before.position(a), before.position(b)];
        let shares = shares_in_corner(ends[0], ends[1], ends[2], to);
        let reached: Vec3 = ends.iter().zip(shares).map(|(&end, share)| end * share).sum();
        (reached.distance_squared(to), [(v, shares[0]), (a, shares[1]), (b, shares[2])])
    });
    if let Some((_, parts)) = corners.min_by(|a, b| a.0.total_cmp(&b.0)) {
        mesh.mix_ties_of(before, v, &parts);
    }
}
