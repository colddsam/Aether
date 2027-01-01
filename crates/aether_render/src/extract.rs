//! Copies what the GPU needs out of the scene, into buffers that are reused every frame.

use std::f32::consts::PI;

use aether_core::glam::{Affine3A, Vec3, Vec4};
use aether_core::{
    Aabb, EntityId, Geometry, GraphId, Light, LightKind, MeshInstance, Primitive, Scene,
};

use crate::gpu_types::{Instance, LampGpu, MAX_POINT_LIGHTS};
use crate::lamp_shadows::Lamp;
use crate::target::{Placement, PreviousTransforms};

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
    /// In the world.
    pub bounds: Aabb,
}

/// Instances grouped by primitive, for one instanced draw call each.
#[derive(Default)]
pub struct Batches {
    buckets: [Vec<Instance>; PRIMITIVES],
    /// Entities with their own mesh, drawn one by one.
    custom: Vec<(EntityId, Instance)>,
    /// World bounds of both, in the same order.
    bounds: [Vec<Aabb>; PRIMITIVES],
    custom_bounds: Vec<Aabb>,
    /// Sorted by graph, then by mesh.
    graphed: Vec<Graphed>,
}

impl Batches {
    fn clear(&mut self) {
        self.buckets.iter_mut().for_each(Vec::clear);
        self.custom.clear();
        self.bounds.iter_mut().for_each(Vec::clear);
        self.custom_bounds.clear();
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
    /// All instances in the order of the instance buffer, with their world bounds.
    pub fn placed(&self) -> impl Iterator<Item = (MeshKey, &Instance, &Aabb)> {
        let plain = self.buckets.iter().zip(&self.bounds).enumerate();
        let plain = plain.flat_map(|(primitive, (bucket, bounds))| {
            let key = MeshKey::Primitive(primitive);
            bucket.iter().zip(bounds).map(move |(i, b)| (key, i, b))
        });
        let custom = self.custom.iter().zip(&self.custom_bounds);
        let custom = custom.map(|((id, i), b)| (MeshKey::Custom(*id), i, b));
        plain.chain(custom).chain(self.graphed.iter().map(|g| (g.mesh, &g.instance, &g.bounds)))
    }
    /// Visits all instances in the order of the instance buffer.
    pub fn for_each_mut(&mut self, mut f: impl FnMut(MeshKey, Option<GraphId>, &mut Instance)) {
        for (primitive, bucket) in self.buckets.iter_mut().enumerate() {
            bucket.iter_mut().for_each(|i| f(MeshKey::Primitive(primitive), None, i));
        }
        self.custom.iter_mut().for_each(|(id, i)| f(MeshKey::Custom(*id), None, i));
        self.graphed.iter_mut().for_each(|g| f(g.mesh, Some(g.graph), &mut g.instance));
    }
    fn push(
        &mut self,
        mesh: &MeshInstance<'_>,
        graph: Option<GraphId>,
        instance: Instance,
        bounds: Aabb,
    ) {
        if let Some(graph) = graph {
            let mesh = match mesh.geometry {
                Geometry::Primitive(p) => MeshKey::Primitive(p.index()),
                Geometry::Custom(_) => MeshKey::Custom(mesh.id),
            };
            self.graphed.push(Graphed { graph, mesh, instance, bounds });
            return;
        }
        match mesh.geometry {
            Geometry::Primitive(p) => {
                self.buckets[p.index()].push(instance);
                self.bounds[p.index()].push(bounds);
            }
            Geometry::Custom(_) => {
                self.custom.push((mesh.id, instance));
                self.custom_bounds.push(bounds);
            }
        }
    }
}

pub struct Extracted {
    pub meshes: Batches,
    /// The selected entity and its descendants.
    pub selected: Batches,
    pub lights: Vec<LampGpu>,
    /// The same ones, for planning their shadows.
    pub lamps: Vec<Lamp>,
    /// Direction towards the sun, and its colour times intensity.
    pub sun: Option<(Vec3, Vec3)>,
    pub sun_casts_shadow: bool,
    sun_id: Option<EntityId>,
    /// World bounds of all meshes.
    pub bounds: Aabb,
}

impl Default for Extracted {
    fn default() -> Self {
        Self {
            meshes: Batches::default(),
            selected: Batches::default(),
            lights: Vec::new(),
            lamps: Vec::new(),
            sun: None,
            sun_casts_shadow: true,
            sun_id: None,
            bounds: Aabb::EMPTY,
        }
    }
}

impl Extracted {
    pub fn update(
        &mut self,
        scene: &Scene,
        selected: Option<EntityId>,
        previous: &mut PreviousTransforms,
    ) {
        previous.begin();
        self.bounds = Aabb::EMPTY;
        self.meshes.clear();
        self.selected.clear();
        self.lights.clear();
        self.lamps.clear();
        (self.sun, self.sun_id) = (None, None);

        scene.for_each_mesh(|mesh| {
            let model = rows(&mesh.world);
            let stamp = match mesh.geometry {
                Geometry::Primitive(_) => 0,
                Geometry::Custom(mesh) => mesh.stamp,
            };
            let instance = to_instance(&mesh, model, previous.replace(mesh.id, (model, stamp)));
            let bounds = mesh.bounds.transformed(&mesh.world);
            self.bounds = self.bounds.union(&bounds);
            self.meshes.push(&mesh, mesh.graph, instance, bounds);
            if selected.is_some_and(|s| scene.is_ancestor_or_self(s, mesh.id)) {
                // The outline does not depend on the material.
                self.selected.push(&mesh, None, instance, bounds);
            }
        });
        self.meshes.graphed.sort_unstable_by_key(|g| (g.graph, g.mesh));
        scene.for_each_light(|id, light, world| match light.kind {
            // ECS iteration order can change; the lowest ID keeps the choice stable.
            LightKind::Directional if self.sun_id.is_none_or(|s| id < s) => {
                let towards = world.transform_vector3(Vec3::Z).try_normalize().unwrap_or(Vec3::Y);
                self.sun = Some((towards, light.color * light.intensity));
                self.sun_id = Some(id);
                self.sun_casts_shadow = light.casts_shadow;
            }
            LightKind::Directional => {}
            _ if self.lights.len() < MAX_POINT_LIGHTS => {
                if let Some((light, lamp)) = lamp(id, &light, &world) {
                    self.lights.push(light);
                    self.lamps.push(lamp);
                }
            }
            _ => {}
        });
    }
}

/// What shaders need to know about a light that has a place.
fn lamp(id: EntityId, light: &Light, world: &Affine3A) -> Option<(LampGpu, Lamp)> {
    let axis = |v: Vec3| world.transform_vector3(v);
    let mut seen = Lamp {
        id,
        position: world.translation.into(),
        ahead: Vec3::NEG_Z,
        range: 0.0,
        angle: 360.0,
        radius: light.radius,
        casts_shadow: light.casts_shadow,
    };
    let (range, kind, first, second) = match light.kind {
        LightKind::Directional => return None,
        LightKind::Point { range } => (range, 0.0, Vec4::ZERO, Vec4::ZERO),
        LightKind::Spot { range, angle_degrees, blend } => {
            let ahead = axis(Vec3::NEG_Z).try_normalize().unwrap_or(Vec3::NEG_Z);
            (seen.ahead, seen.angle) = (ahead, angle_degrees);
            let edge = (angle_degrees * 0.5).to_radians().cos();
            let sharpness = 1.0 / ((1.0 - edge) * blend).max(1e-4);
            (range, 1.0, ahead.extend(edge), Vec4::new(sharpness, 0.0, 0.0, 0.0))
        }
        LightKind::Area { range, width, height, round } => {
            let (x, y) = (axis(Vec3::X * width * 0.5), axis(Vec3::Y * height * 0.5));
            let surface = x.cross(y).length() * if round { PI } else { 4.0 };
            if surface <= 1e-12 {
                // Squeezed flat, so that it has nothing to shine with.
                return None;
            }
            // Mirrored entities still shine along their own -Z.
            let is_mirrored = x.cross(y).dot(axis(Vec3::Z)) < 0.0;
            let y = if is_mirrored { -y } else { y };
            (seen.ahead, seen.angle) = (y.cross(x).normalize_or(Vec3::NEG_Z), 180.0);
            seen.radius = (surface / PI).sqrt();
            (range, 2.0, x.extend(surface), y.extend(f32::from(u8::from(round))))
        }
    };
    seen.range = range;
    let light = LampGpu {
        position_range: seen.position.extend(range).into(),
        color_kind: (light.color * light.intensity).extend(kind).into(),
        first: first.into(),
        second: second.into(),
        shadow: [-1.0, 0.0, 0.0, 0.0],
    };
    Some((light, seen))
}

fn to_instance(
    mesh: &MeshInstance<'_>,
    model: [[f32; 4]; 3],
    (previous, stamp): Placement,
) -> Instance {
    let m = &mesh.material;
    Instance {
        model,
        previous,
        links: [0; 4],
        bent: [0, 0, stamp as u32, (stamp >> 32) as u32],
        base_color_metallic: m.base_color.extend(m.metallic).into(),
        emissive_roughness: (m.emissive * m.emissive_strength).extend(m.roughness).into(),
    }
}

pub fn rows(world: &Affine3A) -> [[f32; 4]; 3] {
    let (m, t) = (&world.matrix3, world.translation);
    std::array::from_fn(|r| [m.x_axis[r], m.y_axis[r], m.z_axis[r], t[r]])
}

/// The inverse of [`rows`].
pub fn affine([x, y, z]: &[[f32; 4]; 3]) -> Affine3A {
    let column = |c: usize| Vec3::new(x[c], y[c], z[c]);
    Affine3A::from_cols(column(0).into(), column(1).into(), column(2).into(), column(3).into())
}

/// The most that a transform enlarges anything along its axes.
pub fn largest_scale(world: &Affine3A) -> f32 {
    let m = &world.matrix3;
    m.x_axis.length().max(m.y_axis.length()).max(m.z_axis.length())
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
        let mut previous = PreviousTransforms::default();
        data.update(bus.scene(), None, &mut previous);
        let pointers = |d: &Extracted| {
            (d.lights.as_ptr(), d.meshes.buckets.each_ref().map(|b| (b.as_ptr(), b.capacity())))
        };
        let before = pointers(&data);
        assert_eq!((data.meshes.len(), data.lights.len()), (200, 100));
        for _ in 0..10 {
            data.update(bus.scene(), None, &mut previous);
        }
        assert_eq!(pointers(&data), before, "steady-state frames must not reallocate");
    }
}
