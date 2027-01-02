//! What files that Unreal Engine wrote need beyond their format: shapes for collisions and for
//! the distance are not things to see, and a list of the actors can lie next to the file.
//!
//! Unreal's glTF files have names but no lasting IDs, and no physics. So the connector in
//! `integrations/unreal` writes `<name>.actors.json` beside `<name>.glb`. Files without the list
//! are read as well.

use std::collections::{HashMap, HashSet};

use aether_core::interchange::clean_name;
use aether_core::{Body, EngineCommand, EntityId, EntityRecord, Joint};
use serde::Deserialize;

use crate::link::JointInfo;
use crate::{Error, Source};

/// Before 2 there were no joints, and nothing said whether all of the level was there.
const FORMAT: u32 = 2;
const MAX_ACTORS: usize = 100_000;

#[derive(Debug, Deserialize)]
pub(crate) struct Actors {
    format: u32,
    /// Whether all of the level was loaded. Otherwise missing actors were not deleted.
    #[serde(default = "yes")]
    pub whole: bool,
    actors: Vec<Actor>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub(crate) struct Actor {
    /// Stays the same while the actor exists.
    pub id: String,
    /// What Unreal calls it in files and in its list of actors.
    name: String,
    label: String,
    /// Only for those that move by physics.
    #[serde(default)]
    mass: Option<f32>,
    #[serde(default)]
    simulates: bool,
    /// Names the other actor by its ID.
    #[serde(default)]
    joint: Option<JointInfo>,
}

/// The list next to a file, if there is one.
pub(crate) fn actors(source: &Source<'_>) -> Result<Option<Actors>, Error> {
    let Some(data) = (source.files)(&format!("{}.actors.json", source.stem())) else {
        return Ok(None);
    };
    let damaged = |e: &dyn std::fmt::Display| Error::damaged(format!("the list of actors: {e}"));
    let list: Actors = serde_json::from_slice(&data).map_err(|e| damaged(&e))?;
    if !(1..=FORMAT).contains(&list.format) {
        return Err(Error::unsupported(format!(
            "the list of actors has format {}, and only those up to {FORMAT} are known. Use the \
             same version of the connector and the editor",
            list.format
        )));
    }
    if list.actors.len() > MAX_ACTORS {
        return Err(Error::Limit("the list has too many actors (at most 100000)"));
    }
    let mut seen = HashSet::new();
    if !list.actors.iter().all(|a| (1..=64).contains(&a.id.len()) && seen.insert(&a.id)) {
        return Err(damaged(&"an ID is unusable or not unique"));
    }
    Ok(Some(list))
}

impl Actors {
    /// Whether it would name the joints of the level.
    pub fn knows_joints(&self) -> bool {
        self.format >= 2
    }

    /// The label, unless it could also mean another actor.
    fn shown<'a>(&'a self, actor: &'a Actor) -> &'a str {
        let others = || self.actors.iter().filter(|a| a.id != actor.id);
        let first = self.actors.iter().find(|a| a.label == actor.label);
        let is_first = first.is_some_and(|a| a.id == actor.id);
        if is_first && others().all(|a| a.name != actor.label) { &actor.label } else { &actor.name }
    }

    /// Finds the actor of each name. Names of actors are unique in a level, labels are not, so
    /// things with the same label are taken in their order.
    pub fn matching<'a>(&'a self, names: impl Iterator<Item = &'a str>) -> Vec<Option<&'a Actor>> {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, a) in self.actors.iter().enumerate().rev() {
            by_name.entry(clean_name(&a.label)).or_default().push(i);
        }
        for (i, a) in self.actors.iter().enumerate() {
            by_name.entry(clean_name(&a.name)).or_default().push(i);
        }
        let mut free = vec![true; self.actors.len()];
        let mut find = |name: &str| {
            let places = by_name.get_mut(name)?;
            while let Some(i) = places.pop() {
                if std::mem::replace(&mut free[i], false) {
                    return Some(&self.actors[i]);
                }
            }
            None
        };
        names.map(&mut find).collect()
    }
}

/// The thing that a shape belongs to, if its name follows Unreal's rules: `UCX_Rock_01` is a
/// shape for collisions of `Rock`, and `Rock_LOD1` what it looks like from afar.
fn owner<'a>(name: &'a str, has: &impl Fn(&str) -> bool) -> Option<(&'a str, bool)> {
    let collision = ["UCX_", "UBX_", "USP_", "UCP_"].iter().find_map(|p| name.strip_prefix(p));
    if let Some(of) = collision {
        let numbered = of.rsplit_once('_').filter(|(_, n)| n.bytes().all(|b| b.is_ascii_digit()));
        let found = std::iter::once(of).chain(numbered.map(|(of, _)| of));
        return found.into_iter().find(|of| has(of)).map(|of| (of, true));
    }
    let (of, level) = name.rsplit_once("_LOD")?;
    let is_lower = level.parse::<u8>().is_ok_and(|n| n > 0);
    (is_lower && (has(of) || has(&format!("{of}_LOD0")))).then_some((of, false))
}

