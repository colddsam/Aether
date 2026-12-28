//! Renders real frames offscreen and checks the pixels. Needs a GPU or software adapter.
//! Set `AETHER_TEST_IMAGES=<folder>` to also write the images as PNG files.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::{Mutex, MutexGuard, OnceLock};

use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
}

/// One device shared by all tests; a poisoned lock means another test already failed.
fn gpu() -> MutexGuard<'static, Gpu> {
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
        let renderer = Renderer::new(&device).unwrap();
        Mutex::new(Gpu { device, queue, renderer })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

fn scene(entities: Vec<EntityDesc>) -> CommandBus {
    let mut bus = CommandBus::default();
    for entity in entities {
        bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap();
    }
    bus
}

fn material(base_color: Vec3) -> Material {
    Material { base_color, roughness: 0.9, ..Material::default() }
}

fn sun() -> EntityDesc {
    EntityDesc::light("Sun", Light::SUN)
        .at(Transform::IDENTITY
            .with_rotation(Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-0.9)))
}

fn front_view() -> CameraView {
    CameraView::looking_at(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, 0.9, 0.1)
}

struct Shot {
    name: &'static str,
    size: [u32; 2],
    msaa: Msaa,
    camera: CameraView,
    selected: Option<EntityId>,
    grid: bool,
}

impl Shot {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            size: [320, 200],
            msaa: Msaa::X4,
            camera: front_view(),
            selected: None,
            grid: false,
        }
    }

    fn take(&self, bus: &CommandBus) -> Image {
        let mut gpu = gpu();
        let Gpu { device, queue, renderer } = &mut *gpu;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let input = FrameInput {
            scene: bus.scene(),
            camera: self.camera,
            selected: self.selected,
            show_grid: self.grid,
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

fn luma([r, g, b, _]: [u8; 4]) -> i32 {
    (i32::from(r) * 2 + i32::from(g) * 5 + i32::from(b)) / 8
}

#[test]
fn lit_mesh_covers_the_sky() {
    let red = EntityDesc::mesh(Primitive::Cube, material(Vec3::new(0.8, 0.02, 0.02)));
    let image = Shot::new("cube").take(&scene(vec![sun(), red]));
    let [r, g, b, a] = image.pixel(160, 100);
    assert!(r > 100 && g < 80 && b < 80 && a == 255, "cube is red: {r} {g} {b}");
    let [r, _, b, _] = image.pixel(160, 4);
    assert!(b > r, "sky is blue: {r} {b}");
}

#[test]
fn nearer_mesh_wins_regardless_of_order() {
    let red = EntityDesc::mesh(Primitive::Cube, material(Vec3::X))
        .at(Transform::from_translation(Vec3::Z));
    let green = EntityDesc::mesh(Primitive::Sphere, material(Vec3::Y));
    for (name, entities) in
        [("order_a", vec![sun(), red.clone(), green.clone()]), ("order_b", vec![green, red, sun()])]
    {
        let [r, g, ..] = Shot::new(name).take(&scene(entities)).pixel(160, 100);
        assert!(r > g, "red cube is in front: {r} {g}");
    }
}

#[test]
fn msaa_smooths_edges() {
    let cube = EntityDesc::mesh(
        Primitive::Cube,
        Material { emissive: Vec3::ONE, emissive_strength: 1.0, ..Material::default() },
    )
    .at(Transform::IDENTITY.with_rotation(Quat::from_rotation_z(0.2)));
    let mut bus = scene(vec![cube]);
    let black = Environment {
        zenith: Vec3::ZERO,
        horizon: Vec3::ZERO,
        ground: Vec3::ZERO,
        ..Environment::default()
    };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment: black })
        .unwrap();
    let partial = |name, msaa| {
        let image = Shot { msaa, ..Shot::new(name) }.take(&bus);
        let inside = image.pixel(160, 100)[0];
        assert!(inside > 100);
        image.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] > 12 && p[0] < inside - 12).count()
    };
    let (off, on) = (partial("msaa_off", Msaa::Off), partial("msaa_4x", Msaa::X4));
    assert!(on > off + 100, "blended edge pixels: {off} without, {on} with MSAA");
}

