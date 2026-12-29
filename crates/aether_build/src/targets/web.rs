//! Browsers: a page that loads the player and the game.

use std::path::{Path, PathBuf};

use crate::archive::pack;
use crate::export::{CONTENT, ExportError, Job, doing};
use crate::player::Compiler;
use crate::targets::copy_all;

const PAGE: &str = include_str!("../../templates/index.html");

pub fn compile(job: &Compiler<'_>, to: &Path) -> Result<(), ExportError> {
    let mut command = job.cargo("wasm-pack")?;
    // Without an update check, and with the version of `wasm-bindgen` that the project uses.
    command.arg("build").arg(job.source.join("apps/aether_runtime"));
    command.args(["--target", "web", "--no-typescript", "--no-pack", "--out-name", "player"]);
    command.arg(if job.release { "--release" } else { "--dev" });
    // `wasm-bindgen` needs to know which features the code uses.
    command.env("CARGO_PROFILE_RELEASE_STRIP", "debuginfo");
    command.arg("--out-dir").arg(to).args(["--", "--locked"]);
    if job.telemetry {
        command.args(["--features", "telemetry"]);
    }
    job.run(&mut command)?;
    // Meant for libraries that are developed in this folder.
    let _ = std::fs::remove_file(to.join(".gitignore"));
    Ok(())
}

pub fn assemble(job: &Job<'_>, player: &Path) -> Result<PathBuf, ExportError> {
    let content = job.out.join(CONTENT);
    let failed = |what: &str| doing(format!("{what} cannot be written"));
    copy_all(player, &content).map_err(failed("The player"))?;
    std::fs::write(content.join("game.aetherpak"), &job.pak).map_err(failed("The game"))?;
    std::fs::write(content.join("index.html"), page(&job.config.title, job.pak.len()))
        .map_err(failed("The page"))?;
    let name = format!("{} {} web.zip", job.config.title, job.config.version);
    let artifact = job.out.join(name.replace(' ', "-"));
    pack(&content, "", &[], &artifact).map_err(failed("The archive"))?;
    Ok(artifact)
}

/// Titles only contain letters, digits, spaces, `-` and `_`, so they need no escaping.
fn page(title: &str, pak_size: usize) -> String {
    PAGE.replace("{{title}}", title).replace("{{pak_size}}", &pak_size.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_page_is_filled_in() {
        let page = super::page("Coin Hunt", 1234);
        assert!(page.contains("<title>Coin Hunt</title>") && page.contains("1234"));
        assert!(!page.contains("{{"));
    }
}
