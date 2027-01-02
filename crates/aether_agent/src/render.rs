//! The rendering tools: settings, measurements, and import of Gaussian splats.

use std::path::{Path, PathBuf};

use aether_core::splats::{self, SplatCloud};
use aether_core::{
    CommandBus, CommandSource, DebugView, EngineCommand, EntityId, GiMode, RenderOptions,
    RenderTier, Transform,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::protocol::{AgentReply, AgentResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TierChoice {
    /// The one that suits the graphics device.
    Auto,
    Tier0,
    Tier1,
    Tier2,
}

impl TierChoice {
    fn tier(self) -> Option<RenderTier> {
        match self {
            Self::Auto => None,
            Self::Tier0 => Some(RenderTier::Tier0),
            Self::Tier1 => Some(RenderTier::Tier1),
            Self::Tier2 => Some(RenderTier::Tier2),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SetConfigParams {
    /// `tier0` works everywhere, `tier1` draws with meshlets, `tier2` adds levels of detail,
    /// ReSTIR and fog.
    pub tier: Option<TierChoice>,
    /// What the viewport shows.
    pub debug_view: Option<DebugView>,
    /// How reflected light is computed.
    pub gi_mode: Option<GiMode>,
    /// Density of the scene's fog; 0 turns it off. Unlike the other settings, it can be undone.
    pub volumetric_density: Option<f32>,
    /// Temporal anti-aliasing.
    pub taa: Option<bool>,
    /// Whether exported games use a lower tier and cheaper light on devices that are too weak for
    /// what was chosen (default true). The editor always shows what was chosen.
    pub adapt_to_device: Option<bool>,
    /// Graphics memory in MiB that render_get_stats compares the use with.
    pub memory_budget_mib: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct GetStatsParams {}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportSplatsParams {
    /// A `.ply` or `.splat` file: an absolute path, or one relative to the folder of the saved
    /// scene.
    pub path: PathBuf,
    /// Defaults to the name of the file.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub parent: Option<EntityId>,
    /// Omit it to turn the capture upright: training tools have Y pointing down, which half a
    /// turn about X corrects.
    #[serde(default)]
    pub transform: Option<Transform>,
}

/// A call of one of the rendering tools.
#[derive(Clone, Debug)]
pub enum RenderRequest {
    SetConfig(SetConfigParams),
    GetStats(GetStatsParams),
    ImportSplats(ImportSplatsParams),
}

#[derive(Clone, Debug, Serialize)]
pub struct Named {
    pub name: &'static str,
    #[serde(flatten)]
    pub value: Measure,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    Milliseconds(f32),
    Mib(f32),
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct MeshletCounts {
    pub drawn: u32,
    pub culled: u32,
}

/// What the application measured in recent frames.
#[derive(Clone, Debug, Default, Serialize)]
pub struct RenderReport {
    pub adapter: String,
    pub resolution: [u32; 2],
    /// Time between frames, which waits for the display.
    pub frame_ms: f32,
    /// Mean of the slowest 1% of frames.
    pub slowest_frames_ms: f32,
    /// Time the processor takes to prepare the viewport.
    pub cpu_ms: f32,
    /// Sum over all passes; null if the device cannot measure it.
    pub gpu_ms: Option<f32>,
    pub gpu_passes: Vec<Named>,
    pub draw_calls: u32,
    pub triangles: u64,
    pub instances: u32,
    pub point_lights: u32,
    /// Lights in view that should cast shadows, but for which there was no room.
    pub lights_without_shadow: u32,
    /// Null in Tier 0, which draws whole meshes.
    pub meshlets: Option<MeshletCounts>,
    pub splats: u32,
    /// Those the device has no room for.
    pub splats_left_out: u32,
    /// Whether surfaces that light passes through are sorted in each pixel. If not, this device
    /// can only sort whole objects, so those that cross each other look wrong.
    pub sorts_pixels: bool,
    /// Pixels of such surfaces for which there was no room to sort.
    pub pixels_left_unsorted: u32,
    pub memory_mib: f32,
    pub memory: Vec<Named>,
}

/// Answers a rendering request. `scene_file` is where the open scene was last saved.
pub fn handle(
    bus: &mut CommandBus,
    request: RenderRequest,
    scene_file: Option<&Path>,
    measure: impl FnOnce() -> RenderReport,
) -> AgentResult {
    match request {
        RenderRequest::SetConfig(params) => set_config(bus, &params),
        RenderRequest::GetStats(_) => {
            bus.note(CommandSource::Agent, "render_get_stats", false);
            stats(bus, &measure())
        }
        RenderRequest::ImportSplats(params) => {
            let revision = bus.revision();
            let result = import_splats(bus, params, scene_file);
            if let Err(error) = &result
                && bus.revision() == revision
            {
                let message = format!("render_import_3dgs failed: {error}");
                bus.note(CommandSource::Agent, message, true);
            }
            result
        }
    }
}

fn config(bus: &CommandBus) -> Value {
    let (settings, support) = (bus.render_settings(), bus.render_support());
    json!({
        "tier": bus.render_tier(),
        "tier_is_automatic": settings.tier != Some(bus.render_tier()),
        "best_tier": support.best,
        "debug_view": bus.debug_view(),
        "gi_mode": bus.gi_mode(),
        "volumetric_density": bus.scene().environment().fog.density,
        "taa": settings.taa,
        "adapt_to_device": settings.adapt_to_device,
        "memory_budget_mib": settings.memory_budget,
    })
}

fn set_config(bus: &mut CommandBus, params: &SetConfigParams) -> AgentResult {
    let before = bus.render_settings();
    let result = apply_config(bus, params);
    if let Err(error) = result {
        // All settings change or none does.
        let options = RenderOptions {
            taa: Some(before.taa),
            debug_view: Some(before.debug_view),
            gi: Some(before.gi),
            adapt_to_device: Some(before.adapt_to_device),
            memory_budget: Some(before.memory_budget),
        };
        if bus.render_settings() != before {
            for command in [
                EngineCommand::SetRenderTier { tier: before.tier },
                EngineCommand::SetRenderOptions { options },
            ] {
                bus.dispatch(CommandSource::Agent, command).map_err(|e| e.to_string())?;
            }
        }
        return Err(error);
    }
    let mut reply = config(bus);
    if params.volumetric_density.is_some_and(|d| d > 0.0) && bus.render_tier() != RenderTier::Tier2
    {
        reply["note"] = json!("only Tier 2 shows fog");
    }
    Ok(AgentReply::Json(reply))
}

fn apply_config(bus: &mut CommandBus, params: &SetConfigParams) -> Result<(), String> {
    let run = |bus: &mut CommandBus, command| {
        bus.dispatch(CommandSource::Agent, command).map(drop).map_err(|e| e.to_string())
    };
    if let Some(choice) = params.tier {
        run(bus, EngineCommand::SetRenderTier { tier: choice.tier() })?;
    }
    let options = RenderOptions {
        taa: params.taa,
        debug_view: params.debug_view,
        gi: params.gi_mode,
        adapt_to_device: params.adapt_to_device,
        memory_budget: params.memory_budget_mib,
    };
    if options != RenderOptions::default() {
        run(bus, EngineCommand::SetRenderOptions { options })?;
    }
    if let Some(density) = params.volumetric_density {
        let mut environment = *bus.scene().environment();
        environment.fog.density = density;
        run(bus, EngineCommand::SetEnvironment { environment })?;
    }
    Ok(())
}

fn stats(bus: &CommandBus, report: &RenderReport) -> AgentResult {
    let mut reply = json!(report);
    reply["config"] = config(bus);
    reply["over_memory_budget"] =
        json!(report.memory_mib > bus.render_settings().memory_budget as f32);
    Ok(AgentReply::Json(reply))
}

/// Finds a file with one of the extensions. Only files on this computer are read: opening a network path would send
/// the user's credentials to a server that the agent chose.
pub(crate) fn locate(
    path: &Path,
    scene_file: Option<&Path>,
    extensions: &[&str],
) -> Result<PathBuf, String> {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    if !extensions.contains(&extension.as_str()) {
        return Err(format!("path must name a .{} file", extensions.join(" or .")));
    }
    let text = path.to_string_lossy();
    if text.starts_with(r"\\") || text.starts_with("//") {
        return Err("path must be on this computer, not on a network".to_owned());
    }
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    let folder = scene_file.and_then(Path::parent);
    let folder =
        folder.ok_or("the scene has not been saved yet, so path must be an absolute path")?;
    Ok(folder.join(path))
}

fn import_splats(
    bus: &mut CommandBus,
    params: ImportSplatsParams,
    scene_file: Option<&Path>,
) -> AgentResult {
    let path = locate(&params.path, scene_file, &["ply", "splat"])?;
    let file =
        std::fs::read(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let name = params.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
        path.file_stem().map_or_else(|| "Capture".into(), |s| s.to_string_lossy().into_owned())
    });
    let transform = params.transform.unwrap_or_else(splats::upright);
    let command = splats::import(bus.scene(), &file, &name, transform, params.parent)?;
    let report = bus.dispatch(CommandSource::Agent, command).map_err(|e| e.to_string())?;
    let id = report.created.first().copied().ok_or("nothing was created")?;
    let scene = bus.scene();
    let cloud = report
        .splats
        .first()
        .and_then(|&s| scene.splats().find(|(id, _)| *id == s).map(|(_, asset)| &asset.cloud));
    let bounds = scene.mesh_bounds(id);
    Ok(AgentReply::Json(json!({
        "entity": id,
        "splats": cloud.map_or(0, |c: &SplatCloud| c.splats().len()),
        "bounds": bounds.map(|b| json!({"min": b.min, "max": b.max})),
        "revision": bus.revision(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::RenderSupport;

    fn call(bus: &mut CommandBus, request: RenderRequest) -> Result<Value, String> {
        match handle(bus, request, None, RenderReport::default)? {
            AgentReply::Json(value) => Ok(value),
            _ => panic!("expected JSON"),
        }
    }

    fn set(bus: &mut CommandBus, params: Value) -> Result<Value, String> {
        call(bus, RenderRequest::SetConfig(serde_json::from_value(params).unwrap()))
    }

    #[test]
    fn settings_change_together_or_not_at_all() {
        let mut bus = CommandBus::default();
        bus.set_render_support(RenderSupport {
            automatic: RenderTier::Tier1,
            best: RenderTier::Tier2,
            missing: "".into(),
        });
        let reply = set(
            &mut bus,
            json!({"tier": "tier2", "gi_mode": "restir", "volumetric_density": 0.1, "taa": false}),
        )
        .unwrap();
        assert_eq!(reply["tier"], "tier2");
        assert_eq!(reply["gi_mode"], "restir");
        assert_eq!((&reply["taa"], bus.undo_depth()), (&json!(false), 1));

        let before = bus.render_settings();
        let error = set(&mut bus, json!({"tier": "tier0", "debug_view": "meshlets"}));
        assert!(error.unwrap_err().contains("Tier 1"));
        assert_eq!(bus.render_settings(), before);
        let wrong = json!({"taa": true, "adapt_to_device": false, "volumetric_density": -1.0});
        assert!(set(&mut bus, wrong).is_err());
        assert_eq!(bus.render_settings(), before);

        let reply = set(&mut bus, json!({"tier": "auto", "volumetric_density": 0.2})).unwrap();
        assert_eq!((&reply["tier"], &reply["tier_is_automatic"]), (&json!("tier1"), &json!(true)));
        assert!(reply["note"].as_str().unwrap().contains("Tier 2"));

        let stats = call(&mut bus, RenderRequest::GetStats(GetStatsParams {})).unwrap();
        assert_eq!(stats["config"]["tier"], "tier1");
        assert_eq!((&stats["gpu_ms"], &stats["draw_calls"]), (&json!(null), &json!(0)));
    }

    #[test]
    fn only_local_captures_are_read() {
        let find = |path: &str, scene: Option<&str>| {
            locate(Path::new(path), scene.map(Path::new), &["ply", "splat"])
        };
        assert!(find("notes.txt", None).unwrap_err().contains(".splat"));
        assert!(find(r"\\server\share\a.ply", None).unwrap_err().contains("network"));
        assert!(find("//server/share/a.ply", None).unwrap_err().contains("network"));
        assert!(find("a.ply", None).unwrap_err().contains("absolute"));
        assert_eq!(find("a.PLY", Some("scenes/x.aether")), Ok(Path::new("scenes/a.PLY").into()));
    }
}
