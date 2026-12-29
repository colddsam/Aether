//! The `aether` command: exports and tests games without the editor.
#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use aether_build::{BuildTarget, ExportConfig, check_toolchain, export};
use aether_core::SceneDocument;
use aether_vm::lab::{self, End, Job, Kind, Plan};
use aether_vm::{DeviceProfile, TestResult};

const HELP: &str = "\
Usage: aether build --target <TARGET> [OPTIONS] <SCENE>
       aether test --profile <PROFILE> [OPTIONS] <SCENE>
       aether targets | profiles | prepare-linux

  build     Export a scene (.aether) as a game
  test      Export a scene and let it play by itself on a virtual device
  targets   Show the targets and what is missing for them
  profiles  Show the virtual devices and what is missing for them
  prepare-linux   Download Debian and make the disk for virtual PCs

Options of test:
  --profile <PROFILE>  Virtual device, see `aether profiles`. Can be repeated
  --seconds <N>        How long to measure (default: 20)
  --screenshots <FOLDER>  Where to write a picture from each device

Options of build:
  --target <TARGET>    Platform, see `aether targets`
  --release            Make a fast program, for players (recommended)
  --telemetry          Let the game report frame times, memory and errors
  --title <TITLE>      Name of the game (default: name of the scene)
  --game-version <N>   Version, such as 1.0
  --app-id <ID>        Id on phones, such as com.example.game
  --out <FOLDER>       Where to put the game (default: `export` next to the scene)";

#[derive(Debug, PartialEq)]
enum Request {
    Help,
    Targets,
    Profiles,
    PrepareLinux,
    Build(Build),
    Test(Play),
}

