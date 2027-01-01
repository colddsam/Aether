//! The simulation: rigid bodies, contacts and the order of a tick.

use aether_core::{Aabb, Character, EntityId};
use glam::{Mat3, Quat, Vec3};

use crate::bodies::{Bodies, Motion, NewBody, SLEEP_TIME, Surface};
use crate::broadphase::Broadphase;
use crate::character::{CharacterState, Mover};
use crate::contact::{Contacts, MAX_CONTACTS, Side, collide};
use crate::gjk::{Core, Placed};
use crate::joints::JointState;
use crate::shape::{MassProperties, Piece, Shape, place, placed_bounds};
use crate::soft::Soft;
use crate::tri_mesh::ray_hits_box;

/// Ticks per second.
pub const TICK_RATE: f32 = 60.0;
pub const TICK: f32 = 1.0 / TICK_RATE;
/// Longest time that one frame simulates. After a pause the simulation does not catch up.
const MOST_PER_FRAME: f32 = 0.1;
/// Contacts are found this far ahead, so that they are ready when bodies meet.
const MARGIN: f32 = 0.01;
/// Fastest that overlapping bodies are moved apart.
const PUSH_OUT_SPEED: f32 = 3.0;
/// How much contacts give way: 0 is rigid. One pass over many contacts overshoots, and stiff
/// ones would tremble. At rest this lets a body sink in by g h², which no one sees.
const SOFTNESS: f32 = 1.0;
/// Share of a slip that friction takes back per substep. The rest is up to velocities.
const STICKINESS: f32 = 0.1;
/// Slower impacts do not bounce.
const BOUNCE_SPEED: f32 = 0.3;

/// Turns the time of frames into ticks of equal length.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clock {
    pending: f32,
}

impl Clock {
    /// Adds the time of a frame.
    pub fn add(&mut self, seconds: f32) {
        self.pending += seconds.clamp(0.0, MOST_PER_FRAME);
    }

    /// Whether another tick is due, which counts as done then.
    pub fn next_tick(&mut self) -> bool {
        let due = self.pending >= TICK;
        if due {
            self.pending -= TICK;
        }
        due
    }

    /// How far the frame is between the last two ticks, from 0 to 1.
    pub fn share(&self) -> f32 {
        (self.pending / TICK).clamp(0.0, 1.0)
    }
}

pub struct ColliderState {
    pub body: u32,
    pub shape: Shape,
    /// Place in the body's own frame.
    pub position: Vec3,
    pub rotation: Mat3,
    pub local_bounds: Aabb,
    alive: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Contact {
    /// Points of the cores in the frame of each body.
    on_a: Vec3,
    on_b: Vec3,
    /// How far static friction has given way so far.
    stick: Vec3,
    /// Push of the latest substep along the normal and across it.
    push: f32,
    grip: Vec3,
    /// Push of the substep before that.
    old_push: f32,
    sliding: bool,
    /// How far they separate in the substep before anything is solved. Negative while
    /// approaching.
    approach: f32,
    /// Both points on the surfaces, from the centres of the bodies.
    arms: [Vec3; 2],
    /// Turn of each body for a push of 1 along the normal.
    turns: [Vec3; 2],
    /// Movement for a push of 1 along the normal, and along any direction across it.
    yielding: [f32; 2],
    /// Gap at the start of the substep.
    gap: f32,
}

/// What contacts need of a body in a substep.
#[derive(Clone, Copy, Debug, Default)]
struct Step {
    /// Movement in this substep.
    way: Vec3,
    inverse_mass: f32,
    /// Turn in this substep, as axis times angle.
    turn: Vec3,
    /// Around the axes of the world.
    inverse_inertia: Mat3,
}

impl Step {
    /// Movement of the point at `arm`.
    fn at(&self, arm: Vec3) -> Vec3 {
        self.way + self.turn.cross(arm)
    }

    fn push(&mut self, arm: Vec3, push: Vec3) {
        self.way += push * self.inverse_mass;
        self.turn += self.inverse_inertia * arm.cross(push);
    }

