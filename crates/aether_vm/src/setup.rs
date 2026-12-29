//! What virtual devices need on this computer, and how it gets there without the user's help.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use aether_build::Tools;
use aether_platform::system::{Change, Virtualization, enable_virtualization, virtualization};
use aether_setup::{Checksum, Form, Listener, News, Part, PartId, SetupError, Store};
use serde::{Deserialize, Serialize};

use crate::android::AndroidAvdRunner;
use crate::qemu::find_qemu;
use crate::{DeviceKind, DeviceProfile, GpuBackend, image};

/// Whether a device can be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// It can, once this is done.
    NeedsSetup(Needs),
    /// It cannot, for a reason that only the user can change, if anyone.
    Obstacle(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub parts: Vec<Part>,
    /// What is left to download: names for people, and bytes.
    pub downloads: Vec<(String, u64)>,
    /// The user has to accept Google's terms first.
    pub licence: bool,
    /// A part of Windows has to be turned on, which needs an administrator.
    pub virtualization: bool,
    /// Virtual phones do not work without virtualization, unlike virtual PCs.
    is_phone: bool,
    /// QEMU comes from the collection of the Linux distribution.
    system_qemu: bool,
    /// The Linux disk has to be made here, because this copy of Aether knows no finished one.
    prepares_disk: bool,
}

impl Needs {
    /// All that is left to download.
    pub fn bytes(&self) -> u64 {
        self.downloads.iter().map(|d| d.1).sum()
    }
}

/// How a setup has ended, if nothing went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// What was turned on only works after a restart of the computer.
    NeedsRestart,
}

pub fn store(tools: &Tools) -> Option<Store> {
    Some(Store::new(tools.aether_tools.as_ref()?.join("setup")))
}

/// Describes the finished Linux disk that belongs to a release of Aether.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FinishedDisk {
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
    /// See [`image::identity`].
    pub made_from: String,
}

/// Name of the file with that description, next to the program.
pub const FINISHED_DISK: &str = "lab.json";

impl FinishedDisk {
    fn find() -> Option<Self> {
        let chosen = std::env::var_os("AETHER_LAB").map(PathBuf::from);
        let file =
            chosen.or_else(|| Some(std::env::current_exe().ok()?.with_file_name(FINISHED_DISK)))?;
        serde_json::from_slice(&std::fs::read(file).ok()?).ok()
    }

    fn part(self) -> Part {
        Part {
            id: PartId::LinuxDisk,
            name: "Linux".to_owned(),
            url: self.url,
            bytes: self.bytes,
            unpacked: self.bytes,
            checksum: Checksum::Sha256(self.sha256.into()),
            // Later releases with the same Linux do not download it again.
            version: self.made_from,
            form: Form::File,
            place: image::FILE.into(),
        }
    }
}

/// The Linux disk that virtual PCs start from: a finished one, or one that was made here.
pub(crate) fn find_disk(tools: &Tools) -> Option<PathBuf> {
    let finished = || {
        let (store, part) = (store(tools)?, FinishedDisk::find()?.part());
        store.has(&part).then(|| store.path(&part))
    };
    finished().or_else(|| image::path(tools).filter(|d| d.is_file()))
}

/// Looks at everything that a device needs.
pub fn readiness(profile: &DeviceProfile) -> Readiness {
    let tools = Tools::find();
    if let Some(problem) = tools.status(profile.target()).problem() {
        return Readiness::Obstacle(problem);
    }
    let Some(store) = store(&tools) else {
        return Readiness::Obstacle("This user account has no folder for programs".to_owned());
    };
    let needs = match profile.kind {
        DeviceKind::Linux => linux(profile, &tools),
        DeviceKind::Android => android(&store),
        DeviceKind::Web => {
            let parts = Part::browser().ok_or_else(|| not_for_this_computer("Chromium"));
            parts.map(|parts| Needs { parts, ..Needs::default() })
        }
    };
    let mut needs = match needs {
        Ok(needs) => needs,
        Err(obstacle) => return Readiness::Obstacle(obstacle),
    };
    needs.parts.retain(|p| !store.has(p));
    let left = |p: &Part| (p.name.clone(), store.remaining(std::slice::from_ref(p)));
    needs.downloads = needs.parts.iter().map(left).collect();
    if needs.prepares_disk {
        needs.downloads.push(("Linux".to_owned(), image::DOWNLOADS));
    }
    if needs == Needs::default() { Readiness::Ready } else { Readiness::NeedsSetup(needs) }
}

