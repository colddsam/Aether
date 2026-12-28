//! Expands the includes of every shader in `/shaders` and validates the result, so a broken
//! shader fails the build instead of the running program.

use std::path::Path;
use std::{env, fs};

mod shader_source;

fn main() {
    let out_dir = env::var("OUT_DIR").unwrap();
    println!("cargo::rerun-if-changed=../../shaders");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=shader_source.rs");
    for (name, path) in shader_source::all() {
        let expanded = shader_source::expand(&path);
        shader_source::check(&path.display().to_string(), &expanded)
            .unwrap_or_else(|error| panic!("{error}"));
        fs::write(Path::new(&out_dir).join(format!("{name}.wgsl")), expanded).unwrap();
    }
}
