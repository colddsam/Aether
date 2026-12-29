//! How much memory this program uses.

/// Bytes in main memory, or in a browser those that WebAssembly has reserved. `None` where the
/// system does not tell.
pub fn memory_in_use() -> Option<u64> {
    measure()
}

#[cfg(windows)]
fn measure() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS { cb: size, ..Default::default() };
    // SAFETY: the structure is valid for writes of the size that is passed with it.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some(counters.WorkingSetSize as u64)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn measure() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:"))?;
    line.trim().strip_suffix(" kB")?.parse::<u64>().ok().map(|kib| kib * 1024)
}

#[cfg(target_arch = "wasm32")]
fn measure() -> Option<u64> {
    const PAGE: u64 = 65536;
    Some(core::arch::wasm32::memory_size(0) as u64 * PAGE)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android", target_arch = "wasm32")))]
fn measure() -> Option<u64> {
    None
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    #[test]
    fn a_large_buffer_is_noticed() {
        let before = super::memory_in_use().unwrap();
        let buffer = std::hint::black_box(vec![1u8; 64 << 20]);
        let after = super::memory_in_use().unwrap();
        assert!(after > before + (48 << 20), "{before} {after}");
        drop(buffer);
    }
}