    fn yielding(&self, arm: Vec3, direction: Vec3) -> f32 {
        let turn = arm.cross(direction);
        self.inverse_mass + turn.dot(self.inverse_inertia * turn)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Manifold {
    /// Both colliders, the smaller first, and the triangle.
    key: (u32, u32, u32),
    /// Bodies: the first has a convex shape.
    pub bodies: [usize; 2],
    pub normal: Vec3,
    radii: [f32; 2],
    surface: Surface,
    sensor: bool,
    /// Whether it pushes a body that is awake.
    active: bool,
    contacts: [Contact; MAX_CONTACTS],
    count: usize,
    /// Largest push in this tick.
    strongest: f32,
}

/// Two bodies that touch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Touch {
    pub entities: [EntityId; 2],
    pub point: Vec3,
    /// From the first to the second.
    pub normal: Vec3,
    /// How hard they hit, in newton seconds. 0 for sensors.
    pub impulse: f32,
    pub sensor: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub entity: EntityId,
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f32,
}

/// A contact point for display.
#[derive(Clone, Copy, Debug)]
pub struct ContactPoint {
    pub point: Vec3,
    pub normal: Vec3,
}

/// All bodies and what is between them. After some ticks with the same bodies, ticks allocate
/// no memory.
pub struct PhysicsWorld {
    pub bodies: Bodies,
    pub(crate) colliders: Vec<ColliderState>,
    bounds: Vec<Aabb>,
    broadphase: Broadphase,
    pub(crate) joints: Vec<(EntityId, JointState)>,
    /// Pairs that joints hold and that do not collide, sorted.
    held: Vec<(usize, usize)>,
    manifolds: Vec<Manifold>,
    old_manifolds: Vec<Manifold>,
    steps: Vec<Step>,
    pub(crate) softs: Vec<Soft>,
    pub(crate) characters: Vec<CharacterState>,
    pub gravity: Vec3,
    pub substeps: u32,
    pub ticks: u64,
    /// Union-find over the bodies.
    islands: Vec<u32>,
    island_still: Vec<f32>,
    /// Pairs of bodies that touched in the latest tick and the one before, sorted.
    touching: Vec<(u32, u32)>,
    touched: Vec<(u32, u32)>,
    pub(crate) started: Vec<Touch>,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        let mut world = Self {
            bodies: Bodies::default(),
            colliders: Vec::new(),
            bounds: Vec::new(),
            broadphase: Broadphase::default(),
            joints: Vec::new(),
            held: Vec::new(),
            manifolds: Vec::new(),
            old_manifolds: Vec::new(),
            steps: Vec::new(),
            softs: Vec::new(),
            characters: Vec::new(),
            gravity: Vec3::new(0.0, -9.81, 0.0),
            substeps: 8,
            ticks: 0,
            islands: Vec::new(),
            island_still: Vec::new(),
            touching: Vec::new(),
            touched: Vec::new(),
            started: Vec::new(),
        };
        world.clear();
        world
    }
}

/// The body that joints without a partner hold on to.
pub(crate) const WORLD: usize = 0;

impl PhysicsWorld {
    /// Removes everything.
    pub fn clear(&mut self) {
        self.bodies.clear();
        self.colliders.clear();
        self.joints.clear();
        self.held.clear();
        self.manifolds.clear();
        self.old_manifolds.clear();
        self.softs.clear();
        self.characters.clear();
        self.touching.clear();
        self.touched.clear();
        self.started.clear();
        self.ticks = 0;
        self.bodies.insert(&NewBody {
            entity: EntityId(0),
            motion: Motion::Static,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            mass: None,
            properties: MassProperties { mass: 0.0, center: Vec3::ZERO, inertia: Mat3::ZERO },
            damping: [0.0; 2],
            gravity_scale: 0.0,
            surface: Surface { friction: 0.0, static_friction: 0.0, restitution: 0.0 },
            sensor: false,
            extent: 0.0,
        });
    }

    /// Adds a body made of pieces, which are placed in the entity's space.
    pub(crate) fn add_body(&mut self, body: &NewBody, pieces: &[Piece]) -> usize {
        let i = self.bodies.insert(body);
        let (center, axes) = self.bodies.frame[i];
        for piece in pieces {
            let collider = ColliderState {
                body: i as u32,
                shape: piece.shape.clone(),
                position: axes.inverse() * (piece.position - center),
                rotation: Mat3::from_quat(axes.inverse() * piece.rotation),
                local_bounds: piece.shape.bounds(),
                alive: true,
            };
            match self.colliders.iter_mut().find(|c| !c.alive) {
                Some(free) => *free = collider,
                None => self.colliders.push(collider),
            }
        }
        i
    }

    pub(crate) fn remove_body(&mut self, i: usize) {
        // What leaned on it falls.
        for m in &self.manifolds {
            if m.bodies.contains(&i) {
                m.bodies.iter().for_each(|&b| self.bodies.wake(b));
            }
        }
        self.manifolds.retain(|m| !m.bodies.contains(&i));
        self.joints.retain(|(_, j)| !j.bodies.contains(&i));
        self.touching.retain(|&(a, b)| a as usize != i && b as usize != i);
        for c in self.colliders.iter_mut().filter(|c| c.body as usize == i) {
            c.alive = false;
        }
        for c in self.characters.iter_mut().filter(|c| c.ground == Some(i)) {
            c.ground = None;
        }
        self.characters.retain(|c| c.body != i);
        self.bodies.motion[i] = Motion::Removed;
        self.hold_changed();
    }

    /// Notes which bodies joints hold together.
    pub(crate) fn hold_changed(&mut self) {
        self.held.clear();
        self.held.extend(self.joints.iter().map(|(_, j)| {
            let [a, b] = j.bodies;
            (a.min(b), a.max(b))
        }));
        self.held.sort_unstable();
    }

