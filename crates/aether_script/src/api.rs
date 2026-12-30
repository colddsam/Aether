//! Everything a script can do. Scripts have no other way to the outside: no files, no network,
//! no clock, and no modules.

use std::cell::RefCell;
use std::rc::Rc;

use aether_animation::Animations;
use aether_audio::Audio;
use aether_core::glam::{EulerRot, Quat, Vec3};
use aether_core::{
    Animator, Body, CommandBus, CommandSource, EngineCommand, EntityDesc, EntityId, Material,
    Morphs, Primitive, Scene, SoundId, SynthPreset, Transform,
};
use aether_physics::Physics;
use rhai::module_resolvers::DummyModuleResolver;
use rhai::{
    Dynamic, Engine, EvalAltResult, FLOAT, INT, ImmutableString, Map, Module, NativeCallContext,
    Token,
};

use crate::input::Input;

/// What scripts work on. It holds the parts of the engine while scripts run.
pub(crate) struct Host {
    pub bus: CommandBus,
    pub physics: Physics,
    pub audio: Audio,
    pub animations: Animations,
    pub input: Input,
    /// The entity whose script runs, and the script's name.
    pub current: EntityId,
    pub name: String,
    pub seconds: f64,
    pub random: u64,
    /// Whether something was moved that the scene does not know of yet.
    pub moved: bool,
    /// Whether that has children, which may have bodies of their own.
    pub moved_parent: bool,
    pub messages: u32,
    /// Every raycast of the latest tick, for display.
    pub rays: Vec<DebugRay>,
    pub spawned: u32,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            bus: CommandBus::default(),
            physics: Physics::default(),
            audio: Audio::default(),
            animations: Animations::default(),
            input: Input::default(),
            current: EntityId(0),
            name: String::new(),
            seconds: 0.0,
            random: 1,
            moved: false,
            moved_parent: false,
            messages: 0,
            rays: Vec::new(),
            spawned: 0,
        }
    }
}

/// A raycast of a script.
#[derive(Clone, Copy, Debug)]
pub struct DebugRay {
    pub from: Vec3,
    pub to: Vec3,
    pub hit: bool,
}

const MOST_RAYS: usize = 2000;

/// Per tick, for all scripts together.
const MOST_MESSAGES: u32 = 100;
const MOST_SPAWNED: u32 = 1000;

pub(crate) type Shared = Rc<RefCell<Host>>;
type Outcome<T> = Result<T, Box<EvalAltResult>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entity(pub EntityId);

/// What another body did to this one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hit {
    pub hit: bool,
    pub other: Entity,
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f32,
    pub impulse: f32,
}

// The names that scripts use: `physics.raycast(...)`.
#[derive(Clone, Copy)]
struct PhysicsApi;
#[derive(Clone, Copy)]
struct InputApi;
#[derive(Clone, Copy)]
struct AudioApi;
#[derive(Clone, Copy)]
struct AnimationApi;
#[derive(Clone, Copy)]
struct SceneApi;
#[derive(Clone, Copy)]
struct LogApi;

fn fail<T>(message: impl Into<String>) -> Outcome<T> {
    Err(message.into().into())
}

fn number(value: &Dynamic) -> Outcome<f32> {
    match (value.as_float(), value.as_int()) {
        (Ok(v), _) => Ok(v as f32),
        (_, Ok(v)) => Ok(v as f32),
        _ => fail(format!("a number is needed here, not {}", value.type_name())),
    }
}

fn finite_number(value: &Dynamic) -> Outcome<f32> {
    let value = number(value)?;
    if value.is_finite() { Ok(value) } else { fail("this number is not finite") }
}

/// Scripts may pass entities or their numbers.
fn entity_of(value: &Dynamic) -> Outcome<EntityId> {
    if let Some(Entity(id)) = value.clone().try_cast::<Entity>() {
        return Ok(id);
    }
    match value.as_int() {
        Ok(id) if id > 0 => Ok(EntityId(id as u64)),
        _ => fail(format!("an entity is needed here, not {}", value.type_name())),
    }
}

fn finite(v: Vec3) -> Outcome<Vec3> {
    if v.is_finite() { Ok(v) } else { fail("this vector is not finite") }
}

fn to_degrees(rotation: Quat) -> Vec3 {
    let (y, x, z) = rotation.to_euler(EulerRot::YXZ);
    Vec3::new(x, y, z).map(f32::to_degrees)
}

