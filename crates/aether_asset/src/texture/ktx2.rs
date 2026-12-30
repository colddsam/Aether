//! The KTX 2.0 container, as far as Aether writes it: one image with all levels, each packed
//! with zlib.
//!
//! <https://registry.khronos.org/KTX/specs/2.0/ktxspec.v2.html>

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use super::{BlockFormat, Texture, level_bytes, level_count};
use crate::image::MAX_IMAGE_SIZE;

pub(crate) const MAGIC: &[u8; 12] = b"\xabKTX 20\xbb\r\n\x1a\n";
const ZLIB: u32 = 3;
/// Bytes before the list of levels, and of one entry in it.
const HEADER: usize = 80;
const ENTRY: usize = 24;
/// Who made the file, filled up to a multiple of 4 bytes. The length leaves out the filling.
const WRITER: &[u8] = b"\x11\0\0\0KTXwriter\0Aether\0\0\0\0";

/// The format's number in Vulkan, and in Khronos' data formats.
const fn numbers(format: BlockFormat, is_srgb: bool) -> (u32, u32) {
    match format {
        BlockFormat::Bc7 => (145 + is_srgb as u32, 134),
        BlockFormat::Astc => (157 + is_srgb as u32, 162),
    }
}

/// Says again what the format is, in the way of Khronos' data formats.
fn description(format: BlockFormat, is_srgb: bool) -> Vec<u8> {
    let transfer = if is_srgb { 2 } else { 1 };
    let model = numbers(format, is_srgb).1;
    let words: [u32; 11] = [
        44,
        0,
        2 | 40 << 16,
        // BT.709 is the usual set of primary colours.
        model | 1 << 8 | transfer << 16,
        // Blocks of 4 by 4, written as one less.
        3 | 3 << 8,
        // Their size in bytes.
        16,
        0,
        // One sample with all 128 bits.
        127 << 16,
        0,
        0,
        u32::MAX,
    ];
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn packed(level: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    // Writing to memory cannot fail.
    let _ = encoder.write_all(level);
    encoder.finish().unwrap_or_default()
}

/// What the header says. The levels are not read yet.
pub(crate) struct Header {
    pub size: [u32; 2],
    format: BlockFormat,
    is_srgb: bool,
}

impl Header {
    pub fn read(file: &[u8]) -> Result<Self, String> {
        let words = file.get(MAGIC.len()..HEADER).filter(|_| file.starts_with(MAGIC));
        let words = words.ok_or("this is not a KTX2 file")?.as_chunks::<4>().0;
        let word = |i: usize| u32::from_le_bytes(words[i]);
        let size = [word(2), word(3)];
        let (format, is_srgb) = [BlockFormat::Bc7, BlockFormat::Astc]
            .into_iter()
            .flat_map(|f| [(f, false), (f, true)])
            .find(|&(f, srgb)| numbers(f, srgb).0 == word(0))
            .ok_or("the KTX2 file has a format that Aether does not use")?;
        let is_simple = [word(4), word(5), word(6), word(8)] == [0, 0, 1, ZLIB];
        if !is_simple
            || !Texture::suits(size)
            || size.iter().any(|&s| s > MAX_IMAGE_SIZE)
            || word(7) as usize != level_count(size)
        {
            return Err("the KTX2 file is of a kind that Aether does not use".to_owned());
        }
        Ok(Self { size, format, is_srgb })
    }
}

impl Texture {
    pub fn to_ktx2(&self) -> Vec<u8> {
        let (format, _) = numbers(self.format, self.is_srgb);
        let description = description(self.format, self.is_srgb);
        let described = HEADER + ENTRY * self.levels.len();
        let writer = described + description.len();
        let mut out = MAGIC.to_vec();
        let [width, height] = self.size;
        let numbers: [u32; 17] = [
            format,
            1,
            width,
            height,
            0,
            0,
            1,
            self.levels.len() as u32,
            ZLIB,
            described as u32,
            description.len() as u32,
            writer as u32,
            WRITER.len() as u32,
            0,
            0,
            0,
            0,
        ];
        out.extend(numbers.iter().flat_map(|n| n.to_le_bytes()));
        // The smallest level comes first, so that something shows early.
        let levels: Vec<Vec<u8>> = self.levels.iter().map(|l| packed(l)).collect();
        let after = |level: usize| levels[level + 1..].iter().map(Vec::len).sum::<usize>();
        let start = writer + WRITER.len();
        for (i, level) in levels.iter().enumerate() {
            let place = [start + after(i), level.len(), self.levels[i].len()];
            out.extend(place.iter().flat_map(|&n| (n as u64).to_le_bytes()));
        }
        out.extend(description);
        out.extend(WRITER);
        levels.iter().rev().for_each(|l| out.extend(l));
        out
    }

    pub fn from_ktx2(file: &[u8]) -> Result<Self, String> {
        let Header { size, format, is_srgb } = Header::read(file)?;
        let mut levels = Vec::new();
        for level in 0..level_count(size) {
            let entry = file.get(HEADER + ENTRY * level..).and_then(|e| e.first_chunk::<ENTRY>());
            let numbers = entry.ok_or("the KTX2 file is cut off")?.as_chunks::<8>().0;
            let number = |i: usize| usize::try_from(u64::from_le_bytes(numbers[i])).ok();
            let data =
                number(0).zip(number(1)).and_then(|(at, n)| file.get(at..at.checked_add(n)?));
            let expected = level_bytes(size, level);
            // Never unpacks more than a level can hold.
            let mut content = Vec::with_capacity(expected);
            let read = ZlibDecoder::new(data.ok_or("the KTX2 file is cut off")?)
                .take(expected as u64 + 1)
                .read_to_end(&mut content);
            if read.is_err() || content.len() != expected {
                return Err("a level of the KTX2 file is damaged".to_owned());
            }
            levels.push(content);
        }
        Ok(Self { format, is_srgb, size, levels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(format: BlockFormat) -> Texture {
        let pixels = (0..8 * 4 * 4).map(|i| (i * 2) as u8).collect();
        Texture::compress([8, 4], pixels, true, format).unwrap()
    }

    #[test]
    fn files_can_be_read_again() {
        for format in [BlockFormat::Bc7, BlockFormat::Astc] {
            let texture = sample(format);
            let file = texture.to_ktx2();
            assert_eq!(Texture::from_ktx2(&file), Ok(texture));
        }
    }

    #[test]
    fn damaged_files_are_refused_without_a_panic() {
        let file = sample(BlockFormat::Bc7).to_ktx2();
        for length in 0..file.len() {
            assert!(Texture::from_ktx2(&file[..length]).is_err(), "{length}");
        }
        for i in 0..file.len() {
            for bit in [0x01, 0x80, 0xff] {
                let mut wrong = file.clone();
                wrong[i] ^= bit;
                if let Ok(texture) = Texture::from_ktx2(&wrong) {
                    let _ = texture.decode(0);
                }
            }
        }
    }
}
