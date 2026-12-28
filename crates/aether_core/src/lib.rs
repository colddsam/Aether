//! Aether core: the scene (archetype ECS + hierarchy), the serializable
//! [`EngineCommand`] set, and the [`CommandBus`] through which every edit flows.

pub mod command;
pub mod command_bus;
pub mod components;
pub mod document;
pub mod mesh;
pub mod picking;
pub mod scene;

pub use command::{CommandError, EngineCommand};
pub use command_bus::{CommandBus, CommandReport, CommandSource, LogEntry};
pub use components::*;
pub use document::{DocumentError, SceneDocument};
pub use glam;
pub use scene::{Aabb, MeshInstance, Scene, SceneError};
