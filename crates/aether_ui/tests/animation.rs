//! Animators in the inspector, and the preview of clips.

mod common;
#[path = "../../aether_animation/tests/common/mod.rs"]
mod model;

use aether_ui::*;
use common::Harness;

fn harness() -> (Harness, aether_core::EntityId) {
    let mut h = Harness::new();
    let root = model::import(&mut h.bus, &model::arm());
    h.state.selection = Some(root);
    h.frames(3);
    (h, root)
}

#[test]
fn a_clip_is_chosen_and_previewed() {
    let (mut h, root) = harness();
    let depth = h.bus.undo_depth();
    h.click_text("Bend");
    h.click_text("Hop");
    assert_eq!(h.bus.scene().animator(root).unwrap().clip, Some(2));
    assert_eq!(h.bus.undo_depth(), depth + 1);

    let before = h.bus.document();
    h.click_text("Preview clip");
    let preview = h.state.preview.unwrap();
    assert_eq!((preview.entity, preview.running), (root, true));
    h.state.advance_preview(h.bus.scene(), 0.75);
    assert_eq!(h.state.preview.unwrap().seconds, 0.75);
    h.state.advance_preview(h.bus.scene(), 0.5);
    assert_eq!(h.state.preview.unwrap().seconds, 0.25);
    h.frames(2);
    h.click_text("Pause clip");
    h.state.advance_preview(h.bus.scene(), 0.5);
    assert_eq!(h.state.preview.unwrap().seconds, 0.25);
    h.click_text("End preview");
    assert_eq!(h.state.preview, None);
    assert_eq!(h.bus.document(), before);
}

#[test]
fn a_preview_runs_on_until_it_is_paused() {
    let (mut h, _) = harness();
    h.click_text("Preview clip");
    let mut passed = h.state.preview.unwrap().seconds;
    // Moments between hundredths of a second, as real frames have them.
    for _ in 0..100 {
        h.state.advance_preview(h.bus.scene(), 1.0 / 60.0);
        h.frame(vec![], Default::default());
        let preview = h.state.preview.unwrap();
        assert!(preview.running, "paused by itself at {}", preview.seconds);
        passed = (passed + 1.0 / 60.0) % 1.0;
        assert!((preview.seconds - passed).abs() < 1e-3, "{} and {passed}", preview.seconds);
    }
    h.click_text("Pause clip");
    assert!(!h.state.preview.unwrap().running);
}

#[test]
fn previews_end_when_they_have_nothing_to_show() {
    let (mut h, root) = harness();
    let preview = Some(ClipPreview { entity: root, seconds: 0.0, running: true });
    h.state.preview = preview;
    h.state.mode = EditorMode::Studio;
    h.state.advance_preview(h.bus.scene(), 0.1);
    assert_eq!(h.state.preview, None);

    h.state.mode = EditorMode::Manual;
    h.state.preview = preview;
    h.frames(2);
    h.click_text("Remove animator");
    h.state.advance_preview(h.bus.scene(), 0.1);
    assert_eq!(h.state.preview, None);
    // The rig is still there to be used again.
    h.click_text("+ Add component");
    assert!(h.texts.iter().any(|(t, _)| t.starts_with("Animator")), "{:?}", h.texts);
}

#[test]
fn skins_and_bones_are_shown() {
    let (mut h, _) = harness();
    h.state.selection = Some(model::named(&h.bus, "Body"));
    h.state.debug.bones = true;
    h.frames(3);
    assert!(h.find("Follows 2 bones").is_some(), "{:?}", h.texts);
    h.click_text("Remove skin");
    assert!(h.find("Follows 2 bones").is_none());
}

#[test]
fn shapes_have_sliders() {
    let mut h = Harness::new();
    let root = model::import(&mut h.bus, &model::face());
    h.state.selection = Some(root);
    h.frames(3);
    let at = h.at("Up") + egui::vec2(110.0, 0.0);
    h.click(at);
    let morphs = h.bus.scene().morphs(root).unwrap();
    assert!(morphs.0["Up"] > 0.0 && morphs.0["Up"] != 0.25, "{morphs:?}");
    h.click_text("Reset shapes");
    assert_eq!(h.bus.scene().morphs(root), None);
}

#[test]
fn blend_trees_are_built_and_previewed() {
    let (mut h, root) = harness();
    h.click_text("+ Add component");
    h.click_text("Blend tree");
    let tree = h.bus.scene().blend_tree(root).unwrap();
    assert_eq!(tree.parameters[0].name, "blend");
    let count = |h: &Harness| match h.bus.scene().blend_tree(root).unwrap().root {
        aether_core::BlendNode::Line { points, .. } => points.len(),
        _ => 0,
    };
    assert_eq!(count(&h), 3);
    // Without a clip the animator plays the tree.
    let mut animator = h.bus.scene().animator(root).unwrap();
    animator.clip = None;
    let command = aether_core::EngineCommand::SetAnimator { id: root, animator: Some(animator) };
    h.bus.dispatch(aether_core::CommandSource::Editor, command).unwrap();
    h.frames(3);
    assert!(h.find("None (blend tree)").is_some(), "{:?}", h.texts);
    h.click_text("Preview clip");
    h.state.advance_preview(h.bus.scene(), 0.5);
    assert_eq!(h.state.preview.unwrap().seconds, 0.5);
    h.state.advance_preview(h.bus.scene(), 0.75);
    assert_eq!(h.state.preview.unwrap().seconds, 0.25);
    h.click_text("End preview");
    h.click_text("Add parameter");
    assert_eq!(h.bus.scene().blend_tree(root).unwrap().parameters.len(), 2);
    h.click_text("Remove point");
    assert_eq!(count(&h), 2);
}

#[test]
fn bones_are_pulled_and_hold_things() {
    let (mut h, root) = harness();
    let rig = h.bus.scene().animator(root).unwrap().rig;
    let thing = |parent| aether_core::EngineCommand::Spawn {
        id: None,
        parent,
        index: None,
        entity: aether_core::EntityDesc::empty("Thing"),
    };
    let spawn = |h: &mut Harness, parent| {
        let report = h.bus.dispatch(aether_core::CommandSource::Editor, thing(parent)).unwrap();
        h.state.selection = Some(report.created[0]);
        h.frames(3);
        report.created[0]
    };
    let held = spawn(&mut h, Some(root));
    h.click_text("+ Add component");
    let menu = |h: &Harness, text: &str| {
        let found = h.texts.iter().find(|(t, _)| t.starts_with(text));
        found.unwrap_or_else(|| panic!("no {text}: {:?}", h.texts)).1.center()
    };
    h.click(menu(&h, "Hang on a bone"));
    // The outliner shows the entity with this name, further to the left.
    let swords = h.texts.iter().filter(|(t, _)| t == "Sword").map(|(_, r)| r.center());
    let sword = swords.max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    h.click(sword);
    let attachment = h.bus.scene().attachment(held).unwrap();
    assert_eq!(attachment, aether_core::Attachment { rig, bone: 3 });
    h.frames(2);
    h.click_text("Take off the bone");
    assert_eq!(h.bus.scene().attachment(held), None);

    let goal = spawn(&mut h, None);
    let ik = Some(aether_core::Ik::new(root, 3));
    let command = aether_core::EngineCommand::SetIk { id: goal, ik };
    h.bus.dispatch(aether_core::CommandSource::Editor, command).unwrap();
    h.frames(3);
    h.click_text("Stop pulling");
    assert_eq!(h.bus.scene().ik(goal), None);
}
