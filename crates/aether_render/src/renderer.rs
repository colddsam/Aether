//! Pipelines and the frame, which runs the passes of the view's render graph.

use aether_core::asset::SurfaceMode;
#[cfg(feature = "editing")]
use aether_core::dcc::sculpt::SculptSurface;
use aether_core::glam::{Mat4, Vec3};
use aether_core::mesh::primitive_mesh;
use aether_core::{DebugView, EntityId, GiMode, GraphId, Primitive, RenderTier, Scene};
use thiserror::Error;
use wgpu::util::DeviceExt;
use wgpu::{BufferUsages, ShaderStages};

use crate::camera::CameraView;
use crate::extract::{Batches, Clear, Cover, Extracted, MeshKey, affine, largest_scale};
use crate::glass::{GlassLists, GlassPasses};
use crate::gpu_types::*;
use crate::graph::Textures;
use crate::graph_store::GraphStore;
use crate::lamp_shadows::{Caster, LAMP_VIEW_BYTES, LampShadows, MAX_LAMP_VIEWS, Seen, sum_of};
use crate::light_passes::LightPasses;
use crate::mesh_store::MeshStore;
use crate::meshlet::*;
#[cfg(feature = "editing")]
use crate::overlay::{EditOverlay, OverlayStore, WeightOverlay};
use crate::pipelines::*;
use crate::profiler::{PassTime, Profiler};
use crate::shadows::{Cascades, SHADOW_FORMAT, ShadowPass};
use crate::splats::SplatPasses;
use crate::target::*;
use crate::tier::runs_meshlets;

#[derive(Debug, Error)]
#[error("this graphics device cannot run Aether: it lacks compute shaders (WebGPU is required)")]
pub struct UnsupportedDevice;

pub struct FrameInput<'a> {
    pub scene: &'a Scene,
    pub camera: CameraView,
    /// Outlined together with its descendants.
    pub selected: Option<EntityId>,
    pub show_grid: bool,
    /// An entity that is being sculpted, drawn with this surface instead of its mesh.
    #[cfg(feature = "editing")]
    pub sculpted: Option<(EntityId, &'a SculptSurface)>,
    /// Editing marks on one mesh.
    #[cfg(feature = "editing")]
    pub overlay: Option<EditOverlay>,
}

impl<'a> FrameInput<'a> {
    /// Only the scene, without anything that belongs to an editor.
    pub fn game(scene: &'a Scene, camera: CameraView) -> Self {
        Self {
            scene,
            camera,
            selected: None,
            show_grid: false,
            #[cfg(feature = "editing")]
            sculpted: None,
            #[cfg(feature = "editing")]
            overlay: None,
        }
    }

    fn sculpted_entity(&self) -> Option<EntityId> {
        #[cfg(feature = "editing")]
        return self.sculpted.map(|(id, _)| id);
        #[cfg(not(feature = "editing"))]
        None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub draw_calls: u32,
    pub triangles: u64,
    pub instances: u32,
    pub point_lights: u32,
    /// Lights in view that should cast shadows, but for which there was no room.
    pub lights_without_shadow: u32,
    /// Parts of the shadow maps of lights that were drawn again, since something in them changed.
    pub shadow_tiles_drawn: u32,
    /// Meshlets in Tier 1 and 2, from a few frames ago.
    pub meshlets_drawn: u32,
    pub meshlets_culled: u32,
    /// Gaussian splats in visible captures, and those the device has no room for.
    pub splats: u32,
    pub splats_left_out: u32,
    /// Whether surfaces that light passes through are sorted in each pixel. Some devices can only
    /// sort whole objects.
    pub sorts_pixels: bool,
    /// Pixels of such surfaces that there was no room to sort, from a few frames ago.
    pub pixels_left_unsorted: u32,
}

/// Graphics memory of one kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryUse {
    pub name: &'static str,
    pub bytes: u64,
}

/// Where a primitive lives in the shared vertex and index buffers.
#[derive(Clone, Copy, Default)]
struct MeshRange {
    base_vertex: i32,
    first_index: u32,
    index_count: u32,
}

/// Pipelines that draw into the scene's colour attachments.
struct ScenePipelines {
    mesh: wgpu::RenderPipeline,
    /// Replaces material graphs that do not compile.
    error: wgpu::RenderPipeline,
    sky: wgpu::RenderPipeline,
    grid: wgpu::RenderPipeline,
}

/// What draws surfaces that do not hide everything behind them. Pipelines are built when a
/// scene first has such a surface.
struct ClearPasses {
    shaders: ScenePair<wgpu::ShaderModule>,
    layout: wgpu::PipelineLayout,
    shadow_layout: wgpu::PipelineLayout,
    /// By [`SceneTargets`], where pixels can be sorted.
    kept_layouts: Option<[wgpu::PipelineLayout; SceneTargets::COUNT]>,
    /// By [`Look`] and [`SceneTargets`], for materials without nodes.
    plain: [[Option<wgpu::RenderPipeline>; SceneTargets::COUNT]; Look::COUNT],
    /// Replaces blended material graphs that do not compile.
    /// Sorted by object, and by pixel.
    error: [[Option<wgpu::RenderPipeline>; SceneTargets::COUNT]; 2],
    /// The frame without shadow maps, for materials that are drawn into those.
    unshadowed: wgpu::BindGroup,
}

struct ScenePair<T> {
    mesh: T,
    error: T,
}

impl ClearPasses {
    fn prepare(
        &mut self,
        device: &wgpu::Device,
        targets: SceneTargets,
        meshes: &Batches,
        sorted: bool,
    ) {
        let index = targets.index();
        let Self { shaders, layout, shadow_layout, kept_layouts, plain, error, .. } = self;
        let (cut, blended) = (meshes.cut(), meshes.blended());
        let mut build = |look: Look| {
            let layout = match (look, &*kept_layouts) {
                (Look::CutShadow, _) => &*shadow_layout,
                (Look::Kept, Some(layouts)) => &layouts[index],
                _ => &*layout,
            };
            plain[look as usize][index].get_or_insert_with(|| {
                let samples = (look, targets) == (Look::Kept, SceneTargets::Msaa);
                let code = include_str!(concat!(env!("OUT_DIR"), "/mesh.wgsl"));
                let samples = samples.then(|| samples_shader(device, code));
                mesh_pipeline(
                    device,
                    samples.as_ref().unwrap_or(&shaders.mesh),
                    layout,
                    targets,
                    look,
                )
            });
        };
        if cut.iter().any(|c| c.graph.is_none()) {
            [Look::Cut, Look::CutShadow].into_iter().for_each(&mut build);
        }
        if blended.iter().any(|c| c.graph.is_none()) {
            Look::of(SurfaceMode::Blend, sorted).iter().copied().for_each(&mut build);
        }
        if blended.iter().any(|c| c.graph.is_some()) {
            let (layout, look) = match kept_layouts.as_ref().filter(|_| sorted) {
                Some(layouts) => (&layouts[index], Look::Kept),
                None => (&*layout, Look::Near),
            };
            error[usize::from(sorted)][index].get_or_insert_with(|| {
                let samples = (look, targets) == (Look::Kept, SceneTargets::Msaa);
                let code = include_str!(concat!(env!("OUT_DIR"), "/mesh_error.wgsl"));
                let samples = samples.then(|| samples_shader(device, code));
                let shader = samples.as_ref().unwrap_or(&shaders.error);
                mesh_pipeline(device, shader, layout, targets, look)
            });
        }
    }
}

/// What the views need to bind their textures.
pub(crate) struct Shared {
    pub frame_layout: wgpu::BindGroupLayout,
    pub taa_layout: wgpu::BindGroupLayout,
    pub composite_layout: wgpu::BindGroupLayout,
    pub debug_layout: wgpu::BindGroupLayout,
    pub frame_buffer: wgpu::Buffer,
    pub light_buffer: wgpu::Buffer,
    pub cluster_buffer: wgpu::Buffer,
    pub shadow_sampler: wgpu::Sampler,
    pub linear_sampler: wgpu::Sampler,
}

