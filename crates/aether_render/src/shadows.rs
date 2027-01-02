//! Cascaded shadow maps: fitting them to the view, and drawing them.

use aether_core::Aabb;
use aether_core::glam::{Affine3A, Mat3, Mat4, Vec3, Vec4};
use wgpu::{BufferUsages, ShaderStages};

use crate::camera::CameraView;
use crate::gpu_types::VERTEX_LAYOUTS;
use crate::lamp_shadows::MAX_LAMP_VIEWS;
use crate::meshlet::MeshletPasses;
use crate::pipelines::*;

pub const MAX_CASCADES: usize = 4;
pub const SHADOW_MAP_SIZE: u32 = 2048;
pub const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Uniform buffer offsets must be multiples of this on every device.
const STRIDE: u64 = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cascades {
    pub count: usize,
    pub view_proj: [Mat4; MAX_CASCADES],
    /// View depth where each cascade ends.
    pub ends: [f32; MAX_CASCADES],
    /// World size of one texel.
    pub texels: [f32; MAX_CASCADES],
}

impl Cascades {
    /// Covers what the camera sees of `bounds`. `sun` points towards the sun.
    pub fn fit(camera: &CameraView, aspect: f32, sun: Vec3, bounds: &Aabb, count: usize) -> Self {
        if bounds.is_empty() {
            return Self::default();
        }
        let farthest = bounds
            .corners()
            .iter()
            .map(|c| (*c - camera.eye).dot(camera.forward()))
            .fold(0.0, f32::max)
            .min(camera.end().unwrap_or(f32::INFINITY));
        if farthest <= camera.near {
            return Self::default();
        }
        // In steps, so that the maps do not change size with every camera movement.
        let far = 1.2f32.powf(farthest.clamp(1.0, 1000.0).log(1.2).ceil());
        let near = camera.near.max(far * 0.005);

        let up = if sun.y.abs() > 0.99 { Vec3::X } else { Vec3::Y };
        let right = up.cross(sun).normalize();
        // Its rows are the axes of the light: right, up and towards the sun.
        let to_light = Mat3::from_cols(right, sun.cross(right), sun).transpose();
        let depths = bounds.corners().map(|c| (to_light * c).z);
        let top = depths.iter().copied().fold(f32::NEG_INFINITY, f32::max) + 0.1;
        let bottom = depths.iter().copied().fold(f32::INFINITY, f32::min) - 0.1;

        let half_height = camera.half_height(1.0);
        // Squared distance of a frustum corner from the axis, at a depth of 1. That of an
        // orthographic view is the same everywhere.
        let spread = half_height * half_height * (1.0 + aspect * aspect);
        let mut cascades = Self { count: count.min(MAX_CASCADES), ..Self::default() };
        let mut start = camera.near;
        for i in 0..cascades.count {
            let t = (i + 1) as f32 / cascades.count as f32;
            // Between even and logarithmic steps.
            let end = near * (far / near).powf(t) * 0.75 + (near + (far - near) * t) * 0.25;
            // The smallest sphere around this part of the frustum. Its size does not depend on
            // where the camera looks, which keeps shadow edges still while it turns.
            let (middle, radius) = if camera.is_flat() {
                ((start + end) * 0.5, (((end - start) * 0.5).powi(2) + spread).sqrt())
            } else {
                let middle = ((start + end) * 0.5 * (1.0 + spread)).min(end);
                (middle, ((end - middle).powi(2) + end * end * spread).sqrt())
            };
            let texel = 2.0 * radius / (SHADOW_MAP_SIZE - 4) as f32;
            // Moving in whole texels keeps them still while the camera moves.
            let center = to_light * (camera.eye + camera.forward() * middle);
            let (x, y) = ((center.x / texel).floor() * texel, (center.y / texel).floor() * texel);
            let reach = texel * SHADOW_MAP_SIZE as f32 * 0.5;
            let depth = top - bottom;
            let project = Mat4::from_cols(
                Vec4::new(1.0 / reach, 0.0, 0.0, 0.0),
                Vec4::new(0.0, 1.0 / reach, 0.0, 0.0),
                Vec4::new(0.0, 0.0, -1.0 / depth, 0.0),
                Vec4::new(-x / reach, -y / reach, top / depth, 1.0),
            );
            cascades.view_proj[i] = project * Mat4::from_mat3(to_light);
            cascades.ends[i] = end;
            cascades.texels[i] = texel;
            start = end;
        }
        cascades
    }
}

