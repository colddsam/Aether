//! The MCP server (JSON-RPC 2.0 over stdio or streamable HTTP), running on its own threads.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;

use crate::files::{AssetExportParams, AssetImportParams, AssetVariantsParams, FilesRequest};
use crate::gameplay::{
    AddBodyParams, AttachScriptParams, AttachSourceParams, GameplayRequest, PlayParams,
};
use crate::inspect::InspectParams;
use crate::lab::{
    BuildExportParams, LabRequest, ListProfilesParams, VmSetupParams, VmTestRunParams, describe,
    profiles,
};
use crate::links::{AssetLinkResolveParams, AssetLinksParams, AssetReimportParams, LinksRequest};
use crate::protocol::*;
use crate::queue::AgentHandle;
use crate::render::{GetStatsParams, ImportSplatsParams, RenderRequest, SetConfigParams};
use crate::studio::*;

/// Longer than any request should take, but shorter than typical client timeouts.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
/// Exports can simulate large soft bodies first, and wait for those before them.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(600);

const INSTRUCTIONS: &str = "Controls the scene open in the Aether editor. Units are metres, Y is \
up, and cameras and directional lights point along their local -Z axis. Colours are linear RGB. \
Start with scene_inspect, edit with scene_mutate, then check the result with viewport_capture. \
Every call that changes something is one undo step that the user can also undo. To model, create \
a shape with dcc_create_primitive and shape it with dcc_edit_mesh or dcc_sculpt_stroke; build \
procedural or textured materials with dcc_material_graph. asset_import and asset_export exchange \
files with other 3D programs, and asset_links with asset_reimport keep linked files, such as \
those of Blender, Unity and Unreal, in step with the scene. render_set_config and render_get_stats \
control and measure the renderer. For gameplay, add physics_add_body, audio_attach_source and \
script_attach, then run the scene with pie_control and look at the messages it returns. Imported \
characters play the clips that scene_inspect lists under rigs: choose one with a set_animator \
command, mix them with set_blend_tree, show shapes with set_morphs, pull bones with set_ik, hang \
things on them with set_attachment, and copy clips between rigs with retarget_clips. Bones count \
from 0 in the order of the list. To make a mesh bend, build a skeleton with create_rig, tie the \
mesh to it with bind_skin, and correct bones with edit_rig and weights with edit_weights. \
edit_clips makes clips: add_clip, then set_keys with the rotation of bones and the weights of \
shapes at some moments. Lights and cameras move with animate_lamp, and their strength, angle and \
other settings get keys as settings of set_keys. What constraints or drivers move in Blender can \
only be moved here after lead_movement, which mutes them there; ask the user first. When a \
game is ready, vm_test_run plays it on virtual devices and build_export packs it for players.";

#[derive(Clone)]
pub struct AetherServer {
    handle: AgentHandle,
    tool_router: ToolRouter<Self>,
}

#[tool_router(router = tool_router)]
impl AetherServer {
    pub fn new(handle: AgentHandle) -> Self {
        Self { handle, tool_router: Self::tool_router() }
    }

    async fn request(&self, request: AgentRequest) -> AgentResult {
        self.request_within(request, REPLY_TIMEOUT).await
    }

    async fn request_within(&self, request: AgentRequest, limit: Duration) -> AgentResult {
        let (sender, receiver) = oneshot::channel();
        self.handle.send(request, move |result| {
            // The client may have stopped waiting.
            let _ = sender.send(result);
        });
        match tokio::time::timeout(limit, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("the editor is shutting down".to_owned()),
            Err(_) => Err(format!("the editor did not answer within {} seconds", limit.as_secs())),
        }
    }

    #[tool(description = "Read the scene as JSON: entity hierarchy with transforms, materials, \
                       lights and world bounds, plus cameras, environment and undo state.")]
    async fn scene_inspect(&self, Parameters(params): Parameters<InspectParams>) -> CallToolResult {
        to_result(self.request(AgentRequest::Inspect(params)).await)
    }

