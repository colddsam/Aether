//! The 3D studio, used with mouse and keyboard.

mod common;

use aether_core::dcc::{BMesh, DccOp, NodeKind, Shape};
use aether_core::glam::Vec3;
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
