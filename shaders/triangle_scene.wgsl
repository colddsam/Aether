// Rays through the triangles of every mesh, for passes that bind the ray scene. Includes
// gbuffer.wgsl and random.wgsl before this.
//!include ray_scene.wgsl
//!include hit_light.wgsl

fn trace_instance(i: u32, origin: vec3<f32>, direction: vec3<f32>, limit: f32, any_hit: bool, base: u32) -> MeshHit {
    return trace_mesh(ray_instances[i].root, origin, direction, limit, any_hit, base);
}

fn sun_reaches(start: vec3<f32>, hit: Hit) -> bool {
    return trace_scene(start, frame.sun_direction.xyz, 1.0e5, true).distance < 0.0;
}
