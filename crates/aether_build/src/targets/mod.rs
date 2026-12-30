//! The platforms that games can be exported to.

pub(crate) mod android;
pub(crate) mod apple;
pub(crate) mod desktop;
pub(crate) mod web;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use aether_core::asset::BlockFormat;

use crate::ExportError;
use crate::export::Job;
use crate::player::Compiler;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BuildTarget {
    WindowsX64,
    LinuxX64,
    LinuxArm64,
    MacOsUniversal,
    WebWasm,
    AndroidApk,
    AndroidAab,
    IosProject,
}

impl BuildTarget {
    pub const ALL: [Self; 8] = [
        Self::WindowsX64,
        Self::LinuxX64,
        Self::LinuxArm64,
        Self::MacOsUniversal,
        Self::WebWasm,
        Self::AndroidApk,
        Self::AndroidAab,
        Self::IosProject,
    ];

    /// What the command line and agents call it.
    pub const fn id(self) -> &'static str {
        match self {
            Self::WindowsX64 => "windows-x64",
            Self::LinuxX64 => "linux-x64",
            Self::LinuxArm64 => "linux-arm64",
            Self::MacOsUniversal => "macos-universal",
            Self::WebWasm => "web-wasm",
            Self::AndroidApk => "android-apk",
            Self::AndroidAab => "android-aab",
            Self::IosProject => "ios-project",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::WindowsX64 => "Windows",
            Self::LinuxX64 => "Linux",
            Self::LinuxArm64 => "Linux (ARM)",
            Self::MacOsUniversal => "macOS",
            Self::WebWasm => "Web",
            Self::AndroidApk => "Android",
            Self::AndroidAab => "Android (Google Play)",
            Self::IosProject => "iOS project",
        }
    }

    /// What the export consists of.
    pub const fn result(self) -> &'static str {
        match self {
            Self::WindowsX64 => "a .zip with the game for 64-bit PCs",
            Self::LinuxX64 => "a .tar.gz for 64-bit PCs with glibc 2.28 or later",
            Self::LinuxArm64 => "a .tar.gz for 64-bit ARM computers with glibc 2.28 or later",
            Self::MacOsUniversal => "an .app for Apple and Intel processors",
            Self::WebWasm => "a folder for a web server, and the same as a .zip",
            Self::AndroidApk => "an .apk for ARM and x86 devices, signed with your own key",
            Self::AndroidAab => "an .aab to upload to Google Play, signed with your own key",
            Self::IosProject => "an Xcode project that a Mac can build",
        }
    }

    /// How the graphics devices of the platform like their images. Phones have ASTC, computers BC7,
    /// and web games mostly run on computers. Where it is missing, games unpack the images.
    pub const fn textures(self) -> BlockFormat {
        match self {
            Self::AndroidApk | Self::AndroidAab | Self::IosProject => BlockFormat::Astc,
            _ => BlockFormat::Bc7,
        }
    }

    /// The target whose player this one uses. Both kinds of Android apps contain the same program.
    pub(crate) const fn player(self) -> Self {
        match self {
            Self::AndroidAab => Self::AndroidApk,
            other => other,
        }
    }

    /// The names that Rust has for the platform.
    pub const fn triples(self) -> &'static [&'static str] {
        match self {
            Self::WindowsX64 if cfg!(windows) => &["x86_64-pc-windows-msvc"],
            Self::WindowsX64 => &["x86_64-pc-windows-gnu"],
            Self::LinuxX64 => &["x86_64-unknown-linux-gnu"],
            Self::LinuxArm64 => &["aarch64-unknown-linux-gnu"],
            Self::MacOsUniversal => &["aarch64-apple-darwin", "x86_64-apple-darwin"],
            Self::WebWasm => &["wasm32-unknown-unknown"],
            Self::AndroidApk | Self::AndroidAab => {
                &["aarch64-linux-android", "x86_64-linux-android"]
            }
            Self::IosProject => &["aarch64-apple-ios", "aarch64-apple-ios-sim"],
        }
    }
}

impl std::fmt::Display for BuildTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Compiles a player into a folder. Its files are named the same for every game.
pub(crate) fn compile(
    compiler: &Compiler<'_>,
    target: BuildTarget,
    to: &Path,
) -> Result<(), ExportError> {
    match target {
        BuildTarget::WindowsX64 | BuildTarget::LinuxX64 | BuildTarget::LinuxArm64 => {
            desktop::compile(compiler, target, to)
        }
        BuildTarget::MacOsUniversal => apple::compile_mac(compiler, to),
        BuildTarget::WebWasm => web::compile(compiler, to),
        BuildTarget::AndroidApk | BuildTarget::AndroidAab => android::compile(compiler, to),
        BuildTarget::IosProject => apple::compile_ios(compiler, to),
    }
}

/// Makes a game from a player. Only an iOS project can do without one for now.
pub(crate) fn assemble(job: &Job<'_>, player: Option<&Path>) -> Result<PathBuf, ExportError> {
    if job.config.target == BuildTarget::IosProject {
        return apple::write_ios_project(job, player);
    }
    let missing = || ExportError::Toolchain("The player is missing".to_owned());
    let player = player.ok_or_else(missing)?;
    match job.config.target {
        BuildTarget::MacOsUniversal => apple::assemble_mac(job, player),
        BuildTarget::WebWasm => web::assemble(job, player),
        BuildTarget::AndroidApk | BuildTarget::AndroidAab => android::assemble(job, player),
        _ => desktop::assemble(job, player),
    }
}

/// Copies a player with its folders.
pub(crate) fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let place = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_all(&entry.path(), &place)?;
        } else {
            std::fs::copy(entry.path(), place)?;
        }
    }
    Ok(())
}
