//! The `aether` command: exports and tests games without the editor.
#![cfg(not(target_arch = "wasm32"))]

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use aether_build::{BuildTarget, ExportConfig, Tools, check_toolchain, export};
use aether_core::{CommandBus, CommandSource, EngineCommand, SceneDocument};
use aether_interchange::textures::TextureFormat;
use aether_interchange::{disk, usd};
use aether_setup::{News, size};
use aether_vm::lab::{self, End, Job, Kind, Plan};
use aether_vm::setup::{self, Readiness, readiness};
use aether_vm::{DeviceProfile, TestResult};

const HELP: &str = "\
Usage: aether build --target <TARGET> [OPTIONS] <SCENE>
       aether test --profile <PROFILE> [OPTIONS] <SCENE>
       aether setup [--profile <PROFILE>] [--remove]
       aether convert [OPTIONS] <INPUT> <OUTPUT>
       aether targets | profiles

  build     Export a scene (.aether) as a game
  test      Export a scene and let it play by itself on a virtual device
  setup     Install what virtual devices need, for all of them or for the chosen ones.
            Tests also do that by themselves
  convert   Turn a 3D file, a scene or an image into another format, by the ends of their names
  targets   Show the targets and what is missing for them
  profiles  Show the virtual devices and what is missing for them

Options of convert:
  --entity <NAME>      Write only this object, with what is below it
  --variant </PRIM:SET=NAME>  Choose a variant of an OpenUSD file. Can be repeated
  --force              Replace files that exist
  --unreal             Write notes for the connector in Unreal beside a .glb file

Options of setup:
  --profile <PROFILE>  Only for this virtual device. Can be repeated
  --remove             Remove everything that was installed for virtual devices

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
  --out <FOLDER>       Where to put the game (default: `export` next to the scene)

For releases of Aether:
  aether build-players --out <FOLDER> --target <TARGET>...
                       Compile the players that a release comes with
  aether prepare-linux [--out <FOLDER> --url <URL>]
                       Make the disk for virtual PCs, and a copy for a release that will be
                       downloaded from the URL";

#[derive(Debug, PartialEq)]
enum Request {
    Help,
    Targets,
    Profiles,
    PrepareLinux(Option<(PathBuf, String)>),
    BuildPlayers {
        targets: Vec<BuildTarget>,
        out: PathBuf,
    },
    /// No profiles means all.
    Setup(Vec<&'static DeviceProfile>),
    RemoveTools,
    Build(Build),
    Test(Play),
    Convert(Convert),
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

#[derive(Debug, Default, PartialEq)]
struct Convert {
    input: PathBuf,
    output: PathBuf,
    entity: Option<String>,
    /// Prim, set and name.
    variants: Vec<[String; 3]>,
    force: bool,
    unreal: bool,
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
        Some(command @ ("prepare-linux" | "build-players" | "setup")) => {
            parse_other(command, arguments)
        }
        Some("build") => parse_build(arguments, false),
        Some("test") => parse_build(arguments, true),
        Some("convert") => parse_convert(arguments),
        Some(other) => Err(format!("Unknown command: {other}")),
    }
}

fn parse_convert(mut arguments: impl Iterator<Item = String>) -> Result<Request, String> {
    let mut convert = Convert::default();
    let mut files = Vec::new();
    while let Some(argument) = arguments.next() {
        // Names of variants have `=` in them, too.
        let (name, value) = match argument.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (argument.as_str(), None),
        };
        let mut value =
            || value.clone().or_else(|| arguments.next()).ok_or(format!("{name} needs a value"));
        match name {
            "--help" | "-h" => return Ok(Request::Help),
            "--force" => convert.force = true,
            "--unreal" => convert.unreal = true,
            "--entity" => convert.entity = Some(value()?),
            "--variant" => {
                let text = value()?;
                let parts = text.split_once('=').and_then(|(place, variant)| {
                    let (prim, set) = place.rsplit_once(':')?;
                    Some([prim, set, variant].map(str::to_owned))
                });
                let parts = parts.ok_or("--variant needs a value such as /Car:color=red")?;
                convert.variants.push(parts);
            }
            other if other.starts_with('-') => return Err(format!("Unknown option: {other}")),
            other => files.push(PathBuf::from(other)),
        }
    }
    let [input, output] = <[PathBuf; 2]>::try_from(files)
        .map_err(|_| "Name one file to read and one to write".to_owned())?;
    (convert.input, convert.output) = (input, output);
    Ok(Request::Convert(convert))
}

