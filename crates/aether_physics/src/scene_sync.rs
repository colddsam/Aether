//! Ties the simulation to a scene.

use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "editing")]
use aether_core::dcc::{BMesh, Shape as MeshShape, primitives::dense_cube};
use aether_core::mesh::primitive_mesh;
use aether_core::*;
use glam::{Affine3A, Quat, Vec3};

use crate::bodies::{Motion, NewBody, Surface};
use crate::decompose::decompose_triangles;
use crate::hull::Hull;
use crate::joints::{Hold, JointState};
use crate::shape::{MassProperties, Piece, Shape, placed_bounds};
use crate::soft::{Soft, SoftMesh};
use crate::tri_mesh::TriMesh;
use crate::world::{PhysicsWorld, RayHit, Touch, WORLD};

/// Pieces of an automatic collider.
const AUTO_PIECES: u32 = 16;
/// Thickness of the ground below a flat plane, in metres.
const GROUND: f32 = 0.2;

/// What a body was made from. A difference means that it has to be made again.
#[derive(Clone, Copy, PartialEq)]
struct Recipe {
    body: Option<Body>,
    character: Option<Character>,
    mesh: MeshKey,
    scale: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MeshKey {
    None,
    Primitive(Primitive),
    /// Changes with the shape.
    Custom(u64),
}

struct Entry {
    recipe: Recipe,
    index: usize,
    /// Where the scene has the entity, as this side knows it.
    seen: (Vec3, Quat),
    alive: bool,
}

struct SoftEntry {
    settings: SoftBody,
    mesh: MeshKey,
    alive: bool,
}

/// The outline of a collider, for display.
#[derive(Clone, Copy, Debug)]
pub struct DebugShape<'a> {
    pub shape: &'a Shape,
    pub position: Vec3,
    pub rotation: Quat,
    pub motion: Motion,
    pub asleep: bool,
    pub sensor: bool,
}

impl DebugShape<'_> {
    /// Visits the lines that show the shape in the world.
    pub fn outline(&self, mut line: impl FnMut(Vec3, Vec3)) {
        let mut line = |a: Vec3, b: Vec3| {
            line(self.position + self.rotation * a, self.position + self.rotation * b);
        };
        // An arc in the plane of two directions, around a centre.
        let mut arc = |center: Vec3, x: Vec3, y: Vec3, turn: f32| {
            let steps = (turn / std::f32::consts::TAU * 24.0) as u32;
            let at = |i: u32| {
                let angle = i as f32 / steps as f32 * turn;
                center + x * angle.cos() + y * angle.sin()
            };
            (0..steps).for_each(|i| line(at(i), at(i + 1)));
        };
        const TAU: f32 = std::f32::consts::TAU;
        match self.shape {
            Shape::Ball { radius } => {
                for (x, y) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
                    arc(Vec3::ZERO, x * *radius, y * *radius, TAU);
                }
            }
            Shape::Capsule { half, radius } => {
                let (up, r) = (Vec3::Y * *half, *radius);
                for side in [up, -up] {
                    arc(side, Vec3::X * r, Vec3::Z * r, TAU);
                    for across in [Vec3::X, Vec3::Z] {
                        arc(side, across * r, side.signum() * Vec3::Y * r, TAU * 0.5);
                    }
                }
                for side in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
                    line(side * r + up, side * r - up);
                }
            }
            Shape::Cuboid { half } => {
                let corner = |i: usize| {
                    let sign = |bit: usize| if i & bit == 0 { -1.0 } else { 1.0 };
                    *half * Vec3::new(sign(1), sign(2), sign(4))
                };
                for i in 0..8 {
                    for bit in [1, 2, 4].into_iter().filter(|bit| i & bit == 0) {
                        line(corner(i), corner(i | bit));
                    }
                }
            }
            Shape::Hull(hull) => {
                for face in &hull.faces {
                    let ring = &hull.loops[face.first as usize..][..face.count as usize];
                    for (i, &a) in ring.iter().enumerate() {
                        // Two faces share each edge.
                        let b = ring[(i + 1) % ring.len()];
                        if a < b {
                            line(hull.points[a as usize], hull.points[b as usize]);
                        }
                    }
                }
            }
            Shape::Mesh(mesh) => {
                for triangle in &mesh.triangles {
                    let [a, b, c] = triangle.corners;
                    line(a, b);
                    line(b, c);
                    line(c, a);
                }
            }
        }
    }
}

