// Trees of boxes that rays walk through. The Rust side is in crates/aether_render/src/rays.rs.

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
    // Number of its distance field, or `NO_GRID`.
    grid: u32,
    // Single numbers, because vectors would start later.
    padding_a: u32,
    padding_b: u32,
    padding_c: u32,
}

const NO_GRID = 0xffffffffu;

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
