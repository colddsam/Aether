//! A scene and a file of another program stay the same from both sides. Here a [`Package`] plays
//! the part of the other program.

use std::collections::BTreeMap;

use aether_core::asset::ImageFile;
use aether_core::dcc::data::{ShapeDocument, TiesDocument};
use aether_core::dcc::{BMesh, MeshDocument};
use aether_core::glam::{Affine3A, Quat, Vec3};
use aether_core::*;
use aether_interchange::link::{Material, *};

const FILE: &str = "file-1";

fn quad_pair() -> MeshDocument {
    // Two quads side by side, with a seam between them.
    MeshDocument {
        positions: vec![0., 0., 0., 1., 0., 0., 2., 0., 0., 0., 1., 0., 1., 1., 0., 2., 1., 0.],
        face_sizes: vec![4, 4],
        face_verts: vec![0, 1, 4, 3, 1, 2, 5, 4],
        uvs: vec![0., 0., 0.5, 0., 0.5, 1., 0., 1., 0.5, 0., 1., 0., 1., 1., 0.5, 1.],
        edges: vec![1, 4],
        edge_flags: vec![2],
        face_flags: vec![8, 0],
        ..MeshDocument::default()
    }
}

fn png(shade: u8) -> ImageFile {
    let mut out = std::io::Cursor::new(Vec::new());
    let image = image::RgbImage::from_pixel(2, 2, image::Rgb([shade, 10, 20]));
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    ImageFile::new(out.into_inner()).unwrap()
}

fn object(id: &str) -> Object {
    Object { id: id.into(), name: id.to_uppercase(), ..Object::default() }
}

/// A room with nested collections and a table of two materials, with a cup on it.
fn room() -> Package {
    let collection = |id: &str, parent: Option<&str>| Collection {
        id: id.into(),
        name: id.to_uppercase(),
        parent: parent.map(str::to_owned),
        ..Collection::default()
    };
    let transform = Transform {
        translation: Vec3::new(1.0, 2.0, 3.0),
        rotation: Quat::from_rotation_y(0.5),
        scale: Vec3::new(1.0, -2.0, 0.5),
    };
    let mut package = Package {
        // The add-on for Blender says nothing about bodies.
        format: OLDEST_FORMAT,
        app: "Blender 5.3.1".into(),
        file: FileInfo { id: FILE.into(), name: "Room".into(), path: String::new() },
        collections: vec![collection("furniture", None), collection("small", Some("furniture"))],
        images: vec![Image { name: "Wood".into(), file: png(100) }],
        materials: vec![
            Material {
                id: "wood".into(),
                name: "Wood".into(),
                base_color: Vec3::ONE,
                textures: [("base_color".into(), 0)].into(),
                ..Material::default()
            },
            Material {
                id: "steel".into(),
                name: "Steel".into(),
                metallic: 1.0,
                ..Material::default()
            },
        ],
        objects: vec![
            // Children may come first in the file.
            Object {
                parent: Some("table".into()),
                collections: vec!["small".into()],
                ..object("cup")
            },
            Object {
                transform,
                collections: vec!["furniture".into(), "small".into()],
                materials: vec!["wood".into(), "steel".into()],
                mesh: Some(Shape { data: quad_pair(), slots: vec![0, 1], ..Shape::default() }),
                ..object("table")
            },
        ],
        ..Package::default()
    };
    present(&mut package);
    package
}

fn present(p: &mut Package) {
    let ids = (p.objects.iter().map(|o| &o.id))
        .chain(p.collections.iter().map(|c| &c.id))
        .chain(p.materials.iter().map(|m| &m.id))
        .chain(p.rigs.iter().map(|r| &r.id));
    p.present = Some(ids.cloned().collect());
}

/// As it comes over the wire.
fn read(package: &Package) -> Package {
    Package::read(&package.to_bytes().unwrap()).unwrap()
}

#[track_caller]
fn push_with(bus: &mut CommandBus, package: &Package, choices: &Choices) -> Report {
    let received = receive(bus.scene(), &read(package), None, choices).unwrap();
    if let Some(command) = received.command {
        // Whatever it does has to survive a file and undo as one step.
        let before = bus.document();
        let json = serde_json::to_string(&command).unwrap();
        let command: EngineCommand = serde_json::from_str(&json).unwrap();
        bus.dispatch(CommandSource::Agent, command).unwrap();
        let after = bus.document();
        bus.dispatch(CommandSource::Editor, EngineCommand::Undo).unwrap();
        assert_eq!(bus.document(), before);
        bus.dispatch(CommandSource::Editor, EngineCommand::Redo).unwrap();
        assert_eq!(bus.document(), after);
        assert_eq!(SceneDocument::from_json(&after.to_json().unwrap()).unwrap(), after);
    }
    received.report
}

#[track_caller]
fn push(bus: &mut CommandBus, package: &Package) -> Report {
    push_with(bus, package, &Choices::new())
}

fn run(bus: &mut CommandBus, command: EngineCommand) {
    bus.dispatch(CommandSource::Editor, command).unwrap();
}

#[track_caller]
fn named(bus: &CommandBus, name: &str) -> EntityId {
    let document = bus.document();
    let mut found = document.entities.iter().filter(|r| r.entity.name == name);
    let one = found.next().unwrap_or_else(|| panic!("{name} is missing")).id;
    assert!(found.next().is_none(), "{name} is there twice");
    one
}

/// The other program takes over a package and sends back what it has then.
#[track_caller]
fn take(bus: &mut CommandBus, file: &mut Package, wanted: &Wanted) -> Sent {
    let sent = send(bus.scene(), &read(file), wanted).unwrap();
    let news = read(&sent.package);
    let first_image = file.images.len();
    file.images.extend(news.images.clone());
    for m in &news.materials {
        let mut m = Material { fields: vec![], ..m.clone() };
        m.textures.values_mut().for_each(|i| *i += first_image);
        file.materials.retain(|x| x.id != m.id);
        file.materials.push(m);
    }
    for c in &news.collections {
        file.collections.retain(|x| x.id != c.id);
        file.collections.push(Collection { fields: vec![], ..c.clone() });
    }
    for o in &news.objects {
        let old = file.objects.iter().position(|x| x.id == o.id).map(|i| file.objects.remove(i));
        let mut new = Object { fields: vec![], same_mesh: false, ..o.clone() };
        if let Some(old) = old.filter(|_| o.same_mesh) {
            (new.mesh, new.rig) = (old.mesh, old.rig);
        }
        file.objects.push(new);
    }
    for r in &news.rigs {
        let old = file.rigs.iter().position(|x| x.id == r.id).map(|i| file.rigs.remove(i));
        let mut new = Skeleton { fields: vec![], ..r.clone() };
        for clip in old.into_iter().flat_map(|o| o.clips) {
            if new.clips.iter().all(|c| c.name != clip.name) {
                new.clips.push(clip);
            }
        }
        file.rigs.push(new);
    }
    file.objects.retain(|o| !news.removed.contains(&o.id));
    present(file);
    let back = Package { receipts: news.receipts, ..file.clone() };
    if let Some(command) = confirm(bus.scene(), &read(&back), None).unwrap() {
        run(bus, command);
    }
    sent
}

