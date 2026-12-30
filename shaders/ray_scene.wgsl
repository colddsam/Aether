//!include ray_tree.wgsl
// The scene for rays: a tree over the instances, and a tree over the triangles of each mesh.
// Includes need `trace_instance`, which finds the nearest surface of one instance.

@group(3) @binding(0) var<storage, read> scene_nodes: array<Node>;
@group(3) @binding(1) var<storage, read> ray_instances: array<RayInstance>;
@group(3) @binding(2) var<storage, read> mesh_nodes: array<Node>;
@group(3) @binding(3) var<storage, read> ray_triangles: array<RayTriangle>;

struct MeshHit {
    // The limit for rays that miss.
    distance: f32,
    // Any length and side, in the space of the mesh.
    normal: vec3<f32>,
}

// `base` is where this tree may start to use the stack.
fn trace_mesh(root: u32, origin: vec3<f32>, direction: vec3<f32>, limit: f32, any_hit: bool, base: u32) -> MeshHit {
    var best = limit;
    var normal = vec3<f32>(0.0);
    let inverse = inverse_direction(direction);
    var depth = base;
    var first = mesh_nodes[root].first;
    var count = mesh_nodes[root].count;
    loop {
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
                    && distance < best
                {
                    best = distance;
                    normal = cross(t.e1.xyz, t.e2.xyz);
                    if any_hit {
                        return MeshHit(best, normal);
                    }
                }
            }
        } else {
            let left = mesh_nodes[first];
            let right = mesh_nodes[first + 1u];
            let a = enter_box(left.low, left.high, origin, inverse, best);
            let b = enter_box(right.low, right.high, origin, inverse, best);
            let is_left = a <= b;
            if max(a, b) < 1.0e30 && depth < STACK {
                stack[depth] = select(first, first + 1u, is_left);
                depth += 1u;
            }
            if min(a, b) < 1.0e30 {
                first = select(right.first, left.first, is_left);
                count = select(right.count, left.count, is_left);
                continue;
            }
        }
        if depth == base {
            break;
        }
        depth -= 1u;
        first = mesh_nodes[stack[depth]].first;
        count = mesh_nodes[stack[depth]].count;
    }
    return MeshHit(best, normal);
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
    var local = vec3<f32>(0.0);
    var depth = 0u;
    var first = scene_nodes[0u].first;
    var count = scene_nodes[0u].count;
    loop {
        if count > 0u {
            for (var i = first; i < first + count; i++) {
                let rows = ray_instances[i].inverse;
                let start = vec4<f32>(origin, 1.0);
                let from_there = vec3<f32>(dot(rows[0], start), dot(rows[1], start), dot(rows[2], start));
                let along = vec3<f32>(
                    dot(rows[0].xyz, direction),
                    dot(rows[1].xyz, direction),
                    dot(rows[2].xyz, direction),
                );
                // Not normalized, so distances are the same as in the world.
                let found = trace_instance(i, from_there, along, nearest, any_hit, depth);
                if found.distance < nearest {
                    nearest = found.distance;
                    hit.distance = nearest;
                    hit.instance = i;
                    local = found.normal;
                    if any_hit {
                        return hit;
                    }
                }
            }
        } else {
            let left = scene_nodes[first];
            let right = scene_nodes[first + 1u];
            let a = enter_box(left.low, left.high, origin, inverse, nearest);
            let b = enter_box(right.low, right.high, origin, inverse, nearest);
            let is_left = a <= b;
            if max(a, b) < 1.0e30 && depth < STACK {
                stack[depth] = select(first, first + 1u, is_left);
                depth += 1u;
            }
            if min(a, b) < 1.0e30 {
                first = select(right.first, left.first, is_left);
                count = select(right.count, left.count, is_left);
                continue;
            }
        }
        if depth == 0u {
            break;
        }
        depth -= 1u;
        first = scene_nodes[stack[depth]].first;
        count = scene_nodes[stack[depth]].count;
    }
    if hit.distance >= 0.0 {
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
