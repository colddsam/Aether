//!include common.wgsl
// Opaque meshes: Cook-Torrance PBR with a sun, clustered point lights and sky ambient.
// The including shader provides `fn material(in: MaterialInput) -> MaterialValues`.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> lights: array<PointLight>;
@group(0) @binding(2) var<storage, read> clusters: array<Cluster>;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) model_0: vec4<f32>,
    @location(3) model_1: vec4<f32>,
    @location(4) model_2: vec4<f32>,
    @location(5) base_color_metallic: vec4<f32>,
    @location(6) emissive_roughness: vec4<f32>,
    @location(7) uv: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) @interpolate(flat) base_color_metallic: vec4<f32>,
    @location(3) @interpolate(flat) emissive_roughness: vec4<f32>,
    @location(4) object: vec3<f32>,
    @location(5) uv: vec2<f32>,
}

struct MaterialInput {
    uv: vec2<f32>,
    // Position in the mesh's own space.
    object: vec3<f32>,
    world: vec3<f32>,
    // Unit vectors in world space.
    normal: vec3<f32>,
    view: vec3<f32>,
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

@vertex
fn vertex(in: VertexInput) -> VertexOutput {
    // Rows of the affine model matrix.
    let position = vec4<f32>(in.position, 1.0);
    let world = vec3<f32>(
        dot(in.model_0, position),
        dot(in.model_1, position),
        dot(in.model_2, position),
    );
    // The cofactor matrix transforms normals correctly under non-uniform scale.
    let r0 = in.model_0.xyz;
    let r1 = in.model_1.xyz;
    let r2 = in.model_2.xyz;
    let normal = vec3<f32>(
        dot(cross(r1, r2), in.normal),
        dot(cross(r2, r0), in.normal),
        dot(cross(r0, r1), in.normal),
    );
    var out: VertexOutput;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.normal = normal;
    out.base_color_metallic = in.base_color_metallic;
    out.emissive_roughness = in.emissive_roughness;
    out.object = in.position;
    out.uv = in.uv;
    return out;
}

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

// Karis' analytic fit of the environment BRDF.
fn environment_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let r = roughness * vec4<f32>(-1.0, -0.0275, -0.572, 0.022)
        + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a + r.zw;
    return f0 * ab.x + ab.y;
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

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let view = normalize(frame.camera.xyz - in.world);
    // The geometric normal, turned towards the viewer, lights back faces and mirrored
    // (negatively scaled) meshes correctly.
    var face = cross(dpdx(in.world), dpdy(in.world));
    face = select(-face, face, dot(face, view) >= 0.0);
    var normal = normalize(in.normal);
    normal = select(-normal, normal, dot(normal, face) >= 0.0);

    let values = material(MaterialInput(
        in.uv,
        in.object,
        in.world,
        normal,
        view,
        in.base_color_metallic,
        in.emissive_roughness,
    ));
    let base_color = saturate(values.base_color);
    let metallic = saturate(values.metallic);
    let roughness = clamp(values.roughness, 0.045, 1.0);
    normal = values.normal;
    var s: Surface;
    s.normal = normal;
    s.view = view;
    s.n_dot_v = max(dot(normal, view), 1.0e-3);
    s.diffuse = base_color * (1.0 - metallic);
    s.f0 = mix(vec3<f32>(0.04), base_color, metallic);
    s.alpha = roughness * roughness;

    var color = max(values.emissive, vec3<f32>(0.0));
    color += shade(s, frame.sun_direction.xyz, frame.sun_color.rgb);

    let view_depth = -(frame.view * vec4<f32>(in.world, 1.0)).z;
    let cluster = cluster_index(in.clip.xy, view_depth);
    let count = clusters[cluster].count;
    for (var i = 0u; i < count; i++) {
        let light = lights[clusters[cluster].lights[i]];
        let to_light = light.position_range.xyz - in.world;
        let distance_squared = max(dot(to_light, to_light), 1.0e-4);
        // Inverse square, windowed so it reaches exactly zero at the light's range.
        let ratio = distance_squared / (light.position_range.w * light.position_range.w);
        let window = saturate(1.0 - ratio * ratio);
        let attenuation = window * window / distance_squared;
        color += shade(s, to_light * inverseSqrt(distance_squared), light.color.rgb * attenuation);
    }

    let brdf = environment_brdf(s.f0, roughness, s.n_dot_v);
    let reflected = sky_color(frame, reflect(-view, normal), roughness);
    let irradiance = sky_color(frame, normal, 1.0);
    color += (irradiance * s.diffuse * (1.0 - brdf) + reflected * brdf)
        * frame.sun_direction.w * saturate(values.occlusion);

    // Stay inside the range of a 16-bit float target.
    return vec4<f32>(min(color, vec3<f32>(6.0e4)), 1.0);
}

// Silhouette mask for the selection outline.
@fragment
fn mask() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
