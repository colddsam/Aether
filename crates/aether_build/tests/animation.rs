//! Animated models in cooked games, and how scripts play them.

#[path = "../../aether_animation/tests/common/mod.rs"]
mod model;

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::channel;

use aether_audio::Audio;
use aether_build::cook::cook;
use aether_core::asset::Pak;
use aether_core::glam::Vec3;
use aether_core::*;
use aether_game::{Game, package};
use model::*;

/// The arm with a script on its root.
fn scripted(code: &str) -> SceneDocument {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let script = Some(ScriptId(bus.scene().next_asset_id()));
    for command in [
        EngineCommand::AddScript {
            id: script,
            name: "Arm".into(),
            source: ScriptSource::code(code),
        },
        EngineCommand::SetScript { id: root, script },
    ] {
        bus.dispatch(CommandSource::Editor, command).unwrap();
    }
    bus.document()
}

fn start(scene: SceneDocument) -> (CommandBus, Game) {
    let mut bus = CommandBus::default();
    bus.dispatch(CommandSource::System, EngineCommand::LoadScene { scene }).unwrap();
    let mut game = Game::default();
    game.audio = Audio::offline(48_000).0;
    game.step(&mut bus, 0);
    (bus, game)
}

/// What scripts printed or did wrong.
fn log(bus: &CommandBus) -> Vec<String> {
    let ours = bus.log().iter().filter(|e| e.source == CommandSource::Script || e.is_error);
    ours.map(|e| e.message.to_string()).collect()
}

const CODE: &str = r#"
    let ticks = 0;
    fn on_fixed_update(dt) {
        this.ticks += 1;
        if this.ticks == 30 { animation.play(entity, "Hop", 0.25); }
        if this.ticks == 70 {
            animation.play_once(entity, "Slide", 0);
            animation.set_speed(entity, 2);
        }
    }
"#;

#[test]
fn a_cooked_game_moves_like_its_scene() {
    let folder = std::env::temp_dir().join(format!("aether-cook-rig-{}", std::process::id()));
    let scene = scripted(CODE);
    let cooked = cook(scene.clone(), "Test", &folder, &channel().0, &AtomicBool::new(false));
    let pak = Pak::open(cooked.unwrap().pak).unwrap();
    let manifest = package::manifest(&pak).unwrap();
    package::use_primitives(&pak).unwrap();
    let packed = package::scene(&pak, &manifest.start_scene).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(packed.rigs, scene.rigs);

    let ((mut bus_a, mut a), (mut bus_b, mut b)) = (start(scene), start(packed));
    let body = named(&bus_a, "Body");
    let mut seen = Vec::new();
    for _ in 0..12 {
        a.step(&mut bus_a, 10);
        b.step(&mut bus_b, 10);
        let bounds = [&bus_a, &bus_b].map(|bus| bus.scene().mesh_bounds(body).unwrap());
        assert_near(bounds[0].min, bounds[1].min);
        assert_near(bounds[0].max, bounds[1].max);
        seen.push(bounds[0].min);
    }
    assert_eq!(log(&bus_a), Vec::<String>::new());
    assert_eq!(log(&bus_b), Vec::<String>::new());
    // "Slide" is the only clip that ends far to the right.
    assert!(seen[11].x > 1.8, "{seen:?}");
    assert!(seen.windows(2).filter(|w| w[0].distance(w[1]) > 0.01).count() >= 6, "{seen:?}");
}

#[test]
fn scripts_play_clips_and_ask_about_them() {
    let (mut bus, mut game) = start(scripted(
        r#"
        let ticks = 0;
        fn on_fixed_update(dt) {
            this.ticks += 1;
            if this.ticks == 1 {
                print(animation.playing(entity));
                animation.play_once(entity, "Bend", 0);
            }
            if this.ticks == 32 {
                let time = animation.time(entity);
                print(time > 0.4 && time < 0.6);
            }
            if this.ticks == 90 {
                print("ended " + animation.playing(entity));
                let hand = animation.bone(entity, "Sword");
                print(hand.x < -0.99 && hand.y > 0.99 && hand.y < 1.01);
                animation.stop(entity);
            }
        }
    "#,
    ));
    game.step(&mut bus, 95);
    assert_eq!(log(&bus), ["Arm: Bend", "Arm: true", "Arm: ended ", "Arm: true"]);
    game.step(&mut bus, 60);
    assert_near(hand(&bus), Vec3::Y * 2.0);

    let (mut bus, mut game) =
        start(scripted(r#"fn on_start() { animation.play(entity, "Fly"); }"#));
    game.step(&mut bus, 1);
    let log = log(&bus);
    assert!(log.iter().any(|l| l.contains("Fly") && l.contains("Bend, Slide, Hop")), "{log:?}");
}

#[test]
fn scripts_set_shapes_and_say_what_is_missing() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &face());
    let script = Some(ScriptId(bus.scene().next_asset_id()));
    let code = r#"
        fn on_start() {
            animation.stop(entity);
            animation.set_shape(entity, "Up", 1);
            print(animation.shape(entity, "Up") == 1.0);
        }
        fn on_fixed_update(dt) { animation.set(entity, "speed", 1); }
    "#;
    let source = ScriptSource::code(code);
    let mut animator = bus.scene().animator(root).unwrap();
    animator.fade = 0.0;
    for command in [
        EngineCommand::AddScript { id: script, name: "Face".into(), source },
        EngineCommand::SetScript { id: root, script },
        EngineCommand::SetAnimator { id: root, animator: Some(animator) },
    ] {
        bus.dispatch(CommandSource::Editor, command).unwrap();
    }
    let (mut bus, mut game) = start(bus.document());
    game.step(&mut bus, 2);
    let lines = log(&bus);
    assert!(lines.iter().any(|l| l.ends_with("true")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("no parameter") && l.contains("speed")), "{lines:?}");
    let id = named(&bus, "Face");
    let top = bus.scene().mesh_bounds(id).unwrap().max.y;
    assert!((top - 1.0).abs() < 1e-3, "{top}");
}

