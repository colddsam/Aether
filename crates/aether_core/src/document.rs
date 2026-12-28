//! Versioned scene files.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::components::{EntityRecord, Environment};
use crate::materials::*;
use crate::scene::{Scene, SceneError, validate_environment};

#[derive(Debug, Error)]
pub enum DocumentError {
    #[error("this is not a valid Aether scene file: {0}")]
    Parse(#[from] serde_json::Error),
    #[error(
        "scene file version {found} is not supported (this build reads up to version {supported})"
    )]
    Version { found: u32, supported: u32 },
    #[error("the scene file is inconsistent: {0}")]
    Scene(#[from] SceneError),
}

/// Serialized form of a whole scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SceneDocument {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub environment: Environment,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_graphs: Vec<GraphRecord>,
    /// Parents come before their children.
    pub entities: Vec<EntityRecord>,
}

impl SceneDocument {
    pub const VERSION: u32 = 2;
    /// Version 1 lacks editable meshes, material graphs and images but is otherwise the same.
    const OLDEST: u32 = 1;

    pub fn empty(name: impl Into<String>) -> Self {
        Self {
            version: Self::VERSION,
            name: name.into(),
            environment: Environment::default(),
            images: Vec::new(),
            material_graphs: Vec::new(),
            entities: Vec::new(),
        }
    }

    pub fn capture(scene: &Scene) -> Self {
        Self {
            version: Self::VERSION,
            name: scene.name.clone(),
            environment: scene.environment,
            images: scene
                .images()
                .map(|(id, i)| ImageRecord { id, name: i.name.clone(), file: i.file.clone() })
                .collect(),
            material_graphs: scene
                .graphs()
                .map(|(id, g)| GraphRecord { id, name: g.name.clone(), graph: g.graph.clone() })
                .collect(),
            entities: scene.records(),
        }
    }

    /// Builds a fresh scene, so a bad document never leaves a half-loaded one behind.
    pub fn build(&self) -> Result<Scene, DocumentError> {
        Self::check_version(self.version)?;
        validate_environment(&self.environment)?;
        let mut scene = Scene::new(self.name.clone(), self.environment);
        for ImageRecord { id, name, file } in &self.images {
            let image = ImageAsset { name: name.clone(), file: file.clone() };
            scene.add_image(Some(*id), image)?;
        }
        for GraphRecord { id, name, graph } in &self.material_graphs {
            scene.add_graph(Some(*id), name, graph.clone())?;
        }
        for record in &self.entities {
            scene.insert(record)?;
        }
        scene.refresh();
        Ok(scene)
    }

    fn check_version(found: u32) -> Result<(), DocumentError> {
        if (Self::OLDEST..=Self::VERSION).contains(&found) {
            Ok(())
        } else {
            Err(DocumentError::Version { found, supported: Self::VERSION })
        }
    }

    pub fn to_json(&self) -> Result<String, DocumentError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(json: &str) -> Result<Self, DocumentError> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }
        // Check the version first: a newer file should say so, not fail on an unknown field.
        let Header { version } = serde_json::from_str(json)?;
        Self::check_version(version)?;
        Ok(Self { version: Self::VERSION, ..serde_json::from_str(json)? })
    }
}
