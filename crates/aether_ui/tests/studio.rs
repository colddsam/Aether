//! The 3D studio, used with mouse and keyboard.

mod common;

use aether_core::asset::rig::Morph;
use aether_core::dcc::{BMesh, DccOp, NodeKind, Shape};
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_ui::*;
use common::{CTRL, Harness};
use egui::{Event, Key, Modifiers, PointerButton, vec2};

const NONE: Modifiers = Modifiers::NONE;

fn studio(shape: Shape) -> (Harness, EntityId) {
    let mut h = Harness::new();
    h.click_text("3D Studio");
    h.frames(2);
    let command = CreateMesh {
        id: None,
        parent: None,
        name: Some("Part".into()),
        shape,
        transform: Transform::IDENTITY,
        material: Material::default(),
    };
    let created = h.bus.dispatch(CommandSource::Editor, EngineCommand::CreateMesh(command));
    let id = created.unwrap().created[0];
    h.state.selection = Some(id);
    h.frames(2);
    (h, id)
}

fn mesh(h: &Harness, id: EntityId) -> BMesh {
    let mesh = h.bus.scene().editable_mesh(id).expect("an editable mesh");
    BMesh::clone(&mesh)
}

#[test]
fn shelf_creates_shapes_and_tab_makes_primitives_editable() {
    let mut h = Harness::new();
    h.click_text("3D Studio");
    h.frames(2);
    h.click_text("Torus");
    let torus = h.state.selection.expect("the new shape is selected");
    assert_eq!(mesh(&h, torus).euler_characteristic(), 0);

    let id = h.spawn(common::cube());
    h.state.selection = Some(id);
    h.frames(1);
    h.key(Key::Tab, NONE);
    assert_eq!(h.state.studio_mode(), StudioMode::Edit);
    assert_eq!(mesh(&h, id).face_count(), 6);
    h.key(Key::Tab, NONE);
    assert_eq!(h.state.studio_mode(), StudioMode::Object);
    // Undo turns it back into a primitive, which has nothing to edit.
    h.key(Key::Tab, NONE);
    h.key(Key::Z, CTRL);
    h.frames(1);
    assert!(h.bus.scene().editable_mesh(id).is_none());
    assert_eq!(h.state.studio_mode(), StudioMode::Object);
}

#[test]
fn grab_takes_an_axis_and_an_exact_distance() {
    let (mut h, id) = studio(Shape::CUBE);
    let depth = h.bus.undo_depth();
    let center = h.project(Vec3::ZERO);
    h.move_to(center);
    for key in [Key::G, Key::X] {
        h.key(key, NONE);
    }
    h.move_to(center + vec2(80.0, 40.0));
    let moved = h.bus.scene().transform(id).unwrap().translation;
    assert!(moved.x.abs() > 0.1 && moved.y == 0.0 && moved.z == 0.0, "{moved}");
    for key in [Key::Num2, Key::Period, Key::Num5] {
        h.key(key, NONE);
    }
    h.key(Key::Enter, NONE);
    assert_eq!(h.bus.scene().transform(id).unwrap().translation, Vec3::X * 2.5);
    assert_eq!(h.bus.undo_depth(), depth + 1);

    // The right button takes everything back and neither moves the camera nor selects.
    h.key(Key::S, NONE);
    h.move_to(center + vec2(200.0, 0.0));
    assert_ne!(h.bus.scene().transform(id).unwrap().scale, Vec3::ONE);
    let camera = h.state.camera;
    h.drag(center, center + vec2(50.0, 0.0), PointerButton::Secondary);
    assert_eq!(h.state.camera.yaw, camera.yaw);
    assert_eq!(h.bus.scene().transform(id).unwrap().scale, Vec3::ONE);
    assert_eq!((h.bus.undo_depth(), h.state.selection), (depth + 1, Some(id)));
}

