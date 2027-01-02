//! What a face corner carries besides its vertex: UVs and a colour.
//!
//! Most meshes have one set of UVs and no colours, so only the first set is stored with the
//! corner itself. The rest lies in a table that ordinary meshes do not have.

use glam::{Vec2, Vec4};
use slotmap::SecondaryMap;

use crate::mesh::*;

/// How many sets of UVs a mesh can have.
pub const MAX_UV_SETS: usize = 4;

/// The values of one face corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub uvs: [Vec2; MAX_UV_SETS],
    /// Linear RGB, and how opaque it is. White if the mesh has no colours.
    pub color: Vec4,
}

impl Default for Corner {
    fn default() -> Self {
        Self { uvs: [Vec2::ZERO; MAX_UV_SETS], color: Vec4::ONE }
    }
}

impl From<Vec2> for Corner {
    fn from(uv: Vec2) -> Self {
        let mut corner = Self::default();
        corner.uvs[0] = uv;
        corner
    }
}

impl Corner {
    /// Adds up corners, each times its share. The shares should add up to one.
    pub fn mix(parts: impl IntoIterator<Item = (Self, f32)>) -> Self {
        let mut out = Self { color: Vec4::ZERO, ..Self::default() };
        for (corner, share) in parts {
            for (sum, uv) in out.uvs.iter_mut().zip(corner.uvs) {
                *sum += uv * share;
            }
            out.color += corner.color * share;
        }
        out
    }

    pub fn is_finite(&self) -> bool {
        self.color.is_finite() && self.uvs.iter().all(|uv| uv.is_finite())
    }
}

/// Which values the corners of a mesh have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CornerLayers {
    /// At least 1, at most [`MAX_UV_SETS`].
    pub uv_sets: usize,
    pub colors: bool,
}

impl Default for CornerLayers {
    fn default() -> Self {
        Self { uv_sets: 1, colors: false }
    }
}

/// What goes beyond the first set of UVs.
#[derive(Clone, Debug)]
pub(crate) struct MoreCorners {
    layers: CornerLayers,
    values: SecondaryMap<LoopId, Extra>,
}

#[derive(Clone, Copy, Debug)]
struct Extra {
    uvs: [Vec2; MAX_UV_SETS - 1],
    color: Vec4,
}

impl MoreCorners {
    pub fn heap_bytes(&self) -> usize {
        self.values.capacity() * (size_of::<Extra>() + 4)
    }
    pub fn remove(&mut self, l: LoopId) {
        self.values.remove(l);
    }
}

impl BMesh {
    pub fn corner_layers(&self) -> CornerLayers {
        self.more_corners.as_ref().map_or_else(CornerLayers::default, |m| m.layers)
    }

    /// Chooses which values the corners have. New ones start as zero, or white; those that are
    /// no longer wanted are gone.
    pub(crate) fn set_corner_layers(&mut self, layers: CornerLayers) {
        if layers == CornerLayers::default() {
            self.more_corners = None;
            return;
        }
        let values = self.more_corners.take().map(|m| m.values).unwrap_or_default();
        self.more_corners = Some(Box::new(MoreCorners { layers, values }));
        // What was hidden in a set that did not exist must not come back.
        let all: Vec<LoopId> = self.loops.keys().collect();
        for l in all {
            self.set_corner_values(l, self.corner_values(l));
        }
    }

    /// The UVs and colour of a face corner.
    pub fn corner_values(&self, l: LoopId) -> Corner {
        let mut out = Corner::from(self.loops[l].uv);
        if let Some(extra) = self.more_corners.as_ref().and_then(|m| m.values.get(l)) {
            out.uvs[1..].copy_from_slice(&extra.uvs);
            out.color = extra.color;
        }
        out
    }

    pub(crate) fn set_corner_values(&mut self, l: LoopId, corner: Corner) {
        let [uv, mut uvs @ ..] = corner.uvs;
        self.loops[l].uv = uv;
        if let Some(more) = &mut self.more_corners {
            uvs[more.layers.uv_sets - 1..].fill(Vec2::ZERO);
            let color = if more.layers.colors { corner.color } else { Vec4::ONE };
            more.values.insert(l, Extra { uvs, color });
        }
    }

    /// The mesh with one of its sets of UVs as the first one, to measure or show that set.
    pub fn with_uv_set(&self, set: usize) -> std::borrow::Cow<'_, Self> {
        if set == 0 || set >= self.corner_layers().uv_sets {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut mesh = self.clone();
        mesh.swap_uv_set(set);
        std::borrow::Cow::Owned(mesh)
    }

    /// Exchanges a set of UVs with the first one, so that code which only knows that one can
    /// work on any of them.
    pub(crate) fn swap_uv_set(&mut self, set: usize) {
        if set == 0 {
            return;
        }
        let all: Vec<LoopId> = self.loops.keys().collect();
        for l in all {
            let mut corner = self.corner_values(l);
            corner.uvs.swap(0, set);
            self.set_corner_values(l, corner);
        }
    }
}
