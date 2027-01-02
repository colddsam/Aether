//! One rendered view: its render graph, its textures, and what it remembers between frames.

use std::collections::HashMap;

use aether_core::glam::{Mat4, Vec2};
use aether_core::{CommandBus, DebugView, EntityId, GiMode, RenderTier};
use wgpu::{BindingResource, TextureDimension, TextureFormat, TextureUsages};

use crate::glass::GlassLists;
use crate::graph::{GraphBuilder, GraphError, RenderGraph, ResourceId, TextureDesc, Textures};
use crate::lamp_shadows::LampShadows;
use crate::light_passes::*;
use crate::meshlet::*;
use crate::pipelines::{SceneTargets, bind_group};
use crate::renderer::Shared;
use crate::shadows::{SHADOW_FORMAT, SHADOW_MAP_SIZE};

pub const HDR_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;
pub const MOTION_FORMAT: TextureFormat = TextureFormat::Rg16Float;
/// Normal, occlusion and roughness, see `SceneOutput` in `/shaders/lighting.wgsl`.
pub const NORMAL_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// Base colour and metallic.
pub const ALBEDO_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
pub const MASK_FORMAT: TextureFormat = TextureFormat::R8Unorm;
/// Holds sRGB-encoded values in a linear format, which is what egui expects of user textures.
pub const OUTPUT_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

/// Multisample anti-aliasing. WebGPU guarantees exactly these two sample counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Msaa {
    Off,
    #[default]
    X4,
}

/// Settings that decide which passes a view runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewSettings {
    pub tier: RenderTier,
    /// Temporal anti-aliasing. Takes the place of `msaa`.
    pub taa: bool,
    /// Has an effect only in Tier 0.
    pub msaa: Msaa,
    /// Must work in the tier.
    pub debug: DebugView,
    /// Must work in the tier. `Auto` means the default of the tier.
    pub gi: GiMode,
    /// Whether to draw the scene's fog, which Tier 2 can.
    pub fog: bool,
}

impl ViewSettings {
    /// The settings that the user or an agent chose for the open scene.
    pub fn of(bus: &CommandBus) -> Self {
        let tier = bus.render_tier();
        Self {
            tier,
            taa: bus.render_settings().taa,
            msaa: Msaa::default(),
            debug: bus.debug_view(),
            gi: bus.gi_mode(),
            fog: tier == RenderTier::Tier2 && bus.scene().environment().fog.density > 0.0,
        }
    }
    /// What this view uses; never `Auto`.
    pub(crate) fn gi_in_use(self) -> GiMode {
        if self.debug == DebugView::Lit { self.gi.resolve(self.tier) } else { GiMode::Off }
    }
    pub(crate) fn shows_fog(self) -> bool {
        self.fog && self.tier == RenderTier::Tier2 && self.debug == DebugView::Lit
    }
    pub(crate) fn meshlets(self) -> bool {
        self.tier != RenderTier::Tier0
    }
    /// Whether meshes that look small are drawn with fewer triangles.
    pub(crate) fn simplifies(self) -> bool {
        self.tier == RenderTier::Tier2
    }
    /// Debug views show single frames.
    fn uses_taa(self) -> bool {
        self.taa && self.debug == DebugView::Lit
    }
    pub(crate) fn scene_targets(self) -> SceneTargets {
        if self.meshlets() || self.debug != DebugView::Lit {
            SceneTargets::Full
        } else if !self.taa && self.msaa == Msaa::X4 {
            SceneTargets::Msaa
        } else {
            SceneTargets::Motion
        }
    }
    pub(crate) fn cascades(self) -> usize {
        if self.tier == RenderTier::Tier0 { 2 } else { 4 }
    }
    /// Frames after which a still view no longer changes visibly.
    pub fn frames_to_settle(self) -> u32 {
        match (self.gi_in_use(), self.shows_fog(), self.uses_taa()) {
            (GiMode::Off, false, false) => 1,
            (GiMode::Off, _, _) => 32,
            // Reflected light settles first, then the smoothing over it.
            _ => 80,
        }
    }
}

