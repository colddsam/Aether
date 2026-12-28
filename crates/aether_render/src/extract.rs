//! Copies what the GPU needs out of the scene, into buffers that are reused every frame.

use aether_core::glam::{Affine3A, Vec3};
use aether_core::{EntityId, Geometry, GraphId, LightKind, MeshInstance, Primitive, Scene};

use crate::gpu_types::{Instance, MAX_POINT_LIGHTS, PointLightGpu};

const PRIMITIVES: usize = Primitive::ALL.len();

/// The mesh of an instance: an index into [`Primitive::ALL`] or an entity's own mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MeshKey {
    Primitive(usize),
    Custom(EntityId),
}

/// An instance with a node material.
#[derive(Clone, Copy)]
pub struct Graphed {
    pub graph: GraphId,
    pub mesh: MeshKey,
    pub instance: Instance,
}

/// Instances grouped by primitive, for one instanced draw call each.
#[derive(Default)]
pub struct Batches {
    buckets: [Vec<Instance>; PRIMITIVES],
    /// Entities with their own mesh, drawn one by one.
    custom: Vec<(EntityId, Instance)>,
    /// Sorted by graph, then by mesh.
    graphed: Vec<Graphed>,
}

impl Batches {
    fn clear(&mut self) {
        self.buckets.iter_mut().for_each(Vec::clear);
        self.custom.clear();
        self.graphed.clear();
    }
    pub fn iter(&self) -> impl Iterator<Item = (usize, &[Instance])> {
        self.buckets.iter().map(Vec::as_slice).enumerate().filter(|(_, b)| !b.is_empty())
    }
    pub fn len(&self) -> usize {
        self.buckets.iter().map(Vec::len).sum::<usize>() + self.custom.len() + self.graphed.len()
    }
    /// Follows the primitives in the instance buffer.
    pub fn custom(&self) -> &[(EntityId, Instance)] {
        &self.custom
    }
    /// Follows the custom meshes in the instance buffer.
    pub fn graphed(&self) -> &[Graphed] {
        &self.graphed
    }
    fn push(&mut self, mesh: &MeshInstance<'_>, graph: Option<GraphId>, instance: Instance) {
        if let Some(graph) = graph {
            let mesh = match mesh.geometry {
                Geometry::Primitive(p) => MeshKey::Primitive(p.index()),
                Geometry::Custom(_) => MeshKey::Custom(mesh.id),
            };
            self.graphed.push(Graphed { graph, mesh, instance });
            return;
        }
        match mesh.geometry {
            Geometry::Primitive(p) => self.buckets[p.index()].push(instance),
            Geometry::Custom(_) => self.custom.push((mesh.id, instance)),
        }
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
            self.meshes.push(&mesh, mesh.graph, instance);
            if selected.is_some_and(|s| scene.is_ancestor_or_self(s, mesh.id)) {
                // The outline does not depend on the material.
                self.selected.push(&mesh, None, instance);
            }
        });
        self.meshes.graphed.sort_unstable_by_key(|g| (g.graph, g.mesh));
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

fn to_instance(mesh: &MeshInstance<'_>) -> Instance {
    let m = &mesh.material;
    Instance {
        model: rows(&mesh.world),
        base_color_metallic: m.base_color.extend(m.metallic).into(),
        emissive_roughness: (m.emissive * m.emissive_strength).extend(m.roughness).into(),
    }
}

pub fn rows(world: &Affine3A) -> [[f32; 4]; 3] {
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
