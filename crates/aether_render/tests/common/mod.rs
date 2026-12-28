//! A shared device and helpers to render scenes in tests.
#![allow(dead_code)]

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

/// One device shared by all tests; a poisoned lock means another test already failed.
pub fn gpu() -> MutexGuard<'static, Gpu> {
    static GPU: OnceLock<Mutex<Gpu>> = OnceLock::new();
    GPU.get_or_init(|| {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            flags: wgpu::InstanceFlags::debugging(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("a graphics adapter");
        // Default limits are the WebGPU baseline, so this also guards web compatibility.
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let renderer = Renderer::new(&device, &queue).unwrap();
        Mutex::new(Gpu { device, queue, renderer })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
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
    pub msaa: Msaa,
    pub camera: CameraView,
    pub selected: Option<EntityId>,
    pub grid: bool,
    pub overlay: Option<EditOverlay>,
}

impl<'a> Shot<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            size: [320, 200],
            msaa: Msaa::X4,
            camera: front_view(),
            selected: None,
            grid: false,
            overlay: None,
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
        let mut gpu = gpu();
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
        let image = capture(renderer, device, queue, self.size, self.msaa, &input).unwrap();
        assert!(pollster::block_on(scope.pop()).is_none(), "no validation errors");
        if let Ok(folder) = std::env::var("AETHER_TEST_IMAGES") {
            let path = std::path::Path::new(&folder).join(format!("{}.png", self.name));
            let mut png = png::Encoder::new(
                std::io::BufWriter::new(std::fs::File::create(path).unwrap()),
                image.width,
                image.height,
            );
            png.set_color(png::ColorType::Rgba);
            png.write_header().unwrap().write_image_data(&image.rgba).unwrap();
        }
        image
    }
}