#[track_caller]
fn assert_settled(bus: &mut CommandBus, file: &Package) {
    let before = bus.document();
    assert_eq!(push(bus, file), Report::default(), "nothing new there");
    assert_eq!(bus.document(), before);
    let sent = send(bus.scene(), &read(file), &Wanted::Shared).unwrap();
    assert_eq!(sent.package.receipts, BTreeMap::new(), "nothing new here");
    assert!(sent.conflicts.is_empty());
}

#[test]
fn things_arrive_once_with_their_hierarchy_and_materials() {
    let mut bus = CommandBus::default();
    let file = room();
    let report = push(&mut bus, &file);
    assert_eq!((report.added, report.conflicts.len()), (4, 0), "{report:?}");
    let scene = bus.scene();
    let [table, cup] = ["TABLE", "CUP"].map(|n| named(&bus, n));
    let [furniture, small] = ["FURNITURE", "SMALL"].map(|n| named(&bus, n));
    // Parents win over collections, and collections are groups.
    assert_eq!(scene.parent(cup), Some(table));
    assert_eq!(scene.parent(table), Some(furniture));
    assert_eq!(scene.parent(small), Some(furniture));
    assert_eq!(scene.parent(furniture), Some(named(&bus, "Room")));
    let placed = scene.transform(table).unwrap();
    assert!(placed.scale.abs_diff_eq(Vec3::new(1.0, -2.0, 0.5), 1e-6));
    // One entity for each material, and the quads are still quads.
    let parts = scene.children(table).unwrap().to_vec();
    let shown: Vec<_> = parts.iter().filter(|p| scene.has_mesh(**p)).copied().collect();
    assert_eq!(shown.len(), 2);
    for id in &shown {
        let mesh = scene.mesh(*id).unwrap();
        assert_eq!(MeshDocument::from(&**mesh.custom().unwrap()).face_sizes, [4]);
    }
    let graphs: Vec<_> = shown.iter().map(|p| scene.material_graph(*p).unwrap()).collect();
    assert_ne!(graphs[0], graphs[1]);
    assert_eq!(scene.images().count(), 1);
    assert_settled(&mut bus, &file);
}

#[test]
fn only_changed_parts_follow_and_gameplay_stays() {
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    let table = named(&bus, "TABLE");
    let body = Some(Body::default());
    run(&mut bus, EngineCommand::SetBody { id: table, body });
    run(&mut bus, EngineCommand::Rename { id: table, name: "Desk".into() });

    // The other side moves it and makes the steel rough; this side has renamed it.
    file.objects[1].transform.translation = Vec3::X;
    file.materials[1].roughness = 0.9;
    let report = push(&mut bus, &file);
    assert_eq!((report.added, report.conflicts.len()), (0, 0), "{report:?}");
    let scene = bus.scene();
    assert_eq!(scene.transform(table).unwrap().translation, Vec3::X);
    assert_eq!(&*scene.name(table).unwrap(), "Desk");
    assert!(scene.body(table).is_some());
    let steel: Vec<_> = scene.graphs().filter(|(_, g)| g.name == "Steel").collect();
    assert_eq!(steel.len(), 1);
    assert_eq!(scene.graph_users(steel[0].0).len(), 1);

    // The new name goes back, and nothing else.
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(sent.package.objects.len(), 1);
    assert_eq!(sent.package.objects[0].fields, ["name"]);
    assert!(sent.package.objects[0].same_mesh);
    assert_settled(&mut bus, &file);
}

#[test]
fn conflicts_overwrite_nothing_until_somebody_decides() {
    for side in [Side::Aether, Side::Other] {
        let (mut bus, mut file) = (CommandBus::default(), room());
        push(&mut bus, &file);
        let cup = named(&bus, "CUP");
        let at = |x: f32| Transform::from_translation(Vec3::X * x);
        run(&mut bus, EngineCommand::SetTransform { id: cup, transform: at(5.0) });
        file.objects[0].transform = at(7.0);
        let before = bus.document();
        let report = push(&mut bus, &file);
        let conflict = Conflict {
            id: "cup".into(),
            name: "CUP".into(),
            field: "transform".into(),
            driven: false,
        };
        assert_eq!(report.conflicts, std::slice::from_ref(&conflict));
        assert_eq!(bus.document(), before);
        // It does not go the other way either.
        let sent = send(bus.scene(), &file, &Wanted::Shared).unwrap();
        assert_eq!(sent.conflicts, [conflict]);
        assert!(sent.package.objects.is_empty());

        push_with(&mut bus, &file, &[("cup".into(), side)].into());
        take(&mut bus, &mut file, &Wanted::Shared);
        let wanted = if side == Side::Aether { 5.0 } else { 7.0 };
        assert_eq!(bus.scene().transform(cup).unwrap(), at(wanted));
        assert_eq!(file.objects.iter().find(|o| o.id == "cup").unwrap().transform, at(wanted));
        assert_settled(&mut bus, &file);
    }
    // The same edit on both sides is no conflict.
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    let cup = named(&bus, "CUP");
    run(&mut bus, EngineCommand::SetVisible { id: cup, visible: false });
    file.objects[0].visible = false;
    assert_eq!(push(&mut bus, &file).conflicts, []);
    assert_settled(&mut bus, &file);
}

#[test]
fn a_new_version_of_a_texture_replaces_the_old_one() {
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    let before = bus.document();
    file.images[0].file = png(200);
    assert_eq!(push(&mut bus, &file).changed, 1);
    let images: Vec<_> = bus.scene().images().map(|(_, i)| i.file.data().to_vec()).collect();
    assert_eq!(images, [png(200).data().to_vec()]);
    assert_settled(&mut bus, &file);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);
}

#[test]
fn deleting_there_keeps_what_the_game_needs() {
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    let table = named(&bus, "TABLE");
    file.objects.retain(|o| o.id != "cup");
    present(&mut file);
    let report = push(&mut bus, &file);
    assert_eq!(report.removed, 1, "{report:?}");
    assert!(!bus.document().entities.iter().any(|r| r.entity.name == "CUP"));

    run(&mut bus, EngineCommand::SetBody { id: table, body: Some(Body::default()) });
    file.objects.clear();
    present(&mut file);
    let report = push(&mut bus, &file);
    assert_eq!(report.removed, 0);
    assert!(report.warnings.iter().any(|w| w.contains("TABLE")), "{report:?}");
    assert!(bus.scene().contains(table));
    assert_settled(&mut bus, &file);

    // Things that go together with their material were not edited here because of that.
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    file.objects.retain(|o| o.id == "cup");
    file.objects[0].parent = None;
    file.materials.clear();
    present(&mut file);
    let report = push(&mut bus, &file);
    assert_eq!((report.removed, report.warnings.len()), (1, 0), "{report:?}");
    assert_settled(&mut bus, &file);

    // An incomplete package deletes nothing.
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    file.objects.clear();
    file.present = None;
    assert_eq!(push(&mut bus, &file).removed, 0);
}

#[test]
fn deleting_here_reaches_the_other_side() {
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    let cup = named(&bus, "CUP");
    run(&mut bus, EngineCommand::Delete { id: cup });
    // An unchanged object does not come back by itself.
    push(&mut bus, &file);
    assert!(!bus.scene().contains(cup));
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(sent.package.removed, ["cup"]);
    assert_eq!(file.objects.len(), 1);
    assert_settled(&mut bus, &file);
}

