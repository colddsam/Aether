//! Images in the form that graphics devices read directly: blocks of 4 by 4 pixels in 16 bytes
//! each, a quarter of the memory of plain pixels. Exports make them; editors keep PNG and JPEG.

mod astc;
mod bc7;
mod fit;
pub(crate) mod ktx2;
mod mips;

pub use mips::{SrgbCurve, halve, widen};

/// How the blocks are encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockFormat {
    /// Computers have it.
    Bc7,
    /// ASTC with blocks of 4 by 4 pixels. Phones have it.
    Astc,
}

type Block = [[u8; 4]; 16];

impl BlockFormat {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bc7 => "BC7",
            Self::Astc => "ASTC",
        }
    }

    fn encode(self, pixels: &Block) -> u128 {
        match self {
            Self::Bc7 => bc7::encode(pixels),
            Self::Astc => astc::encode(pixels),
        }
    }

    /// `None` for ways to encode a block that Aether does not use.
    fn decode(self, block: u128) -> Option<Block> {
        match self {
            Self::Bc7 => bc7::decode(block),
            Self::Astc => astc::decode(block),
        }
    }
}

/// An image with all its smaller versions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Texture {
    pub format: BlockFormat,
    /// Whether it holds colours, whose smaller versions were averaged in linear light.
    pub is_srgb: bool,
    size: [u32; 2],
    /// From the full size down to a single pixel.
    levels: Vec<Vec<u8>>,
}

/// Width and height of a smaller version.
fn level_size(size: [u32; 2], level: usize) -> [u32; 2] {
    size.map(|s| s.checked_shr(level as u32).unwrap_or(0).max(1))
}

fn level_count([width, height]: [u32; 2]) -> usize {
    width.max(height).max(1).ilog2() as usize + 1
}

/// Bytes of a level. Blocks at the edges may stick out.
fn level_bytes(size: [u32; 2], level: usize) -> usize {
    let [w, h] = level_size(size, level).map(|s| s.div_ceil(4) as usize);
    w * h * 16
}

impl Texture {
    /// Devices ask for whole blocks.
    pub fn suits(size: [u32; 2]) -> bool {
        size.iter().all(|&s| s > 0 && s % 4 == 0)
    }

    /// The next larger size that suits devices. [`widen`] brings pixels to it.
    pub fn suitable(size: [u32; 2]) -> [u32; 2] {
        size.map(|s| s.max(1).next_multiple_of(4))
    }

    /// Whether blocks take less memory than plain pixels. Only images of a few pixels are better
    /// off without.
    pub fn saves_memory(size: [u32; 2]) -> bool {
        let plain = size.iter().map(|&s| u64::from(s)).product::<u64>() * 4;
        (level_bytes(size, 0) as u64) < plain
    }

    /// `pixels` are 8-bit RGBA, row by row from the top.
    pub fn compress(
        size: [u32; 2],
        mut pixels: Vec<u8>,
        is_srgb: bool,
        format: BlockFormat,
    ) -> Result<Self, String> {
        let expected = size.iter().map(|&s| s as usize).product::<usize>() * 4;
        if !Self::suits(size) || pixels.len() != expected {
            return Err("compressed images need sides that are multiples of 4".to_owned());
        }
        let curve = is_srgb.then(SrgbCurve::new);
        let mut levels = Vec::new();
        for level in 0..level_count(size) {
            if level > 0 {
                let [w, h] = level_size(size, level - 1).map(|s| s as usize);
                pixels = halve(&pixels, w, h, curve.as_ref());
            }
            levels.push(compress_level(level_size(size, level), &pixels, format));
        }
        Ok(Self { format, is_srgb, size, levels })
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn levels(&self) -> &[Vec<u8>] {
        &self.levels
    }

    /// The pixels of a level as 8-bit RGBA, for devices that do not know the format.
    pub fn decode(&self, level: usize) -> Result<Vec<u8>, String> {
        let data = self.levels.get(level).ok_or("the texture has no such level")?;
        let [w, h] = level_size(self.size, level).map(|s| s as usize);
        let mut out = vec![0; w * h * 4];
        for (i, block) in data.as_chunks::<16>().0.iter().enumerate() {
            let (left, top) = (i % w.div_ceil(4) * 4, i / w.div_ceil(4) * 4);
            let pixels = self.format.decode(u128::from_le_bytes(*block)).ok_or_else(|| {
                format!("the {} blocks are of a kind that Aether does not use", self.format.name())
            })?;
            for (p, pixel) in pixels.iter().enumerate() {
                let (x, y) = (left + p % 4, top + p / 4);
                if x < w && y < h {
                    out[(y * w + x) * 4..][..4].copy_from_slice(pixel);
                }
            }
        }
        Ok(out)
    }

    /// How well the full size matches the original, in decibels. More is better: from about 40
    /// on, nobody sees a difference.
    pub fn quality(&self, original: &[u8]) -> Result<f32, String> {
        let decoded = self.decode(0)?;
        let squares: f64 =
            original.iter().zip(&decoded).map(|(a, b)| f64::from(a.abs_diff(*b)).powi(2)).sum();
        let mean = squares / original.len().max(1) as f64;
        Ok((10.0 * (255.0 * 255.0 / mean.max(1e-9)).log10()) as f32)
    }
}

fn compress_level([w, h]: [u32; 2], pixels: &[u8], format: BlockFormat) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let mut out = Vec::with_capacity(w.div_ceil(4) * h.div_ceil(4) * 16);
    for top in (0..h).step_by(4) {
        for left in (0..w).step_by(4) {
            // Small levels repeat their last pixels.
            let block = std::array::from_fn(|i| {
                let (x, y) = ((left + i % 4).min(w - 1), (top + i / 4).min(h - 1));
                let at = (y * w + x) * 4;
                [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
            });
            out.extend(format.encode(&block).to_le_bytes());
        }
    }
    out
}

/// Writes numbers into a block, the lowest bits first.
#[derive(Default)]
struct Bits {
    block: u128,
    at: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.block |= u128::from(value) << self.at;
        self.at += count;
    }
}

