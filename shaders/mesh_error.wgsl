//!include mesh_common.wgsl

// Bright magenta: shown while a material graph cannot be compiled.
fn material(in: MaterialInput) -> MaterialValues {
    var out: MaterialValues;
    out.base_color = vec3<f32>(1.0, 0.0, 1.0);
    out.metallic = 0.0;
    out.roughness = 1.0;
    out.normal = in.normal;
    out.emissive = vec3<f32>(0.6, 0.0, 0.6);
    out.occlusion = 1.0;
    return out;
}
