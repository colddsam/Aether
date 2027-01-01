//! The server that the Blender add-on talks to, asked over a plain socket.
#![cfg(not(target_arch = "wasm32"))]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use aether_agent::blender::{ADDRESS_FILE, BlenderLink};
use aether_core::*;
use aether_interchange::link::{FORMAT, FileInfo, OLDEST_FORMAT, Object, Package, Side};
use serde_json::Value;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("aether-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Sends a request and returns the status and the answer.
fn ask(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    // Blender's way in, unless the path says another.
    let path = if path.starts_with('/') { path.to_owned() } else { format!("/blender/v1/{path}") };
    let mut head = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    for (name, value) in headers {
        head += &format!("{name}: {value}\r\n");
    }
    if !headers.iter().any(|(name, _)| *name == "Content-Length") {
        head += &format!("Content-Length: {}\r\n", body.len());
    }
    stream.write_all((head + "\r\n").as_bytes()).unwrap();
    // A refused request may close the connection before all is written.
    let _ = stream.write_all(body);
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    let answer = String::from_utf8(answer).unwrap();
    let status = answer.split(' ').nth(1).unwrap().parse().unwrap();
    let body = answer.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()).unwrap_or_default();
    (status, body)
}

struct Editor {
    bus: CommandBus,
    link: BlenderLink,
    is_busy: bool,
}

impl Editor {
    fn new(folder: Option<&Folder>) -> Self {
        let mut link = BlenderLink::new(folder.map(|f| f.0.as_path()), || {});
        link.start(0).unwrap();
        Self { bus: CommandBus::default(), link, is_busy: false }
    }

    fn port(&self) -> u16 {
        self.link.port().unwrap()
    }

    fn key(&self) -> String {
        self.link.key().unwrap().to_owned()
    }

    /// Asks with the right key, while the editor goes on.
    fn ask(&mut self, method: &'static str, path: &str, body: Vec<u8>) -> (u16, Value) {
        let (port, key, path) = (self.port(), self.key(), path.to_owned());
        let asking = std::thread::spawn(move || {
            let host = format!("127.0.0.1:{port}");
            ask(port, method, &path, &[("Host", &host), ("X-Aether-Key", &key)], &body)
        });
        while !asking.is_finished() {
            self.link.update(&mut self.bus, None, None, self.is_busy);
            std::thread::sleep(Duration::from_millis(2));
        }
        let (status, body) = asking.join().unwrap();
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }
}

fn package(x: f32) -> Package {
    Package {
        format: OLDEST_FORMAT,
        app: "Blender 5.3.1".into(),
        file: FileInfo { id: "file".into(), name: "Room".into(), path: String::new() },
        objects: vec![Object {
            id: "cup".into(),
            name: "Cup".into(),
            transform: Transform::from_translation(aether_core::glam::Vec3::X * x),
            ..Object::default()
        }],
        ..Package::default()
    }
}

#[test]
fn strangers_are_refused() {
    let editor = Editor::new(None);
    let (port, key) = (editor.port(), editor.key());
    let host = format!("127.0.0.1:{port}");
    let good = [("Host", host.as_str()), ("X-Aether-Key", key.as_str())];
    let hello = |headers: &[(&str, &str)]| ask(port, "GET", "hello", headers, b"").0;
    assert_eq!(hello(&good), 200);
    assert_eq!(hello(&[("Host", &host)]), 401);
    assert_eq!(hello(&[("Host", &host), ("X-Aether-Key", "")]), 401);
    assert_eq!(hello(&[("Host", &host), ("X-Aether-Key", &key[1..])]), 401);
    assert_eq!(hello(&[good[0], good[1], ("Origin", "http://127.0.0.1")]), 403);
    assert_eq!(hello(&[("Host", "example.com"), good[1]]), 403);
    // More than fits is refused before it is sent.
    let size = (aether_interchange::link::MAX_BYTES + 1).to_string();
    let large = [good[0], good[1], ("Content-Length", size.as_str())];
    assert_eq!(ask(port, "POST", "push", &large, b"").0, 413);
    assert_eq!(ask(port, "POST", "push", &good, b"{}").0, 400);
}

#[test]
fn the_address_is_only_there_while_the_link_is_on() {
    let folder = Folder::new("blender-address");
    let file = folder.0.join(ADDRESS_FILE);
    let first = Editor::new(Some(&folder));
    let address: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(address["port"], first.port());
    assert_eq!(address["key"], first.key());
    assert_eq!(first.key().len(), 64);
    // A second editor takes over, and the first one leaves its address alone.
    let second = Editor::new(Some(&folder));
    assert_ne!(first.key(), second.key());
    drop(first);
    assert!(file.exists());
    drop(second);
    assert!(!file.exists());
}

