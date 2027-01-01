//! Finds the programs that exports need.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::BuildTarget;

/// Something that has to be installed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Tool {
    pub name: String,
    /// Where it is, or `None` if it is missing.
    pub found: Option<PathBuf>,
    /// The command that installs it.
    pub install: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolchainStatus {
    pub target: BuildTarget,
    pub tools: Vec<Tool>,
    /// Why this computer can never do it, whatever is installed.
    pub obstacle: Option<String>,
}

impl ToolchainStatus {
    pub fn is_ready(&self) -> bool {
        self.obstacle.is_none() && self.missing().next().is_none()
    }

    pub fn missing(&self) -> impl Iterator<Item = &Tool> {
        self.tools.iter().filter(|t| t.found.is_none())
    }

    /// In words for the user, or `None` if everything is there.
    pub fn problem(&self) -> Option<String> {
        if let Some(obstacle) = &self.obstacle {
            return Some(obstacle.clone());
        }
        let missing: Vec<_> = self
            .missing()
            .map(|t| format!("{} is missing. Install it with: {}", t.name, t.install))
            .collect();
        (!missing.is_empty()).then(|| missing.join("\n"))
    }
}

/// Checks what is needed to export for a platform, and says how to install what is missing.
pub fn check_toolchain(target: BuildTarget) -> ToolchainStatus {
    Tools::find().status(target)
}

pub(crate) const LINUX_GLIBC: &str = "2.28";
const WASM_PACK: &str = "0.15.2";
const ZIGBUILD: &str = "0.25.1";
const CARGO_NDK: &str = "4.1.2";
pub(crate) const ANDROID_API: u32 = 36;
const ANDROID_NDK: &str = "28.2.13676358";

/// Where programs may be.
pub struct Tools {
    folders: Vec<PathBuf>,
    /// The players that came with this copy of Aether.
    pub(crate) players: Option<PathBuf>,
    /// Libraries of the Rust compiler, one folder per platform.
    rust_libraries: Option<PathBuf>,
    pub android_sdk: Option<PathBuf>,
    /// Where tools are that were unpacked for Aether alone.
    pub aether_tools: Option<PathBuf>,
}

impl Tools {
    pub fn find() -> Self {
        let mut folders: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        let home = std::env::home_dir();
        folders.extend(home.iter().map(|h| h.join(".cargo/bin")));
        let data = data_folder(home.as_deref());
        let aether_tools = data.as_ref().map(|d| d.join("aether-tools"));
        for tool in ["zig", "qemu"] {
            folders.extend(aether_tools.iter().map(|t| t.join(tool)));
        }
        let variable = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_dir());
        let android_sdk =
            variable("ANDROID_HOME").or_else(|| variable("ANDROID_SDK_ROOT")).or_else(|| {
                let usual = if cfg!(target_os = "macos") {
                    home.as_ref()?.join("Library/Android/sdk")
                } else {
                    data.as_ref()?.join("Android").join(if cfg!(windows) { "Sdk" } else { "sdk" })
                };
                usual.is_dir().then_some(usual)
            });
        let players = crate::player::find_ready();
        let mut tools = Self { folders, players, rust_libraries: None, android_sdk, aether_tools };
        tools.rust_libraries = tools.program("rustc").and_then(|rustc| {
            let mut command = Command::new(rustc);
            command.args(["--print", "sysroot"]);
            quiet(&mut command);
            let output = command.output().ok()?;
            let folder = String::from_utf8(output.stdout).ok()?;
            Some(Path::new(folder.trim()).join("lib/rustlib"))
        });
        tools
    }

    pub fn program(&self, name: &str) -> Option<PathBuf> {
        let extensions: &[&str] = if cfg!(windows) { &["exe", "bat", "cmd"] } else { &[""] };
        self.folders.iter().find_map(|folder| {
            let path = folder.join(name);
            extensions.iter().map(|e| path.with_added_extension(e)).find(|p| p.is_file())
        })
    }

    fn rust_target(&self, triple: &str) -> Option<PathBuf> {
        let path = self.rust_libraries.as_ref()?.join(triple);
        path.join("lib").is_dir().then_some(path)
    }

    /// The newest NDK of the SDK.
    pub fn android_ndk(&self) -> Option<PathBuf> {
        let chosen = std::env::var_os("ANDROID_NDK_HOME").map(PathBuf::from);
        if let Some(path) = chosen.filter(|p| p.is_dir()) {
            return Some(path);
        }
        let folder = self.android_sdk.as_ref()?.join("ndk");
        let numbers = |path: &PathBuf| -> Vec<u32> {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            name.split('.').filter_map(|n| n.parse().ok()).collect()
        };
        let folders = std::fs::read_dir(folder).ok()?.filter_map(|e| Some(e.ok()?.path()));
        folders.filter(|p| p.join("toolchains").is_dir()).max_by_key(numbers)
    }

    pub fn status(&self, target: BuildTarget) -> ToolchainStatus {
        use BuildTarget::*;
        // Both kinds, because games are tested with the other one.
        if [false, true].iter().all(|&telemetry| self.player(target, telemetry).is_some()) {
            return ToolchainStatus { target, tools: Vec::new(), obstacle: None };
        }
        if crate::player::source().is_none() {
            let obstacle = format!(
                "This copy of Aether has no player for {target}. Another release may have it."
            );
            return ToolchainStatus { target, tools: Vec::new(), obstacle: Some(obstacle) };
        }
        let program = |name: &str, install: &str| Tool {
            name: name.to_owned(),
            found: self.program(name),
            install: install.to_owned(),
        };
        let crate_ = |name: &str, version: &str| {
            program(name, &format!("cargo install --locked {name}@{version}"))
        };
        let zig = || {
            program(
                "zig",
                if cfg!(windows) {
                    "winget install -e --id zig.zig"
                } else if cfg!(target_os = "macos") {
                    "brew install zig"
                } else {
                    "pipx install ziglang && pipx ensurepath"
                },
            )
        };
        let mut tools = vec![program("cargo", "winget install -e --id Rustlang.Rustup")];
        if !cfg!(windows) {
            tools[0].install = "curl --proto =https -sSf https://sh.rustup.rs | sh".to_owned();
        }
        if target != IosProject {
            tools.extend(target.triples().iter().map(|triple| Tool {
                name: format!("Rust for {triple}"),
                found: self.rust_target(triple),
                install: format!("rustup target add {triple}"),
            }));
        }
        let mut obstacle = None;
        match target {
            WindowsX64 if cfg!(windows) => {}
            WindowsX64 | LinuxX64 | LinuxArm64 => {
                tools.extend([crate_("cargo-zigbuild", ZIGBUILD), zig()]);
            }
            // Xcode's tools link it.
            MacOsUniversal if cfg!(target_os = "macos") => {}
            MacOsUniversal => {
                tools.extend([crate_("cargo-zigbuild", ZIGBUILD), zig()]);
                if std::env::var_os("SDKROOT").is_none() {
                    obstacle = Some(
                        "The player for macOS can only be compiled on a Mac. Released copies of \
                         Aether come with it."
                            .to_owned(),
                    );
                }
            }
            WebWasm => tools.push(crate_("wasm-pack", WASM_PACK)),
            AndroidApk | AndroidAab => {
                tools.extend([
                    crate_("cargo-ndk", CARGO_NDK),
                    Tool {
                        name: "Android NDK".to_owned(),
                        found: self.android_ndk(),
                        install: format!("sdkmanager ndk/{ANDROID_NDK}"),
                    },
                ]);
            }
            IosProject => {}
        }
        ToolchainStatus { target, tools, obstacle }
    }
}

