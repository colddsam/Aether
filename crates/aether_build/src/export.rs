//! Exports a game: prepares it, builds the player for a platform and packs both.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::time::Duration;

use aether_core::SceneDocument;
use aether_platform::process::{End, Process, Stream};
use serde::Serialize;
use thiserror::Error;

use crate::cook::{CookError, Cooked, cook};
use crate::{BuildTarget, Tools, targets};

/// The first build compiles everything, which takes minutes.
const LONGEST_BUILD: Duration = Duration::from_secs(60 * 60);
/// Lines of a failed program that are shown.
const LAST_LINES: usize = 25;

#[derive(Clone, Debug, PartialEq)]
pub struct ExportConfig {
    pub target: BuildTarget,
    /// The name of the game, and of its files.
    pub title: String,
    /// Such as `1.0`.
    pub version: String,
    /// Tells apps apart on phones, such as `com.example.coinhunt`.
    pub app_id: String,
    /// Where the finished game goes. Gets a folder for each platform.
    pub out: PathBuf,
    /// Remembers prepared assets for later exports, usually `.aether` next to the scene.
    pub cache: PathBuf,
    /// Builds a fast program. Otherwise it compiles faster and can be debugged.
    pub release: bool,
    /// Lets the game report frame times, memory and errors.
    pub telemetry: bool,
}

impl ExportConfig {
    /// Usual settings for a scene. `file` is where it is saved.
    pub fn new(target: BuildTarget, title: &str, file: &Path) -> Self {
        let folder = file.parent().unwrap_or(Path::new("."));
        let title = file_name(title);
        Self {
            target,
            app_id: format!("com.example.{}", identifier(&title)),
            title,
            version: "1.0".to_owned(),
            out: folder.join("export"),
            cache: folder.join(".aether"),
            release: true,
            telemetry: false,
        }
    }

    /// What is wrong with the settings, in words for the user.
    pub fn check(&self) -> Result<(), ExportError> {
        let invalid = |reason: &str| Err(ExportError::Invalid(reason.to_owned()));
        if self.title.is_empty() || self.title != file_name(&self.title) {
            return invalid(
                "the title has to work as a file name: use letters, digits, spaces, - and _",
            );
        }
        let is_number = |n: &str| n.len() <= 4 && n.parse::<u16>().is_ok();
        if self.version.split('.').count() > 3 || !self.version.split('.').all(is_number) {
            return invalid("the version has to be up to three numbers, such as 1.0");
        }
        let is_name = |part: &str| {
            part.starts_with(|c: char| c.is_ascii_lowercase())
                && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        };
        if self.app_id.split('.').count() < 2 || !self.app_id.split('.').all(is_name) {
            return invalid(
                "the app id has to look like com.example.game, in lower-case letters and digits",
            );
        }
        Ok(())
    }
}

/// Keeps what works in file names, shell commands and XML everywhere.
fn file_name(title: &str) -> String {
    let allowed = |c: char| if c.is_alphanumeric() || " -_".contains(c) { c } else { ' ' };
    let title: String = title.chars().map(allowed).collect();
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn identifier(title: &str) -> String {
    let mut name: String =
        title.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
    if !name.starts_with(|c: char| c.is_ascii_lowercase()) {
        name.insert_str(0, "game");
    }
    name
}

#[derive(Debug, Error)]
pub enum ExportError {
    #[error(transparent)]
    Cook(#[from] CookError),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Toolchain(String),
    #[error("{program} failed:\n{output}")]
    Tool { program: String, output: String },
    #[error("{program} took too long")]
    TimedOut { program: String },
    #[error("the export was cancelled")]
    Cancelled,
    #[error("{what}: {error}")]
    File { what: String, error: std::io::Error },
}

/// Explains a file error with what was being done.
pub(crate) fn doing(what: impl Into<String>) -> impl FnOnce(std::io::Error) -> ExportError {
    let what = what.into();
    move |error| ExportError::File { what, error }
}

/// A finished export.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Exported {
    pub target: BuildTarget,
    /// The file to give to players, or a folder for projects.
    pub artifact: PathBuf,
    /// Its size, or that of all files in it.
    pub bytes: u64,
    /// The same unpacked, ready to be started.
    pub folder: PathBuf,
    /// Assets that had to be prepared, and those that were ready.
    pub cooked: usize,
    pub reused: usize,
}

/// What every platform's builder works with.
pub(crate) struct Job<'a> {
    pub config: &'a ExportConfig,
    pub tools: Tools,
    pub pak: Vec<u8>,
    /// Aether's own source code.
    pub source: PathBuf,
    /// What cargo says about the source code.
    pub about: serde_json::Value,
    /// Where compiled code is kept.
    pub build: PathBuf,
    /// The empty folder for this platform.
    pub out: PathBuf,
    pub messages: &'a Sender<String>,
    pub cancel: &'a AtomicBool,
}