/// The arm, whose clip "Slide" moves it 2 m to the right in 2 s, with root motion.
fn sliding(change: impl FnOnce(&mut CommandBus, EntityId)) -> (CommandBus, Game, EntityId) {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let mut animator = bus.scene().animator(root).unwrap();
    let rig = bus.scene().rig(animator.rig).unwrap().rig.clone();
    let slide = rig.clips.iter().position(|c| c.name == "Slide").unwrap();
    let moved = rig.clips[slide].channels()[0].bone;
    (animator.clip, animator.root_motion) = (Some(slide as u32), Some(moved));
    bus.dispatch(
        CommandSource::Editor,
        EngineCommand::SetAnimator { id: root, animator: Some(animator) },
    )
    .unwrap();
    change(&mut bus, root);
    let (bus, game) = start(bus.document());
    (bus, game, root)
}

fn at(bus: &CommandBus, id: EntityId) -> Vec3 {
    bus.scene().current_transform(id).unwrap().translation.into()
}

#[test]
fn root_motion_moves_entities_and_characters() {
    let (mut bus, mut game, root) = sliding(|_, _| {});
    game.step(&mut bus, 60);
    let plain = at(&bus, root);
    assert!(plain.x > 1.3 && plain.y.abs() < 1e-3, "{plain}");

    let run = |bus: &mut CommandBus, command| {
        bus.dispatch(CommandSource::Editor, command).unwrap();
    };
    let with_walls = |wall: bool| {
        let mut player = None;
        let (mut bus, mut game, _) = sliding(|bus, root| {
            let block = |name: &str, at: Vec3, scale: Vec3| EntityDesc {
                body: Some(Body { kind: BodyKind::Static, ..Body::default() }),
                transform: Transform { translation: at, scale, ..Transform::default() },
                ..EntityDesc::mesh(Primitive::Cube, Material::default()).named(name)
            };
            run(
                bus,
                EngineCommand::spawn(block("Floor", Vec3::NEG_Y * 0.5, Vec3::new(40.0, 1.0, 40.0))),
            );
            if wall {
                run(
                    bus,
                    EngineCommand::spawn(block(
                        "Wall",
                        Vec3::new(1.5, 1.0, 0.0),
                        Vec3::new(0.5, 4.0, 9.0),
                    )),
                );
            }
            let entity = EntityDesc {
                character: Some(Character::default()),
                ..EntityDesc::empty("Player").at(Transform::from_translation(Vec3::Y * 1.0))
            };
            let spawn = EngineCommand::spawn(entity);
            let id = bus.dispatch(CommandSource::Editor, spawn).unwrap().created[0];
            player = Some(id);
            run(
                bus,
                EngineCommand::Reparent {
                    id: root,
                    parent: player,
                    index: None,
                    keep_world_transform: true,
                },
            );
        });
        let player = player.unwrap();
        game.step(&mut bus, 120);
        assert_eq!(log(&bus), Vec::<String>::new());
        at(&bus, player)
    };
    let (free, stopped) = (with_walls(false), with_walls(true));
    assert!((free.x - 2.0).abs() < 0.05, "{free}");
    assert!(stopped.x > 0.3 && stopped.x < 1.3, "a wall stops characters: {stopped}");
}

#[test]
fn bodies_on_bones_push_others() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let rig = bus.scene().animator(root).unwrap().rig;
    let cube = |name: &str, kind, at: Vec3, scale: f32| EntityDesc {
        body: Some(Body { kind, gravity_scale: 0.0, ..Body::default() }),
        transform: Transform { translation: at, scale: Vec3::splat(scale), ..Transform::default() },
        ..EntityDesc::mesh(Primitive::Cube, Material::default()).named(name)
    };
    let mut fist = cube("Fist", BodyKind::Kinematic, Vec3::ZERO, 0.4);
    fist.attachment = Some(Attachment { rig, bone: 3 });
    let spawn = |parent, entity| EngineCommand::Spawn { id: None, parent, index: None, entity };
    let mut add = |command| bus.dispatch(CommandSource::Editor, command).unwrap().created[0];
    let fist = add(spawn(Some(root), fist));
    let ball = add(spawn(None, cube("Ball", BodyKind::Dynamic, Vec3::new(-1.0, 1.3, 0.0), 0.3)));
    let (mut bus, mut game) = start(bus.document());
    assert_near(at(&bus, ball), Vec3::new(-1.0, 1.3, 0.0));
    game.step(&mut bus, 58);
    let place = at(&bus, fist);
    assert!(place.abs_diff_eq(Vec3::new(-1.0, 1.0, 0.0), 0.08), "{place}");
    let pushed = at(&bus, ball);
    assert!(pushed.distance(Vec3::new(-1.0, 1.3, 0.0)) > 0.1, "{pushed}");
}
