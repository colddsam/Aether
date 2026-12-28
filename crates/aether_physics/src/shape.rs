//! Shapes that collide, and their mass.

use std::sync::Arc;

use aether_core::Aabb;
use glam::{Affine3A, Mat3, Quat, Vec3};

use crate::gjk::{Core, Placed};
use crate::hull::Hull;
use crate::tri_mesh::{TriMesh, ray_hits_box};

#[derive(Clone, Debug)]
pub enum Shape {
    Ball {
        radius: f32,
    },
    /// Along Y. `half` leaves out the round caps.
    Capsule {
        half: f32,
        radius: f32,
    },
    Cuboid {
        half: Vec3,
    },
    Hull(Arc<Hull>),
    Mesh(Arc<TriMesh>),
}

/// A shape and its place in the body.
#[derive(Clone, Debug)]
pub struct Piece {
    pub shape: Shape,
    pub position: Vec3,
    pub rotation: Quat,
}

impl From<Shape> for Piece {
    fn from(shape: Shape) -> Self {
        Self { shape, position: Vec3::ZERO, rotation: Quat::IDENTITY }
    }
}

/// Corners that a face or edge has at most for contacts.
pub const MAX_RING: usize = 16;

/// The part of a shape that faces a direction.
#[derive(Clone, Copy, Debug)]
pub struct Feature {
    pub points: [Vec3; MAX_RING],
    pub count: usize,
    /// Zero unless it is a face.
    pub normal: Vec3,
}

impl Feature {
    fn of(points: &[Vec3], normal: Vec3) -> Self {
        let mut out = Self { points: [Vec3::ZERO; MAX_RING], count: 0, normal };
        for &p in points.iter().take(MAX_RING) {
            out.points[out.count] = p;
            out.count += 1;
        }
        out
    }
}

impl Shape {
    /// The shape for GJK. Triangle meshes have none; their triangles do.
    pub fn core(&self) -> Option<(Core<'_>, f32)> {
        Some(match self {
            Self::Ball { radius } => (Core::Point, *radius),
            Self::Capsule { half, radius } => (Core::Segment(*half), *radius),
            Self::Cuboid { half } => (Core::Cuboid(*half), 0.0),
            Self::Hull(hull) => (Core::Points(&hull.blocks), 0.0),
            Self::Mesh(_) => return None,
        })
    }

    /// The face that looks most towards `d`, in the shape's own space.
    pub fn feature(&self, d: Vec3) -> Feature {
        match self {
            Self::Ball { .. } | Self::Mesh(_) => Feature::of(&[Vec3::ZERO], Vec3::ZERO),
            Self::Capsule { half, .. } => {
                Feature::of(&[Vec3::Y * *half, Vec3::Y * -*half], Vec3::ZERO)
            }
            Self::Cuboid { half } => {
                let size = d.abs();
                let axis =
                    if size.x >= size.y.max(size.z) { 0 } else { 1 + usize::from(size.z > size.y) };
                let mut normal = Vec3::ZERO;
                normal[axis] = 1.0f32.copysign(d[axis]);
                let (u, v) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
                let (u, v) = (u * half[(axis + 1) % 3], v * half[(axis + 2) % 3]);
                let middle = normal * half[axis];
                // Counterclockwise from outside.
                let v = if normal[axis] > 0.0 { v } else { -v };
                let ring = [middle + u + v, middle - u + v, middle - u - v, middle + u - v];
                Feature::of(&ring, normal)
            }
            Self::Hull(hull) => {
                let mut best = (f32::MIN, None);
                for face in &hull.faces {
                    let along = face.normal.dot(d);
                    if along > best.0 {
                        best = (along, Some(face));
                    }
                }
                let mut out = Feature::of(&[], Vec3::ZERO);
                if let Some(face) = best.1 {
                    out.normal = face.normal;
                    let corners = hull.corners(face);
                    // Leaves corners out evenly if there are too many.
                    let total = corners.len();
                    let keep = total.min(MAX_RING);
                    for (i, p) in corners.enumerate() {
                        if i * keep / total >= out.count && out.count < keep {
                            out.points[out.count] = p;
                            out.count += 1;
                        }
                    }
                }
                out
            }
        }
    }

    pub fn bounds(&self) -> Aabb {
        let around = |half: Vec3| Aabb { min: -half, max: half };
        match self {
            Self::Ball { radius } => around(Vec3::splat(*radius)),
            Self::Capsule { half, radius } => around(Vec3::splat(*radius) + Vec3::Y * *half),
            Self::Cuboid { half } => around(*half),
            Self::Hull(hull) => hull.bounds(),
            Self::Mesh(mesh) => mesh.bounds(),
        }
    }

