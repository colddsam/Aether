//! Flat, serializable form of a mesh, used by scene files and by commands.

use aether_asset::rig::{PointWeights, Shift, Ties};
use base64::{Engine, engine::general_purpose::STANDARD};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::mesh::*;

const SELECTED: u32 = 1;
const SEAM: u32 = 2;
const SHARP: u32 = 4;
const SMOOTH: u32 = 8;

/// Largest mesh accepted from a file or an agent, in vertices and in face corners.
const MAX_VERTS: usize = 4_000_000;
const MAX_CORNERS: usize = 16_000_000;

/// A mesh as plain arrays. Each array may be a JSON list of numbers or, as written by the
/// editor, a base64 string of little-endian 32-bit values.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MeshDocument {
    /// `x, y, z` of each vertex, one after the other.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<f32>"))]
    pub positions: Vec<f32>,
    /// Number of corners of each face.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub face_sizes: Vec<u32>,
    /// Vertex index of each face corner, counter-clockwise seen from outside.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub face_verts: Vec<u32>,
    /// `u, v` of each face corner. May be left out.
    #[serde(default, with = "packed", skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<f32>"))]
    pub uvs: Vec<f32>,
    /// Vertex index pairs. Only needed for loose edges and for edges with flags.
    #[serde(default, with = "packed", skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub edges: Vec<u32>,
    /// Per vertex: 1 = selected.
    #[serde(default, with = "packed", skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub vert_flags: Vec<u32>,
    /// Per entry of `edges`: 1 = selected, 2 = UV seam, 4 = sharp, added together.
    #[serde(default, with = "packed", skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub edge_flags: Vec<u32>,
    /// Per face: 1 = selected, 8 = smooth, added together.
    #[serde(default, with = "packed", skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub face_flags: Vec<u32>,
    #[serde(default)]
    pub select_mode: SelectMode,
    /// What moves the vertices, if the mesh hangs on bones and has other vertices than when it
    /// was imported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ties: Option<TiesDocument>,
}

/// Bone weights and shapes of a mesh.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TiesDocument {
    /// Four bones of each vertex, as indices into the bones of the skin. Empty if the whole mesh
    /// follows the first one.
    #[serde(default, with = "packed", skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub bones: Vec<u32>,
    /// Weight of each of those bones. The four of a vertex add up to 65535, the strongest first.
    #[serde(default, with = "packed", skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub weights: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shapes: Vec<ShapeDocument>,
}

/// The vertices that one shape of the rig moves.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ShapeDocument {
    /// Index of the shape in the rig.
    pub morph: u16,
    /// Vertex indices, growing.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<u32>"))]
    pub verts: Vec<u32>,
    /// `x, y, z` that each of them moves by.
    #[serde(with = "packed")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<f32>"))]
    pub shifts: Vec<f32>,
}

impl From<Ties> for TiesDocument {
    fn from(ties: Ties) -> Self {
        let shape = |s: Shift| ShapeDocument {
            morph: s.morph,
            verts: s.points,
            shifts: s.by.iter().flat_map(Vec3::to_array).collect(),
        };
        Self {
            bones: ties.weights.iter().flat_map(|w| w.bones).map(u32::from).collect(),
            weights: ties.weights.iter().flat_map(|w| w.weights).map(u32::from).collect(),
            shapes: ties.shifts.into_iter().map(shape).collect(),
        }
    }
}

impl TiesDocument {
    fn read(&self) -> Option<Ties> {
        let (bones, weights) = (self.bones.as_chunks::<4>(), self.weights.as_chunks::<4>());
        if self.bones.len() != self.weights.len() || !bones.1.is_empty() {
            return None;
        }
        let short = |four: &[u32; 4]| {
            let four = four.map(|v| u16::try_from(v).ok());
            Some([four[0]?, four[1]?, four[2]?, four[3]?])
        };
        let weights = bones.0.iter().zip(weights.0).map(|(bones, weights)| {
            Some(PointWeights { bones: short(bones)?, weights: short(weights)? })
        });
        let shapes = self.shapes.iter().map(|s| {
            let (by, rest) = s.shifts.as_chunks::<3>();
            let by = by.iter().copied().map(Vec3::from).collect();
            rest.is_empty().then(|| Shift { morph: s.morph, points: s.verts.clone(), by })
        });
        Some(Ties {
            weights: weights.collect::<Option<_>>()?,
            shifts: shapes.collect::<Option<_>>()?,
        })
    }
}

