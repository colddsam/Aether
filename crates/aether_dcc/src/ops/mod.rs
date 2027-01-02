//! Modeling operators. Each works on the current selection and is a serializable value, so
//! user interface, scripts and agents all run exactly the same edits.

mod bevel;
mod extrude;
mod loop_cut;
mod merge;
mod normals;
mod subdivide;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::corners::{Corner, MAX_UV_SETS};
use crate::mesh::*;
use crate::rigging::VertexWeights;
use crate::sculpt::{Brush, BrushPath, SculptStroke};
use crate::select::{SelectAction, SelectionState, resolve};
use crate::uv::UnwrapMethod;

#[derive(Clone, Debug, Error, PartialEq)]
pub enum DccError {
    #[error(transparent)]
    Topology(#[from] TopologyError),
    #[error("{0}")]
    Refused(String),
}

impl From<&str> for DccError {
    fn from(message: &str) -> Self {
        Self::Refused(message.to_owned())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BevelAffect {
    #[default]
    Edges,
    Vertices,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeleteWhat {
    /// Vertices with every edge and face that uses them.
    Vertices,
    /// Edges with every face that uses them.
    Edges,
    /// Faces, and the edges and vertices that nothing else uses.
    Faces,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DccOp {
    /// Change what is selected.
    Select(SelectAction),
    /// Restore an exact selection.
    SetSelection(SelectionState),
    /// Move, rotate and scale the selected vertices around a pivot.
    Transform {
        #[serde(default)]
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        translation: Vec3,
        /// Unit quaternion, `[x, y, z, w]`.
        #[serde(default)]
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 4]"))]
        rotation: Quat,
        #[serde(default = "one")]
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        scale: Vec3,
        /// Local position; defaults to the centre of the selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schema", schemars(with = "Option<[f32; 3]>"))]
        pivot: Option<Vec3>,
    },
    /// Place vertices at exact local positions.
    SetPositions {
        vertices: Vec<u32>,
        #[cfg_attr(feature = "schema", schemars(with = "Vec<[f32; 3]>"))]
        positions: Vec<Vec3>,
    },
    /// Move a sculpting brush over the surface.
    Sculpt(BrushPath),
    /// Apply the result of a brush stroke.
    SculptStroke(SculptStroke),
    /// Set how much bones move some vertices, exactly. Edit or paint weights with the command
    /// `edit_weights` instead.
    SetWeights(VertexWeights),
    /// Pull new geometry out of the selected faces, else edges, else vertices.
    Extrude {
        /// Distance along the average normal of the selection.
        #[serde(default)]
        distance: f32,
        /// Extra free movement in local space.
        #[serde(default)]
        #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
        offset: Vec3,
        /// Extrude every face on its own, along its own normal.
        #[serde(default)]
        individual: bool,
    },
    /// Shrink the selected faces within their surface, surrounding them with new faces.
    Inset {
        thickness: f32,
        /// Movement along the normal.
        #[serde(default)]
        depth: f32,
        /// Inset every face on its own instead of the selection as one region.
        #[serde(default)]
        individual: bool,
    },
    /// Replace selected edges or corners by a flat or rounded strip. The width is limited so
    /// that nothing overlaps.
    Bevel {
        width: f32,
        #[serde(default = "one_segment")]
        segments: u32,
        /// 0.5 is round, 0.25 is flat, towards 1 is sharper and towards 0 is concave.
        #[serde(default = "round")]
        profile: f32,
        #[serde(default)]
        affect: BevelAffect,
    },
    /// Cut a strip of quads lengthwise.
    LoopCut {
        /// Any edge the cut crosses; defaults to the selected edge.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edge: Option<u32>,
        #[serde(default = "one_segment")]
        cuts: u32,
        /// Position between the neighbouring edges, from -1 to 1. 0 is even spacing.
        #[serde(default)]
        slide: f32,
    },
    /// Weld vertices closer than a distance; works on everything if nothing is selected.
    MergeByDistance {
        distance: f32,
    },
    /// Catmull-Clark subdivision of the whole mesh.
    Subdivide {
        #[serde(default = "one_segment")]
        levels: u32,
    },
    /// Replace the mesh by an evenly spaced one of quads. Needs a closed mesh; parts that
    /// overlap are fused. UVs and colours are lost.
    VoxelRemesh {
        /// Size of the new faces.
        voxel_size: f32,
    },
    Delete {
        what: DeleteWhat,
    },
    /// Flat or smooth shading of the selected faces, or of all if none is selected.
    SetShading {
        smooth: bool,
        /// With smooth shading, keep edges sharp where faces meet at more than this angle.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sharp_angle_degrees: Option<f32>,
    },
    /// Mark or clear the selected edges as seams, where UV unwrapping cuts the surface.
    SetSeam {
        seam: bool,
    },
    /// Lay the whole surface flat and pack the pieces into the unit UV square.
    #[serde(rename = "unwrap_uv")]
    Unwrap {
        #[serde(default)]
        method: UnwrapMethod,
        /// Gap between the pieces, as a fraction of the square.
        #[serde(default = "default_margin")]
        margin: f32,
        /// Which set of UVs to replace, counted from 0. One more than there are adds a set;
        /// a mesh can have 4.
        #[serde(default, skip_serializing_if = "is_zero")]
        uv_set: u32,
    },
    /// Make all faces wind the same way, facing outwards.
    RecalculateNormals,
    /// Turn the selected faces, or all if none is selected, inside out.
    FlipNormals,
}

fn is_zero(set: &u32) -> bool {
    *set == 0
}
const fn one() -> Vec3 {
    Vec3::ONE
}
const fn one_segment() -> u32 {
    1
}
const fn default_margin() -> f32 {
    0.01
}
const fn round() -> f32 {
    0.5
}

/// Edits may not grow a mesh beyond this many face corners.
pub(crate) const MAX_LOOPS: usize = 16_000_000;

impl DccOp {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Select(SelectAction::Mode { mode: SelectMode::Vertex }) => "Vertex mode",
            Self::Select(SelectAction::Mode { mode: SelectMode::Edge }) => "Edge mode",
            Self::Select(SelectAction::Mode { mode: SelectMode::Face }) => "Face mode",
            Self::Select(_) | Self::SetSelection(_) => "Select",
            Self::Transform { .. } | Self::SetPositions { .. } => "Move vertices",
            Self::SetWeights(_) => "Change weights",
            Self::Extrude { .. } => "Extrude",
            Self::Inset { .. } => "Inset",
            Self::Bevel { .. } => "Bevel",
            Self::LoopCut { .. } => "Loop cut",
            Self::MergeByDistance { .. } => "Merge by distance",
            Self::Subdivide { .. } => "Subdivide",
            Self::Sculpt(BrushPath { brush: Brush { kind, .. }, .. })
            | Self::SculptStroke(SculptStroke { brush: kind, .. }) => kind.stroke_label(),
            Self::VoxelRemesh { .. } => "Voxel remesh",
            Self::Delete { .. } => "Delete",
            Self::SetShading { smooth: true, .. } => "Shade smooth",
            Self::SetShading { smooth: false, .. } => "Shade flat",
            Self::SetSeam { seam: true } => "Mark seam",
            Self::SetSeam { seam: false } => "Clear seam",
            Self::Unwrap { .. } => "Unwrap",
            Self::RecalculateNormals => "Recalculate normals",
            Self::FlipNormals => "Flip normals",
        }
    }

    /// Approximate memory held by the operator's lists.
    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::SetSelection(s) => 4 * (s.vertices.len() + s.edges.len() + s.faces.len()),
            Self::SetPositions { vertices, positions } => 4 * vertices.len() + 12 * positions.len(),
            Self::SculptStroke(s) => 4 * (s.vertices.len() + s.positions.len()),
            Self::SetWeights(w) => 4 * (w.vertices.len() + w.weights.len()),
            Self::Sculpt(path) => size_of_val(path.points.as_slice()),
            _ => 0,
        }
    }

