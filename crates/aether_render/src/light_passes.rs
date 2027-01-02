//! Global illumination and volumetric fog: pipelines, and what each view binds to them.

use aether_core::GiMode;
use wgpu::{BindingResource, ShaderStages, TextureFormat, TextureView};

use crate::meshlet::MeshletPasses;
use crate::pipelines::*;
use crate::rays::RayScene;
use crate::renderer::Shared;
use crate::sdf::SdfStore;
use crate::target::HDR_FORMAT;

/// Reflected light, history and fog.
pub const LIGHT_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// Cells of the fog grid.
pub const FOG_CELLS: [u32; 3] = [160, 90, 64];
/// Cells of the grid that lights surfaces that light passes through.
pub const GLASS_CELLS: [u32; 3] = [32, 18, 24];
/// Bytes of a `Reservoir` in `/shaders/restir_gi.wgsl`.
const RESERVOIR: u64 = 64;

pub struct LightPasses {
    gbuffer_layout: wgpu::BindGroupLayout,
    ssgi_layout: wgpu::BindGroupLayout,
    reservoir_layout: wgpu::BindGroupLayout,
    ray_layout: wgpu::BindGroupLayout,
    /// The same, and distance fields.
    field_layout: wgpu::BindGroupLayout,
    denoise_layout: wgpu::BindGroupLayout,
    history_layout: wgpu::BindGroupLayout,
    surface_layout: wgpu::BindGroupLayout,
    apply_layout: wgpu::BindGroupLayout,
    cells_layout: wgpu::BindGroupLayout,
    fog_layout: wgpu::BindGroupLayout,
    glass_layout: wgpu::BindGroupLayout,
    ssgi: wgpu::ComputePipeline,
    sdf: wgpu::ComputePipeline,
    restir: [wgpu::ComputePipeline; 3],
    accumulate: wgpu::ComputePipeline,
    blurs: [wgpu::ComputePipeline; 3],
    apply: wgpu::RenderPipeline,
    scatter: wgpu::ComputePipeline,
    march: wgpu::ComputePipeline,
    fog: wgpu::RenderPipeline,
    /// Through the image, distance fields and triangles.
    glass: [wgpu::ComputePipeline; 3],
    pub rays: RayScene,
    pub fields: SdfStore,
    /// For what they were made, and the generations of the buffers.
    ray_bindings: Option<(wgpu::BindGroup, GiMode, [u32; 2])>,
}

