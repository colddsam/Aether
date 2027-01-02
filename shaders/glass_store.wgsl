// Keeps what surfaces that light passes through add to each pixel, in lists that
// glass_resolve.wgsl sorts. The including file includes lighting.wgsl.
//!include fog_lookup.wgsl
//!include glass_grid.wgsl
//!include glass_node.wgsl
//!include glass_mirror.wgsl

// How many fragments there are, then the last one of each pixel or 0.
@group(2) @binding(0) var<storage, read_write> glass_heads: array<atomic<u32>>;
@group(2) @binding(1) var<storage, read_write> glass_nodes: array<u32>;
// What solid surfaces are there: four depths for each pixel. See glass_mirror.wgsl for one.
@group(2) @binding(2) var glass_samples: texture_depth_multisampled_2d;
// Only where the view has them, see the flags of the frame.
@group(2) @binding(3) var glass_linear: sampler;
@group(2) @binding(4) var glass_fog: texture_3d<f32>;
@group(2) @binding(5) var glass_red: texture_3d<f32>;
@group(2) @binding(6) var glass_green: texture_3d<f32>;
@group(2) @binding(7) var glass_blue: texture_3d<f32>;

// Keeps a fragment. Returns false if there is no room, which leaves it to the blend state.
fn keep(pixel: vec2<f32>, depth: f32, samples: u32, color: vec3<f32>, opacity: f32) -> bool {
    // Node 0 stands for the end of a list.
    let node = atomicAdd(&glass_heads[0], 1u) + 1u;
    let at = node * GLASS_NODE;
    if node > GLASS_MOST || at + GLASS_NODE > arrayLength(&glass_nodes) {
        return false;
    }
    let place = vec2<u32>(pixel);
    let head = 1u + place.x + place.y * u32(frame.viewport.x);
    glass_nodes[at] = pack_light(color * opacity);
    glass_nodes[at + 1u] = pack_depth(depth, samples);
    glass_nodes[at + 2u] = pack_link(opacity, atomicExchange(&glass_heads[head], node));
    return true;
}

// What to add to the image right now: nothing, or a fragment without room, blended.
fn keep_or_blend(in_clip: vec4<f32>, samples: u32, color: vec3<f32>, opacity: f32) -> vec4<f32> {
    if opacity <= 0.0 || keep(in_clip.xy, in_clip.z, samples, color, opacity) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(color * opacity, opacity);
}

// The light from all around at a place.
fn glass_light(
    pixel: vec2<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
    values: MaterialValues,
    is_far: bool,
) -> Around {
    if (frame.counts.w & FLAG_GLASS_LIGHT) == 0u {
        return SKY_ONLY;
    }
    let depth = clip_distance(frame, frame.steady_view_proj * vec4<f32>(world, 1.0));
    let place = vec3<f32>(pixel / frame.viewport.xy, glass_depth_slice(depth));
    let red = textureSampleLevel(glass_red, glass_linear, place, 0.0);
    let green = textureSampleLevel(glass_green, glass_linear, place, 0.0);
    let blue = textureSampleLevel(glass_blue, glass_linear, place, 0.0);
    // Weighted by the cosine, a third less of the difference between directions is left.
    let n = vec4<f32>(normal * 2.0 / 3.0, 1.0);
    let r = vec4<f32>(reflect(-view, normal), 1.0);
    let matte = max(vec3<f32>(dot(red, n), dot(green, n), dot(blue, n)), vec3<f32>(0.0));
    let glossy = max(vec3<f32>(dot(red, r), dot(green, r), dot(blue, r)), vec3<f32>(0.0));
    var mirrored = vec4<f32>(0.0);
    let smoothness = 1.0 - traced_gloss(values.roughness);
    if smoothness > 0.0 && !is_far {
        // Steps show as bands, which only images that settle over time smooth out.
        let turn = select(0.0, 2.0 * grain(pixel) - 1.0, any(frame.jitter.xy != vec2<f32>(0.0)));
        let f0 = mix(vec3<f32>(0.04), values.base_color, values.metallic);
        let most = max(f0.r, max(f0.g, f0.b));
        let strength = most + (1.0 - most) * pow(1.0 - saturate(dot(normal, view)), 5.0);
        let opacity = saturate(values.opacity);
        mirrored = mirrored_image(world, r.xyz, glossy, strength * opacity, turn);
        mirrored.a *= smoothness;
    }
    return Around(FROM_SCENE, matte, glossy, mirrored);
}

// The colour of a fragment behind the fog in front of it.
fn behind_fog(pixel: vec2<f32>, world: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
    if (frame.counts.w & FLAG_FOG) == 0u {
        return color;
    }
    let depth = clip_distance(frame, frame.steady_view_proj * vec4<f32>(world, 1.0));
    let uv = pixel / frame.viewport.xy + fog_shift(glass_fog, pixel, frame.counts.z);
    let fog = fog_until(glass_fog, glass_linear, uv, depth, frame.fog_shape.w);
    return color * fog.a + fog.rgb;
}
