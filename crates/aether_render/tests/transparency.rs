//! Draws surfaces that light passes through, surfaces with holes, and colours of meshes.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::f32::consts::FRAC_PI_2;

use aether_core::asset::SurfaceMode;
use aether_core::dcc::material_graph::*;
use aether_core::dcc::{BMesh, ImageFile, MeshDocument, Shape};
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_render::*;
use common::*;

const SRC: CommandSource = CommandSource::Editor;

/// Every way to draw a scene.
fn all_settings() -> Vec<(String, ViewSettings)> {
    let mut all = Vec::new();
    for tier in RenderTier::ALL {
        for (taa, msaa) in [(false, Msaa::Off), (false, Msaa::X4), (true, Msaa::Off)] {
            if tier != RenderTier::Tier0 && msaa == Msaa::X4 {
                continue;
            }
            let name = format!("{}-{taa}-{msaa:?}", tier.name());
            all.push((name, ViewSettings { tier, taa, msaa, ..ViewSettings::default() }));
        }
    }
    all
}

fn shot(bus: &CommandBus, name: &str, settings: ViewSettings) -> Image {
    Shot { size: [160, 100], settings, ..Shot::new(name) }.take(bus)
}

fn pixel(image: &Image, x: u32, y: u32) -> [u8; 3] {
    let at = ((y * image.width + x) * 4) as usize;
    [image.rgba[at], image.rgba[at + 1], image.rgba[at + 2]]
}

fn at(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, y, z))
}

/// Something that shines in one colour, whatever light there is.
fn glowing(color: Vec3) -> Material {
    Material {
        base_color: Vec3::ZERO,
        emissive: color,
        emissive_strength: 1.0,
        roughness: 1.0,
        ..Material::default()
    }
}

/// A floor, a wall and, if given, a box between them and the camera.
fn room(thing: Option<Material>) -> CommandBus {
    let floor = EntityDesc::mesh(Primitive::Plane, material(Vec3::splat(0.7)))
        .at(at(0.0, -0.8, 0.0).with_scale(Vec3::splat(6.0)));
    let wall = EntityDesc::mesh(Primitive::Cube, material(Vec3::new(0.2, 0.3, 0.9)))
        .at(at(0.0, 0.0, -2.0).with_scale(Vec3::new(4.0, 3.0, 0.2)));
    let lamp = EntityDesc::light("Lamp", Light::POINT).at(at(1.2, 1.4, 1.5));
    let thing = thing.map(|m| EntityDesc::mesh(Primitive::Cube, m));
    scene([sun(), floor, wall, lamp].into_iter().chain(thing).collect())
}

#[test]
fn opacity_goes_from_nothing_to_everything() {
    let with = |opacity, surface| {
        let red = material(Vec3::new(0.9, 0.1, 0.1));
        room(Some(Material { opacity, surface, ..red }))
    };
    for (name, settings) in all_settings() {
        // Rays do not hit surfaces that light passes through, so these reflect none onto others.
        let settings = ViewSettings { gi: GiMode::Off, ..settings };
        // The shadow of a solid box would show.
        let empty = shot(&room(None), &format!("clear-none-{name}"), settings);
        let solid = shot(&with(1.0, SurfaceMode::Opaque), &format!("clear-all-{name}"), settings);
        let shown = |opacity| {
            let bus = with(opacity, SurfaceMode::Blend);
            shot(&bus, &format!("clear-{opacity}-{name}"), settings)
        };
        let (nothing, half, full) = (shown(0.0), shown(0.5), shown(1.0));
        assert!(differing(&nothing, &empty, 3) < 0.002, "{name}");
        let middle = |image: &Image| pixel(image, 80, 50).map(i32::from);
        let (n, h, f, s) = (middle(&nothing), middle(&half), middle(&full), middle(&solid));
        for c in 0..3 {
            assert!(f[c].abs_diff(s[c]) <= 12, "{name}: {f:?} is not {s:?}");
            let (low, high) = (n[c].min(f[c]), n[c].max(f[c]));
            assert!((low - 1..=high + 1).contains(&h[c]), "{name}: {n:?} {h:?} {f:?}");
        }
        assert!(h[0] > n[0] + 20 && h[2] > f[2] + 20, "{name}: {n:?} {h:?} {f:?}");
    }
}

