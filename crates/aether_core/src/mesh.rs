//! Procedural meshes for the built-in primitives.

use std::f32::consts::{PI, TAU};
use std::sync::LazyLock;

use glam::Vec3;

use crate::components::Primitive;
use crate::scene::Aabb;

/// Indexed triangle list. Triangles wind counter-clockwise seen from outside.
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub indices: Vec<u32>,
}

impl MeshData {
    fn vertex(&mut self, position: Vec3, normal: Vec3) -> u32 {
        self.positions.push(position);
        self.normals.push(normal);
        self.positions.len() as u32 - 1
    }

    pub fn bounds(&self) -> Aabb {
        self.positions
            .iter()
            .fold(Aabb::EMPTY, |a, &p| Aabb { min: a.min.min(p), max: a.max.max(p) })
    }

    pub fn triangles(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        self.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| i as usize))
    }

    /// Sweeps a profile of `(radius, y, normal)` points, listed bottom to top, around Y.
    fn revolve(&mut self, profile: &[(f32, f32, glam::Vec2)], segments: u32) {
        let base = self.positions.len() as u32;
        for &(radius, y, normal) in profile {
            for s in 0..=segments {
                let (sin, cos) = (s as f32 / segments as f32 * TAU).sin_cos();
                self.vertex(
                    Vec3::new(radius * cos, y, radius * sin),
                    Vec3::new(normal.x * cos, normal.y, normal.x * sin).normalize(),
                );
            }
        }
        let ring = segments + 1;
        for (r, pair) in profile.windows(2).enumerate() {
            for s in 0..segments {
                let a = base + r as u32 * ring + s;
                let (b, c, d) = (a + 1, a + ring, a + ring + 1);
                if pair[0].0 > 0.0 {
                    self.indices.extend([a, c, b]);
                }
                if pair[1].0 > 0.0 {
                    self.indices.extend([b, c, d]);
                }
            }
        }
    }

    fn disc(&mut self, radius: f32, y: f32, up: bool, segments: u32) {
        let normal = if up { Vec3::Y } else { Vec3::NEG_Y };
        let center = self.vertex(Vec3::new(0.0, y, 0.0), normal);
        for s in 0..=segments {
            let (sin, cos) = (s as f32 / segments as f32 * TAU).sin_cos();
            self.vertex(Vec3::new(radius * cos, y, radius * sin), normal);
        }
        for s in 1..=segments {
            let (a, b) = (center + s, center + s + 1);
            self.indices.extend(if up { [center, b, a] } else { [center, a, b] });
        }
    }
}

const SEGMENTS: u32 = 48;

/// Quarter-circle profile points of a dome; `t` runs over the polar angle from -PI/2 to PI/2.
fn arc(radius: f32, center_y: f32, from: f32, to: f32, steps: u32) -> Vec<(f32, f32, glam::Vec2)> {
    (0..=steps)
        .map(|i| {
            let angle = from + (to - from) * i as f32 / steps as f32;
            let (sin, cos) = angle.sin_cos();
            // Snap the poles so degenerate triangles can be skipped exactly.
            let cos = if cos < 1e-4 { 0.0 } else { cos };
            (radius * cos, center_y + radius * sin, glam::Vec2::new(cos, sin))
        })
        .collect()
}

fn generate(primitive: Primitive) -> MeshData {
    let mut m = MeshData::default();
    match primitive {
        Primitive::Cube => {
            for axis in 0..3 {
                for sign in [1.0f32, -1.0] {
                    let mut n = Vec3::ZERO;
                    n[axis] = sign;
                    let mut u = Vec3::ZERO;
                    u[(axis + 1) % 3] = 1.0;
                    let v = n.cross(u);
                    let i = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                        .map(|(a, b)| m.vertex((n + u * a + v * b) * 0.5, n));
                    m.indices.extend([i[0], i[1], i[2], i[0], i[2], i[3]]);
                }
            }
        }
        Primitive::Plane => {
            let i = [(-0.5, -0.5), (-0.5, 0.5), (0.5, 0.5), (0.5, -0.5)]
                .map(|(x, z)| m.vertex(Vec3::new(x, 0.0, z), Vec3::Y));
            m.indices.extend([i[0], i[1], i[2], i[0], i[2], i[3]]);
        }
        Primitive::Sphere => m.revolve(&arc(0.5, 0.0, -PI / 2.0, PI / 2.0, 32), 64),
        Primitive::Cylinder => {
            let side = glam::Vec2::X;
            m.revolve(&[(0.5, -0.5, side), (0.5, 0.5, side)], SEGMENTS);
            m.disc(0.5, 0.5, true, SEGMENTS);
            m.disc(0.5, -0.5, false, SEGMENTS);
        }
        Primitive::Cone => {
            let side = glam::Vec2::new(1.0, 0.5);
            m.revolve(&[(0.5, -0.5, side), (0.0, 0.5, side)], SEGMENTS);
            m.disc(0.5, -0.5, false, SEGMENTS);
        }
        Primitive::Capsule => {
            let mut profile = arc(0.25, -0.25, -PI / 2.0, 0.0, 12);
            profile.extend(arc(0.25, 0.25, 0.0, PI / 2.0, 12));
            m.revolve(&profile, SEGMENTS);
        }
        Primitive::Torus => {
            let (major, minor) = (0.375, 0.125);
            let profile: Vec<_> = (0..=24)
                .map(|i| {
                    let (sin, cos) = (i as f32 / 24.0 * TAU).sin_cos();
                    (major + minor * cos, minor * sin, glam::Vec2::new(cos, sin))
                })
                .collect();
            m.revolve(&profile, SEGMENTS);
        }
    }
    m
}

static MESHES: LazyLock<[MeshData; Primitive::ALL.len()]> =
    LazyLock::new(|| Primitive::ALL.map(generate));
static BOUNDS: LazyLock<[Aabb; Primitive::ALL.len()]> =
    LazyLock::new(|| Primitive::ALL.map(|p| primitive_mesh(p).bounds()));

/// Shared mesh data of a primitive; each fits in a unit cube centred on the origin.
pub fn primitive_mesh(primitive: Primitive) -> &'static MeshData {
    &MESHES[primitive.index()]
}

pub fn primitive_bounds(primitive: Primitive) -> Aabb {
    BOUNDS[primitive.index()]
}