#[test]
fn faces_are_picked_and_extruded() {
    let (mut h, id) = studio(Shape::CUBE);
    h.key(Key::Tab, NONE);
    h.key(Key::Num3, NONE);
    let top = h.project(Vec3::Y * 0.5);
    h.click(top);
    let selected = mesh(&h, id);
    let faces: Vec<_> = selected.selected_faces().map(|f| selected.face_center(f)).collect();
    assert_eq!(faces, [Vec3::Y * 0.5]);

    let depth = h.bus.undo_depth();
    h.key(Key::E, NONE);
    h.move_to(top - vec2(0.0, 30.0));
    h.move_to(top - vec2(0.0, 80.0));
    h.click(top - vec2(0.0, 80.0));
    let extruded = mesh(&h, id);
    assert_eq!(extruded.face_count(), 10);
    let height = extruded.selection_center().unwrap().y;
    // The face follows the pointer.
    let reached = h.project(Vec3::Y * height);
    assert!((reached - (top - vec2(0.0, 80.0))).length() < 6.0, "{height}");
    assert_eq!(h.bus.undo_depth(), depth + 1);
    assert!(extruded.is_closed_manifold());

    // Cancelling removes the new geometry as well.
    h.key(Key::I, NONE);
    h.move_to(top - vec2(60.0, 80.0));
    h.move_to(top - vec2(90.0, 80.0));
    assert_eq!(mesh(&h, id).face_count(), 14);
    h.key(Key::Escape, NONE);
    assert_eq!(mesh(&h, id), extruded);
    assert_eq!(h.bus.undo_depth(), depth + 1);
}

#[test]
fn loop_cut_follows_the_pointer_then_slides() {
    let (mut h, id) = studio(Shape::CUBE);
    h.key(Key::Tab, NONE);
    // The front right vertical edge, a little off its middle.
    let edge = h.project(Vec3::new(0.5, 0.1, 0.5));
    h.move_to(edge);
    h.key(Key::R, CTRL);
    h.move_to(edge + vec2(1.0, 0.0));
    let wheel = Event::MouseWheel {
        source: egui::MouseWheelSource::Wheel,
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        modifiers: NONE,
    };
    let distance = h.state.camera.distance;
    h.frame(vec![wheel], NONE);
    h.frames(20);
    assert_eq!(h.state.camera.distance, distance, "the wheel changes the cuts, not the zoom");
    assert_eq!(mesh(&h, id).face_count(), 6 + 8, "two cuts around four sides");
    h.click(edge);
    h.click(edge);
    let cut = mesh(&h, id);
    assert_eq!(cut.face_count(), 14);
    assert!(cut.verts().all(|(_, v)| v.position.x.abs() == 0.5 && v.position.z.abs() == 0.5));
}

#[test]
fn rectangles_loops_and_shortcuts_select() {
    let (mut h, id) = studio(Shape::CYLINDER);
    h.key(Key::Tab, NONE);
    let count = |h: &Harness| mesh(h, id).selected_verts().count();
    h.key(Key::A, NONE);
    assert_eq!(count(&h), 64);
    h.key(Key::A, Modifiers::ALT);
    assert_eq!(count(&h), 0);
    // Without X-ray only the visible half of the lower ring is selected.
    let (low, high) = (h.project(Vec3::new(-1.2, -0.5, 0.0)), h.project(Vec3::new(1.2, -0.5, 0.0)));
    let area = (low + vec2(0.0, -6.0), high + vec2(0.0, 120.0));
    h.drag(area.0, area.1, PointerButton::Primary);
    let visible = count(&h);
    assert!((8..32).contains(&visible), "{visible}");
    h.key(Key::Z, Modifiers::ALT);
    h.drag(area.0, area.1, PointerButton::Primary);
    assert!(count(&h) > visible);
    h.key(Key::Z, Modifiers::ALT);

    h.key(Key::Num2, NONE);
    // In the middle of an edge: at a corner three of them are equally near.
    let angle = std::f32::consts::TAU / 64.0;
    let rim = h.project(Vec3::new(angle.sin() * 0.5, 0.5, angle.cos() * 0.5));
    h.click_with(rim, PointerButton::Primary, Modifiers::ALT);
    assert_eq!(mesh(&h, id).selected_edges().count(), 32, "the whole rim");
}