fn from_degrees(degrees: Vec3) -> Quat {
    let r = degrees.map(f32::to_radians);
    Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)
}

impl Host {
    fn pose(&self, id: EntityId) -> Outcome<(Vec3, Quat)> {
        if let Some(pose) = self.physics.pose(id) {
            return Ok(pose);
        }
        match self.bus.scene().current_transform(id) {
            Some(world) => {
                let (_, rotation, position) = world.to_scale_rotation_translation();
                Ok((position, rotation))
            }
            None => fail(format!("entity {id} does not exist")),
        }
    }

    fn set_pose(&mut self, id: EntityId, position: Vec3, rotation: Quat) -> Outcome<()> {
        finite(position)?;
        if !rotation.is_finite() {
            return fail("this rotation is not finite");
        }
        self.pose(id)?;
        self.sync();
        self.physics.set_pose(id, position, rotation);
        self.bus.place(id, position, rotation);
        self.moved = true;
        self.moved_parent |= self.bus.scene().children(id).is_some_and(|c| !c.is_empty());
        Ok(())
    }

    /// The animator that a script means: that of the entity, or the first one below it.
    fn animator(&mut self, id: &Dynamic) -> Outcome<EntityId> {
        let id = entity_of(id)?;
        self.animations.sync(&self.bus);
        match self.animations.find(self.bus.scene(), id) {
            Some(animator) => Ok(animator),
            None => fail(format!("entity {id} has no animator, and none is below it")),
        }
    }

    fn play_clip(
        &mut self,
        id: &Dynamic,
        clip: &str,
        looped: bool,
        fade: Option<f32>,
    ) -> Outcome<()> {
        let animator = self.animator(id)?;
        let Some(rig) = self.animations.rig(animator) else { return Ok(()) };
        let Some(number) = rig.clip_named(clip) else {
            let names: Vec<_> = rig.clips.iter().map(|c| c.name.as_str()).collect();
            return fail(format!("there is no clip {clip:?}, only {}", names.join(", ")));
        };
        let fade = fade.map(|f| f.clamp(0.0, Animator::MAX_FADE));
        self.animations.play(animator, Some(number), looped, fade);
        Ok(())
    }

    /// Bodies of entities that were just spawned appear only now.
    fn sync(&mut self) {
        self.physics.sync(&self.bus);
    }

    fn with_body(
        &mut self,
        id: EntityId,
        change: impl FnOnce(&mut Physics) -> bool,
    ) -> Outcome<()> {
        self.sync();
        if change(&mut self.physics) {
            return Ok(());
        }
        self.pose(id)?;
        fail(format!("entity {id} has no moving body"))
    }

    fn run(&mut self, command: EngineCommand, merge: u64) -> Outcome<Vec<EntityId>> {
        // The same change in every tick is one line in the log and one step to undo.
        let gesture = Some(u64::MAX / 2 + merge);
        match self.bus.dispatch_gesture(CommandSource::Script, command, gesture) {
            Ok(report) => Ok(report.created),
            Err(error) => fail(error.to_string()),
        }
    }

    pub fn note(&mut self, message: &str, is_error: bool) {
        self.messages += 1;
        if self.messages < MOST_MESSAGES {
            let message = format!("{}: {message}", self.name);
            self.bus.note(CommandSource::Script, message, is_error);
        } else if self.messages == MOST_MESSAGES {
            let message = "Scripts wrote more than 100 lines at once; the rest is left out";
            self.bus.note(CommandSource::Script, message, true);
        }
    }

    fn sound(&self, clip: &Dynamic) -> Outcome<SoundId> {
        let scene = self.bus.scene();
        if let Ok(id) = clip.as_int() {
            let id = SoundId(id.max(0) as u64);
            return scene.sound(id).map(|_| id).ok_or_else(|| "this sound does not exist".into());
        }
        let name = clip.to_string();
        let stem = |s: &str| s.rsplit_once('.').map_or(s, |(stem, _)| stem).to_ascii_lowercase();
        let found = scene.sounds().find(|(_, s)| s.name == name);
        let found = found.or_else(|| scene.sounds().find(|(_, s)| stem(&s.name) == stem(&name)));
        match found {
            Some((id, _)) => Ok(id),
            None => {
                let names: Vec<_> = scene.sounds().map(|(_, s)| s.name.as_str()).collect();
                let names = if names.is_empty() { "none".to_owned() } else { names.join(", ") };
                fail(format!("there is no sound called {name:?}; the scene has: {names}"))
            }
        }
    }

