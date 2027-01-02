//! Triangles as the GPU, physics and ray casts want them.

use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Vec2, Vec3, Vec4};

/// A number that no other shape has had since the program started.
pub fn next_stamp() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Vertices are split where the shading, the UVs or the colours differ.
#[derive(Clone, Debug, Default)]
pub struct TriangleMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    /// Further sets of UVs, each with one for every vertex. Usually there are none.
    pub more_uvs: Vec<Vec<Vec2>>,
    /// Linear RGB and alpha of each vertex. Empty if the mesh has no colours.
    pub colors: Vec<Vec4>,
    pub indices: Vec<u32>,
    /// The first vertex with the same shading: itself, unless only UV or colour differ.
    pub shading: Vec<u32>,
    /// Changes with the shape. Meshes with the same stamp are the same.
    pub stamp: u64,
}

impl TriangleMesh {
    /// Moves the vertices: number `i` goes to `points[point_of[i]]`. Smoothing stays the same.
    pub fn deform(&mut self, points: &[Vec3], point_of: &[u32]) {
        for (position, &point) in self.positions.iter_mut().zip(point_of) {
            *position = points[point as usize];
        }
        self.normals.fill(Vec3::ZERO);
        for t in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| self.positions[i as usize]);
            let normal = (b - a).cross(c - a);
            for i in t {
                self.normals[self.shading[*i as usize] as usize] += normal;
            }
        }
        for i in 0..self.normals.len() {
            // Vertices come after the one whose shading they share.
            let shared = self.shading[i] as usize;
            self.normals[i] = if shared == i {
                self.normals[i].try_normalize().unwrap_or(Vec3::Y)
            } else {
                self.normals[shared]
            };
        }
        self.stamp = next_stamp();
    }

    pub fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.triangle_indices().map(|t| t.map(|i| self.positions[i]))
    }

    pub fn triangle_indices(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        self.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| i as usize))
    }
}
