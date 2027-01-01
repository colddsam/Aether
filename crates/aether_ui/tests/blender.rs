//! The window for links with Blender and other programs.

mod common;

use aether_core::*;
use aether_interchange::link::{Conflict, Report, Side};
use aether_ui::*;
use common::{Harness, cube};

fn conflict(id: &str, name: &str, field: &str) -> Conflict {
    Conflict { id: id.into(), name: name.into(), field: field.into(), driven: false }
}

#[test]
fn the_link_is_turned_on_by_hand() {
    let mut h = Harness::new();
    h.blender.available = true;
    h.click_text("File");
    h.frames(2);
    h.click_text("Blender link\u{2026}");
    h.frames(3);
    h.click_text("Let Blender connect");
    assert!(matches!(h.other[..], [UiAction::SetBlenderLink(true)]), "{:?}", h.other);
    h.blender.port = Some(7879);
    h.frames(1);
    assert!(h.find("Waiting for Blender on 127.0.0.1, port 7879").is_some());
    h.blender.listener = Some("Blender 5.3.1".into());
    h.frames(1);
    assert!(h.find("Blender 5.3.1 follows changes").is_some());
}

#[test]
fn conflicts_are_decided_one_by_one_or_together() {
    let mut h = Harness::new();
    h.state.show_blender = true;
    h.blender.last = Some(Report { changed: 3, ..Report::default() });
    h.blender.conflicts = vec![
        conflict("cup", "Cup", "transform"),
        conflict("cup", "Cup", "mesh"),
        conflict("arm/rig", "Arm", "clip:Walk"),
    ];
    h.frames(3);
    assert!(h.find("Last update: 0 added, 3 changed, 0 removed").is_some());
    assert!(h.find("Cup: position, rotation or scale, mesh").is_some());
    assert!(h.find("Arm: animation Walk").is_some());
    h.click_text("Use Blender's");
    let [UiAction::ResolveLink { id: Some(id), side: Side::Other }] = &h.other[..] else {
        panic!("{:?}", h.other)
    };
    assert_eq!(id, "cup");
}

#[test]
fn movement_from_blender_is_taken_over_and_given_back() {
    let mut h = Harness::new();
    let id = h.spawn(EntityDesc::light("Spot", Light::POINT));
    let other = || Agreed { ours: "other".into(), theirs: "other".into() };
    let item = LinkedItem {
        entity: Some(id),
        driven: Some(Driven { by: vec!["Track To (Cart)".into()], ..Driven::default() }),
        agreed: [("driven".to_owned(), other())].into(),
        ..LinkedItem::new(LinkedKind::Object)
    };
    let link =
        Link { file: "f".into(), items: [("spot".to_owned(), item)].into(), ..Link::default() };
    let command = EngineCommand::AddLink { id: None, name: "Kitchen".into(), link: link.into() };
    h.bus.dispatch(CommandSource::Editor, command).unwrap();
    h.state.selection = Some(id);
    h.frames(3);
    assert!(h.find("Moved in Blender by Track To (Cart)").is_some(), "{:?}", h.texts);
    // Its place is locked: no keys, no numbers, and no arrows.
    assert!(h.find("Add keys").is_none());
    let before = h.bus.document();
    h.click_text("Reset transform");
    let at = h.project(aether_core::glam::Vec3::ZERO);
    h.drag(at - egui::vec2(0.0, 60.0), at - egui::vec2(0.0, 120.0), egui::PointerButton::Primary);
    h.state.selection = Some(id);
    h.frames(2);
    assert_eq!(h.bus.document(), before);

    h.click_text("Take over");
    h.frames(2);
    assert!(h.find("Aether moves it. Muted in Blender: Track To (Cart)").is_some());
    assert!(h.find("Blender mutes this at the next exchange.").is_some());
    assert!(h.find("Add keys").is_some());
    h.click_text("Give back to Blender");
    assert_eq!(h.bus.document(), before);

    h.state.show_blender = true;
    h.blender.conflicts = vec![Conflict { driven: true, ..conflict("spot", "Spot", "transform") }];
    h.frames(3);
    assert!(h.texts.iter().any(|(t, _)| t.contains("mutes that there")), "{:?}", h.texts);
}

#[test]
fn linked_files_show_their_state_and_settings() {
    let mut h = Harness::new();
    let id = h.spawn(cube().named("Cup"));
    let item = LinkedItem { entity: Some(id), ..LinkedItem::new(LinkedKind::Object) };
    let source = LinkSource { path: "cup.blend".into(), ..LinkSource::default() };
    let link = Link {
        file: "f".into(),
        source: Some(source),
        items: [("cup".to_owned(), item)].into(),
        ..Link::default()
    };
    let number = LinkId(7);
    let command =
        EngineCommand::AddLink { id: Some(number), name: "Kitchen".into(), link: link.into() };
    h.bus.dispatch(CommandSource::Editor, command).unwrap();
    h.blender.files = vec![LinkedFile {
        link: number,
        name: "Kitchen".into(),
        path: "cup.blend".into(),
        state: "changed",
        is_changed: true,
        is_blend: true,
    }];
    h.blender.found_program = Some("/opt/blender".into());
    h.state.selection = Some(id);
    h.state.show_blender = true;
    h.frames(3);
    assert!(h.find("Object in Kitchen").is_some(), "the inspector says where it comes from");

    // Nothing is read before the user has chosen the program.
    h.click_text("Reimport");
    assert!(h.other.is_empty());
    h.click_text("Use this program");
    let [UiAction::SetBlenderProgram(program)] = &h.other[..] else { panic!("{:?}", h.other) };
    assert_eq!(program, "/opt/blender");
    h.blender.program = Some("/opt/blender".into());
    h.other.clear();
    h.frames(2);
    h.click_text("Reimport");
    assert!(matches!(h.other[..], [UiAction::Reimport(LinkId(7))]), "{:?}", h.other);

    h.click_text("By itself");
    assert!(h.bus.scene().link(number).unwrap().link.source.as_ref().unwrap().automatic);
    h.click_text("Unlink");
    assert!(h.bus.scene().link(number).is_none());
    assert!(h.bus.scene().contains(id));
}
