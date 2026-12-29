//! Plays Linux games on a virtual PC in QEMU.
//!
//! The PC starts from a prepared disk (see [`crate::image`]) that is never changed. The game is
//! on a second, read-only disk, which QEMU makes up from a folder: sharing folders directly does
//! not work on Windows.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use aether_build::Tools;
use aether_platform::process::Process;
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, timeout};

use crate::runner::{TempFolder, next_line};
use crate::{DeviceProfile, GpuBackend, Output, Test, VmError, VmRunner, image};

pub struct QemuRunner {
    qemu: Option<PathBuf>,
    /// The prepared disk.
    disk: Option<PathBuf>,
}

/// What runs the code of the virtual processor, the best first. The last always works, but is
/// many times slower.
pub(crate) const ACCELERATORS: [&str; 2] = if cfg!(windows) {
    ["whpx", "tcg"]
} else if cfg!(target_os = "macos") {
    ["hvf", "tcg"]
} else {
    ["kvm", "tcg"]
};

pub(crate) fn install_command() -> &'static str {
    if cfg!(windows) {
        "winget install -e --id SoftwareFreedomConservancy.QEMU"
    } else if cfg!(target_os = "macos") {
        "brew install qemu"
    } else {
        "sudo apt install qemu-system-x86 qemu-utils"
    }
}

/// QEMU's program for PCs. Its installer for Windows does not add it to the search path.
pub(crate) fn find_qemu(tools: &Tools) -> Option<PathBuf> {
    tools.program("qemu-system-x86_64").or_else(|| {
        let folder = std::env::var_os("ProgramFiles")?;
        let path = Path::new(&folder).join("qemu/qemu-system-x86_64.exe");
        path.is_file().then_some(path)
    })
}

impl QemuRunner {
    pub fn find() -> Self {
        let tools = Tools::find();
        Self { qemu: find_qemu(&tools), disk: image::path(&tools) }
    }
}

#[async_trait]
impl VmRunner for QemuRunner {
    fn problem(&self, profile: &DeviceProfile) -> Option<String> {
        if profile.gpu == GpuBackend::Venus && !cfg!(target_os = "linux") {
            return Some(
                "This profile needs a Linux host: elsewhere, QEMU cannot pass Vulkan on to the \
                 graphics card"
                    .to_owned(),
            );
        }
        if self.qemu.is_none() {
            return Some(format!("QEMU is missing. Install it with: {}", install_command()));
        }
        self.disk
            .as_ref()
            .is_none_or(|d| !d.is_file())
            .then(|| format!("The Linux disk is missing. Make it with: {}", image::COMMAND))
    }

    fn start_limit(&self) -> Duration {
        // Without help from the processor, starting Linux takes minutes.
        Duration::from_secs(300)
    }

    async fn run(&self, test: &Test, output: &Output<'_>) -> Result<(), VmError> {
        let (Some(qemu), Some(disk)) = (&self.qemu, &self.disk) else {
            return Err(VmError::Unavailable("QEMU is not ready".to_owned()));
        };
        let folder = TempFolder::new()?;
        let content = folder.0.join("game");
        write_game(test, &content).map_err(VmError::failed("The game cannot be copied"))?;

        // QEMU connects to these, so that there is no race for free ports.
        let listen = || TcpListener::bind(("127.0.0.1", 0));
        let ports = VmError::failed("No port is free");
        let (game, control) = tokio::try_join!(listen(), listen()).map_err(ports)?;
        let port = |l: &TcpListener| l.local_addr().map_or(0, |a| a.port());
        let console = folder.0.join("console.txt");
        let mut command = Command::new(qemu);
        command.args(machine(&test.profile, disk, true));
        command.args(connections(&content, port(&game), port(&control), &console));
        output.status("Starting the virtual PC");
        let mut process =
            Process::start(&mut command).map_err(VmError::failed("QEMU cannot be started"))?;

        let conversation = async {
            let accepted = tokio::try_join!(game.accept(), control.accept());
            let (game, control) = accepted.map_err(VmError::failed("QEMU does not answer"))?;
            let mut control = Control::open(control.0).await?;
            match control.accelerator().await.as_deref() {
                Some("tcg") => output.note(
                    "The virtual processor is emulated, which is many times slower than a real one",
                ),
                Some(name) => output.note(format!("The virtual processor runs directly ({name})")),
                None => {}
            }
            follow_game(test, game.0, &mut control, &folder.0, output).await
        };
        let mut said = String::new();
        let end = tokio::select! {
            end = conversation => end,
            () = async {
                while let Some((_, line)) = next_line(&mut process).await {
                    said += &line;
                    said.push('\n');
                }
            } => Err(VmError::Failed(format!("QEMU has ended: {}", said.trim()))),
        };
        if !output.is_complete() {
            // Linux itself may have the reason.
            let console = std::fs::read(&console).unwrap_or_default();
            let console = String::from_utf8_lossy(&console);
            let lines: Vec<_> = console.lines().collect();
            lines.iter().skip(lines.len().saturating_sub(40)).for_each(|l| output.line(l));
        }
        end
    }
}

