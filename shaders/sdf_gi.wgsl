//!include gbuffer.wgsl
//!include random.wgsl
//!include sdf_scene.wgsl
// Global illumination with distance fields: rays walk through the scene in steps that are as
// long as the distance to the next surface (sphere tracing, Hart 1996). Every mesh has a field of
// its own, as in Unreal's Lumen, so instances can move freely. Fields are too coarse for thin
// walls and too slow to make for bent meshes, so rays follow the triangles of those.

@group(2) @binding(1) var out_diffuse: texture_storage_2d<rgba16float, write>;
@group(2) @binding(2) var out_glossy: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(out_diffuse)) {
        return;
    }
    let pixel = full_pixel(vec2<i32>(id.xy));
    let p = point_at(pixel);
    var diffuse = vec3<f32>(0.0);
    var glossy = vec3<f32>(0.0);
    if p.depth > 0.0 {
        // The same numbers in every frame, which `spread` goes on from.
        seed_random(id.xy, 0u, 4u);
        let chance = spread(frame.counts.z);
        let r = reflectance_at(pixel);
        let n_dot_v = max(dot(p.normal, p.view), 1.0e-3);
        // Rays go where most of the visible light comes from: into the reflection, or anywhere.
        let shine = luminance(environment_brdf(r.f0, p.roughness, n_dot_v));
        let gloss = clamp(shine / max(shine + luminance(r.diffuse), 1.0e-4), 0.1, 0.9);
        let a = p.roughness * p.roughness;
        let a2 = a * a;
        var direction: vec3<f32>;
        if chance.z < gloss {
            direction = reflect(-p.view, glossy_half(p.normal, a2, chance.xy));
        } else {
            direction = cosine_direction_of(p.normal, chance.xy);
        }
        let n_dot_l = dot(p.normal, direction);
        if n_dot_l > 0.0 {
            let start = p.world + p.normal * clearance(p.depth);
            let hit = trace_scene(start, direction, 1.0e5, false);
            var light: vec3<f32>;
            if hit.distance >= 0.0 {
                light = light_at(hit, start + direction * hit.distance, chance.w);
            } else {
                light = sky_color(frame, direction, 0.0) * frame.sun_direction.w;
            }
            // Single bright pixels would show as sparkles.
            light = min(light, vec3<f32>(20.0));

            let h = normalize(direction + p.view);
            let n_dot_h = saturate(dot(p.normal, h));
            let v_dot_h = max(dot(p.view, h), 1.0e-4);
            let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
            let distribution = a2 / (PI * d * d);
            let density = mix(n_dot_l / PI, distribution * n_dot_h / (4.0 * v_dot_h), gloss);
            let visibility = 0.5 / (n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2)
                + n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2));
            let fresnel = r.f0 + (1.0 - r.f0) * pow(1.0 - saturate(v_dot_h), 5.0);
            diffuse = light * (n_dot_l / PI / density);
            glossy = light * fresnel * (distribution * visibility * n_dot_l / density);
        }
    }
    textureStore(out_diffuse, vec2<i32>(id.xy), vec4<f32>(diffuse, 1.0));
    textureStore(out_glossy, vec2<i32>(id.xy), vec4<f32>(min(glossy, vec3<f32>(1.0e3)), 1.0));
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The normal of a random facet of a rough surface.
fn glossy_half(normal: vec3<f32>, a2: f32, at: vec2<f32>) -> vec3<f32> {
    let angle = at.y * 2.0 * PI;
    let u = at.x;
    let c = sqrt((1.0 - u) / (1.0 + (a2 - 1.0) * u));
    let s = sqrt(max(1.0 - c * c, 0.0));
    return basis_around(normal) * vec3<f32>(s * cos(angle), s * sin(angle), c);
}