#[test]
fn a_refused_edit_explains_itself_and_changes_nothing() {
    let (mut h, id) = studio(Shape::CUBE);
    h.key(Key::Tab, NONE);
    h.key(Key::A, Modifiers::ALT);
    let before = mesh(&h, id);
    h.key(Key::E, NONE);
    h.frames(1);
    assert!(h.find("Select something first.").is_some(), "{:?}", h.texts);
    assert_eq!(mesh(&h, id), before);
}

#[test]
fn the_latest_operator_can_be_adjusted() {
    let (mut h, id) = studio(Shape::CUBE);
    h.key(Key::Tab, NONE);
    h.key(Key::A, NONE);
    let depth = h.bus.undo_depth();
    h.click_text("Subdivide");
    h.frames(1);
    assert_eq!(mesh(&h, id).face_count(), 24);
    let label = h.at("Levels");
    let value = h.texts.iter().find(|(t, r)| t == "1" && (r.center().y - label.y).abs() < 6.0);
    let field = value.expect("the field for the levels").1.center();
    h.drag(field, field + vec2(40.0, 0.0), PointerButton::Primary);
    let faces = mesh(&h, id).face_count();
    assert!(faces >= 96, "{faces}");
    assert_eq!(h.bus.undo_depth(), depth + 1);
    h.key(Key::Z, CTRL);
    assert_eq!(mesh(&h, id).face_count(), 6);
}

#[test]
fn a_sculpt_stroke_is_one_step_and_escape_cancels_it() {
    let (mut h, id) = studio(Shape::UV_SPHERE);
    h.click_text("Sculpt");
    h.frames(2);
    assert_eq!(h.state.studio_mode(), StudioMode::Sculpt);
    let before = mesh(&h, id);
    let depth = h.bus.undo_depth();
    let center = h.project(Vec3::ZERO);

    h.move_to(center);
    h.button(center, PointerButton::Primary, true);
    h.move_to(center + vec2(20.0, 0.0));
    assert!(h.state.sculpted().is_some_and(|(_, s)| s.is_stroking()));
    assert_eq!(mesh(&h, id), before, "nothing is committed while the button is held");
    h.key(Key::Escape, NONE);
    h.move_to(center + vec2(40.0, 0.0));
    h.button(center, PointerButton::Primary, false);
    h.frames(2);
    assert_eq!((mesh(&h, id), h.bus.undo_depth()), (before.clone(), depth));

    h.drag(center, center + vec2(40.0, 0.0), PointerButton::Primary);
    let after = mesh(&h, id);
    assert_eq!(h.bus.undo_depth(), depth + 1);
    let farthest = |m: &BMesh| m.verts().map(|(_, v)| v.position.length()).fold(0.0, f32::max);
    assert!(farthest(&after) > farthest(&before) + 0.005);
    // The preview is the committed mesh, also after undo.
    assert!(h.state.sculpted().is_some_and(|(_, s)| s.matches(&after)));
    h.key(Key::Z, CTRL);
    h.frames(1);
    assert!(h.state.sculpted().is_some_and(|(_, s)| s.matches(&mesh(&h, id))));
    assert_eq!(mesh(&h, id), before);
}

#[test]
fn seams_and_unwrapping_show_in_the_uv_editor() {
    let (mut h, id) = studio(Shape::CUBE);
    h.click_text("UV");
    h.frames(2);
    assert_eq!(h.state.studio_mode(), StudioMode::Uv);
    assert!(h.texts.iter().any(|(t, _)| t.starts_with("Drag to move")), "the UV tab is in front");
    h.key(Key::A, NONE);
    h.click_text("Mark seam");
    h.click_text("Unwrap along seams");
    h.frames(1);
    assert!(h.find("6 pieces").is_some(), "{:?}", h.texts);
    assert!(mesh(&h, id).edges().all(|(_, e)| e.seam));
}

