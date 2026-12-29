//! Files that are nobody else's business.

use std::path::Path;

/// Writes a file that only this user can read, together with the folders above it. It appears
/// once it is complete.
pub fn write_private(file: &Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let unfinished = file.with_added_extension("part");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // On Windows, the folders of a user are closed to others anyway.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(&unfinished)?;
    out.write_all(content)?;
    out.sync_all()?;
    drop(out);
    std::fs::rename(unfinished, file)
}
