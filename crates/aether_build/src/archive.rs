//! Packs a finished game into one file.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;

const PROGRAM: u32 = 0o755;
const DATA: u32 = 0o644;

/// All files below a folder with their names in it, always in the same order.
fn files(folder: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    let mut open = vec![(String::new(), folder.to_owned())];
    while let Some((prefix, folder)) = open.pop() {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                open.push((format!("{name}/"), entry.path()));
            } else {
                found.push((name, entry.path()));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Packs the content of `folder` under the name `root`. `programs` are the names of files that
/// can be started.
pub fn pack(folder: &Path, root: &str, programs: &[&str], out: &Path) -> std::io::Result<()> {
    let files = files(folder)?;
    let place =
        |name: &str| if root.is_empty() { name.to_owned() } else { format!("{root}/{name}") };
    let mode = |name: &str| if programs.contains(&name) { PROGRAM } else { DATA };
    let file = BufWriter::new(File::create(out)?);
    if out.extension().is_some_and(|e| e == "zip") {
        let mut zip = zip::ZipWriter::new(file);
        for (name, path) in files {
            // Otherwise Windows leaves the permissions out.
            let options = SimpleFileOptions::default()
                .system(zip::System::Unix)
                .unix_permissions(mode(&name))
                .large_file(path.metadata()?.len() >= u64::from(u32::MAX));
            zip.start_file(place(&name), options)?;
            std::io::copy(&mut File::open(path)?, &mut zip)?;
        }
        zip.finish()?.flush()
    } else {
        let gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(gzip);
        for (name, path) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(path.metadata()?.len());
            header.set_mode(mode(&name));
            // Always the same, so that equal games give equal files.
            header.set_mtime(0);
            tar.append_data(&mut header, place(&name), File::open(path)?)?;
        }
        tar.into_inner()?.finish()?.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn archives_hold_the_files_and_what_can_be_started() {
        let folder = std::env::temp_dir().join(format!("aether-archive-{}", std::process::id()));
        let content = folder.join("content");
        std::fs::create_dir_all(content.join("data")).unwrap();
        std::fs::write(content.join("game"), "program").unwrap();
        std::fs::write(content.join("data/a.txt"), "text").unwrap();

        let (tar, zip) = (folder.join("game.tar.gz"), folder.join("game.zip"));
        for out in [&tar, &zip] {
            pack(&content, "My Game", &["game"], out).unwrap();
            let first = std::fs::read(out).unwrap();
            pack(&content, "My Game", &["game"], out).unwrap();
            assert!(first == std::fs::read(out).unwrap(), "{out:?} changes");
        }
        let gzip = flate2::read::GzDecoder::new(File::open(&tar).unwrap());
        let mut tar = tar::Archive::new(gzip);
        let mut found = Vec::new();
        for entry in tar.entries().unwrap() {
            let mut entry = entry.unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            let name = entry.path().unwrap().to_string_lossy().into_owned();
            found.push((name, entry.header().mode().unwrap(), text));
        }
        let expected = [
            ("My Game/data/a.txt".to_owned(), DATA, "text".to_owned()),
            ("My Game/game".to_owned(), PROGRAM, "program".to_owned()),
        ];
        assert_eq!(found, expected);
        let mut zip = zip::ZipArchive::new(File::open(&zip).unwrap()).unwrap();
        let game = zip.by_name("My Game/game").unwrap();
        assert_eq!(game.unix_mode().unwrap() & 0o777, PROGRAM);
        drop(game);
        drop(zip);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
