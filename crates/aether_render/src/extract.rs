//! Copies what the GPU needs out of the scene, into buffers that are reused every frame.

use aether_core::glam::{Affine3A, Vec3};
use aether_core::{EntityId, LightKind, MeshInstance, Primitive, Scene};

use crate::gpu_types::{Instance, MAX_POINT_LIGHTS, PointLightGpu};

const PRIMITIVES: usize = Primitive::ALL.len();

/// Instances grouped by primitive, for one instanced draw call each.
#[derive(Default)]
pub struct Batches {
    buckets: [Vec<Instance>; PRIMITIVES],
}

impl Batches {
    fn clear(&mut self) {
        self.buckets.iter_mut().for_each(Vec::clear);
    }
    pub fn iter(&self) -> impl Iterator<Item = (usize, &[Instance])> {
        self.buckets.iter().map(Vec::as_slice).enumerate().filter(|(_, b)| !b.is_empty())
    }
    pub fn len(&self) -> usize {
        self.buckets.iter().map(Vec::len).sum()
    }
}

#[derive(Default)]
pub struct Extracted {
    pub meshes: Batches,
    /// The selected entity and its descendants.
    pub selected: Batches,
    pub lights: Vec<PointLightGpu>,
    /// Direction towards the sun, and its colour times intensity.
    pub sun: Option<(Vec3, Vec3)>,
    sun_id: Option<EntityId>,
}

impl Extracted {
    pub fn update(&mut self, scene: &Scene, selected: Option<EntityId>) {
        self.meshes.clear();
        self.selected.clear();
        self.lights.clear();
        (self.sun, self.sun_id) = (None, None);

        scene.for_each_mesh(|mesh| {
            let instance = to_instance(&mesh);
            let bucket = mesh.primitive.index();
            self.meshes.buckets[bucket].push(instance);
            if selected.is_some_and(|s| scene.is_ancestor_or_self(s, mesh.id)) {
                self.selected.buckets[bucket].push(instance);
            }
        });
        scene.for_each_light(|id, light, world| match light.kind {
            // ECS iteration order can change; the lowest ID keeps the choice stable.
            LightKind::Directional if self.sun_id.is_none_or(|s| id < s) => {
                let towards = world.transform_vector3(Vec3::Z).try_normalize().unwrap_or(Vec3::Y);
                self.sun = Some((towards, light.color * light.intensity));
                self.sun_id = Some(id);
            }
            LightKind::Point { range } if self.lights.len() < MAX_POINT_LIGHTS => {
                self.lights.push(PointLightGpu {
                    position_range: Vec3::from(world.translation).extend(range).into(),
                    color: (light.color * light.intensity).extend(0.0).into(),
                });
            }
            _ => {}
        });
    }
}

fn to_instance(mesh: &MeshInstance) -> Instance {
    let m = &mesh.material;
    Instance {
        model: rows(&mesh.world),
        base_color_metallic: m.base_color.extend(m.metallic).into(),
        emissive_roughness: (m.emissive * m.emissive_strength).extend(m.roughness).into(),
    }
}

fn rows(world: &Affine3A) -> [[f32; 4]; 3] {
    let (m, t) = (&world.matrix3, world.translation);
    std::array::from_fn(|r| [m.x_axis[r], m.y_axis[r], m.z_axis[r], t[r]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::{CommandBus, CommandSource, EngineCommand, EntityDesc, Light, Material};

    #[test]
    fn extraction_reuses_its_buffers() {
        let mut bus = CommandBus::default();
        for i in 0..300 {
            let entity = match i % 3 {
                0 => EntityDesc::light("light", Light::POINT),
                _ => EntityDesc::mesh(Primitive::ALL[i % 7], Material::default()),
            };
            bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap();
        }
        let mut data = Extracted::default();
        data.update(bus.scene(), None);
        let pointers = |d: &Extracted| {
            (d.lights.as_ptr(), d.meshes.buckets.each_ref().map(|b| (b.as_ptr(), b.capacity())))
        };
        let before = pointers(&data);
        assert_eq!((data.meshes.len(), data.lights.len()), (200, 100));
        for _ in 0..10 {
            data.update(bus.scene(), None);
        }
        assert_eq!(pointers(&data), before, "steady-state frames must not reallocate");
    }
}