#[test]
fn the_nearest_surface_goes_over_the_others() {
    let (red, green) = (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
    let pane = |color, z| {
        let material = Material { opacity: 0.7, surface: SurfaceMode::Blend, ..glowing(color) };
        EntityDesc::mesh(Primitive::Plane, material)
            .at(at(0.0, 0.0, z).with_rotation(Quat::from_rotation_x(FRAC_PI_2)))
    };
    for (name, settings) in all_settings() {
        for (first, second, is_red) in [
            (pane(red, 0.5), pane(green, -0.5), true),
            (pane(red, -0.5), pane(green, 0.5), false),
            (pane(green, -0.5), pane(red, 0.5), true),
        ] {
            let bus = scene(vec![first, second]);
            let [r, g, _] = pixel(&shot(&bus, &format!("order-{is_red}-{name}"), settings), 80, 50);
            assert_eq!(r > g, is_red, "{name}: {r} {g}");
            assert!(r.min(g) > 60, "both show: {name}: {r} {g}");
        }
    }
}

#[test]
fn surfaces_below_the_cutoff_are_not_there() {
    let with = |opacity, surface| {
        let red = material(Vec3::new(0.9, 0.1, 0.1));
        room(Some(Material { opacity, surface, ..red }))
    };
    let mask = SurfaceMode::Mask { cutoff: 0.5 };
    for (name, settings) in all_settings() {
        // Rays see surfaces without their holes.
        let settings = ViewSettings { gi: GiMode::Off, ..settings };
        let empty = shot(&room(None), &format!("cut-none-{name}"), settings);
        let below = shot(&with(0.4, mask), &format!("cut-below-{name}"), settings);
        assert!(differing(&empty, &below, 3) < 0.002, "{name}");
        // Its shadows are there, too.
        let solid = shot(&with(1.0, SurfaceMode::Opaque), &format!("cut-solid-{name}"), settings);
        let above = shot(&with(0.6, mask), &format!("cut-above-{name}"), settings);
        let share = differing(&solid, &above, 12);
        assert!(share < 0.01, "{name}: {share}");
        assert!(differing(&empty, &solid, 12) > 0.03, "{name}");
    }
}

fn node(id: u32, kind: NodeKind) -> GraphEdit {
    GraphEdit::AddNode { id: Some(NodeId(id)), node: Node::new(kind) }
}
fn connect(from: (u32, &str), to: (u32, &str)) -> GraphEdit {
    let socket = |(node, name): (u32, &str)| SocketId::new(NodeId(node), name);
    GraphEdit::Connect { from: socket(from), to: socket(to) }
}

/// Adds a graph to a scene and puts it on an entity.
fn assign(bus: &mut CommandBus, id: EntityId, edits: &[GraphEdit]) -> GraphId {
    let mut graph = MaterialGraph::default();
    for edit in edits {
        graph.apply(edit).unwrap();
    }
    let create = EngineCommand::CreateGraph { id: None, name: "graph".into(), graph: graph.into() };
    let graph = bus.dispatch(SRC, create).unwrap().graphs[0];
    bus.dispatch(SRC, EngineCommand::AssignGraph { id, graph: Some(graph) }).unwrap();
    graph
}

fn add_image(bus: &mut CommandBus, size: [u32; 2], pixels: &[[u8; 4]]) -> dcc::ImageId {
    let file = ImageFile::from_rgba(size, pixels.concat()).unwrap();
    let add = EngineCommand::AddImage { id: None, name: "image".into(), file };
    bus.dispatch(SRC, add).unwrap().images[0]
}

/// A fence above a floor: half of it is not there, and light falls through that half.
#[test]
fn images_cut_holes_into_surfaces_and_their_shadows() {
    for lamp in [false, true] {
        let build = |holes: bool, upper: bool| {
            let light = if lamp {
                let kind = LightKind::Spot { range: 12.0, angle_degrees: 60.0, blend: 0.1 };
                let light = Light { kind, intensity: 80.0, ..Light::POINT };
                EntityDesc::light("Lamp", light)
                    .at(at(0.0, 5.0, 0.0).with_rotation(Quat::from_rotation_x(-FRAC_PI_2)))
            } else {
                EntityDesc::light("Sun", Light::SUN)
                    .at(Transform::IDENTITY.with_rotation(Quat::from_rotation_x(-FRAC_PI_2)))
            };
            let floor = EntityDesc::mesh(Primitive::Plane, material(Vec3::splat(0.8)))
                .at(Transform::IDENTITY.with_scale(Vec3::splat(6.0)));
            let mut bus = scene(vec![light, floor]);
            if upper {
                let sheet = EntityDesc::mesh(Primitive::Plane, Material::default())
                    .at(at(0.0, 1.0, 0.0).with_scale(Vec3::splat(2.0)));
                let id = bus.dispatch(SRC, EngineCommand::spawn(sheet)).unwrap().created[0];
                let clear = if holes { 0 } else { 255 };
                let image =
                    add_image(&mut bus, [2, 1], &[[200, 40, 40, 255], [40, 200, 40, clear]]);
                let texture =
                    NodeKind::ImageTexture { image: Some(image), color_space: ColorSpace::Srgb };
                let edits = [
                    node(5, texture),
                    connect((5, "color"), (1, "base_color")),
                    connect((5, "alpha"), (1, "opacity")),
                    GraphEdit::SetSurface { surface: SurfaceMode::Mask { cutoff: 0.5 } },
                ];
                assign(&mut bus, id, &edits);
            }
            bus
        };
        // From the side, so that the floor below the sheet shows.
        let camera =
            CameraView::looking_at(Vec3::new(0.0, 1.0, 5.0), Vec3::new(0.0, 0.3, 0.0), 0.7, 0.1);
        for (name, settings) in all_settings() {
            let take = |what: &str, bus: &CommandBus| {
                let name = format!("holes-{what}-{lamp}-{name}");
                Shot { size: [200, 120], settings, camera, ..Shot::new(&name) }.take(bus)
            };
            let none = take("none", &build(false, false));
            let holes = take("some", &build(true, true));
            let whole = take("whole", &build(false, true));
            // The floor below the left and the right half of the sheet.
            let [left, right] = [75, 125].map(|x| (x, 70));
            let light = |image: &Image, (x, y): (u32, u32)| i32::from(pixel(image, x, y)[1]);
            let (bright, dark) = (light(&none, left), light(&whole, left));
            assert!(bright > dark + 25, "{name}: {bright} {dark}");
            let (is_dark, is_bright) = (light(&holes, left), light(&holes, right));
            assert!(is_dark.abs_diff(dark) < 12, "{name} {lamp}: {is_dark} {dark} {bright}");
            assert!(is_bright.abs_diff(bright) < 12, "{name} {lamp}: {is_bright} {dark} {bright}");
        }
    }
}

/// A square that faces the camera, with a second set of UVs and colours: red at the left and green
/// at the right.
fn painted_square(bus: &mut CommandBus, material: Material) -> EntityId {
    let mut doc = MeshDocument::from(&Shape::PLANE.build().unwrap());
    let corners = doc.face_verts.iter().map(|&v| doc.positions[3 * v as usize]);
    doc.colors = corners
        .flat_map(|x| if x < 0.0 { [1.0, 0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0, 0.0] })
        .collect();
    // Upside down and mirrored.
    doc.more_uvs = doc.uvs.iter().map(|v| 1.0 - v).collect();
    let mesh = BMesh::try_from(&doc).unwrap();
    let transform = Transform::IDENTITY
        .with_rotation(Quat::from_rotation_x(FRAC_PI_2))
        .with_scale(Vec3::splat(2.0));
    let entity = EntityDesc {
        mesh: Some(MeshSource::Custom(mesh.into())),
        material: Some(material),
        transform,
        ..EntityDesc::empty("Square")
    };
    bus.dispatch(SRC, EngineCommand::spawn(entity)).unwrap().created[0]
}

#[test]
fn colors_of_a_mesh_tint_it_if_the_material_says_so() {
    for (name, settings) in all_settings() {
        for vertex_colors in [false, true] {
            let mut bus = scene(vec![sun()]);
            painted_square(&mut bus, Material { vertex_colors, ..material(Vec3::ONE) });
            let image = shot(&bus, &format!("tint-{vertex_colors}-{name}"), settings);
            let ([r, g, _], [r2, g2, _]) = (pixel(&image, 55, 50), pixel(&image, 105, 50));
            let is_tinted = r > g.saturating_add(40) && g2 > r2.saturating_add(40);
            assert_eq!(is_tinted, vertex_colors, "{name}: {r} {g} {r2} {g2}");
        }
        // Their alpha counts as well.
        let mut bus = scene(vec![sun()]);
        let surface = SurfaceMode::Mask { cutoff: 0.5 };
        painted_square(&mut bus, Material { vertex_colors: true, surface, ..material(Vec3::ONE) });
        let image = shot(&bus, &format!("tint-cut-{name}"), settings);
        let sky = shot(&scene(vec![sun()]), &format!("tint-sky-{name}"), settings);
        assert_ne!(pixel(&image, 55, 50), pixel(&sky, 55, 50), "{name}");
        assert_eq!(pixel(&image, 105, 50), pixel(&sky, 105, 50), "{name}");
    }
}

#[test]
fn nodes_read_colors_and_the_second_uvs() {
    let quarters = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 0, 255]];
    for (name, settings) in all_settings() {
        let mut shots = Vec::new();
        for set in ["uv", "uv_2"] {
            let mut bus = scene(vec![]);
            let id = painted_square(&mut bus, Material::default());
            let image = add_image(&mut bus, [2, 2], &quarters);
            let texture =
                NodeKind::ImageTexture { image: Some(image), color_space: ColorSpace::Srgb };
            let edits = [
                node(5, texture),
                node(6, NodeKind::TextureCoordinate),
                connect((6, set), (5, "uv")),
                connect((5, "color"), (1, "emissive")),
            ];
            assign(&mut bus, id, &edits);
            shots.push(shot(&bus, &format!("second-{set}-{name}"), settings));
        }
        for (x, y) in [(60, 30), (100, 30), (60, 70), (100, 70)] {
            let (a, b) = (pixel(&shots[0], x, y), pixel(&shots[1], 160 - x, 100 - y));
            let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
            assert!(off < 12, "{name} at {x} {y}: {a:?} {b:?}");
        }
        assert!(differing(&shots[0], &shots[1], 30) > 0.1, "{name}");

        let mut bus = scene(vec![]);
        let id = painted_square(&mut bus, Material::default());
        let edits = [node(5, NodeKind::VertexColor), connect((5, "color"), (1, "emissive"))];
        assign(&mut bus, id, &edits);
        let image = shot(&bus, &format!("nodes-{name}"), settings);
        let ([r, g, _], [r2, g2, _]) = (pixel(&image, 55, 50), pixel(&image, 105, 50));
        assert!(
            r > g.saturating_add(40) && g2 > r2.saturating_add(40),
            "{name}: {r} {g} {r2} {g2}"
        );
    }
}

