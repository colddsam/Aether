//! Runs scripts in a small playing scene.

use std::time::Instant;

use aether_animation::Animations;
use aether_audio::{Audio, Mixer};
use aether_core::dcc::NodeId;
use aether_core::dcc::material_graph::SocketId;
use aether_core::glam::Vec3;
use aether_core::*;
use aether_physics::{Physics, Touch};
use aether_script::Scripts;
use aether_script::visual_graph::{self, *};

struct Game {
    bus: CommandBus,
    physics: Physics,
    animations: Animations,
    audio: Audio,
    mixer: Mixer,
    scripts: Scripts,
    touches: Vec<Touch>,
}

const PLAYER: EntityId = EntityId(1);

impl Game {
    /// A falling box above a floor, with a script on the box.
    fn new(source: ScriptSource) -> Self {
        let mut bus = CommandBus::default();
        let place = Transform::from_translation(Vec3::Y * 5.0);
        let player = EntityDesc::mesh(Primitive::Cube, Material::default())
            .named("Player")
            .at(place)
            .with_body(Body::default());
        let size =
            Transform::from_translation(Vec3::Y * -0.5).with_scale(Vec3::new(50.0, 1.0, 50.0));
        let floor = EntityDesc::mesh(Primitive::Cube, Material::default())
            .named("Floor")
            .at(size)
            .with_body(Body { kind: BodyKind::Static, ..Body::default() });
        for command in [
            EngineCommand::spawn(player),
            EngineCommand::spawn(floor),
            EngineCommand::AddScript { id: None, name: "Test".into(), source },
        ] {
            bus.dispatch(CommandSource::Editor, command).unwrap();
        }
        let script = bus.scene().scripts().next().map(|(id, _)| id);
        let command = EngineCommand::SetScript { id: PLAYER, script };
        bus.dispatch(CommandSource::Editor, command).unwrap();
        let (audio, mixer) = Audio::offline(48_000);
        let (physics, scripts) = (Physics::default(), Scripts::default());
        let animations = Animations::default();
        let mut game =
            Self { bus, physics, animations, audio, mixer, scripts, touches: Vec::new() };
        game.play();
        game
    }

    fn code(code: &str) -> Self {
        Self::new(ScriptSource::code(code))
    }

    fn play(&mut self) {
        self.bus.begin_play();
        self.physics.start(&mut self.bus);
        self.audio.start(&self.bus);
        self.scripts.start(&mut self.bus);
    }

    fn run(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.physics.sync(&self.bus);
            let Self { bus, physics, animations, audio, .. } = self;
            self.scripts.tick(bus, physics, animations, audio, &self.touches);
            self.physics.world.tick();
            self.physics.take_touches(&mut self.touches);
            self.physics.show(&mut self.bus, 1.0).unwrap();
        }
    }

    fn change(&mut self, code: &str) {
        let id = self.bus.scene().script(PLAYER).unwrap();
        let command = EngineCommand::SetScriptSource { id, source: ScriptSource::code(code) };
        self.bus.dispatch(CommandSource::Editor, command).unwrap();
    }

    fn log(&self) -> Vec<String> {
        let ours = |e: &&LogEntry| e.source == CommandSource::Script;
        self.bus.log().iter().filter(ours).map(|e| e.message.to_string()).collect()
    }

    /// In order of their numbers.
    fn all(&self) -> impl Iterator<Item = EntityId> {
        let mut ids: Vec<_> = self.bus.document().entities.iter().map(|e| e.id).collect();
        if self.bus.is_playing() {
            self.bus.scene().collect_with::<Transform>(&mut ids);
        }
        ids.into_iter()
    }

    fn at(&self, id: EntityId) -> Vec3 {
        self.bus.scene().world_transform(id).unwrap().translation.into()
    }
}