#[test]
fn node_materials_are_built_with_the_mouse() {
    let (mut h, id) = studio(Shape::CUBE);
    let create = h.texts.iter().filter(|(t, _)| t == "Create node material");
    let create = create.map(|(_, r)| r.center()).max_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
    h.click(create);
    h.frames(2);
    let graph = h.bus.scene().material_graph(id).expect("a node material");
    let nodes = |h: &Harness| {
        let graph = &h.bus.scene().graph(graph).unwrap().graph;
        graph.nodes().map(|(id, n)| (id, n.clone())).collect::<Vec<_>>()
    };
    assert_eq!(nodes(&h).len(), 1);

    // Right-click, search, Enter.
    let surface = h.at("Principled BSDF");
    let empty = surface + vec2(-260.0, 10.0);
    h.click_with(empty, PointerButton::Secondary, NONE);
    h.frames(1);
    h.frame(vec![Event::Text("voro".into())], NONE);
    h.key(Key::Enter, NONE);
    h.frames(2);
    let added = nodes(&h);
    assert_eq!(added.len(), 2);
    assert_eq!(added[1].1.kind, NodeKind::Voronoi);

    // Pull a wire from the colour output to the base colour.
    let row = |h: &Harness, text: &str, right_of: f32| {
        let mut found = h.texts.iter().filter(|(t, r)| t == text && r.left() > right_of);
        found.next().unwrap_or_else(|| panic!("{text}: {:?}", h.texts)).1
    };
    let title = row(&h, "Voronoi", 0.0);
    let output = row(&h, "Color", title.left());
    let input = row(&h, "Base color", title.left());
    let scale =
        title.height() / h.texts.iter().find(|(t, _)| t == "Shader nodes").unwrap().1.height();
    let from = egui::pos2(output.right() + 11.0 * scale, output.center().y);
    let to = egui::pos2(input.left() - 11.0 * scale, input.center().y);
    let depth = h.bus.undo_depth();
    h.drag(from, to, PointerButton::Primary);
    let links = |h: &Harness| h.bus.scene().graph(graph).unwrap().graph.links().count();
    assert_eq!((links(&h), h.bus.undo_depth()), (1, depth + 1));
    // Pulling it off and dropping it on the canvas removes it.
    h.drag(to, from + vec2(6.0, 40.0), PointerButton::Primary);
    assert_eq!(links(&h), 0);

    // Nodes move as one step; Delete removes the node, not the object.
    let before = nodes(&h)[1].1.position;
    let title = row(&h, "Voronoi", 0.0).center();
    h.drag(title, title + vec2(-30.0, 20.0), PointerButton::Primary);
    assert_ne!(nodes(&h)[1].1.position, before);
    assert_eq!(h.bus.undo_depth(), depth + 3);
    h.key(Key::Delete, NONE);
    assert_eq!(nodes(&h).len(), 1);
    assert!(h.bus.scene().contains(id));
}

#[test]
fn every_shelf_button_works_on_a_selection() {
    for button in ["Extrude", "Inset", "Bevel", "Loop cut", "Grab", "Rotate", "Scale"] {
        let (mut h, id) = studio(Shape::CUBE);
        h.key(Key::Tab, NONE);
        h.key(Key::Num3, NONE);
        h.click(h.project(Vec3::Y * 0.5));
        let before = mesh(&h, id);
        h.click_text(button);
        let at = h.project(Vec3::new(0.5, 0.0, 0.5));
        h.move_to(at);
        h.move_to(at + vec2(3.0, -12.0));
        if button == "Loop cut" {
            h.click(at);
        }
        h.click(at + vec2(3.0, -12.0));
        assert_ne!(mesh(&h, id), before, "{button}");
        mesh(&h, id).validate_topology().unwrap();
    }
    let (mut h, id) = studio(Shape::CUBE);
    h.key(Key::Tab, NONE);
    let op = DccOp::SetShading { smooth: true, sharp_angle_degrees: None };
    h.bus.dispatch(CommandSource::Editor, EngineCommand::Dcc(DccCommand { id, op })).unwrap();
    for button in ["Merge by distance", "Recalculate normals", "Flip normals", "Flat", "Invert"] {
        h.click_text(button);
        assert!(!h.bus.log().back().unwrap().is_error, "{button}: {:?}", h.bus.log().back());
    }
}