impl Job<'_> {
    pub fn say(&self, message: impl Into<String>) {
        // Nobody has to listen.
        let _ = self.messages.send(message.into());
    }

    pub fn program(&self, name: &str) -> Result<Command, ExportError> {
        let path = self.tools.program(name);
        path.map(Command::new)
            .ok_or_else(|| ExportError::Toolchain(format!("{name} is not installed")))
    }

    /// Cargo, or a program that is used like it.
    pub fn cargo(&self, program: &str) -> Result<Command, ExportError> {
        let mut command = self.program(program)?;
        command.current_dir(&self.source).env("CARGO_TARGET_DIR", &self.build);
        // The editor may itself have been started by cargo.
        for name in ["CARGO", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_MANIFEST_DIR"] {
            command.env_remove(name);
        }
        Ok(command)
    }

    /// Finds out where cargo keeps compiled code. Games get a folder of their own in there, so
    /// that they do not get in the way of other builds.
    fn ask_cargo(&mut self) -> Result<(), ExportError> {
        let mut command = self.cargo("cargo")?;
        command.env_remove("CARGO_TARGET_DIR").args(["metadata", "--format-version=1", "--locked"]);
        if let Some(folder) = std::env::var_os("CARGO_TARGET_DIR") {
            command.env("CARGO_TARGET_DIR", folder);
        }
        let mut answer = String::new();
        let mut errors = String::new();
        let process = Process::start(&mut command).map_err(doing("cargo cannot be started"))?;
        let end = process.follow(LONGEST_BUILD, self.cancel, |stream, line| match stream {
            Stream::Out => answer += line,
            Stream::Err => errors += &format!("{line}\n"),
        });
        if end == End::Cancelled {
            return Err(ExportError::Cancelled);
        }
        self.about = serde_json::from_str(&answer)
            .map_err(|_| ExportError::Tool { program: "cargo metadata".into(), output: errors })?;
        let folder = self.about["target_directory"].as_str().unwrap_or_default();
        self.build = Path::new(folder).join("export");
        Ok(())
    }

    /// Options that all builds share.
    pub fn options(&self) -> Vec<&str> {
        let mut options = vec!["-p", "aether_runtime", "--locked"];
        if self.config.release {
            options.push("--release");
        }
        if self.config.telemetry {
            options.extend(["--features", "telemetry"]);
        }
        options
    }

    pub fn profile(&self) -> &'static str {
        if self.config.release { "release" } else { "debug" }
    }

    /// Runs a program and passes on what it prints.
    pub fn run(&self, name: &str, command: &mut Command) -> Result<(), ExportError> {
        let process =
            Process::start(command).map_err(doing(format!("{name} cannot be started")))?;
        let mut last = std::collections::VecDeque::with_capacity(LAST_LINES);
        let end = process.follow(LONGEST_BUILD, self.cancel, |_, line| {
            if last.len() == LAST_LINES {
                last.pop_front();
            }
            last.push_back(line.to_owned());
            self.say(line);
        });
        match end {
            End::Exited(status) if status.success() => Ok(()),
            End::Exited(_) => Err(ExportError::Tool {
                program: name.to_owned(),
                output: last.into_iter().collect::<Vec<_>>().join("\n"),
            }),
            End::TimedOut => Err(ExportError::TimedOut { program: name.to_owned() }),
            End::Cancelled => Err(ExportError::Cancelled),
        }
    }
}

/// Aether's source code. The player is compiled from it.
fn source() -> Result<PathBuf, ExportError> {
    let built_from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let chosen = std::env::var_os("AETHER_SOURCE").map(PathBuf::from).unwrap_or(built_from);
    if !chosen.join("apps/aether_runtime/Cargo.toml").is_file() {
        return Err(ExportError::Toolchain(format!(
            "exports need Aether's source code, which is not in {}. Set AETHER_SOURCE to its \
             folder.",
            chosen.display()
        )));
    }
    // Some tools cannot handle the form that Windows gives absolute paths.
    std::path::absolute(&chosen).map_err(doing("The source folder cannot be read"))
}

