//! Compares global illumination on the GPU with a slow reference on the CPU.

use aether_core::glam::{Mat3, Quat, Vec3};
use aether_core::mesh::primitive_mesh;
use aether_core::*;

use crate::capture::render_and_read;
use crate::*;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
}

fn gpu() -> Gpu {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let options = wgpu::RequestAdapterOptions::default();
    let adapter = pollster::block_on(instance.request_adapter(&options)).unwrap();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&device_descriptor(&adapter))).unwrap();
    let renderer = Renderer::new(&device, &queue).unwrap();
    Gpu { device, queue, renderer }
}

struct Solid {
    primitive: Primitive,
    transform: Transform,
    color: Vec3,
    emissive: Vec3,
}

/// A white floor with a red wall, a green box and a glowing one.
fn solids() -> Vec<Solid> {
    let solid = |primitive, at: [f32; 3], scale: [f32; 3], color: [f32; 3], light: f32| Solid {
        primitive,
        transform: Transform::from_translation(at.into()).with_scale(scale.into()),
        color: color.into(),
        emissive: Vec3::splat(light),
    };
    use Primitive::{Cube, Plane, Sphere};
    vec![
        solid(Plane, [0.0; 3], [8.0, 1.0, 8.0], [0.7; 3], 0.0),
        solid(Cube, [-1.6, 1.0, 0.0], [0.2, 2.0, 4.0], [0.8, 0.1, 0.1], 0.0),
        solid(Cube, [1.4, 0.4, -0.6], [0.8; 3], [0.1, 0.7, 0.2], 0.0),
        solid(Cube, [0.6, 0.25, 0.9], [0.5; 3], [0.5; 3], 3.0),
        solid(Sphere, [0.1, 0.5, -0.9], [1.0; 3], [0.6, 0.6, 0.8], 0.0),
    ]
}

fn sun_rotation() -> Quat {
    Quat::from_rotation_y(1.1) * Quat::from_rotation_x(-0.8)
}

fn scene() -> CommandBus {
    let mut bus = CommandBus::default();
    let sun =
        EntityDesc::light("Sun", Light::SUN).at(Transform::IDENTITY.with_rotation(sun_rotation()));
    let lamp = EntityDesc::light("Lamp", Light::POINT)
        .at(Transform::from_translation(Vec3::new(-0.6, 1.4, 0.8)));
    let bodies = solids().into_iter().map(|s| {
        let material = Material {
            base_color: s.color,
            emissive: s.emissive,
            emissive_strength: 1.0,
            roughness: 1.0,
            metallic: 0.0,
        };
        EntityDesc::mesh(s.primitive, material).at(s.transform)
    });
    for entity in [sun, lamp].into_iter().chain(bodies) {
        bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap();
    }
    bus
}

struct World {
    triangles: Vec<([Vec3; 3], usize)>,
    solids: Vec<Solid>,
    environment: Environment,
}

impl World {
    fn new() -> Self {
        let solids = solids();
        let mut triangles = Vec::new();
        for (i, solid) in solids.iter().enumerate() {
            let (mesh, to_world) = (primitive_mesh(solid.primitive), solid.transform.affine());
            for t in mesh.indices.as_chunks::<3>().0 {
                let corners = t.map(|v| to_world.transform_point3(mesh.positions[v as usize]));
                triangles.push((corners, i));
            }
        }
        Self { triangles, solids, environment: Environment::default() }
    }

    fn trace(&self, origin: Vec3, direction: Vec3, limit: f32) -> Option<(f32, Vec3, usize)> {
        let mut best = None;
        let mut nearest = limit;
        for ([a, b, c], solid) in &self.triangles {
            let (e1, e2) = (*b - *a, *c - *a);
            let p = direction.cross(e2);
            let scale = 1.0 / e1.dot(p);
            let offset = origin - *a;
            let u = offset.dot(p) * scale;
            let q = offset.cross(e1);
            let v = direction.dot(q) * scale;
            let t = e2.dot(q) * scale;
            if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 1e-4 && t < nearest {
                nearest = t;
                let normal = e1.cross(e2).normalize();
                best =
                    Some((t, if normal.dot(direction) > 0.0 { -normal } else { normal }, *solid));
            }
        }
        best
    }

