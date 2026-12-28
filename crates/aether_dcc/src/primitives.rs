//! Procedural base shapes as editable quad meshes with UVs.

use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::mesh::*;

/// Parameters of a base shape. Every shape is centred on the origin with Y up.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "shape", rename_all = "snake_case", deny_unknown_fields)]
pub enum Shape {
    Cube {
        #[serde(default = "one")]
        size: f32,
    },
    /// A flat grid facing up.
    Plane {
        #[serde(default = "one")]
        size: f32,
        /// Quads along each side.
        #[serde(default = "one_u32")]
        divisions: u32,
    },
    /// Sphere of latitude rings, with triangles at the poles.
    UvSphere {
        #[serde(default = "half")]
        radius: f32,
        #[serde(default = "segments")]
        segments: u32,
        #[serde(default = "rings")]
        rings: u32,
    },
    /// Sphere of near-equal triangles.
    IcoSphere {
        #[serde(default = "half")]
        radius: f32,
        #[serde(default = "two_u32")]
        subdivisions: u32,
    },
    Cylinder {
        #[serde(default = "half")]
        radius: f32,
        #[serde(default = "one")]
        height: f32,
        #[serde(default = "segments")]
        segments: u32,
    },
    Cone {
        #[serde(default = "half")]
        radius: f32,
        #[serde(default = "one")]
        height: f32,
        #[serde(default = "segments")]
        segments: u32,
    },
    Torus {
        /// Distance from the centre to the middle of the tube.
        #[serde(default = "torus_major")]
        major_radius: f32,
        #[serde(default = "torus_minor")]
        minor_radius: f32,
        #[serde(default = "torus_segments")]
        major_segments: u32,
        #[serde(default = "rings")]
        minor_segments: u32,
    },
    Capsule {
        #[serde(default = "quarter")]
        radius: f32,
        /// Total height, including both caps.
        #[serde(default = "one")]
        height: f32,
        #[serde(default = "segments")]
        segments: u32,
    },
}

const fn one() -> f32 {
    1.0
}
const fn half() -> f32 {
    0.5
}
const fn quarter() -> f32 {
    0.25
}
const fn one_u32() -> u32 {
    1
}
const fn two_u32() -> u32 {
    2
}
const fn segments() -> u32 {
    32
}
const fn rings() -> u32 {
    16
}
const fn torus_major() -> f32 {
    0.375
}
const fn torus_minor() -> f32 {
    0.125
}
const fn torus_segments() -> u32 {
    48
}

impl Shape {
    pub const CUBE: Self = Self::Cube { size: 1.0 };
    pub const PLANE: Self = Self::Plane { size: 1.0, divisions: 1 };
    pub const UV_SPHERE: Self = Self::UvSphere { radius: 0.5, segments: 32, rings: 16 };
    pub const ICO_SPHERE: Self = Self::IcoSphere { radius: 0.5, subdivisions: 2 };
    pub const CYLINDER: Self = Self::Cylinder { radius: 0.5, height: 1.0, segments: 32 };
    pub const CONE: Self = Self::Cone { radius: 0.5, height: 1.0, segments: 32 };
    pub const TORUS: Self = Self::Torus {
        major_radius: 0.375,
        minor_radius: 0.125,
        major_segments: 48,
        minor_segments: 16,
    };
    pub const CAPSULE: Self = Self::Capsule { radius: 0.25, height: 1.0, segments: 32 };
    pub const ALL: [Self; 8] = [
        Self::CUBE,
        Self::PLANE,
        Self::UV_SPHERE,
        Self::ICO_SPHERE,
        Self::CYLINDER,
        Self::CONE,
        Self::TORUS,
        Self::CAPSULE,
    ];

