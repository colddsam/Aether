//! Ties the engine together: runs interface actions and agent requests through the command
//! bus, renders the viewport, and handles files.

use aether_core::dcc::material_graph::GraphEdit;
use aether_core::dcc::{ImageFile, ImageId, NodeId, NodeKind};
use aether_core::{CommandBus, CommandSource, EngineCommand, EntityId, GraphId, SceneDocument};
use aether_platform::{FileEvent, FileFilter, FileLocation, FileService, Instant};
use aether_render::{FrameInput, FrameStats, Msaa, Renderer, ViewTarget, wgpu};
use aether_ui::{
    EditorState, EditorUi, FrameTimes, McpStatus, PendingStep, PlayState, UiAction, UiContext,
};
use eframe::egui;
use egui_wgpu::RenderState;

use crate::options::Options;
use crate::starter::starter_scene;

const SCENE_FILES: FileFilter = FileFilter { description: "Aether scene", extensions: &["aether"] };
const MODEL_FILES: FileFilter = FileFilter { description: "glTF binary", extensions: &["glb"] };
const IMAGE_FILES: FileFilter =
    FileFilter { description: "PNG or JPEG image", extensions: &["png", "jpg", "jpeg"] };
const TITLE: &str = "Aether Editor";

fn wgpu_options(backends: wgpu::Backends) -> egui_wgpu::WgpuConfiguration {
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = backends;
    egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_native(options: Options) -> eframe::Result {
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1500.0, 920.0])
            .with_min_inner_size([760.0, 480.0]),
        renderer: eframe::Renderer::Wgpu,
        // OpenGL is left out: it cannot be relied on for compute shaders.
        wgpu_options: wgpu_options(wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY)),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        native_options,
        Box::new(|creation| Ok(Box::new(App::new(creation, options)?))),
    )
}

#[cfg(target_arch = "wasm32")]
pub async fn run_web() {
    let document = web_sys::window().and_then(|w| w.document());
    let element = |id: &str| document.as_ref().and_then(|d| d.get_element_by_id(id));
    let result = match element("aether").map(wasm_cast) {
        Some(Some(canvas)) => {
            let options = eframe::WebOptions {
                wgpu_options: wgpu_options(wgpu::Backends::BROWSER_WEBGPU),
                ..Default::default()
            };
            eframe::WebRunner::new()
                .start(
                    canvas,
                    options,
                    Box::new(|creation| Ok(Box::new(App::new(creation, Options::default())?))),
                )
                .await
                .map_err(|e| format!("{e:?}"))
        }
        _ => Err("the page has no canvas".to_owned()),
    };
    if let Some(message) = element("message") {
        match result {
            Ok(()) => message.remove(),
            Err(error) => {
                log::error!("Aether could not start: {error}");
                message.set_text_content(Some(
                    "Aether could not start. It needs a browser with WebGPU, such as a current \
                     Chrome or Edge.",
                ));
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn wasm_cast(element: web_sys::Element) -> Option<web_sys::HtmlCanvasElement> {
    use eframe::wasm_bindgen::JsCast;
    element.dyn_into().ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn set_window_title(ctx: &egui::Context, title: &str) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.to_owned()));
}

#[cfg(target_arch = "wasm32")]
fn set_window_title(_: &egui::Context, title: &str) {
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        document.set_title(title);
    }
}

/// What a file operation was for.
enum FileTag {
    Scene,
    /// Saving the scene as it was at this save point.
    SavedScene(u64),
    Model,
    /// A picture for an image node.
    Image {
        graph: GraphId,
        node: NodeId,
    },
}

/// The viewport's GPU resources.
struct Viewport {
    gpu: RenderState,
    renderer: Renderer,
    target: ViewTarget,
    texture: egui::TextureId,
    stats: FrameStats,
}

impl Viewport {
    fn new(gpu: RenderState) -> Result<Self, aether_render::UnsupportedDevice> {
        let renderer = Renderer::new(&gpu.device, &gpu.queue)?;
        let target = renderer.create_target(&gpu.device, [16, 16], Msaa::default());
        let texture = gpu.renderer.write().register_native_texture(
            &gpu.device,
            target.output_view(),
            wgpu::FilterMode::Linear,
        );
        Ok(Self { gpu, renderer, target, texture, stats: FrameStats::default() })
    }

    fn render(&mut self, bus: &CommandBus, state: &EditorState, pixels_per_point: f32) {
        let Self { gpu, renderer, target, .. } = self;
        if target.size() != state.viewport_pixels || target.msaa() != state.msaa {
            *target = renderer.create_target(&gpu.device, state.viewport_pixels, state.msaa);
            gpu.renderer.write().update_egui_texture_from_wgpu_texture(
                &gpu.device,
                target.output_view(),
                wgpu::FilterMode::Linear,
                self.texture,
            );
        }
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("viewport") });
        let input = FrameInput {
            scene: bus.scene(),
            camera: state.camera.view(),
            selected: state.outlined(),
            show_grid: state.show_grid,
            sculpted: state.sculpted(),
            overlay: state.overlay(pixels_per_point),
        };
        self.stats = renderer.render(&gpu.device, &gpu.queue, &mut encoder, target, &input);
        gpu.queue.submit([encoder.finish()]);
    }
}

