//! Files through native dialogs, or through upload and download in a browser.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Where a file lives. `path` is `None` in a browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLocation {
    pub name: String,
    pub path: Option<std::path::PathBuf>,
}

/// The result of a file operation. `T` is a tag of the caller's choice that says what the
/// operation was for.
#[derive(Debug)]
pub enum FileEvent<T> {
    Opened { location: FileLocation, contents: Vec<u8>, tag: T },
    Saved { location: FileLocation, tag: T },
    Cancelled,
    Failed(String),
}

#[derive(Clone, Copy, Debug)]
pub struct FileFilter {
    pub description: &'static str,
    pub extensions: &'static [&'static str],
}

/// Starts file operations and collects their results without blocking the UI.
pub struct FileService<T> {
    sender: Sender<FileEvent<T>>,
    receiver: Receiver<FileEvent<T>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl<T: Send + 'static> FileService<T> {
    /// `wake` is called whenever a result is ready to be polled.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (sender, receiver) = channel();
        Self { sender, receiver, wake: Arc::new(wake) }
    }

    pub fn poll(&self) -> Option<FileEvent<T>> {
        self.receiver.try_recv().ok()
    }

    fn finish(&self) -> impl FnOnce(FileEvent<T>) + Send + 'static {
        let (sender, wake) = (self.sender.clone(), Arc::clone(&self.wake));
        move |event| {
            // The receiver is gone only while the app is shutting down.
            let _ = sender.send(event);
            wake();
        }
    }

    pub fn open(&self, filter: FileFilter, tag: T) {
        let finish = self.finish();
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter(filter.description, filter.extensions)
            .pick_file();
        crate::spawn(async move {
            finish(match dialog.await {
                None => FileEvent::Cancelled,
                Some(handle) => match read(&handle).await {
                    Ok(contents) => {
                        FileEvent::Opened { location: location(&handle), contents, tag }
                    }
                    Err(error) => FileEvent::Failed(format!("Could not open file: {error}")),
                },
            });
        });
    }

    /// Asks where to save.
    pub fn save_as(&self, filter: FileFilter, file_name: &str, contents: Vec<u8>, tag: T) {
        let finish = self.finish();
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter(filter.description, filter.extensions)
            .set_file_name(file_name)
            .save_file();
        crate::spawn(async move {
            finish(match dialog.await {
                None => FileEvent::Cancelled,
                Some(handle) => match write(&handle, &contents).await {
                    Ok(()) => FileEvent::Saved { location: location(&handle), tag },
                    Err(error) => FileEvent::Failed(format!("Could not save file: {error}")),
                },
            });
        });
    }

    /// Saves to a known path without asking.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save(&self, location: FileLocation, contents: Vec<u8>, tag: T) {
        let finish = self.finish();
        std::thread::spawn(move || {
            let result = match &location.path {
                Some(path) => write_atomic(path, &contents),
                None => Err(std::io::Error::other("the file has no path")),
            };
            finish(match result {
                Ok(()) => FileEvent::Saved { location, tag },
                Err(error) => FileEvent::Failed(format!("Could not save file: {error}")),
            });
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn location(handle: &rfd::FileHandle) -> FileLocation {
    FileLocation { name: handle.file_name(), path: Some(handle.path().to_owned()) }
}

#[cfg(target_arch = "wasm32")]
fn location(handle: &rfd::FileHandle) -> FileLocation {
    FileLocation { name: handle.file_name(), path: None }
}

#[cfg(not(target_arch = "wasm32"))]
async fn read(handle: &rfd::FileHandle) -> std::io::Result<Vec<u8>> {
    std::fs::read(handle.path())
}

#[cfg(target_arch = "wasm32")]
async fn read(handle: &rfd::FileHandle) -> std::io::Result<Vec<u8>> {
    Ok(handle.read().await)
}

#[cfg(not(target_arch = "wasm32"))]
async fn write(handle: &rfd::FileHandle, contents: &[u8]) -> std::io::Result<()> {
    write_atomic(handle.path(), contents)
}

#[cfg(target_arch = "wasm32")]
async fn write(handle: &rfd::FileHandle, contents: &[u8]) -> std::io::Result<()> {
    handle.write(contents).await
}

/// Writes next to the target, then renames, so a crash cannot truncate an existing file.
#[cfg(not(target_arch = "wasm32"))]
fn write_atomic(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = std::path::PathBuf::from(temporary);
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn save_replaces_the_file_and_reports_back() {
        let dir = std::env::temp_dir().join(format!("aether-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scene.aether");
        std::fs::write(&path, "old").unwrap();
        let (woken, on_wake) = channel();
        let service = FileService::new(move || woken.send(()).unwrap());
        let location = FileLocation { name: "scene.aether".into(), path: Some(path.clone()) };
        service.save(location, b"new".to_vec(), 7);
        on_wake.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(matches!(service.poll(), Some(FileEvent::Saved { tag: 7, .. })));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
