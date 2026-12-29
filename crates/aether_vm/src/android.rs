//! Plays Android games on a virtual phone in Android's emulator.
//!
//! The phone is made for each test and deleted afterwards. It has a private folder and a private
//! `adb` server, so that it does not get in the way of the user's own devices.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use aether_build::Tools;
use aether_game::telemetry::MARK;
use aether_platform::process::Process;
use async_trait::async_trait;
use tokio::time::sleep;

use crate::runner::{TempFolder, next_line, run_program};
use crate::{DeviceProfile, GpuBackend, Output, Test, VmError, VmRunner};

/// Name of the virtual phone.
const PHONE: &str = "aether";
/// On a PC, only this one runs at a usable speed. Macs with Apple processors need ARM.
const PROCESSOR: &str = if cfg!(target_arch = "aarch64") { "arm64-v8a" } else { "x86_64" };
const API: u32 = 36;
const SHORT: Duration = Duration::from_secs(30);
const INSTALL: Duration = Duration::from_secs(180);

pub struct AndroidAvdRunner {
    sdk: Option<PathBuf>,
}

impl AndroidAvdRunner {
    pub fn find() -> Self {
        Self { sdk: Tools::find().android_sdk }
    }

    fn program(&self, path: &str) -> Option<PathBuf> {
        let path = self.sdk.as_ref()?.join(path);
        Some(if cfg!(windows) { path.with_added_extension("exe") } else { path })
    }

    /// Folder of the system, relative to the SDK.
    fn system() -> String {
        format!("system-images/android-{API}/google_apis/{PROCESSOR}")
    }
}

#[async_trait]
impl VmRunner for AndroidAvdRunner {
    fn problem(&self, _: &DeviceProfile) -> Option<String> {
        let exists = |path: Option<PathBuf>| path.is_some_and(|p| p.exists());
        let system = Self::system();
        let parts = [
            ("platform-tools", "platform-tools".to_owned(), self.program("platform-tools/adb")),
            ("emulator", "emulator".to_owned(), self.program("emulator/emulator")),
            (
                "Android system",
                system.clone(),
                self.sdk.as_ref().map(|s| s.join(&system).join("system.img")),
            ),
        ];
        let missing: Vec<_> = parts.into_iter().filter(|(_, _, p)| !exists(p.clone())).collect();
        if missing.is_empty() {
            return None;
        }
        let names: Vec<_> = missing.iter().map(|m| m.0).collect();
        let packages: Vec<_> = missing.iter().map(|m| m.1.as_str()).collect();
        let (names, packages) = (names.join(", "), packages.join(" "));
        Some(format!("Missing: {names}. Install with: sdkmanager {packages}"))
    }

    fn start_limit(&self) -> Duration {
        Duration::from_secs(360)
    }

    async fn run(&self, test: &Test, output: &Output<'_>) -> Result<(), VmError> {
        let unavailable = || VmError::Unavailable("The Android SDK is not ready".to_owned());
        let sdk = self.sdk.as_ref().ok_or_else(unavailable)?;
        let adb = self.program("platform-tools/adb").ok_or_else(unavailable)?;
        let emulator = self.program("emulator/emulator").ok_or_else(unavailable)?;
        let mut check = Command::new(&emulator);
        run_program(check.arg("-accel-check"), SHORT).await.map_err(|e| {
            let hint = if cfg!(windows) {
                "Turn on \"Windows Hypervisor Platform\" in the Windows features and restart"
            } else {
                "Turn on virtualisation (KVM on Linux)"
            };
            VmError::Unavailable(format!("The emulator needs help from the processor. {hint}. {e}"))
        })?;

        let folder = TempFolder::new()?;
        write_phone(&folder.0, &test.profile).map_err(VmError::failed("No phone can be made"))?;
        let [console, device, server] = free_ports()
            .ok_or_else(|| VmError::Failed("No ports are free for the virtual phone".to_owned()))?;
        let adb = Adb { program: adb, server, phone: format!("emulator-{console}") };
        // Otherwise the first use starts a server that stays behind.
        let mut command = adb.command(&["nodaemon", "server"]);
        let _server = Process::start(&mut command).map_err(VmError::failed("adb failed"))?;

        output.note(format!(
            "The virtual phone has an {PROCESSOR} processor. It is no substitute for a real phone"
        ));
        output.status("Starting the virtual phone");
        let mut command = Command::new(&emulator);
        command.args(phone_options(&test.profile, console, device));
        command.env("ANDROID_AVD_HOME", &folder.0).env("ANDROID_SDK_ROOT", sdk);
        command.env("ANDROID_HOME", sdk).env("ANDROID_ADB_SERVER_PORT", server.to_string());
        let mut phone =
            Process::start(&mut command).map_err(VmError::failed("The emulator failed"))?;
        let mut said = Vec::new();
        tokio::select! {
            end = play(test, &adb, &folder.0, output) => end,
            () = async {
                while let Some((_, line)) = next_line(&mut phone).await {
                    said.push(line);
                }
            } => {
                let last = said[said.len().saturating_sub(5)..].join("\n");
                Err(VmError::Failed(format!("The emulator has ended: {last}")))
            }
        }
    }
}