#[test]
fn collections_and_parents_follow_both_ways() {
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    let [table, cup, small] = ["TABLE", "CUP", "SMALL"].map(|n| named(&bus, n));
    // Out of the table into its collection; and a collection gets another name and place.
    file.objects[0].parent = None;
    file.collections[1].parent = None;
    file.collections[1].name = "Things".into();
    push(&mut bus, &file);
    assert_eq!(bus.scene().parent(cup), Some(small));
    assert_eq!(bus.scene().parent(small), Some(named(&bus, "Room")));
    assert_eq!(&*bus.scene().name(small).unwrap(), "Things");
    assert_settled(&mut bus, &file);

    let into = |id, parent| EngineCommand::Reparent {
        id,
        parent: Some(parent),
        index: None,
        keep_world_transform: false,
    };
    run(&mut bus, into(table, small));
    take(&mut bus, &mut file, &Wanted::Shared);
    let table = file.objects.iter().find(|o| o.id == "table").unwrap();
    assert_eq!(table.collections, ["small"]);
    assert_settled(&mut bus, &file);
}

#[test]
fn edited_parts_go_back_as_one_mesh() {
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    let table = named(&bus, "TABLE");
    let children = bus.scene().children(table).unwrap().to_vec();
    let part = children.into_iter().find(|c| bus.scene().has_mesh(*c)).unwrap();
    let source = bus.scene().mesh(part).unwrap();
    let mut doc = MeshDocument::from(&**source.custom().unwrap());
    doc.positions[2] = 0.25;
    let mesh = Some(BMesh::try_from(&doc).unwrap().into());
    run(&mut bus, EngineCommand::SetMesh { id: part, mesh });
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    let back = sent.package.objects[0].mesh.as_ref().unwrap();
    // The edge between both parts has its two points once again.
    assert_eq!(back.data.positions.len(), 3 * 6);
    assert_eq!(
        (back.data.face_sizes.as_slice(), back.slots.as_slice()),
        (&[4, 4][..], &[0, 1][..])
    );
    assert_eq!((back.data.edges.len(), back.data.edge_flags.as_slice()), (2, &[2][..]));
    assert_eq!(back.data.uvs, quad_pair().uvs);
    assert_eq!(back.data.face_flags, [8, 0]);
    assert_settled(&mut bus, &file);

    // One material less over there means one entity less here.
    let table = file.objects.iter_mut().find(|o| o.id == "table").unwrap();
    table.mesh.as_mut().unwrap().slots = vec![0, 0];
    push(&mut bus, &file);
    let id = named(&bus, "TABLE");
    assert!(bus.scene().has_mesh(id));
    let children = bus.scene().children(id).unwrap().to_vec();
    assert_eq!(children, [named(&bus, "CUP")]);
    assert_settled(&mut bus, &file);
}

#[test]
fn scenes_made_here_can_be_taken_over() {
    let mut bus = CommandBus::default();
    let red = aether_core::Material { base_color: Vec3::X, ..Default::default() };
    let cube = EntityDesc::mesh(Primitive::Cube, red);
    for name in ["One", "Two"] {
        run(&mut bus, EngineCommand::spawn(cube.clone().named(name)));
    }
    let mut file = Package { format: FORMAT, ..Package::default() };
    file.file.id = FILE.into();
    file.present = Some(vec![]);
    let sent = take(&mut bus, &mut file, &Wanted::All);
    assert_eq!((sent.package.objects.len(), sent.package.materials.len()), (2, 1));
    assert_settled(&mut bus, &file);
    // Both share the material now, so an edit over there reaches both.
    file.materials[0].roughness = 0.1;
    push(&mut bus, &file);
    let [one, two] = ["One", "Two"].map(|n| bus.scene().material_graph(named(&bus, n)).unwrap());
    assert_eq!(one, two);
    assert_settled(&mut bus, &file);
}

/// An arm of two bones with a shape, a sword in its hand, and two clips.
fn arm() -> Package {
    let bone = |name: &str, parent, y: f32| BoneInfo {
        name: name.into(),
        parent,
        rest: Transform::from_translation(Vec3::Y * y),
    };
    let turn = |angle: f32| ChannelInfo {
        target: "Lower".into(),
        property: Moved::Rotation,
        curve: Curve::Linear,
        times: vec![0.0, 1.0],
        values: [Quat::IDENTITY, Quat::from_rotation_z(angle)]
            .iter()
            .flat_map(|q| q.to_array())
            .collect(),
    };
    let smile = ChannelInfo {
        target: "Smile".into(),
        property: Moved::Weight,
        curve: Curve::Linear,
        times: vec![0.0, 1.0],
        values: vec![0.0, 1.0],
    };
    let clip = |name: &str, channels| ClipInfo { name: name.into(), channels };
    let ties = TiesDocument {
        bones: [[0, 0, 0, 0]; 3].iter().chain(&[[1, 0, 0, 0]; 3]).flatten().copied().collect(),
        weights: [[65535, 0, 0, 0]; 6].as_flattened().to_vec(),
        shapes: vec![ShapeDocument { morph: 0, verts: vec![3], shifts: vec![0.0, 0.0, 1.0] }],
    };
    let offset = Affine3A::from_translation(Vec3::new(0.0, 0.5, 0.0));
    let mut package = Package {
        // The add-on for Blender says nothing about bodies.
        format: OLDEST_FORMAT,
        app: "Blender".into(),
        file: FileInfo { id: FILE.into(), name: "Arm".into(), path: String::new() },
        rigs: vec![Skeleton {
            id: "arm/rig".into(),
            object: "arm".into(),
            bones: vec![bone("Upper", None, 0.0), bone("Lower", Some(0), 1.0)],
            clips: vec![clip("Bend", vec![turn(1.0)]), clip("Talk", vec![turn(0.5), smile])],
            active: Some("Bend".into()),
            ..Skeleton::default()
        }],
        objects: vec![
            object("arm"),
            Object {
                parent: Some("arm".into()),
                transform: Transform::from_translation(Vec3::Y * 0.5),
                rig: Some("arm/rig".into()),
                mesh: Some(Shape {
                    data: MeshDocument { ties: Some(ties), ..quad_pair() },
                    joints: vec!["Upper".into(), "Lower".into()],
                    shapes: vec![ShapeInfo { name: "Smile".into(), rest: 0.0 }],
                    to_rig: Some(offset.to_cols_array()),
                    ..Shape::default()
                }),
                ..object("skin")
            },
            Object { parent: Some("arm".into()), bone: Some("Lower".into()), ..object("sword") },
        ],
        ..Package::default()
    };
    present(&mut package);
    package
}

fn rig_of(bus: &CommandBus) -> &aether_core::RigAsset {
    bus.scene().rigs().next().unwrap().1
}

