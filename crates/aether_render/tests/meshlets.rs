//! Tier 1 and 2 must show the same as Tier 0, whatever they leave out.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use aether_core::dcc::Shape;
use aether_core::glam::{Quat, Vec3, Vec3Swizzles};
use aether_core::*;
use aether_render::*;
use common::*;

fn view(tier: RenderTier) -> ViewSettings {
    ViewSettings { tier, msaa: Msaa::Off, gi: GiMode::Off, ..ViewSettings::default() }
}

fn torus() -> MeshSource {
    let shape = Shape::Torus {
        major_radius: 0.5,
        minor_radius: 0.2,
        major_segments: 96,
        minor_segments: 48,
    };
    MeshSource::from(shape.build().unwrap())
}

fn place(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, y, z))
}

/// All primitives and a dense torus, turned, stretched and mirrored, with lights.
fn zoo() -> CommandBus {
    let mut entities = vec![
        sun(),
        EntityDesc::light("Lamp", Light::POINT).at(place(0.5, 1.0, 1.5)),
        EntityDesc::mesh(Primitive::Plane, material(Vec3::splat(0.5)))
            .at(place(0.0, -1.0, 0.0).with_scale(Vec3::splat(9.0))),
    ];
    for (i, primitive) in Primitive::ALL.into_iter().enumerate() {
        let x = i as f32 * 1.1 - 3.3;
        let color = Vec3::new(0.2 + 0.1 * i as f32, 0.7 - 0.08 * i as f32, 0.4);
        let turned = Quat::from_rotation_y(0.7 * i as f32) * Quat::from_rotation_x(0.4);
        let at = |y, scale| place(x, y, 0.0).with_rotation(turned).with_scale(scale);
        entities.push(EntityDesc::mesh(primitive, material(color)).at(at(-0.4, Vec3::ONE)));
        let stretched = Vec3::new(-0.6, 1.2, 0.8);
        entities.push(EntityDesc::mesh(primitive, material(color.zxy())).at(at(0.9, stretched)));
    }
    let mut torus_entity = EntityDesc::mesh(Primitive::Cube, material(Vec3::new(0.8, 0.5, 0.1)));
    torus_entity.mesh = Some(torus());
    entities.push(torus_entity.at(place(0.0, 0.2, 1.4).with_rotation(Quat::from_rotation_x(1.0))));
    scene(entities)
}

#[test]
fn higher_tiers_look_like_tier_0() {
    let bus = zoo();
    let camera = CameraView::looking_at(Vec3::new(0.6, 1.5, 6.0), Vec3::ZERO, 0.9, 0.1);
    let shot = |name, tier| {
        Shot { size: [640, 400], settings: view(tier), camera, ..Shot::new(name) }.take(&bus)
    };
    let plain = shot("tier0", RenderTier::Tier0);
    for (name, tier) in [("tier1", RenderTier::Tier1), ("tier2", RenderTier::Tier2)] {
        let image = shot(name, tier);
        // Shadow maps are finer in higher tiers, so shadow edges differ a little.
        let share = differing(&plain, &image, 24);
        assert!(share < 0.012, "{name}: {share} of the pixels differ");
    }
}

/// Walls and rows of boxes, so that most of the scene is hidden from any one place.
fn city() -> CommandBus {
    let mut entities = vec![sun()];
    for i in 0..15 {
        for k in 0..15 {
            let (x, z) = (i as f32 * 2.0 - 14.0, k as f32 * 2.0 - 14.0);
            let color = Vec3::new(i as f32 / 15.0, 0.4, k as f32 / 15.0);
            let height = 1.0 + ((i * 7 + k * 3) % 5) as f32;
            let kind = if (i + k) % 3 == 0 { Primitive::Sphere } else { Primitive::Cube };
            let scale = Vec3::new(1.4, height, 1.4);
            let at = place(x, height * 0.5, z).with_scale(scale);
            entities.push(EntityDesc::mesh(kind, material(color)).at(at));
        }
    }
    scene(entities)
}

