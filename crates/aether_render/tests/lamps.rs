//! Spot and area lights, views that end, and orthographic ones.

mod common;

use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;
use common::*;

const TIERS: [RenderTier; 3] = [RenderTier::Tier0, RenderTier::Tier1, RenderTier::Tier2];

fn luma(p: [u8; 4]) -> i32 {
    (i32::from(p[0]) + i32::from(p[1]) * 2 + i32::from(p[2])) / 4
}

/// Without light from the sky.
fn dark(entities: Vec<EntityDesc>) -> CommandBus {
    let mut bus = scene(entities);
    let environment = Environment { ambient: 0.0, ..Environment::default() };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    bus
}

fn floor(material: Material) -> EntityDesc {
    EntityDesc::mesh(Primitive::Plane, material)
        .at(Transform::IDENTITY.with_scale(Vec3::new(20.0, 1.0, 20.0)))
}

fn white() -> Material {
    Material { base_color: Vec3::ONE, roughness: 1.0, ..Material::default() }
}

/// A lamp two metres above the floor that shines down.
fn lamp(kind: LightKind, intensity: f32) -> EntityDesc {
    let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    EntityDesc::light("lamp", Light { kind, color: Vec3::ONE, intensity })
        .at(Transform::from_translation(Vec3::Y * 2.0).with_rotation(down))
}

/// Width of three of the 65 pixels over four metres that the measurements are averages of.
const PATCH: f32 = 3.0 * 4.0 / 65.0;
/// Images cannot tell less light than this from none.
const DARKEST: f32 = 0.002;

/// A place as large as a patch, seen from straight above.
fn patch(bus: &CommandBus, tier: RenderTier, x: f32, name: &str) -> Vec<i32> {
    let camera =
        CameraView::looking_at(Vec3::new(x, 1.5, 0.001), Vec3::new(x, 0.0, 0.0), PATCH / 1.5, 0.1);
    let settings = ViewSettings { tier, gi: GiMode::Off, ..ViewSettings::default() };
    let shot = Shot { camera, settings, size: [32, 32], ..Shot::new(name) };
    shot.take(bus).rgba.as_chunks::<4>().0.iter().map(|p| luma(*p)).collect()
}

/// How bright it is on average.
fn seen(bus: &CommandBus, tier: RenderTier, x: f32, name: &str) -> f32 {
    let all = patch(bus, tier, x, name);
    all.iter().sum::<i32>() as f32 / all.len() as f32
}

/// Tells how much light makes a pixel as bright as it is, since images are tone mapped.
struct LightMeter(Vec<(f32, f32)>);

impl LightMeter {
    fn new() -> Self {
        let levels = (0..28).map(|i| 0.75 * (i as f32 / 27.0).powi(2));
        Self(levels.map(|l| (seen(&glowing(l), RenderTier::Tier0, 0.0, "glow"), l)).collect())
    }

    fn light(&self, pixels: &[i32]) -> f32 {
        let one = |&pixel: &i32| {
            let pixel = pixel as f32;
            let next = self.0.partition_point(|(p, _)| *p <= pixel).clamp(1, self.0.len() - 1);
            let ((p0, l0), (p1, l1)) = (self.0[next - 1], self.0[next]);
            l0 + (l1 - l0) * (pixel - p0) / (p1 - p0)
        };
        pixels.iter().map(one).sum::<f32>() / pixels.len() as f32
    }
}

/// A floor that glows with this much light on its own.
fn glowing(light: f32) -> CommandBus {
    let material = Material {
        base_color: Vec3::ZERO,
        emissive: Vec3::splat(light),
        roughness: 1.0,
        ..Material::default()
    };
    dark(vec![floor(material)])
}

#[test]
fn lamps_are_as_bright_as_in_blender() {
    // Measured with Cycles in Blender 5.3.1: lamps of 100 W, two metres above a white matte
    // floor, around the pixels nearest to 0, 0.5, 1 and 1.5 metres from the middle.
    let spot = |blend| LightKind::Spot { range: 1000.0, angle_degrees: 60.0, blend };
    let area = |round| LightKind::Area { range: 1000.0, width: 1.0, height: 0.5, round };
    let (w_spot, w_area) = (100.0 / 4.0 / std::f32::consts::PI, 100.0 / std::f32::consts::PI);
    let meter = LightMeter::new();
    for (kind, intensity, expected) in [
        (spot(0.15), w_spot, [0.632, 0.579, 0.447, 0.0]),
        (spot(1.0), w_spot, [0.632, 0.505, 0.067, 0.0]),
        // Darker, where the image can tell more shades apart.
        (area(false), w_area * 0.25, [2.401, 2.168, 1.632, 1.084].map(|v: f32| v * 0.25)),
        (area(true), w_area * 0.25, [2.430, 2.188, 1.634, 1.079].map(|v: f32| v * 0.25)),
    ] {
        let bus = dark(vec![floor(white()), lamp(kind, intensity)]);
        for (place, light) in expected.into_iter().enumerate() {
            let x = (place as f32 * 0.5 * 65.0 / 4.0).round() * 4.0 / 65.0;
            // Blender's surface is matte only. Here 4 percent do not get into it, and a quarter of
            // those come back to the camera.
            let light = light * 0.97;
            for tier in TIERS {
                let here = meter.light(&patch(&bus, tier, x, &format!("lamp {tier:?}")));
                assert!(
                    (here - light).abs() < 0.05 * light + DARKEST,
                    "{kind:?} at {x} with {tier:?}: {here}, not {light}"
                );
            }
        }
    }
}