    pub const fn name(&self) -> &'static str {
        match self {
            Self::Cube { .. } => "Cube",
            Self::Plane { .. } => "Plane",
            Self::UvSphere { .. } => "UV sphere",
            Self::IcoSphere { .. } => "Ico sphere",
            Self::Cylinder { .. } => "Cylinder",
            Self::Cone { .. } => "Cone",
            Self::Torus { .. } => "Torus",
            Self::Capsule { .. } => "Capsule",
        }
    }

    /// Height of the centre above the ground when the shape stands on it.
    pub fn base_height(&self) -> f32 {
        match *self {
            Self::Plane { .. } => 0.0,
            Self::Cube { size } => size * 0.5,
            Self::UvSphere { radius, .. } | Self::IcoSphere { radius, .. } => radius,
            Self::Torus { minor_radius, .. } => minor_radius,
            Self::Cylinder { height, .. }
            | Self::Cone { height, .. }
            | Self::Capsule { height, .. } => height * 0.5,
        }
    }

    fn validate(&self) -> Result<(), &'static str> {
        let size = |v: f32| (1e-4..=1e4).contains(&v);
        let count = |v: u32, min: u32| (min..=2048).contains(&v);
        let ok = match *self {
            Self::Cube { size: s } => size(s),
            Self::Plane { size: s, divisions } => size(s) && count(divisions, 1),
            Self::UvSphere { radius, segments, rings } => {
                size(radius) && count(segments, 3) && count(rings, 2)
            }
            Self::IcoSphere { radius, subdivisions } => size(radius) && subdivisions <= 8,
            Self::Cylinder { radius, height, segments }
            | Self::Cone { radius, height, segments } => {
                size(radius) && size(height) && count(segments, 3)
            }
            Self::Torus { major_radius, minor_radius, major_segments, minor_segments } => {
                size(major_radius)
                    && size(minor_radius)
                    && minor_radius < major_radius
                    && count(major_segments, 3)
                    && count(minor_segments, 3)
            }
            Self::Capsule { radius, height, segments } => {
                size(radius) && size(height) && height > 2.0 * radius && count(segments, 4)
            }
        };
        let corners = match *self {
            Self::Plane { divisions, .. } => divisions * divisions,
            Self::UvSphere { segments, rings, .. } => segments * rings,
            Self::Torus { major_segments, minor_segments, .. } => major_segments * minor_segments,
            _ => 0,
        };
        if !ok {
            return Err("shape sizes must be between 0.0001 and 10000, segment counts between 3 \
                        and 2048 (ico sphere subdivisions at most 8), a torus tube thinner than \
                        its ring and a capsule taller than it is wide");
        }
        if corners > 2_000_000 {
            return Err("the shape would have more than 2 million faces");
        }
        Ok(())
    }

    pub fn build(&self) -> Result<BMesh, &'static str> {
        self.validate()?;
        let mut b = Builder::default();
        let built = match *self {
            Self::Cube { size } => b.cube(size * 0.5),
            Self::Plane { size, divisions } => b.plane(size, divisions),
            Self::UvSphere { radius, segments, rings } => {
                let profile = arc(radius, 0.0, -PI / 2.0, PI / 2.0, rings);
                b.revolve(&profile, segments, true)
            }
            Self::IcoSphere { radius, subdivisions } => b.ico_sphere(radius, subdivisions),
            Self::Cylinder { radius, height, segments } => {
                b.revolve(&[(radius, -height * 0.5), (radius, height * 0.5)], segments, true)
            }
            Self::Cone { radius, height, segments } => {
                b.revolve(&[(radius, -height * 0.5), (0.0, height * 0.5)], segments, true)
            }
            Self::Torus { major_radius, minor_radius, major_segments, minor_segments } => {
                b.torus(major_radius, minor_radius, major_segments, minor_segments)
            }
            Self::Capsule { radius, height, segments } => {
                let (center, steps) = (height * 0.5 - radius, segments / 4);
                let mut profile = arc(radius, -center, -PI / 2.0, 0.0, steps);
                profile.extend(arc(radius, center, 0.0, PI / 2.0, steps));
                b.revolve(&profile, segments, true)
            }
        };
        built.map_err(|_| "the shape is degenerate")?;
        let mesh = &mut b.mesh;
        if !matches!(self, Self::Cube { .. } | Self::Plane { .. }) {
            // Caps are the only n-gons; everything else on these shapes is curved.
            let caps = match self {
                Self::Cylinder { segments, .. } | Self::Cone { segments, .. } => {
                    Some(*segments as usize)
                }
                _ => None,
            };
            let faces: Vec<FaceId> = mesh.faces.keys().collect();
            for f in faces {
                let flat_cap =
                    Some(mesh.faces[f].len()) == caps && mesh.face_normal(f).y.abs() > 0.999;
                mesh.faces[f].smooth = !flat_cap;
            }
        }
        Ok(b.mesh)
    }
}

