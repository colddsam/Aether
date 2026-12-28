//! Gaussian splats, drawn on every tier.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;
use common::*;

fn splat(at: [f32; 3], size: f32, color: [u8; 4]) -> Splat {
    Splat::new(at.into(), Vec3::splat(size), Quat::IDENTITY, color)
}

/// A scene that shows a capture, besides some entities.
fn capture_scene(splats: Vec<Splat>, transform: Transform, others: Vec<EntityDesc>) -> CommandBus {
    let mut bus = scene(others);
    let environment = Environment {
        exposure: 0.0,
        zenith: Vec3::ZERO,
        horizon: Vec3::ZERO,
        ground: Vec3::ZERO,
        ..Environment::default()
    };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    let cloud = SplatCloud::new(splats).unwrap();
    let id = SplatId(bus.scene().next_asset_id());
    let add = EngineCommand::AddSplats { id: Some(id), name: "Capture".into(), cloud };
    bus.dispatch(CommandSource::Editor, add).unwrap();
    let entity = EntityDesc { splats: Some(id), ..EntityDesc::empty("Capture") }.at(transform);
    bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap();
    bus
}

/// Every way of drawing them: each tier, with and without anti-aliasing over time.
fn all_settings() -> Vec<(String, ViewSettings)> {
    let mut all = Vec::new();
    for tier in RenderTier::ALL {
        for (name, taa, msaa) in
            [("taa", true, Msaa::Off), ("msaa", false, Msaa::X4), ("plain", false, Msaa::Off)]
        {
            let settings = ViewSettings { tier, taa, msaa, ..ViewSettings::default() };
            all.push((format!("{tier:?}_{name}"), settings));
        }
    }
    all
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn main_channel(pixel: [u8; 4]) -> usize {
    (0..3).max_by_key(|&c| pixel[c]).unwrap()
}

#[test]
fn nearer_splats_and_meshes_cover_farther_ones() {
    // Stored in the wrong order: the nearest first. The first three are in line with the camera.
    let splats = vec![
        splat([-0.6, 0.0, 1.0], 0.1, RED),
        splat([-0.8, 0.0, 0.0], 0.35, GREEN),
        splat([-1.0, 0.0, -1.0], 0.9, BLUE),
        splat([0.8, 0.0, -1.0], 0.3, GREEN),
    ];
    let wall = EntityDesc::mesh(
        Primitive::Cube,
        Material { emissive: Vec3::new(1.0, 0.0, 0.0), ..material(Vec3::ZERO) },
    )
    .at(Transform::from_translation(Vec3::new(0.8, 0.45, 0.0)).with_scale(Vec3::splat(0.8)));
    let bus = capture_scene(splats, Transform::IDENTITY, vec![wall]);
    for (name, settings) in all_settings() {
        let image = Shot { settings, ..Shot::new(&format!("splats_{name}")) }.take(&bus);
        let at = |x, y| main_channel(image.pixel(x, y));
        let left = 160 - 41;
        assert_eq!(at(left, 100), 0, "{name}: the nearest splat is in front");
        assert_eq!(at(left, 117), 1, "{name}: then the second");
        assert_eq!(at(left, 155), 2, "{name}: then the last");
        assert_eq!(at(160 + 30, 90), 0, "{name}: the cube hides the splat");
        assert_eq!(at(160 + 33, 110), 1, "{name}: which shows below it");
        assert_eq!(image.pixel(300, 190)[..3], [0; 3], "{name}: the rest stays empty");
    }
}

#[test]
fn ellipsoids_follow_the_rotation_and_scale_of_their_entity() {
    let long = Splat::new(Vec3::ZERO, Vec3::new(0.5, 0.05, 0.05), Quat::IDENTITY, [255; 4]);
    let turned = Quat::from_rotation_z(0.9);
    // The rotation comes from the splat, the entity, or both.
    for (splat, entity) in [
        (Splat::new(Vec3::ZERO, Vec3::new(0.5, 0.05, 0.05), turned, [255; 4]), Quat::IDENTITY),
        (long, turned),
        (
            Splat::new(
                Vec3::ZERO,
                Vec3::new(0.05, 0.05, 0.5),
                Quat::from_rotation_y(0.7),
                [255; 4],
            ),
            turned * Quat::from_rotation_y(std::f32::consts::FRAC_PI_2 - 0.7),
        ),
    ] {
        let bus = capture_scene(vec![splat], Transform::IDENTITY.with_rotation(entity), vec![]);
        let settings = ViewSettings { taa: false, ..ViewSettings::default() };
        let image = Shot { settings, ..Shot::new("splat_long") }.take(&bus);
        // The image's own second moments give the direction and length of the ellipse.
        let (mut sum, mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0, 0.0);
        for y in 0..200 {
            for x in 0..320 {
                let bright = f32::from(image.pixel(x, y)[0] > 100);
                let (dx, dy) = (x as f32 - 159.5, 99.5 - y as f32);
                sum += bright;
                xx += bright * dx * dx;
                yy += bright * dy * dy;
                xy += bright * dx * dy;
            }
        }
        let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
        assert!((angle - 0.9).abs() < 0.03, "the angle is {angle}");
        assert!((xx + yy) / sum > 400.0, "the ellipse is long");
    }
}

/// Numbers that look random.
fn noise(i: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
    x = (x ^ x >> 15).wrapping_mul(0x85eb_ca6b);
    x = (x ^ x >> 13).wrapping_mul(0xc2b2_ae35);
    (x ^ x >> 16) as f32 / u32::MAX as f32
}

#[test]
fn any_number_of_splats_is_sorted_exactly() {
    // Opaque layers in random order that each cover the view: only the nearest may show. The
    // numbers of splats fall on both sides of what one more level of sums can handle.
    let camera = CameraView::looking_at(Vec3::ZERO, Vec3::NEG_Z, 0.6, 0.1);
    let mut alone = None;
    for count in [1, 255, 256, 257, 4096, 4097, 70_000, 1_100_000] {
        let nearest = count * 2 / 3;
        let splats = (0..count).map(|i| {
            // Far ones are tiny and there are only a few layers, so that this stays fast.
            let distance = if i == nearest { 5.0 } else { 10.0 + noise(i) * 1000.0 };
            let layer = i == nearest || i % (count / 30 + 1) == 0;
            let size = if layer { distance } else { 1e-3 };
            let side = if layer { 0.0 } else { (noise(i ^ 0xffff) - 0.5) * distance * 0.5 };
            let color = if i == nearest { GREEN } else { RED };
            splat([side, 0.0, -distance], size, color)
        });
        let bus = capture_scene(splats.collect(), Transform::IDENTITY, vec![]);
        let settings = ViewSettings { taa: false, ..ViewSettings::default() };
        let image = Shot { settings, camera, size: [64, 64], ..Shot::new("splat_sort") }.take(&bus);
        let found = image.pixel(32, 32);
        let expected = *alone.get_or_insert(found);
        assert!(found[1] > 200 && main_channel(found) == 1);
        let same = found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3);
        assert!(same, "{count} splats: {found:?} instead of {expected:?}");
    }
}

#[test]
fn still_views_are_sorted_once_and_moves_leave_no_trace() {
    let mut gpu = gpu();
    let Gpu { device, queue, renderer } = &mut *gpu;
    let settings = ViewSettings { taa: true, ..ViewSettings::default() };
    let mut target = renderer.create_target(device, [320, 200], settings);
    let mut bus =
        capture_scene(vec![splat([-1.0, 0.0, 0.0], 0.2, GREEN)], Transform::IDENTITY, vec![]);
    let id = bus.scene().roots()[0];
    let mut frames = |bus: &CommandBus, count| {
        let input = FrameInput {
            scene: bus.scene(),
            camera: front_view(),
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
    let before = frames(&bus, 20);
    assert!(before.pixel(160 - 54, 100)[1] > 100);
    let transform = Transform::from_translation(Vec3::X * 2.0);
    bus.dispatch(CommandSource::Editor, EngineCommand::SetTransform { id, transform }).unwrap();
    let after = frames(&bus, 20);
    assert!(after.pixel(160 + 54, 100)[1] > 100);
    assert!(after.pixel(160 - 54, 100)[1] < 8, "{:?}", after.pixel(160 - 54, 100));
}
