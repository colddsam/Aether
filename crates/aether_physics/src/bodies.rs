//! State of all rigid bodies, one list per property.

use aether_core::EntityId;
use glam::{Mat3, Quat, Vec3};

use crate::shape::MassProperties;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// A free slot.
    Removed,
    Static,
    Kinematic,
    Dynamic,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    pub friction: f32,
    pub static_friction: f32,
    pub restitution: f32,
}

/// Seconds that a body has to lie still before it sleeps.
pub const SLEEP_TIME: f32 = 0.5;
const SLEEP_SPEED: f32 = 0.05;

/// Positions are those of the centre of mass, and rotations those of the principal axes of
/// inertia. [`Bodies::to_entity`] converts them.
#[derive(Default)]
pub struct Bodies {
    pub entity: Vec<EntityId>,
    pub motion: Vec<Motion>,
    pub position: Vec<Vec3>,
    pub rotation: Vec<Quat>,
    /// At the start of the substep.
    pub old_position: Vec<Vec3>,
    pub old_rotation: Vec<Quat>,
    /// At the start of the tick, to draw frames between ticks.
    pub last_position: Vec<Vec3>,
    pub last_rotation: Vec<Quat>,
    pub velocity: Vec<Vec3>,
    pub spin: Vec<Vec3>,
    pub inverse_mass: Vec<f32>,
    /// Around the principal axes.
    pub inverse_inertia: Vec<Vec3>,
    /// Lost speed and spin per second.
    pub damping: Vec<[f32; 2]>,
    pub gravity_scale: Vec<f32>,
    pub surface: Vec<Surface>,
    pub sensor: Vec<bool>,
    pub asleep: Vec<bool>,
    /// Seconds without movement.
    pub still: Vec<f32>,
    /// Largest distance of any part from the centre.
    pub extent: Vec<f32>,
    /// Centre of mass and principal axes in the entity's space.
    pub frame: Vec<(Vec3, Quat)>,
}

pub struct NewBody {
    pub entity: EntityId,
    pub motion: Motion,
    pub position: Vec3,
    pub rotation: Quat,
    pub mass: Option<f32>,
    pub properties: MassProperties,
    pub damping: [f32; 2],
    pub gravity_scale: f32,
    pub surface: Surface,
    pub sensor: bool,
    pub extent: f32,
}

const DENSITY: f32 = 500.0;

macro_rules! every_list {
    ($self:ident, $list:ident => $action:expr) => {{
        macro_rules! each {
            ($name:ident) => {{
                let $list = &mut $self.$name;
                $action
            }};
        }
        each!(entity);
        each!(motion);
        each!(position);
        each!(rotation);
        each!(old_position);
        each!(old_rotation);
        each!(last_position);
        each!(last_rotation);
        each!(velocity);
        each!(spin);
        each!(inverse_mass);
        each!(inverse_inertia);
        each!(damping);
        each!(gravity_scale);
        each!(surface);
        each!(sensor);
        each!(asleep);
        each!(still);
        each!(extent);
        each!(frame);
    }};
}

impl Bodies {
    /// Slots, including free ones.
    #[expect(clippy::len_without_is_empty, reason = "the world itself is always a body")]
    pub fn len(&self) -> usize {
        self.motion.len()
    }

    /// Adds a body, in the slot of a removed one if there is any.
    pub fn insert(&mut self, new: &NewBody) -> usize {
        let index = match self.motion.iter().position(|m| *m == Motion::Removed) {
            Some(free) => free,
            None => {
                self.entity.push(new.entity);
                self.motion.push(Motion::Removed);
                self.surface.push(new.surface);
                self.position.push(Vec3::ZERO);
                self.rotation.push(Quat::IDENTITY);
                self.old_position.push(Vec3::ZERO);
                self.old_rotation.push(Quat::IDENTITY);
                self.last_position.push(Vec3::ZERO);
                self.last_rotation.push(Quat::IDENTITY);
                self.velocity.push(Vec3::ZERO);
                self.spin.push(Vec3::ZERO);
                self.inverse_mass.push(0.0);
                self.inverse_inertia.push(Vec3::ZERO);
                self.damping.push([0.0; 2]);
                self.gravity_scale.push(1.0);
                self.sensor.push(false);
                self.asleep.push(false);
                self.still.push(0.0);
                self.extent.push(0.0);
                self.frame.push((Vec3::ZERO, Quat::IDENTITY));
                self.motion.len() - 1
            }
        };
        let i = index;
        let (axes, inertia) = new.properties.principal();
        let dynamic = new.motion == Motion::Dynamic;
        let volume = new.properties.mass.max(1e-9);
        let mass = new.mass.unwrap_or(volume * DENSITY).max(1e-4);
        // Very thin bodies would spin without limit.
        let least = inertia.max_element().max(1e-12) * 0.02;
        let inertia = inertia.max(Vec3::splat(least)) * (mass / volume);
        self.entity[i] = new.entity;
        self.motion[i] = new.motion;
        self.inverse_mass[i] = if dynamic { 1.0 / mass } else { 0.0 };
        self.inverse_inertia[i] = if dynamic { inertia.recip() } else { Vec3::ZERO };
        self.frame[i] =
            if dynamic { (new.properties.center, axes) } else { (Vec3::ZERO, Quat::IDENTITY) };
        self.damping[i] = new.damping;
        self.gravity_scale[i] = new.gravity_scale;
        self.surface[i] = new.surface;
        self.sensor[i] = new.sensor;
        self.extent[i] = new.extent;
        self.velocity[i] = Vec3::ZERO;
        self.spin[i] = Vec3::ZERO;
        self.teleport(i, new.position, new.rotation);
        index
    }

