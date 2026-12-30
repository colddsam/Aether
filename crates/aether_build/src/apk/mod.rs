//! Puts Android apps and app bundles together, without Google's tools.

pub mod bundle;
mod manifest;
mod proto;
mod signing;

use std::io::{Cursor, Read, Write};
use std::path::Path;

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

pub use manifest::App;
pub use signing::Identity;

/// Newer devices load memory in pages of 16 KB, and load programs straight from the app's file.
const PAGE: u16 = 16 * 1024;
/// An empty table: the app has no resources of its own.
const RESOURCES: [u8; 40] = {
    let mut table = [0; 40];
    // The table with its size, and an empty list of texts in it.
    (table[0], table[2], table[4]) = (2, 12, 40);
    (table[12], table[14], table[16], table[32]) = (1, 28, 28, 28);
    table
};

/// `libraries` are the names in the app, such as `lib/x86_64/libgame.so`, with their files.
pub fn build(
    app: &App<'_>,
    libraries: &[(String, &Path)],
    pak: &[u8],
    identity: &Identity,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("AndroidManifest.xml", SimpleFileOptions::default())?;
    zip.write_all(&manifest::binary(app))?;
    // Android maps these files, so they must be neither compressed nor out of place.
    zip.start_file("resources.arsc", stored.with_alignment(4))?;
    zip.write_all(&RESOURCES)?;
    for (name, file) in libraries {
        let mut library = Vec::new();
        std::fs::File::open(file)?.read_to_end(&mut library)?;
        zip.start_file(name.as_str(), stored.with_alignment(PAGE))?;
        zip.write_all(&library)?;
    }
    zip.start_file("assets/game.aetherpak", stored.with_alignment(PAGE))?;
    zip.write_all(pak)?;
    signing::sign(&zip.finish()?.into_inner(), identity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_archives_with_everything_in_its_place() {
        let folder = std::env::temp_dir().join(format!("aether-apk-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let library = folder.join("x.so");
        std::fs::write(&library, "program").unwrap();
        let identity = Identity::load(&folder.join("key.pem")).unwrap();
        let app = App {
            title: "Game",
            id: "com.example.game",
            version: "1.0",
            version_code: 1,
            oldest_api: 26,
            api: 36,
        };
        let libraries = [("lib/x86_64/libgame.so".to_owned(), library.as_path())];
        let made = || build(&app, &libraries, b"content", &identity).unwrap();
        let file = made();
        assert_eq!(file, made(), "equal games give equal apps");
        let mut zip = zip::ZipArchive::new(Cursor::new(&file)).unwrap();
        for (name, content, page) in [
            ("lib/x86_64/libgame.so", &b"program"[..], u64::from(PAGE)),
            ("assets/game.aetherpak", b"content", u64::from(PAGE)),
            ("resources.arsc", &RESOURCES, 4),
        ] {
            let mut part = zip.by_name(name).unwrap();
            assert_eq!(part.data_start().unwrap() % page, 0, "{name}");
            let mut found = Vec::new();
            part.read_to_end(&mut found).unwrap();
            assert_eq!(found, content);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
