//! The files behind an OpenUSD stage. They are kept in memory, so stages open the same way in
//! browsers, and nothing outside the folder of the main file is ever read.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Cursor};
use std::sync::Arc;

use aether_core::{FileData, Layers};
use openusd::vt::Value;
use openusd::{ar, sdf, usd, usdz};

use crate::{Error, Source, inside, materialx};

const MAX_FILES: usize = 10_000;
const MAX_BYTES: usize = 2 << 30;
const SESSION: &str = "__aether_session.usda";
/// MaterialX documents are translated; stages find the result under this name.
const TRANSLATED: &str = ".aether.usda";

/// Where a file can be that is called `path` in a file of `folder`.
fn places(folder: &str, path: &str) -> Vec<String> {
    let path = path.replace('\\', "/");
    let name = path.rsplit('/').next().unwrap_or("").to_owned();
    let below = |path: &str| {
        if folder.is_empty() { path.to_owned() } else { format!("{folder}/{path}") }
    };
    // Paths that begin without a dot may also be meant from the main folder.
    let all = [below(&path), path.clone(), below(&name), name.clone(), format!("textures/{name}")];
    let mut out: Vec<String> = Vec::new();
    for path in all.iter().filter_map(|p| inside(p)) {
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

struct Memory {
    files: Arc<BTreeMap<String, FileData>>,
    /// Files that belong to this opening only.
    extra: HashMap<String, Vec<u8>>,
}

impl Memory {
    fn has(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.extra.contains_key(path)
    }
}

impl ar::Resolver for Memory {
    fn create_identifier(&self, path: &str, anchor: Option<&ar::ResolvedPath>) -> String {
        let anchor = anchor.map(|a| a.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let places = places(folder(&anchor), path);
        for place in &places {
            let translated = format!("{place}{TRANSLATED}");
            if self.has(&translated) {
                return translated;
            }
            if self.has(place) {
                return place.clone();
            }
        }
        places.into_iter().next().unwrap_or_else(|| path.to_owned())
    }

    fn resolve(&self, path: &str) -> Option<ar::ResolvedPath> {
        self.has(path).then(|| ar::ResolvedPath::new(path))
    }

    fn resolve_for_new_asset(&self, _: &str) -> Option<ar::ResolvedPath> {
        None
    }

    fn open_asset(&self, path: &ar::ResolvedPath) -> io::Result<Box<dyn ar::Asset>> {
        let path = path.to_string_lossy().replace('\\', "/");
        let data = match (self.extra.get(&path), self.files.get(&path)) {
            (Some(data), _) => ar::AssetBuffer::from(data.clone()),
            (None, Some(data)) => ar::AssetBuffer::from(data.0.clone()),
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        Ok(Box::new(Cursor::new(data)))
    }

    fn modification_timestamp(
        &self,
        _: &str,
        _: &ar::ResolvedPath,
    ) -> Option<std::time::SystemTime> {
        None
    }
}

/// The content of a file that a stage names, which can be inside a package.
pub(super) fn content(layers: &Layers, path: &str) -> Option<Vec<u8>> {
    if let Some(data) = layers.files.get(path) {
        return Some(data.0.to_vec());
    }
    let (package, inner) = path.strip_suffix(']')?.split_once('[')?;
    let data = layers.files.get(package)?.0.clone();
    let mut archive = usdz::Archive::from_bytes(data).ok()?;
    let entry = archive.entry(inner).ok()?;
    Some(entry.to_vec())
}

fn is_layer(path: &str) -> bool {
    let end = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(end.as_str(), "usd" | "usda" | "usdc")
}

/// Every file that a layer names, whichever variants are chosen.
fn dependencies(data: &[u8], name: &str) -> Result<Vec<String>, Error> {
    let layer = sdf::Layer::from_bytes(name, data.to_vec()).map_err(Error::damaged)?;
    let data = sdf::Data::from_abstract(layer.data()).map_err(Error::damaged)?;
    let mut out = Vec::new();
    for (_, spec) in data.iter() {
        for (field, value) in &spec.fields {
            match value {
                Value::StringVec(paths) if field == "subLayers" => {
                    out.extend(paths.iter().cloned())
                }
                Value::ReferenceListOp(list) => {
                    out.extend(list.iter().map(|r| r.asset_path.to_string()))
                }
                Value::PayloadListOp(list) => {
                    out.extend(list.iter().map(|p| p.asset_path.to_string()))
                }
                Value::Payload(p) => out.push(p.asset_path.to_string()),
                value if value.holds_asset_paths() => {
                    let _ = value.map_asset_paths(|path| {
                        out.push(path.as_str().to_owned());
                        path
                    });
                }
                _ => {}
            }
        }
    }
    out.retain(|p| !p.is_empty());
    out.sort();
    out.dedup();
    Ok(out)
}

/// Collects a file with all that it refers to, and says what is missing.
pub(super) fn gather(source: &Source<'_>, warnings: &mut Vec<String>) -> Result<Layers, Error> {
    let mut files: BTreeMap<String, FileData> = BTreeMap::new();
    let mut root = source.name.replace(['\\', ':', '/', '[', ']'], "_");
    let is_package = source.data.starts_with(b"PK\x03\x04");
    if is_package {
        let mut archive =
            usdz::Archive::from_bytes(source.data.to_vec()).map_err(Error::damaged)?;
        root = archive
            .root_entry()
            .map_err(Error::damaged)?
            .ok_or_else(|| Error::damaged("the package has no layer"))?;
        let mut total = 0usize;
        for name in archive.entry_names().map_err(Error::damaged)? {
            // Folders are entries without content.
            let Some(path) = inside(&name).filter(|_| !name.ends_with('/')) else { continue };
            let data = archive.entry(&name).map_err(Error::damaged)?.to_vec();
            total = total.saturating_add(data.len());
            if total > MAX_BYTES || files.len() >= MAX_FILES {
                return Err(Error::Limit("the package is too large"));
            }
            files.insert(path, FileData(data.into()));
        }
        root = inside(&root).ok_or_else(|| Error::damaged("the root layer has no usable name"))?;
    } else {
        if !is_layer(&root) {
            root.push_str(".usda");
        }
        files.insert(root.clone(), FileData(source.data.into()));
    }
    let mut open = vec![root.clone()];
    let mut seen: std::collections::HashSet<String> = open.iter().cloned().collect();
    let mut total = 0usize;
    while let Some(path) = open.pop() {
        let data = files[&path].0.clone();
        let names = if is_layer(&path) {
            match dependencies(&data, &path) {
                Ok(names) => names,
                Err(error) if path == root => return Err(error),
                Err(error) => {
                    warnings.push(format!("{path} was not read: {error}"));
                    continue;
                }
            }
        } else if path.ends_with(".mtlx") {
            materialx::files_of(&crate::text::decode(&data))
        } else {
            continue;
        };
        for name in names {
            // What is behind a bracket is inside a package.
            let name = name.split_once('[').map_or(name.as_str(), |(package, _)| package);
            let places = places(folder(&path), name);
            let mut found = places.iter().find(|p| files.contains_key(*p)).cloned();
            if found.is_none()
                && !is_package
                && let Some((place, data)) =
                    places.iter().find_map(|p| Some((p.clone(), (source.files)(p)?)))
            {
                total = total.saturating_add(data.len());
                if total > MAX_BYTES || files.len() >= MAX_FILES {
                    return Err(Error::Limit("the file refers to too much data"));
                }
                files.insert(place.clone(), FileData(data.into()));
                found = Some(place);
            }
            match found {
                Some(place) => {
                    if seen.insert(place.clone()) {
                        open.push(place);
                    }
                }
                None => warnings.push(format!("{name} was not found")),
            }
        }
    }
    warnings.sort();
    warnings.dedup();
    Ok(Layers { root, files })
}

/// Opens the stage with some variants chosen, given as `/Prim{set}` and the name.
pub(super) fn open(
    layers: &Layers,
    variants: &BTreeMap<String, String>,
) -> Result<usd::Stage, Error> {
    let mut extra = HashMap::new();
    for (path, data) in &layers.files {
        if path.ends_with(".mtlx")
            && let Ok(text) = materialx::to_usda(&crate::text::decode(&data.0))
        {
            extra.insert(format!("{path}{TRANSLATED}"), text.into_bytes());
        }
    }
    extra.insert(SESSION.to_owned(), session(variants)?.into_bytes());
    let memory = Memory { files: Arc::new(layers.files.clone()), extra };
    usd::Stage::builder()
        .resolver(memory)
        .session_layer(SESSION)
        .open(&layers.root)
        .map_err(Error::damaged)
}

/// Text in quotes.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Splits `/Prim{set}`.
pub(super) fn split_set(key: &str) -> Option<(&str, &str)> {
    key.strip_suffix('}')?.rsplit_once('{')
}

/// Splits a path into names, if it is one of a prim.
pub(super) fn prim_names(path: &str) -> Result<Vec<&str>, Error> {
    let parsed = sdf::Path::new(path).map_err(Error::damaged)?;
    if !parsed.is_abs() || !parsed.is_prim() || path.contains(['{', '}', '.', '[']) {
        return Err(Error::damaged(format!("{path:?} is not the path of a prim")));
    }
    Ok(path[1..].split('/').collect())
}

/// Choices for one layer.
pub(super) fn selections(variants: &BTreeMap<String, String>, prim: &str) -> String {
    let own = variants.iter().filter_map(|(key, variant)| {
        let (path, set) = split_set(key)?;
        (path == prim).then(|| format!("string {} = {}", quoted_name(set), quoted(variant)))
    });
    let own: Vec<String> = own.collect();
    if own.is_empty() { String::new() } else { format!("variants = {{ {} }}", own.join("; ")) }
}

/// Names in dictionaries only need quotes if they have special signs.
fn quoted_name(name: &str) -> String {
    let is_plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if is_plain { name.to_owned() } else { quoted(name) }
}

fn session(variants: &BTreeMap<String, String>) -> Result<String, Error> {
    #[derive(Default)]
    struct Tree<'a>(BTreeMap<&'a str, Tree<'a>>);
    fn write(tree: &Tree<'_>, path: &str, variants: &BTreeMap<String, String>, out: &mut String) {
        for (name, below) in &tree.0 {
            let path = format!("{path}/{name}");
            out.push_str(&format!("over \"{name}\" ({})\n{{\n", selections(variants, &path)));
            write(below, &path, variants, out);
            out.push_str("}\n");
        }
    }
    let mut root = Tree::default();
    for key in variants.keys() {
        let (path, _) =
            split_set(key).ok_or_else(|| Error::damaged(format!("{key:?} is no variant set")))?;
        let mut at = &mut root;
        for name in prim_names(path)? {
            at = at.0.entry(name).or_default();
        }
    }
    let mut out = "#usda 1.0\n\n".to_owned();
    write(&root, "", variants, &mut out);
    Ok(out)
}