/// The unit cube with many quads on each side, so that it can bend.
pub fn dense_cube(divisions: u32) -> Result<BMesh, TopologyError> {
    let n = divisions.max(1) as i32;
    let mut mesh = BMesh::default();
    let mut verts = std::collections::HashMap::new();
    // The same layout of UVs as the plain cube has.
    for (normal, right, cell) in [
        (Vec3::Z, Vec3::X, (1.0, 1.0)),
        (Vec3::NEG_Z, Vec3::NEG_X, (3.0, 1.0)),
        (Vec3::X, Vec3::NEG_Z, (2.0, 1.0)),
        (Vec3::NEG_X, Vec3::Z, (0.0, 1.0)),
        (Vec3::Y, Vec3::X, (1.0, 2.0)),
        (Vec3::NEG_Y, Vec3::X, (1.0, 0.0)),
    ] {
        let up = normal.cross(right);
        for i in 0..n * n {
            let (x, y) = (i % n, i / n);
            let corners = [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)].map(|(x, y)| {
                // Whole numbers, so that sides share the vertices between them.
                let at = normal * n as f32 + right * (2 * x - n) as f32 + up * (2 * y - n) as f32;
                let key = at.round().as_ivec3();
                let vert = *verts
                    .entry(key)
                    .or_insert_with(|| mesh.make_vert(key.as_vec3() / (2 * n) as f32));
                let uv = Vec2::new(cell.0 + x as f32 / n as f32, cell.1 + y as f32 / n as f32);
                (vert, uv * 0.25)
            });
            mesh.make_face_with_uvs(&corners)?;
        }
    }
    Ok(mesh)
}

/// `(radius, y)` profile points along a circle, exact at the poles.
fn arc(radius: f32, center: f32, from: f32, to: f32, steps: u32) -> Vec<(f32, f32)> {
    (0..=steps)
        .map(|i| {
            let (sin, cos) = (from + (to - from) * i as f32 / steps as f32).sin_cos();
            (if cos < 1e-5 { 0.0 } else { radius * cos }, center + radius * sin)
        })
        .collect()
}

#[derive(Default)]
struct Builder {
    mesh: BMesh,
}

type Built = Result<(), TopologyError>;

impl Builder {
    fn cube(&mut self, h: f32) -> Built {
        let v: Vec<VertId> = (0..8)
            .map(|i| {
                let s = |bit: u32| if i & bit == 0 { -h } else { h };
                self.mesh.make_vert(Vec3::new(s(1), s(2), s(4)))
            })
            .collect();
        // The UVs lay the six sides out as a cross that fits the unit square.
        for (quad, cell) in [
            ([4, 5, 7, 6], (1.0, 1.0)), // +Z
            ([1, 0, 2, 3], (3.0, 1.0)), // -Z
            ([5, 1, 3, 7], (2.0, 1.0)), // +X
            ([0, 4, 6, 2], (0.0, 1.0)), // -X
            ([6, 7, 3, 2], (1.0, 2.0)), // +Y
            ([0, 1, 5, 4], (1.0, 0.0)), // -Y
        ] {
            let uv = |du: f32, dv: f32| Vec2::new((cell.0 + du) * 0.25, (cell.1 + dv) * 0.25);
            self.mesh.make_face_with_uvs(&[
                (v[quad[0]], uv(0.0, 0.0)),
                (v[quad[1]], uv(1.0, 0.0)),
                (v[quad[2]], uv(1.0, 1.0)),
                (v[quad[3]], uv(0.0, 1.0)),
            ])?;
        }
        Ok(())
    }