impl LightPasses {
    pub fn new(device: &wgpu::Device, shared: &Shared) -> Self {
        use entry::*;
        let compute = ShaderStages::COMPUTE;
        let both = compute | ShaderStages::FRAGMENT;
        let written = write_texture(LIGHT_FORMAT);
        let layout = |label, stages, types: &[_]| bind_group_layout(device, label, stages, types);
        let gbuffer_layout = layout("g-buffer", both, &[DEPTH, COLOR, COLOR, COLOR]);
        let ssgi_layout = layout("screen-space light", compute, &[COLOR, written, written]);
        let reservoir_layout = layout("reservoirs", compute, &[READ, READ_WRITE, written, written]);
        let ray_layout = layout("ray scene", compute, &[READ; 4]);
        let field_layout = layout("ray scene with fields", compute, &[READ; 6]);
        let denoise_layout = layout("denoise", compute, &[COLOR, COLOR, written, written]);
        let history_layout = layout("light history", compute, &[COLOR, COLOR, COLOR, written]);
        let surface_layout = layout("lit surfaces", compute, &[COLOR]);
        let apply_layout = layout("reflected light", ShaderStages::FRAGMENT, &[COLOR, COLOR]);
        let written_volume = write_volume(LIGHT_FORMAT);
        let cells_layout = layout("fog cells", compute, &[VOLUME, FILTER, written_volume]);
        let fog_layout = layout("fog", ShaderStages::FRAGMENT, &[VOLUME, FILTER, DEPTH]);
        let glass_layout = layout(
            "light for transparent surfaces",
            compute,
            &[
                VOLUME,
                VOLUME,
                VOLUME,
                FILTER,
                written_volume,
                written_volume,
                written_volume,
                COLOR,
            ],
        );

        let frame = Some(&shared.frame_layout);
        let gbuffer = Some(&gbuffer_layout);
        let pipelines = |label, layouts: &[_]| pipeline_layout(device, label, layouts);
        let ssgi_pipelines = pipelines("ssgi", &[frame, gbuffer, Some(&ssgi_layout)]);
        let restir_pipelines =
            pipelines("restir", &[frame, gbuffer, Some(&reservoir_layout), Some(&ray_layout)]);
        let sdf_pipelines =
            pipelines("sdf", &[frame, gbuffer, Some(&ssgi_layout), Some(&field_layout)]);
        let accumulate_pipelines = pipelines(
            "accumulate",
            &[frame, gbuffer, Some(&denoise_layout), Some(&history_layout)],
        );
        let blur_pipelines =
            pipelines("blur", &[frame, gbuffer, Some(&denoise_layout), Some(&surface_layout)]);
        let apply_pipelines = pipelines("reflected light", &[frame, gbuffer, Some(&apply_layout)]);
        let cells_pipelines = pipelines("fog cells", &[frame, Some(&cells_layout)]);
        let fog_pipelines = pipelines("fog", &[frame, Some(&fog_layout)]);

        let glass = |shader, rays| {
            let layouts = [frame, gbuffer, Some(&glass_layout), rays];
            let layouts = &layouts[..if rays.is_some() { 4 } else { 3 }];
            let pipelines = pipelines("light for transparent surfaces", layouts);
            compute_pipeline(device, &shader, &pipelines, "main")
        };

        let restir_shader = shader!(device, "restir_gi");
        let denoise_shader = shader!(device, "gi_denoise");
        let fog_shader = shader!(device, "volumetric_froxel");
        let component = |src_factor, dst_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        };
        use wgpu::BlendFactor::{One, SrcAlpha, Zero};
        let in_front =
            wgpu::BlendState { color: component(One, SrcAlpha), alpha: component(Zero, One) };
        Self {
            ssgi: compute_pipeline(device, &shader!(device, "ssgi"), &ssgi_pipelines, "main"),
            sdf: compute_pipeline(device, &shader!(device, "sdf_gi"), &sdf_pipelines, "main"),
            restir: ["sample_and_reuse", "reuse_far", "reuse_near"]
                .map(|entry| compute_pipeline(device, &restir_shader, &restir_pipelines, entry)),
            accumulate: compute_pipeline(
                device,
                &denoise_shader,
                &accumulate_pipelines,
                "accumulate",
            ),
            blurs: ["blur_1", "blur_2", "blur_4"]
                .map(|entry| compute_pipeline(device, &denoise_shader, &blur_pipelines, entry)),
            apply: PipelineSpec {
                label: "reflected light",
                blend: Some(crate::meshlet::ADD),
                ..PipelineSpec::fullscreen(
                    &shader!(device, "gi_apply"),
                    &apply_pipelines,
                    &[HDR_FORMAT],
                )
            }
            .build(device),
            scatter: compute_pipeline(device, &fog_shader, &cells_pipelines, "scatter"),
            march: compute_pipeline(device, &fog_shader, &cells_pipelines, "march"),
            fog: PipelineSpec {
                label: "fog",
                blend: Some(in_front),
                ..PipelineSpec::fullscreen(
                    &shader!(device, "fog_apply"),
                    &fog_pipelines,
                    &[HDR_FORMAT],
                )
            }
            .build(device),
            glass: [
                glass(shader!(device, "glass_light_screen"), None),
                glass(shader!(device, "glass_light_sdf"), Some(&field_layout)),
                glass(shader!(device, "glass_light_triangles"), Some(&ray_layout)),
            ],
            gbuffer_layout,
            ssgi_layout,
            reservoir_layout,
            ray_layout,
            field_layout,
            denoise_layout,
            history_layout,
            surface_layout,
            apply_layout,
            cells_layout,
            fog_layout,
            glass_layout,
            rays: RayScene::default(),
            fields: SdfStore::new(device),
            ray_bindings: None,
        }
    }

    /// Uploads the instances that rays of a mode can hit.
    pub fn update_rays(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshlets: &MeshletPasses,
        mode: GiMode,
    ) {
        let moved = self.rays.upload(device, queue);
        let generations = [meshlets.store.generation, self.fields.generation];
        let fits = |(_, of, made): &(_, GiMode, _)| *of == mode && *made == generations;
        if moved || !self.ray_bindings.as_ref().is_some_and(fits) {
            self.ray_bindings = self.rays.buffers().map(|[tree, instances]| {
                let [nodes, triangles] = meshlets.store.ray_buffers();
                let [grids, distances] = self.fields.buffers();
                let all = [tree, instances, nodes, triangles, grids, distances];
                let all = all.map(|b| b.as_entire_binding());
                let bindings = if mode == GiMode::Sdf {
                    bind_group(device, "ray scene with fields", &self.field_layout, &all)
                } else {
                    bind_group(device, "ray scene", &self.ray_layout, &all[..4])
                };
                (bindings, mode, generations)
            });
        }
    }

    /// Finds the light that surfaces reflect onto each other, and smooths it.
    pub fn gather(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        views: &GiViews,
        parity: usize,
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("reflected light"),
            timestamp_writes: None,
        });
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(1, &views.gbuffer, &[]);
        let [x, y] = views.size.map(|s| s.div_ceil(8));
        match &views.source {
            Source::Screen(bindings) => {
                pass.set_pipeline(&self.ssgi);
                pass.set_bind_group(2, bindings, &[]);
                pass.dispatch_workgroups(x, y, 1);
            }
            Source::Fields(bindings) => {
                let Some((rays, ..)) = &self.ray_bindings else { return };
                pass.set_pipeline(&self.sdf);
                pass.set_bind_group(2, bindings, &[]);
                pass.set_bind_group(3, rays, &[]);
                pass.dispatch_workgroups(x, y, 1);
            }
            Source::Reservoirs(bindings) => {
                let Some((rays, ..)) = &self.ray_bindings else { return };
                pass.set_bind_group(3, rays, &[]);
                for (pipeline, bindings) in self.restir.iter().zip(&bindings[parity]) {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(2, bindings, &[]);
                    pass.dispatch_workgroups(x, y, 1);
                }
            }
        }
        let [accumulate, history] = &views.accumulate[parity];
        pass.set_pipeline(&self.accumulate);
        pass.set_bind_group(2, accumulate, &[]);
        pass.set_bind_group(3, history, &[]);
        pass.dispatch_workgroups(x, y, 1);
        pass.set_bind_group(3, &views.surfaces[parity], &[]);
        for (pipeline, bindings) in self.blurs.iter().zip(&views.blurs[parity]) {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(2, bindings, &[]);
            pass.dispatch_workgroups(x, y, 1);
        }
    }

    /// Whether there is something that rays of a mode can find light with.
    pub fn can_follow_rays(&self, mode: GiMode) -> bool {
        match mode {
            GiMode::Off | GiMode::Auto => false,
            GiMode::Ssgi => true,
            GiMode::Sdf | GiMode::Restir => {
                self.ray_bindings.as_ref().is_some_and(|(_, of, _)| *of == mode)
            }
        }
    }

    /// Finds the light that reaches surfaces that light passes through.
    pub fn gather_for_glass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        (gi, views): (&GiViews, &GlassLightViews),
        parity: usize,
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("light for transparent surfaces"),
            timestamp_writes: None,
        });
        let chosen = match &gi.source {
            Source::Screen(_) => 0,
            Source::Fields(_) => 1,
            Source::Reservoirs(_) => 2,
        };
        if chosen > 0 {
            let Some((rays, ..)) = &self.ray_bindings else { return };
            pass.set_bind_group(3, rays, &[]);
        }
        pass.set_pipeline(&self.glass[chosen]);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(1, &gi.gbuffer, &[]);
        pass.set_bind_group(2, &views.fill[parity], &[]);
        let [x, y, z] = GLASS_CELLS.map(|cells| cells.div_ceil(4));
        pass.dispatch_workgroups(x, y, z);
    }

    pub fn apply(&self, pass: &mut wgpu::RenderPass<'_>, views: &GiViews) {
        pass.set_pipeline(&self.apply);
        pass.set_bind_group(1, &views.gbuffer, &[]);
        pass.set_bind_group(2, &views.apply, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn fill_fog(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        views: &FogViews,
        parity: usize,
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("fog cells"),
            timestamp_writes: None,
        });
        let [x, y, z] = FOG_CELLS;
        pass.set_bind_group(0, frame, &[]);
        pass.set_pipeline(&self.scatter);
        pass.set_bind_group(1, &views.scatter[parity], &[]);
        pass.dispatch_workgroups(x.div_ceil(4), y.div_ceil(4), z.div_ceil(4));
        pass.set_pipeline(&self.march);
        pass.set_bind_group(1, &views.march[parity], &[]);
        pass.dispatch_workgroups(x.div_ceil(8), y.div_ceil(8), 1);
    }

    pub fn apply_fog(&self, pass: &mut wgpu::RenderPass<'_>, views: &FogViews) {
        pass.set_pipeline(&self.fog);
        pass.set_bind_group(1, &views.apply, &[]);
        pass.draw(0..3, 0..1);
    }
}

