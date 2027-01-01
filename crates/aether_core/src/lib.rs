//! Aether core: the scene (archetype ECS + hierarchy), the serializable
//! [`EngineCommand`] set, and the [`CommandBus`] through which every edit flows.

mod animation;
mod audio;
pub mod command;
pub mod command_bus;
pub mod components;
pub mod document;
#[cfg(feature = "editing")]
pub mod interchange;
pub mod layers;
mod links;
pub mod logic_graph;
mod materials;
pub mod mesh;
mod physics;
pub mod picking;
mod render_settings;
#[cfg(feature = "editing")]
mod rigging;
pub mod scene;
mod scripts;
pub mod splats;

pub use aether_asset as asset;
#[cfg(feature = "editing")]
pub use aether_dcc as dcc;
pub use animation::{
    Animator, Attachment, BlendNode, BlendParameter, BlendTree, Ik, LinePoint, Morphs, PlanePoint,
    RigAsset, RigId, RigRecord, Skinned,
};
pub use audio::{
    AudioListener, AudioSettings, AudioSource, Patch, Sound, SoundAsset, SoundFile, SoundId,
    SoundRecord, SynthPreset, Wave,
};
pub use command::{CommandError, EngineCommand};
#[cfg(feature = "editing")]
pub use command::{CreateMesh, DccCommand};
pub use command_bus::{CommandBus, CommandReport, CommandSource, LogEntry, Preview, Simulated};
pub use components::*;
pub use document::{DocumentError, SceneDocument};
pub use glam;
pub use layers::{FileData, Layers, LayersAsset, LayersId, LayersRecord, UsdPrim};
pub use links::{
    Agreed, Driven, Link, LinkAsset, LinkId, LinkRecord, LinkSource, LinkedItem, LinkedKind,
    LinkedPart,
};
pub use logic_graph::{LogicEdit, LogicGraph};
pub use materials::{GraphAsset, GraphId, GraphRecord, ImageAsset, ImageRecord};
pub use physics::{
    Body, BodyKind, Character, Collider, Joint, JointKind, PhysicsSettings, Pins, SoftBody,
};
pub use render_settings::{
    DebugView, GiMode, RenderOptions, RenderSettings, RenderSupport, RenderTier, SceneRendering,
};
#[cfg(feature = "editing")]
pub use rigging::{EditWeights, LAMP_BONE, SkinJob, hold, mover_of};
pub use scene::{Aabb, Geometry, MeshInstance, Scene, SceneError};
pub use scripts::{ScriptAsset, ScriptId, ScriptRecord, ScriptSource, check_script_name};
pub use splats::{Splat, SplatAsset, SplatCloud, SplatId, SplatRecord};
