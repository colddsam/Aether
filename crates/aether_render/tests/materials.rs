//! Compiles and draws material graphs offscreen.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use aether_core::asset::{BlockFormat, Texture};
use aether_core::dcc::material_graph::*;
use aether_core::dcc::{ImageFile, Shape};
use aether_core::glam::Vec3;
use aether_core::*;
use aether_render::*;
use common::*;

const SRC: CommandSource = CommandSource::Editor;
const SURFACE: u32 = 1;

fn socket(node: u32, name: &str) -> SocketId {
    SocketId::new(NodeId(node), name)
}
fn connect(from: (u32, &str), to: (u32, &str)) -> GraphEdit {
    GraphEdit::Connect { from: socket(from.0, from.1), to: socket(to.0, to.1) }
}
fn node(id: u32, kind: NodeKind) -> GraphEdit {
    GraphEdit::AddNode { id: Some(NodeId(id)), node: Node::new(kind) }
}
fn set(id: u32, input: &str, value: SocketValue) -> GraphEdit {
    GraphEdit::SetValue { input: socket(id, input), value }
}

struct Studio {
    bus: CommandBus,
    graph: GraphId,
    image: dcc::ImageId,
}

/// A sun and an editable sphere with a plain material graph.
fn studio() -> Studio {
    let mut bus = scene(vec![sun()]);
    // Red, green / blue, white, from the top left.
    let pixels =
        [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 128u8]].concat();
    let file = ImageFile::from_rgba([2, 2], pixels).unwrap();
    let mut send = |command| bus.dispatch(SRC, command).unwrap();
    let image = send(EngineCommand::AddImage { id: None, name: "test".into(), file }).images[0];
    let name = "graph".to_owned();
    let graph =
        send(EngineCommand::CreateGraph { id: None, name, graph: Default::default() }).graphs[0];
    let shape = Shape::UvSphere { radius: 0.5, segments: 32, rings: 16 };
    let mesh = CreateMesh {
        id: None,
        parent: None,
        name: None,
        shape,
        transform: Transform::IDENTITY,
        material: Material::default(),
    };
    let id = send(EngineCommand::CreateMesh(mesh)).created[0];
    send(EngineCommand::AssignGraph { id, graph: Some(graph) });
    Studio { bus, graph, image }
}

impl Studio {
    fn edit(&mut self, edits: Vec<GraphEdit>) {
        self.bus.dispatch(SRC, EngineCommand::EditGraph { id: self.graph, edits }).unwrap();
    }
    fn shot(&self, name: &str) -> Image {
        self.shot_with(name, ViewSettings::default())
    }
    fn shot_with(&self, name: &str, settings: ViewSettings) -> Image {
        // The sphere fills most of the view.
        let camera = CameraView::looking_at(Vec3::new(0.0, 0.0, 1.4), Vec3::ZERO, 0.9, 0.1);
        let shot = Shot { size: [160, 100], camera, settings, ..Shot::new(name) };
        let (image, error) = shot.take_and(&self.bus, None, |r| graph_error(r, self.graph));
        assert_eq!(error, None);
        image
    }
}

fn graph_error(renderer: &Renderer, graph: GraphId) -> Option<String> {
    renderer.graph_error(graph).map(|error| error.to_string())
}

fn is_magenta([r, g, b, _]: [u8; 4]) -> bool {
    r > 150 && b > 150 && g < 100
}

/// Pixels on the sphere that differ visibly between two images.
fn difference(a: &Image, b: &Image) -> usize {
    let (a, b) = (a.rgba.as_chunks::<4>().0, b.rgba.as_chunks::<4>().0);
    a.iter().zip(b).filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 6)).count()
}

