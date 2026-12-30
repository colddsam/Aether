//!include gbuffer.wgsl
//!include random.wgsl
//!include ray_scene.wgsl
//!include hit_light.wgsl
// Global illumination with distance fields: rays walk through the scene in steps that are as
// long as the distance to the next surface (sphere tracing, Hart 1996). Every mesh has a field of
// its own, as in Unreal's Lumen, so instances can move freely. Fields are too coarse for thin
// walls and too slow to make for bent meshes, so rays follow the triangles of those.

struct Grid {
    // Place of the first point, and the distance between neighbours.
    low: vec3<f32>,
    voxel: f32,
    size: vec3<u32>,
    // Where its distances start, two in each number and counted in 64 voxels.
    first: u32,
}

@group(2) @binding(1) var out_diffuse: texture_storage_2d<rgba16float, write>;
@group(2) @binding(2) var out_glossy: texture_storage_2d<rgba16float, write>;
@group(3) @binding(4) var<storage, read> grids: array<Grid>;
@group(3) @binding(5) var<storage, read> distances: array<u32>;
@group(0) @binding(3) var shadow_maps: texture_depth_2d_array;
@group(0) @binding(4) var shadow_sampler: sampler_comparison;

const STEPS = 24;
// Surfaces are where the field falls below this many voxels.
const SURFACE = 0.25;
// Texels of shadow maps may be this large, relative to the way of the ray.
const SHADOW_DETAIL = 0.03;

// The grid that a ray is in, which is read only once.
var<private> grid: Grid;

// The distance at a place that is given in voxels, in voxels.
fn field(place: vec3<f32>) -> f32 {
    let last = grid.size - 1u;
    let p = clamp(place, vec3<f32>(0.0), vec3<f32>(last));
    let a = min(vec3<u32>(p), last - 1u);
    let t = p - vec3<f32>(a);
    let row = (grid.size.x + 1u) / 2u;
    let layer = row * grid.size.y;
    let i = grid.first + a.x / 2u + row * a.y + layer * a.z;
    // Two neighbours along X, for each of the four edges of the cell.
    var x0 = vec4<f32>(unpack2x16snorm(distances[i]), unpack2x16snorm(distances[i + row]));
    var x1 = vec4<f32>(unpack2x16snorm(distances[i + layer]), unpack2x16snorm(distances[i + layer + row]));
    if (a.x & 1u) == 1u {
        x0 = vec4<f32>(x0.y, unpack2x16snorm(distances[i + 1u]).x, x0.w, unpack2x16snorm(distances[i + row + 1u]).x);
        x1 = vec4<f32>(x1.y, unpack2x16snorm(distances[i + layer + 1u]).x, x1.w, unpack2x16snorm(distances[i + layer + row + 1u]).x);
    }
    let z = mix(x0, x1, t.z);
    let y = mix(z.xy, z.zw, t.y);
    return mix(y.x, y.y, t.x) * 64.0;
}

// Origin and direction are in the space of the mesh. The direction is not a unit vector, so
// that distances are those of the world.
fn trace_instance(i: u32, origin: vec3<f32>, direction: vec3<f32>, limit: f32, any_hit: bool, base: u32) -> MeshHit {
    let root = ray_instances[i].root;
    let number = ray_instances[i].grid;
    if number == NO_GRID {
        return trace_mesh(root, origin, direction, limit, any_hit, base);
    }
    grid = grids[number];
    let scale = 1.0 / grid.voxel;
    let start = (origin - grid.low) * scale;
    let along = direction * scale;
    let high = vec3<f32>(grid.size - 1u);
    let inverse = inverse_direction(along);
    var t = enter_box(vec3<f32>(0.0), high, start, inverse, limit);
    let far = max(-start * inverse, (high - start) * inverse);
    let end = min(min(far.x, far.y), min(far.z, limit));
    let speed = length(along);
    // Rays that start on a surface have to get away from it first.
    var before = -1.0e30;
    for (var step = 0; step < STEPS; step++) {
        if t > end {
            return MeshHit(limit, vec3<f32>(0.0));
        }
        let place = start + along * t;
        let distance = field(place);
        if distance < SURFACE && (distance < before || distance < -SURFACE) {
            var normal = vec3<f32>(0.0);
            if !any_hit {
                normal = slope(place);
            }
            return MeshHit(t, normal);
        }
        let least = select(SURFACE, 1.0, distance > before);
        before = distance;
        t += max(distance, least) / speed;
    }
    // Rays along a surface take many steps. The triangles tell what comes next.
    let found = trace_mesh(root, origin + direction * t, direction, limit - t, any_hit, base);
    return MeshHit(t + found.distance, found.normal);
}

// Fields grow fastest straight away from the surface.
fn slope(place: vec3<f32>) -> vec3<f32> {
    let x = vec3<f32>(0.5, 0.0, 0.0);
    let y = vec3<f32>(0.0, 0.5, 0.0);
    let z = vec3<f32>(0.0, 0.0, 0.5);
    return vec3<f32>(
        field(place + x) - field(place - x),
        field(place + y) - field(place - y),
        field(place + z) - field(place - z),
    );
}

// The shadow maps know this without a ray, also behind the camera, as far as they reach. They
// hold everything between a point and the sun. Close hits need more detail than they have.
fn sun_reaches(start: vec3<f32>, hit: Hit) -> bool {
    let sun = frame.sun_direction.xyz;
    for (var i = 0u; i < frame.counts.y; i++) {
        let texel = frame.shadow_texels[i];
        if texel > SHADOW_DETAIL * hit.distance {
            break;
        }
        // Off the surface by some texels, or it would shade itself.
        let slope = 1.0 - saturate(dot(hit.normal, sun));
        let origin = start + (hit.normal * (0.6 + 1.8 * slope) + sun * 0.6) * texel;
        let place = (frame.shadow_view_proj[i] * vec4<f32>(origin, 1.0)).xyz;
        if all(abs(place.xy) < vec2<f32>(0.99)) {
            let uv = place.xy * vec2<f32>(0.5, -0.5) + 0.5;
            return textureSampleCompareLevel(shadow_maps, shadow_sampler, uv, i, place.z) > 0.5;
        }
    }
    return trace_scene(start, sun, 1.0e5, true).distance < 0.0;
}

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
