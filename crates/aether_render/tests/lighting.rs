//! Reflected light and fog, as they appear in the finished image.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;
use common::*;

fn luma([r, g, b, _]: [u8; 4]) -> i32 {
    (i32::from(r) * 2 + i32::from(g) * 5 + i32::from(b)) / 8
}

fn place(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, y, z))
}

fn block(at: [f32; 3], scale: [f32; 3], color: [f32; 3]) -> EntityDesc {
    let transform = place(at[0], at[1], at[2]).with_scale(scale.into());
    EntityDesc::mesh(Primitive::Cube, material(color.into())).at(transform)
}

fn settings(tier: RenderTier, gi: GiMode, fog: bool) -> ViewSettings {
    ViewSettings { tier, gi, fog, taa: true, ..ViewSettings::default() }
}

/// A room that is open to the front, with a hole in the ceiling for the sun.
fn room(fog: f32) -> CommandBus {
    let white = [0.75; 3];
    let mut bus = scene(vec![
        EntityDesc::light("Sun", Light::SUN).at(Transform::IDENTITY
            .with_rotation(Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-1.2))),
        block([0.0, -0.1, 0.0], [6.2, 0.2, 6.2], white),
        block([-3.0, 2.0, 0.0], [0.2, 4.0, 6.0], [0.8, 0.08, 0.05]),
        block([3.0, 2.0, 0.0], [0.2, 4.0, 6.0], [0.08, 0.7, 0.1]),
        block([0.0, 2.0, -3.0], [6.0, 4.0, 0.2], white),
        // The ceiling leaves a gap in the middle.
        block([-2.0, 4.1, 0.0], [2.2, 0.2, 6.2], white),
        block([2.0, 4.1, 0.0], [2.2, 0.2, 6.2], white),
        block([0.0, 4.1, 2.2], [2.0, 0.2, 2.0], white),
        block([0.0, 4.1, -2.4], [2.0, 0.2, 1.4], white),
        block([-1.2, 0.6, -1.0], [1.2; 3], white),
        EntityDesc::mesh(
            Primitive::Sphere,
            Material { metallic: 1.0, roughness: 0.4, ..material(Vec3::splat(0.9)) },
        )
        .at(place(1.3, 0.7, -0.4).with_scale(Vec3::splat(1.4))),
    ]);
    let environment = Environment {
        exposure: 1.0,
        fog: Fog { density: fog, height_falloff: 0.0, ..Fog::default() },
        ..Environment::default()
    };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    bus
}

fn into_room() -> CameraView {
    CameraView::looking_at(Vec3::new(0.0, 2.0, 8.5), Vec3::new(0.0, 1.9, 0.0), 0.8, 0.1)
}

#[test]
fn walls_colour_what_is_beside_them() {
    let bus = room(0.0);
    let shot = |name, tier, gi| {
        let settings = settings(tier, gi, false);
        Shot { size: [480, 300], settings, camera: into_room(), ..Shot::new(name) }.take(&bus)
    };
    let without = shot("room_off", RenderTier::Tier2, GiMode::Off);
    let red_over_green = |image: &Image| {
        // The floor next to the red wall.
        let sum = |c: usize| (0..12).map(|i| f32::from(image.pixel(118 + i, 238)[c])).sum::<f32>();
        sum(0) / sum(1)
    };
    let plain = red_over_green(&without);
    for (name, tier, gi) in [
        ("room_ssgi", RenderTier::Tier1, GiMode::Ssgi),
        ("room_restir", RenderTier::Tier2, GiMode::Restir),
    ] {
        let image = shot(name, tier, gi);
        let ratio = red_over_green(&image);
        assert!(ratio > plain * 1.05, "{name}: red over green is {ratio}, without {plain}");
    }
}

#[test]
fn fog_hides_the_distance_and_shows_shafts_of_light() {
    let shot = |name, fog: f32| {
        let settings = settings(RenderTier::Tier2, GiMode::Restir, fog > 0.0);
        Shot { size: [480, 300], settings, camera: into_room(), ..Shot::new(name) }.take(&room(fog))
    };
    let (clear, hazy) = (shot("fog_none", 0.0), shot("fog_haze", 0.08));
    assert!(differing(&clear, &hazy, 10) > 0.5);
    // The sun shines through the gap onto the back wall, and through the air before it.
    let row =
        |image: &Image| -> Vec<i32> { (130..350).map(|x| luma(image.pixel(x, 90))).collect() };
    let added: Vec<i32> = row(&hazy).iter().zip(row(&clear)).map(|(a, b)| a - b).collect();
    let (low, high) = (added.iter().min().unwrap(), added.iter().max().unwrap());
    assert!(high - low > 8, "the shaft stands out: {low} to {high}");
}