#[test]
fn culling_never_removes_anything_visible() {
    let mut bus = city();
    let (near, far) = (RenderTier::Tier1, RenderTier::Tier0);
    let walker = EntityDesc::mesh(Primitive::Cone, material(Vec3::ONE));
    let spawned = bus.dispatch(CommandSource::Editor, EngineCommand::spawn(walker)).unwrap();
    let id = spawned.created[0];
    let mut gpu = full_gpu();
    let Gpu { device, queue, renderer } = &mut *gpu;
    let mut targets =
        [near, far].map(|tier| renderer.create_target(device, [320, 200], view(tier)));
    let mut culled = 0;
    // Fast turns and jumps reveal things that the previous frame's depth hides.
    for step in 0..40 {
        let t = step as f32;
        let jump = if step % 10 == 9 { 9.0 } else { 0.0 };
        let eye = Vec3::new((t * 0.31).sin() * 13.0 + jump, 1.2 + (t * 0.2).sin(), 15.0 - t * 0.7);
        let target = eye + Vec3::new((t * 0.9).sin(), -0.1, -(t * 0.9).cos());
        let transform = place((t * 1.3).sin() * 10.0, 1.0, 2.0);
        let command = EngineCommand::SetTransform { id, transform };
        bus.dispatch(CommandSource::Editor, command).unwrap();
        let input = FrameInput {
            scene: bus.scene(),
            camera: CameraView::looking_at(eye, target, 0.9, 0.1),
            selected: None,
            show_grid: false,
            sculpted: None,
            overlay: None,
        };
        let [a, b] = targets
            .each_mut()
            .map(|target| render_and_read(renderer, device, queue, target, &input).unwrap());
        let share = differing(&a, &b, 40);
        if share > 0.02 {
            save("culled", &a);
            save("expected", &b);
        }
        assert!(share <= 0.02, "frame {step}: {share} of the pixels differ");
        let mut encoder = device.create_command_encoder(&Default::default());
        let stats = renderer.render(device, queue, &mut encoder, &mut targets[0], &input);
        queue.submit([encoder.finish()]);
        culled += u32::from(stats.meshlets_culled > stats.meshlets_drawn);
    }
    assert!(culled > 10, "most meshlets are culled in many of the frames: {culled}");
}

#[test]
fn closed_meshes_are_visible_from_inside() {
    let room = EntityDesc::mesh(Primitive::Sphere, material(Vec3::new(0.8, 0.2, 0.1)))
        .at(place(0.0, 0.0, 0.0).with_scale(Vec3::splat(20.0)));
    let bus = scene(vec![sun(), room]);
    let shot = |name, tier| Shot { settings: view(tier), ..Shot::new(name) }.take(&bus);
    let (a, b) = (shot("inside0", RenderTier::Tier0), shot("inside1", RenderTier::Tier1));
    assert!(differing(&a, &b, 24) < 0.01);
}

#[test]
fn distant_meshes_take_fewer_triangles_in_tier_2() {
    let mut entity = EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.6)));
    entity.mesh = Some(torus());
    let bus = scene(vec![sun(), entity]);
    let count = |tier, distance: f32| {
        let mut gpu = full_gpu();
        let Gpu { device, queue, renderer } = &mut *gpu;
        let camera = CameraView::looking_at(Vec3::new(0.0, distance, 0.1), Vec3::ZERO, 0.9, 0.1);
        let input = FrameInput {
            scene: bus.scene(),
            camera,
            selected: None,
            show_grid: false,
            sculpted: None,
            overlay: None,
        };
        prepare(device, queue, renderer, &input);
        let mut target = renderer.create_target(device, [400, 400], view(tier));
        // Results arrive a few frames later.
        for _ in 0..8 {
            render_and_read(renderer, device, queue, &mut target, &input).unwrap();
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        let stats = renderer.render(device, queue, &mut encoder, &mut target, &input);
        queue.submit([encoder.finish()]);
        stats.triangles
    };
    let full = count(RenderTier::Tier1, 20.0);
    let [near, middle, far] = [1.2, 5.0, 20.0].map(|d| count(RenderTier::Tier2, d));
    assert!(far * 5 < full && far < middle && middle < near, "{full}: {near}, {middle}, {far}");
}

