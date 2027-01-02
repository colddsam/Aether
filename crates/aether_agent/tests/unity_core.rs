//! The part of the Unity package that knows nothing of Unity, against the server in this process.
//!
//! Set `AETHER_CSC` to a C# compiler (`csc`) whose programs run on this computer. Without it, the
//! tests say that they were skipped. What needs Unity itself is not tested here.
#![cfg(not(target_arch = "wasm32"))]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use aether_agent::blender::{ADDRESS_FILE, BlenderLink};
use aether_core::asset::rig::{Interpolation, Property};
use aether_core::dcc::{BMesh, MeshDocument};
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_interchange::link::Side;
use serde_json::{Value, json};

const UNITY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/unity");

/// Compiles the package's core once for all tests.
fn program() -> Option<&'static Path> {
    static PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();
    let compile = || {
        let Some(compiler) = std::env::var_os("AETHER_CSC") else {
            eprintln!("SKIPPED: AETHER_CSC is not set");
            return None;
        };
        let out = std::env::temp_dir().join(format!("aether-unity-{}.exe", std::process::id()));
        let core = format!("{UNITY}/com.colddsam.aether/Core");
        let files = std::fs::read_dir(core).unwrap().map(|f| f.unwrap().path());
        let done = Command::new(compiler)
            .args(["-nologo", "-langversion:9", "-warn:4", "-warnaserror"])
            .arg("-r:System.Net.Http.dll")
            .arg(format!("-out:{}", out.display()))
            .args(files.filter(|f| f.extension().is_some_and(|e| e == "cs")))
            .arg(format!("{UNITY}/tests/Program.cs"))
            .output()
            .unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
        Some(out)
    };
    PROGRAM.get_or_init(compile).as_deref()
}

/// An editor, and a program that plays Unity.
struct Room {
    folder: PathBuf,
    bus: CommandBus,
    link: BlenderLink,
    unity: Child,
    to: ChildStdin,
    from: Option<BufReader<ChildStdout>>,
}

