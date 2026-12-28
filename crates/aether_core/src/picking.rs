//! Ray casting against the scene.

use glam::Vec3;

use crate::components::EntityId;
use crate::mesh::{primitive_bounds, primitive_mesh};
use crate::scene::{Aabb, Scene};

#[derive(Clone, Copy, Debug)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

impl Ray {
    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.direction * t
    }

    /// Distance to a plane, if the ray hits it in front of the origin.
    pub fn hit_plane(&self, point: Vec3, normal: Vec3) -> Option<f32> {
        let denominator = self.direction.dot(normal);
        if denominator.abs() < 1e-6 {
            return None;
        }
        let t = (point - self.origin).dot(normal) / denominator;
        (t >= 0.0).then_some(t)
    }

    fn hits_aabb(&self, b: &Aabb) -> bool {
        let inv = self.direction.recip();
        let (a, c) = ((b.min - self.origin) * inv, (b.max - self.origin) * inv);
        // Rust's min/max ignore NaN, which arises for rays lying exactly in a slab plane.
        let mut near = 0.0f32;
        let mut far = f32::INFINITY;
        for i in 0..3 {
            near = near.max(a[i].min(c[i]));
            far = far.min(a[i].max(c[i]));
        }
        near <= far
    }

    /// Moller-Trumbore, hitting both sides.
    fn hit_triangle(&self, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
        let (e1, e2) = (b - a, c - a);
        let p = self.direction.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 {
            return None;
        }
        let s = self.origin - a;
        let u = s.dot(p) / det;
        let q = s.cross(e1);
        let v = self.direction.dot(q) / det;
        let t = e2.dot(q) / det;
        (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t >= 0.0).then_some(t)
    }
}

/// Nearest visible mesh hit by the ray, with its distance in units of `ray.direction`.
pub fn pick(scene: &Scene, ray: &Ray) -> Option<(EntityId, f32)> {
    let mut best: Option<(EntityId, f32)> = None;
    scene.for_each_mesh(|instance| {
        if instance.world.matrix3.determinant().abs() < 1e-12 {
            return;
        }
        // Not renormalizing the direction keeps `t` comparable between entities.
        let inverse = instance.world.inverse();
        let local = Ray {
            origin: inverse.transform_point3(ray.origin),
            direction: inverse.transform_vector3(ray.direction),
        };
        if !local.hits_aabb(&primitive_bounds(instance.primitive)) {
            return;
        }
        let mesh = primitive_mesh(instance.primitive);
        for [a, b, c] in mesh.triangles() {
            if let Some(t) =
                local.hit_triangle(mesh.positions[a], mesh.positions[b], mesh.positions[c])
                && best.is_none_or(|(_, nearest)| t < nearest)
            {
                best = Some((instance.id, t));
            }
        }
    });
    best
}
