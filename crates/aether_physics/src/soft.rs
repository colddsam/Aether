//! Cloth and jelly: points that keep their distances, folds and volume.

use aether_core::{Aabb, EntityId, Pins, SoftBody};
use glam::{Affine3A, IVec3, Vec3};

use crate::bodies::{Bodies, Motion};
use crate::world::{PhysicsWorld, TICK};

/// Contacts with bodies that a point has at most on average.
const CONTACTS_PER_POINT: usize = 4;
/// Pairs of points of the same mesh that may touch, for each point.
const PAIRS_PER_POINT: usize = 12;
/// Farthest that a point outruns its speed when it is pushed out of something.
const PUSH_OUT_SPEED: f32 = 5.0;

/// Two points that keep a distance.
#[derive(Clone, Copy, Debug)]
struct Link {
    points: [u32; 2],
    rest: f32,
}

#[derive(Clone, Copy, Debug)]
struct SoftContact {
    point: u32,
    body: u32,
    /// Point of the surface and its normal in the body's frame.
    at: Vec3,
    normal: Vec3,
    friction: f32,
}

#[derive(Default)]
pub struct Soft {
    /// Always there, except while the world works on it.
    pub entity: Option<EntityId>,
    pub settings: SoftBody,
    /// In the world.
    pub points: Vec<Vec3>,
    /// At the start of the tick.
    pub last: Vec<Vec3>,
    old: Vec<Vec3>,
    /// In the undeformed mesh.
    rest: Vec<Vec3>,
    velocity: Vec<Vec3>,
    inverse_mass: Vec<f32>,
    edges: Vec<Link>,
    folds: Vec<Link>,
    triangles: Vec<[u32; 3]>,
    gradient: Vec<Vec3>,
    /// For closed meshes.
    rest_volume: Option<f32>,
    /// Points that stay with the entity, and their places in its space.
    pins: Vec<(u32, Vec3)>,
    pub transform: Affine3A,
    contacts: Vec<SoftContact>,
    /// Distance that points of the mesh keep from each other.
    apart: f32,
    pairs: Vec<Link>,
    starts: Vec<u32>,
    entries: Vec<u32>,
    /// For each vertex of the visible mesh, which point it follows.
    pub point_of: Vec<u32>,
    /// Points in the entity's space, for display.
    pub shown: Vec<Vec3>,
}

/// A soft body in the entity's space.
pub struct SoftMesh {
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    pub point_of: Vec<u32>,
}

impl Soft {
    pub fn new(entity: EntityId, settings: SoftBody, mesh: SoftMesh, transform: Affine3A) -> Self {
        let count = mesh.points.len();
        let points: Vec<Vec3> =
            mesh.points.iter().map(|&p| transform.transform_point3(p)).collect();

        // Sides of triangles, with the corner across from each.
        let mut sides: Vec<([u32; 2], u32)> = Vec::with_capacity(mesh.triangles.len() * 3);
        for &[a, b, c] in &mesh.triangles {
            for (p, q, r) in [(a, b, c), (b, c, a), (c, a, b)] {
                sides.push(([p.min(q), p.max(q)], r));
            }
        }
        sides.sort_unstable();
        let link = |points_of: [u32; 2]| {
            let [a, b] = points_of.map(|i| points[i as usize]);
            Link { points: points_of, rest: a.distance(b) }
        };
        let (mut edges, mut folds, mut closed) = (Vec::new(), Vec::new(), !sides.is_empty());
        for side in sides.chunk_by(|a, b| a.0 == b.0) {
            edges.push(link(side[0].0));
            closed &= side.len() == 2;
            if let &[(_, r), (_, s)] = side
                && r != s
            {
                folds.push(link([r, s]));
            }
        }
        let mean = edges.iter().map(|e| e.rest).sum::<f32>() / edges.len().max(1) as f32;

        // Each point carries a third of the triangles around it.
        let mut area = vec![0.0f32; count];
        for t in &mesh.triangles {
            let [a, b, c] = t.map(|i| points[i as usize]);
            t.iter().for_each(|&i| area[i as usize] += (b - a).cross(c - a).length() / 6.0);
        }
        let total: f32 = area.iter().sum();
        let least = total / count.max(1) as f32 * 0.1;
        let area: Vec<f32> = area.into_iter().map(|a| a.max(least)).collect();
        let total: f32 = area.iter().sum();
        let mut inverse_mass: Vec<f32> =
            area.iter().map(|a| total / (a * settings.mass).max(1e-12)).collect();

        let pins: Vec<(u32, Vec3)> = pinned(&mesh.points, transform, settings.pins)
            .into_iter()
            .map(|i| (i, mesh.points[i as usize]))
            .collect();
        for &(i, _) in &pins {
            inverse_mass[i as usize] = 0.0;
        }
        let mut out = Self {
            entity: Some(entity),
            settings,
            last: points.clone(),
            old: points.clone(),
            rest: points.clone(),
            velocity: vec![Vec3::ZERO; count],
            inverse_mass,
            edges,
            folds,
            gradient: vec![Vec3::ZERO; count],
            triangles: mesh.triangles,
            rest_volume: None,
            pins,
            transform,
            contacts: Vec::with_capacity(count * CONTACTS_PER_POINT),
            // Points farther apart than this could slip between each other.
            apart: settings.thickness.max(mean * 0.5),
            pairs: Vec::with_capacity(count * PAIRS_PER_POINT),
            starts: vec![0; (count * 2).next_power_of_two().max(16) + 1],
            entries: vec![0; count],
            point_of: mesh.point_of,
            shown: mesh.points,
            points,
        };
        let volume = out.volume();
        if closed && volume.abs() > 1e-9 {
            out.rest_volume = Some(volume);
        }
        out
    }

