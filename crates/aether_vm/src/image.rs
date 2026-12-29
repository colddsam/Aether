//! Prepares the disk that virtual PCs start from: Debian with Weston, which shows the game, and
//! Mesa, which draws it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aether_build::Tools;
use aether_platform::process::Process;
use sha2::{Digest, Sha512};
use tokio::time::{Instant, sleep};

use crate::qemu::{find_qemu, folder_drive, install_command, machine};
use crate::runner::{TempFolder, next_line, run_program};
use crate::{DeviceProfile, VmError};

/// The command that makes the disk.
pub const COMMAND: &str = "aether prepare-linux";
/// Name of the connection that the game's messages take.
pub(crate) const PORT: &str = "aether.game";

const DEBIAN: &str = "https://cloud.debian.org/images/cloud/trixie/20261217-2695/\
                      debian-13-generic-amd64-20261217-2695.qcow2";
/// From the list of checksums next to it.
const DEBIAN_SHA512: &str = "9f1a8c1fbca490070086a4c815400a9e6da6815aabe14cc855f295177feb51b4\
                             d24eb88beeafcd8979231f7b0571b03cea264aa4a1c4eb8e18fcbcf8fb953c96";
/// Printed once everything is installed.
const READY: &str = "AETHER-DISK-IS-READY";
const LIMIT: Duration = Duration::from_secs(60 * 60);

const SETUP: &str = include_str!("linux-setup.yaml");

pub fn path(tools: &Tools) -> Option<PathBuf> {
    Some(tools.aether_tools.as_ref()?.join("linux-test.qcow2"))
}

/// Downloads Debian and installs what games need. Takes minutes, or most of an hour where the
/// processor cannot help.
pub async fn prepare(
    say: &(dyn Fn(&str) + Send + Sync),
    cancel: &AtomicBool,
) -> Result<PathBuf, VmError> {
    let tools = Tools::find();
    let missing =
        || VmError::Unavailable(format!("QEMU is missing. Install it with: {}", install_command()));
    let qemu = find_qemu(&tools).ok_or_else(missing)?;
    let disk = path(&tools).ok_or_else(missing)?;
    let folder = disk.parent().unwrap_or(Path::new("."));
    let failed = VmError::failed;
    std::fs::create_dir_all(folder.join("downloads")).map_err(failed("No folder can be made"))?;
    let debian = folder.join("downloads/debian-20261217.qcow2");
    if !debian.is_file() {
        say("Downloading Debian (about 430 MB)");
        download(&debian, cancel).await?;
    }

    // Only a disk that is complete gets the final name.
    let draft = disk.with_extension("draft");
    std::fs::copy(&debian, &draft).map_err(failed("The disk cannot be written"))?;
    let resize = &mut Command::new(qemu.with_file_name(if cfg!(windows) {
        "qemu-img.exe"
    } else {
        "qemu-img"
    }));
    run_program(resize.arg("resize").arg(&draft).arg("6G"), Duration::from_secs(60)).await?;

    let seed = TempFolder::new()?;
    let write = || -> std::io::Result<()> {
        let setup = SETUP.replace("{{ready}}", READY).replace("{{port}}", PORT);
        std::fs::write(seed.0.join("user-data"), setup.replace("\r\n", "\n"))?;
        std::fs::write(seed.0.join("meta-data"), "instance-id: aether\nlocal-hostname: aether\n")
    };
    write().map_err(failed("The settings cannot be written"))?;
    say("Installing the graphics driver and the window system");
    let mut command = Command::new(&qemu);
    command.args(machine(&DeviceProfile::ALL[0], &draft, false));
    command.args(["-drive", &folder_drive(&seed.0, "CIDATA")]);
    command.args(["-nic", "user,model=virtio-net-pci", "-serial", "stdio"]);
    let mut process = Process::start(&mut command).map_err(failed("QEMU cannot be started"))?;
    let mut last = Vec::new();
    let mut is_ready = false;
    let install = async {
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
        () = install => {}
        () = sleep(LIMIT) => return Err(VmError::TimedOut(LIMIT)),
        () = wait_for(cancel) => return Err(VmError::Cancelled),
    }
    if !is_ready {
        let last = last.join("\n");
        return Err(VmError::Failed(format!("Linux could not be set up:\n{last}")));
    }
    std::fs::rename(&draft, &disk).map_err(failed("The disk cannot be renamed"))?;
    Ok(disk)
}

async fn wait_for(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        sleep(Duration::from_millis(50)).await;
    }
}

/// All systems that Aether runs on come with `curl`.
async fn download(to: &Path, cancel: &AtomicBool) -> Result<(), VmError> {
    let part = to.with_extension("part");
    let mut command = Command::new("curl");
    command.args(["--fail", "--silent", "--show-error", "--location", "--output"]);
    command.arg(&part).arg(DEBIAN);
    let start = Instant::now();
    tokio::select! {
        result = run_program(&mut command, LIMIT) => result?,
        () = wait_for(cancel) => return Err(VmError::Cancelled),
    };
    if checksum(&part).map_err(VmError::failed("The download cannot be read"))? != DEBIAN_SHA512 {
        let _ = std::fs::remove_file(&part);
        let seconds = start.elapsed().as_secs();
        return Err(VmError::Failed(format!(
            "The download, which took {seconds} s, is damaged. Try again"
        )));
    }
    std::fs::rename(&part, to).map_err(VmError::failed("The download cannot be renamed"))
}

fn checksum(file: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(file)?;
    let mut hash = Sha512::new();
    let mut part = vec![0; 1 << 20];
    loop {
        match file.read(&mut part)? {
            0 => break,
            length => hash.update(&part[..length]),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_are_compared_with_their_checksum() {
        let folder = TempFolder::new().unwrap();
        let file = folder.0.join("x");
        std::fs::write(&file, "abc").unwrap();
        assert!(checksum(&file).unwrap().starts_with("ddaf35a193617abacc417349ae204131"));
        assert_eq!(DEBIAN_SHA512.len(), 128);
    }
}
