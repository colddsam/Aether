//! The window's surface and everything that draws into it.

use std::sync::Arc;

use aether_core::{CommandBus, RenderSupport};
use aether_platform::Instant;
use aether_render::{
    CameraView, FrameInput, FrameStats, Presenter, Renderer, ViewSettings, ViewTarget, wgpu,
};
use winit::window::Window;

pub struct Gpu {
    pub window: Arc<Window>,
    pub info: wgpu::AdapterInfo,
    pub support: RenderSupport,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// Missing while the app is in the background on phones.
    surface: Option<wgpu::Surface<'static>>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    target: ViewTarget,
    presenter: Presenter,
    pub stats: FrameStats,
    /// Seconds that the last frame waited for the window.
    pub waited: f32,
}

impl Gpu {
    /// `wait_for_screen` limits the frame rate to that of the screen.
    pub async fn new(window: Arc<Window>, wait_for_screen: bool) -> Result<Self, String> {
        let mut description = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        if cfg!(target_arch = "wasm32") {
            description.backends = wgpu::Backends::BROWSER_WEBGPU;
        }
        let instance = wgpu::Instance::new(description);
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| format!("no graphics device can run this game: {e}"))?;
        let (device, queue) = adapter
            .request_device(&aether_render::device_descriptor(&adapter))
            .await
            .map_err(|e| e.to_string())?;
        let info = adapter.get_info();
        let support = aether_render::detect(&info, &device);
        let size = window.inner_size();
        let capabilities = surface.get_capabilities(&adapter);
        let format = Presenter::choose_format(&capabilities.formats)
            .ok_or("the graphics device cannot show pictures in this window")?;
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the graphics device cannot show pictures in this window")?;
        config.format = format;
        config.present_mode = if wait_for_screen {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        surface.configure(&device, &config);
        let renderer = Renderer::new(&device, &queue).map_err(|e| e.to_string())?;
        let target =
            renderer.create_target(&device, [config.width, config.height], ViewSettings::default());
        let mut presenter = Presenter::new(&device, format);
        presenter.show(&device, &target);
        Ok(Self {
            window,
            info,
            support,
            instance,
            adapter,
            device,
            queue,
            surface: Some(surface),
            config,
            renderer,
            target,
            presenter,
            stats: FrameStats::default(),
            waited: 0.0,
        })
    }

    pub fn size(&self) -> [u32; 2] {
        [self.config.width, self.config.height]
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let most = self.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.min(most), height.min(most));
        if width > 0 && height > 0 && self.size() != [width, height] {
            (self.config.width, self.config.height) = (width, height);
            self.configure();
        }
    }

    fn configure(&self) {
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
    }

    /// Phones take the surface away from apps in the background.
    pub fn suspend(&mut self) {
        self.surface = None;
    }

    pub fn resume(&mut self) {
        match self.instance.create_surface(self.window.clone()) {
            Ok(surface) if self.adapter.is_surface_supported(&surface) => {
                self.surface = Some(surface);
                let size = self.window.inner_size();
                self.resize(size.width, size.height);
                self.configure();
            }
            Ok(_) => log::error!("the window cannot be drawn into any more"),
            Err(error) => log::error!("the window cannot be drawn into: {error}"),
        }
    }

    /// Draws the scene. Returns whether the window showed it; minimised ones do not.
    pub fn draw(&mut self, bus: &CommandBus, camera: CameraView) -> bool {
        use wgpu::CurrentSurfaceTexture::*;
        let size = self.window.inner_size();
        let Some(surface) = self.surface.as_ref().filter(|_| size.width > 0 && size.height > 0)
        else {
            return false;
        };
        let start = Instant::now();
        let texture = surface.get_current_texture();
        self.waited = start.elapsed().as_secs_f32();
        let (frame, reconfigure) = match texture {
            Success(frame) => (frame, false),
            Suboptimal(frame) => (frame, true),
            Outdated => {
                self.configure();
                return true;
            }
            Lost => {
                self.resume();
                return true;
            }
            Timeout | Occluded | Validation => return false,
        };
        let settings = ViewSettings::of(bus);
        if self.target.size() != self.size() || self.target.settings() != settings {
            let size = self.size();
            self.renderer.change_target(&self.device, &mut self.target, size, settings);
            self.presenter.show(&self.device, &self.target);
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("game") });
        let input = FrameInput::game(bus.scene(), camera);
        self.stats =
            self.renderer.render(&self.device, &self.queue, &mut encoder, &mut self.target, &input);
        self.presenter.draw(&mut encoder, &frame.texture.create_view(&Default::default()));
        self.queue.submit([encoder.finish()]);
        self.window.pre_present_notify();
        let start = Instant::now();
        self.queue.present(frame);
        self.waited += start.elapsed().as_secs_f32();
        if reconfigure {
            self.configure();
        }
        true
    }

    /// Milliseconds that the graphics device needs for a frame, or 0 if it does not tell.
    #[cfg(feature = "telemetry")]
    pub fn milliseconds(&self) -> f32 {
        self.renderer.pass_times().map_or(0.0, |times| times.iter().map(|t| t.milliseconds).sum())
    }

    /// Bytes that the renderer has allocated.
    #[cfg(feature = "telemetry")]
    pub fn memory(&self) -> u64 {
        self.renderer.memory(&self.target).iter().map(|m| m.bytes).sum()
    }
}