fn not_for_this_computer(what: &str) -> String {
    format!("{what} is not offered for this kind of computer")
}

/// The user said no. Asking again before every test would be a nuisance.
static HAS_REFUSED: AtomicBool = AtomicBool::new(false);

fn linux(profile: &DeviceProfile, tools: &Tools) -> Result<Needs, String> {
    if profile.gpu == GpuBackend::Venus && !cfg!(target_os = "linux") {
        return Err("This profile needs a Linux host: elsewhere, QEMU cannot pass Vulkan on to \
                    the graphics card"
            .to_owned());
    }
    let mut needs = Needs::default();
    if find_qemu(tools).is_none() {
        if let Some(qemu) = Part::qemu() {
            needs.parts.push(qemu);
        } else if cfg!(target_os = "linux") {
            needs.system_qemu = true;
        } else {
            return Err("QEMU has no official version for this kind of computer. Homebrew has \
                        one: brew install qemu"
                .to_owned());
        }
    }
    if find_disk(tools).is_none() {
        match FinishedDisk::find() {
            Some(disk) => needs.parts.push(disk.part()),
            None => needs.prepares_disk = true,
        }
    }
    // Virtual PCs also work without it, but many times slower.
    needs.virtualization =
        virtualization() == Virtualization::Off && !HAS_REFUSED.load(Ordering::Relaxed);
    Ok(needs)
}

fn android(store: &Store) -> Result<Needs, String> {
    let mut needs = Needs::default();
    match virtualization() {
        Virtualization::Ready => {}
        Virtualization::Off => (needs.virtualization, needs.is_phone) = (true, true),
        Virtualization::Unavailable if cfg!(windows) => {
            return Err("Virtual phones need virtualization, which is turned off in the settings \
                        of this computer. Restart it, open its BIOS or UEFI settings, and turn \
                        on \"Intel VT-x\", \"AMD-V\" or \"SVM\""
                .to_owned());
        }
        Virtualization::Unavailable => {
            return Err("Virtual phones need KVM, which this user cannot use. Turn on \
                        virtualization in the BIOS, and add your user to the group \"kvm\""
                .to_owned());
        }
    }
    if AndroidAvdRunner::users_sdk().is_none() {
        needs.parts = Part::android().ok_or_else(|| not_for_this_computer("The emulator"))?;
        needs.licence = store.needs_licence();
    }
    Ok(needs)
}

/// Does what is needed. Parts that are there already are left alone.
pub fn set_up(
    needs: &Needs,
    news: &Listener<'_>,
    cancel: &AtomicBool,
) -> Result<Outcome, SetupError> {
    let tools = Tools::find();
    let no_folder = || SetupError::Failed("This user account has no folder for programs".into());
    let store = store(&tools).ok_or_else(no_folder)?;
    let is_android = needs.parts.iter().any(|p| p.id.needs_licence());
    if is_android && store.needs_licence() {
        return Err(SetupError::Failed(
            "The user has to accept Google's licence for the Android tools first: in the \
             editor's Device & VM Lab, or with \"aether setup\" in a terminal"
                .to_owned(),
        ));
    }
    let mut outcome = Outcome::Done;
    if needs.virtualization {
        // First, because the user is still there to answer.
        news(News::Status(
            "Turning on the Windows Hypervisor Platform. Windows asks for your permission"
                .to_owned(),
        ));
        match enable_virtualization(cancel) {
            Change::Done if virtualization() == Virtualization::Ready => {}
            Change::Done => outcome = Outcome::NeedsRestart,
            Change::Cancelled => return Err(SetupError::Cancelled),
            Change::Refused | Change::Failed if !needs.is_phone => {
                HAS_REFUSED.store(true, Ordering::Relaxed);
            }
            Change::Refused => {
                return Err(SetupError::Failed(
                    "Virtual phones need the Windows Hypervisor Platform, which was not allowed. \
                     Try again and choose Yes when Windows asks"
                        .to_owned(),
                ));
            }
            Change::Failed => {
                return Err(SetupError::Failed(
                    "The Windows Hypervisor Platform cannot be turned on. An administrator of \
                     this computer can do it in \"Turn Windows features on or off\""
                        .to_owned(),
                ));
            }
        }
    }
    store.install(&needs.parts, news, cancel)?;
    if needs.system_qemu {
        install_from_distribution(news, cancel)?;
    }
    if needs.prepares_disk && outcome == Outcome::Done {
        prepare_disk(news, cancel)?;
    }
    Ok(outcome)
}

