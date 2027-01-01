//! Scenes are prepared for games without changing how they play.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::channel;

use aether_audio::Audio;
use aether_build::cook::{CookError, Cooked, cook};
use aether_core::asset::material_graph::{Node, NodeKind};
use aether_core::asset::{GraphEdit, ImageFile, ImageId, MaterialGraph, NodeId, Pak};

use aether_core::dcc::Shape as MeshShape;
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_game::{Game, autoplay, package};

/// Removed again when the test ends.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("aether-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn coin_hunt() -> SceneDocument {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/coin_hunt.aether");
    SceneDocument::from_json(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// One of everything that a scene can hold.
fn rich_scene() -> SceneDocument {
    let mut scene = coin_hunt();
    let image = ImageFile::from_rgba([2, 1], vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
    scene.images.push(ImageRecord { id: ImageId(101), name: "Paint".into(), file: image });
    let kind = NodeKind::ImageTexture {
        image: Some(ImageId(101)),
        color_space: aether_core::asset::material_graph::ColorSpace::Srgb,
    };
    let mut graph = MaterialGraph::default();
    graph.apply(&GraphEdit::AddNode { id: None, node: Node::new(kind) }).unwrap();
    let id = GraphId(102);
    scene.material_graphs.push(GraphRecord {
        id,
        name: "Painted".into(),
        graph: Arc::new(graph),
        compiled: None,
    });
    let samples = [0u8, 0, 0, 64, 0, 0, 0, 192];
    let mut wav = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend_from_slice(&8000u32.to_le_bytes());
    wav.extend_from_slice(&16000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data\x08\0\0\0");
    wav.extend_from_slice(&samples);
    let file = SoundFile::new(wav).unwrap();
    scene.sounds.push(SoundRecord { id: SoundId(103), name: "Click".into(), file });
    let splat = Splat::new(Vec3::Y, Vec3::splat(0.1), Quat::IDENTITY, [255; 4]);
    let cloud = SplatCloud::new(vec![splat; 3]).unwrap();
    scene.splats.push(SplatRecord { id: SplatId(104), name: "Dust".into(), cloud });

    let first = scene.entities.iter().map(|r| r.id.0).max().unwrap() + 1;
    let roots = scene.entities.iter().filter(|r| r.parent.is_none()).count();
    let mut added = 0;
    let mut add = |entity: EntityDesc| {
        let (id, index) = (EntityId(first + added as u64), roots + added);
        scene.entities.push(EntityRecord { id, parent: None, index, entity });
        added += 1;
    };
    let ico = MeshShape::IcoSphere { radius: 0.4, subdivisions: 2 }.build().unwrap();
    for x in [0.0, 1.0] {
        let mut ball = EntityDesc::custom_mesh("Ball", ico.clone(), Material::default())
            .with_body(Body::default());
        ball.transform.translation = Vec3::new(x, 6.0, 0.2 * x);
        ball.material_graph = Some(id);
        add(ball);
    }
    let mut jelly = EntityDesc::mesh(Primitive::Cube, Material::default());
    jelly.name = "Jelly".into();
    jelly.transform.translation = Vec3::new(-2.0, 4.0, 0.0);
    jelly.soft_body = Some(SoftBody::default());
    add(jelly);
    scene
}

fn cook_in(folder: &Folder, scene: SceneDocument) -> Result<Cooked, CookError> {
    cook(scene, "Test", &folder.0, &channel().0, &AtomicBool::new(false))
}

fn game_of(pak: Vec<u8>) -> SceneDocument {
    let pak = Pak::open(pak).unwrap();
    let manifest = package::manifest(&pak).unwrap();
    assert_eq!(manifest.title, "Test");
    package::use_primitives(&pak).unwrap();
    package::scene(&pak, &manifest.start_scene).unwrap()
}

/// Where everything is after some seconds of play, and what was logged.
fn play(scene: SceneDocument) -> (Vec<(EntityId, Transform)>, Vec<String>) {
    let mut bus = CommandBus::default();
    bus.dispatch(CommandSource::System, EngineCommand::LoadScene { scene }).unwrap();
    let ids: Vec<_> = bus.document().entities.iter().map(|r| r.id).collect();
    let before = bus.log().back().map_or(0, |e| e.sequence + 1);
    let (audio, _mixer) = Audio::offline(48_000);
    let mut game = Game::default();
    game.audio = audio;
    for tick in 0..480 {
        game.input(|input| autoplay::keys(tick).for_each(|(key, down)| input.set(key, down)));
        game.step(&mut bus, 1);
    }
    assert_eq!(game.ticks(), 480);
    let places = ids.iter().filter_map(|&id| Some((id, bus.scene().transform(id)?))).collect();
    let log = bus.log().iter().filter(|e| e.sequence >= before);
    let log = log.map(|e| format!("{} {}", e.is_error, e.message)).collect();
    (places, log)
}

#[test]
fn a_cooked_game_plays_like_its_scene() {
    let folder = Folder::new("cook-play");
    let scene = rich_scene();
    let cooked = cook_in(&folder, scene.clone()).unwrap();
    let game = game_of(cooked.pak);
    assert_eq!((game.images.len(), game.sounds.len(), game.splats.len()), (1, 1, 1));
    assert_eq!(game.images[0].file.data(), scene.images[0].file.data());
    assert_eq!(game.splats[0].cloud, scene.splats[0].cloud);
    assert_eq!(game.scripts, scene.scripts);
    assert!(game.material_graphs[0].compiled.is_some());
    let baked = |name| {
        let entity = game.entities.iter().find(|r| r.entity.name == name).unwrap();
        entity.entity.mesh.as_ref().unwrap().baked().unwrap().clone()
    };
    assert!(!baked("Ball").meshlets.is_empty());
    assert!(baked("Ball").hulls(pieces_of_balls()).is_some());
    assert!(baked("Jelly").triangles.positions.len() > 100, "soft bodies need many points");

    let (expected, mut expected_log) = play(scene);
    // Games have the finer meshes of soft bodies from the start.
    expected_log.retain(|line| !line.starts_with("false Change mesh of"));
    let (places, log) = play(game);
    assert_eq!(log, expected_log);
    assert!(!log.iter().any(|line| line.starts_with("true")), "{log:#?}");
    assert_eq!(places, expected);
}

fn pieces_of_balls() -> u32 {
    aether_physics::pieces_of_collider(&Body::default(), None).unwrap()
}

#[test]
fn the_same_scene_gives_the_same_file() {
    let (a, b) = (Folder::new("cook-same-a"), Folder::new("cook-same-b"));
    let first = cook_in(&a, rich_scene()).unwrap();
    assert!(first.reused.is_empty(), "{:?}", first.reused);
    let second = cook_in(&b, rich_scene()).unwrap();
    assert!(first.pak == second.pak, "without a cache");
    let third = cook_in(&a, rich_scene()).unwrap();
    assert!(first.pak == third.pak, "with a cache");
    assert!(third.made.is_empty(), "{:?}", third.made);
}

#[test]
fn only_changed_assets_are_cooked_again() {
    let folder = Folder::new("cook-again");
    cook_in(&folder, rich_scene()).unwrap();

    let mut moved = rich_scene();
    moved.entities.last_mut().unwrap().entity.transform.translation.y += 1.0;
    assert!(cook_in(&folder, moved).unwrap().made.is_empty(), "meshes do not depend on places");

    let mut changed = rich_scene();
    let ball = changed.entities.iter_mut().find(|r| r.entity.name == "Ball").unwrap();
    let mesh = MeshShape::IcoSphere { radius: 0.5, subdivisions: 1 }.build().unwrap();
    ball.entity.mesh = Some(mesh.into());
    assert_eq!(cook_in(&folder, changed).unwrap().made, ["Mesh of Ball"]);

    let mut painted = rich_scene();
    let graph = Arc::make_mut(&mut painted.material_graphs[0].graph);
    graph.apply(&GraphEdit::MoveNode { id: NodeId(1), position: [1.0, 2.0] }).unwrap();
    assert_eq!(cook_in(&folder, painted).unwrap().made, ["Material Painted"]);
}

#[test]
fn damaged_files_of_the_cache_are_made_again() {
    let folder = Folder::new("cook-repair");
    let first = cook_in(&folder, rich_scene()).unwrap();
    let files: Vec<_> =
        std::fs::read_dir(&folder.0).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(files.len(), first.made.len());
    for file in files {
        let whole = std::fs::read(&file).unwrap();
        let mut damaged = whole.clone();
        *damaged.last_mut().unwrap() ^= 1;
        // The second one is what a full disk or a crash leaves behind.
        for data in [&damaged[..], &whole[..whole.len() / 2], &[]] {
            std::fs::write(&file, data).unwrap();
            let again = cook_in(&folder, rich_scene()).unwrap();
            assert_eq!(again.made.len(), 1, "{:?}", again.made);
            assert!(again.pak == first.pak);
            assert!(std::fs::read(&file).unwrap() == whole);
        }
    }
}

#[test]
fn damaged_games_and_broken_scripts_are_refused() {
    let folder = Folder::new("cook-damaged");
    let pak = cook_in(&folder, rich_scene()).unwrap().pak;
    let read = |bytes: Vec<u8>| -> Result<SceneDocument, String> {
        let pak = Pak::open(bytes).map_err(|e| e.to_string())?;
        let manifest = package::manifest(&pak).map_err(|e| e.to_string())?;
        for entry in pak.entries() {
            pak.get(&entry.name).map_err(|e| e.to_string())?;
        }
        package::scene(&pak, &manifest.start_scene).map_err(|e| e.to_string())
    };
    read(pak.clone()).unwrap();
    for entry in Pak::open(pak.clone()).unwrap().entries() {
        let mut bytes = pak.clone();
        bytes[entry.offset as usize] ^= 1;
        assert!(read(bytes).is_err(), "{}", entry.name);
    }
    assert!(read(pak[..pak.len() / 2].to_vec()).is_err());

    let mut scene = rich_scene();
    scene.scripts[0].source = ScriptSource::code("fn on_tick( {");
    let error = cook_in(&folder, scene).unwrap_err().to_string();
    assert!(error.contains("Script"), "{error}");
    let stopped = cook(rich_scene(), "", &folder.0, &channel().0, &AtomicBool::new(true));
    assert!(matches!(stopped, Err(CookError::Cancelled)));
}

/// Images of materials become textures of the platform. Others, and those that would suffer, stay.
#[test]
fn images_are_compressed_for_the_platform() {
    use aether_build::cook::cook_for;
    use aether_core::asset::BlockFormat;

    let folder = Folder::new("cook-images");
    let mut scene = rich_scene();
    let image = |size: [u32; 2], color: &dyn Fn(u32) -> [u8; 4]| {
        ImageFile::from_rgba(size, (0..size[0] * size[1]).flat_map(color).collect()).unwrap()
    };
    let soft = image([64, 32], &|i| [(i % 64 * 4) as u8, (i / 64 * 8) as u8, 90, 255]);
    let noise = |i: u32| i.wrapping_mul(2_654_435_761).rotate_left(i % 31).to_be_bytes();
    let odd = |i: u32| [(i % 61 * 4) as u8, 200, (i / 61 * 8) as u8, 255];
    let files = [soft.clone(), image([64, 32], &noise), soft, image([61, 30], &odd)];
    for (id, file) in (110..).zip(files) {
        scene.images.push(ImageRecord { id: ImageId(id), name: format!("Image {id}"), file });
    }
    let mut graph = MaterialGraph::default();
    for id in [110, 111, 113, 101] {
        let color_space = aether_core::asset::material_graph::ColorSpace::Srgb;
        let kind = NodeKind::ImageTexture { image: Some(ImageId(id)), color_space };
        let node = NodeId(id as u32);
        graph.apply(&GraphEdit::AddNode { id: Some(node), node: Node::new(kind) }).unwrap();
    }
    let inputs = [
        (110, "color", "base_color"),
        (111, "color", "emissive"),
        (113, "alpha", "metallic"),
        (101, "alpha", "roughness"),
    ];
    for (id, output, input) in inputs {
        let from = aether_core::asset::material_graph::SocketId::new(NodeId(id), output);
        let to = aether_core::asset::material_graph::SocketId::new(NodeId(1), input);
        graph.apply(&GraphEdit::Connect { from, to }).unwrap();
    }
    let record = GraphRecord {
        id: GraphId(120),
        name: "Two".into(),
        graph: Arc::new(graph),
        compiled: None,
    };
    scene.material_graphs.push(record);

    let cook = |textures, scene: &SceneDocument| {
        let cancel = AtomicBool::new(false);
        let (messages, heard) = channel();
        let cooked = cook_for(textures, scene.clone(), "Test", &folder.0, &messages, &cancel);
        let cooked = cooked.unwrap();
        let read = package::scene(&Pak::open(cooked.pak.clone()).unwrap(), "scenes/start");
        (cooked, read.unwrap(), heard.try_iter().collect::<Vec<_>>())
    };
    for format in [BlockFormat::Bc7, BlockFormat::Astc] {
        let (cooked, read, heard) = cook(Some(format), &scene);
        assert!(cooked.made.contains(&"Image Image 110".to_owned()), "{:?}", cooked.made);
        let file = |id| &read.images.iter().find(|i| i.id == ImageId(id)).unwrap().file;
        let texture = file(110).texture().unwrap().unwrap();
        assert_eq!((texture.format, texture.is_srgb, texture.size()), (format, true, [64, 32]));
        // Devices ask for sides that are multiples of 4.
        let odd = file(113).texture().unwrap().unwrap();
        assert_eq!((odd.format, odd.size()), (format, [64, 32]));
        // Noise suffers, but it is compressed like the others, and the user hears of it.
        assert_eq!(file(111).texture().unwrap().unwrap().format, format);
        let warnings: Vec<_> = heard.iter().filter(|m| m.contains("loses detail")).collect();
        assert!(warnings.len() == 1 && warnings[0].contains("Image 111"), "{warnings:?}");
        // An image that no material uses, and one of 2 by 1 pixels, which would only grow.
        for id in [112, 101] {
            assert_eq!(file(id).mime_type(), "image/png", "{id}");
        }
        let (again, ..) = cook(Some(format), &scene);
        assert!(again.made.is_empty() && again.pak == cooked.pak);
    }
    let (_, plain, _) = cook(None, &scene);
    assert!(plain.images.iter().all(|i| i.file.texture().is_none()));
}

/// What was chosen in the editor also counts in the game, on devices that have it.
#[test]
fn games_use_the_rendering_settings_of_their_scene() {
    let folder = Folder::new("cook-rendering");
    let support =
        RenderSupport { automatic: RenderTier::Tier2, best: RenderTier::Tier2, missing: "".into() };
    let mut editor = CommandBus::default();
    editor.set_render_support(support.clone());
    let mut run = |command| drop(editor.dispatch(CommandSource::Editor, command).unwrap());
    run(EngineCommand::LoadScene { scene: coin_hunt() });
    let options = RenderOptions { gi: Some(GiMode::Sdf), taa: Some(false), ..Default::default() };
    run(EngineCommand::SetRenderOptions { options });
    let play = |scene, support: &RenderSupport| {
        let game = game_of(cook_in(&folder, scene).unwrap().pak);
        // As the player does it: the device is known only once the scene is there.
        let mut bus = CommandBus::default();
        bus.dispatch(CommandSource::System, EngineCommand::LoadScene { scene: game }).unwrap();
        bus.adapt_to_device(true);
        bus.set_render_support(support.clone());
        aether_render::ViewSettings::of(&bus)
    };
    let chosen = play(editor.document(), &support);
    assert_eq!((chosen.gi, chosen.taa), (GiMode::Sdf, false));
    let usual = play(coin_hunt(), &support);
    assert_eq!((usual.gi, usual.taa), (GiMode::Restir, true));
    // A device that can do all of it, but not fast enough.
    let weak = RenderSupport { automatic: RenderTier::Tier0, ..support };
    let tier = Some(RenderTier::Tier1);
    editor.dispatch(CommandSource::Editor, EngineCommand::SetRenderTier { tier }).unwrap();
    let adapted = play(editor.document(), &weak);
    assert_eq!((adapted.tier, adapted.gi, adapted.taa), (RenderTier::Tier0, GiMode::Off, false));
    let options = RenderOptions { adapt_to_device: Some(false), ..Default::default() };
    editor.dispatch(CommandSource::Editor, EngineCommand::SetRenderOptions { options }).unwrap();
    let forced = play(editor.document(), &weak);
    assert_eq!((forced.tier, forced.gi), (RenderTier::Tier1, GiMode::Sdf));
}

/// Editing would add megabytes to every game.
#[test]
fn games_contain_no_editor() {
    for target in ["x86_64-pc-windows-msvc", "wasm32-unknown-unknown", "aarch64-linux-android"] {
        let output = std::process::Command::new(env!("CARGO"))
            .args(["tree", "--locked", "-p", "aether_runtime", "-e", "normal", "--prefix", "none"])
            .args(["--features", "telemetry", "--target", target])
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .output()
            .unwrap();
        let tree = String::from_utf8(output.stdout).unwrap();
        assert!(tree.contains("aether_render"), "{}", String::from_utf8_lossy(&output.stderr));
        for unwanted in [
            "aether_dcc",
            "aether_interchange",
            "openusd",
            "aether_ui",
            "aether_agent",
            "aether_build",
            "egui",
            "rfd",
        ] {
            assert!(
                !tree.lines().any(|line| line.split(' ').next() == Some(unwanted)),
                "{unwanted} is part of games for {target}"
            );
        }
    }
}

/// Games only need what was made of OpenUSD files and linked programs, not the files or links.
#[test]
fn games_leave_openusd_files_out() {
    let mut scene = coin_hunt();
    let files = [("a.usda".to_owned(), FileData(b"#usda 1.0".as_slice().into()))].into();
    let layers = Arc::new(Layers { root: "a.usda".into(), files });
    scene.layers.push(LayersRecord { id: LayersId(9000), name: "Car".into(), layers });
    let usd = UsdPrim { layers: LayersId(9000), prim: "/".into(), variants: Default::default() };
    scene.entities[0].entity.usd = Some(usd);
    let link = Arc::new(Link { root: Some(scene.entities[0].id), ..Link::default() });
    scene.links.push(LinkRecord { id: LinkId(9001), name: "Room".into(), link });
    scene.version = SceneDocument::VERSION;
    let count = scene.entities.len();
    let folder = Folder::new("cook-usd");
    let cooked = cook(scene, "Test", &folder.0, &channel().0, &AtomicBool::new(false)).unwrap();
    let game = game_of(cooked.pak);
    assert!(game.links.is_empty());
    assert!(game.layers.is_empty() && game.entities.len() == count);
    assert!(game.entities.iter().all(|r| r.entity.usd.is_none()));
    assert!(game.version < 8);
}
