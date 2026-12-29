#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    aether_cli::main()
}

/// Browsers have no command line.
#[cfg(target_arch = "wasm32")]
fn main() {}
