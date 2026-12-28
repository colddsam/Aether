//! Aether core: the scene (archetype ECS + hierarchy), the serializable
//! [`EngineCommand`] set, and the [`CommandBus`] through which every edit flows.

pub mod command;
pub mod command_bus;
pub mod components;
pub mod document;
pub mod interchange;
mod materials;
pub mod mesh;
pub mod picking;
pub mod scene;

pub use aether_dcc as dcc;
pub use command::{CommandError, CreateMesh, DccCommand, EngineCommand};
pub use command_bus::{CommandBus, CommandReport, CommandSource, LogEntry};
pub use components::*;
pub use document::{DocumentError, SceneDocument};
pub use glam;
pub use materials::{GraphAsset, GraphId, GraphRecord, ImageAsset, ImageRecord};
pub use scene::{Aabb, Geometry, MeshInstance, Scene, SceneError};