#[derive(Debug, Default, PartialEq)]
struct Build {
    scene: PathBuf,
    target: Option<BuildTarget>,
    release: bool,
    telemetry: bool,
    title: Option<String>,
    version: Option<String>,
    app_id: Option<String>,
    out: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
struct Play {
    scene: PathBuf,
    title: Option<String>,
    profiles: Vec<&'static DeviceProfile>,
    seconds: u32,
    screenshots: Option<PathBuf>,
}

fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Request, String> {
    match arguments.next().as_deref() {
        None | Some("--help" | "-h" | "help") => Ok(Request::Help),
        Some("targets") => Ok(Request::Targets),
        Some("profiles") => Ok(Request::Profiles),
        Some("prepare-linux") => Ok(Request::PrepareLinux),
        Some("build") => parse_build(arguments, false),
        Some("test") => parse_build(arguments, true),
        Some(other) => Err(format!("Unknown command: {other}")),
    }
}

fn parse_build(
    mut arguments: impl Iterator<Item = String>,
    is_test: bool,
) -> Result<Request, String> {
    let mut build = Build::default();
    let mut scene = None;
    let (mut profiles, mut seconds, mut screenshots) = (Vec::new(), 20, None);
    while let Some(argument) = arguments.next() {
        let (name, value) = match argument.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (argument.as_str(), None),
        };
        let mut value = || {
            value
                .clone()
                .or_else(|| arguments.next())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match name {
            "--help" | "-h" => return Ok(Request::Help),
            "--profile" if is_test => {
                let id = value()?;
                let ids = DeviceProfile::ALL.map(|p| p.id).join(", ");
                profiles.push(
                    DeviceProfile::from_id(&id)
                        .ok_or_else(|| format!("Unknown profile: {id}. The profiles are {ids}"))?,
                );
            }
            "--seconds" if is_test => {
                let number = value()?.parse().ok().filter(|s| (1..=600).contains(s));
                seconds = number.ok_or("--seconds needs a number from 1 to 600")?;
            }
            "--screenshots" if is_test => screenshots = Some(value()?.into()),
            "--target" if !is_test => {
                let id = value()?;
                let ids = BuildTarget::ALL.map(BuildTarget::id).join(", ");
                build.target = Some(
                    BuildTarget::from_id(&id)
                        .ok_or_else(|| format!("Unknown target: {id}. The targets are {ids}"))?,
                );
            }
            "--release" if !is_test => build.release = true,
            "--telemetry" if !is_test => build.telemetry = true,
            "--title" => build.title = Some(value()?),
            "--game-version" if !is_test => build.version = Some(value()?),
            "--app-id" if !is_test => build.app_id = Some(value()?),
            "--out" if !is_test => build.out = Some(value()?.into()),
            other if other.starts_with('-') => return Err(format!("Unknown option: {other}")),
            other => {
                if scene.replace(PathBuf::from(other)).is_some() {
                    return Err("Only one scene can be exported".to_owned());
                }
            }
        }
    }
    build.scene = scene.ok_or("Name the scene to export")?;
    if is_test {
        if profiles.is_empty() {
            return Err("Choose a virtual device with --profile".to_owned());
        }
        let (scene, title) = (build.scene, build.title);
        return Ok(Request::Test(Play { scene, title, profiles, seconds, screenshots }));
    }
    if build.target.is_none() {
        return Err("Choose a platform with --target".to_owned());
    }
    Ok(Request::Build(build))
}

fn show_targets() {
    for target in BuildTarget::ALL {
        let status = check_toolchain(target);
        let state = if status.is_ready() { "ready" } else { "not ready" };
        println!("{:<16} {state}: {}", target.id(), target.result());
        for line in status.problem().iter().flat_map(|p| p.lines()) {
            println!("{:<16} {line}", "");
        }
    }
}

fn read(path: &Path) -> Result<SceneDocument, String> {
    let broken = |e: &dyn std::fmt::Display| format!("{} cannot be read: {e}", path.display());
    let text = std::fs::read_to_string(path).map_err(|e| broken(&e))?;
    SceneDocument::from_json(&text).map_err(|e| broken(&e))
}

fn run(build: Build) -> Result<(), String> {
    let target = build.target.ok_or("No platform is chosen")?;
    let path = build.scene;
    let scene = read(&path)?;
    let title = build.title.as_deref().unwrap_or(&scene.name);
    let mut config = ExportConfig::new(target, title, &path);
    (config.release, config.telemetry) = (build.release, build.telemetry);
    if let Some(title) = &build.title {
        config.title.clone_from(title);
    }
    config.version = build.version.unwrap_or(config.version);
    config.app_id = build.app_id.unwrap_or(config.app_id);
    config.out = build.out.unwrap_or(config.out);
    let (messages, heard) = std::sync::mpsc::channel::<String>();
    let printer = std::thread::spawn(move || heard.iter().for_each(|line| eprintln!("{line}")));
    // Ctrl+C ends this program, and with it every program that it has started.
    let result = export(scene, &config, &messages, &AtomicBool::new(false));
    drop(messages);
    let _ = printer.join();
    let done = result.map_err(|e| e.to_string())?;
    let mib = done.bytes as f64 / f64::from(1 << 20);
    println!("{} ({mib:.1} MiB)", done.artifact.display());
    Ok(())
}

fn show_profiles() {
    for profile in &DeviceProfile::ALL {
        let problem = lab::problem(profile);
        let state = if problem.is_none() { "ready" } else { "not ready" };
        println!("{:<24} {state}: {}", profile.id, profile.name);
        for line in problem.iter().flat_map(|p| p.lines()) {
            println!("{:<24} {line}", "");
        }
    }
}

fn prepare_linux() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let runtime = runtime.map_err(|e| e.to_string())?;
    let cancel = AtomicBool::new(false);
    let work = aether_vm::image::prepare(&|line| eprintln!("{line}"), &cancel);
    println!("{}", runtime.block_on(work).map_err(|e| e.to_string())?.display());
    Ok(())
}

