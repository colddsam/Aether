//!include common.wgsl
//!include meshlet_common.wgsl
// Decides which meshlets to draw, in two passes. The first tests every meshlet against the
// view, its normal cone and the depth of the previous frame. What the old depth hides is set
// aside, and tested again by the second pass against the depth of what the first pass drew.
// So nothing visible is ever missing, whatever moved in between.

struct Cull {
    // Where each size class starts in `visible`; the second pass adds `second`.
    starts: vec4<u32>,
    second: u32,
    instances: u32,
    // Meshlets of all instances.
    total: u32,
    // 1: choose detail by its error on the screen, 0: test only full detail
    choose_detail: u32,
    // Pixels that a length of 1 covers at distance 1, or at any in an orthographic view.
    pixels: f32,
    // Largest error on the screen, in pixels.
    tolerance: f32,
    near: f32,
    padding: f32,
}

struct Draw {
    vertices: u32,
    instances: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
}

struct Work {
    // By size class, for the first and the second pass.
    draws: array<Draw, 8>,
    // Workgroups of the second pass.
    groups_x: atomic<u32>,
    groups_y: u32,
    groups_z: u32,
    deferred: atomic<u32>,
    triangles: atomic<u32>,
    // Meshlets of the chosen detail, whether visible or not.
    considered: atomic<u32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<uniform> cull: Cull;
@group(0) @binding(2) var<storage, read> instances: array<Instance>;
@group(0) @binding(3) var<storage, read> meshlets: array<Meshlet>;
@group(0) @binding(4) var<storage, read_write> visible: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> work: Work;
@group(0) @binding(6) var<storage, read_write> deferred: array<vec2<u32>>;
@group(1) @binding(0) var hiz: texture_2d<f32>;

const GROUP = 64u;
// What one dispatch can cover.
const MAX_DEFERRED = 65535u * GROUP;

// The largest factor by which a transform stretches anything, or slightly more.
fn stretch(rows: array<vec4<f32>, 3>) -> f32 {
    let x = vec3<f32>(rows[0].x, rows[1].x, rows[2].x);
    let y = vec3<f32>(rows[0].y, rows[1].y, rows[2].y);
    let z = vec3<f32>(rows[0].z, rows[1].z, rows[2].z);
    let xy = abs(dot(x, y));
    let yz = abs(dot(y, z));
    let zx = abs(dot(z, x));
    return sqrt(max(dot(x, x) + xy + zx, max(dot(y, y) + xy + yz, dot(z, z) + yz + zx)));
}

fn world_sphere(rows: array<vec4<f32>, 3>, scale: f32, sphere: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(transform(rows, sphere.xyz), sphere.w * scale);
}

fn in_view(sphere: vec4<f32>) -> bool {
    let m = transpose(frame.view_proj);
    // The last one, where the view ends, lets everything through if it has no end.
    let planes = array<vec4<f32>, 6>(
        m[3] + m[0], m[3] - m[0], m[3] + m[1], m[3] - m[1], m[3] - m[2], m[2],
    );
    for (var i = 0; i < 6; i++) {
        let plane = planes[i];
        if dot(plane, vec4<f32>(sphere.xyz, 1.0)) < -sphere.w * length(plane.xyz) {
            return false;
        }
    }
    return true;
}

// Whether something nearer covers the whole sphere in `hiz`.
fn is_hidden(sphere: vec4<f32>, view_proj: mat4x4<f32>) -> bool {
    var low = vec2<f32>(1.0e9);
    var high = vec2<f32>(-1.0e9);
    var nearest = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let side = vec3<f32>(vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u)) * 2.0 - 1.0;
        let clip = view_proj * vec4<f32>(sphere.xyz + side * sphere.w, 1.0);
        // In front of the near plane.
        if clip.z >= clip.w {
            return false;
        }
        nearest = max(nearest, clip.z / clip.w);
        let ndc = clip.xy / clip.w;
        low = min(low, ndc);
        high = max(high, ndc);
    }
    let size = vec2<f32>(textureDimensions(hiz));
    let from_uv = saturate(vec2<f32>(low.x, -high.y) * 0.5 + 0.5);
    let to_uv = saturate(vec2<f32>(high.x, -low.y) * 0.5 + 0.5);
    let extent = (to_uv - from_uv) * size;
    // The level where the box spans at most two texels each way.
    let level = u32(ceil(log2(max(max(extent.x, extent.y), 1.0))));
    if level >= textureNumLevels(hiz) {
        return false;
    }
    let limit = vec2<i32>(textureDimensions(hiz, level)) - 1;
    let first = clamp(vec2<i32>(from_uv * size) >> vec2<u32>(level), vec2<i32>(0), limit);
    let last = clamp(vec2<i32>(to_uv * size) >> vec2<u32>(level), vec2<i32>(0), limit);
    var farthest = textureLoad(hiz, first, level).r;
    farthest = min(farthest, textureLoad(hiz, last, level).r);
    farthest = min(farthest, textureLoad(hiz, vec2<i32>(first.x, last.y), level).r);
    farthest = min(farthest, textureLoad(hiz, vec2<i32>(last.x, first.y), level).r);
    // Depth is reversed: larger is nearer. A little slack covers rounding.
    return nearest * 1.00001 < farthest;
}

