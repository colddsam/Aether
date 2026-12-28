//!include gbuffer.wgsl
//!include random.wgsl
//!include ray_scene.wgsl
// ReSTIR GI (Ouyang et al. 2021): every pixel traces one ray, and pixels share what they
// found with later frames and with their neighbours. Each pixel keeps one sample in a
// "reservoir", chosen in proportion to how much light it brings.

@group(0) @binding(1) var<storage, read> lights: array<PointLight>;

struct Reservoir {
    // Where the light comes from. Sky is far away.
    sample_position: vec3<f32>,
    // Its share of the total, such that `radiance * brdf * weight` is an estimate.
    weight: f32,
    radiance: vec3<f32>,
    // How many samples it stands for.
    count: f32,
    // The surface it was found from.
    origin: vec3<f32>,
    sample_normal: u32,
    origin_normal: u32,
    // View depth of the origin; 0 for pixels without a surface.
    depth: f32,
    padding: vec2<f32>,
}

@group(2) @binding(0) var<storage, read> source: array<Reservoir>;
@group(2) @binding(1) var<storage, read_write> target_reservoirs: array<Reservoir>;
@group(2) @binding(2) var out_diffuse: texture_storage_2d<rgba16float, write>;
@group(2) @binding(3) var out_glossy: texture_storage_2d<rgba16float, write>;

const SKY_DISTANCE = 1.0e4;
// Samples that history may stand for. More is smoother, but slower to follow changes.
const HISTORY = 20.0;
const NEIGHBORS = 3u;

fn pack_normal(n: vec3<f32>) -> u32 {
    return pack2x16snorm(encode_normal(n));
}

fn unpack_normal(p: u32) -> vec3<f32> {
    return decode_normal(unpack2x16snorm(p));
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn half_size() -> vec2<i32> {
    return vec2<i32>(textureDimensions(out_diffuse));
}

fn index_of(pixel: vec2<i32>) -> u32 {
    return u32(pixel.x + pixel.y * half_size().x);
}

// Light from a direction that is reflected to the camera, split into a diffuse part without
// the surface colour and a glossy part.
struct Split {
    diffuse: f32,
    glossy: vec3<f32>,
}

fn reflect_light(p: Point, f0: vec3<f32>, direction: vec3<f32>) -> Split {
    var out = Split(0.0, vec3<f32>(0.0));
    let n_dot_l = dot(p.normal, direction);
    if n_dot_l <= 0.0 {
        return out;
    }
    out.diffuse = n_dot_l / PI;
    let share = traced_gloss(p.roughness);
    if share > 0.0 {
        let h = normalize(direction + p.view);
        let n_dot_v = max(dot(p.normal, p.view), 1.0e-3);
        let n_dot_h = saturate(dot(p.normal, h));
        let a = p.roughness * p.roughness;
        let a2 = a * a;
        let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
        let distribution = a2 / (PI * d * d);
        let visibility = 0.5 / (n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2)
            + n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2));
        let fresnel = f0 + (1.0 - f0) * pow(1.0 - saturate(dot(h, p.view)), 5.0);
        out.glossy = fresnel * (distribution * visibility * n_dot_l * share);
    }
    return out;
}

// How much a sample matters for a pixel: the brightness it adds.
fn target_value(p: Point, r: Reflectance, sample_position: vec3<f32>, radiance: vec3<f32>) -> f32 {
    let split = reflect_light(p, r.f0, normalize(sample_position - p.world));
    // A little for black surfaces, so that no estimate divides by zero.
    let diffuse = max(r.diffuse, vec3<f32>(0.02)) * split.diffuse;
    return luminance(radiance * (diffuse + split.glossy));
}

// Room that keeps a ray from hitting the surface it starts at.
fn clearance(depth: f32) -> f32 {
    return 0.001 + 0.0015 * depth;
}

fn is_lit(from_point: vec3<f32>, to_point: vec3<f32>) -> bool {
    let offset = to_point - from_point;
    let distance = length(offset);
    return trace_scene(from_point, offset / distance, distance * 0.998 - 0.002, true).distance < 0.0;
}

// Light that a surface sends back: its own, and that of the sun and lamps.
fn light_at(hit: Hit, position: vec3<f32>) -> vec3<f32> {
    let surface = ray_instances[hit.instance];
    var arriving = vec3<f32>(0.0);
    let start = position + hit.normal * (clearance(hit.distance) + surface.error);
    let sun = dot(hit.normal, frame.sun_direction.xyz);
    if sun > 0.0 && any(frame.sun_color.rgb > vec3<f32>(0.0))
        && trace_scene(start, frame.sun_direction.xyz, 1.0e5, true).distance < 0.0
    {
        arriving += frame.sun_color.rgb * sun;
    }
    // One lamp at random stands for all of them.
    let count = frame.counts.x;
    if count > 0u {
        let light = lights[min(u32(random() * f32(count)), count - 1u)];
        let offset = light.position_range.xyz - position;
        let squared = max(dot(offset, offset), 1.0e-4);
        let ratio = squared / (light.position_range.w * light.position_range.w);
        let window = saturate(1.0 - ratio * ratio);
        let facing = dot(hit.normal, offset) * inverseSqrt(squared);
        if window > 0.0 && facing > 0.0 && is_lit(start, light.position_range.xyz) {
            arriving += light.color.rgb * (window * window / squared * facing * f32(count));
        }
    }
    return surface.emissive + surface.base_color * arriving / PI;
}

