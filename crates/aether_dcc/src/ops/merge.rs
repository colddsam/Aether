//! Merge by distance: welds nearby vertices and removes what collapses.

use std::collections::HashMap;

use glam::{IVec3, Vec3};

use super::DccError;
use crate::corners::Corner;
use crate::mesh::*;

pub fn merge_by_distance(mesh: &mut BMesh, distance: f32) -> Result<(), DccError> {
    let mut verts: Vec<VertId> = mesh.selected_verts().collect();
    if verts.is_empty() {
        verts = mesh.verts.keys().collect();
    }
    // Each vertex joins the first earlier one that is close enough and was itself kept.
    let cell = |p: Vec3| (p / distance.max(1e-6)).floor().as_ivec3();
    let mut grid: HashMap<IVec3, Vec<VertId>> = HashMap::new();
    let mut target: HashMap<VertId, VertId> = HashMap::new();
    for &v in &verts {
        let p = mesh.position(v);
        let home = cell(p);
        let near = (0..27).find_map(|i| {
            let around = IVec3::new(i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1);
            let candidates = grid.get(&home.saturating_add(around))?;
            candidates.iter().copied().find(|&k| mesh.position(k).distance(p) <= distance)
        });
        match near {
            Some(kept) => {
                target.insert(v, kept);
            }
            None => grid.entry(home).or_default().push(v),
        }
    }
    weld(mesh, &target)
}

/// Replaces vertices by others. Faces that fold onto themselves are cut into their simple
/// parts; parts without area and duplicates disappear.
pub fn weld(mesh: &mut BMesh, target: &HashMap<VertId, VertId>) -> Result<(), DccError> {
    let kept = |v: VertId| target.get(&v).copied().unwrap_or(v);
    let mut faces = Vec::new();
    let mut edges = Vec::new();
    for &v in target.keys() {
        edges.extend(mesh.vert_edges(v));
        faces.extend(mesh.vert_loops(v).map(|l| mesh.loops[l].face));
    }
    // Hash maps iterate in a random order; sorting keeps the result reproducible for redo.
    faces.sort_unstable();
    faces.dedup();
    edges.extend(faces.iter().flat_map(|&f| mesh.face_loops(f)).map(|l| mesh.loops[l].edge));
    edges.sort_unstable();
    edges.dedup();
    let edges: Vec<_> = edges
        .into_iter()
        .map(|e| (mesh.edges[e].verts.map(kept), mesh.edges[e]))
        .filter(|([a, b], _)| a != b)
        .collect();
    let old: Vec<_> = faces.iter().map(|&f| (mesh.corners(f), mesh.faces[f])).collect();
    for f in faces {
        mesh.kill_face(f)?;
    }
    for (mut corners, face) in old {
        corners.iter_mut().for_each(|c| c.0 = kept(c.0));
        for part in simple_parts(corners) {
            match mesh.make_face_with(&part) {
                Ok(f) => {
                    let new = &mut mesh.faces[f];
                    (new.selected, new.smooth) = (face.selected, face.smooth);
                }
                Err(TopologyError::DuplicateFace) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    let mut merged: Vec<VertId> = target.keys().copied().collect();
    merged.sort_unstable();
    for v in merged {
        mesh.kill_vert(v)?;
    }
    // Loose edges stay loose; edges whose faces all collapsed go away.
    for ([a, b], old) in &edges {
        if old.radial.is_none() {
            mesh.ensure_edge(*a, *b)?;
        }
    }
    for ([a, b], old) in &edges {
        let Some(e) = mesh.find_edge(*a, *b) else { continue };
        let unused = mesh.edges[e].radial.is_none();
        if unused && !edges.iter().any(|(ends, o)| o.radial.is_none() && same(ends, &[*a, *b])) {
            mesh.kill_edge(e)?;
        } else {
            mesh.edges[e].seam |= old.seam;
            mesh.edges[e].sharp |= old.sharp;
        }
    }
    mesh.flush_selection();
    Ok(())
}

fn same(a: &[VertId; 2], b: &[VertId; 2]) -> bool {
    a == b || *a == [b[1], b[0]]
}

/// Splits a closed walk into polygons that visit no vertex twice.
fn simple_parts(corners: Vec<(VertId, Corner)>) -> Vec<Vec<(VertId, Corner)>> {
    let mut parts = Vec::new();
    let mut path: Vec<(VertId, Corner)> = Vec::new();
    for corner in corners {
        if let Some(start) = path.iter().position(|c| c.0 == corner.0) {
            let part = path.split_off(start);
            if part.len() >= 3 {
                parts.push(part);
            }
        }
        path.push(corner);
    }
    if path.len() >= 3 {
        parts.push(path);
    }
    parts
}