pub struct Renderer {
    shared: Shared,
    /// By [`SceneTargets`].
    scene_pipelines: [ScenePipelines; SceneTargets::COUNT],
    shadow_pass: ShadowPass,
    taa_pipeline: wgpu::RenderPipeline,
    mask_pipeline: wgpu::RenderPipeline,
    #[cfg_attr(not(feature = "editing"), expect(dead_code, reason = "only editing marks need it"))]
    steady_depth_pipeline: wgpu::RenderPipeline,
    /// Counts triangles of meshes without meshlets.
    layers_pipeline: wgpu::RenderPipeline,
    /// By [`DebugView`], without `Lit`.
    debug_pipelines: [wgpu::RenderPipeline; 5],
    /// Where the device can run them.
    meshlets: Option<MeshletPasses>,
    light_passes: Option<LightPasses>,
    splats: SplatPasses,
    /// Where the device can sort pixels.
    glass: Option<GlassPasses>,
    /// See [`Self::simplify_up_to`].
    tolerance: f32,
    /// Where the device can measure time.
    profiler: Option<Profiler>,
    composite_pipeline: wgpu::RenderPipeline,
    cull_pipeline: wgpu::ComputePipeline,
    cull_bindings: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    mesh_ranges: [MeshRange; Primitive::ALL.len()],
    instance_buffer: wgpu::Buffer,
    /// What goes into it, kept to use its memory again.
    instances: Vec<Instance>,
    instance_capacity: usize,
    /// Bindings of the instance buffer are out of date.
    instances_moved: bool,
    extracted: Extracted,
    cascades: Cascades,
    casters: Vec<Caster>,
    mesh_store: MeshStore,
    graph_store: GraphStore,
    clear: ClearPasses,
    #[cfg(feature = "editing")]
    overlay_store: OverlayStore,
    #[cfg(feature = "editing")]
    weights: Option<WeightOverlay>,
    max_texture_size: u32,
}

