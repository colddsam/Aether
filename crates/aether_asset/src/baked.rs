//! Meshes that were prepared for a game. They cannot be edited any more.

use std::sync::Arc;

use crate::bytes::{Damaged, Decoder, Encoder};
use crate::rig::Ties;
use crate::triangles::{TriangleMesh, next_stamp};

/// Convex pieces for physics, as `aether_physics` stores them.
#[derive(Clone, Debug, PartialEq)]
pub struct BakedHulls {
    /// The limit that the mesh was split with.
    pub max_pieces: u32,
    pub data: Vec<u8>,
}

/// Triangles, together with what would take long to work out while the game starts.
#[derive(Clone, Debug)]
pub struct BakedMesh {
    pub triangles: Arc<TriangleMesh>,
    /// Vertices with the same number are the same corner, only with other shading or UVs.
    pub point_of: Vec<u32>,
    /// Meshlets, as `aether_render` stores them. Empty if there are none.
    pub meshlets: Vec<u8>,
    pub hulls: Vec<BakedHulls>,
    /// What moves the points, if the rig no longer fits the mesh.
    pub ties: Option<Ties>,
}

impl PartialEq for BakedMesh {
    fn eq(&self, other: &Self) -> bool {
        self.triangles.stamp == other.triangles.stamp
    }
}

impl BakedMesh {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Encoder::default();
        let t = &*self.triangles;
        out.list(&t.positions).list(&t.normals).list(&t.uvs).list(&t.indices).list(&t.shading);
        out.list(&self.point_of).list(&self.meshlets).number(self.hulls.len() as u32);
        for hulls in &self.hulls {
            out.number(hulls.max_pieces).list(&hulls.data);
        }
        out.number(self.ties.is_some().into());
        if let Some(ties) = &self.ties {
            ties.encode(&mut out);
        }
        out.finish()
    }

    /// Reads a mesh and gives it a stamp of its own. Whatever the data is, using the result
    /// never reads outside of its lists.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Damaged> {
        let mut from = Decoder::new(bytes);
        let triangles = TriangleMesh {
            positions: from.list()?,
            normals: from.list()?,
            uvs: from.list()?,
            indices: from.list()?,
            shading: from.list()?,
            stamp: next_stamp(),
        };
        let point_of: Vec<u32> = from.list()?;
        let meshlets = from.list()?;
        let hulls = (0..from.number()?)
            .map(|_| Ok(BakedHulls { max_pieces: from.number()?, data: from.list()? }))
            .collect::<Result<_, Damaged>>()?;
        let ties = match from.number()? {
            0 => None,
            1 => Some(Ties::decode(&mut from)?),
            _ => return Err(Damaged),
        };
        from.finish()?;
        let count = triangles.positions.len();
        let below = |list: &[u32]| list.iter().all(|&i| (i as usize) < count);
        let is_valid =
            [triangles.normals.len(), triangles.uvs.len(), triangles.shading.len(), point_of.len()]
                == [count; 4]
                && triangles.indices.len().is_multiple_of(3)
                && below(&triangles.indices)
                && below(&point_of)
                && (0..).zip(&triangles.shading).all(|(i, &s)| s <= i);
        let points = point_of.iter().max().map_or(0, |&last| last as usize + 1);
        // The bones and shapes are checked against the rig by whatever uses them.
        let ties_fit = ties.as_ref().is_none_or(|t| t.fits(points, usize::MAX, usize::MAX));
        if !is_valid || !ties_fit {
            return Err(Damaged);
        }
        Ok(Self { triangles: Arc::new(triangles), point_of, meshlets, hulls, ties })
    }

    pub fn hulls(&self, max_pieces: u32) -> Option<&[u8]> {
        self.hulls.iter().find(|h| h.max_pieces == max_pieces).map(|h| h.data.as_slice())
    }

    pub fn heap_bytes(&self) -> usize {
        let t = &*self.triangles;
        size_of_val(&*t.positions)
            + size_of_val(&*t.normals)
            + size_of_val(&*t.uvs)
            + size_of_val(&*t.indices)
            + size_of_val(&*t.shading)
            + size_of_val(&*self.point_of)
            + self.meshlets.len()
            + self.hulls.iter().map(|h| h.data.len()).sum::<usize>()
            + self.ties.as_ref().map_or(0, Ties::heap_bytes)
    }
}

#[cfg(test)]
mod tests {
    use glam::{Vec2, Vec3};

    use super::*;
    use crate::rig::PointWeights;

    fn triangle() -> BakedMesh {
        let triangles = TriangleMesh {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            normals: vec![Vec3::Z; 3],
            uvs: vec![Vec2::ZERO, Vec2::X, Vec2::Y],
            indices: vec![0, 1, 2],
            shading: vec![0, 1, 2],
            stamp: next_stamp(),
        };
        BakedMesh {
            triangles: Arc::new(triangles),
            point_of: vec![0, 1, 2],
            meshlets: vec![1, 2, 3],
            hulls: vec![BakedHulls { max_pieces: 16, data: vec![9; 5] }],
            ties: Some(Ties { weights: vec![PointWeights::FIRST; 3], shifts: vec![] }),
        }
    }

    #[test]
    fn meshes_survive_storage() {
        let mesh = triangle();
        let bytes = mesh.to_bytes();
        let read = BakedMesh::from_bytes(&bytes).unwrap();
        assert_eq!(read.to_bytes(), bytes);
        assert_eq!(read.meshlets, [1, 2, 3]);
        assert_eq!(read.hulls(16), Some(&[9; 5][..]));
        assert_eq!(read.hulls(1), None);
        assert_eq!(read.ties, mesh.ties);
        assert_ne!(read.triangles.stamp, mesh.triangles.stamp);
    }

    #[test]
    fn damaged_meshes_are_refused() {
        let bytes = triangle().to_bytes();
        for length in 0..bytes.len() {
            assert!(BakedMesh::from_bytes(&bytes[..length]).is_err(), "{length}");
        }
        let mut wrong = triangle();
        Arc::make_mut(&mut wrong.triangles).indices[1] = 3;
        assert!(BakedMesh::from_bytes(&wrong.to_bytes()).is_err());
        let mut wrong = triangle();
        Arc::make_mut(&mut wrong.triangles).shading[0] = 1;
        assert!(BakedMesh::from_bytes(&wrong.to_bytes()).is_err());
        let mut wrong = triangle();
        wrong.ties.as_mut().unwrap().weights.pop();
        assert!(BakedMesh::from_bytes(&wrong.to_bytes()).is_err());
        // Lengths that do not fit in memory.
        assert!(BakedMesh::from_bytes(&[0xff; 64]).is_err());
    }
}
