//! Finds the two colours whose mixtures are closest to the pixels of a block, or of a part of it.

use glam::Vec4;

use super::Block;

/// Blocks whose squared errors add up to less than this need no better way to store them. That
/// is about 48 decibels.
pub const GOOD: f32 = 64.0;
/// Ways to divide a block that are tried.
const TRIES: usize = 4;

pub struct Fit {
    pub ends: [[u8; 4]; 2],
    /// For each pixel, an index into the levels.
    pub chosen: [u8; 16],
    /// The sum of all squared differences.
    pub error: f32,
}

/// Mixes like graphics devices do. `share` goes from 0 to 64.
pub fn mix(a: u8, b: u8, share: u8) -> u8 {
    let (a, b, share) = (u32::from(a), u32::from(b), u32::from(share));
    ((a * (64 - share) + b * share + 32) >> 6) as u8
}

pub fn vectors(block: &Block) -> [Vec4; 16] {
    block.map(|p| Vec4::from_array(p.map(f32::from)))
}

/// `levels` are the shares of the second colour that the format has, growing. `snap` finds the
/// nearest pair of colours that it can store.
pub fn fit<const N: usize>(
    pixels: &[Vec4],
    levels: &[u8; N],
    snap: impl Fn([Vec4; 2]) -> [[u8; 4]; 2],
) -> Fit {
    let mean = mean(pixels);
    let axis = main_axis(pixels, mean);
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for p in pixels {
        let along = (*p - mean).dot(axis);
        (low, high) = (low.min(along), high.max(along));
    }
    let mut ends = [mean + axis * low, mean + axis * high];

    let mut best = Fit { ends: [[0; 4]; 2], chosen: [0; 16], error: f32::INFINITY };
    for _ in 0..3 {
        let stored = snap(ends);
        let (chosen, error) = choose(pixels, stored, levels);
        if error >= best.error {
            break;
        }
        best = Fit { ends: stored, chosen, error };
        let Some(better) = solve(pixels, &chosen, levels) else { break };
        ends = better;
    }
    best
}

/// Two pairs of colours for the two parts of a block.
pub struct Parts {
    /// An index into the masks.
    pub index: usize,
    pub ends: [[[u8; 4]; 2]; 2],
    pub chosen: [u8; 16],
    pub error: f32,
}

/// Divides the block in the ways of `masks` that come closest to its two groups of colours, and
/// keeps the best. A bit of a mask is set for each pixel of the second part.
pub fn fit_parts<const N: usize>(
    pixels: &[Vec4; 16],
    masks: &[u16],
    levels: &[u8; N],
    snap: impl Fn([Vec4; 2]) -> [[u8; 4]; 2],
) -> Parts {
    let wanted = groups(pixels);
    let mut nearest = [(u32::MAX, 0); TRIES];
    for (i, mask) in masks.iter().enumerate() {
        let wrong = (mask ^ wanted).count_ones();
        // It does not matter which part is the first one.
        let wrong = wrong.min(16 - wrong);
        if wrong < nearest[TRIES - 1].0 {
            let at = nearest.partition_point(|n| n.0 <= wrong);
            nearest[at..].rotate_right(1);
            nearest[at] = (wrong, i);
        }
    }
    let mut best =
        Parts { index: 0, ends: [[[0; 4]; 2]; 2], chosen: [0; 16], error: f32::INFINITY };
    for (_, index) in nearest.into_iter().filter(|n| n.0 != u32::MAX) {
        let mut now = Parts { index, ends: [[[0; 4]; 2]; 2], chosen: [0; 16], error: 0.0 };
        for part in 0..2 {
            let mut own = [Vec4::ZERO; 16];
            let mut places = [0; 16];
            let mut count = 0;
            for i in (0..16).filter(|i| masks[index] >> i & 1 == part as u16) {
                (own[count], places[count]) = (pixels[i], i);
                count += 1;
            }
            let fit = fit(&own[..count], levels, &snap);
            now.ends[part] = fit.ends;
            now.error += fit.error;
            places[..count].iter().zip(fit.chosen).for_each(|(&i, c)| now.chosen[i] = c);
        }
        if now.error < best.error {
            best = now;
        }
    }
    best
}

