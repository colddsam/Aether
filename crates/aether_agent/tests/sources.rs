//! Files of other programs stay linked: they are read again when they change, and edits made in
//! the scene survive that.
#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aether_agent::blender::BlenderLink;
use aether_agent::links::{AssetReimportParams, LinksRequest, handle};
use aether_agent::protocol::AgentReply;
use aether_agent::sources::FileState;
use aether_core::glam::Vec3;
use aether_core::*;
use aether_interchange::{Format, export};
use serde_json::Value;

struct Desk {
    bus: CommandBus,
    link: BlenderLink,
    folder: PathBuf,
}

impl Desk {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("aether-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        Self { bus: CommandBus::default(), link: BlenderLink::new(None, || {}), folder }
    }

    fn scene_file(&self) -> PathBuf {
        self.folder.join("scene.aether")
    }

    fn pass(&mut self) {
        let file = self.scene_file();
        self.link.update(&mut self.bus, Some(&file), None, false);
        std::thread::sleep(Duration::from_millis(5));
    }

    /// Goes on until something is so.
    #[track_caller]
    fn until(&mut self, what: &str, is_so: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !is_so(self) {
            assert!(start.elapsed().as_secs() < 30, "{what}: {:?}", self.link.error());
            self.pass();
        }
    }

    #[track_caller]
    fn read(&mut self) {
        self.until("reading", |d| d.link.sources().is_reading().is_none());
    }

    #[track_caller]
    fn named(&self, name: &str) -> EntityId {
        let document = self.bus.document();
        let found: Vec<_> = document.entities.iter().filter(|r| r.entity.name == name).collect();
        assert_eq!(found.len(), 1, "{name}");
        found[0].id
    }

    fn only_link(&self) -> (LinkId, &LinkAsset) {
        self.bus.scene().links().next().unwrap()
    }

    fn state(&self) -> FileState {
        self.link.sources().state(&self.only_link().1.link, Some(&self.scene_file()))
    }

    fn run(&mut self, command: EngineCommand) {
        self.bus.dispatch(CommandSource::Editor, command).unwrap();
    }

