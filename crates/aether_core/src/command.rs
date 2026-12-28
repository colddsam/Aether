//! The serializable command set. Every scene edit, whoever makes it, is one of these.

use std::sync::Arc;

use aether_dcc::{BMesh, DccOp, GraphEdit, ImageFile, ImageId, MaterialGraph, Shape};
use serde::{Deserialize, Serialize};

use crate::command_bus::CommandReport;
use crate::components::*;
use crate::document::{DocumentError, SceneDocument};
use crate::materials::*;
use crate::scene::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EngineCommand {
    /// Create an entity. Omit `id` to have one assigned; omit `index` to append.
    Spawn {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<EntityId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<EntityId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        entity: EntityDesc,
    },
    /// Delete an entity and all its descendants.
    Delete {
        id: EntityId,
    },
    /// Recreate deleted entities, parents first. This is the inverse of `delete`.
    Restore {
        entities: Vec<EntityRecord>,
    },
    Rename {
        id: EntityId,
        name: String,
    },
    /// Move an entity in the hierarchy. A null or missing `parent` makes it a root.
    Reparent {
        id: EntityId,
        #[serde(default)]
        parent: Option<EntityId>,
        /// Position among the new siblings; omit to append.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        /// Adjust the local transform so the entity does not move in the world.
        #[serde(default)]
        keep_world_transform: bool,
    },
    /// Replace the local transform. Omitted fields reset to identity.
    SetTransform {
        id: EntityId,
        transform: Transform,
    },
    SetVisible {
        id: EntityId,
        visible: bool,
    },
    /// Set the mesh, or remove it with null.
    SetMesh {
        id: EntityId,
        mesh: Option<MeshSource>,
    },
    /// Create an entity with an editable mesh.
    CreateMesh(CreateMesh),
    /// Run a modeling operator on an entity's mesh. A built-in primitive becomes editable first.
    Dcc(DccCommand),
    /// Set the PBR material, or remove it with null. Omitted fields take default values.
    SetMaterial {
        id: EntityId,
        material: Option<Material>,
    },
    /// Create a material graph. Without `graph` it is a plain Principled BSDF.
    CreateGraph {
        /// Omit to have an ID assigned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<GraphId>,
        name: String,
        #[serde(default)]
        graph: Arc<MaterialGraph>,
    },
    /// Delete a material graph that no entity uses.
    DeleteGraph {
        id: GraphId,
    },
    RenameGraph {
        id: GraphId,
        name: String,
    },
    /// Change a material graph. If any edit fails, none is applied.
    EditGraph {
        id: GraphId,
        edits: Vec<GraphEdit>,
    },
    /// Use a material graph for an entity, or go back to its plain material with null.
    AssignGraph {
        id: EntityId,
        graph: Option<GraphId>,
    },
    /// Add a PNG or JPEG image for use in material graphs.
    AddImage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<ImageId>,
        name: String,
        file: ImageFile,
    },
    /// Remove an image that no material graph uses.
    RemoveImage {
        id: ImageId,
    },
    /// Set the light, or remove it with null.
    SetLight {
        id: EntityId,
        light: Option<Light>,
    },
    /// Set the camera, or remove it with null.
    SetCamera {
        id: EntityId,
        camera: Option<Camera>,
    },
    /// Replace the sky, ambient light and exposure settings.
    SetEnvironment {
        environment: Environment,
    },
    /// Run several commands as one undo step. If any fails, none is applied.
    Batch {
        label: String,
        commands: Vec<EngineCommand>,
    },
    /// Replace the whole scene. This clears the undo history.
    LoadScene {
        scene: SceneDocument,
    },
    /// Undo the latest step.
    Undo,
    /// Redo the latest undone step.
    Redo,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CreateMesh {
    /// Omit to have an ID assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<EntityId>,
    /// Defaults to the name of the shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub shape: Shape,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub material: Material,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DccCommand {
    pub id: EntityId,
    #[serde(rename = "edit")]
    pub op: DccOp,
}

/// Result of applying a command: its exact replay and its inverse.
pub(crate) struct Applied {
    pub forward: EngineCommand,
    pub inverse: EngineCommand,
}

const MAX_BATCH_DEPTH: usize = 16;

impl EngineCommand {
    pub fn spawn(entity: EntityDesc) -> Self {
        Self::Spawn { id: None, parent: None, index: None, entity }
    }

