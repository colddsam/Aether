//! Expands `//!include` lines in `/shaders/*.wgsl` and validates the result, so a broken
//! shader fails the build instead of the running program.

use std::path::Path;
use std::{env, fs};

const SHADERS: [&str; 5] = ["cluster_cull", "mesh", "sky", "grid", "composite"];

fn main() {
    let source_dir = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../shaders");
    let out_dir = env::var("OUT_DIR").unwrap();
    println!("cargo::rerun-if-changed={}", source_dir.display());

    for name in SHADERS {
        let path = source_dir.join(format!("{name}.wgsl"));
        let shown = path.display().to_string();
        let mut source = String::new();
        for line in read(&path).lines() {
            match line.strip_prefix("//!include ") {
                Some(file) => source.push_str(&read(&source_dir.join(file.trim()))),
                None => source.push_str(line),
            }
            source.push('\n');
        }
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string_with_path(&source, &shown)));
        // No capabilities beyond baseline WebGPU, so every shader also runs in a browser.
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string_with_path(&source, &shown)));
        fs::write(Path::new(&out_dir).join(format!("{name}.wgsl")), source).unwrap();
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}