#[test]
fn lamps_shine_ahead_only_and_follow_their_entity() {
    let kinds = [
        LightKind::Area { range: 20.0, width: 1.0, height: 1.0, round: false },
        LightKind::Area { range: 20.0, width: 1.0, height: 1.0, round: true },
        LightKind::Spot { range: 20.0, angle_degrees: 120.0, blend: 0.2 },
        LightKind::Spot { range: 20.0, angle_degrees: 180.0, blend: 0.0 },
    ];
    for kind in kinds {
        let down = lamp(kind, 20.0);
        let mut up = down.clone();
        up.transform.rotation = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        // Mirrored entities still shine along their own -Z.
        let mut mirrored = down.clone();
        mirrored.transform.scale.x = -1.0;
        let see = |lamp| seen(&dark(vec![floor(white()), lamp]), RenderTier::Tier0, 0.0, "way");
        let lit = see(down);
        assert!(lit > 100.0, "{kind:?}: {lit}");
        assert!(see(up) <= 1.0, "{kind:?} shines backwards");
        assert!((see(mirrored) - lit).abs() <= 1.0, "{kind:?}, mirrored");
    }
    // Scale makes an area larger, so nearby places get less of its light.
    let kind = LightKind::Area { range: 20.0, width: 1.0, height: 1.0, round: false };
    let small = lamp(kind, 10.0);
    let mut large = small.clone();
    large.transform.scale = Vec3::new(4.0, 4.0, 1.0);
    let wide = LightKind::Area { range: 20.0, width: 4.0, height: 4.0, round: false };
    let see = |lamp| seen(&dark(vec![floor(white()), lamp]), RenderTier::Tier0, 0.0, "size");
    let (small, large, wide) = (see(small), see(large), see(lamp(wide, 10.0)));
    assert!(large + 20.0 < small, "{small} {large}");
    assert!((large - wide).abs() <= 1.0, "{large} {wide}");
}

#[test]
fn mirrors_show_area_lights_at_their_size() {
    // The camera looks down between lamp and floor, so a mirror reflects the lamp behind it.
    let kind = LightKind::Area { range: 1000.0, width: 1.0, height: 1.0, round: false };
    let mirror = Material { base_color: Vec3::ONE, metallic: 1.0, roughness: 0.1, ..white() };
    let bus = dark(vec![floor(mirror), lamp(kind, 0.5)]);
    for tier in TIERS {
        let here = seen(&bus, tier, 0.0, &format!("mirror {tier:?}"));
        let low = seen(&glowing(0.5 * 0.8), RenderTier::Tier0, 0.0, "glow low");
        let high = seen(&glowing(0.5 * 1.2), RenderTier::Tier0, 0.0, "glow high");
        assert!((low..=high).contains(&here), "{tier:?}: {here}, not {low} to {high}");
        // The lamp's image ends half a metre from the middle, seen from 1.5 m at 2 + 1.5 m.
        assert!(seen(&bus, tier, 1.5, "mirror beside") < low / 2.0, "{tier:?}");
    }
}

/// Things at many distances, with every kind of light.
fn room() -> CommandBus {
    let mut all = vec![sun(), floor(material(Vec3::splat(0.6)))];
    for i in 0..5 {
        let at = Vec3::new(i as f32 * 1.6 - 3.2, 0.5, 2.0 - i as f32);
        let primitive = [Primitive::Cube, Primitive::Sphere, Primitive::Cylinder][i % 3];
        let color = Vec3::new(0.2 * i as f32, 0.5, 0.9 - 0.2 * i as f32);
        let shape = EntityDesc::mesh(primitive, material(color));
        all.push(shape.at(Transform::from_translation(at)));
    }
    let kinds = [
        LightKind::Point { range: 4.0 },
        LightKind::Spot { range: 8.0, angle_degrees: 50.0, blend: 0.3 },
        LightKind::Area { range: 8.0, width: 1.0, height: 0.4, round: false },
    ];
    for (i, kind) in kinds.into_iter().enumerate() {
        let mut lamp = lamp(kind, 6.0);
        lamp.transform.translation = Vec3::new(i as f32 * 2.5 - 2.5, 2.0, 1.0);
        all.push(lamp);
    }
    scene(all)
}

