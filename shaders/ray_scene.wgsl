// The scene for rays: a tree over the instances, and a tree over the triangles of each mesh.
// The Rust side is in crates/aether_render/src/rays.rs.

struct Node {
    low: vec3<f32>,
    // Inner nodes: the first of two children next to each other. Leaves: the first item.
    first: u32,
    high: vec3<f32>,
    // Items in a leaf, 0 for inner nodes.
    count: u32,
}

struct RayTriangle {
    corner: vec4<f32>,
    e1: vec4<f32>,
    e2: vec4<f32>,
}

struct RayInstance {
    // Rows of the matrix from the world to the mesh.
    inverse: array<vec4<f32>, 3>,
    base_color: vec3<f32>,
    // Root of its tree in `mesh_nodes`.
    root: u32,
    emissive: vec3<f32>,
    // Distance that the simplified mesh may be off, in the world.
    error: f32,
}

@group(3) @binding(0) var<storage, read> scene_nodes: array<Node>;
@group(3) @binding(1) var<storage, read> ray_instances: array<RayInstance>;
@group(3) @binding(2) var<storage, read> mesh_nodes: array<Node>;
@group(3) @binding(3) var<storage, read> ray_triangles: array<RayTriangle>;

struct Hit {
    // Negative if nothing was hit.
    distance: f32,
    instance: u32,
    // Unit vector, against the ray.
    normal: vec3<f32>,
}

// Where a ray enters a box, or a huge number if it misses.
fn enter_box(low: vec3<f32>, high: vec3<f32>, origin: vec3<f32>, inverse: vec3<f32>, limit: f32) -> f32 {
    let a = (low - origin) * inverse;
    let b = (high - origin) * inverse;
    let near = min(a, b);
    let far = max(a, b);
    let start = max(max(near.x, near.y), max(near.z, 0.0));
    let end = min(min(far.x, far.y), min(far.z, limit));
    return select(1.0e30, start, start <= end);
}

fn inverse_direction(d: vec3<f32>) -> vec3<f32> {
    let tiny = select(vec3<f32>(-1.0e-12), vec3<f32>(1.0e-12), d >= vec3<f32>(0.0));
    return 1.0 / select(d, tiny, abs(d) < vec3<f32>(1.0e-12));
}

const STACK = 48u;
var<private> stack: array<u32, 48>;

struct MeshHit {
    distance: f32,
    triangle: u32,
}

// `base` is where this tree may start to use the stack.
fn trace_mesh(root: u32, origin: vec3<f32>, direction: vec3<f32>, limit: f32, any_hit: bool, base: u32) -> MeshHit {
    var best = MeshHit(limit, 0xffffffffu);
    let inverse = inverse_direction(direction);
    var depth = base;
    var node = root;
    loop {
        let count = mesh_nodes[node].count;
        let first = mesh_nodes[node].first;
        if count > 0u {
            for (var i = first; i < first + count; i++) {
                let t = ray_triangles[i];
                let p = cross(direction, t.e2.xyz);
                let volume = dot(t.e1.xyz, p);
                let scale = 1.0 / volume;
                let offset = origin - t.corner.xyz;
                let u = dot(offset, p) * scale;
                let q = cross(offset, t.e1.xyz);
                let v = dot(direction, q) * scale;
                let distance = dot(t.e2.xyz, q) * scale;
                if volume != 0.0 && u >= 0.0 && v >= 0.0 && u + v <= 1.0 && distance > 0.0
                    && distance < best.distance
                {
                    best = MeshHit(distance, i);
                    if any_hit {
                        return best;
                    }
                }
            }
        } else {
            let a = enter_box(mesh_nodes[first].low, mesh_nodes[first].high, origin, inverse, best.distance);
            let b = enter_box(mesh_nodes[first + 1u].low, mesh_nodes[first + 1u].high, origin, inverse, best.distance);
            let nearer = select(first + 1u, first, a <= b);
            if max(a, b) < 1.0e30 && depth < STACK {
                stack[depth] = first + first + 1u - nearer;
                depth += 1u;
            }
            if min(a, b) < 1.0e30 {
                node = nearer;
                continue;
            }
        }
        if depth == base {
            return best;
        }
        depth -= 1u;
        node = stack[depth];
    }
    return best;
}

// With `any_hit`, stops at the first surface instead of the nearest.
fn trace_scene(origin: vec3<f32>, direction: vec3<f32>, limit: f32, any_hit: bool) -> Hit {
    var hit = Hit(-1.0, 0u, vec3<f32>(0.0));
    var nearest = limit;
    if scene_nodes[0].first == 0u && scene_nodes[0].count == 0u {
        // An empty scene.
        return hit;
    }
    let inverse = inverse_direction(direction);
    var triangle = 0u;
    var depth = 0u;
    var node = 0u;
    loop {
        let count = scene_nodes[node].count;
        let first = scene_nodes[node].first;
        if count > 0u {
            for (var i = first; i < first + count; i++) {
                let rows = ray_instances[i].inverse;
                let start = vec4<f32>(origin, 1.0);
                let local = vec3<f32>(dot(rows[0], start), dot(rows[1], start), dot(rows[2], start));
                let along = vec3<f32>(
                    dot(rows[0].xyz, direction),
                    dot(rows[1].xyz, direction),
                    dot(rows[2].xyz, direction),
                );
                // Not normalized, so distances are the same as in the world.
                let found = trace_mesh(ray_instances[i].root, local, along, nearest, any_hit, depth);
                if found.distance < nearest {
                    nearest = found.distance;
                    hit.distance = nearest;
                    hit.instance = i;
                    triangle = found.triangle;
                    if any_hit {
                        return hit;
                    }
                }
            }
        } else {
            let a = enter_box(scene_nodes[first].low, scene_nodes[first].high, origin, inverse, nearest);
            let b = enter_box(scene_nodes[first + 1u].low, scene_nodes[first + 1u].high, origin, inverse, nearest);
            let nearer = select(first + 1u, first, a <= b);
            if max(a, b) < 1.0e30 && depth < STACK {
                stack[depth] = first + first + 1u - nearer;
                depth += 1u;
            }
            if min(a, b) < 1.0e30 {
                node = nearer;
                continue;
            }
        }
        if depth == 0u {
            break;
        }
        depth -= 1u;
        node = stack[depth];
    }
    if hit.distance >= 0.0 {
        let t = ray_triangles[triangle];
        let local = cross(t.e1.xyz, t.e2.xyz);
        // Normals transform with the transposed inverse.
        let rows = ray_instances[hit.instance].inverse;
        let normal = rows[0].xyz * local.x + rows[1].xyz * local.y + rows[2].xyz * local.z;
        hit.normal = normalize(normal);
        if dot(hit.normal, direction) > 0.0 {
            hit.normal = -hit.normal;
        }
    }
    return hit;
}
