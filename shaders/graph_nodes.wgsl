// Helpers and bindings for the code that crates/aether_asset/src/material_graph/compile.rs
// generates. The generated function `material` is appended at run time.

@group(1) @binding(0) var<uniform> parameters: array<vec4<f32>, 256>;
@group(1) @binding(1) var image_sampler: sampler;
@group(1) @binding(2) var texture_0: texture_2d<f32>;
@group(1) @binding(3) var texture_1: texture_2d<f32>;
@group(1) @binding(4) var texture_2: texture_2d<f32>;
@group(1) @binding(5) var texture_3: texture_2d<f32>;
@group(1) @binding(6) var texture_4: texture_2d<f32>;
@group(1) @binding(7) var texture_5: texture_2d<f32>;
@group(1) @binding(8) var texture_6: texture_2d<f32>;
@group(1) @binding(9) var texture_7: texture_2d<f32>;

// Images start at the top left, UVs at the bottom left.
fn sample_image(image: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    return textureSample(image, image_sampler, vec2<f32>(uv.x, 1.0 - uv.y));
}

// The same with a known change of `uv` from one pixel to the next.
fn sample_image_across(
    image: texture_2d<f32>,
    uv: vec2<f32>,
    dx: vec2<f32>,
    dy: vec2<f32>,
) -> vec4<f32> {
    let place = vec2<f32>(uv.x, 1.0 - uv.y);
    let flip = vec2<f32>(1.0, -1.0);
    return textureSampleGrad(image, image_sampler, place, dx * flip, dy * flip);
}

// The surface one pixel to the right.
fn beside_x(in: MaterialInput) -> MaterialInput {
    var out = in;
    out.uv += in.uv_dx;
    out.uv_2 += in.uv_2_dx;
    out.color += in.color_dx;
    out.object += in.object_dx;
    out.world += in.world_dx;
    out.normal = normalize(in.normal + in.normal_dx);
    out.view = towards_viewer(frame, out.world);
    return out;
}

// The surface one pixel further down.
fn beside_y(in: MaterialInput) -> MaterialInput {
    var out = in;
    out.uv += in.uv_dy;
    out.uv_2 += in.uv_2_dy;
    out.color += in.color_dy;
    out.object += in.object_dy;
    out.world += in.world_dy;
    out.normal = normalize(in.normal + in.normal_dy);
    out.view = towards_viewer(frame, out.world);
    return out;
}

fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn safe_divide(a: f32, b: f32) -> f32 {
    return select(a / b, 0.0, b == 0.0);
}

fn safe_modulo(a: f32, b: f32) -> f32 {
    return select(a - b * floor(a / b), 0.0, b == 0.0);
}

fn safe_power(a: f32, b: f32) -> f32 {
    return pow(max(abs(a), 1.0e-20), b);
}

fn mix_lerp(a: vec3<f32>, b: vec3<f32>, factor: f32) -> vec3<f32> {
    return mix(a, b, saturate(factor));
}

fn mix_multiply(a: vec3<f32>, b: vec3<f32>, factor: f32) -> vec3<f32> {
    return mix(a, a * b, saturate(factor));
}

fn mix_add(a: vec3<f32>, b: vec3<f32>, factor: f32) -> vec3<f32> {
    return a + b * saturate(factor);
}

fn mix_overlay(a: vec3<f32>, b: vec3<f32>, factor: f32) -> vec3<f32> {
    let dark = 2.0 * a * b;
    let light = 1.0 - 2.0 * (1.0 - a) * (1.0 - b);
    return mix(a, select(light, dark, a < vec3<f32>(0.5)), saturate(factor));
}

// Exact Fresnel reflectance of a dielectric for unpolarized light.
fn fresnel(ior: f32, normal: vec3<f32>, view: vec3<f32>) -> f32 {
    let c = abs(dot(normal, view));
    let g2 = ior * ior - 1.0 + c * c;
    if g2 <= 0.0 {
        return 1.0;
    }
    let g = sqrt(g2);
    let a = (g - c) / (g + c);
    let b = (c * (g + c) - 1.0) / (c * (g - c) + 1.0);
    return saturate(0.5 * a * a * (1.0 + b * b));
}

// Bump mapping without tangents (Mikkelsen 2010): the slope of the height across the screen
// tilts the normal.
fn bump(normal: vec3<f32>, slope: vec2<f32>, in: MaterialInput) -> vec3<f32> {
    let dx = in.world_dx;
    let dy = in.world_dy;
    let r1 = cross(dy, normal);
    let r2 = cross(normal, dx);
    let determinant = dot(dx, r1);
    let gradient = sign(determinant) * (slope.x * r1 + slope.y * r2);
    let tilted = abs(determinant) * normal - gradient;
    let size = dot(tilted, tilted);
    return select(normal, tilted * inverseSqrt(size), size > 1.0e-30);
}

// Tangent frame from the screen-space derivatives of position and UV.
fn normal_map(color: vec3<f32>, strength: f32, in: MaterialInput) -> vec3<f32> {
    let dx = in.world_dx;
    let dy = in.world_dy;
    let uv_x = in.uv_dx;
    let uv_y = in.uv_dy;
    let across_x = cross(in.normal, dx);
    let across_y = cross(dy, in.normal);
    let tangent = across_y * uv_x.x + across_x * uv_y.x;
    let bitangent = across_y * uv_x.y + across_x * uv_y.y;
    let size = max(dot(tangent, tangent), dot(bitangent, bitangent));
    let mapped = (color * 2.0 - 1.0) * vec3<f32>(strength, strength, 1.0);
    // Surfaces without UVs keep their normal.
    let scale = select(0.0, inverseSqrt(size), size > 1.0e-30);
    let tilted = (tangent * mapped.x + bitangent * mapped.y) * scale + in.normal * mapped.z;
    let length_squared = dot(tilted, tilted);
    return select(in.normal, tilted * inverseSqrt(length_squared), length_squared > 1.0e-12);
}

