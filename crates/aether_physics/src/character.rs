//! Characters: capsules that walk, slide along walls and climb steps.

use aether_core::{Aabb, Character};
use glam::{Mat3, Vec3};

use crate::bodies::Motion;
use crate::gjk::{Closest, Core, Placed, closest};
use crate::shape::{Shape, place, placed_bounds};
use crate::world::{PhysicsWorld, TICK};

/// Distance that a character keeps from everything.
const SKIN: f32 = 0.01;

#[derive(Clone, Copy, Debug)]
pub struct CharacterState {
    pub body: usize,
    pub settings: Character,
    /// Where the script wants it to go, in metres per second. The height only counts to jump.
    pub wanted: Vec3,
    /// Speed upwards, from gravity and jumps.
    pub rise: f32,
    pub grounded: bool,
    /// What it stands on.
    pub ground: Option<usize>,
}

impl CharacterState {
    pub fn new(body: usize, settings: Character) -> Self {
        Self { body, settings, wanted: Vec3::ZERO, rise: 0.0, grounded: false, ground: None }
    }
}

/// A push on a body: which, how hard and where.
type Push = (usize, Vec3, Vec3);

struct Hit {
    /// Share of the way until then.
    share: f32,
    /// Away from what was hit.
    normal: Vec3,
    point: Vec3,
    body: usize,
}

pub struct Mover<'a> {
    world: &'a PhysicsWorld,
    body: usize,
    settings: Character,
    pushes: [Option<Push>; 4],
}

impl<'a> Mover<'a> {
    pub fn new(world: &'a PhysicsWorld, state: &CharacterState) -> Self {
        Self { world, body: state.body, settings: state.settings, pushes: [None; 4] }
    }

    fn walkable(&self, normal: Vec3) -> bool {
        normal.y >= self.settings.max_slope_degrees.to_radians().cos() - 1e-3
    }

    /// Whether it can stand on what it hit from above: flat enough ground, or the edge of some
    /// that is no higher than a step above `feet`.
    fn carries(&self, hit: &Hit, feet: f32) -> bool {
        if self.walkable(hit.normal) {
            return true;
        }
        if hit.normal.y <= 0.0 || hit.point.y - feet > self.settings.step_height + SKIN {
            return false;
        }
        let inward = -hit.normal.with_y(0.0).normalize_or_zero();
        let from = hit.point + inward * 0.02 + Vec3::Y * 0.05;
        let me = self.world.bodies.entity[self.body];
        let top = self.world.raycast(from, Vec3::NEG_Y, 0.1, Some(me));
        top.is_some_and(|top| self.walkable(top.normal))
    }

    /// Moves for one tick. Returns the new position and what it pushes.
    pub fn run(mut self, state: &mut CharacterState) -> (Vec3, [Option<Push>; 4]) {
        let mut at = self.world.bodies.position[self.body];
        at = self.leave_overlaps(at);
        if let Some(ground) = state.ground.filter(|_| state.grounded) {
            // Rides on what it stands on.
            let bodies = &self.world.bodies;
            if bodies.motion[ground] != Motion::Static {
                let ride = bodies.velocity_at(ground, at - bodies.position[ground]) * TICK;
                at = self.slide(at, ride, false);
            }
        }

        let wish = state.wanted.with_y(0.0) * TICK;
        if state.wanted.y > 0.0 {
            state.rise = state.wanted.y;
            state.grounded = false;
            state.wanted.y = 0.0;
        }
        if state.grounded {
            state.rise = 0.0;
        } else {
            state.rise += self.world.gravity.y * self.settings.gravity_scale * TICK;
        }

        let feet = at.y - self.settings.height * 0.5;
        let plain = self.slide(at, wish, true);
        let flat = |v: Vec3| v.with_y(0.0).length();
        let mut next = plain;
        if state.grounded && flat(plain - at) < wish.length() * 0.95 {
            // Something is in the way: try from as high as it can step.
            let up = Vec3::Y * self.settings.step_height;
            let raised = at + up * self.free_share(at, up);
            let across = self.slide(raised, wish, true);
            let down = Vec3::NEG_Y * (across.y - at.y + SKIN);
            if let Some(hit) = self.cast(across, down)
                && self.carries(&hit, feet)
                && flat(across - at) > flat(plain - at) + 1e-4
            {
                next = across + down * hit.share;
            }
        }

        if state.grounded {
            // Stays on the ground when it falls away in slopes and steps.
            let down = Vec3::NEG_Y * (self.settings.step_height + SKIN * 2.0);
            match self.cast(next, down).filter(|hit| self.carries(hit, feet)) {
                Some(hit) => {
                    next += down * hit.share;
                    state.ground = Some(hit.body);
                }
                None => (state.grounded, state.ground) = (false, None),
            }
            return (next, self.pushes);
        }

        let fall = Vec3::Y * (state.rise * TICK);
        if let Some(hit) = self.cast(next, fall) {
            let before = next;
            if state.rise <= 0.0 && self.carries(&hit, feet) {
                (state.grounded, state.ground) = (true, Some(hit.body));
                next += fall * hit.share;
                state.rise = 0.0;
            } else {
                next = self.slide(next, fall, false);
                // Loses what the ceiling or a steep slope took.
                state.rise = if state.rise > 0.0 { 0.0 } else { (next.y - before.y) / TICK };
            }
        } else {
            next += fall;
        }
        (next, self.pushes)
    }

    fn free_share(&self, from: Vec3, way: Vec3) -> f32 {
        self.cast(from, way).map_or(1.0, |hit| hit.share)
    }