    /// True for operators that [`Self::run_in_place`] can run and exactly invert.
    pub fn keeps_topology(&self) -> bool {
        matches!(
            self,
            Self::Select(_)
                | Self::SetSelection(_)
                | Self::Transform { .. }
                | Self::SetPositions { .. }
                | Self::Sculpt(_)
                | Self::SculptStroke(_)
                | Self::SetWeights(_)
        )
    }

    /// Runs an operator that keeps the topology, and returns its exact inverse. Does nothing
    /// and returns `Ok(None)` for other operators: run those with [`Self::run`] on a copy. An
    /// error leaves the mesh unchanged.
    pub fn run_in_place(&self, mesh: &mut BMesh) -> Result<Option<Self>, DccError> {
        match self {
            Self::Select(action) => {
                let before = mesh.selection_state();
                mesh.select(action)?;
                Ok(Some(Self::SetSelection(before)))
            }
            Self::SetSelection(state) => {
                let before = mesh.selection_state();
                mesh.set_selection_state(state)?;
                Ok(Some(Self::SetSelection(before)))
            }
            Self::Transform { translation, rotation, scale, pivot } => {
                if !(translation.is_finite() && rotation.is_finite() && scale.is_finite())
                    || rotation.length_squared() < 1e-6
                    || pivot.is_some_and(|p| !p.is_finite())
                {
                    return Err("transform values must be finite and the rotation not zero".into());
                }
                let Some(center) = mesh.selection_center() else {
                    return Err("select something to transform".into());
                };
                let (pivot, rotation) = (pivot.unwrap_or(center), rotation.normalize());
                let verts: Vec<VertId> = mesh.selected_verts().collect();
                let place = |p: Vec3| rotation * ((p - pivot) * *scale) + pivot + *translation;
                let positions = verts.iter().map(|&v| place(mesh.position(v))).collect();
                set_positions(mesh, &verts, positions).map(Some)
            }
            Self::SetPositions { vertices, positions } => {
                if vertices.len() != positions.len() || has_duplicates(vertices) {
                    return Err("give one position for each of a list of different vertices".into());
                }
                let verts = resolve(&mesh.verts, vertices, "vertex")?;
                set_positions(mesh, &verts, positions.clone()).map(Some)
            }
            Self::Sculpt(path) => {
                let stroke = crate::sculpt::follow(mesh, path)?;
                Self::SculptStroke(stroke).run_in_place(mesh)
            }
            Self::SculptStroke(stroke) => {
                let (positions, rest) = stroke.positions.as_chunks::<3>();
                if positions.len() != stroke.vertices.len()
                    || !rest.is_empty()
                    || has_duplicates(&stroke.vertices)
                {
                    return Err("give x, y, z for each of a list of different vertices".into());
                }
                let verts = resolve(&mesh.verts, &stroke.vertices, "vertex")?;
                let before = verts.iter().flat_map(|&v| mesh.position(v).to_array()).collect();
                set_positions(mesh, &verts, positions.iter().map(|&p| p.into()).collect())?;
                Ok(Some(Self::SculptStroke(SculptStroke {
                    brush: stroke.brush,
                    vertices: stroke.vertices.clone(),
                    positions: before,
                })))
            }
            Self::SetWeights(weights) => Ok(Some(Self::SetWeights(weights.apply(mesh)?))),
            _ => Ok(None),
        }
    }