    fn random(&mut self) -> f64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 11) as f64 / (1u64 << 53) as f64
    }

    fn spawn(&mut self, command: EngineCommand) -> Outcome<Entity> {
        self.spawned += 1;
        if self.spawned > MOST_SPAWNED {
            return fail("scripts spawned more than 1000 entities at once");
        }
        // Each is a step of its own, so nothing merges.
        let created = match self.bus.dispatch(CommandSource::Script, command) {
            Ok(report) => report.created,
            Err(error) => return fail(error.to_string()),
        };
        created.first().map(|&id| Entity(id)).ok_or_else(|| "nothing was spawned".into())
    }
}

fn find(scene: &Scene, name: &str) -> Option<EntityId> {
    // In the order of the outliner.
    let mut open: Vec<EntityId> = scene.roots().iter().rev().copied().collect();
    while let Some(id) = open.pop() {
        if scene.name(id).is_some_and(|n| *n == *name) {
            return Some(id);
        }
        if let Some(children) = scene.children(id) {
            open.extend(children.iter().rev());
        }
    }
    None
}

fn to_json(value: &Dynamic) -> Outcome<serde_json::Value> {
    use serde_json::{Value, json};
    if let Some(v) = value.clone().try_cast::<Vec3>() {
        return Ok(json!([v.x, v.y, v.z]));
    }
    if let Some(Entity(id)) = value.clone().try_cast::<Entity>() {
        return Ok(json!(id.0));
    }
    if value.is_unit() {
        return Ok(Value::Null);
    }
    if let Ok(v) = value.as_bool() {
        return Ok(json!(v));
    }
    if let Ok(v) = value.as_int() {
        return Ok(json!(v));
    }
    if let Ok(v) = value.as_float() {
        return Ok(json!(v));
    }
    if let Ok(v) = value.clone().into_string() {
        return Ok(json!(v));
    }
    if let Some(map) = value.read_lock::<Map>() {
        let entries = map.iter().map(|(key, value)| Ok((key.to_string(), to_json(value)?)));
        return entries.collect::<Outcome<serde_json::Map<_, _>>>().map(Value::Object);
    }
    if let Some(list) = value.read_lock::<rhai::Array>() {
        return list.iter().map(to_json).collect::<Outcome<_>>().map(Value::Array);
    }
    fail(format!("{} cannot be part of an entity", value.type_name()))
}

/// Reads an entity as scene files have it, with a few shorter ways to write things.
fn describe(map: &Map) -> Outcome<EntityDesc> {
    let mut map = map.clone();
    let mut transform = Transform::IDENTITY;
    let vector = |value: Dynamic| -> Outcome<Vec3> {
        match value.clone().try_cast::<Vec3>() {
            Some(v) => finite(v),
            None => number(&value).map(Vec3::splat),
        }
    };
    let short = ["position", "rotation", "scale"].map(|key| map.remove(key));
    let has_place = short.iter().any(Option::is_some);
    let [position, rotation, scale] = short;
    if let Some(v) = position {
        transform.translation = vector(v)?;
    }
    if let Some(v) = rotation {
        transform.rotation = from_degrees(vector(v)?);
    }
    if let Some(v) = scale {
        transform.scale = vector(v)?;
    }
    let color = map.remove("color").map(vector).transpose()?;
    if !map.contains_key("name") {
        let name = map.get("mesh").and_then(|m| m.clone().into_string().ok());
        map.insert("name".into(), name.unwrap_or_else(|| "Entity".to_owned()).into());
    }
    let mut entity: EntityDesc = match serde_json::from_value(to_json(&map.into())?) {
        Ok(entity) => entity,
        Err(error) => return fail(format!("this is not an entity: {error}")),
    };
    if has_place {
        entity.transform = transform;
    }
    if entity.mesh.is_some() && entity.material.is_none() {
        entity.material = Some(Material::default());
    }
    if let (Some(color), Some(material)) = (color, &mut entity.material) {
        material.base_color = color;
    }
    Ok(entity)
}

const FREE: [&str; 9] =
    ["spawn", "go", "exit", "default", "shared", "new", "match", "case", "package"];

