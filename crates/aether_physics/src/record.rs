//! Lets a scene play by itself and writes down how its soft bodies move, for programs that cannot
//! simulate them.

use std::collections::BTreeMap;

use aether_core::glam::Vec3;
use aether_core::interchange::{SoftRecording, Stopped, WantedRecording};
use aether_core::{CommandBus, EntityId, MeshSource, Scene, SceneDocument, SoftBody};

use crate::{Physics, TICK_RATE};

const SECONDS: u32 = 4;
/// Pictures per second, the best first. A whole number of ticks lies between two of them.
const RATES: [u32; 3] = [20, 10, 5];

/// Records soft bodies from how the scene starts. Scripts, clips and players do nothing. Large
/// meshes get fewer pictures, and those that do not fit at all get none, which is known before
/// anything is simulated. `go_on` hears which share is done, and ends the recording by returning
/// false. The result is `None` if none of the entities is a soft body.
pub fn record_soft_bodies(
    scene: &Scene,
    wanted: &WantedRecording<'_>,
    go_on: &dyn Fn(f32) -> bool,
) -> Result<Option<SoftRecording>, Stopped> {
    let mut ids = Vec::new();
    scene.collect_with::<SoftBody>(&mut ids);
    ids.retain(|id| wanted.bodies.contains(id));
    if ids.is_empty() {
        return Ok(None);
    }
    if !go_on(0.0) {
        return Err(Stopped);
    }
    // A scene that could be edited can also be copied.
    let Ok(copy) = SceneDocument::capture(scene).build() else { return Ok(None) };
    let mut bus = CommandBus::new(copy);
    bus.begin_play();
    let mut physics = Physics::default();
    physics.start(&mut bus);
    // With the meshes that play has, which have enough points to bend.
    let Ok(start) = SceneDocument::capture(bus.scene()).build() else { return Ok(None) };

    let vertices = |id: &EntityId| start.mesh(*id).map_or(0, |m| vertices(&m));
    let mut sizes: Vec<(EntityId, usize)> = ids.iter().map(|id| (*id, vertices(id))).collect();
    sizes.sort_by_key(|&(_, vertices)| vertices);
    let fits = |sizes: &[(EntityId, usize)], rate: u32| {
        let pictures = (SECONDS * rate) as usize;
        sizes.iter().map(|(_, v)| v.saturating_mul(pictures)).fold(0, usize::saturating_add)
            <= wanted.places
    };
    let [best, .., lowest] = RATES;
    let mut too_large = Vec::new();
    while !fits(&sizes, lowest) {
        too_large.extend(sizes.pop());
    }
    let rate = RATES.into_iter().find(|&rate| fits(&sizes, rate)).unwrap_or(lowest);

    let mut shapes: BTreeMap<EntityId, Vec<Vec<Vec3>>> = BTreeMap::new();
    let ticks = TICK_RATE as u32 / rate;
    let pictures = if sizes.is_empty() { 0 } else { SECONDS * rate };
    for picture in 0..pictures {
        for tick in 0..ticks {
            physics.world.tick();
            if !go_on((picture * ticks + tick + 1) as f32 / (pictures * ticks) as f32) {
                return Err(Stopped);
            }
        }
        if physics.show(&mut bus, 1.0).is_err() {
            return Ok(None);
        }
        for (id, points) in physics.soft_shapes() {
            if sizes.iter().any(|(wanted, _)| *wanted == id) {
                shapes.entry(id).or_default().push(points.to_vec());
            }
        }
    }
    let (rate, best_rate) = (rate as f32, best as f32);
    Ok(Some(SoftRecording { scene: start, rate, best_rate, shapes, too_large }))
}

/// How many vertices files get for a mesh: one for each corner that differs from the others.
fn vertices(mesh: &MeshSource) -> usize {
    mesh.triangulate().1.len()
}