/// Simulates the bodies of a scene while it plays.
#[derive(Default)]
pub struct Physics {
    pub world: PhysicsWorld,
    entries: HashMap<EntityId, Entry>,
    softs: HashMap<EntityId, SoftEntry>,
    joints: HashMap<EntityId, (Joint, [usize; 2])>,
    /// Entities that the simulation moves, parents first.
    moving: Vec<EntityId>,
    /// Convex pieces by mesh and their largest number.
    pieces: HashMap<(MeshKey, u32), Vec<Hull>>,
    /// [`CommandBus::edits`] of the last [`Self::sync`].
    edits: Option<u64>,
    ids: Vec<EntityId>,
}

fn pose_of(world: &Affine3A) -> (Vec3, Quat, Vec3) {
    let (scale, rotation, position) = world.to_scale_rotation_translation();
    (position, rotation.normalize(), scale)
}

fn same_pose(a: (Vec3, Quat), b: (Vec3, Quat)) -> bool {
    a.0.abs_diff_eq(b.0, 1e-4 * a.0.abs().max_element().max(1.0)) && a.1.dot(b.1).abs() > 0.999_999
}

impl Physics {
    /// Prepares a scene that has just begun to play.
    pub fn start(&mut self, bus: &mut CommandBus) {
        self.stop();
        // Exported games have them already.
        #[cfg(feature = "editing")]
        give_dense_meshes(bus);
        self.sync(bus);
    }

    /// Forgets the scene. Convex pieces are kept for the next time.
    pub fn stop(&mut self) {
        self.world.clear();
        self.entries.clear();
        self.softs.clear();
        self.joints.clear();
        self.moving.clear();
        self.edits = None;
    }

    /// Takes over what has been edited since the last call. Costs nothing if there is nothing.
    pub fn sync(&mut self, bus: &CommandBus) {
        if self.edits == Some(bus.edits()) {
            return;
        }
        self.edits = Some(bus.edits());
        self.read_scene(bus.scene());
    }

    /// Takes over places that something else than this simulation or a command changed.
    pub fn sync_moved(&mut self, scene: &Scene) {
        self.read_scene(scene);
    }

    fn read_scene(&mut self, scene: &Scene) {
        let settings = scene.environment().physics;
        if self.world.gravity != settings.gravity {
            self.world.gravity = settings.gravity;
            (0..self.world.bodies.len()).for_each(|i| self.world.bodies.wake(i));
        }
        self.world.substeps = settings.substeps;

        let mut ids = std::mem::take(&mut self.ids);
        self.entries.values_mut().for_each(|e| e.alive = false);
        for characters in [false, true] {
            if characters {
                scene.collect_with::<Character>(&mut ids);
            } else {
                scene.collect_with::<Body>(&mut ids);
                // Cloth and characters bring their own bodies.
                ids.retain(|&id| scene.character(id).is_none() && scene.soft_body(id).is_none());
            }
            for &id in &ids {
                self.read_body(scene, id);
            }
        }
        // In order of slots, so that a repeated run reuses them alike.
        let mut gone: Vec<(usize, EntityId)> =
            self.entries.iter().filter(|(_, e)| !e.alive).map(|(id, e)| (e.index, *id)).collect();
        gone.sort_unstable();
        for (index, id) in gone {
            self.world.remove_body(index);
            self.entries.remove(&id);
        }

        self.read_softs(scene, &mut ids);
        self.read_joints(scene, &mut ids);
        self.ids = ids;

        let bodies = &self.world.bodies;
        self.moving.clear();
        self.moving.extend(
            self.entries
                .iter()
                .filter(|(_, e)| bodies.motion[e.index] != Motion::Static)
                .map(|(id, _)| *id)
                // The bone moves the body here, not the other way around.
                .filter(|&id| {
                    scene.attachment(id).is_none_or(|a| scene.holder_of(id, a).is_none())
                }),
        );
        let depth =
            |id: EntityId| std::iter::successors(scene.parent(id), |&p| scene.parent(p)).count();
        self.moving.sort_by_cached_key(|&id| (depth(id), id));
    }

