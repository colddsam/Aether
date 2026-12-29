//! The folder that everything is installed to.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::download::Cancellable;
use crate::{Form, Licence, Listener, News, Part, SetupError, doing, download, licence, size};

/// Kept free, because computers without any free space misbehave.
const RESERVE: u64 = 1_000_000_000;

/// All tools that Aether has installed for this user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where a part lies, once it is installed.
    pub fn path(&self, part: &Part) -> PathBuf {
        self.root.join(&part.place)
    }

    /// Android's tools expect each other in one folder.
    pub fn android_sdk(&self) -> PathBuf {
        self.root.join("android-sdk")
    }

    fn marker(&self, part: &Part) -> PathBuf {
        self.root.join("installed").join(part.id.name())
    }

    /// Whether exactly this version is installed completely.
    pub fn has(&self, part: &Part) -> bool {
        std::fs::read_to_string(self.marker(part)).is_ok_and(|v| v == part.version)
            && self.path(part).exists()
    }

    pub fn needs_licence(&self) -> bool {
        !licence::are_accepted(&self.android_sdk())
    }

    /// Google's terms, to show them to the user.
    pub fn licences(&self) -> Result<Vec<Licence>, SetupError> {
        licence::load()
    }

    /// Only for users who have just read them.
    pub fn accept(&self, licences: &[Licence]) -> Result<(), SetupError> {
        licence::accept(&self.android_sdk(), licences)
    }

    /// Bytes that are still to be downloaded.
    pub fn remaining(&self, parts: &[Part]) -> u64 {
        parts.iter().map(|p| p.bytes.saturating_sub(self.downloaded(p))).sum()
    }

    fn archive(&self, part: &Part) -> PathBuf {
        // With the version, so that old downloads are never continued with another file.
        let version: String = part.version.chars().take(12).collect();
        self.root.join("downloads").join(format!("{}-{version}{}", part.id.name(), part.ending()))
    }

    fn downloaded(&self, part: &Part) -> u64 {
        let archive = self.archive(part);
        let length = |file: &Path| std::fs::metadata(file).ok().map(|m| m.len());
        length(&archive).or_else(|| length(&archive.with_added_extension("part"))).unwrap_or(0)
    }

    /// Lets only one program at a time change something.
    pub fn lock(&self) -> Result<impl Drop + use<>, SetupError> {
        struct Lock(#[expect(dead_code, reason = "closing it ends the lock")] File);
        impl Drop for Lock {
            fn drop(&mut self) {}
        }
        std::fs::create_dir_all(&self.root).map_err(doing("The folder for tools is missing"))?;
        let file = File::create(self.root.join("lock"));
        let file = file.map_err(doing("The folder for tools cannot be written to"))?;
        file.try_lock().map_err(|_| SetupError::Busy)?;
        Ok(Lock(file))
    }

    /// Downloads and unpacks what is not there yet.
    pub fn install(
        &self,
        parts: &[Part],
        news: &Listener<'_>,
        cancel: &AtomicBool,
    ) -> Result<(), SetupError> {
        let parts: Vec<_> = parts.iter().filter(|p| !self.has(p)).collect();
        if parts.is_empty() {
            return Ok(());
        }
        let _lock = self.lock()?;
        if self.needs_licence() && parts.iter().any(|p| p.id.needs_licence()) {
            let reason = "Google's licence for the Android tools has not been accepted yet";
            return Err(SetupError::Failed(reason.to_owned()));
        }
        // Each archive is deleted before the next one is downloaded.
        let (mut unpacked, mut needed) = (0, 0);
        for part in &parts {
            needed = needed
                .max(unpacked + part.bytes - self.downloaded(part).min(part.bytes) + part.unpacked);
            unpacked += part.unpacked;
        }
        let needed = needed + RESERVE;
        if let Some(free) = aether_platform::system::free_space(&self.root)
            && free < needed
        {
            return Err(SetupError::NoSpace { needed, free });
        }
        let total = parts.iter().map(|p| p.bytes).sum();
        let mut before = 0;
        for part in parts {
            news(News::Status(format!("Downloading {} ({})", part.name, size(part.bytes))));
            let progress = |done| news(News::Progress { done: before + done, total });
            let archive = self.archive(part);
            let folder = archive.parent().unwrap_or(&self.root);
            std::fs::create_dir_all(folder).map_err(doing("The downloads cannot be saved"))?;
            download::fetch(&part.url, part.bytes, &part.checksum, &archive, &progress, cancel)?;
            before += part.bytes;
            news(News::Status(format!("Installing {}", part.name)));
            self.unpack(part, &archive, cancel)?;
        }
        Ok(())
    }

    fn unpack(&self, part: &Part, archive: &Path, cancel: &AtomicBool) -> Result<(), SetupError> {
        let failed = || doing(format!("{} cannot be installed", part.name));
        let place = self.path(part);
        let marker = self.marker(part);
        let draft = self.root.join("draft");
        // Until everything is in its place, the part does not count as installed.
        remove(&marker).map_err(failed())?;
        remove(&draft).map_err(failed())?;
        std::fs::create_dir_all(&draft).map_err(failed())?;
        std::fs::create_dir_all(place.parent().unwrap_or(&self.root)).map_err(failed())?;
        std::fs::create_dir_all(self.root.join("installed")).map_err(failed())?;

        let open = || File::open(archive).map(|f| Cancellable(f, cancel));
        let content = match part.form {
            Form::Zip => {
                let file = BufReader::with_capacity(1 << 18, open().map_err(failed())?);
                zip::ZipArchive::new(file).and_then(|mut z| z.extract(&draft)).map_err(Into::into)
            }
            Form::TarGz => open()
                .and_then(|f| tar::Archive::new(flate2::read::GzDecoder::new(f)).unpack(&draft)),
            // Straight to its place: moving hundreds of new programs has to wait until the virus
            // scanner has read them all. Without the marker, an unfinished one does not count.
            Form::Installer => remove(&place).and_then(|()| run_installer(archive, &place, cancel)),
            Form::File => std::fs::rename(archive, draft.join("file")),
        }
        // Archives have everything in one folder.
        .and_then(|()| if part.form == Form::Installer { Ok(place.clone()) } else { only(&draft) });
        if cancel.load(Ordering::Relaxed) {
            // It does not matter if some of it stays: the next setup starts by removing it.
            let _ = remove(&draft);
            return Err(SetupError::Cancelled);
        }
        let content = content.map_err(failed())?;
        if content != place {
            remove(&place).map_err(failed())?;
            let moved = rename(&content, &place, cancel);
            if moved.is_err() && cancel.load(Ordering::Relaxed) {
                return Err(SetupError::Cancelled);
            }
            moved.map_err(failed())?;
        }
        std::fs::write(marker, &part.version).map_err(failed())?;
        // The part works without these being gone.
        let _ = (remove(&draft), remove(archive));
        Ok(())
    }

    /// Bytes on the disk.
    pub fn used(&self) -> u64 {
        fn of(folder: &Path) -> u64 {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            entries
                .map(|e| match e.metadata() {
                    Ok(m) if m.is_dir() => of(&e.path()),
                    Ok(m) => m.len(),
                    Err(_) => 0,
                })
                .sum()
        }
        of(&self.root)
    }

    /// Deletes everything that was installed. The next test installs it again.
    pub fn remove_all(&self) -> Result<(), SetupError> {
        if !self.root.exists() {
            return Ok(());
        }
        let lock = self.lock()?;
        let failed = || doing("Not everything could be removed");
        for entry in std::fs::read_dir(&self.root).map_err(failed())? {
            let path = entry.map_err(failed())?.path();
            if path.file_name() != Some("lock".as_ref()) {
                remove(&path).map_err(failed())?;
            }
        }
        drop(lock);
        std::fs::remove_dir_all(&self.root).map_err(failed())
    }
}