/// The passes of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pass {
    ClusterCull,
    Shadow(u8),
    LampShadows,
    /// Finds visible meshlets: by the previous frame's depth, then what that missed.
    CullMeshlets {
        second: bool,
    },
    /// Draws them into the visibility buffer.
    Visibility {
        second: bool,
    },
    /// Gathers depth for the next cull pass.
    DepthPyramid {
        second: bool,
    },
    MaterialNumbers,
    /// Shades the visibility buffer.
    Resolve,
    /// Meshes without meshlets, the sky and the grid.
    Scene,
    /// Orders Gaussian splats by distance.
    SortSplats,
    /// Keeps the image as it is without surfaces that light passes through, for them to reflect.
    CopyImage,
    /// Draws surfaces that light passes through.
    Blended,
    /// Blends them over everything else.
    Splats,
    /// Finds and smooths the light that surfaces reflect onto each other.
    GatherLight,
    /// Finds it for surfaces that light passes through.
    GatherGlassLight,
    ApplyLight,
    FillFog,
    ApplyFog,
    Taa,
    /// Counts the triangles that cover each pixel.
    Overdraw,
    /// Shows a debug view in place of the image.
    Debug,
    Mask,
    /// Depth without the sub-pixel offset, for editing marks.
    SteadyDepth,
    Composite,
    Marks,
}

impl Pass {
    /// For the profiler, which adds up passes with the same name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::ClusterCull => "Light culling",
            Self::Shadow(_) | Self::LampShadows => "Shadows",
            Self::CullMeshlets { .. } => "Meshlet culling",
            Self::Visibility { .. } => "Visibility buffer",
            Self::DepthPyramid { .. } => "Depth pyramid",
            Self::MaterialNumbers | Self::Resolve => "Material shading",
            Self::Scene => "Scene",
            Self::SortSplats => "Splat sorting",
            Self::CopyImage | Self::Blended => "Transparent surfaces",
            Self::Splats => "Splats",
            Self::GatherLight | Self::GatherGlassLight => "Global illumination",
            Self::ApplyLight => "Apply illumination",
            Self::FillFog => "Fog",
            Self::ApplyFog => "Apply fog",
            Self::Taa => "Anti-aliasing",
            Self::Overdraw => "Overdraw",
            Self::Debug => "Debug view",
            Self::Mask => "Selection mask",
            Self::SteadyDepth | Self::Marks => "Editing marks",
            Self::Composite => "Composite",
        }
    }
}

/// The transform of an entity, and the stamp of the shape that it had.
pub(crate) type Placement = ([[f32; 4]; 3], u64);

/// Where things were in the previous frame, for motion vectors.
#[derive(Default)]
pub(crate) struct PreviousTransforms {
    frame: u64,
    by_entity: HashMap<EntityId, (u64, Placement)>,
}

impl PreviousTransforms {
    pub fn begin(&mut self) {
        // Forget entities that are gone, once there are many.
        if self.by_entity.len() > 64 {
            let last = self.frame;
            self.by_entity.retain(|_, (seen, _)| *seen == last);
        }
        self.frame += 1;
    }

    /// Returns the last frame's placement, or the current one for what has just appeared.
    pub fn replace(&mut self, id: EntityId, now: Placement) -> Placement {
        match self.by_entity.insert(id, (self.frame, now)) {
            Some((seen, before)) if seen + 1 == self.frame => before,
            _ => now,
        }
    }
}

/// What drawing with meshlets needs besides the scene's attachments.
pub(crate) struct MeshletViews {
    pub visibility: wgpu::TextureView,
    pub materials: wgpu::TextureView,
    pub visibility_bindings: wgpu::BindGroup,
    /// All levels of the depth pyramid.
    pub pyramid: wgpu::BindGroup,
    /// Bindings and size for each level: the first reads depth, the others the one before.
    pub pyramid_steps: Vec<(wgpu::BindGroup, [u32; 2])>,
}

/// The image without surfaces that light passes through.
pub(crate) struct BehindGlass {
    /// The image, and its copy.
    pub textures: [wgpu::Texture; 2],
    pub view: wgpu::TextureView,
}

