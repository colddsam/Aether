//! Sculpting: spatial queries, brushes and remeshing.

mod brush;
mod bvh;
mod remesh;
mod surface;

pub use brush::{Brush, BrushKind, BrushPath, Falloff, SculptStroke};
pub use bvh::{Bvh, Hit};
pub(crate) use remesh::voxel_remesh;
pub use surface::SculptSurface;

use crate::mesh::BMesh;
use crate::ops::DccError;
use crate::render_mesh::RenderMesh;

/// Runs a brush along a path and returns the resulting stroke, without changing the mesh.
pub(crate) fn follow(mesh: &BMesh, path: &BrushPath) -> Result<SculptStroke, DccError> {
    let Some((&first, rest)) = path.points.split_first() else {
        return Err("a stroke needs at least one point".into());
    };
    if path.points.len() > 10_000 {
        return Err("a stroke may have at most 10000 points".into());
    }
    if rest.iter().any(|p| !p.is_finite()) {
        return Err("stroke points must be finite".into());
    }
    let mut surface = SculptSurface::new(mesh, &RenderMesh::new(mesh));
    surface.begin(path.brush, first)?;
    rest.iter().for_each(|&p| surface.extend(p));
    surface.finish().ok_or_else(|| {
        "the stroke changed nothing: its points must lie on the mesh, in local space".into()
    })
}
