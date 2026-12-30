//! The program that plays exported games. Releases of Aether come with one for each platform, so
//! that exports need nothing else. Where these are missing, it is compiled from Aether's source.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use aether_platform::process::{End, Process, Stream};
use serde_json::{Value, json};

use crate::export::{LONGEST_BUILD, Watcher, doing};
use crate::{BuildTarget, ExportConfig, ExportError, Tools, targets};

/// Tells which version of Aether the players in a folder are for.
const ABOUT: &str = "players.json";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where a kind of player lies among those of a release.
fn place(target: BuildTarget, telemetry: bool) -> PathBuf {
    Path::new(if telemetry { "test" } else { "game" }).join(target.player().id())
}

/// The players that came with this copy of Aether: next to the program, or where
/// `AETHER_PLAYERS` says.
pub(crate) fn find_ready() -> Option<PathBuf> {
    let chosen = std::env::var_os("AETHER_PLAYERS").map(PathBuf::from);
    let folder =
        chosen.or_else(|| Some(std::env::current_exe().ok()?.with_file_name("players")))?;
    let about: Value = serde_json::from_slice(&std::fs::read(folder.join(ABOUT)).ok()?).ok()?;
    // Another version may not understand the games of this one.
    (about["version"] == VERSION).then_some(folder)
}

impl Tools {
    /// The ready-made player for a platform.
    pub fn player(&self, target: BuildTarget, telemetry: bool) -> Option<PathBuf> {
        let folder = self.players.as_ref()?.join(place(target, telemetry));
        folder.is_dir().then_some(folder)
    }
}

/// Aether's source code.
pub(crate) fn source() -> Option<PathBuf> {
    let built_from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let chosen = std::env::var_os("AETHER_SOURCE").map(PathBuf::from).unwrap_or(built_from);
    // Some tools cannot handle the form that Windows gives absolute paths.
    let source = std::path::absolute(chosen).ok()?;
    source.join("apps/aether_runtime/Cargo.toml").is_file().then_some(source)
}

/// What compiles a player.
pub(crate) struct Compiler<'a> {
    pub tools: &'a Tools,
    pub source: PathBuf,
    /// What cargo says about the source code.
    pub about: Value,
    /// Where compiled code is kept.
    pub build: PathBuf,
    pub release: bool,
    pub telemetry: bool,
    pub watcher: Watcher<'a>,
}

impl<'a> Compiler<'a> {
    fn new(tools: &'a Tools, watcher: Watcher<'a>) -> Result<Self, ExportError> {
        let source = source().ok_or_else(|| {
            ExportError::Toolchain(
                "Aether's source code was not found. Set AETHER_SOURCE to its folder.".to_owned(),
            )
        })?;
        let (about, build) = (Value::Null, PathBuf::new());
        let mut new =
            Self { tools, source, about, build, release: true, telemetry: false, watcher };
        new.ask_cargo()?;
        Ok(new)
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

    /// Finds out where cargo keeps compiled code. Players get a folder of their own in there, so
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
        let end = process.follow(LONGEST_BUILD, self.watcher.cancel, |stream, line| match stream {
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
        if self.release {
            options.push("--release");
        }
        if self.telemetry {
            options.extend(["--features", "telemetry"]);
        }
        options
    }

    pub fn profile(&self) -> &'static str {
        if self.release { "release" } else { "debug" }
    }

    pub fn run(&self, command: &mut Command) -> Result<(), ExportError> {
        self.watcher.run("The build of the player", command)
    }

    fn compile(&self, target: BuildTarget, to: &Path) -> Result<(), ExportError> {
        let failed = || doing(format!("{} cannot be used", to.display()));
        if to.exists() {
            std::fs::remove_dir_all(to).map_err(failed())?;
        }
        std::fs::create_dir_all(to).map_err(failed())?;
        self.watcher.say(format!("Building the player for {target}"));
        targets::compile(self, target, to)
    }
}

/// Compiles the player for one export. Returns the folder that it is in.
pub(crate) fn compile_here(
    config: &ExportConfig,
    tools: &Tools,
    watcher: Watcher<'_>,
) -> Result<PathBuf, ExportError> {
    let mut compiler = Compiler::new(tools, watcher)?;
    (compiler.release, compiler.telemetry) = (config.release, config.telemetry);
    let players = compiler.build.join("players").join(compiler.profile());
    let to = players.join(place(config.target, config.telemetry));
    compiler.compile(config.target, &to)?;
    Ok(to)
}

/// Compiles the players that a release of Aether comes with, and adds them to those in `out`.
pub fn build_players(
    targets: &[BuildTarget],
    out: &Path,
    messages: &Sender<String>,
    cancel: &AtomicBool,
) -> Result<(), ExportError> {
    let mut tools = Tools::find();
    tools.players = None;
    let out = std::path::absolute(out).map_err(doing("The folder cannot be used"))?;
    for &target in targets {
        if let Some(problem) = tools.status(target).problem() {
            return Err(ExportError::Toolchain(problem));
        }
    }
    let mut compiler = Compiler::new(&tools, Watcher { messages, cancel })?;
    for telemetry in [false, true] {
        compiler.telemetry = telemetry;
        for &target in targets {
            compiler.compile(target, &out.join(place(target, telemetry)))?;
        }
    }
    let about = json!({ "version": VERSION }).to_string();
    std::fs::write(out.join(ABOUT), about).map_err(doing("The players cannot be described"))
}