    fn read_body(&mut self, scene: &Scene, id: EntityId) {
        let Some(world) = scene.world_transform(id) else { return };
        let (position, rotation, scale) = pose_of(&world);
        let mesh = mesh_key(scene, id);
        let (body, character) = (scene.body(id), scene.character(id));
        let known = self.entries.get_mut(&id);
        if let Some(entry) = known {
            entry.alive = true;
            let old = &entry.recipe;
            let same = old.body == body
                && old.character == character
                && old.mesh == mesh
                && old.scale.abs_diff_eq(scale, 1e-4 * scale.abs().max_element());
            if same {
                if !same_pose(entry.seen, (position, rotation)) {
                    entry.seen = (position, rotation);
                    self.world.move_to(entry.index, position, rotation);
                }
                return;
            }
        }
        // Edited while it moves: goes on with the same speed.
        let speed = self.entries.remove(&id).map(|old| {
            let bodies = &self.world.bodies;
            let speed = (bodies.velocity[old.index], bodies.spin[old.index]);
            self.joints.retain(|_, (_, bodies)| !bodies.contains(&old.index));
            self.world.remove_body(old.index);
            speed
        });

        let settings = body.unwrap_or_default();
        let pieces = match character {
            Some(c) => vec![
                Shape::Capsule { half: (c.height * 0.5 - c.radius).max(0.0), radius: c.radius }
                    .into(),
            ],
            None => self.pieces_for(scene, id, &settings, mesh, scale),
        };
        let motion = match (character, settings.kind) {
            (Some(_), _) | (None, BodyKind::Kinematic) => Motion::Kinematic,
            (None, BodyKind::Static) => Motion::Static,
            (None, BodyKind::Dynamic) => Motion::Dynamic,
        };
        let properties = MassProperties::of(&pieces);
        let extent = pieces.iter().fold(0.0f32, |most, piece| {
            let turn = glam::Mat3::from_quat(piece.rotation);
            let bounds = placed_bounds(&piece.shape.bounds(), piece.position, turn);
            bounds.corners().iter().fold(most, |m, c| m.max(c.distance(properties.center)))
        });
        let index = self.world.add_body(
            &NewBody {
                entity: id,
                motion,
                position,
                rotation,
                mass: settings.mass,
                properties,
                damping: [settings.linear_damping, settings.angular_damping],
                gravity_scale: settings.gravity_scale,
                surface: Surface {
                    friction: settings.friction,
                    static_friction: settings.static_friction,
                    restitution: settings.restitution,
                },
                sensor: settings.sensor && character.is_none(),
                extent,
            },
            &pieces,
        );
        if let Some(c) = character {
            self.world.add_character(index, c);
        }
        if let Some((velocity, spin)) = speed {
            self.world.set_velocity(index, velocity);
            self.world.set_spin(index, spin);
        }
        let recipe = Recipe { body, character, mesh, scale };
        let seen = (position, rotation);
        self.entries.insert(id, Entry { recipe, index, seen, alive: true });
    }