    /// Simulates 1/60 of a second.
    pub fn tick(&mut self) {
        self.ticks += 1;
        for i in 0..self.bodies.len() {
            self.bodies.last_position[i] = self.bodies.position[i];
            self.bodies.last_rotation[i] = self.bodies.rotation[i];
        }
        self.move_characters();
        self.find_bounds();
        self.find_contacts();
        for k in 0..self.softs.len() {
            let mut soft = std::mem::take(&mut self.softs[k]);
            soft.find_contacts(self);
            self.softs[k] = soft;
        }
        self.wake_islands();

        let h = TICK / self.substeps as f32;
        for _ in 0..self.substeps {
            self.substep(h);
        }
        // Kinematic bodies stop until they are moved again.
        for i in 0..self.bodies.len() {
            if self.bodies.motion[i] == Motion::Kinematic {
                self.bodies.velocity[i] = Vec3::ZERO;
                self.bodies.spin[i] = Vec3::ZERO;
            }
        }
        self.note_touches();
        self.bodies.watch_stillness(TICK);
        self.fall_asleep();
    }

    pub(crate) fn placed(&self, collider: usize) -> (Vec3, Mat3) {
        let c = &self.colliders[collider];
        let turn = self.bodies.matrix(c.body as usize);
        (self.bodies.position[c.body as usize] + turn * c.position, turn * c.rotation)
    }

    fn find_bounds(&mut self) {
        self.bounds.clear();
        for i in 0..self.colliders.len() {
            let c = &self.colliders[i];
            if !c.alive {
                self.bounds.push(Aabb::EMPTY);
                continue;
            }
            let (position, rotation) = self.placed(i);
            let mut bounds = c.shape.placed_bounds(&c.local_bounds, position, rotation);
            let travel = self.bodies.velocity[c.body as usize] * TICK;
            bounds.min += travel.min(Vec3::ZERO) - MARGIN;
            bounds.max += travel.max(Vec3::ZERO) + MARGIN;
            self.bounds.push(bounds);
        }
    }

    fn find_contacts(&mut self) {
        let Self { broadphase, bodies, colliders, bounds, held, .. } = self;
        broadphase.update(bounds, |i, j| {
            let [a, b] = [i, j].map(|c| colliders[c as usize].body as usize);
            if a == b {
                return false;
            }
            let dynamic = |i: usize| bodies.motion[i] == Motion::Dynamic;
            let kinematic = |i: usize| bodies.motion[i] == Motion::Kinematic;
            let meet = dynamic(a)
                || dynamic(b)
                || ((bodies.sensor[a] || bodies.sensor[b]) && (kinematic(a) || kinematic(b)));
            meet && held.binary_search(&(a.min(b), a.max(b))).is_err()
        });

        std::mem::swap(&mut self.manifolds, &mut self.old_manifolds);
        self.manifolds.clear();
        for k in 0..self.broadphase.pairs.len() {
            let pair = self.broadphase.pairs[k];
            let [a, b] = [pair.0, pair.1].map(|c| self.colliders[c as usize].body as usize);
            let moves = |i: usize| match self.bodies.motion[i] {
                Motion::Dynamic => !self.bodies.asleep[i],
                Motion::Kinematic => {
                    self.bodies.velocity[i] != Vec3::ZERO
                        || self.bodies.spin[i] != Vec3::ZERO
                        || self.bodies.sensor[a]
                        || self.bodies.sensor[b]
                }
                Motion::Static | Motion::Removed => false,
            };
            let start = self.old_manifolds.partition_point(|m| (m.key.0, m.key.1) < pair);
            let old = self.old_manifolds[start..].iter().take_while(|m| (m.key.0, m.key.1) == pair);
            if !moves(a) && !moves(b) {
                self.manifolds.extend(old.copied());
                continue;
            }
            let end = start + old.count();
            let first = self.manifolds.len();
            let hint = self.old_manifolds.get(start).filter(|_| start < end).map(|m| m.normal);
            self.collide_pair(pair, hint);
            self.manifolds[first..].sort_unstable_by_key(|m| m.key.2);
            for i in first..self.manifolds.len() {
                let key = self.manifolds[i].key;
                if let Some(old) = self.old_manifolds[start..end].iter().find(|m| m.key == key) {
                    let extent = self.bodies.extent[self.manifolds[i].bodies[0]];
                    self.manifolds[i].warm_start(old, extent);
                }
            }
        }
    }

