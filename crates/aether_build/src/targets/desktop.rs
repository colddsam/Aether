//! Windows and Linux: the player with the game next to it.

use std::path::{Path, PathBuf};
use std::process::Command;

use aether_core::asset::pak::EXTENSION;

use crate::BuildTarget;
use crate::archive::pack;
use crate::export::{CONTENT, ExportError, Job, doing};
use crate::player::Compiler;
use crate::tools::LINUX_GLIBC;

const PLAYER: &str = "player";

const fn extension(target: BuildTarget) -> &'static str {
    if matches!(target, BuildTarget::WindowsX64) { ".exe" } else { "" }
}

pub fn compile(job: &Compiler<'_>, target: BuildTarget, to: &Path) -> Result<(), ExportError> {
    let triple = target.triples()[0];
    let is_windows = target == BuildTarget::WindowsX64;
    let is_native = is_windows && cfg!(windows);
    let mut command = if is_native {
        let mut command = job.cargo("cargo")?;
        command.arg("build");
        // Otherwise players would have to install a library of Microsoft's compiler.
        command
            .env("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS", "-C target-feature=+crt-static");
        command
    } else {
        zigbuild(job)?
    };
    // Old systems lack newer functions of the C library, so games ask for no more than this.
    let wanted = if is_windows { triple.to_owned() } else { format!("{triple}.{LINUX_GLIBC}") };
    command.args(["--bin", "aether_runtime", "--target", &wanted]).args(job.options());
    if !is_windows {
        command.args(alsa(job, triple)?);
    }
    job.run(&mut command)?;
    let extension = extension(target);
    let built = job.build.join(triple).join(job.profile());
    std::fs::copy(
        built.join(format!("aether_runtime{extension}")),
        to.join(format!("{PLAYER}{extension}")),
    )
    .map(drop)
    .map_err(doing("The player cannot be copied"))
}

pub fn assemble(job: &Job<'_>, player: &Path) -> Result<PathBuf, ExportError> {
    let target = job.config.target;
    let extension = extension(target);
    let title = &job.config.title;
    let program = format!("{title}{extension}");
    let content = job.out.join(CONTENT);
    let failed = |what: &str| doing(format!("{what} cannot be written"));
    std::fs::copy(player.join(format!("{PLAYER}{extension}")), content.join(&program))
        .map_err(failed("The player"))?;
    std::fs::write(content.join(format!("{title}.{EXTENSION}")), &job.pak)
        .map_err(failed("The game"))?;
    let ending = if extension.is_empty() { "tar.gz" } else { "zip" };
    let name = format!("{title} {} {}.{ending}", job.config.version, target.id());
    let artifact = job.out.join(name.replace(' ', "-"));
    pack(&content, title, &[&program], &artifact).map_err(failed("The archive"))?;
    Ok(artifact)
}

/// Cargo with Zig as the linker, which knows the libraries of other systems.
pub fn zigbuild(job: &Compiler<'_>) -> Result<Command, ExportError> {
    let mut command = job.cargo("cargo-zigbuild")?;
    command.arg("zigbuild");
    if let Some(zig) = job.tools.program("zig") {
        command.env("CARGO_ZIGBUILD_ZIG_PATH", zig);
    }
    Ok(command)
}

/// Linux games use the sound library of the player's computer. To link them, this makes a
/// library that has the same functions but does nothing, and returns the options that make cargo
/// use it instead of looking for a real one.
fn alsa(job: &Compiler<'_>, triple: &str) -> Result<Vec<String>, ExportError> {
    let folder = job.build.join("alsa").join(triple);
    let library = folder.join("libasound.so");
    let failed = || doing("The sound library cannot be prepared");
    if !library.is_file() {
        std::fs::create_dir_all(&folder).map_err(failed())?;
        let bindings = bindings(job)?;
        let functions = functions(&bindings);
        if functions.is_empty() {
            return Err(ExportError::Toolchain("the sound functions were not found".to_owned()));
        }
        let code: String = functions.iter().map(|f| format!("void {f}(void) {{}}\n")).collect();
        let (source, versions) = (folder.join("asound.c"), folder.join("asound.map"));
        std::fs::write(&source, code).map_err(failed())?;
        std::fs::write(&versions, version_script(&functions)).map_err(failed())?;
        let processor = triple.split('-').next().unwrap_or_default();
        // Appears under its name once it is complete.
        let unfinished = folder.join("unfinished.so");
        let mut command = job.program("zig")?;
        command
            .args(["cc", "-shared", "-target", &format!("{processor}-linux-gnu.{LINUX_GLIBC}")])
            .arg("-Wl,-soname,libasound.so.2")
            .arg(format!("-Wl,--version-script={}", versions.display()))
            .arg("-o")
            .arg(&unfinished)
            .arg(&source)
            .current_dir(&folder);
        job.watcher.run("The build of the sound library", &mut command)?;
        std::fs::rename(&unfinished, &library).map_err(failed())?;
    }
    let quoted = serde_json::to_string(&folder.to_string_lossy()).unwrap_or_default();
    let option = |key: &str, value: &str| format!("target.{triple}.alsa.{key}={value}");
    Ok(vec![
        "--config".to_owned(),
        option("rustc-link-lib", "[\"asound\"]"),
        "--config".to_owned(),
        option("rustc-link-search", &format!("[{quoted}]")),
    ])
}

