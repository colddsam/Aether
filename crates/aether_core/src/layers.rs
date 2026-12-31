//! OpenUSD files that parts of the scene come from. The scene only keeps them, so that their
//! layers and variants are still there when the scene is changed or exported again. Reading and
//! writing them is up to `aether_interchange`.

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct LayersId(pub u64);

impl std::fmt::Display for LayersId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The content of a file. Clones share the memory. Serialized as base64.
#[derive(Clone, PartialEq, Eq)]
pub struct FileData(pub Arc<[u8]>);

impl std::fmt::Debug for FileData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FileData({} bytes)", self.0.len())
    }
}

impl Serialize for FileData {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&*self.0))
    }
}

impl<'de> Deserialize<'de> for FileData {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let data = STANDARD.decode(text).map_err(serde::de::Error::custom)?;
        Ok(Self(data.into()))
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for FileData {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "FileData".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "The content of a file, encoded as base64."
        })
    }
}

/// An OpenUSD file with the files that it refers to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Layers {
    /// Path of the file to open, one of `files`.
    pub root: String,
    /// By path, relative to one folder and with `/` between names.
    pub files: BTreeMap<String, FileData>,
}

impl Layers {
    const MAX_FILES: usize = 10_000;

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if !self.files.contains_key(&self.root) {
            return Err("the root layer has to be one of the files");
        }
        if self.files.len() > Self::MAX_FILES {
            return Err("there can be at most 10000 files with layers");
        }
        if !self.files.keys().all(|path| is_inside(path)) {
            return Err("paths of layers have to stay inside one folder");
        }
        Ok(())
    }

    pub fn bytes(&self) -> usize {
        self.files.values().map(|f| f.0.len()).sum()
    }
}

/// Whether a path is relative and does not lead out of its folder.
pub fn is_inside(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':', '\0'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Layers of a scene.
#[derive(Clone, Debug, PartialEq)]
pub struct LayersAsset {
    pub name: String,
    pub layers: Arc<Layers>,
}

/// Layers in a scene file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LayersRecord {
    pub id: LayersId,
    pub name: String,
    pub layers: Arc<Layers>,
}

/// Says that an entity was made from a prim of an OpenUSD file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct UsdPrim {
    pub layers: LayersId,
    /// Path of the prim. It is `/` for the entity that stands for the whole file.
    pub prim: String,
    /// Chosen variants, as `/Prim{set}` and the name of the variant. Only the entity with the
    /// path `/` has any; what is missing is as the file says.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variants: BTreeMap<String, String>,
}

impl UsdPrim {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        let is_short = |text: &String| text.len() <= 4096;
        if !self.prim.starts_with('/') || !is_short(&self.prim) {
            return Err("the path of a prim has to begin with /");
        }
        if self.variants.len() > 4096
            || !self.variants.iter().all(|(set, name)| is_short(set) && is_short(name))
        {
            return Err("there are too many variants, or their names are too long");
        }
        Ok(())
    }
}
