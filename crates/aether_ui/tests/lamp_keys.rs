//! Keys of lights and cameras, set in the inspector, the viewport and the timeline.

mod common;

use aether_core::asset::rig::Property;
use aether_core::glam::Vec3;
use aether_core::*;
use aether_ui::*;
use common::Harness;
use egui::{PointerButton, Pos2, vec2};

/// Shows the chosen moment, as the application does, and draws two frames.
fn show(h: &mut Harness) {
    h.frames(1);
    match h.state.posing(h.bus.scene()) {
        Some(Posing { entity, clip, seconds, bones, shapes }) => {
            h.animations.preview_pose(&mut h.bus, entity, clip, seconds, &bones, &shapes)
        }
        None => h.animations.show_rest(&mut h.bus),
    }
    .unwrap();
    h.frames(2);
}

fn lamp(kind: EntityDesc) -> (Harness, EntityId) {
    let mut h = Harness::new();
    let id = h.spawn(kind.at(Transform::from_translation(Vec3::new(0.0, 1.0, 0.0))));
    h.state.selection = Some(id);
    h.frames(3);
    (h, id)
}

fn keys(h: &Harness, id: EntityId, property: Property) -> Vec<(f32, Vec<f32>)> {
    let (_, on) = mover_of(h.bus.scene(), id).unwrap();
    let clip = &h.bus.scene().rig(on.rig).unwrap().rig.clips[0];
    let Some(c) = clip.channels().iter().find(|c| c.property == property) else { return vec![] };
    let values = c.values.chunks(property.width()).map(<[f32]>::to_vec);
    c.times.iter().copied().zip(values).collect()
}

/// The diamond left of a setting's name.
fn diamond(h: &Harness, name: &str) -> Pos2 {
    let (_, rect) = h.texts.iter().find(|(t, _)| t == name).unwrap();
    rect.left_center() - vec2(12.0, 0.0)
}

/// A place along the timeline, which ends at two seconds.
fn moment(h: &Harness, seconds: f32, y: f32) -> Pos2 {
    let start = h.at("Play");
    let marks = h.texts.iter().filter(|(_, r)| (r.center().y - start.y).abs() < 40.0);
    let marks: Vec<_> = marks.filter(|(_, r)| r.left() > start.x).collect();
    let x = |text| marks.iter().find(|(t, _)| t == text).expect(text).1.center().x;
    Pos2::new(x("0") + (x("2") - x("0")) * seconds / 2.0, start.y + y)
}

#[test]
fn a_light_gets_keys_for_its_settings() {
    let (mut h, id) = lamp(EntityDesc::light("Lamp", Light::POINT));
    let (still, depth) = (h.bus.document(), h.bus.undo_depth());
    h.click_text("Add keys");
    assert_eq!(h.bus.undo_depth(), depth + 1);
    show(&mut h);
    let before = h.bus.scene().light(id).unwrap();

    h.click(diamond(&h, "Intensity"));
    show(&mut h);
    assert_eq!(keys(&h, id, Property::LightIntensity), [(0.0, vec![before.intensity])]);
    // At another moment, the slider sets a key and leaves the light itself alone.
    h.click(moment(&h, 1.0, -14.0));
    show(&mut h);
    let slider = h.at("Intensity") + vec2(130.0, 0.0);
    let depth = h.bus.undo_depth();
    h.drag(slider, slider + vec2(40.0, 0.0), PointerButton::Primary);
    show(&mut h);
    let all = keys(&h, id, Property::LightIntensity);
    assert_eq!((all.len(), all[1].0), (2, 1.0), "{all:?}");
    assert!(all[1].1[0] > before.intensity + 1.0, "{all:?}");
    assert_eq!(h.bus.undo_depth(), depth + 1, "a drag is one step");
    assert_eq!(h.bus.scene().light(id), Some(before));
    assert_eq!(h.bus.scene().shown_light(id).unwrap().intensity, all[1].1[0]);

    // A setting without keys changes for all of the time.
    let range = h.at("Range (m)") + vec2(130.0, 0.0);
    h.click(range);
    show(&mut h);
    let light = h.bus.scene().light(id).unwrap();
    assert_ne!(light.kind, before.kind);
    assert_eq!(light.intensity, before.intensity);
    assert!(keys(&h, id, Property::LightRange).is_empty());

    // Keys move along the timeline, and the diamond takes them away.
    let (from, to) = (moment(&h, 1.0, 14.0), moment(&h, 1.5, 14.0));
    h.drag(from, to, PointerButton::Primary);
    show(&mut h);
    let times: Vec<f32> = keys(&h, id, Property::LightIntensity).iter().map(|k| k.0).collect();
    assert!((times[1] - 1.5).abs() < 0.04, "{times:?}");
    h.click(diamond(&h, "Intensity"));
    show(&mut h);
    assert_eq!(keys(&h, id, Property::LightIntensity).len(), 1);

    while h.bus.undo_depth() > 1 {
        h.bus.dispatch(CommandSource::Editor, EngineCommand::Undo).unwrap();
    }
    assert_eq!(h.bus.document(), still);
}

