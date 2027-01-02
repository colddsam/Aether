//! Measures frames on every graphics device of this computer. Run it with
//! `cargo test --release -p aether_render --test speed -- --ignored --nocapture`.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::time::Instant;

use aether_core::asset::SurfaceMode;
use aether_core::dcc::Shape;
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;
use common::*;

fn ground() -> EntityDesc {
    let transform =
        Transform::from_translation(Vec3::Y * -0.05).with_scale([60.0, 0.1, 60.0].into());
    EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.6))).at(transform)
}

/// 400 simple shapes and 40 lamps.
fn shapes(casts_shadow: bool) -> CommandBus {
    let mut entities = vec![sun(), ground()];
    for i in 0..400 {
        let at = Vec3::new((i % 20) as f32 * 1.5 - 15.0, 0.5, (i / 20) as f32 * -1.5 + 4.0);
        let color = Vec3::new((i % 7) as f32 / 7.0, (i % 5) as f32 / 5.0, (i % 3) as f32 / 3.0);
        let primitive = Primitive::ALL[i % Primitive::ALL.len()];
        entities
            .push(EntityDesc::mesh(primitive, material(color)).at(Transform::from_translation(at)));
        if i % 10 == 0 {
            let lamp = Transform::from_translation(at + Vec3::Y);
            entities
                .push(EntityDesc::light("Lamp", Light { casts_shadow, ..Light::POINT }).at(lamp));
        }
    }
    let mut bus = scene(entities);
    let fog = Fog { density: 0.02, ..Fog::default() };
    let environment = Environment { fog, ..Environment::default() };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    bus
}

/// The same shapes, but 200 of them let light through and 100 have holes. Only smooth ones reflect
/// the image.
fn glass(roughness: f32) -> CommandBus {
    let mut bus = shapes(true);
    let ids: Vec<EntityId> = bus.document().entities.iter().map(|r| r.id).collect();
    for (i, &id) in ids.iter().enumerate() {
        let Some(old) = bus.scene().material(id) else { continue };
        let surface = match i % 4 {
            0 | 1 => SurfaceMode::Blend,
            2 => SurfaceMode::Mask { cutoff: 0.5 },
            _ => continue,
        };
        let material = Material { surface, opacity: 0.6, roughness, ..old };
        bus.dispatch(
            CommandSource::Editor,
            EngineCommand::SetMaterial { id, material: Some(material) },
        )
        .unwrap();
    }
    bus
}