/// A 32-bit value stored as little-endian bytes.
pub trait Word: Copy {
    fn to_bytes(self) -> [u8; 4];
    fn from_bytes(bytes: [u8; 4]) -> Self;
}
impl Word for f32 {
    fn to_bytes(self) -> [u8; 4] {
        self.to_le_bytes()
    }
    fn from_bytes(bytes: [u8; 4]) -> Self {
        Self::from_le_bytes(bytes)
    }
}
impl Word for u32 {
    fn to_bytes(self) -> [u8; 4] {
        self.to_le_bytes()
    }
    fn from_bytes(bytes: [u8; 4]) -> Self {
        Self::from_le_bytes(bytes)
    }
}

/// Lists of numbers as base64 strings, for `serde(with)`.
pub mod packed {
    use super::*;
    use serde::de::Error;

    pub fn serialize<T: Word, S: Serializer>(v: &[T], serializer: S) -> Result<S::Ok, S::Error> {
        let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_bytes()).collect();
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<Vec<T>, D::Error>
    where
        T: Word + Deserialize<'de>,
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged, expecting = "a list of numbers or a base64 string")]
        enum Either<T> {
            List(Vec<T>),
            Packed(String),
        }
        match Either::deserialize(deserializer)? {
            Either::List(list) => Ok(list),
            Either::Packed(text) => {
                let bytes = STANDARD.decode(text).map_err(D::Error::custom)?;
                let (words, rest) = bytes.as_chunks::<4>();
                if !rest.is_empty() {
                    return Err(D::Error::custom("packed array length is not a multiple of 4"));
                }
                Ok(words.iter().map(|&w| T::from_bytes(w)).collect())
            }
        }
    }
}

/// All zero flags are stored as an empty list.
fn compact(flags: Vec<u32>) -> Vec<u32> {
    if flags.iter().all(|&f| f == 0) { Vec::new() } else { flags }
}

impl From<&BMesh> for MeshDocument {
    fn from(mesh: &BMesh) -> Self {
        let mut numbers = slotmap::SecondaryMap::with_capacity(mesh.vert_count());
        let mut doc = Self { select_mode: mesh.mode, ..Self::default() };
        for (i, (v, vert)) in mesh.verts.iter().enumerate() {
            numbers.insert(v, i as u32);
            doc.positions.extend(vert.position.to_array());
            doc.vert_flags.push(u32::from(vert.selected) * SELECTED);
        }
        for edge in mesh.edges.values() {
            let flags = u32::from(edge.selected) * SELECTED
                + u32::from(edge.seam) * SEAM
                + u32::from(edge.sharp) * SHARP;
            if flags != 0 || edge.radial.is_none() {
                let [a, b] = edge.verts.map(|v| numbers[v]);
                doc.edges.extend([a.min(b), a.max(b)]);
                doc.edge_flags.push(flags);
            }
        }
        // The arena order of edges is not kept, so a fixed order makes equal meshes compare equal.
        let mut order: Vec<usize> = (0..doc.edge_flags.len()).collect();
        order.sort_by_key(|&i| (doc.edges[2 * i], doc.edges[2 * i + 1]));
        doc.edges = order.iter().flat_map(|&i| [doc.edges[2 * i], doc.edges[2 * i + 1]]).collect();
        doc.edge_flags = order.iter().map(|&i| doc.edge_flags[i]).collect();

        for (f, face) in &mesh.faces {
            doc.face_sizes.push(face.len);
            doc.face_flags
                .push(u32::from(face.selected) * SELECTED + u32::from(face.smooth) * SMOOTH);
            for l in mesh.face_loops(f) {
                doc.face_verts.push(numbers[mesh.loops[l].vert]);
                doc.uvs.extend(mesh.loops[l].uv.to_array());
            }
        }
        if doc.uvs.iter().all(|&x| x == 0.0) {
            doc.uvs.clear();
        }
        doc.vert_flags = compact(doc.vert_flags);
        doc.edge_flags = compact(doc.edge_flags);
        doc.face_flags = compact(doc.face_flags);
        doc.ties = mesh.vert_ties().map(TiesDocument::from);
        doc
    }
}

