//! Browsers: the page loads the game and starts it with a click, so that it may play sound.

use aether_core::asset::Pak;
use wasm_bindgen::prelude::*;
use winit::event_loop::EventLoop;
use winit::platform::web::{EventLoopExtWebSys, WindowAttributesExtWebSys};
use winit::window::Window;

use crate::player::{Player, Settings};

struct Console;

impl log::Log for Console {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn || metadata.target().starts_with("aether")
    }
    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let text = JsValue::from(record.args().to_string());
            match record.level() {
                log::Level::Error => web_sys::console::error_1(&text),
                log::Level::Warn => web_sys::console::warn_1(&text),
                _ => web_sys::console::log_1(&text),
            }
        }
    }
    fn flush(&self) {}
}

/// Tells the page why the game had to stop.
pub fn show_problem(reason: &str) {
    let show = js_sys::Reflect::get(&js_sys::global(), &"aetherProblem".into());
    if let Some(show) = show.ok().and_then(|f| f.dyn_into::<js_sys::Function>().ok()) {
        let _ = show.call1(&JsValue::NULL, &reason.into());
    }
}

/// Starts the game in a canvas. With `soak_seconds` it plays by itself for so long, measures and
/// ends.
#[wasm_bindgen]
pub fn start(
    canvas: web_sys::HtmlCanvasElement,
    pak: Vec<u8>,
    soak_seconds: Option<f32>,
) -> Result<(), JsValue> {
    if log::set_logger(&Console).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(|info| {
        web_sys::console::error_1(&info.to_string().into());
        show_problem("an error happened");
    }));
    crate::report_panics();
    let play = || -> Result<(), String> {
        let pak = Pak::open(pak).map_err(|e| e.to_string())?;
        let events = EventLoop::with_user_event().build().map_err(|e| e.to_string())?;
        let attributes = Window::default_attributes().with_canvas(Some(canvas));
        let settings = Settings { soak_test: soak_seconds.filter(|s| *s > 0.0), size: None };
        let player = Player::new(&pak, settings, attributes, events.create_proxy())?;
        events.spawn_app(player);
        Ok(())
    };
    play().map_err(|e| js_sys::Error::new(&e).into())
}