    fn collide_pair(&mut self, pair: (u32, u32), last_normal: Option<Vec3>) {
        let (mut i, mut j) = (pair.0 as usize, pair.1 as usize);
        if matches!(self.colliders[i].shape, Shape::Mesh(_)) {
            (i, j) = (j, i);
        }
        let (position_a, rotation_a) = self.placed(i);
        let (position_b, rotation_b) = self.placed(j);
        let (first, second) = (&self.colliders[i], &self.colliders[j]);
        let bodies = [first.body as usize, second.body as usize];
        let Some(a) = place(&first.shape, position_a, rotation_a) else { return };
        let speed = (self.bodies.velocity[bodies[0]] - self.bodies.velocity[bodies[1]]).length()
            + self.bodies.spin[bodies[0]].length() * self.bodies.extent[bodies[0]]
            + self.bodies.spin[bodies[1]].length() * self.bodies.extent[bodies[1]];
        let reach = MARGIN + speed * TICK;

        let [surface_a, surface_b] = bodies.map(|b| self.bodies.surface[b]);
        let surface = Surface {
            friction: (surface_a.friction + surface_b.friction) * 0.5,
            static_friction: (surface_a.static_friction + surface_b.static_friction) * 0.5,
            restitution: surface_a.restitution.max(surface_b.restitution),
        };
        let sensor = self.bodies.sensor[bodies[0]] || self.bodies.sensor[bodies[1]];
        let to_local = bodies.map(|b| self.bodies.matrix(b).transpose());
        let centers = bodies.map(|b| self.bodies.position[b]);
        let manifolds = &mut self.manifolds;
        let mut keep = |found: &Contacts, triangle: u32, radii: [f32; 2]| {
            let mut contacts = [Contact::default(); MAX_CONTACTS];
            for (contact, p) in contacts.iter_mut().zip(&found.points[..found.count]) {
                contact.on_a = to_local[0] * (p.on_a - centers[0]);
                contact.on_b = to_local[1] * (p.on_b - centers[1]);
            }
            manifolds.push(Manifold {
                key: (pair.0, pair.1, triangle),
                bodies,
                normal: found.normal,
                radii,
                surface,
                sensor,
                active: false,
                contacts,
                count: found.count,
                strongest: 0.0,
            });
        };

        if let Shape::Mesh(mesh) = &second.shape {
            let inverse = rotation_b.transpose();
            let near = placed_bounds(
                &first.local_bounds,
                inverse * (position_a - position_b),
                inverse * rotation_a,
            );
            let near = Aabb { min: near.min - reach, max: near.max + reach };
            mesh.near(&near, |index, triangle| {
                let b = Placed {
                    core: Core::Triangle(triangle.corners),
                    position: position_b,
                    rotation: rotation_b,
                    radius: 0.0,
                };
                let middle = triangle.corners.iter().sum::<Vec3>() / 3.0;
                let hint = position_b + rotation_b * middle - position_a;
                let sides = (Side::Shape(&first.shape), Side::Triangle(triangle));
                if let Some(found) = collide((&a, sides.0), (&b, sides.1), hint, reach) {
                    keep(&found, index, [a.radius, 0.0]);
                }
            });
        } else if let Some(b) = place(&second.shape, position_b, rotation_b) {
            let sides = (Side::Shape(&first.shape), Side::Shape(&second.shape));
            let hint = last_normal.unwrap_or(position_b - position_a);
            if let Some(found) = collide((&a, sides.0), (&b, sides.1), hint, reach) {
                keep(&found, 0, [a.radius, b.radius]);
            }
        }
    }

    /// Joins bodies that touch or are held together, and wakes all that lean on one that moves.
    fn wake_islands(&mut self) {
        let count = self.bodies.len();
        self.islands.clear();
        self.islands.extend(0..count as u32);
        let Self { islands, bodies, manifolds, joints, island_still, .. } = self;
        fn root(islands: &mut [u32], mut i: u32) -> u32 {
            while islands[i as usize] != i {
                islands[i as usize] = islands[islands[i as usize] as usize];
                i = islands[i as usize];
            }
            i
        }
        let mut join = |bodies: &mut Bodies, [a, b]: [usize; 2]| {
            let motion = [bodies.motion[a], bodies.motion[b]];
            if motion == [Motion::Dynamic; 2] {
                let (a, b) = (root(islands, a as u32), root(islands, b as u32));
                islands[a.max(b) as usize] = a.min(b);
            } else if motion.contains(&Motion::Kinematic) {
                let moves =
                    |i: usize| bodies.velocity[i] != Vec3::ZERO || bodies.spin[i] != Vec3::ZERO;
                let (kinematic, other) =
                    if motion[0] == Motion::Kinematic { (a, b) } else { (b, a) };
                if moves(kinematic) {
                    bodies.still[other] = 0.0;
                }
            }
        };
        for m in manifolds.iter().filter(|m| !m.sensor) {
            if m.gap(bodies) <= MARGIN * 0.5 {
                join(bodies, m.bodies);
            }
        }
        for (_, j) in joints.iter() {
            join(bodies, j.bodies);
        }
        island_still.clear();
        island_still.resize(count, f32::MAX);
        for i in 0..count {
            if bodies.motion[i] == Motion::Dynamic {
                let island = root(islands, i as u32) as usize;
                island_still[island] = island_still[island].min(bodies.still[i]);
            }
        }
        for i in 0..count {
            if bodies.motion[i] == Motion::Dynamic {
                let island = root(islands, i as u32) as usize;
                bodies.asleep[i] = island_still[island] >= SLEEP_TIME;
            }
        }
        for m in manifolds {
            m.find_active(bodies);
        }
    }

