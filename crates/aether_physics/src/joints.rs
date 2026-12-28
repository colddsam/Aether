//! Joints between two bodies.

use glam::{Mat3, Quat, Vec3};

use crate::bodies::Bodies;

#[derive(Clone, Copy, Debug)]
pub enum Hold {
    Fixed {
        /// Rotation of the second body as seen from the first.
        rest: Quat,
    },
    Revolute {
        /// The hinge in the space of each body.
        axes: [Vec3; 2],
        /// Directions across the hinge that are the same at the start.
        zeros: [Vec3; 2],
        /// In radians.
        limits: Option<[f32; 2]>,
    },
    Spherical,
    Distance {
        length: f32,
        rope: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct JointState {
    pub bodies: [usize; 2],
    pub anchors: [Vec3; 2],
    pub hold: Hold,
    pub compliance: f32,
    pub damping: f32,
}

impl JointState {
    fn is_active(&self, bodies: &Bodies) -> bool {
        self.bodies.iter().any(|&i| bodies.is_active(i))
    }

    fn arms(&self, bodies: &Bodies) -> [Vec3; 2] {
        [0, 1].map(|k| bodies.rotation[self.bodies[k]] * self.anchors[k])
    }

    pub fn solve(&self, bodies: &mut Bodies, h: f32) {
        if !self.is_active(bodies) {
            return;
        }
        let give = self.compliance / (h * h);
        let [a, b] = self.bodies;
        match self.hold {
            Hold::Fixed { rest } => {
                let wanted = bodies.rotation[a] * rest;
                let error = bodies.rotation[b] * wanted.inverse();
                let error = if error.w < 0.0 { -error } else { error };
                self.turn_back(bodies, error.to_scaled_axis(), give);
            }
            Hold::Revolute { axes, zeros, limits } => {
                let [x, y] = [bodies.rotation[a] * axes[0], bodies.rotation[b] * axes[1]];
                self.turn_back(bodies, x.cross(y), give);
                if let Some([least, most]) = limits {
                    let axis = bodies.rotation[a] * axes[0];
                    let zero = bodies.rotation[a] * zeros[0];
                    let now = bodies.rotation[b] * zeros[1];
                    let angle = zero.cross(now).dot(axis).atan2(zero.dot(now));
                    let beyond = angle - angle.clamp(least, most);
                    self.turn_back(bodies, axis * beyond, give);
                }
            }
            Hold::Spherical | Hold::Distance { .. } => {}
        }

        let arms = self.arms(bodies);
        let old_arms = [0, 1].map(|k| bodies.old_rotation[self.bodies[k]] * self.anchors[k]);
        let gap = bodies.position[b] + arms[1] - bodies.position[a] - arms[0];
        if let Hold::Distance { length, rope } = self.hold {
            let distance = gap.length();
            let error = distance - length;
            if (rope && error <= 0.0) || distance < 1e-9 {
                return;
            }
            // Pulls along the direction from before the step. That is what keeps the energy of a
            // pendulum (as in the SHAKE algorithm); along the new one it would swing out.
            let now = gap / distance;
            let old = bodies.old_position[b] + old_arms[1] - bodies.old_position[a] - old_arms[0];
            let old = old.try_normalize().filter(|old| old.dot(now) > 0.5).unwrap_or(now);
            let w = (bodies.yielding(a, old_arms[0], old) + bodies.yielding(b, old_arms[1], old))
                * old.dot(now)
                + give;
            if w > 0.0 {
                let push = old * (error / w);
                bodies.shift(a, old_arms[0], push);
                bodies.shift(b, old_arms[1], -push);
            }
            return;
        }
        // All three directions at once, which keeps chains of joints stiff.
        let k = resistance(bodies, a, old_arms[0]) + resistance(bodies, b, old_arms[1]);
        let k = k + Mat3::from_diagonal(Vec3::splat(give));
        if k.determinant() > 0.0 {
            let push = k.inverse() * gap;
            bodies.shift(a, old_arms[0], push);
            bodies.shift(b, old_arms[1], -push);
        }
    }

    /// Turns the second body back by `error`, relative to the first.
    fn turn_back(&self, bodies: &mut Bodies, error: Vec3, give: f32) {
        let angle = error.length();
        if angle < 1e-9 {
            return;
        }
        let axis = error / angle;
        let [a, b] = self.bodies;
        let w = axis.dot(bodies.turn_from(a, axis)) + axis.dot(bodies.turn_from(b, axis)) + give;
        if w <= 0.0 {
            return;
        }
        let impulse = axis * (angle / w);
        let turns = [bodies.turn_from(a, impulse), bodies.turn_from(b, impulse)];
        bodies.turn(a, turns[0]);
        bodies.turn(b, -turns[1]);
    }

    /// Slows the movement that the joint allows.
    pub fn damp(&self, bodies: &mut Bodies, h: f32) {
        if self.damping == 0.0 || !self.is_active(bodies) {
            return;
        }
        let share = (self.damping * h).min(1.0);
        let [a, b] = self.bodies;
        if let Hold::Distance { .. } = self.hold {
            let arms = self.arms(bodies);
            let gap = bodies.position[b] + arms[1] - bodies.position[a] - arms[0];
            let along = gap.normalize_or_zero();
            let speed =
                (bodies.velocity_at(b, arms[1]) - bodies.velocity_at(a, arms[0])).dot(along);
            let w = bodies.yielding(a, arms[0], along) + bodies.yielding(b, arms[1], along);
            if w > 0.0 {
                let impulse = along * (speed * share / w);
                bodies.hit(a, arms[0], impulse);
                bodies.hit(b, arms[1], -impulse);
            }
            return;
        }
        let spin = bodies.spin[b] - bodies.spin[a];
        let speed = spin.length();
        if speed < 1e-9 {
            return;
        }
        let axis = spin / speed;
        let w = axis.dot(bodies.turn_from(a, axis)) + axis.dot(bodies.turn_from(b, axis));
        if w > 0.0 {
            let impulse = axis * (speed * share / w);
            let turns = [bodies.turn_from(a, impulse), bodies.turn_from(b, impulse)];
            bodies.spin[a] += turns[0];
            bodies.spin[b] -= turns[1];
        }
    }
}

/// How a point at `arm` moves when it is pushed, for every direction.
fn resistance(bodies: &Bodies, i: usize, arm: Vec3) -> Mat3 {
    if bodies.inverse_mass[i] == 0.0 {
        return Mat3::ZERO;
    }
    let column = |axis: Vec3| {
        axis * bodies.inverse_mass[i] + bodies.turn_from(i, arm.cross(axis)).cross(arm)
    };
    Mat3::from_cols(column(Vec3::X), column(Vec3::Y), column(Vec3::Z))
}
