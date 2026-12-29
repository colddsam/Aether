//! Installs the tools that games are tested with, so that nobody has to do it by hand.
//!
//! Everything comes from the official places, is compared with a checksum that is part of this
//! program, and lies in one folder of its own: nothing else on the computer changes, no
//! administrator is needed, and deleting the folder removes it all.
#![cfg(not(target_arch = "wasm32"))]

mod download;
mod licence;
mod parts;
mod store;

pub use download::fetch;
pub use licence::Licence;
pub use parts::{ANDROID_API, Checksum, Form, Part, PartId};
pub use store::Store;

/// What happens during a setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    Status(String),
    /// Bytes that were downloaded, of all that this setup needs.
    Progress {
        done: u64,
        total: u64,
    },
}

/// Hears the news.
pub type Listener<'a> = dyn Fn(News) + Send + Sync + 'a;

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("The setup was cancelled")]
    Cancelled,
    #[error(
        "{file} cannot be downloaded: {reason}. Check the connection and try again: what was \
             downloaded so far is kept"
    )]
    Network { file: String, reason: String },
    #[error("{0} was damaged on its way. Try again")]
    Damaged(String),
    #[error("The setup needs {} of disk space, but only {} are free", size(*.needed), size(*.free))]
    NoSpace { needed: u64, free: u64 },
    #[error("Another copy of Aether is setting up the same tools. Wait until it is done")]
    Busy,
    #[error("{what}: {error}")]
    Io { what: String, error: std::io::Error },
    #[error("{0}")]
    Failed(String),
}

pub(crate) fn doing(what: impl Into<String>) -> impl FnOnce(std::io::Error) -> SetupError {
    let what = what.into();
    move |error| SetupError::Io { what, error }
}

/// A number of bytes, for people.
pub fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1e6;
    if megabytes >= 1000.0 {
        format!("{:.1} GB", megabytes / 1000.0)
    } else {
        format!("{megabytes:.0} MB")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes_are_readable() {
        assert_eq!(super::size(199_224_856), "199 MB");
        assert_eq!(super::size(2_360_000_000), "2.4 GB");
    }
}
