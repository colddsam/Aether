//! Renders real frames offscreen and checks the pixels. Needs a GPU or software adapter.
//! Set `AETHER_TEST_IMAGES=<folder>` to also write the images as PNG files.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use aether_core::dcc::sculpt::{Brush, SculptSurface};
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;
use common::*;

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
        let settings = ViewSettings { msaa, ..ViewSettings::default() };
        let image = Shot { settings, ..Shot::new(name) }.take(&bus);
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

#[test]
fn edited_meshes_show_their_new_shape() {
    use aether_core::dcc::{DccOp, SelectAction, Shape};
    let mut bus = scene(vec![sun()]);
    let shape = EngineCommand::CreateMesh(CreateMesh {
        id: None,
        parent: None,
        name: None,
        shape: Shape::CUBE,
        transform: Transform::IDENTITY,
        material: material(Vec3::new(0.8, 0.02, 0.02)),
    });
    let id = bus.dispatch(CommandSource::Editor, shape).unwrap().created[0];
    let red = |bus: &CommandBus, name| {
        let image = Shot { selected: Some(id), ..Shot::new(name) }.take(bus);
        image.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] > 90 && p[1] < 60).count()
    };
    let cube = red(&bus, "editable_cube");
    let primitive = EntityDesc::mesh(Primitive::Cube, material(Vec3::new(0.8, 0.02, 0.02)));
    let reference = scene(vec![sun(), primitive]);
    assert_eq!(cube, red(&reference, "primitive_cube"));
    let mut edit = |op| {
        bus.dispatch(CommandSource::Editor, EngineCommand::Dcc(DccCommand { id, op })).unwrap();
        red(&bus, "edited_cube")
    };
    edit(DccOp::Select(SelectAction::All));
    let width = 0.2;
    let affect = aether_core::dcc::BevelAffect::Edges;
    let bevelled = edit(DccOp::Bevel { width, segments: 4, profile: 0.5, affect });
    assert!(bevelled < cube, "rounding removes the corners: {bevelled} of {cube}");
    edit(DccOp::Select(SelectAction::All));
    let scaled = edit(DccOp::Transform {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::splat(1.5),
        pivot: None,
    });
    assert!(scaled > cube * 3 / 2, "{scaled} of {cube}");
}

#[test]
fn sculpting_previews_look_like_the_committed_stroke() {
    use aether_core::dcc::{DccOp, Shape};
    let mut bus = scene(vec![sun()]);
    let shape = EngineCommand::CreateMesh(CreateMesh {
        id: None,
        parent: None,
        name: None,
        shape: Shape::UvSphere { radius: 1.0, segments: 96, rings: 48 },
        transform: Transform::IDENTITY,
        material: material(Vec3::splat(0.6)),
    });
    let id = bus.dispatch(CommandSource::Editor, shape).unwrap().created[0];
    let shot = Shot::new("sculpted");
    let plain = shot.take(&bus);
    let mut surface = {
        let scene = bus.scene();
        SculptSurface::new(&scene.editable_mesh(id).unwrap(), &scene.render_mesh(id).unwrap())
    };
    let differing = |a: &Image, b: &Image| {
        a.rgba.iter().zip(&b.rgba).filter(|(a, b)| a.abs_diff(**b) > 2).count()
    };
    let live =
        |surface: &SculptSurface, bus: &CommandBus| shot.take_sculpted(bus, Some((id, surface)));
    assert_eq!(differing(&plain, &live(&surface, &bus)), 0);
    let brush = Brush { radius: 0.5, strength: 1.0, ..Brush::default() };
    surface.begin(brush, Vec3::new(0.0, 0.8, 0.6)).unwrap();
    // Several frames, so the later ones are partial uploads.
    let _ = live(&surface, &bus);
    surface.extend(Vec3::new(0.5, 0.6, 0.6));
    let preview = live(&surface, &bus);
    assert!(differing(&plain, &preview) > 500);
    surface.cancel();
    assert_eq!(differing(&plain, &live(&surface, &bus)), 0, "cancelled");

    surface.begin(brush, Vec3::new(0.0, 0.8, 0.6)).unwrap();
    surface.extend(Vec3::new(0.5, 0.6, 0.6));
    let op = DccOp::SculptStroke(surface.finish().unwrap());
    let command = EngineCommand::Dcc(DccCommand { id, op });
    bus.dispatch(CommandSource::Editor, command).unwrap();
    assert!(differing(&preview, &live(&surface, &bus)) < 20);
    assert!(differing(&preview, &shot.take(&bus)) < 20);
    bus.dispatch(CommandSource::Editor, EngineCommand::Undo).unwrap();
    assert_eq!(differing(&plain, &shot.take(&bus)), 0);
}