fn target(id: &str) -> Result<BuildTarget, String> {
    let ids = || BuildTarget::ALL.map(BuildTarget::id).join(", ");
    BuildTarget::from_id(id)
        .ok_or_else(|| format!("Unknown target: {id}. The targets are {}", ids()))
}

fn profile(id: &str) -> Result<&'static DeviceProfile, String> {
    let ids = || DeviceProfile::ALL.map(|p| p.id).join(", ");
    DeviceProfile::from_id(id)
        .ok_or_else(|| format!("Unknown profile: {id}. The profiles are {}", ids()))
}

fn parse_other(
    command: &str,
    mut arguments: impl Iterator<Item = String>,
) -> Result<Request, String> {
    let (mut targets, mut profiles, mut out, mut url) = (Vec::new(), Vec::new(), None, None);
    let mut remove = false;
    while let Some(name) = arguments.next() {
        let mut value = || arguments.next().ok_or_else(|| format!("{name} needs a value"));
        match (command, name.as_str()) {
            (_, "--help" | "-h") => return Ok(Request::Help),
            ("setup", "--profile") => profiles.push(profile(&value()?)?),
            ("setup", "--remove") => remove = true,
            ("build-players", "--target") => targets.push(target(&value()?)?),
            ("build-players" | "prepare-linux", "--out") => out = Some(PathBuf::from(value()?)),
            ("prepare-linux", "--url") => url = Some(value()?),
            _ => return Err(format!("Unknown option: {name}")),
        }
    }
    match command {
        "setup" if remove && !profiles.is_empty() => {
            Err("--remove removes everything, so it cannot be used with --profile".to_owned())
        }
        "setup" if remove => Ok(Request::RemoveTools),
        "setup" => Ok(Request::Setup(profiles)),
        "build-players" if targets.is_empty() => {
            Err("Choose at least one platform with --target".to_owned())
        }
        "build-players" => {
            let out = out.ok_or("Choose a folder with --out")?;
            Ok(Request::BuildPlayers { targets, out })
        }
        _ => match (out, url) {
            (None, None) => Ok(Request::PrepareLinux(None)),
            (Some(out), Some(url)) => Ok(Request::PrepareLinux(Some((out, url)))),
            _ => Err("--out and --url belong together".to_owned()),
        },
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
                profiles.push(profile(&value()?)?);
            }
            "--seconds" if is_test => {
                let number = value()?.parse().ok().filter(|s| (1..=600).contains(s));
                seconds = number.ok_or("--seconds needs a number from 1 to 600")?;
            }
            "--screenshots" if is_test => screenshots = Some(value()?.into()),
            "--target" if !is_test => {
                build.target = Some(target(&value()?)?);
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
    // Ctrl+C ends this program, and with it every program that it has started.
    let cancel = AtomicBool::new(false);
    let result = with_messages(|messages| export(scene, &config, messages, &cancel));
    let done = result.map_err(|e| e.to_string())?;
    let mib = done.bytes as f64 / f64::from(1 << 20);
    println!("{} ({mib:.1} MiB)", done.artifact.display());
    Ok(())
}

/// Whether a path names a scene of Aether.
fn is_scene(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("aether"))
}