    /// Wakes the islands of sleeping bodies that others reach in the coming substep. Fast ones
    /// can arrive and leave within a tick, and what sleeps would stop them like a wall.
    fn wake_hit(&mut self, h: f32) {
        let Self { islands, bodies, manifolds, island_still, .. } = self;
        let root = |mut i: usize| {
            while islands[i] as usize != i {
                i = islands[i] as usize;
            }
            i
        };
        let mut any = false;
        for m in manifolds.iter().filter(|m| !m.sensor) {
            let [a, b] = m.bodies;
            let sleeper = match [bodies.asleep[a], bodies.asleep[b]] {
                [true, false] if bodies.moves(b) => a,
                [false, true] if bodies.moves(a) => b,
                _ => continue,
            };
            if m.gap_after(bodies, h) <= MARGIN * 0.5 {
                island_still[root(sleeper)] = 0.0;
                any = true;
            }
        }
        if !any {
            return;
        }
        for i in 0..bodies.len() {
            if bodies.asleep[i] && island_still[root(i)] == 0.0 {
                bodies.wake(i);
            }
        }
        for m in manifolds {
            m.find_active(bodies);
        }
    }

    fn fall_asleep(&mut self) {
        for i in 0..self.bodies.len() {
            if self.bodies.motion[i] != Motion::Dynamic || self.bodies.still[i] < SLEEP_TIME {
                continue;
            }
            // The rest of its island decides with the next tick whether it really sleeps.
            let mut j = i;
            while self.islands[j] as usize != j {
                j = self.islands[j] as usize;
            }
            if self.island_still[j] + TICK >= SLEEP_TIME {
                self.bodies.velocity[i] = Vec3::ZERO;
                self.bodies.spin[i] = Vec3::ZERO;
            }
        }
    }

    fn substep(&mut self, h: f32) {
        self.wake_hit(h);
        let Self { bodies, manifolds, softs, joints, steps, .. } = self;
        for m in manifolds.iter_mut().filter(|m| m.active) {
            m.note_approach(bodies, h);
        }
        bodies.integrate(self.gravity, h);
        for soft in softs.iter_mut() {
            soft.integrate(self.gravity, h);
        }
        for (_, joint) in joints.iter() {
            joint.solve(bodies, h);
        }
        for soft in softs.iter_mut() {
            soft.solve(bodies, h);
        }

        steps.clear();
        steps.extend((0..bodies.len()).map(|i| bodies.step(i)).map(
            |(way, turn, inverse_mass, inverse_inertia)| Step {
                way,
                turn,
                inverse_mass,
                inverse_inertia,
            },
        ));
        for m in manifolds.iter_mut().filter(|m| m.active) {
            m.prepare(bodies, steps);
        }
        for m in manifolds.iter_mut().filter(|m| m.active) {
            m.solve(steps, h);
        }
        for (i, step) in steps.iter().enumerate() {
            bodies.finish_step(i, step.way, step.turn);
        }
        // From here on, the movement is what the velocity will be. Up and down through stacks.
        for m in manifolds.iter_mut().filter(|m| m.active) {
            m.note_stick(steps);
            m.settle(steps, h);
        }
        for m in manifolds.iter_mut().rev().filter(|m| m.active) {
            m.settle(steps, h);
        }
        for (i, step) in steps.iter().enumerate() {
            bodies.derive_velocity(i, step.way / h, step.turn / h);
        }
        for (_, joint) in joints.iter() {
            joint.damp(bodies, h);
        }
        for soft in softs.iter_mut() {
            soft.derive_velocities(h);
        }
    }

    /// Records which bodies began to touch.
    fn note_touches(&mut self) {
        std::mem::swap(&mut self.touching, &mut self.touched);
        self.touching.clear();
        let h = TICK / self.substeps as f32;
        for m in &self.manifolds {
            let touches = if m.sensor { m.gap(&self.bodies) <= 0.0 } else { m.strongest > 0.0 };
            // Bodies at rest keep touching while they sleep.
            let rests = !m.sensor && !m.bodies.iter().any(|&b| self.bodies.is_active(b));
            if !touches && !rests {
                continue;
            }
            let pair = (m.bodies[0].min(m.bodies[1]) as u32, m.bodies[0].max(m.bodies[1]) as u32);
            self.touching.push(pair);
            if self.touched.binary_search(&pair).is_ok() || rests {
                continue;
            }
            let entities = m.bodies.map(|b| self.bodies.entity[b]);
            let impulse = m.strongest / h;
            // One report for both bodies, whatever number of their parts touch.
            if let Some(known) = self.started.iter_mut().rev().find(|t| t.entities == entities) {
                known.impulse = known.impulse.max(impulse);
            } else {
                let point = m.world_point(&self.bodies, 0);
                let touch = Touch { entities, point, normal: m.normal, impulse, sensor: m.sensor };
                self.started.push(touch);
            }
        }
        self.touching.sort_unstable();
        self.touching.dedup();
    }

    // ---- questions and pushes -----------------------------------------------------------------

