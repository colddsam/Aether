//! Material graphs and images: assets that belong to the scene and are shared by entities.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use aether_asset::{Compiled, ImageFile, ImageId, MaterialGraph};
use serde::{Deserialize, Serialize};

/// Identifies a material graph of the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct GraphId(pub u64);

impl std::fmt::Display for GraphId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug)]
pub struct GraphAsset {
    pub name: String,
    pub graph: Arc<MaterialGraph>,
    /// The shader, if it was made and checked before the game was exported.
    pub compiled: Option<Arc<Compiled>>,
    /// Changes with every edit, also across scenes.
    pub(crate) stamp: u64,
}

impl GraphAsset {
    pub(crate) fn new(name: String, graph: Arc<MaterialGraph>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { name, graph, compiled: None, stamp: NEXT.fetch_add(1, Ordering::Relaxed) }
    }
    pub fn stamp(&self) -> u64 {
        self.stamp
    }
}

#[derive(Clone, Debug)]
pub struct ImageAsset {
    pub name: String,
    pub file: ImageFile,
}

/// A graph as stored in scene files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct GraphRecord {
    pub id: GraphId,
    pub name: String,
    pub graph: Arc<MaterialGraph>,
    /// Only in exported games. See [`GraphAsset::compiled`].
    #[serde(skip)]
    pub compiled: Option<Arc<Compiled>>,
}

/// An image as stored in scene files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ImageRecord {
    pub id: ImageId,
    pub name: String,
    pub file: ImageFile,
}
