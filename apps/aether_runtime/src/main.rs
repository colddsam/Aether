#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn main() -> std::process::ExitCode {
    aether_player::main()
}

/// Browsers and Android load the library instead.
#[cfg(any(target_arch = "wasm32", target_os = "android"))]
fn main() {}
