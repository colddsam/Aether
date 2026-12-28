//! Selection, gizmos, panels and prompts of the editor.

mod common;

use aether_core::glam::Vec3;
use aether_core::*;
use aether_ui::*;
use common::{CTRL, Harness, cube};
use egui::{Key, Modifiers, PointerButton, pos2, vec2};

#[test]
fn clicking_the_viewport_selects_and_deselects() {
    let mut h = Harness::new();
    let at = Vec3::new(1.5, 0.5, 0.0);
    let id = h.spawn(cube().at(Transform::from_translation(at)));
    h.click(h.project(at));
    assert_eq!(h.state.selection, Some(id));
    h.click(h.project(Vec3::new(-3.0, 0.0, 1.0)));
    assert_eq!(h.state.selection, None);
}

#[test]
fn dragging_a_gizmo_axis_is_one_undo_step() {
    let mut h = Harness::new();
    let id = h.spawn(cube());
    h.state.selection = Some(id);
    h.frames(1);
    let start = h.bus.undo_depth();
    // The X arrow is 92 pixels long: grab it at about 60.
    let origin = h.project(Vec3::ZERO);
    let along = (h.project(Vec3::X) - origin).normalized();
    h.drag(origin + along * 60.0, origin + along * 200.0, PointerButton::Primary);
    let moved = h.bus.scene().transform(id).unwrap().translation;
    assert!(moved.x > 0.8 && moved.y.abs() < 1e-3 && moved.z.abs() < 1e-3, "{moved}");
    assert_eq!(h.bus.undo_depth(), start + 1);
    assert_eq!(h.state.selection, Some(id), "a drag is not a click");
    h.key(Key::Z, CTRL);
    assert_eq!(h.bus.scene().transform(id).unwrap().translation, Vec3::ZERO);
    h.key(Key::Y, CTRL);
    assert_eq!(h.bus.scene().transform(id).unwrap().translation, moved);
}

#[test]
fn assets_can_be_dropped_into_the_viewport() {
    let mut h = Harness::new();
    let target = Vec3::new(1.0, 0.0, 1.0);
    h.drag(h.at("Sphere"), h.project(target), PointerButton::Primary);
    let id = h.state.selection.expect("the new entity is selected");
    let sphere = h.bus.scene().transform(id).unwrap().translation;
    assert!(sphere.abs_diff_eq(target + Vec3::Y * 0.5, 0.05), "{sphere}");
}

#[test]
fn camera_moves_without_touching_the_scene() {
    let mut h = Harness::new();
    let center = h.project(h.state.camera.focus);
    let before = h.state.camera;
    h.drag(center, center + vec2(80.0, 30.0), PointerButton::Middle);
    assert_ne!(h.state.camera.yaw, before.yaw);
    assert_eq!(h.state.camera.focus, before.focus);
    let eye = h.state.camera.eye();
    h.drag(center, center + vec2(80.0, 30.0), PointerButton::Secondary);
    assert!(h.state.camera.eye().abs_diff_eq(eye, 1e-3));
    assert_eq!(h.bus.revision(), 0);
}

#[test]
fn outliner_selects_and_reparents() {
    let mut h = Harness::new();
    let a = h.spawn(cube().named("Alpha"));
    let b = h.spawn(cube().named("Beta"));
    h.frames(2);
    h.click_text("Beta");
    assert_eq!(h.state.selection, Some(b));
    h.drag(h.at("Beta"), h.at("Alpha"), PointerButton::Primary);
    assert_eq!(h.bus.scene().parent(b), Some(a));
    // Parents cannot be dropped on their own children.
    h.frames(1);
    h.drag(h.at("Alpha"), h.at("Beta"), PointerButton::Primary);
    assert_eq!(h.bus.scene().parent(a), None);
}

#[test]
fn shortcuts_edit_the_selection_but_not_while_typing() {
    let mut h = Harness::new();
    let id = h.spawn(cube().named("Alpha"));
    h.state.selection = Some(id);
    h.frames(2);
    h.key(Key::D, CTRL);
    assert_eq!(h.bus.scene().len(), 2);
    h.click_text("Search");
    h.key(Key::Delete, Modifiers::NONE);
    assert_eq!(h.bus.scene().len(), 2, "Delete belongs to the text field");
    h.key(Key::Escape, Modifiers::NONE);
    h.key(Key::Delete, Modifiers::NONE);
    assert_eq!(h.bus.scene().len(), 1);
}

#[test]
fn inspector_slider_drag_is_one_undo_step() {
    let mut h = Harness::new();
    let id = h.spawn(cube());
    h.state.selection = Some(id);
    h.frames(2);
    let depth = h.bus.undo_depth();
    let label = h.at("Metallic");
    let track = pos2(label.x + 90.0, label.y);
    h.drag(track, track + vec2(60.0, 0.0), PointerButton::Primary);
    assert!(h.bus.scene().material(id).unwrap().metallic > 0.2);
    assert_eq!(h.bus.undo_depth(), depth + 1);
}

#[test]
fn unsaved_changes_prompt_reports_the_answer() {
    let mut h = Harness::new();
    for (button, expected) in [
        ("Save", Some(UiAction::SaveThen(PendingStep::NewScene))),
        ("Don't save", Some(UiAction::DiscardThen(PendingStep::NewScene))),
        ("Cancel", None),
    ] {
        h.state.confirm = Some(PendingStep::NewScene);
        h.frames(3);
        h.other.clear();
        h.click_text(button);
        assert_eq!(h.other.pop(), expected);
        assert_eq!(h.state.confirm, None);
    }
}

#[test]
fn every_mode_and_play_button_work() {
    let mut h = Harness::new();
    h.click_text("3D Studio");
    h.frames(2);
    assert!(h.find("Add mesh").is_some() && h.find("Shader nodes").is_some());
    h.click_text("Agent-First");
    h.frames(2);
    assert!(h.find("Agent activity").is_some() && h.find("Viewport").is_some());
    h.click_text("Manual");
    let play = h.texts.iter().find(|(t, _)| t.ends_with("Play")).unwrap().1.center();
    h.click(play);
    assert_eq!(h.other, [UiAction::SetPlay(PlayState::Playing)]);
    let top = h.at("Viewport").y;
    assert!(top < 70.0, "the top bar stays one row high, but panels start at {top}");
}