    /// Takes the touches that began since the last call.
    pub fn take_touches(&mut self, out: &mut Vec<Touch>) {
        out.clear();
        out.append(&mut self.started);
    }

    /// The first body that a ray hits. Sensors and `ignore` let it through.
    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        reach: f32,
        ignore: Option<EntityId>,
    ) -> Option<RayHit> {
        let direction = direction.try_normalize()?;
        let inverse = direction.recip();
        let mut best: Option<RayHit> = None;
        let mut nearest = reach.max(0.0);
        for (i, c) in self.colliders.iter().enumerate().filter(|(_, c)| c.alive) {
            let body = c.body as usize;
            let entity = self.bodies.entity[body];
            if self.bodies.sensor[body] || Some(entity) == ignore {
                continue;
            }
            let (position, rotation) = self.placed(i);
            let bounds = placed_bounds(&c.local_bounds, position, rotation);
            if !ray_hits_box(&bounds, origin, inverse, nearest) {
                continue;
            }
            let back = rotation.transpose();
            let hit = c.shape.ray(back * (origin - position), back * direction, nearest);
            if let Some((distance, normal)) = hit {
                nearest = distance;
                let point = origin + direction * distance;
                best = Some(RayHit { entity, point, normal: rotation * normal, distance });
            }
        }
        best
    }

    /// Changes the velocity at once, as a kick does. `point` is in the world; without one the
    /// push goes through the centre.
    pub fn apply_impulse(&mut self, body: usize, impulse: Vec3, point: Option<Vec3>) {
        if self.bodies.motion[body] == Motion::Dynamic && impulse.is_finite() {
            let arm = point.map_or(Vec3::ZERO, |p| p - self.bodies.position[body]);
            self.bodies.wake(body);
            self.bodies.hit(body, arm, impulse);
        }
    }

    pub fn set_velocity(&mut self, body: usize, velocity: Vec3) {
        if self.bodies.motion[body] == Motion::Dynamic && velocity.is_finite() {
            self.bodies.wake(body);
            self.bodies.velocity[body] = velocity;
        }
    }

    pub fn set_spin(&mut self, body: usize, spin: Vec3) {
        if self.bodies.motion[body] == Motion::Dynamic && spin.is_finite() {
            self.bodies.wake(body);
            self.bodies.spin[body] = spin;
        }
    }

    /// Moves a kinematic body so that it arrives with the next tick and pushes what is in its
    /// way. All others jump there.
    pub fn move_to(&mut self, body: usize, position: Vec3, rotation: Quat) {
        if self.bodies.motion[body] != Motion::Kinematic {
            // What leaned on it has to notice.
            for m in self.manifolds.iter().filter(|m| m.bodies.contains(&body)) {
                m.bodies.iter().for_each(|&b| self.bodies.wake(b));
            }
            self.bodies.teleport(body, position, rotation);
            return;
        }
        self.bodies.velocity[body] = (position - self.bodies.position[body]) / TICK;
        let turn = rotation * self.bodies.rotation[body].inverse();
        let turn = if turn.w < 0.0 { -turn } else { turn };
        self.bodies.spin[body] = turn.normalize().to_scaled_axis() / TICK;
    }

    /// Points where bodies touch, for display.
    pub fn contact_points(&self) -> impl Iterator<Item = ContactPoint> + '_ {
        self.manifolds.iter().filter(|m| !m.sensor).flat_map(|m| {
            (0..m.count)
                .filter(|&k| m.gap_at(&self.bodies, k) < 0.005)
                .map(|k| ContactPoint { point: m.world_point(&self.bodies, k), normal: -m.normal })
        })
    }

    pub(crate) fn for_each_collider(&self, mut visit: impl FnMut(&Shape, usize, Vec3, Mat3)) {
        for (i, c) in self.colliders.iter().enumerate().filter(|(_, c)| c.alive) {
            let (position, rotation) = self.placed(i);
            visit(&c.shape, c.body as usize, position, rotation);
        }
    }

    /// Points of a soft body in the world.
    pub fn soft_points(&self, index: usize) -> &[Vec3] {
        &self.softs[index].points
    }

    /// Kinetic energy plus that of height above the origin.
    pub fn energy(&self) -> f32 {
        (0..self.bodies.len())
            .filter(|&i| self.bodies.motion[i] == Motion::Dynamic)
            .map(|i| {
                let b = &self.bodies;
                let mass = 1.0 / b.inverse_mass[i];
                let spin = b.rotation[i].inverse() * b.spin[i];
                mass * b.velocity[i].length_squared() * 0.5
                    + (spin * spin).dot(b.inverse_inertia[i].recip()) * 0.5
                    - mass * b.gravity_scale[i] * self.gravity.dot(b.position[i])
            })
            .sum()
    }

    // ---- characters ---------------------------------------------------------------------------

    fn move_characters(&mut self) {
        for k in 0..self.characters.len() {
            let mut state = self.characters[k];
            let (position, pushes) = Mover::new(self, &state).run(&mut state);
            self.characters[k] = state;
            for (body, impulse, point) in pushes.into_iter().flatten() {
                self.apply_impulse(body, impulse, Some(point));
            }
            let rotation = self.bodies.rotation[state.body];
            self.move_to(state.body, position, rotation);
        }
    }

    pub(crate) fn add_character(&mut self, body: usize, settings: Character) {
        self.characters.push(CharacterState::new(body, settings));
    }

    /// Near colliders in a box, for characters and soft bodies.
    pub(crate) fn colliders_near(&self, area: Aabb) -> impl Iterator<Item = usize> + '_ {
        self.colliders.iter().enumerate().filter(|(_, c)| c.alive).filter_map(move |(i, c)| {
            if self.bodies.sensor[c.body as usize] {
                return None;
            }
            let (position, rotation) = self.placed(i);
            let b = placed_bounds(&c.local_bounds, position, rotation);
            (b.min.cmple(area.max).all() && area.min.cmple(b.max).all()).then_some(i)
        })
    }
}

