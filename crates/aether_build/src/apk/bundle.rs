//! App bundles (`.aab`), which Google Play makes the apps for each phone from.
//!
//! <https://developer.android.com/guide/app-bundle/app-bundle-format>

use std::io::{Cursor, Write};
use std::path::Path;

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::proto::Message;
use super::{App, Identity, manifest, signing};

/// The version of Google's tool whose rules the bundle follows. It turns some features on by it.
const BUNDLETOOL: &str = "1.18.3";
/// Phones map the game straight from the app, so it must not be compressed.
const NOT_COMPRESSED: &str = "assets/**.aetherpak";
/// Splitting by processor, as Google numbers it.
const BY_PROCESSOR: u64 = 1;
/// Pages of 16 KB.
const LARGE_PAGES: u64 = 2;

/// How Google Play has to make apps from the bundle: a `BundleConfig`.
fn config() -> Vec<u8> {
    let new = Message::default;
    let splits = new().message(1, new().number(1, BY_PROCESSOR));
    // Phones load programs straight from the app, too.
    let libraries = new().number(1, 1).number(2, LARGE_PAGES);
    new()
        .message(1, new().text(2, BUNDLETOOL))
        .message(2, new().message(1, splits).message(2, libraries))
        .message(3, new().text(1, NOT_COMPRESSED))
        .finish()
}

/// Which folder is for which processor: `NativeLibraries`.
fn processors<'a>(libraries: impl Iterator<Item = &'a str>) -> Result<Vec<u8>, String> {
    let mut all = Message::default();
    for name in libraries {
        let folder = name.rsplit_once('/').map_or("", |(folder, _)| folder);
        let number = match folder {
            "lib/arm64-v8a" => 3,
            "lib/x86_64" => 5,
            _ => return Err(format!("{name} is for an unknown processor")),
        };
        let processor = Message::default().message(1, Message::default().number(1, number));
        all = all.message(1, Message::default().text(1, folder).message(2, processor));
    }
    Ok(all.finish())
}

