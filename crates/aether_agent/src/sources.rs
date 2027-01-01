//! Linked files of other programs: whether they changed, and reading them again.
//!
//! Files of Blender are read by Blender itself, without a window and with the scripts of the file
//! turned off. Only the user chooses which program that is; a scene cannot.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use aether_core::asset::pak::hash;
use aether_core::layers::is_inside;
use aether_core::{CommandBus, Link, LinkId, LinkSource, Scene};
use aether_interchange::Format;
use aether_interchange::disk;
use aether_interchange::link::{FileInfo, Package};
use aether_platform::FileWatch;
use aether_platform::process::Process;

const PROGRAM_FILE: &str = "blender-program.txt";
const LONGEST: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    /// It was not looked at yet, or it is not known which version the scene has.
    Unknown,
    Same,
    Changed,
    Missing,
    /// On a network, or relative to a scene that was not saved.
    OutOfReach,
}

impl FileState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Same => "same",
            Self::Changed => "changed",
            Self::Missing => "missing",
            Self::OutOfReach => "out_of_reach",
        }
    }
}

pub fn is_blend(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("blend"))
}

/// Asking for a file on a network can hand the user's name and password to strangers, so files
/// of a scene are never looked for there. Windows takes both kinds of slashes, also mixed.
fn is_local(path: &str) -> bool {
    !(path.starts_with(['/', '\\']) && path[1..].starts_with(['/', '\\']))
}

/// Where a linked file is.
fn place(source: &LinkSource, scene_file: Option<&Path>) -> Option<PathBuf> {
    let path = Path::new(&source.path);
    if !is_local(&source.path) {
        None
    } else if path.is_absolute() {
        Some(path.to_owned())
    } else {
        let folder = scene_file?.parent()?;
        is_inside(&source.path).then(|| folder.join(path))
    }
}

/// A file that was read.
pub(crate) struct Loaded {
    pub link: Option<LinkId>,
    /// The ID that the file has in the link.
    pub file: Option<String>,
    pub name: String,
    pub result: Result<(Arc<Package>, String), String>,
}

struct Job {
    link: Option<LinkId>,
    file: Option<String>,
    name: String,
    receiver: Receiver<Result<(Package, String), String>>,
}

pub struct Sources {
    /// Where the choice of the program is kept.
    folder: Option<PathBuf>,
    program: Option<PathBuf>,
    wake: Arc<dyn Fn() + Send + Sync>,
    watch: FileWatch<String>,
    /// Checksums of files as they are now, or nothing for those that are missing.
    seen: BTreeMap<PathBuf, Option<String>>,
    /// The first version that was seen of files whose version in the scene is not known.
    first: BTreeMap<PathBuf, String>,
    /// Versions that were read without being asked, so that a failure is not repeated.
    tried: BTreeMap<LinkId, String>,
    edits: Option<u64>,
    job: Option<Job>,
}

/// Places where Blender is usually installed, the newest version first.
pub fn find_blender() -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        let folder = std::env::var_os("ProgramFiles").map(PathBuf::from);
        let folder = folder.map(|f| f.join("Blender Foundation"));
        for entry in folder.and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten()
        {
            found.push(entry.path().join("blender.exe"));
        }
    } else if cfg!(target_os = "macos") {
        found.push("/Applications/Blender.app/Contents/MacOS/Blender".into());
    } else {
        found.extend(
            ["/usr/bin/blender", "/usr/local/bin/blender", "/snap/bin/blender"].map(Into::into),
        );
    }
    found.retain(|p| p.is_file());
    found.sort();
    found.pop()
}

/// Reads a `.blend` file with the add-on that is installed in Blender.
fn read_blend(program: &Path, path: &Path, file: &str, folder: &Path) -> Result<Package, String> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    // Everything that varies is an argument, so nothing in a name can become code.
    const CODE: &str = "import sys
names = [n for n in sys.modules if n.split('.')[-1] == 'aether_connector']
if not names:
    print('AETHER: the Aether add-on is not installed or not enabled in this Blender')
    sys.exit(3)