    #[tool(
        description = "Edit the scene by running engine commands through the command bus. Several \
                       commands run atomically as one undo step: if one fails, none is applied. \
                       Returns the IDs of created entities. To refer to a new entity later in the \
                       same call, give it an explicit unused id in its spawn command. Commands \
                       of a version later than command_version in scene_inspect are refused."
    )]
    async fn scene_mutate(&self, Parameters(params): Parameters<MutateParams>) -> CallToolResult {
        to_result(self.request(AgentRequest::Mutate(params)).await)
    }

    #[tool(
        description = "Render the scene to a PNG image, from the editor's view, a camera entity or \
                       an explicit viewpoint. The user's view does not change."
    )]
    async fn viewport_capture(
        &self,
        Parameters(params): Parameters<CaptureParams>,
    ) -> CallToolResult {
        to_result(self.request(AgentRequest::Capture(params)).await)
    }

    async fn studio(&self, request: StudioRequest) -> CallToolResult {
        to_result(self.request(AgentRequest::Studio(request)).await)
    }

    #[tool(
        description = "Add an editable mesh of a basic shape to the scene. Returns the entity ID \
                       and the mesh's size."
    )]
    async fn dcc_create_primitive(
        &self,
        Parameters(params): Parameters<CreatePrimitiveParams>,
    ) -> CallToolResult {
        self.studio(StudioRequest::CreatePrimitive(params)).await
    }

    #[tool(
        description = "Edit a mesh with a list of operations, run in order as one undo step: if \
                       one fails, nothing changes. Select first (by element index, local bounds, \
                       face normal, loop or ring), then transform, extrude, inset, bevel, \
                       loop_cut, delete, set_seam and so on. subdivide, voxel_remesh and \
                       unwrap_uv work on the whole mesh. Coordinates are in the mesh's local \
                       space. Extrude and inset leave the new faces selected. Returns the \
                       element counts and the selection; indices stay valid only until an \
                       operation changes the topology."
    )]
    async fn dcc_edit_mesh(
        &self,
        Parameters(params): Parameters<EditMeshParams>,
    ) -> CallToolResult {
        self.studio(StudioRequest::EditMesh(params)).await
    }

    #[tool(
        description = "Move a sculpting brush along a 3D line over the surface of a mesh. Needs \
                       enough vertices to deform: subdivide or voxel_remesh with dcc_edit_mesh \
                       first."
    )]
    async fn dcc_sculpt_stroke(
        &self,
        Parameters(params): Parameters<SculptStrokeParams>,
    ) -> CallToolResult {
        self.studio(StudioRequest::SculptStroke(params)).await
    }

    #[tool(
        description = "Create, read or change a node material and assign it to entities, as one \
                       undo step. Without edits it only reads. Outputs connect to inputs of the \
                       same type; a float also feeds vectors, and vec3 and vec4 convert. Loops \
                       are refused."
    )]
    async fn dcc_material_graph(
        &self,
        Parameters(params): Parameters<MaterialGraphParams>,
    ) -> CallToolResult {
        self.studio(StudioRequest::MaterialGraph(params)).await
    }

    #[tool(
        description = "Export the scene, or one entity with its children, as a binary glTF file \
                       in the exports folder beside the saved scene. Never overwrites a file. If \
                       the scene has not been saved, the file is returned as base64 instead."
    )]
    async fn dcc_export_glb(
        &self,
        Parameters(params): Parameters<ExportGlbParams>,
    ) -> CallToolResult {
        self.studio(StudioRequest::ExportGlb(params)).await
    }

    async fn files(&self, request: FilesRequest) -> CallToolResult {
        to_result(self.request(AgentRequest::Files(request)).await)
    }

    #[tool(
        description = "Import a 3D file of this computer into the scene, below one new entity: \
                       OpenUSD (usd, usda, usdc, usdz), glTF (gltf, glb), fbx, obj, stl, ply, \
                       splat, las, laz, bvh, mtlx, step, iges. Files that it refers to are read \
                       from its folder. OpenUSD files keep their layers, so asset_variants can \
                       switch them and asset_export writes only the edits. Returns the entity \
                       and what could not be read."
    )]
    async fn asset_import(
        &self,
        Parameters(params): Parameters<AssetImportParams>,
    ) -> CallToolResult {
        self.files(FilesRequest::Import(params)).await
    }

    #[tool(
        description = "Export the scene, or one entity with its children, into the exports folder \
                       beside the saved scene, as usda, usdc, usd, usdz, glb, gltf, fbx, obj, \
                       stl, ply, las, laz, bvh, mtlx, step or iges. Never overwrites a file. \
                       Returns the paths and what the format cannot store. If the scene has not \
                       been saved, the files are returned as base64 instead. Set for_unreal for \
                       files that the connector in Unreal Engine imports; soft bodies are \
                       simulated for them, which can take a minute if their meshes are large."
    )]
    async fn asset_export(
        &self,
        Parameters(params): Parameters<AssetExportParams>,
    ) -> CallToolResult {
        let request = AgentRequest::Files(FilesRequest::Export(params));
        to_result(self.request_within(request, EXPORT_TIMEOUT).await)
    }

    #[tool(
        description = "List the variants that an imported OpenUSD file offers, or choose one, as \
                       one undo step. Edits made since the import are kept."
    )]
    async fn asset_variants(
        &self,
        Parameters(params): Parameters<AssetVariantsParams>,
    ) -> CallToolResult {
        self.files(FilesRequest::Variants(params)).await
    }

    async fn links(&self, request: LinksRequest) -> AgentResult {
        self.request(AgentRequest::Links(request)).await
    }

    #[tool(description = "List the files of other programs, such as Blender, that the scene is \
                       linked with: whether each file changed, what the last update did, and \
                       conflicts, which are things that were changed on both sides. Those stay as \
                       they are until asset_link_resolve decides.")]
    async fn asset_links(
        &self,
        Parameters(AssetLinksParams {}): Parameters<AssetLinksParams>,
    ) -> CallToolResult {
        to_result(self.links(LinksRequest::List).await)
    }

    #[tool(description = "Read a linked file again and take over what changed in it, as one undo \
                       step, or link a new file by its path (.blend, .aetherlink from the \
                       connectors for Blender and Unity, .glb from the plugin for Unreal, or any \
                       format of asset_import). Edits made in the scene \
                       and components such as physics and scripts are kept. A .blend file needs \
                       the program of Blender, which only the user can choose, and the add-on in \
                       it. Returns the same as asset_links.")]
    async fn asset_reimport(
        &self,
        Parameters(params): Parameters<AssetReimportParams>,
    ) -> CallToolResult {
        let start = tokio::time::Instant::now();
        let mut reply = self.links(LinksRequest::Reimport(params)).await;
        // After this time, asset_links tells how it went on.
        while let Ok(AgentReply::Json(value)) = &reply
            && value["reading"].is_string()
            && start.elapsed() < REPLY_TIMEOUT
        {
            tokio::time::sleep(Duration::from_millis(200)).await;
            reply = self.links(LinksRequest::List).await;
        }
        to_result(match reply {
            Ok(AgentReply::Json(value)) if value["error"].is_string() => {
                Err(value["error"].as_str().unwrap_or_default().to_owned())
            }
            other => other,
        })
    }

    #[tool(
        description = "Decide about things that were changed both in the scene and in the linked \
                       file: keep what the scene has, or take over what the other program has."
    )]
    async fn asset_link_resolve(
        &self,
        Parameters(params): Parameters<AssetLinkResolveParams>,
    ) -> CallToolResult {
        to_result(self.links(LinksRequest::Resolve(params)).await)
    }

    async fn render(&self, request: RenderRequest) -> CallToolResult {
        to_result(self.request(AgentRequest::Render(request)).await)
    }

    #[tool(
        description = "Change how the viewport and captures are rendered: tier, debug view, global \
                       illumination, fog density and temporal anti-aliasing. Omitted settings stay \
                       as they are; if one cannot be used on this device, none changes. Returns \
                       the settings in use."
    )]
    async fn render_set_config(
        &self,
        Parameters(params): Parameters<SetConfigParams>,
    ) -> CallToolResult {
        self.render(RenderRequest::SetConfig(params)).await
    }

    #[tool(description = "Measure rendering: frame time, GPU time of each pass, draw calls, \
                       triangles, drawn and culled meshlets, splats and graphics memory. Averages \
                       over recent frames, so wait a moment after a change.")]
    async fn render_get_stats(
        &self,
        Parameters(params): Parameters<GetStatsParams>,
    ) -> CallToolResult {
        self.render(RenderRequest::GetStats(params)).await
    }

    #[tool(
        description = "Load a capture made of 3D Gaussian splats from a .ply or .splat file on \
                       this computer and place it in the scene as one entity. It shows its base \
                       colours only and is not lit by the scene. Its data is saved in the scene."
    )]
    async fn render_import_3dgs(
        &self,
        Parameters(params): Parameters<ImportSplatsParams>,
    ) -> CallToolResult {
        self.render(RenderRequest::ImportSplats(params)).await
    }

    async fn gameplay(&self, request: GameplayRequest) -> CallToolResult {
        to_result(self.request(AgentRequest::Gameplay(request)).await)
    }

    #[tool(
        description = "Make an entity take part in the physics simulation as a rigid body, a soft \
                       body (cloth or jelly) or a walking character, with mass, friction and an \
                       optional joint. Replaces the body it had. Bodies move only while the scene \
                       plays: see pie_control."
    )]
    async fn physics_add_body(
        &self,
        Parameters(params): Parameters<AddBodyParams>,
    ) -> CallToolResult {
        self.gameplay(GameplayRequest::AddBody(params)).await
    }

    #[tool(description = "Give an entity a sound: a .wav or .ogg file on this computer, or a \
                       synthesized preset. Omitted settings of a sound that it already has stay \
                       as they are. Heard while the scene plays.")]
    async fn audio_attach_source(
        &self,
        Parameters(params): Parameters<AttachSourceParams>,
    ) -> CallToolResult {
        self.gameplay(GameplayRequest::AttachSource(params)).await
    }

    #[tool(
        description = "Write or update a gameplay script and attach it to an entity, also while \
                       the scene plays: it then switches over and keeps its variables. With \
                       errors nothing changes. Rhai source defines any of fn on_start(), \
                       on_fixed_update(dt), on_collision_enter(hit) and on_key_pressed(key). \
                       Top-level `let` variables belong to each entity and are used in functions \
                       as this.name. API: entity.get_position() / set_position(v) / move_by(v) / \
                       get_rotation() / set_rotation(degrees) / look_at(v) / forward() / \
                       get_velocity() / set_velocity(v) / walk(v) / is_grounded() / \
                       set_color(v) / set_visible(b) / name; vec3(x,y,z) with + - * /, length(), \
                       normalize(), dot, cross, distance, lerp; physics.apply_impulse(entity, v), \
                       physics.raycast(origin, direction, reach) with .hit .entity .point \
                       .normal .distance; input.is_key_down(\"space\"), \
                       input.axis(\"horizontal\"|\"vertical\"); audio.play_3d(name, position, \
                       volume), play_synth(preset, position), play(entity), stop(entity); \
                       scene.spawn(\"sphere\", position) or scene.spawn(#{mesh, position, \
                       rotation, scale, color, body: #{}}), copy(entity, position), \
                       despawn(entity), find(name) or (), time; random(a, b); log.info(text). hit \
                       has .other .point .normal .impulse."
    )]
    async fn script_attach(
        &self,
        Parameters(params): Parameters<AttachScriptParams>,
    ) -> CallToolResult {
        self.gameplay(GameplayRequest::AttachScript(params)).await
    }

    #[tool(
        description = "Play, pause, step or stop the scene. step_frames runs an exact number of \
                       ticks of a 60th of a second at once, then pauses, so the result can be \
                       inspected. Returns the state and what scripts logged since the last call. \
                       While playing, all other edits are temporary, except for scripts."
    )]
    async fn pie_control(&self, Parameters(params): Parameters<PlayParams>) -> CallToolResult {
        to_result(self.request(AgentRequest::Play(params)).await)
    }

    /// Waits for a job in the background, but not longer than the client wants to.
    async fn lab(&self, request: LabRequest) -> CallToolResult {
        let wait = Duration::from_secs(request.wait_seconds().into());
        let job = match self.request(AgentRequest::Lab(request)).await {
            Ok(AgentReply::Job(job)) => job,
            other => return to_result(other),
        };
        let start = tokio::time::Instant::now();
        while !job.has_ended() && start.elapsed() < wait {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let (value, screenshots) = describe(&job);
        let mut result = to_result(value.map(AgentReply::Json));
        result.content.extend(screenshots.into_iter().map(png_block));
        result
    }

    #[tool(
        description = "Export the open scene as a finished game for a platform. Returns the path \
                       and size of the file for players. The first export of a platform compiles \
                       for minutes: if it is not done within wait_seconds, the answer has status \
                       running and a job number to go on waiting with. The scene has to be saved once before."
    )]
    async fn build_export(
        &self,
        Parameters(params): Parameters<BuildExportParams>,
    ) -> CallToolResult {
        self.lab(LabRequest::Export(params)).await
    }

    #[tool(description = "List the virtual devices that games can be tested on: a PC with Linux, \
                       an Android phone and browsers. Shows their hardware, what a game has to \
                       achieve on them, and whether they are ready, set themselves up at the \
                       first test, or cannot be used on this computer.")]
    async fn vm_list_profiles(
        &self,
        Parameters(ListProfilesParams {}): Parameters<ListProfilesParams>,
    ) -> CallToolResult {
        // Looking for tools starts programs.
        match tokio::task::spawn_blocking(profiles).await {
            Ok(value) => CallToolResult::structured(value),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(error.to_string())]),
        }
    }

    #[tool(description = "Install the tools that virtual devices need, without testing anything. \
                       vm_test_run also does that by itself, so this is only to do it ahead of \
                       time. Downloads up to several GB from the official places. Google's \
                       licence for the Android phone can only be accepted by the user, in the \
                       editor's Device & VM Lab. Returns a job number to go on waiting with if \
                       it is not done within wait_seconds.")]
    async fn vm_setup(&self, Parameters(params): Parameters<VmSetupParams>) -> CallToolResult {
        self.lab(LabRequest::SetUp(params)).await
    }

    #[tool(description = "Build the open scene and let it play by itself on virtual devices. For \
                       each device, returns whether it passed and why not, average frame rate, \
                       slowest 1% (low_fps), frame times, peak memory and graphics memory in MiB, \
                       crashes and errors, a comparison with earlier runs, and a screenshot. If \
                       it is not done within wait_seconds, the answer has status running and a \
                       job number to go on waiting with. The first test on a device installs \
                       its tools, which can take many minutes. The scene has to be saved once \
                       before.")]
    async fn vm_test_run(&self, Parameters(params): Parameters<VmTestRunParams>) -> CallToolResult {
        self.lab(LabRequest::Test(params)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for AetherServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("aether-engine", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

fn to_result(result: AgentResult) -> CallToolResult {
    match result {
        Ok(AgentReply::Json(value)) => CallToolResult::structured(value),
        Ok(AgentReply::Image(image)) => match encode_png(&image) {
            Ok(png) => CallToolResult::success(vec![
                png_block(png),
                ContentBlock::text(format!("{} x {} pixels", image.width, image.height)),
            ]),
            Err(error) => {
                CallToolResult::error(vec![ContentBlock::text(format!("PNG encoding: {error}"))])
            }
        },
        // Only `lab` asks for jobs, and it does not pass them on.
        Ok(AgentReply::Job(job)) => to_result(describe(&job).0.map(AgentReply::Json)),
        Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
    }
}

fn png_block(png: Vec<u8>) -> ContentBlock {
    ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(png), "image/png")
}

fn encode_png(image: &CapturedImage) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.rgba)?;
    writer.finish()?;
    Ok(out)
}

