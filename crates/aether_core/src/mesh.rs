//! Triangles of the built-in primitives, which all entities share.

use std::sync::{Arc, OnceLock};

use aether_asset::{BakedMesh, TriangleMesh};

use crate::components::Primitive;
use crate::scene::{Aabb, bounds_of};

struct Shared {
    mesh: Arc<BakedMesh>,
    bounds: Aabb,
}

type Primitives = [Shared; Primitive::ALL.len()];

static MESHES: OnceLock<Primitives> = OnceLock::new();

fn shared(mesh: Arc<BakedMesh>) -> Shared {
    let bounds = bounds_of(&mesh.triangles.positions);
    Shared { mesh, bounds }
}

fn meshes() -> &'static Primitives {
    MESHES.get_or_init(|| Primitive::ALL.map(|p| shared(Arc::new(plain(p)))))
}

#[cfg(feature = "editing")]
fn plain(primitive: Primitive) -> BakedMesh {
    // The shapes are constants, and a test builds every one of them.
    let mesh = primitive.shape().build().map(|m| aether_dcc::RenderMesh::new(&m));
    let mesh = mesh.unwrap_or_default();
    BakedMesh {
        triangles: Arc::new(TriangleMesh::clone(&mesh)),
        point_of: mesh.point_of(),
        meshlets: Vec::new(),
        hulls: Vec::new(),
        ties: None,
    }
}

/// Without the modeling kit, primitives stay empty until [`use_primitives`] brings them.
#[cfg(not(feature = "editing"))]
fn plain(_: Primitive) -> BakedMesh {
    BakedMesh {
        triangles: Arc::new(TriangleMesh::default()),
        point_of: Vec::new(),
        meshlets: Vec::new(),
        hulls: Vec::new(),
        ties: None,
    }
}

/// Takes the primitives from an exported game, in the order of [`Primitive::ALL`]. Only does
/// something before they are first used.
pub fn use_primitives(meshes: [Arc<BakedMesh>; Primitive::ALL.len()]) {
    let _ = MESHES.set(meshes.map(shared));
}

/// The mesh of a primitive; each fits in a unit cube centred on the origin.
pub fn primitive_mesh(primitive: Primitive) -> &'static TriangleMesh {
    &meshes()[primitive.index()].mesh.triangles
}

/// The same with its meshlets and hulls, if it has them.
pub fn primitive_baked(primitive: Primitive) -> &'static Arc<BakedMesh> {
    &meshes()[primitive.index()].mesh
}

pub fn primitive_bounds(primitive: Primitive) -> Aabb {
    meshes()[primitive.index()].bounds
}
