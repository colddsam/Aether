//! Drives the real MCP server with a real MCP client, against a fake editor thread.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::mpsc::channel;

use aether_agent::protocol::*;
use aether_agent::server::AetherServer;
use aether_agent::{AgentHandle, HttpServer, agent_queue};
use aether_core::{CommandBus, CommandSource};
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock};
use rmcp::service::RunningService;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

/// Plays the editor's main thread: owns the bus and answers queued requests.
fn fake_editor() -> AgentHandle {
    let (wake, woken) = channel();
    let (handle, queue) = agent_queue(move || {
        let _ = wake.send(());
    });
    std::thread::spawn(move || {
        let mut bus = CommandBus::default();
        let mut lab = aether_vm::lab::Lab::default();
        let mut link = aether_agent::blender::BlenderLink::new(None, || {});
        while woken.recv().is_ok() {
            while let Some(pending) = queue.poll() {
                let (request, reply) = pending.split();
                reply(match request {
                    AgentRequest::Inspect(p) => handle_inspect(&mut bus, &p),
                    AgentRequest::Mutate(p) => handle_mutate(&mut bus, p),
                    AgentRequest::Files(p) => aether_agent::files::handle(&mut bus, p, None),
                    AgentRequest::Studio(p) => aether_agent::studio::handle(&mut bus, p, None),
                    AgentRequest::Render(p) => {
                        aether_agent::render::handle(&mut bus, p, None, Default::default)
                    }
                    AgentRequest::Gameplay(p) => aether_agent::gameplay::handle(&mut bus, p, None),
                    AgentRequest::Lab(p) => aether_agent::lab::handle(&mut bus, &p, None, &mut lab),
                    AgentRequest::Links(p) => {
                        link.update(&mut bus, None, None, false);
                        aether_agent::links::handle(&mut bus, p, None, &mut link)
                    }
                    AgentRequest::Play(p) => {
                        p.validated_frames().map(|n| AgentReply::Json(json!(n)))
                    }
                    AgentRequest::Capture(p) => p.validated_size().map(|[width, height]| {
                        AgentReply::Image(CapturedImage {
                            width,
                            height,
                            rgba: vec![200; (width * height * 4) as usize],
                        })
                    }),
                });
                assert!(bus.log().iter().all(|e| e.source == CommandSource::Agent));
            }
        }
    });
    handle
}

type Client = RunningService<RoleClient, ()>;

async fn call(client: &Client, tool: &'static str, arguments: Value) -> CallToolResult {
    let arguments = arguments.as_object().unwrap().clone();
    client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .expect("the call reaches the tool")
}