#[test]
fn bones_weights_shapes_and_clips_follow_both_ways() {
    let (mut bus, mut file) = (CommandBus::default(), arm());
    push(&mut bus, &file);
    assert_settled(&mut bus, &file);
    let [arm, skin, sword] = ["ARM", "SKIN", "SWORD"].map(|n| named(&bus, n));
    let rig = rig_of(&bus).rig.clone();
    assert_eq!(rig.clips.len(), 2);
    assert_eq!(bus.scene().animator(arm).unwrap().clip, Some(0));
    assert_eq!(bus.scene().attachment(sword).unwrap().bone, 1);
    // At rest, nothing moves.
    let own = &rig.skins[bus.scene().skin(skin).unwrap().skin as usize];
    for (bone, bind) in own.bones.iter().zip(&own.binds) {
        let all = own.to_mesh * rig.rest_places()[usize::from(*bone)] * *bind;
        assert!(all.abs_diff_eq(Affine3A::IDENTITY, 1e-5), "{all}");
    }

    // A bone comes in front of the others, one clip goes, and one is new.
    let blend = BlendTree { parameters: vec![], root: BlendNode::Clip { clip: 1, speed: 1.0 } };
    run(&mut bus, EngineCommand::SetBlendTree { id: arm, blend_tree: Some(blend) });
    let bones = &mut file.rigs[0].bones;
    bones.insert(0, BoneInfo { name: "Root".into(), ..BoneInfo::default() });
    bones[1].parent = Some(0);
    bones[2].parent = Some(1);
    let mut wave = file.rigs[0].clips.remove(0);
    wave.name = "Wave".into();
    file.rigs[0].clips.push(wave);
    let report = push(&mut bus, &file);
    assert!(report.conflicts.is_empty(), "{report:?}");
    let rig = rig_of(&bus).rig.clone();
    let names: Vec<&str> = rig.clips.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Talk", "Wave"]);
    assert_eq!(rig.clips[0].channels()[0].bone, 2, "it still moves the lower bone");
    assert_eq!(bus.scene().attachment(sword).unwrap().bone, 2);
    let tree = bus.scene().blend_tree(arm).unwrap();
    assert_eq!(tree.root, BlendNode::Clip { clip: 0, speed: 1.0 });
    assert_settled(&mut bus, &file);

    // A clip that was edited here goes back alone.
    let id = bus.scene().rigs().next().unwrap().0;
    let mut edited = (*rig).clone();
    let shorter = edited.clips[1].channels().iter().cloned().map(|mut c| {
        c.times[1] = 0.5;
        c
    });
    edited.clips[1] = asset::rig::Clip::new("Wave", shorter.collect());
    run(&mut bus, EngineCommand::SetRig { id, rig: edited.into() });
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(sent.package.rigs[0].fields, ["clip:Wave"]);
    assert!(sent.package.objects.is_empty());
    let wave = file.rigs[0].clips.iter().find(|c| c.name == "Wave").unwrap();
    assert_eq!(wave.channels[0].times, [0.0, 0.5]);
    assert_settled(&mut bus, &file);
}

#[test]
fn weights_and_shapes_survive_the_way_back() {
    let (mut bus, file) = (CommandBus::default(), arm());
    push(&mut bus, &file);
    // Another file that knows nothing yet takes everything.
    let mut other = Package { format: FORMAT, ..Package::default() };
    other.file.id = "file-2".into();
    let sent = send(bus.scene(), &other, &Wanted::All).unwrap().package;
    let skin = sent.objects.iter().find(|o| o.name == "SKIN").unwrap();
    let (was, is) = (file.objects[1].mesh.as_ref().unwrap(), skin.mesh.as_ref().unwrap());
    assert_eq!(is.data, was.data);
    assert_eq!((&is.joints, &is.shapes), (&was.joints, &was.shapes));
    let places = [is.to_rig, was.to_rig].map(|m| Affine3A::from_cols_array(&m.unwrap()));
    assert!(places[0].abs_diff_eq(places[1], 1e-5));
    let sword = sent.objects.iter().find(|o| o.name == "SWORD").unwrap();
    assert_eq!(sword.bone.as_deref(), Some("Lower"));
    assert_eq!(sent.rigs[0].bones, file.rigs[0].bones);
    assert_eq!(sent.rigs[0].clips, file.rigs[0].clips);
}

#[test]
fn shapes_work_without_bones() {
    let mut file = arm();
    file.objects.truncate(2);
    file.objects.remove(0);
    let face = &mut file.objects[0];
    (face.parent, face.rig) = (None, Some("skin/rig".into()));
    let shape = face.mesh.as_mut().unwrap();
    shape.joints.clear();
    shape.to_rig = None;
    let ties = shape.data.ties.as_mut().unwrap();
    (ties.bones, ties.weights) = (vec![], vec![]);
    let rig = &mut file.rigs[0];
    (rig.id, rig.object) = ("skin/rig".into(), "skin".into());
    rig.bones.clear();
    rig.clips.remove(0);
    rig.clips[0].channels.remove(0);
    present(&mut file);
    let mut bus = CommandBus::default();
    let report = push(&mut bus, &file);
    assert_eq!(report.warnings, Vec::<String>::new());
    let id = named(&bus, "SKIN");
    assert!(bus.scene().skin(id).is_some() && bus.scene().animator(id).is_some());
    assert_eq!(rig_of(&bus).rig.morphs[0].name, "Smile");
    assert_settled(&mut bus, &file);
}

/// A lamp and a camera beside the table.
fn studio() -> Package {
    let mut file = room();
    let color = Vec3::new(1.0, 0.5, 0.25);
    let kind = LightKind::Point { range: 8.0 };
    file.objects.push(Object {
        light: Some(Light { kind, color, intensity: 30.0, ..Light::POINT }),
        ..object("lamp")
    });
    file.objects.push(Object {
        camera: Some(Camera { fov_y_degrees: 40.0, near: 0.2, ..Camera::default() }),
        ..object("eye")
    });
    present(&mut file);
    file
}

