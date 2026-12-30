//! Compiles the scripts of a scene and runs them for its entities.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use aether_animation::Animations;
use aether_audio::Audio;
use aether_core::{CommandBus, CommandSource, EntityId, ScriptId, ScriptSource};
use aether_physics::{Physics, TICK, Touch};
use aether_platform::Instant;
use rhai::{
    AST, CallFnOptions, Dynamic, Engine, EvalAltResult, FLOAT, FuncArgs, Map, Position, Scope,
};

use crate::api::{DebugRay, Entity, Hit, Shared, engine};
use crate::input::Input;
use crate::variables::declarations;
use crate::visual_graph;

/// What is wrong with a script, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    /// Counted from 1, if known.
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

/// How the latest version of a script fares.
#[derive(Clone, Debug, Default)]
pub struct ScriptStatus {
    /// Why it cannot run. While playing, the version before it goes on.
    pub compile_error: Option<ScriptError>,
    /// Why an entity stopped running it.
    pub runtime_error: Option<ScriptError>,
    /// Time it took to compile.
    pub milliseconds: f32,
    /// How often it was compiled.
    pub version: u32,
    /// The Rhai source that a graph turned into.
    pub generated: Option<Arc<str>>,
}

#[derive(Clone, Copy, Default)]
struct Hooks {
    start: bool,
    update: bool,
    collision: bool,
    key: bool,
}

struct Program {
    name: String,
    /// Kept, so that no other source can get the same address.
    source: ScriptSource,
    /// The latest version without errors.
    working: Option<Working>,
    status: ScriptStatus,
}

#[derive(Clone)]
struct Working {
    ast: Rc<AST>,
    hooks: Hooks,
    version: u32,
    /// Its global variables with the text that says what they start with.
    declarations: Rc<BTreeMap<String, String>>,
}

struct Instance {
    script: ScriptId,
    /// The version that `state` fits.
    version: u32,
    /// The script's global variables; functions reach them with `this`.
    state: Dynamic,
    declarations: Rc<BTreeMap<String, String>>,
    started: bool,
    /// Set after an error, until the script changes.
    stopped: bool,
}

/// Runs the scripts of a scene.
pub struct Scripts {
    engine: Engine,
    host: Shared,
    programs: BTreeMap<ScriptId, Program>,
    instances: BTreeMap<EntityId, Instance>,
    checked: Option<u64>,
    followed: Option<u64>,
    is_playing: bool,
    ids: Vec<EntityId>,
}

impl Default for Scripts {
    fn default() -> Self {
        let host = Shared::default();
        Self {
            engine: engine(&host),
            host,
            programs: BTreeMap::new(),
            instances: BTreeMap::new(),
            checked: None,
            followed: None,
            is_playing: false,
            ids: Vec::new(),
        }
    }
}

fn place(position: Position) -> (Option<usize>, Option<usize>) {
    (position.line(), position.position())
}

fn runtime_error(mut error: EvalAltResult, state: &Dynamic) -> ScriptError {
    // The innermost error is the one that says what happened.
    while let EvalAltResult::ErrorInFunctionCall(_, _, inner, _) = error {
        error = *inner;
    }
    let (line, column) = place(error.take_position());
    let mut message = match &error {
        EvalAltResult::ErrorTooManyOperations(_) => {
            "it ran too long, so it was stopped; is there a loop that never ends?".to_owned()
        }
        EvalAltResult::ErrorStackOverflow(_) => "functions call each other too deeply".to_owned(),
        EvalAltResult::ErrorRuntime(value, _) => value.to_string(),
        other => other.to_string(),
    };
    if let EvalAltResult::ErrorVariableNotFound(name, _) = &error
        && state.read_lock::<Map>().is_some_and(|map| map.contains_key(name.as_str()))
    {
        message = format!("functions use the script's variable {name} as this.{name}");
    }
    ScriptError { line, column, message }
}

impl Scripts {
    /// How each script fares, for the editor.
    pub fn status(&self, id: ScriptId) -> Option<&ScriptStatus> {
        self.programs.get(&id).map(|p| &p.status)
    }

