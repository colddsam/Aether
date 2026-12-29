//! A plain little-endian format for lists of numbers.

use bytemuck::Pod;

/// Why data could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the data is damaged")]
pub struct Damaged;

#[derive(Default)]
pub struct Encoder {
    bytes: Vec<u8>,
}

impl Encoder {
    pub fn number(&mut self, value: u32) -> &mut Self {
        self.bytes.extend(value.to_le_bytes());
        self
    }

    /// Stores a list with its length.
    pub fn list<T: Pod>(&mut self, items: &[T]) -> &mut Self {
        // Lists have far fewer elements than fit: indices have 32 bits as well.
        self.number(items.len() as u32);
        self.bytes.extend_from_slice(bytemuck::cast_slice(items));
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self
    }

    pub fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.bytes)
    }
}

pub struct Decoder<'a> {
    rest: &'a [u8],
}

impl<'a> Decoder<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], Damaged> {
        let (taken, rest) = self.rest.split_at_checked(count).ok_or(Damaged)?;
        self.rest = rest;
        Ok(taken)
    }

    pub fn number(&mut self) -> Result<u32, Damaged> {
        self.take(4)?.try_into().map(u32::from_le_bytes).map_err(|_| Damaged)
    }

    pub fn list<T: Pod>(&mut self) -> Result<Vec<T>, Damaged> {
        let size = (self.number()? as usize).checked_mul(size_of::<T>()).ok_or(Damaged)?;
        let bytes = self.take(size.checked_next_multiple_of(4).ok_or(Damaged)?)?;
        // Copied, since the archive need not be aligned in memory.
        let mut items = vec![T::zeroed(); size / size_of::<T>().max(1)];
        bytemuck::cast_slice_mut(&mut items).copy_from_slice(&bytes[..size]);
        Ok(items)
    }

    pub fn finish(self) -> Result<(), Damaged> {
        if self.rest.is_empty() { Ok(()) } else { Err(Damaged) }
    }
}