#[test]
fn lights_and_cameras_follow_both_ways() {
    let (mut bus, mut file) = (CommandBus::default(), studio());
    push(&mut bus, &file);
    let [lamp, eye, cup] = ["LAMP", "EYE", "CUP"].map(|n| named(&bus, n));
    let light = |bus: &CommandBus, id| bus.scene().describe(id).unwrap().light;
    let camera = |bus: &CommandBus, id| bus.scene().describe(id).unwrap().camera;
    let [at_lamp, at_eye] = ["lamp", "eye"]
        .map(|id| move |file: &Package| file.objects.iter().position(|o| o.id == id).unwrap());
    assert_eq!(light(&bus, lamp), file.objects[at_lamp(&file)].light);
    assert_eq!(camera(&bus, eye), file.objects[at_eye(&file)].camera);
    assert_settled(&mut bus, &file);

    // Each setting counts as a change, over there and here.
    let i = at_lamp(&file);
    let changes: [fn(&mut Light); 11] = [
        |l| l.casts_shadow = false,
        |l| l.radius = 0.5,
        |l| l.intensity = 31.0,
        |l| l.color.y = 0.6,
        |l| l.kind = LightKind::Point { range: 9.0 },
        |l| l.kind = LightKind::Directional,
        |l| l.kind = LightKind::Spot { range: 9.0, angle_degrees: 50.0, blend: 0.5 },
        |l| l.kind = LightKind::Spot { range: 9.0, angle_degrees: 50.0, blend: 0.6 },
        |l| l.kind = LightKind::Spot { range: 9.0, angle_degrees: 55.0, blend: 0.6 },
        |l| l.kind = LightKind::Area { range: 9.0, width: 1.0, height: 0.5, round: false },
        |l| l.kind = LightKind::Area { range: 9.0, width: 1.0, height: 0.5, round: true },
    ];
    for change in changes {
        change(file.objects[i].light.as_mut().unwrap());
        let report = push(&mut bus, &file);
        assert_eq!((report.changed, report.conflicts.len()), (1, 0), "{report:?}");
        assert_eq!(light(&bus, lamp), file.objects[i].light);
        assert_settled(&mut bus, &file);
    }
    let mut mine = camera(&bus, eye).unwrap();
    for change in [
        |c: &mut Camera| c.fov_y_degrees = 60.0,
        |c: &mut Camera| c.near = 0.5,
        |c: &mut Camera| c.far = Some(50.0),
        |c: &mut Camera| c.ortho_height = Some(4.0),
    ] {
        change(&mut mine);
        run(&mut bus, EngineCommand::SetCamera { id: eye, camera: Some(mine) });
        let sent = take(&mut bus, &mut file, &Wanted::Shared);
        assert_eq!(sent.package.objects.len(), 1);
        assert_eq!(sent.package.objects[0].fields, ["camera"]);
        assert_eq!(file.objects[at_eye(&file)].camera, Some(mine));
        assert_settled(&mut bus, &file);
    }

    // Both change the light: nothing is overwritten until somebody decides.
    let i = at_lamp(&file);
    run(&mut bus, EngineCommand::SetLight { id: lamp, light: Some(Light::POINT) });
    file.objects[i].light = Some(Light::SUN);
    let report = push(&mut bus, &file);
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.conflicts[0].field, "light");
    assert_eq!(light(&bus, lamp), Some(Light::POINT));
    push_with(&mut bus, &file, &[("lamp".to_owned(), Side::Other)].into());
    assert_eq!(light(&bus, lamp), Some(Light::SUN));
    assert_settled(&mut bus, &file);

    // A light can come and go on either side.
    run(&mut bus, EngineCommand::SetLight { id: cup, light: Some(Light::POINT) });
    take(&mut bus, &mut file, &Wanted::Shared);
    assert_settled(&mut bus, &file);
    let i = file.objects.iter().position(|o| o.id == "cup").unwrap();
    assert_eq!(file.objects[i].light.take(), Some(Light::POINT));
    push(&mut bus, &file);
    assert_eq!(light(&bus, cup), None);
    assert_settled(&mut bus, &file);

    // Values that no light can have are refused.
    let i = at_lamp(&file);
    file.objects[i].light.as_mut().unwrap().intensity = -1.0;
    assert!(receive(bus.scene(), &read(&file), None, &Choices::new()).is_err());
}

#[test]
fn deleted_lights_go_unless_only_the_game_has_them() {
    let (mut bus, mut file) = (CommandBus::default(), studio());
    push(&mut bus, &file);
    let cup = named(&bus, "CUP");
    // The other side has no light on the cup, and says so.
    run(&mut bus, EngineCommand::SetLight { id: cup, light: Some(Light::POINT) });
    let sent = send(bus.scene(), &read(&file), &Wanted::Shared).unwrap();
    let back = Package { receipts: sent.package.receipts, ..file.clone() };
    let command = confirm(bus.scene(), &read(&back), None).unwrap().unwrap();
    run(&mut bus, command);
    assert_settled(&mut bus, &file);

    file.objects.retain(|o| !["lamp", "eye", "cup"].contains(&o.id.as_str()));
    present(&mut file);
    let report = push(&mut bus, &file);
    assert_eq!(report.removed, 2, "{report:?}");
    assert!(report.warnings.iter().any(|w| w.contains("CUP")), "{report:?}");
    assert!(bus.scene().contains(cup));
}

#[test]
fn links_from_before_lights_were_shared_take_them_over() {
    let (mut bus, file) = (CommandBus::default(), studio());
    push(&mut bus, &file);
    let lamp = named(&bus, "LAMP");
    run(&mut bus, EngineCommand::SetLight { id: lamp, light: None });
    let (id, old) = bus.scene().links().next().map(|(id, l)| (id, l.link.clone())).unwrap();
    let mut link = (*old).clone();
    for item in link.items.values_mut() {
        item.agreed.remove("light");
        item.agreed.remove("camera");
    }
    run(&mut bus, EngineCommand::SetLink { id, link: link.into() });
    let report = push(&mut bus, &file);
    assert!(report.conflicts.is_empty(), "{report:?}");
    assert!(bus.scene().describe(lamp).unwrap().light.is_some());
    assert_settled(&mut bus, &file);
}

#[test]
fn linked_glb_files_bring_their_lights() {
    use aether_interchange::{Format, Source, export};
    let mut bus = CommandBus::default();
    let entity = EntityDesc { light: Some(Light::SUN), ..EntityDesc::empty("Sun") };
    run(&mut bus, EngineCommand::spawn(entity));
    let glb = export(bus.scene(), None, Format::Glb, "x").unwrap().files.remove(0).1;
    let source = Source { name: "x.glb", data: &glb, files: &|_| None };
    let info = FileInfo { id: FILE.into(), name: "x".into(), path: String::new() };
    let package = from_file(Format::Glb, &source, info).unwrap();
    assert!(package.objects.iter().any(|o| o.light.is_some()), "{:?}", package.objects);
}

#[test]
fn damaged_packages_are_refused() {
    let good = arm();
    let scene = Scene::default();
    let refuse = |change: &dyn Fn(&mut Package)| {
        let mut bad = good.clone();
        change(&mut bad);
        let result = Package::read(&bad.to_bytes().unwrap())
            .and_then(|p| receive(&scene, &p, None, &Choices::new()));
        assert!(result.is_err());
    };
    refuse(&|p| p.format = FORMAT + 1);
    refuse(&|p| p.file.id.clear());
    refuse(&|p| p.objects[1].id = "arm".into());
    refuse(&|p| p.objects[0].parent = Some("skin".into()));
    refuse(&|p| p.rigs[0].bones[0].parent = Some(1));
    refuse(&|p| p.objects[1].mesh.as_mut().unwrap().data.face_verts[0] = 99);
    refuse(&|p| p.objects[1].mesh.as_mut().unwrap().slots = vec![0]);
    refuse(&|p| p.objects[1].mesh.as_mut().unwrap().joints.truncate(1));
    refuse(&|p| p.objects[1].mesh.as_mut().unwrap().shapes.clear());
    refuse(&|p| p.rigs[0].clips[0].channels[0].times = vec![1.0, 0.0]);
    refuse(&|p| p.rigs[0].clips[0].channels[0].values.truncate(3));
    let newer = Package { format: FORMAT + 1, ..good.clone() }.to_bytes().unwrap();
    let error = Package::read(&newer).unwrap_err().to_string();
    assert!(error.contains("newer"), "{error}");
    assert!(Package::read(b"{}").is_err() && Package::read(b"glTF").is_err());
}

fn key(property: Moved, times: &[f32], values: &[f32]) -> ChannelInfo {
    let (times, values) = (times.to_vec(), values.to_vec());
    ChannelInfo { target: "Lamp".into(), property, curve: Curve::Linear, times, values }
}