    /// The colliders of a body, with the entity's scale worked in.
    fn pieces_for(
        &mut self,
        scene: &Scene,
        id: EntityId,
        body: &Body,
        mesh: MeshKey,
        scale: Vec3,
    ) -> Vec<Piece> {
        let size = scale.abs();
        let is_uniform = size.max_element() - size.min_element() < 1e-3 * size.max_element();
        let moves = body.kind != BodyKind::Static;
        let cuboid = |half: Vec3| Shape::Cuboid { half: half.max(Vec3::splat(5e-4)) }.into();
        let capsule = |radius: f32, half: f32| {
            Shape::Capsule { half: half * size.y, radius: radius * size.x.max(size.z) }.into()
        };
        let collider = match (body.collider, mesh) {
            (Collider::Auto, MeshKey::Primitive(p)) => match p {
                Primitive::Cube => return vec![cuboid(size * 0.5)],
                Primitive::Sphere if is_uniform => {
                    return vec![Shape::Ball { radius: size.x * 0.5 }.into()];
                }
                Primitive::Capsule if is_uniform => return vec![capsule(0.25, 0.25)],
                Primitive::Plane if !moves => {
                    // Thick below, so that nothing gets through or stuck on an edge.
                    let half = Vec3::new(size.x, GROUND, size.z) * 0.5;
                    let position = Vec3::Y * (-GROUND * 0.5 * scale.y.signum());
                    return vec![Piece { position, ..cuboid(half) }];
                }
                Primitive::Torus if !moves => Collider::Mesh,
                Primitive::Torus => Collider::Decomposed { max_pieces: AUTO_PIECES },
                _ => Collider::ConvexHull,
            },
            (Collider::Auto, MeshKey::Custom(_)) if !moves => Collider::Mesh,
            (Collider::Auto, MeshKey::Custom(_)) => {
                Collider::Decomposed { max_pieces: AUTO_PIECES }
            }
            (Collider::Sphere { radius }, _) => {
                return vec![Shape::Ball { radius: radius * size.max_element() }.into()];
            }
            (Collider::Box { half_size }, _) => return vec![cuboid(half_size * size)],
            (Collider::Capsule { radius, half_height }, _) => {
                return vec![capsule(radius, half_height)];
            }
            // Without a mesh there is nothing to fit.
            (_, MeshKey::None) => return vec![cuboid(size * 0.5)],
            (other, _) => other,
        };
        let max_pieces = match collider {
            Collider::Decomposed { max_pieces } => max_pieces,
            Collider::Mesh => 0,
            _ => 1,
        };
        with_triangles(scene, id, |positions, indices| {
            if max_pieces == 0 {
                let positions: Vec<Vec3> = positions.iter().map(|&p| p * scale).collect();
                let mut indices = indices.to_vec();
                if scale.x * scale.y * scale.z < 0.0 {
                    indices.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(1, 2));
                }
                let mesh = TriMesh::new(&positions, &indices);
                return mesh.map(|m| Shape::Mesh(Arc::new(m)).into()).into_iter().collect();
            }
            // Edited meshes leave their old pieces behind.
            if self.pieces.len() > 256 {
                self.pieces.clear();
            }
            let hulls = self.pieces.entry((mesh, max_pieces)).or_insert_with(|| {
                baked_hulls(scene, id, max_pieces)
                    .unwrap_or_else(|| decompose_triangles(positions, indices, max_pieces as usize))
            });
            let scaled = hulls.iter().filter_map(|h| h.scaled(scale));
            scaled.map(|h| Shape::Hull(Arc::new(h)).into()).collect()
        })
    }

    fn read_softs(&mut self, scene: &Scene, ids: &mut Vec<EntityId>) {
        scene.collect_with::<SoftBody>(ids);
        self.softs.values_mut().for_each(|s| s.alive = false);
        for &id in ids.iter() {
            let (Some(settings), Some(transform)) =
                (scene.soft_body(id), scene.world_transform(id))
            else {
                continue;
            };
            let mesh = mesh_key(scene, id);
            if let Some(entry) = self.softs.get_mut(&id)
                && entry.settings == settings
                && entry.mesh == mesh
            {
                entry.alive = true;
                if let Some(soft) = self.world.softs.iter_mut().find(|s| s.entity == Some(id)) {
                    let change = soft.transform.inverse() * transform;
                    if !change.abs_diff_eq(Affine3A::IDENTITY, 1e-5) {
                        soft.set_transform(transform);
                    }
                }
                continue;
            }
            self.world.softs.retain(|s| s.entity != Some(id));
            let entry = SoftEntry { settings, mesh, alive: true };
            self.softs.insert(id, entry);
            if let Some(soft_mesh) = soft_mesh(scene, id) {
                self.world.softs.push(Soft::new(id, settings, soft_mesh, transform));
            }
        }
        let softs = &mut self.softs;
        softs.retain(|_, s| s.alive);
        self.world.softs.retain(|s| s.entity.is_some_and(|id| softs.contains_key(&id)));
        self.world.softs.sort_by_key(|s| s.entity);
    }

    fn read_joints(&mut self, scene: &Scene, ids: &mut Vec<EntityId>) {
        scene.collect_with::<Joint>(ids);
        let alive = |id: &EntityId| ids.binary_search(id).is_ok();
        self.joints.retain(|id, _| alive(id));
        let joints = &self.joints;
        self.world.joints.retain(|(id, _)| joints.contains_key(id));
        for &id in ids.iter() {
            let (Some(joint), Some(entry)) = (scene.joint(id), self.entries.get(&id)) else {
                self.joints.remove(&id);
                self.world.joints.retain(|(j, _)| *j != id);
                continue;
            };
            let other = joint.other.and_then(|o| self.entries.get(&o)).map_or(WORLD, |o| o.index);
            // The first body in the solver is the one that is held on to.
            let bodies = [other, entry.index];
            if self.joints.get(&id) == Some(&(joint, bodies)) {
                continue;
            }
            self.world.joints.retain(|(j, _)| *j != id);
            let Some(place) = scene.world_transform(id) else { continue };
            let other_place = joint.other.and_then(|o| scene.world_transform(o));
            self.world.joints.push((id, self.make_joint(&joint, bodies, place, other_place)));
            self.joints.insert(id, (joint, bodies));
            bodies.iter().for_each(|&b| self.world.bodies.wake(b));
        }
        self.world.joints.sort_by_key(|(id, _)| *id);
        self.world.hold_changed();
    }

    fn make_joint(
        &self,
        joint: &Joint,
        indices: [usize; 2],
        place: Affine3A,
        other: Option<Affine3A>,
    ) -> JointState {
        let bodies = &self.world.bodies;
        let into = |k: usize, d: Vec3| bodies.rotation[indices[k]].inverse() * d;
        let anchor = place.transform_point3(joint.anchor);
        let mut points = [anchor; 2];
        let hold = match joint.kind {
            JointKind::Fixed => Hold::Fixed {
                rest: bodies.rotation[indices[0]].inverse() * bodies.rotation[indices[1]],
            },
            JointKind::Spherical => Hold::Spherical,
            JointKind::Revolute { axis, limits } => {
                let axis = (pose_of(&place).1 * axis).normalize_or(Vec3::Y);
                let zero = axis.any_orthonormal_vector();
                Hold::Revolute {
                    axes: [into(0, axis), into(1, axis)],
                    zeros: [into(0, zero), into(1, zero)],
                    limits: limits.map(|l| l.map(f32::to_radians)),
                }
            }
            JointKind::Distance { length, rope } => {
                points[0] =
                    other.map_or(joint.other_anchor, |o| o.transform_point3(joint.other_anchor));
                Hold::Distance {
                    length: length.unwrap_or_else(|| points[0].distance(points[1])),
                    rope,
                }
            }
        };
        JointState {
            bodies: indices,
            anchors: [0, 1].map(|k| into(k, points[k] - bodies.position[indices[k]])),
            hold,
            compliance: joint.compliance,
            damping: joint.damping,
        }
    }

    /// Moves the entities of the scene to where their bodies are, between the last two ticks.
    pub fn show(&mut self, bus: &mut CommandBus, share: f32) -> Result<(), CommandError> {
        let Self { world, entries, moving, .. } = self;
        let moved = moving.iter().any(|id| {
            entries
                .get(id)
                .is_some_and(|e| !close(e.seen, world.bodies.pose_between(e.index, share)))
        });
        if !moved && world.softs.is_empty() {
            return Ok(());
        }
        world.softs.iter_mut().for_each(|s| s.show(share));
        bus.simulate(|scene| {
            for id in moving.iter() {
                if let Some(e) = entries.get_mut(id) {
                    e.seen = world.bodies.pose_between(e.index, share);
                    scene.place(*id, e.seen.0, e.seen.1);
                }
            }
            for soft in &world.softs {
                if let Some(id) = soft.entity {
                    scene.deform(id, &soft.shown, &soft.point_of);
                }
            }
        })
    }

    /// The points of soft bodies in the space of their entities, as last shown.
    #[cfg(feature = "editing")]
    pub(crate) fn soft_shapes(&self) -> impl Iterator<Item = (EntityId, &[Vec3])> {
        self.world.softs.iter().filter_map(|s| Some((s.entity?, s.shown.as_slice())))
    }

    // ---- what scripts and tools ask -----------------------------------------------------------

    pub fn body_of(&self, id: EntityId) -> Option<usize> {
        self.entries.get(&id).map(|e| e.index)
    }

    /// Where the entity's body is at the latest tick.
    pub fn pose(&self, id: EntityId) -> Option<(Vec3, Quat)> {
        self.body_of(id).map(|i| self.world.bodies.pose(i))
    }

    /// Puts a body somewhere. Kinematic ones push what is in their way.
    pub fn set_pose(&mut self, id: EntityId, position: Vec3, rotation: Quat) -> bool {
        let Some(i) = self.body_of(id) else { return false };
        if position.is_finite() && rotation.is_normalized() {
            self.world.move_to(i, position, rotation);
            if let Some(entry) = self.entries.get_mut(&id) {
                entry.seen = (position, rotation);
            }
        }
        true
    }

    pub fn velocity(&self, id: EntityId) -> Option<Vec3> {
        self.body_of(id).map(|i| self.world.bodies.velocity[i])
    }

    pub fn set_velocity(&mut self, id: EntityId, velocity: Vec3) -> bool {
        self.body_of(id).map(|i| self.world.set_velocity(i, velocity)).is_some()
    }

    pub fn apply_impulse(&mut self, id: EntityId, impulse: Vec3, point: Option<Vec3>) -> bool {
        self.body_of(id).map(|i| self.world.apply_impulse(i, impulse, point)).is_some()
    }

    /// Tells a character where to walk, in metres per second. A height above 0 jumps with that
    /// speed. It keeps walking until told otherwise.
    pub fn walk(&mut self, id: EntityId, velocity: Vec3) -> bool {
        let Some(i) = self.body_of(id) else { return false };
        let character = self.world.characters.iter_mut().find(|c| c.body == i);
        character.map(|c| c.wanted = velocity).is_some()
    }

    /// The same for a clip that moves a character. A jump that a script asked for still counts.
    pub fn walk_along(&mut self, id: EntityId, velocity: Vec3) -> bool {
        let Some(i) = self.body_of(id) else { return false };
        let character = self.world.characters.iter_mut().find(|c| c.body == i);
        character.map(|c| c.wanted = velocity.with_y(c.wanted.y)).is_some()
    }

    pub fn is_grounded(&self, id: EntityId) -> bool {
        let i = self.body_of(id);
        self.world.characters.iter().any(|c| Some(c.body) == i && c.grounded)
    }

    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        reach: f32,
        ignore: Option<EntityId>,
    ) -> Option<RayHit> {
        self.world.raycast(origin, direction, reach, ignore)
    }

    pub fn take_touches(&mut self, out: &mut Vec<Touch>) {
        self.world.take_touches(out);
    }

    /// Every collider, for display.
    pub fn for_each_shape(&self, mut visit: impl FnMut(DebugShape<'_>)) {
        self.world.for_each_collider(|shape, body, position, rotation| {
            let b = &self.world.bodies;
            visit(DebugShape {
                shape,
                position,
                rotation: Quat::from_mat3(&rotation),
                motion: b.motion[body],
                asleep: b.asleep[body],
                sensor: b.sensor[body],
            });
        });
    }

    /// Rigid bodies and soft bodies.
    pub fn counts(&self) -> (usize, usize) {
        (self.entries.len(), self.world.softs.len())
    }
}

