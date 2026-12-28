//! The serializable command set. Every scene edit, whoever makes it, is one of these.

use serde::{Deserialize, Serialize};

use crate::components::*;
use crate::document::{DocumentError, SceneDocument};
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
        mesh: Option<Primitive>,
    },
    /// Set the PBR material, or remove it with null. Omitted fields take default values.
    SetMaterial {
        id: EntityId,
        material: Option<Material>,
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
            Self::SetMaterial { id, .. } => format!("Change material of {id}"),
            Self::SetLight { id, .. } => format!("Change light of {id}"),
            Self::SetCamera { id, .. } => format!("Change camera of {id}"),
            Self::SetEnvironment { .. } => "Change environment".to_owned(),
            Self::Batch { label, .. } => label.clone(),
            Self::LoadScene { scene } => format!("Load scene {}", scene.name),
            Self::Undo => "Undo".to_owned(),
            Self::Redo => "Redo".to_owned(),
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
            _ => false,
        }
    }

    /// IDs created by this (already applied) command.
    pub(crate) fn collect_created(&self, out: &mut Vec<EntityId>) {
        match self {
            Self::Spawn { id: Some(id), .. } => out.push(*id),
            Self::Restore { entities } => out.extend(entities.iter().map(|e| e.id)),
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
                Self::SetMesh { id: *id, mesh: scene.set_component(*id, *mesh)? }
            }
            Self::SetMaterial { id, material } => {
                material.as_ref().map_or(Ok(()), validate_material)?;
                Self::SetMaterial { id: *id, material: scene.set_component(*id, *material)? }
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