#[test]
fn changes_go_both_ways_and_wait_when_they_have_to() {
    let mut editor = Editor::new(None);
    editor.is_busy = true;
    let push = |x| package(x).to_bytes().unwrap();
    assert_eq!(editor.ask("POST", "push", push(1.0)).0, 503);
    assert_eq!(editor.bus.scene().len(), 0);
    editor.is_busy = false;
    let (status, report) = editor.ask("POST", "push", push(1.0));
    assert_eq!((status, &report["added"]), (200, &Value::from(1)), "{report}");
    let cup = editor.bus.document().entities[1].id;

    // Whoever asks for news hears about an edit once the scene is quiet.
    let news = |editor: &mut Editor| editor.ask("GET", "news?file=file&app=Blender", vec![]).1;
    news(&mut editor);
    assert_eq!(editor.link.listener().as_deref(), Some("Blender"));
    let move_to = |x: f32| {
        let transform = Transform::from_translation(aether_core::glam::Vec3::X * x);
        EngineCommand::SetTransform { id: cup, transform }
    };
    editor.bus.dispatch(CommandSource::Editor, move_to(5.0)).unwrap();
    let start = Instant::now();
    while news(&mut editor)["changes"] != 1 {
        assert!(start.elapsed().as_secs() < 10, "the edit was never reported");
        std::thread::sleep(Duration::from_millis(20));
    }

    // Both changed it, so somebody has to decide.
    let (_, report) = editor.ask("POST", "push", push(7.0));
    assert_eq!(report["conflicts"][0]["field"], "transform", "{report}");
    assert_eq!(editor.link.conflicts().count(), 1);
    editor.link.resolve(&mut editor.bus, Some("cup"), Side::Aether, None).unwrap();
    assert_eq!(editor.link.conflicts().count(), 0);
    let (status, answer) = editor.ask("POST", "pull", push(7.0));
    assert_eq!(status, 200);
    let object = &answer["package"]["objects"][0];
    assert_eq!(object["transform"]["translation"][0], 5.0, "{answer}");

    // It arrives, and then there is nothing left to fetch.
    let mut back = package(5.0);
    let receipts = answer["package"]["receipts"].clone();
    back.receipts = serde_json::from_value(receipts).unwrap();
    assert_eq!(editor.ask("POST", "confirm", back.to_bytes().unwrap()).0, 200);
    let answer = editor.ask("POST", "pull", push(5.0)).1;
    assert_eq!(answer["package"]["objects"], serde_json::json!([]));
}

/// Both are released together, so they have to speak the same language.
#[test]
fn the_add_on_has_the_same_versions() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/blender/");
    let read = |name: &str| std::fs::read_to_string(format!("{folder}{name}")).unwrap();
    let has = |name: &str, line: String| {
        assert!(read(name).lines().any(|l| l == line), "{name}: {line}");
    };
    let version = env!("CARGO_PKG_VERSION");
    has("aether_connector/blender_manifest.toml", format!("version = \"{version}\""));
    has("aether_connector/client.py", format!("PROTOCOL = {}", aether_agent::blender::PROTOCOL));
    has("aether_connector/reader.py", format!("FORMAT = {OLDEST_FORMAT}"));
}

#[test]
fn two_programs_work_on_the_scene_at_once() {
    let mut editor = Editor::new(None);
    assert_eq!(editor.ask("GET", "hello", vec![]).1["format"], OLDEST_FORMAT);
    assert_eq!(editor.ask("GET", "/link/v1/hello", vec![]).1["format"], FORMAT);
    let blender = |x| package(x).to_bytes().unwrap();
    let unity = |x: f32| {
        let mut p = Package { format: FORMAT, app: "Unity 6000.3.1f1".into(), ..package(x) };
        p.file.id = "level".into();
        p.objects[0].name = "Crate".into();
        p
    };
    editor.ask("POST", "push", blender(1.0));
    let report = editor.ask("POST", "/link/v1/push", unity(2.0).to_bytes().unwrap()).1;
    assert_eq!(report["added"], 1, "{report}");
    let find = |editor: &Editor, name: &str| {
        editor.bus.document().entities.iter().find(|r| r.entity.name == name).unwrap().id
    };
    let (cup, crate_) = (find(&editor, "Cup"), find(&editor, "Crate"));

    // Each hears about its own things only, as long as both ask.
    let changes = |editor: &mut Editor| {
        let a = editor.ask("GET", "news?file=file&app=Blender", vec![]).1;
        let b = editor.ask("GET", "/link/v1/news?file=level&app=Unity", vec![]).1;
        (a["changes"].clone(), b["changes"].clone())
    };
    changes(&mut editor);
    assert_eq!(editor.link.listener().as_deref(), Some("Blender and Unity"));
    editor
        .bus
        .dispatch(
            CommandSource::Editor,
            EngineCommand::SetBody { id: crate_, body: Some(Body::default()) },
        )
        .unwrap();
    let start = Instant::now();
    while changes(&mut editor) != (0.into(), 1.into()) {
        assert!(start.elapsed().as_secs() < 10, "the edit was never reported");
        std::thread::sleep(Duration::from_millis(20));
    }
    let answer = editor.ask("POST", "/link/v1/pull", unity(2.0).to_bytes().unwrap()).1;
    assert_eq!(answer["package"]["objects"][0]["fields"], serde_json::json!(["body"]));

    // Both files call their thing "cup". Conflicts stay with the file that they are about.
    for id in [cup, crate_] {
        let transform = Transform::from_translation(aether_core::glam::Vec3::Y);
        editor
            .bus
            .dispatch(CommandSource::Editor, EngineCommand::SetTransform { id, transform })
            .unwrap();
    }
    editor.ask("POST", "push", blender(7.0));
    editor.ask("POST", "/link/v1/push", unity(8.0).to_bytes().unwrap());
    assert_eq!(editor.link.conflicts().count(), 2);
    editor.link.resolve(&mut editor.bus, None, Side::Other, None).unwrap();
    assert_eq!(editor.link.conflicts().count(), 0);
    let x = |id| editor.bus.scene().transform(id).unwrap().translation.x;
    assert_eq!((x(cup), x(crate_)), (7.0, 8.0));
}