    pub fn clear(&mut self) {
        every_list!(self, list => list.clear());
    }

    /// Puts the entity of a body somewhere, without passing through what is between.
    pub fn teleport(&mut self, i: usize, position: Vec3, rotation: Quat) {
        let (center, axes) = self.frame[i];
        self.rotation[i] = (rotation * axes).normalize();
        self.position[i] = position + rotation * center;
        self.old_position[i] = self.position[i];
        self.old_rotation[i] = self.rotation[i];
        self.last_position[i] = self.position[i];
        self.last_rotation[i] = self.rotation[i];
        self.wake(i);
    }

    pub fn wake(&mut self, i: usize) {
        self.asleep[i] = false;
        self.still[i] = 0.0;
    }

    fn to_entity(&self, i: usize, position: Vec3, rotation: Quat) -> (Vec3, Quat) {
        let (center, axes) = self.frame[i];
        let rotation = rotation * axes.inverse();
        (position - rotation * center, rotation.normalize())
    }

    /// Where the entity is now.
    pub fn pose(&self, i: usize) -> (Vec3, Quat) {
        self.to_entity(i, self.position[i], self.rotation[i])
    }

    /// Where the entity was between the last two ticks: 0 is the earlier one and 1 the later.
    pub fn pose_between(&self, i: usize, share: f32) -> (Vec3, Quat) {
        let position = self.last_position[i].lerp(self.position[i], share);
        let rotation = self.last_rotation[i].lerp(self.rotation[i], share);
        self.to_entity(i, position, rotation)
    }

    /// Whether forces move it at the moment.
    pub fn is_active(&self, i: usize) -> bool {
        self.motion[i] == Motion::Dynamic && !self.asleep[i]
    }

    /// Whether it can run into others: static bodies and those at rest cannot.
    pub fn moves(&self, i: usize) -> bool {
        self.velocity[i] != Vec3::ZERO || self.spin[i] != Vec3::ZERO
    }

    pub fn matrix(&self, i: usize) -> Mat3 {
        Mat3::from_quat(self.rotation[i])
    }

    /// The turn that an angular impulse causes.
    pub fn turn_from(&self, i: usize, impulse: Vec3) -> Vec3 {
        let q = self.rotation[i];
        q * (self.inverse_inertia[i] * (q.inverse() * impulse))
    }

    /// How easily a point at `arm` from the centre moves along `direction`.
    pub fn yielding(&self, i: usize, arm: Vec3, direction: Vec3) -> f32 {
        if self.inverse_mass[i] == 0.0 {
            return 0.0;
        }
        let local = self.rotation[i].inverse() * arm.cross(direction);
        self.inverse_mass[i] + (local * local).dot(self.inverse_inertia[i])
    }

    /// Moves a body as a push at `arm` from its centre does.
    pub fn shift(&mut self, i: usize, arm: Vec3, push: Vec3) {
        if self.inverse_mass[i] == 0.0 {
            return;
        }
        self.position[i] += push * self.inverse_mass[i];
        let turn = self.turn_from(i, arm.cross(push));
        self.turn(i, turn);
    }

    pub fn turn(&mut self, i: usize, turn: Vec3) {
        let q = Quat::from_xyzw(turn.x * 0.5, turn.y * 0.5, turn.z * 0.5, 1.0);
        self.rotation[i] = (q * self.rotation[i]).normalize();
    }

    pub fn velocity_at(&self, i: usize, arm: Vec3) -> Vec3 {
        self.velocity[i] + self.spin[i].cross(arm)
    }

    /// Changes the velocity as an impulse at `arm` from the centre does.
    pub fn hit(&mut self, i: usize, arm: Vec3, impulse: Vec3) {
        if self.inverse_mass[i] == 0.0 {
            return;
        }
        self.velocity[i] += impulse * self.inverse_mass[i];
        let spin = self.turn_from(i, arm.cross(impulse));
        self.spin[i] += spin;
    }

