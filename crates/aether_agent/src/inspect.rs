//! Structured JSON view of the scene for `scene_inspect`.

use aether_core::asset::rig::BonePose;
use aether_core::dcc::rigging::key_times;
use aether_core::dcc::{BMesh, ImageId, SelectMode};
use aether_core::glam::{Quat, Vec3};
use aether_core::{
    Aabb, Camera, CommandBus, EngineCommand, EntityDesc, EntityId, Environment, GraphId, RigAsset,
    RigId, Scene, SceneDocument, SplatId,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct InspectParams {
    /// Only this entity and its descendants.
    pub root: Option<EntityId>,
    /// Only entities whose name contains this text (ignoring case); returned as a flat list.
    pub name_contains: Option<String>,
}

#[derive(Serialize)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    fn new(b: Aabb) -> Option<Self> {
        (!b.is_empty()).then_some(Self { min: b.min, max: b.max })
    }
}

#[derive(Serialize)]
pub(crate) struct MeshSummary {
    vertices: usize,
    edges: usize,
    faces: usize,
    select_mode: SelectMode,
    selected_vertices: usize,
    selected_edges: usize,
    selected_faces: usize,
}

impl From<&BMesh> for MeshSummary {
    fn from(mesh: &BMesh) -> Self {
        Self {
            vertices: mesh.vert_count(),
            edges: mesh.edge_count(),
            faces: mesh.face_count(),
            select_mode: mesh.mode(),
            selected_vertices: mesh.selected_verts().count(),
            selected_edges: mesh.selected_edges().count(),
            selected_faces: mesh.selected_faces().count(),
        }
    }
}

#[derive(Serialize)]
struct Node {
    id: EntityId,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<EntityId>,
    #[serde(flatten)]
    entity: EntityDesc,
    /// Size of an editable mesh; its arrays are left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    editable_mesh: Option<MeshSummary>,
    world_position: Vec3,
    /// World-space bounds of the entity's own mesh or capture.
    #[serde(skip_serializing_if = "Option::is_none")]
    bounds: Option<Bounds>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<Node>,
}

#[derive(Serialize)]
struct CameraInfo {
    id: EntityId,
    name: String,
    position: Vec3,
    forward: Vec3,
    #[serde(flatten)]
    camera: Camera,
}

#[derive(Serialize)]
struct GraphInfo {
    id: GraphId,
    name: String,
    nodes: usize,
    used_by: Vec<EntityId>,
}

#[derive(Serialize)]
struct ImageInfo {
    id: ImageId,
    name: String,
    size: [u32; 2],
}

#[derive(Serialize)]
struct SplatInfo {
    id: SplatId,
    name: String,
    splats: usize,
}

#[derive(Serialize)]
struct ClipInfo {
    index: usize,
    name: String,
    seconds: f32,
    /// Moments at which any bone or shape has a key.
    keys: usize,
}

#[derive(Serialize)]
struct Rest {
    translation: Vec3,
    rotation: Quat,
}

impl Rest {
    fn new(pose: &BonePose) -> Self {
        Self { translation: pose.translation, rotation: pose.rotation }
    }
}

#[derive(Serialize)]
struct RigInfo {
    id: RigId,
    name: String,
    bones: Vec<String>,
    /// The bone above each of them, or null.
    parents: Vec<Option<u16>>,
    /// Where each of them rests in the space of the animator's entity, in metres.
    places: Vec<[f32; 3]>,
    /// How each of them rests relative to its parent. Keys of edit_clips are relative to it, too.
    rests: Vec<Rest>,
    skins: usize,
    /// Their names are for set_morphs, and their places in this list for keys of edit_clips.
    shapes: Vec<String>,
    clips: Vec<ClipInfo>,
}

