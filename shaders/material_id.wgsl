//!include common.wgsl
//!include meshlet_geometry.wgsl
// Writes the material of each pixel into a depth buffer. The resolve then draws one screen-wide
// triangle per material, and the depth test picks its pixels.

@group(3) @binding(0) var visibility: texture_2d<u32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.0);
}

@fragment
fn fragment(in: FullscreenOutput) -> @builtin(frag_depth) f32 {
    let instance = textureLoad(visibility, vec2<i32>(in.position.xy), 0).x;
    if instance == 0u {
        return 0.0;
    }
    return f32(instances[instance - 1u].links.w & MATERIAL_MASK) / 65535.0;
}
