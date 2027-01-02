// Rays through distance fields, for passes that bind the ray scene with fields. Includes
// gbuffer.wgsl and random.wgsl before this.
//!include ray_scene.wgsl
//!include hit_light.wgsl

struct Grid {
    // Place of the first point, and the distance between neighbours.
    low: vec3<f32>,
    voxel: f32,
    size: vec3<u32>,
    // Where its distances start, two in each number and counted in 64 voxels.
    first: u32,
}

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