    /// The value of a script's variable, as text.
    pub fn variable(&self, id: EntityId, name: &str) -> Option<String> {
        let map = self.instances.get(&id)?.state.read_lock::<Map>()?;
        map.get(name).map(ToString::to_string)
    }

    pub fn start(&mut self, bus: &mut CommandBus) {
        self.instances.clear();
        self.followed = None;
        self.is_playing = true;
        let mut host = self.host.borrow_mut();
        host.seconds = 0.0;
        // The same for every start, so that runs can be repeated.
        host.random = 0x9E37_79B9_7F4A_7C15;
        host.input.clear();
        drop(host);
        self.programs.values_mut().for_each(|p| p.status.runtime_error = None);
        self.check(bus);
    }

    pub fn stop(&mut self) {
        self.host.borrow_mut().rays.clear();
        self.is_playing = false;
        self.instances.clear();
    }

    /// Compiles scripts that changed. Costs next to nothing if none did, so call it often.
    pub fn check(&mut self, bus: &mut CommandBus) {
        if self.checked == Some(bus.edits()) {
            return;
        }
        self.checked = Some(bus.edits());
        self.programs.retain(|id, _| bus.scene().script_asset(*id).is_some());
        let mut notes = Vec::new();
        for (id, asset) in bus.scene().scripts() {
            let old = self.programs.remove(&id);
            if let Some(mut old) = old {
                if old.source.address() == asset.source.address() {
                    old.name.clone_from(&asset.name);
                    self.programs.insert(id, old);
                    continue;
                }
                let failed = old.status.compile_error.is_some();
                let program = self.compile(&asset.name, &asset.source, Some(old));
                let status = &program.status;
                let name = &program.name;
                match &status.compile_error {
                    Some(error) if self.is_playing => notes
                        .push((format!("{name}: {error}. The version before it goes on"), true)),
                    Some(error) => notes.push((format!("{name}: {error}"), true)),
                    None if self.is_playing => {
                        notes.push((
                            format!("{name}: reloaded in {:.1} ms", status.milliseconds),
                            false,
                        ));
                    }
                    None if failed => notes.push((format!("{name}: works again"), false)),
                    None => {}
                }
                self.programs.insert(id, program);
            } else {
                let program = self.compile(&asset.name, &asset.source, None);
                if let Some(error) = &program.status.compile_error {
                    notes.push((format!("{}: {error}", program.name), true));
                }
                self.programs.insert(id, program);
            }
        }
        for (message, is_error) in notes {
            bus.note(CommandSource::Script, message, is_error);
        }
    }

    fn compile(&self, name: &str, source: &ScriptSource, old: Option<Program>) -> Program {
        let start = Instant::now();
        let version = old.as_ref().map_or(0, |p| p.status.version) + 1;
        let mut generated = None;
        let code: Result<Arc<str>, ScriptError> = match source {
            ScriptSource::Code { code } => Ok(code.clone()),
            ScriptSource::Graph { graph } => match visual_graph::compile(graph) {
                Ok(code) => {
                    let code = Arc::<str>::from(code);
                    generated = Some(code.clone());
                    Ok(code)
                }
                Err(message) => Err(ScriptError { line: None, column: None, message }),
            },
        };
        let result = code.and_then(|code| {
            let ast = self.engine.compile(&*code).map_err(|error| {
                let (line, column) = place(error.position());
                ScriptError { line, column, message: error.err_type().to_string() }
            })?;
            let has = |name: &str, count: usize| {
                ast.iter_functions().any(|f| f.name == name && f.params.len() == count)
            };
            let hooks = Hooks {
                start: has("on_start", 0),
                update: has("on_fixed_update", 1),
                collision: has("on_collision_enter", 1),
                key: has("on_key_pressed", 1),
            };
            // A hook that never runs because of its parameters would be hard to find.
            for (name, count, example) in [
                ("on_start", 0, "on_start()"),
                ("on_fixed_update", 1, "on_fixed_update(dt)"),
                ("on_collision_enter", 1, "on_collision_enter(hit)"),
                ("on_key_pressed", 1, "on_key_pressed(key)"),
            ] {
                if ast.iter_functions().any(|f| f.name == name) && !has(name, count) {
                    let message = format!("this function has to be written as {example}");
                    let line = code.lines().position(|l| l.contains(name)).map(|i| i + 1);
                    return Err(ScriptError { line, column: None, message });
                }
            }
            let declarations = Rc::new(declarations(&code));
            Ok(Working { ast: Rc::new(ast), hooks, version, declarations })
        });
        let (working, compile_error) = match result {
            Ok(working) => (Some(working), None),
            Err(error) => (old.and_then(|p| p.working), Some(error)),
        };
        let milliseconds = start.elapsed().as_secs_f32() * 1000.0;
        let status =
            ScriptStatus { compile_error, runtime_error: None, milliseconds, version, generated };
        Program { name: name.to_owned(), source: source.clone(), working, status }
    }

