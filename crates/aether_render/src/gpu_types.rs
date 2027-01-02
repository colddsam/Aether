//! Rust mirrors of the structs in `/shaders/common.wgsl` and of the vertex layouts.

use bytemuck::{Pod, Zeroable};

pub const CLUSTERS: [u32; 3] = [16, 9, 24];
/// Lights beyond this many are ignored. The sun does not count.
pub const MAX_POINT_LIGHTS: usize = 256;
/// Lights that can affect one cluster.
pub const MAX_CLUSTER_LIGHTS: usize = 31;
pub const CLUSTER_BUFFER_SIZE: u64 =
    (CLUSTERS[0] * CLUSTERS[1] * CLUSTERS[2]) as u64 * (MAX_CLUSTER_LIGHTS as u64 + 1) * 4;
pub const CULL_WORKGROUP: [u32; 3] = [4, 3, 4];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FrameUniform {
    pub view_proj: [[f32; 4]; 4],
    pub inv_view_proj: [[f32; 4]; 4],
    pub view: [[f32; 4]; 4],
    pub steady_view_proj: [[f32; 4]; 4],
    pub inv_steady_view_proj: [[f32; 4]; 4],
    pub previous_view_proj: [[f32; 4]; 4],
    pub shadow_view_proj: [[[f32; 4]; 4]; 4],
    pub cascade_ends: [f32; 4],
    pub shadow_texels: [f32; 4],
    pub camera: [f32; 4],
    pub viewport: [f32; 4],
    pub sun_direction: [f32; 4],
    pub sun_color: [f32; 4],
    pub zenith: [f32; 4],
    pub horizon: [f32; 4],
    pub ground: [f32; 4],
    pub counts: [u32; 4],
    pub jitter: [f32; 4],
    pub fog_color: [f32; 4],
    pub fog_shape: [f32; 4],
    pub projection: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct LampGpu {
    pub position_range: [f32; 4],
    /// The last number is the kind: 0 for a point, 1 for a spot, 2 for an area.
    pub color_kind: [f32; 4],
    /// Spot: where it shines, and the cosine at the edge of its cone. Area: half of its width as
    /// a vector, and its surface.
    pub first: [f32; 4],
    /// Spot: what the cosine has to be multiplied with for the soft edge. Area: half of its
    /// height as a vector, and 1 if it is round.
    pub second: [f32; 4],
    /// The first of its tiles with shadows, or below 0 without them: -1 if there was no room,
    /// and -2 if it casts none. Then how many it has, and the radius of a ball that makes
    /// shadows as soft.
    pub shadow: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Instance {
    /// Rows of the affine model matrix.
    pub model: [[f32; 4]; 3],
    pub base_color_metallic: [f32; 4],
    pub emissive_roughness: [f32; 4],
    /// `model` in the previous frame.
    pub previous: [[f32; 4]; 3],
    /// Where the second UVs and colours of the mesh are, counted from its vertices at rest, or 0
    /// without them; flags; the opacity, and where cut-out surfaces end.
    pub more: [u32; 4],
    /// For drawing with meshlets: the first one, their number, the number of meshlets of all
    /// instances before this one, and the material with flags. All 0 to draw without.
    pub links: [u32; 4],
    /// Where the vertices of a bent mesh are, counted from those of the mesh at rest: now, and
    /// in the previous frame. The other two hold the stamp of the shape that the view showed
    /// last, for the CPU.
    pub bent: [u32; 4],
}

/// Flag in `Instance::more`: the colours of the mesh tint the material.
pub const MESH_COLORS: u32 = 1;
/// The opacity is a share of the light. The last number of `Instance::more` is then one that
/// differs between objects, for their shadows.
pub const LETS_LIGHT_THROUGH: u32 = 2;
/// The far sides of the mesh show only through its near ones, and its normals point outwards. Only
/// told for surfaces that light passes through, in Tier 1 and 2.
pub const HIDES_BACK: u32 = 4;

/// What a few meshes have on top: the second UV and the colour of a vertex. Takes as much room as
/// a [`Vertex`], so that both can share a buffer.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct MoreVertex {
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub padding: [f32; 2],
}

const _: () = assert!(size_of::<MoreVertex>() == size_of::<Vertex>());

impl Instance {
    pub fn last_stamp(&self) -> u64 {
        u64::from(self.bent[2]) | u64::from(self.bent[3]) << 32
    }
}

/// Flags in `FrameUniform::counts`: later passes add reflected light, and glossy reflections.
pub const FLAG_GLOBAL_ILLUMINATION: u32 = 1;
pub const FLAG_GLOSSY: u32 = 2;
pub const FLAG_MIRRORS: u32 = 4;
/// Surfaces that light passes through find both in a grid, and add fog to themselves.
pub const FLAG_GLASS_LIGHT: u32 = 8;
pub const FLAG_FOG: u32 = 16;

/// Flag in `Instance::links`: triangles that face away from the camera are never visible.
pub const LINK_CLOSED: u32 = 0x10000;
/// Materials in `Instance::links`; 0 is the background.
pub const PLAIN_MATERIAL: u32 = 1;
pub const FIRST_GRAPH_MATERIAL: u32 = 2;
pub const MAX_MATERIAL: u32 = 0xffff;

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 7 => Float32x2];
const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 9] = wgpu::vertex_attr_array![
    2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4,
    8 => Float32x4, 9 => Float32x4, 10 => Float32x4, 14 => Uint32x4
];
const MORE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![12 => Float32x2, 13 => Float32x4];

const BEFORE_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![11 => Float32x3];

/// Where vertices were in the previous frame.
const BEFORE_LAYOUT: Option<wgpu::VertexBufferLayout<'static>> = Some(wgpu::VertexBufferLayout {
    array_stride: size_of::<Vertex>() as u64,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &BEFORE_ATTRIBUTES,
});

pub const VERTEX_LAYOUTS: [Option<wgpu::VertexBufferLayout<'static>>; 2] = [
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRIBUTES,
    }),
    Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<Instance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRIBUTES,
    }),
];

/// For shaders that evaluate materials and write motion.
pub const MATERIAL_LAYOUTS: [Option<wgpu::VertexBufferLayout<'static>>; 4] = {
    let [vertices, instances] = VERTEX_LAYOUTS;
    let more = wgpu::VertexBufferLayout {
        array_stride: size_of::<MoreVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &MORE_ATTRIBUTES,
    };
    [vertices, instances, BEFORE_LAYOUT, Some(more)]
};