impl Manifold {
    /// Points on both surfaces.
    fn points(&self, bodies: &Bodies, k: usize) -> [Vec3; 2] {
        let [a, b] = self.bodies;
        let c = &self.contacts[k];
        [
            bodies.position[a] + bodies.rotation[a] * c.on_a + self.normal * self.radii[0],
            bodies.position[b] + bodies.rotation[b] * c.on_b - self.normal * self.radii[1],
        ]
    }

    fn world_point(&self, bodies: &Bodies, k: usize) -> Vec3 {
        let [a, b] = self.points(bodies, k);
        (a + b) * 0.5
    }

    fn gap_at(&self, bodies: &Bodies, k: usize) -> f32 {
        let [a, b] = self.points(bodies, k);
        self.normal.dot(b - a)
    }

    fn gap(&self, bodies: &Bodies) -> f32 {
        (0..self.count).map(|k| self.gap_at(bodies, k)).fold(f32::MAX, f32::min)
    }

    /// The gap after `h` seconds if nothing changes the velocities.
    fn gap_after(&self, bodies: &Bodies, h: f32) -> f32 {
        (0..self.count)
            .map(|k| self.gap_at(bodies, k) + self.parting(bodies, k) * h)
            .fold(f32::MAX, f32::min)
    }

    /// How fast the bodies separate at a contact. Negative while approaching.
    fn parting(&self, bodies: &Bodies, k: usize) -> f32 {
        let [a, b] = self.bodies;
        let [on_a, on_b] = self.points(bodies, k);
        let speed = bodies.velocity_at(b, on_b - bodies.position[b])
            - bodies.velocity_at(a, on_a - bodies.position[a]);
        self.normal.dot(speed)
    }

    fn find_active(&mut self, bodies: &Bodies) {
        self.active = !self.sensor && self.bodies.iter().any(|&b| bodies.is_active(b));
    }

    /// Takes over pushes and friction from the same contacts of the last tick.
    fn warm_start(&mut self, old: &Self, extent: f32) {
        let near = (extent * 0.05).max(0.005).powi(2);
        // The same pair of shapes can swap what is up; friction then points elsewhere.
        if self.normal.dot(old.normal) < 0.95 {
            return;
        }
        let mut taken = [false; MAX_CONTACTS];
        for new in &mut self.contacts[..self.count] {
            let mut best = (near, None);
            for (i, c) in old.contacts[..old.count].iter().enumerate().filter(|(i, _)| !taken[*i]) {
                let distance =
                    c.on_a.distance_squared(new.on_a).min(c.on_b.distance_squared(new.on_b));
                if distance < best.0 {
                    best = (distance, Some(i));
                }
            }
            if let (_, Some(i)) = best {
                taken[i] = true;
                let c = &old.contacts[i];
                let flat = |v: Vec3| v.reject_from_normalized(self.normal);
                (new.push, new.old_push) = (c.push, c.old_push);
                (new.grip, new.stick) = (flat(c.grip), flat(c.stick));
            }
        }
    }

    fn note_approach(&mut self, bodies: &Bodies, h: f32) {
        if self.surface.restitution == 0.0 {
            return;
        }
        for k in 0..self.count {
            self.contacts[k].approach = self.parting(bodies, k) * h;
        }
    }

