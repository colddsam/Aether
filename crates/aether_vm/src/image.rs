//! Prepares the disk that virtual PCs start from: Debian with Weston, which shows the game, and
//! Mesa, which draws it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aether_build::Tools;
use aether_platform::process::Process;
use aether_setup::{Checksum, Listener, News, SetupError, fetch};
use serde_json::to_vec_pretty;
use sha2::{Digest, Sha256};
use tokio::time::sleep;

use crate::qemu::{ACCELERATORS, find_qemu, folder_drive, machine};
use crate::runner::{TempFolder, next_line, run_program};
use crate::setup::{FINISHED_DISK, FinishedDisk};
use crate::{DeviceProfile, VmError};

/// Name of the disk.
pub(crate) const FILE: &str = "linux-test.qcow2";
/// About what making it downloads.
pub(crate) const DOWNLOADS: u64 = 650_000_000;
/// Name of the connection that the game's messages take.
pub(crate) const PORT: &str = "aether.game";

const DEBIAN: &str = "https://cloud.debian.org/images/cloud/trixie/20261217-2695/\
                      debian-13-generic-amd64-20261217-2695.qcow2";
/// From the list of checksums next to it.
const DEBIAN_SHA512: &str = "9f1a8c1fbca490070086a4c815400a9e6da6815aabe14cc855f295177feb51b4\
                             d24eb88beeafcd8979231f7b0571b03cea264aa4a1c4eb8e18fcbcf8fb953c96";
const DEBIAN_BYTES: u64 = 437_321_728;
/// Printed once everything is installed.
const READY: &str = "AETHER-DISK-IS-READY";
const LIMIT: Duration = Duration::from_secs(60 * 60);

const SETUP: &str = include_str!("linux-setup.yaml");

pub fn path(tools: &Tools) -> Option<PathBuf> {
    Some(tools.aether_tools.as_ref()?.join(FILE))
}

/// Changes with everything that decides what is on the disk.
pub fn identity() -> String {
    let setup = SETUP.replace("\r\n", "\n");
    digits(&Sha256::new().chain_update(DEBIAN_SHA512).chain_update(setup).finalize())
}