    /// A command that copies an entity and its descendants next to the original.
    pub fn duplicate(scene: &Scene, id: EntityId) -> Option<Self> {
        let mut entities = scene.subtree(id);
        let first_new = scene.next_id().0;
        let new_ids: std::collections::HashMap<EntityId, EntityId> =
            entities.iter().zip(first_new..).map(|(e, new)| (e.id, EntityId(new))).collect();
        for record in &mut entities {
            record.id = new_ids[&record.id];
            // The copied root keeps its original parent, which is not part of the copy.
            record.parent = record.parent.map(|p| new_ids.get(&p).copied().unwrap_or(p));
        }
        let root = entities.first_mut()?;
        root.index += 1;
        let label = format!("Duplicate {}", root.entity.name);
        if !root.entity.name.ends_with(" copy") {
            root.entity.name.push_str(" copy");
        }
        Some(Self::Batch { label, commands: vec![Self::Restore { entities }] })
    }

    /// Short text for the undo menu and activity log.
    pub fn label(&self) -> String {
        match self {
            Self::Spawn { entity, .. } => format!("Add {}", entity.name),
            Self::Delete { id } => format!("Delete {id}"),
            Self::Restore { entities } => match entities.first() {
                Some(e) => format!("Restore {}", e.entity.name),
                None => "Restore".to_owned(),
            },
            Self::Rename { name, .. } => format!("Rename to {name}"),
            Self::Reparent { id, .. } => format!("Reparent {id}"),
            Self::SetTransform { id, .. } => format!("Transform {id}"),
            Self::SetVisible { id, visible } => {
                format!("{} {id}", if *visible { "Show" } else { "Hide" })
            }
            Self::SetMesh { id, .. } => format!("Change mesh of {id}"),
            Self::CreateMesh(c) => format!("Add {}", c.name.as_deref().unwrap_or(c.shape.name())),
            Self::Dcc(c) => format!("{} {}", c.op.label(), c.id),
            Self::SetMaterial { id, .. } => format!("Change material of {id}"),
            Self::CreateGraph { name, .. } => format!("Add material {name}"),
            Self::DeleteGraph { id } => format!("Delete material graph {id}"),
            Self::RenameGraph { name, .. } => format!("Rename material to {name}"),
            Self::EditGraph { edits, .. } => match edits.as_slice() {
                [GraphEdit::AddNode { node, .. }] => format!("Add {} node", node.kind.name()),
                [GraphEdit::RemoveNode { .. }] => "Delete node".to_owned(),
                [GraphEdit::MoveNode { .. }] => "Move node".to_owned(),
                [GraphEdit::SetValue { input, .. }] => {
                    format!("Change {}", input.socket.replace('_', " "))
                }
                [GraphEdit::Connect { .. }] => "Connect nodes".to_owned(),
                [GraphEdit::Disconnect { .. }] => "Disconnect nodes".to_owned(),
                _ => "Edit material graph".to_owned(),
            },
            Self::AssignGraph { id, .. } => format!("Change material graph of {id}"),
            Self::AddImage { name, .. } => format!("Add image {name}"),
            Self::RemoveImage { id } => format!("Remove image {}", id.0),
            Self::SetLight { id, .. } => format!("Change light of {id}"),
            Self::SetCamera { id, .. } => format!("Change camera of {id}"),
            Self::SetEnvironment { .. } => "Change environment".to_owned(),
            Self::Batch { label, .. } => label.clone(),
            Self::LoadScene { scene } => format!("Load scene {}", scene.name),
            Self::Undo => "Undo".to_owned(),
            Self::Redo => "Redo".to_owned(),
        }
    }