/// Builds the interpreter with everything that scripts can use.
pub(crate) fn engine(host: &Shared) -> Engine {
    let mut engine = Engine::new();
    engine.set_module_resolver(DummyModuleResolver::new());
    engine.disable_symbol("eval").disable_symbol("import").disable_symbol("export");
    engine
        .set_max_operations(500_000)
        .set_max_call_levels(32)
        .set_max_expr_depths(64, 32)
        .set_max_string_size(1 << 20)
        .set_max_array_size(100_000)
        .set_max_map_size(100_000);
    // Rhai keeps many words for later versions. `scene.spawn` needs one, and others are names
    // that people choose in games.
    #[expect(deprecated, reason = "marked so only because it may change")]
    engine.on_parse_token(|token, _, _| match token {
        Token::Reserved(word) if FREE.contains(&word.as_str()) => Token::Identifier(word),
        token => token,
    });
    // Waiting would freeze the game.
    engine.register_fn("sleep", |_: INT| fail::<()>("scripts cannot wait; count ticks instead"));
    engine.register_fn("sleep", |_: FLOAT| fail::<()>("scripts cannot wait; count ticks instead"));

    vectors(&mut engine);
    entities(&mut engine, host);
    physics(&mut engine, host);
    input_and_audio(&mut engine, host);
    animation(&mut engine, host);
    scene_and_log(&mut engine, host);

    let mut names = Module::new();
    names.set_var("physics", PhysicsApi);
    names.set_var("input", InputApi);
    names.set_var("audio", AudioApi);
    names.set_var("animation", AnimationApi);
    names.set_var("scene", SceneApi);
    names.set_var("log", LogApi);
    engine.register_global_module(names.into());
    let own = host.clone();
    engine.on_var(move |name, index, _| {
        Ok((index == 0 && name == "entity").then(|| Dynamic::from(Entity(own.borrow().current))))
    });
    engine
}

fn vectors(engine: &mut Engine) {
    engine
        .register_type_with_name::<Vec3>("Vec3")
        .register_fn("vec3", |x: Dynamic, y: Dynamic, z: Dynamic| {
            Ok::<_, Box<EvalAltResult>>(Vec3::new(number(&x)?, number(&y)?, number(&z)?))
        })
        .register_get("x", |v: &mut Vec3| FLOAT::from(v.x))
        .register_set("x", |v: &mut Vec3, value: FLOAT| v.x = value as f32)
        .register_set("x", |v: &mut Vec3, value: INT| v.x = value as f32)
        .register_get("y", |v: &mut Vec3| FLOAT::from(v.y))
        .register_set("y", |v: &mut Vec3, value: FLOAT| v.y = value as f32)
        .register_set("y", |v: &mut Vec3, value: INT| v.y = value as f32)
        .register_get("z", |v: &mut Vec3| FLOAT::from(v.z))
        .register_set("z", |v: &mut Vec3, value: FLOAT| v.z = value as f32)
        .register_set("z", |v: &mut Vec3, value: INT| v.z = value as f32)
        .register_fn("+", |a: Vec3, b: Vec3| a + b)
        .register_fn("-", |a: Vec3, b: Vec3| a - b)
        .register_fn("-", |a: Vec3| -a)
        .register_fn("*", |a: Vec3, b: FLOAT| a * b as f32)
        .register_fn("*", |a: Vec3, b: INT| a * b as f32)
        .register_fn("*", |a: FLOAT, b: Vec3| b * a as f32)
        .register_fn("*", |a: INT, b: Vec3| b * a as f32)
        .register_fn("/", |a: Vec3, b: FLOAT| a / b as f32)
        .register_fn("/", |a: Vec3, b: INT| a / b as f32)
        .register_fn("==", |a: Vec3, b: Vec3| a == b)
        .register_fn("!=", |a: Vec3, b: Vec3| a != b)
        .register_fn("length", |v: Vec3| FLOAT::from(v.length()))
        .register_fn("normalize", |v: Vec3| v.normalize_or_zero())
        .register_fn("dot", |a: Vec3, b: Vec3| FLOAT::from(a.dot(b)))
        .register_fn("cross", |a: Vec3, b: Vec3| a.cross(b))
        .register_fn("distance", |a: Vec3, b: Vec3| FLOAT::from(a.distance(b)))
        .register_fn("lerp", |a: Vec3, b: Vec3, t: FLOAT| a.lerp(b, t as f32));
    let text = |v: &mut Vec3| {
        // Without the sign of -0.
        let [x, y, z] = v.to_array().map(|v| (v * 1000.0).round() / 1000.0 + 0.0);
        format!("({x:.3}, {y:.3}, {z:.3})")
    };
    engine.register_fn("to_string", text).register_fn("to_debug", text);
}

