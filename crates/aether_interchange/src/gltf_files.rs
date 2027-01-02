//! glTF whose buffers and images are files of their own, to and from the single file that the
//! rest of the engine uses.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use crate::text::Names;
use crate::{Error, Source, inside, textures};

fn bad(what: &str) -> Error {
    Error::damaged(what)
}

/// The JSON and the binary part of a `.glb` file.
pub(crate) fn chunks(data: &[u8]) -> Result<(Value, &[u8]), Error> {
    let word = |at: usize| {
        let bytes = data.get(at..at + 4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize)
    };
    let (mut json, mut bin, mut at) = (None, &[][..], 12);
    while let (Some(size), Some(kind)) = (word(at), data.get(at + 4..at + 8)) {
        let end = (at + 8).checked_add(size).ok_or_else(|| bad("a part is too large"))?;
        let part = data.get(at + 8..end).ok_or_else(|| bad("it is cut off"))?;
        match kind {
            b"JSON" => json = Some(serde_json::from_slice(part).map_err(Error::damaged)?),
            b"BIN\0" => bin = part,
            _ => {}
        }
        at = end;
    }
    Ok((json.ok_or_else(|| bad("it has no JSON part"))?, bin))
}

pub(crate) fn pack(root: &Value, mut bin: Vec<u8>) -> Result<Vec<u8>, Error> {
    let mut text = serde_json::to_vec(root).map_err(Error::damaged)?;
    text.resize(text.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let total = 28 + text.len() + bin.len();
    let size = |n: usize| {
        u32::try_from(n).map(u32::to_le_bytes).map_err(|_| Error::Limit("the file exceeds 4 GB"))
    };
    let mut out = Vec::with_capacity(total);
    out.extend(b"glTF\x02\0\0\0");
    out.extend(size(total)?);
    for (kind, part) in [(b"JSON", &text), (b"BIN\0", &bin)] {
        out.extend(size(part.len())?);
        out.extend(kind);
        out.extend(part);
    }
    Ok(out)
}

fn unescape(uri: &str) -> String {
    let mut out = Vec::with_capacity(uri.len());
    let mut rest = uri.as_bytes();
    while let [first, after @ ..] = rest {
        let code = after.get(..2).and_then(|c| std::str::from_utf8(c).ok());
        let code = code.and_then(|c| u8::from_str_radix(c, 16).ok());
        if let (b'%', Some(code)) = (first, code) {
            out.push(code);
            rest = &after[2..];
        } else {
            out.push(*first);
            rest = after;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn fetch(source: &Source<'_>, uri: &str) -> Result<Vec<u8>, Error> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (_, data) = data.split_once(";base64,").ok_or_else(|| bad("a data URI is unknown"))?;
        return STANDARD.decode(data.trim()).map_err(Error::damaged);
    }
    let path = inside(&unescape(uri)).ok_or_else(|| {
        Error::unsupported(format!("the file refers to {uri}, which is outside its folder"))
    })?;
    (source.files)(&path).ok_or_else(|| {
        Error::unsupported(format!(
            "the file refers to {path}, which was not found; export it as a single .glb file"
        ))
    })
}

/// Everything in one `.glb` file.
pub(crate) fn join(source: &Source<'_>) -> Result<Vec<u8>, Error> {
    let is_binary = source.data.starts_with(b"glTF");
    let (mut root, bin) = if is_binary {
        chunks(source.data)?
    } else {
        (serde_json::from_slice(source.data).map_err(Error::damaged)?, &[][..])
    };
    let has_uri = |list: &str| {
        root[list].as_array().is_some_and(|l| l.iter().any(|v| v.get("uri").is_some()))
    };
    if is_binary && !has_uri("buffers") && !has_uri("images") {
        return Ok(source.data.to_vec());
    }
    let mut all = Vec::new();
    let mut starts = Vec::new();
    for buffer in root["buffers"].as_array().into_iter().flatten() {
        let length = buffer["byteLength"].as_u64().and_then(|n| usize::try_from(n).ok());
        let length = length.ok_or_else(|| bad("a buffer has no length"))?;
        let part = match buffer["uri"].as_str() {
            Some(uri) => fetch(source, uri)?,
            None => bin.to_vec(),
        };
        all.resize(all.len().next_multiple_of(8), 0);
        starts.push(all.len());
        all.extend(part.get(..length).ok_or_else(|| bad("a buffer is cut off"))?);
    }
    for view in root.get_mut("bufferViews").and_then(Value::as_array_mut).into_iter().flatten() {
        let buffer = view["buffer"].as_u64().and_then(|b| starts.get(b as usize));
        let start = *buffer.ok_or_else(|| bad("a view has no buffer"))? as u64;
        let offset = view["byteOffset"].as_u64().unwrap_or(0);
        let offset = offset.checked_add(start).ok_or_else(|| bad("a view is out of place"))?;
        view["buffer"] = json!(0);
        view["byteOffset"] = json!(offset);
    }
    let mut views = root["bufferViews"].as_array().cloned().unwrap_or_default();
    for image in root.get_mut("images").and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(uri) = image["uri"].as_str().map(str::to_owned) else { continue };
        // Images that are missing or unreadable are left out, as in single files.
        let data = fetch(source, &uri).ok();
        let data = data.and_then(|d| Some(textures::read(&d).ok()?.0));
        let (data, kind) =
            data.as_ref().map_or((&[0][..], "image/png"), |d| (d.data(), d.mime_type()));
        all.resize(all.len().next_multiple_of(4), 0);
        views.push(json!({"buffer": 0, "byteOffset": all.len(), "byteLength": data.len()}));
        all.extend(data);
        let name = unescape(uri.rsplit('/').next().unwrap_or("Image"));
        let name = if uri.starts_with("data:") { "Image".to_owned() } else { name };
        let name = image["name"].as_str().map_or(name, str::to_owned);
        *image = json!({"name": name, "bufferView": views.len() - 1, "mimeType": kind});
    }
    if !views.is_empty() {
        root["bufferViews"] = Value::Array(views);
    }
    if !all.is_empty() {
        root["buffers"] = json!([{"byteLength": all.len()}]);
    }
    pack(&root, all)
}

/// A `.glb` file as JSON, a file with numbers, and images.
pub(crate) fn split(data: &[u8], stem: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let (mut root, bin) = chunks(data)?;
    let mut files = Vec::new();
    let mut names = Names::default();
    let mut views = root["bufferViews"].as_array().cloned().unwrap_or_default();
    let images = root["images"].as_array().map_or(0, Vec::len);
    // Our own export puts the views of images last, in their order.
    let first = views.len() - images.min(views.len());
    let mut end = bin.len();
    for i in 0..images {
        let image = &mut root["images"][i];
        let number = |v: &Value| v.as_u64().unwrap_or(0) as usize;
        let view = views.get(number(&image["bufferView"])).cloned().unwrap_or_default();
        let (start, length) = (number(&view["byteOffset"]), number(&view["byteLength"]));
        let content = bin.get(start..start + length).ok_or_else(|| bad("an image is cut off"))?;
        end = end.min(start);
        let kind = if image["mimeType"] == "image/png" { "png" } else { "jpg" };
        let name = crate::text::plain(image["name"].as_str().unwrap_or("image"));
        let name = names.free(format!("{stem}_{name}"));
        let file = format!("{name}.{kind}");
        *image = json!({"name": image["name"], "uri": escape(&file)});
        files.push((file, content.to_vec()));
    }
    views.truncate(first);
    if images > 0 {
        root["bufferViews"] = Value::Array(views);
    }
    if end > 0 {
        let name = format!("{stem}.bin");
        root["buffers"] = json!([{"byteLength": end, "uri": escape(&name)}]);
        files.insert(0, (name, bin[..end].to_vec()));
    }
    let text = serde_json::to_vec_pretty(&root).map_err(Error::damaged)?;
    files.insert(0, (format!("{stem}.gltf"), text));
    Ok(files)
}

fn escape(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
