//! Shared triangle meshes of the built-in primitives.

use std::sync::LazyLock;

use aether_dcc::RenderMesh;

use crate::components::Primitive;
use crate::scene::{Aabb, bounds_of};

static MESHES: LazyLock<[(RenderMesh, Aabb); Primitive::ALL.len()]> = LazyLock::new(|| {
    Primitive::ALL.map(|p| {
        // The shapes are constants, and a test builds every one of them.
        let mesh = p.shape().build().map(|mesh| RenderMesh::new(&mesh)).unwrap_or_default();
        let bounds = bounds_of(&mesh.positions);
        (mesh, bounds)
    })
});

/// The mesh of a primitive; each fits in a unit cube centred on the origin.
pub fn primitive_mesh(primitive: Primitive) -> &'static RenderMesh {
    &MESHES[primitive.index()].0
}

pub fn primitive_bounds(primitive: Primitive) -> Aabb {
    MESHES[primitive.index()].1
}