/// Everything goes through a scene, with the same commands as in the editor.
fn convert(convert: &Convert) -> Result<(), String> {
    let (input, output) = (&convert.input, &convert.output);
    let is_same = input.canonicalize().is_ok_and(|a| output.canonicalize().is_ok_and(|b| a == b));
    if is_same {
        return Err("Both files are the same".to_owned());
    }
    if TextureFormat::of_path(&input.to_string_lossy()).is_some() {
        if convert.entity.is_some() || !convert.variants.is_empty() {
            return Err("Images have no objects and no variants".to_owned());
        }
        let (path, lost) = disk::convert_image(input, output, convert.force)?;
        lost.iter().for_each(|lost| eprintln!("Note: {lost}"));
        println!("{}", path.display());
        return Ok(());
    }
    let mut bus = CommandBus::default();
    let mut warnings = Vec::new();
    let run = |bus: &mut CommandBus, command| {
        bus.dispatch(CommandSource::Console, command).map_err(|e| e.to_string())
    };
    if is_scene(input) {
        run(&mut bus, EngineCommand::LoadScene { scene: read(input)? })?;
    } else {
        let new = disk::import_file(bus.scene(), input)?;
        warnings.extend(new.warnings);
        run(&mut bus, new.command)?;
    }
    for [prim, set, variant] in &convert.variants {
        let roots = bus.scene().roots().to_vec();
        let file = roots.into_iter().find(|id| usd::file_of(bus.scene(), *id).is_some());
        let file = file.ok_or("Only OpenUSD files have variants")?;
        let new = usd::set_variant(bus.scene(), file, prim, set, variant);
        let new = new.map_err(|e| e.to_string())?;
        warnings.extend(new.warnings);
        run(&mut bus, new.command)?;
    }
    let scene = bus.scene();
    let root = match &convert.entity {
        Some(name) => {
            let found = scene.records().into_iter().find(|r| r.entity.name == *name);
            Some(found.ok_or_else(|| format!("There is no object called {name:?}"))?.id)
        }
        None => None,
    };
    let paths = if is_scene(output) {
        if root.is_some() {
            return Err("Scenes are written as a whole, so --entity cannot be used".to_owned());
        }
        if output.exists() && !convert.force {
            return Err(format!("{} exists already. Use --force to replace it", output.display()));
        }
        let mut document = bus.document();
        if let Some(stem) = output.file_stem() {
            document.name = stem.to_string_lossy().into_owned();
        }
        let text = document.to_json().map_err(|e| e.to_string())?;
        std::fs::write(output, text).map_err(|e| format!("{}: {e}", output.display()))?;
        vec![output.clone()]
    } else {
        let Convert { force, unreal, .. } = *convert;
        let told = std::cell::Cell::new(0);
        let go_on = |share: f32| {
            // Every tenth is enough, and short recordings need none at all.
            let tenth = (share * 10.0) as u32;
            if tenth > told.replace(tenth) {
                eprintln!("Recording soft bodies: {}%", tenth * 10);
            }
            true
        };
        let record: aether_interchange::RecordSoft<'_> =
            &|scene, wanted| aether_physics::record_soft_bodies(scene, wanted, &go_on);
        let unreal = unreal.then_some(record);
        let (paths, lost) =
            disk::export_file(scene, root, output, force, unreal, &aether_audio::render)?;
        warnings.extend(lost);
        paths
    };
    warnings.iter().for_each(|warning| eprintln!("Note: {warning}"));
    paths.iter().for_each(|path| println!("{}", path.display()));
    Ok(())
}

fn show_profiles() {
    for profile in &DeviceProfile::ALL {
        let state = match readiness(profile) {
            Readiness::Ready => "ready".to_owned(),
            Readiness::NeedsSetup(needs) => {
                format!("sets itself up at the first test (downloads {})", size(needs.bytes()))
            }
            Readiness::Obstacle(problem) => format!("not possible here. {problem}"),
        };
        println!("{:<24} {}: {state}", profile.id, profile.name);
    }
}

/// Runs something that sends messages, and prints them.
fn with_messages<T>(work: impl FnOnce(&Sender<String>) -> T) -> T {
    let (messages, heard) = std::sync::mpsc::channel::<String>();
    let printer = std::thread::spawn(move || heard.iter().for_each(|line| eprintln!("{line}")));
    let result = work(&messages);
    drop(messages);
    let _ = printer.join();
    result
}

fn build_players(targets: &[BuildTarget], out: &Path) -> Result<(), String> {
    let cancel = AtomicBool::new(false);
    with_messages(|messages| aether_build::build_players(targets, out, messages, &cancel))
        .map_err(|e| e.to_string())
}

