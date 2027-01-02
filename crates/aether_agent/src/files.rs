//! The tools that exchange files with other 3D programs.

use std::path::{Path, PathBuf};

use aether_core::{CommandBus, CommandSource, EngineCommand, EntityId, Scene};
use aether_interchange::{Format, RecordSoft, disk, export_for_unreal, export_with, usd};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use crate::protocol::{AgentReply, AgentResult};
use crate::render::locate;
use crate::studio::file_stem;

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetImportParams {
    /// An absolute path, or one relative to the folder of the saved scene.
    pub path: PathBuf,
    /// Defaults to the name of the file.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub parent: Option<EntityId>,
    /// `[x, y, z]` in metres, relative to the parent.
    #[serde(default)]
    pub position: Option<[f32; 3]>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetExportParams {
    /// The end of the file name, such as `usda`, `fbx` or `step`.
    pub format: String,
    /// Export this entity with its children instead of the whole scene.
    #[serde(default)]
    pub entity: Option<EntityId>,
    /// Name of the file without its end. A number is added if files with that name exist.
    #[serde(default)]
    pub file_name: Option<String>,
    /// Write notes for the connector in Unreal Engine beside the `.glb` file, with which a later
    /// import keeps what was changed in Unreal. Only for the format `glb`.
    #[serde(default)]
    pub for_unreal: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariantChoice {
    /// Path of the prim, such as `/Car`.
    pub prim: String,
    /// Name of the variant set.
    pub set: String,
    pub variant: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetVariantsParams {
    /// The entity of an imported OpenUSD file, or one below it.
    pub entity: EntityId,
    /// Omit it to only list what there is.
    #[serde(default)]
    pub choose: Option<VariantChoice>,
}

/// A call of one of the file tools.
#[derive(Clone, Debug)]
pub enum FilesRequest {
    Import(AssetImportParams),
    Export(AssetExportParams),
    Variants(AssetVariantsParams),
}

/// Notes the outcome of a tool that did not change the scene.
fn note(bus: &mut CommandBus, tool: &str, result: &AgentResult) {
    let message = match result {
        Ok(_) => tool.to_owned(),
        Err(error) => format!("{tool} failed: {error}"),
    };
    bus.note(CommandSource::Agent, message, result.is_err());
}

/// Answers a request for an export, which can take long, from any thread. `go_on` hears which share
/// is done, and ends it by returning false. [`exported`] has to hear of the result.
pub fn export(
    scene: &Scene,
    params: &AssetExportParams,
    scene_file: Option<&Path>,
    go_on: &dyn Fn(f32) -> bool,
) -> AgentResult {
    write(scene, params, scene_file, go_on)
}

/// Writes the outcome of [`export`] to the log.
pub fn exported(bus: &mut CommandBus, result: &AgentResult) {
    note(bus, "asset_export", result);
}

/// Answers a request at once. `scene_file` is where the open scene was last saved.
pub fn handle(
    bus: &mut CommandBus,
    request: FilesRequest,
    scene_file: Option<&Path>,
) -> AgentResult {
    let revision = bus.revision();
    let (tool, result) = match request {
        FilesRequest::Import(params) => ("asset_import", import(bus, params, scene_file)),
        FilesRequest::Export(params) => {
            ("asset_export", write(bus.scene(), &params, scene_file, &|_| true))
        }
        FilesRequest::Variants(params) => ("asset_variants", variants(bus, params)),
    };
    // Commands are in the log already.
    if bus.revision() == revision {
        note(bus, tool, &result);
    }
    result
}

fn import(
    bus: &mut CommandBus,
    params: AssetImportParams,
    scene_file: Option<&Path>,
) -> AgentResult {
    let path = locate(&params.path, scene_file, &Format::import_extensions())?;
    if params.parent.is_some_and(|p| !bus.scene().contains(p)) {
        return Err("the parent does not exist".to_owned());
    }
    let mut new = disk::import_file(bus.scene(), &path)?;
    if let EngineCommand::Batch { commands, .. } = &mut new.command {
        let last = params.parent.and_then(|p| bus.scene().children(p)).map_or(0, |all| all.len());
        let root = match &mut commands[..] {
            [.., EngineCommand::Restore { entities }] => entities.first_mut().map(|root| {
                if params.parent.is_some() {
                    (root.parent, root.index) = (params.parent, last);
                }
                &mut root.entity
            }),
            // Packages begin with the entity for the file.
            [EngineCommand::Spawn { parent, index, entity, .. }, ..] => {
                if params.parent.is_some() {
                    (*parent, *index) = (params.parent, Some(last));
                }
                Some(entity)
            }
            _ => None,
        };
        if let Some(root) = root {
            if let Some(position) = params.position {
                root.transform.translation = position.into();
            }
            if let Some(name) = params.name.filter(|n| !n.trim().is_empty()) {
                root.name = name;
            }
        }
    }
    let report = bus.dispatch(CommandSource::Agent, new.command).map_err(|e| e.to_string())?;
    let id = report.created.first().copied().ok_or("nothing was created")?;
    let bounds = report.created.iter().filter_map(|&id| bus.scene().mesh_bounds(id));
    let bounds = bounds.reduce(|a, b| a.union(&b));
    Ok(AgentReply::Json(json!({
        "entity": id,
        "created": report.created.len(),
        "bounds": bounds.map(|b| json!({"min": b.min, "max": b.max})),
        "warnings": new.warnings,
        "revision": bus.revision(),
    })))
}

/// Writes into the `exports` folder beside the scene file. Without one, the reply holds the data.
fn write(
    scene: &Scene,
    params: &AssetExportParams,
    scene_file: Option<&Path>,
    go_on: &dyn Fn(f32) -> bool,
) -> AgentResult {
    let extension = params.format.trim_start_matches('.');
    let format = Format::of_path(&format!("x.{extension}")).filter(|f| f.can_export());
    let format = format.ok_or_else(|| {
        let known = Format::ALL.into_iter().filter(|f| f.can_export()).map(|f| f.extensions()[0]);
        format!("format must be one of: {}", known.collect::<Vec<_>>().join(", "))
    })?;
    let from_scene = || scene_file?.file_stem()?.to_str();
    let name = params.file_name.as_deref().or_else(from_scene).unwrap_or("scene");
    let end = format!(".{}", format.extensions()[0]);
    let name = file_stem(name.strip_suffix(&end).unwrap_or(name))?;
    let mut stem = name.clone();
    if params.for_unreal && format != Format::Glb {
        return Err("files for Unreal have the format glb".to_owned());
    }
    let folder = scene_file.and_then(Path::parent).map(|p| p.join("exports"));
    if let Some(folder) = &folder {
        stem = free_stem(folder, &stem).map_err(|e| format!("could not export: {e}"))?;
    }
    let render = &aether_audio::render;
    let out = if params.for_unreal {
        // The notes keep the name without the number, so that Unreal knows the next version again.
        let record: RecordSoft<'_> =
            &|scene, wanted| aether_physics::record_soft_bodies(scene, wanted, go_on);
        let out = export_for_unreal(scene, params.entity, &name, render, record);
        out.map(|mut out| {
            for (file, _) in &mut out.files {
                *file = file.replacen(&name, &stem, 1);
            }
            out
        })
    } else {
        export_with(scene, params.entity, format, &stem, render)
    };
    let out = out.map_err(|e| e.to_string())?;
    let Some(folder) = folder else {
        use base64::Engine;
        let encode = |d: &[u8]| base64::engine::general_purpose::STANDARD.encode(d);
        let files = out.files.iter();
        let files: Vec<_> =
            files.map(|(name, data)| json!({"name": name, "base64": encode(data)})).collect();
        return Ok(AgentReply::Json(json!({
            "note": "the scene has not been saved yet, so here are the files themselves",
            "files": files,
            "warnings": out.warnings,
        })));
    };
    let paths = disk::write(&folder, &out, false).map_err(|e| format!("could not export: {e}"))?;
    Ok(AgentReply::Json(json!({
        "path": paths[0].to_string_lossy(),
        "paths": paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
        "bytes": out.files.iter().map(|(_, d)| d.len()).sum::<usize>(),
        "warnings": out.warnings,
    })))
}

/// A name that no file of an earlier export begins with. Files that belong to one export have
/// `.` or `_` behind its name.
fn free_stem(folder: &Path, stem: &str) -> std::io::Result<String> {
    let mut taken: Vec<String> = Vec::new();
    match std::fs::read_dir(folder) {
        Ok(entries) => {
            for entry in entries {
                taken.push(entry?.file_name().to_string_lossy().to_lowercase());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let is_free = |name: &String| {
        let name = name.to_lowercase();
        !taken.iter().any(|t| t.strip_prefix(&name).is_some_and(|r| r.starts_with(['.', '_'])))
    };
    let mut names =
        (1..10_000).map(|i| if i == 1 { stem.to_owned() } else { format!("{stem} {i}") });
    names.find(is_free).ok_or_else(|| std::io::Error::other("too many files with this name"))
}

fn variants(bus: &mut CommandBus, params: AssetVariantsParams) -> AgentResult {
    let none = "the entity does not come from an OpenUSD file";
    let file = usd::file_of(bus.scene(), params.entity).ok_or(none)?;
    let mut warnings = Vec::new();
    if let Some(VariantChoice { prim, set, variant }) = params.choose {
        let new = usd::set_variant(bus.scene(), file, &prim, &set, &variant);
        let new = new.map_err(|e| e.to_string())?;
        warnings = new.warnings;
        bus.dispatch(CommandSource::Agent, new.command).map_err(|e| e.to_string())?;
    }
    let sets = usd::variants(bus.scene(), file).map_err(|e| e.to_string())?;
    let sets: Vec<_> = sets
        .into_iter()
        .map(|s| {
            json!({"prim": s.prim, "set": s.name, "variants": s.options, "selected": s.selected})
        })
        .collect();
    Ok(AgentReply::Json(json!({
        "entity": file,
        "variant_sets": sets,
        "warnings": warnings,
        "revision": bus.revision(),
    })))
}

#[cfg(test)]
mod tests {
    use aether_core::{EntityDesc, Material, Primitive, SoftBody};

    use super::*;
    use serde_json::Value;

    const CAR: &str = "#usda 1.0\n(\n    defaultPrim = \"Car\"\n)\ndef Xform \"Car\" (\n    \
        variants = { string size = \"small\" }\n    prepend variantSets = \"size\"\n)\n{\n    \
        variantSet \"size\" = {\n        \"small\" { def Cube \"Body\" { double size = 1 } }\n        \
        \"big\" { def Cube \"Body\" { double size = 4 } }\n    }\n}\n";

    fn call(
        bus: &mut CommandBus,
        request: FilesRequest,
        file: Option<&Path>,
    ) -> Result<Value, String> {
        match handle(bus, request, file)? {
            AgentReply::Json(value) => Ok(value),
            _ => panic!("expected JSON"),
        }
    }

    #[test]
    fn files_come_and_go_as_single_steps() {
        let folder = std::env::temp_dir().join(format!("aether-files-tool-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("car.usda"), CAR).unwrap();
        let scene_file = folder.join("Town.aether");
        let at = Some(scene_file.as_path());
        let mut bus = CommandBus::default();
        let import = |value| FilesRequest::Import(serde_json::from_value(value).unwrap());
        let request = import(json!({"path": "car.usda", "position": [1, 0, 0], "name": "Taxi"}));
        let first = call(&mut bus, request, at).unwrap();
        assert_eq!(bus.undo_depth(), 1);
        let id: EntityId = serde_json::from_value(first["entity"].clone()).unwrap();
        assert_eq!(bus.scene().name(id).as_deref(), Some("Taxi"));
        assert_eq!(first["warnings"], json!([]));
        assert!(first["bounds"]["max"].is_array(), "{first}");
        let second = import(json!({"path": "car.usda", "parent": id}));
        let second = call(&mut bus, second, at).unwrap();
        let second: EntityId = serde_json::from_value(second["entity"].clone()).unwrap();
        assert_eq!(bus.scene().parent(second), Some(id));
        bus.dispatch(CommandSource::Agent, EngineCommand::Undo).unwrap();

        let choose =
            json!({"entity": id, "choose": {"prim": "/Car", "set": "size", "variant": "big"}});
        let request = FilesRequest::Variants(serde_json::from_value(choose).unwrap());
        let sets = call(&mut bus, request, at).unwrap();
        assert_eq!(sets["variant_sets"][0]["selected"], "big");
        assert_eq!(sets["variant_sets"][0]["variants"], json!(["big", "small"]));

        let export = |bus: &mut CommandBus, format: &str, name: Option<&str>| {
            let (format, file_name) = (format.to_owned(), name.map(str::to_owned));
            let params = AssetExportParams { format, entity: None, file_name, for_unreal: false };
            call(bus, FilesRequest::Export(params), at)
        };
        for name in ["Town.obj", "Town 2.obj"] {
            let out = export(&mut bus, "obj", None).unwrap();
            assert_eq!(out["path"], json!(folder.join("exports").join(name).to_string_lossy()));
            for path in out["paths"].as_array().unwrap() {
                assert!(Path::new(path.as_str().unwrap()).is_file());
            }
        }
        for (format, name) in [("exe", None), ("splat", None), ("obj", Some("../x"))] {
            assert!(export(&mut bus, format, name).is_err(), "{format}");
        }
        for path in ["missing.obj", "//server/x.obj", "Town.aether"] {
            assert!(call(&mut bus, import(json!({ "path": path })), at).is_err(), "{path}");
        }
        let errors = bus.log().iter().filter(|e| e.is_error).count();
        assert_eq!(errors, 6, "failures are in the log");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn cancelled_exports_leave_no_files() {
        let folder = std::env::temp_dir().join(format!("aether-cancelled-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let scene_file = folder.join("Town.aether");
        let mut bus = CommandBus::default();
        let mut sheet = EntityDesc::mesh(Primitive::Plane, Material::default());
        sheet.soft_body = Some(SoftBody::default());
        bus.dispatch(CommandSource::Agent, EngineCommand::spawn(sheet)).unwrap();
        let params: AssetExportParams =
            serde_json::from_value(json!({"format": "glb", "for_unreal": true})).unwrap();
        let write = |go_on: &dyn Fn(f32) -> bool| {
            export(bus.scene(), &params, Some(scene_file.as_path()), go_on)
        };
        let stopped = write(&|share| share < 0.5);
        assert_eq!(stopped.as_ref().unwrap_err(), "the export was cancelled");
        assert!(!folder.join("exports").exists());
        assert!(write(&|_| true).is_ok());
        assert_eq!(std::fs::read_dir(folder.join("exports")).unwrap().count(), 2);
        exported(&mut bus, &stopped);
        assert!(bus.log().back().unwrap().is_error);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
