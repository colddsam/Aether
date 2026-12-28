//! The gameplay tools: bodies, sounds, scripts and play mode.

use std::path::{Path, PathBuf};

use aether_core::{
    AudioSource, Body, BodyKind, Character, Collider, CommandBus, CommandSource, EngineCommand,
    EntityId, Joint, LogicGraph, Pins, ScriptId, ScriptSource, SoftBody, Sound, SynthPreset,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::protocol::{AgentReply, AgentResult};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BodyType {
    /// Rigid, moved by gravity, collisions and joints.
    #[default]
    Dynamic,
    /// Rigid and fixed, such as ground and walls.
    Static,
    /// Rigid, moved only by scripts, such as lifts.
    Kinematic,
    /// Cloth for open meshes and jelly for closed ones.
    Soft,
    /// A walking figure that a script steers with `entity.walk(velocity)`.
    Character,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddBodyParams {
    pub entity: EntityId,
    #[serde(default)]
    pub body: BodyType,
    /// In kilograms. Omit it to use the volume at 500 kg per cubic metre (1 kg for soft bodies).
    #[serde(default)]
    pub mass: Option<f32>,
    /// 0 is ice, 1 is rubber.
    #[serde(default)]
    pub friction: Option<f32>,
    /// Bounciness from 0 to 1. Rigid bodies only.
    #[serde(default)]
    pub restitution: Option<f32>,
    /// Shape for collisions of a rigid body. Omit it to fit the mesh automatically: moving
    /// bodies with hollows are split into convex pieces.
    #[serde(default)]
    pub collider: Option<Collider>,
    /// Report what touches it, but let everything through. Rigid bodies only.
    #[serde(default)]
    pub sensor: bool,
    /// Tie it to another body or to the world. Rigid bodies only.
    #[serde(default)]
    pub joint: Option<Joint>,
    /// Which parts of a soft body stay in place.
    #[serde(default)]
    pub pins: Option<Pins>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachSourceParams {
    pub entity: EntityId,
    /// A `.wav` or `.ogg` file: an absolute path, or one relative to the folder of the saved
    /// scene. Its data is saved in the scene.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// A synthesized sound, instead of a file.
    #[serde(default)]
    pub preset: Option<SynthPreset>,
    /// 1 is as loud as the file.
    #[serde(default)]
    pub volume: Option<f32>,
    /// 2 is an octave higher.
    #[serde(default)]
    pub pitch: Option<f32>,
    #[serde(default)]
    pub looped: Option<bool>,
    /// Starts with the scene. Otherwise a script starts it with `audio.play(entity)`.
    #[serde(default)]
    pub autoplay: Option<bool>,
    /// Comes from the entity's position, instead of being equally loud everywhere.
    #[serde(default)]
    pub spatial: Option<bool>,
    /// Full volume up to this distance in metres.
    #[serde(default)]
    pub min_distance: Option<f32>,
    /// Silent from this distance on.
    #[serde(default)]
    pub max_distance: Option<f32>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachScriptParams {
    pub entity: EntityId,
    /// Name of the script, which is also its file in the `scripts` folder beside the saved
    /// scene. If the scene has this script, it is updated for every entity that runs it. Omit
    /// it to update the entity's own script, or to name a new one after the entity.
    #[serde(default)]
    pub name: Option<String>,
    /// Rhai source.
    #[serde(default)]
    pub code: Option<String>,
    /// A graph of nodes, instead of source.
    #[serde(default)]
    pub graph: Option<LogicGraph>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlayAction {
    /// Start, or go on after a pause.
    Play,
    Pause,
    /// Run `frames` ticks of a 60th of a second at once, then pause. Starts the scene if needed.
    StepFrames,
    /// Stop and restore the scene. Only changes of scripts stay.
    Stop,
}

pub const MOST_FRAMES: u32 = 600;

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayParams {
    pub action: PlayAction,
    /// For `step_frames`, from 1 to 600. Omit it for one.
    #[serde(default)]
    pub frames: Option<u32>,
}

impl PlayParams {
    /// The number of ticks to run at once.
    pub fn validated_frames(&self) -> Result<u32, String> {
        match (self.action, self.frames) {
            (PlayAction::StepFrames, frames) => {
                let frames = frames.unwrap_or(1);
                if (1..=MOST_FRAMES).contains(&frames) {
                    Ok(frames)
                } else {
                    Err(format!("frames must be between 1 and {MOST_FRAMES}"))
                }
            }
            (_, Some(_)) => Err("frames is only for step_frames".to_owned()),
            (_, None) => Ok(0),
        }
    }
}

/// A call of one of the gameplay tools that edit the scene.
#[derive(Clone, Debug)]
pub enum GameplayRequest {
    AddBody(AddBodyParams),
    AttachSource(AttachSourceParams),
    AttachScript(AttachScriptParams),
}

/// Answers a gameplay request. `scene_file` is where the open scene was last saved.
pub fn handle(
    bus: &mut CommandBus,
    request: GameplayRequest,
    scene_file: Option<&Path>,
) -> AgentResult {
    let revision = bus.revision();
    let (tool, result) = match request {
        GameplayRequest::AddBody(params) => ("physics_add_body", add_body(bus, params)),
        GameplayRequest::AttachSource(params) => {
            ("audio_attach_source", attach_source(bus, params, scene_file))
        }
        GameplayRequest::AttachScript(params) => ("script_attach", attach_script(bus, params)),
    };
    if let Err(error) = &result
        && bus.revision() == revision
    {
        bus.note(CommandSource::Agent, format!("{tool} failed: {error}"), true);
    }
    let mut reply = result?;
    reply["revision"] = json!(bus.revision());
    if bus.is_playing() {
        reply["note"] = json!("the scene is playing, so stopping it undoes this");
    }
    Ok(AgentReply::Json(reply))
}

fn run(bus: &mut CommandBus, label: &str, commands: Vec<EngineCommand>) -> Result<(), String> {
    let command = EngineCommand::Batch { label: label.to_owned(), commands };
    bus.dispatch(CommandSource::Agent, command).map(drop).map_err(|e| e.to_string())
}

fn exists(bus: &CommandBus, id: EntityId) -> Result<(), String> {
    if bus.scene().contains(id) { Ok(()) } else { Err(format!("entity {id} does not exist")) }
}

fn add_body(bus: &mut CommandBus, params: AddBodyParams) -> Result<Value, String> {
    let id = params.entity;
    exists(bus, id)?;
    let scene = bus.scene();
    let kind = match params.body {
        BodyType::Dynamic => Some(BodyKind::Dynamic),
        BodyType::Static => Some(BodyKind::Static),
        BodyType::Kinematic => Some(BodyKind::Kinematic),
        BodyType::Soft | BodyType::Character => None,
    };
    if kind.is_none()
        && (params.collider.is_some()
            || params.joint.is_some()
            || params.restitution.is_some()
            || params.sensor)
    {
        return Err("collider, joint, restitution and sensor are only for rigid bodies".to_owned());
    }
    if params.pins.is_some() && params.body != BodyType::Soft {
        return Err("pins are only for soft bodies".to_owned());
    }
    if params.body == BodyType::Soft && !scene.has_mesh(id) {
        return Err(format!("entity {id} has no mesh that could bend"));
    }
    if params.body == BodyType::Character && params.friction.is_some() {
        return Err("friction is not for characters".to_owned());
    }
    let mut commands = Vec::new();
    // It becomes one kind of body and stops being another.
    let body = kind.map(|kind| {
        let default = Body::default();
        let friction = params.friction.unwrap_or(default.friction);
        Body {
            kind,
            mass: params.mass,
            friction,
            static_friction: (friction * 1.2).max(friction),
            restitution: params.restitution.unwrap_or(default.restitution),
            collider: params.collider.unwrap_or_default(),
            sensor: params.sensor,
            ..default
        }
    });
    let soft = (params.body == BodyType::Soft).then(|| {
        let default = SoftBody::default();
        SoftBody {
            mass: params.mass.unwrap_or(default.mass),
            friction: params.friction.unwrap_or(default.friction),
            pins: params.pins.unwrap_or_default(),
            ..default
        }
    });
    let character = (params.body == BodyType::Character).then(|| {
        let default = Character::default();
        Character { push_mass: params.mass.unwrap_or(default.push_mass), ..default }
    });
    if scene.soft_body(id).is_some() || soft.is_some() {
        commands.push(EngineCommand::SetSoftBody { id, soft_body: soft });
    }
    if scene.character(id).is_some() || character.is_some() {
        commands.push(EngineCommand::SetCharacter { id, character });
    }
    if scene.body(id).is_some() || body.is_some() {
        commands.push(EngineCommand::SetBody { id, body });
    }
    if let Some(joint) = params.joint {
        commands.push(EngineCommand::SetJoint { id, joint: Some(joint) });
    } else if kind.is_none() && scene.joint(id).is_some() {
        commands.push(EngineCommand::SetJoint { id, joint: None });
    }
    run(bus, &format!("Add body to {id}"), commands)?;
    let scene = bus.scene();
    Ok(json!({
        "entity": id,
        "body": scene.body(id),
        "soft_body": scene.soft_body(id),
        "character": scene.character(id),
        "joint": scene.joint(id),
    }))
}

fn attach_source(
    bus: &mut CommandBus,
    params: AttachSourceParams,
    scene_file: Option<&Path>,
) -> Result<Value, String> {
    let id = params.entity;
    exists(bus, id)?;
    let mut commands = Vec::new();
    let mut source = bus.scene().audio_source(id).unwrap_or_default();
    match (&params.path, params.preset) {
        (Some(_), Some(_)) => return Err("give either path or preset, not both".to_owned()),
        (Some(path), None) => {
            let path = crate::render::locate(path, scene_file, &["wav", "ogg"])?;
            let data = std::fs::read(&path)
                .map_err(|e| format!("could not read {}: {e}", path.display()))?;
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let (add, clip) = aether_audio::add_file(bus.scene(), &name, data)?;
            commands.extend(add);
            source.sound = Sound::Clip { clip };
        }
        (None, Some(preset)) => source.sound = Sound::Synth { preset },
        (None, None) if bus.scene().audio_source(id).is_none() => {
            return Err("give the path of a file or a preset".to_owned());
        }
        (None, None) => {}
    }
    let set = |value: &mut f32, new: Option<f32>| *value = new.unwrap_or(*value);
    set(&mut source.volume, params.volume);
    set(&mut source.pitch, params.pitch);
    set(&mut source.min_distance, params.min_distance);
    set(&mut source.max_distance, params.max_distance);
    source.looped = params.looped.unwrap_or(source.looped);
    source.autoplay = params.autoplay.unwrap_or(source.autoplay);
    source.spatial = params.spatial.unwrap_or(source.spatial);
    commands.push(EngineCommand::SetAudioSource { id, audio_source: Some(source) });
    run(bus, &format!("Add sound to {id}"), commands)?;
    let source: Option<AudioSource> = bus.scene().audio_source(id);
    Ok(json!({ "entity": id, "audio_source": source }))
}

fn attach_script(bus: &mut CommandBus, params: AttachScriptParams) -> Result<Value, String> {
    let id = params.entity;
    exists(bus, id)?;
    let scene = bus.scene();
    let source = match (params.code, params.graph) {
        (Some(_), Some(_)) => return Err("give either code or graph, not both".to_owned()),
        (Some(code), None) => Some(ScriptSource::code(code)),
        (None, Some(graph)) => Some(ScriptSource::graph(graph)),
        (None, None) => None,
    };
    if let Some(source) = &source {
        aether_script::check(source).map_err(|e| format!("nothing was changed: {e}"))?;
    }
    let named = |name: &str| {
        scene.scripts().find(|(_, s)| s.name.eq_ignore_ascii_case(name)).map(|(id, _)| id)
    };
    let existing = match &params.name {
        Some(name) => named(name),
        None => scene.script(id),
    };
    let mut commands = Vec::new();
    let script = match (existing, source) {
        (Some(script), source) => {
            commands
                .extend(source.map(|source| EngineCommand::SetScriptSource { id: script, source }));
            script
        }
        (None, None) => return Err("give the code or the graph of the new script".to_owned()),
        (None, Some(source)) => {
            let script = ScriptId(scene.next_asset_id());
            let name = params.name.unwrap_or_else(|| {
                let entity = scene.name(id).map(|n| (*n).to_owned()).unwrap_or_default();
                let usable = aether_core::check_script_name(&entity).is_ok();
                let base = if usable { entity } else { "Script".to_owned() };
                let mut name = base.clone();
                let mut number = 2;
                while named(&name).is_some() {
                    name = format!("{base} {number}");
                    number += 1;
                }
                name
            });
            commands.push(EngineCommand::AddScript { id: Some(script), name, source });
            script
        }
    };
    if scene.script(id) != Some(script) {
        commands.push(EngineCommand::SetScript { id, script: Some(script) });
    }
    if !commands.is_empty() {
        run(bus, &format!("Attach script to {id}"), commands)?;
    }
    let name = bus.scene().script_asset(script).map(|s| s.name.clone());
    Ok(json!({ "entity": id, "script": script, "name": name }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::{EntityDesc, Material, Primitive};

    fn bus() -> (CommandBus, EntityId) {
        let mut bus = CommandBus::default();
        let cube = EntityDesc::mesh(Primitive::Cube, Material::default());
        let report = bus.dispatch(CommandSource::Editor, EngineCommand::spawn(cube)).unwrap();
        (bus, report.created[0])
    }

    fn call(bus: &mut CommandBus, request: GameplayRequest) -> Result<Value, String> {
        match handle(bus, request, None)? {
            AgentReply::Json(value) => Ok(value),
            AgentReply::Image(_) => panic!("expected JSON"),
        }
    }

    fn body(bus: &mut CommandBus, params: Value) -> Result<Value, String> {
        call(bus, GameplayRequest::AddBody(serde_json::from_value(params).unwrap()))
    }

    #[test]
    fn bodies_replace_each_other_in_one_step() {
        let (mut bus, id) = bus();
        let joint = json!({"kind": {"type": "spherical"}, "anchor": [0, 1, 0]});
        let rigid = json!({"entity": id, "mass": 3.0, "friction": 0.9, "joint": joint});
        let reply = body(&mut bus, rigid).unwrap();
        assert_eq!(
            (&reply["body"]["mass"], &reply["body"]["kind"]),
            (&json!(3.0), &json!("dynamic"))
        );
        assert_eq!(bus.undo_depth(), 2);
        let soft = json!({"entity": id, "body": "soft", "pins": {"type": "corners"}});
        let reply = body(&mut bus, soft).unwrap();
        assert!(reply["body"].is_null() && reply["joint"].is_null());
        assert_eq!(reply["soft_body"]["pins"]["type"], "corners");
        let error = body(&mut bus, json!({"entity": id, "body": "soft", "sensor": true}));
        assert!(error.unwrap_err().contains("rigid"));
        assert!(body(&mut bus, json!({"entity": 99})).is_err());
        assert!(bus.log().iter().last().unwrap().is_error);
    }

    #[test]
    fn sources_come_from_files_or_presets() {
        let (mut bus, id) = bus();
        let attach = |bus: &mut CommandBus, params: Value| {
            call(bus, GameplayRequest::AttachSource(serde_json::from_value(params).unwrap()))
        };
        assert!(attach(&mut bus, json!({"entity": id})).is_err());
        let error = attach(&mut bus, json!({"entity": id, "path": "\\\\server\\share\\a.wav"}));
        assert!(error.unwrap_err().contains("network"));
        let reply = attach(&mut bus, json!({"entity": id, "preset": "engine", "looped": true}));
        assert_eq!(reply.unwrap()["audio_source"]["looped"], true);
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../aether_audio/tests/tone.ogg");
        let reply = attach(&mut bus, json!({"entity": id, "path": path, "volume": 0.5})).unwrap();
        assert_eq!(reply["audio_source"]["sound"]["type"], "clip");
        assert_eq!(reply["audio_source"]["looped"], true, "the rest stays");
        assert_eq!(bus.scene().sounds().count(), 1);
    }

    #[test]
    fn scripts_are_checked_before_they_are_attached() {
        let (mut bus, id) = bus();
        let attach = |bus: &mut CommandBus, params: Value| {
            call(bus, GameplayRequest::AttachScript(serde_json::from_value(params).unwrap()))
        };
        let error = attach(&mut bus, json!({"entity": id, "code": "fn on_start() {\n let }"}));
        assert!(error.unwrap_err().contains("line 2"));
        assert_eq!(bus.scene().scripts().count(), 0);
        let reply = attach(&mut bus, json!({"entity": id, "code": "let a = 1;"})).unwrap();
        assert_eq!(reply["name"], "Cube");
        let graph = json!({"nodes": [{"id": 1, "kind": {"type": "on_start"}}]});
        attach(&mut bus, json!({"entity": id, "graph": graph})).unwrap();
        assert_eq!(bus.scene().scripts().count(), 1, "its own script was updated");
        attach(&mut bus, json!({"entity": id, "name": "Other", "code": ""})).unwrap();
        attach(&mut bus, json!({"entity": id, "name": "cube"})).unwrap();
        assert_eq!(bus.scene().script(id), bus.scene().scripts().next().map(|(id, _)| id));
        assert!(attach(&mut bus, json!({"entity": id, "name": "Third"})).is_err());
    }
}