/// Leaves out shapes that nobody is meant to see, and takes over what the list says.
pub(crate) fn tidy(command: &mut EngineCommand, source: &Source<'_>) -> Result<Vec<String>, Error> {
    let EngineCommand::Batch { commands, .. } = command else { return Ok(Vec::new()) };
    let restored = commands.iter_mut().find_map(|c| match c {
        EngineCommand::Restore { entities } => Some(entities),
        _ => None,
    });
    let Some(entities) = restored else { return Ok(Vec::new()) };
    let mut warnings = leave_out(entities);
    if let Some(actors) = actors(source)? {
        // The first entity stands for the file.
        let names: Vec<String> = entities[1..].iter().map(|r| r.entity.name.clone()).collect();
        let found = actors.matching(names.iter().map(String::as_str));
        let entity_of: HashMap<&str, EntityId> = (entities[1..].iter().zip(&found))
            .filter_map(|(record, actor)| Some((actor.as_ref()?.id.as_str(), record.id)))
            .collect();
        for (record, actor) in entities[1..].iter_mut().zip(found) {
            let Some(actor) = actor else { continue };
            record.entity.name = clean_name(actors.shown(actor));
            if actor.simulates && record.entity.mesh.is_none() {
                warnings.push(format!(
                    "{}: physics stays in Unreal, since it has no mesh",
                    actor.label
                ));
            } else if actor.simulates {
                let body = Body { mass: actor.mass, ..Body::default() };
                match body.validate() {
                    Ok(()) => record.entity.body = Some(body),
                    Err(e) => warnings.push(format!("the body of {}: {e}", actor.label)),
                }
            }
            if let Some(joint) = actor.joint.as_ref().filter(|_| record.entity.body.is_some()) {
                match joint_of(joint, |id| entity_of.get(id).copied()) {
                    Ok(joint) => record.entity.joint = Some(joint),
                    Err(e) => warnings.push(format!("the joint of {}: {e}", actor.label)),
                }
            }
        }
    }
    Ok(warnings)
}

fn joint_of(info: &JointInfo, entity: impl Fn(&str) -> Option<EntityId>) -> Result<Joint, String> {
    let other = match &info.other {
        Some(id) => Some(entity(id).ok_or("what it is tied to is not in the file")?),
        None => None,
    };
    let JointInfo { kind, anchor, other_anchor, compliance, damping, .. } = *info;
    let joint = Joint { kind, other, anchor, other_anchor, compliance, damping };
    joint.validate().map_err(|e| e.to_string())?;
    Ok(joint)
}

fn leave_out(entities: &mut Vec<EntityRecord>) -> Vec<String> {
    let names: HashSet<&str> =
        entities.iter().filter(|r| r.entity.mesh.is_some()).map(|r| &*r.entity.name).collect();
    let has = |name: &str| names.contains(name);
    let parents: HashSet<_> = entities.iter().filter_map(|r| r.parent).collect();
    let mut left = [0, 0];
    let goes: Vec<bool> = entities
        .iter()
        .map(|r| {
            let is_free = r.entity.mesh.is_some() && !parents.contains(&r.id);
            let found = owner(&r.entity.name, &has).filter(|_| is_free);
            if let Some((_, collision)) = found {
                left[usize::from(!collision)] += 1;
            }
            found.is_some()
        })
        .collect();
    // Those behind a missing one move up.
    let mut gone: HashMap<_, Vec<usize>> = HashMap::new();
    for (r, _) in entities.iter().zip(&goes).filter(|(_, goes)| **goes) {
        gone.entry(r.parent).or_default().push(r.index);
    }
    let mut goes = goes.into_iter();
    entities.retain(|_| !goes.next().unwrap_or(false));
    for r in entities.iter_mut() {
        let before = gone.get(&r.parent).map_or(0, |g| g.iter().filter(|&&i| i < r.index).count());
        r.index -= before;
    }
    let texts = ["shapes for collisions", "shapes for the distance"];
    let said = left.iter().zip(texts).filter(|(n, _)| **n > 0);
    said.map(|(n, what)| format!("{n} {what} were left out")).collect()
}
