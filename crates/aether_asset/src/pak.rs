//! The `.aetherpak` archive: named pieces of data in one file.
//!
//! ```text
//! header   64 bytes: magic, version, number of entries, place and size of the index, and the
//!          SHA-256 of the index
//! data     each entry starts at a multiple of 64 bytes, so that it can be memory-mapped
//! index    JSON: for each entry its name, place, size and SHA-256, sorted by name
//! ```
//!
//! The same entries always give the same bytes. All numbers are little-endian.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

const MAGIC: &[u8; 8] = b"AETHRPAK";
const VERSION: u32 = 1;
const HEADER: usize = 64;
/// Where entries may start.
pub const ALIGNMENT: usize = 64;

pub const EXTENSION: &str = "aetherpak";

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PakError {
    #[error("this is not an Aether game archive")]
    NotAnArchive,
    #[error("the archive has version {0}, but this program reads version {VERSION}")]
    Version(u32),
    #[error("the archive is damaged: {0}")]
    Damaged(String),
    #[error("the archive has no {0}")]
    Missing(String),
}

/// SHA-256 as hexadecimal digits.
pub fn hash(data: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(data).iter().fold(String::with_capacity(64), |mut text, byte| {
        // Writing to a string cannot fail.
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub offset: u64,
    pub size: u64,
    pub sha256: String,
}

#[derive(Default)]
pub struct PakWriter {
    entries: BTreeMap<String, Arc<[u8]>>,
}

impl PakWriter {
    /// Adds an entry, or replaces the one with this name.
    pub fn add(&mut self, name: impl Into<String>, data: impl Into<Arc<[u8]>>) {
        self.entries.insert(name.into(), data.into());
    }

    pub fn finish(self) -> Vec<u8> {
        let mut out = vec![0; HEADER];
        let mut index = Vec::with_capacity(self.entries.len());
        for (name, data) in self.entries {
            out.resize(out.len().next_multiple_of(ALIGNMENT), 0);
            index.push(Entry {
                name,
                offset: out.len() as u64,
                size: data.len() as u64,
                sha256: hash(&data),
            });
            out.extend_from_slice(&data);
        }
        out.resize(out.len().next_multiple_of(ALIGNMENT), 0);
        // Names and numbers always have a JSON form.
        let text = serde_json::to_vec(&index).unwrap_or_default();
        let start = out.len() as u64;
        out.extend_from_slice(&text);
        out[..8].copy_from_slice(MAGIC);
        out[8..12].copy_from_slice(&VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&(index.len() as u32).to_le_bytes());
        out[16..24].copy_from_slice(&start.to_le_bytes());
        out[24..32].copy_from_slice(&(text.len() as u64).to_le_bytes());
        out[32..64].copy_from_slice(&Sha256::digest(&text));
        out
    }
}

type Bytes = Box<dyn AsRef<[u8]> + Send + Sync>;

/// An opened archive. Its bytes may be a memory-mapped file.
pub struct Pak {
    bytes: Bytes,
    entries: Vec<Entry>,
}

impl std::fmt::Debug for Pak {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pak({} entries)", self.entries.len())
    }
}

impl Pak {
    /// Checks the header and the index. Entries are checked when they are read.
    pub fn open(bytes: impl AsRef<[u8]> + Send + Sync + 'static) -> Result<Self, PakError> {
        let bytes: Bytes = Box::new(bytes);
        let data = (*bytes).as_ref();
        let damaged = |what: &str| PakError::Damaged(what.to_owned());
        let Some(header) = data.first_chunk::<HEADER>().filter(|h| h.starts_with(MAGIC)) else {
            return Err(PakError::NotAnArchive);
        };
        let word = |at: usize| u32::from_le_bytes([0, 1, 2, 3].map(|i| header[at + i]));
        let long = |at: usize| u64::from(word(at)) | u64::from(word(at + 4)) << 32;
        if word(8) != VERSION {
            return Err(PakError::Version(word(8)));
        }
        let index = slice(data, long(16), long(24)).ok_or_else(|| damaged("it is cut off"))?;
        if Sha256::digest(index)[..] != header[32..] {
            return Err(damaged("its index has changed"));
        }
        let entries: Vec<Entry> =
            serde_json::from_slice(index).map_err(|_| damaged("its index cannot be read"))?;
        let is_sorted = entries.windows(2).all(|pair| pair[0].name < pair[1].name);
        let fits = |e: &Entry| slice(data, e.offset, e.size).is_some();
        if entries.len() != word(12) as usize || !is_sorted || !entries.iter().all(fits) {
            return Err(damaged("its index is wrong"));
        }
        Ok(Self { bytes, entries })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entry(name).is_some()
    }

    fn entry(&self, name: &str) -> Option<&Entry> {
        let i = self.entries.binary_search_by(|e| e.name.as_str().cmp(name)).ok()?;
        Some(&self.entries[i])
    }

    /// The content of an entry, after comparing it with its hash.
    pub fn get(&self, name: &str) -> Result<&[u8], PakError> {
        let entry = self.entry(name).ok_or_else(|| PakError::Missing(name.to_owned()))?;
        let data = slice((*self.bytes).as_ref(), entry.offset, entry.size)
            .filter(|data| hash(data) == entry.sha256);
        data.ok_or_else(|| PakError::Damaged(format!("{name} has changed")))
    }
}

fn slice(data: &[u8], offset: u64, size: u64) -> Option<&[u8]> {
    let start = usize::try_from(offset).ok()?;
    data.get(start..start.checked_add(usize::try_from(size).ok()?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(order: &[&str]) -> Vec<u8> {
        let mut writer = PakWriter::default();
        for name in order {
            writer.add(*name, format!("content of {name}").into_bytes());
        }
        writer.finish()
    }

    #[test]
    fn entries_survive_and_the_bytes_do_not_depend_on_the_order() {
        let bytes = archive(&["b", "a", "scenes/main"]);
        assert_eq!(bytes, archive(&["scenes/main", "a", "b"]));
        let pak = Pak::open(bytes).unwrap();
        assert_eq!(pak.get("a").unwrap(), b"content of a");
        assert_eq!(pak.get("scenes/main").unwrap(), b"content of scenes/main");
        assert!(pak.entries().iter().all(|e| e.offset % ALIGNMENT as u64 == 0));
        assert_eq!(pak.get("c"), Err(PakError::Missing("c".into())));
        assert!(Pak::open(PakWriter::default().finish()).unwrap().entries().is_empty());
    }

    #[test]
    fn damaged_archives_are_refused() {
        let good = archive(&["a", "b"]);
        assert_eq!(Pak::open(b"PK\x03\x04".to_vec()).unwrap_err(), PakError::NotAnArchive);
        for length in 0..good.len() {
            assert!(Pak::open(good[..length].to_vec()).is_err(), "{length}");
        }
        let mut newer = good.clone();
        newer[8] = 9;
        assert_eq!(Pak::open(newer).unwrap_err(), PakError::Version(9));
        // Any changed byte is noticed, except in the padding between entries.
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            let read = |bytes: Vec<u8>| {
                let pak = Pak::open(bytes)?;
                Ok::<_, PakError>((pak.get("a")?.to_vec(), pak.get("b")?.to_vec()))
            };
            let is_padding = (76..128).contains(&at) || (140..192).contains(&at);
            assert_eq!(read(bad).is_ok(), is_padding, "byte {at}");
        }
    }
}