/// Closer than anyone could see, but still far more than rounding errors.
fn close(a: (Vec3, Quat), b: (Vec3, Quat)) -> bool {
    a.0.abs_diff_eq(b.0, 1e-6) && a.1.dot(b.1).abs() > 0.999_999_9
}

fn mesh_key(scene: &Scene, id: EntityId) -> MeshKey {
    let Some(mesh) = scene.mesh(id) else { return MeshKey::None };
    match (mesh.primitive(), mesh.stamp()) {
        (Some(p), _) => MeshKey::Primitive(p),
        (None, stamp) => MeshKey::Custom(stamp.unwrap_or_default()),
    }
}

fn with_triangles<R>(scene: &Scene, id: EntityId, f: impl FnOnce(&[Vec3], &[u32]) -> R) -> R {
    if let Some(mesh) = scene.triangles(id) {
        return f(&mesh.positions, &mesh.indices);
    }
    match scene.mesh(id).and_then(|m| m.primitive()) {
        Some(p) => f(&primitive_mesh(p).positions, &primitive_mesh(p).indices),
        None => f(&[], &[]),
    }
}

/// The pieces that a mesh was exported with.
fn baked_hulls(scene: &Scene, id: EntityId, max_pieces: u32) -> Option<Vec<Hull>> {
    Hull::list_from_bytes(scene.mesh(id)?.baked()?.hulls(max_pieces)?).ok()
}