async fn session(client: Client) {
    let info = client.peer_info().expect("server info");
    assert!(info.instructions.as_ref().is_some_and(|i| i.contains("scene_inspect")));

    let tools = client.list_all_tools().await.unwrap();
    let mut names: Vec<_> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "asset_export",
            "asset_import",
            "asset_link_resolve",
            "asset_links",
            "asset_reimport",
            "asset_variants",
            "audio_attach_source",
            "build_export",
            "dcc_create_primitive",
            "dcc_edit_mesh",
            "dcc_export_glb",
            "dcc_material_graph",
            "dcc_sculpt_stroke",
            "physics_add_body",
            "pie_control",
            "render_get_stats",
            "render_import_3dgs",
            "render_set_config",
            "scene_inspect",
            "scene_mutate",
            "script_attach",
            "viewport_capture",
            "vm_list_profiles",
            "vm_setup",
            "vm_test_run"
        ]
    );
    let mutate = tools.iter().find(|t| t.name == "scene_mutate").unwrap();
    let schema = serde_json::to_string(&mutate.input_schema).unwrap();
    for expected in ["set_transform", "base_color", "keep_world_transform"] {
        assert!(schema.contains(expected), "schema documents {expected}");
    }

    let spawn = |id: u64, parent: Value, name: &str| {
        json!({"type": "spawn", "id": id, "parent": parent,
               "entity": {"name": name, "mesh": "cube", "transform": {"translation": [0, 1, 0]}}})
    };
    let result = call(
        &client,
        "scene_mutate",
        json!({"label": "Build tower", "commands": [spawn(10, Value::Null, "Base"), spawn(11, json!(10), "Top")]}),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    assert_eq!(result.structured_content.unwrap()["created"], json!([10, 11]));

    let inspect = |arguments| {
        let client = &client;
        async move { call(client, "scene_inspect", arguments).await.structured_content.unwrap() }
    };
    let scene = inspect(json!({})).await;
    assert_eq!(scene["entity_count"], 2);
    assert_eq!(scene["undo"], "Build tower");
    assert_eq!(scene["entities"][0]["children"][0]["name"], "Top");
    assert_eq!(scene["entities"][0]["children"][0]["world_position"], json!([0.0, 2.0, 0.0]));
    assert_eq!(scene["bounds"]["max"], json!([0.5, 2.5, 0.5]));
    let filtered = inspect(json!({"name_contains": "TOP"})).await;
    assert_eq!(filtered["entities"].as_array().unwrap().len(), 1);

    // A failing batch changes nothing and explains itself.
    let failed = call(
        &client,
        "scene_mutate",
        json!({"commands": [{"type": "delete", "id": 10}, {"type": "delete", "id": 99}]}),
    )
    .await;
    assert_eq!(failed.is_error, Some(true));
    assert!(format!("{:?}", failed.content).contains("#99 does not exist"));
    assert_eq!(inspect(json!({})).await["entity_count"], 2);

    call(&client, "scene_mutate", json!({"commands": [{"type": "undo"}]})).await;
    assert_eq!(inspect(json!({})).await["entity_count"], 0);

    let studio = async |tool, arguments| {
        let result = call(&client, tool, arguments).await;
        assert_ne!(result.is_error, Some(true), "{result:?}");
        result.structured_content.unwrap()
    };
    let created = studio("dcc_create_primitive", json!({"shape": {"shape": "ico_sphere"}})).await;
    let entity = &created["entity"];
    let edited = studio(
        "dcc_edit_mesh",
        json!({"entity": entity, "operations": [
            {"op": "voxel_remesh", "voxel_size": 0.05}, {"op": "unwrap_uv"}]}),
    )
    .await;
    assert_eq!(edited["uv"]["flipped"], 0);
    let stroke = json!({"entity": entity, "brush": "clay", "radius": 0.2, "strength": 0.8,
        "points": [[0, 0.5, 0], [0.2, 0.45, 0]]});
    studio("dcc_sculpt_stroke", stroke).await;
    let graph = studio("dcc_material_graph", json!({"assign_to": [entity]})).await;
    assert_eq!(graph["used_by"], json!([entity]));

    let config = studio("render_set_config", json!({"volumetric_density": 0.1})).await;
    assert_eq!(config["tier"], "tier0");
    let refused = call(&client, "render_set_config", json!({"gi_mode": "restir"})).await;
    assert_eq!(refused.is_error, Some(true));
    let stats = studio("render_get_stats", json!({})).await;
    assert!(stats["draw_calls"].is_number() && stats["config"]["taa"] == true);
    // One white splat of 10 cm.
    let mut splat: Vec<u8> = [0.0f32, 1.0, 0.0, 0.1, 0.1, 0.1].map(f32::to_le_bytes).concat();
    splat.extend([255, 255, 255, 255, 255, 128, 128, 128]);
    // Tests run at the same time, in threads of one process.
    let unique = (std::process::id(), std::thread::current().id());
    let path = std::env::temp_dir().join(format!("aether_test_{unique:?}.splat"));
    std::fs::write(&path, splat).unwrap();
    let import = json!({"path": path, "transform": {"translation": [5, 0, 0]}});
    let imported = studio("render_import_3dgs", import).await;
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        (&imported["splats"], &imported["bounds"]["min"]),
        (&json!(1), &json!([5.0, 1.0, 0.0]))
    );
    assert_eq!(inspect(json!({})).await["material_graphs"][0]["nodes"], 1);
    assert!(studio("dcc_export_glb", json!({})).await["glb_base64"].is_string());
    // A linked file is read again without doubling what it holds.
    let file = std::env::temp_dir().join(format!("aether_test_{unique:?}.obj"));
    std::fs::write(&file, "o Flag\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    let linked = studio("asset_reimport", json!({"path": file})).await;
    assert_eq!(linked["reading"], Value::Null, "{linked}");
    let number = linked["links"][0]["link"].clone();
    let revision = linked["revision"].clone();
    let again = studio("asset_reimport", json!({"link": number})).await;
    assert_eq!((&again["links"][0]["link"], &again["revision"]), (&number, &revision), "{again}");
    assert_eq!(studio("asset_links", json!({})).await["conflicts"], json!([]));
    let nothing = call(&client, "asset_link_resolve", json!({"keep": "aether"})).await;
    assert_eq!(nothing.is_error, Some(true));
    std::fs::remove_file(file).unwrap();

    let exported = studio("asset_export", json!({"format": "usda"})).await;
    assert_eq!(exported["files"][0]["name"], "scene.usda");

    // Bones, and a clip that moves one of them.
    let commands = json!([
        {"type": "create_rig", "id": 500, "name": "Arm", "bones": [
            {"name": "Upper"}, {"name": "Lower", "parent": 0, "translation": [0, 1, 0]}]},
        {"type": "edit_clips", "id": 500, "edits": [
            {"edit": "add_clip", "name": "Wave"},
            {"edit": "set_keys", "clip": 0, "time": 0.0,
             "bones": [{"bone": 1, "rotation": [0, 0, 0, 1]}]},
            {"edit": "set_keys", "clip": 0, "time": 0.5,
             "bones": [{"bone": 1, "rotation": [0, 0, 0.6, 0.8]}]}]}
    ]);
    studio("scene_mutate", json!({"label": "Wave", "commands": commands})).await;
    let rig = &inspect(json!({})).await["rigs"][0];
    assert_eq!(rig["clips"], json!([{"index": 0, "name": "Wave", "seconds": 0.5, "keys": 2}]));
    assert_eq!(rig["rests"][1]["translation"], json!([0.0, 1.0, 0.0]));
    let refuse = async |arguments| {
        let result = call(&client, "scene_mutate", arguments).await;
        assert_eq!(result.is_error, Some(true), "{result:?}");
        format!("{:?}", result.content)
    };
    // Shapes have keys as well, if the rig has any.
    let shapes = json!([{"type": "edit_clips", "id": 500, "edits": [
        {"edit": "set_keys", "clip": 0, "time": 0.5, "shapes": [{"shape": 0, "weight": 1}]}]}]);
    assert!(refuse(json!({"commands": shapes})).await.contains("no shape 0"));
    // Agents hear when they know more than the editor.
    let version = inspect(json!({})).await["command_version"].as_u64().unwrap();
    let rename = json!([{"type": "rename", "id": 500, "name": "X"}]);
    let error = refuse(json!({"commands": rename, "command_version": version + 1})).await;
    assert!(error.contains(&format!("only has version {version}")), "{error}");

    let image = call(&client, "viewport_capture", json!({"width": 64, "height": 32})).await;
    let ContentBlock::Image(image) = &image.content[0] else { panic!("expected an image") };
    assert_eq!(image.mime_type, "image/png");
    use base64::Engine;
    let png = base64::engine::general_purpose::STANDARD.decode(&image.data).unwrap();
    let reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
    assert_eq!((reader.info().width, reader.info().height), (64, 32));
    let too_big = call(&client, "viewport_capture", json!({"width": 100_000})).await;
    assert_eq!(too_big.is_error, Some(true));

    client.cancel().await.unwrap();
}