#[test]
fn edit_marks_show_wires_dots_and_the_selection() {
    use aether_core::dcc::{Combine, DccOp, SelectAction, SelectMode, Shape};
    let mut bus = scene(vec![sun()]);
    let mesh = CreateMesh {
        id: None,
        parent: None,
        name: None,
        shape: Shape::Cube { size: 2.0 },
        transform: Transform::IDENTITY,
        material: material(Vec3::splat(0.5)),
    };
    let created = bus.dispatch(CommandSource::Editor, EngineCommand::CreateMesh(mesh)).unwrap();
    let id = created.created[0];
    let mut edit = |op| {
        bus.dispatch(CommandSource::Editor, EngineCommand::Dcc(DccCommand { id, op })).unwrap();
    };
    edit(DccOp::Select(SelectAction::Mode { mode: SelectMode::Face }));
    edit(DccOp::Select(SelectAction::Normal {
        direction: Vec3::Z,
        max_angle_degrees: 10.0,
        combine: Combine::Replace,
    }));
    let overlay = EditOverlay { entity: id, x_ray: false, pixels_per_point: 1.0 };
    let shot = |name, overlay, bus: &CommandBus| Shot { overlay, ..Shot::new(name) }.take(bus);
    let orange = |[r, g, b, _]: [u8; 4]| i32::from(r) > i32::from(g) + 25 && g > b;
    let count =
        |image: &Image| image.rgba.as_chunks::<4>().0.iter().filter(|p| orange(**p)).count();
    assert!(!orange(shot("marks_off", None, &bus).pixel(160, 100)));
    let front = shot("marks_front_face", Some(overlay), &bus);
    assert!(orange(front.pixel(160, 100)), "{:?}", front.pixel(160, 100));

    // The far side is hidden, unless marks show through.
    let mut edit = |op| {
        bus.dispatch(CommandSource::Editor, EngineCommand::Dcc(DccCommand { id, op })).unwrap();
    };
    edit(DccOp::Select(SelectAction::Normal {
        direction: Vec3::NEG_Z,
        max_angle_degrees: 10.0,
        combine: Combine::Replace,
    }));
    edit(DccOp::Select(SelectAction::Mode { mode: SelectMode::Vertex }));
    assert_eq!(count(&shot("marks_back_hidden", Some(overlay), &bus)), 0);
    let x_ray = EditOverlay { x_ray: true, ..overlay };
    assert!(count(&shot("marks_x_ray", Some(x_ray), &bus)) > 500);
}

#[test]
fn weights_of_a_bone_colour_the_mesh() {
    use aether_core::dcc::{Shape, rigging::NewBone};
    let mut bus = scene(vec![]);
    let mesh = CreateMesh {
        id: None,
        parent: None,
        name: None,
        shape: Shape::Cylinder { radius: 0.6, height: 2.0, segments: 24 },
        transform: Transform::IDENTITY,
        material: material(Vec3::splat(0.5)),
    };
    let mut run = |command| bus.dispatch(CommandSource::Editor, command).unwrap();
    let id = run(EngineCommand::CreateMesh(mesh)).created[0];
    let bone = |name: &str, parent, translation| NewBone {
        name: name.into(),
        parent,
        translation,
        rotation: Quat::IDENTITY,
    };
    let bones = vec![bone("Low", None, Vec3::NEG_Y), bone("High", Some(0), Vec3::Y * 1.2)];
    let rig = run(EngineCommand::CreateRig { id: None, name: "Rig".into(), bones }).rigs[0];
    run(EngineCommand::BindSkin { id, rig });
    let shot = |name, bone| {
        let weights = Some(WeightOverlay { entity: id, bone });
        Shot { weights, ..Shot::new(name) }.take(&bus)
    };
    let (low, high) = (shot("weights_low", 0), shot("weights_high", 1));
    // Red where the bone moves the mesh, and blue where it does not.
    let [top, bottom] = [70, 130];
    let is_red = |[r, _, b, _]: [u8; 4]| r > 100 && r > b;
    let is_blue = |[r, _, b, _]: [u8; 4]| b > 100 && b > r;
    let (a, b) = (high.pixel(160, top), low.pixel(160, bottom));
    assert!(is_red(a) && is_red(b), "{a:?} {b:?}");
    let (a, b) = (low.pixel(160, top), high.pixel(160, bottom));
    assert!(is_blue(a) && is_blue(b), "{a:?} {b:?}");
}

fn taa() -> ViewSettings {
    ViewSettings { taa: true, ..ViewSettings::default() }
}

/// A box floating over a floor, with the sun straight above.
fn floating_box(sun_up: bool) -> CommandBus {
    let down = Transform::IDENTITY.with_rotation(Quat::from_rotation_x(-1.5));
    let floor = EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.6)))
        .at(Transform::from_translation(Vec3::new(0.0, -1.0, 0.0))
            .with_scale(Vec3::new(8.0, 0.1, 8.0)));
    let cube = EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.6)))
        .at(Transform::from_translation(Vec3::Y * 0.5));
    let mut entities = vec![floor, cube];
    if sun_up {
        entities.push(EntityDesc::light("Sun", Light::SUN).at(down));
    }
    scene(entities)
}

