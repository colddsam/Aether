//! Files that the system reads as they are needed.

use std::fs::File;
use std::path::Path;

/// The content of a file, or of a part of one.
pub struct MappedFile(memmap2::Mmap);

impl MappedFile {
    /// The file must not change while it is mapped.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        Self::part(&file, 0, size)
    }

    /// Maps `size` bytes from `offset` on, which can be any number.
    pub fn part(file: &File, offset: u64, size: u64) -> std::io::Result<Self> {
        let size = usize::try_from(size).map_err(std::io::Error::other)?;
        // SAFETY: the map is only read, and nothing writes to the files of an exported game
        // while it runs. If something did, its hashes would not match any more.
        unsafe { memmap2::MmapOptions::new().offset(offset).len(size).map(file) }.map(Self)
    }
}

impl AsRef<[u8]> for MappedFile {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_can_start_anywhere() {
        let path = std::env::temp_dir().join(format!("aether-mapped-{}", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        assert_eq!(MappedFile::open(&path).unwrap().as_ref(), b"0123456789");
        let part = MappedFile::part(&File::open(&path).unwrap(), 3, 4).unwrap();
        assert_eq!(part.as_ref(), b"3456");
        drop(part);
        std::fs::remove_file(path).unwrap();
    }
}
