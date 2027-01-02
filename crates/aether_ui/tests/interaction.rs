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

#[test]
fn the_renderer_panel_shows_costs_and_changes_settings() {
    use aether_render::{MemoryUse, PassTime};
    let mut h = Harness::new();
    h.bus.set_render_support(RenderSupport {
        automatic: RenderTier::Tier1,
        best: RenderTier::Tier2,
        missing: "".into(),
    });
    h.pass_times = Some(vec![
        PassTime { name: "Shadows", milliseconds: 1.5 },
        PassTime { name: "Resolve", milliseconds: 0.75 },
    ]);
    h.stats.meshlets_culled = 12_345;
    h.memory[0] = MemoryUse { name: "Viewport images", bytes: 300 << 20 };
    h.click(h.at("Renderer"));
    h.frames(3);
    for text in ["Shadows", "1.50 ms", "2.25 ms", "12 345", "300 of 2048 MiB", "Tier 1"] {
        assert!(h.texts.iter().any(|(t, _)| t == text), "{text} is shown");
    }
    let undo = h.bus.undo_depth();
    h.click(h.at("Temporal"));
    assert!(!h.bus.render_settings().taa);
    h.click(h.at("Tier 1"));
    h.frames(2);
    h.click(h.at("Tier 2"));
    assert_eq!(h.bus.render_tier(), RenderTier::Tier2);
    assert_eq!(h.bus.undo_depth(), undo, "settings are not undo steps");
}

#[test]
fn physics_components_can_be_added_and_shown() {
    let mut h = Harness::new();
    // Without a mesh, everything fits on the screen.
    let id = h.spawn(EntityDesc::empty("Thing"));
    h.state.selection = Some(id);
    h.frames(2);
    h.click_text("+ Add component");
    h.click_text("Rigid body");
    assert_eq!(h.bus.scene().body(id), Some(Body::default()));
    h.frames(2);
    h.at("Collider");
    h.at("From its size");
    // The other components have their sections, too. Each combination draws without trouble.
    let kinds = [
        JointKind::Fixed,
        JointKind::Revolute { axis: Vec3::Z, limits: Some([-10.0, 10.0]) },
        JointKind::Distance { length: Some(1.0), rope: true },
    ];
    for kind in kinds {
        let joint = Some(Joint::new(kind));
        h.bus.dispatch(CommandSource::Editor, EngineCommand::SetJoint { id, joint }).unwrap();
        h.frames(2);
        h.at("Tied to");
    }
    let undo = h.bus.undo_depth();
    let soft_body = Some(SoftBody::default());
    let character = Some(Character::default());
    for command in [
        EngineCommand::SetJoint { id, joint: None },
        EngineCommand::SetBody { id, body: None },
        EngineCommand::SetSoftBody { id, soft_body },
        EngineCommand::SetCharacter { id, character },
    ] {
        h.bus.dispatch(CommandSource::Editor, command).unwrap();
        h.frames(2);
    }
    h.at("Soft body");
    h.at("Character");
    // Showing them changes nothing.
    assert_eq!(h.bus.undo_depth(), undo + 4);
}

#[test]
fn sounds_can_be_added_edited_and_heard() {
    let mut h = Harness::new();
    h.click_text("+ Add");
    h.click_text("Sound");
    h.frames(2);
    let id = h.bus.scene().records().last().unwrap().id;
    h.state.selection = Some(id);
    h.frames(2);
    h.click_text("Edit as own patch");
    h.frames(2);
    h.at("Resonance");
    let source = h.bus.scene().audio_source(id).unwrap();
    assert_eq!(source.sound, Sound::Patch { patch: SynthPreset::Impact.patch() });
    h.click_text("Listen");
    assert!(matches!(h.other.last(), Some(UiAction::PreviewSound(s)) if *s == source));
}