#[test]
fn skeletons_are_built_and_painted_with_the_mouse() {
    let tall = Shape::Cylinder { radius: 0.3, height: 2.0, segments: 16 };
    let (mut h, id) = studio(tall);
    let depth = h.bus.undo_depth();
    h.click_text("Rig");
    h.frames(2);
    assert_eq!(h.state.studio_mode(), StudioMode::Rig);
    // It turned the shape into a mesh, as other modes do.
    let started = h.bus.undo_depth();
    assert!(started <= depth + 1);
    h.click_text("New skeleton");
    h.wait_for_weights();
    assert_eq!(h.bus.undo_depth(), started + 1);
    let rig = h.bus.scene().skin(id).expect("a skin").rig;
    let bones = |h: &Harness| h.bus.scene().rig(rig).unwrap().rig.bones.clone();
    let names = |h: &Harness| bones(h).iter().map(|b| b.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&h), ["Root", "Bone"]);

    // E goes on from the chosen bone, and dragging a joint is one step.
    h.key(Key::E, NONE);
    h.frames(1);
    assert_eq!(names(&h), ["Root", "Bone", "Bone 2"]);
    assert_eq!(bones(&h)[2].parent, Some(1));
    let rest = bones(&h)[2].rest.translation;
    let steps = h.bus.undo_depth();
    let joint = h.project(Vec3::Y);
    h.drag(joint, joint + vec2(60.0, -20.0), PointerButton::Primary);
    let moved = bones(&h)[2].rest.translation;
    assert!(moved.distance(rest) > 0.05, "{moved}");
    assert_eq!(h.bus.undo_depth(), steps + 1);
    let expected = joint + vec2(60.0, -20.0);
    let reached = h.project(moved);
    assert!((reached - expected).length() < 3.0, "{reached} {expected}");
    // Escape takes a drag back.
    h.move_to(expected);
    h.button(expected, PointerButton::Primary, true);
    h.move_to(expected + vec2(30.0, 30.0));
    h.move_to(expected + vec2(40.0, 30.0));
    h.key(Key::Escape, NONE);
    h.button(expected, PointerButton::Primary, false);
    h.frames(1);
    assert_eq!((bones(&h)[2].rest.translation, h.bus.undo_depth()), (moved, steps + 1));
    assert!(h.state.overlay(1.0).is_none() && h.state.weight_overlay(h.bus.scene()).is_none());

    h.click_text("Weights");
    h.frames(2);
    // Nothing in the shelf may push the rest out of it.
    let widest = h.texts.iter().filter(|(t, _)| t.starts_with("Drag a joint") || t == "Bones");
    assert!(widest.map(|(_, r)| r.right()).all(|right| right < 220.0), "{:?}", h.texts);
    let overlay = h.state.weight_overlay(h.bus.scene()).expect("weights are shown");
    assert_eq!((overlay.entity, overlay.bone), (id, 2));
    let ties = |h: &Harness| h.bus.scene().ties_of(id).unwrap().weights;
    let before = ties(&h);
    let steps = h.bus.undo_depth();
    // Low on the front, where the last bone moves little.
    let low = h.project(Vec3::new(0.0, -0.9, 0.3));
    h.drag(low, low + vec2(40.0, 0.0), PointerButton::Primary);
    assert_ne!(ties(&h), before);
    assert_eq!(h.bus.undo_depth(), steps + 1);
    h.key(Key::Z, CTRL);
    assert_eq!(ties(&h), before);
    h.click_text("Set weight");
    assert!(ties(&h).iter().all(|w| w.bones[0] == 2 && w.weights[0] == u16::MAX));
    h.click_text("Automatic weights");
    h.wait_for_weights();
    assert!(ties(&h).iter().any(|w| w.bones[0] == 0));

    // Removing a bone removes neither the object nor the skin.
    h.click_text("Bones");
    h.frames(1);
    h.key(Key::Delete, NONE);
    h.frames(1);
    assert_eq!(names(&h), ["Root", "Bone"]);
    assert!(h.bus.scene().contains(id) && h.bus.scene().skin(id).is_some());
}

