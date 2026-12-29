//! macOS and iOS. Their players can only be compiled with Apple's tools.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::BuildTarget;
use crate::archive::pack;
use crate::export::{CONTENT, ExportConfig, ExportError, Job, doing};
use crate::player::{Compiler, source};
use crate::targets::copy_all;
use crate::targets::desktop::zigbuild;

const MAC_INFO: &str = include_str!("../../templates/mac.Info.plist");
const IOS_INFO: &str = include_str!("../../templates/ios/Info.plist");
const IOS_PROJECT: &str = include_str!("../../templates/ios/project.pbxproj");
const IOS_SCRIPT: &str = include_str!("../../templates/ios/add-player.sh");

/// Titles and app ids were checked, so they need no escaping. Apple wants `-` instead of `_`.
fn fill(template: &str, config: &ExportConfig) -> String {
    template
        .replace("{{title}}", &config.title)
        .replace("{{bundle_id}}", &config.app_id.replace('_', "-"))
        .replace("{{version}}", &config.version)
        .replace("{{features}}", if config.telemetry { "--features telemetry" } else { "" })
}

const PLAYER: &str = "player";

pub fn compile_mac(job: &Compiler<'_>, to: &Path) -> Result<(), ExportError> {
    const UNIVERSAL: &str = "universal2-apple-darwin";
    let built = |triple: &str| job.build.join(triple).join(job.profile()).join("aether_runtime");
    let build = |mut command: Command, triple: &str| {
        command.args(["--bin", "aether_runtime", "--target", triple]).args(job.options());
        job.run(command.env("MACOSX_DEPLOYMENT_TARGET", "11.0"))
    };
    if cfg!(target_os = "macos") {
        // Apple's own linker finds Apple's libraries. Zig's does not.
        let mut join = Command::new("lipo");
        join.arg("-create").arg("-output").arg(to.join(PLAYER));
        for triple in BuildTarget::MacOsUniversal.triples() {
            let mut command = job.cargo("cargo")?;
            command.arg("build");
            build(command, triple)?;
            join.arg(built(triple));
        }
        return job.run(&mut join);
    }
    build(zigbuild(job)?, UNIVERSAL)?;
    let copied = std::fs::copy(built(UNIVERSAL), to.join(PLAYER));
    copied.map(drop).map_err(doing("The player cannot be copied"))
}

pub fn assemble_mac(job: &Job<'_>, player: &Path) -> Result<PathBuf, ExportError> {
    let title = &job.config.title;
    let content = job.out.join(CONTENT);
    let app = content.join(format!("{title}.app"));
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(app.join("Contents/MacOS"))?;
        std::fs::create_dir_all(app.join("Contents/Resources"))?;
        std::fs::copy(player.join(PLAYER), app.join("Contents/MacOS").join(title))?;
        std::fs::write(app.join("Contents/Info.plist"), fill(MAC_INFO, job.config))?;
        std::fs::write(app.join("Contents/Resources/game.aetherpak"), &job.pak)
    };
    write().map_err(doing("The app cannot be written"))?;
    if cfg!(target_os = "macos") {
        // This signature is only good for tests: other people's Macs will warn about the app.
        let mut command = Command::new("codesign");
        command.args(["--force", "--sign", "-"]).arg(&app);
        job.watcher.run("Signing the app", &mut command)?;
    } else {
        // The player itself has one, which Macs with Apple processors insist on.
        job.watcher.say("The app is not signed. Macs will ask before they open it");
    }
    let name = format!("{title} {} macos.zip", job.config.version);
    let artifact = job.out.join(name.replace(' ', "-"));
    let program = format!("{title}.app/Contents/MacOS/{title}");
    pack(&content, "", &[&program], &artifact).map_err(doing("The archive cannot be written"))?;
    Ok(artifact)
}

/// The names that Xcode has for phones and for their simulator.
const IOS: [(&str, &str); 2] =
    [("iphoneos", "aarch64-apple-ios"), ("iphonesimulator", "aarch64-apple-ios-sim")];

/// Only for releases, on a Mac. Otherwise Xcode compiles the player.
pub fn compile_ios(job: &Compiler<'_>, to: &Path) -> Result<(), ExportError> {
    for (sdk, triple) in IOS {
        let mut command = job.cargo("cargo")?;
        command.args(["build", "--bin", "aether_runtime", "--target", triple]).args(job.options());
        job.run(&mut command)?;
        let built = job.build.join(triple).join(job.profile()).join("aether_runtime");
        let copy = || {
            std::fs::create_dir_all(to.join(sdk))?;
            std::fs::copy(built, to.join(sdk).join(PLAYER))
        };
        copy().map_err(doing("The player cannot be copied"))?;
    }
    Ok(())
}

/// Works on every computer; only building the project needs a Mac.
pub fn write_ios_project(job: &Job<'_>, player: Option<&Path>) -> Result<PathBuf, ExportError> {
    let folder = job.out.join(CONTENT);
    let source = source().unwrap_or_default();
    let source = serde_json::to_string(&source.to_string_lossy()).unwrap_or_default();
    let write = || -> std::io::Result<()> {
        let project = folder.join(format!("{}.xcodeproj", job.config.title));
        std::fs::create_dir_all(&project)?;
        let description = fill(IOS_PROJECT, job.config).replace("{{source}}", &source);
        std::fs::write(project.join("project.pbxproj"), description)?;
        std::fs::write(folder.join("Info.plist"), fill(IOS_INFO, job.config))?;
        std::fs::write(folder.join("add-player.sh"), fill(IOS_SCRIPT, job.config))?;
        std::fs::write(folder.join("game.aetherpak"), &job.pak)?;
        player.map_or(Ok(()), |player| copy_all(player, &folder.join("player")))
    };
    write().map_err(doing("The Xcode project cannot be written"))?;
    job.watcher.say("Open the project on a Mac with Xcode to build it");
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_filled_in() {
        let config =
            ExportConfig::new(crate::BuildTarget::IosProject, "Coin Hunt", Path::new("a.aether"));
        for template in [MAC_INFO, IOS_INFO, IOS_SCRIPT, IOS_PROJECT] {
            let text = fill(template, &config).replace("{{source}}", "\"/x\"");
            assert!(!text.contains("{{"), "{text}");
        }
        // Every object that the project refers to exists.
        let ids = |text: &str| -> Vec<String> {
            let parts = text.split(|c: char| !c.is_ascii_alphanumeric());
            parts.filter(|w| w.len() == 24 && w.starts_with("AE00")).map(str::to_owned).collect()
        };
        for id in ids(IOS_PROJECT) {
            assert!(IOS_PROJECT.contains(&format!("{id} = {{")), "{id}");
        }
        assert_eq!(
            IOS_PROJECT.matches(['{', '(']).count(),
            IOS_PROJECT.matches(['}', ')']).count()
        );
    }
}