impl Room {
    fn new(name: &str) -> Option<Self> {
        let program = program()?;
        let folder = std::env::temp_dir().join(format!("aether-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut link = BlenderLink::new(Some(&folder), || {});
        link.start(0).unwrap();
        let mut unity = Command::new(program)
            .arg(folder.join(ADDRESS_FILE))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let to = unity.stdin.take().unwrap();
        let from = Some(BufReader::new(unity.stdout.take().unwrap()));
        Some(Self { folder, bus: CommandBus::default(), link, unity, to, from })
    }

    /// Tells the program to do something and returns what it has then. The editor goes on.
    #[track_caller]
    fn unity(&mut self, ask: &Value) -> Value {
        writeln!(self.to, "{ask}").unwrap();
        let mut from = self.from.take().unwrap();
        let reading = std::thread::spawn(move || {
            let mut line = String::new();
            from.read_line(&mut line).unwrap();
            (line, from)
        });
        while !reading.is_finished() {
            self.link.update(&mut self.bus, None, None, false);
            std::thread::sleep(Duration::from_millis(2));
        }
        let (line, from) = reading.join().unwrap();
        self.from = Some(from);
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("it ended after {ask}"))
    }

    #[track_caller]
    fn good(&mut self, ask: &Value) -> Value {
        let answer = self.unity(ask);
        assert_eq!(answer["error"], false, "{answer}");
        answer
    }

    fn run(&mut self, command: EngineCommand) {
        self.bus.dispatch(CommandSource::Editor, command).unwrap();
    }

    #[track_caller]
    fn named(&self, name: &str) -> EntityId {
        let document = self.bus.document();
        let found = document.entities.iter().find(|r| r.entity.name == name);
        found.unwrap_or_else(|| panic!("{name} is missing")).id
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = self.unity.kill();
        let _ = self.unity.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Where an object is over there.
fn place(there: &Value, name: &str) -> [f32; 3] {
    let at = &there["objects"][name]["at"];
    [0, 1, 2].map(|i| at[i].as_f64().unwrap() as f32)
}

fn step(x: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, 0.0, 0.0))
}

/// All files of the package, with their paths inside it.
fn package_files() -> Vec<String> {
    fn add(folder: &Path, within: &str, all: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap().map(Result::unwrap) {
            let name = format!("{within}{}", entry.file_name().to_str().unwrap());
            if entry.path().is_dir() {
                add(&entry.path(), &format!("{name}/"), all);
            }
            all.push(name);
        }
    }
    let mut all = Vec::new();
    add(Path::new(&format!("{UNITY}/com.colddsam.aether")), "", &mut all);
    all
}

/// Unity leaves out files of packages that have no ID of their own.
#[test]
fn the_package_is_complete() {
    let read = |name: &str| {
        std::fs::read_to_string(format!("{UNITY}/com.colddsam.aether/{name}")).unwrap()
    };
    let manifest: Value = serde_json::from_str(&read("package.json")).unwrap();
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    let all = package_files();
    let mut ids = std::collections::HashSet::new();
    for name in all.iter().filter(|n| !n.ends_with(".meta")) {
        let meta = read(&format!("{name}.meta"));
        let id = meta.lines().find_map(|l| l.strip_prefix("guid: ")).unwrap().to_owned();
        assert!(id.len() == 32 && ids.insert(id), "the ID of {name}");
    }
    assert_eq!(all.len(), 2 * ids.len(), "an ID belongs to no file");
    for name in all.iter().filter(|n| n.ends_with(".asmdef")) {
        let _: Value = serde_json::from_str(&read(name)).unwrap();
    }
}

/// Against the names and types of Unity only, not against Unity itself.
#[test]
fn the_editor_part_compiles() {
    let Some(compiler) = std::env::var_os("AETHER_CSC") else {
        eprintln!("SKIPPED: AETHER_CSC is not set");
        return;
    };
    let out = std::env::temp_dir().join(format!("aether-unity-{}.dll", std::process::id()));
    let scripts = package_files().into_iter().filter(|n| n.ends_with(".cs"));
    let done = Command::new(compiler)
        .args(["-nologo", "-langversion:9", "-warn:4", "-warnaserror", "-target:library"])
        .arg("-r:System.Net.Http.dll")
        .arg(format!("-out:{}", out.display()))
        .args(scripts.map(|n| format!("{UNITY}/com.colddsam.aether/{n}")))
        .arg(format!("{UNITY}/tests/UnityStubs.cs"))
        .output()
        .unwrap();
    let _ = std::fs::remove_file(out);
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
}

#[test]
fn packages_meshes_and_movement_are_converted() {
    let Some(program) = program() else { return };
    let out = Command::new(program).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_scene_from_aether_makes_the_round_trip() {
    let Some(mut room) = Room::new("unity-trip") else { return };
    let arm = include_bytes!("../../aether_interchange/tests/data/skel.usdc");
    let source = aether_interchange::Source {
        name: "skel.usdc",
        data: arm,
        files: &aether_interchange::no_files,
    };
    let scene = room.bus.scene();
    let new = aether_interchange::import(scene, aether_interchange::Format::Usdc, &source).unwrap();
    room.run(new.command);
    let transform = Transform {
        translation: Vec3::new(1.0, 2.0, 3.0),
        rotation: Quat::from_rotation_y(0.5),
        scale: Vec3::new(1.0, 2.0, 0.5),
    };
    let body = Body { mass: Some(3.0), ..Body::default() };
    let mut crate_ = EntityDesc::mesh(Primitive::Cube, Material::default()).named("Crate");
    (crate_.transform, crate_.body) = (transform, Some(body));
    room.run(EngineCommand::Spawn { id: None, parent: None, index: None, entity: crate_ });
    let entity = EntityDesc::light("Lamp", Light::SPOT);
    room.run(EngineCommand::Spawn { id: None, parent: None, index: None, entity });
    let before = room.bus.document();

    let there = room.good(&json!({"do": "fetch", "wanted": "all"}));
    assert_eq!(place(&there, "Crate"), [1.0, 2.0, -3.0], "{there}");
    assert_eq!(there["objects"]["Crate"]["faces"], 12, "triangles there");
    assert_eq!(there["objects"]["Crate"]["mass"].as_f64(), Some(3.0));
    // Nothing comes back as a change, although the meshes are others now.
    let quiet = room.good(&json!({"do": "send"}));
    assert_eq!(quiet["message"], "To Aether: nothing new");
    let quiet = room.good(&json!({"do": "fetch", "wanted": "shared"}));
    assert_eq!(quiet["message"], "From Aether: nothing new");
    let after = room.bus.document();
    assert_eq!(after.entities.len(), before.entities.len());
    for (a, b) in after.entities.iter().zip(&before.entities) {
        assert_eq!(a.entity.mesh, b.entity.mesh);
        assert_eq!(a.entity.transform, b.entity.transform);
    }
}

#[test]
fn a_level_from_unity_arrives_whole() {
    let Some(mut room) = Room::new("unity-level") else { return };
    // Built in another scene and opened over there, with bones, clips, shapes and materials.
    let mut other = CommandBus::default();
    let arm = include_bytes!("../../aether_interchange/tests/data/skel.usdc");
    let source = aether_interchange::Source {
        name: "skel.usdc",
        data: arm,
        files: &aether_interchange::no_files,
    };
    let format = aether_interchange::Format::Usdc;
    let new = aether_interchange::import(other.scene(), format, &source).unwrap();
    other.dispatch(CommandSource::Editor, new.command).unwrap();
    let file = room.folder.join("level.aetherlink");
    let name = aether_interchange::Format::Package;
    let out = aether_interchange::export(other.scene(), None, name, "level").unwrap();
    std::fs::write(&file, &out.files[0].1).unwrap();
    room.good(&json!({"do": "open", "file": file}));
    room.good(&json!({"do": "send"}));
    let count = |bus: &CommandBus| {
        let all = bus.document();
        let rigs: Vec<_> = bus.scene().rigs().collect();
        let clips: usize = rigs.iter().map(|(_, r)| r.rig.clips.len()).sum();
        let skins = all.entities.iter().filter(|r| r.entity.skin.is_some()).count();
        (rigs.len(), clips, skins)
    };
    assert!(count(&other).0 > 0);
    assert_eq!(count(&room.bus), count(&other));
    // Whatever was turned around over there stands here as it did.
    let keys = |bus: &CommandBus| {
        let rigs: Vec<_> = bus.scene().rigs().map(|(_, r)| r.rig.clone()).collect();
        let mut all: Vec<(Property, Interpolation, Vec<i32>)> = Vec::new();
        for c in rigs.iter().flat_map(|r| &r.clips).flat_map(|c| c.channels()) {
            let values = c.values.iter().map(|v| (v * 1e4).round() as i32).collect();
            all.push((c.property, c.interpolation, values));
        }
        all
    };
    assert_eq!(keys(&room.bus), keys(&other));
    let shape = |bus: &CommandBus| {
        let all = bus.document();
        let mut all: Vec<MeshDocument> = (all.entities.iter())
            .filter(|r| r.entity.skin.is_some())
            .filter_map(|r| bus.scene().mesh(r.id)?.custom().map(|m| MeshDocument::from(&**m)))
            .collect();
        all.iter_mut().for_each(|m| m.ties = None);
        all
    };
    assert_eq!(shape(&room.bus), shape(&other));
    let quiet = room.good(&json!({"do": "send"}));
    assert_eq!(quiet["message"], "To Aether: nothing new");
}

#[test]
fn the_live_link_follows_without_echo() {
    let Some(mut room) = Room::new("unity-live") else { return };
    let quad = MeshDocument {
        positions: vec![0., 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.],
        face_sizes: vec![4],
        face_verts: vec![0, 1, 2, 3],
        ..MeshDocument::default()
    };
    let mut sheet = EntityDesc::empty("Sheet");
    sheet.mesh = Some(MeshSource::Custom(BMesh::try_from(&quad).unwrap().into()));
    room.run(EngineCommand::Spawn { id: None, parent: None, index: None, entity: sheet });
    room.good(&json!({"do": "fetch", "wanted": "all"}));
    room.good(&json!({"do": "live"}));
    let calm = room.good(&json!({"do": "wait", "ms": 1500}));
    let edits = room.bus.edits();

    // From there to here, as one step that can be undone.
    room.unity(&json!({"do": "move", "id": "Sheet", "x": 7}));
    room.good(&json!({"do": "wait", "ms": 1500}));
    let sheet = room.named("Sheet");
    let at = |room: &Room| room.bus.scene().transform(sheet).unwrap().translation;
    assert_eq!(at(&room), Vec3::new(7.0, 0.0, -5.0));
    assert_eq!(room.bus.edits(), edits + 1, "one step, and no echo");
    // The polygon is still one, since only its place changed.
    let scene = room.bus.scene();
    let faces = MeshDocument::from(&**scene.mesh(sheet).unwrap().custom().unwrap()).face_sizes;
    assert_eq!(faces, [4]);
    room.unity(&json!({"do": "mass", "id": "Sheet", "kg": 4}));
    room.good(&json!({"do": "wait", "ms": 1500}));
    assert_eq!(room.bus.scene().body(sheet).unwrap().mass, Some(4.0));

    // From here to there.
    room.run(EngineCommand::SetTransform { id: sheet, transform: step(3.0) });
    let there = room.good(&json!({"do": "wait", "ms": 2000}));
    assert_eq!(place(&there, "Sheet")[0], 3.0, "{there}");
    assert_eq!(there["writes"].as_u64(), calm["writes"].as_u64().map(|n| n + 1), "only once");

    // Both at once: nothing is overwritten until somebody decides.
    room.run(EngineCommand::SetTransform { id: sheet, transform: step(4.0) });
    room.unity(&json!({"do": "move", "id": "Sheet", "x": 9}));
    let there = room.unity(&json!({"do": "wait", "ms": 2000}));
    assert_eq!(there["conflicts"], json!(["transform"]));
    assert_eq!((at(&room).x, place(&there, "Sheet")[0]), (4.0, 9.0));
    let there = room.good(&json!({"do": "resolve", "keep": "aether"}));
    assert_eq!(place(&there, "Sheet")[0], 4.0, "{there}");
    assert_eq!(room.link.conflicts().count(), 0);
    assert!(room.link.resolve(&mut room.bus, None, Side::Other, None).is_err());

    room.unity(&json!({"do": "delete", "id": "Sheet"}));
    room.good(&json!({"do": "wait", "ms": 1500}));
    assert!(!room.bus.scene().contains(sheet));
    // Without the editor there is a message, and no crash.
    room.link.stop();
    let lost = room.unity(&json!({"do": "wait", "ms": 1000}));
    assert!(lost["message"].as_str().unwrap().contains("Aether is not there"), "{lost}");
}

/// A door on a hinge with a sound and a script, and somebody who walks up to it.
#[test]
fn a_game_goes_over_and_comes_back() {
    let Some(mut room) = Room::new("unity-game") else { return };
    let quad = MeshDocument {
        positions: vec![0., 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.],
        face_sizes: vec![4],
        face_verts: vec![0, 1, 2, 3],
        uvs: vec![0., 0., 1., 0., 1., 1., 0., 1.],
        more_uvs: vec![0.5; 8],
        colors: (0..16).map(|i| i as f32 / 16.0).collect(),
        ..MeshDocument::default()
    };
    let walker = EntityDesc {
        character: Some(Character::default()),
        audio_listener: Some(AudioListener::default()),
        ..EntityDesc::empty("Walker")
    };
    room.run(EngineCommand::Spawn { id: None, parent: None, index: None, entity: walker });
    let source = ScriptSource::code("fn start() {}");
    room.run(EngineCommand::AddScript { id: Some(ScriptId(50)), name: "Creak".into(), source });
    let limits = Some([-90.0, 10.0]);
    let joint = Joint {
        other: Some(room.named("Walker")),
        anchor: Vec3::new(0.0, 1.0, 2.0),
        compliance: 0.5,
        ..Joint::new(JointKind::Revolute { axis: Vec3::Y, limits })
    };
    let door = EntityDesc {
        mesh: Some(MeshSource::Custom(BMesh::try_from(&quad).unwrap().into())),
        body: Some(Body::default()),
        joint: Some(joint),
        soft_body: Some(SoftBody::default()),
        audio_source: Some(AudioSource::default()),
        script: Some(ScriptId(50)),
        ..EntityDesc::empty("Door")
    };
    room.run(EngineCommand::Spawn { id: None, parent: None, index: None, entity: door });
    let door = room.named("Door");

    let there = room.good(&json!({"do": "fetch", "wanted": "all"}));
    let seen = &there["objects"]["Door"];
    assert_eq!(seen["joint"]["kind"]["axis"], json!([0, -1, 0]), "{there}");
    assert_eq!(seen["joint"]["anchor"], json!([0, 1, -2]));
    assert_eq!((&seen["sound"], &seen["script"]), (&json!("Impact"), &json!("Creak")));
    assert_eq!(
        (&seen["soft"], &there["objects"]["Walker"]["character"]),
        (&json!(true), &json!(true))
    );
    // Two triangles have six corners.
    assert_eq!((&seen["colors"], &seen["uvs"]), (&json!(24), &json!(12)));
    let quiet = room.good(&json!({"do": "send"}));
    assert_eq!(quiet["message"], "To Aether: nothing new");

    room.unity(&json!({"do": "anchor", "id": "Door", "y": 3}));
    room.unity(&json!({"do": "script", "id": "Door", "code": "fn update(dt) {}"}));
    room.good(&json!({"do": "send"}));
    let scene = room.bus.scene();
    let now = scene.joint(door).unwrap();
    assert_eq!(now, Joint { anchor: Vec3::new(0.0, 3.0, -1.0), ..joint });
    let script = scene.script_asset(scene.script(door).unwrap()).unwrap();
    assert_eq!((&*script.name, &script.source), ("Here", &ScriptSource::code("fn update(dt) {}")));
    // It is still synthesized, and not the file that Unity got.
    assert_eq!(scene.audio_source(door), Some(AudioSource::default()));
    assert_eq!(scene.sounds().count(), 0);
    // The polygon keeps its colours, since nobody changed the mesh.
    let mesh = MeshDocument::from(&**scene.mesh(door).unwrap().custom().unwrap());
    assert_eq!((mesh.face_sizes, mesh.colors), (quad.face_sizes, quad.colors));
}