fn entities(engine: &mut Engine, host: &Shared) {
    engine
        .register_type_with_name::<Entity>("Entity")
        .register_get("id", |e: &mut Entity| e.0.0 as INT)
        .register_fn("==", |a: Entity, b: Entity| a == b)
        .register_fn("!=", |a: Entity, b: Entity| a != b);
    let text = |e: &mut Entity| format!("entity {}", e.0);
    engine.register_fn("to_string", text).register_fn("to_debug", text);

    let h = host.clone();
    engine.register_get("name", move |e: &mut Entity| {
        h.borrow().bus.scene().name(e.0).map(|n| (*n).to_owned()).unwrap_or_default()
    });
    let h = host.clone();
    engine.register_fn("exists", move |e: Entity| h.borrow().bus.scene().contains(e.0));
    let h = host.clone();
    engine.register_fn("get_position", move |e: Entity| {
        Ok::<_, Box<EvalAltResult>>(h.borrow().pose(e.0)?.0)
    });
    let h = host.clone();
    engine.register_fn("set_position", move |e: Entity, position: Vec3| {
        let mut h = h.borrow_mut();
        let (_, rotation) = h.pose(e.0)?;
        h.set_pose(e.0, position, rotation)
    });
    let h = host.clone();
    engine.register_fn("move_by", move |e: Entity, offset: Vec3| {
        let mut h = h.borrow_mut();
        let (position, rotation) = h.pose(e.0)?;
        h.set_pose(e.0, position + offset, rotation)
    });
    let h = host.clone();
    engine.register_fn("get_rotation", move |e: Entity| {
        Ok::<_, Box<EvalAltResult>>(to_degrees(h.borrow().pose(e.0)?.1))
    });
    let h = host.clone();
    engine.register_fn("set_rotation", move |e: Entity, degrees: Vec3| {
        let mut h = h.borrow_mut();
        let (position, _) = h.pose(e.0)?;
        h.set_pose(e.0, position, from_degrees(degrees))
    });
    let h = host.clone();
    engine.register_fn("look_at", move |e: Entity, target: Vec3| {
        let mut h = h.borrow_mut();
        let (position, rotation) = h.pose(e.0)?;
        let Some(ahead) = (finite(target)? - position).try_normalize() else { return Ok(()) };
        // Straight up and down, there is no telling which way is left.
        let Some(right) = ahead.cross(Vec3::Y).try_normalize() else {
            return h.set_pose(
                e.0,
                position,
                Quat::from_rotation_arc(rotation * -Vec3::Z, ahead) * rotation,
            );
        };
        let up = right.cross(ahead);
        let rotation = Quat::from_mat3(&aether_core::glam::Mat3::from_cols(right, up, -ahead));
        h.set_pose(e.0, position, rotation)
    });
    for (name, axis) in [("forward", -Vec3::Z), ("right", Vec3::X), ("up", Vec3::Y)] {
        let h = host.clone();
        engine.register_fn(name, move |e: Entity| {
            Ok::<_, Box<EvalAltResult>>(h.borrow().pose(e.0)?.1 * axis)
        });
    }
    let h = host.clone();
    engine.register_fn("get_velocity", move |e: Entity| {
        h.borrow().physics.velocity(e.0).unwrap_or(Vec3::ZERO)
    });
    let h = host.clone();
    engine.register_fn("set_velocity", move |e: Entity, velocity: Vec3| {
        let velocity = finite(velocity)?;
        h.borrow_mut().with_body(e.0, |physics| physics.set_velocity(e.0, velocity))
    });
    let h = host.clone();
    engine.register_fn("walk", move |e: Entity, velocity: Vec3| {
        let velocity = finite(velocity)?;
        let mut h = h.borrow_mut();
        h.sync();
        if h.physics.walk(e.0, velocity) { Ok(()) } else { fail("only characters can walk") }
    });
    let h = host.clone();
    engine.register_fn("is_grounded", move |e: Entity| h.borrow().physics.is_grounded(e.0));
    let h = host.clone();
    engine.register_fn("set_visible", move |e: Entity, visible: bool| {
        h.borrow_mut().run(EngineCommand::SetVisible { id: e.0, visible }, e.0.0).map(drop)
    });
    let h = host.clone();
    engine.register_fn("set_color", move |e: Entity, color: Vec3| {
        let mut h = h.borrow_mut();
        let material = h.bus.scene().material(e.0).unwrap_or_default();
        let base_color = finite(color)?.clamp(Vec3::ZERO, Vec3::ONE);
        let material = Some(Material { base_color, ..material });
        h.run(EngineCommand::SetMaterial { id: e.0, material }, e.0.0).map(drop)
    });
}