struct Chosen {
    position: vec3<f32>,
    normal: u32,
    radiance: vec3<f32>,
    value: f32,
    sum: f32,
}

// Traces one ray and combines the result with this surface's reservoir of the last frame.
@compute @workgroup_size(8, 8)
fn sample_and_reuse(@builtin(global_invocation_id) id: vec3<u32>) {
    let half_pixel = vec2<i32>(id.xy);
    if any(half_pixel >= half_size()) {
        return;
    }
    let pixel = full_pixel(half_pixel);
    let p = point_at(pixel);
    var out: Reservoir;
    if p.depth <= 0.0 {
        target_reservoirs[index_of(half_pixel)] = out;
        return;
    }
    seed_random(id.xy, frame.counts.z, 1u);
    let r = reflectance_at(pixel);

    // Half of the rays of glossy surfaces follow the reflection.
    let gloss = 0.5 * traced_gloss(p.roughness);
    let a = p.roughness * p.roughness;
    var direction: vec3<f32>;
    if random() < gloss {
        let angle = random() * 2.0 * PI;
        let u = random();
        let c = sqrt((1.0 - u) / (1.0 + (a * a - 1.0) * u));
        let s = sqrt(max(1.0 - c * c, 0.0));
        let h = basis_around(p.normal) * vec3<f32>(s * cos(angle), s * sin(angle), c);
        direction = reflect(-p.view, h);
    } else {
        direction = cosine_direction(p.normal);
    }
    let cosine = dot(p.normal, direction);
    var fresh = Chosen(p.world + direction, 0u, vec3<f32>(0.0), 0.0, 0.0);
    if cosine > 0.0 {
        let h = normalize(direction + p.view);
        let n_dot_h = saturate(dot(p.normal, h));
        let d = n_dot_h * n_dot_h * (a * a - 1.0) + 1.0;
        let glossy_density = a * a / (PI * d * d) * n_dot_h / max(4.0 * dot(h, p.view), 1.0e-4);
        let density = mix(cosine / PI, glossy_density, gloss);
        let start = p.world + p.normal * clearance(p.depth);
        let hit = trace_scene(start, direction, 1.0e5, false);
        if hit.distance >= 0.0 {
            fresh.position = start + direction * hit.distance;
            fresh.normal = pack_normal(hit.normal);
            fresh.radiance = light_at(hit, fresh.position);
        } else {
            fresh.position = start + direction * SKY_DISTANCE;
            fresh.normal = pack_normal(-direction);
            fresh.radiance = sky_color(frame, direction, 0.0) * frame.sun_direction.w;
        }
        fresh.value = target_value(p, r, fresh.position, fresh.radiance);
        fresh.sum = fresh.value / density;
    }
    var count = 1.0;

    // Where this surface was in the last frame.
    let uv = (vec2<f32>(pixel) + 0.5) / frame.viewport.xy - textureLoad(scene_motion, pixel, 0).xy;
    // A random shift keeps single samples from spreading along the motion.
    let shift = vec2<f32>(random(), random()) - 0.5;
    let from_pixel = vec2<i32>(floor(uv * frame.viewport.xy * 0.5 + shift));
    if frame.counts.z > 0u && all(from_pixel >= vec2<i32>(0)) && all(from_pixel < half_size()) {
        let old = source[index_of(from_pixel)];
        let depth_before = (frame.previous_view_proj * vec4<f32>(p.world, 1.0)).w;
        let same = old.depth > 0.0
            && abs(old.depth - depth_before) < 0.05 * depth_before
            && dot(unpack_normal(old.origin_normal), p.normal) > 0.9;
        if same && old.count > 0.0 {
            let old_count = min(old.count, HISTORY);
            let value = target_value(p, r, old.sample_position, old.radiance);
            let share = value * old.weight * old_count;
            fresh.sum += share;
            count += old_count;
            if random() * fresh.sum < share {
                fresh.position = old.sample_position;
                fresh.normal = old.sample_normal;
                fresh.radiance = old.radiance;
                fresh.value = value;
            }
        }
    }
    out.sample_position = fresh.position;
    out.sample_normal = fresh.normal;
    out.radiance = fresh.radiance;
    out.count = count;
    out.weight = select(0.0, fresh.sum / (count * fresh.value), fresh.value > 0.0);
    // Rare huge weights would show as bright spots.
    out.weight = min(out.weight, 60.0);
    out.origin = p.world;
    out.origin_normal = pack_normal(p.normal);
    out.depth = p.depth;
    target_reservoirs[index_of(half_pixel)] = out;
}

