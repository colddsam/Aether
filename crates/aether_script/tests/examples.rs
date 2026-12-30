//! The scenes in the `examples` folder have to keep working.

use aether_animation::Animations;
use aether_audio::Audio;
use aether_core::*;
use aether_physics::{Physics, Touch};
use aether_script::Scripts;

#[test]
fn coin_hunt_can_be_played() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    let json = std::fs::read_to_string(format!("{folder}/coin_hunt.aether")).unwrap();
    let scene = SceneDocument::from_json(&json).unwrap();
    for script in &scene.scripts {
        if let ScriptSource::Code { code } = &script.source {
            let file = format!("{folder}/scripts/{}.rhai", script.name);
            let file = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
            assert_eq!(**code, *file, "{} differs from its file", script.name);
        }
    }
    let mut bus = CommandBus::default();
    bus.dispatch(CommandSource::System, EngineCommand::LoadScene { scene }).unwrap();
    let mut animations = Animations::default();
    let (mut audio, _mixer) = Audio::offline(48_000);
    let (mut physics, mut scripts) = (Physics::default(), Scripts::default());
    let mut touches: Vec<Touch> = Vec::new();
    bus.begin_play();
    physics.start(&mut bus);
    audio.start(&bus);
    scripts.start(&mut bus);
    let player = bus.scene().scripts().find(|(_, s)| s.name == "Player").unwrap().0;
    let player = (1..).map(EntityId).find(|&id| bus.scene().script(id) == Some(player)).unwrap();
    for tick in 0..600 {
        // Walks to the coin on the right, jumps, and lets crates fall.
        scripts.input(|input| {
            input.set("d", tick < 55);
            input.set("w", tick < 15);
            input.set("space", tick % 100 == 60);
            input.set("e", tick == 100);
        });
        physics.sync(&bus);
        scripts.tick(&mut bus, &mut physics, &mut animations, &mut audio, &touches);
        physics.world.tick();
        physics.take_touches(&mut touches);
        physics.show(&mut bus, 1.0).unwrap();
    }
    let log: Vec<_> = bus.log().iter().map(|e| (e.is_error, e.message.clone())).collect();
    assert!(!log.iter().any(|(is_error, _)| *is_error), "{log:#?}");
    let said = |text: &str| log.iter().any(|(_, m)| m == text);
    let at = bus.scene().world_transform(player).unwrap().translation;
    assert!(said("Player: Coin 1 of 5"), "the player is at {at}: {log:#?}");
    assert!(said("Crates: Three crates"), "{log:#?}");
    assert_eq!(scripts.variable(player, "score").unwrap(), "1");
    bus.end_play().unwrap();
}