/// Removes a file or folder, if there is one.
fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(about) if about.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => Ok(()),
    }
}

/// Virus scanners hold new files for a while, which was more than ten seconds for large parts.
fn rename(from: &Path, to: &Path, cancel: &AtomicBool) -> std::io::Result<()> {
    let start = std::time::Instant::now();
    let patience = std::time::Duration::from_secs(if cfg!(windows) { 60 } else { 0 });
    loop {
        match std::fs::rename(from, to) {
            Err(_) if start.elapsed() < patience && !cancel.load(Ordering::Relaxed) => {}
            end => return end,
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// The only entry of a folder.
fn only(folder: &Path) -> std::io::Result<PathBuf> {
    let mut entries = std::fs::read_dir(folder)?;
    match (entries.next(), entries.next()) {
        (Some(entry), None) => Ok(entry?.path()),
        _ => Err(std::io::Error::other("the archive has an unexpected form")),
    }
}

/// QEMU for Windows only exists as an installer. This one does without administrator rights,
/// questions and windows.
#[cfg(windows)]
fn run_installer(program: &Path, to: &Path, cancel: &AtomicBool) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let menu = std::env::var_os("APPDATA")
        .map(|data| Path::new(&data).join(r"Microsoft\Windows\Start Menu\Programs\QEMU"));
    let had_menu = menu.as_ref().is_some_and(|m| m.exists());
    let mut command = std::process::Command::new(program);
    command.env("__COMPAT_LAYER", "RunAsInvoker").arg("/S");
    // This has to come last and without quotes, even if the folder has spaces.
    command.raw_arg(format!("/D={}", to.display()));
    let process = aether_platform::process::Process::start(&mut command)?;
    let end = process.follow(std::time::Duration::from_secs(900), cancel, |_, _| {});
    if let Some(menu) = menu
        && !had_menu
    {
        // It leads to manuals and an uninstaller, which nobody needs here.
        let _ = remove(&menu);
    }
    if end.success() { Ok(()) } else { Err(std::io::Error::other("the installer failed")) }
}

#[cfg(not(windows))]
fn run_installer(_: &Path, _: &Path, _: &AtomicBool) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Checksum, PartId};
    use std::io::Write;

    /// A part that is an archive in the folder for downloads, as if it had just arrived.
    fn part(store: &Store, form: Form, version: &str) -> Part {
        let part = Part {
            id: PartId::Node,
            name: "Test".to_owned(),
            url: String::new(),
            bytes: 0,
            unpacked: 0,
            checksum: Checksum::Sha1("".into()),
            version: version.to_owned(),
            form,
            place: "tools/node".into(),
        };
        std::fs::create_dir_all(store.root.join("downloads")).unwrap();
        let file = File::create(store.archive(&part)).unwrap();
        match form {
            Form::Zip => {
                let mut zip = zip::ZipWriter::new(file);
                zip.start_file("top/version", zip::write::SimpleFileOptions::default()).unwrap();
                zip.write_all(version.as_bytes()).unwrap();
                zip.finish().unwrap();
            }
            _ => {
                let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
                let mut tar = tar::Builder::new(gz);
                let mut head = tar::Header::new_gnu();
                head.set_size(version.len() as u64);
                head.set_mode(0o644);
                head.set_cksum();
                tar.append_data(&mut head, "top/version", version.as_bytes()).unwrap();
                tar.into_inner().unwrap().finish().unwrap();
            }
        }
        part
    }

    #[test]
    fn parts_are_installed_replaced_and_removed() {
        let root = std::env::temp_dir().join(format!("aether-store-{}", std::process::id()));
        let store = Store::new(root.clone());
        let (news, go) = (|_: News| {}, AtomicBool::new(false));
        let old = part(&store, Form::Zip, "1");
        assert!(!store.has(&old));
        store.install(std::slice::from_ref(&old), &news, &go).unwrap();
        assert!(store.has(&old));
        assert_eq!(std::fs::read(store.path(&old).join("version")).unwrap(), b"1");
        assert!(!store.archive(&old).exists() && !root.join("draft").exists());

        // Cancelling leaves the old version as it was, but it no longer counts.
        let new = part(&store, Form::TarGz, "2");
        let end = store.install(std::slice::from_ref(&new), &news, &AtomicBool::new(true));
        assert!(matches!(end, Err(SetupError::Cancelled)));
        assert!(!store.has(&new));
        store.install(std::slice::from_ref(&new), &news, &go).unwrap();
        assert!(store.has(&new) && !store.has(&old));
        assert_eq!(std::fs::read(store.path(&new).join("version")).unwrap(), b"2");

        assert!(store.used() > 0);
        let lock = store.lock().unwrap();
        assert!(matches!(store.remove_all(), Err(SetupError::Busy)));
        drop(lock);
        store.remove_all().unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn full_disks_are_noticed_before_the_download() {
        let root = std::env::temp_dir().join(format!("aether-full-{}", std::process::id()));
        let store = Store::new(root.clone());
        let mut huge = part(&store, Form::Zip, "1");
        huge.unpacked = 1 << 60;
        let end = store.install(&[huge], &|_| {}, &AtomicBool::new(false));
        assert!(matches!(end, Err(SetupError::NoSpace { .. })));
        std::fs::remove_dir_all(root).unwrap();
    }
}
