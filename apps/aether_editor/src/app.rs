//! Ties the engine together: runs interface actions and agent requests through the command
//! bus, renders the viewport, and handles files.

use std::sync::{Arc, LazyLock};

use aether_core::dcc::material_graph::GraphEdit;
use aether_core::dcc::{ImageId, NodeId, NodeKind};
use aether_core::{
    CommandBus, CommandSource, EngineCommand, EntityId, GraphId, LinkId, SceneDocument, Transform,
};
use aether_game::{Game, PlayState};
#[cfg(target_arch = "wasm32")]
use aether_interchange::link::Report;
use aether_interchange::link::{self, Package, Side};
use aether_interchange::textures::{self, TextureFormat};
use aether_interchange::{Error, Format, Source, no_files};
use aether_platform::{FileEvent, FileFilter, FileLocation, FileService, Instant};
use aether_render::{FrameInput, FrameStats, Renderer, ViewSettings, ViewTarget, wgpu};
use aether_ui::{
    BlenderStatus, EditorMode, EditorState, EditorUi, FrameTimes, McpStatus, PendingStep, Posing,
    UiAction, UiContext,
};
use eframe::egui;
use egui_wgpu::RenderState;

use crate::exports::{End, Exports};
use crate::options::Options;
use crate::starter::starter_scene;

const SCENE_FILES: FileFilter = FileFilter { description: "Aether scene", extensions: &["aether"] };
static MODEL_EXTENSIONS: LazyLock<Vec<&'static str>> = LazyLock::new(Format::import_extensions);
static IMAGE_EXTENSIONS: LazyLock<Vec<&'static str>> =
    LazyLock::new(TextureFormat::import_extensions);
const SPLAT_FILES: FileFilter =
    FileFilter { description: "Gaussian splats", extensions: &["ply", "splat"] };
static LINKED_EXTENSIONS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| std::iter::once("blend").chain(Format::import_extensions()).collect());
const PACKAGE_FILES: FileFilter =
    FileFilter { description: "Aether package", extensions: &["aetherlink"] };
const SOUND_FILES: FileFilter = FileFilter { description: "Sound", extensions: &["wav", "ogg"] };
const TITLE: &str = "Aether Editor";
const ONE_FILE: &str = "Could not export: this needs several files, but a browser can only save \
                        one. Use .glb or .usdz instead";

#[cfg(target_arch = "wasm32")]
/// What the log says about an exchange with Blender, and whether it is an error.
fn package_messages(report: &Report) -> Vec<(String, bool)> {
    let (added, changed, removed) = (report.added, report.changed, report.removed);
    let mut out =
        vec![(format!("From Blender: {added} added, {changed} changed, {removed} removed"), false)];
    out.extend(report.warnings.iter().map(|w| (w.clone(), false)));
    if !report.conflicts.is_empty() {
        let count = report.conflicts.len();
        let text = format!("{count} changes were left out, because both sides made them");
        out.push((text, true));
    }
    out
}

/// Takes over a package from a file while there is no live link.
#[cfg(target_arch = "wasm32")]
fn open_package(bus: &mut CommandBus, package: &Package) -> Vec<(String, bool)> {
    let received = link::receive(bus.scene(), package, None, &link::Choices::new());
    let done = received.map_err(|e| e.to_string()).and_then(|received| {
        if let Some(command) = received.command {
            bus.dispatch(CommandSource::Editor, command).map_err(|e| e.to_string())?;
        }
        Ok(received.report)
    });
    match done {
        Ok(report) => package_messages(&report),
        Err(error) => vec![(format!("Could not take over the package: {error}"), true)],
    }
}

fn wgpu_options(backends: wgpu::Backends) -> egui_wgpu::WgpuConfiguration {
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = backends;
    setup.device_descriptor = Arc::new(aether_render::device_descriptor);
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
    /// What the add-on in Blender saved.
    BlenderPackage,
    /// One that stays linked.
    LinkedFile,
    Splats,
    /// A sound for an entity.
    Sound(EntityId),
    /// A picture for an image node.
    Image {
        graph: GraphId,
        node: NodeId,
    },
}

/// What an export for another program ends with.
enum Exported {
    /// Files for the user, who says where they go.
    Files { format: Format, for_unreal: bool, out: Result<aether_interchange::Exported, Error> },
    /// An answer, and the way to the agent.
    #[cfg(not(target_arch = "wasm32"))]
    Answer(
        aether_agent::protocol::AgentResult,
        Box<dyn FnOnce(aether_agent::protocol::AgentResult) + Send>,
    ),
}

