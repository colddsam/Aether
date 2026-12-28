//!include mesh_common.wgsl

// The flat PBR values of the entity.
fn material(in: MaterialInput) -> MaterialValues {
    var out: MaterialValues;
    out.base_color = in.base_color_metallic.rgb;
    out.metallic = in.base_color_metallic.a;
    out.roughness = in.emissive_roughness.a;
    out.normal = in.normal;
    out.emissive = in.emissive_roughness.rgb;
    out.occlusion = 1.0;
    return out;
}
