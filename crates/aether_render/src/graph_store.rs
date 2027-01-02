//! Shaders, constants and textures of material graphs, updated when a graph changes.

use std::borrow::Cow;
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use aether_core::asset::material_graph::{
    ColorSpace, MAX_PARAMETERS, MAX_TEXTURES, SurfaceMode, TextureUse,
};
use aether_core::asset::texture::{SrgbCurve, Texture as CompressedTexture, halve};
use aether_core::asset::{BlockFormat, Compiled, ImageFile, MaterialGraph};
use aether_core::{GraphAsset, GraphId, Scene};
use wgpu::{BufferUsages, ShaderStages};

use crate::meshlet::MeshletPasses;
use crate::pipelines::{
    Look, SceneTargets, mesh_pipeline, pipeline_layout, resolve_pipeline, samples_shader,
};

/// Bindings and helpers that precede the generated code.
const LIBRARY: &str = include_str!(concat!(env!("OUT_DIR"), "/graph_library.wgsl"));
/// The same for shading a visibility buffer.
const RESOLVE_LIBRARY: &str = include_str!(concat!(env!("OUT_DIR"), "/graph_resolve.wgsl"));

/// Shaders to keep, so that undo and going back to earlier graphs need no compilation.
const SHADER_CACHE: usize = 64;

#[cfg(not(target_arch = "wasm32"))]
type DeviceCheck = Pin<Box<dyn Future<Output = Option<wgpu::Error>> + Send>>;
#[cfg(target_arch = "wasm32")]
type DeviceCheck = Pin<Box<dyn Future<Output = Option<wgpu::Error>>>>;

struct Shader {
    /// The code, or why it is not usable.
    module: Result<wgpu::ShaderModule, String>,
    /// By [`Look`] and [`SceneTargets`]; built when first needed.
    pipelines: [[Option<wgpu::RenderPipeline>; SceneTargets::COUNT]; Look::COUNT],
    /// The generated code for the visibility buffer, and its pipeline once it was needed.
    resolve_code: String,
    resolve: Option<wgpu::RenderPipeline>,
    /// The device's own verdict, which browsers deliver later.
    checks: Vec<DeviceCheck>,
}

struct Material {
    stamp: u64,
    /// Code of its shader, or why the graph has none.
    shader: Result<Arc<str>, String>,
    surface: SurfaceMode,
    textures: Vec<TextureUse>,
    parameters: wgpu::Buffer,
    bindings: wgpu::BindGroup,
}

struct Texture {
    /// Keeps the memory, so its address identifies the file.
    source: ImageFile,
    view: wgpu::TextureView,
}

pub struct GraphStore {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    cut_shadow_layout: wgpu::PipelineLayout,
    /// By [`SceneTargets`], for blended surfaces where pixels can be sorted.
    kept_layouts: Option<[wgpu::PipelineLayout; SceneTargets::COUNT]>,
    /// For the visibility buffer, on devices that can use one.
    resolve_layout: Option<wgpu::PipelineLayout>,
    sampler: wgpu::Sampler,
    white: wgpu::TextureView,
    shaders: HashMap<Arc<str>, Shader>,
    materials: HashMap<GraphId, Material>,
    textures: HashMap<TextureUse, Texture>,
    /// Counts compilations, for tests and statistics.
    compiled: u64,
}

fn validate(source: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map(drop)
    .map_err(|e| e.emit_to_string(source))
}

/// Compiles a graph and checks both of its shaders, as is done before a game is exported.
pub fn check_shader(graph: &MaterialGraph) -> Result<Compiled, String> {
    let compiled = graph.compile().map_err(|e| e.to_string())?;
    validate(&format!("{LIBRARY}{}", compiled.wgsl))?;
    validate(&format!("{RESOLVE_LIBRARY}{}", compiled.resolve_wgsl))?;
    Ok(compiled)
}