#[test]
fn clustered_point_lights_match_their_range() {
    // Many small lights along a wall: each must brighten only its own neighbourhood.
    let wall = EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.8)))
        .at(Transform::IDENTITY.with_scale(Vec3::new(40.0, 20.0, 0.1)));
    let mut entities = vec![wall];
    for i in 0..40 {
        let position = Vec3::new(i as f32 - 19.5, 0.0, 0.5);
        let light =
            Light { kind: LightKind::Point { range: 1.5 }, color: Vec3::ONE, intensity: 6.0 };
        entities.push(EntityDesc::light("p", light).at(Transform::from_translation(position)));
    }
    let bus = scene(entities);
    let camera = CameraView::looking_at(Vec3::new(0.0, 0.0, 30.0), Vec3::ZERO, 0.9, 0.1);
    let image = Shot { camera, size: [640, 360], ..Shot::new("clusters") }.take(&bus);
    for x in (90..550).step_by(20) {
        let (lit, dark) = (luma(image.pixel(x, 180)), luma(image.pixel(x, 90)));
        assert!(lit > dark + 25, "column {x}: lit {lit}, dark {dark}");
    }
}

#[test]
fn selection_outline_surrounds_the_mesh() {
    let bus = scene(vec![sun(), EntityDesc::mesh(Primitive::Sphere, material(Vec3::splat(0.5)))]);
    let id = bus.scene().roots()[1];
    let plain = Shot::new("unselected").take(&bus);
    let outlined = Shot { selected: Some(id), ..Shot::new("selected") }.take(&bus);
    let orange = |i: &Image| {
        i.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 200 && (90..190).contains(&p[1]) && p[2] < 90)
            .count()
    };
    assert_eq!(orange(&plain), 0);
    assert!(orange(&outlined) > 150);
    assert_eq!(plain.pixel(160, 100), outlined.pixel(160, 100), "the inside is unchanged");
}

#[test]
fn grid_shows_on_the_ground_only() {
    let bus = scene(vec![]);
    let camera = CameraView::looking_at(Vec3::new(3.0, 3.0, 6.0), Vec3::ZERO, 0.9, 0.1);
    let shot = |name, grid| Shot { camera, grid, ..Shot::new(name) }.take(&bus);
    let (without, with) = (shot("no_grid", false), shot("grid", true));
    let changed = |rows: std::ops::Range<u32>| {
        rows.flat_map(|y| (0..320).map(move |x| (x, y)))
            .filter(|&(x, y)| (luma(with.pixel(x, y)) - luma(without.pixel(x, y))).abs() > 3)
            .count()
    };
    assert!(changed(100..200) > 1000);
    assert_eq!(changed(0..10), 0, "nothing above the horizon");
}

#[test]
fn mirrored_meshes_are_lit_like_unmirrored_ones() {
    // Every primitive is symmetric in x, so mirroring it must not change the image.
    let shot = |name, x_scale| {
        let mut entities = vec![sun()];
        for (i, primitive) in Primitive::ALL.into_iter().enumerate() {
            let position = Vec3::new((i as f32 - 3.0) * 1.3, 0.0, 0.0);
            let transform = Transform::from_translation(position)
                .with_scale(Vec3::new(x_scale, 1.0, 1.0))
                .with_rotation(Quat::from_rotation_x(0.5));
            entities.push(EntityDesc::mesh(primitive, material(Vec3::splat(0.7))).at(transform));
        }
        let camera = CameraView::looking_at(Vec3::new(0.0, 0.0, 7.0), Vec3::ZERO, 0.75, 0.1);
        Shot { camera, size: [900, 400], ..Shot::new(name) }.take(&scene(entities))
    };
    let (normal, mirrored) = (shot("primitives", 1.0), shot("mirrored", -1.0));
    let different =
        normal.rgba.iter().zip(&mirrored.rgba).filter(|(a, b)| a.abs_diff(**b) > 8).count();
    assert!(different < 200, "{different} channel values differ");
}

#[test]
fn extreme_sizes_are_clamped() {
    let bus = scene(vec![]);
    let image = Shot { size: [0, 1], ..Shot::new("tiny") }.take(&bus);
    assert_eq!((image.width, image.height), (1, 1));
}
