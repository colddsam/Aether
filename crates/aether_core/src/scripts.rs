//! Gameplay scripts of the scene, as text or as a graph. `aether_script` runs them while the
//! scene plays.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::logic_graph::LogicGraph;
use crate::scene::SceneError;

/// Identifies a script of the scene. Several entities can run the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ScriptId(pub u64);

impl std::fmt::Display for ScriptId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Clones share the memory.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScriptSource {
    /// Rhai source text. It may have errors; the console then shows them.
    Code { code: Arc<str> },
    /// Nodes that are turned into Rhai source.
    Graph { graph: Arc<LogicGraph> },
}

impl PartialEq for ScriptSource {
    fn eq(&self, other: &Self) -> bool {
        self.address() == other.address()
            || match (self, other) {
                (Self::Code { code: a }, Self::Code { code: b }) => a == b,
                (Self::Graph { graph: a }, Self::Graph { graph: b }) => a == b,
                _ => false,
            }
    }
}

impl ScriptSource {
    pub fn code(code: impl Into<Arc<str>>) -> Self {
        Self::Code { code: code.into() }
    }
    pub fn graph(graph: LogicGraph) -> Self {
        Self::Graph { graph: Arc::new(graph) }
    }
    /// Identifies the content cheaply: equal for clones, different for other live sources.
    pub fn address(&self) -> usize {
        match self {
            Self::Code { code } => code.as_ptr() as usize,
            Self::Graph { graph } => Arc::as_ptr(graph) as usize,
        }
    }
    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Self::Code { code } => code.len(),
            Self::Graph { graph } => graph.nodes().count() * 200,
        }
    }
    /// Whether it is short enough for a scene.
    pub fn validate(&self) -> Result<(), SceneError> {
        match self {
            Self::Code { code } if code.len() > MAX_CODE => {
                Err(SceneError::InvalidValue("a script can have at most 1 MB of text"))
            }
            _ => Ok(()),
        }
    }
}

const MAX_CODE: usize = 1 << 20;

#[derive(Clone, Debug)]
pub struct ScriptAsset {
    pub name: String,
    pub source: ScriptSource,
}

/// A script as stored in scene files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ScriptRecord {
    pub id: ScriptId,
    pub name: String,
    pub source: ScriptSource,
}

/// Scripts are also files, so their names have to work as file names everywhere.
pub fn check_script_name(name: &str) -> Result<(), SceneError> {
    let is_reserved = || {
        let name = name.to_ascii_lowercase();
        let is_port = ["com", "lpt"].iter().any(|port| {
            name.strip_prefix(port)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        });
        is_port || ["con", "prn", "aux", "nul"].contains(&name.as_str())
    };
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ');
    if name.is_empty()
        || name.len() > 64
        || name.trim() != name
        || !name.chars().all(allowed)
        || is_reserved()
    {
        return Err(SceneError::InvalidValue(
            "a script's name needs 1 to 64 letters, digits, spaces, - or _, and must work as a \
             file name",
        ));
    }
    Ok(())
}
