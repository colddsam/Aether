//! Lights and cameras that hang on bones, and whose settings have keys.

use aether_animation::Animations;
use aether_core::asset::rig::{Bone, BonePose, Channel, Clip, Interpolation, Property, Rig};
use aether_core::glam::Vec3;
use aether_core::interchange::{add_file, export_glb, import_glb};
use aether_core::*;

const TICK: f32 = 1.0 / 64.0;

fn run(bus: &mut CommandBus, command: EngineCommand) -> CommandReport {
    bus.dispatch(CommandSource::Editor, command).unwrap()
}

fn key(property: Property, values: &[f32]) -> Channel {
    let (times, values) = (vec![0.0, 1.0], values.to_vec());
    Channel { bone: 0, property, interpolation: Interpolation::Linear, times, values }
}

/// A spot light and a camera on one bone. The first clip changes much, the second only the
/// brightness, and the third nothing but the place.
fn lamps() -> (CommandBus, [EntityId; 3]) {
    let mut bus = CommandBus::default();
    let glow = vec![
        key(Property::Translation, &[0.0, 0.0, 0.0, 4.0, 0.0, 0.0]),
        key(Property::LightColor, &[1.0, 1.0, 1.0, 1.0, 0.0, 0.5]),
        key(Property::LightIntensity, &[10.0, 30.0]),
        key(Property::LightRange, &[5.0, 9.0]),
        key(Property::LightAngle, &[20.0, 60.0]),
        key(Property::LightBlend, &[0.0, 1.0]),
        key(Property::CameraAngle, &[30.0, 50.0]),
        key(Property::CameraNear, &[0.1, 0.3]),
        key(Property::CameraFar, &[10.0, 20.0]),
    ];
    let clips = vec![
        Clip::new("Glow", glow),
        Clip::new("Dim", vec![key(Property::LightIntensity, &[2.0, 2.0])]),
        Clip::new("Move", vec![key(Property::Translation, &[0.0, 0.0, 0.0, 0.0, 1.0, 0.0])]),
    ];
    let bone = Bone { name: "Lamp".into(), parent: None, rest: BonePose::IDENTITY };
    let rig = Rig { bones: vec![bone], clips, ..Rig::default() };
    let add = EngineCommand::AddRig { id: None, name: "Lamp".into(), rig: rig.into() };
    let rig = run(&mut bus, add).rigs[0];
    let root = run(&mut bus, EngineCommand::spawn(EntityDesc::empty("Crane"))).created[0];
    let animator = Animator { clip: Some(0), looped: false, ..Animator::new(rig) };
    run(&mut bus, EngineCommand::SetAnimator { id: root, animator: Some(animator) });
    let kind = LightKind::Spot { range: 5.0, angle_degrees: 20.0, blend: 0.0 };
    let light = Light { kind, intensity: 50.0, ..Light::POINT };
    let camera = Camera { far: Some(100.0), ..Camera::default() };
    let mut ids = [root; 3];
    for (i, entity) in [
        EntityDesc::light("Spot", light),
        EntityDesc { camera: Some(camera), ..EntityDesc::empty("Eye") },
    ]
    .into_iter()
    .enumerate()
    {
        let spawn = EngineCommand::Spawn { id: None, parent: Some(root), index: None, entity };
        let id = run(&mut bus, spawn).created[0];
        let attachment = Some(Attachment { rig, bone: 0 });
        run(&mut bus, EngineCommand::SetAttachment { id, attachment });
        ids[i + 1] = id;
    }
    (bus, ids)
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-3, "{a} is not {b}");
}

/// Everything of the first clip halfway.
fn assert_half(bus: &CommandBus, [_, spot, eye]: [EntityId; 3]) {
    let light = bus.scene().shown_light(spot).unwrap();
    near(light.intensity, 20.0);
    assert!(light.color.abs_diff_eq(Vec3::new(1.0, 0.5, 0.75), 1e-3));
    let LightKind::Spot { range, angle_degrees, blend } = light.kind else { panic!("{light:?}") };
    near(range, 7.0);
    near(angle_degrees, 40.0);
    near(blend, 0.5);
    let camera = bus.scene().shown_camera(eye).unwrap();
    near(camera.fov_y_degrees, 40.0);
    near(camera.near, 0.2);
    near(camera.far.unwrap(), 15.0);
    near(bus.scene().world_transform(spot).unwrap().translation.x, 2.0);
    let mut seen = Vec::new();
    bus.scene().for_each_light(|id, light, _| seen.push((id, light.intensity)));
    assert_eq!(seen, [(spot, light.intensity)], "the renderer sees the same");
}