/// Exports a scene. This takes long, so it should run on a thread of its own. `messages` hears
/// what is being done.
pub fn export(
    scene: SceneDocument,
    config: &ExportConfig,
    messages: &Sender<String>,
    cancel: &AtomicBool,
) -> Result<Exported, ExportError> {
    config.check()?;
    let tools = Tools::find();
    if let Some(problem) = crate::check_toolchain(config.target).problem() {
        return Err(ExportError::Toolchain(problem));
    }
    let source = source()?;
    let out = std::path::absolute(config.out.join(config.target.id()))
        .map_err(doing("The export folder cannot be used"))?;
    let Cooked { pak, made, reused } =
        cook(scene, &config.title, &config.cache.join("cook"), messages, cancel)?;
    let about = serde_json::Value::Null;
    let build = PathBuf::new();
    let mut job = Job { config, tools, pak, source, about, build, out, messages, cancel };
    job.ask_cargo()?;
    empty(&job.out)?;
    let artifact = match config.target {
        BuildTarget::WindowsX64 | BuildTarget::LinuxX64 | BuildTarget::LinuxArm64 => {
            targets::desktop::build(&job)
        }
        BuildTarget::MacOsUniversal => targets::apple::build_mac(&job),
        BuildTarget::WebWasm => targets::web::build(&job),
        BuildTarget::AndroidApk => targets::android::build(&job),
        BuildTarget::IosProject => targets::apple::write_ios_project(&job),
    }?;
    let bytes = size(&artifact).map_err(doing("The finished game cannot be read"))?;
    let (cooked, reused) = (made.len(), reused.len());
    Ok(Exported {
        target: config.target,
        artifact,
        bytes,
        folder: job.out.join(CONTENT),
        cooked,
        reused,
    })
}

/// The folder with the unpacked game.
pub(crate) const CONTENT: &str = "game";
/// Marks folders that may be emptied.
const MARKER: &str = ".aether-export";

/// Removes an earlier export, but never a folder with something else in it.
fn empty(folder: &Path) -> Result<(), ExportError> {
    let failed = || doing(format!("{} cannot be used", folder.display()));
    if folder.exists() {
        let has_content = std::fs::read_dir(folder).map_err(failed())?.next().is_some();
        if has_content && !folder.join(MARKER).is_file() {
            return Err(ExportError::Invalid(format!(
                "{} contains files that are not from an export. Choose another folder.",
                folder.display()
            )));
        }
        std::fs::remove_dir_all(folder).map_err(failed())?;
    }
    std::fs::create_dir_all(folder.join(CONTENT)).map_err(failed())?;
    std::fs::write(folder.join(MARKER), "").map_err(failed())
}

fn size(path: &Path) -> std::io::Result<u64> {
    let about = path.metadata()?;
    if !about.is_dir() {
        return Ok(about.len());
    }
    std::fs::read_dir(path)?.map(|entry| size(&entry?.path())).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_checked() {
        let good =
            ExportConfig::new(BuildTarget::WebWasm, "Coin <Hunt>: 2!", Path::new("a/b.aether"));
        assert_eq!(
            (good.title.as_str(), good.app_id.as_str()),
            ("Coin Hunt 2", "com.example.coinhunt2")
        );
        assert_eq!(good.out, Path::new("a/export"));
        good.check().unwrap();
        assert_eq!(identifier("2048"), "game2048");
        let changes: [fn(&mut ExportConfig); 7] = [
            |c| c.title = "../x".into(),
            |c| c.title.clear(),
            |c| c.version = "1.0-beta".into(),
            |c| c.version = "1.2.3.4".into(),
            |c| c.app_id = "game".into(),
            |c| c.app_id = "com.Example.game".into(),
            |c| c.app_id = "com..game".into(),
        ];
        for change in changes {
            let mut bad = good.clone();
            change(&mut bad);
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_folders_of_exports_are_emptied() {
        let folder = std::env::temp_dir().join(format!("aether-empty-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        empty(&folder).unwrap();
        std::fs::write(folder.join("old"), "").unwrap();
        empty(&folder).unwrap();
        assert!(!folder.join("old").exists() && folder.join(CONTENT).is_dir());
        std::fs::remove_file(folder.join(MARKER)).unwrap();
        assert!(empty(&folder).unwrap_err().to_string().contains("not from an export"));
        assert!(folder.join(CONTENT).is_dir());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