    /// The tightest box around the shape at a place in the world. `local` is [`Self::bounds`].
    pub fn placed_bounds(&self, local: &Aabb, position: Vec3, rotation: Mat3) -> Aabb {
        let around = |half: Vec3| Aabb { min: position - half, max: position + half };
        match self {
            Self::Ball { radius } => around(Vec3::splat(*radius)),
            Self::Capsule { half, radius } => {
                around((rotation.y_axis * *half).abs() + Vec3::splat(*radius))
            }
            Self::Hull(hull) => {
                Aabb::from_points(hull.points.iter().map(|&p| position + rotation * p))
            }
            Self::Cuboid { .. } | Self::Mesh(_) => placed_bounds(local, position, rotation),
        }
    }

    /// Distance and normal of the first hit of a ray in the shape's own space. Rays that start
    /// inside a solid hit it at once.
    pub fn ray(&self, origin: Vec3, direction: Vec3, reach: f32) -> Option<(f32, Vec3)> {
        let hit = match self {
            Self::Ball { radius } => ray_ball(origin, direction, *radius),
            Self::Capsule { half, radius } => ray_capsule(origin, direction, *half, *radius),
            Self::Cuboid { half } => {
                let inverse = direction.recip();
                if !ray_hits_box(&self.bounds(), origin, inverse, reach) {
                    return None;
                }
                let planes = Vec3::AXES.into_iter().zip(half.to_array());
                let planes = planes.flat_map(|(n, h)| [(n, h), (-n, h)]);
                ray_planes(origin, direction, planes)
            }
            Self::Hull(hull) => {
                let planes = hull.faces.iter().map(|f| (f.normal, f.offset));
                ray_planes(origin, direction, planes)
            }
            Self::Mesh(mesh) => return mesh.ray(origin, direction, reach),
        };
        hit.filter(|(distance, _)| *distance <= reach)
    }

    /// Height of a point above the surface, and the direction away from it. `None` if it is
    /// more than `reach` away.
    pub fn project(&self, point: Vec3, reach: f32) -> Option<(f32, Vec3)> {
        let from = |center: Vec3, radius: f32| {
            let away = point - center;
            let distance = away.length();
            (distance - radius, if distance > 1e-9 { away / distance } else { Vec3::Y })
        };
        let found = match self {
            Self::Ball { radius } => from(Vec3::ZERO, *radius),
            Self::Capsule { half, radius } => from(Vec3::Y * point.y.clamp(-*half, *half), *radius),
            Self::Cuboid { half } => {
                let outside = (point.abs() - *half).max(Vec3::ZERO);
                let distance = outside.length();
                if distance > 1e-9 {
                    (distance, (outside * point.signum()) / distance)
                } else {
                    let inside = point.abs() - *half;
                    let axis = if inside.x >= inside.y.max(inside.z) {
                        0
                    } else {
                        1 + usize::from(inside.z > inside.y)
                    };
                    (inside[axis], Vec3::AXES[axis] * point[axis].signum())
                }
            }
            Self::Hull(hull) => hull.height(point),
            Self::Mesh(mesh) => return mesh.project(point, reach),
        };
        (found.0 <= reach).then_some(found)
    }
}

fn ray_ball(origin: Vec3, direction: Vec3, radius: f32) -> Option<(f32, Vec3)> {
    let b = origin.dot(direction);
    let c = origin.length_squared() - radius * radius;
    if c <= 0.0 {
        return Some((0.0, -direction));
    }
    let discriminant = b * b - c;
    let distance = -b - discriminant.max(0.0).sqrt();
    (discriminant >= 0.0 && distance >= 0.0)
        .then(|| (distance, (origin + direction * distance) / radius))
}

fn ray_capsule(origin: Vec3, direction: Vec3, half: f32, radius: f32) -> Option<(f32, Vec3)> {
    let caps = [half, -half].map(|y| ray_ball(origin - Vec3::Y * y, direction, radius));
    let mut best = caps.into_iter().flatten().min_by(|a, b| a.0.total_cmp(&b.0));
    // The side, as an endless cylinder that is cut off at the caps.
    let (o, d) = (origin.with_y(0.0), direction.with_y(0.0));
    let (a, b, c) = (d.length_squared(), o.dot(d), o.length_squared() - radius * radius);
    if c <= 0.0 && origin.y.abs() <= half {
        return Some((0.0, -direction));
    }
    let discriminant = b * b - a * c;
    if a > 1e-12 && discriminant >= 0.0 {
        let distance = (-b - discriminant.sqrt()) / a;
        let hit = origin + direction * distance;
        if distance >= 0.0 && hit.y.abs() <= half && best.is_none_or(|b| distance < b.0) {
            best = Some((distance, hit.with_y(0.0) / radius));
        }
    }
    best
}