/// Which pipelines to draw meshes with.
#[derive(Clone, Copy)]
enum Materials {
    /// The one that is already set, as for depth.
    None,
    /// The same, without what is drawn with meshlets.
    Unlinked,
    /// Also without that.
    Shaded(SceneTargets),
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, UnsupportedDevice> {
        let limits = device.limits();
        if limits.max_compute_workgroups_per_dimension == 0
            || limits.max_storage_buffers_per_shader_stage < 2
        {
            return Err(UnsupportedDevice);
        }

        use entry::*;
        let shaded = ShaderStages::FRAGMENT | ShaderStages::COMPUTE;
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame"),
            entries: &[
                binding(0, shaded | ShaderStages::VERTEX, UNIFORM),
                binding(1, shaded, READ),
                binding(2, shaded, READ),
                binding(3, shaded, DEPTH_ARRAY),
                binding(4, shaded, COMPARE),
                binding(5, shaded, DEPTH),
                binding(6, shaded, UNIFORM),
            ],
        });
        let cull_layout = bind_group_layout(
            device,
            "cluster cull",
            ShaderStages::COMPUTE,
            &[UNIFORM, READ, READ_WRITE],
        );
        let taa_layout = bind_group_layout(
            device,
            "anti-aliasing",
            ShaderStages::FRAGMENT,
            &[COLOR, DEPTH, COLOR, COLOR, FILTER],
        );
        let composite_layout =
            bind_group_layout(device, "composite", ShaderStages::FRAGMENT, &[COLOR, COLOR]);
        let debug_layout = bind_group_layout(
            device,
            "debug view",
            ShaderStages::FRAGMENT,
            &[INTEGER, DEPTH, COLOR, EXACT, COLOR],
        );

        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let linear = wgpu::FilterMode::Linear;
        let sampler = |label, compare| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                mag_filter: linear,
                min_filter: linear,
                compare,
                ..Default::default()
            })
        };
        let shared = Shared {
            frame_buffer: buffer("frame", size_of::<FrameUniform>() as u64, BufferUsages::UNIFORM),
            light_buffer: buffer(
                "point lights",
                (MAX_POINT_LIGHTS * size_of::<LampGpu>()) as u64,
                BufferUsages::STORAGE,
            ),
            cluster_buffer: buffer("clusters", CLUSTER_BUFFER_SIZE, BufferUsages::STORAGE),
            shadow_sampler: sampler("shadow", Some(wgpu::CompareFunction::LessEqual)),
            linear_sampler: sampler("linear", None),
            frame_layout,
            taa_layout,
            composite_layout,
            debug_layout,
        };
        let cull_bindings = bind_group(
            device,
            "cluster cull",
            &cull_layout,
            &[
                shared.frame_buffer.as_entire_binding(),
                shared.light_buffer.as_entire_binding(),
                shared.cluster_buffer.as_entire_binding(),
            ],
        );

        let scene_layout = pipeline_layout(device, "scene", &[Some(&shared.frame_layout)]);
        let cull_pipeline = compute_pipeline(
            device,
            &shader!(device, "cluster_cull"),
            &pipeline_layout(device, "cluster cull", &[Some(&cull_layout)]),
            "cull",
        );

        let mesh_shader = shader!(device, "mesh");
        let error_shader = shader!(device, "mesh_error");
        let sky_shader = shader!(device, "sky");
        let grid_shader = shader!(device, "grid");
        let scene_pipelines = SceneTargets::ALL.map(|targets| {
            let background = |shader, label, compare, blend| {
                PipelineSpec {
                    label,
                    color_only: true,
                    depth: DepthRule::test(compare),
                    blend,
                    samples: targets.samples(),
                    ..PipelineSpec::fullscreen(shader, &scene_layout, targets.formats())
                }
                .build(device)
            };
            // The sky passes only where nothing was drawn: depth is still cleared to 0.
            let behind = wgpu::CompareFunction::GreaterEqual;
            let alpha = Some(wgpu::BlendState::ALPHA_BLENDING);
            ScenePipelines {
                mesh: mesh_pipeline(device, &mesh_shader, &scene_layout, targets, Look::Solid),
                error: mesh_pipeline(device, &error_shader, &scene_layout, targets, Look::Solid),
                sky: background(&sky_shader, "sky", behind, None),
                grid: background(&grid_shader, "grid", wgpu::CompareFunction::Greater, alpha),
            }
        });
        let mask_pipeline = PipelineSpec {
            label: "selection mask",
            vertex: "steady",
            fragment: Some("mask"),
            buffers: &VERTEX_LAYOUTS,
            ..PipelineSpec::fullscreen(&mesh_shader, &scene_layout, &[MASK_FORMAT])
        }
        .build(device);
        let steady_depth_pipeline = PipelineSpec {
            label: "steady depth",
            vertex: "steady",
            fragment: None,
            buffers: &VERTEX_LAYOUTS,
            depth: DepthRule::NEAREST,
            ..PipelineSpec::fullscreen(&mesh_shader, &scene_layout, &[])
        }
        .build(device);
        let taa_pipeline = PipelineSpec {
            label: "anti-aliasing",
            ..PipelineSpec::fullscreen(
                &shader!(device, "taa"),
                &pipeline_layout(
                    device,
                    "anti-aliasing",
                    &[Some(&shared.frame_layout), Some(&shared.taa_layout)],
                ),
                &[HDR_FORMAT],
            )
        }
        .build(device);
        let composite_pipeline = PipelineSpec {
            label: "composite",
            ..PipelineSpec::fullscreen(
                &shader!(device, "composite"),
                &pipeline_layout(
                    device,
                    "composite",
                    &[Some(&shared.frame_layout), Some(&shared.composite_layout)],
                ),
                &[OUTPUT_FORMAT],
            )
        }
        .build(device);

        let layers_pipeline = PipelineSpec {
            label: "overdraw",
            fragment: Some("mask"),
            buffers: &MATERIAL_LAYOUTS,
            blend: Some(ADD),
            ..PipelineSpec::fullscreen(&mesh_shader, &scene_layout, &[LAYERS_FORMAT])
        }
        .build(device);
        let debug_shader = shader!(device, "debug_view");
        let layouts = [Some(&shared.frame_layout), Some(&shared.debug_layout)];
        let layout = pipeline_layout(device, "debug view", &layouts);
        let entries = ["meshlet_view", "triangle_view", "overdraw_view", "hiz_view", "normal_view"];
        let debug_pipelines = entries.map(|entry| {
            PipelineSpec {
                label: entry,
                fragment: Some(entry),
                ..PipelineSpec::fullscreen(&debug_shader, &layout, &[OUTPUT_FORMAT])
            }
            .build(device)
        });
        let meshlets = runs_meshlets(device).then(|| MeshletPasses::new(device, &shared));
        let light_passes = meshlets.as_ref().map(|_| LightPasses::new(device, &shared));

        let shadow_pass = ShadowPass::new(device, meshlets.is_some());
        let frame_layout = Some(&shared.frame_layout);
        let clear = ClearPasses {
            shadow_layout: pipeline_layout(
                device,
                "cut-out shadow",
                &[frame_layout, None, Some(&shadow_pass.layout)],
            ),
            shaders: ScenePair { mesh: mesh_shader, error: error_shader },
            layout: scene_layout,
            kept_layouts: None,
            plain: Default::default(),
            error: Default::default(),
            unshadowed: unshadowed(device, &shared),
        };

        let glass = GlassPasses::new(device, &shared);
        let clear = ClearPasses {
            kept_layouts: glass.as_ref().map(|glass| {
                glass.layouts.each_ref().map(|layout| {
                    let layouts = [Some(&shared.frame_layout), None, Some(layout)];
                    pipeline_layout(device, "kept mesh", &layouts)
                })
            }),
            ..clear
        };

        let (vertex_buffer, index_buffer, mesh_ranges) = upload_primitives(device);
        let instance_capacity = 256;
        Ok(Self {
            scene_pipelines,
            graph_store: GraphStore::new(
                device,
                queue,
                &shared.frame_layout,
                &shadow_pass.layout,
                glass.as_ref().map(|glass| &glass.layouts),
                meshlets.as_ref(),
            ),
            shadow_pass,
            clear,
            taa_pipeline,
            mask_pipeline,
            steady_depth_pipeline,
            layers_pipeline,
            debug_pipelines,
            composite_pipeline,
            cull_pipeline,
            cull_bindings,
            vertex_buffer,
            index_buffer,
            mesh_ranges,
            instance_buffer: create_instance_buffer(device, instance_capacity),
            instances: Vec::new(),
            instance_capacity,
            instances_moved: true,
            extracted: Extracted::default(),
            cascades: Cascades::default(),
            casters: Vec::new(),
            mesh_store: MeshStore::default(),
            meshlets,
            light_passes,
            splats: SplatPasses::new(device, &shared),
            glass,
            tolerance: TOLERANCE,
            profiler: Profiler::new(device, queue),
            #[cfg(feature = "editing")]
            weights: None,
            #[cfg(feature = "editing")]
            overlay_store: OverlayStore::new(
                device,
                &shader!(device, "overlay"),
                &shared.frame_layout,
            ),
            max_texture_size: limits.max_texture_dimension_2d,
            shared,
        })
    }

    /// Creates the textures for a view; the size is clamped to what the device supports.
    pub fn create_target(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
        settings: ViewSettings,
    ) -> ViewTarget {
        self.view(device, size, settings, Textures::default(), None)
    }

    /// Changes the size or settings of a view, keeping the textures that still fit.
    pub fn change_target(
        &self,
        device: &wgpu::Device,
        target: &mut ViewTarget,
        size: [u32; 2],
        settings: ViewSettings,
    ) {
        let old = std::mem::take(&mut target.textures);
        let blank = LampShadows::new(device, settings.tier);
        let lamp_shadows = std::mem::replace(&mut target.lamp_shadows, blank);
        *target = self.view(device, size, settings, old, Some(lamp_shadows));
    }

    fn view(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
        mut settings: ViewSettings,
        old: Textures,
        lamp_shadows: Option<LampShadows>,
    ) -> ViewTarget {
        let size = size.map(|s| s.clamp(1, self.max_texture_size));
        if self.meshlets.is_none() {
            settings.tier = RenderTier::Tier0;
        }
        if !settings.debug.works_in(settings.tier) {
            settings.debug = DebugView::Lit;
        }
        let passes = self.meshlets.as_ref().zip(self.light_passes.as_ref());
        ViewTarget::new(device, &self.shared, passes, size, settings, old, lamp_shadows)
    }

    /// Graphics memory that the renderer and a view of it use. Drivers use some more.
    pub fn memory(&self, target: &ViewTarget) -> [MemoryUse; 6] {
        let meshes = self.vertex_buffer.size()
            + self.index_buffer.size()
            + self.instance_buffer.size()
            + self.mesh_store.bytes();
        let fields = self.light_passes.as_ref().map_or(0, |l| l.fields.bytes());
        let meshlets = self.meshlets.as_ref().map_or(0, MeshletPasses::bytes) + fields;
        [
            ("Viewport images", target.texture_bytes()),
            ("Meshes", meshes),
            ("Meshlets and ray tracing", meshlets),
            ("Material images", self.graph_store.texture_bytes()),
            ("Splats", self.splats.bytes()),
            ("Transparent surfaces", target.glass.as_ref().map_or(0, GlassLists::bytes)),
        ]
        .map(|(name, bytes)| MemoryUse { name, bytes })
    }

    /// For how many surfaces that light passes through a view has room, for each pixel on
    /// average. `None` stands for the usual number. With 0, whole objects are sorted instead of
    /// pixels, as on devices that cannot do better.
    pub fn sort_layers(&mut self, layers: Option<u32>) {
        self.glass.iter_mut().for_each(|glass| glass.set_layers(layers));
    }

    /// By how many pixels simplified meshes may look different in Tier 2. `None` stands for the
    /// usual number, and 0 for full detail.
    pub fn simplify_up_to(&mut self, pixels: Option<f32>) {
        self.tolerance = pixels.unwrap_or(TOLERANCE);
    }

    /// How long the device takes for each pass, or `None` if it cannot tell. Results are a few
    /// frames old.
    pub fn pass_times(&self) -> Option<&[PassTime]> {
        self.profiler.as_ref().map(Profiler::times)
    }

    /// Colours a mesh by the weights of a bone in all frames from now on, until this is called
    /// with something else.
    #[cfg(feature = "editing")]
    pub fn show_weights(&mut self, weights: Option<WeightOverlay>) {
        self.weights = weights;
    }

    /// Whether some meshes will soon be drawn with meshlets, but are not yet.
    pub fn is_preparing(&self) -> bool {
        self.meshlets.as_ref().is_some_and(|m| m.store.is_preparing())
            || self.light_passes.as_ref().is_some_and(|l| l.fields.is_preparing())
    }

    /// Records one frame. Render to at most one target per submission: the frame's uniforms
    /// and instances are shared between targets.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &mut ViewTarget,
        input: &FrameInput<'_>,
    ) -> FrameStats {
        let previous = &mut target.previous_transforms;
        self.extracted.update(input.scene, input.selected, previous, &input.camera);
        self.mesh_store.update(device, queue, input.scene, input.sculpted_entity());
        #[cfg(feature = "editing")]
        if let Some((id, surface)) = input.sculpted {
            self.mesh_store.update_sculpted(device, queue, id, surface);
        }
        let targets = target.settings.scene_targets();
        let with_meshlets = target.settings.meshlets();
        let glass = self.glass.as_ref().filter(|glass| glass.is_on(targets));
        let sorted = glass.is_some();
        self.graph_store.update(device, queue, input.scene, targets, (with_meshlets, sorted));
        self.clear.prepare(device, targets, &self.extracted.meshes, sorted);
        let shows_glass =
            !self.extracted.meshes.blended().is_empty() && target.settings.debug == DebugView::Lit;
        match glass.filter(|_| shows_glass) {
            Some(glass) => glass.prepare(device, &self.shared, target),
            None if !sorted => target.glass = None,
            None => {}
        }
        if with_meshlets {
            self.link(device, queue, target, input);
        }
        #[cfg(feature = "editing")]
        self.overlay_store.update(device, queue, input.scene, input.overlay, self.weights);
        let view_proj = self.upload(device, queue, target, input);
        let matrices = [view_proj, target.previous_view_proj.unwrap_or(view_proj)];
        let previous = &mut target.previous_splats;
        self.splats.update(device, queue, input.scene, previous, matrices, target.size);

        let mut stats = FrameStats {
            instances: self.extracted.meshes.len() as u32,
            point_lights: self.extracted.lights.len() as u32,
            lights_without_shadow: target.lamp_shadows.left_out,
            shadow_tiles_drawn: target.lamp_shadows.redraws.len() as u32,
            splats: self.splats.total(),
            splats_left_out: self.splats.left_out,
            sorts_pixels: sorted,
            pixels_left_unsorted: self.lists(target).map_or(0, |(_, lists)| lists.left_out),
            ..FrameStats::default()
        };
        if let Some(meshlets) = self.meshlets.as_ref().filter(|_| with_meshlets) {
            let drawn = meshlets.stats;
            stats.triangles = u64::from(drawn.triangles);
            (stats.meshlets_drawn, stats.meshlets_culled) = (drawn.drawn, drawn.culled);
        }
        // Taken out and put back, because running passes borrows the renderer.
        let mut profiler = self.profiler.take();
        profiler.iter_mut().for_each(Profiler::begin);
        for &pass in target.graph.passes() {
            profiler.iter_mut().for_each(|p| p.mark(encoder, pass.name()));
            self.run(pass, encoder, target, input, &mut stats);
        }
        profiler.iter_mut().for_each(|p| p.finish(encoder));
        self.profiler = profiler;
        if let Some(meshlets) = self.meshlets.as_ref().filter(|_| with_meshlets) {
            meshlets.read_statistics(encoder);
        }
        let found = self.finds_glass_light(target);
        target.glass_frames = if found { target.glass_frames + 1 } else { 0 };
        target.previous_view_proj = Some(view_proj);
        target.frame += 1;
        stats
    }

    /// What sorts the pixels of surfaces that light passes through, if the frame has any.
    fn lists<'a>(&'a self, target: &'a ViewTarget) -> Option<(&'a GlassPasses, &'a GlassLists)> {
        let targets = target.settings.scene_targets();
        let glass = self.glass.as_ref().filter(|glass| glass.is_on(targets))?;
        let lists = target.glass.as_ref()?;
        (!self.extracted.meshes.blended().is_empty()).then_some((glass, lists))
    }

    /// Whether such surfaces get reflected light in this frame.
    fn finds_glass_light(&self, target: &ViewTarget) -> bool {
        let mode = target.settings.gi_in_use();
        let can = self.light_passes.as_ref().is_some_and(|light| light.can_follow_rays(mode));
        can && target.attachments.glass_light.is_some() && self.lists(target).is_some()
    }

    /// Finds the meshlets of every instance.
    fn link(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &ViewTarget,
        input: &FrameInput<'_>,
    ) {
        let Some(meshlets) = &mut self.meshlets else { return };
        let mode = target.settings.gi_in_use();
        let mut light =
            self.light_passes.as_mut().filter(|_| matches!(mode, GiMode::Restir | GiMode::Sdf));
        if let Some(light) = &mut light {
            light.rays.clear();
            light.fields.begin();
        }
        meshlets.begin();
        let sculpted = input.sculpted_entity();
        meshlets.store.update(device, queue, input.scene, sculpted, light.is_some());
        let levels = target.settings.tier == RenderTier::Tier2;
        let mesh_store = &self.mesh_store;
        self.extracted.meshes.for_each_mut(|mesh, graph, cover, instance| {
            let placed = match mesh {
                MeshKey::Primitive(p) => meshlets.store.primitive(p),
                MeshKey::Custom(id) => mesh_store.stamp(id).and_then(|stamp| {
                    let shifts = meshlets.store.shifts(id, stamp, instance.last_stamp());
                    instance.bent[..2].copy_from_slice(&shifts);
                    meshlets.store.shown(id, stamp)
                }),
            };
            let placed = placed.copied();
            if cover == Cover::Clear
                && !is_mirrored(&instance.model)
                && placed.is_some_and(|p| hides_back(&instance.model, &p, &input.camera))
            {
                instance.more[1] |= HIDES_BACK;
            }
            // The visibility buffer knows one surface for each pixel.
            let whole = placed.filter(|_| cover == Cover::Full);
            meshlets.link(instance, whole, graph, levels, &input.camera);
            // Rays pass through clear surfaces, and do not see holes in others.
            let Some(light) = light.as_mut().filter(|_| cover != Cover::Clear) else { return };
            // What rays see, and the mesh at rest that a distance field can be made of.
            let (bounds, tree, solid) = match mesh {
                // The shape at rest would shade a bent mesh.
                MeshKey::Custom(id) if mesh_store.is_bent(id) => {
                    let Some((bounds, tree)) = meshlets.store.bent_rays(id) else { return };
                    (bounds, tree, None)
                }
                MeshKey::Custom(_) | MeshKey::Primitive(_) => {
                    let solid = match mesh {
                        MeshKey::Primitive(_) => placed,
                        MeshKey::Custom(id) => meshlets.store.latest(id).copied(),
                    };
                    let Some(solid) = solid else { return };
                    (solid.bounds, solid.ray, Some(solid))
                }
            };
            // Rays see node materials as plain colours.
            let node_colors =
                graph.and_then(|graph| input.scene.graph(graph)?.graph.plain_colors());
            let [base_color, emissive] = node_colors.unwrap_or_else(|| {
                [instance.base_color_metallic, instance.emissive_roughness]
                    .map(|[r, g, b, _]| [r, g, b])
            });
            let solid = solid.filter(|_| mode == GiMode::Sdf);
            let grid = solid.and_then(|s| light.fields.grid(device, queue, &meshlets.store, &s));
            light.rays.add(&instance.model, &bounds, tree, grid, base_color, emissive);
        });
        if let Some(light) = light {
            light.update_rays(device, queue, meshlets, mode);
        }
        self.shadow_pass.update(device, meshlets);
    }

    fn run(
        &self,
        pass: Pass,
        encoder: &mut wgpu::CommandEncoder,
        target: &ViewTarget,
        input: &FrameInput<'_>,
        stats: &mut FrameStats,
    ) {
        let to = &target.attachments;
        match pass {
            Pass::ClusterCull => {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("cluster cull"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.cull_pipeline);
                pass.set_bind_group(0, &self.cull_bindings, &[]);
                let groups = |i: usize| CLUSTERS[i].div_ceil(CULL_WORKGROUP[i]);
                pass.dispatch_workgroups(groups(0), groups(1), groups(2));
            }
            Pass::Shadow(cascade) => {
                let cascade = usize::from(cascade);
                let view = &to.shadow_layers[cascade];
                let mut pass = draw_pass(encoder, "shadow", &[], Some((view, 1.0)));
                if cascade < self.cascades.count {
                    let offset = ShadowPass::offset(cascade);
                    pass.set_bind_group(0, &self.shadow_pass.bindings, &[offset]);
                    pass.set_pipeline(&self.shadow_pass.pipeline);
                    match self.meshlets.as_ref().filter(|_| target.settings.meshlets()) {
                        Some(meshlets) => self.draw_casters(&mut pass, meshlets, cascade),
                        None => {
                            let mut drawn = FrameStats::default();
                            self.draw_scene(&mut pass, Materials::None, &mut drawn);
                        }
                    }
                    self.draw_cut_casters(&mut pass, target, cascade);
                }
            }
            Pass::LampShadows => self.lamp_shadow_pass(encoder, target),
            Pass::CullMeshlets { second } => {
                if let Some((meshlets, views)) = self.meshlets.as_ref().zip(to.meshlets.as_ref()) {
                    meshlets.cull(encoder, second, &views.pyramid);
                }
            }
            Pass::Visibility { second } => {
                let Some((meshlets, views)) = self.meshlets.as_ref().zip(to.meshlets.as_ref())
                else {
                    return;
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("visibility"),
                    color_attachments: &[Some(attachment(&views.visibility, !second))],
                    depth_stencil_attachment: Some(depth_attachment(
                        &to.depth,
                        (!second).then_some(0.0),
                    )),
                    ..Default::default()
                });
                pass.set_bind_group(0, &to.frame_bindings, &[]);
                stats.draw_calls += meshlets.draw(&mut pass, second, false);
            }
            Pass::DepthPyramid { .. } => {
                let Some((meshlets, views)) = self.meshlets.as_ref().zip(to.meshlets.as_ref())
                else {
                    return;
                };
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("depth pyramid"),
                    timestamp_writes: None,
                });
                for (level, (bindings, [width, height])) in views.pyramid_steps.iter().enumerate() {
                    match level {
                        0 => pass.set_pipeline(&meshlets.from_depth),
                        1 => pass.set_pipeline(&meshlets.from_finer),
                        _ => {}
                    }
                    pass.set_bind_group(0, bindings, &[]);
                    pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
                }
            }
            Pass::MaterialNumbers => {
                let Some((meshlets, views)) = self.meshlets.as_ref().zip(to.meshlets.as_ref())
                else {
                    return;
                };
                let depth = Some((&views.materials, 0.0));
                let mut pass = draw_pass(encoder, "material numbers", &[], depth);
                pass.set_bind_group(0, &to.frame_bindings, &[]);
                pass.set_bind_group(2, meshlets.geometry(), &[]);
                pass.set_bind_group(3, &views.visibility_bindings, &[]);
                pass.set_pipeline(&meshlets.material_pipeline);
                pass.draw(0..3, 0..1);
                stats.draw_calls += 1;
            }
            Pass::Resolve => self.resolve_pass(encoder, target, stats),
            Pass::Scene => self.scene_pass(encoder, target, input, stats),
            Pass::SortSplats => self.splats.sort(encoder, &to.frame_bindings),
            Pass::CopyImage => {
                let Some(behind) = to.behind.as_ref().filter(|_| self.finds_glass_light(target))
                else {
                    return;
                };
                let [image, copy] = &behind.textures;
                encoder.copy_texture_to_texture(
                    image.as_image_copy(),
                    copy.as_image_copy(),
                    copy.size(),
                );
            }
            Pass::Blended => {
                if self.extracted.meshes.blended().is_empty() {
                    return;
                }
                if let Some((glass, lists)) = self.lists(target) {
                    self.keep_blended(encoder, target, lists, stats);
                    let mut pass = blend_pass(encoder, "sort transparent surfaces", &to.color);
                    pass.set_bind_group(0, &to.frame_bindings, &[]);
                    glass.resolve(&mut pass, lists, false);
                    stats.draw_calls += 1;
                    return;
                }
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("blended meshes"),
                    color_attachments: &[Some(attachment(&to.color, false))],
                    depth_stencil_attachment: Some(depth_attachment(&to.depth, None)),
                    ..Default::default()
                });
                pass.set_bind_group(0, &to.frame_bindings, &[]);
                self.draw_blended(&mut pass, target.settings.scene_targets(), stats);
            }
            Pass::Splats => {
                if self.splats.total() == 0 {
                    return;
                }
                let motion = to.motion.as_ref().map(|view| attachment(view, false));
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("splats"),
                    color_attachments: &[Some(attachment(&to.color, false)), motion],
                    depth_stencil_attachment: Some(depth_attachment(&to.depth, None)),
                    ..Default::default()
                });
                let targets = target.settings.scene_targets();
                stats.draw_calls += self.splats.draw(&mut pass, &to.frame_bindings, targets);
            }
            Pass::GatherLight => {
                if let Some((light, views)) = self.light_passes.as_ref().zip(to.gi.as_ref()) {
                    light.gather(encoder, &to.frame_bindings, views, target.parity());
                }
            }
            Pass::GatherGlassLight => {
                if self.finds_glass_light(target)
                    && let Some(light) = &self.light_passes
                    && let Some(views) = to.gi.as_ref().zip(to.glass_light.as_ref())
                {
                    light.gather_for_glass(encoder, &to.frame_bindings, views, target.parity());
                }
            }
            Pass::ApplyLight => {
                if let Some((light, views)) = self.light_passes.as_ref().zip(to.gi.as_ref()) {
                    let mut pass = blend_pass(encoder, "apply reflected light", &to.color);
                    pass.set_bind_group(0, &to.frame_bindings, &[]);
                    light.apply(&mut pass, views);
                    stats.draw_calls += 1;
                }
            }
            Pass::FillFog => {
                if let Some((light, views)) = self.light_passes.as_ref().zip(to.fog.as_ref()) {
                    light.fill_fog(encoder, &to.frame_bindings, views, target.parity());
                }
            }
            Pass::ApplyFog => {
                if let Some((light, views)) = self.light_passes.as_ref().zip(to.fog.as_ref()) {
                    let mut pass = blend_pass(encoder, "apply fog", &to.color);
                    pass.set_bind_group(0, &to.frame_bindings, &[]);
                    light.apply_fog(&mut pass, views);
                    stats.draw_calls += 1;
                }
            }
            Pass::Overdraw => {
                let Some(layers) = &to.layers else { return };
                let mut pass = color_pass(encoder, "overdraw", layers);
                pass.set_bind_group(0, &to.frame_bindings, &[]);
                pass.set_pipeline(&self.layers_pipeline);
                self.draw_scene(&mut pass, Materials::Unlinked, &mut FrameStats::default());
                self.draw_clear(&mut pass, true);
                if to.meshlets.is_some()
                    && let Some(meshlets) = &self.meshlets
                {
                    meshlets.draw(&mut pass, false, true);
                    meshlets.draw(&mut pass, true, true);
                }
            }
            Pass::Debug => {
                let mut pass = color_pass(encoder, "debug view", &target.output_view);
                let chosen = match target.settings.debug {
                    DebugView::Lit => return,
                    DebugView::Meshlets => 0,
                    DebugView::Triangles => 1,
                    DebugView::Overdraw => 2,
                    DebugView::HiZ => 3,
                    DebugView::Normals => 4,
                };
                pass.set_bind_group(0, &to.frame_bindings, &[]);
                pass.set_bind_group(1, to.debug_bindings.as_ref(), &[]);
                pass.set_pipeline(&self.debug_pipelines[chosen]);
                pass.draw(0..3, 0..1);
                stats.draw_calls += 1;
            }
            Pass::Taa => {
                let (Some(history), Some(bindings)) = (&to.history, &to.taa_bindings) else {
                    return;
                };
                let parity = target.parity();
                let mut pass = color_pass(encoder, "anti-aliasing", &history[parity]);
                pass.set_bind_group(0, &to.frame_bindings, &[]);
                pass.set_bind_group(1, &bindings[parity], &[]);
                pass.set_pipeline(&self.taa_pipeline);
                pass.draw(0..3, 0..1);
                stats.draw_calls += 1;
            }
            Pass::Mask => {
                let mut pass = color_pass(encoder, "selection mask", &to.mask);
                if self.extracted.selected.len() > 0 {
                    pass.set_bind_group(0, &to.frame_bindings, &[]);
                    pass.set_pipeline(&self.mask_pipeline);
                    // Selected instances are stored after all scene instances.
                    let first = self.extracted.meshes.len() as u32;
                    let mut drawn = FrameStats::default();
                    self.draw(&mut pass, &self.extracted.selected, first, true, &mut drawn);
                    stats.draw_calls += drawn.draw_calls;
                }
            }
            Pass::SteadyDepth =>
            {
                #[cfg(feature = "editing")]
                if self.overlay_store.is_visible() {
                    let depth = Some((&to.steady_depth, 0.0));
                    let mut pass = draw_pass(encoder, "steady depth", &[], depth);
                    pass.set_bind_group(0, &to.frame_bindings, &[]);
                    pass.set_pipeline(&self.steady_depth_pipeline);
                    self.draw_scene(&mut pass, Materials::None, &mut FrameStats::default());
                    self.draw_clear(&mut pass, false);
                }
            }
            Pass::Composite => {
                let mut pass = color_pass(encoder, "composite", &target.output_view);
                pass.set_bind_group(0, &to.frame_bindings, &[]);
                pass.set_bind_group(1, &to.composite_bindings[target.parity()], &[]);
                pass.set_pipeline(&self.composite_pipeline);
                pass.draw(0..3, 0..1);
                stats.draw_calls += 1;
            }
            Pass::Marks =>
            {
                #[cfg(feature = "editing")]
                if self.overlay_store.is_visible() {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("edit marks"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target.output_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &to.steady_depth,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Discard,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_bind_group(0, &to.frame_bindings, &[]);
                    self.overlay_store.draw(&mut pass, stats);
                }
            }
        }
    }

    /// Shades each material's pixels in the visibility buffer.
    fn resolve_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &ViewTarget,
        stats: &mut FrameStats,
    ) {
        let to = &target.attachments;
        let Some((meshlets, views)) = self.meshlets.as_ref().zip(to.meshlets.as_ref()) else {
            return;
        };
        let full = [Some(&to.color), to.motion.as_ref(), to.normal.as_ref(), to.albedo.as_ref()];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("resolve"),
            color_attachments: &full.map(|view| view.map(cleared)),
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &views.materials,
                depth_ops: None,
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &to.frame_bindings, &[]);
        pass.set_bind_group(2, meshlets.geometry(), &[]);
        pass.set_bind_group(3, &views.visibility_bindings, &[]);
        if meshlets.linked.plain {
            pass.set_pipeline(&meshlets.resolve_pipeline);
            pass.draw(0..3, PLAIN_MATERIAL..PLAIN_MATERIAL + 1);
            stats.draw_calls += 1;
        }
        for (material, &graph) in (FIRST_GRAPH_MATERIAL..).zip(&meshlets.linked.graphs) {
            match self.graph_store.get_resolve(graph) {
                Some((pipeline, bindings)) => {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(1, bindings, &[]);
                }
                None => pass.set_pipeline(&meshlets.error_pipeline),
            }
            pass.draw(0..3, material..material + 1);
            stats.draw_calls += 1;
        }
    }

    /// Meshes, sky and grid.
    fn scene_pass<'a>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &'a ViewTarget,
        input: &FrameInput<'_>,
        stats: &mut FrameStats,
    ) {
        let to = &target.attachments;
        let targets = target.settings.scene_targets();
        // With meshlets, most of the image is already there.
        let clear = to.meshlets.is_none();
        let is_msaa = targets == SceneTargets::Msaa;
        // Lists are read in another pass than the one that fills them.
        let lists = self.lists(target).filter(|_| is_msaa);
        let last = |mut color: wgpu::RenderPassColorAttachment<'a>| {
            if let Some(resolved) = &to.resolve {
                color.resolve_target = Some(resolved);
                color.ops.store = wgpu::StoreOp::Discard;
            }
            color
        };
        let mut color = attachment(&to.color, clear);
        if lists.is_none() {
            color = last(color);
        }
        let others = [&to.motion, &to.normal, &to.albedo]
            .map(|view| view.as_ref().map(|view| attachment(view, clear)));
        let [motion, normal, albedo] = others;
        let attachments = [Some(color), motion, normal, albedo];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &attachments[..targets.formats().len()],
            depth_stencil_attachment: Some(depth_attachment(&to.depth, clear.then_some(0.0))),
            ..Default::default()
        });
        let pipelines = &self.scene_pipelines[targets.index()];
        pass.set_bind_group(0, &to.frame_bindings, &[]);
        pass.set_pipeline(&pipelines.mesh);
        self.draw_scene(&mut pass, Materials::Shaded(targets), stats);
        self.draw_cut(&mut pass, targets, stats);
        pass.set_pipeline(&pipelines.sky);
        pass.draw(0..3, 0..1);
        stats.draw_calls += 1;
        if input.show_grid {
            pass.set_pipeline(&pipelines.grid);
            pass.draw(0..3, 0..1);
            stats.draw_calls += 1;
        }
        if !is_msaa {
            return;
        }
        if let Some((glass, lists)) = lists {
            drop(pass);
            self.keep_blended(encoder, target, lists, stats);
            pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sort transparent surfaces"),
                color_attachments: &[Some(last(attachment(&to.color, false)))],
                depth_stencil_attachment: Some(depth_attachment(&to.depth, None)),
                ..Default::default()
            });
            pass.set_bind_group(0, &to.frame_bindings, &[]);
            glass.resolve(&mut pass, lists, true);
            stats.draw_calls += 1;
        } else {
            self.draw_blended(&mut pass, targets, stats);
        }
        stats.draw_calls += self.splats.draw(&mut pass, &to.frame_bindings, targets);
    }

    /// Fills the lists of the pixels with the surfaces that light passes through. Those without
    /// room there are blended over the image, from far to near by object.
    fn keep_blended(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &ViewTarget,
        lists: &GlassLists,
        stats: &mut FrameStats,
    ) {
        let to = &target.attachments;
        let targets = target.settings.scene_targets();
        lists.clear(encoder);
        let mut pass = blend_pass(encoder, "transparent surfaces", &to.color);
        pass.set_bind_group(0, &to.frame_bindings, &[]);
        pass.set_bind_group(2, lists.bindings(target.parity()), &[]);
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        let meshes = &self.extracted.meshes;
        let mut first = meshes.first_cut() + meshes.cut().len() as u32;
        // Equal shapes in a row are drawn at once.
        let groups = meshes.blended().chunk_by(|a, b| (a.graph, a.mesh) == (b.graph, b.mesh));
        for group in groups {
            let instances = first..first + group.len() as u32;
            first = instances.end;
            let Some(head) = group.first() else { continue };
            let Some((pipeline, bindings)) = self.clear_pipeline(head.graph, targets, Look::Kept)
            else {
                continue;
            };
            pass.set_pipeline(pipeline);
            if let Some(bindings) = bindings {
                pass.set_bind_group(1, bindings, &[]);
            }
            self.draw_mesh(&mut pass, head.mesh, &head.instance, instances, stats);
        }
        drop(pass);
        lists.count(encoder);
    }

    /// Writes the frame's data and returns the view-projection matrix without jitter.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &mut ViewTarget,
        input: &FrameInput<'_>,
    ) -> Mat4 {
        let camera_scale = 0.5 * target.size[1] as f32;
        let needed = self.extracted.meshes.len() + self.extracted.selected.len();
        let grows = needed > self.instance_capacity;
        if grows {
            self.instance_capacity = needed.next_power_of_two();
            self.instance_buffer = create_instance_buffer(device, self.instance_capacity);
        }
        if let Some(meshlets) = &mut self.meshlets {
            self.instances_moved |= grows;
            if target.settings.meshlets() {
                let view = ViewScale {
                    levels: target.settings.simplifies(),
                    tolerance: self.tolerance,
                    pixels: camera_scale * input.camera.projection(1.0).y_axis.y,
                    near: input.camera.near,
                };
                let instances = (&self.instance_buffer, self.instances_moved);
                meshlets.upload(device, queue, &self.shared, instances, view);
                self.instances_moved = false;
            }
        }
        self.find_casters(target, input);
        let data = &mut self.extracted;
        let camera = &input.camera;
        let aspect = target.aspect();
        let projection = camera.projection(aspect);
        let view = camera.view();
        let steady = projection * view;
        let jitter = Mat4::from_translation(target.jitter().extend(0.0));
        let view_proj = jitter * steady;
        let environment = input.scene.environment();
        let (sun_direction, sun_color) = data.sun.unwrap_or((Vec3::Y, Vec3::ZERO));
        self.cascades = if sun_color == Vec3::ZERO || !data.sun_casts_shadow {
            Cascades::default()
        } else {
            let count = target.settings.cascades();
            Cascades::fit(camera, aspect, sun_direction, &data.bounds, count)
        };
        self.shadow_pass.write(queue, &self.cascades);
        let seen = Seen { camera, view_proj: steady, height: target.size[1] as f32 };
        let shadows = &mut target.lamp_shadows;
        if shadows.plan(device, queue, &seen, &data.lamps, &mut data.lights, &self.casters) {
            target.bind_frame(device, &self.shared);
        }
        if !target.lamp_shadows.redraws.is_empty() {
            self.shadow_pass.write_lamps(queue, target.lamp_shadows.matrices());
        }
        let flags = match target.settings.gi_in_use() {
            GiMode::Off | GiMode::Auto => 0,
            GiMode::Ssgi => FLAG_GLOBAL_ILLUMINATION,
            GiMode::Sdf => FLAG_GLOBAL_ILLUMINATION | FLAG_MIRRORS,
            GiMode::Restir => FLAG_GLOBAL_ILLUMINATION | FLAG_GLOSSY,
        };
        let flags = flags
            | if self.finds_glass_light(target) { FLAG_GLASS_LIGHT } else { 0 }
            | if target.settings.shows_fog() { FLAG_FOG } else { 0 };
        let data = &mut self.extracted;
        let fog = &environment.fog;
        // Where little light comes through the thickest part.
        let fog_end = (5.0 / fog.density.max(1e-6)).clamp(50.0, 1000.0);
        let uniform = FrameUniform {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: view_proj.inverse().to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            steady_view_proj: steady.to_cols_array_2d(),
            inv_steady_view_proj: steady.inverse().to_cols_array_2d(),
            previous_view_proj: target.previous_view_proj.unwrap_or(steady).to_cols_array_2d(),
            shadow_view_proj: self.cascades.view_proj.map(|m| m.to_cols_array_2d()),
            cascade_ends: self.cascades.ends,
            shadow_texels: self.cascades.texels,
            camera: camera.eye.extend(camera.near.clamp(0.1, 100.0)).into(),
            viewport: [
                target.size[0] as f32,
                target.size[1] as f32,
                projection.x_axis.x,
                projection.y_axis.y,
            ],
            sun_direction: sun_direction.extend(environment.ambient).into(),
            sun_color: sun_color.extend(environment.exposure.exp2()).into(),
            zenith: environment.zenith.extend(0.0).into(),
            horizon: environment.horizon.extend(0.0).into(),
            ground: environment.ground.extend(0.0).into(),
            counts: [data.lights.len() as u32, self.cascades.count as u32, target.frame, flags],
            jitter: {
                let off = if target.settings.simplifies() { self.tolerance } else { 0.0 };
                target.jitter().extend(camera.near).extend(off).into()
            },
            fog_color: fog.color.extend(fog.anisotropy).into(),
            fog_shape: [fog.density, fog.height_falloff, fog.base_height, fog_end],
            projection: {
                let [x, y] = camera.depth_scale();
                [x, y, if camera.is_flat() { 1.0 } else { 0.0 }, target.glass_frames as f32]
            },
        };
        queue.write_buffer(&self.shared.frame_buffer, 0, bytemuck::bytes_of(&uniform));
        if !data.lights.is_empty() {
            queue.write_buffer(&self.shared.light_buffer, 0, bytemuck::cast_slice(&data.lights));
        }

        // One upload for all, since each takes memory of its own.
        let all = &mut self.instances;
        all.clear();
        for list in [&data.meshes, &data.selected] {
            list.iter().for_each(|(_, instances)| all.extend_from_slice(instances));
            all.extend(list.custom().iter().map(|(_, instance)| *instance));
            all.extend(list.graphed().iter().map(|g| g.instance));
            all.extend(list.cut().iter().chain(list.blended()).map(|c| c.instance));
        }
        if !all.is_empty() {
            queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(all));
        }
        steady
    }

    /// Draws every mesh. The plain material's pipeline must be set.
    fn draw_scene(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        materials: Materials,
        stats: &mut FrameStats,
    ) {
        let all = matches!(materials, Materials::None);
        self.draw(pass, &self.extracted.meshes, 0, all, stats);
        self.draw_graphed(pass, materials, stats);
    }

    fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &Batches,
        first: u32,
        all: bool,
        stats: &mut FrameStats,
    ) {
        let first = self.draw_primitives(pass, batches, first, all, stats);
        for (i, (id, instance)) in (first..).zip(batches.custom()) {
            if !all && instance.links[1] > 0 {
                continue;
            }
            let Some(mesh) = self.mesh_store.get(*id) else { continue };
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_vertex_buffer(2, mesh.vertices_at(instance.last_stamp()).slice(..));
            pass.set_vertex_buffer(3, mesh.more());
            pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, i..i + 1);
            stats.draw_calls += 1;
            stats.triangles += u64::from(mesh.index_count / 3);
        }
    }

    /// Draws the built-in meshes and returns the number of the instance after them.
    fn draw_primitives(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &Batches,
        mut first: u32,
        all: bool,
        stats: &mut FrameStats,
    ) -> u32 {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        pass.set_vertex_buffer(2, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(3, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for (primitive, instances) in batches.iter() {
            let mesh = self.mesh_ranges[primitive];
            let count = instances.len() as u32;
            if !all && instances.first().is_some_and(|i| i.links[1] > 0) {
                first += count;
                continue;
            }
            pass.draw_indexed(
                mesh.first_index..mesh.first_index + mesh.index_count,
                mesh.base_vertex,
                first..first + count,
            );
            first += count;
            stats.draw_calls += 1;
            stats.triangles += u64::from(mesh.index_count / 3) * u64::from(count);
        }
        first
    }

    /// Draws what casts shadows into a cascade, simplified where that makes no difference.
    fn draw_casters(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        meshlets: &MeshletPasses,
        cascade: usize,
    ) {
        let all = &self.extracted.meshes;
        let (pipeline, triangles) =
            (self.shadow_pass.simple_pipeline.as_ref(), self.shadow_pass.triangles());
        let simple = pipeline.zip(triangles);
        let first = self.draw_primitives(pass, all, 0, true, &mut FrameStats::default());
        let custom = all.custom().iter().map(|(id, instance)| (MeshKey::Custom(*id), instance));
        let graphed = all.graphed().iter().map(|g| (g.mesh, &g.instance));
        let mut is_simple = false;
        for (i, (mesh, instance)) in (first..).zip(custom.chain(graphed)) {
            let instances = i..i + 1;
            let placed = match mesh {
                MeshKey::Primitive(_) => None,
                MeshKey::Custom(id) => {
                    self.mesh_store.stamp(id).and_then(|stamp| meshlets.store.shown(id, stamp))
                }
            };
            if let Some(placed) = placed {
                let world = affine(&instance.model);
                if !self.cascades.touches(cascade, &placed.bounds.transformed(&world)) {
                    continue;
                }
                let error = placed.ray.1 * largest_scale(&world);
                if let Some((pipeline, triangles)) =
                    simple.filter(|_| error <= 0.5 * self.cascades.texels[cascade])
                {
                    if !is_simple {
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(1, triangles, &[]);
                        is_simple = true;
                    }
                    let [start, end] = placed.ray_triangles;
                    pass.draw(start * 3..end * 3, instances);
                    continue;
                }
            }
            let Some((vertices, indices, range)) = self.geometry(mesh) else { continue };
            if is_simple {
                pass.set_pipeline(&self.shadow_pass.pipeline);
                is_simple = false;
            }
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            let indices = range.first_index..range.first_index + range.index_count;
            pass.draw_indexed(indices, range.base_vertex, instances);
        }
    }

    /// Lists everything that can cast shadows from lamps.
    fn find_casters(&mut self, target: &ViewTarget, input: &FrameInput<'_>) {
        self.casters.clear();
        if !self.extracted.lamps.iter().any(|l| l.casts_shadow) {
            return;
        }
        let meshlets = self.meshlets.as_ref().filter(|_| target.settings.meshlets());
        let sculpted = input.sculpted_entity();
        let meshes = &self.extracted.meshes;
        for (i, (mesh, instance, bounds)) in (0u32..).zip(meshes.placed()) {
            let place = sum_of(0, bytemuck::cast_slice(&instance.model));
            let (shape, simple) = match mesh {
                MeshKey::Primitive(p) => (p as u64, None),
                // It changes all the time without getting a new stamp.
                MeshKey::Custom(id) if sculpted == Some(id) => (u64::from(target.frame), None),
                MeshKey::Custom(id) => {
                    let stamp = self.mesh_store.stamp(id);
                    let shown = stamp.zip(meshlets);
                    let shown = shown.and_then(|(stamp, m)| m.store.shown(id, stamp));
                    let scale = largest_scale(&affine(&instance.model));
                    let simple = shown.map(|s| (s.ray_triangles, s.ray.1 * scale));
                    (stamp.map_or(0, |s| s + 1), simple)
                }
            };
            let mut stamp = sum_of(place, &shape.to_ne_bytes());
            let clear = meshes.clear_one(i);
            if let Some(cut) = clear {
                // What comes through depends on the material.
                let graph = cut.graph.and_then(|graph| input.scene.graph(graph));
                let graph = graph.map_or(0, |asset| asset.stamp());
                let more = sum_of(stamp, bytemuck::cast_slice(&instance.more));
                stamp = sum_of(more, &graph.to_ne_bytes());
            }
            let (holes, simple) = (clear.map(|c| c.graph), simple.filter(|_| clear.is_none()));
            let caster = Caster { instance: i, mesh, bounds: *bounds, stamp, holes, simple };
            self.casters.push(caster);
        }
    }

    /// Draws the tiles of lamps that changed.
    fn lamp_shadow_pass(&self, encoder: &mut wgpu::CommandEncoder, target: &ViewTarget) {
        let shadows = &target.lamp_shadows;
        let targets = target.settings.scene_targets();
        if shadows.redraws.is_empty() {
            return;
        }
        let depth = wgpu::RenderPassDepthStencilAttachment {
            view: shadows.view(),
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lamp shadows"),
            depth_stencil_attachment: Some(depth),
            ..Default::default()
        });
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        let simple = self.shadow_pass.simple_pipeline.as_ref().zip(self.shadow_pass.triangles());
        for tile in &shadows.redraws {
            let ([x, y], width) = (tile.corner, tile.width);
            pass.set_viewport(x as f32, y as f32, width as f32, width as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, width, width);
            pass.set_pipeline(&self.shadow_pass.clear_pipeline);
            pass.draw(0..3, 0..1);
            let offset = ShadowPass::lamp_offset(tile.view);
            pass.set_bind_group(0, &self.shadow_pass.bindings, &[offset]);
            let mut last = None;
            for draw in &shadows.draws[tile.draws.clone()] {
                let instances = draw.instances[0]..draw.instances[1];
                if draw.holes.is_some() {
                    let clear = self.extracted.meshes.clear_one(instances.start);
                    if let Some(clear) = clear {
                        self.draw_cut_shadow(&mut pass, clear, instances, targets, offset);
                    }
                    pass.set_bind_group(0, &self.shadow_pass.bindings, &[offset]);
                    last = None;
                    continue;
                }
                let way = draw.simple.zip(simple);
                if last != Some(way.is_some()) {
                    last = Some(way.is_some());
                    match way {
                        Some((_, (pipeline, triangles))) => {
                            pass.set_pipeline(pipeline);
                            pass.set_bind_group(1, triangles, &[]);
                        }
                        None => pass.set_pipeline(&self.shadow_pass.pipeline),
                    }
                }
                if let Some(([start, end], _)) = way {
                    pass.draw(start * 3..end * 3, instances);
                } else if let Some((vertices, indices, range)) = self.geometry(draw.mesh) {
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                    let indices = range.first_index..range.first_index + range.index_count;
                    pass.draw_indexed(indices, range.base_vertex, instances);
                }
            }
        }
    }

    /// Buffers of a mesh and its place in them.
    fn geometry(&self, mesh: MeshKey) -> Option<(&wgpu::Buffer, &wgpu::Buffer, MeshRange)> {
        Some(match mesh {
            MeshKey::Primitive(p) => (&self.vertex_buffer, &self.index_buffer, self.mesh_ranges[p]),
            MeshKey::Custom(id) => {
                let mesh = self.mesh_store.get(id)?;
                let range = MeshRange { index_count: mesh.index_count, ..MeshRange::default() };
                (&mesh.vertices, &mesh.indices, range)
            }
        })
    }

    /// Draws the scene instances that have node materials.
    fn draw_graphed(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        materials: Materials,
        stats: &mut FrameStats,
    ) {
        let all = self.extracted.meshes.graphed();
        let mut first = (self.extracted.meshes.len() - all.len()) as u32;
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        let mut active = None;
        for group in all.chunk_by(|a, b| (a.graph, a.mesh) == (b.graph, b.mesh)) {
            let instances = first..first + group.len() as u32;
            first = instances.end;
            let Some(head) = group.first() else { continue };
            if !matches!(materials, Materials::None) && head.instance.links[1] > 0 {
                continue;
            }
            if let Materials::Shaded(targets) = materials
                && active != Some(head.graph)
            {
                active = Some(head.graph);
                match self.graph_store.get(head.graph, targets, Look::Solid) {
                    Some((pipeline, bindings)) => {
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(1, bindings, &[]);
                    }
                    None => pass.set_pipeline(&self.scene_pipelines[targets.index()].error),
                }
            }
            self.draw_mesh(pass, head.mesh, &head.instance, instances, stats);
        }
    }

    /// Draws a mesh with everything that materials need. `instance` is the first of `instances`.
    fn draw_mesh(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        mesh: MeshKey,
        instance: &Instance,
        instances: std::ops::Range<u32>,
        stats: &mut FrameStats,
    ) {
        let Some((vertices, indices, range)) = self.geometry(mesh) else { return };
        let (before, more) = match mesh {
            MeshKey::Primitive(_) => (vertices, vertices.slice(..)),
            MeshKey::Custom(id) => {
                let Some(mesh) = self.mesh_store.get(id) else { return };
                (mesh.vertices_at(instance.last_stamp()), mesh.more())
            }
        };
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_vertex_buffer(2, before.slice(..));
        pass.set_vertex_buffer(3, more);
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        stats.draw_calls += 1;
        stats.triangles += u64::from(range.index_count / 3) * instances.len() as u64;
        let indices = range.first_index..range.first_index + range.index_count;
        pass.draw_indexed(indices, range.base_vertex, instances);
    }

    /// What to draw a surface with that is not opaque, and the bindings of its nodes.
    fn clear_pipeline(
        &self,
        graph: Option<GraphId>,
        targets: SceneTargets,
        look: Look,
    ) -> Option<(&wgpu::RenderPipeline, Option<&wgpu::BindGroup>)> {
        let index = targets.index();
        let Some(graph) = graph else {
            return Some((self.clear.plain[look as usize][index].as_ref()?, None));
        };
        if let Some((pipeline, bindings)) = self.graph_store.get(graph, targets, look) {
            return Some((pipeline, Some(bindings)));
        }
        let error = match look {
            Look::Cut | Look::Solid => &self.scene_pipelines[index].error,
            Look::Near => self.clear.error[0][index].as_ref()?,
            Look::Kept => self.clear.error[1][index].as_ref()?,
            Look::Far | Look::CutShadow => return None,
        };
        Some((error, None))
    }

    /// Draws surfaces with holes.
    fn draw_cut(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        targets: SceneTargets,
        stats: &mut FrameStats,
    ) {
        let mut first = self.extracted.meshes.first_cut();
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        let cut = self.extracted.meshes.cut();
        for group in cut.chunk_by(|a, b| (a.graph, a.mesh) == (b.graph, b.mesh)) {
            let instances = first..first + group.len() as u32;
            first = instances.end;
            let Some(head) = group.first() else { continue };
            let Some((pipeline, bindings)) = self.clear_pipeline(head.graph, targets, Look::Cut)
            else {
                continue;
            };
            pass.set_pipeline(pipeline);
            if let Some(bindings) = bindings {
                pass.set_bind_group(1, bindings, &[]);
            }
            self.draw_mesh(pass, head.mesh, &head.instance, instances, stats);
        }
    }

    /// Draws surfaces that light passes through over what is there, from far to near. Of each
    /// one, its far side comes first.
    fn draw_blended(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        targets: SceneTargets,
        stats: &mut FrameStats,
    ) {
        let meshes = &self.extracted.meshes;
        let first = meshes.first_cut() + meshes.cut().len() as u32;
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        for (i, item) in (first..).zip(meshes.blended()) {
            let is_mirrored = affine(&item.instance.model).matrix3.determinant() < 0.0;
            let sides = if is_mirrored { [Look::Near, Look::Far] } else { [Look::Far, Look::Near] };
            for look in sides {
                let Some((pipeline, bindings)) = self.clear_pipeline(item.graph, targets, look)
                else {
                    continue;
                };
                pass.set_pipeline(pipeline);
                if let Some(bindings) = bindings {
                    pass.set_bind_group(1, bindings, &[]);
                }
                self.draw_mesh(pass, item.mesh, &item.instance, i..i + 1, stats);
            }
        }
    }

    /// Draws surfaces with holes as if they had none, and blended ones too if asked for. The
    /// pipeline must be set.
    fn draw_clear(&self, pass: &mut wgpu::RenderPass<'_>, with_blended: bool) {
        let meshes = &self.extracted.meshes;
        let blended = if with_blended { meshes.blended() } else { &[] };
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        for (i, item) in (meshes.first_cut()..).zip(meshes.cut().iter().chain(blended)) {
            let mut stats = FrameStats::default();
            self.draw_mesh(pass, item.mesh, &item.instance, i..i + 1, &mut stats);
        }
    }

    /// Draws the shadows that surfaces cast into a cascade if they have holes or let light
    /// through.
    fn draw_cut_casters(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        target: &ViewTarget,
        cascade: usize,
    ) {
        let meshes = &self.extracted.meshes;
        let (targets, offset) = (target.settings.scene_targets(), ShadowPass::offset(cascade));
        // Equal shapes in a row are drawn at once.
        let mut all = (meshes.first_cut()..)
            .zip(meshes.clear_ones())
            .filter(|(_, item)| self.cascades.touches(cascade, &item.bounds))
            .peekable();
        while let Some((first, item)) = all.next() {
            let mut end = first + 1;
            let is_next = |end: u32, (i, next): &(u32, &Clear)| {
                *i == end && (next.graph, next.mesh) == (item.graph, item.mesh)
            };
            while all.next_if(|next| is_next(end, next)).is_some() {
                end += 1;
            }
            self.draw_cut_shadow(pass, item, first..end, targets, offset);
        }
    }

    /// Draws the shadows of equal shapes with holes. `offset` says what the light sees.
    fn draw_cut_shadow(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        item: &Clear,
        instances: std::ops::Range<u32>,
        targets: SceneTargets,
        offset: u32,
    ) {
        let found = self.clear_pipeline(item.graph, targets, Look::CutShadow);
        let Some((pipeline, bindings)) = found else { return };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.clear.unshadowed, &[]);
        if let Some(bindings) = bindings {
            pass.set_bind_group(1, bindings, &[]);
        }
        pass.set_bind_group(2, &self.shadow_pass.bindings, &[offset]);
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        let mut stats = FrameStats::default();
        self.draw_mesh(pass, item.mesh, &item.instance, instances, &mut stats);
    }

    /// Why a material graph is shown in magenta, if it is.
    pub fn graph_error(&self, graph: GraphId) -> Option<&str> {
        self.graph_store.error(graph)
    }
    /// How many material shaders have been compiled so far.
    pub fn compiled_shaders(&self) -> u64 {
        self.graph_store.compiled()
    }
}