#[test]
fn a_plain_graph_looks_like_the_plain_material() {
    let mut studio = studio();
    let graph = studio.shot("graph_plain");
    let id = studio.bus.scene().graph_users(studio.graph)[0];
    let material = Some(Material {
        base_color: Vec3::splat(0.8),
        metallic: 0.0,
        roughness: 0.5,
        ..Material::default()
    });
    studio.bus.dispatch(SRC, EngineCommand::SetMaterial { id, material }).unwrap();
    studio.bus.dispatch(SRC, EngineCommand::AssignGraph { id, graph: None }).unwrap();
    let plain = studio.shot("material_plain");
    assert_eq!(difference(&graph, &plain), 0);
}

/// Every node type with every setting, and every one of its outputs, must compile and be seen.
#[test]
fn every_node_renders() {
    let mut kinds: Vec<(&'static str, NodeKind)> = NodeKind::all()
        .into_iter()
        .filter(|k| *k != NodeKind::PrincipledBsdf)
        .map(|k| (k.name(), k))
        .collect();
    kinds.push(("Simplex", NodeKind::Noise3d { basis: NoiseBasis::Simplex }));
    kinds.extend(MixMode::ALL.map(|mode| (mode.name(), NodeKind::Mix { mode })));
    kinds.extend(
        MathOperation::ALL.map(|operation| (operation.name(), NodeKind::Math { operation })),
    );
    for interpolation in [RampInterpolation::Smooth, RampInterpolation::Constant] {
        let stops = vec![
            RampStop { position: 0.2, color: [1.0, 0.1, 0.0] },
            RampStop { position: 0.5, color: [0.0, 0.8, 0.1] },
            RampStop { position: 0.5, color: [0.1, 0.0, 0.9] },
        ];
        kinds.push(("Ramp", NodeKind::ColorRamp { stops, interpolation }));
    }
    let plain = studio().shot("node_none");
    let mut different = Vec::new();
    for (name, kind) in kinds {
        let mut studio = studio();
        let kind = match kind {
            NodeKind::ImageTexture { color_space, .. } => {
                NodeKind::ImageTexture { image: Some(studio.image), color_space }
            }
            other => other,
        };
        for output in kind.outputs() {
            let mut edits = vec![node(20, kind.clone()), node(21, NodeKind::Voronoi)];
            // Feed the node something that varies over the surface.
            for input in kind.inputs().iter().filter(|i| i.connectable) {
                match (input.ty, input.default) {
                    (ValueType::Float, _) if input.name != "ior" => {
                        edits.push(connect((21, "distance"), (20, input.name)));
                    }
                    (ValueType::Vec3, InputDefault::Constant(_)) => {
                        edits.push(connect((21, "color"), (20, input.name)));
                    }
                    _ => {}
                }
            }
            if kind == NodeKind::Color {
                edits.push(set(20, "color", SocketValue::Vec3([0.1, 0.5, 0.9])));
            }
            // Directions replace the normal, everything else the colour.
            let target = match (name, output.ty) {
                (_, ValueType::Vec3) if output.name == "normal" && name != "Texture coordinate" => {
                    "normal"
                }
                (_, ValueType::Vec2) => {
                    // Two components have no colour: sample an image with them.
                    let image = Some(studio.image);
                    let color_space = ColorSpace::Srgb;
                    edits.push(node(22, NodeKind::ImageTexture { image, color_space }));
                    edits.push(connect((20, output.name), (22, "uv")));
                    edits.push(connect((22, "color"), (SURFACE, "base_color")));
                    ""
                }
                _ => "base_color",
            };
            if !target.is_empty() {
                edits.push(connect((20, output.name), (SURFACE, target)));
            }
            studio.edit(edits);
            let label = format!("node_{name}_{}", output.name).replace(' ', "_");
            let image = studio.shot(&label);
            let changed = difference(&plain, &image);
            assert!(changed > 100, "{name}, {}: only {changed} pixels changed", output.name);
            // The visibility buffer computes everything in another way, with the same result.
            let [a, b] = [RenderTier::Tier0, RenderTier::Tier1].map(|tier| {
                let settings = ViewSettings {
                    tier,
                    msaa: Msaa::Off,
                    gi: GiMode::Off,
                    ..ViewSettings::default()
                };
                studio.shot_with(&format!("{label}_{tier:?}"), settings)
            });
            let share = differing(&a, &b, 24);
            if share > 0.03 {
                different.push(format!("{name}, {}: {share}", output.name));
            }
            studio.bus.dispatch(SRC, EngineCommand::Undo).unwrap();
        }
    }
    assert!(different.is_empty(), "tiers differ: {different:#?}");
}

#[test]
fn sliders_do_not_recompile_shaders() {
    let mut studio = studio();
    // Its own renderer, so that other tests do not disturb the count.
    let mut renderer = {
        let gpu = gpu();
        Renderer::new(&gpu.device, &gpu.queue).unwrap()
    };
    let mut shot = |studio: &Studio| {
        let gpu = gpu();
        let input = FrameInput {
            scene: studio.bus.scene(),
            camera: front_view(),
            selected: None,
            show_grid: false,
            sculpted: None,
            overlay: None,
        };
        let size = [160, 100];
        let image =
            capture(&mut renderer, &gpu.device, &gpu.queue, size, ViewSettings::default(), &input)
                .unwrap();
        (image, renderer.compiled_shaders())
    };
    assert_eq!(shot(&studio).1, 1);
    studio.edit(vec![
        node(2, NodeKind::Noise3d { basis: NoiseBasis::Perlin }),
        connect((2, "value"), (SURFACE, "base_color")),
    ]);
    let (first, compiled) = shot(&studio);
    assert_eq!(compiled, 2);
    studio.edit(vec![set(2, "scale", SocketValue::Float(12.0))]);
    let (second, compiled) = shot(&studio);
    assert_eq!(compiled, 2, "a value only updates a buffer");
    assert!(difference(&first, &second) > 200);
    // Earlier graphs are still cached, so undo compiles nothing either.
    studio.bus.dispatch(SRC, EngineCommand::Undo).unwrap();
    let (undone, _) = shot(&studio);
    assert_eq!(difference(&first, &undone), 0);
    studio.bus.dispatch(SRC, EngineCommand::Undo).unwrap();
    assert_eq!(shot(&studio).1, 2);
}

#[test]
fn images_show_the_right_way_up() {
    let mut bus = scene(vec![sun()]);
    let mut send = |command| bus.dispatch(SRC, command).unwrap();
    // The front of a cube uses the third quarter of the image from the top: make its upper
    // half red and everything else blue.
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255u8]);
    let rows = (0..64).flat_map(|i| if i / 8 == 4 { red } else { blue }).collect();
    let file = ImageFile::from_rgba([8, 8], rows).unwrap();
    let image = send(EngineCommand::AddImage { id: None, name: "stripes".into(), file }).images[0];
    let mut graph = MaterialGraph::default();
    let kind = NodeKind::ImageTexture { image: Some(image), color_space: ColorSpace::Srgb };
    graph.apply(&node(2, kind)).unwrap();
    graph.apply(&connect((2, "color"), (SURFACE, "emissive"))).unwrap();
    graph.apply(&set(SURFACE, "base_color", SocketValue::Vec3([0.0; 3]))).unwrap();
    let graph = graph.into();
    let graph = send(EngineCommand::CreateGraph { id: None, name: "g".into(), graph }).graphs[0];
    let cube = EntityDesc {
        material_graph: Some(graph),
        ..EntityDesc::mesh(Primitive::Cube, Material::default())
    };
    send(EngineCommand::spawn(cube));
    let shot = Shot::new("image_on_cube").take(&bus);
    let [[r, _, b, _], [r2, _, b2, _]] = [85, 115].map(|y| shot.pixel(160, y).map(i32::from));
    assert!(r > b + 50 && b2 > r2 + 50, "red above blue: {r} {b}, {r2} {b2}");
}