    /// Moves the place where the pins are. Without pins, the whole body goes along.
    pub fn set_transform(&mut self, transform: Affine3A) {
        if self.pins.is_empty() {
            let way = transform * self.transform.inverse();
            for list in [&mut self.points, &mut self.last, &mut self.old] {
                list.iter_mut().for_each(|p| *p = way.transform_point3(*p));
            }
        }
        self.transform = transform;
    }

    pub fn volume(&self) -> f32 {
        let origin = self.points.first().copied().unwrap_or_default();
        let six = self.triangles.iter().map(|t| {
            let [a, b, c] = t.map(|i| self.points[i as usize] - origin);
            a.dot(b.cross(c))
        });
        six.sum::<f32>() / 6.0
    }

    /// Writes the points between the last two ticks into [`Self::shown`].
    pub fn show(&mut self, share: f32) {
        let back = self.transform.inverse();
        for ((shown, last), now) in self.shown.iter_mut().zip(&self.last).zip(&self.points) {
            *shown = back.transform_point3(last.lerp(*now, share));
        }
    }

    /// Finds what the points may touch in this tick.
    pub fn find_contacts(&mut self, world: &mut PhysicsWorld) {
        self.last.copy_from_slice(&self.points);
        self.contacts.clear();
        for &(i, place) in &self.pins {
            let to = self.transform.transform_point3(place);
            self.velocity[i as usize] = (to - self.points[i as usize]) / TICK;
        }
        let fastest = self.velocity.iter().map(|v| v.length_squared()).fold(0.0, f32::max).sqrt();
        if self.settings.collide_with_self {
            self.find_pairs(fastest);
        }

        let thickness = self.settings.thickness;
        let around = thickness + 0.02 + fastest * TICK;
        let mut area = Aabb::from_points(self.points.iter().copied());
        (area.min, area.max) = (area.min - around, area.max + around);
        let mut woken = [None; 8];
        for i in world.colliders_near(area) {
            let c = &world.colliders[i];
            let body = c.body as usize;
            let (position, rotation) = world.placed(i);
            let (back, body_back) = (rotation.transpose(), world.bodies.matrix(body).transpose());
            let speed = world.bodies.velocity[body].length()
                + world.bodies.spin[body].length() * world.bodies.extent[body];
            let friction = (self.settings.friction + world.bodies.surface[body].friction) * 0.5;
            let bounds = &c.local_bounds;
            for (k, &p) in self.points.iter().enumerate() {
                if self.contacts.len() == self.contacts.capacity() {
                    break;
                }
                if self.inverse_mass[k] == 0.0 {
                    continue;
                }
                let local = back * (p - position);
                let reach = thickness + 0.02 + (speed + self.velocity[k].length()) * TICK;
                if local.cmplt(bounds.min - reach).any() || local.cmpgt(bounds.max + reach).any() {
                    continue;
                }
                let Some((height, normal)) = c.shape.project(local, reach) else { continue };
                let normal = rotation * normal;
                self.contacts.push(SoftContact {
                    point: k as u32,
                    body: c.body,
                    at: body_back * (p - normal * height - world.bodies.position[body]),
                    normal: body_back * normal,
                    friction,
                });
                let hits = height < thickness && self.velocity[k].dot(normal) < -0.5;
                if hits
                    && world.bodies.asleep[body]
                    && !woken.contains(&Some(body))
                    && let Some(free) = woken.iter_mut().find(|w| w.is_none())
                {
                    *free = Some(body);
                }
            }
        }
        woken.into_iter().flatten().for_each(|body| world.bodies.wake(body));
    }

