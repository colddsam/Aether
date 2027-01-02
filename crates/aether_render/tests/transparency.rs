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
        // Surfaces that light passes through neither reflect light onto others nor get any.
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
