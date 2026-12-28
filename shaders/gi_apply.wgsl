//!include gbuffer.wgsl
// Adds global illumination to the image, from half to full resolution.

@group(2) @binding(0) var diffuse_light: texture_2d<f32>;
@group(2) @binding(1) var glossy_light: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.0);
}

@fragment
fn fragment(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let p = point_at(pixel);
    if p.depth <= 0.0 {
        discard;
    }
    let size = vec2<i32>(textureDimensions(diffuse_light));
    // Half-resolution texels hold the light of every second pixel.
    let first = pixel / 2;
    let part = vec2<f32>(pixel % 2) * 0.5;
    var diffuse = vec3<f32>(0.0);
    var glossy = vec3<f32>(0.0);
    var total = 0.0;
    for (var i = 0; i < 4; i++) {
        let corner = vec2<i32>(i & 1, i >> 1u);
        let at = min(first + corner, size - 1);
        let q = point_at(full_pixel(at));
        if q.depth <= 0.0 {
            continue;
        }
        let shares = mix(1.0 - part, part, vec2<f32>(corner));
        // Only light of the same surface, or whatever is nearest if there is none.
        let plane = abs(dot(q.world - p.world, p.normal)) / (0.01 * p.depth);
        let same = pow(saturate(dot(p.normal, q.normal)), 16.0) * exp(-plane);
        let weight = (shares.x * shares.y + 0.01) * (same + 1.0e-4);
        diffuse += textureLoad(diffuse_light, at, 0).rgb * weight;
        glossy += textureLoad(glossy_light, at, 0).rgb * weight;
        total += weight;
    }
    diffuse /= max(total, 1.0e-6);
    glossy /= max(total, 1.0e-6);
    let r = reflectance_at(pixel);
    let occlusion = textureLoad(scene_normal, pixel, 0).z;
    let brdf = environment_brdf(r.f0, p.roughness, max(dot(p.normal, p.view), 1.0e-3));
    let light = diffuse * r.diffuse * (1.0 - brdf) + glossy;
    return vec4<f32>(min(light * occlusion, vec3<f32>(6.0e4)), 0.0);
}