    /// What scripts looked for with rays in the latest tick.
    pub fn rays(&self) -> Vec<DebugRay> {
        self.host.borrow().rays.clone()
    }

    /// Keys that the player holds.
    pub fn input(&mut self, change: impl FnOnce(&mut Input)) {
        change(&mut self.host.borrow_mut().input);
    }

    /// Runs one tick. Call it before the physics tick, with what touched in the last one.
    pub fn tick(
        &mut self,
        bus: &mut CommandBus,
        physics: &mut Physics,
        animations: &mut Animations,
        audio: &mut Audio,
        touches: &[Touch],
    ) {
        self.check(bus);
        self.follow(bus);
        if self.instances.is_empty() {
            let mut host = self.host.borrow_mut();
            host.input.take_pressed();
            host.seconds += f64::from(TICK);
            return;
        }
        let pressed = {
            let mut host = self.host.borrow_mut();
            // Scripts cannot borrow, so they get everything for the time being.
            std::mem::swap(&mut host.bus, bus);
            std::mem::swap(&mut host.physics, physics);
            std::mem::swap(&mut host.audio, audio);
            std::mem::swap(&mut host.animations, animations);
            host.rays.clear();
            host.moved_parent = false;
            (host.moved, host.messages, host.spawned) = (false, 0, 0);
            host.input.take_pressed()
        };
        let mut ids = std::mem::take(&mut self.ids);
        ids.clear();
        ids.extend(self.instances.keys());
        for &id in &ids {
            // A script that ran before may have removed it.
            if self.host.borrow().bus.scene().contains(id) {
                self.run(id, &pressed, touches);
            }
        }
        self.ids = ids;

        let mut host = self.host.borrow_mut();
        let host = &mut *host;
        host.seconds += f64::from(TICK);
        if host.moved {
            // Brings what hangs on moved entities up to date. This cannot fail while playing.
            let _ = host.bus.simulate(|_| {});
            if host.moved_parent {
                host.physics.sync_moved(host.bus.scene());
            }
        }
        std::mem::swap(&mut host.bus, bus);
        std::mem::swap(&mut host.physics, physics);
        std::mem::swap(&mut host.audio, audio);
        std::mem::swap(&mut host.animations, animations);
    }

    /// Notices entities that got, changed or lost their script.
    fn follow(&mut self, bus: &CommandBus) {
        if self.followed == Some(bus.edits()) {
            return;
        }
        self.followed = Some(bus.edits());
        let scene = bus.scene();
        self.instances.retain(|&id, instance| scene.script(id) == Some(instance.script));
        scene.collect_with::<ScriptId>(&mut self.ids);
        for &id in &self.ids {
            if let Some(script) = scene.script(id) {
                self.instances.entry(id).or_insert_with(|| Instance {
                    script,
                    version: 0,
                    state: Map::new().into(),
                    declarations: Rc::default(),
                    started: false,
                    stopped: false,
                });
            }
        }
    }

