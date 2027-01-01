// Shadows of every light but the sun, from tiles of one texture. The including file includes
// common.wgsl and shadow_sampling.wgsl.

// A tile. The Rust mirror is in crates/aether_render/src/lamp_shadows.rs.
struct LampView {
    view_proj: mat4x4<f32>,
    // xy: corner in the texture, z: width, w: size of a texel at a distance of 1
    place: vec4<f32>,
    // x: nearest, y: farthest distance, z: width of the margin in the texture
    depth: vec4<f32>,
}

@group(0) @binding(5) var lamp_maps: texture_depth_2d;
@group(0) @binding(6) var<uniform> lamp_views: array<LampView, 96>;

const SOFT_SEARCH = 16u;
const SOFT_TAPS = 16u;

// The number of the tile that shows what lies in a direction from the lamp.
fn lamp_view(lamp: Lamp, away: vec3<f32>) -> u32 {
    let first = u32(lamp.shadow.x);
    if lamp.shadow.y < 2.0 {
        return first;
    }
    var ahead = vec3<f32>(0.0, 0.0, -1.0);
    if lamp.color.w == SPOT {
        ahead = lamp.first.xyz;
    } else if lamp.color.w == AREA {
        ahead = lamp_ahead(lamp);
    }
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(ahead.y) > 0.99);
    let x = normalize(cross(ahead, up));
    let y = cross(x, ahead);
    let local = vec3<f32>(dot(away, x), dot(away, y), dot(away, ahead));
    let size = abs(local);
    if size.z >= max(size.x, size.y) {
        // Lamps with five tiles send nothing back.
        return first + select(min(5u, u32(lamp.shadow.y) - 1u), 0u, local.z > 0.0);
    }
    if size.x >= size.y {
        return first + select(2u, 1u, local.x > 0.0);
    }
    return first + select(4u, 3u, local.y > 0.0);
}

// Place in the texture, and depth as it is stored there.
fn lamp_place(view: LampView, world: vec3<f32>) -> vec3<f32> {
    let clip = view.view_proj * vec4<f32>(world, 1.0);
    let at = clip.xyz / clip.w;
    return vec3<f32>(view.place.xy + (at.xy * vec2<f32>(0.5, -0.5) + 0.5) * view.place.z, at.z);
}

// Keeps filters from reading the tile of another lamp.
fn lamp_inside(view: LampView, uv: vec2<f32>, texel: f32) -> vec2<f32> {
    return clamp(uv, view.place.xy + texel, view.place.xy + view.place.z - texel);
}

// Points that fill a disc evenly.
fn disc_point(index: u32, count: u32, turn: f32) -> vec2<f32> {
    let angle = f32(index) * 2.399963 + turn;
    return vec2<f32>(cos(angle), sin(angle)) * sqrt((f32(index) + 0.5) / f32(count));
}

// Where to look for what stands between a lamp and a surface.
struct Disc {
    // The lamp.
    start: vec3<f32>,
    // From there to the surface.
    middle: vec3<f32>,
    normal: vec3<f32>,
    height: f32,
    x: vec3<f32>,
    y: vec3<f32>,
}

// From the lamp to the surface's plane, past a place beside the middle.
fn disc_ray(disc: Disc, shift: vec2<f32>) -> vec3<f32> {
    let past = disc.middle + disc.x * shift.x + disc.y * shift.y;
    let slope = dot(disc.normal, past);
    // Rays that hardly meet the plane end somewhere before it.
    let reach = select(2.0, disc.height / slope, slope < -1.0e-5);
    return past * clamp(reach, 0.1, 2.0);
}