/// Shows Google's terms and waits for an answer. Only a person at a terminal can give one.
fn ask_for_licence(profiles: &[&DeviceProfile]) -> Result<(), String> {
    let needs_it = |p: &&DeviceProfile| match readiness(p) {
        Readiness::NeedsSetup(needs) => needs.licence,
        _ => false,
    };
    if !profiles.iter().any(needs_it) {
        return Ok(());
    }
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        // The setup says what to do.
        return Ok(());
    }
    let store = setup::store(&Tools::find()).ok_or("There is no folder for programs")?;
    let licences = store.licences().map_err(|e| e.to_string())?;
    for licence in &licences {
        eprintln!("{}\n", licence.text);
    }
    eprint!(
        "The virtual phone needs Google's Android tools. Type \"accept\" to agree to the \
             terms above: "
    );
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).map_err(|e| e.to_string())?;
    if !answer.trim().eq_ignore_ascii_case("accept") {
        return Err("The terms were not accepted, so nothing was installed".to_owned());
    }
    store.accept(&licences).map_err(|e| e.to_string())
}

fn set_up(mut profiles: Vec<&'static DeviceProfile>) -> Result<(), String> {
    if profiles.is_empty() {
        profiles.extend(&DeviceProfile::ALL);
        profiles.retain(|p| !matches!(readiness(p), Readiness::Obstacle(_)));
    }
    ask_for_licence(&profiles)?;
    let job = Job::new(Kind::Setup, Some(Box::new(|line| eprintln!("{line}"))));
    lab::run_setup(&profiles, &job);
    match job.read(|s| s.end.clone()) {
        Some(End::Failed(reason)) => Err(reason),
        _ => {
            println!("Ready: {}", profiles.iter().map(|p| p.id).collect::<Vec<_>>().join(", "));
            Ok(())
        }
    }
}

fn remove_tools() -> Result<(), String> {
    let store = setup::store(&Tools::find()).ok_or("There is no folder for programs")?;
    let used = store.used();
    store.remove_all().map_err(|e| e.to_string())?;
    println!("Removed {} from {}", size(used), store.root().display());
    Ok(())
}

fn prepare_linux(release: Option<(PathBuf, String)>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let runtime = runtime.map_err(|e| e.to_string())?;
    let cancel = AtomicBool::new(false);
    let news = |news| {
        if let News::Status(line) = news {
            eprintln!("{line}");
        }
    };
    let work = async {
        let disk = aether_vm::image::prepare(&news, &cancel).await?;
        match release {
            Some((out, url)) => aether_vm::image::publish(&out, &url).await,
            None => Ok(disk),
        }
    };
    println!("{}", runtime.block_on(work).map_err(|e| e.to_string())?.display());
    Ok(())
}

