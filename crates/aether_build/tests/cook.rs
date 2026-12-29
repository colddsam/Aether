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
        for unwanted in ["aether_dcc", "aether_ui", "aether_agent", "aether_build", "egui", "rfd"] {
            assert!(
                !tree.lines().any(|line| line.split(' ').next() == Some(unwanted)),
                "{unwanted} is part of games for {target}"
            );
        }
    }
}