    fn sky(&self, direction: Vec3) -> Vec3 {
        let e = &self.environment;
        let above = e.horizon.lerp(e.zenith, direction.y.clamp(0.0, 1.0).powf(0.55));
        let t = ((direction.y + 0.015) / 0.03).clamp(0.0, 1.0);
        e.ground.lerp(above, t * t * (3.0 - 2.0 * t)) * e.ambient
    }

    /// Light that arrives at a point from other surfaces and the sky, divided by pi.
    fn indirect(&self, point: Vec3, normal: Vec3, rays: u32) -> Vec3 {
        let sun = sun_rotation() * Vec3::Z;
        let lamp = Vec3::new(-0.6, 1.4, 0.8);
        let LightKind::Point { range } = Light::POINT.kind else { unreachable!() };
        let side = if normal.x.abs() > 0.9 { Vec3::Y } else { Vec3::X };
        let tangent = side.cross(normal).normalize();
        let basis = Mat3::from_cols(tangent, normal.cross(tangent), normal);
        let mut sum = Vec3::ZERO;
        for i in 0..rays {
            // Evenly spread points in the unit square.
            let u = (i as f32 + 0.5) / rays as f32;
            let v = (i as f64 * 0.618_033_988_749_895).fract() as f32;
            let (r, angle) = (u.sqrt(), v * std::f32::consts::TAU);
            let local = Vec3::new(r * angle.cos(), r * angle.sin(), (1.0 - u).sqrt());
            let direction = basis * local;
            let Some((t, n, solid)) = self.trace(point + normal * 1e-3, direction, 1e6) else {
                sum += self.sky(direction);
                continue;
            };
            let at = point + normal * 1e-3 + direction * t + n * 1e-3;
            let mut arriving = Vec3::ZERO;
            if n.dot(sun) > 0.0 && self.trace(at, sun, 1e6).is_none() {
                arriving += Light::SUN.color * Light::SUN.intensity * n.dot(sun);
            }
            let to_lamp = lamp - at;
            let distance = to_lamp.length();
            let facing = n.dot(to_lamp / distance);
            if facing > 0.0 && self.trace(at, to_lamp / distance, distance).is_none() {
                let window = (1.0 - (distance / range).powi(4)).clamp(0.0, 1.0).powi(2);
                let light = Light::POINT.color * Light::POINT.intensity;
                arriving += light * window / (distance * distance) * facing;
            }
            let solid = &self.solids[solid];
            sum += solid.emissive + solid.color * arriving / std::f32::consts::PI;
        }
        sum / rays as f32
    }
}

/// Reads the smoothed-over-time diffuse light at half resolution.
fn read_light(gpu: &Gpu, target: &ViewTarget) -> Vec<[f32; 3]> {
    let texture = target.diffuse_light().unwrap();
    let (width, height) = (texture.width(), texture.height());
    let row = (width * 8).next_multiple_of(256);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = buffer.get_mapped_range(..).unwrap();
    let mut out = Vec::new();
    for line in mapped.chunks_exact(row as usize) {
        out.extend(
            line[..width as usize * 8]
                .as_chunks::<8>()
                .0
                .iter()
                .map(|texel| [0, 2, 4].map(|i| half(u16::from_le_bytes([texel[i], texel[i + 1]])))),
        );
    }
    out
}

fn half(bits: u16) -> f32 {
    let (exponent, fraction) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023));
    match exponent {
        0 => fraction * 2f32.powi(-24),
        _ => (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15),
    }
}

const SIZE: [u32; 2] = [240, 160];