#[test]
fn scripts_use_the_whole_interface() {
    let mut game = Game::code(
        r#"
        let ticks = 0;
        fn on_start() {
            log.info(`I am ${entity.name}, ${entity}`);
            entity.set_position(vec3(1, 3.5, 0));
            log.info(entity.get_position());
            let hit = physics.raycast(entity.get_position(), vec3(0, -2, 0), 10);
            log.info(`${hit.hit} ${hit.entity.name} ${hit.distance} ${hit.normal}`);
            log.info(physics.raycast(vec3(0, 5, 0), vec3(0, 1, 0), 10.0).hit);
            let ball = scene.spawn("sphere", vec3(5, 2, 0));
            physics.apply_impulse(ball, vec3(0, 780, 0));
            physics.apply_impulse(ball.id, vec3(260, 0, 0));
            let lamp = scene.spawn(#{ name: "Lamp", mesh: "cone", position: vec3(0, 9, 0),
                rotation: vec3(0, 90, 0), scale: 2, color: vec3(1, 0, 0) });
            log.info(`${lamp.name} ${lamp.get_rotation()}`);
            log.info(lamp.forward());
            let copy = scene.copy(lamp, vec3(3, 9, 0));
            scene.despawn(lamp);
            log.info(`${lamp.exists()} ${copy.exists()} ${scene.find(copy.name) == copy}`);
            log.info(scene.find("Nobody") == ());
            audio.play_synth("explosion", vec3(0, 0, 0));
            let a = vec3(1, 2, 3); a.y = 5; a.x = 0.5;
            log.info((a * 2 + vec3(1, 0, 0)).length() > 10.0);
            let r = random(2, 3); log.info(r >= 2.0 && r < 3.0);
        }
        fn on_fixed_update(dt) {
            this.ticks += 1;
            if input.is_key_down("space") { log.info(`jump ${input.axis("horizontal")}`); }
        }
        fn on_key_pressed(key) { log.info("pressed " + key); }
        fn on_collision_enter(hit) {
            log.info(`hit ${hit.other.name} ${hit.normal.y > 0.9} ${hit.impulse > 1.0}`);
        }
        "#,
    );
    game.scripts.input(|input| {
        input.set("Space", true);
        input.set("A", true);
    });
    game.run(1);
    game.scripts.input(|input| input.clear());
    let expected = [
        "Test: I am Player, entity #1",
        "Test: (1.000, 3.500, 0.000)",
        "Test: true Floor 3.5 (0.000, 1.000, 0.000)",
        "Test: false",
        "Test: Lamp (0.000, 90.000, 0.000)",
        "Test: (-1.000, 0.000, 0.000)",
        "Test: false true true",
        "Test: true",
        "Test: true",
        "Test: true",
        "Test: pressed space",
        "Test: pressed a",
        "Test: jump -1.0",
    ];
    let log = game.log();
    let said: Vec<&str> =
        log.iter().map(String::as_str).filter(|m| m.starts_with("Test: ")).collect();
    assert_eq!(said, expected, "{log:#?}");
    let ball = game.all().find(|&id| game.at(id).x > 4.9).unwrap();
    let speed = game.physics.velocity(ball).unwrap();
    assert!(speed.x > 0.9 && speed.y > 2.5, "{speed}");
    assert!((game.at(PLAYER) - Vec3::new(1.0, 3.5, 0.0)).length() < 0.01);
    let mut sound = vec![0.0; 9600];
    game.mixer.fill(&mut sound, 2);
    assert!(sound.iter().any(|s| s.abs() > 0.01), "the explosion is heard");

    game.run(120);
    assert_eq!(game.scripts.variable(PLAYER, "ticks").unwrap(), "121");
    assert!(game.log().contains(&"Test: hit Floor true true".to_owned()), "{:#?}", game.log());
    game.bus.end_play().unwrap();
    assert_eq!(game.bus.undo_depth(), 4, "stopping takes everything back");
    assert_eq!(game.all().count(), 2);
}