async fn play(test: &Test, adb: &Adb, folder: &Path, output: &Output<'_>) -> Result<(), VmError> {
    // Until Android runs, these fail.
    while adb.run(&["shell", "getprop", "sys.boot_completed"], SHORT).await.ok().as_deref()
        != Some("1\n")
    {
        sleep(Duration::from_secs(1)).await;
    }
    output.status("Installing the game");
    let app = test.game.artifact.to_string_lossy();
    // The system may still be starting the service that installs apps.
    let mut attempts = 5;
    while let Err(error) = adb.run(&["install", "-r", "-t", &app], INSTALL).await {
        attempts -= 1;
        if attempts == 0 {
            return Err(error);
        }
        sleep(Duration::from_secs(3)).await;
    }
    let seconds = test.seconds.to_string();
    adb.run(&["shell", "setprop", "debug.aether.soak_test", &seconds], SHORT).await?;
    // Explains gestures on top of the first app that fills the screen.
    let hint = ["shell", "settings", "put", "secure", "immersive_mode_confirmations", "confirmed"];
    adb.run(&hint, SHORT).await?;
    output.status("Waiting until the phone has settled");
    settle(adb).await?;
    let activity = format!("{}/android.app.NativeActivity", test.game.app_id);
    let mut command = adb.command(&LOG);
    let mut log = Process::start(&mut command).map_err(VmError::failed("adb failed"))?;
    output.status("Starting the game");
    adb.run(&["shell", "am", "start", "-W", "-n", &activity], INSTALL).await?;

    while let Some((_, line)) = next_line(&mut log).await {
        hear(&line, output);
        if output.is_complete() {
            // The game goes on for a while, so that this does not slow down what is measured.
            const ON_PHONE: &str = "/data/local/tmp/aether.png";
            let file = folder.join("screenshot.png");
            adb.run(&["shell", "screencap", "-p", ON_PHONE], SHORT).await?;
            adb.run(&["pull", ON_PHONE, &file.to_string_lossy()], SHORT).await?;
            let read = std::fs::read(&file);
            output.screenshot(read.map_err(VmError::failed("The screenshot is missing"))?);
            return Ok(());
        }
        if has_ended(&line) {
            return Ok(());
        }
    }
    Err(VmError::Failed("The connection to the virtual phone was lost".to_owned()))
}

/// After a start, Android is busy with itself for a while.
async fn settle(adb: &Adb) -> Result<(), VmError> {
    let mut before = None;
    let mut quiet = 0;
    for _ in 0..40 {
        let now = idle_time(&adb.run(&["shell", "cat", "/proc/stat"], SHORT).await?);
        if let (Some((idle, all)), Some((idle_before, all_before))) = (now, before) {
            let is_quiet = (idle - idle_before) * 10 >= (all - all_before) * 9;
            quiet = if is_quiet { quiet + 1 } else { 0 };
        }
        if quiet == 3 {
            break;
        }
        before = now;
        sleep(Duration::from_secs(2)).await;
    }
    Ok(())
}

/// How long the processors were idle since the start, and how long they exist.
fn idle_time(stat: &str) -> Option<(u64, u64)> {
    let times = stat.lines().next()?.strip_prefix("cpu ")?.split_whitespace();
    let times: Vec<u64> = times.map_while(|t| t.parse().ok()).collect();
    Some((times.get(3)? + times.get(4)?, times.iter().take(8).sum()))
}

/// The game's messages, and what Android says about crashes.
const LOG: [&str; 9] = [
    "logcat",
    "-v",
    "tag",
    "aether:V",
    "AndroidRuntime:E",
    "DEBUG:V",
    "libc:F",
    "ActivityManager:W",
    "*:S",
];

fn hear(line: &str, output: &Output<'_>) {
    if let Some(error) = error_in(line) {
        output.error(error);
    }
    output.line(line);
}

/// A line looks like `I/aether  : text`.
fn error_in(line: &str) -> Option<&str> {
    let is_error = line.starts_with("E/") || line.starts_with("F/");
    // Android also complains about its own parts.
    let is_about_game = !line.starts_with("E/ActivityManager") || line.contains("ANR in");
    let text = line.split_once(": ").map_or(line, |(_, text)| text);
    (is_error && is_about_game && !line.contains(MARK)).then_some(text)
}

/// The player says so in any case, unless the system stopped it.
fn has_ended(line: &str) -> bool {
    line.contains("The game has ended")
        || line.contains("The game cannot be played")
        || line.starts_with("F/libc")
}