/// Takes one channel out of the pixels: the others, and that one alone.
pub fn separate(pixels: &[Vec4; 16], channel: usize) -> [[Vec4; 16]; 2] {
    let others = pixels.map(|mut p| {
        p[channel] = 0.0;
        p
    });
    [others, pixels.map(|p| Vec4::X * p[channel])]
}

fn mean(pixels: &[Vec4]) -> Vec4 {
    pixels.iter().sum::<Vec4>() / pixels.len().max(1) as f32
}

/// Divides pixels into two groups of similar colours. A bit is set for each of the second group.
fn groups(pixels: &[Vec4; 16]) -> u16 {
    let middle = mean(pixels);
    let axis = main_axis(pixels, middle);
    let mask_of = |is_second: &dyn Fn(&Vec4) -> bool| {
        pixels.iter().enumerate().fold(0, |mask, (i, p)| mask | u16::from(is_second(p)) << i)
    };
    let mut mask = mask_of(&|p| (*p - middle).dot(axis) > 0.0);
    for _ in 0..3 {
        let mut sums = [(Vec4::ZERO, 0.0); 2];
        for (i, p) in pixels.iter().enumerate() {
            let sum = &mut sums[usize::from(mask >> i & 1)];
            *sum = (sum.0 + *p, sum.1 + 1.0);
        }
        let [a, b] = sums.map(|(sum, count)| sum / f32::max(count, 1.0));
        let next = mask_of(&|p| p.distance_squared(b) < p.distance_squared(a));
        if next == mask || next == 0 || next == u16::MAX {
            break;
        }
        mask = next;
    }
    mask
}

/// The direction in which the colours differ most.
fn main_axis(pixels: &[Vec4], mean: Vec4) -> Vec4 {
    let mut spread = [Vec4::ZERO; 4];
    for p in pixels {
        let d = *p - mean;
        for (row, share) in spread.iter_mut().zip(d.to_array()) {
            *row += d * share;
        }
    }
    // Starts with the row that is longest, which cannot be at a right angle to the result.
    let longest = |a: &Vec4, b: &Vec4| a.length_squared().total_cmp(&b.length_squared());
    let mut axis = spread.iter().copied().max_by(longest).unwrap_or(Vec4::ZERO);
    for _ in 0..6 {
        let next = Vec4::from_array(spread.map(|row| row.dot(axis)));
        axis = next.normalize_or_zero();
    }
    axis
}

fn choose<const N: usize>(
    pixels: &[Vec4],
    [a, b]: [[u8; 4]; 2],
    levels: &[u8; N],
) -> ([u8; 16], f32) {
    let palette = levels
        .map(|share| Vec4::from_array(std::array::from_fn(|c| f32::from(mix(a[c], b[c], share)))));
    let mut sum = 0.0;
    let mut chosen = [0; 16];
    for (p, chosen) in pixels.iter().zip(&mut chosen) {
        let mut least = f32::INFINITY;
        for (i, color) in palette.iter().enumerate() {
            let error = p.distance_squared(*color);
            if error < least {
                (*chosen, least) = (i as u8, error);
            }
        }
        sum += least;
    }
    (chosen, sum)
}

/// The best two colours for given shares, by least squares.
fn solve<const N: usize>(
    pixels: &[Vec4],
    chosen: &[u8; 16],
    levels: &[u8; N],
) -> Option<[Vec4; 2]> {
    let (mut aa, mut ab, mut bb) = (0.0, 0.0, 0.0);
    let (mut of_a, mut of_b) = (Vec4::ZERO, Vec4::ZERO);
    for (p, &i) in pixels.iter().zip(chosen) {
        let b = f32::from(levels[usize::from(i)]) / 64.0;
        let a = 1.0 - b;
        (aa, ab, bb) = (aa + a * a, ab + a * b, bb + b * b);
        (of_a, of_b) = (of_a + *p * a, of_b + *p * b);
    }
    let det = aa * bb - ab * ab;
    (det > 1e-4).then(|| [(of_a * bb - of_b * ab) / det, (of_b * aa - of_a * ab) / det])
}