/// The lamp goes from its place to the right in a second, and gets brighter and wider.
fn moving() -> Package {
    let mut file = studio();
    let lamp = file.objects.iter_mut().find(|o| o.id == "lamp").unwrap();
    lamp.transform.translation = Vec3::new(1.0, 2.0, 3.0);
    lamp.parent = Some("table".into());
    lamp.light.as_mut().unwrap().kind =
        LightKind::Spot { range: 8.0, angle_degrees: 30.0, blend: 0.5 };
    let bone = BoneInfo { name: "Lamp".into(), parent: None, rest: lamp.transform };
    let channels = vec![
        key(Moved::Translation, &[0.0, 1.0], &[1.0, 2.0, 3.0, 5.0, 2.0, 3.0]),
        key(Moved::LightIntensity, &[0.0, 1.0], &[30.0, 50.0]),
        key(Moved::LightAngle, &[0.0, 1.0], &[30.0, 60.0]),
    ];
    file.rigs.push(Skeleton {
        id: "lamp/rig".into(),
        object: "lamp".into(),
        bones: vec![bone],
        clips: vec![ClipInfo { name: "Sweep".into(), channels }],
        active: Some("Sweep".into()),
        ..Skeleton::default()
    });
    present(&mut file);
    file
}

#[test]
fn moving_lights_hang_on_a_bone_that_the_other_side_never_sees() {
    let (mut bus, mut file) = (CommandBus::default(), moving());
    let report = push(&mut bus, &file);
    assert_eq!(report.warnings, Vec::<String>::new());
    assert_settled(&mut bus, &file);
    let [lamp, table] = ["LAMP", "TABLE"].map(|n| named(&bus, n));
    let holder = bus.scene().parent(lamp).unwrap();
    assert_eq!(bus.scene().parent(holder), Some(table));
    let animator = bus.scene().animator(holder).unwrap();
    assert_eq!(animator.clip, Some(0));
    assert_eq!(bus.document().version, 10, "older builds would lose the keys");
    let place = |bus: &CommandBus| bus.scene().current_transform(lamp).unwrap();
    let want =
        bus.scene().current_transform(table).unwrap().transform_point3(Vec3::new(1., 2., 3.));
    assert!(Vec3::from(place(&bus).translation).abs_diff_eq(want, 1e-5));
    // Everything in the scene, once: what holds the lamp is not an object of its own.
    let sent = send(bus.scene(), &read(&file), &Wanted::All).unwrap();
    assert!(sent.package.objects.iter().all(|o| !o.name.contains("movement")));

    // Other keys, and another place at their start.
    let object = file.objects.iter().position(|o| o.id == "lamp").unwrap();
    file.objects[object].transform.translation.x = 2.0;
    file.rigs[0].bones[0].rest.translation.x = 2.0;
    file.rigs[0].clips[0].channels[0].values[0] = 2.0;
    let report = push(&mut bus, &file);
    assert_eq!(report.conflicts, vec![]);
    assert_eq!(bus.scene().parent(lamp), Some(holder));
    let want =
        bus.scene().current_transform(table).unwrap().transform_point3(Vec3::new(2., 2., 3.));
    assert!(Vec3::from(place(&bus).translation).abs_diff_eq(want, 1e-5));
    assert_settled(&mut bus, &file);

    // An action with another name takes the place of the old one.
    file.rigs[0].clips[0].name = "Swing".into();
    file.rigs[0].active = Some("Swing".into());
    let report = push(&mut bus, &file);
    assert_eq!(report.changed, 1);
    assert_eq!(bus.scene().animator(holder).unwrap().clip, Some(0));
    assert_settled(&mut bus, &file);
    file.rigs[0].clips[0].name = "Sweep".into();
    file.rigs[0].active = Some("Sweep".into());
    push(&mut bus, &file);

    // An edit of the clip here goes back.
    let RigRecord { id, rig, .. } = bus.document().rigs[0].clone();
    let mut rig = (*rig).clone();
    let mut channels = rig.clips[0].channels().to_vec();
    channels[1].values[1] = 90.0;
    rig.clips[0] = asset::rig::Clip::new("Sweep", channels);
    run(&mut bus, EngineCommand::SetRig { id, rig: rig.into() });
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(sent.package.rigs[0].fields, ["clip:Sweep"]);
    assert_eq!(sent.package.rigs[0].object, "lamp");
    assert_eq!(file.rigs[0].clips[0].channels[1].values, [30.0, 90.0]);
    assert_settled(&mut bus, &file);

    // So does another place. It is measured from the parent that both sides know.
    let transform = Transform { translation: Vec3::X, ..Transform::IDENTITY };
    run(&mut bus, EngineCommand::SetTransform { id: lamp, transform });
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(sent.package.objects[0].fields, ["transform"]);
    assert_eq!(sent.package.objects[0].parent.as_deref(), Some("table"));
    let at = sent.package.objects[0].transform.translation;
    assert!(at.abs_diff_eq(Vec3::new(3.0, 2.0, 3.0), 1e-5), "{at}");

    // It goes to another parent, with everything that moves it.
    let object = file.objects.iter().position(|o| o.id == "lamp").unwrap();
    file.objects[object].parent = None;
    file.objects[object].collections = vec!["small".into()];
    push(&mut bus, &file);
    assert_eq!(bus.scene().parent(holder), Some(named(&bus, "SMALL")));
    assert_eq!(bus.scene().parent(lamp), Some(holder));
    assert_settled(&mut bus, &file);

    // It stands still again.
    let still = Transform { translation: Vec3::new(7.0, 8.0, 9.0), ..Transform::IDENTITY };
    file.objects[object].transform = still;
    file.rigs.clear();
    present(&mut file);
    push(&mut bus, &file);
    assert!(!bus.scene().contains(holder));
    assert_eq!(bus.scene().parent(lamp), Some(named(&bus, "SMALL")));
    assert_eq!(bus.scene().transform(lamp), Some(still));
    assert_eq!(bus.scene().attachment(lamp), None);
    assert_eq!(bus.scene().rigs().count(), 0);
    assert_settled(&mut bus, &file);
}

#[test]
fn moving_lights_go_with_all_that_moved_them() {
    // First still, then moving.
    let mut file = moving();
    let rigs = std::mem::take(&mut file.rigs);
    present(&mut file);
    let mut bus = CommandBus::default();
    push(&mut bus, &file);
    let before = bus.scene().records().len();
    file.rigs = rigs;
    present(&mut file);
    push(&mut bus, &file);
    assert_eq!(bus.scene().records().len(), before + 1);
    let lamp = named(&bus, "LAMP");
    let holder = bus.scene().parent(lamp).unwrap();
    assert!(bus.scene().animator(holder).is_some());
    assert_settled(&mut bus, &file);

    file.objects.retain(|o| o.id != "lamp");
    file.rigs.clear();
    present(&mut file);
    let report = push(&mut bus, &file);
    assert_eq!((report.removed, report.warnings.len()), (1, 0), "{report:?}");
    assert!(!bus.scene().contains(lamp) && !bus.scene().contains(holder));
    assert_eq!((bus.scene().records().len(), bus.scene().rigs().count()), (before - 1, 0));
    assert_settled(&mut bus, &file);
}