/// 200 detailed spheres.
fn detailed() -> (CommandBus, usize) {
    let shape: Shape = serde_json::from_str(r#"{"shape":"ico_sphere","subdivisions":6}"#).unwrap();
    let mesh = shape.build().unwrap();
    let triangles = mesh.face_count();
    let first = EntityDesc::custom_mesh("Sphere", mesh, material(Vec3::new(0.7, 0.5, 0.3)));
    let mut entities = vec![sun(), ground()];
    for i in 0..200 {
        let at = Vec3::new((i % 20) as f32 * 1.3 - 12.0, 0.6, (i / 20) as f32 * -2.0 + 3.0);
        entities.push(first.clone().at(Transform::from_translation(at)));
    }
    (scene(entities), triangles * 200)
}

fn splats(count: u32) -> CommandBus {
    let random = |i: u32| {
        let x = i.wrapping_mul(0x9e37_79b9);
        let x = (x ^ x >> 15).wrapping_mul(0x85eb_ca6b);
        ((x ^ x >> 13).wrapping_mul(0xc2b2_ae35) >> 8) as f32 / (1 << 24) as f32
    };
    // Around rough surfaces, as in captures.
    let cloud = (0..count).map(|i| {
        let [a, b, c, d, e] = [0, 1, 2, 3, 4].map(|k| random(i * 5 + k));
        let angle = a * std::f32::consts::TAU;
        let side = 4.0 + (angle * 5.0).sin() + c * 0.1;
        let at = Vec3::new(side * angle.cos(), b * 4.0, side * angle.sin());
        let color = [a, b, c].map(|v| (v * 255.0) as u8);
        let size = Vec3::new(0.004 + d * 0.02, 0.004 + e * 0.02, 0.002);
        let opacity = (80.0 + 175.0 * d) as u8;
        Splat::new(at, size, Quat::from_rotation_y(-angle), [color[0], color[1], color[2], opacity])
    });
    let cloud = SplatCloud::new(cloud.collect()).unwrap();
    let mut bus = scene(vec![sun(), ground()]);
    let id = SplatId(bus.scene().next_asset_id());
    let add = EngineCommand::AddSplats { id: Some(id), name: "Capture".into(), cloud };
    bus.dispatch(CommandSource::Editor, add).unwrap();
    let entity = EntityDesc { splats: Some(id), ..EntityDesc::empty("Capture") };
    bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap();
    bus
}

#[test]
#[ignore = "a measurement"]
fn frames_at_full_hd() {
    let (detailed, triangles) = detailed();
    let scenes = [
        ("400 shapes, 40 lamps, fog in Tier 2".to_owned(), shapes(true)),
        ("The same without shadows of lamps".to_owned(), shapes(false)),
        ("The same with glass and holes".to_owned(), glass(0.9)),
        (format!("{triangles} triangles in 200 spheres"), detailed),
        ("1000000 splats".to_owned(), splats(1_000_000)),
    ];
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    for adapter in adapters {
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            continue;
        }
        println!("\n{} ({:?})", info.name, info.backend);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&device_descriptor(&adapter))).unwrap();
        let mut renderer = Renderer::new(&device, &queue).unwrap();
        let best = detect(&info, &device).best;
        for (name, bus) in &scenes {
            println!("  {name}");
            for tier in RenderTier::ALL.into_iter().filter(|t| *t <= best) {
                measure(&device, &queue, &mut renderer, bus, tier, GiMode::Auto);
            }
            if best >= GiMode::Sdf.needs() {
                measure(&device, &queue, &mut renderer, bus, RenderTier::Tier1, GiMode::Sdf);
            }
        }
    }
}

/// Scenes that light passes through, on graphics cards: with pixels sorted, and with objects.
#[test]
#[ignore = "a measurement"]
fn transparent_surfaces() {
    let scenes = [("Rough", glass(0.9)), ("Smooth", glass(0.05))];
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    for adapter in adapters {
        let info = adapter.get_info();
        if info.device_type != wgpu::DeviceType::DiscreteGpu {
            continue;
        }
        println!("\n{}", info.name);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&device_descriptor(&adapter))).unwrap();
        let mut renderer = Renderer::new(&device, &queue).unwrap();
        for (name, layers) in [("Pixels", None), ("Objects", Some(0))] {
            println!("  {name} are sorted");
            renderer.sort_layers(layers);
            for (kind, bus) in &scenes {
                println!("   {kind}");
                for tier in RenderTier::ALL {
                    measure(&device, &queue, &mut renderer, bus, tier, GiMode::Auto);
                }
                measure(&device, &queue, &mut renderer, bus, RenderTier::Tier1, GiMode::Sdf);
            }
        }
    }
}