fn digits(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Downloads Debian and installs what games need. Takes minutes, or most of an hour where the
/// processor cannot help.
pub async fn prepare(news: &Listener<'_>, cancel: &AtomicBool) -> Result<PathBuf, VmError> {
    let say = |line: &str| news(News::Status(line.to_owned()));
    let tools = Tools::find();
    let missing = || VmError::Unavailable("QEMU is not set up yet".to_owned());
    let qemu = find_qemu(&tools).ok_or_else(missing)?;
    let disk = path(&tools).ok_or_else(missing)?;
    let folder = disk.parent().unwrap_or(Path::new("."));
    let failed = VmError::failed;
    std::fs::create_dir_all(folder.join("downloads")).map_err(failed("No folder can be made"))?;
    let debian = folder.join("downloads/debian-20261217.qcow2");
    if !debian.is_file() {
        say(&format!("Downloading Debian ({})", aether_setup::size(DEBIAN_BYTES)));
        let progress = |done| news(News::Progress { done, total: DEBIAN_BYTES });
        let checksum = Checksum::Sha512(DEBIAN_SHA512.into());
        let end = fetch(DEBIAN, DEBIAN_BYTES, &checksum, &debian, &progress, cancel);
        end.map_err(|error| match error {
            SetupError::Cancelled => VmError::Cancelled,
            error => VmError::Failed(error.to_string()),
        })?;
    }

    // Only a disk that is complete gets the final name.
    let draft = disk.with_extension("draft");
    let seed = TempFolder::new()?;
    let write = || -> std::io::Result<()> {
        let setup = SETUP.replace("{{ready}}", READY).replace("{{port}}", PORT);
        std::fs::write(seed.0.join("user-data"), setup.replace("\r\n", "\n"))?;
        std::fs::write(seed.0.join("meta-data"), "instance-id: aether\nlocal-hostname: aether\n")
    };
    write().map_err(failed("The settings cannot be written"))?;

    // The processor that Aether prefers goes first. If the computer ends before the disk is
    // ready, it starts again from a fresh copy of the disk on the emulated processor, which always
    // works. Hardware acceleration has ended such a computer early on some machines.
    let mut processors = vec![&ACCELERATORS[..]];
    if ACCELERATORS[0] != "tcg" {
        processors.push(&["tcg"][..]);
    }
    let mut last = Vec::new();
    for accelerators in processors {
        std::fs::copy(&debian, &draft).map_err(failed("The disk cannot be written"))?;
        let resize = &mut disk_tool(&qemu);
        run_program(resize.arg("resize").arg(&draft).arg("6G"), Duration::from_secs(60)).await?;
        say("Installing the graphics driver and the window system");
        let (is_ready, said) = install(&qemu, &draft, &seed.0, accelerators, &say, cancel).await?;
        if is_ready {
            std::fs::rename(&draft, &disk).map_err(failed("The disk cannot be renamed"))?;
            return Ok(disk);
        }
        last = said;
    }
    let last = last.join("\n");
    Err(VmError::Failed(format!("Linux could not be set up:\n{last}")))
}

/// Runs the computer until it is ready or ends. Tells whether it was ready, and its last lines.
async fn install(
    qemu: &Path,
    draft: &Path,
    seed: &Path,
    accelerators: &[&str],
    say: &dyn Fn(&str),
    cancel: &AtomicBool,
) -> Result<(bool, Vec<String>), VmError> {
    let mut command = Command::new(qemu);
    command.args(machine(&DeviceProfile::ALL[0], draft, false, accelerators));
    command.args(["-drive", &folder_drive(seed, "CIDATA")]);
    command.args(["-nic", "user,model=virtio-net-pci", "-serial", "stdio"]);
    let mut process =
        Process::start(&mut command).map_err(VmError::failed("QEMU cannot be started"))?;
    let mut last = Vec::new();
    let mut is_ready = false;
    let output = async {
        while let Some((_, line)) = next_line(&mut process).await {
            is_ready |= line.contains(READY);
            say(&line);
            if last.len() == 30 {
                last.remove(0);
            }
            last.push(line);
        }
    };
    tokio::select! {
        () = output => {}
        () = sleep(LIMIT) => return Err(VmError::TimedOut(LIMIT)),
        () = wait_for(cancel) => return Err(VmError::Cancelled),
    }
    Ok((is_ready, last))
}

async fn wait_for(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        sleep(Duration::from_millis(50)).await;
    }
}

fn disk_tool(qemu: &Path) -> Command {
    Command::new(qemu.with_file_name(if cfg!(windows) { "qemu-img.exe" } else { "qemu-img" }))
}

/// Writes a smaller copy of the prepared disk to a folder, with the description that lets
/// released copies of Aether download it from `url`.
pub async fn publish(folder: &Path, url: &str) -> Result<PathBuf, VmError> {
    let failed = VmError::failed;
    let tools = Tools::find();
    let missing = || VmError::Unavailable("The disk has not been prepared yet".to_owned());
    let qemu = find_qemu(&tools).ok_or_else(missing)?;
    let disk = path(&tools).filter(|d| d.is_file()).ok_or_else(missing)?;
    std::fs::create_dir_all(folder).map_err(failed("No folder can be made"))?;
    let small = folder.join(FILE);
    let mut command = disk_tool(&qemu);
    command.args(["convert", "-c", "-O", "qcow2", "-o", "compression_type=zstd"]);
    run_program(command.arg(&disk).arg(&small), LIMIT).await?;
    let read = || -> std::io::Result<(u64, String)> {
        let mut hash = Sha256::new();
        let bytes = std::io::copy(&mut std::fs::File::open(&small)?, &mut HashWriter(&mut hash))?;
        Ok((bytes, digits(&hash.finalize())))
    };
    let (bytes, sha256) = read().map_err(failed("The disk cannot be read"))?;
    let about = FinishedDisk { url: url.to_owned(), bytes, sha256, made_from: identity() };
    let text = to_vec_pretty(&about).unwrap_or_default();
    std::fs::write(folder.join(FINISHED_DISK), text).map_err(failed("It cannot be described"))?;
    Ok(small)
}

struct HashWriter<'a>(&'a mut Sha256);

impl std::io::Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
