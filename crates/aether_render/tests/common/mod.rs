//! A shared device and helpers to render scenes in tests.
#![allow(dead_code)]

use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, OnceLock};

use aether_core::dcc::sculpt::SculptSurface;
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub renderer: Renderer,
}

/// A device for one test alone.
pub struct Borrowed {
    gpu: MutexGuard<'static, Gpu>,
    _alone: MutexGuard<'static, ()>,
}

impl Deref for Borrowed {
    type Target = Gpu;

    fn deref(&self) -> &Gpu {
        &self.gpu
    }
}

impl DerefMut for Borrowed {
    fn deref_mut(&mut self) -> &mut Gpu {
        &mut self.gpu
    }
}

/// One device shared by all tests; a poisoned lock means another test already failed.
pub fn gpu() -> Borrowed {
    static GPU: OnceLock<Mutex<Gpu>> = OnceLock::new();
    open(&GPU, false)
}

/// A device with everything the adapter offers, for Tier 1 and 2.
pub fn full_gpu() -> Borrowed {
    static GPU: OnceLock<Mutex<Gpu>> = OnceLock::new();
    open(&GPU, true)
}

fn open(gpu: &'static OnceLock<Mutex<Gpu>>, full: bool) -> Borrowed {
    // For both devices: the Vulkan loader of Linux crashes if one is opened while another is used.
    static ALONE: Mutex<()> = Mutex::new(());
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let gpu = gpu.get_or_init(|| {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            flags: wgpu::InstanceFlags::debugging(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("a graphics adapter");
        // Default limits are the WebGPU baseline, so this also guards web compatibility.
        let descriptor =
            if full { device_descriptor(&adapter) } else { wgpu::DeviceDescriptor::default() };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor)).unwrap();
        let renderer = Renderer::new(&device, &queue).unwrap();
        Mutex::new(Gpu { device, queue, renderer })
    });
    Borrowed { gpu: gpu.lock().unwrap_or_else(|e| e.into_inner()), _alone }
}

pub fn scene(entities: Vec<EntityDesc>) -> CommandBus {
    let mut bus = CommandBus::default();
    for entity in entities {
        bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap();
    }
    bus
}

pub fn material(base_color: Vec3) -> Material {
    Material { base_color, roughness: 0.9, ..Material::default() }
}

pub fn sun() -> EntityDesc {
    EntityDesc::light("Sun", Light::SUN)
        .at(Transform::IDENTITY
            .with_rotation(Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-0.9)))
}

pub fn front_view() -> CameraView {
    CameraView::looking_at(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, 0.9, 0.1)
}

pub struct Shot<'a> {
    pub name: &'a str,
    pub size: [u32; 2],
    pub settings: ViewSettings,
    pub camera: CameraView,
    pub selected: Option<EntityId>,
    pub grid: bool,
    pub overlay: Option<EditOverlay>,
    pub weights: Option<WeightOverlay>,
    /// Room for surfaces that light passes through, see `Renderer::sort_layers`.
    pub layers: Option<u32>,
    /// See `Renderer::simplify_up_to`.
    pub tolerance: Option<f32>,
}

impl<'a> Shot<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            size: [320, 200],
            settings: ViewSettings::default(),
            camera: front_view(),
            selected: None,
            grid: false,
            overlay: None,
            weights: None,
            layers: None,
            tolerance: None,
        }
    }

    pub fn take(&self, bus: &CommandBus) -> Image {
        self.take_sculpted(bus, None)
    }

    pub fn take_sculpted(
        &self,
        bus: &CommandBus,
        sculpted: Option<(EntityId, &SculptSurface)>,
    ) -> Image {
        self.take_and(bus, sculpted, |_| ()).0
    }

    /// Also asks the renderer something before other tests, which share it, get a turn.
    pub fn take_and<R>(
        &self,
        bus: &CommandBus,
        sculpted: Option<(EntityId, &SculptSurface)>,
        ask: impl FnOnce(&Renderer) -> R,
    ) -> (Image, R) {
        let tier0 = self.settings.tier == RenderTier::Tier0;
        let mut gpu = if tier0 { gpu() } else { full_gpu() };
        let Gpu { device, queue, renderer } = &mut *gpu;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let input = FrameInput {
            scene: bus.scene(),
            camera: self.camera,
            selected: self.selected,
            show_grid: self.grid,
            sculpted,
            overlay: self.overlay,
        };
        if !tier0 {
            prepare(device, queue, renderer, &input);
        }
        renderer.show_weights(self.weights);
        renderer.sort_layers(self.layers);
        renderer.simplify_up_to(self.tolerance);
        let image = capture(renderer, device, queue, self.size, self.settings, &input).unwrap();
        renderer.show_weights(None);
        renderer.sort_layers(None);
        renderer.simplify_up_to(None);
        assert_eq!(pollster::block_on(scope.pop()).map(|e| e.to_string()), None);
        save(self.name, &image);
        let answer = ask(renderer);
        (image, answer)
    }
}

/// Renders until all meshlets are there.
pub fn prepare(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    input: &FrameInput<'_>,
) {
    let settings = ViewSettings { tier: RenderTier::Tier1, ..ViewSettings::default() };
    let mut target = renderer.create_target(device, [16, 16], settings);
    let start = std::time::Instant::now();
    loop {
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.render(device, queue, &mut encoder, &mut target, input);
        queue.submit([encoder.finish()]);
        if !renderer.is_preparing() {
            return;
        }
        assert!(start.elapsed().as_secs() < 30, "meshlets take too long");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Writes the image to the folder in `AETHER_TEST_IMAGES`, if that is set.
pub fn save(name: &str, image: &Image) {
    if let Ok(folder) = std::env::var("AETHER_TEST_IMAGES") {
        let path = std::path::Path::new(&folder).join(format!("{name}.png"));
        let mut png = png::Encoder::new(
            std::io::BufWriter::new(std::fs::File::create(path).unwrap()),
            image.width,
            image.height,
        );
        png.set_color(png::ColorType::Rgba);
        png.write_header().unwrap().write_image_data(&image.rgba).unwrap();
    }
}

/// The share of pixels where a channel differs by more than `limit`.
pub fn differing(a: &Image, b: &Image, limit: u8) -> f32 {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let pixels = a.rgba.as_chunks::<4>().0.iter().zip(b.rgba.as_chunks::<4>().0);
    let count = pixels.filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > limit));
    count.count() as f32 / (a.width * a.height) as f32
}