/// Views and bindings, fixed until the graph is rebuilt.
pub(crate) struct Attachments {
    /// Drawn into by the scene pass, and what it resolves to with MSAA.
    pub color: wgpu::TextureView,
    pub resolve: Option<wgpu::TextureView>,
    pub motion: Option<wgpu::TextureView>,
    pub normal: Option<wgpu::TextureView>,
    pub albedo: Option<wgpu::TextureView>,
    pub meshlets: Option<MeshletViews>,
    pub layers: Option<wgpu::TextureView>,
    pub debug_bindings: Option<wgpu::BindGroup>,
    pub gi: Option<GiViews>,
    pub glass_light: Option<GlassLightViews>,
    pub fog: Option<FogViews>,
    pub behind: Option<BehindGlass>,
    pub depth: wgpu::TextureView,
    pub shadow_layers: Vec<wgpu::TextureView>,
    /// All of them.
    pub shadow_maps: wgpu::TextureView,
    /// By parity of the frame.
    pub history: Option<[wgpu::TextureView; 2]>,
    pub mask: wgpu::TextureView,
    #[cfg_attr(not(feature = "editing"), expect(dead_code, reason = "only editing marks need it"))]
    pub steady_depth: wgpu::TextureView,
    pub frame_bindings: wgpu::BindGroup,
    pub taa_bindings: Option<[wgpu::BindGroup; 2]>,
    pub composite_bindings: [wgpu::BindGroup; 2],
}

pub struct ViewTarget {
    pub(crate) size: [u32; 2],
    pub(crate) settings: ViewSettings,
    pub(crate) graph: RenderGraph<Pass>,
    pub(crate) textures: Textures,
    pub(crate) attachments: Attachments,
    pub(crate) lamp_shadows: LampShadows,
    /// Made when something that light passes through is first seen.
    pub(crate) glass: Option<GlassLists>,
    /// Frames in a row for which the light of such things was found.
    pub(crate) glass_frames: u32,
    /// Browsers cannot wait for captures.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) output: wgpu::Texture,
    pub(crate) output_view: wgpu::TextureView,
    /// Frames since the view started over.
    pub(crate) frame: u32,
    pub(crate) previous_view_proj: Option<Mat4>,
    pub(crate) previous_transforms: PreviousTransforms,
    /// The same for captures, since an entity can have both.
    pub(crate) previous_splats: PreviousTransforms,
}

/// Pairs are diffuse and glossy light.
struct GiIds {
    raw: [ResourceId; 2],
    /// Diffuse, glossy and surface.
    history: [ResourceId; 3],
    smooth: [[ResourceId; 2]; 2],
    /// A grid for each colour.
    glass: [ResourceId; 3],
}

struct FogIds {
    cells: ResourceId,
    finished: ResourceId,
}

struct Ids {
    color: ResourceId,
    resolve: Option<ResourceId>,
    motion: Option<ResourceId>,
    normal: Option<ResourceId>,
    albedo: Option<ResourceId>,
    visibility: Option<ResourceId>,
    materials: Option<ResourceId>,
    layers: Option<ResourceId>,
    gi: Option<GiIds>,
    fog: Option<FogIds>,
    behind: Option<ResourceId>,
    depth: ResourceId,
    shadow: ResourceId,
    history: Option<[ResourceId; 2]>,
    mask: ResourceId,
    steady_depth: ResourceId,
}

