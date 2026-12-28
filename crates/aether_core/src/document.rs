//! Versioned scene files.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::components::{EntityRecord, Environment};
use crate::scene::{Scene, SceneError, validate_environment};

#[derive(Debug, Error)]
pub enum DocumentError {
    #[error("this is not a valid Aether scene file: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("scene file version {found} is not supported (this build reads version {supported})")]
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
    /// Parents come before their children.
    pub entities: Vec<EntityRecord>,
}

impl SceneDocument {
    pub const VERSION: u32 = 1;

    pub fn empty(name: impl Into<String>) -> Self {
        Self {
            version: Self::VERSION,
            name: name.into(),
            environment: Environment::default(),
            entities: Vec::new(),
        }
    }

    pub fn capture(scene: &Scene) -> Self {
        Self {
            version: Self::VERSION,
            name: scene.name.clone(),
            environment: scene.environment,
            entities: scene.records(),
        }
    }

    /// Builds a fresh scene, so a bad document never leaves a half-loaded one behind.
    pub fn build(&self) -> Result<Scene, DocumentError> {
        if self.version != Self::VERSION {
            return Err(DocumentError::Version { found: self.version, supported: Self::VERSION });
        }
        validate_environment(&self.environment)?;
        let mut scene = Scene::new(self.name.clone(), self.environment);
        for record in &self.entities {
            scene.insert(record)?;
        }
        scene.update_world_transforms();
        Ok(scene)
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
        if version != Self::VERSION {
            return Err(DocumentError::Version { found: version, supported: Self::VERSION });
        }
        Ok(serde_json::from_str(json)?)
    }
}