/// Reads them again.
struct Reader {
    block: u128,
}

impl Reader {
    fn take(&mut self, count: u32) -> u32 {
        let value = (self.block & ((1 << count) - 1)) as u32;
        self.block >>= count;
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMATS: [BlockFormat; 2] = [BlockFormat::Bc7, BlockFormat::Astc];

    /// Soft colours with some structure, as in photographs.
    fn picture([w, h]: [u32; 2], alpha: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y as f32, x as f32))) {
            let wave = |a: f32, b: f32| ((x * a + y * b).sin() * 0.5 + 0.5) * 220.0 + 15.0;
            let a = if alpha { wave(0.05, 0.07) } else { 255.0 };
            out.extend([wave(0.11, 0.02), wave(0.03, 0.09), wave(0.07, -0.06), a].map(|v| v as u8));
        }
        out
    }

    #[test]
    fn pictures_survive_compression() {
        for (format, alpha) in FORMATS.into_iter().flat_map(|f| [(f, false), (f, true)]) {
            let size = [64, 32];
            let pixels = picture(size, alpha);
            let texture = Texture::compress(size, pixels.clone(), true, format).unwrap();
            let quality = texture.quality(&pixels).unwrap();
            assert!(quality > 34.0, "{format:?} with alpha {alpha}: {quality} dB");
            // A quarter of the memory.
            assert_eq!(texture.levels()[0].len() * 4, pixels.len());
            assert_eq!(texture.levels().len(), 7);
            assert_eq!(texture.decode(6).unwrap().len(), 4);
            if !alpha {
                assert!(texture.decode(0).unwrap().as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            }
        }
    }

    #[test]
    fn single_colours_stay_what_they_are() {
        for format in FORMATS {
            for color in
                [[0, 0, 0, 0], [255; 4], [200, 100, 50, 255], [1, 2, 3, 4], [9, 0, 255, 128]]
            {
                let texture = Texture::compress([4, 4], color.repeat(16), false, format).unwrap();
                for level in 0..3 {
                    for pixel in texture.decode(level).unwrap().as_chunks::<4>().0 {
                        let off = pixel.iter().zip(color).map(|(a, b)| a.abs_diff(b)).max();
                        assert!(off <= Some(1), "{format:?}: {pixel:?} for {color:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn two_colours_keep_their_edge() {
        let pixels: Vec<u8> = (0..64)
            .flat_map(|i| if i % 8 < 3 { [250, 10, 30, 255] } else { [5, 90, 200, 255] })
            .collect();
        for format in FORMATS {
            let texture = Texture::compress([8, 8], pixels.clone(), true, format).unwrap();
            let quality = texture.quality(&pixels).unwrap();
            assert!(quality > 45.0, "{format:?}: {quality} dB");
        }
    }

    #[test]
    fn sides_have_to_consist_of_blocks() {
        assert!(Texture::suits([4, 8]));
        for size in [[5, 4], [4, 2], [0, 4]] {
            assert!(!Texture::suits(size));
            let pixels = vec![0; (size[0] * size[1] * 4) as usize];
            assert!(Texture::compress(size, pixels, true, BlockFormat::Bc7).is_err());
        }
        assert!(Texture::compress([4, 4], vec![0; 3], true, BlockFormat::Bc7).is_err());
    }

    /// Noise is the worst that can happen. Blocks have 8 bits for each of its pixels.
    #[test]
    fn hard_images_keep_what_blocks_can_hold() {
        let random = |i: u32| i.wrapping_mul(2_654_435_761).rotate_left(i % 31).to_be_bytes();
        let quality = |format, pixel: &dyn Fn(u32) -> [u8; 4]| {
            let pixels: Vec<u8> = (0..64 * 64).flat_map(pixel).collect();
            let texture = Texture::compress([64, 64], pixels.clone(), false, format).unwrap();
            texture.quality(&pixels).unwrap()
        };
        for format in FORMATS {
            // Unrelated colours on both sides of slanted edges.
            let edges = quality(format, &|i| {
                let (x, y) = (i % 64, i / 64);
                let side = (x * 3 + y * 5) / 24;
                let [r, g, b, _] = random(side + 7);
                let shade = ((x + y) % 5) as u8 * 4;
                [r / 2 + shade, g / 2 + shade, b / 2, 255]
            });
            // Alpha that has nothing to do with the colours, as in leaves.
            let leaves = quality(format, &|i| {
                let [r, _, _, a] = random(i / 3);
                [r / 4 + 40, r / 3 + 90, r / 5 + 20, if a > 90 { 255 } else { 0 }]
            });
            // Vectors of bumps, whose channels are not related.
            let normals = quality(format, &|i| {
                let (x, y) = ((i % 64) as f32, (i / 64) as f32);
                let (x, y) = ((x * 0.9).sin() * 0.5, (y * 0.7 + x * 0.1).cos() * 0.5);
                [x, y, (1.0 - x * x - y * y).sqrt(), 1.0].map(|v| (v * 127.5 + 127.5) as u8)
            });
            let noise = quality(format, &|i| {
                let [r, g, b, _] = random(i);
                [r, g, b, 255]
            });
            println!("{format:?}: {edges} {leaves} {normals} {noise} dB");
            assert!(edges > 34.0 && leaves > 32.0 && normals > 32.0, "{format:?}");
            assert!(noise > 12.0, "{format:?}: {noise} dB");
        }
    }

    #[test]
    fn images_of_any_size_can_be_brought_to_blocks() {
        for (size, expected) in
            [([5, 7], [8, 8]), ([64, 30], [64, 32]), ([1, 9], [4, 12]), ([8, 4], [8, 4])]
        {
            assert_eq!(Texture::suitable(size), expected);
            let plain = [30, 200, 90, 255].repeat((size[0] * size[1]) as usize);
            for is_srgb in [false, true] {
                let pixels = widen(size, &plain, expected, is_srgb);
                assert_eq!(pixels, [30, 200, 90, 255].repeat((expected[0] * expected[1]) as usize));
                assert!(Texture::compress(expected, pixels, is_srgb, BlockFormat::Astc).is_ok());
            }
        }
        assert!(Texture::saves_memory([5, 5]) && Texture::saves_memory([3, 3]));
        assert!(!Texture::saves_memory([2, 1]) && !Texture::saves_memory([2, 2]));
    }

    #[test]
    fn unknown_blocks_are_reported() {
        for format in FORMATS {
            let mut texture = Texture::compress([4, 4], vec![7; 64], true, format).unwrap();
            texture.levels[0].fill(0);
            assert!(texture.decode(0).unwrap_err().contains("blocks"));
        }
    }

    /// Writes files for Khronos' `ktx validate` into the folder `AETHER_TEXTURES`.
    #[test]
    #[ignore = "writes files for other tools"]
    fn write_samples() {
        let folder = std::path::PathBuf::from(std::env::var_os("AETHER_TEXTURES").unwrap());
        let size = [256, 128];
        for (format, is_srgb) in FORMATS.into_iter().flat_map(|f| [(f, false), (f, true)]) {
            // The third one has something for every way to store a block.
            for (name, alpha) in [("opaque", false), ("alpha", true), ("mixed", true)] {
                let mut pixels = picture(size, alpha);
                if name == "mixed" {
                    for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let (x, y) = (i % 256, i / 256);
                        let mixed = (i as u32 / 2).wrapping_mul(2_654_435_761).to_be_bytes();
                        match (x / 64, (x * 3 + y * 5) / 24 % 2) {
                            (0, side) => *pixel = [200, 60 + 90 * side as u8, 20, 255],
                            (1, _) => *pixel = [mixed[0], (y * 2) as u8, 90, 255],
                            (2, _) => pixel[3] = mixed[0],
                            _ => *pixel = mixed,
                        }
                    }
                }
                let name = format!("{}-{is_srgb}-{name}", format.name());
                let texture = Texture::compress(size, pixels.clone(), is_srgb, format).unwrap();
                std::fs::write(folder.join(format!("{name}.ktx2")), texture.to_ktx2()).unwrap();
                std::fs::write(folder.join(format!("{name}.rgba")), texture.decode(0).unwrap())
                    .unwrap();
                std::fs::write(folder.join(format!("{name}.source")), pixels).unwrap();
            }
        }
    }

    #[test]
    #[ignore = "measures time"]
    fn speed() {
        let pixels = picture([1024, 1024], false);
        for format in FORMATS {
            let start = std::time::Instant::now();
            let texture = Texture::compress([1024, 1024], pixels.clone(), true, format).unwrap();
            let made = start.elapsed();
            let start = std::time::Instant::now();
            texture.decode(0).unwrap();
            println!("{format:?}: compressed in {made:?}, unpacked in {:?}", start.elapsed());
        }
    }
}