    /// How far the material at `arm` has moved since the start of the substep.
    pub fn moved(&self, i: usize, arm: Vec3) -> Vec3 {
        let before = self.old_rotation[i] * (self.rotation[i].inverse() * arm);
        self.position[i] + arm - self.old_position[i] - before
    }

    pub fn integrate(&mut self, gravity: Vec3, h: f32) {
        for i in 0..self.len() {
            let moves = match self.motion[i] {
                Motion::Dynamic => !self.asleep[i],
                Motion::Kinematic => true,
                Motion::Static | Motion::Removed => false,
            };
            if !moves {
                continue;
            }
            self.old_position[i] = self.position[i];
            self.old_rotation[i] = self.rotation[i];
            if self.motion[i] == Motion::Dynamic {
                let [linear, angular] = self.damping[i];
                self.velocity[i] += gravity * (self.gravity_scale[i] * h);
                self.velocity[i] /= 1.0 + linear * h;
                self.spin[i] = self.tumble(i, h) / (1.0 + angular * h);
            }
            self.position[i] += self.velocity[i] * h;
            if self.spin[i] != Vec3::ZERO {
                let turn = quat_from(self.spin[i] * h);
                self.rotation[i] = (turn * self.rotation[i]).normalize();
            }
        }
    }

    /// Spin after a step of free turning: long bodies wobble.
    fn tumble(&self, i: usize, h: f32) -> Vec3 {
        let q = self.rotation[i];
        let inertia = self.inverse_inertia[i].recip();
        let w = q.inverse() * self.spin[i];
        // One implicit step, which stays stable at any speed.
        let l = inertia * w;
        let f = w.cross(l) * h;
        let skew = |v: Vec3| {
            Mat3::from_cols(
                Vec3::new(0.0, v.z, -v.y),
                Vec3::new(-v.z, 0.0, v.x),
                Vec3::new(v.y, -v.x, 0.0),
            )
        };
        let i3 = Mat3::from_diagonal(inertia);
        let jacobian = i3 + (skew(w) * i3 - skew(l)) * h;
        if jacobian.determinant().abs() < 1e-30 {
            return self.spin[i];
        }
        q * (w - jacobian.inverse() * f)
    }

    /// Movement and turn of the substep so far, and what resists more: the inverse mass and the
    /// inverse inertia around the axes of the world.
    pub fn step(&self, i: usize) -> (Vec3, Vec3, f32, Mat3) {
        if self.motion[i] == Motion::Kinematic {
            return (
                self.position[i] - self.old_position[i],
                turn_between(self.old_rotation[i], self.rotation[i]),
                0.0,
                Mat3::ZERO,
            );
        }
        if !self.is_active(i) {
            return (Vec3::ZERO, Vec3::ZERO, 0.0, Mat3::ZERO);
        }
        let axes = self.matrix(i);
        let scaled = axes * Mat3::from_diagonal(self.inverse_inertia[i]);
        (
            self.position[i] - self.old_position[i],
            turn_between(self.old_rotation[i], self.rotation[i]),
            self.inverse_mass[i],
            scaled * axes.transpose(),
        )
    }

    /// Puts an active body where the substep moved it.
    pub fn finish_step(&mut self, i: usize, way: Vec3, turn: Vec3) {
        if self.is_active(i) {
            self.position[i] = self.old_position[i] + way;
            self.rotation[i] = (quat_from(turn) * self.old_rotation[i]).normalize();
        }
    }

    pub fn derive_velocity(&mut self, i: usize, velocity: Vec3, spin: Vec3) {
        if self.is_active(i) {
            self.velocity[i] = velocity;
            self.spin[i] = spin;
        }
    }

    /// Counts how long each body has been still.
    pub fn watch_stillness(&mut self, dt: f32) {
        for i in 0..self.len() {
            if self.is_active(i) {
                let speed = self.velocity[i].length().max(self.spin[i].length() * self.extent[i]);
                self.still[i] = if speed < SLEEP_SPEED { self.still[i] + dt } else { 0.0 };
            }
        }
    }
}

/// Turn around an axis by its length. Series are exact enough for a substep.
fn quat_from(turn: Vec3) -> Quat {
    let half = turn * 0.5;
    let square = half.length_squared();
    if square > 0.25 {
        return Quat::from_scaled_axis(turn);
    }
    let sin = 1.0 - square / 6.0 + square * square / 120.0;
    let cos = 1.0 - square / 2.0 + square * square / 24.0;
    Quat::from_xyzw(half.x * sin, half.y * sin, half.z * sin, cos)
}

fn turn_between(from: Quat, to: Quat) -> Vec3 {
    let q = to * from.inverse();
    let q = if q.w < 0.0 { -q } else { q };
    let sin = q.xyz();
    let square = sin.length_squared();
    if square > 0.06 {
        return q.normalize().to_scaled_axis();
    }
    // Twice the arcsine.
    sin * (2.0 + square / 3.0 + square * square * 0.15)
}
