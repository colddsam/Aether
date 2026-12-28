// Sun shadows from the cascade maps. The including file includes common.wgsl.

@group(0) @binding(3) var shadow_maps: texture_depth_2d_array;
@group(0) @binding(4) var shadow_sampler: sampler_comparison;

// Average of 3 x 3 filtered comparisons around the point.
fn cascade_light(cascade: u32, world: vec3<f32>, normal: vec3<f32>) -> f32 {
    // Moved off the surface by about the size of a shadow texel, more at grazing angles.
    let texel = frame.shadow_texels[cascade];
    let slope = 1.0 - saturate(dot(normal, frame.sun_direction.xyz));
    let origin = world + (normal * (0.6 + 1.8 * slope) + frame.sun_direction.xyz * 0.6) * texel;
    let place = (frame.shadow_view_proj[cascade] * vec4<f32>(origin, 1.0)).xyz;
    let uv = place.xy * vec2<f32>(0.5, -0.5) + 0.5;
    let step_size = 1.0 / f32(textureDimensions(shadow_maps).x);
    var light = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = uv + vec2<f32>(f32(x), f32(y)) * step_size;
            light += textureSampleCompareLevel(shadow_maps, shadow_sampler, at, cascade, place.z);
        }
    }
    return light / 9.0;
}

// How much of the sun reaches a point, from 0 to 1. `normal` may be zero for points in the air.
fn sun_visibility(world: vec3<f32>, normal: vec3<f32>) -> f32 {
    let count = frame.counts.y;
    let depth = -(frame.view * vec4<f32>(world, 1.0)).z;
    for (var i = 0u; i < count; i++) {
        let end = frame.cascade_ends[i];
        if depth >= end {
            continue;
        }
        let light = cascade_light(i, world, normal);
        // Blends into the next cascade, or into full light after the last one.
        let blend = saturate((depth / end - 0.9) * 10.0);
        if blend <= 0.0 {
            return light;
        }
        var farther = 1.0;
        if i + 1u < count {
            farther = cascade_light(i + 1u, world, normal);
        }
        return mix(light, farther, blend);
    }
    return 1.0;
}
