//! Shading flags and face orientation.

use std::collections::{HashMap, HashSet};

use glam::Vec3;

use super::{DccError, selected_or_all_faces};
use crate::mesh::*;

pub fn set_shading(mesh: &mut BMesh, smooth: bool, sharp_angle: Option<f32>) {
    let faces = selected_or_all_faces(mesh);
    for &f in &faces {
        mesh.faces[f].smooth = smooth;
    }
    let Some(angle) = sharp_angle.filter(|_| smooth) else { return };
    let limit = angle.to_radians().cos();
    let edges: HashSet<EdgeId> =
        faces.iter().flat_map(|&f| mesh.face_loops(f)).map(|l| mesh.loops[l].edge).collect();
    for e in edges {
        let mut around = mesh.edge_faces(e).map(|f| mesh.face_normal(f));
        let pair = (around.next(), around.next());
        drop(around);
        if let (Some(a), Some(b)) = pair {
            mesh.edges[e].sharp = a.dot(b) < limit;
        }
    }
}

pub fn flip_face(mesh: &mut BMesh, f: FaceId) -> Result<FaceId, TopologyError> {
    let mut corners = mesh.corners(f);
    corners.reverse();
    mesh.replace_face(f, &corners)
}

pub fn recalculate(mesh: &mut BMesh) -> Result<(), DccError> {
    let faces: Vec<FaceId> = mesh.faces.keys().collect();
    // Whether each reached face must flip to agree with the first face of its component.
    let mut flips: HashMap<FaceId, bool> = HashMap::new();
    let mut turn = Vec::new();
    for start in faces {
        if flips.contains_key(&start) {
            continue;
        }
        flips.insert(start, false);
        let mut group = vec![start];
        let mut i = 0;
        while i < group.len() {
            let f = group[i];
            for l in mesh.face_loops(f) {
                let here = &mesh.loops[l];
                let across = &mesh.loops[here.radial_next];
                // Orientation is only defined across edges with exactly two faces.
                if across.radial_next == l && across.face != f && !flips.contains_key(&across.face)
                {
                    let same_direction = across.vert == here.vert;
                    flips.insert(across.face, flips[&f] != same_direction);
                    group.push(across.face);
                }
            }
            i += 1;
        }
        // The signed volume tells inside from outside; open surfaces use their centre.
        let center = group.iter().map(|&f| mesh.face_center(f)).sum::<Vec3>() / group.len() as f32;
        let volume: f32 = group
            .iter()
            .map(|&f| {
                let volume = mesh.face_area_normal(f).dot(mesh.face_center(f) - center);
                if flips[&f] { -volume } else { volume }
            })
            .sum();
        turn.extend(group.into_iter().filter(|f| flips[f] != (volume < -1e-9)));
    }
    for f in turn {
        flip_face(mesh, f)?;
    }
    Ok(())
}