fn physics(engine: &mut Engine, host: &Shared) {
    engine
        .register_type_with_name::<Hit>("Hit")
        .register_get("hit", |h: &mut Hit| h.hit)
        .register_get("entity", |h: &mut Hit| h.other)
        .register_get("other", |h: &mut Hit| h.other)
        .register_get("point", |h: &mut Hit| h.point)
        .register_get("normal", |h: &mut Hit| h.normal)
        .register_get("distance", |h: &mut Hit| FLOAT::from(h.distance))
        .register_get("impulse", |h: &mut Hit| FLOAT::from(h.impulse));

    let push = |host: &Shared, id: Dynamic, impulse: Vec3, point: Option<Vec3>| {
        let (id, impulse) = (entity_of(&id)?, finite(impulse)?);
        host.borrow_mut().with_body(id, |physics| physics.apply_impulse(id, impulse, point))
    };
    let h = host.clone();
    engine.register_fn("apply_impulse", move |_: PhysicsApi, id: Dynamic, impulse: Vec3| {
        push(&h, id, impulse, None)
    });
    let h = host.clone();
    engine.register_fn(
        "apply_impulse",
        move |_: PhysicsApi, id: Dynamic, impulse: Vec3, point: Vec3| {
            push(&h, id, impulse, Some(finite(point)?))
        },
    );
    let h = host.clone();
    engine.register_fn(
        "raycast",
        move |_: PhysicsApi, origin: Vec3, direction: Vec3, reach: Dynamic| {
            let (origin, reach) = (finite(origin)?, number(&reach)?);
            let mut h = h.borrow_mut();
            h.sync();
            // A ray from inside the entity should not find the entity.
            let found = finite(direction)?
                .try_normalize()
                .and_then(|d| h.physics.raycast(origin, d, reach, Some(h.current)));
            if h.rays.len() < MOST_RAYS {
                let end = origin + direction.normalize_or_zero() * reach;
                let to = found.map_or(end, |hit| hit.point);
                h.rays.push(DebugRay { from: origin, to, hit: found.is_some() });
            }
            Ok::<_, Box<EvalAltResult>>(match found {
                Some(hit) => Hit {
                    hit: true,
                    other: Entity(hit.entity),
                    point: hit.point,
                    normal: hit.normal,
                    distance: hit.distance,
                    impulse: 0.0,
                },
                None => Hit {
                    hit: false,
                    other: Entity(EntityId(0)),
                    point: origin,
                    normal: Vec3::ZERO,
                    distance: reach,
                    impulse: 0.0,
                },
            })
        },
    );
}

fn input_and_audio(engine: &mut Engine, host: &Shared) {
    let h = host.clone();
    engine.register_fn("is_key_down", move |_: InputApi, key: &str| h.borrow().input.is_down(key));
    let h = host.clone();
    engine.register_fn("axis", move |_: InputApi, name: &str| match h.borrow().input.axis(name) {
        Some(value) => Ok(FLOAT::from(value)),
        None => fail(format!("there is no axis {name:?}, only horizontal and vertical")),
    });

    let h = host.clone();
    engine.register_fn(
        "play_3d",
        move |_: AudioApi, clip: Dynamic, position: Vec3, volume: Dynamic| {
            let (position, volume) = (finite(position)?, number(&volume)?.clamp(0.0, 10.0));
            let host = &mut *h.borrow_mut();
            let clip = host.sound(&clip)?;
            host.audio.play_clip(host.bus.scene(), clip, position, volume);
            Ok::<_, Box<EvalAltResult>>(())
        },
    );
    let h = host.clone();
    engine.register_fn("play_synth", move |_: AudioApi, preset: &str, position: Vec3| {
        let Some(preset) = SynthPreset::from_name(preset) else {
            let names = SynthPreset::ALL.map(SynthPreset::name).join(", ").to_lowercase();
            return fail(format!("there is no preset {preset:?}, only {names}"));
        };
        let host = &mut *h.borrow_mut();
        host.audio.play_synth(host.bus.scene(), preset, finite(position)?);
        Ok(())
    });
    let h = host.clone();
    engine.register_fn("play", move |_: AudioApi, id: Dynamic| {
        entity_of(&id).map(|id| h.borrow_mut().audio.play_source(id))
    });
    let h = host.clone();
    engine.register_fn("stop", move |_: AudioApi, id: Dynamic| {
        entity_of(&id).map(|id| h.borrow_mut().audio.stop_source(id))
    });
}

