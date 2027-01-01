//! The add-on in a real Blender and the server in this process keep a scene in step.
//!
//! Set `AETHER_BLENDER` to the program of Blender 4.2 or later to run these tests. Without it,
//! they say that they were skipped.
#![cfg(not(target_arch = "wasm32"))]

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use aether_agent::blender::{ADDRESS_FILE, BlenderLink};
use aether_core::asset::rig::{BonePose, Property};
use aether_core::dcc::{BMesh, MeshDocument};
use aether_core::glam::{Affine3A, Mat4, Vec3};
use aether_core::*;
use aether_interchange::link::Side;
use serde_json::{Value, json};

struct Room {
    bus: CommandBus,
    link: BlenderLink,
    folder: PathBuf,
    scene_file: Option<PathBuf>,
    blender: Child,
    input: ChildStdin,
    lines: Receiver<String>,
}

impl Room {
    /// Starts Blender with a scene, or returns `None` if there is no Blender.
    fn new(name: &str) -> Option<Self> {
        let Some(program) = std::env::var_os("AETHER_BLENDER") else {
            eprintln!("SKIPPED: AETHER_BLENDER is not set");
            return None;
        };
        let folder = std::env::temp_dir().join(format!("aether-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut link = BlenderLink::new(Some(&folder), || {});
        link.start(0).unwrap();
        let steps =
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/blender/tests/steps.py");
        let mut blender = Command::new(program)
            .args(["-b", "--factory-startup", "--python-exit-code", "1", "--python", steps, "--"])
            .arg(folder.join(ADDRESS_FILE))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(blender.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        let input = blender.stdin.take().unwrap();
        let mut room = Self {
            bus: CommandBus::default(),
            link,
            folder,
            scene_file: None,
            blender,
            input,
            lines,
        };
        room.wait("READY");
        room.step("build", Value::Null);
        Some(room)
    }

    /// Keeps the editor going until Blender says something.
    fn wait(&mut self, word: &str) -> String {
        let start = Instant::now();
        loop {
            self.link.update(&mut self.bus, self.scene_file.as_deref(), None, false);
            while let Ok(line) = self.lines.try_recv() {
                match line.strip_prefix(word) {
                    Some(rest) => return rest.trim().to_owned(),
                    None if !line.trim().is_empty() => println!("  blender: {line}"),
                    None => {}
                }
            }
            assert!(self.blender.try_wait().unwrap().is_none(), "Blender has ended");
            assert!(start.elapsed() < Duration::from_secs(90), "Blender does not answer");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[track_caller]
    fn step(&mut self, name: &str, argument: Value) -> Value {
        writeln!(self.input, "{}", json!([name, argument])).unwrap();
        let answer: Value = serde_json::from_str(&self.wait("ANSWER ")).unwrap();
        assert!(answer.get("error").is_none(), "{name}: {answer}");
        answer["ok"].clone()
    }

    #[track_caller]
    fn send(&mut self) -> Value {
        self.step("send", Value::Null)
    }

    #[track_caller]
    fn fetch(&mut self) -> Value {
        self.step("fetch", json!("shared"))
    }

    fn look(&mut self) -> Value {
        self.step("look", Value::Null)
    }

    fn user(&mut self, code: &str) {
        self.step("run", json!(code));
    }

    fn run(&mut self, command: EngineCommand) {
        self.bus.dispatch(CommandSource::Editor, command).unwrap();
    }

    #[track_caller]
    fn named(&self, name: &str) -> EntityId {
        let document = self.bus.document();
        let mut found = document.entities.iter().filter(|r| r.entity.name == name);
        let one = found.next().unwrap_or_else(|| panic!("{name} is missing")).id;
        assert!(found.next().is_none(), "{name} is there twice");
        one
    }

    /// Nothing is left to exchange in either direction.
    #[track_caller]
    fn assert_settled(&mut self) {
        let (before, seen) = (self.bus.document(), self.look());
        let report = self.send();
        let numbers = ["added", "changed", "removed"].map(|k| report[k].as_u64().unwrap());
        assert_eq!((numbers, &report["conflicts"]), ([0; 3], &json!([])), "{report}");
        assert_eq!(self.fetch()[0], 0);
        assert_eq!(self.bus.document(), before);
        assert_near(&self.look(), &seen, 0.0, "look");
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = self.blender.kill();
        let _ = self.blender.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Compares two answers, with numbers that may differ a little.
#[track_caller]
fn assert_near(a: &Value, b: &Value, most: f64, place: &str) {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            assert!((x - y).abs() <= most, "{place}: {x} is not {y}");
        }
        (Value::Array(x), Value::Array(y)) => {
            assert_eq!(x.len(), y.len(), "{place}: {a} is not {b}");
            for (i, (x, y)) in x.iter().zip(y).enumerate() {
                assert_near(x, y, most, &format!("{place}[{i}]"));
            }
        }
        (Value::Object(x), Value::Object(y)) => {
            let keys = |o: &serde_json::Map<String, Value>| o.keys().cloned().collect::<Vec<_>>();
            assert_eq!(keys(x), keys(y), "{place}");
            for (key, x) in x {
                assert_near(x, &y[key], most, &format!("{place}.{key}"));
            }
        }
        _ => assert_eq!(a, b, "{place}"),
    }
}

fn rows(matrix: Affine3A) -> Value {
    json!(Mat4::from(matrix).transpose().to_cols_array())
}

fn world(scene: &Scene, id: EntityId) -> Affine3A {
    let own = scene.transform(id).unwrap();
    let own = Affine3A::from_scale_rotation_translation(own.scale, own.rotation, own.translation);
    scene.parent(id).map_or(own, |p| world(scene, p) * own)
}

/// Where a clip puts the points of a skin, worked out from the rig alone.
fn bent(scene: &Scene, owner: EntityId, body: EntityId, clip: &str, time: f32) -> Vec<Vec3> {
    let skinned = scene.skin(body).unwrap();
    let rig = &scene.rig(skinned.rig).unwrap().rig;
    let skin = &rig.skins[skinned.skin as usize];
    let clip = &rig.clips[rig.clip_named(clip).unwrap() as usize];
    let mut poses: Vec<BonePose> = rig.bones.iter().map(|b| b.rest).collect();
    let mut morphs: Vec<f32> = rig.morphs.iter().map(|m| m.rest).collect();
    for channel in clip.channels() {
        let target = usize::from(channel.bone);
        if channel.property == Property::Weight {
            morphs[target] = channel.value(time)[0];
        } else {
            channel.apply(time, &mut poses[target]);
        }
    }
    let mut places: Vec<Affine3A> = Vec::new();
    for (bone, pose) in rig.bones.iter().zip(&poses) {
        let above = bone.parent.map_or(Affine3A::IDENTITY, |p| places[usize::from(p)]);
        places.push(above * pose.affine());
    }
    let mesh = scene.mesh(body).unwrap();
    let doc = MeshDocument::from(&**mesh.custom().unwrap());
    let mut points: Vec<Vec3> =
        doc.positions.as_chunks::<3>().0.iter().map(|p| Vec3::from_array(*p)).collect();
    for shift in &skin.ties.shifts {
        for (&point, &by) in shift.points.iter().zip(&shift.by) {
            points[point as usize] += by * morphs[usize::from(shift.morph)];
        }
    }
    let to_world = world(scene, owner);
    let bend = |(point, w): (&Vec3, &aether_core::asset::rig::PointWeights)| -> Vec3 {
        let part = |(bone, weight): (&u16, &u16)| {
            let bone = usize::from(*bone);
            let place = places[usize::from(skin.bones[bone])] * skin.binds[bone];
            place.transform_point3(*point) * (f32::from(*weight) / 65535.0)
        };
        to_world.transform_point3(w.bones.iter().zip(&w.weights).map(part).sum())
    };
    points.iter().zip(skin.ties.weights.iter()).map(bend).collect()
}

fn move_to(id: EntityId, x: f32) -> EngineCommand {
    EngineCommand::SetTransform { id, transform: Transform::from_translation(Vec3::X * x) }
}

#[test]
fn a_scene_makes_the_round_trip_without_loss() {
    let Some(mut room) = Room::new("round-trip") else { return };
    let original = room.look();
    let report = room.send();
    assert_eq!(report["conflicts"], json!([]));
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains("roughness stay in Blender"), "{warnings}");
    room.assert_settled();
    let scene = room.bus.scene();
    let [table, cube, arm, body, ball] =
        ["Table", "Box", "Arm", "Body", "Ball"].map(|n| room.named(n));
    // Everything is where it was, below its collection or parent.
    for (id, name) in [(table, "Table"), (cube, "Box"), (arm, "Arm"), (body, "Body")] {
        assert_near(&rows(world(scene, id)), &original["objects"][name]["matrix"], 2e-5, name);
    }
    assert_eq!(scene.parent(table), Some(room.named("Furniture")));
    assert_eq!(scene.parent(room.named("Small")), Some(room.named("Furniture")));
    assert_eq!(scene.parent(cube), Some(table));
    assert_eq!(scene.attachment(ball).unwrap().bone, 1);
    // The bevel is part of what is shown.
    let cube_mesh = scene.mesh(cube).unwrap();
    assert!(cube_mesh.custom().unwrap().face_count() > 6);

    // The same poses at the same time, with bones, shapes and places of their own.
    for (clip, frames) in [("Bend", [1, 6, 13]), ("Nod", [1, 4, 7])] {
        let theirs = room.step("poses", json!([clip, frames]));
        for (frame, theirs) in frames.iter().zip(theirs.as_array().unwrap()) {
            let time = (*frame as f32 - 1.0) / 24.0;
            let ours = bent(room.bus.scene(), arm, body, clip, time);
            let ours = json!(ours.iter().map(|p| p.to_array()).collect::<Vec<_>>());
            // A point with a weight of 0.8 counts fully in both programs.
            assert_near(&ours, theirs, 2e-3, &format!("{clip} at frame {frame}"));
        }
    }
    room.assert_settled();

    // A whole mesh written back is the same mesh.
    let children = room.bus.scene().children(table).unwrap().to_vec();
    let part = children.into_iter().find(|c| *c != cube && room.bus.scene().has_mesh(*c)).unwrap();
    let mesh = room.bus.scene().mesh(part).unwrap();
    let mut doc = MeshDocument::from(&**mesh.custom().unwrap());
    doc.positions[1] += 0.25;
    let mesh = Some(BMesh::try_from(&doc).unwrap().into());
    room.run(EngineCommand::SetMesh { id: part, mesh });
    assert_eq!(room.fetch()[0], 1);
    let now = room.look();
    let (old, new) = (&original["objects"]["Table"], &now["objects"]["Table"]);
    for key in ["matrix", "materials", "collections"] {
        assert_near(&new[key], &old[key], 1e-6, key);
    }
    for (key, count) in [("points", 8), ("faces", 3), ("smooth", 3), ("uv", 11), ("edges", 3)] {
        assert_eq!(new[key].as_array().unwrap().len(), count, "{key}: {}", new[key]);
    }
    let sum = |v: &Value| v.as_array().unwrap().iter().map(|p| p[1].as_f64().unwrap()).sum::<f64>();
    assert!((sum(&new["points"]) - sum(&old["points"]) - 0.25).abs() < 1e-5);
    assert_eq!(now["nodes"], original["nodes"], "no node was lost or added");
    room.assert_settled();
}

#[test]
fn edits_go_both_ways_and_conflicts_wait() {
    let Some(mut room) = Room::new("both-ways") else { return };
    room.send();
    let [table, cube, ball] = ["Table", "Box", "Ball"].map(|n| room.named(n));
    // Blender's own things stay, and Aether's own things stay.
    room.run(EngineCommand::SetBody { id: table, body: Some(Body::default()) });
    room.run(move_to(cube, 4.0));
    room.run(EngineCommand::Rename { id: cube, name: "Crate".into() });
    assert_eq!(room.fetch()[0], 1);
    let seen = room.look();
    let crate_ = &seen["objects"]["Crate"];
    assert_eq!((&crate_["modifiers"], &crate_["parent"]), (&json!(["BEVEL"]), &json!("Table")));
    assert_near(&rows(world(room.bus.scene(), cube)), &crate_["matrix"], 2e-5, "crate");
    room.user("bpy.data.objects['Table'].location.x = 9");
    assert_eq!(room.send()["changed"], 1);
    assert_eq!(room.bus.scene().transform(table).unwrap().translation.x, 9.0);
    assert!(room.bus.scene().body(table).is_some());
    room.assert_settled();

    // One undo takes back the whole exchange, and the next one brings it again.
    room.run(EngineCommand::Undo);
    assert_eq!(room.bus.scene().transform(table).unwrap().translation.x, 1.0);
    assert_eq!(room.send()["changed"], 1);
    room.assert_settled();

    // Both move the ball.
    room.run(move_to(ball, 1.0));
    room.user("bpy.data.objects['Ball'].location.x = 2");
    let report = room.send();
    assert_eq!(report["conflicts"][0]["field"], "transform", "{report}");
    assert_eq!(room.bus.scene().transform(ball).unwrap().translation.x, 1.0);
    assert_eq!(room.fetch()[0], 0);
    room.link.resolve(&mut room.bus, None, Side::Other, None).unwrap();
    assert_eq!(room.bus.scene().transform(ball).unwrap().translation.x, 2.0);
    room.assert_settled();
    room.run(move_to(ball, 3.0));
    room.user("bpy.data.objects['Ball'].location.x = 4");
    assert_eq!(room.send()["conflicts"].as_array().unwrap().len(), 1);
    room.step("resolve", json!(["", "aether"]));
    let place = json!(room.bus.scene().transform(ball).unwrap());
    assert_near(&place, &room.look()["objects"]["Ball"]["place"], 1e-5, "ball");
    room.assert_settled();

    // A copy is another object, and what is deleted goes on the other side as well.
    room.user(
        "ob = bpy.data.objects['Ball'].copy(); ob.name = 'Copy'\n\
         bpy.context.scene.collection.objects.link(ob)",
    );
    assert_eq!(room.send()["added"], 1);
    let copy = room.named("Copy");
    assert_eq!(room.named("Ball"), ball);
    room.run(EngineCommand::Delete { id: copy });
    room.user("bpy.data.objects.remove(bpy.data.objects['Ball'])");
    assert_eq!(room.fetch()[0], 1);
    assert_eq!(room.send()["removed"], 1);
    assert!(!room.bus.scene().contains(ball));
    assert!(room.look()["objects"].get("Copy").is_none());
    room.assert_settled();
}

#[test]
fn clips_and_new_things_from_aether_arrive_in_blender() {
    let Some(mut room) = Room::new("from-aether") else { return };
    room.send();
    let [arm, body] = ["Arm", "Body"].map(|n| room.named(n));
    let id = room.bus.scene().animator(arm).unwrap().rig;
    // Everything in one clip moves faster.
    let mut rig = (*room.bus.scene().rig(id).unwrap().rig).clone();
    let bend = rig.clip_named("Bend").unwrap() as usize;
    let mut channels = rig.clips[bend].channels().to_vec();
    channels.iter_mut().flat_map(|c| &mut c.times).for_each(|t| *t *= 0.5);
    rig.clips[bend] = aether_core::asset::rig::Clip::new("Bend", channels);
    room.run(EngineCommand::SetRig { id, rig: rig.into() });
    let red = Material { base_color: Vec3::X, ..Default::default() };
    let cube = EntityDesc::mesh(Primitive::Cube, red).named("Cube");
    room.run(EngineCommand::spawn(cube));
    let [count, warnings] = room.fetch().as_array().unwrap().clone().try_into().unwrap();
    assert_eq!(count, 1);
    assert!(warnings.to_string().contains("before Aether"), "{warnings}");
    let theirs = room.step("poses", json!(["Bend", [1, 4, 7]]));
    for (frame, theirs) in [1.0_f32, 4.0, 7.0].iter().zip(theirs.as_array().unwrap()) {
        let ours = bent(room.bus.scene(), arm, body, "Bend", (frame - 1.0) / 24.0);
        let ours = json!(ours.iter().map(|p| p.to_array()).collect::<Vec<_>>());
        assert_near(&ours, theirs, 2e-3, &format!("frame {frame}"));
    }
    room.assert_settled();

    assert_eq!(room.fetch()[0], 0);
    assert!(room.step("fetch", json!("all"))[0].as_u64().unwrap() >= 2);
    let seen = room.look();
    assert_eq!(seen["objects"]["Cube"]["faces"].as_array().unwrap().len(), 12);
    assert_eq!(seen["objects"]["Cube"]["materials"].as_array().unwrap().len(), 1);
    room.assert_settled();
    room.user("bpy.data.objects['Cube'].location.z = 2");
    room.send();
    let cube = room.named("Cube");
    assert_eq!(room.bus.scene().transform(cube).unwrap().translation.y, 2.0);

    // The shape of something with modifiers comes beside it.
    let crate_ = room.named("Box");
    let mesh = room.bus.scene().mesh(crate_).unwrap();
    let mut doc = MeshDocument::from(&**mesh.custom().unwrap());
    doc.positions[0] += 0.5;
    let mesh = Some(BMesh::try_from(&doc).unwrap().into());
    room.run(EngineCommand::SetMesh { id: crate_, mesh });
    room.fetch();
    let seen = room.look();
    assert_eq!(seen["objects"]["Box"]["faces"].as_array().unwrap().len(), 6);
    assert_eq!(seen["objects"]["Box (Aether)"]["skip"], true);
    room.assert_settled();
}

/// The direction in which a light or camera looks, in the world of Aether.
fn ahead(scene: &Scene, name: &str, room: &Room) -> Vec3 {
    world(scene, room.named(name)).transform_vector3(Vec3::NEG_Z).normalize()
}

#[test]
fn lights_and_cameras_make_the_round_trip() {
    let Some(mut room) = Room::new("lamps") else { return };
    room.user(
        "from mathutils import Euler, Matrix\n\
         def add(name, data, parent=None):\n\
         \x20   ob = bpy.data.objects.new(name, data)\n\
         \x20   bpy.context.scene.collection.objects.link(ob)\n\
         \x20   ob.parent = parent\n\
         \x20   return ob\n\
         sun = bpy.data.lights.new('Sun', 'SUN'); sun.energy = 3\n\
         add('Sun', sun).rotation_euler = (0.4, 0.3, 0.2)\n\
         spot = bpy.data.lights.new('Spot', 'SPOT'); spot.energy = 500\n\
         spot.color = (1, 0.5, 0.25); spot.spot_size = 0.6; spot.spot_blend = 0.3\n\
         spot.use_custom_distance = True; spot.cutoff_distance = 12\n\
         spot.shadow_soft_size = 0.5; sun.use_shadow = False\n\
         lamp = add('Spot', spot); lamp.location = (1, 2, 3); lamp.rotation_euler = (1, 0, 0.5)\n\
         lamp.scale = (1, 2, 3)\n\
         shade = add('Shade', None, lamp); shade.location = (0.1, 0.2, -1)\n\
         shade.rotation_euler = (0.2, 0.5, 0.1); shade.scale = (1, 2, 0.5)\n\
         eye = bpy.data.cameras.new('Eye'); eye.lens = 35; eye.clip_start = 0.25\n\
         eye.dof.use_dof = True\n\
         camera = add('Eye', eye, lamp); camera.location = (0, -5, 1)\n\
         camera.rotation_euler = (1.2, 0, 0.1)\n\
         add('Flash', bpy.data.lights.new('Flash', 'POINT'), camera)",
    );
    let seen = room.look();
    let report = room.send();
    assert_eq!(report["conflicts"], json!([]));
    assert!(!report["warnings"].to_string().contains("Spot"), "{report}");
    let [sun, spot, eye, flash] = ["Sun", "Spot", "Eye", "Flash"].map(|n| room.named(n));
    let scene = room.bus.scene();
    let light = |id| scene.describe(id).unwrap().light.unwrap();
    assert_eq!((light(sun).kind, light(sun).intensity), (LightKind::Directional, 3.0));
    let lamp = light(spot);
    let LightKind::Spot { range, angle_degrees, blend } = lamp.kind else { panic!("{lamp:?}") };
    assert_eq!(range, 12.0);
    assert_eq!((lamp.radius, lamp.casts_shadow, light(sun).casts_shadow), (0.5, true, false));
    assert!((angle_degrees - 0.6f32.to_degrees()).abs() < 1e-4 && (blend - 0.3).abs() < 1e-6);
    assert!((lamp.intensity - 500.0 / (4.0 * std::f32::consts::PI)).abs() < 1e-3);
    assert!(lamp.color.abs_diff_eq(Vec3::new(1.0, 0.5, 0.25), 1e-6));
    let camera = scene.describe(eye).unwrap().camera.unwrap();
    // 35 mm on a film of 36 mm at 16:9.
    let fov = 2.0 * (18.0f32 / 35.0 * 9.0 / 16.0).atan().to_degrees();
    assert!((camera.fov_y_degrees - fov).abs() < 1e-3, "{camera:?}");
    assert_eq!((camera.near, camera.far, camera.ortho_height), (0.25, Some(1000.0), None));
    // They look where they look in Blender, and what hangs on them is where it was.
    for name in ["Sun", "Spot", "Shade", "Eye", "Flash"] {
        let ours = rows(world(scene, room.named(name)));
        assert_near(&ours, &seen["objects"][name]["matrix"], 2e-5, name);
    }
    for name in ["Sun", "Spot", "Eye"] {
        let theirs: Vec<f32> =
            serde_json::from_value(seen["objects"][name]["ahead"].clone()).unwrap();
        let ours = ahead(scene, name, &room);
        assert!(ours.abs_diff_eq(Vec3::from_slice(&theirs), 1e-5), "{name}: {ours} {theirs:?}");
    }
    room.assert_settled();

    // Edits of nothing but the settings go both ways, and what Aether does not know stays.
    room.user(
        "sun = bpy.data.lights['Sun']; sun.energy = 5; sun.use_shadow = True\n\
         bpy.data.cameras['Eye'].lens = 50",
    );
    assert_eq!(room.send()["changed"], 2);
    assert_eq!(room.bus.scene().describe(sun).unwrap().light.unwrap().intensity, 5.0);
    let kind = LightKind::Spot { range: 6.0, angle_degrees: 90.0, blend: 0.3 };
    let new = Light { intensity: 20.0, color: Vec3::Y, kind, casts_shadow: false, radius: 0.25 };
    room.run(EngineCommand::SetLight { id: spot, light: Some(new) });
    let wide = Camera { fov_y_degrees: 70.0, near: 0.5, ..Camera::default() };
    room.run(EngineCommand::SetCamera { id: eye, camera: Some(wide) });
    let place = Transform {
        translation: Vec3::new(3.0, 1.0, 2.0),
        rotation: aether_core::glam::Quat::from_rotation_y(0.4),
        scale: Vec3::ONE,
    };
    room.run(EngineCommand::SetTransform { id: spot, transform: place });
    room.run(EngineCommand::SetLight { id: flash, light: Some(Light::SUN) });
    assert_eq!(room.fetch()[0], 3);
    let now = room.look();
    let data = |name: &str, key: &str| now["objects"][name]["data"][key].clone();
    assert_eq!(data("Spot", "type"), "SPOT");
    let angle = 90f64.to_radians();
    assert_near(&data("Spot", "spot"), &json!([angle, 0.3]), 1e-6, "angle and blend");
    assert_near(&data("Spot", "energy"), &json!(80.0 * std::f64::consts::PI), 1e-3, "energy");
    assert_near(&data("Spot", "color"), &json!([0, 1, 0]), 1e-6, "color");
    assert_near(&data("Spot", "distance"), &json!(6.0), 1e-6, "range");
    assert_eq!(data("Spot", "shadow"), json!([false, 0.25]));
    assert_eq!(data("Sun", "shadow")[0], true);
    assert_eq!(data("Flash", "type"), "SUN");
    assert_near(&data("Flash", "energy"), &json!(3.5), 1e-6, "sun");
    let lens = 18.0 * 9.0 / 16.0 / 35f64.to_radians().tan();
    assert_near(&data("Eye", "lens"), &json!(lens), 1e-3, "lens");
    assert_near(&data("Eye", "near"), &json!(0.5), 1e-6, "near");
    assert_eq!(data("Eye", "dof"), true);
    for name in ["Spot", "Shade", "Eye", "Flash"] {
        let ours = rows(world(room.bus.scene(), room.named(name)));
        assert_near(&ours, &now["objects"][name]["matrix"], 2e-5, name);
    }
    room.assert_settled();

    // Lights and cameras that were made in Aether become real ones.
    let entity = EntityDesc { light: Some(Light::POINT), ..EntityDesc::empty("Bulb").at(place) };
    room.run(EngineCommand::spawn(entity));
    let entity = EntityDesc { camera: Some(wide), ..EntityDesc::empty("View").at(place) };
    room.run(EngineCommand::spawn(entity));
    room.step("fetch", json!("all"));
    let now = room.look();
    assert_eq!(now["objects"]["Bulb"]["data"]["type"], "POINT");
    assert_near(&now["objects"]["View"]["data"]["near"], &json!(0.5), 1e-6, "near");
    let theirs: Vec<f32> = serde_json::from_value(now["objects"]["View"]["ahead"].clone()).unwrap();
    let ours = ahead(room.bus.scene(), "View", &room);
    assert!(ours.abs_diff_eq(Vec3::from_slice(&theirs), 1e-5));
    room.assert_settled();

    // The live link notices the settings as well.
    room.step("live", json!(1.0));
    room.user("bpy.data.lights['Sun'].energy = 7");
    room.step("live", json!(1.5));
    assert_eq!(room.bus.scene().describe(sun).unwrap().light.unwrap().intensity, 7.0);
    room.user("bpy.data.objects.remove(bpy.data.objects['Sun'])");
    assert_eq!(room.send()["removed"], 1);
    assert!(!room.bus.scene().contains(sun));
    room.assert_settled();
}

/// Objects of Blender are only one thing, so the light of a mesh is a child of it there.
#[test]
fn lights_on_other_objects_are_children_in_blender() {
    let Some(mut room) = Room::new("parts") else { return };
    room.send();
    let count = room.bus.scene().records().len();
    let [ball, table] = ["Ball", "Table"].map(|n| room.named(n));
    let kind = LightKind::Spot { range: 7.0, angle_degrees: 40.0, blend: 0.25 };
    let light = Light { intensity: 9.0, kind, ..Light::POINT };
    room.run(EngineCommand::SetLight { id: ball, light: Some(light) });
    room.run(EngineCommand::SetLight { id: table, light: Some(Light::POINT) });
    let eye = Camera { far: Some(40.0), ..Camera::default() };
    room.run(EngineCommand::SetCamera { id: ball, camera: Some(eye) });
    let answer = room.fetch();
    assert_eq!(answer[1], json!([]));
    let now = room.look();
    let of_ball = &now["objects"]["Lamp of Ball"];
    assert_eq!((&of_ball["parent"], &of_ball["data"]["type"]), (&json!("Ball"), &json!("SPOT")));
    assert_eq!(now["objects"]["Camera of Ball"]["data"]["far"], 40.0);
    // It shines where it shines here, also on a bone and with another scale.
    for (name, part) in [("Ball", "Lamp of Ball"), ("Table", "Lamp of Table")] {
        let theirs: Vec<f32> =
            serde_json::from_value(now["objects"][part]["ahead"].clone()).unwrap();
        let attachment = room.bus.scene().attachment(room.named(name));
        if attachment.is_none() {
            let ours = ahead(room.bus.scene(), name, &room);
            assert!(ours.abs_diff_eq(Vec3::from_slice(&theirs), 1e-5), "{name}: {ours} {theirs:?}");
        }
    }
    room.assert_settled();

    // Its settings are those of the entity.
    room.user("bpy.data.objects['Lamp of Ball'].data.spot_blend = 0.5");
    assert_eq!(room.send()["changed"], 1);
    let of = |room: &Room, id| room.bus.scene().describe(id).unwrap();
    let kind = LightKind::Spot { range: 7.0, angle_degrees: 40.0, blend: 0.5 };
    assert_eq!(of(&room, ball).light.map(|l| l.kind), Some(kind));
    assert_eq!(room.bus.scene().records().len(), count);

    // A copy of both belongs to the copy.
    room.user(
        "ball = bpy.data.objects['Ball']; lamp = bpy.data.objects['Lamp of Ball']\n\
         copy = ball.copy(); copy.name = 'Second'; other = lamp.copy(); other.parent = copy\n\
         for ob in (copy, other): bpy.context.scene.collection.objects.link(ob)",
    );
    assert_eq!(room.send()["added"], 1);
    let second = room.named("Second");
    assert!(of(&room, second).light.is_some() && of(&room, ball).light.is_some());
    room.assert_settled();

    // Deleting it on either side deletes it on the other.
    room.user("bpy.data.objects.remove(bpy.data.objects['Camera of Ball'])");
    room.send();
    assert_eq!(of(&room, ball).camera, None);
    room.run(EngineCommand::SetLight { id: table, light: None });
    room.fetch();
    assert!(room.look()["objects"].get("Lamp of Table").is_none());
    room.assert_settled();

    // Moved away from its owner, it is an object of its own.
    room.user("bpy.data.objects['Lamp of Ball'].location.x = 1");
    let report = room.send();
    assert_eq!((&report["added"], &report["conflicts"]), (&json!(1), &json!([])), "{report}");
    assert_eq!(of(&room, ball).light, None);
    let lamp = room.named("Lamp of Ball");
    assert_eq!(room.bus.scene().parent(lamp), Some(ball));
    room.assert_settled();
}

/// Where a bone or entity is at a time of the clips that play, worked out from the keys alone.
fn world_at(scene: &Scene, id: EntityId, time: f32) -> Affine3A {
    let own = scene.transform(id).unwrap().affine();
    let Some(parent) = scene.parent(id) else { return own };
    let above = world_at(scene, parent, time);
    let Some(hangs) = scene.attachment(id) else { return above * own };
    let rig = &scene.rig(hangs.rig).unwrap().rig;
    let mut poses: Vec<BonePose> = rig.bones.iter().map(|b| b.rest).collect();
    if let Some(clip) = scene.animator(parent).unwrap().clip {
        let channels = rig.clips[clip as usize].channels().iter();
        for c in channels.filter(|c| c.property.is_place()) {
            c.apply(time, &mut poses[usize::from(c.bone)]);
        }
    }
    let (mut place, mut bone) = (Affine3A::IDENTITY, Some(hangs.bone));
    while let Some(b) = bone {
        place = poses[usize::from(b)].affine() * place;
        bone = rig.bones[usize::from(b)].parent;
    }
    above * place * own
}

/// The value of a setting at a time of the clip that plays.
fn setting_at(scene: &Scene, id: EntityId, property: Property, time: f32) -> Option<[f32; 4]> {
    let hangs = scene.attachment(id)?;
    let clip = scene.animator(scene.parent(id)?)?.clip?;
    let clip = &scene.rig(hangs.rig)?.rig.clips[clip as usize];
    let channel = clip.channels().iter().find(|c| c.property == property)?;
    let value = channel.value(time);
    Some(std::array::from_fn(|i| value.get(i).copied().unwrap_or(0.0)))
}

const MOVING: &str = "\
from mathutils import Euler
scene = bpy.context.scene
scene.frame_start, scene.frame_end = 1, 25
def add(name, data, parent=None):
    ob = bpy.data.objects.new(name, data); scene.collection.objects.link(ob)
    ob.parent = parent
    return ob
def keys(thing, path, *values):
    for frame, value in values:
        setattr(thing, path, value); thing.keyframe_insert(path, frame=frame)
table = bpy.data.objects['Table']
data = bpy.data.lights.new('Spot', 'SPOT'); spot = add('Spot', data, table)
spot.rotation_euler = (1, 0, 0.5)
keys(spot, 'location', (1, (1, 2, 3)), (13, (2, 2, 1)), (20, (0, 0, 5)))
keys(spot, 'rotation_euler', (1, (1, 0, 0.5)), (20, (0, 1, 2)))
keys(data, 'energy', (1, 100), (20, 500))
keys(data, 'spot_size', (1, 0.5), (20, 1.5))
keys(data, 'color', (1, (1, 1, 1)), (20, (1, 0.5, 0)))
for shape in ('SQUARE', 'RECTANGLE', 'DISK', 'ELLIPSE'):
    area = bpy.data.lights.new(shape, 'AREA'); area.shape = shape; area.energy = 50
    area.size, area.size_y = 2, 0.5
    add(shape, area).location = (3, 2, 1)
flat = bpy.data.cameras.new('Flat'); flat.type = 'ORTHO'
keys(flat, 'ortho_scale', (1, 4), (20, 8)); keys(flat, 'clip_end', (1, 50), (20, 90))
add('Flat', flat).location = (0, -5, 0)
cart = add('Cart', None); keys(cart, 'location', (1, (0, 0, 0)), (20, (4, 0, 1)))
rider = add('Rider', bpy.data.lights.new('Rider', 'POINT'), cart); rider.location = (0, 0, 2)
watch = add('Watch', bpy.data.cameras.new('Watch')); watch.location = (5, -5, 5)
track = watch.constraints.new('TRACK_TO'); track.target = cart
track.track_axis, track.up_axis = 'TRACK_NEGATIVE_Z', 'UP_Y'
hand = add('Hand', bpy.data.lights.new('Hand', 'POINT'), bpy.data.objects['Arm'])
hand.parent_type, hand.parent_bone = 'BONE', 'Lower'
hand.location = (0, 0.5, 0)
drive = bpy.data.lights.new('Driven', 'POINT'); add('Driven', drive)
drive.driver_add('energy').driver.expression = '10 + frame'
scene.frame_set(1)";

#[test]
fn moving_lights_and_cameras_make_the_round_trip() {
    let Some(mut room) = Room::new("moving") else { return };
    room.user(MOVING);
    let report = room.send();
    assert_eq!(report["conflicts"], json!([]));
    let names = ["Spot", "Flat", "Rider", "Watch", "Hand", "Driven"];
    let frames = [1, 5, 13, 20];
    let compare = |room: &mut Room| {
        let seen = room.step("at", json!([names, frames]));
        for (i, frame) in frames.iter().enumerate() {
            let (scene, time) = (room.bus.scene(), (*frame - 1) as f32 / 24.0);
            for name in names {
                let (id, theirs) = (room.named(name), &seen[i][name]);
                // Carts and other things stay at their start, so lamps make the whole movement.
                let ours = rows(world_at(scene, id, time));
                assert_near(&ours, &theirs["matrix"], 2e-3, &format!("{name} at {frame}"));
                let near = |property, value: f64| {
                    let Some(v) = setting_at(scene, id, property, time) else { return false };
                    let most = 1e-3 * value.abs().max(1.0);
                    assert!((f64::from(v[0]) - value).abs() < most, "{name}: {v:?} {value}");
                    true
                };
                let data = |k: &str| theirs["data"][k].as_f64().unwrap();
                let round = 4.0 * std::f64::consts::PI;
                match name {
                    "Spot" => {
                        assert!(near(Property::LightIntensity, data("energy") / round));
                        let angle = theirs["data"]["spot"][0].as_f64().unwrap().to_degrees();
                        assert!(near(Property::LightAngle, angle));
                        assert!(setting_at(scene, id, Property::LightBlend, time).is_none());
                    }
                    "Driven" => assert!(near(Property::LightIntensity, data("energy") / round)),
                    "Flat" => {
                        assert!(near(Property::CameraHeight, data("scale") * 9.0 / 16.0));
                        assert!(near(Property::CameraFar, data("far")));
                    }
                    _ => {}
                }
            }
        }
    };
    compare(&mut room);
    let scene = room.bus.scene();
    assert!(scene.attachment(room.named("Hand")).is_some());
    for (name, width, height, round) in [
        ("SQUARE", 2.0, 2.0, false),
        ("RECTANGLE", 2.0, 0.5, false),
        ("DISK", 2.0, 2.0, true),
        ("ELLIPSE", 2.0, 0.5, true),
    ] {
        let light = scene.describe(room.named(name)).unwrap().light.unwrap();
        let LightKind::Area { width: w, height: h, round: r, .. } = light.kind else {
            panic!("{light:?}")
        };
        assert_eq!((w, h, r), (width, height, round), "{name}");
    }
    room.assert_settled();

    // Which frame is shown says nothing about the scene.
    room.user("bpy.context.scene.frame_set(9)");
    room.assert_settled();
    room.user("bpy.context.scene.frame_set(1)");

    // Other keys follow.
    room.user(
        "data = bpy.data.objects['Spot'].data; data.energy = 900\n\
         data.keyframe_insert('energy', frame=20); bpy.context.scene.frame_set(1)",
    );
    let report = room.send();
    assert_eq!((&report["changed"], &report["conflicts"]), (&json!(1), &json!([])), "{report}");
    compare(&mut room);
    room.assert_settled();

    // Edits of a clip here become keys there.
    let spot = room.named("Spot");
    let rig = room.bus.scene().attachment(spot).unwrap().rig;
    let mut new = (*room.bus.scene().rig(rig).unwrap().rig).clone();
    let mut channels = new.clips[0].channels().to_vec();
    for c in &mut channels {
        match c.property {
            Property::Translation => c.values.iter_mut().skip(3).step_by(3).for_each(|x| *x += 1.0),
            Property::LightIntensity => c.values.iter_mut().for_each(|v| *v *= 2.0),
            _ => {}
        }
    }
    let name = new.clips[0].name.clone();
    new.clips[0] = aether_core::asset::rig::Clip::new(name, channels);
    room.run(EngineCommand::SetRig { id: rig, rig: new.into() });
    let answer = room.fetch();
    assert_eq!(answer[0], 1);
    assert!(answer[1].to_string().contains("the old one is kept as"), "{answer}");
    compare(&mut room);
    // Its first keys are also where it is without the clip, which only Blender knows.
    assert_eq!(room.send()["conflicts"], json!([]));
    compare(&mut room);
    room.assert_settled();

    // A place that comes from keys is not overwritten.
    let transform = Transform::from_translation(Vec3::X);
    room.run(EngineCommand::SetTransform { id: spot, transform });
    let answer = room.fetch();
    assert!(answer[1].to_string().contains("Spot: it follows its keys"), "{answer}");

    // Without keys, nothing is left of the movement.
    room.user("bpy.data.objects['Flat'].data.animation_data_clear()");
    let flat = room.named("Flat");
    let holder = room.bus.scene().parent(flat).unwrap();
    room.send();
    assert!(!room.bus.scene().contains(holder) && room.bus.scene().attachment(flat).is_none());
}

/// Playing and scrubbing are no edits.
#[test]
fn the_live_link_stays_calm_while_time_passes() {
    let Some(mut room) = Room::new("calm") else { return };
    room.user(MOVING);
    room.step("live", json!(3.0));
    let edits = room.bus.edits();
    for frame in [7, 14] {
        room.user(&format!("bpy.context.scene.frame_set({frame})"));
        let said = room.step("live", json!(1.0));
        assert_eq!(room.bus.edits(), edits, "{said}");
    }
    room.user("bpy.data.objects['Hand'].data.energy = 77");
    room.step("live", json!(1.5));
    let hand = room.bus.scene().describe(room.named("Hand")).unwrap().light.unwrap();
    assert!((hand.intensity - 77.0 / (4.0 * std::f32::consts::PI)).abs() < 1e-3);

    // A clip that was edited here arrives, and the two sides come to rest.
    let spot = room.named("Spot");
    let rig = room.bus.scene().attachment(spot).unwrap().rig;
    let mut new = (*room.bus.scene().rig(rig).unwrap().rig).clone();
    let mut channels = new.clips[0].channels().to_vec();
    let light = channels.iter_mut().find(|c| c.property == Property::LightIntensity).unwrap();
    light.values.iter_mut().for_each(|v| *v *= 2.0);
    let name = new.clips[0].name.clone();
    new.clips[0] = aether_core::asset::rig::Clip::new(name, channels);
    room.run(EngineCommand::SetRig { id: rig, rig: new.into() });
    room.step("live", json!(3.0));
    let light = room.bus.scene().describe(spot).unwrap().light.unwrap();
    assert!((light.intensity - 200.0 / (4.0 * std::f32::consts::PI)).abs() < 1e-2, "{light:?}");
    let edits = room.bus.edits();
    room.step("live", json!(1.5));
    assert_eq!(room.bus.edits(), edits);
}

/// Blender's own `.glb` files bring lights and cameras, also those that move.
#[test]
fn glb_files_from_blender_bring_lights_and_cameras() {
    let Some(mut room) = Room::new("glb-lamps") else { return };
    let file = room.folder.join("lamps.glb");
    room.user(&format!(
        "bpy.ops.wm.read_factory_settings(use_empty=True)\n\
         scene = bpy.context.scene\n\
         sun = bpy.data.lights.new('Sun', 'SUN'); sun.energy = 3\n\
         bulb = bpy.data.lights.new('Bulb', 'POINT'); bulb.energy = 100\n\
         eye = bpy.data.cameras.new('Eye'); eye.clip_start = 0.25\n\
         for name, data in (('Sun', sun), ('Bulb', bulb), ('Eye', eye)):\n\
         \x20   ob = bpy.data.objects.new(name, data); scene.collection.objects.link(ob)\n\
         \x20   ob.rotation_euler = (0.4, 0.3, 0.2)\n\
         ob.keyframe_insert('location', frame=1); ob.location.x = 4\n\
         ob.keyframe_insert('location', frame=20); scene.frame_set(1)\n\
         bpy.ops.export_scene.gltf(filepath={}, export_lights=True, export_cameras=True)",
        json!(file)
    ));
    let seen = room.look();
    let data = std::fs::read(&file).unwrap();
    let command = interchange::import_glb(room.bus.scene(), &data, "file").unwrap();
    room.run(command);
    let scene = room.bus.scene();
    let light = |name: &str| scene.describe(room.named(name)).unwrap().light.unwrap();
    assert!((light("Sun").intensity - 3.0).abs() < 1e-3, "{:?}", light("Sun"));
    let bulb = 100.0 / (4.0 * std::f32::consts::PI);
    assert!((light("Bulb").intensity - bulb).abs() < 1e-3, "{:?}", light("Bulb"));
    let eye = scene.describe(room.named("Eye")).unwrap();
    assert!((eye.camera.unwrap().near - 0.25).abs() < 1e-6);
    // The one that moves hangs on the bone that moves it.
    assert!(eye.attachment.is_some());
    for name in ["Sun", "Eye"] {
        let theirs: Vec<f32> =
            serde_json::from_value(seen["objects"][name]["ahead"].clone()).unwrap();
        let place = scene.world_transform(room.named(name)).unwrap();
        let ours = place.transform_vector3(Vec3::NEG_Z).normalize();
        assert!(ours.abs_diff_eq(Vec3::from_slice(&theirs), 1e-4), "{name}: {ours} {theirs:?}");
    }
}

/// The colours of the only image of the scene, the top row first.
fn colours(scene: &Scene) -> Vec<u8> {
    let (_, image) = scene.images().next().unwrap();
    let pixels = image.file.decode().unwrap();
    pixels.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()
}

#[test]
fn textures_and_new_bones_are_the_same_on_both_sides() {
    let Some(mut room) = Room::new("bones") else { return };
    let grain = room.step("pixels", json!("Grain"));
    room.send();
    assert_eq!(json!(colours(room.bus.scene())), grain);
    // An image from Blender that changes there arrives with its new colours.
    room.user("image = bpy.data.images['Grain']; image.pixels[0] = 1.0; image.update()");
    let report = room.send();
    assert_eq!((&report["changed"], room.bus.scene().images().count()), (&json!(1), 1));
    let painted = room.step("pixels", json!("Grain"));
    assert_ne!(painted, grain);
    assert_eq!(json!(colours(room.bus.scene())), painted);
    room.assert_settled();

    // A skeleton that was made in Aether, with a mesh and a clip.
    let run = |room: &mut Room, command: Value| {
        let command = serde_json::from_value(command).unwrap();
        room.bus.dispatch(CommandSource::Editor, command).unwrap()
    };
    let crane = room.bus.dispatch(
        CommandSource::Editor,
        EngineCommand::spawn(EntityDesc::empty("Crane").at(Transform::from_translation(Vec3::Z))),
    );
    let crane = crane.unwrap().created[0];
    let rig = run(
        &mut room,
        json!({"type": "create_rig", "name": "Crane", "bones": [
            {"name": "Base", "rotation": [0, 0, 0, 1]},
            {"name": "Hook", "parent": 0, "translation": [0, 1, 0], "rotation": [0, 0, 0, 1]}]}),
    );
    let rig = rig.rigs[0];
    run(
        &mut room,
        json!({"type": "edit_clips", "id": rig, "edits": [
            {"edit": "add_clip", "name": "Lift"},
            {"edit": "set_keys", "clip": 0, "time": 0.0,
             "bones": [{"bone": 1, "rotation": [0, 0, 0, 1]}]},
            {"edit": "set_keys", "clip": 0, "time": 0.5,
             "bones": [{"bone": 1, "rotation": [0, 0, 0.6, 0.8]}]}]}),
    );
    room.run(EngineCommand::SetAnimator { id: crane, animator: Some(Animator::new(rig)) });
    room.step("fetch", json!("all"));
    let bones = room.step("bones", json!("Crane"));
    assert_near(&bones["Base"], &json!([null, 0, 0, 1]), 1e-5, "base");
    assert_near(&bones["Hook"], &json!(["Base", 0, 1, 1]), 1e-5, "hook");
    let actions = room.look()["actions"].to_string();
    assert!(actions.contains("Lift"), "{actions}");
    room.assert_settled();
}

#[test]
fn the_live_link_follows_without_echo() {
    let Some(mut room) = Room::new("live") else { return };
    room.step("live", json!(3.0));
    let table = room.named("Table");
    let edits = room.bus.edits();
    let said = room.step("live", json!(1.5));
    assert_eq!(room.bus.edits(), edits, "nothing changed, so nothing happens: {said}");
    room.user("bpy.data.objects['Table'].location.x = 7");
    room.step("live", json!(1.5));
    assert_eq!(room.bus.scene().transform(table).unwrap().translation.x, 7.0);
    let part = room.named("Body");
    let before = room.bus.scene().mesh(part).unwrap().stamp();
    room.user("bpy.data.objects['Body'].data.shape_keys.key_blocks[0].data[0].co.x = -1");
    room.step("live", json!(1.5));
    assert_ne!(room.bus.scene().mesh(part).unwrap().stamp(), before);

    room.run(move_to(table, 3.0));
    let said = room.step("live", json!(2.5));
    let seen = room.look();
    assert_near(&seen["objects"]["Table"]["matrix"][3], &json!(3.0), 1e-5, "table");
    let edits = room.bus.edits();
    room.step("live", json!(1.5));
    assert_eq!(room.bus.edits(), edits, "{said}");
    room.assert_settled();
}

#[test]
fn a_package_in_a_file_says_the_same() {
    let Some(mut room) = Room::new("file") else { return };
    let file = room.folder.join("room.aetherlink");
    room.step("save", json!(file));
    let package = aether_interchange::link::Package::read(&std::fs::read(file).unwrap()).unwrap();
    let choices = aether_interchange::link::Choices::new();
    let report = room.link.receive(&mut room.bus, package.into(), &choices, None, None).unwrap();
    assert!(report.added > 5 && report.conflicts.is_empty(), "{report:?}");
    room.assert_settled();
}

/// Needs the add-on in a Blender of its own, so it installs one into a new folder of settings.
#[test]
fn closed_files_are_read_by_blender_in_the_background() {
    let Some(mut room) = Room::new("closed") else { return };
    let file = room.folder.join("room.blend");
    let save = |room: &mut Room| {
        let path = json!(file).to_string();
        room.user(&format!("bpy.ops.wm.save_as_mainfile(filepath={path})"));
    };
    let program = PathBuf::from(std::env::var_os("AETHER_BLENDER").unwrap());
    room.link.set_program(&program).unwrap();
    room.scene_file = Some(room.folder.join("scene.aether"));
    let read = |room: &mut Room| {
        let start = Instant::now();
        while room.link.sources().is_reading().is_some() {
            room.link.update(&mut room.bus, room.scene_file.as_deref(), None, false);
            assert!(start.elapsed().as_secs() < 90, "Blender does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
        room.link.error().map(str::to_owned)
    };
    if std::env::var_os("BLENDER_USER_RESOURCES").is_none() {
        eprintln!("SKIPPED: BLENDER_USER_RESOURCES names no folder with the add-on");
        return;
    }

    // Without IDs, nothing could be found again.
    save(&mut room);
    room.link.open(&file).unwrap();
    let error = read(&mut room).unwrap();
    assert!(error.contains("press Send to Aether once"), "{error}");
    assert_eq!(room.bus.scene().links().count(), 0);

    room.send();
    save(&mut room);
    let table = room.named("Table");
    room.user("bpy.data.objects['Table'].location.x = 6");
    save(&mut room);
    room.link.open(&file).unwrap();
    assert_eq!(read(&mut room), None);
    assert_eq!(room.bus.scene().transform(table).unwrap().translation.x, 6.0);
    let source = room.bus.scene().links().next().unwrap().1.link.source.clone().unwrap();
    assert_eq!((source.path.as_str(), source.hash.len()), ("room.blend", 64));
    room.assert_settled();
}

/// Everything that can move a light besides its own keys, and a box that follows something.
const DRIVEN: &str = "\
lit = add('Strip', bpy.data.lights.new('Strip', 'POINT'))
keys(lit, 'location', (1, (0, 1, 0)), (25, (3, 1, 2)))
slide = lit.animation_data.action; slide.name = 'Slide'
lit.animation_data.action = None
track = lit.animation_data.nla_tracks.new(); track.name = 'Moves'
track.strips.new('Slide', 1, slide)
if hasattr(track.strips[0], 'action_slot'):
    track.strips[0].action_slot = slide.slots[0]
both = add('Both', bpy.data.lights.new('Both', 'SPOT')); both.location = (1, 1, 1)
keys(both, 'rotation_euler', (1, (0, 0, 0)), (25, (1, 0, 1)))
keys(both.data, 'energy', (1, 20), (25, 40))
both.animation_data.action.name = 'Spin'
c = both.constraints.new('COPY_LOCATION'); c.target = cart; c.use_offset = True
twin = add('Twin', watch.data)
twin.constraints.new('LIMIT_LOCATION').use_max_x = True; twin.location = (2, 2, 2)
follower = add('Follower', bpy.data.meshes.new('Follower')); follower.location = (0, 3, 0)
c = follower.constraints.new('COPY_LOCATION'); c.target = bpy.data.objects['Table']
warm = bpy.data.lights.new('Warm', 'POINT'); add('Warm', warm); keys(warm, 'energy', (1, 5), (25, 50))
if hasattr(warm, 'use_temperature'):
    warm.use_temperature = True; warm.temperature = 3000
bpy.context.view_layer.update()";

#[test]
fn movement_is_taken_over_and_given_back() {
    let Some(mut room) = Room::new("driven") else { return };
    room.user(&format!("{MOVING}\n{DRIVEN}"));
    assert_eq!(room.send()["conflicts"], json!([]));
    let names = ["Watch", "Rider", "Driven", "Strip", "Both", "Twin", "Follower", "Warm"];
    let lamps = ["Watch", "Rider", "Driven", "Strip", "Both"];
    let frames = [1, 5, 13, 25];
    let by = |room: &Room, name: &str| room.bus.scene().driven(room.named(name)).cloned();
    for (name, want) in [
        ("Watch", "Track To (Cart)"),
        ("Rider", "Parent (Cart)"),
        ("Driven", "Driver of energy"),
        ("Strip", "Strips (Moves)"),
        ("Both", "Copy Location (Cart)"),
        ("Twin", "Limit Location"),
        ("Follower", "Copy Location (Table)"),
    ] {
        let driven = by(&room, name).unwrap_or_else(|| panic!("{name} is free"));
        assert_eq!(
            (driven.by.as_slice(), driven.muted, driven.locked),
            (&[want.into()][..], false, false)
        );
    }
    assert!(by(&room, "Spot").is_none() && by(&room, "Table").is_none());
    room.assert_settled();
    let led: Vec<&str> = names.into_iter().filter(|n| by(&room, n).is_some()).collect();
    let before = room.step("control", json!(names));
    let seen = room.step("at", json!([lamps, frames]));
    // What a colour temperature looks like becomes a plain colour, so this is seen from here.
    let glow = |room: &Room| {
        let id = room.named("Warm");
        let now = |t| setting_at(room.bus.scene(), id, Property::LightIntensity, t).unwrap()[0];
        let color = room.bus.scene().light(id).unwrap().color;
        json!([[now(0.0), now(0.5), now(1.0)], color.to_array()])
    };
    let warm = glow(&room);

    // A change of what Blender moves does not arrive there, and does not go unnoticed.
    let follower = room.named("Follower");
    let place = room.bus.scene().transform(follower).unwrap();
    room.run(EngineCommand::SetTransform {
        id: follower,
        transform: Transform::from_translation(Vec3::ONE * 4.0),
    });
    room.fetch();
    assert_eq!(room.step("control", json!(names)), before);
    let waits = room.link.conflicts().next().cloned().unwrap();
    assert!(waits.driven && waits.name == "Follower", "{waits:?}");
    room.link.resolve(&mut room.bus, Some(&waits.id), Side::Other, None).unwrap();
    assert!(
        room.bus.scene().transform(follower).unwrap().translation.distance(place.translation)
            < 1e-5
    );
    room.assert_settled();

    for name in &led {
        let id = room.named(name);
        room.run(EngineCommand::LeadMovement { id, aether: true });
    }
    let answer = room.fetch();
    assert!(
        answer[1].to_string().contains("Watch: muted, because Aether moves it now"),
        "{answer}"
    );
    // Everything goes on as it was, but now by keys.
    assert_near(&room.step("at", json!([lamps, frames])), &seen, 3e-3, "after taking over");
    assert_near(&glow(&room), &warm, 1e-4, "warm");
    for name in &led {
        assert!(by(&room, name).unwrap().muted, "{name}");
    }
    let muted = room.step("control", json!(names));
    for name in ["Watch", "Both", "Twin", "Follower"] {
        assert_eq!(muted[name]["constraints"][0][1], true, "{name}");
    }
    assert_eq!(muted["Driven"]["data"]["drivers"][0][1], true);
    assert_eq!(muted["Strip"]["object"]["tracks"][0][1], true);
    room.assert_settled();

    // Now edits arrive: of clips, also where a parent moves, and of places.
    for name in ["Rider", "Watch"] {
        let (_, on) = mover_of(room.bus.scene(), room.named(name)).unwrap();
        let mut rig = (*room.bus.scene().rig(on.rig).unwrap().rig).clone();
        let mut channels = rig.clips[0].channels().to_vec();
        let (rest, clip) = (rig.bones[0].rest, rig.clips[0].name.clone());
        if let Some(c) = channels.iter_mut().find(|c| c.property == Property::Translation) {
            c.values.iter_mut().skip(1).step_by(3).for_each(|y| *y += 2.0);
        } else {
            let mut up = rest.translation.to_array().to_vec();
            up[1] += 2.0;
            channels.push(aether_core::asset::rig::Channel {
                bone: 0,
                property: Property::Translation,
                interpolation: aether_core::asset::rig::Interpolation::Linear,
                times: vec![0.0],
                values: up,
            });
        }
        rig.clips[0] = aether_core::asset::rig::Clip::new(clip, channels);
        room.run(EngineCommand::SetRig { id: on.rig, rig: rig.into() });
    }
    let transform = Transform::from_translation(Vec3::new(4.0, 5.0, 6.0));
    room.run(EngineCommand::SetTransform { id: follower, transform });
    let answer = room.fetch();
    assert_eq!(room.link.conflicts().count(), 0, "{answer}");
    let now = room.step("at", json!([lamps, frames]));
    for (i, _) in frames.iter().enumerate() {
        for name in ["Rider", "Watch"] {
            let y = |v: &Value| v[i][name]["matrix"][7].as_f64().unwrap();
            assert!((y(&now) - y(&seen) - 2.0).abs() < 3e-3, "{name} at {i}: {now}");
        }
    }
    let place = &room.look()["objects"]["Follower"]["place"]["translation"];
    assert_near(place, &json!([4.0, 5.0, 6.0]), 1e-4, "follower");
    room.send();
    room.assert_settled();

    // And back to how it was, to the last number.
    for name in &led {
        let id = room.named(name);
        room.run(EngineCommand::LeadMovement { id, aether: false });
    }
    room.fetch();
    assert_near(&room.step("control", json!(names)), &before, 0.0, "given back");
    assert_near(&room.step("at", json!([lamps, frames])), &seen, 1e-6, "given back");
    assert!(!by(&room, "Watch").unwrap().muted);
    room.assert_settled();

    // The button in Blender does the same.
    let press = |aether: &str| {
        format!(
            "bpy.context.view_layer.objects.active = bpy.data.objects['Watch']\n\
             assert bpy.ops.aether.lead(aether={aether}) == {{'FINISHED'}}"
        )
    };
    room.user(&press("True"));
    assert_eq!(room.send()["conflicts"], json!([]));
    assert!(by(&room, "Watch").unwrap().muted);
    room.assert_settled();
    room.user(&press("False"));
    room.send();
    assert!(!by(&room, "Watch").unwrap().muted);
    assert_near(&room.step("control", json!(names)), &before, 0.0, "by the button");
    room.assert_settled();

    // It is one step back in Blender, too.
    room.user(
        "bpy.context.view_layer.objects.active = bpy.data.objects['Watch']\n\
         bpy.ops.ed.undo_push(message='before')\n\
         bpy.ops.aether.lead('EXEC_DEFAULT', True, aether=True)\n\
         assert bpy.data.objects['Watch'].constraints[0].mute\n\
         bpy.ops.ed.undo()",
    );
    assert_near(&room.step("control", json!(names)), &before, 0.0, "undone");
}

/// Keys that are made in Aether become an action, and come back the same.
#[test]
fn keys_from_aether_arrive_in_blender() {
    use aether_core::dcc::rigging::{BoneKey, ClipEdit, Keyed, SettingKey};
    let Some(mut room) = Room::new("keys") else { return };
    room.user(
        "lamp = bpy.data.objects.new('Lamp', bpy.data.lights.new('Lamp', 'SPOT'))\n\
         bpy.context.scene.collection.objects.link(lamp); lamp.location = (1, 2, 3)\n\
         lamp.parent = bpy.data.objects['Table']",
    );
    room.send();
    let id = room.named("Lamp");
    room.run(EngineCommand::AnimateLamp { id, holder: None, rig: None, clip: None });
    let (_, on) = mover_of(room.bus.scene(), id).unwrap();
    let rest = room.bus.scene().rig(on.rig).unwrap().rig.bones[0].rest;
    let key = |time: f32, intensity: f32, by: f32| ClipEdit::SetKeys {
        clip: 0,
        time,
        bones: vec![BoneKey {
            bone: 0,
            translation: Some(rest.translation + Vec3::X * by),
            rotation: None,
            scale: None,
        }],
        shapes: vec![],
        settings: vec![SettingKey {
            bone: 0,
            setting: Keyed::LightIntensity,
            value: vec![intensity],
        }],
    };
    let edits = vec![key(0.0, 10.0, 0.0), key(1.0, 30.0, 2.0)];
    room.run(EngineCommand::EditClips { id: on.rig, edits });
    room.fetch();
    room.send();
    let compare = |room: &mut Room| {
        for frame in [1, 13, 25] {
            let seen = room.step("at", json!([["Lamp"], [frame]]));
            let time = (frame - 1) as f32 / 24.0;
            let ours = rows(world_at(room.bus.scene(), id, time));
            assert_near(&ours, &seen[0]["Lamp"]["matrix"], 2e-3, "place");
            let glow = setting_at(room.bus.scene(), id, Property::LightIntensity, time).unwrap()[0];
            let energy = seen[0]["Lamp"]["data"]["energy"].as_f64().unwrap();
            assert!((f64::from(glow) * 4.0 * std::f64::consts::PI - energy).abs() < 1e-2);
        }
    };
    compare(&mut room);
    room.assert_settled();
    // A key that is moved and one that is removed follow.
    let moved = ClipEdit::MoveKeys {
        clip: 0,
        from: 1.0,
        to: 0.5,
        bones: vec![],
        shapes: vec![],
        settings: vec![],
    };
    room.run(EngineCommand::EditClips { id: on.rig, edits: vec![moved] });
    room.fetch();
    room.send();
    compare(&mut room);
    room.assert_settled();
}
