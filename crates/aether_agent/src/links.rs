//! The tools for links with files of other programs.

use std::path::{Path, PathBuf};

use aether_core::{CommandBus, CommandSource, EngineCommand, LinkId, LinkSource};
use aether_interchange::link::Side;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use crate::blender::BlenderLink;
use crate::protocol::{AgentReply, AgentResult};

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetLinksParams {}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetReimportParams {
    /// Number of the link, from asset_links.
    #[serde(default)]
    pub link: Option<u64>,
    /// Link a new file instead: an absolute path, or one relative to the folder of the scene.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Whether to read the file by itself whenever it changes. Only for files in the folder of
    /// the saved scene. Given without `path`, it only changes this setting.
    #[serde(default)]
    pub automatic: Option<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    /// What the scene has.
    Aether,
    /// What the other program has.
    Other,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetLinkResolveParams {
    /// ID of the thing in `conflicts` of asset_links. Omit it to decide about all.
    #[serde(default)]
    pub id: Option<String>,
    pub keep: Keep,
}

#[derive(Clone, Debug)]
pub enum LinksRequest {
    List,
    Reimport(AssetReimportParams),
    Resolve(AssetLinkResolveParams),
}

/// The links, their state and what waits for a decision.
fn list(bus: &CommandBus, scene_file: Option<&Path>, link: &BlenderLink) -> AgentReply {
    let links = bus.scene().links().map(|(id, asset)| {
        let source = asset.link.source.as_ref();
        json!({
            "link": id,
            "name": asset.name,
            "path": source.map(|s| &s.path),
            "automatic": source.is_some_and(|s| s.automatic),
            "file": link.sources.state(&asset.link, scene_file).name(),
            "entity": asset.link.root,
            "things": asset.link.items.len(),
        })
    });
    let conflicts: Vec<_> = link.conflicts().collect();
    AgentReply::Json(json!({
        "links": links.collect::<Vec<_>>(),
        "conflicts": conflicts,
        "reading": link.sources.is_reading(),
        "last_update": link.last(),
        "error": link.error(),
        "connected": link.listener(),
        "revision": bus.revision(),
    }))
}

/// Answers a request. Reading a file goes on in the background; `reading` says for how long.
pub fn handle(
    bus: &mut CommandBus,
    request: LinksRequest,
    scene_file: Option<&Path>,
    link: &mut BlenderLink,
) -> AgentResult {
    match request {
        LinksRequest::List => {}
        LinksRequest::Reimport(params) => reimport(bus, params, scene_file, link)?,
        LinksRequest::Resolve(params) => {
            let side = match params.keep {
                Keep::Aether => Side::Aether,
                Keep::Other => Side::Other,
            };
            link.resolve(bus, params.id.as_deref(), side, scene_file)?;
        }
    }
    Ok(list(bus, scene_file, link))
}

fn reimport(
    bus: &mut CommandBus,
    params: AssetReimportParams,
    scene_file: Option<&Path>,
    link: &mut BlenderLink,
) -> Result<(), String> {
    if bus.is_playing() {
        return Err("stop the game first".to_owned());
    }
    match (params.link.map(LinkId), params.path) {
        (Some(id), None) => {
            if let Some(automatic) = params.automatic {
                return set_automatic(bus, id, automatic);
            }
            link.reload(bus.scene(), id, scene_file)
        }
        (None, Some(path)) => {
            if params.automatic.is_some() {
                return Err("set automatic with the number of the link, once it exists".to_owned());
            }
            let path = if path.is_absolute() {
                path
            } else {
                let folder = scene_file.and_then(Path::parent);
                folder
                    .ok_or("the scene has not been saved yet, so path must be absolute")?
                    .join(path)
            };
            link.open(&path)
        }
        _ => Err("give either link or path".to_owned()),
    }
}

fn set_automatic(bus: &mut CommandBus, id: LinkId, automatic: bool) -> Result<(), String> {
    let known = bus.scene().link(id).ok_or("there is no such link")?;
    let source = known.link.source.clone().ok_or("it is not known where this file is")?;
    if automatic && !aether_core::layers::is_inside(&source.path) {
        return Err("only files in the folder of the saved scene are read by themselves".into());
    }
    let mut new = (*known.link).clone();
    new.source = Some(LinkSource { automatic, ..source });
    let command = EngineCommand::SetLink { id, link: new.into() };
    bus.dispatch(CommandSource::Agent, command).map(drop).map_err(|e| e.to_string())
}
