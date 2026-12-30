// Materials and lighting: Cook-Torrance PBR with a shadowed sun, clustered point lights and
// ambient light from the sky. The including file includes common.wgsl.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> lights: array<PointLight>;
@group(0) @binding(2) var<storage, read> clusters: array<Cluster>;
//!include shadow_sampling.wgsl

struct MaterialInput {
    uv: vec2<f32>,
    // Position in the mesh's own space.
    object: vec3<f32>,
    world: vec3<f32>,
    // Unit vectors in world space.
    normal: vec3<f32>,
    view: vec3<f32>,
    // How these change from one pixel to the next, across and down the screen.
    uv_dx: vec2<f32>,
    uv_dy: vec2<f32>,
    object_dx: vec3<f32>,
    object_dy: vec3<f32>,
    world_dx: vec3<f32>,
    world_dy: vec3<f32>,
    normal_dx: vec3<f32>,
    normal_dy: vec3<f32>,
    // Flat PBR values of the entity.
    base_color_metallic: vec4<f32>,
    emissive_roughness: vec4<f32>,
}

struct MaterialValues {
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    normal: vec3<f32>,
    emissive: vec3<f32>,
    // Darkens light from the sky only.
    occlusion: f32,
}

// What is stored for each pixel. Tier 0 keeps only the colour, and motion for anti-aliasing.
struct SceneOutput {
    @location(0) color: vec4<f32>,
    // How far the surface moved across the screen since the previous frame, in UV units.
    @location(1) motion: vec2<f32>,
    // xy: world normal, z: occlusion by details of the material, w: roughness (0: nothing here)
    @location(2) normal: vec4<f32>,
    // Base colour and metallic.
    @location(3) albedo: vec4<f32>,
}

// Terms that all lights share.
struct Surface {
    normal: vec3<f32>,
    view: vec3<f32>,
    n_dot_v: f32,
    diffuse: vec3<f32>,
    f0: vec3<f32>,
    alpha: f32,
}

fn shade(s: Surface, light: vec3<f32>, radiance: vec3<f32>) -> vec3<f32> {
    let n_dot_l = dot(s.normal, light);
    if n_dot_l <= 0.0 {
        return vec3<f32>(0.0);
    }
    let half_vector = normalize(light + s.view);
    let n_dot_h = saturate(dot(s.normal, half_vector));
    let v_dot_h = saturate(dot(s.view, half_vector));
    let a2 = s.alpha * s.alpha;
    // GGX distribution.
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    let distribution = a2 / (PI * d * d);
    // Height-correlated Smith visibility (includes the 4 NdotL NdotV denominator).
    let visibility = 0.5 / (n_dot_l * sqrt(s.n_dot_v * s.n_dot_v * (1.0 - a2) + a2)
        + s.n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2));
    let fresnel = s.f0 + (1.0 - s.f0) * pow(1.0 - v_dot_h, 5.0);
    let specular = distribution * visibility * fresnel;
    return ((1.0 - fresnel) * s.diffuse / PI + specular) * radiance * n_dot_l;
}

fn cluster_index(pixel: vec2<f32>, view_depth: f32) -> u32 {
    let tile = vec2<f32>(pixel.x, frame.viewport.y - pixel.y) / frame.viewport.xy;
    let x = min(u32(tile.x * f32(CLUSTERS_X)), CLUSTERS_X - 1u);
    let y = min(u32(tile.y * f32(CLUSTERS_Y)), CLUSTERS_Y - 1u);
    let near = frame.camera.w;
    let slice = log(max(view_depth, near) / near) / log(CLUSTER_FAR / near);
    let z = min(u32(slice * f32(CLUSTERS_Z)), CLUSTERS_Z - 1u);
    return x + CLUSTERS_X * (y + CLUSTERS_Y * z);
}

// Shades a point. `normal` is the interpolated one, `pixel` its place on the screen.
fn light_surface(
    values: MaterialValues,
    world: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
    pixel: vec2<f32>,
    motion: vec2<f32>,
) -> SceneOutput {
    let base_color = saturate(values.base_color);
    let metallic = saturate(values.metallic);
    let roughness = clamp(values.roughness, 0.045, 1.0);
    var s: Surface;
    s.normal = values.normal;
    s.view = view;
    s.n_dot_v = max(dot(s.normal, view), 1.0e-3);
    s.diffuse = base_color * (1.0 - metallic);
    s.f0 = mix(vec3<f32>(0.04), base_color, metallic);
    s.alpha = roughness * roughness;

    var color = max(values.emissive, vec3<f32>(0.0));
    if any(frame.sun_color.rgb > vec3<f32>(0.0)) {
        let visibility = sun_visibility(world, normal);
        color += shade(s, frame.sun_direction.xyz, frame.sun_color.rgb * visibility);
    }

    let view_depth = -(frame.view * vec4<f32>(world, 1.0)).z;
    let cluster = cluster_index(pixel, view_depth);
    let count = clusters[cluster].count;
    for (var i = 0u; i < count; i++) {
        let light = lights[clusters[cluster].lights[i]];
        let to_light = light.position_range.xyz - world;
        let distance_squared = max(dot(to_light, to_light), 1.0e-4);
        // Inverse square, windowed so it reaches exactly zero at the light's range.
        let ratio = distance_squared / (light.position_range.w * light.position_range.w);
        let window = saturate(1.0 - ratio * ratio);
        let attenuation = window * window / distance_squared;
        color += shade(s, to_light * inverseSqrt(distance_squared), light.color.rgb * attenuation);
    }

    let brdf = environment_brdf(s.f0, roughness, s.n_dot_v);
    let ambient = frame.sun_direction.w * saturate(values.occlusion);
    let diffuse = s.diffuse * (1.0 - brdf) * ambient;
    let reflected = sky_color(frame, reflect(-view, s.normal), roughness);
    var traced = select(0.0, traced_gloss(roughness), (frame.counts.w & FLAG_GLOSSY) != 0u);
    if (frame.counts.w & FLAG_MIRRORS) != 0u {
        traced = 1.0;
    }
    color += reflected * brdf * ambient * (1.0 - traced);
    // Global illumination replaces this part.
    if (frame.counts.w & FLAG_GLOBAL_ILLUMINATION) == 0u {
        color += sky_color(frame, s.normal, 1.0) * diffuse;
    }

    var out: SceneOutput;
    // Stay inside the range of a 16-bit float target.
    out.color = vec4<f32>(min(color, vec3<f32>(6.0e4)), 1.0);
    out.motion = motion;
    out.normal = vec4<f32>(encode_normal(s.normal), saturate(values.occlusion), roughness);
    out.albedo = vec4<f32>(base_color, metallic);
    return out;
}