impl RigInfo {
    fn new(id: RigId, asset: &RigAsset) -> Self {
        let clips = asset.rig.clips.iter().enumerate();
        Self {
            id,
            name: asset.name.clone(),
            bones: asset.rig.bones.iter().map(|b| b.name.clone()).collect(),
            parents: asset.rig.bones.iter().map(|b| b.parent).collect(),
            places: asset.rig.rest_places().iter().map(|p| p.translation.to_array()).collect(),
            rests: asset.rig.bones.iter().map(|b| Rest::new(&b.rest)).collect(),
            skins: asset.rig.skins.len(),
            shapes: asset.rig.morphs.iter().map(|m| m.name.clone()).collect(),
            clips: clips
                .map(|(index, c)| ClipInfo {
                    index,
                    name: c.name.clone(),
                    seconds: c.seconds(),
                    keys: key_times(c, &[], &[]).len(),
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct Report<'a> {
    scene: &'a str,
    /// What this editor understands, for clients that know older or newer ones.
    command_version: u32,
    scene_version: u32,
    revision: u64,
    playing: bool,
    unsaved_changes: bool,
    undo: Option<String>,
    redo: Option<String>,
    entity_count: usize,
    bounds: Option<Bounds>,
    environment: Environment,
    cameras: Vec<CameraInfo>,
    /// Read one with dcc_material_graph.
    material_graphs: Vec<GraphInfo>,
    images: Vec<ImageInfo>,
    splats: Vec<SplatInfo>,
    /// Bones and clips of imported models, for set_animator and scripts.
    rigs: Vec<RigInfo>,
    entities: Vec<Node>,
}

fn node(scene: &Scene, id: EntityId, with_children: bool) -> Option<Node> {
    let children = if with_children {
        scene.children(id)?.iter().filter_map(|&c| node(scene, c, true)).collect()
    } else {
        Vec::new()
    };
    let mut entity = scene.describe(id)?;
    // The arrays of an editable mesh would swamp the answer.
    let editable_mesh = scene.editable_mesh(id).map(|mesh| MeshSummary::from(&*mesh));
    if editable_mesh.is_some() {
        entity.mesh = None;
    }
    Some(Node {
        id,
        parent: scene.parent(id),
        entity,
        editable_mesh,
        world_position: scene.world_transform(id)?.translation.into(),
        bounds: scene.mesh_bounds(id).and_then(Bounds::new),
        children,
    })
}

pub fn inspect(bus: &CommandBus, params: &InspectParams) -> Result<Value, String> {
    let scene = bus.scene();
    let roots: Vec<EntityId> = match params.root {
        Some(id) if !scene.contains(id) => return Err(format!("entity {id} does not exist")),
        Some(id) => vec![id],
        None => scene.roots().to_vec(),
    };
    let entities = match params.name_contains.as_deref().map(str::to_lowercase) {
        Some(needle) => roots
            .iter()
            .flat_map(|&r| scene.subtree(r))
            .filter(|r| r.entity.name.to_lowercase().contains(&needle))
            .filter_map(|r| node(scene, r.id, false))
            .collect(),
        None => roots.iter().filter_map(|&r| node(scene, r, true)).collect(),
    };
    let cameras = scene
        .records()
        .into_iter()
        .filter_map(|r| {
            let world = scene.world_transform(r.id)?;
            Some(CameraInfo {
                id: r.id,
                camera: r.entity.camera?,
                name: r.entity.name,
                position: world.translation.into(),
                forward: world.transform_vector3(Vec3::NEG_Z).normalize_or_zero(),
            })
        })
        .collect();
    let report = Report {
        scene: scene.scene_name(),
        command_version: EngineCommand::VERSION,
        scene_version: SceneDocument::VERSION,
        revision: bus.revision(),
        playing: bus.is_playing(),
        unsaved_changes: bus.is_dirty(),
        undo: bus.undo_label(),
        redo: bus.redo_label(),
        entity_count: scene.len(),
        bounds: Bounds::new(scene.bounds()),
        environment: *scene.environment(),
        cameras,
        material_graphs: scene
            .graphs()
            .map(|(id, asset)| GraphInfo {
                id,
                name: asset.name.clone(),
                nodes: asset.graph.nodes().count(),
                used_by: scene.graph_users(id),
            })
            .collect(),
        images: scene
            .images()
            .map(|(id, i)| ImageInfo { id, name: i.name.clone(), size: i.file.size() })
            .collect(),
        splats: scene
            .splats()
            .map(|(id, s)| SplatInfo { id, name: s.name.clone(), splats: s.cloud.splats().len() })
            .collect(),
        rigs: scene.rigs().map(|(id, asset)| RigInfo::new(id, asset)).collect(),
        entities,
    };
    serde_json::to_value(report).map_err(|e| e.to_string())
}