#[test]
fn unusable_graphs_show_the_error_shader_and_recover() {
    let mut studio = studio();
    studio.edit(vec![GraphEdit::RemoveNode { id: NodeId(SURFACE) }]);
    let shot = Shot { size: [160, 100], ..Shot::new("graph_error") };
    let (shot, error) = shot.take_and(&studio.bus, None, |r| graph_error(r, studio.graph));
    assert!(is_magenta(shot.pixel(80, 50)), "{:?}", shot.pixel(80, 50));
    assert!(error.unwrap().contains("Principled"));
    studio.bus.dispatch(SRC, EngineCommand::Undo).unwrap();
    assert!(!is_magenta(studio.shot("graph_recovered").pixel(80, 50)));
}

/// Exported games have compressed textures. The device for Tier 0 is as plain as WebGPU allows, so
/// it gets their pixels; the other one takes the blocks as they are, if the computer has them.
#[test]
fn compressed_images_look_like_the_original() {
    let size = [64, 64];
    let pixels: Vec<u8> = (0..size[0] * size[1])
        .flat_map(|i| {
            let (x, y) = ((i % 64) as f32, (i / 64) as f32);
            let wave = |v: f32| (127.0 + 120.0 * v.sin()) as u8;
            [wave(x * 0.2), wave(y * 0.1), wave((x + y) * 0.1), 255]
        })
        .collect();
    for (color_space, is_srgb) in [(ColorSpace::Srgb, true), (ColorSpace::Linear, false)] {
        let compress = |format| {
            let texture = Texture::compress(size, pixels.clone(), is_srgb, format).unwrap();
            ImageFile::cooked(texture.to_ktx2()).unwrap()
        };
        let files = [
            ("png", ImageFile::from_rgba(size, pixels.clone()).unwrap()),
            ("bc7", compress(BlockFormat::Bc7)),
            ("astc", compress(BlockFormat::Astc)),
        ];
        for tier in [RenderTier::Tier0, RenderTier::Tier1] {
            let shots = files.each_ref().map(|(name, file)| {
                let mut studio = studio();
                let add =
                    EngineCommand::AddImage { id: None, name: "wave".into(), file: file.clone() };
                let image = Some(studio.bus.dispatch(SRC, add).unwrap().images[0]);
                studio.edit(vec![
                    node(20, NodeKind::ImageTexture { image, color_space }),
                    connect((20, "color"), (SURFACE, "base_color")),
                ]);
                let settings = ViewSettings { tier, gi: GiMode::Off, ..ViewSettings::default() };
                let label = format!("compressed_{name}_{color_space:?}_{tier:?}");
                let shot = studio.shot_with(&label, settings);
                // Other tests share the renderer, and it forgets images that the last scene did
                // not have. So this scene is drawn once more before anybody else gets a turn.
                let mut gpu = if tier == RenderTier::Tier0 { gpu() } else { full_gpu() };
                let Gpu { device, queue, renderer } = &mut *gpu;
                let input = FrameInput {
                    scene: studio.bus.scene(),
                    camera: front_view(),
                    selected: None,
                    show_grid: false,
                    sculpted: None,
                    overlay: None,
                };
                capture(renderer, device, queue, [16, 16], settings, &input).unwrap();
                let memory = renderer.memory(&renderer.create_target(device, [16, 16], settings));
                let images = memory.iter().find(|m| m.name == "Material images").unwrap();
                (shot, images.bytes, device.features())
            });
            let [(png, plain, features), (bc7, small, _), (astc, small_astc, _)] = &shots;
            for (name, image) in [("BC7", bc7), ("ASTC", astc)] {
                let share = differing(png, image, 16);
                assert!(share < 0.01, "{name} at {tier:?}: {share} of the pixels differ");
            }
            for (bytes, feature) in [
                (small, wgpu::Features::TEXTURE_COMPRESSION_BC),
                (small_astc, wgpu::Features::TEXTURE_COMPRESSION_ASTC),
            ] {
                let is_native = features.contains(feature);
                println!("{feature:?} on the device: {is_native}");
                assert_eq!(*bytes, if is_native { plain / 4 } else { *plain });
            }
        }
    }
}