/// A pane that shines in one colour, turned around the vertical axis.
fn pane(color: Vec3, opacity: f32, turn: f32) -> EntityDesc {
    let material = Material { opacity, surface: SurfaceMode::Blend, ..glowing(color) };
    let turned = Quat::from_rotation_y(turn) * Quat::from_rotation_x(FRAC_PI_2);
    EntityDesc::mesh(Primitive::Plane, material)
        .at(Transform::IDENTITY.with_rotation(turned).with_scale(Vec3::splat(2.0)))
}

#[test]
fn surfaces_that_cross_each_other_are_sorted_in_every_pixel() {
    let (red, green) = (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
    for (name, settings) in all_settings() {
        for swapped in [false, true] {
            let mut panes = vec![pane(red, 0.7, 0.6), pane(green, 0.7, -0.6)];
            if swapped {
                panes.reverse();
            }
            let image = shot(&scene(panes), &format!("cross-{swapped}-{name}"), settings);
            // Turned to the left, the right side of a pane comes nearer.
            let ([r, g, _], [r2, g2, _]) = (pixel(&image, 60, 50), pixel(&image, 100, 50));
            assert!(r > g.saturating_add(30), "{name}: {r} {g}");
            assert!(g2 > r2.saturating_add(30), "{name}: {r2} {g2}");
            assert!(g > 60 && r2 > 60, "both show: {name}: {g} {r2}");
        }
    }
}

/// One mesh of two squares that cross each other, so that no order of objects or triangles is
/// right.
#[test]
fn a_mesh_that_crosses_itself_is_sorted() {
    let squares = [0.6_f32, -0.6].map(|turn| {
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        corners.map(|(x, y)| Quat::from_rotation_y(turn) * Vec3::new(x, y, 0.0))
    });
    let mut doc = MeshDocument::from(&Shape::PLANE.build().unwrap());
    doc.positions = squares.as_flattened().iter().flat_map(|p| p.to_array()).collect();
    doc.face_verts = (0..8).collect();
    doc.face_sizes = vec![4, 4];
    doc.uvs = vec![0.0; 16];
    doc.colors = [[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]]
        .iter()
        .flat_map(|color| color.repeat(4))
        .collect();
    let mesh = BMesh::try_from(&doc).unwrap();
    for (name, settings) in all_settings() {
        let mut bus = scene(vec![]);
        let look = Material { opacity: 0.7, surface: SurfaceMode::Blend, ..Material::default() };
        let entity = EntityDesc {
            mesh: Some(MeshSource::Custom(mesh.clone().into())),
            material: Some(look),
            ..EntityDesc::empty("Cross")
        };
        let id = bus.dispatch(SRC, EngineCommand::spawn(entity)).unwrap().created[0];
        let edits = [
            node(5, NodeKind::VertexColor),
            connect((5, "color"), (1, "emissive")),
            GraphEdit::SetValue {
                input: SocketId::new(NodeId(1), "opacity"),
                value: SocketValue::Float(0.7),
            },
            GraphEdit::SetSurface { surface: SurfaceMode::Blend },
        ];
        assign(&mut bus, id, &edits);
        let image = shot(&bus, &format!("self-{name}"), settings);
        let ([r, g, _], [r2, g2, _]) = (pixel(&image, 60, 50), pixel(&image, 100, 50));
        assert!(r > g.saturating_add(15), "{name}: {r} {g}");
        assert!(g2 > r2.saturating_add(15), "{name}: {r2} {g2}");
    }
}

/// Many panes one behind the other, which sorting whole objects also gets right.
fn stack(count: usize, colors: [Vec3; 3]) -> CommandBus {
    let panes = (0..count).map(|i| {
        let mut pane = pane(colors[i % 3], 0.15, 0.0);
        pane.transform.translation.z = -1.5 + 0.15 * ((i * 7) % 20) as f32;
        pane
    });
    scene(panes.collect())
}

#[test]
fn many_layers_look_the_same_as_when_objects_are_sorted() {
    for (name, settings) in all_settings() {
        // Up to 32 fragments are sorted, of which each sample makes one.
        let is_msaa = settings.msaa == Msaa::X4 && !settings.taa;
        let count = if is_msaa { 8 } else { 20 };
        let colorful = stack(count, [Vec3::X, Vec3::Y, Vec3::Z]);
        let equal = stack(count, [Vec3::X; 3]);
        let take = |bus: &CommandBus, what: &str, layers| {
            let name = format!("stack-{what}-{name}");
            Shot { size: [160, 100], settings, layers, ..Shot::new(&name) }.take(bus)
        };
        let (by_object, by_pixel) =
            (take(&colorful, "objects", Some(0)), take(&colorful, "pixels", Some(32)));
        let share = differing(&by_object, &by_pixel, 4);
        assert!(share < 0.004, "{name}: {share}");
        // What has no room may be in the wrong place, but it is there.
        let (all, crowded) = (take(&equal, "all", Some(0)), take(&equal, "crowded", Some(1)));
        let share = differing(&all, &crowded, 4);
        assert!(share < 0.004, "{name}: {share}");
    }
}

#[test]
fn what_had_no_room_is_counted() {
    let bus = stack(20, [Vec3::X; 3]);
    let mut gpu = gpu();
    let Gpu { device, queue, renderer } = &mut *gpu;
    let settings = ViewSettings { taa: true, ..ViewSettings::default() };
    let mut counts = [0, 32, 1].map(|layers| {
        renderer.sort_layers(Some(layers));
        let mut target = renderer.create_target(device, [160, 100], settings);
        let mut stats = FrameStats::default();
        for _ in 0..8 {
            let input = FrameInput::game(bus.scene(), front_view());
            let mut encoder = device.create_command_encoder(&Default::default());
            stats = renderer.render(device, queue, &mut encoder, &mut target, &input);
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
        let memory = renderer.memory(&target).into_iter();
        let bytes =
            memory.filter(|m| m.name == "Transparent surfaces").map(|m| m.bytes).sum::<u64>();
        assert_eq!(bytes > 0, layers > 0);
        (stats.sorts_pixels, stats.pixels_left_unsorted)
    });
    renderer.sort_layers(None);
    counts[2].1 = counts[2].1.min(10_000);
    assert_eq!(counts, [(false, 0), (true, 0), (true, 10_000)]);
}

/// A dark room whose only light comes from a lamp, with one thing in it. Solid things and those
/// with an opacity of 1 should look the same.
fn hall(thing: Material) -> CommandBus {
    let wall = |color, position: [f32; 3], scale: [f32; 3]| {
        EntityDesc::mesh(Primitive::Cube, material(color))
            .at(Transform::from_translation(position.into()).with_scale(scale.into()))
    };
    let white = Vec3::splat(0.8);
    let lamp = Light { intensity: 12.0, ..Light::POINT };
    let mut entities = vec![
        wall(white, [0.0, -2.0, 0.0], [8.0, 0.2, 12.0]),
        wall(white, [0.0, 2.0, 0.0], [8.0, 0.2, 12.0]),
        wall(Vec3::new(0.9, 0.1, 0.1), [-3.0, 0.0, 0.0], [0.2, 4.0, 12.0]),
        wall(Vec3::new(0.1, 0.9, 0.1), [3.0, 0.0, 0.0], [0.2, 4.0, 12.0]),
        wall(white, [0.0, 0.0, -3.0], [8.0, 4.0, 0.2]),
        wall(white, [0.0, 0.0, 6.0], [8.0, 4.0, 0.2]),
        EntityDesc::light("Lamp", lamp).at(at(0.0, 1.2, -1.5)),
    ];
    entities.push(EntityDesc::mesh(Primitive::Cube, thing).at(at(0.0, -0.2, 0.0)));
    scene(entities)
}

#[test]
fn reflected_light_reaches_surfaces_that_light_passes_through() {
    let white = material(Vec3::splat(0.8));
    let clear = Material { surface: SurfaceMode::Blend, ..white };
    for tier in [RenderTier::Tier1, RenderTier::Tier2] {
        for gi in [GiMode::Ssgi, GiMode::Sdf, GiMode::Restir] {
            let settings = ViewSettings { tier, taa: true, gi, ..ViewSettings::default() };
            let name = format!("{}-{gi:?}", tier.name());
            let solid = shot(&hall(white), &format!("hall-solid-{name}"), settings);
            let blended = shot(&hall(clear), &format!("hall-clear-{name}"), settings);
            // The front of the box gets light from the walls only. Without that light, the much
            // brighter sky would show on it.
            for x in [66, 72, 80] {
                let [a, b] = [&solid, &blended].map(|image| pixel(image, x, 55));
                let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
                assert!(off < 18, "{name} at {x}: {a:?} {b:?}");
            }
            if settings.gi == GiMode::Sdf {
                let without = ViewSettings { gi: GiMode::Off, ..settings };
                let sky = shot(&hall(clear), &format!("hall-sky-{name}"), without);
                let [sky, light] = [&sky, &blended].map(|image| pixel(image, 72, 55)[1]);
                assert!(sky > light + 60, "{name}: {sky} {light}");
            }
        }
    }
}

#[test]
fn fog_lies_in_front_of_surfaces_that_light_passes_through() {
    let look = |surface| Material { surface, ..material(Vec3::new(0.9, 0.1, 0.1)) };
    let build = |surface| {
        let mut bus = room(Some(look(surface)));
        let fog = Fog { density: 0.25, ..Fog::default() };
        let environment = Environment { fog, ..*bus.scene().environment() };
        bus.dispatch(SRC, EngineCommand::SetEnvironment { environment }).unwrap();
        bus
    };
    let settings = ViewSettings {
        tier: RenderTier::Tier2,
        taa: true,
        gi: GiMode::Off,
        fog: true,
        ..ViewSettings::default()
    };
    let solid = shot(&build(SurfaceMode::Opaque), "fog-solid", settings);
    let blended = shot(&build(SurfaceMode::Blend), "fog-clear", settings);
    let without = ViewSettings { fog: false, ..settings };
    let clear_air = shot(&build(SurfaceMode::Blend), "fog-none", without);
    assert!(differing(&solid, &blended, 4) < 0.002);
    assert!(differing(&clear_air, &blended, 20) > 0.3);
}

/// Light from above on a floor, with a sheet in its way that does not show.
fn shaded_floor(lamp: Option<f32>, opacity: Option<f32>) -> CommandBus {
    let down = Quat::from_rotation_x(-FRAC_PI_2);
    let light = match lamp {
        Some(radius) => {
            let kind = LightKind::Spot { range: 12.0, angle_degrees: 60.0, blend: 0.1 };
            let light = Light { kind, intensity: 60.0, radius, ..Light::POINT };
            EntityDesc::light("Lamp", light).at(at(0.0, 6.0, 0.0).with_rotation(down))
        }
        None => EntityDesc::light("Sun", Light::SUN).at(Transform::IDENTITY.with_rotation(down)),
    };
    let floor = EntityDesc::mesh(Primitive::Plane, material(Vec3::splat(0.6)))
        .at(Transform::IDENTITY.with_scale(Vec3::splat(8.0)));
    let sheet = opacity.map(|opacity| {
        let look = Material { opacity, surface: SurfaceMode::Blend, ..Material::default() };
        EntityDesc::mesh(Primitive::Cube, look)
            .at(at(0.0, 3.0, 0.0).with_scale(Vec3::new(2.0, 0.1, 2.0)))
    });
    scene([light, floor].into_iter().chain(sheet).collect())
}

#[test]
fn shadows_are_as_dark_as_surfaces_are_opaque() {
    // From below the sheet, so that only the floor shows.
    let camera =
        CameraView::looking_at(Vec3::new(0.0, 1.6, 2.5), Vec3::new(0.0, 0.0, -0.1), 0.5, 0.1);
    for lamp in [None, Some(0.0), Some(0.3)] {
        for (name, settings) in all_settings() {
            let settings = ViewSettings { gi: GiMode::Off, ..settings };
            let take = |opacity| {
                let name = format!("shade-{lamp:?}-{opacity:?}-{name}");
                let bus = shaded_floor(lamp, opacity);
                Shot { size: [160, 100], settings, camera, ..Shot::new(&name) }.take(&bus)
            };
            // Of the middle of the shadow: the average light, and how far pixels are from it.
            let light = |image: &Image| {
                let all: Vec<f32> = (44..56)
                    .flat_map(|y| (70..90).map(move |x| (x, y)))
                    .map(|(x, y)| (f32::from(pixel(image, x, y)[1]) / 255.0).powf(2.2))
                    .collect();
                let mean = all.iter().sum::<f32>() / all.len() as f32;
                let most = all.iter().map(|l| (l - mean).abs()).fold(0.0, f32::max);
                (mean, most / mean)
            };
            let [none, clear, third, two_thirds, full] =
                [None, Some(0.0), Some(1.0 / 3.0), Some(2.0 / 3.0), Some(1.0)]
                    .map(|opacity| light(&take(opacity)));
            let name = format!("{lamp:?} {name}");
            assert!((none.0 - clear.0).abs() < 0.002, "{name}: {none:?} {clear:?}");
            for (brighter, darker) in [(clear, third), (third, two_thirds), (two_thirds, full)] {
                assert!(brighter.0 > darker.0 + 0.08, "{name}: {brighter:?} {darker:?}");
            }
            // Soft shadows are grainy until frames smooth them out.
            let limit = match (lamp, settings.taa) {
                (Some(0.3), true) => 0.12,
                (Some(0.3), false) => 0.35,
                _ => 0.03,
            };
            for (_, off) in [third, two_thirds, full] {
                assert!(off < limit, "{name}: {off} is uneven");
            }
        }
    }
}

#[test]
fn shadows_of_lamps_follow_the_opacity() {
    let mut bus = shaded_floor(Some(0.0), Some(0.5));
    let sheet = bus.scene().roots().last().copied().unwrap();
    let mut gpu = gpu();
    let Gpu { device, queue, renderer } = &mut *gpu;
    let mut target = renderer.create_target(device, [64, 64], ViewSettings::default());
    let mut drawn = |bus: &CommandBus| {
        let input = FrameInput::game(bus.scene(), front_view());
        let mut encoder = device.create_command_encoder(&Default::default());
        let stats = renderer.render(device, queue, &mut encoder, &mut target, &input);
        queue.submit([encoder.finish()]);
        stats.shadow_tiles_drawn
    };
    assert!(drawn(&bus) > 0);
    assert_eq!(drawn(&bus), 0, "nothing changed");
    let look = Material { opacity: 0.9, surface: SurfaceMode::Blend, ..Material::default() };
    bus.dispatch(SRC, EngineCommand::SetMaterial { id: sheet, material: Some(look) }).unwrap();
    assert!(drawn(&bus) > 0);
    assert_eq!(drawn(&bus), 0);
}

/// A sheet of smooth glass that stands upright, with something bright in front of it at one side.
/// Half a turn to the left, the camera would see the bright thing itself.
fn shop_window(pane: Primitive, place: Transform, roughness: f32) -> CommandBus {
    let floor = EntityDesc::mesh(Primitive::Plane, material(Vec3::splat(0.05)))
        .at(at(0.0, -1.0, 0.0).with_scale(Vec3::splat(12.0)));
    let red = Material { emissive: Vec3::new(6.0, 0.0, 0.0), ..material(Vec3::ZERO) };
    let post = EntityDesc::mesh(Primitive::Cube, red)
        .at(at(0.6, 0.0, 0.8).with_scale(Vec3::new(0.3, 2.0, 0.3)));
    let surface = SurfaceMode::Blend;
    let look = Material { surface, roughness, metallic: 1.0, ..material(Vec3::splat(0.9)) };
    let sheet = EntityDesc::mesh(pane, look).at(place);
    let mut bus = scene(vec![floor, post, sheet]);
    let environment = Environment { ambient: 0.3, ..*bus.scene().environment() };
    bus.dispatch(SRC, EngineCommand::SetEnvironment { environment }).unwrap();
    bus
}

#[test]
fn smooth_glass_reflects_what_the_image_shows() {
    let camera =
        CameraView::looking_at(Vec3::new(-1.6, 0.3, 3.0), Vec3::new(0.0, 0.0, 0.0), 0.9, 0.1);
    let take = |roughness, tier, gi, taa| {
        let settings = ViewSettings { tier, gi, taa, ..ViewSettings::default() };
        let name = format!("window-{roughness}-{}-{gi:?}-{taa}", tier.name());
        let shot = Shot { size: [320, 200], settings, camera, ..Shot::new(&name) };
        let sheet = at(-0.6, 0.0, 0.0).with_scale(Vec3::new(2.0, 2.0, 0.05));
        shot.take(&shop_window(Primitive::Cube, sheet, roughness))
    };
    let mut counts = Vec::new();
    // Very bright red, as it looks in an image. The light that it throws on things is darker.
    let is_post = |[r, g, b, _]: [u8; 4]| g > 130 && r.saturating_sub(b) > 100;
    // The left side of the post as the front of the sheet mirrors it. The image does not show the
    // back of the post, which would be beside it.
    let mirrored = camera.view_proj(1.6).project_point3(Vec3::new(0.45, 0.0, 0.05 - 0.8));
    let [x, y] = [(0.5 + 0.5 * mirrored.x) * 320.0, (0.5 - 0.5 * mirrored.y) * 200.0];
    // Where the glass is, left of the post.
    let red = |image: &Image| {
        let mut count = 0;
        for y in 0..image.height {
            for x in 0..image.width / 2 + 10 {
                count += usize::from(is_post(image.pixel(x, y)));
            }
        }
        count
    };
    for (tier, gi) in [
        (RenderTier::Tier1, GiMode::Ssgi),
        (RenderTier::Tier1, GiMode::Sdf),
        (RenderTier::Tier2, GiMode::Restir),
    ] {
        for taa in [false, true] {
            let image = take(0.05, tier, gi, taa);
            assert!(is_post(image.pixel(x as u32, y as u32)), "{} {gi:?} {taa}", tier.name());
            let count = red(&image);
            println!("{} {gi:?} {taa}: {count}", tier.name());
            assert!(count > 300, "{} {gi:?} {taa}: {count}", tier.name());
        }
        assert_eq!(red(&take(0.6, tier, gi, true)), 0, "rough glass is no mirror");
    }
    // A pane without thickness is a mirror on both sides. So are mirrored sheets, and glass all
    // around the camera, although it only sees the inside of that.
    let pane = |turn| {
        at(-0.6, 0.0, 0.025)
            .with_scale(Vec3::new(2.0, 1.0, 2.0))
            .with_rotation(Quat::from_rotation_x(turn))
    };
    for (name, mesh, place) in [
        ("front", Primitive::Plane, pane(FRAC_PI_2)),
        ("back", Primitive::Plane, pane(-FRAC_PI_2)),
        ("mirrored", Primitive::Cube, at(-0.6, 0.0, 0.0).with_scale(Vec3::new(-2.0, 2.0, 0.05))),
        ("around", Primitive::Cube, at(0.0, 0.0, 4.025).with_scale(Vec3::splat(8.0))),
    ] {
        let settings = ViewSettings { tier: RenderTier::Tier2, ..ViewSettings::default() };
        let shot_name = format!("window-{name}");
        let shot = Shot { size: [320, 200], settings, camera, ..Shot::new(&shot_name) };
        let count = red(&shot.take(&shop_window(mesh, place, 0.05)));
        println!("{name}: {count}");
        counts.push((name, count));
    }
    assert!(counts.iter().all(|(_, count)| *count > 300), "{counts:?}");
    // Without reflected light, only the sky shows, as on solid surfaces.
    assert_eq!(red(&take(0.05, RenderTier::Tier2, GiMode::Off, true)), 0);
    assert_eq!(red(&take(0.05, RenderTier::Tier0, GiMode::Auto, true)), 0);
}
