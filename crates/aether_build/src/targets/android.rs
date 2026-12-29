//! Android: a small Gradle project around the player as a native library.

use std::path::{Path, PathBuf};

use crate::export::{CONTENT, ExportError, Job, doing};
use crate::tools::ANDROID_API;

/// Android 8, the first with the sound interface that the player uses.
const OLDEST_API: u32 = 26;
const PROCESSORS: [&str; 2] = ["arm64-v8a", "x86_64"];

const MANIFEST: &str = include_str!("../../templates/android/AndroidManifest.xml");
const BUILD: &str = include_str!("../../templates/android/build.gradle.kts");
const APP_BUILD: &str = include_str!("../../templates/android/app.build.gradle.kts");
const SETTINGS: &str = include_str!("../../templates/android/settings.gradle.kts");
const PROPERTIES: &str = include_str!("../../templates/android/gradle.properties");

pub fn build(job: &Job<'_>) -> Result<PathBuf, ExportError> {
    let missing = |what: &str| ExportError::Toolchain(format!("{what} is not installed"));
    let sdk = job.tools.android_sdk.as_ref().ok_or_else(|| missing("the Android SDK"))?;
    let ndk = job.tools.android_ndk().ok_or_else(|| missing("the Android NDK"))?;
    let project = job.out.join(CONTENT);
    write_project(job, &project).map_err(doing("The Android project cannot be written"))?;

    let mut command = job.cargo("cargo-ndk")?;
    command.arg("ndk").args(PROCESSORS.iter().flat_map(|p| ["-t", *p]));
    command.args(["-P", &OLDEST_API.to_string(), "-o"]).arg(project.join("app/src/main/jniLibs"));
    command.args(["build", "--lib"]).args(job.options());
    // Set by cargo itself for its subcommands.
    command.env("CARGO", job.cargo("cargo")?.get_program());
    command.env("ANDROID_NDK_HOME", &ndk).env("ANDROID_HOME", sdk);
    // Newer devices load memory in pages of 16 KB.
    command.env("RUSTFLAGS", "-C link-arg=-Wl,-z,max-page-size=16384");
    job.say("Building the player for Android");
    job.run("The build of the player", &mut command)?;

    let mut command = job.program("gradle")?;
    // A daemon would stay behind.
    command.args(["--no-daemon", "--console=plain", "assembleRelease"]);
    command.current_dir(&project).env("ANDROID_HOME", sdk).env_remove("ANDROID_SDK_ROOT");
    job.say("Building the app");
    job.run("The build of the app", &mut command)?;
    let built = project.join("app/build/outputs/apk/release/app-release.apk");
    let name = format!("{} {}.apk", job.config.title, job.config.version);
    let artifact = job.out.join(name.replace(' ', "-"));
    std::fs::copy(built, &artifact).map_err(doing("The finished app cannot be copied"))?;
    Ok(artifact)
}

fn write_project(job: &Job<'_>, project: &Path) -> std::io::Result<()> {
    let fill = |text: &str| {
        text.replace("{{title}}", &job.config.title)
            .replace("{{app_id}}", &job.config.app_id)
            .replace("{{version}}", &job.config.version)
            .replace("{{version_code}}", &version_code(&job.config.version).to_string())
            .replace("{{oldest_api}}", &OLDEST_API.to_string())
            .replace("{{api}}", &ANDROID_API.to_string())
    };
    let main = project.join("app/src/main");
    std::fs::create_dir_all(main.join("assets"))?;
    std::fs::write(project.join("settings.gradle.kts"), fill(SETTINGS))?;
    std::fs::write(project.join("build.gradle.kts"), fill(BUILD))?;
    std::fs::write(project.join("gradle.properties"), PROPERTIES)?;
    std::fs::write(project.join("app/build.gradle.kts"), fill(APP_BUILD))?;
    std::fs::write(main.join("AndroidManifest.xml"), fill(MANIFEST))?;
    std::fs::write(main.join("assets/game.aetherpak"), &job.pak)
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
