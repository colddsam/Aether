//! Android: an app around the player as a native library, or an app bundle that Google Play makes
//! such apps from.

use std::path::{Path, PathBuf};

use crate::BuildTarget;
use crate::apk::{self, App, Identity};
use crate::export::{CONTENT, ExportError, Job, doing};
use crate::player::Compiler;
use crate::tools::{ANDROID_API, identity_file};

/// Android 8, the first with the sound interface that the player uses.
const OLDEST_API: u32 = 26;
const PROCESSORS: [&str; 2] = ["arm64-v8a", "x86_64"];
const LIBRARY: &str = "libaether_player.so";

pub fn compile(job: &Compiler<'_>, to: &Path) -> Result<(), ExportError> {
    let missing = || ExportError::Toolchain("The Android NDK is not installed".to_owned());
    let ndk = job.tools.android_ndk().ok_or_else(missing)?;
    let mut command = job.cargo("cargo-ndk")?;
    command.arg("ndk").args(PROCESSORS.iter().flat_map(|p| ["-t", *p]));
    command.args(["-P", &OLDEST_API.to_string(), "-o"]).arg(to.join("lib"));
    command.args(["build", "--lib"]).args(job.options());
    // Set by cargo itself for its subcommands.
    command.env("CARGO", job.cargo("cargo")?.get_program());
    command.env("ANDROID_NDK_HOME", &ndk);
    // Newer devices load memory in pages of 16 KB.
    command.env("RUSTFLAGS", "-C link-arg=-Wl,-z,max-page-size=16384");
    job.run(&mut command)
}

pub fn assemble(job: &Job<'_>, player: &Path) -> Result<PathBuf, ExportError> {
    let config = job.config;
    let failed = |e: Box<dyn std::error::Error + Send + Sync>| {
        ExportError::Invalid(format!("The app cannot be put together: {e}"))
    };
    let key = identity_file().ok_or_else(|| {
        ExportError::Toolchain("This user account has no folder for the signing key".to_owned())
    })?;
    if !key.is_file() {
        job.watcher.say(format!(
            "Creating your key for Android apps: {}. Keep a copy: without it, you cannot publish \
             updates of your apps",
            key.display()
        ));
    }
    let identity = Identity::load(&key).map_err(failed)?;
    let files = PROCESSORS.map(|p| {
        let name = format!("lib/{p}/{LIBRARY}");
        let file = player.join(&name);
        (name, file)
    });
    let libraries: Vec<_> = files.iter().map(|(n, f)| (n.clone(), f.as_path())).collect();
    let app = App {
        title: &config.title,
        id: &config.app_id,
        version: &config.version,
        version_code: version_code(&config.version),
        oldest_api: OLDEST_API,
        api: ANDROID_API,
    };
    let (file, extension) = if config.target == BuildTarget::AndroidAab {
        (apk::bundle::build(&app, &libraries, &job.pak, &identity), "aab")
    } else {
        (apk::build(&app, &libraries, &job.pak, &identity), "apk")
    };
    let file = file.map_err(failed)?;
    let name = format!("{} {}.{extension}", config.title, config.version).replace(' ', "-");
    let artifact = job.out.join(&name);
    std::fs::write(&artifact, &file).map_err(doing("The app cannot be written"))?;
    // Other platforms have the unpacked game here.
    std::fs::copy(&artifact, job.out.join(CONTENT).join(name))
        .map_err(doing("The app cannot be copied"))?;
    Ok(artifact)
}

/// Android wants a number that grows with every version.
fn version_code(version: &str) -> u32 {
    let mut parts = version.split('.').map(|n| n.parse::<u32>().unwrap_or(0).min(999));
    let mut next = || parts.next().unwrap_or(0);
    (next() * 1_000_000 + next() * 1000 + next()).max(1)
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_become_growing_numbers() {
        let codes = ["0", "0.9", "1.0", "1.0.5", "1.2", "10"].map(super::version_code);
        assert!(codes.is_sorted_by(|a, b| a < b), "{codes:?}");
    }
}
