//! Reads and validates `/shaders/*.wgsl`. Used by the build script and by the shader tests.

use std::fs;
use std::path::Path;

/// Stands in for the part of a material shader that is generated from a node graph.
const EMPTY_GRAPH: &str = "fn material(in: MaterialInput) -> MaterialValues {
    var out: MaterialValues;
    return out;
}
";

/// Replaces `//!include` lines by the files they name, which may include others.
pub fn expand(path: &Path) -> String {
    let source =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let mut expanded = String::new();
    for line in source.lines() {
        match line.strip_prefix("//!include ") {
            Some(file) => expanded.push_str(&expand(&path.with_file_name(file.trim()))),
            None => expanded.push_str(line),
        }
        expanded.push('\n');
    }
    expanded
}

/// Checks an expanded shader. Files that others include are checked on their own as well, with
/// stand-ins for what the including file provides.
pub fn check(name: &str, expanded: &str) -> Result<(), String> {
    let mut source = expanded.to_owned();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders");
    let mut provide = |file: &str| source.push_str(&expand(&folder.join(file)));
    if expanded.contains("MaterialInput") && !expanded.contains("struct MaterialInput ") {
        provide("common.wgsl");
        provide("lighting.wgsl");
    } else if expanded.contains("frame.") && !expanded.contains("struct Frame ") {
        provide("common.wgsl");
        if !expanded.contains("> frame: Frame;") {
            source.push_str("@group(0) @binding(0) var<uniform> frame: Frame;\n");
        }
    }
    if expanded.contains("MaterialInput") && !expanded.contains("\nfn material(") {
        source.push_str(EMPTY_GRAPH);
    }
    check_operators(name, expanded)?;
    let module = naga::front::wgsl::parse_str(&source)
        .map_err(|e| e.emit_to_string_with_path(&source, name))?;
    // No capabilities beyond baseline WebGPU, so every shader could also run in a browser.
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map(drop)
    .map_err(|e| e.emit_to_string_with_path(&source, name))
}

/// Browsers want parentheses where shifts or bit operators meet other operators. `naga` does not
/// notice when they are missing.
fn check_operators(name: &str, source: &str) -> Result<(), String> {
    for (number, line) in (1..).zip(source.lines()) {
        let code = line.split("//").next().unwrap_or_default();
        // Operators of the open parentheses, the innermost last.
        let mut open: Vec<Vec<&str>> = vec![Vec::new()];
        let spaced = code.replace('(', " ( ").replace(')', " ) ").replace('[', " ( ");
        let spaced = spaced.replace(']', " ) ").replace([',', ';'], " , ");
        for word in spaced.split_whitespace() {
            match word {
                "(" => open.push(Vec::new()),
                ")" => drop(open.pop()),
                "<<" | ">>" | "&" | "|" | "^" | "+" | "-" | "*" | "/" | "%" => {
                    let Some(used) = open.last_mut() else { continue };
                    used.push(word);
                    let is_bits = |w: &&str| ["<<", ">>", "&", "|", "^"].contains(w);
                    let is_shift = |w: &&str| ["<<", ">>"].contains(w);
                    let mixed = used.iter().any(is_bits) && used.iter().any(|w| *w != word);
                    if mixed || used.iter().filter(|w| is_shift(w)).count() > 1 {
                        return Err(format!(
                            "{name}, line {number}: put parentheses around `{}`: {}",
                            used.join("` and `"),
                            line.trim()
                        ));
                    }
                }
                "," | "=" | "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" | "return" => {
                    open.last_mut().into_iter().for_each(|used| used.clear());
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Name and path of every shader file.
pub fn all() -> Vec<(String, std::path::PathBuf)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders");
    let mut files: Vec<_> = fs::read_dir(&folder)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", folder.display()))
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let name = path.file_stem()?.to_str()?.to_owned();
            (path.extension()? == "wgsl").then_some((name, path))
        })
        .collect();
    files.sort();
    files
}
