// What smooth surfaces that light passes through reflect of the image, found by following a ray
// across it. Needs `frame`, and binds what the image is made of.

// What stands behind such surfaces: depth, and the finished image. With the textures of a material
// graph this makes 16, which is all that devices are sure to have. So there are no normals.
@group(2) @binding(2) var glass_depth: texture_depth_2d;
@group(2) @binding(8) var glass_behind: texture_2d<f32>;

// The fewest for surfaces that reflect little, and how many more for mirrors. Few steps can miss
// what is narrow.
const MIRROR_STEPS = 8.0;
const MIRROR_MORE_STEPS = 12.0;
const MIRROR_HALVINGS = 4;
// Short ways across the image take fewer steps, each at least this many pixels long on average.
const MIRROR_PIXELS = 8.0;
// Shares of the image along which reflections fade at its edges.
const MIRROR_EDGE = 0.08;

// The stored depth at a place of the image, 0 for the sky. What is behind has less.
fn image_depth(at: vec3<f32>) -> f32 {
    let uv = at.xy * vec2<f32>(0.5, -0.5) + 0.5;
    return textureLoad(glass_depth, vec2<i32>(uv * frame.viewport.xy), 0);
}

// Where the surface in a pixel of the image is, from the viewer.
fn image_point(pixel: vec2<i32>) -> vec3<f32> {
    let inside = clamp(pixel, vec2<i32>(0), vec2<i32>(frame.viewport.xy) - 1);
    let uv = (vec2<f32>(inside) + 0.5) / frame.viewport.xy;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let line = view_line(frame, (ndc - frame.jitter.xy) / frame.viewport.zw);
    let stored = max(textureLoad(glass_depth, inside, 0), 1.0e-9);
    return line.start + line.direction * view_distance(frame, stored);
}

// The shorter way from a place to its neighbours on both sides, which is the one that stays on the
// same surface.
fn along(at: vec3<f32>, pixel: vec2<i32>, step: vec2<i32>) -> vec3<f32> {
    let forth = image_point(pixel + step) - at;
    let back = at - image_point(pixel - step);
    let forth_length = dot(forth, forth);
    let back_length = dot(back, back);
    // At the edge of the image one of them is missing.
    let takes_forth = back_length == 0.0 || (forth_length > 0.0 && forth_length < back_length);
    return select(back, forth, takes_forth);
}

// Whether a ray meets the side of a surface that the image shows.
fn meets_front(pixel: vec2<i32>, direction: vec3<f32>) -> bool {
    let at = image_point(pixel);
    let normal = cross(along(at, pixel, vec2<i32>(1, 0)), along(at, pixel, vec2<i32>(0, 1)));
    let line = view_line(frame, ((vec2<f32>(pixel) + 0.5) / frame.viewport.xy * vec2<f32>(2.0, -2.0)
        + vec2<f32>(-1.0, 1.0)) / frame.viewport.zw);
    // The viewer sees the front, so both look from the same side.
    return dot(normal, direction) * dot(normal, line.direction) > 0.0;
}

// The light that comes from a direction, and how much is known of it. `indoors` stands for that of
// things whose far side is in the image. `strength` is the share of it that the surface reflects.
fn mirrored_image(
    world: vec3<f32>,
    direction: vec3<f32>,
    indoors: vec3<f32>,
    strength: f32,
    turn: f32,
) -> vec4<f32> {
    let nothing = vec4<f32>(0.0);
    let start = frame.view_proj * vec4<f32>(world, 1.0);
    let change = frame.view_proj * vec4<f32>(direction, 0.0);
    // Up to where the ray passes the viewer, or as good as for ever.
    var reach = 1.0e4;
    if change.w < 0.0 {
        reach = min(reach, 0.95 * start.w / -change.w);
    }
    // Lines in the world are lines in the image, with depths that change evenly.
    let from_here = start.xyz / start.w;
    let end = start + change * reach;
    let way = end.xyz / end.w - from_here;
    // Up to the edge of the image.
    let room = (sign(way.xy) - from_here.xy) / select(way.xy, vec2<f32>(1.0e-9), abs(way.xy) < vec2<f32>(1.0e-9));
    let most = min(1.0, 0.999 * min(abs(room.x), abs(room.y)));

    let pixels = length(way.xy * most * 0.5 * frame.viewport.xy);
    let most_steps = MIRROR_STEPS + MIRROR_MORE_STEPS * smoothstep(0.05, 0.3, strength);
    let steps = i32(clamp(pixels / MIRROR_PIXELS, 4.0, most_steps));

    var clear = 0.0;
    var was_behind = false;
    for (var i = 0; i < steps; i++) {
        // Smaller steps at first, where things are that touch the surface.
        let t = (f32(i) + 0.5 + 0.5 * turn) / f32(steps);
        let here = most * t * t;
        let at = from_here + way * here;
        if at.z <= 0.0 || at.z >= 1.0 {
            break;
        }
        let is_behind = image_depth(at) > at.z;
        if is_behind && !was_behind {
            var near = clear;
            var far = here;
            for (var k = 0; k < MIRROR_HALVINGS; k++) {
                let middle = 0.5 * (near + far);
                let between = from_here + way * middle;
                let hides = image_depth(between) > between.z;
                near = select(middle, near, hides);
                far = select(far, middle, hides);
            }
            let found = from_here + way * far;
            let distance = view_distance(frame, found.z);
            // The ray may also pass far behind something.
            let step = abs(distance - view_distance(frame, (from_here + way * near).z));
            let behind = distance - view_distance(frame, image_depth(found));
            if behind < 0.02 * distance + 2.0 * step {
                let uv = found.xy * vec2<f32>(0.5, -0.5) + 0.5;
                let pixel = vec2<i32>(uv * frame.viewport.xy);
                let edge = min(uv, 1.0 - uv) / MIRROR_EDGE;
                let known = saturate(min(edge.x, edge.y));
                let light = textureLoad(glass_behind, pixel, 0).rgb;
                return vec4<f32>(select(indoors, light, meets_front(pixel, direction)), known);
            }
        }
        was_behind = is_behind;
        clear = here;
    }
    return nothing;
}
