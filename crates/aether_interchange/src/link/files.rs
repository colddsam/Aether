//! Files that know nothing of links, such as glTF and FBX, as packages. Their things have no
//! lasting IDs, so the path of their names has to do.

use std::collections::{BTreeMap, HashMap};

use aether_asset::pak::hash;
use aether_core::{CommandBus, CommandSource};

use super::package::*;
use super::send::{Wanted, send};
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
    let empty = Package { format: FORMAT, file, ..Package::default() };
    let mut package = send(bus.scene(), &empty, &Wanted::All)?.package;
    package.app = format.name().to_owned();

    let mut ids: HashMap<String, String> = HashMap::new();
    let mut taken: BTreeMap<String, usize> = BTreeMap::new();
    let mut unique = |kind: &str, path: String| {
        let count = taken.entry(format!("{kind}{path}")).or_default();
        *count += 1;
        let path = if *count == 1 { path } else { format!("{path}#{count}") };
        (named(kind, &path), path)
    };
    let mut paths: HashMap<String, String> = HashMap::new();
    for o in &package.objects {
        // Parents come first.
        let above = o.parent.as_ref().and_then(|p| paths.get(p));
        let path = above.map_or_else(|| o.name.clone(), |p| format!("{p}/{}", o.name));
        let (id, path) = unique("", path);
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
    package.present = Some(all.cloned().collect());
    Ok(package)
}
