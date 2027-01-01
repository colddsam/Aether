//! The window, its events and the game in it.

use std::sync::Arc;

use aether_core::asset::Pak;
use aether_core::{CommandBus, CommandSource, EngineCommand, Transform};
use aether_game::{Game, PlayState, autoplay, package};
use aether_platform::Instant;
use aether_render::{CameraView, EditorCamera};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId};

use crate::gpu::Gpu;
use crate::keys;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    /// Plays by itself for so many seconds, measures and ends.
    pub soak_test: Option<f32>,
    /// Size of the window in pixels.
    pub size: Option<[u32; 2]>,
}

/// Sent when the graphics device is ready or cannot be used.
pub type Ready = Result<Gpu, String>;

pub struct Player {
    bus: CommandBus,
    game: Game,
    settings: Settings,
    attributes: WindowAttributes,
    window: Option<Arc<Window>>,
    proxy: EventLoopProxy<Ready>,
    gpu: Option<Gpu>,
    last_frame: Option<Instant>,
    /// Seconds and number of all frames.
    played: f32,
    frames: u32,
    /// When a test began to measure.
    measured_from: Option<f32>,
    /// Messages up to this one are printed.
    told: u64,
    #[cfg(feature = "telemetry")]
    report: Option<crate::report::Report>,
    /// Why the game had to end.
    pub failure: Option<String>,
}

impl Player {
    /// Reads the game's start scene.
    pub fn new(
        pak: &Pak,
        settings: Settings,
        attributes: WindowAttributes,
        proxy: EventLoopProxy<Ready>,
    ) -> Result<Self, String> {
        let manifest = package::manifest(pak).map_err(|e| e.to_string())?;
        package::use_primitives(pak).map_err(|e| e.to_string())?;
        let scene = package::scene(pak, &manifest.start_scene).map_err(|e| e.to_string())?;
        let mut bus = CommandBus::default();
        bus.dispatch(CommandSource::System, EngineCommand::LoadScene { scene })
            .map_err(|e| e.to_string())?;
        let mut attributes = attributes.with_title(manifest.title);
        if let Some([width, height]) = settings.size {
            attributes = attributes.with_inner_size(winit::dpi::PhysicalSize::new(width, height));
        }
        Ok(Self {
            bus,
            game: Game::default(),
            settings,
            attributes,
            window: None,
            proxy,
            gpu: None,
            last_frame: None,
            played: 0.0,
            frames: 0,
            measured_from: None,
            told: 0,
            #[cfg(feature = "telemetry")]
            report: None,
            failure: None,
        })
    }

    fn fail(&mut self, events: &ActiveEventLoop, reason: String) {
        log::error!("{reason}");
        #[cfg(target_arch = "wasm32")]
        crate::web::show_problem(&reason);
        self.failure = Some(reason);
        events.exit();
    }

    fn view(&self) -> CameraView {
        let scene = self.bus.scene();
        let camera = scene.cameras().first().copied();
        camera
            .and_then(|id| {
                Some(CameraView::from_entity(&scene.world_transform(id)?, &scene.shown_camera(id)?))
            })
            .unwrap_or_else(|| EditorCamera::default().view())
    }