    /// Approximate memory held by this command, for budgeting the undo history.
    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Self::SetMesh { mesh: Some(MeshSource::Custom(mesh)), .. } => mesh.heap_bytes(),
            Self::Spawn { entity, .. } => entity_bytes(entity),
            Self::Restore { entities } => entities.iter().map(|e| entity_bytes(&e.entity)).sum(),
            Self::Dcc(c) => c.op.heap_bytes(),
            Self::AddImage { file, .. } => file.data().len(),
            Self::Batch { commands, .. } => commands.iter().map(Self::heap_bytes).sum(),
            _ => 0,
        }
    }

    /// True if a later command of the same gesture replaces this one: the bus takes it back
    /// before running the next, so dragging re-runs an operator with a new value.
    pub(crate) fn is_replaced_by(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Dcc(a), Self::Dcc(b)) => {
                a.id == b.id && std::mem::discriminant(&a.op) == std::mem::discriminant(&b.op)
            }
            _ => false,
        }
    }

    /// True if `next` overwrites exactly what `self` wrote, so a drag can merge the two.
    pub(crate) fn is_superseded_by(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::SetTransform { id: a, .. }, Self::SetTransform { id: b, .. })
            | (Self::SetMaterial { id: a, .. }, Self::SetMaterial { id: b, .. })
            | (Self::SetLight { id: a, .. }, Self::SetLight { id: b, .. })
            | (Self::SetCamera { id: a, .. }, Self::SetCamera { id: b, .. }) => a == b,
            (Self::SetEnvironment { .. }, Self::SetEnvironment { .. }) => true,
            (Self::EditGraph { id: a, edits: old }, Self::EditGraph { id: b, edits: new }) => {
                a == b
                    && old.len() == new.len()
                    && old.iter().zip(new).all(|pair| match pair {
                        (
                            GraphEdit::SetValue { input: a, .. },
                            GraphEdit::SetValue { input: b, .. },
                        ) => a == b,
                        (GraphEdit::MoveNode { id: a, .. }, GraphEdit::MoveNode { id: b, .. })
                        | (GraphEdit::SetKind { id: a, .. }, GraphEdit::SetKind { id: b, .. }) => {
                            a == b
                        }
                        _ => false,
                    })
            }
            _ => false,
        }
    }

    /// Notes the IDs created by this (already applied) command.
    pub(crate) fn collect_created(&self, out: &mut CommandReport) {
        match self {
            Self::Spawn { id: Some(id), .. } => out.created.push(*id),
            Self::CreateMesh(CreateMesh { id: Some(id), .. }) => out.created.push(*id),
            Self::Restore { entities } => out.created.extend(entities.iter().map(|e| e.id)),
            Self::CreateGraph { id: Some(id), .. } => out.graphs.push(*id),
            Self::AddImage { id: Some(id), .. } => out.images.push(*id),
            Self::EditGraph { edits, .. } => {
                out.nodes.extend(edits.iter().filter_map(|e| match e {
                    GraphEdit::AddNode { id, .. } => *id,
                    _ => None,
                }));
            }
            Self::Batch { commands, .. } => commands.iter().for_each(|c| c.collect_created(out)),
            _ => {}
        }
    }

    pub(crate) fn apply(self, scene: &mut Scene) -> Result<Applied, SceneError> {
        self.apply_nested(scene, 0)
    }

    fn apply_nested(self, scene: &mut Scene, depth: usize) -> Result<Applied, SceneError> {
        let inverse = match &self {
            Self::Spawn { id, parent, index, entity } => {
                let id = id.unwrap_or_else(|| scene.next_id());
                let index = match (index, parent) {
                    (Some(i), _) => *i,
                    (None, None) => scene.roots().len(),
                    (None, Some(p)) => scene.children(*p).ok_or(SceneError::NotFound(*p))?.len(),
                };
                let record = EntityRecord { id, parent: *parent, index, entity: entity.clone() };
                scene.insert(&record)?;
                // Resolve id and index so redo recreates the very same entity.
                return Ok(Applied {
                    forward: Self::Spawn {
                        id: Some(id),
                        parent: record.parent,
                        index: Some(index),
                        entity: record.entity,
                    },
                    inverse: Self::Delete { id },
                });
            }
            Self::Delete { id } => Self::Restore { entities: scene.remove(*id)? },
            Self::Restore { entities } => {
                let Some(first) = entities.first() else {
                    return Err(SceneError::InvalidValue("restore needs at least one entity"));
                };
                let mut inserted: Vec<EntityId> = Vec::with_capacity(entities.len());
                for record in entities {
                    // Everything must hang off the first entity, so deleting it is the inverse.
                    let result = if !inserted.is_empty()
                        && !record.parent.is_some_and(|p| inserted.contains(&p))
                    {
                        Err(SceneError::InvalidValue("restore must describe a single subtree"))
                    } else {
                        scene.insert(record)
                    };
                    if let Err(error) = result {
                        if !inserted.is_empty() {
                            scene.remove(first.id)?;
                        }
                        return Err(error);
                    }
                    inserted.push(record.id);
                }
                Self::Delete { id: first.id }
            }
            Self::Rename { id, name } => {
                Self::Rename { id: *id, name: scene.set_name(*id, name.clone())? }
            }
            Self::Reparent { id, parent, index, keep_world_transform } => {
                return reparent(scene, *id, *parent, *index, *keep_world_transform);
            }
            Self::SetTransform { id, transform } => {
                Self::SetTransform { id: *id, transform: scene.set_transform(*id, *transform)? }
            }
            Self::SetVisible { id, visible } => {
                Self::SetVisible { id: *id, visible: scene.set_visible(*id, *visible)? }
            }
            Self::SetMesh { id, mesh } => {
                Self::SetMesh { id: *id, mesh: scene.set_mesh(*id, mesh.clone())? }
            }
            Self::CreateMesh(c) => {
                let mesh = c.shape.build().map_err(SceneError::InvalidValue)?;
                let name = c.name.clone().unwrap_or_else(|| c.shape.name().to_owned());
                let entity = EntityDesc::custom_mesh(name, mesh, c.material).at(c.transform);
                let spawn = Self::Spawn { id: c.id, parent: c.parent, index: None, entity };
                let applied = spawn.apply_nested(scene, depth)?;
                // Remember the shape instead of its vertices.
                let Self::Delete { id } = applied.inverse else { return Ok(applied) };
                let forward = Self::CreateMesh(CreateMesh { id: Some(id), ..c.clone() });
                return Ok(Applied { forward, inverse: Self::Delete { id } });
            }
            Self::Dcc(DccCommand { id, op }) => apply_dcc(scene, *id, op)?,
            Self::SetMaterial { id, material } => {
                material.as_ref().map_or(Ok(()), validate_material)?;
                Self::SetMaterial { id: *id, material: scene.set_component(*id, *material)? }
            }
            Self::CreateGraph { id, name, graph } => {
                let id = scene.add_graph(*id, name, graph.clone())?;
                let (name, graph) = (name.clone(), graph.clone());
                return Ok(Applied {
                    forward: Self::CreateGraph { id: Some(id), name, graph },
                    inverse: Self::DeleteGraph { id },
                });
            }
            Self::DeleteGraph { id } => {
                let GraphAsset { name, graph, .. } = scene.remove_graph(*id)?;
                Self::CreateGraph { id: Some(*id), name, graph }
            }
            Self::RenameGraph { id, name } => {
                Self::RenameGraph { id: *id, name: scene.rename_graph(*id, name.clone())? }
            }
            Self::EditGraph { id, edits } => {
                let (old, added) = scene.edit_graph(*id, edits)?;
                let mut edits = edits.clone();
                for (edit, added) in edits.iter_mut().zip(added) {
                    if let GraphEdit::AddNode { id, .. } = edit {
                        *id = added;
                    }
                }
                let restore = GraphEdit::Replace { graph: old.as_ref().clone() };
                return Ok(Applied {
                    forward: Self::EditGraph { id: *id, edits },
                    inverse: Self::EditGraph { id: *id, edits: vec![restore] },
                });
            }
            Self::AssignGraph { id, graph } => {
                graph.map_or(Ok(()), |g| scene.check_graph(g))?;
                Self::AssignGraph { id: *id, graph: scene.set_component(*id, *graph)? }
            }
            Self::AddImage { id, name, file } => {
                let image = ImageAsset { name: name.clone(), file: file.clone() };
                let id = scene.add_image(*id, image)?;
                let (name, file) = (name.clone(), file.clone());
                return Ok(Applied {
                    forward: Self::AddImage { id: Some(id), name, file },
                    inverse: Self::RemoveImage { id },
                });
            }
            Self::RemoveImage { id } => {
                let ImageAsset { name, file } = scene.remove_image(*id)?;
                Self::AddImage { id: Some(*id), name, file }
            }
            Self::SetLight { id, light } => {
                light.as_ref().map_or(Ok(()), validate_light)?;
                Self::SetLight { id: *id, light: scene.set_component(*id, *light)? }
            }
            Self::SetCamera { id, camera } => {
                camera.as_ref().map_or(Ok(()), validate_camera)?;
                Self::SetCamera { id: *id, camera: scene.set_component(*id, *camera)? }
            }
            Self::SetEnvironment { environment } => {
                validate_environment(environment)?;
                Self::SetEnvironment {
                    environment: std::mem::replace(&mut scene.environment, *environment),
                }
            }
            Self::Batch { .. } => return self.apply_batch(scene, depth),
            Self::LoadScene { .. } | Self::Undo | Self::Redo => {
                return Err(SceneError::NotAllowed(
                    "load_scene, undo and redo cannot be part of a batch",
                ));
            }
        };
        Ok(Applied { forward: self, inverse })
    }

    fn apply_batch(self, scene: &mut Scene, depth: usize) -> Result<Applied, SceneError> {
        let Self::Batch { label, commands } = self else {
            return Err(SceneError::NotAllowed("not a batch"));
        };
        if depth >= MAX_BATCH_DEPTH {
            return Err(SceneError::NotAllowed("batches are nested too deeply"));
        }
        let mut forward = Vec::with_capacity(commands.len());
        let mut inverse = Vec::with_capacity(commands.len());
        for command in commands {
            match command.apply_nested(scene, depth + 1) {
                Ok(applied) => {
                    forward.push(applied.forward);
                    inverse.push(applied.inverse);
                }
                Err(error) => {
                    for undo in inverse.into_iter().rev() {
                        undo.apply_nested(scene, depth + 1)?;
                    }
                    return Err(error);
                }
            }
        }
        inverse.reverse();
        Ok(Applied {
            forward: Self::Batch { label: label.clone(), commands: forward },
            inverse: Self::Batch { label, commands: inverse },
        })
    }
}