/// Global illumination with distance fields alone, on graphics cards. The scenes have 400 simple
/// shapes and 200 detailed ones.
#[test]
#[ignore = "a measurement"]
fn light_from_distance_fields_is_fast() {
    let scenes = [shapes(true), detailed().0];
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    for adapter in adapters {
        let info = adapter.get_info();
        if info.device_type != wgpu::DeviceType::DiscreteGpu {
            continue;
        }
        println!("\n{}", info.name);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&device_descriptor(&adapter))).unwrap();
        let mut renderer = Renderer::new(&device, &queue).unwrap();
        let mut medians = Vec::new();
        for bus in &scenes {
            // Cards change their clock. Passes that have nothing to do with it tell how fast the
            // card is at the moment: `USUAL` is what they take on a cool RTX 4060 Laptop.
            const USUAL: f32 = 0.55;
            let runs: Vec<[f32; 2]> = (0..3)
                .map(|_| {
                    let (tier, gi) = (RenderTier::Tier1, GiMode::Sdf);
                    measure(&device, &queue, &mut renderer, bus, tier, gi)
                })
                .collect();
            let sorted = |of: fn(&[f32; 2]) -> f32| {
                let mut all: Vec<f32> = runs.iter().map(of).collect();
                all.sort_by(f32::total_cmp);
                all
            };
            let steady = sorted(|[light, others]| light / others * USUAL);
            println!(
                "  Global illumination: {:.2?} ms as measured, {steady:.2?} at the usual clock",
                sorted(|run| run[0])
            );
            medians.push(steady[1]);
        }
        if info.name.contains("RTX 4060") {
            assert!(medians.iter().all(|m| *m <= 1.4), "the medians are {medians:?} ms");
        }
    }
}

/// Returns the milliseconds of global illumination, and of two passes that every view has.
fn measure(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    bus: &CommandBus,
    tier: RenderTier,
    gi: GiMode,
) -> [f32; 2] {
    let fog = bus.scene().environment().fog.density > 0.0;
    let settings = ViewSettings { tier, fog, gi, taa: true, ..ViewSettings::default() };
    let mut target = renderer.create_target(device, [1920, 1080], settings);
    let input = |frame: u32| FrameInput {
        scene: bus.scene(),
        camera: CameraView::looking_at(
            Vec3::new((frame as f32 * 0.01).sin() * 3.0, 3.5, 9.0),
            Vec3::new(0.0, 0.5, -2.0),
            0.9,
            0.1,
        ),
        selected: None,
        show_grid: true,
        sculpted: None,
        overlay: None,
    };
    if tier != RenderTier::Tier0 {
        prepare(device, queue, renderer, &input(0));
    }
    let (mut frames, mut recording) = (0, 0.0);
    let mut stats = FrameStats::default();
    let mut start = Instant::now();
    let mut warm = false;
    // Long enough for averages to settle, short enough for slow devices.
    while !warm || start.elapsed().as_secs_f32() < 1.5 {
        let before = Instant::now();
        let mut encoder = device.create_command_encoder(&Default::default());
        stats = renderer.render(device, queue, &mut encoder, &mut target, &input(frames));
        let commands = encoder.finish();
        recording += before.elapsed().as_secs_f32();
        queue.submit([commands]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        frames += 1;
        if !warm && frames == 20 {
            (warm, frames, recording, start) = (true, 0, 0.0, Instant::now());
        }
    }
    let per_frame = |seconds: f32| seconds * 1000.0 / frames as f32;
    let times = renderer.pass_times().unwrap_or_default();
    let total: f32 = times.iter().map(|t| t.milliseconds).sum();
    let memory: u64 = renderer.memory(&target).iter().map(|m| m.bytes).sum();
    println!(
        "    {} ({}): frame {:.2} ms, GPU {total:.2} ms, recording {:.2} ms, {} MiB, {} triangles, \
         {} pixels unsorted",
        tier.name(),
        gi.name(),
        per_frame(start.elapsed().as_secs_f32()),
        per_frame(recording),
        memory >> 20,
        stats.triangles,
        stats.pixels_left_unsorted,
    );
    let mut sorted = times.to_vec();
    sorted.sort_by(|a, b| b.milliseconds.total_cmp(&a.milliseconds));
    let top = sorted.iter().take(5).map(|t| format!("{} {:.2}", t.name, t.milliseconds));
    println!("            {}", top.collect::<Vec<_>>().join(", "));
    let of = |name| times.iter().find(|t| t.name == name).map_or(0.0, |t| t.milliseconds);
    [of("Global illumination"), of("Anti-aliasing") + of("Composite")]
}
