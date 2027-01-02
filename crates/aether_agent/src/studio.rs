//! The 3D studio tools: primitives, mesh editing, sculpting, node materials and `.glb` export.
//! Every change runs through the command bus, as one undo step per call.

use std::sync::Arc;

use aether_core::dcc::glb::GlbMaterial;
use aether_core::dcc::material_graph::GraphEdit;
use aether_core::dcc::sculpt::{Brush, BrushKind, BrushPath, Falloff};
use aether_core::dcc::{BMesh, DccOp, Shape, index_of, uv};
use aether_core::glam::{Affine3A, EulerRot, Quat, Vec3};
use aether_core::{
    CommandBus, CommandReport, CommandSource, CreateMesh, DccCommand, EngineCommand, EntityId,
    GraphId, Material, Transform,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::inspect::MeshSummary;
use crate::protocol::{AgentReply, AgentResult};

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreatePrimitiveParams {
    pub shape: Shape,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub parent: Option<EntityId>,
    /// `[x, y, z]` in metres; the origin of every shape is its centre.
    #[serde(default)]
    pub position: [f32; 3],
    /// Rotation about X, Y and Z in degrees.
    #[serde(default)]
    pub rotation_degrees: [f32; 3],
    #[serde(default = "unit_scale")]
    pub scale: [f32; 3],
    #[serde(default)]
    pub material: Material,
}

const fn unit_scale() -> [f32; 3] {
    [1.0; 3]
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditMeshParams {
    /// An entity with a mesh. A built-in primitive becomes an editable mesh first.
    pub entity: EntityId,
    /// Operations to run in order. Those after a selection work on what it selected.
    pub operations: Vec<DccOp>,
    /// Name of the undo step.
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    #[default]
    World,
    /// The mesh's own space.
    Local,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SculptStrokeParams {
    pub entity: EntityId,
    pub brush: BrushKind,
    /// The line that the brush follows, as points on or near the surface. `grab` drags what is
    /// under the first point to the last one.
    pub points: Vec<[f32; 3]>,
    /// Size of the brush, in the same space as the points.
    pub radius: f32,
    /// From 0 to 1.
    #[serde(default = "half")]
    pub strength: f32,
    #[serde(default)]
    pub falloff: Falloff,
    /// Dig instead of raise.
    #[serde(default)]
    pub invert: bool,
    /// Mirror the stroke across the mesh's own X, Y and Z planes.
    #[serde(default)]
    pub symmetry: [bool; 3],
    /// Space of `points` and `radius`.
    #[serde(default)]
    pub space: Space,
}

const fn half() -> f32 {
    0.5
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialGraphParams {
    /// The graph to change. Omit to create one, which starts with a Principled BSDF as node 1.
    pub graph: Option<GraphId>,
    /// Name of a new graph, or a new name for an existing one.
    pub name: Option<String>,
    /// Changes to make in order. Give new nodes explicit unused ids to connect them in the
    /// same call.
    pub edits: Vec<GraphEdit>,
    /// Entities that shall use the graph.
    pub assign_to: Vec<EntityId>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ExportGlbParams {
    /// Export this entity with its children instead of the whole scene.
    pub entity: Option<EntityId>,
    /// Name of the file in the `exports` folder beside the scene file. Existing files are kept:
    /// a number is added to the name instead.
    pub file_name: Option<String>,
}

/// A call of one of the studio tools.
#[derive(Clone, Debug)]
pub enum StudioRequest {
    CreatePrimitive(CreatePrimitiveParams),
    EditMesh(EditMeshParams),
    SculptStroke(SculptStrokeParams),
    MaterialGraph(MaterialGraphParams),
    ExportGlb(ExportGlbParams),
}

/// Answers a studio request. `scene_file` is where the open scene was last saved.
pub fn handle(
    bus: &mut CommandBus,
    request: StudioRequest,
    scene_file: Option<&std::path::Path>,
) -> AgentResult {
    match request {
        StudioRequest::CreatePrimitive(params) => create_primitive(bus, params),
        StudioRequest::EditMesh(params) => edit_mesh(bus, params),
        StudioRequest::SculptStroke(params) => sculpt_stroke(bus, params),
        StudioRequest::MaterialGraph(params) => material_graph(bus, params),
        StudioRequest::ExportGlb(params) => {
            let result = export_glb(bus, &params, scene_file);
            let message = match &result {
                Ok(_) => "dcc_export_glb".to_owned(),
                Err(error) => format!("dcc_export_glb failed: {error}"),
            };
            bus.note(CommandSource::Agent, message, result.is_err());
            result
        }
    }
}

fn run(
    bus: &mut CommandBus,
    label: String,
    mut commands: Vec<EngineCommand>,
) -> Result<CommandReport, String> {
    let command = match commands.len() {
        1 => commands.remove(0),
        _ => EngineCommand::Batch { label, commands },
    };
    bus.dispatch(CommandSource::Agent, command).map_err(|e| e.to_string())
}

/// Indices beyond this many would swamp the answer.
const MAX_LISTED: usize = 256;

fn describe(mesh: &BMesh) -> Value {
    let mut out = json!(MeshSummary::from(mesh));
    let mut list = |name: &str, indices: Vec<u32>| {
        if !indices.is_empty() && indices.len() <= MAX_LISTED {
            out[name] = json!(indices);
        }
    };
    list("selected_vertex_indices", mesh.selected_verts().map(index_of).collect());
    list("selected_edge_indices", mesh.selected_edges().map(index_of).collect());
    list("selected_face_indices", mesh.selected_faces().map(index_of).collect());
    out["selection_center"] = json!(mesh.selection_center());
    out["closed"] = json!(mesh.is_closed_manifold());
    // Only what not every mesh has.
    let layers = mesh.corner_layers();
    if layers.uv_sets > 1 {
        out["uv_sets"] = json!(layers.uv_sets);
    }
    if layers.colors {
        out["vertex_colors"] = json!(true);
    }
    out
}

/// `uv_set` is measured as well.
fn mesh_reply(bus: &CommandBus, id: EntityId, uv_set: Option<u32>) -> AgentResult {
    let scene = bus.scene();
    let mesh = scene.editable_mesh(id).ok_or("the entity has no editable mesh")?;
    let bounds = mesh
        .verts()
        .map(|(_, v)| (v.position, v.position))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
    let mut reply = json!({
        "entity": id,
        "mesh": describe(&mesh),
        "local_bounds": bounds.map(|(min, max)| json!({"min": min, "max": max})),
        "revision": bus.revision(),
    });
    if let Some(set) = uv_set {
        let report = uv::report(&mesh.with_uv_set(set as usize));
        reply["uv"] = json!({
            "set": set,
            "charts": report.charts,
            "angle_distortion": report.angle_distortion,
            "coverage": report.coverage,
            "flipped": report.flipped,
        });
    }
    Ok(AgentReply::Json(reply))
}

pub fn create_primitive(bus: &mut CommandBus, params: CreatePrimitiveParams) -> AgentResult {
    let [x, y, z] = params.rotation_degrees.map(f32::to_radians);
    let command = EngineCommand::CreateMesh(CreateMesh {
        id: None,
        parent: params.parent,
        name: params.name,
        shape: params.shape,
        transform: Transform {
            translation: params.position.into(),
            rotation: Quat::from_euler(EulerRot::YXZ, y, x, z).normalize(),
            scale: params.scale.into(),
        },
        material: params.material,
    });
    let report = run(bus, String::new(), vec![command])?;
    let id = report.created.first().copied().ok_or("nothing was created")?;
    mesh_reply(bus, id, None)
}

pub fn edit_mesh(bus: &mut CommandBus, params: EditMeshParams) -> AgentResult {
    let EditMeshParams { entity, operations, label } = params;
    let Some(last) = operations.last() else {
        return Err("operations must not be empty".to_owned());
    };
    let label = label
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| format!("{} {entity}", last.label()));
    let uv_set = operations.iter().rev().find_map(|op| match op {
        DccOp::Unwrap { uv_set, .. } => Some(*uv_set),
        _ => None,
    });
    let commands = operations
        .into_iter()
        .map(|op| EngineCommand::Dcc(DccCommand { id: entity, op }))
        .collect();
    run(bus, label, commands)?;
    mesh_reply(bus, entity, uv_set)
}

pub fn sculpt_stroke(bus: &mut CommandBus, params: SculptStrokeParams) -> AgentResult {
    let id = params.entity;
    let world =
        bus.scene().world_transform(id).ok_or_else(|| format!("entity {id} does not exist"))?;
    let to_local = match params.space {
        Space::Local => Affine3A::IDENTITY,
        Space::World if world.matrix3.determinant().abs() > 1e-12 => world.inverse(),
        Space::World => return Err("the entity is scaled to zero".to_owned()),
    };
    let scale = to_local.matrix3.determinant().abs().cbrt();
    let brush = Brush {
        kind: params.brush,
        radius: params.radius * scale,
        strength: params.strength,
        falloff: params.falloff,
        invert: params.invert,
        symmetry: params.symmetry,
    };
    let points = params.points.iter().map(|&p| to_local.transform_point3(Vec3::from(p))).collect();
    let op = DccOp::Sculpt(BrushPath { brush, points });
    run(bus, String::new(), vec![EngineCommand::Dcc(DccCommand { id, op })])?;
    mesh_reply(bus, id, None)
}

pub fn material_graph(bus: &mut CommandBus, params: MaterialGraphParams) -> AgentResult {
    let MaterialGraphParams { graph, name, edits, assign_to } = params;
    let mut commands = Vec::new();
    let id = graph.unwrap_or_else(|| {
        let id = GraphId(bus.scene().next_asset_id());
        // A new graph starts out like the plain material it replaces.
        let old = assign_to.first().and_then(|&e| bus.scene().material(e)).unwrap_or_default();
        let graph = aether_core::dcc::graph_from_glb(&GlbMaterial::from(old), |_| None);
        commands.push(EngineCommand::CreateGraph {
            id: Some(id),
            name: name.clone().unwrap_or_else(|| format!("Material {id}")),
            graph: Arc::new(graph),
        });
        id
    });
    if let Some(name) = name.filter(|_| graph.is_some()) {
        commands.push(EngineCommand::RenameGraph { id, name });
    }
    if !edits.is_empty() {
        commands.push(EngineCommand::EditGraph { id, edits });
    }
    commands
        .extend(assign_to.iter().map(|&e| EngineCommand::AssignGraph { id: e, graph: Some(id) }));
    let report = if commands.is_empty() {
        CommandReport::default()
    } else {
        run(bus, format!("Edit material graph {id}"), commands)?
    };
    let scene = bus.scene();
    let asset = scene.graph(id).ok_or_else(|| format!("material graph {id} does not exist"))?;
    let mut reply = json!({
        "graph": id,
        "name": asset.name,
        "added_nodes": report.nodes,
        "used_by": scene.graph_users(id),
        "content": &*asset.graph,
        "revision": bus.revision(),
    });
    if let Err(error) = asset.graph.compile() {
        reply["error"] = json!(format!("shown in magenta: {error}"));
    }
    Ok(AgentReply::Json(reply))
}

/// Writes into the `exports` folder beside the scene file. Without one, the reply holds the data.
pub fn export_glb(
    bus: &CommandBus,
    params: &ExportGlbParams,
    scene_file: Option<&std::path::Path>,
) -> AgentResult {
    let name = file_stem(params.file_name.as_deref().unwrap_or(match scene_file {
        Some(path) => path.file_stem().and_then(|s| s.to_str()).unwrap_or("scene"),
        None => "scene",
    }))?;
    let (data, warnings) = aether_core::interchange::export_glb(bus.scene(), params.entity)
        .map_err(|e| e.to_string())?;
    let Some(folder) = scene_file.and_then(|p| p.parent()).map(|p| p.join("exports")) else {
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
        return Ok(AgentReply::Json(json!({
            "note": "the scene has not been saved yet, so here is the file itself",
            "bytes": data.len(),
            "warnings": warnings,
            "glb_base64": encoded,
        })));
    };
    let path = write_new(&folder, &name, &data).map_err(|e| format!("could not export: {e}"))?;
    Ok(AgentReply::Json(json!({
        "path": path.to_string_lossy(),
        "bytes": data.len(),
        "warnings": warnings,
    })))
}

/// Accepts a plain file name only, so agents cannot write anywhere else.
pub(crate) fn file_stem(name: &str) -> Result<String, String> {
    let stem = name.strip_suffix(".glb").unwrap_or(name).trim();
    let allowed = |c: char| c.is_alphanumeric() || " -_.()".contains(c);
    let reserved = ["con", "prn", "aux", "nul"];
    let base = stem.split('.').next().unwrap_or_default().trim().to_lowercase();
    let is_device = reserved.contains(&base.as_str())
        || (base.len() == 4 && (base.starts_with("com") || base.starts_with("lpt")));
    if stem.is_empty() || stem.len() > 100 || stem.starts_with('.') || is_device {
        return Err("file_name must be a plain name of 1 to 100 characters".to_owned());
    }
    if !stem.chars().all(allowed) {
        return Err("file_name may contain only letters, digits, spaces and -_.()".to_owned());
    }
    Ok(stem.to_owned())
}

fn write_new(
    folder: &std::path::Path,
    stem: &str,
    data: &[u8],
) -> std::io::Result<std::path::PathBuf> {
    use std::io::{Error, ErrorKind, Write};
    std::fs::create_dir_all(folder)?;
    for i in 1..10_000 {
        let name = if i == 1 { format!("{stem}.glb") } else { format!("{stem} {i}.glb") };
        let path = folder.join(name);
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(data)?;
                file.sync_all()?;
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(Error::new(ErrorKind::AlreadyExists, "too many files with this name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(result: AgentResult) -> Value {
        match result.unwrap() {
            AgentReply::Json(value) => value,
            _ => panic!("expected JSON"),
        }
    }

    fn params<T: serde::de::DeserializeOwned>(value: Value) -> T {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn models_a_mesh_step_by_step() {
        let mut bus = CommandBus::default();
        let shape = json!({"shape": {"shape": "cube"}, "position": [0, 2, 0], "name": "Box"});
        let id = json(create_primitive(&mut bus, params(shape)))["entity"].clone();
        let edited = json(edit_mesh(
            &mut bus,
            params(json!({"entity": id, "operations": [
                {"op": "select", "action": "mode", "mode": "face"},
                {"op": "select", "action": "normal", "direction": [0, 1, 0]},
                {"op": "inset", "thickness": 0.2},
                {"op": "extrude", "distance": 0.5},
                {"op": "unwrap_uv", "method": "smart_box"}
            ]})),
        ));
        assert_eq!(edited["mesh"]["faces"], 14);
        assert_eq!(edited["mesh"]["selected_face_indices"].as_array().unwrap().len(), 1);
        assert_eq!(edited["mesh"]["closed"], true);
        assert!(edited["uv"]["charts"].as_u64().unwrap() > 1);
        assert_eq!(bus.undo_depth(), 2);

        // A failing step leaves nothing behind.
        let revision = bus.revision();
        let bad = json!({"entity": id, "operations": [
            {"op": "subdivide"}, {"op": "select", "action": "elements", "faces": [9999]}]});
        assert!(edit_mesh(&mut bus, params(bad)).unwrap_err().contains("9999"));
        assert_eq!((bus.undo_depth(), bus.revision()), (2, revision));
    }

    #[test]
    fn sculpts_in_world_space() {
        let mut bus = CommandBus::default();
        let shape = json!({
            "shape": {"shape": "uv_sphere"}, "position": [5, 0, 0], "scale": [2, 2, 2]
        });
        let id = json(create_primitive(&mut bus, params(shape)))["entity"].clone();
        let stroke = json!({"entity": id, "brush": "draw", "radius": 0.5, "strength": 1.0,
            "points": [[5, 1, 0], [5.1, 1, 0]]});
        let bounds = json(sculpt_stroke(&mut bus, params(stroke)))["local_bounds"].clone();
        assert!(bounds["max"][1].as_f64().unwrap() > 0.51, "{bounds}");
        assert!(bounds["min"][1].as_f64().unwrap() > -0.501, "{bounds}");
    }

    #[test]
    fn builds_and_assigns_a_material() {
        let mut bus = CommandBus::default();
        let shape = json!({"shape": {"shape": "torus"}});
        let id = json(create_primitive(&mut bus, params(shape)))["entity"].clone();
        let request = json!({"name": "Marble", "assign_to": [id], "edits": [
            {"edit": "add_node", "id": 2, "node": {"kind": {"type": "noise_3d", "basis": "simplex"}}},
            {"edit": "add_node", "id": 3, "node": {"kind": {"type": "color_ramp"}}},
            {"edit": "connect", "from": {"node": 2, "socket": "value"},
             "to": {"node": 3, "socket": "factor"}},
            {"edit": "connect", "from": {"node": 3, "socket": "color"},
             "to": {"node": 1, "socket": "base_color"}},
            {"edit": "set_value", "input": {"node": 2, "socket": "scale"}, "value": 8}
        ]});
        let reply = json(material_graph(&mut bus, params(request)));
        assert_eq!(reply["used_by"], json!([id]));
        assert_eq!(reply["added_nodes"], json!([2, 3]));
        assert!(reply.get("error").is_none());
        assert_eq!(bus.undo_depth(), 2);
        // Reading changes nothing; loops are refused.
        let read = json(material_graph(&mut bus, params(json!({"graph": reply["graph"]}))));
        assert_eq!(read["content"], reply["content"]);
        let cycle = json!({"graph": reply["graph"], "edits": [{"edit": "connect",
            "from": {"node": 3, "socket": "luminance"}, "to": {"node": 2, "socket": "scale"}}]});
        assert!(material_graph(&mut bus, params(cycle)).unwrap_err().contains("itself"));
        assert_eq!(bus.undo_depth(), 2);
    }

    #[test]
    fn exports_stay_in_their_folder_and_overwrite_nothing() {
        let mut bus = CommandBus::default();
        create_primitive(&mut bus, params(json!({"shape": {"shape": "cube"}}))).unwrap();
        let unsaved = json(export_glb(&bus, &ExportGlbParams::default(), None));
        assert!(unsaved["glb_base64"].as_str().unwrap().starts_with("Z2xURg"));

        let folder = std::env::temp_dir().join(format!("aether-exports-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let scene_file = folder.join("Castle.aether");
        let export = |name: Option<&str>| {
            let params = ExportGlbParams { entity: None, file_name: name.map(str::to_owned) };
            export_glb(&bus, &params, Some(&scene_file))
        };
        for bad in ["../x", "a/b", "a\\b", "C:x", "", "..", "nul", "com1.glb", ".hidden"] {
            assert!(export(Some(bad)).is_err(), "{bad:?}");
        }
        let names = [export(None), export(None), export(Some("tower.glb"))]
            .map(|r| json(r)["path"].as_str().unwrap().to_owned());
        for (path, name) in names.iter().zip(["Castle.glb", "Castle 2.glb", "tower.glb"]) {
            let path = std::path::Path::new(path);
            assert_eq!(path, folder.join("exports").join(name));
            assert!(std::fs::read(path).unwrap().starts_with(b"glTF"));
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