#[test]
fn clips_change_lights_and_cameras() {
    let (mut bus, ids) = lamps();
    let before = bus.document();
    let own = (bus.scene().light(ids[1]), bus.scene().camera(ids[2]));
    bus.begin_play();
    let mut animations = Animations::default();
    animations.start(&bus);
    let pass = |bus: &mut CommandBus, animations: &mut Animations, ticks: u32| {
        for _ in 0..ticks {
            animations.sync(bus);
            animations.begin_tick();
            animations.tick(TICK);
            animations.attach(bus);
        }
        animations.show(bus, 1.0).unwrap();
    };
    pass(&mut bus, &mut animations, 32);
    assert_half(&bus, ids);
    // The components stay what they are; only what is shown differs.
    assert_eq!((bus.scene().light(ids[1]), bus.scene().camera(ids[2])), own);

    // Halfway from one clip to the next, a value is between those of both. What only one of them
    // has goes back to that of the component.
    animations.play(ids[0], Some(1), false, Some(0.5));
    pass(&mut bus, &mut animations, 16);
    let light = bus.scene().shown_light(ids[1]).unwrap();
    let LightKind::Spot { range, .. } = light.kind else { panic!("{light:?}") };
    assert!(light.intensity > 2.5 && light.intensity < 24.0, "{light:?}");
    assert!(range > 5.0 && range < 8.0, "{light:?}");
    pass(&mut bus, &mut animations, 64);
    let light = bus.scene().shown_light(ids[1]).unwrap();
    assert_eq!(light, Light { intensity: 2.0, ..own.0.unwrap() });
    assert_eq!(bus.scene().shown_camera(ids[2]), own.1);

    // A clip that says nothing about a light leaves it alone.
    animations.play(ids[0], Some(2), false, Some(0.0));
    pass(&mut bus, &mut animations, 4);
    assert_eq!(bus.scene().shown_light(ids[1]), own.0);
    animations.stop();
    bus.end_play().unwrap();
    assert_eq!(bus.document(), before);
    assert_eq!(bus.scene().shown_light(ids[1]), own.0);
}

#[test]
fn previews_show_keyed_settings_and_put_them_back() {
    let (mut bus, ids) = lamps();
    bus.mark_saved();
    let before = bus.document();
    let own = (bus.scene().light(ids[1]), bus.scene().camera(ids[2]));
    let mut animations = Animations::default();
    animations.preview(&mut bus, ids[0], 0.5).unwrap();
    assert_half(&bus, ids);
    assert_eq!(bus.document(), before);
    assert!(!bus.is_dirty());
    animations.end_preview(&mut bus).unwrap();
    assert_eq!((bus.scene().shown_light(ids[1]), bus.scene().shown_camera(ids[2])), own);

    // It no longer hangs on the bone, so nothing of the clip stays on it.
    animations.preview(&mut bus, ids[0], 0.5).unwrap();
    run(&mut bus, EngineCommand::SetAttachment { id: ids[1], attachment: None });
    assert_eq!(bus.scene().shown_light(ids[1]), own.0);
}

fn clip_of<'a>(bus: &'a CommandBus, root: EntityId, name: &str) -> &'a Clip {
    let rig = &bus.scene().rig(bus.scene().animator(root).unwrap().rig).unwrap().rig;
    rig.clips.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("{name} is missing"))
}

fn found(bus: &CommandBus, among: &[EntityId], has: fn(&EntityDesc) -> bool) -> EntityId {
    *among.iter().find(|id| has(&bus.scene().describe(**id).unwrap())).unwrap()
}

#[test]
fn glb_files_carry_keyed_settings() {
    let (mut bus, _) = lamps();
    let (data, warnings) = export_glb(bus.scene(), None).unwrap();
    assert!(warnings.iter().all(|w| !w.contains("keys")), "{warnings:?}");
    let command = import_glb(bus.scene(), &data, "copy").unwrap();
    let created = run(&mut bus, command).created;
    let root = found(&bus, &created, |e| e.animator.is_some());
    let spot = found(&bus, &created, |e| e.light.is_some());
    let eye = found(&bus, &created, |e| e.camera.is_some());
    let clip = clip_of(&bus, root, "Glow");
    let bone_of = |id| bus.scene().attachment(id).unwrap().bone;
    for (id, property, want) in [
        (spot, Property::LightColor, vec![1.0, 1.0, 1.0, 1.0, 0.0, 0.5]),
        (spot, Property::LightIntensity, vec![10.0, 30.0]),
        (spot, Property::LightRange, vec![5.0, 9.0]),
        (eye, Property::CameraNear, vec![0.1, 0.3]),
        (eye, Property::CameraFar, vec![10.0, 20.0]),
    ] {
        let bone = bone_of(id);
        let channel = clip.channels().iter().find(|c| c.bone == bone && c.property == property);
        let values = &channel.unwrap_or_else(|| panic!("{property:?} is missing")).values;
        assert_eq!(values.len(), want.len(), "{property:?}");
        values.iter().zip(&want).for_each(|(a, b)| near(*a, *b));
    }
    // These mean something else in the file, so their values between the keys are kept as well.
    for (id, property, want) in [
        (spot, Property::LightAngle, 40.0),
        (spot, Property::LightBlend, 0.5),
        (eye, Property::CameraAngle, 40.0),
    ] {
        let bone = bone_of(id);
        let channel = clip.channels().iter().find(|c| c.bone == bone && c.property == property);
        near(channel.unwrap_or_else(|| panic!("{property:?} is missing")).value(0.5)[0], want);
    }
}