// How much of a lamp reaches a point, from 0 to 1. `turn` is an angle that differs between
// neighbouring pixels.
fn lamp_visibility(lamp: Lamp, world: vec3<f32>, normal: vec3<f32>, turn: f32) -> f32 {
    if lamp.shadow.x < 0.0 {
        return 1.0;
    }
    let to_lamp = lamp.position_range.xyz - world;
    let squared = dot(to_lamp, to_lamp);
    if squared >= lamp.position_range.w * lamp.position_range.w || squared < 1.0e-8 {
        return 1.0;
    }
    let light = to_lamp * inverseSqrt(squared);
    let view = lamp_views[lamp_view(lamp, -light)];
    let depth = (view.view_proj * vec4<f32>(world, 1.0)).w;
    // In metres, at this distance.
    let texel = view.place.w * depth;
    let texel_uv = 1.0 / f32(textureDimensions(lamp_maps).x);
    let cosine = saturate(dot(normal, light));
    let base = (normal * (0.6 + 1.8 * (1.0 - cosine)) + light * 0.6) * texel;

    if lamp.shadow.z <= 0.0 {
        let at = lamp_place(view, world + base);
        var lit = 0.0;
        for (var y = -1; y <= 1; y++) {
            for (var x = -1; x <= 1; x++) {
                let uv = lamp_inside(view, at.xy + vec2<f32>(f32(x), f32(y)) * texel_uv, texel_uv);
                lit += textureSampleCompareLevel(lamp_maps, shadow_sampler, uv, at.z);
            }
        }
        return lit / 9.0;
    }

    // Samples lie on the surface's own plane, in a disc around the ray as the lamp sees it. Each
    // finds its tile, so soft edges go on across the sides of a box.
    var disc: Disc;
    disc.start = lamp.position_range.xyz;
    disc.middle = world + base - disc.start;
    disc.normal = normal;
    disc.height = dot(normal, disc.middle);
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(light.y) > 0.9);
    disc.x = normalize(cross(light, up));
    disc.y = cross(light, disc.x);
    // Lamps with one tile end where its margin does.
    let most = select(length(to_lamp), view.depth.z / texel_uv * texel, lamp.shadow.y < 2.0);

    // First, how far away is what stands in between? That tells how wide the soft edge is
    // (Fernando 2005).
    let search = min(lamp.shadow.z * 3.0, most);
    let size = vec2<f32>(textureDimensions(lamp_maps));
    var sum = 0.0;
    var found = 0.0;
    for (var i = 0u; i < SOFT_SEARCH; i++) {
        let away = disc_ray(disc, disc_point(i, SOFT_SEARCH, turn) * search);
        let side = lamp_views[lamp_view(lamp, away)];
        let at = lamp_place(side, disc.start + away);
        let uv = lamp_inside(side, at.xy, texel_uv);
        let stored = textureLoad(lamp_maps, vec2<i32>(uv * size), 0);
        if stored < at.z {
            let near = side.depth.x;
            let far = side.depth.y;
            // Both as distances from the lamp along its side, of which the part is the same
            // along the ray.
            sum += (far - at.z * (far - near)) / (far - stored * (far - near));
            found += 1.0;
        }
    }
    if found == 0.0 {
        return 1.0;
    }
    let between = max(sum / found, 1.0e-3);
    let width = clamp(lamp.shadow.z * (1.0 - between) / between, texel, max(most, texel));
    var lit = 0.0;
    for (var i = 0u; i < SOFT_TAPS; i++) {
        let away = disc_ray(disc, disc_point(i, SOFT_TAPS, turn) * width);
        let side = lamp_views[lamp_view(lamp, away)];
        let at = lamp_place(side, disc.start + away);
        let uv = lamp_inside(side, at.xy, texel_uv);
        lit += textureSampleCompareLevel(lamp_maps, shadow_sampler, uv, at.z);
    }
    return lit / f32(SOFT_TAPS);
}

// The same for a point in the air, with one sample.
fn lamp_reaches(lamp: Lamp, world: vec3<f32>) -> f32 {
    let away = world - lamp.position_range.xyz;
    if lamp.shadow.x < 0.0 || dot(away, away) < 1.0e-8 {
        return 1.0;
    }
    let view = lamp_views[lamp_view(lamp, away)];
    let at = lamp_place(view, world);
    let uv = lamp_inside(view, at.xy, 1.0 / f32(textureDimensions(lamp_maps).x));
    return textureSampleCompareLevel(lamp_maps, shadow_sampler, uv, at.z);
}