/// The number of pieces that the collider of a body splits a mesh into, if it does. Exported
/// games prepare those.
pub fn pieces_of_collider(body: &Body, primitive: Option<Primitive>) -> Option<u32> {
    match (body.collider, primitive) {
        (Collider::Auto, Some(Primitive::Torus)) => Some(AUTO_PIECES),
        (Collider::Auto, Some(_)) | (Collider::ConvexHull, _) => Some(1),
        (Collider::Auto, None) => (body.kind != BodyKind::Static).then_some(AUTO_PIECES),
        (Collider::Decomposed { max_pieces }, _) => Some(max_pieces),
        _ => None,
    }
}

/// The mesh in its original shape: the shown triangles may already be bent.
fn soft_mesh(scene: &Scene, id: EntityId) -> Option<SoftMesh> {
    let source = scene.mesh(id)?;
    if source.primitive().is_some() {
        return None;
    }
    let (mesh, point_of) = source.triangulate();
    let count = point_of.iter().max().map_or(0, |&last| last as usize + 1);
    let mut points = vec![Vec3::ZERO; count];
    for (&point, &position) in point_of.iter().zip(&mesh.positions) {
        points[point as usize] = position;
    }
    let corners = mesh.triangle_indices().map(|t| t.map(|i| point_of[i]));
    let triangles: Vec<[u32; 3]> = corners.filter(|[a, b, c]| a != b && b != c && c != a).collect();
    (!triangles.is_empty()).then_some(SoftMesh { points, triangles, point_of })
}

#[cfg(feature = "editing")]
/// Built-in shapes are shared and have few points where they are flat, so soft bodies get
/// meshes of their own while the scene plays.
fn give_dense_meshes(bus: &mut CommandBus) {
    let mut ids = Vec::new();
    bus.scene().collect_with::<SoftBody>(&mut ids);
    for id in ids {
        let Some(p) = bus.scene().mesh(id).and_then(|m| m.primitive()) else { continue };
        if let Some(mesh) = dense_mesh(p) {
            let command = EngineCommand::SetMesh { id, mesh: Some(mesh.into()) };
            // Only fails for entities that do not exist.
            let _ = bus.dispatch(CommandSource::System, command);
        }
    }
}

/// A primitive with enough points to bend.
#[cfg(feature = "editing")]
pub fn dense_mesh(primitive: Primitive) -> Option<BMesh> {
    match primitive {
        Primitive::Plane => MeshShape::Plane { size: 1.0, divisions: 24 }.build().ok(),
        Primitive::Cube => dense_cube(8).ok(),
        Primitive::Sphere => MeshShape::IcoSphere { radius: 0.5, subdivisions: 3 }.build().ok(),
        _ => primitive.shape().build().ok(),
    }
}
