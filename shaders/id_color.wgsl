// A distinct colour for any number, and never one that looks grey.
fn id_color(id: u32) -> vec3<f32> {
    var h = id * 2654435769u;
    h = (h ^ (h >> 15u)) * 2246822519u;
    h = h ^ (h >> 13u);
    let c = vec3<f32>(vec3<u32>(h, h >> 8u, h >> 16u) & vec3<u32>(255u)) / 255.0;
    // One channel is always bright and another one dim.
    let bright = (h >> 25u) % 3u;
    let dim = (bright + 1u + ((h >> 24u) & 1u)) % 3u;
    let channel = vec3<u32>(0u, 1u, 2u);
    let color = select(0.25 + 0.75 * c, 0.25 + 0.2 * c, channel == vec3<u32>(dim));
    return select(color, 0.8 + 0.2 * c, channel == vec3<u32>(bright));
}
