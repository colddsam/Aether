//! Downloads files. What arrived before the connection broke is not downloaded again.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use crate::{Checksum, SetupError, doing};

/// Attempts without a single new byte before giving up.
const ATTEMPTS: u32 = 5;
const PIECE: usize = 256 * 1024;

fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let tls = TlsConfig::builder()
            // The system knows the certificates that a company or a virus scanner has added.
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        Agent::config_builder()
            .tls_config(tls)
            .user_agent("aether-setup")
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            // Without a limit for the whole file, which may take hours.
            .timeout_per_read(Some(Duration::from_secs(30)))
            .build()
            .into()
    })
}

/// Reads until the user cancels.
pub(crate) struct Cancellable<'a, R>(pub R, pub &'a AtomicBool);

impl<R: Read> Read for Cancellable<'_, R> {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        if self.1.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled"));
        }
        self.0.read(to)
    }
}

impl<R: Seek> Seek for Cancellable<'_, R> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

/// A small text.
pub(crate) fn text(url: &str) -> Result<String, SetupError> {
    let failed = |reason: String| SetupError::Network { file: url.to_owned(), reason };
    let mut answer = agent().get(url).call().map_err(|e| failed(e.to_string()))?;
    if answer.status() != 200 {
        return Err(failed(format!("the server answered {}", answer.status())));
    }
    answer.body_mut().read_to_string().map_err(|e| failed(e.to_string()))
}

/// Downloads a file and checks it. `progress` hears how many of its bytes are there.
pub fn fetch(
    url: &str,
    bytes: u64,
    checksum: &Checksum,
    to: &Path,
    progress: &dyn Fn(u64),
    cancel: &AtomicBool,
) -> Result<(), SetupError> {
    let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if to.is_file() {
        progress(bytes);
        return Ok(());
    }
    let part = to.with_added_extension("part");
    let mut failures = 0;
    let mut had = std::fs::metadata(&part).map_or(0, |m| m.len());
    while had != bytes {
        if had > bytes {
            std::fs::remove_file(&part).map_err(doing("An old download cannot be removed"))?;
            had = 0;
        }
        progress(had);
        let result = attempt(url, had, bytes, &part, progress, cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err(SetupError::Cancelled);
        }
        let has = std::fs::metadata(&part).map_or(0, |m| m.len());
        let reason = match result {
            Ok(()) if has == bytes => break,
            Ok(()) => "the connection broke".to_owned(),
            Err(Trouble::Disk(error)) => {
                return Err(doing(format!("{name} cannot be saved"))(error));
            }
            Err(Trouble::Network(reason)) => reason,
        };
        failures = if has > had { 0 } else { failures + 1 };
        if failures == ATTEMPTS {
            return Err(SetupError::Network { file: name, reason });
        }
        had = has;
        for _ in 0..10 * (1 << failures) {
            if cancel.load(Ordering::Relaxed) {
                return Err(SetupError::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    progress(bytes);
    let found = hash(&part, checksum, cancel);
    if cancel.load(Ordering::Relaxed) {
        return Err(SetupError::Cancelled);
    }
    if !found.map_err(doing(format!("{name} cannot be read")))? {
        std::fs::remove_file(&part).map_err(doing("A damaged download cannot be removed"))?;
        return Err(SetupError::Damaged(name));
    }
    std::fs::rename(part, to).map_err(doing(format!("{name} cannot be renamed")))
}

enum Trouble {
    Network(String),
    Disk(std::io::Error),
}

fn attempt(
    url: &str,
    had: u64,
    bytes: u64,
    part: &Path,
    progress: &dyn Fn(u64),
    cancel: &AtomicBool,
) -> Result<(), Trouble> {
    let network = |e: &dyn std::fmt::Display| Trouble::Network(e.to_string());
    let mut request = agent().get(url);
    if had > 0 {
        request = request.header("Range", format!("bytes={had}-"));
    }
    let answer = request.call().map_err(|e| network(&e))?;
    let goes_on = match answer.status().as_u16() {
        200 => false,
        206 => true,
        status => return Err(Trouble::Network(format!("the server answered {status}"))),
    };
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(goes_on)
        .truncate(!goes_on)
        .open(part)
        .map_err(Trouble::Disk)?;
    let mut has = if goes_on { had } else { 0 };
    let (_, body) = answer.into_parts();
    // A server that sends something else must not fill the disk.
    let mut body = Cancellable(body.into_reader(), cancel).take(bytes - has + 1);
    let mut piece = vec![0; PIECE];
    loop {
        match body.read(&mut piece) {
            Ok(0) => return Ok(()),
            Ok(length) => {
                file.write_all(&piece[..length]).map_err(Trouble::Disk)?;
                has += length as u64;
                progress(has.min(bytes));
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(network(&error)),
        }
    }
}

fn hash(file: &Path, checksum: &Checksum, cancel: &AtomicBool) -> std::io::Result<bool> {
    fn of<D: Digest>(mut file: impl Read) -> std::io::Result<String> {
        let mut hash = D::new();
        let mut piece = vec![0; PIECE];
        loop {
            match file.read(&mut piece)? {
                0 => break,
                length => hash.update(&piece[..length]),
            }
        }
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
    let file = Cancellable(File::open(file)?, cancel);
    let found = match checksum {
        Checksum::Sha1(_) => of::<Sha1>(file),
        Checksum::Sha256(_) => of::<Sha256>(file),
        Checksum::Sha512(_) => of::<Sha512>(file),
    };
    Ok(found? == checksum.digits())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Serves `content`, but hangs up after `limit` bytes each time. Returns the address and the
    /// places that were asked for.
    fn server(content: &'static [u8], limit: usize) -> (String, Arc<Mutex<Vec<usize>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut start = 0;
                for line in BufReader::new(&stream).lines() {
                    let line = line.unwrap().to_lowercase();
                    if let Some(range) = line.strip_prefix("range: bytes=") {
                        start = range.trim_end_matches('-').parse().unwrap();
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                heard.lock().unwrap().push(start);
                let rest = &content[start..];
                let status = if start > 0 { "206 Partial Content" } else { "200 OK" };
                let length = rest.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&rest[..rest.len().min(limit)]).unwrap();
            }
        });
        (url, asked)
    }

    // The checksum of "0123456789".
    const DIGITS: Checksum =
        Checksum::Sha1(std::borrow::Cow::Borrowed("87acec17cd9dcd20a716cc2cf67417b71c8a7016"));

    fn folder(name: &str) -> std::path::PathBuf {
        let folder =
            std::env::temp_dir().join(format!("aether-download-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn broken_downloads_go_on_where_they_stopped() {
        let folder = folder("resume");
        let (url, asked) = server(b"0123456789", 6);
        let file = folder.join("file");
        let seen = Mutex::new(Vec::new());
        let progress = |n| seen.lock().unwrap().push(n);
        fetch(&url, 10, &DIGITS, &file, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"0123456789");
        assert_eq!(*asked.lock().unwrap(), [0, 6]);
        assert!(seen.lock().unwrap().is_sorted() && seen.lock().unwrap().last() == Some(&10));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn damaged_downloads_are_thrown_away() {
        let folder = folder("damaged");
        let (url, _) = server(b"012345678X", 100);
        let file = folder.join("file");
        let end = fetch(&url, 10, &DIGITS, &file, &|_| {}, &AtomicBool::new(false));
        assert!(matches!(end, Err(SetupError::Damaged(_))));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        let end = fetch(&url, 10, &DIGITS, &file, &|_| {}, &AtomicBool::new(true));
        assert!(matches!(end, Err(SetupError::Cancelled)));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