fn prepare_disk(news: &Listener<'_>, cancel: &AtomicBool) -> Result<(), SetupError> {
    let failed = |e: String| SetupError::Failed(e);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let runtime = runtime.map_err(|e| failed(e.to_string()))?;
    news(News::Status("Preparing Linux. This takes up to 20 minutes, but only once".to_owned()));
    match runtime.block_on(image::prepare(news, cancel)) {
        Ok(_) => Ok(()),
        Err(crate::VmError::Cancelled) => Err(SetupError::Cancelled),
        Err(error) => Err(failed(error.to_string())),
    }
}

/// Lets the system ask for the user's password.
fn install_from_distribution(news: &Listener<'_>, cancel: &AtomicBool) -> Result<(), SetupError> {
    use aether_platform::process::{End, Process};
    const COLLECTIONS: [(&str, &[&str]); 4] = [
        ("apt-get", &["install", "-y", "qemu-system-x86", "qemu-utils"]),
        ("dnf", &["install", "-y", "qemu-system-x86-core", "qemu-img"]),
        ("pacman", &["-S", "--noconfirm", "--needed", "qemu-system-x86", "qemu-img"]),
        ("zypper", &["--non-interactive", "install", "qemu-x86", "qemu-tools"]),
    ];
    let failed = |reason: &str| {
        SetupError::Failed(format!("QEMU cannot be installed: {reason}. Install it by hand"))
    };
    let exists = |name: &str| {
        ["/usr/bin", "/usr/sbin", "/bin"].iter().any(|f| Path::new(f).join(name).is_file())
    };
    let (program, arguments) = COLLECTIONS
        .into_iter()
        .find(|(name, _)| exists(name))
        .ok_or_else(|| failed("this Linux distribution is unknown"))?;
    news(News::Status("Installing QEMU. The system asks for your password".to_owned()));
    let mut command = std::process::Command::new("pkexec");
    command.arg(program).args(arguments);
    let process = Process::start(&mut command).map_err(|e| failed(&e.to_string()))?;
    let mut last = String::new();
    let limit = std::time::Duration::from_secs(30 * 60);
    match process.follow(limit, cancel, |_, line| last = line.to_owned()) {
        End::Cancelled => Err(SetupError::Cancelled),
        end if end.success() => Ok(()),
        _ => Err(failed(&last)),
    }
}

fn plans(store: &Store) -> PathBuf {
    store.root().join("after-restart.json")
}

/// Remembers which devices the user wanted when a restart got in the way.
pub(crate) fn remember(profiles: &[&'static DeviceProfile]) {
    let ids: Vec<_> = profiles.iter().map(|p| p.id).collect();
    if let (Some(store), Ok(text)) = (store(&Tools::find()), serde_json::to_vec(&ids)) {
        // Without it, the user only has to choose them again.
        let _ = std::fs::write(plans(&store), text);
    }
}

pub(crate) fn forget() {
    if let Some(store) = store(&Tools::find()) {
        let _ = std::fs::remove_file(plans(&store));
    }
}

/// The devices to go on with, now that the computer has restarted.
pub fn remembered() -> Vec<&'static DeviceProfile> {
    let read = || {
        let text = std::fs::read(plans(&store(&Tools::find())?)).ok()?;
        serde_json::from_slice::<Vec<String>>(&text).ok()
    };
    if virtualization() != Virtualization::Ready {
        return Vec::new();
    }
    read().unwrap_or_default().iter().filter_map(|id| DeviceProfile::from_id(id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_device_can_be_set_up_or_says_why_not() {
        for profile in &DeviceProfile::ALL {
            match readiness(profile) {
                Readiness::Ready => {}
                Readiness::NeedsSetup(needs) => assert_ne!(needs, Needs::default()),
                Readiness::Obstacle(reason) => assert!(!reason.is_empty()),
            }
        }
    }

    #[test]
    fn a_finished_disk_is_known_by_what_it_was_made_from() {
        let disk = FinishedDisk {
            url: "https://example.com/linux.qcow2".to_owned(),
            bytes: 5,
            sha256: "00".repeat(32),
            made_from: image::identity(),
        };
        let part = disk.clone().part();
        let later = FinishedDisk { url: "https://example.com/2".to_owned(), ..disk }.part();
        assert_eq!((part.version, part.place), (later.version, later.place));
    }
}