impl GraphStore {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame_layout: &wgpu::BindGroupLayout,
        shadow_layout: &wgpu::BindGroupLayout,
        kept_layouts: Option<&[wgpu::BindGroupLayout; SceneTargets::COUNT]>,
        meshlets: Option<&MeshletPasses>,
    ) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let mut entries = vec![
            entry(
                0,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
        ];
        entries.extend((0..MAX_TEXTURES as u32).map(|i| {
            entry(
                2 + i,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            )
        }));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material graph"),
            entries: &entries,
        });
        let resolve_layout = meshlets.map(|m| {
            let (geometry, visibility) = (Some(&m.geometry_layout), Some(&m.visibility_layout));
            let layouts = &[Some(frame_layout), Some(&layout), geometry, visibility];
            pipeline_layout(device, "material graph", layouts)
        });
        let layouts = [Some(frame_layout), Some(&layout)];
        let pipeline_layout = pipeline_layout(device, "material graph", &layouts);
        let layouts = [layouts[0], layouts[1], Some(shadow_layout)];
        let cut_shadow_layout =
            crate::pipelines::pipeline_layout(device, "material graph shadow", &layouts);
        let kept_layouts = kept_layouts.map(|kept| {
            kept.each_ref().map(|kept| {
                let layouts = [layouts[0], layouts[1], Some(kept)];
                crate::pipelines::pipeline_layout(device, "kept material graph", &layouts)
            })
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("material images"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        Self {
            layout,
            pipeline_layout,
            cut_shadow_layout,
            kept_layouts,
            resolve_layout,
            sampler,
            white: upload(device, queue, [1, 1], vec![255; 4], ColorSpace::Linear),
            shaders: HashMap::new(),
            materials: HashMap::new(),
            textures: HashMap::new(),
            compiled: 0,
        }
    }

    /// Brings the GPU data of all graphs up to date. Costs nothing while no graph changes.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        targets: SceneTargets,
        (resolve, sorted): (bool, bool),
    ) {
        for shader in self.shaders.values_mut() {
            let mut failure = None;
            shader.checks.retain_mut(|check| {
                match check.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                    Poll::Ready(error) => {
                        failure = error.map(|e| e.to_string()).or(failure.take());
                        false
                    }
                    Poll::Pending => true,
                }
            });
            if let Some(error) = failure {
                shader.module = Err(error);
            }
        }
        self.materials.retain(|id, _| scene.graph(*id).is_some());
        let mut changed = false;
        for (id, asset) in scene.graphs() {
            if self.materials.get(&id).is_none_or(|m| m.stamp != asset.stamp()) {
                self.update_material(device, queue, scene, id, asset);
                changed = true;
            }
            let index = targets.index();
            if let Some(Material { shader: Ok(code), surface, .. }) = self.materials.get(&id)
                && let Some(shader) = self.shaders.get_mut(code)
                && let Ok(module) = &shader.module
                && (Look::of(*surface, sorted)
                    .iter()
                    .any(|l| shader.pipelines[*l as usize][index].is_none())
                    || (resolve && surface.is_opaque() && shader.resolve.is_none()))
            {
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
                for &look in Look::of(*surface, sorted) {
                    let layout = match look {
                        Look::CutShadow => &self.cut_shadow_layout,
                        Look::Kept => match &self.kept_layouts {
                            Some(layouts) => &layouts[index],
                            None => continue,
                        },
                        _ => &self.pipeline_layout,
                    };
                    shader.pipelines[look as usize][index].get_or_insert_with(|| {
                        if (look, targets) == (Look::Kept, SceneTargets::Msaa) {
                            let module = samples_shader(device, &format!("{LIBRARY}{code}"));
                            return mesh_pipeline(device, &module, layout, targets, look);
                        }
                        mesh_pipeline(device, module, layout, targets, look)
                    });
                }
                let resolve = resolve && surface.is_opaque();
                if let Some(layout) = self.resolve_layout.as_ref().filter(|_| resolve) {
                    let source = format!("{RESOLVE_LIBRARY}{}", shader.resolve_code);
                    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("material graph resolve"),
                        source: wgpu::ShaderSource::Wgsl(source.into()),
                    });
                    shader.resolve = Some(resolve_pipeline(device, &module, layout));
                }
                let mut checks: [DeviceCheck; 2] =
                    [Box::pin(internal.pop()), Box::pin(scope.pop())];
                for check in &mut checks {
                    // Ready at once on desktop.
                    let context = &mut Context::from_waker(Waker::noop());
                    if let Poll::Ready(Some(error)) = check.as_mut().poll(context) {
                        shader.module = Err(error.to_string());
                    }
                }
                #[cfg(target_arch = "wasm32")]
                shader.checks.extend(checks);
            }
        }
        if !changed {
            return;
        }
        let Self { materials, textures, shaders, .. } = self;
        textures.retain(|t, _| materials.values().any(|m| m.textures.contains(t)));
        if shaders.len() > SHADER_CACHE {
            shaders.retain(|code, _| materials.values().any(|m| m.shader.as_ref() == Ok(code)));
        }
    }

    fn update_material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        id: GraphId,
        asset: &GraphAsset,
    ) {
        let stamp = asset.stamp();
        let is_checked = asset.compiled.is_some();
        let compiled = match &asset.compiled {
            Some(compiled) => Ok(compiled.as_ref().clone()),
            None => asset.graph.compile(),
        };
        let surface = compiled.as_ref().map_or(SurfaceMode::Opaque, |c| c.surface);
        let (shader, values, textures) = match compiled {
            Ok(compiled) => {
                let shader = match self.shaders.get_key_value(compiled.wgsl.as_str()) {
                    Some((code, _)) => code.clone(),
                    None => {
                        let code = compiled.wgsl.into();
                        self.compile(device, code, compiled.resolve_wgsl, is_checked)
                    }
                };
                (Ok(shader), compiled.parameters, compiled.textures)
            }
            Err(error) => (Err(error.to_string()), Vec::new(), Vec::new()),
        };
        let mut new_images = false;
        for &(image, color_space) in &textures {
            let Some(asset) = scene.image(image) else { continue };
            if self
                .textures
                .get(&(image, color_space))
                .is_none_or(|t| t.source.address() != asset.file.address())
            {
                let source = asset.file.clone();
                let view = upload_image(device, queue, &asset.file, color_space);
                self.textures.insert((image, color_space), Texture { source, view });
                new_images = true;
            }
        }
        // Changed constants only need new buffer contents.
        if let Some(material) = self.materials.get_mut(&id)
            && material.textures == textures
            && !new_images
        {
            queue.write_buffer(&material.parameters, 0, bytemuck::cast_slice(&values));
            (material.stamp, material.shader, material.surface) = (stamp, shader, surface);
            return;
        }
        let parameters = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material parameters"),
            size: (MAX_PARAMETERS * size_of::<[f32; 4]>()) as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&parameters, 0, bytemuck::cast_slice(&values));
        let mut entries = vec![
            wgpu::BindGroupEntry { binding: 0, resource: parameters.as_entire_binding() },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            },
        ];
        entries.extend((0..MAX_TEXTURES).map(|i| {
            let texture = textures.get(i).and_then(|t| self.textures.get(t));
            wgpu::BindGroupEntry {
                binding: 2 + i as u32,
                resource: wgpu::BindingResource::TextureView(
                    texture.map_or(&self.white, |t| &t.view),
                ),
            }
        }));
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("material graph"),
            layout: &self.layout,
            entries: &entries,
        });
        let material = Material { stamp, shader, surface, textures, parameters, bindings };
        self.materials.insert(id, material);
    }

    fn compile(
        &mut self,
        device: &wgpu::Device,
        code: Arc<str>,
        resolve_code: String,
        is_checked: bool,
    ) -> Arc<str> {
        let source = format!("{LIBRARY}{code}");
        // Checked first, so that a broken shader never reaches the device.
        let verdict = if is_checked { Ok(()) } else { validate(&source) };
        let module = verdict.map(|()| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("material graph"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        });
        self.compiled += 1;
        let shader = Shader {
            module,
            pipelines: Default::default(),
            resolve_code,
            resolve: None,
            checks: Vec::new(),
        };
        self.shaders.insert(code.clone(), shader);
        code
    }

    /// What to draw a material with, or `None` if it does not work.
    pub fn get(
        &self,
        id: GraphId,
        targets: SceneTargets,
        look: Look,
    ) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)> {
        let material = self.materials.get(&id)?;
        let shader = self.shaders.get(material.shader.as_ref().ok()?)?;
        shader.module.as_ref().ok()?;
        Some((shader.pipelines[look as usize][targets.index()].as_ref()?, &material.bindings))
    }

    /// The same for the visibility buffer.
    pub fn get_resolve(&self, id: GraphId) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)> {
        let material = self.materials.get(&id)?;
        let shader = self.shaders.get(material.shader.as_ref().ok()?)?;
        shader.module.as_ref().ok()?;
        Some((shader.resolve.as_ref()?, &material.bindings))
    }

    /// Memory of all material images with their smaller versions.
    pub fn texture_bytes(&self) -> u64 {
        let bytes = |t: &Texture| {
            let texture = t.view.texture();
            let (size, format) = (texture.size(), texture.format());
            let (width, height) = format.block_dimensions();
            let block = u64::from(format.block_copy_size(None).unwrap_or(4));
            u64::from(size.width / width) * u64::from(size.height / height) * block
        };
        self.textures.values().map(|t| bytes(t) * 4 / 3).sum()
    }
    /// Why a material is shown in magenta.
    pub fn error(&self, id: GraphId) -> Option<&str> {
        let code = match &self.materials.get(&id)?.shader {
            Ok(code) => code,
            Err(error) => return Some(error),
        };
        self.shaders.get(code)?.module.as_ref().err().map(String::as_str)
    }

    pub fn compiled(&self) -> u64 {
        self.compiled
    }
}