    /// Runs any operator. After an error the mesh may be half edited, so pass a copy.
    pub fn run(&self, mesh: &mut BMesh) -> Result<(), DccError> {
        if self.run_in_place(mesh)?.is_some() {
            return Ok(());
        }
        let finite = |values: &[f32]| values.iter().all(|v| v.is_finite());
        match *self {
            Self::Extrude { distance, offset, individual } => {
                if !finite(&[distance]) || !offset.is_finite() {
                    return Err("extrude distances must be finite".into());
                }
                extrude::extrude(mesh, distance, offset, individual)?;
            }
            Self::Inset { thickness, depth, individual } => {
                if !finite(&[thickness, depth]) || thickness < 0.0 {
                    return Err("inset thickness must not be negative".into());
                }
                extrude::inset(mesh, thickness, depth, individual)?;
            }
            Self::Bevel { width, segments, profile, affect } => {
                if !finite(&[width]) || width <= 0.0 {
                    return Err("bevel width must be greater than 0".into());
                }
                if !(1..=64).contains(&segments) || !(0.0..=1.0).contains(&profile) {
                    return Err("bevel needs 1 to 64 segments and a profile from 0 to 1".into());
                }
                bevel::bevel(mesh, width, segments as usize, profile, affect)?;
            }
            Self::LoopCut { edge, cuts, slide } => {
                if !(1..=256).contains(&cuts) || !(-1.0..=1.0).contains(&slide) {
                    return Err("loop cut needs 1 to 256 cuts and a slide from -1 to 1".into());
                }
                let edge = match edge {
                    Some(i) => resolve(&mesh.edges, &[i], "edge")?[0],
                    None => mesh.selected_edges().next().ok_or("select an edge to cut across")?,
                };
                loop_cut::loop_cut(mesh, edge, cuts as usize, slide)?;
            }
            Self::MergeByDistance { distance } => {
                if !finite(&[distance]) || distance < 0.0 {
                    return Err("merge distance must not be negative".into());
                }
                merge::merge_by_distance(mesh, distance)?;
            }
            Self::Subdivide { levels } => {
                if !(1..=6).contains(&levels) {
                    return Err("subdivide needs 1 to 6 levels".into());
                }
                for _ in 0..levels {
                    if mesh.loop_count().saturating_mul(4) > MAX_LOOPS {
                        return Err("the mesh is too large to subdivide further".into());
                    }
                    *mesh = subdivide::catmull_clark(mesh)?;
                }
            }
            Self::VoxelRemesh { voxel_size } => {
                if !finite(&[voxel_size]) || voxel_size <= 0.0 {
                    return Err("voxel_size must be greater than 0".into());
                }
                *mesh = crate::sculpt::voxel_remesh(mesh, voxel_size)?;
            }
            Self::Delete { what } => delete(mesh, what)?,
            Self::SetShading { smooth, sharp_angle_degrees } => {
                if sharp_angle_degrees.is_some_and(|a| !(0.0..=180.0).contains(&a)) {
                    return Err("sharp_angle_degrees must be between 0 and 180".into());
                }
                normals::set_shading(mesh, smooth, sharp_angle_degrees);
            }
            Self::SetSeam { seam } => {
                let edges: Vec<EdgeId> = mesh.selected_edges().collect();
                if edges.is_empty() {
                    return Err("select the edges to mark first".into());
                }
                edges.into_iter().for_each(|e| mesh.edges[e].seam = seam);
            }
            Self::Unwrap { method, margin, uv_set } => {
                if !(0.0..=0.1).contains(&margin) {
                    return Err("the margin must be between 0 and 0.1".into());
                }
                let (set, mut layers) = (uv_set as usize, mesh.corner_layers());
                if set > layers.uv_sets || set >= MAX_UV_SETS {
                    return Err(DccError::Refused(format!(
                        "the mesh has {} sets of UVs, and can have {MAX_UV_SETS}",
                        layers.uv_sets
                    )));
                }
                layers.uv_sets = layers.uv_sets.max(set + 1);
                mesh.set_corner_layers(layers);
                mesh.swap_uv_set(set);
                crate::uv::unwrap(mesh, method, margin)?;
                mesh.swap_uv_set(set);
            }
            Self::RecalculateNormals => normals::recalculate(mesh)?,
            Self::FlipNormals => {
                for f in selected_or_all_faces(mesh) {
                    normals::flip_face(mesh, f)?;
                }
            }
            Self::Select(_)
            | Self::SetSelection(_)
            | Self::Transform { .. }
            | Self::SetPositions { .. }
            | Self::Sculpt(_)
            | Self::SculptStroke(_)
            | Self::SetWeights(_) => {}
        }
        mesh.touch_topology();
        debug_assert_eq!(mesh.validate_topology(), Ok(()));
        Ok(())
    }
}

