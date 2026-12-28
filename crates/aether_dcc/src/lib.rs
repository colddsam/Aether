//! Aether's modeling kernel: an editable polygon mesh, its operators, and conversion to
//! triangles and files. It knows nothing about scenes, rendering or user interface.

pub mod data;
pub mod glb;
pub mod image;
pub mod material_graph;
pub mod mesh;
pub mod ops;
pub mod pick;
pub mod primitives;
pub mod render_mesh;
pub mod sculpt;
pub mod select;
pub mod uv;

pub use data::MeshDocument;
pub use glam;
pub use image::ImageFile;
pub use material_graph::{GraphEdit, ImageId, MaterialGraph, NodeId, NodeKind};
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
