//!include common.wgsl
// Exposure, tone mapping, sRGB encoding and the selection outline.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var hdr: texture_2d<f32>;
@group(1) @binding(1) var mask: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.0);
}

// ACES filmic curve: Stephen Hill's fit of the reference and sRGB output transforms.
fn tone_map(input: vec3<f32>) -> vec3<f32> {
    let to_aces = mat3x3<f32>(
        0.59719, 0.07600, 0.02840,
        0.35458, 0.90834, 0.13383,
        0.04823, 0.01566, 0.83777,
    );
    let from_aces = mat3x3<f32>(
        1.60475, -0.10208, -0.00327,
        -0.53108, 1.10813, -0.07276,
        -0.07367, -0.00605, 1.07602,
    );
    // The curve maps middle grey to about 60%; this keeps it where it was.
    let c = to_aces * (input / 0.6);
    let a = c * (c + 0.0245786) - 0.000090537;
    let b = c * (0.983729 * c + 0.4329510) + 0.238081;
    return saturate(from_aces * (a / b));
}

fn encode_srgb(linear: vec3<f32>) -> vec3<f32> {
    let c = saturate(linear);
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

@fragment
fn fragment(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let limit = vec2<i32>(textureDimensions(mask)) - 1;
    var color = encode_srgb(tone_map(textureLoad(hdr, pixel, 0).rgb * frame.sun_color.w));

    // Outline: pixels outside the silhouette with a selected pixel within 2 pixels.
    if textureLoad(mask, pixel, 0).r < 0.5 {
        var hits = 0.0;
        for (var y = -2; y <= 2; y++) {
            for (var x = -2; x <= 2; x++) {
                let at = clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), limit);
                hits += textureLoad(mask, at, 0).r;
            }
        }
        color = mix(color, vec3<f32>(1.0, 0.56, 0.16), saturate(hits / 5.0));
    }

    // Ordered noise of one 8-bit step hides banding in the sky gradient.
    let noise = fract(52.9829189 * fract(dot(in.position.xy, vec2<f32>(0.06711056, 0.00583715))));
    return vec4<f32>(color + (noise - 0.5) / 255.0, 1.0);
}