/// Actions of armatures have no words for the lights on their bones.
#[test]
fn keyed_lights_on_bones_survive_a_new_version_of_their_clip() {
    let (mut bus, mut file) = (CommandBus::default(), arm());
    push(&mut bus, &file);
    let RigRecord { id, rig, .. } = bus.document().rigs[0].clone();
    let mut rig = (*rig).clone();
    let name = rig.clips[0].name.clone();
    let mut channels = rig.clips[0].channels().to_vec();
    let glow = asset::rig::Channel {
        bone: 1,
        property: asset::rig::Property::LightIntensity,
        interpolation: asset::rig::Interpolation::Linear,
        times: vec![0.0, 1.0],
        values: vec![1.0, 2.0],
    };
    channels.push(glow.clone());
    rig.clips[0] = asset::rig::Clip::new(name.clone(), channels);
    run(&mut bus, EngineCommand::SetRig { id, rig: rig.into() });
    // The other side takes what it can and says what it has now.
    let sent = send(bus.scene(), &read(&file), &Wanted::Shared).unwrap();
    let back = Package { receipts: sent.package.receipts, ..file.clone() };
    let command = confirm(bus.scene(), &read(&back), None).unwrap().unwrap();
    run(&mut bus, command);
    let clip = file.rigs[0].clips.iter_mut().find(|c| c.name == name).unwrap();
    let last = clip.channels[0].values.len() - 1;
    clip.channels[0].values[last] += 0.25;
    let want = clip.channels[0].values.clone();
    let report = push(&mut bus, &file);
    assert_eq!(report.conflicts, vec![]);
    let clip = rig_of(&bus).rig.clips.iter().find(|c| c.name == name).unwrap();
    assert!(clip.channels().iter().any(|c| c.values == want));
    assert!(clip.channels().contains(&glow));
}

fn led(by: &str) -> Option<Driven> {
    Some(Driven { by: vec![by.into()], ..Driven::default() })
}

fn lamp_of(file: &mut Package) -> &mut Object {
    file.objects.iter_mut().find(|o| o.id == "lamp").unwrap()
}

/// Makes the lamp brighter at the end of its clip.
fn brighten(bus: &mut CommandBus) {
    let RigRecord { id, rig, .. } = bus.document().rigs[0].clone();
    let mut rig = (*rig).clone();
    let mut channels = rig.clips[0].channels().to_vec();
    channels[1].values[1] = 90.0;
    rig.clips[0] = asset::rig::Clip::new("Sweep", channels);
    run(bus, EngineCommand::SetRig { id, rig: rig.into() });
}

#[test]
fn movement_that_keys_cannot_hold_has_one_leader() {
    let (mut bus, mut file) = (CommandBus::default(), moving());
    lamp_of(&mut file).driven = led("Track To (Cart)");
    push(&mut bus, &file);
    assert_settled(&mut bus, &file);
    let lamp = named(&bus, "LAMP");
    assert_eq!(bus.scene().driven(lamp).unwrap().by, ["Track To (Cart)"]);
    assert_eq!(bus.document().version, 11, "older builds would not know who leads");
    let start = bus.document();

    // While the other program leads, edits of the movement wait instead of getting lost.
    brighten(&mut bus);
    let transform = Transform::from_translation(Vec3::X);
    run(&mut bus, EngineCommand::SetTransform { id: lamp, transform });
    run(&mut bus, EngineCommand::Rename { id: lamp, name: "Star".into() });
    let sent = send(bus.scene(), &read(&file), &Wanted::Shared).unwrap();
    assert_eq!(sent.package.objects[0].fields, ["name"], "the rest goes over");
    assert!(sent.package.rigs.is_empty());
    let of = |c: &[Conflict]| {
        let all = c.iter().map(|c| (c.id.clone(), c.field.clone(), c.driven));
        all.collect::<std::collections::BTreeSet<_>>()
    };
    let want = [("lamp", "clip:Sweep"), ("lamp", "transform")];
    let want = want.map(|(id, f)| (id.to_owned(), f.to_owned(), true)).into();
    assert_eq!(of(&sent.conflicts), want);
    let place = lamp_of(&mut file).transform;
    take(&mut bus, &mut file, &Wanted::Shared);
    // The file here takes whole objects, but the other program only what `fields` says.
    lamp_of(&mut file).transform = place;
    let waiting = push(&mut bus, &file).conflicts;
    assert_eq!(of(&waiting), want);
    let edited = bus.document();

    // That side's version.
    let one = file.only("lamp");
    assert_eq!(one.rigs.len(), 1);
    push_with(&mut bus, &one, &[("lamp".to_owned(), Side::Other)].into());
    assert_eq!(bus.document().rigs, start.rigs);
    assert_eq!(bus.scene().transform(lamp), Some(Transform::IDENTITY));
    assert_settled(&mut bus, &file);

    // Or this side's, which takes over.
    while bus.document() != edited {
        run(&mut bus, EngineCommand::Undo);
    }
    push_with(&mut bus, &one, &[("lamp".to_owned(), Side::Aether)].into());
    assert!(bus.scene().driven(lamp).unwrap().muted);
    let sent = send(bus.scene(), &read(&file), &Wanted::Shared).unwrap();
    assert_eq!(sent.conflicts, vec![]);
    assert!(sent.package.objects[0].fields.contains(&"driven".to_owned()));
    assert!(sent.package.objects[0].driven.as_ref().unwrap().muted);
    assert_eq!(sent.package.rigs[0].fields, ["clip:Sweep"]);
    take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(file.rigs[0].clips[0].channels[1].values, [30.0, 90.0]);
    assert_settled(&mut bus, &file);

    // It is given back, and its movement with it.
    run(&mut bus, EngineCommand::LeadMovement { id: lamp, aether: false });
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(sent.package.objects[0].fields, ["driven"]);
    assert!(!bus.scene().driven(lamp).unwrap().muted);
    file.rigs[0].clips[0].channels[1].values[1] = 50.0;
    push(&mut bus, &file);
    assert_settled(&mut bus, &file);

    // Whoever leads is also decided over there, and ends when nothing but keys is left.
    lamp_of(&mut file).driven.as_mut().unwrap().muted = true;
    push(&mut bus, &file);
    assert!(bus.scene().driven(lamp).unwrap().muted);
    assert_settled(&mut bus, &file);
    lamp_of(&mut file).driven = None;
    push(&mut bus, &file);
    assert_eq!(bus.scene().driven(lamp), None);
    assert_settled(&mut bus, &file);
    assert_eq!(bus.document().version, 10);
}

#[test]
fn what_cannot_be_handed_over_stays_there() {
    let (mut bus, mut file) = (CommandBus::default(), moving());
    lamp_of(&mut file).driven = Some(Driven { locked: true, ..led("Library").unwrap() });
    push(&mut bus, &file);
    let lamp = named(&bus, "LAMP");
    let take_over = EngineCommand::LeadMovement { id: lamp, aether: true };
    assert!(bus.dispatch(CommandSource::Editor, take_over).is_err());
    brighten(&mut bus);
    let choice = [("lamp".to_owned(), Side::Aether)].into();
    let report = push_with(&mut bus, &file, &choice);
    assert_eq!(report.conflicts.len(), 1);
    assert!(report.warnings[0].contains("cannot be taken over"), "{report:?}");
    // An answer that did not work is taken as it is.
    let refused = file.clone();
    lamp_of(&mut file).driven = led("Track To");
    push_with(&mut bus, &file, &[("*".to_owned(), Side::Other)].into());
    run(&mut bus, EngineCommand::LeadMovement { id: lamp, aether: true });
    let sent = send(bus.scene(), &read(&file), &Wanted::Shared).unwrap();
    let back = Package { receipts: sent.package.receipts, ..refused };
    let command = confirm(bus.scene(), &read(&back), None).unwrap().unwrap();
    run(&mut bus, command);
    let driven = bus.scene().driven(lamp).unwrap();
    assert!(!driven.muted && driven.locked);
}