/// States which passes the settings call for and what they exchange.
fn build_graph(
    size: [u32; 2],
    settings: ViewSettings,
) -> Result<(RenderGraph<Pass>, Ids), GraphError> {
    let mut graph = GraphBuilder::default();
    let targets = settings.scene_targets();
    let sampled = TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
    let full = |label, format| TextureDesc {
        label,
        size: [size[0], size[1], 1],
        format,
        samples: 1,
        mips: 1,
        dimension: TextureDimension::D2,
        usage: sampled,
    };
    let multisampled = |desc| TextureDesc {
        samples: targets.samples(),
        usage: TextureUsages::RENDER_ATTACHMENT,
        ..desc
    };
    let volume = |label, size| TextureDesc {
        size,
        dimension: TextureDimension::D3,
        usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
        ..full(label, LIGHT_FORMAT)
    };

    let clusters = graph.import("light clusters");
    let culled = graph.next(clusters);
    graph.pass(Pass::ClusterCull, &[], &[culled]);

    let cascades = settings.cascades();
    let shadow = graph.texture(TextureDesc {
        size: [SHADOW_MAP_SIZE, SHADOW_MAP_SIZE, cascades as u32],
        ..full("shadow maps", SHADOW_FORMAT)
    });
    let mut shadows = shadow;
    for i in 0..cascades {
        if i > 0 {
            shadows = graph.next(shadows);
        }
        graph.pass(Pass::Shadow(i as u8), &[], &[shadows]);
    }
    let kept_maps = graph.import("lamp shadow maps");
    let lamp_shadows = graph.next(kept_maps);
    graph.pass(Pass::LampShadows, &[], &[lamp_shadows]);

    let msaa = targets == SceneTargets::Msaa;
    let gi_in_use = settings.gi_in_use() != GiMode::Off;
    let mirrors = gi_in_use && settings.debug == DebugView::Lit;
    let color = graph.texture(match msaa {
        true => multisampled(full("colour samples", HDR_FORMAT)),
        false => TextureDesc {
            usage: sampled | if mirrors { TextureUsages::COPY_SRC } else { TextureUsages::empty() },
            ..full("colour", HDR_FORMAT)
        },
    });
    let depth = graph.texture(match msaa {
        // Surfaces that light passes through read it.
        true => TextureDesc { usage: sampled, ..multisampled(full("depth samples", DEPTH_FORMAT)) },
        false => full("depth", DEPTH_FORMAT),
    });
    let resolve = msaa.then(|| graph.texture(full("colour", HDR_FORMAT)));
    let motion = (!msaa).then(|| graph.texture(full("motion", MOTION_FORMAT)));
    let is_full = targets == SceneTargets::Full;
    let normal = is_full.then(|| graph.texture(full("normals", NORMAL_FORMAT)));
    let albedo = is_full.then(|| graph.texture(full("reflectance", ALBEDO_FORMAT)));
    let mut targets_now = vec![color, depth];
    targets_now.extend(resolve.into_iter().chain(motion).chain(normal).chain(albedo));
    let mut kept = Vec::new();
    let mut finished_ids = None;
    let (mut visibility, mut materials) = (None, None);
    let mut lists = graph.import("meshlet lists");
    if settings.meshlets() {
        let mut pyramid = graph.import("depth pyramid");
        let mut depth_now = depth;
        let mut shown = graph.texture(full("visibility", VISIBILITY_FORMAT));
        visibility = Some(shown);
        for second in [false, true] {
            let found = graph.next(lists);
            graph.pass(Pass::CullMeshlets { second }, &[pyramid], &[found]);
            lists = found;
            if second {
                (shown, depth_now) = (graph.next(shown), graph.next(depth_now));
            }
            graph.pass(Pass::Visibility { second }, &[lists], &[shown, depth_now]);
            if !second {
                pyramid = graph.next(pyramid);
                graph.pass(Pass::DepthPyramid { second }, &[depth_now], &[pyramid]);
            }
        }
        let numbers = graph.texture(full("material numbers", MATERIAL_FORMAT));
        materials = Some(numbers);
        finished_ids = Some(shown);
        graph.pass(Pass::MaterialNumbers, &[shown], &[numbers]);
        targets_now[1] = depth_now;
        let shaded: Vec<_> = targets_now.iter().copied().filter(|t| *t != depth_now).collect();
        graph.pass(Pass::Resolve, &[shown, numbers, culled, shadows, lamp_shadows], &shaded);
        targets_now.iter_mut().for_each(|t| *t = graph.next(*t));
        // The next frame starts with the depth of everything in this one.
        let last = graph.next(pyramid);
        graph.pass(Pass::DepthPyramid { second: true }, &[targets_now[1]], &[last]);
        kept.push(last);
    }
    let splat_order = graph.import("splat order");
    let sorted = graph.next(splat_order);
    graph.pass(Pass::SortSplats, &[], &[sorted]);
    // With several samples, splats and clear surfaces are drawn at the end of the scene pass.
    let mut scene_reads = vec![culled, shadows, lamp_shadows];
    scene_reads.extend(msaa.then_some(sorted));
    graph.pass(Pass::Scene, &scene_reads, &targets_now);

    let (color_now, depth_now) = (targets_now[0], targets_now[1]);
    let mut motion_now = motion.map(|_| targets_now[2]);
    let mut finished = if msaa { targets_now[2] } else { color_now };
    let gi = gi_in_use.then(|| {
        let half = |label| TextureDesc {
            size: [size[0].div_ceil(2), size[1].div_ceil(2), 1],
            usage: TextureUsages::STORAGE_BINDING
                | TextureUsages::TEXTURE_BINDING
                // Tests read the result.
                | if cfg!(test) { TextureUsages::COPY_SRC } else { TextureUsages::empty() },
            ..full(label, LIGHT_FORMAT)
        };
        let pair = |graph: &mut GraphBuilder<Pass>, label| {
            [graph.texture(half(label)), graph.texture(half(label))]
        };
        let raw = pair(&mut graph, "found light");
        let smooth = ["smoothed light", "smoothed light"].map(|label| pair(&mut graph, label));
        let old_and_new = ["diffuse light", "glossy light", "lit surfaces"]
            .map(|label| graph.history(half(label)));
        let mut reads = targets_now.clone();
        reads.extend(old_and_new.map(|[old, _]| old));
        // Distance fields ask the shadow maps for the sun.
        reads.push(shadows);
        let mut writes = old_and_new.map(|[_, new]| new).to_vec();
        writes.extend(raw.iter().chain(smooth.as_flattened()));
        graph.pass(Pass::GatherLight, &reads, &writes);
        let grids = ["red light in the air", "green light in the air", "blue light in the air"]
            .map(|label| graph.history(volume(label, GLASS_CELLS)));
        let mut reads = targets_now.clone();
        reads.extend(grids.map(|[old, _]| old));
        reads.push(shadows);
        let glass = grids.map(|[_, new]| new);
        graph.pass(Pass::GatherGlassLight, &reads, &glass);
        let lit = graph.next(finished);
        graph.pass(Pass::ApplyLight, &smooth[0], &[lit]);
        finished = lit;
        GiIds { raw, history: old_and_new.map(|[_, new]| new), smooth, glass }
    });
    let fog = settings.shows_fog().then(|| {
        let [old, cells] = graph.history(volume("fog cells", FOG_CELLS));
        let marched = graph.texture(volume("fog", FOG_CELLS));
        graph.pass(Pass::FillFog, &[old, culled, shadows, lamp_shadows], &[cells, marched]);
        let fogged = graph.next(finished);
        graph.pass(Pass::ApplyFog, &[marched, depth_now], &[fogged]);
        finished = fogged;
        FogIds { cells, finished: marched }
    });

    let behind = mirrors.then(|| {
        let copy = TextureDesc {
            usage: TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
            ..full("image behind transparent surfaces", HDR_FORMAT)
        };
        let copy = graph.texture(copy);
        graph.pass(Pass::CopyImage, &[finished], &[copy]);
        copy
    });
    if let Some(motion) = motion_now.filter(|_| settings.debug == DebugView::Lit) {
        let through = graph.next(finished);
        let mut reads = vec![depth_now, culled, shadows, lamp_shadows];
        reads.extend(behind);
        reads.extend(gi.iter().flat_map(|gi| gi.glass));
        reads.extend(fog.iter().map(|fog| fog.finished));
        graph.pass(Pass::Blended, &reads, &[through]);
        let (over, moving) = (graph.next(through), graph.next(motion));
        graph.pass(Pass::Splats, &[sorted, depth_now], &[over, moving]);
        finished = over;
        motion_now = Some(moving);
    }

    let mut history = None;
    if let Some(motion) = motion_now.filter(|_| settings.uses_taa()) {
        let [previous, current] = graph.history(full("anti-aliased colour", HDR_FORMAT));
        graph.pass(Pass::Taa, &[finished, depth_now, motion, previous], &[current]);
        history = Some([previous, current]);
        finished = current;
    }

    let mask = graph.texture(full("selection mask", MASK_FORMAT));
    graph.pass(Pass::Mask, &[], &[mask]);
    let steady_depth = graph.texture(full("steady depth", DEPTH_FORMAT));
    graph.pass(Pass::SteadyDepth, &[], &[steady_depth]);
    let output = graph.import("viewport output");
    let shown = graph.next(output);
    let mut layers = None;
    if settings.debug == DebugView::Lit {
        graph.pass(Pass::Composite, &[finished, mask], &[shown]);
    } else {
        let count = graph.texture(full("overdraw", LAYERS_FORMAT));
        graph.pass(Pass::Overdraw, &[lists], &[count]);
        layers = Some(count);
        // The mask is not shown, but every view has one.
        let mut reads = vec![count, depth_now, mask];
        reads.extend(normal.map(|_| targets_now[3]));
        reads.extend(finished_ids);
        reads.extend(&kept);
        graph.pass(Pass::Debug, &reads, &[shown]);
    }
    let marked = graph.next(shown);
    graph.pass(Pass::Marks, &[steady_depth], &[marked]);

    let ids = Ids {
        color,
        resolve,
        motion,
        normal,
        albedo,
        visibility,
        materials,
        layers,
        gi,
        fog,
        behind,
        depth,
        shadow,
        history,
        mask,
        steady_depth,
    };
    kept.push(marked);
    Ok((graph.compile(&kept)?, ids))
}