/// The viewport's GPU resources.
struct Viewport {
    gpu: RenderState,
    renderer: Renderer,
    target: ViewTarget,
    texture: egui::TextureId,
    stats: FrameStats,
    /// Averaged over some frames.
    cpu_milliseconds: f32,
    /// Frames to draw until a still image has settled.
    unsettled: u32,
    /// Scene revision and camera of the last frame.
    shown: Option<(u64, aether_render::CameraView)>,
}

impl Viewport {
    fn new(gpu: RenderState) -> Result<Self, aether_render::UnsupportedDevice> {
        let renderer = Renderer::new(&gpu.device, &gpu.queue)?;
        let target = renderer.create_target(&gpu.device, [16, 16], ViewSettings::default());
        let texture = gpu.renderer.write().register_native_texture(
            &gpu.device,
            target.output_view(),
            wgpu::FilterMode::Linear,
        );
        let stats = FrameStats::default();
        Ok(Self {
            gpu,
            renderer,
            target,
            texture,
            stats,
            cpu_milliseconds: 0.0,
            unsettled: 0,
            shown: None,
        })
    }

    fn render(&mut self, bus: &CommandBus, state: &EditorState, pixels_per_point: f32) {
        let start = Instant::now();
        let Self { gpu, renderer, target, .. } = self;
        let settings = ViewSettings { msaa: state.msaa, ..ViewSettings::of(bus) };
        let view = Some((bus.revision(), state.view(bus.scene())));
        if target.size() != state.viewport_pixels || target.settings() != settings {
            let size = state.viewport_pixels;
            renderer.change_target(&gpu.device, target, size, settings);
            self.shown = None;
            gpu.renderer.write().update_egui_texture_from_wgpu_texture(
                &gpu.device,
                target.output_view(),
                wgpu::FilterMode::Linear,
                self.texture,
            );
        }
        let still = self.shown == view && !state.interacting && !renderer.is_preparing();
        self.unsettled =
            if still { self.unsettled.saturating_sub(1) } else { settings.frames_to_settle() };
        self.shown = view;
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("viewport") });
        let input = FrameInput {
            scene: bus.scene(),
            camera: state.view(bus.scene()),
            selected: state.outlined(),
            show_grid: state.show_grid,
            sculpted: state.sculpted(),
            overlay: state.overlay(pixels_per_point),
        };
        renderer.show_weights(state.weight_overlay(bus.scene()));
        self.stats = renderer.render(&gpu.device, &gpu.queue, &mut encoder, target, &input);
        gpu.queue.submit([encoder.finish()]);
        let milliseconds = (Instant::now() - start).as_secs_f32() * 1000.0;
        self.cpu_milliseconds += (milliseconds - self.cpu_milliseconds) * 0.1;
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Viewport {
    /// Everything that was measured, for agents.
    fn report(&self, adapter: &str, frames: &FrameTimes) -> aether_agent::render::RenderReport {
        use aether_agent::render::{Measure, MeshletCounts, Named, RenderReport};
        let stats = self.stats;
        let times = self.renderer.pass_times();
        let memory = self.renderer.memory(&self.target);
        let mib = |bytes: u64| bytes as f32 / (1 << 20) as f32;
        let named = |name, value| Named { name, value };
        let milliseconds = Measure::Milliseconds;
        RenderReport {
            adapter: adapter.to_owned(),
            resolution: self.target.size(),
            frame_ms: frames.average() * 1000.0,
            slowest_frames_ms: frames.slowest_percent() * 1000.0,
            cpu_ms: self.cpu_milliseconds,
            gpu_ms: times.map(|times| times.iter().map(|t| t.milliseconds).sum()),
            gpu_passes: times
                .unwrap_or_default()
                .iter()
                .map(|t| named(t.name, milliseconds(t.milliseconds)))
                .collect(),
            draw_calls: stats.draw_calls,
            triangles: stats.triangles,
            instances: stats.instances,
            point_lights: stats.point_lights,
            lights_without_shadow: stats.lights_without_shadow,
            meshlets: (self.target.settings().tier != aether_core::RenderTier::Tier0).then_some(
                MeshletCounts { drawn: stats.meshlets_drawn, culled: stats.meshlets_culled },
            ),
            splats: stats.splats,
            splats_left_out: stats.splats_left_out,
            sorts_pixels: stats.sorts_pixels,
            pixels_left_unsorted: stats.pixels_left_unsorted,
            memory_mib: mib(memory.iter().map(|m| m.bytes).sum()),
            memory: memory.iter().map(|m| named(m.name, Measure::Mib(mib(m.bytes)))).collect(),
        }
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
    /// Exports for other programs.
    exports: Exports<Exported>,
    file: Option<FileLocation>,
    /// What to do once a save that is in progress succeeds.
    after_save: Option<PendingStep>,
    quitting: bool,
    title: String,
    game: Game,
    /// Up to where agents know the log.
    #[cfg(not(target_arch = "wasm32"))]
    told: u64,
    #[cfg(not(target_arch = "wasm32"))]
    script_files: crate::script_files::ScriptFiles,
    #[cfg(not(target_arch = "wasm32"))]
    lab: crate::lab::LabService,
    frame_times: FrameTimes,
    last_frame: Option<Instant>,
    mcp: McpStatus,
    blender_status: BlenderStatus,
    #[cfg(not(target_arch = "wasm32"))]
    blender: crate::blender::Blender,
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
        let info = gpu.adapter.get_info();
        let support = aether_render::detect(&info, &gpu.device);
        let adapter = info.name;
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
            exports: Exports::default(),
            file: None,
            after_save: None,
            quitting: false,
            title: String::new(),
            game: Game::default(),
            #[cfg(not(target_arch = "wasm32"))]
            told: 0,
            #[cfg(not(target_arch = "wasm32"))]
            script_files: crate::script_files::ScriptFiles::new(waker()),
            #[cfg(not(target_arch = "wasm32"))]
            lab: crate::lab::LabService::default(),
            frame_times: FrameTimes::default(),
            last_frame: None,
            mcp,
            blender_status: BlenderStatus::default(),
            #[cfg(not(target_arch = "wasm32"))]
            blender: crate::blender::Blender::new(waker()),
            #[cfg(not(target_arch = "wasm32"))]
            agents,
        };
        app.bus.set_render_support(support);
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
        if options.blender_link {
            self.set_blender(true);
        }
    }

    fn report(&mut self, message: impl Into<String>, is_error: bool) {
        self.bus.note(CommandSource::System, message, is_error);
    }

    // ---- scene files -------------------------------------------------------------------

    fn load(&mut self, scene: SceneDocument, file: Option<FileLocation>) {
        self.set_play(PlayState::Stopped);
        if self.bus.dispatch(CommandSource::System, EngineCommand::LoadScene { scene }).is_ok() {
            self.set_file(file);
            self.state.selection = None;
        }
    }

    fn set_file(&mut self, file: Option<FileLocation>) {
        self.file = file;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = self.file.as_ref().and_then(|f| f.path.as_deref());
            self.script_files.open(&mut self.bus, path);
            self.blender.link.forget();
        }
    }

    /// Keeps the scene's scripts and their files alike, and compiles what changed.
    fn update_scripts(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.script_files.update(&mut self.bus);
        self.game.scripts.check(&mut self.bus);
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
                    self.import_model(&location, &contents);
                }
                FileEvent::Opened { location, tag: FileTag::LinkedFile, .. } => {
                    self.link_file(&location);
                }
                FileEvent::Opened { contents, tag: FileTag::BlenderPackage, .. } => {
                    self.open_blender_package(&contents);
                }
                FileEvent::Opened { location, contents, tag: FileTag::Splats } => {
                    self.import_splats(&location.name, &contents);
                }
                FileEvent::Opened { location, contents, tag: FileTag::Sound(id) } => {
                    self.use_sound(&location.name, contents, id);
                }
                FileEvent::Opened { location, contents, tag: FileTag::Image { graph, node } } => {
                    self.use_image(&location.name, &contents, graph, node);
                }
                FileEvent::Opened { location, contents, .. } => {
                    self.open_document(location, &contents);
                }
                FileEvent::Saved { location, tag } => {
                    self.report(format!("Saved {}", location.name), false);
                    let FileTag::SavedScene(save_point) = tag else { continue };
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(path) = &location.path {
                        self.script_files.save(&mut self.bus, path);
                    }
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

    fn import_model(&mut self, location: &FileLocation, contents: &[u8]) {
        let name = &location.name;
        let Some(format) = Format::of_path(name) else {
            return self.report(format!("Could not import {name}: its kind is not known"), true);
        };
        #[cfg(not(target_arch = "wasm32"))]
        let files = location.path.as_deref().map(aether_interchange::disk::beside);
        #[cfg(target_arch = "wasm32")]
        let files = None::<fn(&str) -> _>;
        let files: &dyn Fn(&str) -> Option<Vec<u8>> = match &files {
            Some(files) => files,
            None => &no_files,
        };
        let source = Source { name, data: contents, files };
        match aether_interchange::import(self.bus.scene(), format, &source) {
            Ok(new) => {
                if let Ok(report) = self.bus.dispatch(CommandSource::Editor, new.command) {
                    self.state.selection = report.created.first().copied();
                }
                for warning in new.warnings {
                    self.report(format!("{name}: {warning}"), false);
                }
            }
            Err(e) => self.report(format!("Could not import {name}: {e}"), true),
        }
    }

    fn import_splats(&mut self, file_name: &str, contents: &[u8]) {
        use aether_core::splats;
        let name = file_name.rsplit_once('.').map_or(file_name, |(name, _)| name);
        match splats::import(self.bus.scene(), contents, name, splats::upright(), None) {
            Ok(command) => {
                if let Ok(report) = self.bus.dispatch(CommandSource::Editor, command) {
                    self.state.selection = report.created.first().copied();
                }
            }
            Err(e) => self.report(format!("Could not import {file_name}: {e}"), true),
        }
    }

    fn use_sound(&mut self, file_name: &str, contents: Vec<u8>, id: EntityId) {
        let command = aether_audio::use_file(self.bus.scene(), file_name, contents, id);
        match command {
            // Failures are already in the log.
            Ok(command) => drop(self.bus.dispatch(CommandSource::Editor, command)),
            Err(e) => self.report(format!("Could not use {file_name}: {e}"), true),
        }
    }

    /// Adds a picture to the scene and shows it in an image node.
    fn use_image(&mut self, file_name: &str, contents: &[u8], graph: GraphId, node: NodeId) {
        let file = match textures::read(contents) {
            Ok((file, lost)) => {
                if let Some(lost) = lost {
                    self.report(format!("{file_name}: {lost}"), false);
                }
                file
            }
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

    /// Starts to write the entity with its children, or the whole scene, as it is now.
    fn export_model(&mut self, root: Option<EntityId>, format: Format, for_unreal: bool) {
        if for_unreal && cfg!(target_arch = "wasm32") {
            return self.report(ONE_FILE, true);
        }
        let scene = self.bus.scene();
        let name = match root.and_then(|id| scene.name(id)) {
            Some(name) => name.replace(|c: char| !c.is_alphanumeric() && !" -_".contains(c), "_"),
            None => self.file_name().trim_end_matches(".aether").to_owned(),
        };
        let copy = SceneDocument::capture(scene);
        self.exports.add(name.clone(), move |go_on| {
            let render = &aether_audio::render;
            let write = || {
                let scene = &copy.build().map_err(|e| Error::Unsupported(e.to_string()))?;
                if for_unreal {
                    let record: aether_interchange::RecordSoft<'_> =
                        &|scene, wanted| aether_physics::record_soft_bodies(scene, wanted, go_on);
                    aether_interchange::export_for_unreal(scene, root, &name, render, record)
                } else {
                    aether_interchange::export_with(scene, root, format, &name, render)
                }
            };
            Exported::Files { format, for_unreal, out: write() }
        });
    }

    fn update_exports(&mut self, ctx: &egui::Context) {
        while let Some(end) = self.exports.poll() {
            match end {
                End::Done(Exported::Files { out: Err(Error::Stopped), .. }, _)
                | End::Done(Exported::Files { .. }, true) => {
                    self.report("The export was cancelled", false);
                }
                End::Done(Exported::Files { format, for_unreal, out }, false) => {
                    self.save_export(format, for_unreal, out);
                }
                #[cfg(not(target_arch = "wasm32"))]
                End::Done(Exported::Answer(result, reply), _) => {
                    aether_agent::files::exported(&mut self.bus, &result);
                    reply(result);
                }
                End::Broken(name) => {
                    self.report(format!("Could not export {name}: something went wrong"), true);
                }
            }
        }
        if self.exports.view().is_some() {
            // Nothing else may ask for frames, and the progress should move.
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// Asks where the files of an export go.
    fn save_export(
        &mut self,
        format: Format,
        for_unreal: bool,
        out: Result<aether_interchange::Exported, Error>,
    ) {
        let out = match out {
            Ok(out) => out,
            Err(e) => return self.report(format!("Could not export: {e}"), true),
        };
        for warning in out.warnings {
            self.report(warning, false);
        }
        let mut files = out.files;
        let (file_name, data) = files.remove(0);
        if for_unreal {
            // The notes are found by the name that the user chooses.
            files.iter_mut().for_each(|(name, _)| *name = "*.aether.json".to_owned());
        }
        if cfg!(target_arch = "wasm32") && !files.is_empty() {
            return self.report(ONE_FILE, true);
        }
        if !files.is_empty() {
            let count = files.len();
            self.report(format!("{count} more files go beside {file_name}"), false);
        }
        let filter = FileFilter { description: format.name(), extensions: format.extensions() };
        self.files.save_all_as(filter, &file_name, data, files, FileTag::Model);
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
        self.game.set_state(&mut self.bus, play);
    }

    fn simulate(&mut self) {
        self.game.simulate(&mut self.bus);
        self.preview_colliders();
        self.preview_clip();
    }

    /// Lets colliders be seen while the scene is edited.
    fn preview_colliders(&mut self) {
        if self.game.state() != PlayState::Stopped {
            return;
        }
        if self.state.debug.colliders {
            self.game.physics.sync(&self.bus);
        } else if self.game.physics.counts() != (0, 0) {
            self.game.physics.stop();
        }
    }

    /// Shows the clip that was chosen in the inspector.
    fn preview_clip(&mut self) {
        if self.game.state() != PlayState::Stopped {
            self.state.preview = None;
            return;
        }
        let posing = self.state.posing(self.bus.scene());
        let animations = &mut self.game.animations;
        let bus = &mut self.bus;
        let result = if let Some(Posing { entity, clip, seconds, bones, shapes }) = &posing {
            animations.preview_pose(bus, *entity, *clip, *seconds, bones, shapes)
        } else {
            match self.state.preview {
                Some(preview) => animations.preview(bus, preview.entity, preview.seconds),
                // The studio edits meshes in their own shape.
                None if self.state.mode == EditorMode::Studio => animations.end_preview(bus),
                None => animations.show_rest(bus),
            }
        };
        let problems = animations.take_problems();
        if let Err(error) = result {
            self.report(format!("Could not show the clip: {error}"), true);
        }
        problems.into_iter().for_each(|problem| self.report(problem, true));
    }

    /// Hands keys to scripts while the game has the keyboard.
    fn pass_keys(&mut self, ctx: &egui::Context) {
        let to_game = self.state.game_keys && self.game.state() == PlayState::Playing;
        self.game.input(|input| {
            if !to_game {
                input.clear();
                return;
            }
            ctx.input(|i| {
                for event in &i.events {
                    if let egui::Event::Key { key, pressed, repeat: false, .. } = event {
                        input.set(key.name(), *pressed);
                    }
                }
                input.set("shift", i.modifiers.shift);
                input.set("ctrl", i.modifiers.ctrl);
                input.set("alt", i.modifiers.alt);
            });
        });
    }

    fn play_audio(&mut self) {
        let view = self.state.view(self.bus.scene());
        let ears = Transform::from_translation(view.eye).with_rotation(view.rotation);
        self.game.play_audio(&mut self.bus, ears);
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
                    let filter = FileFilter { description: "Image", extensions: &IMAGE_EXTENSIONS };
                    self.files.open(filter, FileTag::Image { graph, node });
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
                UiAction::ImportModel => {
                    let filter =
                        FileFilter { description: "3D files", extensions: &MODEL_EXTENSIONS };
                    self.files.open(filter, FileTag::Model);
                }
                UiAction::OpenSound(id) => self.files.open(SOUND_FILES, FileTag::Sound(id)),
                UiAction::PreviewSound(source) => self.game.audio.preview(self.bus.scene(), source),
                UiAction::ImportSplats => self.files.open(SPLAT_FILES, FileTag::Splats),
                UiAction::ExportModel { root, format, for_unreal } => {
                    self.export_model(root, format, for_unreal);
                }
                UiAction::CancelModelExport => self.exports.cancel(),
                UiAction::SetPlay(play) => self.set_play(play),
                UiAction::Step(ticks) => self.game.step(&mut self.bus, ticks),
                UiAction::SetMcpHttp(enabled) => self.set_http(enabled),
                UiAction::SetBlenderLink(is_on) => self.set_blender(is_on),
                UiAction::LinkFile => {
                    let filter = FileFilter {
                        description: "Files of 3D programs",
                        extensions: &LINKED_EXTENSIONS,
                    };
                    self.files.open(filter, FileTag::LinkedFile);
                }
                UiAction::Reimport(link) => self.reimport(link),
                UiAction::SetBlenderProgram(path) => self.set_blender_program(&path),
                UiAction::OpenBlenderPackage => {
                    self.files.open(PACKAGE_FILES, FileTag::BlenderPackage);
                }
                UiAction::ResolveLink { id, side } => self.resolve_link(id.as_deref(), side),
                UiAction::CheckExportTools
                | UiAction::Export(_)
                | UiAction::CancelExport
                | UiAction::CheckLab
                | UiAction::RunLab { .. }
                | UiAction::LoadLicence
                | UiAction::AcceptLicence
                | UiAction::RemoveTools => {
                    self.run_lab_action(action);
                }
            }
        }
        self.state.actions = actions;
    }

    #[cfg(target_arch = "wasm32")]
    fn run_lab_action(&mut self, _: UiAction) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn run_lab_action(&mut self, action: UiAction) {
        let file = self.file.as_ref().and_then(|f| f.path.as_deref());
        match action {
            UiAction::CheckExportTools => self.lab.check_targets(),
            UiAction::CheckLab => self.lab.check_profiles(),
            UiAction::CancelExport => self.lab.cancel(),
            UiAction::LoadLicence => self.lab.load_licence(),
            UiAction::AcceptLicence => self.lab.accept_licence(),
            UiAction::RemoveTools => self.lab.remove_tools(),
            UiAction::Export(form) => self.lab.start_export(self.bus.document(), &form, file),
            UiAction::RunLab { profiles, seconds } => {
                self.lab.start_tests(self.bus.document(), &profiles, seconds, file);
            }
            _ => {}
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn update_lab(&mut self, _: &egui::Context) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn update_lab(&mut self, ctx: &egui::Context) {
        let file = self.file.as_ref().and_then(|f| f.path.as_deref());
        if let Some((message, is_error)) = self.lab.update(ctx, file) {
            self.report(message, is_error);
        }
        if self.lab.is_busy() {
            // Nothing else may ask for frames, and the messages should appear.
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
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

    // ---- Blender -----------------------------------------------------------------------

    #[cfg(target_arch = "wasm32")]
    fn set_blender(&mut self, _: bool) {}
    #[cfg(target_arch = "wasm32")]
    fn resolve_link(&mut self, _: Option<&str>, _: Side) {}
    #[cfg(target_arch = "wasm32")]
    fn update_blender(&mut self, _: &egui::Context) {}
    #[cfg(target_arch = "wasm32")]
    fn reimport(&mut self, _: LinkId) {}
    #[cfg(target_arch = "wasm32")]
    fn set_blender_program(&mut self, _: &str) {}
    #[cfg(target_arch = "wasm32")]
    fn link_file(&mut self, _: &FileLocation) {}
    #[cfg(target_arch = "wasm32")]
    fn open_blender_package(&mut self, data: &[u8]) {
        let messages = match Package::read(data) {
            Ok(package) => open_package(&mut self.bus, &package),
            Err(error) => vec![(format!("Could not open the package: {error}"), true)],
        };
        messages.into_iter().for_each(|(text, is_error)| self.report(text, is_error));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn set_blender(&mut self, is_on: bool) {
        let (text, is_error) = self.blender.set(is_on);
        self.report(text, is_error);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn resolve_link(&mut self, id: Option<&str>, side: Side) {
        let file = self.file.as_ref().and_then(|f| f.path.as_deref());
        if let Err(error) = self.blender.link.resolve(&mut self.bus, id, side, file) {
            self.report(format!("Could not decide: {error}"), true);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn reimport(&mut self, link: LinkId) {
        let file = self.file.as_ref().and_then(|f| f.path.as_deref());
        if let Err(error) = self.blender.link.reload(self.bus.scene(), link, file) {
            self.report(format!("Could not reimport: {error}"), true);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn set_blender_program(&mut self, path: &str) {
        if let Err(error) = self.blender.link.set_program(path.trim().as_ref()) {
            self.report(format!("Could not use this program: {error}"), true);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn link_file(&mut self, location: &FileLocation) {
        let Some(path) = &location.path else { return };
        self.state.show_blender = true;
        if let Err(error) = self.blender.link.open(path) {
            self.report(format!("Could not link {}: {error}", location.name), true);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_blender_package(&mut self, data: &[u8]) {
        let file = self.file.as_ref().and_then(|f| f.path.as_deref());
        let choices = link::Choices::new();
        let mut from = String::new();
        let done = Package::read(data).map_err(|e| e.to_string()).and_then(|package| {
            from = format!("From {}", aether_agent::blender::app_name(&package));
            self.blender.link.receive(&mut self.bus, package.into(), &choices, file, None)
        });
        match done {
            Ok(report) => {
                for (text, is_error) in aether_agent::blender::messages_of(&from, &report) {
                    self.report(text, is_error);
                }
                self.state.show_blender |= !report.conflicts.is_empty();
            }
            Err(error) => self.report(format!("Could not open the package: {error}"), true),
        }
    }

    /// Exchanges with Blender wait while the user drags something.
    #[cfg(not(target_arch = "wasm32"))]
    fn update_blender(&mut self, ctx: &egui::Context) {
        let file = self.file.as_ref().and_then(|f| f.path.as_deref());
        let is_busy = ctx.input(|i| i.pointer.any_down());
        let selection = self.state.selection;
        let (messages, is_waiting) =
            self.blender.link.update(&mut self.bus, file, selection, is_busy);
        for (text, is_error) in messages {
            self.report(text, is_error);
        }
        if is_waiting {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        // What was selected may be gone now.
        self.state.selection = selection.filter(|id| self.bus.scene().contains(*id));
        let file = self.file.as_ref().and_then(|f| f.path.as_deref());
        self.blender_status = self.blender.status(&self.bus, file);
    }

    // ---- agent requests ----------------------------------------------------------------

    #[cfg(target_arch = "wasm32")]
    fn poll_agents(&mut self) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn poll_agents(&mut self) {
        use aether_agent::files::FilesRequest;
        use aether_agent::protocol::{AgentRequest, handle_inspect, handle_mutate};
        while let Some(pending) = self.agents.queue.poll() {
            let (request, reply) = pending.split();
            // It can take long, so the answer comes later.
            if let AgentRequest::Files(FilesRequest::Export(params)) = request {
                self.export_for_agent(params, Box::new(reply));
                continue;
            }
            reply(match request {
                AgentRequest::Inspect(params) => handle_inspect(&mut self.bus, &params),
                AgentRequest::Mutate(params) => {
                    let loads_scene = params.loads_scene();
                    let result = handle_mutate(&mut self.bus, params);
                    if loads_scene && result.is_ok() {
                        // Saving must not overwrite the file of the previous scene.
                        self.set_file(None);
                        self.state.selection = None;
                    }
                    result
                }
                AgentRequest::Files(request) => {
                    let file = self.file.as_ref().and_then(|f| f.path.as_deref());
                    aether_agent::files::handle(&mut self.bus, request, file)
                }
                AgentRequest::Studio(request) => {
                    let file = self.file.as_ref().and_then(|f| f.path.as_deref());
                    aether_agent::studio::handle(&mut self.bus, request, file)
                }
                AgentRequest::Render(request) => {
                    let file = self.file.as_ref().and_then(|f| f.path.as_deref());
                    let measure = || self.viewport.report(&self.adapter, &self.frame_times);
                    aether_agent::render::handle(&mut self.bus, request, file, measure)
                }
                AgentRequest::Gameplay(request) => {
                    let file = self.file.as_ref().and_then(|f| f.path.as_deref());
                    aether_agent::gameplay::handle(&mut self.bus, request, file)
                }
                AgentRequest::Play(params) => self.play_for_agent(params),
                AgentRequest::Links(request) => {
                    let file = self.file.as_ref().and_then(|f| f.path.as_deref());
                    let link = &mut self.blender.link;
                    aether_agent::links::handle(&mut self.bus, request, file, link)
                }
                AgentRequest::Lab(request) => {
                    let file = self.file.as_ref().and_then(|f| f.path.as_deref());
                    aether_agent::lab::handle(&mut self.bus, &request, file, &mut self.lab.lab)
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
    fn export_for_agent(
        &mut self,
        params: aether_agent::files::AssetExportParams,
        reply: Box<dyn FnOnce(aether_agent::protocol::AgentResult) + Send>,
    ) {
        let copy = SceneDocument::capture(self.bus.scene());
        let file = self.file.as_ref().and_then(|f| f.path.clone());
        let name = params.file_name.clone().unwrap_or_else(|| self.file_name().to_owned());
        self.exports.add(name, move |go_on| {
            let scene = copy.build().map_err(|e| e.to_string());
            let result = scene.and_then(|scene| {
                aether_agent::files::export(&scene, &params, file.as_deref(), go_on)
            });
            Exported::Answer(result, reply)
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn play_for_agent(
        &mut self,
        params: aether_agent::gameplay::PlayParams,
    ) -> aether_agent::protocol::AgentResult {
        use aether_agent::gameplay::PlayAction;
        let frames = params.validated_frames()?;
        if self.game.state() == PlayState::Stopped {
            match params.action {
                PlayAction::Pause => return Err("the scene is not playing".to_owned()),
                // Messages from before are about an earlier run.
                PlayAction::Play | PlayAction::StepFrames => {
                    self.told = self.bus.log().back().map_or(0, |e| e.sequence + 1);
                }
                PlayAction::Stop => {}
            }
        }
        match params.action {
            PlayAction::Play => self.set_play(PlayState::Playing),
            PlayAction::Pause => self.set_play(PlayState::Paused),
            PlayAction::StepFrames => self.game.step(&mut self.bus, frames),
            PlayAction::Stop => self.set_play(PlayState::Stopped),
        }
        let told = self.told;
        self.told = self.bus.log().back().map_or(0, |e| e.sequence + 1);
        let new = self.bus.log().iter().filter(|e| e.sequence >= told);
        let messages: Vec<_> = new
            .filter(|e| {
                e.source == CommandSource::Script
                    || (e.is_error && e.source != CommandSource::Agent)
            })
            .map(|e| serde_json::json!({ "message": e.message, "is_error": e.is_error }))
            .collect();
        self.bus.note(CommandSource::Agent, format!("pie_control {:?}", params.action), false);
        let (bodies, soft_bodies) = self.game.physics.counts();
        Ok(aether_agent::protocol::AgentReply::Json(serde_json::json!({
            "state": match self.game.state() {
                PlayState::Stopped => "stopped",
                PlayState::Playing => "playing",
                PlayState::Paused => "paused",
            },
            "seconds": if self.game.state() == PlayState::Stopped { 0.0 } else { self.game.seconds() },
            "bodies": bodies,
            "soft_bodies": soft_bodies,
            "messages": messages,
        })))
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
            let camera =
                scene.shown_camera(id).ok_or_else(|| format!("entity {id} has no camera"))?;
            let world = scene.world_transform(id).ok_or("the camera has no transform")?;
            CameraView::from_entity(&world, &camera)
        } else if let Some(c) = &params.camera {
            let fov = c.fov_y_degrees.unwrap_or(50.0).to_radians();
            CameraView::looking_at(c.position.into(), c.target.into(), fov, 0.05)
        } else {
            self.state.view(scene)
        };
        let input = FrameInput {
            scene,
            camera,
            selected: None,
            show_grid: params.show_grid,
            sculpted: None,
            overlay: None,
        };
        let settings = ViewSettings::of(&self.bus);
        let Viewport { gpu, renderer, .. } = &mut self.viewport;
        renderer.show_weights(None);
        let image =
            aether_render::capture(renderer, &gpu.device, &gpu.queue, size, settings, &input)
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
        self.update_blender(ctx);
        self.poll_files(ctx);
        self.update_lab(ctx);
        self.update_exports(ctx);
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
            self.game.pass_time(seconds);
            self.state.advance_preview(self.bus.scene(), seconds);
        }

        let Self { ui: editor, state, .. } = self;
        let context = UiContext {
            bus: &self.bus,
            stats: self.viewport.stats,
            pass_times: self.viewport.renderer.pass_times(),
            cpu_milliseconds: self.viewport.cpu_milliseconds,
            memory: self.viewport.renderer.memory(&self.viewport.target),
            frame_times: &self.frame_times,
            viewport_texture: self.viewport.texture,
            mcp: &self.mcp,
            blender: &self.blender_status,
            play: self.game.state(),
            play_seconds: self.game.seconds(),
            file_name: self.file.as_ref().map_or("Untitled", |f| f.name.as_str()),
            adapter: &self.adapter,
            scripts: &self.game.scripts,
            physics: &self.game.physics,
            animations: &self.game.animations,
            graph_error: state
                .selection
                .and_then(|id| self.bus.scene().material_graph(id))
                .and_then(|graph| self.viewport.renderer.graph_error(graph)),
            model_export: self.exports.view(),
            #[cfg(not(target_arch = "wasm32"))]
            export: Some(&self.lab.export),
            #[cfg(target_arch = "wasm32")]
            export: None,
            #[cfg(not(target_arch = "wasm32"))]
            lab: Some(&self.lab.tests),
            #[cfg(target_arch = "wasm32")]
            lab: None,
        };
        editor.show(ui, state, &context);
        self.run_actions(&ctx);
        self.update_title(&ctx);
        self.update_scripts();
        self.pass_keys(&ctx);
        self.simulate();
        self.play_audio();
        // Rendered now and shown by egui later in this same frame.
        self.viewport.render(&self.bus, &self.state, ctx.pixels_per_point());

        if self.state.realtime
            || self.state.interacting
            || self.game.state() == PlayState::Playing
            || self.state.preview.is_some_and(|p| p.running)
            || self.viewport.unsettled > 0
        {
            ctx.request_repaint();
        }
    }
}
