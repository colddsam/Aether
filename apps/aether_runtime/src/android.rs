//! Android: the game is an asset of the app.

use std::ffi::{CStr, c_char};

use aether_core::asset::Pak;
use aether_platform::MappedFile;
use winit::event_loop::EventLoop;
use winit::platform::android::EventLoopBuilderExtAndroid;
use winit::platform::android::activity::AndroidApp;
use winit::window::Window;

use crate::player::{Player, Settings};

/// What the log shows the game's messages under.
const TAG: &str = "aether";
/// Asks for a test. `adb shell setprop` can change it, players cannot.
const SOAK_TEST: &CStr = c"debug.aether.soak_test";

/// The activity calls this on a thread of its own.
#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_tag(TAG).with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
    crate::report_panics();
    match play(app) {
        Ok(()) => log::info!("The game has ended"),
        Err(reason) => log::error!("The game cannot be played: {reason}"),
    }
    // The system would keep the process, and with it the old state, for the next start.
    std::process::exit(0);
}

fn play(app: AndroidApp) -> Result<(), String> {
    let pak = Pak::open(game(&app)?).map_err(|e| e.to_string())?;
    let events =
        EventLoop::with_user_event().with_android_app(app).build().map_err(|e| e.to_string())?;
    let settings = Settings { soak_test: soak_test(), size: None };
    let attributes = Window::default_attributes();
    let mut player = Player::new(&pak, settings, attributes, events.create_proxy())?;
    drop(pak);
    events.run_app(&mut player).map_err(|e| e.to_string())?;
    player.failure.map_or(Ok(()), Err)
}

/// Assets that are not compressed can be mapped straight from the app's file.
fn game(app: &AndroidApp) -> Result<MappedFile, String> {
    let asset = app.asset_manager().open(c"game.aetherpak").ok_or("the app contains no game")?;
    let part = asset
        .open_file_descriptor()
        .map_err(|e| format!("the game must not be compressed: {e}"))?;
    let (offset, size) = (part.offset as u64, part.size as u64);
    MappedFile::part(&part.fd.into(), offset, size).map_err(|e| e.to_string())
}

fn soak_test() -> Option<f32> {
    let mut value = [0u8; libc::PROP_VALUE_MAX as usize];
    // SAFETY: the name ends with a zero, and the buffer has the size that the system asks for.
    unsafe { libc::__system_property_get(SOAK_TEST.as_ptr(), value.as_mut_ptr().cast::<c_char>()) };
    let text = CStr::from_bytes_until_nul(&value).ok()?.to_str().ok()?;
    text.parse().ok().filter(|s: &f32| s.is_finite() && *s > 0.0)
}
