//! Meshes that bones bend are drawn bent, in every tier.

mod common;
#[path = "../../aether_animation/tests/common/mod.rs"]
mod model;

use aether_animation::Animations;
use aether_core::glam::Vec3;
use aether_core::*;
use aether_render::*;
use common::*;

#[test]
fn bent_meshes_are_drawn_where_their_bones_are() {
    let mut bus = scene(vec![sun()]);
    let root = model::import(&mut bus, &model::arm());
    let camera = CameraView::looking_at(Vec3::new(0.0, 4.0, 6.0), Vec3::Y, 0.9, 0.1);
    let shot = |bus: &CommandBus, name: &str, tier| {
        let settings = ViewSettings { tier, ..ViewSettings::default() };
        Shot { camera, settings, ..Shot::new(name) }.take(bus)
    };
    let size = [320u32, 200];
    let view = camera.view_proj(size[0] as f32 / size[1] as f32);
    let at = |image: &Image, world: Vec3| {
        let p = view.project_point3(world);
        let x = (p.x * 0.5 + 0.5) * size[0] as f32;
        let y = (0.5 - p.y * 0.5) * size[1] as f32;
        image.pixel(x as u32, y as u32)
    };
    // The end of the arm, first upright and then to the side.
    let (up, side) = (Vec3::new(0.0, 1.9, 0.1), Vec3::new(-0.9, 1.0, 0.1));
    let differs = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > 12);
    let mut animations = Animations::default();
    let mut bent = Vec::new();
    for (i, tier) in RenderTier::ALL.into_iter().enumerate() {
        let rest = shot(&bus, &format!("arm-rest-{i}"), tier);
        animations.preview(&mut bus, root, 1.0).unwrap();
        let image = shot(&bus, &format!("arm-bent-{i}"), tier);
        for place in [up, side] {
            assert!(differs(at(&rest, place), at(&image, place)), "{tier:?} at {place}");
        }
        animations.end_preview(&mut bus).unwrap();
        assert!(differing(&rest, &shot(&bus, &format!("arm-again-{i}"), tier), 2) < 0.002);
        bent.push(image);
    }
    for other in &bent[1..] {
        assert!(differing(&bent[0], other, 24) < 0.03, "{}", differing(&bent[0], other, 24));
    }
}

/// A tall cylinder that bends in the middle, with many triangles.
fn tentacle() -> (CommandBus, EntityId, EntityId) {
    let mut bus = scene(vec![sun()]);
    let root = model::import(&mut bus, &model::arm());
    let id = model::named(&bus, "Body");
    let op = dcc::DccOp::Subdivide { levels: 5 };
    bus.dispatch(CommandSource::Editor, EngineCommand::Dcc(DccCommand { id, op })).unwrap();
    (bus, root, id)
}

#[test]
fn bent_meshes_have_meshlets_and_lose_detail_far_away() {
    let (mut bus, root, id) = tentacle();
    let all = bus.scene().triangles(id).unwrap().indices.len() as u64 / 3;
    let mut animations = Animations::default();
    animations.preview(&mut bus, root, 0.8).unwrap();
    let mut gpu = full_gpu();
    let Gpu { device, queue, renderer } = &mut *gpu;
    let mut count = |bus: &mut CommandBus, tier, distance: f32| {
        let settings = ViewSettings { tier, msaa: Msaa::Off, ..ViewSettings::default() };
        let eye = Vec3::new(0.2, 1.0, distance);
        let camera = CameraView::looking_at(eye, Vec3::Y, 0.9, 0.1);
        prepare(device, queue, renderer, &FrameInput::game(bus.scene(), camera));
        let mut target = renderer.create_target(device, [400, 400], settings);
        let mut stats = FrameStats::default();
        // The mesh moves in every frame, and its meshlets have to stay all the same.
        for i in 0..12 {
            animations.preview(bus, root, 0.8 + i as f32 * 0.002).unwrap();
            let input = FrameInput::game(bus.scene(), camera);
            render_and_read(renderer, device, queue, &mut target, &input).unwrap();
            let mut encoder = device.create_command_encoder(&Default::default());
            stats = renderer.render(device, queue, &mut encoder, &mut target, &input);
            queue.submit([encoder.finish()]);
            assert!(!renderer.is_preparing(), "nothing is built again");
        }
        assert!(stats.meshlets_drawn > 0);
        stats.triangles
    };
    let full = count(&mut bus, RenderTier::Tier1, 3.0);
    assert!(full > all / 3, "{full} of {all}");
    let near = count(&mut bus, RenderTier::Tier2, 3.0);
    let far = count(&mut bus, RenderTier::Tier2, 40.0);
    assert!(far * 4 < near && far * 8 < all, "{all}: {full}, {near}, {far}");
}

