//! Parses and validates every file in `/shaders`, so mistakes fail without a graphics device.
#![cfg(not(target_arch = "wasm32"))]

#[path = "../shader_source.rs"]
mod shader_source;

#[test]
fn every_shader_file_is_valid() {
    let files = shader_source::all();
    assert!(files.len() >= 13, "found only {} shaders", files.len());
    let errors: Vec<String> = files
        .iter()
        .filter_map(|(name, path)| shader_source::check(name, &shader_source::expand(path)).err())
        .collect();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn mistakes_are_found() {
    let syntax = shader_source::check("syntax", "fn broken( {").unwrap_err();
    assert!(syntax.contains("syntax"), "{syntax}");
    let types = "@compute @workgroup_size(1) fn main() { var x: u32 = 1.5; }";
    assert!(shader_source::check("types", types).is_err());
}
