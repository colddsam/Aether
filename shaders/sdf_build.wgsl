//!include ray_tree.wgsl
// Measures how far the points of a grid are from the surface of a mesh. Runs once per mesh.

struct Job {
    // Place of the first point, and the distance between neighbours.
    low: vec3<f32>,
    voxel: f32,
    // Points along each axis.
    size: vec3<u32>,
    // Where the distances go, two in each number.
    first: u32,
    // Root of the tree of the mesh.
    root: u32,
    padding_a: u32,
    padding_b: u32,
    padding_c: u32,
}

@group(0) @binding(0) var<uniform> job: Job;
@group(0) @binding(1) var<storage, read> mesh_nodes: array<Node>;
@group(0) @binding(2) var<storage, read> ray_triangles: array<RayTriangle>;
@group(0) @binding(3) var<storage, read_write> distances: array<u32>;

fn squared_to_box(p: vec3<f32>, node: u32) -> f32 {
    let outside = max(max(mesh_nodes[node].low - p, p - mesh_nodes[node].high), vec3<f32>(0.0));
    return dot(outside, outside);
}

fn squared_to_edge(p: vec3<f32>, edge: vec3<f32>) -> f32 {
    let rest = p - edge * saturate(dot(p, edge) / max(dot(edge, edge), 1.0e-20));
    return dot(rest, rest);
}

fn squared_to_triangle(p: vec3<f32>, t: RayTriangle) -> f32 {
    let offset = p - t.corner.xyz;
    let normal = cross(t.e1.xyz, t.e2.xyz);
    let area = dot(normal, normal);
    let u = dot(cross(offset, t.e2.xyz), normal);
    let v = dot(cross(t.e1.xyz, offset), normal);
    if area > 0.0 && u >= 0.0 && v >= 0.0 && u + v <= area {
        let height = dot(offset, normal);
        return height * height / area;
    }
    let third = squared_to_edge(offset - t.e1.xyz, t.e2.xyz - t.e1.xyz);
    return min(third, min(squared_to_edge(offset, t.e1.xyz), squared_to_edge(offset, t.e2.xyz)));
}

fn distance_to_mesh(p: vec3<f32>) -> f32 {
    var best = 1.0e30;
    var depth = 0u;
    var node = job.root;
    loop {
        let count = mesh_nodes[node].count;
        let first = mesh_nodes[node].first;
        if count > 0u {
            for (var i = first; i < first + count; i++) {
                best = min(best, squared_to_triangle(p, ray_triangles[i]));
            }
        } else {
            let a = squared_to_box(p, first);
            let b = squared_to_box(p, first + 1u);
            let nearer = select(first + 1u, first, a <= b);
            if max(a, b) < best && depth < STACK {
                stack[depth] = first + first + 1u - nearer;
                depth += 1u;
            }
            if min(a, b) < best {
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
    return sqrt(best);
}

// Whether a ray from here leaves the mesh once more often than it enters.
fn seems_inside(p: vec3<f32>, direction: vec3<f32>) -> bool {
    let inverse = inverse_direction(direction);
    var crossings = 0u;
    var depth = 0u;
    var node = job.root;
    loop {
        let count = mesh_nodes[node].count;
        let first = mesh_nodes[node].first;
        for (var i = first; i < first + count; i++) {
            let t = ray_triangles[i];
            let across = cross(direction, t.e2.xyz);
            let volume = dot(t.e1.xyz, across);
            let scale = 1.0 / volume;
            let offset = p - t.corner.xyz;
            let u = dot(offset, across) * scale;
            let q = cross(offset, t.e1.xyz);
            let v = dot(direction, q) * scale;
            if volume != 0.0 && u >= 0.0 && v >= 0.0 && u + v <= 1.0 && dot(t.e2.xyz, q) * scale > 0.0 {
                crossings += 1u;
            }
        }
        if count == 0u {
            for (var child = first; child < first + 2u; child++) {
                let start = enter_box(mesh_nodes[child].low, mesh_nodes[child].high, p, inverse, 1.0e20);
                if start < 1.0e30 && depth < STACK {
                    stack[depth] = child;
                    depth += 1u;
                }
            }
        }
        if depth == 0u {
            break;
        }
        depth -= 1u;
        node = stack[depth];
    }
    return (crossings & 1u) == 1u;
}

fn field(at: vec3<u32>) -> f32 {
    let p = job.low + vec3<f32>(min(at, job.size - 1u)) * job.voxel;
    let distance = distance_to_mesh(p);
    // Inside, distances are negative. Only closed meshes come here.
    // Rays can slip through between two triangles, so three have to agree by majority.
    var votes = 0u;
    votes += u32(seems_inside(p, vec3<f32>(0.5773, 0.6111, 0.5414)));
    votes += u32(seems_inside(p, vec3<f32>(-0.7215, 0.2389, 0.6499)));
    votes += u32(seems_inside(p, vec3<f32>(0.1873, -0.8127, -0.5517)));
    return select(distance, -distance, votes >= 2u);
}

@compute @workgroup_size(4, 4, 4)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let pairs = (job.size.x + 1u) / 2u;
    if id.x >= pairs || id.y >= job.size.y || id.z >= job.size.z {
        return;
    }
    let left = vec3<u32>(id.x * 2u, id.yz);
    let pair = vec2<f32>(field(left), field(left + vec3<u32>(1u, 0u, 0u)));
    // Counted in voxels. Grids are too small for more than 64.
    distances[job.first + id.x + pairs * (id.y + job.size.y * id.z)] = pack2x16snorm(pair / job.voxel / 64.0);
}