    /// Works out what stays the same in a substep, and starts with the pushes of the last one.
    fn prepare(&mut self, bodies: &Bodies, steps: &mut [Step]) {
        let [a, b] = self.bodies;
        let (from, to) = (bodies.old_position[a], bodies.old_position[b]);
        let turns = [bodies.old_rotation[a], bodies.old_rotation[b]].map(Mat3::from_quat);
        let (mut one, mut two) = (steps[a], steps[b]);
        let across = self.normal.any_orthonormal_pair();
        for c in &mut self.contacts[..self.count] {
            let arm_a = turns[0] * c.on_a + self.normal * self.radii[0];
            let arm_b = turns[1] * c.on_b - self.normal * self.radii[1];
            c.arms = [arm_a, arm_b];
            c.gap = self.normal.dot(to + arm_b - from - arm_a);
            c.turns = [
                one.inverse_inertia * arm_a.cross(self.normal),
                two.inverse_inertia * arm_b.cross(self.normal),
            ];
            let along = one.inverse_mass
                + two.inverse_mass
                + c.turns[0].dot(arm_a.cross(self.normal))
                + c.turns[1].dot(arm_b.cross(self.normal));
            let side = |d: Vec3| one.yielding(arm_a, d) + two.yielding(arm_b, d);
            c.yielding = [along, side(across.0).max(side(across.1))];

            // The push that stopped an impact is not needed again and would throw bodies apart.
            // Only what was needed twice in a row is.
            let lasting = c.push.min(c.old_push);
            c.old_push = c.push;
            c.grip *= lasting / c.push.max(f32::MIN_POSITIVE);
            c.push = lasting;
            let push = self.normal * c.push + c.grip;
            one.push(arm_a, -push);
            two.push(arm_b, push);
        }
        (steps[a], steps[b]) = (one, two);
    }

    /// Corrects movements so that the bodies do not overlap or slip.
    fn solve(&mut self, steps: &mut [Step], h: f32) {
        let [a, b] = self.bodies;
        let (mut one, mut two) = (steps[a], steps[b]);
        let normal = self.normal;
        for c in &mut self.contacts[..self.count] {
            let [w, w_side] = c.yielding;
            if w <= 0.0 {
                continue;
            }
            let moved = two.at(c.arms[1]) - one.at(c.arms[0]);
            let gap = (c.gap + normal.dot(moved)).max(-PUSH_OUT_SPEED * h);
            let push = (c.push - (gap + SOFTNESS * w * c.push) / (w * (1.0 + SOFTNESS))).max(0.0);
            c.press(&mut one, &mut two, normal, push);

            c.sliding = false;
            let mut grip = Vec3::ZERO;
            if push > 0.0 {
                let moved = two.at(c.arms[1]) - one.at(c.arms[0]);
                let slip = c.stick + moved.reject_from_normalized(normal);
                grip = c.grip - slip * (STICKINESS / w_side);
                let size = grip.length();
                if size > self.surface.static_friction * push {
                    grip *= self.surface.friction * push / size;
                    c.sliding = true;
                }
            }
            c.hold(&mut one, &mut two, grip);
        }
        (steps[a], steps[b]) = (one, two);
    }

    /// Remembers how far static friction gave way.
    fn note_stick(&mut self, steps: &[Step]) {
        let [a, b] = self.bodies.map(|i| &steps[i]);
        for c in &mut self.contacts[..self.count] {
            if c.sliding || c.push <= 0.0 {
                c.stick = Vec3::ZERO;
            } else {
                let moved = b.at(c.arms[1]) - a.at(c.arms[0]);
                // Friction that gave way far does not pull back.
                c.stick =
                    (c.stick + moved.reject_from_normalized(self.normal)).clamp_length_max(0.01);
            }
        }
    }

    /// Bounces, and takes away speed that only came from correcting positions.
    fn settle(&mut self, steps: &mut [Step], h: f32) {
        let [a, b] = self.bodies;
        let (mut one, mut two) = (steps[a], steps[b]);
        let normal = self.normal;
        for c in &mut self.contacts[..self.count] {
            if c.push <= 0.0 {
                continue;
            }
            // Friction and then the normal, whose error would show more.
            if !c.sliding {
                let moved = two.at(c.arms[1]) - one.at(c.arms[0]);
                let slip = moved.reject_from_normalized(normal);
                let grip = c.grip - slip / c.yielding[1];
                let grip = grip.clamp_length_max(self.surface.static_friction * c.push);
                c.hold(&mut one, &mut two, grip);
            }
            let bounces = self.surface.restitution > 0.0 && c.approach < -BOUNCE_SPEED * h;
            let wanted = if bounces { -c.approach * self.surface.restitution } else { 0.0 };
            let moved = normal.dot(two.at(c.arms[1]) - one.at(c.arms[0]));
            let push = (c.push + (wanted - moved) / c.yielding[0]).max(0.0);
            c.press(&mut one, &mut two, normal, push);
            self.strongest = self.strongest.max(push);
        }
        (steps[a], steps[b]) = (one, two);
    }
}

impl Contact {
    /// Changes the push along the normal.
    fn press(&mut self, a: &mut Step, b: &mut Step, normal: Vec3, push: f32) {
        let more = push - self.push;
        self.push = push;
        a.way -= normal * (more * a.inverse_mass);
        a.turn -= self.turns[0] * more;
        b.way += normal * (more * b.inverse_mass);
        b.turn += self.turns[1] * more;
    }

    /// Changes the push across the normal.
    fn hold(&mut self, a: &mut Step, b: &mut Step, grip: Vec3) {
        let more = grip - self.grip;
        self.grip = grip;
        if more != Vec3::ZERO {
            a.push(self.arms[0], -more);
            b.push(self.arms[1], more);
        }
    }
}
