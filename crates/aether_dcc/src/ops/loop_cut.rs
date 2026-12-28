//! Loop cut: splits every edge of a ring and connects the new vertices across the quads.

use super::DccError;
use crate::mesh::*;

pub fn loop_cut(mesh: &mut BMesh, start: EdgeId, cuts: usize, slide: f32) -> Result<(), DccError> {
    let (ring, closure) = mesh.edge_ring(start);
    if ring.len() < 2 && closure.is_none() {
        return Err("a loop cut needs a four-sided face next to the edge".into());
    }
    if mesh.loop_count() + ring.len() * cuts * 8 > super::MAX_LOOPS {
        return Err("the cut would make the mesh too large".into());
    }
    let step = 1.0 / (cuts + 1) as f32;
    // Stay clear of the neighbouring edges, which would create faces without area.
    let shift = slide * step * 0.98;
    let mut rows: Vec<Vec<VertId>> = Vec::with_capacity(ring.len());
    for r in &ring {
        // `split_edge` measures from the edge's first vertex and keeps that part.
        let forward = mesh.edges[r.edge].verts[0] == r.from;
        let position = |k: usize| {
            let t = (k + 1) as f32 * step + shift;
            if forward { t } else { 1.0 - t }
        };
        let mut row = vec![VertId::default(); cuts];
        let (mut edge, mut done) = (r.edge, 0.0);
        for i in 0..cuts {
            let k = if forward { i } else { cuts - 1 - i };
            let t = position(k);
            let (v, rest) = mesh.split_edge(edge, (t - done) / (1.0 - done))?;
            row[k] = v;
            (edge, done) = (rest, t);
        }
        rows.push(row);
    }

    mesh.clear_selection();
    let mut connect = |f: FaceId, a: &[VertId], b: &[VertId], twisted: bool| {
        let mut f = f;
        for k in 0..cuts {
            let other = b[if twisted { cuts - 1 - k } else { k }];
            let (new, edge) = mesh.split_face(f, a[k], other)?;
            mesh.edges[edge].selected = true;
            // Continue in whichever half holds the next pair.
            if let Some(&next) = a.get(k + 1)
                && mesh.face_verts(new).any(|v| v == next)
            {
                f = new;
            }
        }
        Ok::<(), TopologyError>(())
    };
    for i in 1..ring.len() {
        if let Some(f) = ring[i].face {
            connect(f, &rows[i - 1], &rows[i], false)?;
        }
    }
    if let Some(closure) = closure {
        connect(closure.face, &rows[rows.len() - 1], &rows[0], closure.twisted)?;
    }
    // The cut is the new selection, ready to be moved.
    rows.iter().flatten().for_each(|&v| mesh.verts[v].selected = true);
    if mesh.mode == SelectMode::Face {
        mesh.mode = SelectMode::Edge;
    }
    mesh.flush_selection();
    Ok(())
}
