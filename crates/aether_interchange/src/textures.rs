//! Images in formats that scenes do not store. Scenes hold PNG and JPEG, with 8 bits per channel.

use std::io::{Cursor, Read};

use aether_asset::image::MAX_IMAGE_SIZE;
use aether_asset::{BlockFormat, ImageFile, Texture};
use image::{DynamicImage, ImageFormat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    Png,
    Jpeg,
    Tiff,
    Exr,
    Hdr,
    Ktx2,
}

impl TextureFormat {
    pub const ALL: [Self; 6] =
        [Self::Png, Self::Jpeg, Self::Tiff, Self::Exr, Self::Hdr, Self::Ktx2];

    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Png => &["png"],
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Tiff => &["tif", "tiff"],
            Self::Exr => &["exr"],
            Self::Hdr => &["hdr"],
            Self::Ktx2 => &["ktx2"],
        }
    }

    pub fn of_path(path: &str) -> Option<Self> {
        let (_, extension) = path.rsplit_once('.')?;
        let extension = extension.to_ascii_lowercase();
        Self::ALL.into_iter().find(|f| f.extensions().contains(&extension.as_str()))
    }

    pub fn import_extensions() -> Vec<&'static str> {
        Self::ALL.iter().flat_map(|f| f.extensions()).copied().collect()
    }
}

/// Reads an image of any known format. PNG and JPEG files stay as they are; others become PNG.
/// Also says what was lost.
pub fn read(data: &[u8]) -> Result<(ImageFile, Option<&'static str>), String> {
    if data.starts_with(KTX2) {
        return read_ktx2(data);
    }
    let mut reader = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    match reader.format() {
        Some(ImageFormat::Png | ImageFormat::Jpeg) => return Ok((ImageFile::new(data)?, None)),
        Some(ImageFormat::Tiff | ImageFormat::OpenExr | ImageFormat::Hdr) => {}
        _ => return Err("only PNG, JPEG, TIFF, EXR, HDR and KTX2 images are supported".into()),
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIZE);
    limits.max_image_height = Some(MAX_IMAGE_SIZE);
    // Four floats for each pixel.
    limits.max_alloc = Some(u64::from(MAX_IMAGE_SIZE).pow(2) * 16);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| format!("the image cannot be read: {e}"))?;
    let size = [image.width(), image.height()];
    let (pixels, lost) = match image {
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => {
            // Floats are linear light.
            let pixels = image.into_rgba32f().into_raw();
            let is_bright = pixels.iter().any(|&v| v > 1.0);
            let lost = if is_bright {
                "it was reduced to 8 bits, and what is brighter than white was cut off"
            } else {
                "it was reduced to 8 bits"
            };
            let byte = |(i, v): (usize, &f32)| {
                let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
                let v = if i % 4 == 3 { v } else { encode_srgb(v) };
                (v * 255.0).round() as u8
            };
            (pixels.iter().enumerate().map(byte).collect(), Some(lost))
        }
        image => {
            let is_deep = image.color().bytes_per_pixel() > image.color().channel_count();
            (image.into_rgba8().into_raw(), is_deep.then_some("it was reduced to 8 bits"))
        }
    };
    Ok((ImageFile::from_rgba(size, pixels)?, lost))
}

/// Writes an image in another format. Colours are converted to linear light for EXR and HDR.
pub fn write(file: &ImageFile, format: TextureFormat) -> Result<Vec<u8>, String> {
    let is_kept = match format {
        TextureFormat::Png => file.mime_type() == "image/png",
        TextureFormat::Jpeg => file.mime_type() == "image/jpeg",
        _ => false,
    };
    if is_kept {
        return Ok(file.data().to_vec());
    }
    let size = file.size();
    let pixels = file.decode()?;
    if format == TextureFormat::Ktx2 {
        let suitable = Texture::suitable(size);
        let pixels = aether_asset::texture::widen(size, &pixels, suitable, true);
        return Ok(Texture::compress(suitable, pixels, true, BlockFormat::Bc7)?.to_ktx2());
    }
    let wrong = "the image has a wrong size";
    let plain = image::RgbaImage::from_raw(size[0], size[1], pixels).ok_or(wrong)?;
    let linear = || {
        let v = plain.as_raw().iter().enumerate().map(|(i, &v)| {
            let v = f32::from(v) / 255.0;
            if i % 4 == 3 { v } else { decode_srgb(v) }
        });
        image::Rgba32FImage::from_raw(size[0], size[1], v.collect()).ok_or(wrong)
    };
    let (image, to) = match format {
        TextureFormat::Jpeg => {
            (DynamicImage::ImageRgb8(DynamicImage::from(plain).into_rgb8()), ImageFormat::Jpeg)
        }
        TextureFormat::Tiff => (plain.into(), ImageFormat::Tiff),
        TextureFormat::Exr => (linear()?.into(), ImageFormat::OpenExr),
        TextureFormat::Hdr => (
            DynamicImage::ImageRgb32F(DynamicImage::from(linear()?).into_rgb32f()),
            ImageFormat::Hdr,
        ),
        _ => (plain.into(), ImageFormat::Png),
    };
    let mut out = Vec::new();
    image.write_to(&mut Cursor::new(&mut out), to).map_err(|e| e.to_string())?;
    Ok(out)
}

pub(crate) fn encode_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

