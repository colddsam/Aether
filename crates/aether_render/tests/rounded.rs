//! Meshes are drawn with less detail in the distance. Their light must not show it.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;
use common::*;

fn luma([r, g, b, _]: [u8; 4]) -> f32 {
    f32::from(r) * 0.25 + f32::from(g) * 0.625 + f32::from(b) * 0.125
}

/// Pixels that are darker than with full detail, and by how much at most. Leaves out edges, which
/// simplified meshes move a little.
fn specks(full: &Image, image: &Image) -> (usize, f32) {
    let (mut count, mut worst) = (0, 0.0f32);
    for y in 2..image.height - 2 {
        for x in 2..image.width - 2 {
            let around = (0..25).map(|i| luma(full.pixel(x + i % 5 - 2, y + i / 5 - 2)));
            let (low, high) =
                around.fold((f32::MAX, 0.0f32), |(low, high), v| (low.min(v), high.max(v)));
            let lost = low - luma(image.pixel(x, y));
            if high - low < 14.0 && lost > 8.0 {
                count += 1;
                worst = worst.max(lost);
            }
        }
    }
    (count, worst)
}

fn lamp(kind: LightKind, intensity: f32, radius: f32) -> EntityDesc {
    let light = Light { kind, intensity, radius, ..Light::POINT };
    let place = Vec3::new(2.5, 3.0, 2.0);
    let towards = Quat::from_rotation_arc(Vec3::NEG_Z, -place.normalize());
    EntityDesc::light("Lamp", light).at(Transform::from_translation(place).with_rotation(towards))
}

/// Something round above a floor.
fn stage(shape: Primitive, scale: Vec3, light: EntityDesc) -> CommandBus {
    let floor = Transform::from_translation(Vec3::new(0.0, -1.1, 0.0))
        .with_scale(Vec3::new(12.0, 0.2, 12.0));
    let turned = Transform::IDENTITY.with_rotation(Quat::from_rotation_y(0.3)).with_scale(scale);
    let mut bus = scene(vec![
        light,
        EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.6))).at(floor),
        EntityDesc::mesh(shape, material(Vec3::splat(0.8))).at(turned),
    ]);
    let environment = Environment { exposure: 1.0, ..Environment::default() };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    bus
}

fn from(x: f32, distance: f32) -> CameraView {
    let eye = Vec3::new(x, 0.5, 1.0).normalize() * distance;
    CameraView::looking_at(eye, Vec3::ZERO, 0.9, 0.1)
}

/// Compares a view with the same at full detail.
fn check(name: &str, bus: &CommandBus, gi: GiMode, camera: CameraView) {
    let settings =
        ViewSettings { tier: RenderTier::Tier2, gi, taa: true, ..ViewSettings::default() };
    let shot = Shot { size: [800, 600], settings, camera, ..Shot::new(name) };
    let image = shot.take(bus);
    let full = format!("{name}_full");
    let full = Shot { name: &full, tolerance: Some(0.0), ..shot }.take(bus);
    assert!(image.rgba != full.rgba, "{name}: this has full detail, so it tests nothing");
    let (count, worst) = specks(&full, &image);
    println!("{name}: {count} pixels, {worst}");
    // A pixel or two beside an edge may differ.
    assert!(count <= 2, "{name}: {count} pixels are up to {worst} too dark");
}

const SHAPES: [(&str, Primitive, Vec3); 4] = [
    ("capsule", Primitive::Capsule, Vec3::splat(1.6)),
    ("long_capsule", Primitive::Capsule, Vec3::new(1.2, 1.9, 1.6)),
    ("sphere", Primitive::Sphere, Vec3::splat(1.6)),
    ("torus", Primitive::Torus, Vec3::splat(1.6)),
];

#[test]
fn round_meshes_have_no_dark_specks_in_the_sun() {
    for (name, shape, scale) in SHAPES {
        let bus = stage(shape, scale, sun());
        for (x, distance) in [(-1.0, 6.0), (1.0, 6.0), (1.0, 14.0)] {
            check(&format!("sun_{name}_{x}_{distance}"), &bus, GiMode::Off, from(x, distance));
        }
    }
}

#[test]
fn round_meshes_have_no_dark_specks_with_reflected_light() {
    for (name, shape, scale) in SHAPES {
        let bus = stage(shape, scale, sun());
        check(&format!("restir_{name}"), &bus, GiMode::Restir, from(-1.0, 6.0));
    }
}

#[test]
fn round_meshes_have_no_dark_specks_in_other_light() {
    for (name, shape, scale) in SHAPES {
        let bus = stage(shape, scale, sun());
        for (mode, gi) in [("ssgi", GiMode::Ssgi), ("sdf", GiMode::Sdf)] {
            check(&format!("{mode}_{name}"), &bus, gi, from(-1.0, 6.0));
        }
    }
}

/// Shadows still begin where things touch the floor.
#[test]
fn shadows_still_touch_what_casts_them() {
    for (name, shape) in [("cube", Primitive::Cube), ("cylinder", Primitive::Cylinder)] {
        let bus = stage(shape, Vec3::splat(2.0), sun());
        for (mode, gi) in [("off", GiMode::Off), ("restir", GiMode::Restir)] {
            for distance in [6.0, 14.0] {
                let name = format!("contact_{name}_{mode}_{distance}");
                let settings =
                    ViewSettings { tier: RenderTier::Tier2, gi, taa: true, ..Default::default() };
                let camera = from(1.0, distance);
                let shot = Shot { size: [800, 600], settings, camera, ..Shot::new(&name) };
                let image = shot.take(&bus);
                let full = format!("{name}_full");
                let full = Shot { name: &full, tolerance: Some(0.0), ..shot }.take(&bus);
                let share = differing(&full, &image, 16);
                println!("{name}: {share}");
                assert!(share < 0.002, "{name}: {share} of the pixels differ");
            }
        }
    }
}

#[test]
fn round_meshes_have_no_dark_specks_near_lamps() {
    for (name, shape, scale) in SHAPES {
        let point = LightKind::Point { range: 20.0 };
        // Its shadow map shows the finest details.
        let spot = LightKind::Spot { range: 20.0, angle_degrees: 32.0, blend: 0.1 };
        for (kind, light, radius) in [
            ("point", point, 0.0),
            ("soft_point", point, 0.2),
            ("spot", spot, 0.0),
            ("soft_spot", spot, 0.05),
        ] {
            let light = lamp(light, 60.0, radius);
            let bus = stage(shape, scale, light);
            check(&format!("{kind}_{name}"), &bus, GiMode::Off, from(1.0, 6.0));
        }
    }
}

#[test]
fn round_meshes_have_no_dark_specks_in_flat_views() {
    let bus = stage(Primitive::Capsule, Vec3::splat(1.6), sun());
    let camera = Camera { ortho_height: Some(5.0), ..Camera::default() };
    let place = Transform::from_translation(Vec3::new(4.0, 2.0, 4.0))
        .with_rotation(Quat::from_rotation_y(0.785) * Quat::from_rotation_x(-0.34));
    let camera = CameraView::from_entity(&place.affine(), &camera);
    check("flat_sun", &bus, GiMode::Off, camera);
    check("flat_restir", &bus, GiMode::Restir, camera);
}
