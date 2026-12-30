//! PNG and JPEG files kept in memory. Exported games also have compressed textures.

use std::io::Cursor;
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::texture::{Texture, ktx2};

/// Largest width and height that every device supports.
pub const MAX_IMAGE_SIZE: u32 = 8192;

/// The content of a PNG or JPEG file. Clones share the memory. Serialized as base64.
#[derive(Clone, PartialEq, Eq)]
pub struct ImageFile {
    data: Arc<[u8]>,
    size: [u32; 2],
}

impl std::fmt::Debug for ImageFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImageFile({} x {}, {} bytes)", self.size[0], self.size[1], self.data.len())
    }
}

impl ImageFile {
    /// Checks the format and size, but not yet the pixels.
    pub fn new(data: impl Into<Arc<[u8]>>) -> Result<Self, String> {
        let data = data.into();
        let reader = reader(&data)?;
        if !matches!(reader.format(), Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)) {
            return Err("only PNG and JPEG images are supported".into());
        }
        let (width, height) = reader.into_dimensions().map_err(unreadable)?;
        if width == 0 || height == 0 || width > MAX_IMAGE_SIZE || height > MAX_IMAGE_SIZE {
            return Err(format!(
                "the image is {width} x {height}; each side must be 1 to {MAX_IMAGE_SIZE} pixels"
            ));
        }
        Ok(Self { data, size: [width, height] })
    }

    /// Like [`Self::new`], but also takes the compressed textures of exported games. Scenes never
    /// contain those, so that every image can still be edited.
    pub fn cooked(data: impl Into<Arc<[u8]>>) -> Result<Self, String> {
        let data = data.into();
        if !data.starts_with(ktx2::MAGIC) {
            return Self::new(data);
        }
        let size = ktx2::Header::read(&data)?.size;
        Ok(Self { data, size })
    }

    /// The compressed texture, if this is one.
    pub fn texture(&self) -> Option<Result<Texture, String>> {
        self.data.starts_with(ktx2::MAGIC).then(|| Texture::from_ktx2(&self.data))
    }

    /// Encodes pixels as PNG.
    pub fn from_rgba(size: [u32; 2], rgba: Vec<u8>) -> Result<Self, String> {
        let pixels = image::RgbaImage::from_raw(size[0], size[1], rgba)
            .ok_or("the pixel data does not match the image size")?;
        let mut data = Vec::new();
        pixels
            .write_to(&mut Cursor::new(&mut data), image::ImageFormat::Png)
            .map_err(unreadable)?;
        Self::new(data)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn mime_type(&self) -> &'static str {
        if self.data.starts_with(ktx2::MAGIC) {
            "image/ktx2"
        } else if self.data.starts_with(b"\x89PNG") {
            "image/png"
        } else {
            "image/jpeg"
        }
    }
    /// Identifies the content cheaply: equal for clones, different for other live images.
    pub fn address(&self) -> usize {
        self.data.as_ptr() as usize
    }
    /// The pixels as 8-bit RGBA, row by row from the top.
    pub fn decode(&self) -> Result<Vec<u8>, String> {
        if let Some(texture) = self.texture() {
            return texture?.decode(0);
        }
        Ok(reader(&self.data)?.decode().map_err(unreadable)?.into_rgba8().into_raw())
    }
}

fn reader(data: &[u8]) -> Result<image::ImageReader<Cursor<&[u8]>>, String> {
    image::ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|e| e.to_string())
}

fn unreadable(error: image::ImageError) -> String {
    format!("the image cannot be read: {error}")
}

impl Serialize for ImageFile {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&*self.data))
    }
}

impl<'de> Deserialize<'de> for ImageFile {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let text = String::deserialize(deserializer)?;
        Self::new(STANDARD.decode(text).map_err(D::Error::custom)?).map_err(D::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for ImageFile {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ImageFile".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "A PNG or JPEG file, encoded as base64."
        })
    }
}
