//! Distance fields: for each mesh a grid that says how far its points are from the surface. The
//! graphics device makes them from the trees for rays, when they are first needed. Meshes with
//! walls that are too thin for a grid have none, and rays use their trees.
//! Mirrors `/shaders/sdf_build.wgsl` and `/shaders/sdf_gi.wgsl`.

use std::collections::HashMap;
use std::ops::Range;

use aether_core::Aabb;
use bytemuck::{Pod, Zeroable};
use wgpu::ShaderStages;
use wgpu::util::DeviceExt;

use crate::meshlet::{Arena, MeshletStore, Placed};
use crate::pipelines::*;

/// Points along the longest side of a mesh.
pub const POINTS: u32 = 32;
/// Meshes that are measured in one frame, so that none takes long.
const AT_ONCE: u32 = 8;
/// Frames after which the field of an unused mesh is dropped.
const KEEP: u32 = 600;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Grid {
    low: [f32; 3],
    voxel: f32,
    size: [u32; 3],
    first: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Job {
    grid: Grid,
    root: u32,
    padding: [u32; 3],
}

impl Grid {
    /// Leaves room for one point around the mesh on all sides.
    fn around(bounds: &Aabb) -> Option<Self> {
        let extent = bounds.max - bounds.min;
        let voxel = extent.max_element() / (POINTS - 3) as f32;
        if !(voxel.is_finite() && voxel > 0.0) {
            return None;
        }
        // A little less than a whole number must not become one more.
        let size = (extent / voxel - 1e-3).ceil().max(aether_core::glam::Vec3::ZERO).as_uvec3() + 3;
        // What is left over goes to both sides.
        let low = bounds.center() - (size - 1).as_vec3() * 0.5 * voxel;
        Some(Self { low: low.into(), voxel, size: size.into(), first: 0 })
    }

    /// Numbers that hold its distances, two in each.
    fn words(&self) -> u64 {
        let [x, y, z] = self.size.map(u64::from);
        x.div_ceil(2) * y * z
    }
}

struct Field {
    /// Its number, and where its distances are.
    grid: Range<u64>,
    distances: Range<u64>,
    seen: u32,
}

/// The fields of all meshes in use.
pub struct SdfStore {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    grids: Arena,
    distances: Arena,
    /// By [`Placed::number`]. `None` for meshes that can have no field.
    fields: HashMap<u32, Option<Field>>,
    frame: u32,
    made: u32,
    waiting: bool,
    /// Changes whenever one of the buffers is replaced.
    pub generation: u32,
}

impl SdfStore {
    pub fn new(device: &wgpu::Device) -> Self {
        use entry::*;
        let types = [UNIFORM, READ, READ, READ_WRITE];
        let layout = bind_group_layout(device, "distance field", ShaderStages::COMPUTE, &types);
        let pipelines = pipeline_layout(device, "distance field", &[Some(&layout)]);
        Self {
            pipeline: compute_pipeline(device, &shader!(device, "sdf_build"), &pipelines, "main"),
            layout,
            grids: Arena::new(device, "distance field grids", size_of::<Grid>(), 1 << 6),
            // Grows when the first field is made, since most views need none.
            distances: Arena::new(device, "distance fields", 4, 1 << 8),
            fields: HashMap::new(),
            frame: 0,
            made: 0,
            waiting: false,
            generation: 0,
        }
    }

    pub fn begin(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        (self.made, self.waiting) = (0, false);
        let Self { fields, grids, distances, frame, .. } = self;
        fields.retain(|_, field| match field {
            Some(f) if frame.wrapping_sub(f.seen) > KEEP => {
                grids.release(f.grid.clone());
                distances.release(f.distances.clone());
                false
            }
            _ => true,
        });
    }

    /// Whether some meshes have no field yet, but not for long.
    pub fn is_preparing(&self) -> bool {
        self.waiting
    }

    pub fn bytes(&self) -> u64 {
        self.buffers().map(wgpu::Buffer::size).iter().sum()
    }

    /// Grids and distances.
    pub fn buffers(&self) -> [&wgpu::Buffer; 2] {
        [&self.grids.buffer, &self.distances.buffer]
    }

    /// The number of the grid of a mesh, which is made if there is none. Rays can do without.
    pub fn grid(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshes: &MeshletStore,
        mesh: &Placed,
    ) -> Option<u32> {
        if !mesh.is_thick {
            return None;
        }
        if let Some(field) = self.fields.get_mut(&mesh.number) {
            let field = field.as_mut()?;
            field.seen = self.frame;
            return Some(field.grid.start as u32);
        }
        if self.made == AT_ONCE {
            self.waiting = true;
            return None;
        }
        self.made += 1;
        let field = self.make(device, queue, meshes, mesh);
        let number = field.as_ref().map(|f| f.grid.start as u32);
        self.fields.insert(mesh.number, field);
        number
    }

    fn make(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshes: &MeshletStore,
        mesh: &Placed,
    ) -> Option<Field> {
        let mut grid = Grid::around(&mesh.bounds)?;
        let before = self.buffers().map(wgpu::Buffer::size);
        let distances = self.distances.reserve(device, queue, grid.words())?;
        grid.first = distances.start as u32;
        let Some(place) = self.grids.store(device, queue, &[grid]) else {
            self.distances.release(distances);
            return None;
        };
        if before != self.buffers().map(wgpu::Buffer::size) {
            self.generation += 1;
        }
        let job = Job { grid, root: mesh.ray.0, padding: [0; 3] };
        let job = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("distance field"),
            contents: bytemuck::bytes_of(&job),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let [nodes, triangles] = meshes.ray_buffers();
        let resources =
            [&job, nodes, triangles, &self.distances.buffer].map(|b| b.as_entire_binding());
        let bindings = bind_group(device, "distance field", &self.layout, &resources);
        // Goes ahead of the frame, like the copies that let buffers grow.
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bindings, &[]);
        let [x, y, z] = grid.size;
        pass.dispatch_workgroups(x.div_ceil(8), y.div_ceil(4), z.div_ceil(4));
        drop(pass);
        queue.submit([encoder.finish()]);
        Some(Field { grid: place, distances, seen: self.frame })
    }
}

#[cfg(test)]
mod tests {
    use aether_core::glam::{UVec3, Vec3};

    use super::*;

    #[test]
    fn grids_surround_their_mesh() {
        for extent in [Vec3::ONE, Vec3::new(1.0, 0.0, 1.0), Vec3::new(0.3, 7.0, 0.01)] {
            let bounds = Aabb { min: Vec3::ONE, max: Vec3::ONE + extent };
            let grid = Grid::around(&bounds).unwrap();
            let low = Vec3::from(grid.low);
            let high = low + (UVec3::from(grid.size) - 1).as_vec3() * grid.voxel;
            let room = Vec3::splat(grid.voxel * 0.99);
            assert!((bounds.min - low).cmpge(room).all(), "{extent}");
            assert!((high - bounds.max).cmpge(room).all(), "{extent}");
            assert_eq!(grid.size.iter().max(), Some(&POINTS));
            assert!(grid.size.iter().all(|&s| s >= 3));
        }
        assert_eq!(Grid::around(&Aabb { min: Vec3::ONE, max: Vec3::ONE }), None);
        assert_eq!(Grid::around(&Aabb::EMPTY), None);
    }
}