    fn frame(&mut self, events: &ActiveEventLoop) {
        let Some(gpu) = &mut self.gpu else { return };
        let now = Instant::now();
        let seconds = self.last_frame.replace(now).map_or(0.0, |last| (now - last).as_secs_f32());
        self.played += seconds;
        self.frames += 1;
        if self.measured_from.is_none() && self.played >= WARM_UP && self.frames >= WARM_UP_FRAMES {
            self.measured_from = Some(self.played);
            #[cfg(feature = "telemetry")]
            if let Some(report) = &mut self.report {
                report.restart();
            }
        }
        if self.settings.soak_test.is_some() {
            let tick = self.game.ticks();
            self.game.input(|input| autoplay::keys(tick).for_each(|(k, down)| input.set(k, down)));
        }
        self.game.pass_time(seconds);
        self.game.simulate(&mut self.bus);
        #[cfg(feature = "telemetry")]
        if let Some(report) = &mut self.report {
            report.frame(seconds, self.game.ticks(), gpu);
        }
        gpu.window.request_redraw();
        let view = self.view();
        let ears = Transform::from_translation(view.eye).with_rotation(view.rotation);
        self.game.play_audio(&mut self.bus, ears);
        self.tell();
        let shown = self.gpu.as_mut().is_some_and(|gpu| gpu.draw(&self.bus, view));
        #[cfg(feature = "telemetry")]
        if let (Some(report), Some(gpu)) = (&mut self.report, &self.gpu) {
            report.worked(now.elapsed().as_secs_f32() - gpu.waited, gpu.milliseconds());
        }
        if !shown {
            // Nothing slows a window down that is not drawn.
            #[cfg(not(target_arch = "wasm32"))]
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let measured = self.measured_from.map_or(0.0, |from| self.played - from);
        let Some(wanted) = self.settings.soak_test else { return };
        #[cfg(feature = "telemetry")]
        if measured >= wanted
            && let (Some(mut report), Some(gpu)) = (self.report.take(), &self.gpu)
        {
            report.finish(self.game.ticks(), gpu);
        }
        if measured >= wanted + LINGER {
            self.gpu = None;
            events.exit();
        }
    }

    /// Passes on what scripts print and what goes wrong.
    fn tell(&mut self) {
        let next = self.bus.log().back().map_or(0, |e| e.sequence + 1);
        for entry in self.bus.log().iter().filter(|e| e.sequence >= self.told) {
            if entry.is_error {
                log::error!("{}", entry.message);
                // Computers without speakers can play, too.
                #[cfg(feature = "telemetry")]
                if !entry.message.starts_with("No sound")
                    && let Some(report) = &mut self.report
                {
                    report.error(&entry.message);
                }
            } else if entry.source == CommandSource::Script {
                log::info!("{}", entry.message);
            }
        }
        self.told = next;
    }
}

/// Seconds that a test goes on after measuring. A phone can only be photographed from the inside,
/// which would slow the game down while it is measured.
const LINGER: f32 = if cfg!(target_os = "android") { 20.0 } else { 0.0 };

/// Shaders and meshes are still prepared at first, which is not what a test wants to measure.
const WARM_UP: f32 = 2.0;
const WARM_UP_FRAMES: u32 = 30;

impl ApplicationHandler<Ready> for Player {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        events.set_control_flow(ControlFlow::Wait);
        if let Some(gpu) = &mut self.gpu {
            gpu.resume();
            self.last_frame = None;
            self.game.set_state(&mut self.bus, PlayState::Playing);
            gpu.window.request_redraw();
            return;
        }
        if self.window.is_some() {
            return;
        }
        let window = match events.create_window(self.attributes.clone()) {
            Ok(window) => Arc::new(window),
            Err(error) => return self.fail(events, format!("no window could be opened: {error}")),
        };
        self.window = Some(window.clone());
        let ready = Gpu::new(window, self.settings.soak_test.is_none());
        let proxy = self.proxy.clone();
        let send = async move {
            // Nobody listens any more if the game was closed meanwhile.
            let _ = proxy.send_event(ready.await);
        };
        #[cfg(target_arch = "wasm32")]
        aether_platform::spawn(send);
        #[cfg(not(target_arch = "wasm32"))]
        pollster::block_on(send);
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.game.set_state(&mut self.bus, PlayState::Paused);
        if let Some(gpu) = &mut self.gpu {
            gpu.suspend();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, ready: Ready) {
        let gpu = match ready {
            Ok(gpu) => gpu,
            Err(reason) => return self.fail(events, reason),
        };
        log::info!("{} ({})", gpu.info.name, gpu.info.backend);
        self.bus.adapt_to_device(true);
        self.bus.set_render_support(gpu.support.clone());
        let (tier, light) = (self.bus.render_tier(), self.bus.gi_mode());
        log::info!("{}, reflected light: {}", tier.name(), light.name());
        #[cfg(feature = "telemetry")]
        {
            self.report = Some(crate::report::Report::new(&gpu, tier));
        }
        gpu.window.request_redraw();
        self.gpu = Some(gpu);
        self.game.set_state(&mut self.bus, PlayState::Playing);
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::RedrawRequested => self.frame(events),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::Focused(false) => self.game.input(|input| input.clear()),
            WindowEvent::KeyboardInput { event, .. } if !event.repeat => {
                let down = event.state == ElementState::Pressed;
                let Some(name) = keys::name(&event) else { return };
                if down
                    && name == "f11"
                    && let Some(window) = &self.window
                {
                    let full = window.fullscreen().is_none();
                    window.set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
                }
                // A test plays by itself.
                if self.settings.soak_test.is_none() {
                    self.game.input(|input| input.set(&name, down));
                }
            }
            _ => {}
        }
    }
}
