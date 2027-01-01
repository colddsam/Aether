//! Notices when single files change, wherever they are.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, SystemTime};

/// Asking for the size and time of a few files costs next to nothing, and unlike events it also
/// works for files that are replaced, and on every kind of drive.
const PERIOD: Duration = Duration::from_secs(1);

type Stamp = Option<(u64, SystemTime)>;

/// Watches files on a thread and reads something from each version of them.
pub struct FileWatch<T> {
    paths: Vec<PathBuf>,
    sender: Sender<Vec<PathBuf>>,
    news: Receiver<(PathBuf, Option<T>)>,
}

fn stamp(path: &Path) -> Stamp {
    let data = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some((data.len(), data.modified().ok()?))
}

impl<T: Send + 'static> FileWatch<T> {
    /// `read` runs on the thread for each new version, and `wake` after it.
    pub fn new(
        read: impl Fn(&Path) -> Option<T> + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (sender, wanted) = channel::<Vec<PathBuf>>();
        let (reply, news) = channel();
        std::thread::spawn(move || {
            let mut paths: Vec<PathBuf> = Vec::new();
            // What each file was like at the last look, and in the version that was read.
            let mut known: BTreeMap<PathBuf, (Stamp, Option<Stamp>)> = BTreeMap::new();
            loop {
                let next = if paths.is_empty() {
                    wanted.recv().map_err(|_| RecvTimeoutError::Disconnected)
                } else {
                    wanted.recv_timeout(PERIOD)
                };
                match next {
                    Ok(new) => {
                        paths = new;
                        known.retain(|path, _| paths.contains(path));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                for path in &paths {
                    let now = stamp(path);
                    let is_first = !known.contains_key(path);
                    let (last, read_one) = known.entry(path.clone()).or_default();
                    // A file that still changes is not complete yet.
                    let is_quiet = is_first || *last == now;
                    *last = now;
                    if !is_quiet || *read_one == Some(now) {
                        continue;
                    }
                    *read_one = Some(now);
                    let content = now.and_then(|_| read(path));
                    if reply.send((path.clone(), content)).is_err() {
                        return;
                    }
                    wake();
                }
            }
        });
        Self { paths: Vec::new(), sender, news }
    }

    /// Chooses the files. Those that are new are read soon.
    pub fn set(&mut self, paths: Vec<PathBuf>) {
        if self.paths != paths {
            self.paths.clone_from(&paths);
            // The thread only ends together with this.
            let _ = self.sender.send(paths);
        }
    }

    /// A file that changed since the last call, with nothing if it is gone.
    pub fn take(&self) -> Option<(PathBuf, Option<T>)> {
        self.news.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_read_when_they_change() {
        let folder = std::env::temp_dir().join(format!("aether-watch-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.txt");
        std::fs::write(&file, "one").unwrap();
        let mut watch = FileWatch::new(|p| std::fs::read_to_string(p).ok(), || {});
        watch.set(vec![file.clone()]);
        let next = || {
            let start = std::time::Instant::now();
            loop {
                if let Some((_, text)) = watch.take() {
                    return text;
                }
                assert!(start.elapsed().as_secs() < 20, "nothing was noticed");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        assert_eq!(next().as_deref(), Some("one"));
        std::fs::write(&file, "three").unwrap();
        assert_eq!(next().as_deref(), Some("three"));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(next(), None);
        // Nothing more is said while nothing happens.
        std::thread::sleep(PERIOD * 2);
        assert!(watch.take().is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