    /// Lists points that are close to each other but not neighbours.
    fn find_pairs(&mut self, fastest: f32) {
        self.pairs.clear();
        let reach = self.apart + (fastest * TICK).min(self.apart);
        let cell = |p: Vec3| (p / reach).floor().as_ivec3();
        let buckets = self.starts.len() - 1;
        let bucket = |c: IVec3| {
            let h = (c.x as u32).wrapping_mul(0x9e37_79b1)
                ^ (c.y as u32).wrapping_mul(0x85eb_ca77)
                ^ (c.z as u32).wrapping_mul(0xc2b2_ae3d);
            (h ^ (h >> 15)) as usize & (buckets - 1)
        };
        self.starts.fill(0);
        for &p in &self.points {
            self.starts[bucket(cell(p))] += 1;
        }
        let mut sum = 0;
        for start in &mut self.starts {
            sum += *start;
            *start = sum;
        }
        for (i, &p) in self.points.iter().enumerate() {
            let start = &mut self.starts[bucket(cell(p))];
            *start -= 1;
            self.entries[*start as usize] = i as u32;
        }
        for (i, &p) in self.points.iter().enumerate() {
            let middle = cell(p);
            for n in 0..27 {
                let near = middle + IVec3::new(n % 3 - 1, n / 3 % 3 - 1, n / 9 - 1);
                let b = bucket(near);
                for k in self.starts[b]..self.starts[b + 1] {
                    let j = self.entries[k as usize] as usize;
                    // Two cells can share a bucket.
                    if j <= i || cell(self.points[j]) != near {
                        continue;
                    }
                    if p.distance_squared(self.points[j]) > reach * reach {
                        continue;
                    }
                    // Points that belong close together stay that close.
                    let rest = self.rest[i].distance(self.rest[j]).min(self.apart);
                    if self.pairs.len() < self.pairs.capacity() {
                        self.pairs.push(Link { points: [i as u32, j as u32], rest });
                    }
                }
            }
        }
    }

    pub fn integrate(&mut self, gravity: Vec3, h: f32) {
        self.old.copy_from_slice(&self.points);
        let kept = 1.0 / (1.0 + self.settings.damping * h);
        for i in 0..self.points.len() {
            if self.inverse_mass[i] > 0.0 {
                self.velocity[i] = (self.velocity[i] + gravity * h) * kept;
            }
            self.points[i] += self.velocity[i] * h;
        }
    }

    pub fn solve(&mut self, bodies: &mut Bodies, h: f32) {
        let Self { points, inverse_mass, edges, folds, pairs, settings, .. } = self;
        let pull = |points: &mut [Vec3], link: &Link, give: f32, only_apart: bool| {
            let [a, b] = link.points.map(|i| i as usize);
            let w = inverse_mass[a] + inverse_mass[b];
            let gap = points[b] - points[a];
            let distance = gap.length();
            let error = distance - link.rest;
            if w == 0.0 || distance < 1e-9 || (only_apart && error >= 0.0) {
                return;
            }
            let push = gap * (error / (distance * (w + give)));
            points[a] += push * inverse_mass[a];
            points[b] -= push * inverse_mass[b];
        };
        let give = |compliance: f32| compliance / (h * h);
        // Always in the same order: turning it around from step to step adds energy.
        edges.iter().for_each(|e| pull(points, e, give(settings.stretch), false));
        folds.iter().for_each(|f| pull(points, f, give(settings.bend), false));
        pairs.iter().for_each(|p| pull(points, p, 0.0, true));
        self.keep_volume();
        self.solve_contacts(bodies, h);
    }