fn animation(engine: &mut Engine, host: &Shared) {
    for (name, looped) in [("play", true), ("play_once", false)] {
        let h = host.clone();
        engine.register_fn(name, move |_: AnimationApi, id: Dynamic, clip: &str| {
            h.borrow_mut().play_clip(&id, clip, looped, None)
        });
        let h = host.clone();
        engine.register_fn(name, move |_: AnimationApi, id: Dynamic, clip: &str, fade: Dynamic| {
            let fade = number(&fade)?;
            h.borrow_mut().play_clip(&id, clip, looped, Some(fade))
        });
    }
    let h = host.clone();
    engine.register_fn("stop", move |_: AnimationApi, id: Dynamic| {
        let host = &mut *h.borrow_mut();
        let animator = host.animator(&id)?;
        host.animations.play(animator, None, true, None);
        Ok::<_, Box<EvalAltResult>>(())
    });
    let h = host.clone();
    engine.register_fn("set_speed", move |_: AnimationApi, id: Dynamic, speed: Dynamic| {
        let speed = number(&speed)?;
        if !speed.is_finite() {
            return fail("this speed is not finite");
        }
        let host = &mut *h.borrow_mut();
        let animator = host.animator(&id)?;
        let speed = speed.clamp(-Animator::MAX_SPEED, Animator::MAX_SPEED);
        host.animations.set_speed(animator, speed);
        Ok(())
    });
    // The name of the clip, or nothing at the end of one that plays once.
    let h = host.clone();
    engine.register_fn("playing", move |_: AnimationApi, id: Dynamic| {
        let host = &mut *h.borrow_mut();
        let animator = host.animator(&id)?;
        let clip = host.animations.playing(animator).and_then(|clip| {
            Some(host.animations.rig(animator)?.clips.get(clip as usize)?.name.clone())
        });
        Ok::<_, Box<EvalAltResult>>(clip.unwrap_or_default())
    });
    let h = host.clone();
    engine.register_fn("time", move |_: AnimationApi, id: Dynamic| {
        let host = &mut *h.borrow_mut();
        let animator = host.animator(&id)?;
        let time = host.animations.time(animator).unwrap_or_default();
        Ok::<_, Box<EvalAltResult>>(FLOAT::from(time))
    });
    // Parameters of a blend tree and shapes, both by name.
    let h = host.clone();
    engine.register_fn(
        "set",
        move |_: AnimationApi, id: Dynamic, parameter: &str, value: Dynamic| {
            let value = finite_number(&value)?;
            let host = &mut *h.borrow_mut();
            let animator = host.animator(&id)?;
            if host.animations.set_parameter(animator, parameter, value) {
                return Ok(());
            }
            let tree = host.bus.scene().blend_tree(animator);
            let names: Vec<_> =
                tree.iter().flat_map(|t| &t.parameters).map(|p| p.name.as_str()).collect();
            fail(format!("there is no parameter {parameter:?}, only: {}", names.join(", ")))
        },
    );
    let h = host.clone();
    engine.register_fn("get", move |_: AnimationApi, id: Dynamic, parameter: &str| {
        let host = &mut *h.borrow_mut();
        let animator = host.animator(&id)?;
        match host.animations.parameter(animator, parameter) {
            Some(value) => Ok(FLOAT::from(value)),
            None => fail(format!("there is no parameter {parameter:?}")),
        }
    });
    let h = host.clone();
    engine.register_fn(
        "set_shape",
        move |_: AnimationApi, id: Dynamic, shape: &str, weight: Dynamic| {
            let weight = finite_number(&weight)?.clamp(-Morphs::MOST, Morphs::MOST);
            let host = &mut *h.borrow_mut();
            let animator = host.animator(&id)?;
            if host.animations.set_morph(animator, shape, weight) {
                return Ok(());
            }
            let rig = host.animations.rig(animator);
            let names: Vec<_> =
                rig.iter().flat_map(|r| &r.morphs).map(|m| m.name.as_str()).collect();
            fail(format!("there is no shape {shape:?}, only: {}", names.join(", ")))
        },
    );
    let h = host.clone();
    engine.register_fn("shape", move |_: AnimationApi, id: Dynamic, shape: &str| {
        let host = &mut *h.borrow_mut();
        let animator = host.animator(&id)?;
        match host.animations.morph(animator, shape) {
            Some(weight) => Ok(FLOAT::from(weight)),
            None => fail(format!("there is no shape {shape:?}")),
        }
    });
    // How much an entity pulls the bone that it is set to.
    let h = host.clone();
    engine.register_fn("set_pull", move |_: AnimationApi, id: Dynamic, weight: Dynamic| {
        let (id, weight) = (entity_of(&id)?, finite_number(&weight)?);
        let host = &mut *h.borrow_mut();
        host.animations.sync(&host.bus);
        if host.animations.set_pull(id, weight) {
            return Ok(());
        }
        fail(format!("entity {id} pulls no bone"))
    });
    // Where a bone is in the world, for effects and things that are held.
    let h = host.clone();
    engine.register_fn("bone", move |_: AnimationApi, id: Dynamic, name: &str| {
        let host = &mut *h.borrow_mut();
        let animator = host.animator(&id)?;
        let bones = host.animations.rig(animator).map(|rig| rig.bones.as_slice());
        let Some(bone) = bones.unwrap_or_default().iter().position(|b| b.name == name) else {
            return fail(format!("there is no bone {name:?}"));
        };
        let place = host.animations.bone_now(host.bus.scene(), animator, bone);
        match place.zip(host.bus.scene().current_transform(animator)) {
            Some((bone, world)) => finite((world * bone).translation.into()),
            None => fail("this animator does not play"),
        }
    });
}