#[test]
fn a_moved_light_gets_a_key_for_its_place() {
    let (mut h, id) = lamp(EntityDesc::light("Lamp", Light::POINT));
    h.click_text("Add keys");
    show(&mut h);
    let (_, rect) = h.texts.iter().find(|(t, _)| t == "Place at 0.00 s").unwrap().clone();
    h.click(rect.left_center() - vec2(14.0, 0.0));
    show(&mut h);
    assert_eq!(keys(&h, id, Property::Translation), [(0.0, vec![0.0, 1.0, 0.0])]);
    h.click(moment(&h, 2.0, -14.0));
    show(&mut h);
    let depth = h.bus.undo_depth();
    // By its upward arrow.
    let (base, tip) = (h.project(Vec3::Y), h.project(Vec3::Y * 1.5));
    let along = (tip - base).normalized();
    h.drag(base + along * 60.0, base + along * 120.0, PointerButton::Primary);
    show(&mut h);
    let all = keys(&h, id, Property::Translation);
    assert_eq!((all.len(), all[1].0), (2, 2.0), "{all:?}");
    assert!(all[1].1[1] > 1.2 && all[1].1[0].abs() < 1e-3, "{all:?}");
    assert_eq!(h.bus.undo_depth(), depth + 1);
    assert_eq!(h.bus.scene().transform(id), Some(Transform::IDENTITY), "its own stays");
    let world = h.bus.scene().world_transform(id).unwrap().translation.y;
    assert!((world - all[1].1[1]).abs() < 1e-4);

    // It plays, and ends where the timeline does.
    h.click_text("Play");
    h.state.advance_preview(h.bus.scene(), 1.0);
    assert_eq!(h.state.posing(h.bus.scene()).unwrap().seconds, 1.0);
    show(&mut h);
    h.click_text("Pause");
    show(&mut h);
    h.click_text("Done with keys");
    show(&mut h);
    assert!(h.state.posing(h.bus.scene()).is_none());
    assert!((h.bus.scene().world_transform(id).unwrap().translation.y - 1.0).abs() < 1e-4);
}

#[test]
fn a_camera_gets_keys_too() {
    let eye = EntityDesc { camera: Some(Camera::default()), ..EntityDesc::empty("Eye") };
    let (mut h, id) = lamp(eye);
    h.click_text("Add keys");
    show(&mut h);
    h.click(diamond(&h, "View (\u{b0})"));
    show(&mut h);
    let angle = h.bus.scene().camera(id).unwrap().fov_y_degrees;
    assert_eq!(keys(&h, id, Property::CameraAngle), [(0.0, vec![angle])]);
    h.click_text("Remove keys here");
    show(&mut h);
    assert!(keys(&h, id, Property::CameraAngle).is_empty());
}