pub(crate) fn decode_srgb(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

const KTX2: &[u8] = b"\xabKTX 20\xbb\r\n\x1a\n";

/// Reads what Aether writes, and files with plain pixels of 8 bits.
fn read_ktx2(data: &[u8]) -> Result<(ImageFile, Option<&'static str>), String> {
    let lost = Some("only its largest version was kept");
    if let Ok(texture) = Texture::from_ktx2(data) {
        return Ok((ImageFile::from_rgba(texture.size(), texture.decode(0)?)?, lost));
    }
    let cut = "the KTX2 file is cut off";
    let word = |i: usize| {
        let b = data.get(12 + i * 4..16 + i * 4).ok_or(cut)?;
        Ok::<_, String>(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    // Numbers of the formats in Vulkan, with channels and whether red and blue are swapped.
    let (channels, is_bgr) = match word(0)? {
        9 | 15 => (1, false),
        16 | 22 => (2, false),
        23 | 29 => (3, false),
        30 | 36 => (3, true),
        37 | 43 => (4, false),
        44 | 50 => (4, true),
        _ => {
            return Err("the KTX2 file has a format other than BC7, ASTC 4x4 and plain 8-bit \
                        pixels; save it as PNG"
                .into());
        }
    };
    let [w, h, depth, layers, faces] = [word(2)?, word(3)?, word(4)?, word(5)?, word(6)?];
    if w == 0 || h == 0 || w > MAX_IMAGE_SIZE || h > MAX_IMAGE_SIZE {
        return Err(format!("each side must be 1 to {MAX_IMAGE_SIZE} pixels"));
    }
    if depth > 1 || layers > 1 || faces != 1 {
        return Err("only flat KTX2 images are supported".into());
    }
    let long = |at: usize| {
        let bytes = data.get(at..at + 8).and_then(|b| b.first_chunk::<8>()).ok_or(cut)?;
        usize::try_from(u64::from_le_bytes(*bytes)).map_err(|_| cut.to_owned())
    };
    let (start, length) = (long(80)?, long(88)?);
    let part = start.checked_add(length).and_then(|end| data.get(start..end)).ok_or(cut)?;
    let size = w as usize * h as usize * channels;
    let mut pixels = Vec::new();
    match word(8)? {
        0 => pixels.extend(part),
        3 => {
            let mut unpacked = flate2::read::ZlibDecoder::new(part).take(size as u64 + 1);
            unpacked.read_to_end(&mut pixels).map_err(|_| "the KTX2 file is damaged")?;
        }
        _ => return Err("the KTX2 file is packed in an unknown way; save it as PNG".into()),
    }
    if pixels.len() != size {
        return Err("the KTX2 file has a wrong size".into());
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for p in pixels.chunks_exact(channels) {
        rgba.extend(match *p {
            [r] => [r, 0, 0, 255],
            [r, g] => [r, g, 0, 255],
            [r, g, b] if is_bgr => [b, g, r, 255],
            [r, g, b] => [r, g, b, 255],
            [r, g, b, a] if is_bgr => [b, g, r, a],
            [r, g, b, a, ..] => [r, g, b, a],
            [] => [0; 4],
        });
    }
    let has_more = word(7)? > 1;
    Ok((ImageFile::from_rgba([w, h], rgba)?, lost.filter(|_| has_more)))
}

/// One channel of an image, as grey.
pub(crate) fn channel(file: &ImageFile, channel: usize) -> Result<ImageFile, String> {
    let mut pixels = file.decode()?;
    for p in pixels.as_chunks_mut::<4>().0 {
        *p = [p[channel], p[channel], p[channel], 255];
    }
    ImageFile::from_rgba(file.size(), pixels)
}

/// Puts grey images for roughness and metal into the green and blue channels, as scenes have
/// them. Images of other sizes are read at the nearest pixel.
pub(crate) fn join(
    roughness: Option<&ImageFile>,
    metallic: Option<&ImageFile>,
) -> Result<ImageFile, String> {
    let size = roughness.or(metallic).ok_or("there is no image")?.size();
    let mut out = vec![255; size[0] as usize * size[1] as usize * 4];
    for (file, channel) in [(roughness, 1), (metallic, 2)] {
        let Some(file) = file else { continue };
        let from = file.decode()?;
        for (i, p) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let i = i as u64;
            let at = [i % u64::from(size[0]), i / u64::from(size[0])];
            let [x, y] = [0, 1].map(|k| at[k] * u64::from(file.size()[k]) / u64::from(size[k]));
            p[channel] = from[(y * u64::from(file.size()[0]) + x) as usize * 4];
        }
    }
    ImageFile::from_rgba(size, out)
}

/// An image with one channel of another as its alpha, or with none. `None` if nothing changes.
pub(crate) fn with_alpha(
    base: Option<&ImageFile>,
    mask: Option<(&ImageFile, usize)>,
) -> Result<Option<ImageFile>, String> {
    let Some(size) = base.or(mask.map(|m| m.0)).map(ImageFile::size) else { return Ok(None) };
    let mut out = match base {
        Some(base) => base.decode()?,
        None => vec![255; size[0] as usize * size[1] as usize * 4],
    };
    let pixels = out.as_chunks_mut::<4>().0;
    let Some((mask, channel)) = mask else {
        if pixels.iter().all(|p| p[3] == 255) {
            return Ok(None);
        }
        pixels.iter_mut().for_each(|p| p[3] = 255);
        return ImageFile::from_rgba(size, out).map(Some);
    };
    let (from, from_size) = (mask.decode()?, mask.size().map(u64::from));
    for (i, p) in pixels.iter_mut().enumerate() {
        let (i, [w, h]) = (i as u64, size.map(u64::from));
        let (x, y) = (i % w * from_size[0] / w, i / w * from_size[1] / h);
        p[3] = from[(y * from_size[0] + x) as usize * 4 + channel];
    }
    ImageFile::from_rgba(size, out).map(Some)
}