// Combines the reservoirs of neighbours that see similar light.
fn reuse_neighbors(id: vec2<u32>, radius: f32, purpose: u32) -> Reservoir {
    let half_pixel = vec2<i32>(id);
    let own = source[index_of(half_pixel)];
    if own.depth <= 0.0 {
        return own;
    }
    let pixel = full_pixel(half_pixel);
    let p = point_at(pixel);
    let r = reflectance_at(pixel);
    seed_random(id, frame.counts.z, purpose);

    var best = own;
    var value = target_value(p, r, own.sample_position, own.radiance);
    var sum = value * own.weight * own.count;
    var used: array<i32, NEIGHBORS>;
    let turn = random() * 2.0 * PI;
    for (var i = 0u; i < NEIGHBORS; i++) {
        used[i] = -1;
        let angle = turn + f32(i) * 2.39996;
        let distance = radius * sqrt((f32(i) + random()) / f32(NEIGHBORS)) + 1.0;
        let at = half_pixel + vec2<i32>(round(vec2<f32>(cos(angle), sin(angle)) * distance));
        if any(at < vec2<i32>(0)) || any(at >= half_size()) {
            continue;
        }
        let other = source[index_of(at)];
        // Only surfaces that continue this one: same direction, and in the same plane.
        if other.depth <= 0.0 || other.count <= 0.0
            || dot(unpack_normal(other.origin_normal), p.normal) < 0.9
            || abs(dot(other.origin - p.world, p.normal)) > 0.02 * p.depth
        {
            continue;
        }
        // The same sample covers another solid angle as seen from here.
        let to_other = other.origin - other.sample_position;
        let to_here = p.world - other.sample_position;
        let other_squared = dot(to_other, to_other);
        let here_squared = dot(to_here, to_here);
        let normal = unpack_normal(other.sample_normal);
        let other_cosine = dot(normal, to_other) * inverseSqrt(max(other_squared, 1.0e-12));
        let here_cosine = dot(normal, to_here) * inverseSqrt(max(here_squared, 1.0e-12));
        if other_cosine <= 1.0e-3 || here_cosine <= 0.0 {
            continue;
        }
        let jacobian = here_cosine / other_cosine * other_squared / max(here_squared, 1.0e-12);
        if !(jacobian > 0.1 && jacobian < 10.0) {
            continue;
        }
        used[i] = i32(index_of(at));
        let other_value = target_value(p, r, other.sample_position, other.radiance) * jacobian;
        let share = other_value * other.weight * other.count;
        sum += share;
        if random() * sum < share {
            best = other;
            value = other_value / jacobian;
        }
    }

    // Only pixels that could have found the chosen sample count, or the result is too dark.
    var out = own;
    let start = p.world + p.normal * clearance(p.depth);
    var count = 0.0;
    if value > 0.0 {
        // The sample's own surface must not hide it.
        let goal = best.sample_position + unpack_normal(best.sample_normal) * 0.005;
        if is_lit(start, goal) {
            count = own.count;
            for (var i = 0u; i < NEIGHBORS; i++) {
                if used[i] < 0 {
                    continue;
                }
                let other = source[used[i]];
                let normal = unpack_normal(other.origin_normal);
                let from_other = other.origin + normal * clearance(other.depth);
                if dot(normal, goal - other.origin) > 0.0 && is_lit(from_other, goal) {
                    count += other.count;
                }
            }
        }
    }
    out.sample_position = best.sample_position;
    out.sample_normal = best.sample_normal;
    out.radiance = best.radiance;
    out.weight = select(0.0, sum / max(count * value, 1.0e-20), count > 0.0);
    out.weight = min(out.weight, 60.0);
    out.count = max(count, 1.0);
    return out;
}

@compute @workgroup_size(8, 8)
fn reuse_far(@builtin(global_invocation_id) id: vec3<u32>) {
    if all(vec2<i32>(id.xy) < half_size()) {
        target_reservoirs[index_of(vec2<i32>(id.xy))] = reuse_neighbors(id.xy, 24.0, 2u);
    }
}

// The second time also writes the light that results.
@compute @workgroup_size(8, 8)
fn reuse_near(@builtin(global_invocation_id) id: vec3<u32>) {
    let half_pixel = vec2<i32>(id.xy);
    if any(half_pixel >= half_size()) {
        return;
    }
    let chosen = reuse_neighbors(id.xy, 8.0, 3u);
    target_reservoirs[index_of(half_pixel)] = chosen;
    var diffuse = vec3<f32>(0.0);
    var glossy = vec3<f32>(0.0);
    if chosen.depth > 0.0 {
        let pixel = full_pixel(half_pixel);
        let p = point_at(pixel);
        let direction = normalize(chosen.sample_position - p.world);
        let split = reflect_light(p, reflectance_at(pixel).f0, direction);
        diffuse = chosen.radiance * split.diffuse * chosen.weight;
        glossy = chosen.radiance * split.glossy * chosen.weight;
    }
    textureStore(out_diffuse, half_pixel, vec4<f32>(min(diffuse, vec3<f32>(1.0e3)), 1.0));
    textureStore(out_glossy, half_pixel, vec4<f32>(min(glossy, vec3<f32>(1.0e3)), 1.0));
}