struct Adb {
    program: PathBuf,
    server: u16,
    phone: String,
}

impl Adb {
    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command.args(["-P", &self.server.to_string(), "-s", &self.phone]).args(arguments);
        command
    }

    async fn run(&self, arguments: &[&str], limit: Duration) -> Result<String, VmError> {
        run_program(&mut self.command(arguments), limit).await
    }
}

/// Two neighbours for the phone, as the emulator wants them, and one for the server.
fn free_ports() -> Option<[u16; 3]> {
    let is_free = |port: u16| TcpListener::bind(("127.0.0.1", port)).is_ok();
    // The first few belong to phones that the user starts.
    let console = (5600..5680).step_by(2).find(|&p| is_free(p) && is_free(p + 1))?;
    let server = (5690..5790).find(|&p| is_free(p))?;
    Some([console, console + 1, server])
}

fn phone_options(profile: &DeviceProfile, console: u16, device: u16) -> Vec<String> {
    let gpu = if profile.gpu == GpuBackend::Software { "swiftshader" } else { "host" };
    let flags = "-no-window -no-audio -no-boot-anim -no-snapshot -no-metrics";
    format!("-avd {PHONE} {flags} -accel on -gpu {gpu} -ports {console},{device}")
        .split(' ')
        .map(str::to_owned)
        .collect()
}

/// Describes the phone in the way that `avdmanager` does.
fn write_phone(folder: &Path, profile: &DeviceProfile) -> std::io::Result<()> {
    let content = folder.join(format!("{PHONE}.avd"));
    std::fs::create_dir_all(&content)?;
    let link =
        format!("avd.ini.encoding=UTF-8\npath={}\ntarget=android-{API}\n", content.display());
    std::fs::write(folder.join(format!("{PHONE}.ini")), link)?;
    std::fs::write(content.join("config.ini"), describe_phone(profile))
}

fn describe_phone(profile: &DeviceProfile) -> String {
    let [width, height] = profile.resolution;
    let processor = if PROCESSOR == "x86_64" { "x86_64" } else { "arm64" };
    let (long, short) = (width.max(height), width.min(height));
    format!(
        "AvdId={PHONE}\n\
         abi.type={PROCESSOR}\n\
         avd.ini.encoding=UTF-8\n\
         disk.dataPartition.size=4G\n\
         hw.cpu.arch={processor}\n\
         hw.cpu.ncore={}\n\
         hw.gpu.enabled=yes\n\
         hw.keyboard=yes\n\
         hw.lcd.density=420\n\
         hw.lcd.height={long}\n\
         hw.lcd.width={short}\n\
         hw.ramSize={}\n\
         image.sysdir.1={}/\n\
         tag.id=google_apis\n",
        profile.cpus,
        profile.ram_limit_mb.unwrap_or(4096),
        AndroidAvdRunner::system(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_has_what_the_profile_says() {
        let profile = DeviceProfile::from_id("android-mid-arm64").unwrap();
        let text = describe_phone(profile);
        for part in ["ncore=4\n", "ramSize=4096\n", "height=2400\n", "width=1080\n"] {
            assert!(text.contains(part), "{part} in {text}");
        }
        let options = phone_options(profile, 5600, 5601).join(" ");
        assert!(options.contains("-no-window") && options.contains("-ports 5600,5601"));
    }

    #[test]
    fn missing_packages_are_named() {
        let nothing = AndroidAvdRunner { sdk: None };
        let profile = DeviceProfile::from_id("android-mid-arm64").unwrap();
        let problem = nothing.problem(profile).unwrap();
        assert!(problem.contains("sdkmanager platform-tools emulator system-images/"));
    }

    #[test]
    fn ends_of_the_game_are_noticed() {
        assert!(has_ended("I/aether  ( 123): The game has ended"));
        assert!(has_ended("F/libc    ( 123): Fatal signal 11 (SIGSEGV)"));
        assert!(!has_ended("I/aether  ( 123): Player: Coin 1 of 5"));
    }

    #[test]
    fn only_errors_of_the_game_count() {
        let mut result = Vec::new();
        for line in [
            "E/ActivityManager: Unable to freeze binder for 3391: -11",
            "E/ActivityManager: ANR in com.example.game",
            "E/aether  : aether_player: Coin: Unknown function",
            "I/aether  : aether_player: Add Cube",
        ] {
            result.extend(error_in(line));
        }
        let expected = ["ANR in com.example.game", "aether_player: Coin: Unknown function"];
        assert_eq!(result, expected);
    }

    #[test]
    fn a_quiet_phone_is_recognized() {
        let stat = "cpu  10 0 20 900 50 0 3 0 0 0\ncpu0 1 0 2 90 5 0 0 0 0 0\n";
        assert_eq!(idle_time(stat), Some((950, 983)));
        assert_eq!(idle_time("Permission denied"), None);
    }
}
