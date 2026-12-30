//! Versioned scene files.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::animation::{RigAsset, RigRecord};
use crate::audio::{SoundAsset, SoundRecord};
use crate::components::{EntityRecord, Environment};
use crate::materials::*;
use crate::scene::{Scene, SceneError, validate_environment};
use crate::scripts::{ScriptAsset, ScriptRecord};
use crate::splats::{SplatAsset, SplatRecord};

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
    /// Captures made of Gaussian splats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splats: Vec<SplatRecord>,
    /// Sound files that audio sources and scripts play.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<SoundRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<ScriptRecord>,
    /// Bones, skins and clips of models.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rigs: Vec<RigRecord>,
    /// Parents come before their children.
    pub entities: Vec<EntityRecord>,
}

pub(crate) fn script_records(scene: &Scene) -> Vec<ScriptRecord> {
    let record = |(id, s): (_, &ScriptAsset)| ScriptRecord {
        id,
        name: s.name.clone(),
        source: s.source.clone(),
    };
    scene.scripts().map(record).collect()
}

impl SceneDocument {
    pub const VERSION: u32 = 6;
    /// Version 1 lacks editable meshes, material graphs and images, version 2 lacks fog and
    /// splats, version 3 lacks physics, audio and scripts, version 4 lacks rigs, and version 5
    /// lacks shapes, blend trees, inverse kinematics and attachments. All are otherwise the same.
    const OLDEST: u32 = 1;

    pub fn empty(name: impl Into<String>) -> Self {
        Self {
            version: Self::VERSION,
            name: name.into(),
            environment: Environment::default(),
            images: Vec::new(),
            material_graphs: Vec::new(),
            splats: Vec::new(),
            sounds: Vec::new(),
            scripts: Vec::new(),
            rigs: Vec::new(),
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
                .map(|(id, g)| GraphRecord {
                    id,
                    name: g.name.clone(),
                    graph: g.graph.clone(),
                    compiled: g.compiled.clone(),
                })
                .collect(),
            // Captures are large, so those that nothing shows any more are left out.
            splats: scene
                .splats()
                .filter(|(id, _)| scene.shows_splats(*id))
                .map(|(id, s)| SplatRecord { id, name: s.name.clone(), cloud: s.cloud.clone() })
                .collect(),
            sounds: scene
                .sounds()
                .map(|(id, s)| SoundRecord { id, name: s.name.clone(), file: s.file.clone() })
                .collect(),
            scripts: script_records(scene),
            rigs: scene
                .rigs()
                .map(|(id, r)| RigRecord { id, name: r.name.clone(), rig: r.rig.clone() })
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
        for GraphRecord { id, name, graph, compiled } in &self.material_graphs {
            scene.add_graph(Some(*id), name, graph.clone(), compiled.clone())?;
        }
        for SplatRecord { id, name, cloud } in &self.splats {
            let asset = SplatAsset { name: name.clone(), cloud: cloud.clone() };
            scene.add_splats(Some(*id), asset)?;
        }
        for SoundRecord { id, name, file } in &self.sounds {
            let sound = SoundAsset { name: name.clone(), file: file.clone() };
            scene.add_sound(Some(*id), sound)?;
        }
        for ScriptRecord { id, name, source } in &self.scripts {
            let script = ScriptAsset { name: name.clone(), source: source.clone() };
            scene.add_script(Some(*id), script)?;
        }
        for RigRecord { id, name, rig } in &self.rigs {
            scene.add_rig(Some(*id), RigAsset { name: name.clone(), rig: rig.clone() })?;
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
