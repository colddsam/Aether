//! Ties between the scene and files that another program, such as Blender, edits as well. A link
//! remembers which entities and assets belong to which objects over there, and how both sides
//! were when they last agreed. Comparing and merging is up to `aether_interchange`.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::components::EntityId;
use crate::scene::Scene;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct LinkId(pub u64);

impl std::fmt::Display for LinkId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The file on disk that a link belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkSource {
    /// Relative to the folder of the scene file, with `/` between names, or absolute.
    pub path: String,
    /// SHA-256 of the content that was taken over last, in hexadecimal.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
    /// Take over changes of the file without asking.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LinkedKind {
    Object,
    Collection,
    Material,
    /// The bones and clips of an armature.
    Rig,
}

/// How a part of an object was on both sides when they last agreed, as checksums. They differ if
/// one side cannot hold everything that the other has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Agreed {
    pub ours: String,
    pub theirs: String,
}

/// The faces of an object that have one material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkedPart {
    /// Number of the material in the object.
    pub slot: u32,
    /// The entity that shows them: that of the object, or one below it.
    pub entity: EntityId,
}

/// What moves an object in the other program, such as constraints and drivers. Its clips cannot
/// say that, so only one of both programs can decide where it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Driven {
    /// As the user knows them, such as `Track To (Cart)`.
    pub by: Vec<String>,
    /// They are switched off over there, or will be at the next exchange, and this side decides.
    pub muted: bool,
    /// This side cannot take over, such as for things from libraries.
    pub locked: bool,
}

impl Driven {
    pub const MOST: usize = 64;
    pub const MAX_TEXT: usize = 256;

    /// Whether the other program decides.
    pub fn is_led_there(&self) -> bool {
        !self.muted
    }
}

/// Something that exists on both sides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkedItem {
    pub kind: LinkedKind,
    /// The entity of an object, or the group of a collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<EntityId>,
    /// The entity that a moving light or camera hangs on, and which plays its clips. The other
    /// program does not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<LinkedPart>,
    /// The rig or material graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<u64>,
    /// Other items that this one uses: the collections of an object, the first one being that
    /// whose group it is in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<String>,
    /// The materials of an object, by slot. Empty for slots without one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<String>,
    /// What else than its clips moves an object over there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driven: Option<Driven>,
    /// By the name of the part, such as `transform`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agreed: BTreeMap<String, Agreed>,
}

impl LinkedItem {
    pub fn new(kind: LinkedKind) -> Self {
        Self {
            kind,
            entity: None,
            holder: None,
            parts: Vec::new(),
            asset: None,
            collections: Vec::new(),
            materials: Vec::new(),
            driven: None,
            agreed: BTreeMap::new(),
        }
    }
}

/// Everything that is shared with one file of another program.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Link {
    /// What the other program calls the file, wherever it is stored. Empty if it has no name for
    /// it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<LinkSource>,
    /// The entity that new objects go below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<EntityId>,
    /// By the lasting ID that the other program gave them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub items: BTreeMap<String, LinkedItem>,
}

impl Link {
    const MAX_ITEMS: usize = 200_000;
    const MAX_TEXT: usize = 4096;

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        let is_short = |text: &String| text.len() <= Self::MAX_TEXT;
        let is_name = |text: &String| !text.is_empty() && text.len() <= 128;
        if self.items.len() > Self::MAX_ITEMS {
            return Err("a link can have at most 200000 items");
        }
        if self.file.len() > 128 {
            return Err("the ID of a linked file is too long");
        }
        if let Some(source) = &self.source
            && (source.path.is_empty() || !is_short(&source.path) || source.hash.len() > 128)
        {
            return Err("the path of a linked file is missing or too long");
        }
        for (id, item) in &self.items {
            let agreed = &item.agreed;
            let fits = is_name(id)
                && item.parts.len() <= 4096
                && item.collections.len() <= 4096
                && item.materials.len() <= 65_536
                && item.collections.iter().all(is_name)
                && item.materials.iter().all(|m| m.len() <= 128)
                && item.driven.as_ref().is_none_or(|d| {
                    let is_short = |t: &String| t.len() <= Driven::MAX_TEXT;
                    d.by.len() <= Driven::MOST && d.by.iter().all(is_short)
                })
                && agreed.len() <= 65_536
                && agreed.iter().all(|(name, a)| {
                    is_short(name) && a.ours.len() <= 128 && a.theirs.len() <= 128
                });
            if !fits {
                return Err("an item of a link has too much in it, or a bad ID");
            }
        }
        let assets = self.items.values().filter_map(|i| i.asset);
        if self.entities().map(|e| e.0).chain(assets).any(|id| id == 0 || id > Scene::MAX_ID) {
            return Err("a link names an entity or asset that cannot exist");
        }
        Ok(())
    }

    /// All entities that the link names. Some may have been deleted.
    pub fn entities(&self) -> impl Iterator<Item = EntityId> + '_ {
        let of_items = self.items.values().flat_map(|i| {
            i.entity.into_iter().chain(i.holder).chain(i.parts.iter().map(|p| p.entity))
        });
        self.root.into_iter().chain(of_items)
    }

    /// The ID and the item that an entity belongs to.
    pub fn item_of(&self, entity: EntityId) -> Option<(&str, &LinkedItem)> {
        let is_it = |i: &LinkedItem| {
            [i.entity, i.holder].contains(&Some(entity))
                || i.parts.iter().any(|p| p.entity == entity)
        };
        self.items.iter().find(|(_, i)| is_it(i)).map(|(id, i)| (id.as_str(), i))
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        let of_item = |(id, i): (&String, &LinkedItem)| {
            let agreed: usize =
                i.agreed.iter().map(|(n, a)| n.len() + a.ours.len() + a.theirs.len() + 96).sum();
            id.len() + size_of::<LinkedItem>() + agreed + 16 * i.parts.len()
        };
        self.items.iter().map(of_item).sum()
    }
}

impl Scene {
    /// What moves an entity in the program that it comes from, if that is more than its clips.
    pub fn driven(&self, id: EntityId) -> Option<&Driven> {
        let item = self.links().find_map(|(_, l)| {
            l.link.items.values().find(|i| [i.entity, i.holder].contains(&Some(id)))
        });
        item?.driven.as_ref()
    }

    /// Whether another program decides where an entity is, so that changes here would be lost.
    pub fn is_led_elsewhere(&self, id: EntityId) -> bool {
        self.driven(id).is_some_and(Driven::is_led_there)
    }
}

/// A link of a scene.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkAsset {
    pub name: String,
    pub link: Arc<Link>,
}

/// A link in a scene file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkRecord {
    pub id: LinkId,
    pub name: String,
    pub link: Arc<Link>,
}