fn faces_away(rows: array<vec4<f32>, 3>, m: Meshlet) -> bool {
    // Which side of a plane the viewer is on does not depend on the space, so testing in
    // object space is right for any transform, including mirrored ones.
    let r0 = rows[0].xyz;
    let r1 = rows[1].xyz;
    let r2 = rows[2].xyz;
    let offset = frame.camera.xyz - vec3<f32>(rows[0].w, rows[1].w, rows[2].w);
    let volume = dot(r0, cross(r1, r2));
    if abs(volume) < 1.0e-20 {
        return false;
    }
    let camera = (cross(r1, r2) * offset.x + cross(r2, r0) * offset.y + cross(r0, r1) * offset.z)
        / volume;
    let towards = m.sphere.xyz - camera;
    return dot(towards, m.cone.xyz) >= m.cone.w * length(towards) + m.sphere.w;
}

// Pixels that an error covers at the nearest point of a sphere.
fn error_size(error: f32, sphere: vec4<f32>) -> f32 {
    if is_flat(frame) {
        return error * cull.pixels;
    }
    let distance = max(length(sphere.xyz - frame.camera.xyz) - sphere.w, cull.near);
    return error * cull.pixels / distance;
}

fn draw(instance: u32, meshlet: u32, pass_index: u32) {
    let triangles = meshlets[meshlet].triangle_count;
    let size_class = min((triangles - 1u) / 32u, 3u);
    let place = atomicAdd(&work.draws[pass_index * 4u + size_class].instances, 1u);
    visible[cull.starts[size_class] + pass_index * cull.second + place] = vec2<u32>(instance, meshlet);
    atomicAdd(&work.triangles, triangles);
}

@compute @workgroup_size(64)
fn cull_first(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let task = id.x + id.y * groups.x * GROUP;
    if task >= cull.total {
        return;
    }
    // The last instance that starts at or before this task.
    var low = 0u;
    var high = cull.instances;
    while high - low > 1u {
        let middle = (low + high) / 2u;
        if instances[middle].links.z <= task {
            low = middle;
        } else {
            high = middle;
        }
    }
    let links = instances[low].links;
    let index = links.x + task - links.z;
    let m = meshlets[index];
    let rows = instances[low].model;
    let scale = stretch(rows);

    if cull.choose_detail == 1u {
        // Every ancestor has a larger error and sphere, so exactly one level passes.
        let own = world_sphere(rows, scale, m.lod_sphere);
        let parent = world_sphere(rows, scale, m.parent_sphere);
        let is_last = m.parent_error > 1.0e30;
        if error_size(m.error * scale, own) > cull.tolerance
            || (!is_last && error_size(m.parent_error * scale, parent) <= cull.tolerance)
        {
            return;
        }
    }
    atomicAdd(&work.considered, 1u);
    if !in_view(world_sphere(rows, scale, m.sphere))
        || ((links.w & LINK_CLOSED) != 0u && faces_away(rows, m))
    {
        return;
    }
    let before = instances[low].previous;
    if is_hidden(world_sphere(before, stretch(before), m.sphere), frame.previous_view_proj) {
        let place = atomicAdd(&work.deferred, 1u);
        if place < MAX_DEFERRED {
            deferred[place] = vec2<u32>(low, index);
            atomicMax(&work.groups_x, place / GROUP + 1u);
            return;
        }
    }
    draw(low, index, 0u);
}

@compute @workgroup_size(64)
fn cull_second(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= min(atomicLoad(&work.deferred), MAX_DEFERRED) {
        return;
    }
    let candidate = deferred[id.x];
    let rows = instances[candidate.x].model;
    let sphere = world_sphere(rows, stretch(rows), meshlets[candidate.y].sphere);
    if !is_hidden(sphere, frame.view_proj) {
        draw(candidate.x, candidate.y, 1u);
    }
}
