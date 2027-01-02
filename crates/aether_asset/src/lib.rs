//! Data that both the editor and exported games use: triangles, images, material graphs, baked
//! meshes, rigs, and the archive that holds a game. It knows nothing about scenes or editing.

pub mod baked;
pub mod bytes;
pub mod image;
pub mod material_graph;
pub mod pak;
pub mod retarget;
pub mod rig;
pub mod texture;
pub mod triangles;

pub use baked::{BakedHulls, BakedMesh};
pub use glam;
pub use image::ImageFile;
pub use material_graph::{
    Compiled, GraphEdit, ImageId, MaterialGraph, NodeId, NodeKind, SurfaceMode,
};
pub use pak::{Pak, PakError, PakWriter};
pub use rig::{Rig, Ties};
pub use texture::{BlockFormat, Texture};
pub use triangles::{TriangleMesh, next_stamp};