    fn keep_volume(&mut self) {
        let Some(rest) = self.rest_volume.filter(|_| self.settings.pressure > 0.0) else { return };
        let origin = self.points[0];
        self.gradient.fill(Vec3::ZERO);
        let mut volume = 0.0;
        for t in &self.triangles {
            let [a, b, c] = t.map(|i| self.points[i as usize] - origin);
            volume += a.dot(b.cross(c)) / 6.0;
            for (i, g) in t.iter().zip([b.cross(c), c.cross(a), a.cross(b)]) {
                self.gradient[*i as usize] += g / 6.0;
            }
        }
        let w: f32 =
            self.gradient.iter().zip(&self.inverse_mass).map(|(g, w)| g.length_squared() * w).sum();
        if w > 1e-12 {
            let push = (rest * self.settings.pressure - volume) / w;
            for i in 0..self.points.len() {
                self.points[i] += self.gradient[i] * (push * self.inverse_mass[i]);
            }
        }
    }

    fn solve_contacts(&mut self, bodies: &mut Bodies, h: f32) {
        for c in &self.contacts {
            let (i, body) = (c.point as usize, c.body as usize);
            let normal = bodies.rotation[body] * c.normal;
            let surface = bodies.position[body] + bodies.rotation[body] * c.at;
            let height = normal.dot(self.points[i] - surface) - self.settings.thickness;
            if height >= 0.0 {
                continue;
            }
            // Sleeping bodies stand firm; hard hits wake them.
            let firm = bodies.motion[body] != Motion::Dynamic || bodies.asleep[body];
            let arm = self.points[i] - bodies.position[body];
            let yielding = |bodies: &Bodies, d: Vec3| {
                self.inverse_mass[i] + if firm { 0.0 } else { bodies.yielding(body, arm, d) }
            };
            let push = (-height).min(PUSH_OUT_SPEED * h) / yielding(bodies, normal);
            let slip = self.points[i] - self.old[i] - bodies.moved(body, arm);
            let slip = slip.reject_from_normalized(normal);
            let distance = slip.length();
            let mut total = normal * push;
            if distance > 1e-9 {
                let along = slip / distance;
                let grip = (distance / yielding(bodies, along)).min(push * c.friction);
                total -= along * grip;
            }
            self.points[i] += total * self.inverse_mass[i];
            if !firm {
                bodies.shift(body, arm, -total);
            }
        }
    }

    pub fn derive_velocities(&mut self, h: f32) {
        for i in 0..self.points.len() {
            if self.inverse_mass[i] > 0.0 {
                self.velocity[i] = (self.points[i] - self.old[i]) / h;
            }
        }
    }
}

/// Which points stay with the entity.
fn pinned(points: &[Vec3], transform: Affine3A, pins: Pins) -> Vec<u32> {
    if points.is_empty() {
        return Vec::new();
    }
    let extreme = |d: Vec3| points.iter().map(|p| p.dot(d)).fold(f32::MIN, f32::max);
    match pins {
        Pins::None => Vec::new(),
        Pins::Side { direction } => {
            let d = direction.normalize_or(Vec3::Y);
            let (most, least) = (extreme(d), -extreme(-d));
            let near = most - (most - least) * 0.01 - 1e-6;
            (0..points.len() as u32).filter(|&i| points[i as usize].dot(d) >= near).collect()
        }
        Pins::Corners => {
            let bounds = Aabb::from_points(points.iter().copied());
            let scale = Vec3::from(transform.matrix3.x_axis).length() * Vec3::X
                + Vec3::from(transform.matrix3.y_axis).length() * Vec3::Y
                + Vec3::from(transform.matrix3.z_axis).length() * Vec3::Z;
            let size = bounds.half_size() * scale;
            let mut axes = [0, 1, 2];
            axes.sort_by(|&a, &b| size[b].total_cmp(&size[a]));
            let unit = |axis: usize| Vec3::AXES[axis] / bounds.half_size()[axis].max(1e-9);
            let (u, v) = (unit(axes[0]), unit(axes[1]));
            let mut corners: Vec<u32> = [u + v, u - v, v - u, -u - v]
                .into_iter()
                .filter_map(|d| {
                    let best = (0..points.len())
                        .max_by(|&a, &b| points[a].dot(d).total_cmp(&points[b].dot(d)));
                    best.map(|i| i as u32)
                })
                .collect();
            corners.sort_unstable();
            corners.dedup();
            corners
        }
    }
}