    /// Goes along `way`, and along the surface of whatever stops it.
    fn slide(&mut self, mut at: Vec3, mut way: Vec3, walking: bool) -> Vec3 {
        let mut walls = [Vec3::ZERO; 4];
        for i in 0..4 {
            if way.length_squared() < 1e-12 {
                break;
            }
            let Some(hit) = self.cast(at, way) else {
                return at + way;
            };
            at += way * hit.share;
            self.push(&hit, way);
            way *= 1.0 - hit.share;
            let mut normal = hit.normal;
            if walking && !self.walkable(normal) {
                // Neither climbs steep slopes nor is pressed into the ground by overhangs.
                normal = normal.with_y(0.0).normalize_or(normal);
            }
            walls[i] = normal;
            way -= normal * way.dot(normal).min(0.0);
            for &other in &walls[..i] {
                if way.dot(other) < -1e-6 {
                    // In a corner it can only go along both.
                    let along = other.cross(normal).normalize_or_zero();
                    way = along * way.dot(along);
                }
            }
            if walls[..i].iter().any(|w| way.dot(*w) < -1e-5) {
                break;
            }
        }
        at
    }

    fn push(&mut self, hit: &Hit, way: Vec3) {
        let bodies = &self.world.bodies;
        if bodies.motion[hit.body] != Motion::Dynamic || self.settings.push_mass == 0.0 {
            return;
        }
        let into = -hit.normal.with_y(0.0).normalize_or_zero();
        let arm = hit.point - bodies.position[hit.body];
        let speed = way.dot(into) / TICK - bodies.velocity_at(hit.body, arm).dot(into);
        if speed <= 0.0 || self.pushes.iter().flatten().any(|p| p.0 == hit.body) {
            return;
        }
        let w = bodies.yielding(hit.body, arm, into) + 1.0 / self.settings.push_mass;
        if let Some(free) = self.pushes.iter_mut().find(|p| p.is_none()) {
            *free = Some((hit.body, into * (speed / w), hit.point));
        }
    }

    fn placed(&self, at: Vec3) -> Placed<'static> {
        let c = &self.settings;
        let half = (c.height * 0.5 - c.radius).max(0.0);
        Placed {
            core: Core::Segment(half),
            position: at,
            rotation: Mat3::IDENTITY,
            radius: c.radius,
        }
    }

    /// Visits the convex shapes near the way of the character.
    fn for_each_near(&self, at: Vec3, way: Vec3, mut visit: impl FnMut(usize, &Placed<'_>, Vec3)) {
        let c = &self.settings;
        let half = Vec3::new(c.radius, c.height * 0.5, c.radius) + SKIN * 2.0;
        let area = Aabb { min: at.min(at + way) - half, max: at.max(at + way) + half };
        for i in self.world.colliders_near(area) {
            let collider = &self.world.colliders[i];
            let body = collider.body as usize;
            if body == self.body {
                continue;
            }
            let (position, rotation) = self.world.placed(i);
            if let Shape::Mesh(mesh) = &collider.shape {
                let inverse = rotation.transpose();
                let middle = inverse * ((area.min + area.max) * 0.5 - position);
                let around = Aabb { min: -area.half_size(), max: area.half_size() };
                mesh.near(&placed_bounds(&around, middle, inverse), |_, t| {
                    let core = Core::Triangle(t.corners);
                    let normal = rotation * t.normal;
                    // Comes through from behind.
                    let up = normal.dot(at - position - rotation * t.corners[0]);
                    if up >= 0.0 {
                        visit(body, &Placed { core, position, rotation, radius: 0.0 }, normal);
                    }
                });
            } else if let Some(placed) = place(&collider.shape, position, rotation) {
                visit(body, &placed, Vec3::ZERO);
            }
        }
    }

    /// The first thing in the way.
    fn cast(&self, from: Vec3, way: Vec3) -> Option<Hit> {
        let length = way.length();
        if length < 1e-9 {
            return None;
        }
        let mut best: Option<Hit> = None;
        self.for_each_near(from, way, |body, other, _| {
            let rounding = self.settings.radius + other.radius + SKIN;
            let mut share = 0.0;
            for _ in 0..24 {
                let me = self.placed(from + way * share);
                let reach = length * (1.0 - share) + rounding + SKIN;
                let Some(Closest { distance, normal, on_b, .. }) =
                    closest(&me, other, other.position - me.position, reach)
                else {
                    return;
                };
                let gap = distance - rounding;
                let approach = way.dot(normal);
                if approach <= 1e-6 * length {
                    return;
                }
                if gap <= SKIN * 0.1 {
                    if best.as_ref().is_none_or(|b| share < b.share) {
                        let point = on_b - normal * other.radius;
                        best = Some(Hit { share, normal: -normal, point, body });
                    }
                    return;
                }
                share += gap / approach;
                if share >= 1.0 {
                    return;
                }
            }
        });
        best
    }

    /// Moves out of whatever has been put in its place.
    fn leave_overlaps(&self, mut at: Vec3) -> Vec3 {
        for _ in 0..4 {
            let mut deepest = (0.0, Vec3::ZERO);
            self.for_each_near(at, Vec3::ZERO, |_, other, _| {
                let rounding = self.settings.radius + other.radius;
                let me = self.placed(at);
                if let Some(c) = closest(&me, other, other.position - at, rounding) {
                    let depth = rounding - c.distance;
                    if depth > deepest.0 {
                        deepest = (depth, -c.normal);
                    }
                }
            });
            if deepest.0 < 1e-4 {
                break;
            }
            at += deepest.1 * (deepest.0 + SKIN * 0.5);
        }
        at
    }
}