/// The key that this user signs Android apps with. It is not among the tools, because those can be
/// removed.
pub(crate) fn identity_file() -> Option<PathBuf> {
    let chosen = std::env::var_os("AETHER_ANDROID_KEY").map(PathBuf::from);
    chosen.or_else(|| Some(user_folder()?.join("android-signing-key.pem")))
}

/// Where Aether keeps what belongs to this user and to no project.
pub fn user_folder() -> Option<PathBuf> {
    Some(data_folder(std::env::home_dir().as_deref())?.join("Aether"))
}

fn data_folder(home: Option<&Path>) -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    }
    Some(home?.join(if cfg!(target_os = "macos") { "Library" } else { ".local/share" }))
}

/// Keeps Windows from opening a console.
fn quiet(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_tools_come_with_a_command() {
        let nothing = Tools {
            folders: Vec::new(),
            players: None,
            rust_libraries: None,
            android_sdk: None,
            aether_tools: None,
        };
        for target in BuildTarget::ALL {
            let status = nothing.status(target);
            assert!(!status.is_ready());
            for tool in status.missing() {
                assert!(!tool.install.is_empty() && !tool.install.contains('\n'), "{tool:?}");
            }
            assert!(status.problem().is_some());
        }
        let all = nothing.status(BuildTarget::AndroidApk).problem().unwrap();
        for part in ["cargo-ndk@", "rustup target add aarch64-l"] {
            assert!(all.contains(part), "{part} in {all}");
        }
        // Some computers name one in their settings, such as those of GitHub.
        let has_ndk = std::env::var_os("ANDROID_NDK_HOME").is_some();
        assert!(has_ndk || all.contains("sdkmanager ndk/"), "{all}");
    }

    #[test]
    fn ready_made_players_need_no_tools() {
        let folder = std::env::temp_dir().join(format!("aether-players-{}", std::process::id()));
        for kind in ["game", "test"] {
            std::fs::create_dir_all(folder.join(kind).join("android-apk")).unwrap();
        }
        let tools = Tools {
            folders: Vec::new(),
            players: Some(folder.clone()),
            rust_libraries: None,
            android_sdk: None,
            aether_tools: None,
        };
        assert!(tools.status(BuildTarget::AndroidApk).is_ready());
        // App bundles contain the same program.
        assert!(tools.status(BuildTarget::AndroidAab).is_ready());
        assert!(!tools.status(BuildTarget::WindowsX64).is_ready());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn installed_tools_are_found() {
        let folder = std::env::temp_dir().join(format!("aether-tools-{}", std::process::id()));
        let ndk = |version: &str| folder.join("sdk/ndk").join(version).join("toolchains");
        for version in ["9.2.1", "28.2.13676358", "27.1.0"] {
            std::fs::create_dir_all(ndk(version)).unwrap();
        }
        let name = if cfg!(windows) { "zig.exe" } else { "zig" };
        std::fs::write(folder.join(name), "").unwrap();
        let tools = Tools {
            folders: vec!["does not exist".into(), folder.clone()],
            players: None,
            rust_libraries: None,
            android_sdk: Some(folder.join("sdk")),
            aether_tools: None,
        };
        assert_eq!(tools.program("zig"), Some(folder.join(name)));
        assert_eq!(tools.program("zag"), None);
        if std::env::var_os("ANDROID_NDK_HOME").is_none() {
            assert_eq!(tools.android_ndk().as_deref(), ndk("28.2.13676358").parent());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn this_computer_can_build_for_itself() {
        // The tests were compiled here, so all of it exists.
        let own = if cfg!(windows) { "x86_64-pc-windows-msvc" } else { return };
        assert!(Tools::find().rust_target(own).is_some());
        assert!(check_toolchain(BuildTarget::WindowsX64).is_ready());
    }
}