impl ViewTarget {
    pub(crate) fn new(
        device: &wgpu::Device,
        shared: &Shared,
        passes: Option<(&MeshletPasses, &LightPasses)>,
        size: [u32; 2],
        settings: ViewSettings,
        old: Textures,
        lamp_shadows: Option<LampShadows>,
    ) -> Self {
        let (graph, ids) =
            build_graph(size, settings).unwrap_or_else(|e| unreachable!("the frame graph: {e}"));
        let textures = Textures::new(device, &graph, old);
        let lamp_shadows = lamp_shadows.filter(|l| l.suits(settings.tier));
        let lamp_shadows = lamp_shadows.unwrap_or_else(|| LampShadows::new(device, settings.tier));
        let attachments =
            attach(device, shared, passes, size, settings, &graph, &textures, &ids, &lamp_shadows);
        let output = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("viewport output"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: OUTPUT_FORMAT,
            usage: TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        Self {
            size,
            settings,
            graph,
            textures,
            attachments,
            lamp_shadows,
            glass: None,
            glass_frames: 0,
            output_view: output.create_view(&Default::default()),
            #[cfg(not(target_arch = "wasm32"))]
            output,
            frame: 0,
            previous_view_proj: None,
            previous_transforms: PreviousTransforms::default(),
            previous_splats: PreviousTransforms::default(),
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn settings(&self) -> ViewSettings {
        self.settings
    }
    /// The finished image, sRGB-encoded.
    pub fn output_view(&self) -> &wgpu::TextureView {
        &self.output_view
    }
    /// Approximate GPU memory of the view's textures.
    pub fn texture_bytes(&self) -> u64 {
        let output = u64::from(self.size[0]) * u64::from(self.size[1]) * 4;
        let reservoirs = self.attachments.gi.as_ref().map_or(0, |gi| gi.bytes);
        // The depth pyramid has fewer texels than the output, of the same size.
        let pyramid = if self.settings.meshlets() { output } else { 0 };
        self.textures.bytes() + output + reservoirs + pyramid + self.lamp_shadows.bytes()
    }
    /// Reflected light of the last frame, at half resolution.
    #[cfg(test)]
    pub(crate) fn diffuse_light(&self) -> Option<&wgpu::Texture> {
        let id = build_graph(self.size, self.settings).ok()?.1.gi?.history[0];
        self.textures.get(&self.graph, id, self.frame.is_multiple_of(2))
    }
    /// The same after it was smoothed between neighbours, as the image shows it.
    #[cfg(test)]
    pub(crate) fn smooth_light(&self) -> Option<&wgpu::Texture> {
        let id = build_graph(self.size, self.settings).ok()?.1.gi?.smooth[0][0];
        self.textures.get(&self.graph, id, false)
    }
    /// Binds the shadow maps of lamps again, after they were made.
    pub(crate) fn bind_frame(&mut self, device: &wgpu::Device, shared: &Shared) {
        let maps = &self.attachments.shadow_maps;
        self.attachments.frame_bindings = frame_bindings(device, shared, maps, &self.lamp_shadows);
    }
    pub(crate) fn aspect(&self) -> f32 {
        self.size[0] as f32 / self.size[1] as f32
    }
    /// Which of two history textures is written this frame.
    pub(crate) fn parity(&self) -> usize {
        (self.frame % 2) as usize
    }

    /// Shift of this frame's image, in clip space. Over 16 frames the shifts cover a pixel.
    pub(crate) fn jitter(&self) -> Vec2 {
        if !self.settings.uses_taa() {
            return Vec2::ZERO;
        }
        let halton = |base: u32| {
            let (mut i, mut fraction, mut sum) = (self.frame % 16 + 1, 1.0, 0.0);
            while i > 0 {
                fraction /= base as f32;
                sum += fraction * (i % base) as f32;
                i /= base;
            }
            sum - 0.5
        };
        Vec2::new(halton(2), halton(3)) * 2.0 / Vec2::new(self.size[0] as f32, self.size[1] as f32)
    }
}

fn frame_bindings(
    device: &wgpu::Device,
    shared: &Shared,
    shadow_maps: &wgpu::TextureView,
    lamp_shadows: &LampShadows,
) -> wgpu::BindGroup {
    bind_group(
        device,
        "frame",
        &shared.frame_layout,
        &[
            shared.frame_buffer.as_entire_binding(),
            shared.light_buffer.as_entire_binding(),
            shared.cluster_buffer.as_entire_binding(),
            BindingResource::TextureView(shadow_maps),
            BindingResource::Sampler(&shared.shadow_sampler),
            BindingResource::TextureView(lamp_shadows.view()),
            lamp_shadows.uniform().as_entire_binding(),
        ],
    )
}

#[allow(clippy::too_many_arguments)]
fn attach(
    device: &wgpu::Device,
    shared: &Shared,
    passes: Option<(&MeshletPasses, &LightPasses)>,
    size: [u32; 2],
    settings: ViewSettings,
    graph: &RenderGraph<Pass>,
    textures: &Textures,
    ids: &Ids,
    lamp_shadows: &LampShadows,
) -> Attachments {
    let texture = |id, odd| {
        textures.get(graph, id, odd).unwrap_or_else(|| unreachable!("the pass using it runs"))
    };
    let view = |id| texture(id, false).create_view(&Default::default());
    let color = view(ids.color);
    let resolve = ids.resolve.map(view);
    let motion = ids.motion.map(view);
    let normal = ids.normal.map(view);
    let albedo = ids.albedo.map(view);
    let layers = ids.layers.map(view);
    let depth = view(ids.depth);
    let mask = view(ids.mask);
    let shadow = texture(ids.shadow, false);
    let shadow_layers = (0..settings.cascades() as u32).map(|layer| {
        shadow.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: layer,
            array_layer_count: Some(1),
            ..Default::default()
        })
    });
    let shadow_view = shadow.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let frame_bindings = frame_bindings(device, shared, &shadow_view, lamp_shadows);

    let history = ids.history.map(|[_, current]| {
        [false, true].map(|odd| texture(current, odd).create_view(&Default::default()))
    });
    let finished = resolve.as_ref().unwrap_or(&color);
    let taa_bindings = history.as_ref().zip(motion.as_ref()).map(|(history, motion)| {
        // Even frames read what odd frames wrote, and the other way round.
        [&history[1], &history[0]].map(|previous| {
            bind_group(
                device,
                "anti-aliasing",
                &shared.taa_layout,
                &[
                    BindingResource::TextureView(finished),
                    BindingResource::TextureView(&depth),
                    BindingResource::TextureView(motion),
                    BindingResource::TextureView(previous),
                    BindingResource::Sampler(&shared.linear_sampler),
                ],
            )
        })
    });
    let composite_bindings = [0, 1].map(|parity| {
        let shown = history.as_ref().map_or(finished, |h| &h[parity]);
        bind_group(
            device,
            "composite",
            &shared.composite_layout,
            &[BindingResource::TextureView(shown), BindingResource::TextureView(&mask)],
        )
    });
    let by_parity = |id| [false, true].map(|odd| texture(id, odd).create_view(&Default::default()));
    let light_passes = passes.map(|(_, light)| light);
    let surfaces = normal.as_ref().zip(albedo.as_ref()).zip(motion.as_ref());
    let glass_light = ids.gi.as_ref().zip(light_passes).map(|(ids, passes)| {
        let [red, green, blue] = ids.glass.map(by_parity);
        let ([r0, r1], [g0, g1], [b0, b1]) = (red, green, blue);
        let grids = [[r0, g0, b0], [r1, g1, b1]];
        GlassLightViews::new(device, passes, shared, grids, &color)
    });
    let gi = ids.gi.as_ref().zip(light_passes).zip(surfaces);
    let gi = gi.map(|((ids, passes), ((normal, albedo), motion))| {
        let textures = GiTextures {
            mode: settings.gi_in_use(),
            size: size.map(|s| s.div_ceil(2)),
            gbuffer: [&depth, normal, albedo, motion],
            color: &color,
            raw: ids.raw.map(view),
            history: ids.history.map(by_parity),
            smooth: ids.smooth.map(|pair| pair.map(view)),
        };
        GiViews::new(device, passes, &textures)
    });
    let fog = ids.fog.as_ref().zip(light_passes).map(|(ids, passes)| {
        let (cells, finished) = (by_parity(ids.cells), view(ids.finished));
        FogViews::new(device, passes, shared, &cells, finished, &depth)
    });
    let meshlet_passes = passes.map(|(meshlets, _)| meshlets).filter(|_| settings.meshlets());
    let pyramid = meshlet_passes.map(|passes| Pyramid::new(device, passes, size, &depth));
    let meshlet_views = pyramid.as_ref().zip(meshlet_passes).zip(ids.visibility.zip(ids.materials));
    let meshlet_views = meshlet_views.map(|((pyramid, passes), (visibility, materials))| {
        let visibility = view(visibility);
        MeshletViews {
            visibility_bindings: bind_group(
                device,
                "visibility",
                &passes.visibility_layout,
                &[BindingResource::TextureView(&visibility)],
            ),
            materials: view(materials),
            visibility,
            pyramid: pyramid.all.clone(),
            pyramid_steps: pyramid.steps.clone(),
        }
    });
    let debug_bindings = layers.as_ref().zip(normal.as_ref()).map(|(layers, normal)| {
        // Tier 0 has no visibility buffer and no pyramid, nor the views that show them.
        let blank = |format| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("blank"),
                size: wgpu::Extent3d::default(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            texture.create_view(&Default::default())
        };
        let visibility = match &meshlet_views {
            Some(views) => views.visibility.clone(),
            None => blank(VISIBILITY_FORMAT),
        };
        let pyramid = match &pyramid {
            Some(pyramid) => pyramid.view.clone(),
            None => blank(PYRAMID_FORMAT),
        };
        bind_group(
            device,
            "debug view",
            &shared.debug_layout,
            &[
                BindingResource::TextureView(&visibility),
                BindingResource::TextureView(&depth),
                BindingResource::TextureView(normal),
                BindingResource::TextureView(&pyramid),
                BindingResource::TextureView(layers),
            ],
        )
    });
    Attachments {
        normal,
        albedo,
        meshlets: meshlet_views,
        layers,
        debug_bindings,
        gi,
        glass_light,
        fog,
        behind: ids.behind.map(|id| BehindGlass {
            textures: [ids.color, id].map(|id| texture(id, false).clone()),
            view: view(id),
        }),
        shadow_layers: shadow_layers.collect(),
        shadow_maps: shadow_view,
        steady_depth: view(ids.steady_depth),
        color,
        resolve,
        motion,
        depth,
        history,
        mask,
        frame_bindings,
        taa_bindings,
        composite_bindings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_choose_the_passes() {
        let passes = |settings| build_graph([640, 360], settings).unwrap().0.passes().to_vec();
        let msaa = passes(ViewSettings::default());
        assert!(!msaa.contains(&Pass::Taa) && !msaa.contains(&Pass::Shadow(2)));
        let taa = passes(ViewSettings { taa: true, ..ViewSettings::default() });
        let at = |pass| taa.iter().position(|p| *p == pass).unwrap();
        assert!(at(Pass::Shadow(1)) < at(Pass::Scene) && at(Pass::Scene) < at(Pass::Taa));
        assert!(at(Pass::Taa) < at(Pass::Composite) && at(Pass::Composite) < at(Pass::Marks));
    }

    #[test]
    fn meshlets_are_culled_twice_and_shaded_once() {
        let settings =
            ViewSettings { tier: RenderTier::Tier1, taa: true, ..ViewSettings::default() };
        let passes = build_graph([640, 360], settings).unwrap().0.passes().to_vec();
        let at = |pass| passes.iter().position(|p| *p == pass).unwrap();
        let order = [
            Pass::CullMeshlets { second: false },
            Pass::Visibility { second: false },
            Pass::DepthPyramid { second: false },
            Pass::CullMeshlets { second: true },
            Pass::Visibility { second: true },
            Pass::MaterialNumbers,
            Pass::Resolve,
            Pass::Scene,
            Pass::DepthPyramid { second: true },
        ];
        assert!(order.windows(2).all(|p| at(p[0]) < at(p[1])), "{passes:?}");
        assert!(at(Pass::Shadow(3)) < at(Pass::Resolve) && at(Pass::Scene) < at(Pass::Taa));
    }

    #[test]
    fn previous_transforms_belong_to_the_frame_before() {
        let mut previous = PreviousTransforms::default();
        let (id, at) = (EntityId(1), |x: f32| ([[x; 4]; 3], x as u64));
        previous.begin();
        assert_eq!(previous.replace(id, at(1.0)), at(1.0));
        previous.begin();
        assert_eq!(previous.replace(id, at(2.0)), at(1.0));
        previous.begin();
        previous.begin();
        assert_eq!(previous.replace(id, at(3.0)), at(3.0), "it was hidden for a frame");
    }
}
