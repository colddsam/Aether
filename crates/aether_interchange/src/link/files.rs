//! Files that know nothing of links, such as glTF and FBX, as packages. Their things have no
//! lasting IDs, so the path of their names has to do.

use std::collections::{BTreeMap, HashMap};

use aether_asset::pak::hash;
use aether_core::{CommandBus, CommandSource, EntityDesc, EntityId, Link, Scene};

use super::gameplay;
use super::package::*;
use super::send::{Wanted, collect, send};
use super::state::{BODY, CORNERS};
use crate::{Error, Format, Source, import};

/// An ID made from names. Long ones are shortened to a checksum.
fn named(kind: &str, path: &str) -> String {
    let id = format!("{kind}{path}");
    if id.len() <= 100 { id } else { format!("{kind}{}", &hash(path.as_bytes())[..40]) }
}

/// Reads a file so that it can be compared with what was read from it before. A thing that got
/// another name or parent counts as a new one.
pub fn from_file(format: Format, source: &Source<'_>, file: FileInfo) -> Result<Package, Error> {
    // The usual import into an empty scene, seen as another program would see it.
    let mut bus = CommandBus::default();
    let new = import(bus.scene(), format, source)?;
    bus.dispatch(CommandSource::System, new.command).map_err(Error::damaged)?;
    // Most files say nothing about bodies, so those that were added here stay. The same goes for
    // what a format cannot hold.
    let actors = if format == Format::Glb { crate::unreal::actors(source)? } else { None };
    let mut silent = Vec::new();
    if actors.is_none() {
        silent.push(BODY.to_owned());
    }
    let knows_joints = actors.as_ref().is_some_and(|a| a.knows_joints());
    let is_silent = |field: &&str| !knows_joints || *field != gameplay::JOINT;
    silent.extend(gameplay::FIELDS.into_iter().filter(is_silent).map(str::to_owned));
    if matches!(format, Format::Obj | Format::Stl | Format::Ply) {
        silent.push(CORNERS.to_owned());
    }
    let empty = Package { format: FORMAT, file, silent, ..Package::default() };
    let mut package = send(bus.scene(), &empty, &Wanted::All)?.package;
    package.app = format.name().to_owned();
    if knows_joints {
        package.shy.push(gameplay::JOINT.to_owned());
    }

    let mut ids: HashMap<String, String> = HashMap::new();
    let mut taken: BTreeMap<String, usize> = BTreeMap::new();
    let mut unique = |kind: &str, path: String| {
        let count = taken.entry(format!("{kind}{path}")).or_default();
        *count += 1;
        let path = if *count == 1 { path } else { format!("{path}#{count}") };
        (named(kind, &path), path)
    };
    let mut paths: HashMap<String, String> = HashMap::new();
    let names = package.objects.iter().map(|o| o.name.as_str());
    let is_whole = actors.as_ref().is_none_or(|a| a.whole);
    let actors = actors.as_ref().map(|a| a.matching(names)).unwrap_or_default();
    for (i, o) in package.objects.iter().enumerate() {
        // Parents come first.
        let above = o.parent.as_ref().and_then(|p| paths.get(p));
        let path = above.map_or_else(|| o.name.clone(), |p| format!("{p}/{}", o.name));
        let (mut id, path) = unique("", path);
        // Actors stay the same if they get another name or parent.
        if let Some(Some(actor)) = actors.get(i) {
            id = named("actor:", &actor.id);
        }
        paths.insert(o.id.clone(), path);
        ids.insert(format!("{}/rig", o.id), format!("{id}/rig"));
        ids.insert(o.id.clone(), id);
    }
    for m in &package.materials {
        ids.insert(m.id.clone(), unique("material:", m.name.clone()).0);
    }
    let change = |id: &mut String| {
        if let Some(new) = ids.get(id.as_str()) {
            id.clone_from(new);
        }
    };
    for o in &mut package.objects {
        o.id = ids.get(&o.id).cloned().unwrap_or_default();
        o.parent.iter_mut().chain(&mut o.rig).chain(&mut o.materials).for_each(change);
        o.joint.iter_mut().filter_map(|j| j.other.as_mut()).for_each(change);
        o.fields.clear();
    }
    for m in &mut package.materials {
        change(&mut m.id);
        m.fields.clear();
    }
    for r in &mut package.rigs {
        change(&mut r.id);
        change(&mut r.object);
        r.fields.clear();
    }
    package.receipts.clear();
    package.removed.clear();
    package.warnings.extend(new.warnings);
    let all = (package.objects.iter().map(|o| &o.id))
        .chain(package.materials.iter().map(|m| &m.id))
        .chain(package.rigs.iter().map(|r| &r.id));
    package.present = is_whole.then(|| all.cloned().collect());
    if !is_whole {
        let text =
            "a part of the level was not loaded, so nothing that is missing counts as deleted";
        package.warnings.push(text.to_owned());
    }
    Ok(package)
}

/// Everything in the scene, or an entity with what is below it, for a file that another program
/// reads. Things keep their IDs from file to file as long as the file keeps its name.
pub fn to_package(scene: &Scene, root: Option<EntityId>, name: &str) -> Result<Package, Error> {
    let file = FileInfo { id: named("aether:", name), name: name.to_owned(), path: String::new() };
    let empty = Package { format: FORMAT, file, ..Package::default() };
    let wanted = root.map_or(Wanted::All, |root| Wanted::Below(vec![root]));
    let mut package = collect(scene, &Link::default(), &empty, &wanted)?.package;
    for o in &mut package.objects {
        o.fields.clear();
    }
    package.materials.iter_mut().for_each(|m| m.fields.clear());
    package.rigs.iter_mut().for_each(|r| r.fields.clear());
    package.receipts.clear();
    let all = (package.objects.iter().map(|o| &o.id))
        .chain(package.materials.iter().map(|m| &m.id))
        .chain(package.rigs.iter().map(|r| &r.id));
    package.present = Some(all.cloned().collect());
    let records: Vec<_> = match root {
        Some(root) => scene.subtree(root),
        None => scene.roots().iter().flat_map(|r| scene.subtree(*r)).collect(),
    };
    package.warnings.extend(aether_core::interchange::lost_motion(&records));
    type Has = fn(&EntityDesc) -> bool;
    let kinds: [(Has, &str); 2] = [
        (|e| e.splats.is_some(), "point clouds"),
        (|e| e.usd.is_some(), "layers of OpenUSD files"),
    ];
    for (has, what) in kinds {
        let has = records.iter().map(|r| &r.entity).filter(|e| has(e));
        let names: Vec<&str> = has.map(|e| &*e.name).collect();
        if !names.is_empty() {
            package.warnings.push(format!("{what} are not in packages: {}", names.join(", ")));
        }
    }
    let with_scripts = records.iter().map(|r| &r.entity).filter(|e| e.script.is_some());
    let names: Vec<&str> = with_scripts.map(|e| &*e.name).collect();
    if !names.is_empty() {
        let names = names.join(", ");
        package.warnings.push(format!("scripts go along as text, and run in Aether only: {names}"));
    }
    Ok(package)
}