fn camera() -> CameraView {
    CameraView::looking_at(Vec3::new(0.6, 2.2, 4.2), Vec3::new(0.0, 0.4, 0.0), 0.9, 0.1)
}

/// Light on the surfaces seen by a grid of pixels: from the GPU and from the reference.
fn compare(gi: GiMode) -> Vec<(Vec3, Vec3)> {
    let bus = scene();
    let mut gpu = gpu();
    // Without a jitter, every frame shows the same points.
    let settings = ViewSettings { tier: RenderTier::Tier2, gi, ..ViewSettings::default() };
    let mut target = gpu.renderer.create_target(&gpu.device, SIZE, settings);
    let input = FrameInput {
        scene: bus.scene(),
        camera: camera(),
        selected: None,
        show_grid: false,
        sculpted: None,
        overlay: None,
    };
    let half_size = SIZE.map(|s| s / 2);
    let mut average = vec![Vec3::ZERO; (half_size[0] * half_size[1]) as usize];
    let rounds = 10;
    for round in 0..rounds + 1 {
        for _ in 0..32 {
            let Gpu { device, queue, renderer } = &mut gpu;
            render_and_read(renderer, device, queue, &mut target, &input).unwrap();
        }
        if round > 0 {
            for (sum, light) in average.iter_mut().zip(read_light(&gpu, &target)) {
                *sum += Vec3::from(light) / rounds as f32;
            }
        }
    }

    let world = World::new();
    let view = camera();
    let tan = (view.fov_y * 0.5).tan();
    let mut pairs = Vec::new();
    for y in (6..half_size[1] - 6).step_by(9) {
        for x in (6..half_size[0] - 6).step_by(9) {
            let place = [x, y].map(|v| v as f32 * 2.0 + 0.5);
            let ndc = [place[0] / SIZE[0] as f32, place[1] / SIZE[1] as f32].map(|v| v * 2.0 - 1.0);
            let aspect = SIZE[0] as f32 / SIZE[1] as f32;
            let direction = (view.forward() + view.right() * ndc[0] * tan * aspect
                - view.up() * ndc[1] * tan)
                .normalize();
            let Some((t, normal, solid)) = world.trace(view.eye, direction, 1e6) else { continue };
            if world.solids[solid].primitive == Primitive::Sphere {
                // Shading normals differ from those of its triangles.
                continue;
            }
            let expected = world.indirect(view.eye + direction * t, normal, 1500);
            pairs.push((average[(y * half_size[0] + x) as usize], expected));
        }
    }
    pairs
}

fn report(pairs: &[(Vec3, Vec3)]) -> (f32, f32) {
    let luma = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    let count = pairs.len() as f32;
    let error = |(found, expected): &(Vec3, Vec3)| {
        (*found - *expected).abs().element_sum() / expected.element_sum()
    };
    let mean = pairs.iter().map(error).sum::<f32>() / count;
    let total = |f: fn(&(Vec3, Vec3)) -> Vec3| pairs.iter().map(|p| luma(f(p))).sum::<f32>();
    (mean, total(|p| p.0) / total(|p| p.1))
}

#[test]
fn restir_agrees_with_brute_force() {
    let pairs = compare(GiMode::Restir);
    assert!(pairs.len() > 60);
    let (error, brightness) = report(&pairs);
    println!("ReSTIR: mean error {error}, brightness {brightness}");
    assert!(error < 0.12, "mean relative error {error}, brightness {brightness}");
    assert!((brightness - 1.0).abs() < 0.05, "brightness {brightness}, error {error}");
}

#[test]
fn screen_space_light_is_plausible() {
    let (error, brightness) = report(&compare(GiMode::Ssgi));
    println!("SSGI: mean error {error}, brightness {brightness}");
    assert!(error < 0.45, "mean relative error {error}, brightness {brightness}");
    assert!((brightness - 1.0).abs() < 0.3, "brightness {brightness}, error {error}");
}
