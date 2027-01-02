//! Graph editing rules and generated code.

use aether_dcc::glb::{GlbMaterial, GlbTextures};
use aether_dcc::material_graph::*;

fn socket(node: u32, name: &str) -> SocketId {
    SocketId::new(NodeId(node), name)
}

fn add(graph: &mut MaterialGraph, kind: NodeKind) -> u32 {
    let edit = GraphEdit::AddNode { id: None, node: Node::new(kind) };
    graph.apply(&edit).unwrap().unwrap().0
}

fn connect(
    graph: &mut MaterialGraph,
    from: (u32, &str),
    to: (u32, &str),
) -> Result<(), GraphError> {
    let edit = GraphEdit::Connect { from: socket(from.0, from.1), to: socket(to.0, to.1) };
    graph.apply(&edit).map(drop)
}

const SURFACE: u32 = 1;

#[test]
fn cycles_are_refused_and_change_nothing() {
    let mut graph = MaterialGraph::default();
    let math = || NodeKind::Math { operation: MathOperation::Add };
    let [a, b, c] = [0; 3].map(|_| add(&mut graph, math()));
    connect(&mut graph, (a, "value"), (b, "a")).unwrap();
    connect(&mut graph, (b, "value"), (c, "a")).unwrap();
    let before = graph.clone();
    assert_eq!(connect(&mut graph, (c, "value"), (a, "b")), Err(GraphError::Cycle));
    assert_eq!(connect(&mut graph, (a, "value"), (a, "b")), Err(GraphError::Cycle));
    assert_eq!(graph, before);
    // Several paths between two nodes are fine.
    connect(&mut graph, (a, "value"), (c, "b")).unwrap();

    // Files cannot smuggle one in either.
    let mut json = serde_json::to_value(&graph).unwrap();
    json["links"].as_array_mut().unwrap().push(serde_json::json!({
        "from": {"node": c, "socket": "value"}, "to": {"node": a, "socket": "a"}
    }));
    assert!(serde_json::from_value::<MaterialGraph>(json).is_err());
}

#[test]
fn sockets_are_strictly_typed() {
    let mut graph = MaterialGraph::default();
    let coordinates = add(&mut graph, NodeKind::TextureCoordinate);
    let noise = add(&mut graph, NodeKind::Noise3d { basis: NoiseBasis::Perlin });
    let mismatch = |r| matches!(r, Err(GraphError::Mismatch { .. }));
    assert!(mismatch(connect(&mut graph, (coordinates, "object"), (SURFACE, "roughness"))));
    assert!(mismatch(connect(&mut graph, (coordinates, "uv"), (noise, "vector"))));
    connect(&mut graph, (coordinates, "object"), (noise, "vector")).unwrap();
    connect(&mut graph, (noise, "value"), (SURFACE, "base_color")).unwrap();
    connect(&mut graph, (noise, "value"), (SURFACE, "roughness")).unwrap();
    // `octaves` only takes a value.
    assert!(connect(&mut graph, (noise, "value"), (noise, "octaves")).is_err());
    let error = connect(&mut graph, (noise, "colour"), (SURFACE, "metallic")).unwrap_err();
    assert_eq!(error.to_string(), "Noise 3D has no output called colour; its outputs are: value");

    let set = |input, value| GraphEdit::SetValue { input, value };
    let wrong = set(socket(SURFACE, "metallic"), SocketValue::Vec3([1.0; 3]));
    assert!(graph.apply(&wrong).is_err());
    let nan = set(socket(SURFACE, "metallic"), SocketValue::Float(f32::NAN));
    assert!(graph.apply(&nan).is_err());

    // A changed node keeps the links that still fit.
    let kind = NodeKind::Noise3d { basis: NoiseBasis::Simplex };
    graph.apply(&GraphEdit::SetKind { id: NodeId(noise), kind }).unwrap();
    assert_eq!(graph.links().count(), 3);
    graph.apply(&GraphEdit::SetKind { id: NodeId(noise), kind: NodeKind::Color }).unwrap();
    assert_eq!(graph.links().count(), 0, "a color has none of these sockets");
}

#[test]
fn code_depends_on_structure_only() {
    let mut graph = MaterialGraph::default();
    let noise = add(&mut graph, NodeKind::Noise3d { basis: NoiseBasis::Perlin });
    let unused = add(&mut graph, NodeKind::Voronoi);
    connect(&mut graph, (noise, "value"), (SURFACE, "roughness")).unwrap();
    let first = graph.compile().unwrap();
    assert_eq!(first, graph.clone().compile().unwrap());
    let json = serde_json::to_string(&graph).unwrap();
    let loaded: MaterialGraph = serde_json::from_str(&json).unwrap();
    assert_eq!(first, loaded.compile().unwrap());
    assert!(!first.wgsl.contains(&format!("n{unused}_")), "unused nodes cost nothing");
    let used = first.wgsl.find(&format!("let n{noise}_value")).unwrap();
    assert!(used < first.wgsl.find("out.roughness").unwrap());

    let input = socket(noise, "scale");
    graph.apply(&GraphEdit::SetValue { input, value: SocketValue::Float(9.0) }).unwrap();
    graph.apply(&GraphEdit::MoveNode { id: NodeId(noise), position: [5.0; 2] }).unwrap();
    let second = graph.compile().unwrap();
    assert_eq!(first.wgsl, second.wgsl);
    assert_ne!(first.parameters, second.parameters);

    graph.apply(&GraphEdit::RemoveNode { id: NodeId(SURFACE) }).unwrap();
    assert!(graph.compile().is_err());
}

#[test]
fn gltf_materials_convert_both_ways() {
    let material = GlbMaterial {
        base_color: glam(0.5, 1.0, 0.25),
        metallic: 1.0,
        roughness: 0.75,
        emissive: glam(1.0, 1.0, 1.0),
        emissive_strength: 3.0,
        normal_scale: 0.5,
        textures: GlbTextures {
            base_color: Some(0),
            metallic_roughness: Some(1),
            normal: Some(2),
            emissive: Some(3),
            occlusion: Some(1),
            ..GlbTextures::default()
        },
        ..GlbMaterial::default()
    };
    let graph = aether_dcc::graph_from_glb(&material, |i| Some(ImageId(10 + i as u64)));
    graph.compile().unwrap();
    let (back, lost) = aether_dcc::graph_to_glb(&graph, |image| image.0 as usize - 10);
    assert_eq!((back, lost), (material, vec![]));

    let mut graph = MaterialGraph::default();
    let noise = add(&mut graph, NodeKind::Noise3d { basis: NoiseBasis::Perlin });
    connect(&mut graph, (noise, "value"), (SURFACE, "roughness")).unwrap();
    assert_eq!(aether_dcc::graph_to_glb(&graph, |_| 0).1, ["roughness"]);
}

fn glam(x: f32, y: f32, z: f32) -> aether_dcc::glam::Vec3 {
    aether_dcc::glam::Vec3::new(x, y, z)
}