#[test]
fn bones_are_posed_and_recorded_with_the_mouse() {
    let (mut h, id) = studio(Shape::Cylinder { radius: 0.3, height: 2.0, segments: 16 });
    h.click_text("Rig");
    h.frames(2);
    h.click_text("New skeleton");
    h.wait_for_weights();
    h.key(Key::E, NONE);
    h.frames(1);
    let rig = h.bus.scene().skin(id).unwrap().rig;
    let asset = |h: &Harness| h.bus.scene().rig(rig).unwrap().rig.clone();
    let rest = asset(&h).bones.clone();
    h.click_text("Pose");
    h.frames(2);
    // Without a clip, nothing could keep a pose.
    let [middle, top] = [Vec3::ZERO, Vec3::Y].map(|p| h.project(p));
    h.drag(top, top + vec2(60.0, 40.0), PointerButton::Primary);
    assert!(asset(&h).clips.is_empty());
    let steps = h.bus.undo_depth();
    h.click_text("New clip");
    h.frames(2);
    assert_eq!((asset(&h).clips.len(), h.bus.undo_depth()), (1, steps + 1));
    // It plays in the game, unless something else does.
    assert_eq!(h.bus.scene().animator(id).unwrap().clip, Some(0));

    // Turning the bone in the middle until the top is to its right is one key and one step.
    let reach = (top - middle).length();
    let right = middle + vec2(reach, 0.0);
    h.drag(top, right, PointerButton::Primary);
    assert_eq!(h.bus.undo_depth(), steps + 2);
    let clip = asset(&h).clips[0].clone();
    let [channel] = clip.channels() else { panic!("{clip:?}") };
    assert_eq!((channel.bone, channel.times.as_slice()), (1, &[0.0][..]));
    let turn = Quat::from_slice(&channel.values);
    let tip = h.project(turn * Vec3::Y);
    assert!(((tip - middle).angle() - (right - middle).angle()).abs() < 0.02, "{tip} {right}");
    assert_eq!(asset(&h).bones, rest, "the resting pose stays");
    let posing = h.state.posing(h.bus.scene()).expect("the viewport shows the pose");
    assert_eq!((posing.entity, posing.clip, posing.seconds), (id, Some(0), 0.0));
    assert!(posing.bones.is_empty(), "all of it has keys");

    // Escape takes a drag back, and the pose with it.
    let right = tip;
    h.move_to(right);
    h.button(right, PointerButton::Primary, true);
    h.move_to(right + vec2(-30.0, 60.0));
    h.move_to(right + vec2(-40.0, 60.0));
    assert_ne!(asset(&h).clips[0], clip);
    h.key(Key::Escape, NONE);
    h.button(right, PointerButton::Primary, false);
    h.frames(1);
    assert_eq!((&asset(&h).clips[0], h.bus.undo_depth()), (&clip, steps + 2));

    // Without auto key, a pose is only shown until it gets one.
    h.click_text("Auto key");
    for _ in 0..30 {
        h.key(Key::ArrowRight, NONE);
    }
    h.drag(right, top, PointerButton::Primary);
    h.frames(2);
    assert_eq!(h.bus.undo_depth(), steps + 2);
    assert_eq!(h.state.posing(h.bus.scene()).unwrap().bones.len(), 1);
    assert!(h.texts.iter().any(|(t, _)| t.contains("no key yet")));
    h.key(Key::K, NONE);
    h.frames(1);
    assert_eq!(h.bus.undo_depth(), steps + 3);
    assert!(h.state.posing(h.bus.scene()).unwrap().bones.is_empty());
    assert_eq!(asset(&h).clips[0].seconds(), 1.0);

    // Moving a bone while the clip runs records it, again in one step.
    h.key(Key::ArrowLeft, NONE);
    h.key(Key::Space, NONE);
    let from = h.state.posing(h.bus.scene()).unwrap().seconds;
    h.move_to(top);
    h.button(top, PointerButton::Primary, true);
    for i in 0..30 {
        let scene = h.bus.scene();
        h.state.advance_preview(scene, 1.0 / 60.0);
        h.move_to(top + vec2(i as f32 * 3.0, 0.0));
    }
    assert_eq!(h.bus.undo_depth(), steps + 3);
    h.button(top + vec2(87.0, 0.0), PointerButton::Primary, false);
    h.frames(1);
    assert_eq!(h.bus.undo_depth(), steps + 4);
    let times = asset(&h).clips[0].channels()[0].times.clone();
    assert!(times.len() >= 12 && *times.last().unwrap() > from + 0.4, "{times:?}");
    h.key(Key::Z, CTRL);
    assert_eq!(asset(&h).clips[0].channels()[0].times.len(), 2);
    h.key(Key::Space, NONE);

    // Clips can be copied and removed.
    h.click_text("Copy clip");
    h.frames(1);
    assert_eq!(asset(&h).clips[1].name, "Clip copy");
    h.click_text("Remove clip");
    h.frames(1);
    assert_eq!(asset(&h).clips.len(), 1);
    // Other tabs show the mesh at rest again.
    h.click_text("Bones");
    h.frames(1);
    assert_eq!(h.state.posing(h.bus.scene()), None);
}

