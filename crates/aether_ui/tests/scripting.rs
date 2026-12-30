//! The script panel, and what the viewport does while the scene plays.

mod common;

use aether_core::glam::Vec3;
use aether_core::logic_graph::LogicKind;
use aether_core::*;
use aether_ui::*;
use common::{CTRL, Harness, cube};
use egui::{Event, Key, Modifiers, vec2};

fn code_of(h: &Harness) -> String {
    match &h.bus.scene().scripts().next().unwrap().1.source {
        ScriptSource::Code { code } => code.to_string(),
        ScriptSource::Graph { .. } => panic!("this is a graph"),
    }
}

fn scripted(source: ScriptSource) -> (Harness, EntityId) {
    let mut h = Harness::new();
    let id = h.spawn(cube().named("Hero"));
    let script = Some(ScriptId(h.bus.scene().next_asset_id()));
    for command in [
        EngineCommand::AddScript { id: script, name: "Hero".into(), source },
        EngineCommand::SetScript { id, script },
    ] {
        h.bus.dispatch(CommandSource::Editor, command).unwrap();
    }
    h.state.selection = Some(id);
    h.frames(2);
    h.click_text("Script");
    (h, id)
}

#[test]
fn a_script_is_made_edited_and_checked_in_the_panel() {
    let mut h = Harness::new();
    let id = h.spawn(cube().named("Hero"));
    h.state.selection = Some(id);
    h.frames(2);
    h.click_text("Script");
    h.click_text("New script");
    h.frames(2);
    assert!(h.bus.scene().script(id).is_some());
    let before = code_of(&h);
    assert!(before.contains("fn on_start()"));

    // Typing counts after a pause, as one step.
    let steps = h.bus.undo_depth();
    let text = h.texts.iter().find(|(t, _)| t.starts_with("// Variables here")).unwrap().1;
    h.click(text.left_top() + vec2(2.0, 5.0));
    h.key(Key::Home, CTRL);
    for c in ["x", " ", "+"] {
        h.frame(vec![Event::Text(c.into())], Modifiers::NONE);
    }
    assert_eq!(code_of(&h), before);
    h.frames(40);
    assert_eq!(code_of(&h), format!("x +{before}"));
    assert_eq!(h.bus.undo_depth(), steps + 1);
    h.frames(2);
    assert!(h.texts.iter().any(|(t, _)| t.starts_with("line ")), "the error shows: {:?}", h.texts);

    // Saving does not wait for the pause.
    h.frame(vec![Event::Text("y".into())], Modifiers::NONE);
    h.key(Key::S, CTRL);
    assert_eq!(code_of(&h), format!("x +y{before}"));
    assert!(h.other.contains(&UiAction::Save));

    // A change from outside shows up.
    let script = h.bus.scene().script(id).unwrap();
    let source = ScriptSource::code("let from_outside = 1;");
    let command = EngineCommand::SetScriptSource { id: script, source };
    h.bus.dispatch(CommandSource::Agent, command).unwrap();
    h.frames(2);
    assert!(h.find("let from_outside = 1;").is_some());
}

#[test]
fn logic_graphs_are_built_on_the_canvas() {
    let mut h = Harness::new();
    let id = h.spawn(cube().named("Hero"));
    h.state.selection = Some(id);
    h.frames(2);
    h.click_text("Script");
    h.click_text("New logic graph");
    h.frames(3);
    let graph = |h: &Harness| match &h.bus.scene().scripts().next().unwrap().1.source {
        ScriptSource::Graph { graph } => graph.clone(),
        ScriptSource::Code { .. } => panic!("this is text"),
    };
    assert_eq!((graph(&h).nodes().count(), graph(&h).links().count()), (2, 1));
    h.click_text("Add node");
    h.frames(2);
    h.frame(vec![Event::Text("branch".into())], Modifiers::NONE);
    h.frames(1);
    h.key(Key::Enter, Modifiers::NONE);
    h.frames(2);
    let kinds: Vec<_> = graph(&h).nodes().map(|(_, n)| n.kind.clone()).collect();
    assert_eq!(kinds.last(), Some(&LogicKind::Branch), "{kinds:?}");
    assert!(h.scripts.status(h.bus.scene().script(id).unwrap()).unwrap().compile_error.is_none());

    // The code that it stands for, which can take its place.
    h.click_text("Code");
    h.frames(2);
    assert!(h.texts.iter().any(|(t, _)| t.contains("log.info(\"Hello\")")), "{:?}", h.texts);
    h.click_text("Turn into a script");
    h.frames(2);
    assert!(code_of(&h).starts_with("fn on_start() {"));
}

#[test]
fn keys_go_to_the_game_until_escape() {
    let (mut h, id) = scripted(ScriptSource::code("fn on_start() {}"));
    h.bus.begin_play();
    h.play = PlayState::Playing;
    h.frames(3);
    assert!(h.state.game_keys);
    // Otherwise these would delete the object and move the focus on.
    h.key(Key::Delete, Modifiers::NONE);
    h.key(Key::ArrowRight, Modifiers::NONE);
    h.key(Key::Tab, Modifiers::NONE);
    assert!(h.state.game_keys && h.bus.scene().contains(id));
    h.key(Key::Escape, Modifiers::NONE);
    h.frames(2);
    assert!(!h.state.game_keys);
    let empty = h.project(Vec3::new(0.0, 0.0, 4.0));
    h.click(empty);
    assert!(h.state.game_keys, "a click gives them back");
    h.play = PlayState::Stopped;
    h.bus.end_play().unwrap();
    h.frames(2);
    assert!(!h.state.game_keys);
    h.state.selection = Some(id);
    h.key(Key::Delete, Modifiers::NONE);
    assert!(!h.bus.scene().contains(id));
}

#[test]
fn step_and_the_scene_camera() {
    let mut h = Harness::new();
    h.click_text("\u{a0}\u{a0}\u{a0}\u{a0}Step");
    assert!(h.other.contains(&UiAction::Step(1)));
    let mut camera = EntityDesc::empty("Camera");
    camera.camera = Some(Camera::default());
    let place = Transform::from_translation(Vec3::new(1.0, 2.0, 3.0));
    let id = h.spawn(camera.at(place));
    assert_ne!(h.state.view(h.bus.scene()).eye, place.translation);
    h.state.game_camera = true;
    assert_eq!(h.state.view(h.bus.scene()).eye, place.translation);
    h.bus.dispatch(CommandSource::Editor, EngineCommand::Delete { id }).unwrap();
    assert_ne!(h.state.view(h.bus.scene()).eye, place.translation);
}

#[test]
fn helper_lines_are_drawn() {
    let mut h = Harness::new();
    h.spawn(cube().at(Transform::from_translation(Vec3::Y)).with_body(Body::default()));
    let mut sound = EntityDesc::empty("Sound");
    sound.audio_source = Some(AudioSource::default());
    h.spawn(sound);
    h.physics.sync(&h.bus);
    let mut lines = 0;
    h.physics.for_each_shape(|shape| shape.outline(|_, _| lines += 1));
    assert_eq!(lines, 12, "a box has twelve edges");
    h.state.debug =
        DebugLines { colliders: true, contacts: true, rays: true, sounds: true, bones: true };
    h.frames(2);
}
