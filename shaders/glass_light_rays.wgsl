// The light that a ray through the scene finds. Includes need the ray scene and hit_light.wgsl.
fn light_from(origin: vec3<f32>, depth: f32, direction: vec3<f32>, chance: f32) -> vec3<f32> {
    let hit = trace_scene(origin, direction, 1.0e5, false);
    if hit.distance < 0.0 {
        return sky_color(frame, direction, 0.0) * frame.sun_direction.w;
    }
    return light_at(hit, origin + direction * hit.distance, chance);
}