fn runtime() -> std::io::Result<Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("aether-mcp")
        .enable_all()
        .build()
}

/// Serves one client over standard input and output. Nothing else may write to stdout.
pub struct StdioServer {
    runtime: Option<Runtime>,
}

impl StdioServer {
    pub fn start(handle: AgentHandle) -> std::io::Result<Self> {
        let runtime = runtime()?;
        runtime.spawn(async move {
            match AetherServer::new(handle).serve(rmcp::transport::stdio()).await {
                Ok(service) => {
                    let reason = service.waiting().await;
                    log::info!("MCP stdio client disconnected: {reason:?}");
                }
                Err(error) => log::error!("MCP stdio handshake failed: {error}"),
            }
        });
        Ok(Self { runtime: Some(runtime) })
    }
}

impl Drop for StdioServer {
    fn drop(&mut self) {
        // A blocked read on stdin cannot be cancelled, so do not wait for it.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// Serves any number of clients at `http://127.0.0.1:<port>/mcp` until dropped.
pub struct HttpServer {
    address: SocketAddr,
    runtime: Option<Runtime>,
}

impl HttpServer {
    pub const DEFAULT_PORT: u16 = 7878;

    /// Binds to loopback only. Port 0 picks a free port.
    pub fn start(handle: AgentHandle, port: u16) -> std::io::Result<Self> {
        let runtime = runtime()?;
        let listener =
            runtime.block_on(tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)))?;
        let address = listener.local_addr()?;
        // The default configuration accepts only loopback `Host` headers. Rejecting every
        // `Origin` as well keeps web pages in the user's browser from driving the editor.
        let config = StreamableHttpServerConfig::default().enforce_origin_validation();
        let service = StreamableHttpService::new(
            move || Ok(AetherServer::new(handle.clone())),
            Arc::new(LocalSessionManager::default()),
            config,
        );
        let router = axum::Router::new().nest_service("/mcp", service);
        runtime.spawn(async move {
            if let Err(error) = axum::serve(listener, router).await {
                log::error!("MCP HTTP server stopped: {error}");
            }
        });
        Ok(Self { address, runtime: Some(runtime) })
    }

    pub fn url(&self) -> String {
        format!("http://{}/mcp", self.address)
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