impl Cascades {
    /// Whether something with these world-space bounds can cast a shadow into a cascade.
    pub fn touches(&self, cascade: usize, bounds: &Aabb) -> bool {
        // The projection is parallel, so this is exact for boxes.
        let seen = bounds.transformed(&Affine3A::from_mat4(self.view_proj[cascade]));
        seen.min.x <= 1.0 && seen.max.x >= -1.0 && seen.min.y <= 1.0 && seen.max.y >= -1.0
    }
}

/// What drawing into the shadow maps takes.
pub struct ShadowPass {
    pub pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    pub bindings: wgpu::BindGroup,
    /// Draws the triangles that rays use.
    pub simple_pipeline: Option<wgpu::RenderPipeline>,
    /// Empties a part of a map.
    pub clear_pipeline: wgpu::RenderPipeline,
    /// Of a uniform that holds what a light sees.
    pub layout: wgpu::BindGroupLayout,
    triangle_layout: wgpu::BindGroupLayout,
    /// And the state of the store that these belong to.
    triangles: Option<(wgpu::BindGroup, u32)>,
}

impl ShadowPass {
    pub fn new(device: &wgpu::Device, with_meshlets: bool) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow views"),
            size: STRIDE * (MAX_CASCADES + MAX_LAMP_VIEWS) as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform,
                    offset: 0,
                    size: wgpu::BufferSize::new(size_of::<Mat4>() as u64),
                }),
            }],
        });
        let triangle_layout =
            bind_group_layout(device, "shadow triangles", ShaderStages::VERTEX, &[entry::READ]);
        let nearest = SHADOW_RULE;
        let always =
            DepthRule { compare: wgpu::CompareFunction::Always, slope_bias: 0.0, ..nearest };
        let build = |shader: &wgpu::ShaderModule, layouts: &[_], buffers: &[_], rule| {
            PipelineSpec {
                label: "shadow",
                fragment: None,
                buffers,
                depth: Some(rule),
                ..PipelineSpec::fullscreen(shader, &pipeline_layout(device, "shadow", layouts), &[])
            }
            .build(device)
        };
        let simple_pipeline = with_meshlets.then(|| {
            let [_, instances] = VERTEX_LAYOUTS;
            let layouts = [Some(&layout), Some(&triangle_layout)];
            build(&shader!(device, "shadow_simple"), &layouts, &[None, instances], nearest)
        });
        Self {
            pipeline: build(&shader!(device, "shadow"), &[Some(&layout)], &VERTEX_LAYOUTS, nearest),
            clear_pipeline: build(&shader!(device, "shadow_clear"), &[], &[], always),
            uniform,
            bindings,
            simple_pipeline,
            layout,
            triangle_layout,
            triangles: None,
        }
    }

    /// Follows the buffer with simplified triangles.
    pub fn update(&mut self, device: &wgpu::Device, meshlets: &MeshletPasses) {
        let generation = meshlets.store.generation;
        if self.triangles.as_ref().is_none_or(|(_, of)| *of != generation) {
            let [_, triangles] = meshlets.store.ray_buffers();
            let all = [triangles.as_entire_binding()];
            let group = bind_group(device, "shadow triangles", &self.triangle_layout, &all);
            self.triangles = Some((group, generation));
        }
    }

    pub fn triangles(&self) -> Option<&wgpu::BindGroup> {
        self.triangles.as_ref().map(|(group, _)| group)
    }

    pub fn write(&self, queue: &wgpu::Queue, cascades: &Cascades) {
        for (i, matrix) in cascades.view_proj[..cascades.count].iter().enumerate() {
            queue.write_buffer(&self.uniform, i as u64 * STRIDE, bytemuck::bytes_of(matrix));
        }
    }

    /// Writes what lies in the tiles that change.
    pub fn write_lamps(&self, queue: &wgpu::Queue, matrices: impl Iterator<Item = Mat4>) {
        for (i, matrix) in matrices.enumerate() {
            let offset = Self::lamp_offset(i).into();
            queue.write_buffer(&self.uniform, offset, bytemuck::bytes_of(&matrix));
        }
    }

    pub const fn offset(cascade: usize) -> u32 {
        cascade as u32 * STRIDE as u32
    }
    /// By the number of a tile.
    pub const fn lamp_offset(view: usize) -> u32 {
        Self::offset(MAX_CASCADES + view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(eye: Vec3, target: Vec3) -> CameraView {
        CameraView::looking_at(eye, target, 0.9, 0.1)
    }

    const BOUNDS: Aabb =
        Aabb { min: Vec3::new(-20.0, 0.0, -20.0), max: Vec3::new(20.0, 5.0, 20.0) };

    #[test]
    fn every_visible_point_falls_into_its_cascade() {
        let sun = Vec3::new(0.4, 0.8, 0.3).normalize();
        for (eye, target) in [
            (Vec3::new(0.0, 3.0, 25.0), Vec3::ZERO),
            (Vec3::new(5.0, 40.0, 1.0), Vec3::new(5.0, 0.0, 0.0)),
            (Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 1.0, 1.0)),
        ] {
            let camera = camera(eye, target);
            let view_proj = camera.view_proj(1.6);
            let cascades = Cascades::fit(&camera, 1.6, sun, &BOUNDS, 4);
            assert_eq!(cascades.count, 4);
            let mut seen = 0;
            for i in 0..4000u32 {
                let share = |step: u32| (i * step % 4001) as f32 / 4000.0;
                let size = BOUNDS.max - BOUNDS.min;
                let p = BOUNDS.min + size * Vec3::new(share(1), share(67), share(1009));
                let clip = view_proj * p.extend(1.0);
                if clip.w < camera.near || clip.x.abs() > clip.w || clip.y.abs() > clip.w {
                    continue;
                }
                seen += 1;
                let cascade = cascades.ends.iter().position(|end| clip.w < *end).unwrap();
                let place = cascades.view_proj[cascade].project_point3(p);
                assert!(place.x.abs() <= 1.0 && place.y.abs() <= 1.0, "{place} in {cascade}");
                assert!((0.0..=1.0).contains(&place.z), "{place}");
            }
            assert!(seen > 50);
        }
    }

    #[test]
    fn maps_move_in_whole_texels() {
        let sun = Vec3::new(0.4, 0.8, 0.3).normalize();
        let fit = |x: f32| {
            let eye = Vec3::new(x, 3.0, 25.0);
            Cascades::fit(&camera(eye, eye - Vec3::new(0.0, 0.1, 1.0)), 1.6, sun, &BOUNDS, 2)
        };
        let (a, b) = (fit(0.0), fit(0.37));
        assert_eq!(a.texels, b.texels);
        for i in 0..2 {
            let shift = (b.view_proj[i].w_axis - a.view_proj[i].w_axis) * 0.5;
            for moved in [shift.x, shift.y].map(|s| s * SHADOW_MAP_SIZE as f32) {
                assert!((moved - moved.round()).abs() < 0.02, "{moved} texels");
            }
        }
    }

    #[test]
    fn nothing_to_shadow_means_no_cascades() {
        let camera = camera(Vec3::new(0.0, 3.0, 60.0), Vec3::new(0.0, 3.0, 99.0));
        assert_eq!(Cascades::fit(&camera, 1.0, Vec3::Y, &BOUNDS, 4).count, 0);
        assert_eq!(Cascades::fit(&camera, 1.0, Vec3::Y, &Aabb::EMPTY, 4).count, 0);
    }
}