#[test]
fn shapes_are_keyed_with_sliders() {
    let (mut h, id) = studio(Shape::Cylinder { radius: 0.3, height: 2.0, segments: 16 });
    h.click_text("Rig");
    h.frames(2);
    h.click_text("New skeleton");
    h.wait_for_weights();
    let rig = h.bus.scene().skin(id).unwrap().rig;
    let asset = |h: &Harness| h.bus.scene().rig(rig).unwrap().rig.clone();
    let mut with_shapes = asset(&h).as_ref().clone();
    let shape = |name: &str| Morph { name: name.into(), rest: 0.0 };
    with_shapes.morphs = vec![shape("Smile"), shape("Blink")];
    let command = EngineCommand::SetRig { id: rig, rig: with_shapes.into() };
    h.bus.dispatch(CommandSource::Editor, command).unwrap();
    h.frames(2);
    h.click_text("Pose");
    h.frames(2);
    h.click_text("New clip");
    h.frames(2);
    let keys = |h: &Harness| -> Vec<(u16, Vec<f32>, Vec<f32>)> {
        let clip = asset(h).clips[0].clone();
        clip.channels().iter().map(|c| (c.bone, c.times.clone(), c.values.clone())).collect()
    };
    let place = |h: &Harness, text: &str| {
        h.texts.iter().find(|(t, _)| t == text).unwrap_or_else(|| panic!("no {text}")).1
    };
    let steps = h.bus.undo_depth();
    // The button in front of the name keeps the weight as it is.
    h.click(place(&h, "Smile").left_center() - vec2(30.0, 0.0));
    h.frames(2);
    assert_eq!((keys(&h), h.bus.undo_depth()), (vec![(0, vec![0.0], vec![0.0])], steps + 1));

    // The slider below the name sets a key at the moment that is shown. A drag is one step.
    for _ in 0..30 {
        h.key(Key::ArrowRight, NONE);
    }
    h.frames(1);
    let slider = place(&h, "Smile").left_center() + vec2(-20.0, 24.0);
    h.drag(slider, slider + vec2(60.0, 0.0), PointerButton::Primary);
    h.frames(2);
    let [(0, times, values)] = &keys(&h)[..] else { panic!("{:?}", keys(&h)) };
    assert_eq!((times.as_slice(), h.bus.undo_depth()), (&[0.0, 1.0][..], steps + 2));
    let weight = values[1];
    assert!((0.1..=1.0).contains(&weight), "{weight}");
    h.key(Key::Z, CTRL);
    assert_eq!(keys(&h)[0].1, [0.0]);

    // Without auto key it only shows, until K keeps it.
    h.click_text("Auto key");
    h.drag(slider, slider + vec2(60.0, 0.0), PointerButton::Primary);
    h.frames(2);
    assert_eq!(h.state.posing(h.bus.scene()).unwrap().shapes, [(0, weight)]);
    assert_eq!(keys(&h)[0].1, [0.0]);
    h.key(Key::K, NONE);
    h.frames(2);
    assert_eq!(keys(&h), [(0, vec![0.0, 1.0], vec![0.0, weight])], "only what has changed");
    assert!(h.state.posing(h.bus.scene()).unwrap().shapes.is_empty());

    // The same button takes the key away again.
    h.click_text("Unkey");
    h.frames(2);
    assert_eq!(keys(&h)[0].1, [0.0]);
}