fn test(play: Play) -> Result<(), String> {
    let scene = read(&play.scene)?;
    let title = play.title.as_deref().unwrap_or(&scene.name).to_owned();
    let (profiles, seconds) = (play.profiles, play.seconds);
    ask_for_licence(&profiles)?;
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
        Ok(Request::PrepareLinux(release)) => prepare_linux(release),
        Ok(Request::BuildPlayers { targets, out }) => build_players(&targets, &out),
        Ok(Request::Setup(profiles)) => set_up(profiles),
        Ok(Request::RemoveTools) => remove_tools(),
        Ok(Request::Build(build)) => run(build),
        Ok(Request::Test(play)) => test(play),
        Ok(Request::Convert(files)) => convert(&files),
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
        assert_eq!(parse("setup"), Ok(Request::Setup(Vec::new())));
        assert_eq!(parse("setup --remove"), Ok(Request::RemoveTools));
        let targets = vec![BuildTarget::WebWasm];
        let players = Request::BuildPlayers { targets, out: "p".into() };
        assert_eq!(parse("build-players --out p --target web-wasm"), Ok(players));
        assert_eq!(parse("prepare-linux"), Ok(Request::PrepareLinux(None)));
        let text = "test --profile web-desktop-webgpu --seconds 5 a.aether";
        let Ok(Request::Test(play)) = parse(text) else { panic!("{text}") };
        assert_eq!((play.seconds, play.profiles[0].id), (5, "web-desktop-webgpu"));
        let convert = Convert {
            input: "a.usda".into(),
            output: "b.glb".into(),
            variants: vec![["/Car", "color", "red"].map(String::from)],
            ..Convert::default()
        };
        let text = "convert --variant /Car:color=red a.usda b.glb";
        assert_eq!(parse(text), Ok(Request::Convert(convert)));
        for bad in [
            "convert a.usda",
            "convert a b c",
            "convert --variant red a.usda b.glb",
            "convert --fast a.usda b.glb",
            "test a.aether",
            "test --profile toaster a.aether",
            "test --profile web-desktop-webgpu --seconds 0 a.aether",
            "test --profile web-desktop-webgpu --target web-wasm a.aether",
            "build --target web-wasm --seconds 5 a.aether",
            "bake",
            "setup --remove --profile web-desktop-webgpu",
            "setup --profile toaster",
            "build-players --out x",
            "build-players --target web-wasm",
            "prepare-linux --out x",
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

    #[test]
    fn files_are_converted_and_never_replaced_unasked() {
        let folder = std::env::temp_dir().join(format!("aether-convert-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let layer = "#usda 1.0\n(\n    defaultPrim = \"Car\"\n    upAxis = \"Y\"\n    metersPerUnit = 1\n)\n\
            def Xform \"Car\" (\n    variants = { string size = \"small\" }\n    \
            prepend variantSets = \"size\"\n)\n{\n    variantSet \"size\" = {\n        \"small\" { \
            def Cube \"Body\" { double size = 1 } }\n        \"big\" { def Cube \"Body\" { double size = 4 } \
            }\n    }\n}\n";
        std::fs::write(folder.join("car.usda"), layer).unwrap();
        let to = |input: &str, output: &str, variant: Option<&str>, force| {
            let variants =
                variant.map(|v| ["/Car", "size", v].map(String::from)).into_iter().collect();
            let (input, output) = (folder.join(input), folder.join(output));
            convert(&Convert { input, output, variants, force, ..Convert::default() })
        };
        // The height of the points of an OBJ file.
        let top = |name: &str| {
            let text = std::fs::read_to_string(folder.join(name)).unwrap();
            let points =
                text.lines().filter_map(|l| l.strip_prefix("v ")?.split(' ').nth(1)?.parse().ok());
            points.fold(f32::MIN, f32::max)
        };
        to("car.usda", "small.obj", None, false).unwrap();
        to("car.usda", "big.obj", Some("big"), false).unwrap();
        assert_eq!((top("small.obj"), top("big.obj")), (0.5, 2.0));
        assert!(to("car.usda", "none.obj", Some("huge"), false).is_err());
        assert!(to("small.obj", "none.glb", Some("big"), false).is_err());
        // What the add-on in Blender saves can be read, too.
        let package = r#"{"format": 4, "file": {"id": "f", "name": "Room"}, "objects":
            [{"id": "a", "name": "Chair", "transform": {"translation": [0, 3, 0]}}]}"#;
        std::fs::write(folder.join("room.aetherlink"), package).unwrap();
        to("room.aetherlink", "room.aether", None, false).unwrap();
        let scene = std::fs::read_to_string(folder.join("room.aether")).unwrap();
        assert!(scene.contains("Chair"), "{scene}");
        // Scenes keep the layers, so that the variant can still be changed later.
        to("car.usda", "car.aether", None, false).unwrap();
        assert!(to("car.aether", "big.obj", Some("small"), false).is_err(), "it exists");
        assert_eq!(top("big.obj"), 2.0);
        to("car.aether", "big.obj", Some("small"), true).unwrap();
        assert_eq!(top("big.obj"), 0.5);
        // Images go from format to format, but never become models.
        let pixels = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 9, 9, 9, 255].to_vec();
        let image = aether_core::dcc::ImageFile::from_rgba([2, 2], pixels.clone()).unwrap();
        std::fs::write(folder.join("a.png"), image.data()).unwrap();
        let chain = ["a.png", "a.tif", "a.exr", "a.ktx2", "a.hdr", "b.png"];
        for pair in chain.windows(2) {
            to(pair[0], pair[1], None, false).unwrap();
        }
        let back = std::fs::read(folder.join("b.png")).unwrap();
        let back = aether_core::dcc::ImageFile::new(back).unwrap();
        assert_eq!(back.decode().unwrap().len(), back.size().iter().product::<u32>() as usize * 4);
        assert!(to("a.exr", "a.png", None, false).is_err(), "it exists");
        assert!(to("a.png", "a.obj", None, false).is_err());
        assert!(to("a.png", "c.png", Some("big"), false).is_err());
        for output in ["car.usda", "car.xyz"] {
            assert!(to("car.usda", output, None, true).is_err(), "{output}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