// Colours from `parameters[first..first + count]`, whose fourth component is the position.
fn ramp(factor: f32, first: u32, count: u32, shape: u32) -> vec3<f32> {
    let x = saturate(factor);
    var color = parameters[first].rgb;
    for (var i = 1u; i < count; i++) {
        let low = parameters[first + i - 1u];
        let high = parameters[first + i];
        if x < low.w {
            break;
        }
        var t = saturate((x - low.w) / max(high.w - low.w, 1.0e-6));
        if shape == 1u {
            t = t * t * (3.0 - 2.0 * t);
        } else if shape == 2u {
            t = step(1.0, t);
        }
        color = mix(low.rgb, high.rgb, t);
    }
    return color;
}

// Integer hash (Jarzynski and Olano 2020, pcg3d): equal on every device.
fn hash(cell: vec3<i32>) -> vec3<u32> {
    var v = bitcast<vec3<u32>>(cell) * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

fn unit(hashed: vec3<u32>) -> vec3<f32> {
    return vec3<f32>(hashed >> vec3<u32>(8u)) / 16777215.0;
}

fn gradient(cell: vec3<i32>, offset: vec3<f32>) -> f32 {
    return dot(normalize(unit(hash(cell)) * 2.0 - 0.9999), offset);
}

fn perlin(p: vec3<f32>) -> f32 {
    let base = floor(p);
    let cell = vec3<i32>(base);
    let f = p - base;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var corners: array<f32, 8>;
    for (var i = 0; i < 8; i++) {
        let corner = vec3<i32>(i & 1, (i >> 1u) & 1, i >> 2u);
        corners[i] = gradient(cell + corner, f - vec3<f32>(corner));
    }
    let x = vec4<f32>(
        mix(corners[0], corners[1], u.x),
        mix(corners[2], corners[3], u.x),
        mix(corners[4], corners[5], u.x),
        mix(corners[6], corners[7], u.x),
    );
    return mix(mix(x.x, x.y, u.y), mix(x.z, x.w, u.y), u.z) * 1.15;
}

fn simplex(p: vec3<f32>) -> f32 {
    let base = floor(p + dot(p, vec3<f32>(1.0 / 3.0)));
    let x0 = p - base + dot(base, vec3<f32>(1.0 / 6.0));
    // The two corners between the first and the last, from the order of the components.
    let g = step(x0.yzx, x0.xyz);
    let l = 1.0 - g;
    let i1 = min(g, l.zxy);
    let i2 = max(g, l.zxy);
    let cell = vec3<i32>(base);
    var offsets = array<vec3<f32>, 4>(vec3<f32>(0.0), i1, i2, vec3<f32>(1.0));
    var sum = 0.0;
    for (var i = 0; i < 4; i++) {
        let d = x0 - offsets[i] + f32(i) / 6.0;
        let t = max(0.5 - dot(d, d), 0.0);
        sum += t * t * t * t * gradient(cell + vec3<i32>(offsets[i]), d);
    }
    return sum * 105.0;
}

const MAX_OCTAVES = 10;

fn fractal_perlin(p: vec3<f32>, octaves: f32, roughness: f32, lacunarity: f32) -> f32 {
    var sum = 0.0;
    var total = 0.0;
    var amplitude = 1.0;
    var q = p;
    for (var i = 0; i < MAX_OCTAVES; i++) {
        // A fraction fades the last octave in.
        let weight = saturate(octaves - f32(i)) * amplitude;
        if weight <= 0.0 {
            break;
        }
        sum += perlin(q) * weight;
        total += weight;
        amplitude *= saturate(roughness);
        q = q * lacunarity + 17.13;
    }
    return saturate(0.5 + 0.5 * sum / max(total, 1.0e-6));
}

fn fractal_simplex(p: vec3<f32>, octaves: f32, roughness: f32, lacunarity: f32) -> f32 {
    var sum = 0.0;
    var total = 0.0;
    var amplitude = 1.0;
    var q = p;
    for (var i = 0; i < MAX_OCTAVES; i++) {
        let weight = saturate(octaves - f32(i)) * amplitude;
        if weight <= 0.0 {
            break;
        }
        sum += simplex(q) * weight;
        total += weight;
        amplitude *= saturate(roughness);
        q = q * lacunarity + 17.13;
    }
    return saturate(0.5 + 0.5 * sum / max(total, 1.0e-6));
}

// xyz: random colour of the nearest cell, w: distance to its point.
fn voronoi(p: vec3<f32>, randomness: f32) -> vec4<f32> {
    let base = floor(p);
    let cell = vec3<i32>(base);
    let f = p - base;
    var nearest = 1.0e9;
    var color = vec3<f32>(0.0);
    for (var i = 0; i < 27; i++) {
        let step_to = vec3<i32>(i % 3, (i / 3) % 3, i / 9) - 1;
        let hashed = hash(cell + step_to);
        let point = vec3<f32>(step_to) + mix(vec3<f32>(0.5), unit(hashed), saturate(randomness));
        let d = distance(point, f);
        if d < nearest {
            nearest = d;
            color = unit(hash(vec3<i32>(hashed)));
        }
    }
    return vec4<f32>(color, nearest);
}
