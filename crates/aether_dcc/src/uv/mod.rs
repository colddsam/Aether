//! UV unwrapping: cut the surface into charts, flatten each one, and pack them into the unit
//! square.

mod chart;
mod lscm;
mod pack;

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::mesh::*;
use crate::ops::DccError;
use chart::Chart;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum UnwrapMethod {
    /// Cut along the seams and flatten every piece with as little angle distortion as possible
    /// (LSCM). Pieces that cannot lie flat, such as an uncut sphere, are cut further by
    /// `smart_box`.
    #[default]
    Seams,
    /// Project faces onto the side of a box that they face most. Seams are respected.
    SmartBox,
}

/// How evenly a mesh is unwrapped, for tests and user interfaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct UvReport {
    pub charts: usize,
    /// Average ratio of the larger to the smaller stretch, weighted by area. 1 is ideal.
    pub angle_distortion: f32,
    /// Share of the unit square that is covered.
    pub coverage: f32,
    /// Triangles that are mirrored in UV space.
    pub flipped: usize,
}

/// Unwraps the whole mesh. `margin` is the gap between charts as a fraction of the square.
pub(crate) fn unwrap(mesh: &mut BMesh, method: UnwrapMethod, margin: f32) -> Result<(), DccError> {
    if mesh.faces.is_empty() {
        return Err("there are no faces to unwrap".into());
    }
    let mut finished: Vec<Chart> = Vec::new();
    let boxes = |faces: Vec<FaceId>, out: &mut Vec<Chart>| {
        let axes = chart::box_sides(mesh, &faces);
        for (faces, side) in chart::split(mesh, &faces, |f| axes[f]) {
            let mut chart = Chart::new(mesh, &faces);
            chart.project(side);
            out.push(chart);
        }
    };
    let all: Vec<FaceId> = mesh.faces.keys().collect();
    match method {
        UnwrapMethod::SmartBox => boxes(all, &mut finished),
        UnwrapMethod::Seams => {
            for (faces, ()) in chart::split(mesh, &all, |_| ()) {
                let mut chart = Chart::new(mesh, &faces);
                if chart.is_disk() && lscm::flatten(&mut chart) {
                    finished.push(chart);
                } else {
                    boxes(faces, &mut finished);
                }
            }
        }
    }
    for chart in &mut finished {
        chart.match_surface_area();
        chart.align();
    }
    pack::pack(&mut finished, margin.clamp(0.0, 0.1));
    for chart in &finished {
        chart.store(mesh);
    }
    Ok(())
}

/// Measures the current UVs.
pub fn report(mesh: &BMesh) -> UvReport {
    let (mut weight, mut distortion, mut covered, mut flipped) = (0.0, 0.0, 0.0, 0);
    let all: Vec<FaceId> = mesh.faces.keys().collect();
    crate::render_mesh::for_each_triangle(mesh, &all, |_, corners| {
        let [a, b, c] = corners.map(|l| mesh.position(mesh.loops[l].vert));
        let [ta, tb, tc] = corners.map(|l| mesh.loops[l].uv);
        let normal = (b - a).cross(c - a);
        let area = normal.length() * 0.5;
        let uv_area = (tb - ta).perp_dot(tc - ta) * 0.5;
        flipped += usize::from(uv_area < 0.0);
        covered += uv_area.abs();
        if let Some([larger, smaller]) = stretch([a, b, c], [ta, tb, tc])
            && smaller > 0.0
        {
            distortion += larger / smaller * area;
            weight += area;
        }
    });
    let charts = chart::split_by_uv(mesh);
    UvReport {
        charts,
        angle_distortion: if weight > 0.0 { distortion / weight } else { 0.0 },
        coverage: covered,
        flipped,
    }
}

/// Largest and smallest stretch of the map from UV space to the surface.
fn stretch([a, b, c]: [Vec3; 3], [ta, tb, tc]: [Vec2; 3]) -> Option<[f32; 2]> {
    let doubled = (tb - ta).perp_dot(tc - ta);
    if doubled == 0.0 {
        return None;
    }
    let du = ((b - a) * (tc.y - ta.y) - (c - a) * (tb.y - ta.y)) / doubled;
    let dv = ((c - a) * (tb.x - ta.x) - (b - a) * (tc.x - ta.x)) / doubled;
    let (e, f, g) = (du.length_squared(), du.dot(dv), dv.length_squared());
    let root = ((e - g).powi(2) + 4.0 * f * f).sqrt();
    Some([((e + g + root) * 0.5).sqrt(), ((e + g - root) * 0.5).max(0.0).sqrt()])
}