#[test]
fn flat_views_look_like_very_long_lenses() {
    let bus = room();
    let towards = Vec3::new(3.0, 4.0, 6.0).normalize();
    let height = 6.0f32;
    let near_by = 20.0f32;
    let plain = CameraView::looking_at(towards * near_by, Vec3::ZERO, 1.0, 0.1);
    let flat = CameraView { ortho_height: Some(height), far: Some(60.0), ..plain };
    // So far away that perspective hardly shows, and with the same area in view.
    let away = 400.0f32;
    let fov = 2.0 * (height * 0.5 / away).atan();
    let long = CameraView::looking_at(towards * away, Vec3::ZERO, fov, 370.0);
    for tier in TIERS {
        for gi in [GiMode::Off, GiMode::Auto] {
            let settings = ViewSettings { tier, gi, ..ViewSettings::default() };
            let shot = |camera, name: &str| {
                let name = format!("{name} {tier:?} {gi:?}");
                Shot { camera, settings, grid: true, ..Shot::new(&name) }.take(&bus)
            };
            let (a, b) = (shot(flat, "flat"), shot(long, "long"));
            let share = differing(&a, &b, 24);
            assert!(share < 0.04, "{tier:?} {gi:?}: {share} of the image differs");
        }
    }
}

#[test]
fn flat_views_keep_sizes_and_what_is_near() {
    let box_at = |x: f32, z: f32| {
        EntityDesc::mesh(Primitive::Cube, material(Vec3::X))
            .at(Transform::from_translation(Vec3::new(x, 0.0, z)))
    };
    let bus = dark(vec![sun(), box_at(-1.5, 2.0), box_at(1.5, -30.0)]);
    let plain = CameraView::looking_at(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, 1.0, 0.1);
    let camera = CameraView { ortho_height: Some(4.0), ..plain };
    for tier in TIERS {
        let settings = ViewSettings { tier, ..ViewSettings::default() };
        let name = format!("sizes {tier:?}");
        let image = Shot { camera, settings, ..Shot::new(&name) }.take(&bus);
        let lit = |from: u32| {
            let is_red = |p: [u8; 4]| p[0] > 60 && p[1] < p[0] / 2;
            let row = (from..from + 160).filter(|&x| is_red(image.pixel(x, 100)));
            row.count() as i32
        };
        // 200 pixels are 4 metres high.
        let (left, right) = (lit(0), lit(160));
        assert!((left - 50).abs() <= 2 && (right - 50).abs() <= 2, "{tier:?}: {left} {right}");
    }
}

#[test]
fn views_end_at_the_far_plane() {
    let wall = |z: f32, color| {
        EntityDesc::mesh(Primitive::Cube, material(color))
            .at(Transform::from_translation(Vec3::new(0.0, 0.0, z))
                .with_scale(Vec3::new(30.0, 30.0, 0.1)))
    };
    let bus = scene(vec![sun(), wall(-10.0, Vec3::new(1.0, 0.0, 0.0))]);
    let empty = scene(vec![sun()]);
    for ortho_height in [None, Some(3.0)] {
        for tier in TIERS {
            let see = |bus: &CommandBus, far| {
                let camera = CameraView { far, ortho_height, ..front_view() };
                let settings = ViewSettings { tier, ..ViewSettings::default() };
                Shot { camera, settings, ..Shot::new("far") }.take(bus)
            };
            let is_red = |i: &Image| {
                let p = i.pixel(160, 60);
                p[0] > 60 && p[1] < p[0] / 2
            };
            assert!(is_red(&see(&bus, None)), "{tier:?} {ortho_height:?}");
            assert!(is_red(&see(&bus, Some(20.0))), "{tier:?} {ortho_height:?}");
            let (cut, sky) = (see(&bus, Some(8.0)), see(&empty, Some(8.0)));
            let share = differing(&cut, &sky, 8);
            assert!(share < 0.001, "{tier:?} {ortho_height:?}: {share}");
        }
    }
}

#[test]
fn fog_is_the_same_in_flat_views() {
    let mut bus = room();
    let environment =
        Environment { fog: Fog { density: 0.05, ..Fog::default() }, ..Environment::default() };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    // Cameras this close see nearly the same air.
    let plain = CameraView::looking_at(Vec3::new(0.0, 12.0, 0.01), Vec3::ZERO, 0.1, 0.1);
    let flat = CameraView { ortho_height: Some(1.2), ..plain };
    let settings = ViewSettings { tier: RenderTier::Tier1, gi: GiMode::Off, ..Default::default() };
    let see = |camera, name| Shot { camera, settings, ..Shot::new(name) }.take(&bus);
    let (a, b) = (see(flat, "fog flat"), see(plain, "fog long"));
    let middle = |i: &Image| luma(i.pixel(160, 100));
    assert!((middle(&a) - middle(&b)).abs() <= 8, "{} {}", middle(&a), middle(&b));
}