#[test]
fn thick_fog_takes_the_same_colour_everywhere() {
    let mut bus = scene(vec![
        block([0.0, -0.5, -20.0], [200.0, 1.0, 200.0], [0.8, 0.2, 0.1]),
        block([0.0, 5.0, -60.0], [10.0; 3], [0.0; 3]),
    ]);
    let environment = Environment {
        fog: Fog { density: 0.3, height_falloff: 0.0, ..Fog::default() },
        ..Environment::default()
    };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    let camera =
        CameraView::looking_at(Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, 5.0, -9.0), 0.9, 0.1);
    let settings = settings(RenderTier::Tier2, GiMode::Off, true);
    let image = Shot { settings, camera, ..Shot::new("fog_thick") }.take(&bus);
    let (black_box, sky) = (luma(image.pixel(160, 100)), luma(image.pixel(40, 40)));
    assert!((black_box - sky).abs() <= 3, "{black_box} {sky}");
}

#[test]
fn moving_things_leave_no_light_behind() {
    // A bright red box jumps away; soon after, the floor must look as if it never was there.
    let mut bus = scene(vec![block([0.0, -0.5, 0.0], [20.0, 1.0, 20.0], [0.7; 3])]);
    let glowing = Material {
        emissive: Vec3::new(1.0, 0.0, 0.0),
        emissive_strength: 4.0,
        ..material(Vec3::ZERO)
    };
    let lamp = EntityDesc::mesh(Primitive::Cube, glowing).at(place(0.0, 0.5, 0.0));
    let id = bus.dispatch(CommandSource::Editor, EngineCommand::spawn(lamp)).unwrap().created[0];
    let mut gpu = full_gpu();
    let Gpu { device, queue, renderer } = &mut *gpu;
    let settings = settings(RenderTier::Tier2, GiMode::Restir, false);
    let mut target = renderer.create_target(device, [320, 200], settings);
    let mut frames = |bus: &CommandBus, count: u32| {
        let camera = CameraView::looking_at(Vec3::new(0.0, 3.0, 5.0), Vec3::ZERO, 0.9, 0.1);
        let input = FrameInput {
            scene: bus.scene(),
            camera,
            selected: None,
            show_grid: false,
            sculpted: None,
            overlay: None,
        };
        let mut last = None;
        for _ in 0..count {
            last = render_and_read(renderer, device, queue, &mut target, &input).ok();
        }
        last.unwrap()
    };
    let with = frames(&bus, 60);
    let transform = place(60.0, 0.5, 60.0);
    bus.dispatch(CommandSource::Editor, EngineCommand::SetTransform { id, transform }).unwrap();
    let after = frames(&bus, 90);
    save("glow_with", &with);
    save("glow_after", &after);
    let redness = |image: &Image| {
        let [r, g, ..] = image.pixel(110, 115);
        i32::from(r) - i32::from(g)
    };
    assert!(redness(&with) > 25, "{}", redness(&with));
    assert!(redness(&after) < 6, "{}", redness(&after));
}

#[test]
fn thin_fog_leaves_the_ground_nearby_visible() {
    let mut bus = scene(vec![sun()]);
    let environment = Environment {
        fog: Fog { density: 0.03, ..Fog::default() },
        ground: Vec3::new(0.5, 0.1, 0.05),
        ..Environment::default()
    };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    let camera = CameraView::looking_at(Vec3::new(0.0, 2.0, 6.0), Vec3::ZERO, 0.9, 0.1);
    let shot = |name, fog| {
        let settings = settings(RenderTier::Tier2, GiMode::Off, fog);
        Shot { size: [320, 200], settings, camera, ..Shot::new(name) }.take(&bus)
    };
    let (clear, hazy) = (shot("ground_clear", false), shot("ground_fog", true));
    let change = |y: u32| {
        let (a, b) = (clear.pixel(160, y), hazy.pixel(160, y));
        (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap()
    };
    // The nearest ground is 4 metres away, the horizon is hidden.
    let (near, far) = (change(195), change(75));
    assert!(far > near * 2, "changed by {near} nearby and {far} far away");
}
