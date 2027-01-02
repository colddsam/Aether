// Materials and lighting: Cook-Torrance PBR with a shadowed sun, clustered lamps and
// ambient light from the sky. The including file includes common.wgsl.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> lights: array<Lamp>;
@group(0) @binding(2) var<storage, read> clusters: array<Cluster>;
//!include shadow_sampling.wgsl
//!include lamp_shadows.wgsl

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
    // The second set of UVs, and the colour of the mesh: 0 and white where it has none.
    uv_2: vec2<f32>,
    uv_2_dx: vec2<f32>,
    uv_2_dy: vec2<f32>,
    color: vec4<f32>,
    color_dx: vec4<f32>,
    color_dy: vec4<f32>,
    // The opacity of the entity.
    opacity: f32,
    // MESH_COLORS and LETS_LIGHT_THROUGH, or 0.
    flags: u32,
}

// The colours of the mesh tint the flat values of the entity. Also in src/gpu_types.rs.
const MESH_COLORS = 1u;
// The opacity is a share of the light, not a yes or no.
const LETS_LIGHT_THROUGH = 2u;
// The far sides of the mesh show only through its near ones, and its normals point outwards.
const HIDES_BACK = 4u;

struct MaterialValues {
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    normal: vec3<f32>,
    emissive: vec3<f32>,
    // Darkens light from the sky only.
    occlusion: f32,
    // Has no effect on opaque surfaces.
    opacity: f32,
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

struct Gloss {
    fresnel: vec3<f32>,
    specular: vec3<f32>,
}

// `n_dot_l` has to be above zero.
fn gloss(s: Surface, light: vec3<f32>, n_dot_l: f32) -> Gloss {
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
    return Gloss(fresnel, distribution * visibility * fresnel);
}

fn shade(s: Surface, light: vec3<f32>, radiance: vec3<f32>) -> vec3<f32> {
    let n_dot_l = dot(s.normal, light);
    if n_dot_l <= 0.0 {
        return vec3<f32>(0.0);
    }
    let g = gloss(s, light, n_dot_l);
    return ((1.0 - g.fresnel) * s.diffuse / PI + g.specular) * radiance * n_dot_l;
}

// A corner of an area light, from its middle. Ellipses are octagons of the same surface.
fn area_corner(lamp: Lamp, index: u32) -> vec3<f32> {
    var at = vec2<f32>(select(-1.0, 1.0, index == 1u || index == 2u), select(-1.0, 1.0, index >= 2u));
    if lamp.second.w > 0.0 {
        let angle = f32(index) * PI * 0.25;
        at = vec2<f32>(cos(angle), sin(angle)) * 1.0539;
    }
    return lamp.first.xyz * at.x + lamp.second.xyz * at.y;
}

// What one edge of a polygon adds to the light from it (Lambert's formula).
fn edge_share(a: vec3<f32>, b: vec3<f32>, normal: vec3<f32>) -> f32 {
    let across = cross(a, b);
    let size = length(across);
    return select(0.0, atan2(size, dot(a, b)) / size * dot(normal, across), size > 1.0e-12);
}

// How much an area light fills the view from a surface, weighted by the cosine: pi for all of it.
// Only the part above the surface counts.
fn area_share(lamp: Lamp, offset: vec3<f32>, normal: vec3<f32>) -> f32 {
    let count = select(4u, 8u, lamp.second.w > 0.0);
    var sum = 0.0;
    var before = offset + area_corner(lamp, count - 1u);
    var height_before = dot(before, normal);
    var sinks = vec3<f32>(0.0);
    var rises = vec3<f32>(0.0);
    for (var i = 0u; i < count; i++) {
        let here = offset + area_corner(lamp, i);
        let height = dot(here, normal);
        if height > 0.0 || height_before > 0.0 {
            var a = before;
            var b = here;
            if height_before <= 0.0 {
                a = mix(before, here, height_before / (height_before - height));
                rises = a;
            } else if height <= 0.0 {
                b = mix(before, here, height_before / (height_before - height));
                sinks = b;
            }
            sum += edge_share(a, b, normal);
        }
        before = here;
        height_before = height;
    }
    // Along the horizon, if that cuts the lamp.
    return abs(sum + edge_share(sinks, rises, normal)) * 0.5;
}

// Matte surfaces get the exact light of an area. Glossy ones reflect its nearest point to the
// mirrored view, and are made rougher by its size (Karis 2013).
fn shade_area(s: Surface, lamp: Lamp, offset: vec3<f32>) -> vec3<f32> {
    let ahead = lamp_ahead(lamp);
    let above = -dot(offset, ahead);
    if above <= 0.0 {
        return vec3<f32>(0.0);
    }
    let squared = max(dot(offset, offset), 1.0e-4);
    let window = lamp_window(lamp, squared);
    let surface = lamp.first.w;
    let middle = offset * inverseSqrt(squared);
    if squared > 1.0e4 * surface {
        // Too small for its shape to matter, and for edges to be exact.
        let share = window * window / squared * -dot(middle, ahead);
        return shade(s, middle, lamp.color.rgb * share);
    }

    let mirrored = reflect(-s.view, s.normal);
    let reached = mirrored * (above / max(-dot(mirrored, ahead), 1.0e-3)) - offset;
    let x = lamp.first.xyz;
    let y = lamp.second.xyz;
    var at = vec2<f32>(dot(reached, x) / dot(x, x), dot(reached, y) / dot(y, y));
    if lamp.second.w > 0.0 {
        at /= max(length(at), 1.0);
    } else {
        at = clamp(at, vec2<f32>(-1.0), vec2<f32>(1.0));
    }
    let nearest = offset + x * at.x + y * at.y;
    let nearest_squared = max(dot(nearest, nearest), 1.0e-6);
    let light = nearest * inverseSqrt(nearest_squared);
    let n_dot_l = dot(s.normal, light);

    var color = vec3<f32>(0.0);
    var fresnel = s.f0;
    if n_dot_l > 0.0 {
        let g = gloss(s, light, n_dot_l);
        fresnel = g.fresnel;
        // The surface as it is seen from here.
        let seen = surface * saturate(-dot(light, ahead)) / nearest_squared;
        let sharpness = s.alpha / (s.alpha + sqrt(seen / (4.0 * PI)));
        color = g.specular * (n_dot_l * seen * sharpness * sharpness);
    }
    color += (1.0 - fresnel) * s.diffuse / PI * area_share(lamp, offset, s.normal);
    return color * lamp.color.rgb * (window * window / surface);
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

// Light that arrives from all around: as it lights a matte surface, and as a rough one reflects
// it.
struct Around {
    // One of the following.
    source: u32,
    matte: vec3<f32>,
    glossy: vec3<f32>,
    // What a smooth surface reflects in place of the sky, and how much of it.
    mirrored: vec4<f32>,
}

// Later passes may add it, as the flags of the frame say.
const FROM_LATER = 0u;
// The sky alone. Later passes do not know surfaces that light passes through.
const FROM_SKY = 1u;
// What `Around` holds.
const FROM_SCENE = 2u;
const LATER = Around(FROM_LATER, vec3<f32>(0.0), vec3<f32>(0.0), vec4<f32>(0.0));
const SKY_ONLY = Around(FROM_SKY, vec3<f32>(0.0), vec3<f32>(0.0), vec4<f32>(0.0));

// A number from 0 to 1 for a pixel of this frame, evenly spread over neighbours and frames.
fn grain(pixel: vec2<f32>) -> f32 {
    let moved = pixel + 5.588238 * f32(frame.counts.z % 64u);
    return fract(52.9829189 * fract(dot(moved, vec2<f32>(0.06711056, 0.00583715))));
}

// Shades a point. `normal` is the interpolated one, `pixel` its place on the screen.
fn light_surface(
    values: MaterialValues,
    world: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
    pixel: vec2<f32>,
    motion: vec2<f32>,
    around: Around,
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

    // Where to look for shadows, so that the mesh does not cast one on itself.
    let outside = world + normal * detail_room(frame, world);
    var color = max(values.emissive, vec3<f32>(0.0));
    if any(frame.sun_color.rgb > vec3<f32>(0.0)) {
        let visibility = sun_visibility(outside, normal);
        color += shade(s, frame.sun_direction.xyz, frame.sun_color.rgb * visibility);
    }

    let view_depth = -(frame.view * vec4<f32>(world, 1.0)).z;
    let cluster = cluster_index(pixel, view_depth);
    let count = clusters[cluster].count;
    // Soft shadows are grainy, which only images that settle over time smooth out.
    var turn = 0.0;
    if any(frame.jitter.xy != vec2<f32>(0.0)) {
        turn = 2.0 * PI * grain(pixel);
    }
    for (var i = 0u; i < count; i++) {
        let light = lights[clusters[cluster].lights[i]];
        let to_light = light.position_range.xyz - world;
        let distance_squared = max(dot(to_light, to_light), 1.0e-4);
        if light.color.w == AREA {
            let arriving = shade_area(s, light, to_light);
            if any(arriving > vec3<f32>(0.0)) {
                color += arriving * lamp_visibility(light, outside, normal, turn);
            }
            continue;
        }
        var attenuation = lamp_strength(light, to_light, distance_squared);
        if attenuation <= 0.0 || dot(s.normal, to_light) <= 0.0 {
            continue;
        }
        attenuation *= lamp_visibility(light, outside, normal, turn);
        color += shade(s, to_light * inverseSqrt(distance_squared), light.color.rgb * attenuation);
    }

    let flags = select(frame.counts.w, 0u, around.source == FROM_SKY);
    let brdf = environment_brdf(s.f0, roughness, s.n_dot_v);
    let ambient = frame.sun_direction.w * saturate(values.occlusion);
    let diffuse = s.diffuse * (1.0 - brdf) * ambient;
    let occlusion = saturate(values.occlusion);
    let reflected = sky_color(frame, reflect(-view, s.normal), roughness);
    var traced = select(0.0, traced_gloss(roughness), (flags & FLAG_GLOSSY) != 0u);
    if (flags & FLAG_MIRRORS) != 0u {
        // The grid is too coarse for the reflections of smooth surfaces.
        traced = select(1.0, traced_gloss(roughness), around.source == FROM_SCENE);
    }
    if around.source == FROM_SCENE {
        color += (around.matte * s.diffuse * (1.0 - brdf) + around.glossy * brdf * traced) * occlusion;
    }
    color += reflected * brdf * ambient * (1.0 - traced) * (1.0 - around.mirrored.a);
    color += around.mirrored.rgb * brdf * occlusion * (1.0 - traced) * around.mirrored.a;
    // Global illumination replaces this part.
    if (flags & FLAG_GLOBAL_ILLUMINATION) == 0u {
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