/// The declarations of the sound library that the engine is compiled with.
fn bindings(job: &Compiler<'_>) -> Result<String, ExportError> {
    let packages = job.about["packages"].as_array().map_or(&[][..], Vec::as_slice);
    let alsa = packages.iter().find(|p| p["name"] == "alsa-sys");
    let manifest = alsa
        .and_then(|p| p["manifest_path"].as_str())
        .ok_or_else(|| ExportError::Toolchain("alsa-sys is not among the libraries".to_owned()))?;
    let folder = Path::new(manifest).parent().unwrap_or(Path::new("."));
    std::fs::read_to_string(folder.join("src/generated.rs"))
        .map_err(doing("The declarations of the sound library cannot be read"))
}

fn functions(bindings: &str) -> Vec<&str> {
    let mut names: Vec<_> = bindings
        .split("pub fn ")
        .skip(1)
        .filter_map(|rest| rest.split('(').next())
        .filter(|name| name.starts_with("snd_"))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Some functions exist twice in the real library. The older ones pass their values in another
/// way, and programs that do not name a version get those. So each function gets the version
/// that current programs are linked with.
fn version_script(functions: &[&str]) -> String {
    const VERSIONS: [&str; 4] = ["ALSA_0.9", "ALSA_0.9.0rc4", "ALSA_0.9.0rc8", "ALSA_0.9.0"];
    let version = |function: &str| match function {
        "snd_pcm_forward" | "snd_pcm_status_get_trigger_htstamp" | "snd_pcm_status_get_htstamp" => {
            VERSIONS[2]
        }
        "snd_pcm_type_name" => VERSIONS[3],
        _ if is_newer_parameter(function) => VERSIONS[1],
        _ => VERSIONS[0],
    };
    let mut script = String::new();
    let mut previous = "";
    for name in VERSIONS {
        script += &format!("{name} {{\n  global:\n");
        for function in functions.iter().filter(|f| version(f) == name) {
            script += &format!("    {function};\n");
        }
        script += if previous.is_empty() { "  local: *;\n}" } else { "} " };
        script += &format!("{previous};\n");
        previous = name;
    }
    script
}

/// Whether this is one of the functions whose arguments changed in version 0.9.0rc4.
fn is_newer_parameter(function: &str) -> bool {
    let Some(rest) = function.strip_prefix("snd_pcm_hw_params_") else { return false };
    let numbers = [
        "channels",
        "rate",
        "period_time",
        "period_size",
        "periods",
        "buffer_time",
        "buffer_size",
        "tick_time",
    ];
    let choices = ["access", "format", "subformat"];
    let is_one = |rest: &str, endings: &[&str]| {
        let matches = |name: &&str, endings: &[&str]| {
            rest.strip_prefix(name).is_some_and(|end| endings.contains(&end))
        };
        numbers.iter().any(|n| matches(n, endings))
            || choices.iter().any(|n| {
                let few: Vec<&str> = endings
                    .iter()
                    .copied()
                    .filter(|e| ["", "_first", "_last"].contains(e))
                    .collect();
                matches(n, &few)
            })
    };
    if let Some(rest) = rest.strip_prefix("get_") {
        is_one(rest, &["", "_min", "_max"])
    } else if let Some(rest) = rest.strip_prefix("set_") {
        is_one(rest, &["_near", "_first", "_last"])
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_functions_get_the_right_versions() {
        let bindings = "extern { pub fn snd_pcm_open(a: i32); pub fn free(a: i32);\n
            pub fn snd_pcm_hw_params_set_rate_near(); pub fn snd_pcm_hw_params_set_rate(); }";
        let functions = functions(bindings);
        assert_eq!(
            functions,
            ["snd_pcm_hw_params_set_rate", "snd_pcm_hw_params_set_rate_near", "snd_pcm_open"]
        );
        let script = version_script(&functions);
        let newer = script.find("ALSA_0.9.0rc4 {").unwrap();
        assert!(script.find("set_rate_near;").unwrap() > newer);
        assert!(script.find("set_rate;").unwrap() < newer);
        for (name, expected) in [
            ("snd_pcm_hw_params_get_access", true),
            ("snd_pcm_hw_params_get_access_mask", false),
            ("snd_pcm_hw_params_get_channels_max", true),
            ("snd_pcm_hw_params_get_format_max", false),
            ("snd_pcm_hw_params_get_rate_numden", false),
            ("snd_pcm_hw_params_set_format_first", true),
            ("snd_pcm_hw_params_set_period_size", false),
            ("snd_pcm_hw_params_set_period_size_near", true),
            ("snd_pcm_hw_params_test_rate", false),
        ] {
            assert_eq!(is_newer_parameter(name), expected, "{name}");
        }
    }
}