#[test]
fn bent_meshes_look_the_same_in_every_tier() {
    let (mut bus, root, _) = tentacle();
    let mut animations = Animations::default();
    for (i, seconds) in [0.4, 0.95].into_iter().enumerate() {
        animations.preview(&mut bus, root, seconds).unwrap();
        for (k, distance) in [3.5, 12.0].into_iter().enumerate() {
            let eye = Vec3::new(0.5, 1.5, distance);
            let camera = CameraView::looking_at(eye, Vec3::Y, 0.9, 0.1);
            let shots = RenderTier::ALL.map(|tier| {
                let settings =
                    ViewSettings { tier, msaa: Msaa::Off, gi: GiMode::Off, ..Default::default() };
                let name = format!("tentacle-{i}-{k}-{tier:?}");
                Shot { size: [480, 320], camera, settings, ..Shot::new(&name) }.take(&bus)
            });
            for other in &shots[1..] {
                let share = differing(&shots[0], other, 24);
                assert!(share < 0.01, "{seconds} s at {distance} m: {share}");
            }
        }
    }
    // Something beside the arm at rest is no reason to leave the bent one out.
    let settings = ViewSettings {
        tier: RenderTier::Tier2,
        debug: DebugView::Meshlets,
        msaa: Msaa::Off,
        ..Default::default()
    };
    let camera =
        CameraView::looking_at(Vec3::new(-0.8, 1.0, 0.9), Vec3::new(-0.8, 1.0, 0.0), 0.5, 0.1);
    let image = Shot { camera, settings, ..Shot::new("tentacle-meshlets") }.take(&bus);
    let [r, g, b, _] = image.pixel(image.width / 2, image.height / 2);
    assert!(r.abs_diff(g) > 8 || g.abs_diff(b) > 8, "grey means no meshlets: {r} {g} {b}");
}

/// Bent meshes light and shade what is where they are now, and not where they rested.
#[test]
fn rays_see_meshes_in_their_bent_shape() {
    let mut bus = scene(vec![]);
    let root = model::import(&mut bus, &model::arm());
    let id = model::named(&bus, "Body");
    let glowing = Material {
        emissive: Vec3::new(1.0, 0.1, 0.05),
        emissive_strength: 3.0,
        ..material(Vec3::ZERO)
    };
    let command = EngineCommand::SetMaterial { id, material: Some(glowing) };
    bus.dispatch(CommandSource::Editor, command).unwrap();
    // A wall to the left of the arm, which bends towards it.
    let wall = EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.8)))
        .at(Transform::from_translation(Vec3::new(-1.6, 1.0, 0.0))
            .with_scale(Vec3::new(0.2, 3.0, 3.0)));
    bus.dispatch(CommandSource::Editor, EngineCommand::spawn(wall)).unwrap();
    let environment = Environment { ambient: 0.0, exposure: 1.0, ..Environment::default() };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    let eye = Vec3::new(1.5, 2.2, 3.2);
    let camera = CameraView::looking_at(eye, Vec3::new(-1.0, 1.0, 0.0), 0.9, 0.1);
    // How much brighter the wall is at the height of the bent arm than further up.
    let on_wall = |image: &Image| {
        let around = |x: u32, y: u32| -> i32 {
            let all = (x - 4..x + 5).flat_map(|x| (y - 4..y + 5).map(move |y| (x, y)));
            all.map(|(x, y)| i32::from(image.pixel(x, y)[0])).sum::<i32>() / 81
        };
        around(148, 114) - around(148, 64)
    };
    let mut animations = Animations::default();
    for (tier, gi) in [(RenderTier::Tier1, GiMode::Sdf), (RenderTier::Tier2, GiMode::Restir)] {
        let settings = ViewSettings { tier, gi, ..ViewSettings::default() };
        let mut shot = |seconds: Option<f32>, name: &str| {
            match seconds {
                Some(seconds) => animations.preview(&mut bus, root, seconds).unwrap(),
                None => animations.end_preview(&mut bus).unwrap(),
            }
            let name = format!("glow-{name}-{}", gi.name());
            on_wall(&Shot { camera, settings, ..Shot::new(&name) }.take(&bus))
        };
        let (bent, rest) = (shot(Some(1.0), "bent"), shot(None, "rest"));
        assert!(rest < 30 && bent > rest + 25, "{gi:?}: {rest} at rest, {bent} bent");
    }
}

#[test]
fn bent_meshes_are_not_in_the_shade_of_their_resting_shape() {
    // Only the sky gives light.
    let mut bus = scene(vec![]);
    let root = model::import(&mut bus, &model::arm());
    let camera = CameraView::looking_at(Vec3::new(1.0, 1.5, 4.0), Vec3::Y, 0.9, 0.1);
    let dark = |bus: &CommandBus, name: &str, tier, gi| {
        let settings = ViewSettings { tier, gi, ..Default::default() };
        let image = Shot { size: [480, 320], camera, settings, ..Shot::new(name) }.take(bus);
        let pixels = (0..480).flat_map(|x| (0..320).map(move |y| (x, y)));
        pixels.filter(|&(x, y)| image.pixel(x, y)[..3].iter().all(|&c| c < 20)).count()
    };
    let ways = [(RenderTier::Tier2, GiMode::Restir), (RenderTier::Tier1, GiMode::Sdf)];
    let rest = ways.map(|(tier, gi)| dark(&bus, &format!("shade-rest-{}", gi.name()), tier, gi));
    // Such a small bend leaves much of the surface inside the shape at rest.
    Animations::default().preview(&mut bus, root, 0.06).unwrap();
    for ((tier, gi), rest) in ways.into_iter().zip(rest) {
        let bent = dark(&bus, &format!("shade-bent-{}", gi.name()), tier, gi);
        assert!(bent <= rest + 40, "{gi:?}: {rest} dark pixels at rest, {bent} bent");
    }
}