    fn plane(&mut self, size: f32, n: u32) -> Built {
        let uv = |i: u32, j: u32| Vec2::new(i as f32, j as f32) / n as f32;
        let row = n + 1;
        let v: Vec<VertId> = (0..row * row)
            .map(|k| {
                let p = (uv(k % row, k / row) - 0.5) * size;
                self.mesh.make_vert(Vec3::new(p.x, 0.0, -p.y))
            })
            .collect();
        for j in 0..n {
            for i in 0..n {
                let corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)]
                    .map(|(i, j)| (v[(j * row + i) as usize], uv(i, j)));
                self.mesh.make_face_with_uvs(&corners)?;
            }
        }
        Ok(())
    }

    /// Sweeps a bottom-to-top `(radius, y)` profile around Y. Ends with zero radius become one
    /// pole vertex; other ends are closed with an n-gon if `capped`.
    fn revolve(&mut self, profile: &[(f32, f32)], segments: u32, capped: bool) -> Built {
        let ring = |mesh: &mut BMesh, (radius, y): (f32, f32)| -> Vec<VertId> {
            if radius == 0.0 {
                return vec![mesh.make_vert(Vec3::new(0.0, y, 0.0))];
            }
            (0..segments)
                .map(|s| {
                    let (sin, cos) = (s as f32 / segments as f32 * TAU).sin_cos();
                    mesh.make_vert(Vec3::new(radius * sin, y, radius * cos))
                })
                .collect()
        };
        let rings: Vec<Vec<VertId>> = profile.iter().map(|&p| ring(&mut self.mesh, p)).collect();
        let mut lengths = vec![0.0f32];
        for w in profile.windows(2) {
            let step = Vec2::new(w[1].0 - w[0].0, w[1].1 - w[0].1).length();
            lengths.push(lengths.last().copied().unwrap_or(0.0) + step);
        }
        let total = lengths.last().copied().unwrap_or(1.0);
        for (r, pair) in rings.windows(2).enumerate() {
            let (low, high) = (&pair[0], &pair[1]);
            let (v0, v1) = (lengths[r] / total, lengths[r + 1] / total);
            for s in 0..segments {
                let (s0, s1) = (s as usize, ((s + 1) % segments) as usize);
                let (u0, u1) = (s as f32 / segments as f32, (s + 1) as f32 / segments as f32);
                let mid = (u0 + u1) * 0.5;
                let (a, b, c, d) = (
                    (s0, Vec2::new(u0, v0)),
                    (s1, Vec2::new(u1, v0)),
                    (s1, Vec2::new(u1, v1)),
                    (s0, Vec2::new(u0, v1)),
                );
                let corners: &[_] = match (low.len() == 1, high.len() == 1) {
                    (true, _) => {
                        &[(low[0], Vec2::new(mid, v0)), (high[c.0], c.1), (high[d.0], d.1)]
                    }
                    (_, true) => &[(low[a.0], a.1), (low[b.0], b.1), (high[0], Vec2::new(mid, v1))],
                    _ => &[(low[a.0], a.1), (low[b.0], b.1), (high[c.0], c.1), (high[d.0], d.1)],
                };
                self.mesh.make_face_with_uvs(corners)?;
            }
        }
        if capped {
            for (ring, top) in [(rings.first(), false), (rings.last(), true)] {
                let Some(ring) = ring.filter(|r| r.len() > 1) else { continue };
                let mut corners: Vec<_> = ring
                    .iter()
                    .enumerate()
                    .map(|(s, &v)| {
                        let (sin, cos) = (s as f32 / segments as f32 * TAU).sin_cos();
                        let x = if top { sin } else { -sin };
                        (v, Vec2::new(0.5 + 0.5 * x, 0.5 - 0.5 * cos))
                    })
                    .collect();
                if !top {
                    corners.reverse();
                }
                self.mesh.make_face_with_uvs(&corners)?;
            }
        }
        Ok(())
    }

    fn torus(&mut self, major: f32, minor: f32, m: u32, n: u32) -> Built {
        let v: Vec<VertId> = (0..m * n)
            .map(|k| {
                let (sin, cos) = ((k / n) as f32 / m as f32 * TAU).sin_cos();
                let (up, out) = ((k % n) as f32 / n as f32 * TAU).sin_cos();
                let radius = major + minor * out;
                self.mesh.make_vert(Vec3::new(radius * sin, minor * up, radius * cos))
            })
            .collect();
        for i in 0..m {
            for j in 0..n {
                let corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)].map(|(i, j)| {
                    let uv = Vec2::new(i as f32 / m as f32, j as f32 / n as f32);
                    (v[((i % m) * n + j % n) as usize], uv)
                });
                self.mesh.make_face_with_uvs(&corners)?;
            }
        }
        Ok(())
    }

    fn ico_sphere(&mut self, radius: f32, subdivisions: u32) -> Built {
        let t = (1.0 + 5f32.sqrt()) * 0.5;
        let mut points: Vec<Vec3> = [
            (-1.0, t, 0.0),
            (1.0, t, 0.0),
            (-1.0, -t, 0.0),
            (1.0, -t, 0.0),
            (0.0, -1.0, t),
            (0.0, 1.0, t),
            (0.0, -1.0, -t),
            (0.0, 1.0, -t),
            (t, 0.0, -1.0),
            (t, 0.0, 1.0),
            (-t, 0.0, -1.0),
            (-t, 0.0, 1.0),
        ]
        .map(|(x, y, z)| Vec3::new(x, y, z).normalize())
        .to_vec();
        let mut faces: Vec<[u32; 3]> = vec![
            [0, 11, 5],
            [0, 5, 1],
            [0, 1, 7],
            [0, 7, 10],
            [0, 10, 11],
            [1, 5, 9],
            [5, 11, 4],
            [11, 10, 2],
            [10, 7, 6],
            [7, 1, 8],
            [3, 9, 4],
            [3, 4, 2],
            [3, 2, 6],
            [3, 6, 8],
            [3, 8, 9],
            [4, 9, 5],
            [2, 4, 11],
            [6, 2, 10],
            [8, 6, 7],
            [9, 8, 1],
        ];
        for _ in 0..subdivisions {
            let mut middles = std::collections::HashMap::new();
            let mut middle = |a: u32, b: u32, points: &mut Vec<Vec3>| {
                *middles.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    points.push((points[a as usize] + points[b as usize]).normalize());
                    points.len() as u32 - 1
                })
            };
            faces = faces
                .iter()
                .flat_map(|&[a, b, c]| {
                    let ab = middle(a, b, &mut points);
                    let bc = middle(b, c, &mut points);
                    let ca = middle(c, a, &mut points);
                    [[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]
                })
                .collect();
        }
        let v: Vec<VertId> = points.iter().map(|&p| self.mesh.make_vert(p * radius)).collect();
        for face in faces {
            let center: Vec3 = face.iter().map(|&i| points[i as usize]).sum();
            let around = center.x.atan2(center.z) / TAU + 0.5;
            let corners = face.map(|i| {
                let p = points[i as usize];
                // Keep the corners of a face on the same side of the longitude seam.
                let mut u =
                    if p.x.abs() + p.z.abs() < 1e-5 { around } else { p.x.atan2(p.z) / TAU + 0.5 };
                if u - around > 0.5 {
                    u -= 1.0;
                } else if around - u > 0.5 {
                    u += 1.0;
                }
                (v[i as usize], Vec2::new(u, 0.5 + p.y.clamp(-1.0, 1.0).asin() / PI))
            });
            self.mesh.make_face_with_uvs(&corners)?;
        }
        Ok(())
    }
}