#[test]
fn the_sun_casts_shadows() {
    let camera = CameraView::looking_at(Vec3::new(0.0, 3.0, 6.0), Vec3::ZERO, 0.9, 0.1);
    for (name, settings) in [("shadow_msaa", ViewSettings::default()), ("shadow_taa", taa())] {
        let shot = Shot { camera, settings, size: [640, 400], ..Shot::new(name) };
        let image = shot.take(&floating_box(true));
        // Finds where a floor point is on the screen.
        let at = |p: Vec3| {
            let ndc = camera.view_proj(1.6).project_point3(p);
            image.pixel(((ndc.x + 1.0) * 320.0) as u32, ((1.0 - ndc.y) * 200.0) as u32)
        };
        let shaded = luma(at(Vec3::new(0.0, -0.95, 0.0)));
        let around = [(-1.5, 0.0), (1.5, 0.0), (0.0, 1.5), (3.0, 2.0)];
        for (x, z) in around {
            let lit = luma(at(Vec3::new(x, -0.95, z)));
            assert!(lit > shaded + 50, "{name}: lit {lit} at {x} {z}, shaded {shaded}");
        }
        // The top of the box must not shade itself.
        let top = luma(at(Vec3::new(0.2, 1.0, 0.2)));
        assert!(top > shaded + 50, "{name}: top {top}");
    }
}

#[test]
fn surfaces_do_not_shade_themselves() {
    // A sun at a grazing angle is the hardest case. Flat, evenly lit floors must stay even.
    let sun = EntityDesc::light("Sun", Light::SUN)
        .at(Transform::IDENTITY.with_rotation(Quat::from_rotation_x(-0.25)));
    let floor = EntityDesc::mesh(Primitive::Cube, material(Vec3::splat(0.6)))
        .at(Transform::IDENTITY.with_scale(Vec3::new(30.0, 0.1, 30.0)));
    let camera = CameraView::looking_at(Vec3::new(0.0, 6.0, 0.1), Vec3::ZERO, 0.9, 0.1);
    let image = Shot { camera, ..Shot::new("acne") }.take(&scene(vec![sun, floor]));
    let values: Vec<i32> = image.rgba.as_chunks::<4>().0.iter().map(|p| luma(*p)).collect();
    let (low, high) = (values.iter().min().unwrap(), values.iter().max().unwrap());
    assert!(high - low < 25, "from {low} to {high}");
}

#[test]
fn taa_smooths_edges_and_agrees_with_msaa() {
    let bus = scene(vec![
        sun(),
        EntityDesc::mesh(Primitive::Torus, material(Vec3::new(0.7, 0.3, 0.1)))
            .at(Transform::IDENTITY.with_rotation(Quat::from_rotation_x(0.6))),
    ]);
    let shot = |name, settings| Shot { settings, ..Shot::new(name) }.take(&bus);
    let off = shot("aa_off", ViewSettings { msaa: Msaa::Off, ..ViewSettings::default() });
    let (msaa, taa) = (shot("aa_msaa", ViewSettings::default()), shot("aa_taa", taa()));
    let error = |a: &Image| -> u64 {
        a.rgba.iter().zip(&msaa.rgba).map(|(a, b)| u64::from(a.abs_diff(*b)).pow(2)).sum()
    };
    let (without, with) = (error(&off), error(&taa));
    assert!(with * 3 < without, "difference to MSAA: {with} with TAA, {without} without");
}

#[test]
fn moving_objects_leave_no_trail() {
    let cube = EntityDesc::mesh(
        Primitive::Cube,
        Material { emissive: Vec3::ONE, emissive_strength: 1.0, ..Material::default() },
    );
    let mut bus = scene(vec![cube]);
    let id = bus.scene().roots()[0];
    let mut gpu = gpu();
    let Gpu { device, queue, renderer } = &mut *gpu;
    let mut target = renderer.create_target(device, [320, 200], taa());
    let mut last = None;
    for step in 0..24 {
        let x = step as f32 * 0.08 - 1.0;
        let transform = Transform::from_translation(Vec3::new(x, 0.0, 0.0));
        bus.dispatch(CommandSource::Editor, EngineCommand::SetTransform { id, transform }).unwrap();
        let input = FrameInput {
            scene: bus.scene(),
            camera: front_view(),
            selected: None,
            show_grid: false,
            sculpted: None,
            overlay: None,
        };
        last = Some(render_and_read(renderer, device, queue, &mut target, &input).unwrap());
    }
    let image = last.unwrap();
    let still = {
        drop(gpu);
        Shot::new("moved_still").take(&bus)
    };
    let different =
        image.rgba.iter().zip(&still.rgba).filter(|(a, b)| a.abs_diff(**b) > 40).count();
    assert!(different < 400, "{different} values differ from a still image");
}
