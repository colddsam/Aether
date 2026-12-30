//! Smaller versions of images.

/// Tables between sRGB bytes and linear light, which is where colours must be averaged.
pub struct SrgbCurve {
    to_linear: [f32; 256],
    to_srgb: Vec<u8>,
}

impl SrgbCurve {
    const STEPS: f32 = 4095.0;

    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            to_linear: std::array::from_fn(|i| {
                let c = i as f32 / 255.0;
                if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            }),
            to_srgb: (0..=Self::STEPS as usize)
                .map(|i| {
                    let l = i as f32 / Self::STEPS;
                    let c =
                        if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
                    (c * 255.0).round() as u8
                })
                .collect(),
        }
    }
}

/// Averages blocks of 2 x 2 pixels of 8-bit RGBA. With a curve, colours are averaged as light.
pub fn halve(pixels: &[u8], w: usize, h: usize, curve: Option<&SrgbCurve>) -> Vec<u8> {
    let (new_w, new_h) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = Vec::with_capacity(new_w * new_h * 4);
    for y in 0..new_h {
        let rows = [(y * 2).min(h - 1) * w, (y * 2 + 1).min(h - 1) * w];
        for x in 0..new_w {
            let columns = [(x * 2).min(w - 1), (x * 2 + 1).min(w - 1)];
            for channel in 0..4 {
                let bytes = rows
                    .iter()
                    .flat_map(|row| columns.iter().map(move |column| (row + column) * 4 + channel))
                    .map(|i| pixels[i]);
                out.push(match curve {
                    Some(curve) if channel < 3 => {
                        let sum: f32 = bytes.map(|b| curve.to_linear[usize::from(b)]).sum();
                        curve.to_srgb[(sum * 0.25 * SrgbCurve::STEPS).round() as usize]
                    }
                    _ => ((bytes.map(u32::from).sum::<u32>() + 2) / 4) as u8,
                });
            }
        }
    }
    out
}

/// Makes an image of 8-bit RGBA a little larger, with smooth curves through its pixels
/// (Catmull-Rom). It counts as repeating, like all images of materials.
pub fn widen(size: [u32; 2], pixels: &[u8], to: [u32; 2], is_srgb: bool) -> Vec<u8> {
    if size == to {
        return pixels.to_vec();
    }
    let curve = is_srgb.then(SrgbCurve::new);
    let [w, h] = size.map(|s| s as usize);
    let light = |pixel: &[u8; 4]| {
        std::array::from_fn(|c| match &curve {
            Some(curve) if c < 3 => curve.to_linear[usize::from(pixel[c])],
            _ => f32::from(pixel[c]) / 255.0,
        })
    };
    let pixels: Vec<[f32; 4]> = pixels.as_chunks::<4>().0.iter().map(light).collect();
    let columns = taps(size[0], to[0]);
    let mut wide = Vec::with_capacity(columns.len() * h);
    for row in pixels.chunks_exact(w) {
        wide.extend(columns.iter().map(|taps| mixed(taps, |x| row[x])));
    }
    let mut out = Vec::with_capacity(columns.len() * to[1] as usize * 4);
    for taps in taps(size[1], to[1]) {
        for x in 0..columns.len() {
            let pixel = mixed(&taps, |y| wide[y * columns.len() + x]).map(|v| v.clamp(0.0, 1.0));
            out.extend(std::array::from_fn::<_, 4, _>(|c| match &curve {
                Some(curve) if c < 3 => {
                    curve.to_srgb[(pixel[c] * SrgbCurve::STEPS).round() as usize]
                }
                _ => (pixel[c] * 255.0).round() as u8,
            }));
        }
    }
    out
}

/// The four pixels that each new one is made of, and their shares.
fn taps(from: u32, to: u32) -> Vec<[(usize, f32); 4]> {
    let of = |i: u32| {
        let at = (i as f32 + 0.5) * from as f32 / to as f32 - 0.5;
        let t = at - at.floor();
        let shares = [
            ((2.0 - t) * t - 1.0) * t * 0.5,
            ((3.0 * t - 5.0) * t * t + 2.0) * 0.5,
            ((4.0 - 3.0 * t) * t + 1.0) * t * 0.5,
            (t - 1.0) * t * t * 0.5,
        ];
        let first = at.floor() as i64 - 1;
        std::array::from_fn(|k| {
            ((first + k as i64).rem_euclid(i64::from(from)) as usize, shares[k])
        })
    };
    (0..to).map(of).collect()
}

fn mixed(taps: &[(usize, f32); 4], pixel: impl Fn(usize) -> [f32; 4]) -> [f32; 4] {
    let mut sum = [0.0; 4];
    for &(at, share) in taps {
        sum.iter_mut().zip(pixel(at)).for_each(|(s, v)| *s += v * share);
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_levels_average_in_linear_light() {
        // One white pixel in two is half the light, which sRGB stores as 188.
        let pixels = [[255u8; 4], [0, 0, 0, 255]].concat().repeat(2);
        assert_eq!(halve(&pixels, 2, 2, Some(&SrgbCurve::new())), [188, 188, 188, 255]);
        assert_eq!(halve(&pixels, 2, 2, None), [128, 128, 128, 255]);
        assert_eq!(halve(&[9, 9, 9, 9, 9, 9, 9, 9], 2, 1, None), [9; 4]);
    }

    #[test]
    fn wider_images_show_the_same_picture() {
        // Waves that repeat, as in tiles.
        let wave = |[w, h]: [u32; 2]| -> Vec<u8> {
            let turn = std::f32::consts::TAU;
            let of = |x: u32, y: u32| {
                let (x, y) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
                let value = 128.0 + 100.0 * (turn * (x * 2.0 + y)).sin();
                [value as u8, 255 - value as u8, 90, 255]
            };
            (0..h).flat_map(|y| (0..w).flat_map(move |x| of(x, y))).collect()
        };
        for is_srgb in [false, true] {
            let made = widen([61, 50], &wave([61, 50]), [64, 52], is_srgb);
            let off = made.iter().zip(wave([64, 52])).map(|(a, b)| a.abs_diff(b)).max();
            assert!(off <= Some(3), "{off:?}");
        }
    }
}