/// MCP servers and the queue their requests arrive on.
#[cfg(not(target_arch = "wasm32"))]
struct Agents {
    handle: aether_agent::AgentHandle,
    queue: aether_agent::AgentQueue,
    http: Option<aether_agent::HttpServer>,
    _stdio: Option<aether_agent::StdioServer>,
}

struct App {
    bus: CommandBus,
    ui: EditorUi,
    state: EditorState,
    viewport: Viewport,
    adapter: String,
    files: FileService<FileTag>,
    file: Option<FileLocation>,
    /// What to do once a save that is in progress succeeds.
    after_save: Option<PendingStep>,
    quitting: bool,
    title: String,
    play: PlayState,
    play_seconds: f32,
    frame_times: FrameTimes,
    last_frame: Option<Instant>,
    mcp: McpStatus,
    #[cfg(not(target_arch = "wasm32"))]
    agents: Agents,
}

impl App {
    fn new(
        creation: &eframe::CreationContext<'_>,
        options: Options,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        aether_ui::apply_theme(&creation.egui_ctx);
        let gpu = creation.wgpu_render_state.clone().ok_or("wgpu is not available")?;
        let adapter = gpu.adapter.get_info().name;
        let waker = || {
            let ctx = creation.egui_ctx.clone();
            move || ctx.request_repaint()
        };
        #[cfg(not(target_arch = "wasm32"))]
        let (agents, mcp) = {
            let (handle, queue) = aether_agent::agent_queue(waker());
            let stdio = options
                .mcp_stdio
                .then(|| aether_agent::StdioServer::start(handle.clone()))
                .transpose()?;
            let mcp = McpStatus { available: true, stdio: stdio.is_some(), http_url: None };
            (Agents { handle, queue, http: None, _stdio: stdio }, mcp)
        };
        #[cfg(target_arch = "wasm32")]
        let mcp = McpStatus::default();

        let mut app = Self {
            bus: CommandBus::default(),
            ui: EditorUi::default(),
            state: EditorState::default(),
            viewport: Viewport::new(gpu)?,
            adapter,
            files: FileService::new(waker()),
            file: None,
            after_save: None,
            quitting: false,
            title: String::new(),
            play: PlayState::default(),
            play_seconds: 0.0,
            frame_times: FrameTimes::default(),
            last_frame: None,
            mcp,
            #[cfg(not(target_arch = "wasm32"))]
            agents,
        };
        app.load(starter_scene(), None);
        app.open_at_launch(&options);
        Ok(app)
    }

    #[cfg(target_arch = "wasm32")]
    fn open_at_launch(&mut self, _: &Options) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn open_at_launch(&mut self, options: &Options) {
        if let Some(path) = &options.scene {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            match std::fs::read(path) {
                Ok(contents) => {
                    let location = FileLocation { name, path: Some(path.clone()) };
                    self.open_document(location, &contents);
                }
                Err(e) => self.report(format!("Could not open {}: {e}", path.display()), true),
            }
        }
        if let Some(port) = options.mcp_http {
            self.start_http(port);
        }
    }

    fn report(&mut self, message: impl Into<String>, is_error: bool) {
        self.bus.note(CommandSource::System, message, is_error);
    }

    // ---- scene files -------------------------------------------------------------------

