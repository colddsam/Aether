//! Autodesk FBX from version 7.0 on, as binary or text. New files are binary, version 7.4.
//!
//! The format has no public specification. What is known about it comes from files, and from the
//! documentation of Autodesk's own library.

mod read;
mod tree;
mod write;

pub(crate) use read::{move_mesh, read};
pub(crate) use write::write;

/// Units of time in a second.
const SECOND: f64 = 46_186_158_000.0;