#[test]
fn placing_a_body_and_spawning_in_one_tick_keeps_its_speed() {
    let mut game = Game::code(
        "fn on_fixed_update(dt) {
            if scene.time < 0.1 { entity.set_position(vec3(0, 9, 0)); }
            scene.spawn(#{ position: vec3(20, 20, 20) });
        }",
    );
    game.run(30);
    let (place, speed) = (game.at(PLAYER), game.physics.velocity(PLAYER).unwrap());
    assert!(place.y < 8.5 && speed.y < -3.5, "{place} {speed}");
    assert_eq!(game.all().count(), 32);
}

#[test]
fn children_follow_what_a_script_moves() {
    let mut game =
        Game::code("fn on_fixed_update(dt) { scene.find(\"Arm\").move_by(vec3(0, 0, 1)); }");
    let arm = EntityDesc::empty("Arm");
    let spawn = |bus: &mut CommandBus, parent, entity| {
        let command = EngineCommand::Spawn { id: None, parent, index: None, entity };
        bus.dispatch(CommandSource::Editor, command).unwrap().created[0]
    };
    let arm = spawn(&mut game.bus, None, arm);
    let kinematic = Body { kind: BodyKind::Kinematic, ..Body::default() };
    let hand = EntityDesc::mesh(Primitive::Cube, Material::default()).with_body(kinematic);
    let hand = spawn(&mut game.bus, Some(arm), hand);
    game.run(3);
    assert_eq!(game.at(hand), Vec3::Z * 3.0);
    assert!((game.physics.pose(hand).unwrap().0 - Vec3::Z * 3.0).length() < 1e-3);
}

#[test]
fn scripts_cannot_get_out_or_hang() {
    for (code, reason) in [
        ("fn on_start() { loop { let a = 1; } }", "line 1: it ran too long"),
        ("fn on_start() {\n let x = 1;\n nothing(x); }", "line 3: "),
        ("fn f() { f() }\nfn on_start() { f(); }", "too deeply"),
        ("fn on_start() { let a = \"x\"; loop { a += a; } }", "too large"),
        ("let speed = 1; fn on_start() { log.info(speed); }", "as this.speed"),
        ("fn on_start() { sleep(5); }", "cannot wait"),
        ("fn on_start() { scene.spawn(#{ mesh: \"cube\", colour: 1 }); }", "colour"),
        ("fn on_start() { scene.spawn(\"dragon\", vec3(0, 0, 0)); }", "only cube"),
        ("fn on_start() { audio.play_3d(\"a.wav\", vec3(0, 0, 0), 1); }", "no sound called"),
        ("fn on_start() { scene.find(\"Player\").set_position(vec3(0, 0, 0) / 0); }", "finite"),
        ("fn on_start() { loop { scene.spawn(#{}); } }", "1000 entities"),
        ("fn on_start() { input = 5; }", "input"),
    ] {
        let mut game = Game::code(code);
        let start = Instant::now();
        game.run(2);
        assert!(start.elapsed().as_secs() < 5, "{code}");
        let log = game.log();
        let errors: Vec<_> = log.iter().filter(|m| m.contains("stopped until")).collect();
        assert_eq!(errors.len(), 1, "{code} {log:#?}");
        assert!(errors[0].contains(reason), "{code}: {}", errors[0]);
        let id = game.bus.scene().script(PLAYER).unwrap();
        assert!(game.scripts.status(id).unwrap().runtime_error.is_some());
        // The rest of the game goes on.
        assert!(game.physics.velocity(PLAYER).unwrap().y < 0.0);
    }
    for (code, reason) in [
        ("import \"os\" as os;", "line 1"),
        ("fn on_start() {\n eval(\"1\"); }", "line 2"),
        ("fn on_start() {\n let = 5; }", "line 2"),
        ("\nfn on_fixed_update() {}", "line 2: this function has to be written as"),
    ] {
        let game = Game::code(code);
        let id = game.bus.scene().script(PLAYER).unwrap();
        let error = game.scripts.status(id).unwrap().compile_error.clone().unwrap();
        assert!(error.to_string().contains(reason), "{code}: {error}");
        assert!(game.log()[0].contains(reason));
    }
}