fn ray_planes(
    origin: Vec3,
    direction: Vec3,
    planes: impl Iterator<Item = (Vec3, f32)>,
) -> Option<(f32, Vec3)> {
    let (mut enter, mut leave) = ((0.0, -direction), f32::MAX);
    for (normal, offset) in planes {
        let height = normal.dot(origin) - offset;
        let speed = normal.dot(direction);
        if speed.abs() < 1e-12 {
            if height > 0.0 {
                return None;
            }
        } else if speed < 0.0 {
            if height > 0.0 && -height / speed > enter.0 {
                enter = (-height / speed, normal);
            }
        } else {
            leave = leave.min(-height / speed);
        }
    }
    (enter.0 <= leave).then_some(enter)
}

/// Volume, centre and resistance to turning of a solid with density 1.
#[derive(Clone, Copy, Debug)]
pub struct MassProperties {
    pub mass: f32,
    pub center: Vec3,
    /// Around the centre.
    pub inertia: Mat3,
}

fn diagonal(v: Vec3) -> Mat3 {
    Mat3::from_diagonal(v)
}

/// Inertia of a point mass, which moves an inertia away from its centre.
fn moved(mass: f32, by: Vec3) -> Mat3 {
    let outer = Mat3::from_cols(by * by.x, by * by.y, by * by.z);
    (diagonal(Vec3::splat(by.length_squared())) - outer) * mass
}

impl MassProperties {
    fn of_shape(shape: &Shape) -> Self {
        let pi = std::f32::consts::PI;
        match shape {
            Shape::Ball { radius } => {
                let mass = 4.0 / 3.0 * pi * radius.powi(3);
                let inertia = diagonal(Vec3::splat(0.4 * mass * radius * radius));
                Self { mass, center: Vec3::ZERO, inertia }
            }
            Shape::Capsule { half, radius } => {
                let r2 = radius * radius;
                let (cylinder, ball) = (pi * r2 * half * 2.0, 4.0 / 3.0 * pi * r2 * radius);
                let along = 0.5 * cylinder * r2 + 0.4 * ball * r2;
                let across = cylinder * (r2 / 4.0 + half * half / 3.0)
                    + ball * (0.4 * r2 + half * half + 0.75 * half * radius);
                let inertia = diagonal(Vec3::new(across, along, across));
                Self { mass: cylinder + ball, center: Vec3::ZERO, inertia }
            }
            Shape::Cuboid { half } => {
                let mass = 8.0 * half.x * half.y * half.z;
                let s = *half * *half;
                let inertia = Vec3::new(s.y + s.z, s.x + s.z, s.x + s.y) * (mass / 3.0);
                Self { mass, center: Vec3::ZERO, inertia: diagonal(inertia) }
            }
            Shape::Hull(hull) => Self::of_hull(hull),
            Shape::Mesh(_) => Self { mass: 0.0, center: Vec3::ZERO, inertia: Mat3::ZERO },
        }
    }

    fn of_hull(hull: &Hull) -> Self {
        // Sums over the tetrahedra between a corner and each triangle of the surface.
        let origin = hull.points.first().copied().unwrap_or_default();
        let (mut volume, mut first, mut second) = (0.0, Vec3::ZERO, Mat3::ZERO);
        for [a, b, c] in hull.triangles() {
            let (a, b, c) = (a - origin, b - origin, c - origin);
            let v = a.dot(b.cross(c)) / 6.0;
            volume += v;
            first += (a + b + c) * (v / 4.0);
            let sum = a + b + c;
            let outer = |p: Vec3| Mat3::from_cols(p * p.x, p * p.y, p * p.z);
            second += (outer(a) + outer(b) + outer(c) + outer(sum)) * (v / 20.0);
        }
        let center = first / volume.max(1e-12);
        let spread = second
            - Mat3::from_cols(center * center.x, center * center.y, center * center.z) * volume;
        let trace = spread.x_axis.x + spread.y_axis.y + spread.z_axis.z;
        let inertia = diagonal(Vec3::splat(trace)) - spread;
        Self { mass: volume, center: center + origin, inertia }
    }

    /// Of several pieces, which should not overlap.
    pub fn of(pieces: &[Piece]) -> Self {
        let parts = || {
            pieces.iter().map(|p| {
                let own = Self::of_shape(&p.shape);
                let turn = Mat3::from_quat(p.rotation);
                Self {
                    mass: own.mass,
                    center: p.position + turn * own.center,
                    inertia: turn * own.inertia * turn.transpose(),
                }
            })
        };
        let mass: f32 = parts().map(|p| p.mass).sum();
        let center = parts().map(|p| p.center * p.mass).sum::<Vec3>() / mass.max(1e-12);
        let inertia = parts()
            .map(|p| p.inertia + moved(p.mass, p.center - center))
            .fold(Mat3::ZERO, |a, b| a + b);
        Self { mass, center, inertia }
    }

