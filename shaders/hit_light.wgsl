// The light of surfaces that rays hit. Includes need `trace_scene` and `sun_reaches`, which
// tells whether the sun shines on a hit.

@group(0) @binding(1) var<storage, read> lights: array<PointLight>;

// Lamps whose light on a hit is weaker than this, as the camera is exposed, get fewer rays.
const WEAK_LAMP = 0.5;

// Room that keeps a ray from hitting the surface it starts at.
fn clearance(depth: f32) -> f32 {
    return 0.001 + 0.0015 * depth;
}

fn is_lit(from_point: vec3<f32>, to_point: vec3<f32>) -> bool {
    let offset = to_point - from_point;
    let distance = length(offset);
    return trace_scene(from_point, offset / distance, distance * 0.998 - 0.002, true).distance < 0.0;
}

// Light that a surface sends back: its own, and that of the sun and lamps. `lamp` is a random
// number from 0 to below 1.
fn light_at(hit: Hit, position: vec3<f32>, lamp: f32) -> vec3<f32> {
    let surface = ray_instances[hit.instance];
    var arriving = vec3<f32>(0.0);
    let start = position + hit.normal * (clearance(hit.distance) + surface.error);
    let sun = dot(hit.normal, frame.sun_direction.xyz);
    if sun > 0.0 && any(frame.sun_color.rgb > vec3<f32>(0.0))
        && sun_reaches(start, hit)
    {
        arriving += frame.sun_color.rgb * sun;
    }
    // One lamp at random stands for all of them.
    let count = frame.counts.x;
    if count > 0u {
        let light = lights[min(u32(lamp * f32(count)), count - 1u)];
        let offset = light.position_range.xyz - position;
        let squared = max(dot(offset, offset), 1.0e-4);
        let ratio = squared / (light.position_range.w * light.position_range.w);
        let window = saturate(1.0 - ratio * ratio);
        let facing = dot(hit.normal, offset) * inverseSqrt(squared);
        if window > 0.0 && facing > 0.0 {
            // Of lamps that add little, only some get a ray, and count for the others as well.
            let light_there = light.color.rgb * (window * window / squared * facing * f32(count));
            let brightest = max(light_there.r, max(light_there.g, light_there.b));
            let share = min(brightest * frame.sun_color.w / WEAK_LAMP, 1.0);
            if fract(lamp * f32(count)) < share && is_lit(start, light.position_range.xyz) {
                arriving += light_there / share;
            }
        }
    }
    return surface.emissive + surface.base_color * arriving / PI;
}