fn scene_and_log(engine: &mut Engine, host: &Shared) {
    // A simple shape that falls, or any entity as an object map.
    let h = host.clone();
    engine.register_fn("spawn", move |_: SceneApi, shape: &str, position: Vec3| {
        let Some(primitive) =
            Primitive::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(shape))
        else {
            let names = Primitive::ALL.map(Primitive::name).join(", ").to_lowercase();
            return fail(format!("there is no shape {shape:?}, only {names}"));
        };
        let entity = EntityDesc::mesh(primitive, Material::default())
            .at(Transform::from_translation(finite(position)?))
            .with_body(Body::default());
        h.borrow_mut().spawn(EngineCommand::spawn(entity))
    });
    let h = host.clone();
    engine.register_fn("spawn", move |_: SceneApi, entity: Map| {
        h.borrow_mut().spawn(EngineCommand::spawn(describe(&entity)?))
    });
    let h = host.clone();
    engine.register_fn("copy", move |_: SceneApi, id: Dynamic, position: Vec3| {
        let (id, position) = (entity_of(&id)?, finite(position)?);
        let mut h = h.borrow_mut();
        let Some(command) = EngineCommand::duplicate(h.bus.scene(), id) else {
            return fail(format!("entity {id} does not exist"));
        };
        let Entity(copy) = h.spawn(command)?;
        let (_, rotation) = h.pose(copy)?;
        h.set_pose(copy, position, rotation)?;
        Ok(Entity(copy))
    });
    let h = host.clone();
    engine.register_fn("despawn", move |_: SceneApi, id: Dynamic| {
        let id = entity_of(&id)?;
        h.borrow_mut().run(EngineCommand::Delete { id }, id.0).map(drop)
    });
    let h = host.clone();
    engine.register_fn("find", move |_: SceneApi, name: &str| {
        let found = find(h.borrow().bus.scene(), name);
        found.map_or(Dynamic::UNIT, |id| Dynamic::from(Entity(id)))
    });
    let h = host.clone();
    engine.register_get("time", move |_: &mut SceneApi| h.borrow().seconds);
    let h = host.clone();
    engine.register_fn("random", move |least: Dynamic, most: Dynamic| {
        let (least, most) = (number(&least)?, number(&most)?);
        let share = h.borrow_mut().random();
        Ok::<_, Box<EvalAltResult>>(FLOAT::from(least) + share * FLOAT::from(most - least))
    });

    for (name, is_error) in [("info", false), ("error", true)] {
        let h = host.clone();
        engine.register_fn(name, move |context: NativeCallContext, _: LogApi, message: Dynamic| {
            // Asks the interpreter, as only it can write vectors and entities out.
            let text = context.call_native_fn::<ImmutableString>("to_string", (message.clone(),));
            let text = text.unwrap_or_else(|_| message.to_string().into());
            h.borrow_mut().note(&text, is_error);
        });
    }
    let h = host.clone();
    engine.on_print(move |text| h.borrow_mut().note(text, false));
    let h = host.clone();
    engine.on_debug(move |text, _, _| h.borrow_mut().note(text, false));
}