fn upload_image(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    file: &ImageFile,
    color_space: ColorSpace,
) -> wgpu::TextureView {
    let max = device.limits().max_texture_dimension_2d;
    let fits = file.size().iter().all(|&s| s <= max);
    let view = match file.texture().filter(|_| fits) {
        Some(texture) => texture.and_then(|t| upload_compressed(device, queue, &t, color_space)),
        None if fits => {
            file.decode().map(|pixels| upload(device, queue, file.size(), pixels, color_space))
        }
        None => Err("the image is too large".to_owned()),
    };
    // Damaged files show as magenta.
    view.unwrap_or_else(|_| upload(device, queue, [1, 1], vec![255, 0, 255, 255], color_space))
}

/// Hands blocks to the device as they are, or as pixels if it does not know them.
fn upload_compressed(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &CompressedTexture,
    color_space: ColorSpace,
) -> Result<wgpu::TextureView, String> {
    use wgpu::{AstcBlock, AstcChannel, Features, TextureFormat};
    let is_srgb = color_space == ColorSpace::Srgb;
    let (feature, format) = match texture.format {
        BlockFormat::Bc7 if is_srgb => {
            (Features::TEXTURE_COMPRESSION_BC, TextureFormat::Bc7RgbaUnormSrgb)
        }
        BlockFormat::Bc7 => (Features::TEXTURE_COMPRESSION_BC, TextureFormat::Bc7RgbaUnorm),
        BlockFormat::Astc => {
            let channel = if is_srgb { AstcChannel::UnormSrgb } else { AstcChannel::Unorm };
            let format = TextureFormat::Astc { block: AstcBlock::B4x4, channel };
            (Features::TEXTURE_COMPRESSION_ASTC, format)
        }
    };
    let count = texture.levels().len();
    if device.features().contains(feature) {
        let levels = texture.levels().iter().map(|l| Cow::Borrowed(l.as_slice()));
        return Ok(create(device, queue, texture.size(), format, levels));
    }
    let levels: Vec<_> =
        (0..count).map(|l| texture.decode(l).map(Cow::Owned)).collect::<Result<_, _>>()?;
    Ok(create(device, queue, texture.size(), pixel_format(color_space), levels.into_iter()))
}