rest = sys.argv[sys.argv.index('--') + 1:]
sys.modules[names[0]].save(rest[0], rest[1])";
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let out = folder.join(format!("blend-{}-{number}.aetherlink", std::process::id()));
    let mut command = Command::new(program);
    command
        .args(["--background", "--disable-autoexec"])
        .arg(path)
        .args(["--python-exit-code", "4", "--python-expr", CODE, "--"])
        .arg(&out)
        .arg(file);
    let mut last = String::new();
    let end = Process::start(&mut command)
        .map_err(|e| format!("could not start {}: {e}", program.display()))?
        .follow(LONGEST, &AtomicBool::new(false), |_, line| {
            if let Some(text) = line.strip_prefix("AETHER: ") {
                last = text.to_owned();
            } else if last.is_empty() && line.contains("Error") {
                last = line.to_owned();
            }
        });
    let data = std::fs::read(&out);
    let _ = std::fs::remove_file(&out);
    if !end.success() {
        return Err(if last.is_empty() { "Blender could not read it".to_owned() } else { last });
    }
    Package::read(&data.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn load(
    path: &Path,
    file: &str,
    program: Option<&Path>,
    folder: Option<&Path>,
) -> Result<(Package, String), String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let sum = hash(&data);
    let text = path.to_string_lossy();
    let package = if is_blend(&text) {
        drop(data);
        let program = program.ok_or("choose the program of Blender first")?;
        let folder = folder.map_or_else(std::env::temp_dir, Path::to_owned);
        read_blend(program, path, file, &folder)?
    } else if path.extension().is_some_and(|e| e == "aetherlink") {
        Package::read(&data).map_err(|e| e.to_string())?
    } else {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let info = FileInfo { id: file.to_owned(), name, path: text.into_owned() };
        disk::read_package(path, &data, info)?
    };
    Ok((package, sum))
}

impl Sources {
    pub fn new(folder: Option<&Path>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let read = |path: &Path| std::fs::read(path).ok().map(|data| hash(&data));
        let after = wake.clone();
        let program = folder.and_then(|f| std::fs::read_to_string(f.join(PROGRAM_FILE)).ok());
        Self {
            folder: folder.map(Path::to_owned),
            program: program.map(|p| PathBuf::from(p.trim())).filter(|p| p.is_file()),
            wake,
            watch: FileWatch::new(read, move || after()),
            seen: BTreeMap::new(),
            first: BTreeMap::new(),
            tried: BTreeMap::new(),
            edits: None,
            job: None,
        }
    }

    pub fn program(&self) -> Option<&Path> {
        self.program.as_deref()
    }