enum Source {
    Screen(wgpu::BindGroup),
    /// The same bindings.
    Fields(wgpu::BindGroup),
    /// For each pass, by parity of the frame.
    Reservoirs([[wgpu::BindGroup; 3]; 2]),
}

/// What global illumination binds in one view. Arrays of two go by parity of the frame.
pub struct GiViews {
    size: [u32; 2],
    gbuffer: wgpu::BindGroup,
    source: Source,
    accumulate: [[wgpu::BindGroup; 2]; 2],
    blurs: [[wgpu::BindGroup; 3]; 2],
    surfaces: [wgpu::BindGroup; 2],
    apply: wgpu::BindGroup,
    pub bytes: u64,
}

/// Textures of global illumination: pairs of diffuse and glossy light.
pub struct GiTextures<'a> {
    pub mode: GiMode,
    pub size: [u32; 2],
    /// Depth, normal, albedo and motion.
    pub gbuffer: [&'a TextureView; 4],
    pub color: &'a TextureView,
    pub raw: [TextureView; 2],
    /// Diffuse, glossy and surface, each written in even and odd frames.
    pub history: [[TextureView; 2]; 3],
    pub smooth: [[TextureView; 2]; 2],
}

impl GiViews {
    pub fn new(device: &wgpu::Device, passes: &LightPasses, t: &GiTextures<'_>) -> Self {
        let textures = |label, layout, views: &[&TextureView]| {
            let all: Vec<_> = views.iter().map(|v| BindingResource::TextureView(v)).collect();
            bind_group(device, label, layout, &all)
        };
        let [diffuse, glossy] = &t.raw;
        let mut bytes = 0;
        let source = if t.mode == GiMode::Restir {
            let size = u64::from(t.size[0]) * u64::from(t.size[1]) * RESERVOIR;
            let buffers: [wgpu::Buffer; 4] = std::array::from_fn(|_| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("reservoirs"),
                    size,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            });
            bytes = size * 4;
            let bind = |from: &wgpu::Buffer, to: &wgpu::Buffer| {
                bind_group(
                    device,
                    "reservoirs",
                    &passes.reservoir_layout,
                    &[
                        from.as_entire_binding(),
                        to.as_entire_binding(),
                        BindingResource::TextureView(diffuse),
                        BindingResource::TextureView(glossy),
                    ],
                )
            };
            // The first two hold the samples that frames hand on to each other.
            let [even, odd, far, near] = &buffers;
            Source::Reservoirs([
                [bind(odd, even), bind(even, far), bind(far, near)],
                [bind(even, odd), bind(odd, far), bind(far, near)],
            ])
        } else {
            let views = &[t.color, diffuse, glossy];
            let bindings = textures("screen-space light", &passes.ssgi_layout, views);
            if t.mode == GiMode::Sdf { Source::Fields(bindings) } else { Source::Screen(bindings) }
        };
        let [[a_diffuse, a_glossy], [b_diffuse, b_glossy]] = &t.smooth;
        let [d, g, s] = &t.history;
        let denoise =
            |views: [&TextureView; 4]| textures("denoise", &passes.denoise_layout, &views);
        Self {
            size: t.size,
            gbuffer: textures("g-buffer", &passes.gbuffer_layout, &t.gbuffer),
            source,
            accumulate: [0, 1].map(|now| {
                let old = 1 - now;
                [
                    denoise([diffuse, glossy, &d[now], &g[now]]),
                    textures(
                        "light history",
                        &passes.history_layout,
                        &[&d[old], &g[old], &s[old], &s[now]],
                    ),
                ]
            }),
            blurs: [0, 1].map(|now| {
                [
                    denoise([&d[now], &g[now], a_diffuse, a_glossy]),
                    denoise([a_diffuse, a_glossy, b_diffuse, b_glossy]),
                    denoise([b_diffuse, b_glossy, a_diffuse, a_glossy]),
                ]
            }),
            surfaces: [0, 1]
                .map(|now| textures("lit surfaces", &passes.surface_layout, &[&s[now]])),
            apply: textures("reflected light", &passes.apply_layout, &[a_diffuse, a_glossy]),
            bytes,
        }
    }
}