fn entity_bytes(entity: &EntityDesc) -> usize {
    entity.mesh.as_ref().and_then(MeshSource::custom).map_or(0, |mesh| mesh.heap_bytes())
}

/// Runs a modeling operator and returns its inverse: an exact small edit where the topology
/// stays the same, and otherwise the previous mesh.
fn apply_dcc(scene: &mut Scene, id: EntityId, op: &DccOp) -> Result<EngineCommand, SceneError> {
    if !scene.contains(id) {
        return Err(SceneError::NotFound(id));
    }
    if op.keeps_topology()
        && scene.editable_mesh(id).is_some()
        && let Some(inverse) = scene.edit_mesh(id, |mesh| op.run_in_place(mesh))?
    {
        return Ok(EngineCommand::Dcc(DccCommand { id, op: inverse }));
    }
    let mut mesh: BMesh = match scene.mesh(id).ok_or(SceneError::NoMesh(id))? {
        MeshSource::Custom(mesh) => mesh.as_ref().clone(),
        MeshSource::Primitive(p) => p.shape().build().map_err(SceneError::InvalidValue)?,
    };
    op.run(&mut mesh)?;
    Ok(EngineCommand::SetMesh { id, mesh: scene.set_mesh(id, Some(mesh.into()))? })
}

fn reparent(
    scene: &mut Scene,
    id: EntityId,
    parent: Option<EntityId>,
    index: Option<usize>,
    keep_world: bool,
) -> Result<Applied, SceneError> {
    let old_local = scene.transform(id).ok_or(SceneError::NotFound(id))?;
    let old_parent = scene.parent(id);
    let old_index = scene.sibling_index(id);
    let new_local = if keep_world {
        // Earlier commands in a batch may have moved ancestors.
        scene.update_world_transforms();
        let world = scene.world_transform(id).ok_or(SceneError::NotFound(id))?;
        let parent_world = match parent {
            Some(p) => scene.world_transform(p).ok_or(SceneError::NotFound(p))?,
            None => glam::Affine3A::IDENTITY,
        };
        if parent_world.matrix3.determinant().abs() < 1e-12 {
            return Err(SceneError::InvalidValue(
                "cannot keep the world transform under a parent with zero scale",
            ));
        }
        let local = Transform::from_affine(&(parent_world.inverse() * world));
        validate_transform(&local)?;
        local
    } else {
        old_local
    };
    scene.reparent(id, parent, index)?;
    scene.set_transform(id, new_local)?;

    let step = |parent, index, transform| EngineCommand::Batch {
        label: format!("Reparent {id}"),
        commands: vec![
            EngineCommand::Reparent { id, parent, index, keep_world_transform: false },
            EngineCommand::SetTransform { id, transform },
        ],
    };
    Ok(Applied {
        forward: step(parent, scene.sibling_index(id), new_local),
        inverse: step(old_parent, old_index, old_local),
    })
}

/// Error from dispatching a command.
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error(transparent)]
    Scene(#[from] SceneError),
    #[error(transparent)]
    Document(#[from] DocumentError),
}