fn test(play: Play) -> Result<(), String> {
    let scene = read(&play.scene)?;
    let title = play.title.as_deref().unwrap_or(&scene.name).to_owned();
    let (profiles, seconds) = (play.profiles, play.seconds);
    let plan = Plan { file: play.scene, title, profiles, seconds };
    let job = Job::new(Kind::Test, Some(Box::new(|line| eprintln!("{line}"))));
    lab::run_tests(&scene, &plan, &job);
    let (results, end) = job.read(|s| {
        let results: Vec<_> = s.runs.iter().filter_map(|r| r.result.clone()).collect();
        (results, s.end.clone())
    });
    if let Some(End::Failed(reason)) = end {
        return Err(reason);
    }
    for result in &results {
        show(result);
        if let (Some(folder), Some(png)) = (&play.screenshots, &result.screenshot) {
            let path = folder.join(format!("{}.png", result.profile));
            let write =
                || std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, png));
            write().map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    let failed = results.iter().filter(|r| !r.passed).count();
    if failed == 0 { Ok(()) } else { Err(format!("{failed} of {} failed", results.len())) }
}

fn show(result: &TestResult) {
    println!("{}: {}", result.profile, if result.passed { "passed" } else { "failed" });
    if let Some(device) = &result.device {
        println!("  {} ({}, {})", device.adapter, device.backend, device.processor);
    }
    if let Some(s) = &result.summary {
        println!(
            "  {:.1} FPS, slowest 1%: {:.1} FPS, 99% of the frames within {:.1} ms",
            s.avg_fps, s.low_fps, s.frame_ms_p99
        );
        println!("  work per frame: {:.1} ms processor, {:.1} ms graphics", s.cpu_ms, s.gpu_ms);
        println!("  memory: {:.0} MiB, graphics: {:.0} MiB", s.ram_mb_peak, s.vram_mb_peak);
    }
    if let Some(c) = &result.comparison {
        let word = if c.is_slower { "SLOWER THAN USUAL" } else { "as usual" };
        let (change, usual) = (c.change_percent, c.usual_ms);
        println!("  {word}: {change:+.1}% frame time, usually {usual:.2} ms");
    }
    result.failures.iter().for_each(|failure| println!("  failed: {failure}"));
    result.notes.iter().for_each(|note| println!("  {note}"));
}

pub fn main() -> ExitCode {
    let result = match parse(std::env::args().skip(1)) {
        Ok(Request::Help) => {
            println!("{HELP}");
            Ok(())
        }
        Ok(Request::Targets) => {
            show_targets();
            Ok(())
        }
        Ok(Request::Profiles) => {
            show_profiles();
            Ok(())
        }
        Ok(Request::PrepareLinux) => prepare_linux(),
        Ok(Request::Build(build)) => run(build),
        Ok(Request::Test(play)) => test(play),
        Err(message) => {
            eprintln!("{message}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_read() {
        let parse = |args: &str| parse(args.split_whitespace().map(str::to_owned));
        let build = Build {
            scene: "a.aether".into(),
            target: Some(BuildTarget::WebWasm),
            release: true,
            title: Some("Game".into()),
            ..Build::default()
        };
        let text = "build --target web-wasm --release a.aether --title=Game";
        assert_eq!(parse(text), Ok(Request::Build(build)));
        assert_eq!(parse(""), Ok(Request::Help));
        assert_eq!(parse("targets"), Ok(Request::Targets));
        let text = "test --profile web-desktop-webgpu --seconds 5 a.aether";
        let Ok(Request::Test(play)) = parse(text) else { panic!("{text}") };
        assert_eq!((play.seconds, play.profiles[0].id), (5, "web-desktop-webgpu"));
        for bad in [
            "test a.aether",
            "test --profile toaster a.aether",
            "test --profile web-desktop-webgpu --seconds 0 a.aether",
            "test --profile web-desktop-webgpu --target web-wasm a.aether",
            "build --target web-wasm --seconds 5 a.aether",
            "bake",
            "build",
            "build a.aether",
            "build --target",
            "build --target web-wasm",
            "build --target amiga a.aether",
            "build --target web-wasm a b",
            "build --target web-wasm --fast a",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