/// Passes on what the game says until its test is over.
async fn follow_game(
    test: &Test,
    game: TcpStream,
    control: &mut Control,
    folder: &Path,
    output: &Output<'_>,
) -> Result<(), VmError> {
    let mut lines = BufReader::new(game).split(b'\n');
    let mut has_screenshot = false;
    loop {
        let line = lines.next_segment().await;
        let Ok(Some(line)) = line else { return Ok(()) };
        output.line(String::from_utf8_lossy(&line).trim_end());
        if !has_screenshot && (output.samples() * 2 >= test.seconds as usize) {
            has_screenshot = true;
            let file = folder.join("screenshot.png");
            control.ask("screendump", json!({ "filename": file, "format": "png" })).await?;
            let read = std::fs::read(&file);
            output.screenshot(read.map_err(VmError::failed("The screenshot is missing"))?);
        }
        if output.is_complete() {
            return Ok(());
        }
    }
}

/// The computer. With `discard`, nothing that it writes to its disk is kept.
pub(crate) fn machine(profile: &DeviceProfile, disk: &Path, discard: bool) -> Vec<String> {
    let [width, height] = profile.resolution;
    let mut options: Vec<String> =
        ["-nodefaults", "-no-reboot", "-machine", "q35", "-cpu", "max"].map(str::to_owned).into();
    for accelerator in ACCELERATORS {
        options.extend(["-accel".to_owned(), accelerator.to_owned()]);
    }
    options.extend(["-smp".to_owned(), profile.cpus.to_string()]);
    options.extend(["-m".to_owned(), profile.ram_limit_mb.unwrap_or(4096).to_string()]);
    let (display, gpu) = match profile.gpu {
        GpuBackend::Venus => (
            "egl-headless",
            format!("virtio-gpu-gl-pci,hostmem=4G,blob=true,venus=true,xres={width},yres={height}"),
        ),
        GpuBackend::Software | GpuBackend::Host => {
            ("none", format!("virtio-gpu-pci,xres={width},yres={height}"))
        }
    };
    options.extend(["-display".to_owned(), display.to_owned(), "-device".to_owned(), gpu]);
    let snapshot = if discard { "on" } else { "off" };
    let disk = escape(disk);
    options.extend([
        "-drive".to_owned(),
        format!("file={disk},format=qcow2,if=virtio,snapshot={snapshot}"),
    ]);
    options
}

/// The game's disk, and how it and QEMU talk to this program.
fn connections(content: &Path, game: u16, control: u16, console: &Path) -> Vec<String> {
    let socket = |id: &str, port: u16| format!("socket,id={id},host=127.0.0.1,port={port}");
    let mut options = vec!["-drive".to_owned(), folder_drive(content, "AETHER")];
    for (name, value) in [
        // Games are tested without a network.
        ("-nic", "none".to_owned()),
        // A sound card that nobody hears.
        ("-audiodev", "none,id=sound".to_owned()),
        ("-device", "intel-hda".to_owned()),
        ("-device", "hda-output,audiodev=sound".to_owned()),
        ("-device", "virtio-serial-pci".to_owned()),
        ("-chardev", socket("game", game)),
        ("-device", format!("virtserialport,chardev=game,name={}", image::PORT)),
        ("-chardev", socket("control", control)),
        ("-mon", "chardev=control,mode=control".to_owned()),
        ("-serial", format!("file:{}", console.display())),
    ] {
        options.extend([name.to_owned(), value]);
    }
    options
}

/// A read-only disk with the files of a folder.
pub(crate) fn folder_drive(folder: &Path, label: &str) -> String {
    let folder = escape(folder);
    format!("driver=vvfat,dir={folder},label={label},if=virtio,read-only=on")
}

/// Commas separate options.
fn escape(path: &Path) -> String {
    path.display().to_string().replace(',', ",,")
}

/// Puts the game and the script that starts it into a folder.
fn write_game(test: &Test, folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let title = &test.game.title;
    std::fs::copy(test.game.folder.join(title), folder.join("game"))?;
    let pak = test.game.folder.join(format!("{title}.aetherpak"));
    std::fs::copy(pak, folder.join("game.aetherpak"))?;
    std::fs::write(folder.join("run.sh"), script(&test.profile, test.seconds))
}