#[test]
fn keys_made_here_before_something_else_moved_it_there() {
    let mut file = studio();
    let mut bus = CommandBus::default();
    push(&mut bus, &file);
    let lamp = named(&bus, "LAMP");
    let still = bus.document().rigs;
    let animate = EngineCommand::AnimateLamp { id: lamp, holder: None, rig: None, clip: None };
    run(&mut bus, animate.clone());
    lamp_of(&mut file).driven = led("Follow Path");
    let report = push(&mut bus, &file);
    assert_eq!(report.conflicts.len(), 1, "{report:?}");
    assert!(report.conflicts[0].driven);
    let edited = bus.document();
    push_with(&mut bus, &file, &[("lamp".to_owned(), Side::Other)].into());
    assert_eq!(bus.document().rigs, still);
    assert!(mover_of(bus.scene(), lamp).is_none());
    assert_settled(&mut bus, &file);
    assert!(bus.dispatch(CommandSource::Editor, animate).is_err(), "it is led there");
    while bus.document() != edited {
        run(&mut bus, EngineCommand::Undo);
    }
    push_with(&mut bus, &file, &[("lamp".to_owned(), Side::Aether)].into());
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(sent.package.rigs.len(), 1);
    assert_settled(&mut bus, &file);
}

/// The same room in a program that knows bodies.
fn level() -> Package {
    let mut file = Package { format: FORMAT, app: "Unity 6000.3.1f1".into(), ..room() };
    let collider = Collider::Box { half_size: Vec3::new(1.0, 0.5, 2.0) };
    file.objects[1].body = Some(Body { collider, mass: Some(3.0), ..Body::default() });
    file
}

#[test]
fn bodies_follow_both_ways_where_they_are_known() {
    let (mut bus, mut file) = (CommandBus::default(), level());
    push(&mut bus, &file);
    let [table, cup] = ["TABLE", "CUP"].map(|n| named(&bus, n));
    let body = file.objects[1].body;
    assert_eq!(bus.scene().body(table), body);
    assert_eq!(bus.scene().body(cup), None);
    assert_settled(&mut bus, &file);

    run(&mut bus, EngineCommand::SetBody { id: cup, body: Some(Body::fixed()) });
    let sent = take(&mut bus, &mut file, &Wanted::Shared);
    assert_eq!(sent.package.objects[0].fields, ["body"]);
    assert_eq!(file.objects.iter().find(|o| o.id == "cup").unwrap().body, Some(Body::fixed()));
    assert_settled(&mut bus, &file);

    // Both change it, and then it goes away over there.
    let of_table = |file: &mut Package, mass: Option<f32>| {
        let o = file.objects.iter_mut().find(|o| o.id == "table").unwrap();
        o.body = mass.map(|m| Body { mass: Some(m), ..body.unwrap() });
    };
    let heavy = Some(Body { mass: Some(9.0), ..body.unwrap() });
    run(&mut bus, EngineCommand::SetBody { id: table, body: heavy });
    of_table(&mut file, Some(4.0));
    assert_eq!(push(&mut bus, &file).conflicts[0].field, "body");
    assert_eq!(bus.scene().body(table), heavy);
    push_with(&mut bus, &file, &[("table".into(), Side::Other)].into());
    assert_eq!(bus.scene().body(table).unwrap().mass, Some(4.0));
    of_table(&mut file, None);
    assert_eq!(push(&mut bus, &file).conflicts, []);
    assert_eq!(bus.scene().body(table), None);
    assert_settled(&mut bus, &file);
}

#[test]
fn shared_bodies_do_not_keep_what_was_deleted_there() {
    let (mut bus, mut file) = (CommandBus::default(), level());
    push(&mut bus, &file);
    file.objects.clear();
    present(&mut file);
    let report = push(&mut bus, &file);
    assert_eq!(report.removed, 2, "{report:?}");
}

#[test]
fn programs_that_know_no_bodies_never_hear_of_them() {
    let (mut bus, mut file) = (CommandBus::default(), room());
    push(&mut bus, &file);
    let cup = named(&bus, "CUP");
    run(&mut bus, EngineCommand::SetBody { id: cup, body: Some(Body::default()) });
    let link = bus.scene().links().next().unwrap().1.link.clone();
    assert_eq!(count_changes(bus.scene(), &link), 0);
    let new = EntityDesc { body: Some(Body::default()), ..EntityDesc::empty("Crate") };
    run(&mut bus, EngineCommand::Spawn { id: None, parent: None, index: None, entity: new });
    let sent = take(&mut bus, &mut file, &Wanted::All).package;
    assert_eq!(sent.format, OLDEST_FORMAT);
    assert!(!String::from_utf8(sent.to_bytes().unwrap()).unwrap().contains("\"body\""));
    assert_settled(&mut bus, &file);
    assert!(bus.scene().body(cup).is_some());

    // If a later version of it does know them, nothing here is lost unasked.
    file.format = FORMAT;
    assert_eq!(push(&mut bus, &file).conflicts.len(), 2);
    assert!(bus.scene().body(cup).is_some());
}

#[test]
fn impossible_bodies_are_refused() {
    let mut file = level();
    file.objects[1].body = Some(Body { mass: Some(-1.0), ..Body::default() });
    let error = Package::read(&file.to_bytes().unwrap()).unwrap_err().to_string();
    assert!(error.contains("TABLE") && error.contains("mass"), "{error}");
}

#[test]
fn whole_scenes_go_into_a_file_and_come_back() {
    use aether_interchange::{Format, Source, export, import, no_files};
    let mut bus = CommandBus::default();
    push(&mut bus, &arm());
    push(&mut bus, &Package { file: FileInfo { id: "b".into(), ..level().file }, ..level() });
    let out = export(bus.scene(), None, Format::Package, "level").unwrap();
    assert_eq!(out.files[0].0, "level.aetherlink");
    let data = &out.files[0].1;
    let package = Package::read(data).unwrap();
    assert_eq!(package.format, FORMAT);
    assert!(package.receipts.is_empty() && package.objects.iter().all(|o| o.fields.is_empty()));

    let mut new = CommandBus::default();
    let source = Source { name: "level.aetherlink", data, files: &no_files };
    let command = import(new.scene(), Format::Package, &source).unwrap().command;
    run(&mut new, command);
    let counts = |bus: &CommandBus| {
        let all = bus.document().entities;
        let bodies = all.iter().filter(|r| r.entity.body.is_some()).count();
        let skins = all.iter().filter(|r| r.entity.skin.is_some()).count();
        (bodies, skins, bus.scene().images().count(), rig_of(bus).rig.clips.len())
    };
    assert_eq!(counts(&new), counts(&bus));
    assert_eq!(counts(&new).0, 1);
    // A scene that knows the file already still gives all of it, not only what is new.
    let again = export(new.scene(), None, Format::Package, "level").unwrap();
    let again = Package::read(&again.files[0].1).unwrap();
    assert_eq!(again.objects.len(), package.objects.len() + 1);

    // One entity brings only what is below it.
    let table = named(&bus, "TABLE");
    let part = to_package(bus.scene(), Some(table), "table").unwrap();
    assert!(part.objects.iter().any(|o| o.name == "CUP"));
    assert!(part.objects.len() < package.objects.len());
}
