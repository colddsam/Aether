// Keeps fragments of surfaces that light passes through for images with four samples in each
// pixel, one for each sample. Apart from mesh_common.wgsl, which it is added to, since not every
// device can shade samples. (`sample_mask` would take one fragment for all of them, but naga 30
// declares it in a way that Vulkan drivers answer with 0.)
@fragment
fn fragment_kept_samples(
    in: VertexOutput,
    @builtin(sample_index) index: u32,
) -> @location(0) vec4<f32> {
    let input = material_input(in);
    let values = material(input);
    if in.clip.z < textureLoad(glass_samples, vec2<i32>(in.clip.xy), i32(index)) {
        discard;
    }
    let out = lit(in, input, values, SKY_ONLY);
    return keep_or_blend(in.clip, 1u << index, out.color.rgb, saturate(values.opacity));
}