#[test]
fn log_floods_are_cut() {
    let mut game = Game::code("fn on_start() { for i in 0..5000 { print(i); } }");
    game.run(1);
    assert_eq!(game.log().len(), 100);
}

#[test]
fn reloading_keeps_what_the_script_knows() {
    let code = "let speed = 1.0; let ticks = 0; let gone = 5;
        fn on_start() { log.info(\"start\"); }
        fn on_fixed_update(dt) { this.ticks += 1; this.speed += 1.0; }";
    let mut game = Game::code(code);
    game.run(10);
    let height = game.at(PLAYER).y;
    let value = |game: &Game, name: &str| game.scripts.variable(PLAYER, name);
    assert_eq!(value(&game, "speed").unwrap(), "11.0");

    // With an error, the old version goes on.
    game.change("fn on_fixed_update(dt) { this.ticks += ; }");
    game.run(5);
    assert_eq!(value(&game, "ticks").unwrap(), "15");
    let id = game.bus.scene().script(PLAYER).unwrap();
    assert!(game.scripts.status(id).unwrap().compile_error.is_some());

    // The number of ticks stays; a new start value and a new variable are taken over.
    game.change(
        "let speed = 100.0; let ticks = 0; let extra = 7;
        fn on_start() { log.info(\"start\"); }
        fn on_fixed_update(dt) { this.ticks += 2; }",
    );
    game.run(5);
    assert_eq!(value(&game, "ticks").unwrap(), "25");
    assert_eq!(value(&game, "speed").unwrap(), "100.0");
    assert_eq!(value(&game, "extra").unwrap(), "7");
    assert_eq!(value(&game, "gone"), None);
    assert_eq!(game.log().iter().filter(|m| *m == "Test: start").count(), 1);
    assert!(game.at(PLAYER).y < height, "the box fell on, from where it was");

    // A script that broke down runs again after a change.
    game.change("fn on_fixed_update(dt) { nothing(); }");
    game.run(2);
    game.change("let back = 1; fn on_fixed_update(dt) { this.back += 1; }");
    game.run(2);
    assert_eq!(value(&game, "back").unwrap(), "3");
    assert!(game.scripts.status(id).unwrap().runtime_error.is_none());
}

#[test]
fn repeated_runs_are_the_same() {
    let code = "fn on_fixed_update(dt) {
        if random(0, 1) > 0.8 { scene.spawn(\"cube\", vec3(random(-3, 3), 8, random(-3, 3))); } }";
    let mut game = Game::code(code);
    let mut run = || {
        game.run(90);
        let ids: Vec<EntityId> = game.all().collect();
        let places: Vec<Vec3> = ids.iter().map(|&id| game.at(id)).collect();
        game.bus.end_play().unwrap();
        game.play();
        places
    };
    let first = run();
    assert!(first.len() > 8);
    assert_eq!(first, run());
}

// ---- graphs

struct Graph(LogicGraph);

impl Graph {
    fn add(&mut self, kind: LogicKind, values: &[(&str, LogicValue)]) -> NodeId {
        let mut node = LogicNode::new(kind);
        node.values = values.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
        self.0.apply(&LogicEdit::AddNode { id: None, node }).unwrap().unwrap()
    }
    fn link(&mut self, from: (NodeId, &str), to: (NodeId, &str)) {
        let [from, to] = [from, to].map(|(node, socket)| SocketId::new(node, socket));
        self.0.apply(&LogicEdit::Connect { from, to }).unwrap();
    }
}

#[test]
fn graphs_run_like_scripts() {
    use LogicValue::{Number, Text, Vector};
    let mut g = Graph(LogicGraph::default());
    let score = || "score".to_owned();
    let start = g.add(LogicKind::OnStart, &[]);
    let each = g.add(LogicKind::ForLoop, &[("first", Number(1.0)), ("last", Number(4.0))]);
    let get = LogicKind::GetVariable { variable: score(), value_type: LogicType::Number };
    let get = g.add(get, &[]);
    let sum = g.add(LogicKind::Math { operation: MathOp::Add }, &[]);
    let set = LogicKind::SetVariable { variable: score(), value_type: LogicType::Number };
    let set = g.add(set, &[]);
    let big = g.add(LogicKind::Compare { operation: CompareOp::Greater }, &[("b", Number(5.0))]);
    let branch = g.add(LogicKind::Branch, &[]);
    let log_yes = g.add(LogicKind::Log, &[]);
    let log_no = g.add(LogicKind::Log, &[("message", Text("not \"yet\"\\".into()))]);
    let up = Vector([0.0, 9.0, -2.0]);
    let place = g.add(LogicKind::SetPosition, &[("position", up)]);
    g.link((start, "next"), (each, "flow"));
    g.link((each, "body"), (set, "flow"));
    g.link((get, "value"), (sum, "a"));
    g.link((each, "index"), (sum, "b"));
    g.link((sum, "value"), (set, "value"));
    g.link((set, "next"), (branch, "flow"));
    g.link((get, "value"), (big, "a"));
    g.link((big, "value"), (branch, "condition"));
    g.link((branch, "yes"), (log_yes, "flow"));
    g.link((get, "value"), (log_yes, "message"));
    g.link((branch, "no"), (log_no, "flow"));
    g.link((each, "done"), (place, "flow"));

    let key = g.add(LogicKind::OnKeyPressed { key: "Space".into() }, &[]);
    let spawn = g.add(LogicKind::Spawn { shape: Primitive::Sphere, falls: true }, &[]);
    let push = g.add(LogicKind::ApplyImpulse, &[("impulse", Vector([0.0, 0.0, 1560.0]))]);
    g.link((key, "next"), (spawn, "flow"));
    g.link((spawn, "next"), (push, "flow"));
    g.link((spawn, "entity"), (push, "entity"));

    let code = visual_graph::compile(&g.0).unwrap();
    println!("{code}");
    let mut game = Game::new(ScriptSource::graph(g.0));
    game.scripts.input(|input| input.set("space", true));
    game.run(1);
    let mut log = game.log();
    log.retain(|m| m.starts_with("Test: "));
    assert_eq!(
        log,
        ["Test: not \"yet\"\\", "Test: not \"yet\"\\", "Test: 6.0", "Test: 10.0"],
        "{code}"
    );
    assert!((game.at(PLAYER) - Vec3::new(0.0, 9.0, -2.0)).length() < 0.01);
    let ball = game.all().last().unwrap();
    assert!(game.physics.velocity(ball).unwrap().z > 5.0);
}

#[test]
fn every_node_compiles() {
    for kind in LogicKind::all() {
        let mut g = Graph(LogicGraph::default());
        let name = kind.name();
        let node = g.add(kind.clone(), &[]);
        let start = if kind.is_event() { node } else { g.add(LogicKind::OnStart, &[]) };
        let takes_flow = kind.inputs().iter().any(|i| i.name == "flow");
        if takes_flow {
            g.link((start, "next"), (node, "flow"));
        }
        // Shows every output.
        for output in kind.outputs().iter().filter(|o| o.ty != LogicType::Flow) {
            let log = g.add(LogicKind::Log, &[]);
            let to = SocketId::new(log, "message");
            if g.0.can_connect(&SocketId::new(node, output.name), &to).is_err() {
                continue;
            }
            g.link((node, output.name), (log, "message"));
            // After what the node already leads to.
            let flow = kind.outputs().iter().find(|o| o.ty == LogicType::Flow);
            let mut from = match flow {
                Some(flow) => (node, flow.name),
                None => (start, "next"),
            };
            while let Some(next) = g.0.next(from.0, from.1) {
                from = (next, "next");
            }
            g.link(from, (log, "flow"));
        }
        let code = visual_graph::compile(&g.0).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut game = Game::new(ScriptSource::graph(g.0));
        game.scripts.input(|input| input.set("space", true));
        game.run(1);
        let id = game.bus.scene().scripts().next().unwrap().0;
        let status = game.scripts.status(id).unwrap();
        assert!(status.compile_error.is_none(), "{name}: {status:?}\n{code}");
        // These need something that this scene does not have.
        let needs = ["Play sound", "Walk", "Find entity"];
        if let Some(error) = &status.runtime_error {
            assert!(needs.contains(&name), "{name}: {error}\n{code}");
        }
    }
}

#[test]
fn unusable_graphs_are_explained() {
    let mut g = Graph(LogicGraph::default());
    let start = g.add(LogicKind::OnStart, &[]);
    let update = g.add(LogicKind::OnFixedUpdate, &[]);
    let spawn = g.add(LogicKind::Spawn { shape: Primitive::Cube, falls: true }, &[]);
    let push = g.add(LogicKind::ApplyImpulse, &[]);
    g.link((start, "next"), (spawn, "flow"));
    g.link((update, "next"), (push, "flow"));
    g.link((spawn, "entity"), (push, "entity"));
    let error = visual_graph::compile(&g.0).unwrap_err();
    assert!(error.contains("has not run"), "{error}");

    // Paths that split and meet again, many times.
    let mut g = Graph(LogicGraph::default());
    let mut last = (g.add(LogicKind::OnStart, &[]), "next");
    for _ in 0..30 {
        let branch = g.add(LogicKind::Branch, &[]);
        g.link(last, (branch, "flow"));
        let log = g.add(LogicKind::Log, &[]);
        g.link((branch, "yes"), (log, "flow"));
        g.link((branch, "no"), (log, "flow"));
        last = (log, "next");
    }
    let error = visual_graph::compile(&g.0).unwrap_err();
    assert!(error.contains("too long"), "{error}");
}

/// `cargo test --release -p aether_script -- --ignored --nocapture`
#[test]
#[ignore = "measures"]
fn speed() {
    let part = |i: usize| {
        format!(
            "fn part{i}(dt) {{ let p = entity.get_position(); if p.y > {i} {{ p.y -= dt; }} \
            for k in 0..3 {{ p.x += sin(k * 0.1 + dt); }} p }}\n"
        )
    };
    let code: String = (0..100).map(part).collect();
    let code = |start: usize| {
        format!("let a = {start};\nfn on_fixed_update(dt) {{ this.a += 1; }}\n{code}")
    };
    let mut game = Game::code(&code(0));
    let mut worst = 0.0f32;
    for i in 1..200 {
        game.change(&code(i));
        let start = Instant::now();
        let Game { scripts, bus, physics, animations, audio, .. } = &mut game;
        scripts.tick(bus, physics, animations, audio, &[]);
        worst = worst.max(start.elapsed().as_secs_f32() * 1000.0);
    }
    println!("reloading {} lines: at most {worst:.2} ms", code(0).lines().count());

    let mut game = Game::code("fn on_fixed_update(dt) { entity.move_by(vec3(0, dt, 0)); }");
    let script = game.bus.scene().script(PLAYER);
    for i in 0..999 {
        let mut entity = EntityDesc::empty("Mover");
        entity.transform.translation.x = i as f32;
        entity.script = script;
        game.bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap();
    }
    game.run(2);
    let start = Instant::now();
    game.run(100);
    println!("1000 entities that move: {:.2} ms per tick", start.elapsed().as_secs_f32() * 10.0);
}

/// Browsers and the main thread on Windows have a stack of 1 MB, and the interface needs some.
#[test]
fn scripts_get_by_with_a_small_stack() {
    let run = || {
        let mut game = Game::code("fn f(a) { f(1 + (2 * (3 + a))) }\nfn on_start() { f(1); }");
        game.run(1);
        assert!(game.log().iter().any(|m| m.contains("too deeply")), "{:?}", game.log());
    };
    std::thread::Builder::new().stack_size(512 << 10).spawn(run).unwrap().join().unwrap();
}