/// Bindings of a frame whose shadow maps are empty, since a pass cannot read what it draws into.
fn unshadowed(device: &wgpu::Device, shared: &Shared) -> wgpu::BindGroup {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("no shadows"),
        size: wgpu::Extent3d::default(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SHADOW_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let layers = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let lamps = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("no lamp shadows"),
        size: (MAX_LAMP_VIEWS * LAMP_VIEW_BYTES) as u64,
        usage: BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });
    bind_group(
        device,
        "frame without shadows",
        &shared.frame_layout,
        &[
            shared.frame_buffer.as_entire_binding(),
            shared.light_buffer.as_entire_binding(),
            shared.cluster_buffer.as_entire_binding(),
            wgpu::BindingResource::TextureView(&layers),
            wgpu::BindingResource::Sampler(&shared.shadow_sampler),
            wgpu::BindingResource::TextureView(&texture.create_view(&Default::default())),
            lamps.as_entire_binding(),
        ],
    )
}

fn cleared(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> {
    attachment(view, true)
}

fn attachment(view: &wgpu::TextureView, clear: bool) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: if clear {
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            } else {
                wgpu::LoadOp::Load
            },
            store: wgpu::StoreOp::Store,
        },
    }
}

fn depth_attachment(
    view: &wgpu::TextureView,
    clear: Option<f32>,
) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