/// What the virtual PC runs. Weston shows the game on the whole screen.
fn script(profile: &DeviceProfile, seconds: u32) -> String {
    let [width, height] = profile.resolution;
    let driver = match profile.gpu {
        GpuBackend::Venus => "virtio",
        GpuBackend::Software | GpuBackend::Host => "lvp",
    };
    format!(
        "\
export XDG_RUNTIME_DIR=/run/aether-user LIBSEAT_BACKEND=builtin
mkdir -m 700 -p $XDG_RUNTIME_DIR
cat > /run/weston.ini <<END
[core]
shell=kiosk-shell.so
idle-time=0
require-input=false
[output]
name=Virtual-1
mode={width}x{height}
END
weston --backend=drm --renderer=pixman --config=/run/weston.ini --socket=aether \\
    --log=/run/weston.log &
for i in $(seq 300); do [ -S $XDG_RUNTIME_DIR/aether ] && break; sleep 0.1; done
if [ ! -S $XDG_RUNTIME_DIR/aether ]; then
    echo 'The virtual screen cannot be used:'
    cat /run/weston.log
    exit 1
fi
export WAYLAND_DISPLAY=aether VK_DRIVER_FILES=$(ls /usr/share/vulkan/icd.d/{driver}*.json | head -1)
\"$(dirname \"$0\")/game\" --soak-test {seconds} --size {width}x{height}
echo \"The game has ended with code $?\"
"
    )
}

/// QEMU's own language, in which it is asked for screenshots.
struct Control(BufReader<TcpStream>);

impl Control {
    async fn open(stream: TcpStream) -> Result<Self, VmError> {
        let mut control = Self(BufReader::new(stream));
        control.ask("qmp_capabilities", json!({})).await?;
        Ok(control)
    }

    async fn ask(&mut self, command: &str, arguments: Value) -> Result<Value, VmError> {
        let failed = || VmError::failed("QEMU does not answer");
        let request = json!({ "execute": command, "arguments": arguments }).to_string() + "\n";
        self.0.get_mut().write_all(request.as_bytes()).await.map_err(failed())?;
        let start = Instant::now();
        loop {
            let mut line = String::new();
            // A busy virtual PC can keep QEMU from answering for a while.
            let read = timeout(Duration::from_secs(60), self.0.read_line(&mut line)).await;
            let length =
                read.unwrap_or(Err(std::io::ErrorKind::TimedOut.into())).map_err(failed())?;
            if length == 0 || start.elapsed() > Duration::from_secs(60) {
                return Err(VmError::Failed("QEMU has hung up".to_owned()));
            }
            // Between answers it reports events, which do not matter here.
            let answer: Value = serde_json::from_str(&line).unwrap_or_default();
            if let Some(value) = answer.get("return") {
                return Ok(value.clone());
            }
            if let Some(error) = answer.pointer("/error/desc") {
                return Err(VmError::Failed(format!("QEMU refused {command}: {error}")));
            }
        }
    }

    /// Which of [`ACCELERATORS`] is in use. QEMU before 10.2 does not tell.
    async fn accelerator(&mut self) -> Option<String> {
        let answer = self.ask("query-accelerators", json!({})).await.ok()?;
        answer["enabled"].as_str().map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_has_what_the_profile_says() {
        let options = |id: &str| {
            machine(DeviceProfile::from_id(id).unwrap(), Path::new("a,b.qcow2"), true).join(" ")
        };
        let low = options("linux-low-end-4gb");
        for part in ["-smp 4 ", "-m 4096 ", "xres=1280,yres=720", "a,,b.qcow2", "snapshot=on"] {
            assert!(low.contains(part), "{part} in {low}");
        }
        assert!(!low.contains("-gl"));
        let venus = options("linux-mid-venus-vulkan");
        assert!(venus.contains("virtio-gpu-gl-pci") && venus.contains("venus=true"), "{venus}");
        let drive = folder_drive(Path::new("C:/x"), "AETHER");
        assert!(drive.contains("dir=C:/x") && drive.contains("read-only=on"), "{drive}");
    }

    #[test]
    fn missing_parts_are_named() {
        let nothing = QemuRunner { qemu: None, disk: None };
        let low = DeviceProfile::from_id("linux-low-end-4gb").unwrap();
        assert!(nothing.problem(low).unwrap().contains(install_command()));
        let half = QemuRunner { qemu: Some("qemu".into()), disk: Some("missing".into()) };
        assert!(half.problem(low).unwrap().contains(image::COMMAND));
        let venus = DeviceProfile::from_id("linux-mid-venus-vulkan").unwrap();
        if !cfg!(target_os = "linux") {
            assert!(half.problem(venus).unwrap().contains("needs a Linux host"));
        }
    }
}
