//! Physics: rigid bodies, joints, cloth and characters.
//!
//! [`PhysicsWorld`] simulates in ticks of equal length with extended position based dynamics
//! (Müller et al. 2020): every tick finds contacts once and then takes several small steps, each
//! of which moves bodies, corrects positions and derives velocities from that. [`Physics`] ties
//! a world to a scene.

mod bodies;
mod broadphase;
mod character;
mod contact;
pub mod decompose;
mod gjk;
pub mod hull;
mod joints;
#[cfg(feature = "editing")]
mod record;
mod scene_sync;
pub mod shape;
mod soft;
pub mod tri_mesh;
mod world;

pub use bodies::{Bodies, Motion};
#[cfg(feature = "editing")]
pub use decompose::decompose;
pub use hull::Hull;
#[cfg(feature = "editing")]
pub use record::record_soft_bodies;
#[cfg(feature = "editing")]
pub use scene_sync::dense_mesh;
pub use scene_sync::{DebugShape, Physics, pieces_of_collider};
pub use world::{Clock, ContactPoint, PhysicsWorld, RayHit, TICK, TICK_RATE, Touch};
