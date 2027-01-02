//! Aether's modeling kernel: an editable polygon mesh, its operators, and conversion to
//! triangles and files. It knows nothing about scenes, rendering or user interface.

mod corners;
pub mod data;
mod exchange;
pub mod glb;
pub mod glb_motion;
mod glb_rig;
pub mod mesh;
pub mod ops;
pub mod pick;
pub mod primitives;
pub mod render_mesh;
pub mod rigging;
pub mod sculpt;
pub mod select;
mod ties;
pub mod uv;

pub use aether_asset::{
    GraphEdit, ImageFile, ImageId, MaterialGraph, NodeId, NodeKind, SurfaceMode, image,
    material_graph,
};
pub use corners::{Corner, CornerLayers, MAX_UV_SETS};
pub use data::MeshDocument;
pub use exchange::{graph_from_glb, graph_to_glb};
pub use glam;
pub use mesh::{
    BMesh, Edge, EdgeId, Face, FaceId, Loop, LoopId, SelectMode, TopologyError, VertId, Vertex,
    index_of,
};
pub use ops::{BevelAffect, DccError, DccOp, DeleteWhat};
pub use pick::{Picker, ScreenView};
pub use primitives::Shape;
pub use render_mesh::RenderMesh;
pub use select::{Combine, SelectAction, SelectionState};
pub use uv::UnwrapMethod;
