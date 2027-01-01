// Gaussian splats: `prepare` projects them, /shaders/splat_sort.wgsl sorts them, and then
// they are drawn from back to front as soft ellipses. Mirrored by
// crates/aether_render/src/splats.rs.
//!include common.wgsl

@group(0) @binding(0) var<uniform> frame: Frame;

struct Splat {
    x: f32,
    y: f32,
    z: f32,
    scale_x: f32,
    scale_y: f32,
    scale_z: f32,
    // 8-bit sRGB and opacity.
    color: u32,
    // The quaternion's w, x, y and z in 8 bits each.
    rotation: u32,
}

// One entity that shows a capture.
struct Shown {
    // Rows of the matrices to world space.
    model: array<vec4<f32>, 3>,
    previous_model: array<vec4<f32>, 3>,
    // First splat, number of splats, first place in the lists that are filled
    range: vec4<u32>,
}

struct Projected {
    // Without the sub-pixel offset.
    center: vec2<f32>,
    depth: f32,
    color: u32,
    // The long half-axis in pixels, y up, and the length of the other one.
    axis: vec2<f32>,
    width: f32,
    // In the image, since the last frame.
    motion: u32,
}

struct Draw {
    vertex_count: u32,
    instance_count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
}

@group(1) @binding(0) var<uniform> shown: Shown;
@group(1) @binding(1) var<storage, read> splats: array<Splat>;
@group(1) @binding(2) var<storage, read_write> projected: array<Projected>;
// Pairs of a key and a place in `projected`.
@group(1) @binding(3) var<storage, read_write> order: array<vec2<u32>>;
@group(1) @binding(4) var<storage, read_write> draw: Draw;

// Sorts behind everything that is visible.
const HIDDEN = 65535u;
// Doublings of the distance that keys tell apart.
const KEY_RANGE = 24.0;
// Ellipses end where their opacity has fallen to e^-4.
const EXTENT = 2.0;
// Share of the image. History farther away is of no use.
const MOST_MOTION = 0.25;

fn transform(rows: array<vec4<f32>, 3>, p: vec3<f32>) -> vec3<f32> {
    let v = vec4<f32>(p, 1.0);
    return vec3<f32>(dot(rows[0], v), dot(rows[1], v), dot(rows[2], v));
}

// Keeps the angle and makes the length 1.
fn direction_or_x(v: vec2<f32>) -> vec2<f32> {
    let size = length(v);
    return select(vec2<f32>(1.0, 0.0), v / max(size, 1e-20), size > 1e-9);
}