#[test]
fn debug_views_show_what_they_say() {
    let bus = zoo();
    let camera = CameraView::looking_at(Vec3::new(0.6, 1.5, 6.0), Vec3::ZERO, 0.9, 0.1);
    let shot = |tier, debug: DebugView| {
        let settings = ViewSettings { debug, ..view(tier) };
        let name = format!("debug {tier:?} {}", debug.name());
        Shot { size: [640, 400], settings, camera, ..Shot::new(&name) }.take(&bus)
    };
    let mut images = Vec::new();
    for view in DebugView::ALL {
        images.push(shot(RenderTier::Tier2, view));
        if view.works_in(RenderTier::Tier0) {
            shot(RenderTier::Tier0, view);
        }
    }
    for (i, a) in images.iter().enumerate() {
        for b in &images[i + 1..] {
            assert!(differing(a, b, 16) > 0.2, "all views look different");
        }
    }
    let normals = [RenderTier::Tier0, RenderTier::Tier2].map(|t| shot(t, DebugView::Normals));
    assert!(differing(&normals[0], &normals[1], 16) < 0.03);
}

/// Grey stands for meshes without meshlets, so no number of a meshlet may look like it.
#[test]
fn no_meshlet_looks_grey() {
    const COUNT: u32 = 1 << 18;
    // The darkest that `shape_shade` makes them.
    let main = "
        @group(0) @binding(0) var<storage, read_write> colors: array<u32>;
        @compute @workgroup_size(256)
        fn main(@builtin(global_invocation_id) at: vec3<u32>) {
            let instance = at.x % 3u + 1u;
            let color = id_color(at.x ^ (instance << 20u)) * 0.55;
            colors[at.x] = pack4x8unorm(vec4<f32>(color, 1.0));
        }";
    let source = [include_str!("../../../shaders/id_color.wgsl"), main].concat();
    let mut gpu = gpu();
    let Gpu { device, queue, .. } = &mut *gpu;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: None,
        compilation_options: Default::default(),
        cache: None,
    });
    let buffer = |usage| {
        let size = u64::from(COUNT) * 4;
        let mapped_at_creation = false;
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation,
        })
    };
    let made = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let read = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: made.as_entire_binding() }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bindings, &[]);
        pass.dispatch_workgroups(COUNT / 256, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&made, 0, &read, 0, made.size());
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mut colors = read.get_mapped_range(..).unwrap().as_chunks::<4>().0.to_vec();
    // The same limit as in `bent_meshes_look_the_same_in_every_tier`.
    let is_grey = |[r, g, b, _]: &[u8; 4]| r.abs_diff(*g) <= 8 && g.abs_diff(*b) <= 8;
    let grey: Vec<_> = colors.iter().filter(|color| is_grey(color)).collect();
    assert!(grey.is_empty(), "{} of {COUNT} look grey, such as {:?}", grey.len(), grey[0]);
    colors.sort_unstable();
    colors.dedup();
    assert!(colors.len() > COUNT as usize / 4, "only {} colours", colors.len());
}

#[test]
fn simplified_shadows_look_the_same() {
    // Tier 0 draws shadows with the full meshes, the others with simplified ones.
    let shape = r#"{"shape":"torus","major_segments":192,"minor_segments":96}"#;
    let mesh = serde_json::from_str::<aether_core::dcc::Shape>(shape).unwrap().build().unwrap();
    let ring = EntityDesc::custom_mesh("Ring", mesh, material(Vec3::splat(0.7)));
    let at = |x: f32, y: f32, z: f32| Transform::from_translation(Vec3::new(x, y, z));
    let bus = scene(vec![
        sun(),
        EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.7)))
            .at(at(0.0, -1.0, 0.0).with_scale(Vec3::new(20.0, 0.1, 20.0))),
        ring.clone().at(at(-0.8, 0.0, 0.0).with_rotation(Quat::from_rotation_x(1.0))),
        ring.at(at(0.9, -0.2, -1.0).with_rotation(Quat::from_rotation_z(0.6))),
    ]);
    let shot = |tier| {
        let name = format!("shadows_{tier:?}");
        let settings =
            ViewSettings { tier, msaa: Msaa::Off, gi: GiMode::Off, ..Default::default() };
        Shot { settings, ..Shot::new(&name) }.take(&bus)
    };
    let full = shot(RenderTier::Tier1);
    let simple = shot(RenderTier::Tier2);
    let reference = shot(RenderTier::Tier0);
    // Tiers have different numbers of cascades, so shadow edges differ by a little.
    for image in [full, simple] {
        let share = differing(&reference, &image, 24);
        assert!(share < 0.02, "{share} of the image differs");
    }
}