#[test]
fn projects_are_exported_from_a_window() {
    let mut h = Harness::new();
    h.export = Some(ExportView::default());
    h.click(h.at("File"));
    h.click(h.at("Export project\u{2026}"));
    assert!(h.state.show_export);
    assert!(h.other.iter().any(|a| matches!(a, UiAction::CheckExportTools)));
    h.find("Looking for the build tools").unwrap();

    let target = |id, name, missing: &[(&str, &str)]| ExportTarget {
        id,
        name,
        result: "a file",
        missing: missing.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        obstacle: None,
        has_player: id == "web-wasm",
    };
    let install = "rustup target add x";
    h.export.as_mut().unwrap().targets =
        vec![target("linux-x64", "Linux", &[("Rust", install)]), target("web-wasm", "Web", &[])];
    h.frames(3);
    h.click(h.at("Linux"));
    h.find(install).unwrap();
    h.find("Optimise for players").unwrap();
    h.other.clear();
    h.click(h.at("Export"));
    assert!(h.other.is_empty(), "without its tools, a platform cannot be exported to");
    h.click(h.at("Web"));
    assert!(h.find(install).is_none());
    assert!(h.find("Optimise for players").is_none(), "the player is ready-made");
    h.click(h.at("Export"));
    let [UiAction::Export(form)] = h.other.as_slice() else { panic!("{:?}", h.other) };
    assert_eq!((form.target, form.title.as_str(), form.release), ("web-wasm", "Untitled", true));

    // While it is built, the window can be closed and found again.
    let view = h.export.as_mut().unwrap();
    view.state = ExportState::Running { target: "Web", seconds: 65.0 };
    view.say("Compiling".to_owned());
    h.frames(3);
    h.find("Exporting for Web, 1:05").unwrap();
    h.find("Compiling").unwrap();
    h.click(h.at("Close"));
    assert!(!h.state.show_export);
    h.click(h.at("Exporting for Web\u{2026}"));
    h.click(h.at("Cancel export"));
    assert!(matches!(h.other.last(), Some(UiAction::CancelExport)));

    // Where games cannot be exported, the window says so.
    h.export = None;
    h.frames(3);
    assert!(h.find("Export").is_none());
    h.click(h.at("Close"));
    assert!(!h.state.show_export);
}

#[test]
fn games_are_tested_from_the_lab() {
    let mut h = Harness::new();
    h.click(h.at("Device & VM Lab"));
    h.find("Tests on virtual devices need the desktop editor.").unwrap();
    h.lab = Some(LabView::default());
    h.frames(3);
    assert!(h.other.iter().any(|a| matches!(a, UiAction::CheckLab)));

    let profile = |id, name, problem: Option<&str>| LabProfile {
        id,
        name,
        problem: problem.map(str::to_owned),
        min_fps: 30.0,
        max_ram_mb: 512.0,
        history: vec![16.0, 17.0],
        ..LabProfile::default()
    };
    let view = h.lab.as_mut().unwrap();
    view.profiles = vec![
        profile("web", "Browser", None),
        profile("phone", "Phone", Some("Install the emulator")),
        profile("pc", "Old PC", None),
    ];
    h.frames(3);
    h.other.clear();
    h.click(h.at("Build & Test"));
    assert!(h.other.is_empty(), "no device is chosen");
    // Devices are tested in the order of the list. One that is not usable cannot be chosen.
    for name in ["Old PC", "Phone", "Browser"] {
        h.click(h.at(name));
    }
    h.click(h.at("Build & Test"));
    let [UiAction::RunLab { profiles, seconds }] = h.other.as_slice() else {
        panic!("{:?}", h.other)
    };
    assert_eq!((profiles.as_slice(), *seconds), (["web", "pc"].as_slice(), 20));

    let summary = aether_game::telemetry::Summary {
        avg_fps: 58.25,
        frame_ms_p99: 21.0,
        ram_mb_peak: 300.0,
        ..Default::default()
    };
    let view = h.lab.as_mut().unwrap();
    view.is_running = true;
    view.log.push_back("Booting".to_owned());
    view.runs = vec![
        LabRun {
            profile: "web",
            phase: LabPhase::Slower,
            summary: Some(summary),
            notes: vec!["Slower by 12%".to_owned()],
            ..LabRun::default()
        },
        LabRun {
            profile: "pc",
            phase: LabPhase::Failed,
            failures: vec!["Too slow".to_owned()],
            ..LabRun::default()
        },
    ];
    h.frames(3);
    for text in ["SLOWER", "FAIL", "Frames: 58.2 FPS", "300 of 512 MiB", "Slower by 12%"] {
        assert!(h.find(text).is_some(), "{text} in {:?}", h.texts);
    }
    h.click(h.at("Cancel test"));
    assert!(matches!(h.other.last(), Some(UiAction::CancelExport)));
}