@compute @workgroup_size(256)
fn prepare(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= shown.range.y {
        return;
    }
    let place = shown.range.z + id.x;
    order[place] = vec2<u32>(HIDDEN, place);
    let splat = splats[shown.range.x + id.x];
    let position = vec3<f32>(splat.x, splat.y, splat.z);
    let world = transform(shown.model, position);
    let seen = (frame.view * vec4<f32>(world, 1.0)).xyz;
    let distance = -seen.z;
    let near = frame.jitter.z;
    let depth = stored_depth(frame, distance);
    if distance <= near || depth <= 0.0 {
        return;
    }

    // Columns: where the splat's half-axes point, seen from the camera.
    let q = normalize(unpack4x8unorm(splat.rotation) * 255.0 - 128.0);
    let w = q.x;
    let v = q.yzw;
    let scale = vec3<f32>(splat.scale_x, splat.scale_y, splat.scale_z);
    var axes: mat3x3<f32>;
    for (var i = 0; i < 3; i++) {
        var unit = vec3<f32>(0.0);
        unit[i] = scale[i];
        let turned = unit + 2.0 * cross(v, cross(v, unit) + w * unit);
        let along = vec3<f32>(
            dot(shown.model[0].xyz, turned),
            dot(shown.model[1].xyz, turned),
            dot(shown.model[2].xyz, turned),
        );
        axes[i] = (frame.view * vec4<f32>(along, 0.0)).xyz;
    }
    // The projection, made linear at the centre, in pixels.
    let rows = transpose(axes);
    let focal = frame.viewport.zw * frame.viewport.xy * 0.5;
    var slope = seen.xy / distance;
    var a = focal.x / distance * (rows[0] + slope.x * rows[2]);
    var b = focal.y / distance * (rows[1] + slope.y * rows[2]);
    if is_flat(frame) {
        slope = seen.xy;
        a = focal.x * rows[0];
        b = focal.y * rows[1];
    }
    // At least about a pixel wide, so that small splats do not flicker.
    let xx = dot(a, a) + 0.3;
    let yy = dot(b, b) + 0.3;
    let xy = dot(a, b);
    let middle = 0.5 * (xx + yy);
    let spread = length(vec2<f32>(0.5 * (xx - yy), xy));
    let long = middle + spread;
    let short = max(middle - spread, 0.1);
    let turned = select(vec2<f32>(xy, long - xx), vec2<f32>(long - yy, xy), xx >= yy);
    let most = max(frame.viewport.x, frame.viewport.y);
    let reach = min(EXTENT * sqrt(2.0 * long), most);
    let center = slope * frame.viewport.zw;
    let margin = 2.0 * reach / frame.viewport.xy;
    if any(abs(center) > 1.0 + margin) {
        return;
    }

    let now = frame.steady_view_proj * vec4<f32>(world, 1.0);
    let was_at = transform(shown.previous_model, position);
    let before = frame.previous_view_proj * vec4<f32>(was_at, 1.0);
    var motion = vec2<f32>(0.0);
    if before.w > 0.0 {
        motion = (now.xy / now.w - before.xy / before.w) * vec2<f32>(0.5, -0.5);
    }
    projected[place] = Projected(
        center,
        depth,
        splat.color,
        direction_or_x(turned) * reach,
        min(EXTENT * sqrt(2.0 * short), most),
        pack2x16snorm(motion / MOST_MOTION),
    );
    let nearness = 1.0 - saturate(log2(distance / near) / KEY_RANGE);
    order[place].x = u32(nearness * f32(HIDDEN - 1u));
    atomicAdd(&draw.instance_count, 1u);
}

@group(1) @binding(0) var<storage, read> ready: array<Projected>;
@group(1) @binding(1) var<storage, read> sorted: array<vec2<u32>>;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) place: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) motion: vec2<f32>,
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

@vertex
fn vertex(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) instance: u32,
) -> Corner {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[index];
    let splat = ready[sorted[instance].y];
    let side = direction_or_x(splat.axis).yx * vec2<f32>(-1.0, 1.0) * splat.width;
    let offset = corner.x * splat.axis + corner.y * side;
    let at = splat.center + frame.jitter.xy + 2.0 * offset / frame.viewport.xy;
    let color = unpack4x8unorm(splat.color);
    var out: Corner;
    out.position = vec4<f32>(at, splat.depth, 1.0);
    out.place = corner * EXTENT;
    out.color = vec4<f32>(to_linear(color.rgb), color.a);
    out.motion = unpack2x16snorm(splat.motion) * MOST_MOTION;
    return out;
}

fn opacity(in: Corner) -> f32 {
    let r = dot(in.place, in.place);
    if r > EXTENT * EXTENT {
        discard;
    }
    return in.color.a * exp(-r);
}

@fragment
fn fragment(in: Corner) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color.rgb, opacity(in));
}

struct Moving {
    @location(0) color: vec4<f32>,
    // Blended like the colour, so anti-aliasing follows what covers most of the pixel.
    @location(1) motion: vec4<f32>,
}

@fragment
fn moving(in: Corner) -> Moving {
    let alpha = opacity(in);
    return Moving(vec4<f32>(in.color.rgb, alpha), vec4<f32>(in.motion, 0.0, alpha));
}