#[test]
fn keys_are_moved_along_the_timeline() {
    let (mut h, id) = studio(Shape::Cylinder { radius: 0.3, height: 2.0, segments: 16 });
    h.click_text("Rig");
    h.frames(2);
    h.click_text("New skeleton");
    h.wait_for_weights();
    h.click_text("Pose");
    h.frames(2);
    h.click_text("New clip");
    h.frames(2);
    h.click_text("Key all bones");
    h.frames(2);
    let rig = h.bus.scene().skin(id).unwrap().rig;
    let times =
        |h: &Harness| h.bus.scene().rig(rig).unwrap().rig.clips[0].channels()[0].times.clone();
    assert_eq!(times(&h), [0.0]);
    let label = |h: &Harness, text: &str| {
        let play = h.texts.iter().find(|(t, _)| t == "Play").expect("a timeline").1;
        let near = |r: &egui::Rect| (r.center().y - play.center().y).abs() < 40.0;
        let found = h.texts.iter().find(|(t, r)| t == text && near(r) && r.left() > play.right());
        found.unwrap_or_else(|| panic!("no {text}: {:?}", h.texts)).1.center()
    };
    let steps = h.bus.undo_depth();
    let row = vec2(0.0, 36.0);
    let (start, end) = (label(&h, "0") + row, label(&h, "1") + row);
    h.drag(start, end, PointerButton::Primary);
    assert_eq!((times(&h), h.bus.undo_depth()), (vec![1.0], steps + 1));
    assert_eq!(h.state.posing(h.bus.scene()).unwrap().seconds, 1.0);
    // Above the keys, the pointer only chooses the moment.
    h.click(label(&h, "0") + vec2(0.0, 8.0));
    assert_eq!(h.state.posing(h.bus.scene()).unwrap().seconds, 0.0);
    assert_eq!(times(&h), [1.0]);
}

/// No frame waits for automatic weights, and what changes in the meantime counts.
#[test]
fn automatic_weights_do_not_hold_up_the_editor() {
    let (mut h, id) = studio(Shape::Cylinder { radius: 0.3, height: 2.0, segments: 48 });
    for _ in 0..2 {
        let op = DccOp::Subdivide { levels: 2 };
        h.bus.dispatch(CommandSource::Editor, EngineCommand::Dcc(DccCommand { id, op })).unwrap();
    }
    h.click_text("Rig");
    h.frames(2);
    let steps = h.bus.undo_depth();
    h.click_text("New skeleton");
    let is_waiting = |h: &Harness| h.texts.iter().any(|(t, _)| t == "Finding weights");
    // The click itself takes a few frames, in which a fast computer could already be done.
    assert!(is_waiting(&h) || h.bus.scene().skin(id).is_some());
    // Moving the object is still possible, and the mesh stays where it is then.
    let transform = Transform::from_translation(Vec3::X);
    h.bus.dispatch(CommandSource::Agent, EngineCommand::SetTransform { id, transform }).unwrap();
    h.wait_for_weights();
    assert!(!is_waiting(&h));
    assert_eq!(h.bus.undo_depth(), steps + 2);
    let count = |h: &Harness| h.bus.scene().ties_of(id).unwrap().weights.len();
    let points = count(&h);
    assert!(points > 5_000, "{points}");

    // Work for a mesh that was changed starts over.
    h.click_text("Automatic weights");
    let op = DccOp::Subdivide { levels: 1 };
    h.bus.dispatch(CommandSource::Agent, EngineCommand::Dcc(DccCommand { id, op })).unwrap();
    h.wait_for_weights();
    assert!(count(&h) > points * 3, "{}", count(&h));
    let steps = h.bus.undo_depth();
    // Cancelled work changes nothing.
    h.click_text("Automatic weights");
    if is_waiting(&h) {
        h.click_text("Cancel");
        h.wait_for_weights();
        assert_eq!(h.bus.undo_depth(), steps);
    }
    // Nor does work for a scene that is no longer open, although this one has the same numbers.
    let scene = h.bus.document();
    h.click_text("Automatic weights");
    if is_waiting(&h) {
        h.bus.dispatch(CommandSource::Editor, EngineCommand::LoadScene { scene }).unwrap();
        h.wait_for_weights();
        assert_eq!(h.bus.undo_depth(), 0);
    }
}