#[test]
fn devices_set_themselves_up_once_the_user_agrees() {
    let mut h = Harness::new();
    let profile = |id, name, setup| LabProfile { id, name, setup, ..LabProfile::default() };
    let shared = ("Browser".to_owned(), 400_000_000);
    let web = LabSetup { downloads: vec![shared.clone()], ..LabSetup::default() };
    let phone = LabSetup {
        downloads: vec![("System".to_owned(), 2_000_000_000)],
        licence: true,
        permission: true,
    };
    h.lab = Some(LabView {
        profiles: vec![
            profile("web", "Desktop", Some(web.clone())),
            profile("slow", "Slow", Some(web)),
            profile("phone", "Phone", Some(phone)),
        ],
        installed: 1_500_000_000,
        ..LabView::default()
    });
    h.click(h.at("Device & VM Lab"));
    h.frames(3);
    h.click(h.at("Desktop"));
    h.click(h.at("Slow"));
    h.other.clear();
    // What devices share is only downloaded once.
    h.click(h.at("Set up & Test (400 MB)"));
    assert!(matches!(h.other.as_slice(), [UiAction::RunLab { .. }]), "{:?}", h.other);

    h.click(h.at("Phone"));
    h.other.clear();
    h.click(h.at("Set up & Test (2.4 GB)"));
    assert!(matches!(h.other.as_slice(), [UiAction::LoadLicence]), "{:?}", h.other);
    h.click(h.at("Accept"));
    assert_eq!(h.other.len(), 1, "the terms cannot be accepted unread");
    h.lab.as_mut().unwrap().licence = Some(Ok("Terms of Google".to_owned()));
    h.frames(3);
    h.find("Terms of Google").unwrap();
    h.click(h.at("Not now"));
    assert_eq!(h.other.len(), 1);
    h.click(h.at("Set up & Test (2.4 GB)"));
    h.other.clear();
    h.click(h.at("Accept"));
    let [UiAction::AcceptLicence, UiAction::RunLab { profiles, .. }] = h.other.as_slice() else {
        panic!("{:?}", h.other)
    };
    assert_eq!(profiles.as_slice(), ["web", "slow", "phone"]);

    let view = h.lab.as_mut().unwrap();
    view.is_running = true;
    view.runs = vec![LabRun { profile: "phone", phase: LabPhase::SettingUp, ..LabRun::default() }];
    view.progress = Some((500_000_000, 2_000_000_000));
    h.frames(3);
    h.find("setting up").unwrap();
    h.find("500 MB of 2.0 GB").unwrap();

    let view = h.lab.as_mut().unwrap();
    view.is_running = false;
    // So that the button below the list is in view.
    view.profiles.truncate(1);
    h.frames(3);
    h.other.clear();
    h.click(h.at("Remove tools (1.5 GB)"));
    assert!(h.other.is_empty());
    h.click(h.at("Remove"));
    assert!(matches!(h.other.as_slice(), [UiAction::RemoveTools]), "{:?}", h.other);
}

#[test]
fn the_lab_goes_on_after_a_restart() {
    let mut h = Harness::new();
    h.lab = Some(LabView {
        profiles: vec![LabProfile { id: "phone", name: "Phone", ..LabProfile::default() }],
        go_on: vec!["phone"],
        ..LabView::default()
    });
    h.click(h.at("Device & VM Lab"));
    h.frames(3);
    h.find("The computer has restarted. You can go on.").unwrap();
    h.other.clear();
    h.click(h.at("Build & Test"));
    assert!(matches!(h.other.as_slice(), [UiAction::RunLab { .. }]), "{:?}", h.other);
}

#[test]
fn exports_for_other_programs_show_how_far_they_are() {
    let mut h = Harness::new();
    let export = ModelExport { name: "Cloth", share: 0.0, stopping: false, waiting: 0 };
    h.model_export = Some(export);
    h.frames(2);
    h.find("Exporting Cloth\u{2026}").unwrap();
    assert!(h.find("Cancel").is_none(), "most are over at once");
    h.model_export = Some(ModelExport { share: 0.42, waiting: 2, ..export });
    h.frames(2);
    h.find("Exporting Cloth\u{2026} (2 more)").unwrap();
    h.find("42%").unwrap();
    h.click(h.at("Cancel"));
    assert!(matches!(h.other.last(), Some(UiAction::CancelModelExport)), "{:?}", h.other);
    h.model_export = Some(ModelExport { share: 0.42, stopping: true, ..export });
    h.frames(2);
    h.find("Cancelling export of Cloth\u{2026}").unwrap();
    assert!(h.find("Cancel").is_none());
}