    fn load(&mut self, scene: SceneDocument, file: Option<FileLocation>) {
        self.set_play(PlayState::Stopped);
        if self.bus.dispatch(CommandSource::System, EngineCommand::LoadScene { scene }).is_ok() {
            self.file = file;
            self.state.selection = None;
        }
    }

    fn open_document(&mut self, location: FileLocation, contents: &[u8]) {
        let Ok(text) = std::str::from_utf8(contents) else {
            self.report(format!("Could not open {}: it is not a text file", location.name), true);
            return;
        };
        match SceneDocument::from_json(text) {
            Ok(scene) => self.load(scene, Some(location)),
            Err(e) => self.report(format!("Could not open {}: {e}", location.name), true),
        }
    }

    fn save(&mut self, ask: bool) {
        let tag = FileTag::SavedScene(self.bus.save_point());
        let json = match self.bus.document().to_json() {
            Ok(json) => json.into_bytes(),
            Err(error) => {
                self.after_save = None;
                self.report(format!("Could not save: {error}"), true);
                return;
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(location) = self.file.clone().filter(|_| !ask) {
            self.files.save(location, json, tag);
            return;
        }
        let _ = ask;
        let name = self.file.as_ref().map_or("Untitled.aether", |f| f.name.as_str());
        self.files.save_as(SCENE_FILES, name, json, tag);
    }

    fn poll_files(&mut self, ctx: &egui::Context) {
        while let Some(event) = self.files.poll() {
            match event {
                FileEvent::Opened { location, contents, tag: FileTag::Model } => {
                    self.import_model(&location.name, &contents);
                }
                FileEvent::Opened { location, contents, tag: FileTag::Image { graph, node } } => {
                    self.use_image(&location.name, contents, graph, node);
                }
                FileEvent::Opened { location, contents, .. } => {
                    self.open_document(location, &contents);
                }
                FileEvent::Saved { location, tag } => {
                    self.report(format!("Saved {}", location.name), false);
                    let FileTag::SavedScene(save_point) = tag else { continue };
                    self.file = Some(location);
                    self.bus.mark_saved_at(save_point);
                    if let Some(step) = self.after_save.take() {
                        // Asks again if something changed while the save was running.
                        self.request(ctx, step);
                    }
                }
                FileEvent::Cancelled => self.after_save = None,
                FileEvent::Failed(message) => {
                    self.after_save = None;
                    self.report(message, true);
                }
            }
        }
    }

    fn import_model(&mut self, file_name: &str, contents: &[u8]) {
        let name = file_name.strip_suffix(".glb").unwrap_or(file_name);
        match aether_core::interchange::import_glb(self.bus.scene(), contents, name) {
            Ok(command) => {
                if let Ok(report) = self.bus.dispatch(CommandSource::Editor, command) {
                    self.state.selection = report.created.first().copied();
                }
            }
            Err(e) => self.report(format!("Could not import {file_name}: {e}"), true),
        }
    }

    /// Adds a picture to the scene and shows it in an image node.
    fn use_image(&mut self, file_name: &str, contents: Vec<u8>, graph: GraphId, node: NodeId) {
        let file = match ImageFile::new(contents) {
            Ok(file) => file,
            Err(e) => return self.report(format!("Could not open {file_name}: {e}"), true),
        };
        let scene = self.bus.scene();
        // The node may be gone by the time the file was chosen.
        let current = scene.graph(graph).and_then(|g| g.graph.node(node)).map(|n| &n.kind);
        let Some(&NodeKind::ImageTexture { color_space, .. }) = current else { return };
        let image = ImageId(scene.next_asset_id());
        let kind = NodeKind::ImageTexture { image: Some(image), color_space };
        let command = EngineCommand::Batch {
            label: format!("Use image {file_name}"),
            commands: vec![
                EngineCommand::AddImage { id: Some(image), name: file_name.to_owned(), file },
                EngineCommand::EditGraph {
                    id: graph,
                    edits: vec![GraphEdit::SetKind { id: node, kind }],
                },
            ],
        };
        // Failures are already in the log.
        let _ = self.bus.dispatch(CommandSource::Editor, command);
    }

    fn export_model(&mut self, root: Option<EntityId>) {
        let scene = self.bus.scene();
        let name = match root.and_then(|id| scene.name(id)) {
            Some(name) => name.replace(|c: char| !c.is_alphanumeric() && !" -_".contains(c), "_"),
            None => self.file_name().trim_end_matches(".aether").to_owned(),
        };
        match aether_core::interchange::export_glb(scene, root) {
            Ok((data, warnings)) => {
                for warning in warnings {
                    self.report(warning, false);
                }
                self.files.save_as(MODEL_FILES, &format!("{name}.glb"), data, FileTag::Model);
            }
            Err(e) => self.report(format!("Could not export: {e}"), true),
        }
    }

    /// Runs a step that discards the scene, asking first if there are unsaved changes.
    fn request(&mut self, ctx: &egui::Context, step: PendingStep) {
        if self.bus.is_dirty() {
            self.state.confirm = Some(step);
        } else {
            self.perform(ctx, step);
        }
    }

    fn perform(&mut self, ctx: &egui::Context, step: PendingStep) {
        match step {
            PendingStep::NewScene => self.load(starter_scene(), None),
            PendingStep::OpenScene => self.files.open(SCENE_FILES, FileTag::Scene),
            PendingStep::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    // ---- actions -----------------------------------------------------------------------

    fn set_play(&mut self, play: PlayState) {
        match (self.play, play) {
            (PlayState::Stopped, PlayState::Playing) => {
                self.bus.begin_play();
                self.play_seconds = 0.0;
            }
            // There is nothing to pause.
            (PlayState::Stopped, PlayState::Paused) => return,
            (_, PlayState::Stopped) => {
                if let Err(error) = self.bus.end_play() {
                    self.report(format!("Could not restore the scene: {error}"), true);
                    return;
                }
            }
            _ => {}
        }
        self.play = play;
    }

    fn run_actions(&mut self, ctx: &egui::Context) {
        // Taken and put back, so the buffer is reused.
        let mut actions = std::mem::take(&mut self.state.actions);
        for action in actions.drain(..) {
            match action {
                UiAction::Command { command, gesture, from_console } => {
                    let source =
                        if from_console { CommandSource::Console } else { CommandSource::Editor };
                    // Failures are already in the log.
                    let _ = self.state.dispatch(&mut self.bus, source, *command, gesture);
                }
                UiAction::CancelGesture(gesture) => {
                    if let Err(error) = self.bus.cancel_gesture(gesture) {
                        self.report(format!("Could not cancel: {error}"), true);
                    }
                }
                UiAction::OpenImage { graph, node } => {
                    self.files.open(IMAGE_FILES, FileTag::Image { graph, node });
                }
                UiAction::Note { message, is_error } => {
                    self.bus.note(CommandSource::Console, message, is_error);
                }
                UiAction::Request(step) => self.request(ctx, step),
                UiAction::DiscardThen(step) => self.perform(ctx, step),
                UiAction::SaveThen(step) => {
                    self.after_save = Some(step);
                    self.save(false);
                }
                UiAction::Save => self.save(false),
                UiAction::SaveAs => self.save(true),
                UiAction::ImportModel => self.files.open(MODEL_FILES, FileTag::Model),
                UiAction::ExportModel(root) => self.export_model(root),
                UiAction::SetPlay(play) => self.set_play(play),
                UiAction::SetMcpHttp(enabled) => self.set_http(enabled),
            }
        }
        self.state.actions = actions;
    }

    #[cfg(target_arch = "wasm32")]
    fn set_http(&mut self, _: bool) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn set_http(&mut self, enabled: bool) {
        if enabled {
            self.start_http(aether_agent::HttpServer::DEFAULT_PORT);
        } else {
            self.agents.http = None;
            self.mcp.http_url = None;
            self.report("MCP server stopped", false);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_http(&mut self, port: u16) {
        match aether_agent::HttpServer::start(self.agents.handle.clone(), port) {
            Ok(server) => {
                self.report(format!("MCP server listening at {}", server.url()), false);
                self.mcp.http_url = Some(server.url());
                self.agents.http = Some(server);
            }
            Err(e) => self.report(format!("Could not start MCP on port {port}: {e}"), true),
        }
    }

    // ---- agent requests ----------------------------------------------------------------

    #[cfg(target_arch = "wasm32")]
    fn poll_agents(&mut self) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn poll_agents(&mut self) {
        use aether_agent::protocol::{AgentRequest, handle_inspect, handle_mutate};
        while let Some(pending) = self.agents.queue.poll() {
            let (request, reply) = pending.split();
            reply(match request {
                AgentRequest::Inspect(params) => handle_inspect(&mut self.bus, &params),
                AgentRequest::Mutate(params) => {
                    let loads_scene = params.loads_scene();
                    let result = handle_mutate(&mut self.bus, params);
                    if loads_scene && result.is_ok() {
                        // Saving must not overwrite the file of the previous scene.
                        self.file = None;
                        self.state.selection = None;
                    }
                    result
                }
                AgentRequest::Studio(request) => {
                    let file = self.file.as_ref().and_then(|f| f.path.as_deref());
                    aether_agent::studio::handle(&mut self.bus, request, file)
                }
                AgentRequest::Capture(params) => {
                    let result = self.capture(&params);
                    let (message, failed) = match &result {
                        Ok(_) => ("viewport_capture".to_owned(), false),
                        Err(error) => (format!("viewport_capture failed: {error}"), true),
                    };
                    self.bus.note(CommandSource::Agent, message, failed);
                    result
                }
            });
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn capture(
        &mut self,
        params: &aether_agent::protocol::CaptureParams,
    ) -> aether_agent::protocol::AgentResult {
        use aether_agent::protocol::{AgentReply, CapturedImage};
        use aether_render::CameraView;

        let size = params.validated_size()?;
        let scene = self.bus.scene();
        let camera = if let Some(id) = params.camera_entity {
            let camera = scene.camera(id).ok_or_else(|| format!("entity {id} has no camera"))?;
            let world = scene.world_transform(id).ok_or("the camera has no transform")?;
            CameraView::from_entity(&world, &camera)
        } else if let Some(c) = &params.camera {
            let fov = c.fov_y_degrees.unwrap_or(50.0).to_radians();
            CameraView::looking_at(c.position.into(), c.target.into(), fov, 0.05)
        } else {
            self.state.camera.view()
        };
        let input = FrameInput {
            scene,
            camera,
            selected: None,
            show_grid: params.show_grid,
            sculpted: None,
            overlay: None,
        };
        let Viewport { gpu, renderer, .. } = &mut self.viewport;
        let image =
            aether_render::capture(renderer, &gpu.device, &gpu.queue, size, Msaa::X4, &input)
                .map_err(|e| e.to_string())?;
        Ok(AgentReply::Image(CapturedImage {
            width: image.width,
            height: image.height,
            rgba: image.rgba,
        }))
    }

    // ---- frame -------------------------------------------------------------------------

    fn file_name(&self) -> &str {
        self.file.as_ref().map_or("Untitled", |f| f.name.as_str())
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let marker = if self.bus.is_dirty() { "*" } else { "" };
        let title = format!("{}{marker} - {TITLE}", self.file_name());
        if title != self.title {
            set_window_title(ctx, &title);
            self.title = title;
        }
    }
}

impl eframe::App for App {
    /// Also runs while the window is hidden, so agents keep getting answers.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll_agents();
        self.poll_files(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.bus.is_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.state.confirm = Some(PendingStep::Quit);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        if let Some(last) = self.last_frame.replace(now) {
            let seconds = (now - last).as_secs_f32();
            self.frame_times.push(seconds);
            if self.play == PlayState::Playing {
                self.play_seconds += seconds;
            }
        }

        let Self { ui: editor, state, .. } = self;
        let context = UiContext {
            bus: &self.bus,
            stats: self.viewport.stats,
            frame_times: &self.frame_times,
            viewport_texture: self.viewport.texture,
            mcp: &self.mcp,
            play: self.play,
            play_seconds: self.play_seconds,
            file_name: self.file.as_ref().map_or("Untitled", |f| f.name.as_str()),
            adapter: &self.adapter,
            graph_error: state
                .selection
                .and_then(|id| self.bus.scene().material_graph(id))
                .and_then(|graph| self.viewport.renderer.graph_error(graph)),
        };
        editor.show(ui, state, &context);
        self.run_actions(&ctx);
        self.update_title(&ctx);
        // Rendered now and shown by egui later in this same frame.
        self.viewport.render(&self.bus, &self.state, ctx.pixels_per_point());

        if self.state.realtime || self.state.interacting || self.play == PlayState::Playing {
            ctx.request_repaint();
        }
    }
}
