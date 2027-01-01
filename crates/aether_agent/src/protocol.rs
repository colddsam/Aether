//! Parameters and results of the MCP tools, independent of any transport.

use aether_core::{CommandBus, CommandSource, EngineCommand, EntityId};
use schemars::JsonSchema;
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use crate::inspect::{self, InspectParams};

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MutateParams {
    /// Commands to run in order.
    #[serde(deserialize_with = "known_commands")]
    pub commands: Vec<EngineCommand>,
    /// Name of the undo step when several commands are combined.
    #[serde(default)]
    pub label: Option<String>,
    /// The `command_version` that the commands were written for, as scene_inspect reports it. An
    /// older editor then refuses them instead of leaving out what it does not know.
    #[serde(default)]
    pub command_version: Option<u32>,
}

/// Tells which version refused a command, as it may have come with a later one.
fn known_commands<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<EngineCommand>, D::Error> {
    Vec::deserialize(from).map_err(|error| {
        let version = EngineCommand::VERSION;
        D::Error::custom(format!("{error}; this editor has commands of version {version}"))
    })
}

impl MutateParams {
    /// True if this replaces the whole scene.
    pub fn loads_scene(&self) -> bool {
        matches!(self.commands.as_slice(), [EngineCommand::LoadScene { .. }])
    }
}

/// A temporary viewpoint; the user's own camera does not move.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptureCamera {
    /// Eye position, `[x, y, z]`.
    pub position: [f32; 3],
    /// Point to look at, `[x, y, z]`.
    pub target: [f32; 3],
    /// Vertical field of view in degrees (default 50).
    #[serde(default)]
    pub fov_y_degrees: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CaptureParams {
    /// Image width in pixels, 16 to 4096 (default 1280).
    pub width: Option<u32>,
    /// Image height in pixels, 16 to 4096 (default 720).
    pub height: Option<u32>,
    /// Look from a scene camera entity.
    pub camera_entity: Option<EntityId>,
    /// Look from an explicit viewpoint. Without either, the editor's current view is used.
    pub camera: Option<CaptureCamera>,
    /// Draw the ground grid (default false).
    pub show_grid: bool,
}

impl CaptureParams {
    /// Checks everything that does not need the scene and fills in the default size.
    pub fn validated_size(&self) -> Result<[u32; 2], String> {
        let size = [self.width.unwrap_or(1280), self.height.unwrap_or(720)];
        if size.iter().any(|s| !(16..=4096).contains(s)) {
            return Err("width and height must be between 16 and 4096".to_owned());
        }
        if self.camera.is_some() && self.camera_entity.is_some() {
            return Err("give either camera or camera_entity, not both".to_owned());
        }
        if let Some(camera) = &self.camera {
            if !camera.position.iter().chain(&camera.target).all(|v| v.is_finite()) {
                return Err("camera coordinates must be finite".to_owned());
            }
            if camera.position == camera.target {
                return Err("camera position and target must differ".to_owned());
            }
            if camera.fov_y_degrees.is_some_and(|f| !(1.0..=170.0).contains(&f)) {
                return Err("fov_y_degrees must be between 1 and 170".to_owned());
            }
        }
        Ok(size)
    }
}

#[derive(Clone, Debug)]
pub enum AgentRequest {
    Inspect(InspectParams),
    Mutate(MutateParams),
    Capture(CaptureParams),
    #[cfg(not(target_arch = "wasm32"))]
    Studio(crate::studio::StudioRequest),
    #[cfg(not(target_arch = "wasm32"))]
    Files(crate::files::FilesRequest),
    #[cfg(not(target_arch = "wasm32"))]
    Render(crate::render::RenderRequest),
    #[cfg(not(target_arch = "wasm32"))]
    Gameplay(crate::gameplay::GameplayRequest),
    #[cfg(not(target_arch = "wasm32"))]
    Play(crate::gameplay::PlayParams),
    #[cfg(not(target_arch = "wasm32"))]
    Lab(crate::lab::LabRequest),
    #[cfg(not(target_arch = "wasm32"))]
    Links(crate::links::LinksRequest),
}

/// RGBA pixels of a finished capture.
#[derive(Clone, Debug)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug)]
pub enum AgentReply {
    Json(Value),
    Image(CapturedImage),
    /// Work that goes on in the background.
    #[cfg(not(target_arch = "wasm32"))]
    Job(aether_vm::lab::Job),
}

pub type AgentResult = Result<AgentReply, String>;

#[derive(Serialize)]
struct MutateReply {
    created: Vec<EntityId>,
    revision: u64,
}

/// Answers a `scene_inspect` request.
pub fn handle_inspect(bus: &mut CommandBus, params: &InspectParams) -> AgentResult {
    let result = inspect::inspect(bus, params);
    if let Err(error) = &result {
        bus.note(CommandSource::Agent, format!("scene_inspect failed: {error}"), true);
    } else {
        bus.note(CommandSource::Agent, "scene_inspect", false);
    }
    result.map(AgentReply::Json)
}

/// Runs a `scene_mutate` request through the command bus. All commands succeed or none does.
pub fn handle_mutate(bus: &mut CommandBus, params: MutateParams) -> AgentResult {
    if params.loads_scene() && bus.is_dirty() {
        // Loading clears the undo history, so the user could not get their work back.
        return Err("the open scene has unsaved changes; ask the user to save it first".to_owned());
    }
    let MutateParams { mut commands, label, command_version } = params;
    if let Some(wanted) = command_version.filter(|v| *v > EngineCommand::VERSION) {
        return Err(format!(
            "these commands are for version {wanted}, but this editor only has version {}; \
             nothing was changed",
            EngineCommand::VERSION
        ));
    }
    let command = match commands.len() {
        0 => return Err("commands must not be empty".to_owned()),
        1 => commands.remove(0),
        n => EngineCommand::Batch {
            label: label
                .filter(|l| !l.trim().is_empty())
                .unwrap_or_else(|| format!("{n} agent edits")),
            commands,
        },
    };
    let report = bus.dispatch(CommandSource::Agent, command).map_err(|e| e.to_string())?;
    let reply = MutateReply { created: report.created, revision: bus.revision() };
    Ok(AgentReply::Json(json!(reply)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::{EntityDesc, SceneDocument};

    #[test]
    fn agents_cannot_discard_unsaved_work() {
        let mut bus = CommandBus::default();
        let load = || MutateParams {
            commands: vec![EngineCommand::LoadScene { scene: SceneDocument::empty("New") }],
            label: None,
            command_version: None,
        };
        bus.dispatch(CommandSource::Editor, EngineCommand::spawn(EntityDesc::empty("Work")))
            .unwrap();
        assert!(handle_mutate(&mut bus, load()).is_err());
        assert_eq!(bus.scene().len(), 1);
        bus.mark_saved();
        assert!(handle_mutate(&mut bus, load()).is_ok());
        assert!(bus.scene().is_empty());
    }
}
