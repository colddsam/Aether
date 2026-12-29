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
    let main = |code: &str| format!("fn f(a: u32, b: u32) -> u32 {{\n return {code};\n}}");
    for refused in ["a >> b & 1u", "a & b | 1u", "a + b << 1u", "(a) >> (b % 4u) & 7u"] {
        assert!(shader_source::check("bits", &main(refused)).is_err(), "{refused}");
    }
    for fine in ["(a >> b) & 1u", "a & b & 1u", "a * b + 1u", "min(a >> 1u, b & 1u)"] {
        shader_source::check("bits", &main(fine)).unwrap();
    }
}

/// DirectX has a compiler of its own, which refuses some valid shaders. Games use it on
/// computers without Vulkan.
#[cfg(windows)]
#[test]
fn directx_accepts_every_shader() {
    use aether_render::{Renderer, device_descriptor, wgpu};
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let options = wgpu::RequestAdapterOptions::default();
    let adapter = pollster::block_on(instance.request_adapter(&options)).unwrap();
    let request = adapter.request_device(&device_descriptor(&adapter));
    let (device, queue) = pollster::block_on(request).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    Renderer::new(&device, &queue).unwrap();
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "{}", error.map(|e| e.to_string()).unwrap_or_default());
}
