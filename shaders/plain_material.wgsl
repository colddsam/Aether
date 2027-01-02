// The flat PBR values of the entity, which the colours of the mesh can tint.
fn material(in: MaterialInput) -> MaterialValues {
    var out: MaterialValues;
    let tint = select(vec4<f32>(1.0), in.color, (in.flags & MESH_COLORS) != 0u);
    out.base_color = in.base_color_metallic.rgb * tint.rgb;
    out.metallic = in.base_color_metallic.a;
    out.roughness = in.emissive_roughness.a;
    out.normal = in.normal;
    out.emissive = in.emissive_roughness.rgb;
    out.occlusion = 1.0;
    out.opacity = in.opacity * tint.a;
    return out;
}
