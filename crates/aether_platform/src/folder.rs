//! A folder of small text files that other programs may edit at the same time.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use web_time::Instant;

/// Editors write a file in several steps. This long after the last one, it is complete.
const SETTLE: Duration = Duration::from_millis(30);

/// Reads and writes the files with one extension in one folder and notices changes.
pub struct TextFolder {
    path: PathBuf,
    extension: &'static str,
    /// Exists while the folder does.
    watcher: Option<(RecommendedWatcher, Receiver<()>)>,
    changed: Option<Instant>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl TextFolder {
    /// Does not create the folder. `wake` should lead to a call of [`Self::take_change`] soon.
    pub fn new(
        path: PathBuf,
        extension: &'static str,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self { path, extension, watcher: None, changed: None, wake: Arc::new(wake) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Starts to watch the folder if there is one. Nothing happens if it is watched already.
    pub fn watch(&mut self) -> Result<(), String> {
        if self.watcher.is_some() || !self.path.is_dir() {
            return Ok(());
        }
        let (sender, receiver) = channel();
        let (extension, wake) = (self.extension, self.wake.clone());
        let on_event = move |event: notify::Result<notify::Event>| {
            // After an error something may have been missed, so better look.
            let matters = event.map_or(true, |event| {
                !event.kind.is_access()
                    && (event.paths.is_empty()
                        || event
                            .paths
                            .iter()
                            .any(|p| p.extension().is_some_and(|e| e == extension)))
            });
            if matters && sender.send(()).is_ok() {
                wake();
            }
        };
        let mut watcher = notify::recommended_watcher(on_event).map_err(|e| e.to_string())?;
        watcher.watch(&self.path, RecursiveMode::NonRecursive).map_err(|e| e.to_string())?;
        self.watcher = Some((watcher, receiver));
        Ok(())
    }

    /// True once after files changed and were left alone for a moment.
    pub fn take_change(&mut self) -> bool {
        if let Some((_, receiver)) = &self.watcher
            && receiver.try_iter().count() > 0
        {
            self.changed = Some(Instant::now());
        }
        let Some(changed) = self.changed else { return false };
        if changed.elapsed() < SETTLE {
            (self.wake)();
            return false;
        }
        self.changed = None;
        true
    }

    /// The names without extension and the contents of all files, by name. Files that cannot
    /// be read, are no text or are larger than `limit` are left out.
    pub fn read(&self, limit: u64) -> Vec<(String, String)> {
        let Ok(entries) = std::fs::read_dir(&self.path) else { return Vec::new() };
        let mut files: Vec<_> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let fits = path.extension()? == self.extension
                    && std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= limit);
                let name = path.file_stem()?.to_str()?.to_owned();
                fits.then(|| read_text(&path))?.map(|text| (name, text))
            })
            .collect();
        files.sort();
        files
    }

    fn file(&self, name: &str) -> PathBuf {
        self.path.join(format!("{name}.{}", self.extension))
    }

    /// Creates the folder if needed. The file is replaced in one step, so that nobody reads
    /// half of it.
    pub fn write(&self, name: &str, text: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.path)?;
        let temporary = self.path.join(format!(".{name}.tmp"));
        std::fs::write(&temporary, text)?;
        std::fs::rename(&temporary, self.file(name))
    }

    /// Deletes a file, unless it holds something else than expected.
    pub fn remove(&self, name: &str, expected: &str) {
        let path = self.file(name);
        if read_text(&path).is_some_and(|text| text == expected) {
            // If this fails, the file stays, which does no harm.
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Git and some editors on Windows end lines with CR LF, which must not count as a change.
fn read_text(path: &Path) -> Option<String> {
    Some(std::fs::read_to_string(path).ok()?.replace("\r\n", "\n"))
}
