//! What this computer offers to virtual devices, and how to turn it on.

use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Whether the processor can run virtual devices directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Virtualization {
    Ready,
    /// A part of the system is turned off, which [`enable_virtualization`] can change.
    Off,
    /// Only the user can change this: in the firmware of the computer, or in their permissions.
    Unavailable,
}

/// How an attempt to change the system has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Done,
    /// The user did not agree.
    Refused,
    Cancelled,
    Failed,
}

/// Bytes that this user can still write to the disk with this folder, which need not exist yet.
pub fn free_space(folder: &Path) -> Option<u64> {
    let existing = folder.ancestors().find(|f| f.is_dir())?;
    os::free_space(existing)
}

pub fn virtualization() -> Virtualization {
    os::virtualization()
}

/// Asks the user for permission to turn it on, and waits for the end. It may only work after a
/// restart of the computer.
pub fn enable_virtualization(cancel: &AtomicBool) -> Change {
    os::enable_virtualization(cancel)
}

#[cfg(windows)]
mod os {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_CANCELLED, FreeLibrary, GetLastError, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, IsProcessorFeaturePresent, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows_sys::core::{s, w};

    use super::{Change, Virtualization};

    pub fn free_space(folder: &Path) -> Option<u64> {
        let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0;
        // SAFETY: the name ends with a zero, and the other places may be missing.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                folder.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }

    /// Asks the Windows Hypervisor Platform, whose library only exists where it is turned on.
    fn has_hypervisor_platform() -> bool {
        type GetCapability = unsafe extern "system" fn(i32, *mut i32, u32, *mut u32) -> i32;
        const HYPERVISOR_PRESENT: i32 = 0;
        // SAFETY: the library is the system's own, the function has this signature according to
        // its documentation, and its answer fits into the place for it.
        unsafe {
            let library = LoadLibraryExW(
                w!("WinHvPlatform.dll"),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if library.is_null() {
                return false;
            }
            let answer = GetProcAddress(library, s!("WHvGetCapability")).is_some_and(|f| {
                let ask =
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, GetCapability>(f);
                let (mut present, mut written) = (0, 0);
                ask(HYPERVISOR_PRESENT, &mut present, 4, &mut written) == 0 && present != 0
            });
            FreeLibrary(library);
            answer
        }
    }

    /// Whether Windows itself already runs on top of a hypervisor.
    fn has_hypervisor() -> bool {
        #[cfg(target_arch = "x86_64")]
        return std::arch::x86_64::__cpuid(1).ecx >> 31 == 1;
        #[cfg(not(target_arch = "x86_64"))]
        return false;
    }

    pub fn virtualization() -> Virtualization {
        const VIRTUALIZATION_IN_FIRMWARE: u32 = 21;
        if has_hypervisor_platform() {
            return Virtualization::Ready;
        }
        // SAFETY: it only reads a number.
        let is_allowed = unsafe { IsProcessorFeaturePresent(VIRTUALIZATION_IN_FIRMWARE) } != 0;
        // Under a hypervisor, Windows no longer sees what the firmware allows.
        if is_allowed || has_hypervisor() {
            Virtualization::Off
        } else {
            Virtualization::Unavailable
        }
    }

    pub fn enable_virtualization(cancel: &AtomicBool) -> Change {
        /// Everything went well, but Windows has to restart.
        const RESTART: u32 = 3010;
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: w!("dism.exe"),
            lpParameters: w!(
                "/online /enable-feature /featurename:HypervisorPlatform /all /norestart /quiet"
            ),
            nShow: SW_HIDE,
            ..Default::default()
        };
        // SAFETY: all texts end with a zero and live as long as the program.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            // SAFETY: it only reads a number.
            let is_refused = unsafe { GetLastError() } == ERROR_CANCELLED;
            return if is_refused { Change::Refused } else { Change::Failed };
        }
        if info.hProcess.is_null() {
            return Change::Failed;
        }
        let mut code = 1;
        // SAFETY: the handle belongs to this function, which closes it once, at the end.
        unsafe {
            while WaitForSingleObject(info.hProcess, 100) == WAIT_TIMEOUT {
                if cancel.load(Ordering::Relaxed) {
                    // Stopping in the middle could leave the system half changed.
                    CloseHandle(info.hProcess);
                    return Change::Cancelled;
                }
            }
            GetExitCodeProcess(info.hProcess, &mut code);
            CloseHandle(info.hProcess);
        }
        if code == 0 || code == RESTART { Change::Done } else { Change::Failed }
    }
}

#[cfg(unix)]
mod os {
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use super::{Change, Virtualization};

    #[allow(clippy::unnecessary_cast, reason = "the numbers have other sizes on other systems")]
    pub fn free_space(folder: &Path) -> Option<u64> {
        let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
        // SAFETY: zeros are valid for this structure, the name ends with a zero, and the place
        // for the answer is large enough.
        unsafe {
            let mut disk: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(folder.as_ptr(), &mut disk) == 0)
                .then(|| disk.f_bavail as u64 * disk.f_frsize as u64)
        }
    }

    pub fn virtualization() -> Virtualization {
        // Macs always have it.
        let is_ready = cfg!(target_os = "macos")
            || std::fs::OpenOptions::new().read(true).write(true).open("/dev/kvm").is_ok();
        if is_ready { Virtualization::Ready } else { Virtualization::Unavailable }
    }

    pub fn enable_virtualization(_: &AtomicBool) -> Change {
        Change::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disk_has_some_space() {
        let folder = std::env::temp_dir().join("aether/does/not/exist");
        assert!(free_space(&folder).unwrap() > 0);
        // What it answers depends on the computer.
        virtualization();
    }
}
