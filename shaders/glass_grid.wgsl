// The light that reaches surfaces that light passes through from all around, in a grid of cells
// that follows the view. Three textures hold one colour each: in xyz how much more comes from
// where the axes point to, and in w the average. Includes need common.wgsl.

const GLASS_NEAREST = 0.3;
const GLASS_FARTHEST = 200.0;

// Cells get deeper with the distance.
fn glass_cell_depth(slice: f32, slices: f32) -> f32 {
    return GLASS_NEAREST * pow(GLASS_FARTHEST / GLASS_NEAREST, slice / slices);
}

fn glass_depth_slice(depth: f32) -> f32 {
    let clamped = clamp(depth, GLASS_NEAREST, GLASS_FARTHEST);
    return log(clamped / GLASS_NEAREST) / log(GLASS_FARTHEST / GLASS_NEAREST);
}