const fn pixel_format(color_space: ColorSpace) -> wgpu::TextureFormat {
    match color_space {
        ColorSpace::Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        ColorSpace::Linear => wgpu::TextureFormat::Rgba8Unorm,
    }
}

/// Creates a texture with all its mip levels.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    [width, height]: [u32; 2],
    pixels: Vec<u8>,
    color_space: ColorSpace,
) -> wgpu::TextureView {
    let curve = (color_space == ColorSpace::Srgb).then(SrgbCurve::new);
    let count = width.max(height).ilog2() + 1;
    let (mut w, mut h) = (width as usize, height as usize);
    let mut last = Some(pixels);
    let levels = (0..count).map_while(|_| {
        let level = last.take()?;
        last = Some(halve(&level, w, h, curve.as_ref()));
        (w, h) = ((w / 2).max(1), (h / 2).max(1));
        Some(Cow::Owned(level))
    });
    create(device, queue, [width, height], pixel_format(color_space), levels)
}

/// Creates a texture from the content of its levels, which are as many as it can have.
fn create<'a>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    [width, height]: [u32; 2],
    format: wgpu::TextureFormat,
    levels: impl Iterator<Item = Cow<'a, [u8]>>,
) -> wgpu::TextureView {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("material image"),
        size,
        mip_level_count: size.max_mips(wgpu::TextureDimension::D2),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let (block_width, _) = format.block_dimensions();
    let block = format.block_copy_size(None).unwrap_or(4);
    for (level, content) in (0..).zip(levels) {
        // Blocks may stick out of small levels.
        let part = size.mip_level_size(level, wgpu::TextureDimension::D2).physical_size(format);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &content,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(part.width / block_width * block),
                rows_per_image: None,
            },
            part,
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_code_is_reported_before_it_reaches_the_device() {
        let error = validate(&format!("{LIBRARY}fn material() {{ nonsense }}")).unwrap_err();
        assert!(!error.is_empty());
        assert!(
            validate(&format!("{LIBRARY}{}", MaterialGraph::default().compile().unwrap().wgsl))
                .is_ok()
        );
    }
}