    fn run(&mut self, id: EntityId, pressed: &[String], touches: &[Touch]) {
        let Some(instance) = self.instances.get_mut(&id) else { return };
        let Some(program) = self.programs.get_mut(&instance.script) else { return };
        let Some(working) = program.working.clone() else { return };
        {
            let mut host = self.host.borrow_mut();
            host.current = id;
            host.name.clone_from(&program.name);
        }
        let result = run(&self.engine, &self.host, instance, &working, pressed, touches, id);
        if let Err((error, function)) = result {
            let mut error = runtime_error(*error, &instance.state);
            if error.line.is_none() && !function.is_empty() {
                let code = match &program.source {
                    ScriptSource::Code { code } => Some(&**code),
                    ScriptSource::Graph { .. } => program.status.generated.as_deref(),
                };
                let header = format!("fn {function}");
                let line = code.and_then(|c| c.lines().position(|l| l.contains(&header)));
                error.line = line.map(|i| i + 1);
            }
            instance.stopped = true;
            let mut host = self.host.borrow_mut();
            let name = host.bus.scene().name(id).map(|n| (*n).to_owned()).unwrap_or_default();
            // Not counted as output of the script, so it always shows.
            let message = format!(
                "{}: {error}. {name} (entity {id}) stopped until the script changes",
                program.name
            );
            host.bus.note(CommandSource::Script, message, true);
            program.status.runtime_error = Some(error);
        }
    }
}

/// An error comes with the function that the engine called.
type Outcome = Result<(), (Box<EvalAltResult>, &'static str)>;

fn run(
    engine: &Engine,
    host: &Shared,
    instance: &mut Instance,
    working: &Working,
    pressed: &[String],
    touches: &[Touch],
    id: EntityId,
) -> Outcome {
    if instance.version != working.version {
        instance.version = working.version;
        instance.stopped = false;
        renew(engine, instance, working)?;
    }
    if instance.stopped {
        return Ok(());
    }
    let exists = || host.borrow().bus.scene().contains(id);
    let hooks = working.hooks;
    if !std::mem::replace(&mut instance.started, true) && hooks.start {
        call(engine, instance, working, "on_start", ())?;
    }
    if hooks.key {
        for key in pressed {
            if exists() {
                call(engine, instance, working, "on_key_pressed", (key.clone(),))?;
            }
        }
    }
    if hooks.collision {
        for touch in touches.iter().filter(|t| t.entities.contains(&id)) {
            if !exists() {
                break;
            }
            let is_first = touch.entities[0] == id;
            let hit = Hit {
                hit: true,
                other: Entity(touch.entities[usize::from(is_first)]),
                point: touch.point,
                // Away from the other body.
                normal: if is_first { -touch.normal } else { touch.normal },
                distance: 0.0,
                impulse: touch.impulse,
            };
            call(engine, instance, working, "on_collision_enter", (hit,))?;
        }
    }
    if hooks.update && exists() {
        call(engine, instance, working, "on_fixed_update", (FLOAT::from(TICK),))?;
    }
    Ok(())
}

/// Runs the part of a script outside its functions. Variables keep their values, unless the
/// script now starts them with something else.
fn renew(engine: &Engine, instance: &mut Instance, working: &Working) -> Outcome {
    let mut scope = Scope::new();
    engine.run_ast_with_scope(&mut scope, &working.ast).map_err(|e| (e, ""))?;
    let mut old = std::mem::take(&mut instance.state).try_cast::<Map>().unwrap_or_default();
    let mut state = Map::new();
    for (name, _, value) in scope.iter() {
        let is_same = instance.declarations.contains_key(name)
            && instance.declarations.get(name) == working.declarations.get(name);
        let kept = old.remove(name).filter(|_| is_same);
        state.insert(name.into(), kept.unwrap_or(value));
    }
    // Variables that functions added are kept as well.
    old.retain(|name, _| !instance.declarations.contains_key(name.as_str()));
    state.extend(old);
    instance.state = state.into();
    instance.declarations = working.declarations.clone();
    Ok(())
}

fn call(
    engine: &Engine,
    instance: &mut Instance,
    working: &Working,
    name: &'static str,
    arguments: impl FuncArgs,
) -> Outcome {
    let options = CallFnOptions::new().eval_ast(false).bind_this_ptr(&mut instance.state);
    let mut scope = Scope::new();
    engine
        .call_fn_with_options::<Dynamic>(options, &mut scope, &working.ast, name, arguments)
        .map(drop)
        .map_err(|error| (error, name))
}

/// What is wrong with a script, if anything, without running it.
pub fn check(source: &ScriptSource) -> Result<(), ScriptError> {
    let program = Scripts::default().compile("", source, None);
    program.status.compile_error.map_or(Ok(()), Err)
}