fn set_positions(
    mesh: &mut BMesh,
    verts: &[VertId],
    positions: Vec<Vec3>,
) -> Result<DccOp, DccError> {
    if positions.iter().any(|p| !p.is_finite() || p.abs().max_element() > 1e9) {
        return Err("vertex positions must stay finite".into());
    }
    let old = verts.iter().map(|&v| mesh.position(v)).collect();
    for (&v, p) in verts.iter().zip(positions) {
        mesh.verts[v].position = p;
    }
    mesh.touch_positions(verts);
    Ok(DccOp::SetPositions {
        vertices: verts.iter().map(|&v| index_of(v)).collect(),
        positions: old,
    })
}

fn selected_or_all_faces(mesh: &BMesh) -> Vec<FaceId> {
    let selected: Vec<FaceId> = mesh.selected_faces().collect();
    if selected.is_empty() { mesh.faces.keys().collect() } else { selected }
}

fn delete(mesh: &mut BMesh, what: DeleteWhat) -> Result<(), DccError> {
    let nothing = || DccError::from("nothing to delete is selected");
    match what {
        DeleteWhat::Vertices => {
            let verts: Vec<VertId> = mesh.selected_verts().collect();
            if verts.is_empty() {
                return Err(nothing());
            }
            for v in verts {
                mesh.kill_vert(v)?;
            }
        }
        DeleteWhat::Edges => {
            let edges: Vec<EdgeId> = mesh.selected_edges().collect();
            if edges.is_empty() {
                return Err(nothing());
            }
            let ends: Vec<VertId> = edges.iter().flat_map(|&e| mesh.edges[e].verts).collect();
            for e in edges {
                mesh.kill_edge(e)?;
            }
            for v in ends {
                if mesh.verts.get(v).is_some_and(|v| v.edge.is_none()) {
                    mesh.kill_vert(v)?;
                }
            }
        }
        DeleteWhat::Faces => {
            let faces: Vec<FaceId> = mesh.selected_faces().collect();
            if faces.is_empty() {
                return Err(nothing());
            }
            let verts: Vec<VertId> = faces.iter().flat_map(|&f| mesh.face_verts(f)).collect();
            for f in faces {
                mesh.kill_face(f)?;
            }
            mesh.remove_loose(verts)?;
        }
    }
    mesh.clear_selection();
    Ok(())
}

/// The UVs and colour that a face gives to a point near one of its corners.
fn near_corner(mesh: &BMesh, corner: LoopId, point: Vec3) -> Corner {
    let l = &mesh.loops[corner];
    let here = mesh.corner_values(corner);
    let (next, prev) = (&mesh.loops[l.next], &mesh.loops[l.prev]);
    let origin = mesh.position(l.vert);
    let (a, b) = (mesh.position(next.vert) - origin, mesh.position(prev.vert) - origin);
    let p = point - origin;
    let (aa, ab, bb) = (a.dot(a), a.dot(b), b.dot(b));
    let det = aa * bb - ab * ab;
    if det <= 1e-8 * aa * bb {
        return here;
    }
    let s = (p.dot(a) * bb - p.dot(b) * ab) / det;
    let t = (p.dot(b) * aa - p.dot(a) * ab) / det;
    let (next, prev) = (mesh.corner_values(l.next), mesh.corner_values(l.prev));
    let mut out = Corner::mix([(here, 1.0 - s - t), (next, s), (prev, t)]);
    // UVs go on outside of the face, but there is nothing darker than black.
    out.color = out.color.max(glam::Vec4::ZERO);
    out.color.w = out.color.w.min(1.0);
    out
}
