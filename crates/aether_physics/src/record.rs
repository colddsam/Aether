//! Lets a scene play by itself and writes down how its soft bodies move, for programs that cannot
//! simulate them.

use std::collections::BTreeMap;

use aether_core::glam::Vec3;
use aether_core::interchange::SoftRecording;
use aether_core::{CommandBus, EntityId, Scene, SceneDocument, SoftBody};

use crate::{Physics, TICK_RATE};

const SECONDS: u32 = 4;
/// Pictures per second. A whole number of ticks lies between two of them.
const RATE: u32 = 20;

/// Records the soft bodies of a scene from how it starts. Scripts, clips and players do
/// nothing. `None` if there are no soft bodies.
pub fn record_soft_bodies(scene: &Scene) -> Option<SoftRecording> {
    let mut ids = Vec::new();
    scene.collect_with::<SoftBody>(&mut ids);
    if ids.is_empty() {
        return None;
    }
    // A scene that could be edited can also be copied.
    let mut bus = CommandBus::new(SceneDocument::capture(scene).build().ok()?);
    bus.begin_play();
    let mut physics = Physics::default();
    physics.start(&mut bus);
    // With the meshes that play has, which have enough points to bend.
    let start = SceneDocument::capture(bus.scene()).build().ok()?;
    let mut shapes: BTreeMap<EntityId, Vec<Vec<Vec3>>> = BTreeMap::new();
    let ticks = TICK_RATE as u32 / RATE;
    for _ in 0..SECONDS * RATE {
        (0..ticks).for_each(|_| physics.world.tick());
        physics.show(&mut bus, 1.0).ok()?;
        for (id, points) in physics.soft_shapes() {
            shapes.entry(id).or_default().push(points.to_vec());
        }
    }
    Some(SoftRecording { scene: start, rate: RATE as f32, shapes })
}
