//! Structured JSON view of the scene for `scene_inspect`.

use aether_core::{Aabb, Camera, CommandBus, EntityDesc, EntityId, Environment, Scene, glam::Vec3};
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
struct Node {
    id: EntityId,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<EntityId>,
    #[serde(flatten)]
    entity: EntityDesc,
    world_position: Vec3,
    /// World-space bounds of the entity's own mesh.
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
struct Report<'a> {
    scene: &'a str,
    revision: u64,
    playing: bool,
    unsaved_changes: bool,
    undo: Option<String>,
    redo: Option<String>,
    entity_count: usize,
    bounds: Option<Bounds>,
    environment: Environment,
    cameras: Vec<CameraInfo>,
    entities: Vec<Node>,
}

fn node(scene: &Scene, id: EntityId, with_children: bool) -> Option<Node> {
    let children = if with_children {
        scene.children(id)?.iter().filter_map(|&c| node(scene, c, true)).collect()
    } else {
        Vec::new()
    };
    Some(Node {
        id,
        parent: scene.parent(id),
        entity: scene.describe(id)?,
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
        revision: bus.revision(),
        playing: bus.is_playing(),
        unsaved_changes: bus.is_dirty(),
        undo: bus.undo_label(),
        redo: bus.redo_label(),
        entity_count: scene.len(),
        bounds: Bounds::new(scene.bounds()),
        environment: *scene.environment(),
        cameras,
        entities,
    };
    serde_json::to_value(report).map_err(|e| e.to_string())
}
