//! The Aether editor: a desktop program, or a WebGPU web app when built for wasm32.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(not(target_arch = "wasm32"))]
mod blender;
mod exports;
#[cfg(not(target_arch = "wasm32"))]
mod lab;
mod options;
#[cfg(not(target_arch = "wasm32"))]
mod script_files;
mod starter;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    // Logs go to stderr: stdout belongs to the MCP client when `--mcp-stdio` is used.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,aether=info"))
        .init();
    let options = match options::Options::parse(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{}", options::HELP);
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}\n\n{}", options::HELP);
            return ExitCode::from(2);
        }
    };
    match app::run_native(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    eframe::WebLogger::init(log::LevelFilter::Info).ok();
    wasm_bindgen_futures::spawn_local(app::run_web());
}
