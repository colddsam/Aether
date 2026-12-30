// Random numbers and directions.

var<private> random_state: u32;

fn seed_random(pixel: vec2<u32>, frame_index: u32, purpose: u32) {
    random_state = pixel.x + pixel.y * 4099u + (frame_index % 4096u) * 15485863u + purpose * 32452843u;
    _ = random();
}

// Uniform from 0 to just below 1 (PCG).
fn random() -> f32 {
    random_state = random_state * 747796405u + 2891336453u;
    var word = ((random_state >> ((random_state >> 28u) + 4u)) ^ random_state) * 277803737u;
    word = (word >> 22u) ^ word;
    return f32(word >> 8u) / 16777216.0;
}

// Four numbers like those of `random`, but those of following frames fill the range evenly, so
// averages over frames settle sooner. Each pixel starts somewhere else. (Roberts 2018, a sequence
// for any number of dimensions: powers of 1 / 1.1673, here as fractions of 2^32.)
fn spread(frame_index: u32) -> vec4<f32> {
    let start = vec4<u32>(vec4<f32>(random(), random(), random(), random()) * 16777216.0) << vec4<u32>(8u);
    let place = start + frame_index * vec4<u32>(3679390609u, 3152041523u, 2700274806u, 2313257605u);
    return vec4<f32>(place >> vec4<u32>(8u)) / 16777216.0;
}

// Two unit vectors at right angles to a third.
fn basis_around(n: vec3<f32>) -> mat3x3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    return mat3x3<f32>(
        vec3<f32>(1.0 + s * n.x * n.x * a, s * b, -s * n.x),
        vec3<f32>(b, s + n.y * n.y * a, -n.y),
        n,
    );
}

// A direction around `n`, as likely as light from there counts for a diffuse surface.
fn cosine_direction(n: vec3<f32>) -> vec3<f32> {
    return cosine_direction_of(n, vec2<f32>(random(), random()));
}

// The same for two given numbers from 0 to 1.
fn cosine_direction_of(n: vec3<f32>, at: vec2<f32>) -> vec3<f32> {
    let r = sqrt(at.x);
    let angle = at.y * 6.28318530718;
    let up = sqrt(max(1.0 - r * r, 0.0));
    return basis_around(n) * vec3<f32>(r * cos(angle), r * sin(angle), up);
}