impl TryFrom<&MeshDocument> for BMesh {
    type Error = String;

    fn try_from(doc: &MeshDocument) -> Result<Self, String> {
        let vert_count = doc.positions.len() / 3;
        let edge_count = doc.edges.len() / 2;
        let corner_count = doc.face_verts.len();
        let flags_fit = |flags: &[u32], count| flags.is_empty() || flags.len() == count;
        if !doc.positions.len().is_multiple_of(3) || !doc.edges.len().is_multiple_of(2) {
            return Err("positions need 3 numbers per vertex and edges 2 per edge".into());
        }
        if vert_count > MAX_VERTS || corner_count > MAX_CORNERS {
            return Err(format!("the mesh is too large (at most {MAX_VERTS} vertices)"));
        }
        if doc.face_sizes.iter().map(|&n| n as usize).sum::<usize>() != corner_count {
            return Err("face_sizes must add up to the length of face_verts".into());
        }
        if !doc.uvs.is_empty() && doc.uvs.len() != corner_count * 2 {
            return Err("uvs need 2 numbers per face corner".into());
        }
        if !flags_fit(&doc.vert_flags, vert_count)
            || !flags_fit(&doc.edge_flags, edge_count)
            || !flags_fit(&doc.face_flags, doc.face_sizes.len())
        {
            return Err("a flag list has the wrong length".into());
        }
        if doc.positions.iter().chain(&doc.uvs).any(|x| !x.is_finite()) {
            return Err("positions and uvs must be finite".into());
        }

        let mut mesh = BMesh { mode: doc.select_mode, ..Self::default() };
        let flag = |flags: &[u32], i: usize, bit: u32| flags.get(i).is_some_and(|f| f & bit != 0);
        let verts: Vec<VertId> = doc
            .positions
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let v = mesh.make_vert(Vec3::from(p));
                mesh.verts[v].selected = flag(&doc.vert_flags, i, SELECTED);
                v
            })
            .collect();
        let vert = |i: u32| {
            verts.get(i as usize).copied().ok_or_else(|| format!("vertex {i} does not exist"))
        };
        let (mut start, mut corners) = (0, Vec::new());
        for (i, &size) in doc.face_sizes.iter().enumerate() {
            corners.clear();
            for c in start..start + size as usize {
                let uv = doc.uvs.get(2 * c..2 * c + 2).map_or(Vec2::ZERO, Vec2::from_slice);
                corners.push((vert(doc.face_verts[c])?, uv));
            }
            start += size as usize;
            let f = mesh.make_face_with_uvs(&corners).map_err(|e| format!("face {i}: {e}"))?;
            mesh.faces[f].selected = flag(&doc.face_flags, i, SELECTED);
            mesh.faces[f].smooth = flag(&doc.face_flags, i, SMOOTH);
        }
        for (i, &[a, b]) in doc.edges.as_chunks::<2>().0.iter().enumerate() {
            let e = mesh
                .ensure_edge(vert(a)?, vert(b)?)
                .map_err(|error| format!("edge {i}: {error}"))?;
            let edge = &mut mesh.edges[e];
            edge.selected = flag(&doc.edge_flags, i, SELECTED);
            edge.seam = flag(&doc.edge_flags, i, SEAM);
            edge.sharp = flag(&doc.edge_flags, i, SHARP);
        }
        if let Some(ties) = &doc.ties {
            let ties = ties.read().filter(|t| t.fits(vert_count, usize::MAX, usize::MAX));
            mesh.set_vert_ties(
                &ties.ok_or("ties must fit the vertices, with weights that add up to 65535")?,
            );
        }
        Ok(mesh)
    }
}

/// Meshes are equal if they would be saved as the same file content.
impl PartialEq for BMesh {
    fn eq(&self, other: &Self) -> bool {
        (self.shape_stamp == other.shape_stamp && self.selection_stamp == other.selection_stamp)
            || MeshDocument::from(self) == MeshDocument::from(other)
    }
}

impl Serialize for BMesh {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        MeshDocument::from(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for BMesh {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let doc = MeshDocument::deserialize(deserializer)?;
        Self::try_from(&doc).map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for BMesh {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Mesh".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        MeshDocument::json_schema(generator)
    }
}