    /// The user chose which program reads `.blend` files.
    pub fn set_program(&mut self, program: &Path) -> Result<(), String> {
        if !(program.is_absolute() && program.is_file()) {
            return Err(format!("{} is no program", program.display()));
        }
        if let Some(folder) = &self.folder {
            let text = program.to_string_lossy();
            aether_platform::write_private(&folder.join(PROGRAM_FILE), text.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        self.program = Some(program.to_owned());
        Ok(())
    }

    /// Another scene was opened.
    pub fn forget(&mut self) {
        self.job = None;
        self.edits = None;
        self.first.clear();
        self.tried.clear();
    }

    /// Name of the file that is being read.
    pub fn is_reading(&self) -> Option<&str> {
        self.job.as_ref().map(|j| j.name.as_str())
    }

    pub fn state(&self, link: &Link, scene_file: Option<&Path>) -> FileState {
        let Some(source) = &link.source else { return FileState::Unknown };
        let Some(path) = place(source, scene_file) else { return FileState::OutOfReach };
        match self.seen.get(&path) {
            None => FileState::Unknown,
            Some(None) => FileState::Missing,
            Some(Some(now)) if !source.hash.is_empty() => {
                if *now == source.hash {
                    FileState::Same
                } else {
                    FileState::Changed
                }
            }
            Some(Some(now)) => match self.first.get(&path) {
                Some(first) if first != now => FileState::Changed,
                _ => FileState::Unknown,
            },
        }
    }

    /// Begins to read a linked file again.
    pub fn reload(
        &mut self,
        scene: &Scene,
        id: LinkId,
        scene_file: Option<&Path>,
    ) -> Result<(), String> {
        let link = &scene.link(id).ok_or("there is no such link")?.link;
        let source = link.source.as_ref().ok_or("it is not known where this file is")?;
        let path = place(source, scene_file)
            .ok_or("the file is on a network, or relative to a scene that is not saved")?;
        self.start(path, Some(id), Some(link.file.clone()))
    }

    /// Begins to read a file that is not linked yet.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        let text = path.to_string_lossy();
        if !is_local(&text) {
            return Err("the file has to be on this computer, not on a network".to_owned());
        }
        let is_known = is_blend(&text)
            || path.extension().is_some_and(|e| e == "aetherlink")
            || Format::of_path(&text).is_some();
        if !is_known {
            return Err("this kind of file is not known".to_owned());
        }
        self.start(path.to_owned(), None, None)
    }

    fn start(
        &mut self,
        path: PathBuf,
        link: Option<LinkId>,
        file: Option<String>,
    ) -> Result<(), String> {
        if let Some(job) = &self.job {
            return Err(format!("{} is still being read", job.name));
        }
        if is_blend(&path.to_string_lossy()) && self.program.is_none() {
            return Err("choose the program of Blender first".to_owned());
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (sender, receiver) = channel();
        let (program, folder, wake) =
            (self.program.clone(), self.folder.clone(), self.wake.clone());
        // Blender names its files itself. Others are known by their place.
        let id = file.clone().unwrap_or_else(|| {
            if is_blend(&name) {
                String::new()
            } else {
                format!("path-{}", &hash(path.to_string_lossy().as_bytes())[..32])
            }
        });
        std::thread::spawn(move || {
            let _ = sender.send(load(&path, &id, program.as_deref(), folder.as_deref()));
            wake();
        });
        self.job = Some(Job { link, file, name, receiver });
        Ok(())
    }

    /// The file that was read, once it is.
    pub(crate) fn finished(&mut self) -> Option<Loaded> {
        let result = match self.job.as_ref()?.receiver.try_recv() {
            Ok(result) => result.map(|(package, sum)| (Arc::new(package), sum)),
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("it could not be read".to_owned()),
        };
        let Job { link, file, name, .. } = self.job.take()?;
        Some(Loaded { link, file, name, result })
    }

    /// Looks at what changed. Files that shall be read without asking are read, unless `skip`
    /// says that another program has them open and takes care of them.
    pub fn update(&mut self, bus: &CommandBus, scene_file: Option<&Path>, skip: &[String]) {
        let sources = || {
            let links = bus.scene().links();
            links.filter_map(|(id, l)| Some((id, &*l.link, l.link.source.as_ref()?)))
        };
        if self.edits != Some(bus.edits()) {
            self.edits = Some(bus.edits());
            let mut paths: Vec<_> = sources().filter_map(|(.., s)| place(s, scene_file)).collect();
            paths.sort();
            paths.dedup();
            self.seen.retain(|path, _| paths.contains(path));
            self.watch.set(paths);
        }
        while let Some((path, sum)) = self.watch.take() {
            if let Some(sum) = &sum {
                self.first.entry(path.clone()).or_insert_with(|| sum.clone());
            }
            self.seen.insert(path, sum);
        }
        if self.job.is_some() || bus.is_playing() {
            return;
        }
        // Only files beside the scene: a scene from elsewhere must not make this program read
        // whatever it likes.
        let next = sources().find_map(|(id, link, source)| {
            let is_wanted = source.automatic
                && is_inside(&source.path)
                && self.state(link, scene_file) == FileState::Changed
                && !skip.contains(&link.file);
            let now = self.seen.get(&place(source, scene_file)?)?.clone()?;
            (is_wanted && self.tried.get(&id) != Some(&now)).then_some((id, now))
        });
        if let Some((id, now)) = next {
            self.tried.insert(id, now);
            // The state goes on saying that the file changed.
            let _ = self.reload(bus.scene(), id, scene_file);
        }
    }
}