    fn ask(&mut self, request: LinksRequest) -> Result<Value, String> {
        let file = self.scene_file();
        match handle(&mut self.bus, request, Some(&file), &mut self.link)? {
            AgentReply::Json(value) => Ok(value),
            _ => panic!("it answers with JSON"),
        }
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Another program saves a chair and a lamp.
fn save(path: &Path, height: f32, things: &[&str]) {
    let mut bus = CommandBus::default();
    for (i, name) in things.iter().enumerate() {
        let material = Material { base_color: Vec3::new(0.5, 0.25, 1.0), ..Default::default() };
        let mut desc = EntityDesc::mesh(Primitive::Cube, material).named(*name);
        desc.transform.translation = Vec3::new(i as f32, height, 0.0);
        bus.dispatch(CommandSource::Editor, EngineCommand::spawn(desc)).unwrap();
    }
    let format = Format::of_path(&path.to_string_lossy()).unwrap();
    let out = export(bus.scene(), None, format, "room").unwrap();
    std::fs::write(path, &out.files[0].1).unwrap();
}

fn read_again(name: &str) {
    let mut desk = Desk::new(&format!("reimport-{}", name.replace('.', "-")));
    let file = desk.folder.join(name);
    save(&file, 1.0, &["Chair", "Lamp"]);
    desk.link.open(&file).unwrap();
    desk.read();
    assert_eq!(desk.link.error(), None);
    let [chair, lamp] = ["Chair", "Lamp"].map(|n| desk.named(n));
    let (id, asset) = desk.only_link();
    assert_eq!(asset.link.source.as_ref().unwrap().path, name, "it is beside the scene");
    desk.until("the look at the file", |d| d.state() == FileState::Same);

    // Aether adds gameplay and moves the lamp; the other program moves both and adds one.
    desk.run(EngineCommand::SetBody { id: chair, body: Some(Body::default()) });
    let transform = Transform::from_translation(Vec3::splat(9.0));
    desk.run(EngineCommand::SetTransform { id: lamp, transform });
    save(&file, 2.0, &["Chair", "Lamp", "Rug"]);
    desk.until("the change", |d| d.state() == FileState::Changed);
    let edits = desk.bus.edits();
    desk.pass();
    assert_eq!(desk.bus.edits(), edits, "nothing is read without being asked");
    let reply = desk.ask(LinksRequest::Reimport(AssetReimportParams {
        link: Some(id.0),
        path: None,
        automatic: None,
    }));
    assert_eq!(reply.unwrap()["reading"], name);
    desk.read();
    let scene = desk.bus.scene();
    assert_eq!(scene.transform(chair).unwrap().translation.y, 2.0, "{name}");
    assert!(scene.body(chair).is_some());
    assert_eq!(scene.transform(lamp).unwrap().translation, Vec3::splat(9.0));
    desk.named("Rug");
    assert_eq!(desk.link.conflicts().count(), 1);
    desk.until("the new state", |d| d.state() == FileState::Same);

    // What is gone from the file goes here, too, unless something hangs on it.
    save(&file, 2.0, &["Lamp"]);
    desk.until("the change", |d| d.state() == FileState::Changed);
    let scene_file = desk.scene_file();
    desk.link.reload(desk.bus.scene(), id, Some(&scene_file)).unwrap();
    desk.read();
    assert!(desk.bus.scene().contains(chair));
    let has_rug = desk.bus.document().entities.iter().any(|r| r.entity.name == "Rug");
    assert!(!has_rug, "{name}: {:?}", desk.link.last());

    std::fs::remove_file(&file).unwrap();
    desk.until("the loss", |d| d.state() == FileState::Missing);
}

#[test]
fn a_changed_gltf_file_is_read_again_and_edits_stay() {
    read_again("room.glb");
}

#[test]
fn a_changed_fbx_file_is_read_again_and_edits_stay() {
    read_again("room.fbx");
}

#[test]
fn a_changed_usd_file_is_read_again_and_edits_stay() {
    read_again("room.usda");
}

#[test]
fn files_are_only_read_by_themselves_beside_the_scene() {
    let mut desk = Desk::new("automatic");
    let file = desk.folder.join("room.glb");
    save(&file, 1.0, &["Chair"]);
    desk.link.open(&file).unwrap();
    desk.read();
    let chair = desk.named("Chair");
    let id = desk.only_link().0;
    let set = |automatic| AssetReimportParams { link: Some(id.0), path: None, automatic };
    desk.ask(LinksRequest::Reimport(set(Some(true)))).unwrap();
    desk.until("the look at the file", |d| d.state() == FileState::Same);
    save(&file, 3.0, &["Chair"]);
    desk.until("the update", |d| d.bus.scene().transform(chair).unwrap().translation.y == 3.0);
    desk.until("the new state", |d| d.state() == FileState::Same);

    // A scene from elsewhere may claim anything.
    for path in ["../room.glb", "C:/room.glb", "/room.glb", "//server/share/room.glb"] {
        let mut link = (*desk.only_link().1.link).clone();
        let source = LinkSource { path: path.into(), hash: "0".into(), automatic: true };
        link.source = Some(source);
        desk.run(EngineCommand::SetLink { id, link: link.into() });
        for _ in 0..20 {
            desk.pass();
        }
        assert_eq!(desk.link.sources().is_reading(), None, "{path}");
        assert!(desk.ask(LinksRequest::Reimport(set(Some(true)))).is_err(), "{path}");
    }
    assert_eq!(desk.state(), FileState::OutOfReach);
    // And nothing starts Blender unless the user has chosen the program.
    let blend = desk.folder.join("room.blend");
    std::fs::write(&blend, "x").unwrap();
    assert!(desk.link.open(&blend).unwrap_err().contains("choose the program"));
    for path in [r"\\server\share\room.glb", "//server/share/room.glb", r"/\server\share\room.glb"]
    {
        assert!(desk.link.open(Path::new(path)).unwrap_err().contains("network"), "{path}");
    }
}
