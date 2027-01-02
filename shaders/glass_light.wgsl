// Fills the grid of glass_grid.wgsl: some rays start in each cell, and the results are smoothed
// over time. The including file provides `light_from`, which follows a ray, and includes
// gbuffer.wgsl and random.wgsl.
//!include glass_grid.wgsl

@group(2) @binding(0) var old_red: texture_3d<f32>;
@group(2) @binding(1) var old_green: texture_3d<f32>;
@group(2) @binding(2) var old_blue: texture_3d<f32>;
@group(2) @binding(3) var linear_clamp: sampler;
@group(2) @binding(4) var out_red: texture_storage_3d<rgba16float, write>;
@group(2) @binding(5) var out_green: texture_storage_3d<rgba16float, write>;
@group(2) @binding(6) var out_blue: texture_storage_3d<rgba16float, write>;

const GLASS_RAYS = 4u;

struct Cell {
    world: vec3<f32>,
    depth: f32,
}

// Nothing behind the nearest solid surface shows, so cells there move in front of it. That also
// keeps the dark inside of walls out of the cells next to them.
fn cell_at(place: vec3<f32>, slices: f32) -> Cell {
    let pixel = vec2<i32>(min(place.xy * frame.viewport.xy, frame.viewport.xy - 1.0));
    let solid = view_depth(pixel);
    var depth = glass_cell_depth(place.z, slices);
    if solid > 0.0 {
        depth = min(depth, solid * 0.97);
    }
    let line = line_at(place.xy);
    return Cell(frame.camera.xyz + line.start + line.direction * depth, depth);
}

@compute @workgroup_size(4, 4, 4)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_red);
    if any(id >= size) {
        return;
    }
    let cells = vec3<f32>(size);
    let age = frame.projection.w;
    var red = vec4<f32>(0.0);
    var green = vec4<f32>(0.0);
    var blue = vec4<f32>(0.0);
    for (var i = 0u; i < GLASS_RAYS; i++) {
        seed_random(id.xy + id.z * vec2<u32>(37u, 17u), 0u, 11u + i);
        let chance = spread(u32(age));
        let place = (vec3<f32>(id) + vec3<f32>(chance.zw, fract(random() + age * 0.7548777))) / cells;
        let start = cell_at(vec3<f32>(place.xy, place.z * cells.z), cells.z);
        // Evenly over all directions.
        let up = 1.0 - 2.0 * chance.x;
        let angle = chance.y * 2.0 * PI;
        let flat_part = sqrt(max(1.0 - up * up, 0.0));
        let direction = vec3<f32>(flat_part * cos(angle), up, flat_part * sin(angle));
        let lamp = fract(random() + age * 0.618034);
        // Single bright rays would make whole cells flicker.
        let light = min(light_from(start.world, start.depth, direction, lamp), vec3<f32>(20.0));
        let share = vec4<f32>(direction * 3.0, 1.0) / f32(GLASS_RAYS);
        red += share * light.r;
        green += share * light.g;
        blue += share * light.b;
    }

    // The same place in the last frame.
    if age > 0.0 {
        let middle = (vec3<f32>(id) + 0.5) / cells;
        let now = cell_at(vec3<f32>(middle.xy, middle.z * cells.z), cells.z);
        let clip = frame.previous_view_proj * vec4<f32>(now.world, 1.0);
        let ahead = clip_distance(frame, clip);
        let uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
        if ahead > 0.0 && all(uv > vec2<f32>(0.0)) && all(uv < vec2<f32>(1.0)) {
            // Cells in front of a wall keep to themselves, instead of mixing with each other.
            let own = glass_cell_depth(f32(id.z) + 0.5, cells.z);
            let slice = glass_depth_slice(max(ahead * own / max(now.depth, 1.0e-3), GLASS_NEAREST));
            let old = vec3<f32>(uv, slice);
            let weight = max(1.0 / (age + 1.0), 0.03);
            red = mix(textureSampleLevel(old_red, linear_clamp, old, 0.0), red, weight);
            green = mix(textureSampleLevel(old_green, linear_clamp, old, 0.0), green, weight);
            blue = mix(textureSampleLevel(old_blue, linear_clamp, old, 0.0), blue, weight);
        }
    }
    textureStore(out_red, id, red);
    textureStore(out_green, id, green);
    textureStore(out_blue, id, blue);
}