/// `libraries` are the names in the app, such as `lib/x86_64/libgame.so`, with their files.
pub fn build(
    app: &App<'_>,
    libraries: &[(String, &Path)],
    pak: &[u8],
    identity: &Identity,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let mut files = vec![
        ("BundleConfig.pb".to_owned(), config()),
        ("base/manifest/AndroidManifest.xml".to_owned(), manifest::protocol_buffer(app)),
        ("base/native.pb".to_owned(), processors(libraries.iter().map(|(n, _)| n.as_str()))?),
    ];
    for (name, file) in libraries {
        files.push((format!("base/{name}"), std::fs::read(file)?));
    }
    let mut all: Vec<(&str, &[u8])> = files.iter().map(|(n, c)| (n.as_str(), &**c)).collect();
    all.push(("base/assets/game.aetherpak", pak));

    let signature = signing::sign_like_jar(&all, identity)?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let signature = signature.iter().map(|(name, content)| (*name, content.as_slice()));
    // Readers of signed archives look for the signature first.
    for (name, content) in signature.chain(all) {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(content)?;
    }
    Ok(zip.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    /// The fields of a message: their numbers and what they hold.
    fn fields(mut from: &[u8]) -> Vec<(u64, Vec<u8>)> {
        fn varint(from: &mut &[u8]) -> u64 {
            let (mut number, mut shift) = (0, 0);
            loop {
                let byte = from[0];
                *from = &from[1..];
                number |= u64::from(byte & 127) << shift;
                shift += 7;
                if byte < 128 {
                    return number;
                }
            }
        }
        let mut out = Vec::new();
        while !from.is_empty() {
            let tag = varint(&mut from);
            let value = varint(&mut from);
            if tag & 7 == 2 {
                let (content, rest) = from.split_at(value as usize);
                from = rest;
                out.push((tag >> 3, content.to_vec()));
            } else {
                out.push((tag >> 3, value.to_le_bytes().to_vec()));
            }
        }
        out
    }

    fn field(from: &[u8], number: u64) -> Vec<u8> {
        fields(from).into_iter().find(|f| f.0 == number).unwrap().1
    }

    fn sample(folder: &Path) -> Vec<u8> {
        std::fs::create_dir_all(folder).unwrap();
        let library = folder.join("x.so");
        std::fs::write(&library, "program").unwrap();
        let identity = Identity::load(&folder.join("key.pem")).unwrap();
        let app = App {
            title: "Münzjagd",
            id: "com.example.coins",
            version: "1.2",
            version_code: 1_002_000,
            oldest_api: 26,
            api: 36,
        };
        let libraries = ["lib/arm64-v8a/libgame.so", "lib/x86_64/libgame.so"]
            .map(|name| (name.to_owned(), library.as_path()));
        let made = || build(&app, &libraries, b"content", &identity).unwrap();
        let file = made();
        assert_eq!(file, made(), "equal games give equal bundles");
        let unknown = [("lib/mips/libgame.so".to_owned(), library.as_path())];
        assert!(build(&app, &unknown, b"", &identity).is_err());
        file
    }

    #[test]
    fn bundles_have_everything_in_its_place() {
        let folder = std::env::temp_dir().join(format!("aether-aab-{}", std::process::id()));
        let file = sample(&folder);
        let mut zip = zip::ZipArchive::new(Cursor::new(&file)).unwrap();
        let mut read = |name: &str| {
            let mut found = Vec::new();
            zip.by_name(name).unwrap().read_to_end(&mut found).unwrap();
            found
        };
        assert_eq!(read("base/lib/arm64-v8a/libgame.so"), b"program");
        assert_eq!(read("base/lib/x86_64/libgame.so"), b"program");
        assert_eq!(read("base/assets/game.aetherpak"), b"content");

        // Programs keep to pages of 16 KB, and the game stays uncompressed.
        let config = read("BundleConfig.pb");
        let libraries = field(&field(&config, 2), 2);
        assert_eq!(fields(&libraries).iter().map(|f| f.1[0]).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(field(&field(&config, 3), 1), NOT_COMPRESSED.as_bytes());

        let root = field(&read("base/manifest/AndroidManifest.xml"), 1);
        assert_eq!(field(&root, 3), b"manifest");
        let attributes: Vec<(String, String)> = fields(&root)
            .into_iter()
            .filter(|f| f.0 == 4)
            .map(|(_, a)| [2, 3].map(|n| String::from_utf8(field(&a, n)).unwrap()).into())
            .collect();
        for (name, value) in [("package", "com.example.coins"), ("versionCode", "1002000")] {
            assert!(attributes.contains(&(name.into(), value.into())), "{attributes:?}");
        }

        // Every file is in the signed list.
        let list = String::from_utf8(read("META-INF/MANIFEST.MF")).unwrap();
        let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        for name in names.iter().filter(|n| !n.starts_with("META-INF/")) {
            assert!(list.contains(&format!("Name: {name}\r\n")), "{name}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Asks Google's and Java's own tools. `BUNDLETOOL` is the class path of the former.
    #[test]
    #[ignore = "needs Java and bundletool"]
    fn the_tools_of_google_accept_bundles() {
        let folder = std::env::temp_dir().join(format!("aether-tool-{}", std::process::id()));
        let file = folder.join("game.aab");
        let content = sample(&folder);
        std::fs::write(&file, content).unwrap();
        let run = |program: &str, arguments: &[&str]| {
            let output = std::process::Command::new(program).args(arguments).output().unwrap();
            let text =
                String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned();
            assert!(output.status.success(), "{program}: {text}");
            text
        };
        let tool = std::env::var("BUNDLETOOL").unwrap();
        let bundle = format!("--bundle={}", file.display());
        let main = "com.android.tools.build.bundletool.BundleToolMain";
        run("java", &["-cp", &tool, main, "validate", &bundle]);
        let text = run("jarsigner", &["-verify", "-verbose", file.to_str().unwrap()]);
        assert!(text.contains("jar verified"), "{text}");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