    /// Axes around which the solid turns without wobbling, and the inertia around each.
    pub fn principal(&self) -> (Quat, Vec3) {
        // Jacobi's method: turns the largest value beside the diagonal away.
        let mut m = self.inertia;
        let mut axes = Mat3::IDENTITY;
        for _ in 0..24 {
            let (p, q) = [(0, 1), (0, 2), (1, 2)]
                .into_iter()
                .max_by(|a, b| m.col(a.0)[a.1].abs().total_cmp(&m.col(b.0)[b.1].abs()))
                .unwrap_or((0, 1));
            let beside = m.col(p)[q];
            if beside.abs() <= 1e-7 * (m.col(0).x + m.col(1).y + m.col(2).z).abs() {
                break;
            }
            let theta = (m.col(q)[q] - m.col(p)[p]) / (2.0 * beside);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let c = 1.0 / (t * t + 1.0).sqrt();
            let s = t * c;
            let mut turn = Mat3::IDENTITY;
            turn.col_mut(p)[p] = c;
            turn.col_mut(q)[q] = c;
            turn.col_mut(q)[p] = s;
            turn.col_mut(p)[q] = -s;
            m = turn.transpose() * m * turn;
            axes *= turn;
        }
        let rotation = Quat::from_mat3(&axes).normalize();
        (rotation, Vec3::new(m.col(0).x, m.col(1).y, m.col(2).z))
    }
}

/// World-space bounds of a shape.
pub fn placed_bounds(local: &Aabb, position: Vec3, rotation: Mat3) -> Aabb {
    local.transformed(&Affine3A::from_mat3_translation(rotation, position))
}

/// The shape at its place in the world.
pub fn place(shape: &Shape, position: Vec3, rotation: Mat3) -> Option<Placed<'_>> {
    let (core, radius) = shape.core()?;
    Some(Placed { core, position, rotation, radius })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hull_weighs_the_same_as_a_box() {
        let half = Vec3::new(0.5, 1.0, 0.25);
        let corner = |i: u32| {
            let sign = |b: u32| if i >> b & 1 == 1 { 1.0 } else { -1.0 };
            Vec3::new(sign(0), sign(1), sign(2)) * half
        };
        let points: Vec<Vec3> = (0..8).map(corner).collect();
        let hull = Shape::Hull(Arc::new(Hull::new(&points).unwrap()));
        let turned = Quat::from_scaled_axis(Vec3::new(0.3, -0.8, 1.1));
        let place = |shape| Piece { shape, position: Vec3::new(3.0, 1.0, -2.0), rotation: turned };
        let a = MassProperties::of(&[place(Shape::Cuboid { half })]);
        let b = MassProperties::of(&[place(hull)]);
        assert!((a.mass - 1.0).abs() < 1e-5 && (b.mass - 1.0).abs() < 1e-4);
        assert!(a.center.abs_diff_eq(b.center, 1e-4));
        assert!(a.inertia.abs_diff_eq(b.inertia, 1e-3), "{} {}", a.inertia, b.inertia);
        let (axes, values) = a.principal();
        let turn = Mat3::from_quat(axes);
        let back = turn * diagonal(values) * turn.transpose();
        assert!(back.abs_diff_eq(a.inertia, 1e-4), "{back} {}", a.inertia);
    }

    #[test]
    fn rays_hit_shapes() {
        let cube = Shape::Cuboid { half: Vec3::splat(0.5) };
        let capsule = Shape::Capsule { half: 0.5, radius: 0.25 };
        let ball = Shape::Ball { radius: 0.5 };
        let from = Vec3::new(3.0, 0.1, 0.0);
        for (shape, distance) in [(&cube, 2.5), (&capsule, 2.75), (&ball, 3.0 - 0.24f32.sqrt())] {
            let (found, normal) = shape.ray(from, Vec3::NEG_X, 10.0).unwrap();
            assert!((found - distance).abs() < 1e-4, "{shape:?}: {found}");
            assert!(normal.x > 0.9);
            assert!(shape.ray(from, Vec3::NEG_X, 1.0).is_none());
            assert!(shape.ray(from, Vec3::X, 10.0).is_none());
            assert!(shape.ray(from + Vec3::Z * 2.0, Vec3::NEG_X, 10.0).is_none());
        }
        let (distance, normal) = capsule.ray(Vec3::Y * 3.0, Vec3::NEG_Y, 10.0).unwrap();
        assert!((distance - 2.25).abs() < 1e-4 && normal.y > 0.99);
    }
}