/// A file as Blender 5.3 writes it, with `KHR_animation_pointer`.
const BLENDER: &[u8] = include_bytes!("data/blender_keyed_lamp.glb");

#[test]
fn keyed_lights_of_blender_files_arrive() {
    let mut bus = CommandBus::default();
    let command = import_glb(bus.scene(), BLENDER, "file").unwrap();
    let created = run(&mut bus, command).created;
    let root = found(&bus, &created, |e| e.animator.is_some());
    let lamp = found(&bus, &created, |e| e.light.is_some());
    let clip = clip_of(&bus, root, "LampAction");
    let bone = bus.scene().attachment(lamp).unwrap().bone;
    let channel = |p| clip.channels().iter().find(|c| c.bone == bone && c.property == p).unwrap();
    let glow = channel(Property::LightIntensity);
    // From 10 to 1000 watts, in all directions. Blender does not divide its keys by the sphere.
    near(glow.values[0], 10.0 / (4.0 * std::f32::consts::PI));
    near(*glow.values.last().unwrap(), 1000.0 / (4.0 * std::f32::consts::PI));
    near(channel(Property::Translation).values[60], 4.0);
}

#[test]
fn unknown_keyed_values_are_reported() {
    let read = |from: &[u8], to: &[u8]| {
        let mut data = BLENDER.to_vec();
        let at = data.windows(from.len()).position(|w| w == from).unwrap();
        data[at..at + to.len()].copy_from_slice(to);
        dcc::glb::import(&data)
    };
    let path = b"/extensions/KHR_lights_punctual/lights/0/intensity";
    assert!(read(path, path).unwrap().warnings.is_empty());
    for other in [
        b"/extensions/KHR_lights_punctual/lights/0/brightness",
        b"/extensions/KHR_lights_punctual/lights/9/intensity_",
        b"/materials/0/pbrMetallicRoughness/baseColorFactor__",
    ] {
        // One letter longer would move everything behind it, so the last is left out.
        let other = &other[..path.len()];
        let file = read(path, other).unwrap();
        let text = String::from_utf8_lossy(other);
        if text.contains("lights/9") {
            // No node has this light.
            continue;
        }
        assert!(file.warnings[0].starts_with("1 keyed values are left out"), "{text}");
        let mut bus = CommandBus::default();
        let command = add_file(bus.scene(), file, "file");
        run(&mut bus, command);
    }
}

/// Keys that were made in the editor play like those of files.
#[test]
fn keys_made_here_play() {
    use aether_core::dcc::rigging::{BoneKey, ClipEdit, Keyed, SettingKey};
    let mut bus = CommandBus::default();
    let lamp = EntityDesc::light("Lamp", Light::POINT);
    let id = run(&mut bus, EngineCommand::spawn(lamp)).created[0];
    let report =
        run(&mut bus, EngineCommand::AnimateLamp { id, holder: None, rig: None, clip: None });
    let key = |time: f32, glow: f32| ClipEdit::SetKeys {
        clip: 0,
        time,
        bones: vec![BoneKey {
            bone: 0,
            translation: Some(Vec3::X * glow),
            rotation: None,
            scale: None,
        }],
        shapes: vec![],
        settings: vec![SettingKey { bone: 0, setting: Keyed::LightIntensity, value: vec![glow] }],
    };
    let edits = vec![key(0.0, 10.0), key(1.0, 30.0)];
    run(&mut bus, EngineCommand::EditClips { id: report.rigs[0], edits });
    let mut animations = Animations::default();
    animations.preview(&mut bus, report.created[0], 0.5).unwrap();
    near(bus.scene().shown_light(id).unwrap().intensity, 20.0);
    near(bus.scene().world_transform(id).unwrap().translation.x, 20.0);
    assert_eq!(bus.scene().light(id).unwrap().intensity, Light::POINT.intensity);
}