/// The stdio transport is this same newline-delimited stream, just attached to a process.
#[tokio::test(flavor = "multi_thread")]
async fn session_over_a_byte_stream() {
    let (server_io, client_io) = tokio::io::duplex(1 << 16);
    let server = AetherServer::new(fake_editor());
    let server =
        tokio::spawn(async move { server.serve(server_io).await.unwrap().waiting().await });
    session(().serve(client_io).await.unwrap()).await;
    server.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn session_over_http() {
    let handle = fake_editor();
    let server =
        tokio::task::spawn_blocking(|| HttpServer::start(handle, 0)).await.unwrap().unwrap();
    session(().serve(StreamableHttpClientTransport::from_uri(server.url())).await.unwrap()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn http_rejects_web_pages_and_foreign_hosts() {
    let handle = fake_editor();
    let server =
        tokio::task::spawn_blocking(|| HttpServer::start(handle, 0)).await.unwrap().unwrap();
    let post = |header: Option<(&'static str, &'static str)>| {
        let mut request = reqwest::Client::new()
            .post(server.url())
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(
                json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                    "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "1"}}})
                .to_string(),
            );
        if let Some((name, value)) = header {
            request = request.header(name, value);
        }
        async move { request.send().await.unwrap().status().as_u16() }
    };
    assert_eq!(post(None).await, 200);
    assert_eq!(post(Some(("origin", "https://evil.example"))).await, 403);
    assert_eq!(post(Some(("origin", "http://localhost:3000"))).await, 403);
    assert_eq!(post(Some(("host", "evil.example"))).await, 403);
}