/// Begins a pass that clears depth to the given value.
fn draw_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    colors: &[Option<wgpu::RenderPassColorAttachment<'_>>],
    depth: Option<(&wgpu::TextureView, f32)>,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: colors,
        depth_stencil_attachment: depth.map(|(view, clear)| depth_attachment(view, Some(clear))),
        ..Default::default()
    })
}

fn color_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    view: &wgpu::TextureView,
) -> wgpu::RenderPass<'e> {
    draw_pass(encoder, label, &[Some(cleared(view))], None)
}

/// Begins a pass that draws over what is there.
fn blend_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    view: &wgpu::TextureView,
) -> wgpu::RenderPass<'e> {
    draw_pass(encoder, label, &[Some(attachment(view, false))], None)
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"),
        size: (capacity * size_of::<Instance>()) as u64,
        usage: BufferUsages::VERTEX | BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn upload_primitives(
    device: &wgpu::Device,
) -> (wgpu::Buffer, wgpu::Buffer, [MeshRange; Primitive::ALL.len()]) {
    let mut vertices = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let ranges = Primitive::ALL.map(|primitive| {
        let mesh = primitive_mesh(primitive);
        let range = MeshRange {
            base_vertex: vertices.len() as i32,
            first_index: indices.len() as u32,
            index_count: mesh.indices.len() as u32,
        };
        vertices.extend(crate::mesh_store::vertices(mesh));
        indices.extend(&mesh.indices);
        range
    });
    let buffer = |label, contents, usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents,
            usage,
        })
    };
    (
        buffer("vertices", bytemuck::cast_slice(&vertices), BufferUsages::VERTEX),
        buffer("indices", bytemuck::cast_slice(&indices), BufferUsages::INDEX),
        ranges,
    )
}
