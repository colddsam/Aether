//! Catmull-Clark subdivision. Builds a new mesh, since every face is replaced.

use glam::Vec3;
use slotmap::SecondaryMap;

use super::DccError;
use crate::corners::Corner;
use crate::mesh::*;

pub fn catmull_clark(old: &BMesh) -> Result<BMesh, DccError> {
    let mut new = BMesh { mode: old.mode, ..BMesh::default() };
    new.expect_ties_of(old);
    new.set_corner_layers(old.corner_layers());
    let mut centers: SecondaryMap<FaceId, Vec3> = SecondaryMap::new();
    for f in old.faces.keys() {
        centers.insert(f, old.face_center(f));
    }

    let mut vert_points: SecondaryMap<VertId, VertId> = SecondaryMap::new();
    for (v, vert) in &old.verts {
        let p = new.make_vert(smoothed(old, v, &centers));
        new.verts[p].selected = vert.selected;
        new.mix_ties_of(old, p, &[(v, 1.0)]);
        vert_points.insert(v, p);
    }
    let mut edge_points: SecondaryMap<EdgeId, VertId> = SecondaryMap::new();
    for (e, edge) in &old.edges {
        let [a, b] = edge.verts;
        let mut sum = old.position(a) + old.position(b);
        let mut count = 2.0;
        if old.edge_face_count(e) == 2 {
            sum += old.edge_faces(e).map(|f| centers[f]).sum::<Vec3>();
            count = 4.0;
        }
        let p = new.make_vert(sum / count);
        new.verts[p].selected = edge.selected;
        new.mix_ties_of(old, p, &[(a, 1.0), (b, 1.0)]);
        edge_points.insert(e, p);
        for end in [a, b] {
            let half = new.make_edge(vert_points[end], p)?;
            let half = &mut new.edges[half];
            (half.selected, half.seam, half.sharp) = (edge.selected, edge.seam, edge.sharp);
        }
    }
    for (f, face) in &old.faces {
        let center = new.make_vert(centers[f]);
        new.verts[center].selected = face.selected;
        let around: Vec<_> = old.face_verts(f).map(|v| (v, 1.0)).collect();
        new.mix_ties_of(old, center, &around);
        let share = 1.0 / face.len as f32;
        let middle = Corner::mix(old.face_loops(f).map(|l| (old.corner_values(l), share)));
        for l in old.face_loops(f) {
            let here = &old.loops[l];
            let prev = &old.loops[here.prev];
            let values = old.corner_values(l);
            let towards = |other| Corner::mix([(values, 0.5), (old.corner_values(other), 0.5)]);
            let quad = new.make_face_with(&[
                (vert_points[here.vert], values),
                (edge_points[here.edge], towards(here.next)),
                (center, middle),
                (edge_points[prev.edge], towards(here.prev)),
            ])?;
            let quad = &mut new.faces[quad];
            (quad.selected, quad.smooth) = (face.selected, face.smooth);
        }
    }
    new.flush_selection();
    Ok(new)
}

fn smoothed(mesh: &BMesh, v: VertId, centers: &SecondaryMap<FaceId, Vec3>) -> Vec3 {
    let p = mesh.position(v);
    let (mut borders, mut border_sum) = (0, Vec3::ZERO);
    let (mut n, mut middles) = (0.0, Vec3::ZERO);
    for e in mesh.vert_edges(v) {
        let other = mesh.position(mesh.edges[e].other(v));
        if mesh.edge_face_count(e) == 2 {
            n += 1.0;
            middles += (p + other) * 0.5;
        } else {
            borders += 1;
            border_sum += other;
        }
    }
    match borders {
        0 if n >= 1.0 => {
            let faces = mesh.vert_loops(v).map(|l| centers[mesh.loops[l].face]);
            let (sum, count) = faces.fold((Vec3::ZERO, 0.0), |(s, c), x| (s + x, c + 1.0));
            (sum / count + 2.0 * middles / n + (n - 3.0) * p) / n
        }
        // Borders become smooth curves; corners and junctions stay in place.
        2 if n > 0.0 => p * 0.75 + border_sum * 0.125,
        _ => p,
    }
}