pub struct GlassLightViews {
    /// Red, green and blue, by parity of the frame.
    pub grids: [[TextureView; 3]; 2],
    fill: [wgpu::BindGroup; 2],
}

impl GlassLightViews {
    pub fn new(
        device: &wgpu::Device,
        passes: &LightPasses,
        shared: &Shared,
        grids: [[TextureView; 3]; 2],
        color: &TextureView,
    ) -> Self {
        let fill = [0, 1].map(|now| {
            let [[r, g, b], [new_r, new_g, new_b]] = [&grids[1 - now], &grids[now]];
            let view = BindingResource::TextureView;
            let sampler = BindingResource::Sampler(&shared.linear_sampler);
            let all = [
                view(r),
                view(g),
                view(b),
                sampler,
                view(new_r),
                view(new_g),
                view(new_b),
                view(color),
            ];
            bind_group(device, "light for transparent surfaces", &passes.glass_layout, &all)
        });
        Self { grids, fill }
    }
}

pub struct FogViews {
    pub finished: TextureView,
    scatter: [wgpu::BindGroup; 2],
    march: [wgpu::BindGroup; 2],
    apply: wgpu::BindGroup,
}

impl FogViews {
    pub fn new(
        device: &wgpu::Device,
        passes: &LightPasses,
        shared: &Shared,
        cells: &[TextureView; 2],
        finished: TextureView,
        depth: &TextureView,
    ) -> Self {
        let bind = |layout, from, last| {
            let sampler = BindingResource::Sampler(&shared.linear_sampler);
            let views = [from, last].map(BindingResource::TextureView);
            let [from, last] = views;
            bind_group(device, "fog", layout, &[from, sampler, last])
        };
        Self {
            scatter: [0, 1].map(|now| bind(&passes.cells_layout, &cells[1 - now], &cells[now])),
            march: [0, 1].map(|now| bind(&passes.cells_layout, &cells[now], &finished)),
            apply: bind(&passes.fog_layout, &finished, depth),
            finished,
        }
    }
}
