//! Procedural materials: a typed, acyclic graph of nodes that compiles to WGSL.

mod compile;
mod nodes;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use compile::{Compiled, MAX_PARAMETERS, MAX_TEXTURES, TextureUse};
pub use nodes::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct NodeId(pub u32);

/// An input or output of a node, by name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SocketId {
    pub node: NodeId,
    pub socket: String,
}

impl SocketId {
    pub fn new(node: NodeId, socket: impl Into<String>) -> Self {
        Self { node, socket: socket.into() }
    }
}

/// A constant: one number, or a list of 2 to 4.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum SocketValue {
    Float(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
}

impl SocketValue {
    pub fn value_type(self) -> ValueType {
        match self {
            Self::Float(_) => ValueType::Float,
            Self::Vec2(_) => ValueType::Vec2,
            Self::Vec3(_) => ValueType::Vec3,
            Self::Vec4(_) => ValueType::Vec4,
        }
    }
    /// Unused components are 0.
    pub fn components(self) -> [f32; 4] {
        match self {
            Self::Float(x) => [x, 0.0, 0.0, 0.0],
            Self::Vec2([x, y]) => [x, y, 0.0, 0.0],
            Self::Vec3([x, y, z]) => [x, y, z, 0.0],
            Self::Vec4(v) => v,
        }
    }
    pub fn from_components(ty: ValueType, [x, y, z, w]: [f32; 4]) -> Self {
        match ty {
            ValueType::Float => Self::Float(x),
            ValueType::Vec2 => Self::Vec2([x, y]),
            ValueType::Vec3 => Self::Vec3([x, y, z]),
            ValueType::Vec4 => Self::Vec4([x, y, z, w]),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub kind: NodeKind,
    /// Place on the editor's canvas.
    #[serde(default)]
    pub position: [f32; 2],
    /// Constants of unconnected inputs that differ from their defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, SocketValue>,
}

impl Node {
    pub fn new(kind: NodeKind) -> Self {
        Self { kind, position: [0.0; 2], values: BTreeMap::new() }
    }
    /// The constant that an input uses while it is not connected, if it has one.
    pub fn value(&self, input: &InputSpec) -> Option<SocketValue> {
        let InputDefault::Constant(default) = input.default else { return None };
        let value = self.values.get(input.name).copied();
        Some(value.unwrap_or_else(|| SocketValue::from_components(input.ty, default)))
    }
}

#[derive(Clone, Debug, Error, PartialEq)]
pub enum GraphError {
    #[error("node {} does not exist", .0.0)]
    NoNode(NodeId),
    #[error("node {} already exists", .0.0)]
    NodeExists(NodeId),
    #[error("{node} has no input called {socket}; its inputs are: {}", names(.has))]
    NoInput { node: &'static str, socket: String, has: Vec<&'static str> },
    #[error("{node} has no output called {socket}; its outputs are: {}", names(.has))]
    NoOutput { node: &'static str, socket: String, has: Vec<&'static str> },
    #[error("a {} output cannot feed a {} input", .from.name(), .to.name())]
    Mismatch { from: ValueType, to: ValueType },
    #[error("this link would make the graph depend on itself")]
    Cycle,
    #[error("{0}")]
    Invalid(&'static str),
}

fn names(list: &[&'static str]) -> String {
    if list.is_empty() { "none".to_owned() } else { list.join(", ") }
}

/// One change to a graph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum GraphEdit {
    AddNode {
        /// Omit to have one assigned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<NodeId>,
        node: Node,
    },
    /// Remove a node with its links.
    RemoveNode {
        id: NodeId,
    },
    /// Change the type or settings of a node. Links to sockets that no longer fit are removed.
    SetKind {
        id: NodeId,
        kind: NodeKind,
    },
    MoveNode {
        id: NodeId,
        position: [f32; 2],
    },
    /// Set the constant of an input.
    SetValue {
        input: SocketId,
        value: SocketValue,
    },
    /// Link an output to an input, replacing the input's previous link.
    Connect {
        from: SocketId,
        to: SocketId,
    },
    Disconnect {
        to: SocketId,
    },
    /// Choose whether the surface is opaque, cut out or lets light through.
    SetSurface {
        surface: SurfaceMode,
    },
    /// Replace the whole graph.
    Replace {
        graph: MaterialGraph,
    },
}

/// The serialized form keeps nodes and links as plain lists.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "MaterialGraph"))]
#[serde(deny_unknown_fields)]
struct GraphDocument {
    nodes: Vec<NodeRecord>,
    #[serde(default)]
    links: Vec<Link>,
    /// Whether the opacity of the surface counts, and how.
    #[serde(default, skip_serializing_if = "SurfaceMode::is_opaque")]
    surface: SurfaceMode,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct NodeRecord {
    id: NodeId,
    #[serde(flatten)]
    node: Node,
}

/// A connection from an output to an input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub from: SocketId,
    pub to: SocketId,
}

/// A valid graph: links join existing sockets of matching types and never form a cycle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "GraphDocument", into = "GraphDocument")]
pub struct MaterialGraph {
    nodes: BTreeMap<NodeId, Node>,
    /// The output that feeds each connected input.
    links: BTreeMap<SocketId, SocketId>,
    surface: SurfaceMode,
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for MaterialGraph {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "MaterialGraph".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        GraphDocument::json_schema(generator)
    }
}

const MAX_NODES: usize = 256;

impl Default for MaterialGraph {
    /// A plain surface.
    fn default() -> Self {
        let node = Node { position: [300.0, 80.0], ..Node::new(NodeKind::PrincipledBsdf) };
        Self {
            nodes: BTreeMap::from([(NodeId(1), node)]),
            links: BTreeMap::new(),
            surface: SurfaceMode::Opaque,
        }
    }
}

impl From<MaterialGraph> for GraphDocument {
    fn from(graph: MaterialGraph) -> Self {
        Self {
            nodes: graph.nodes.into_iter().map(|(id, node)| NodeRecord { id, node }).collect(),
            links: graph.links.into_iter().map(|(to, from)| Link { from, to }).collect(),
            surface: graph.surface,
        }
    }
}

impl TryFrom<GraphDocument> for MaterialGraph {
    type Error = GraphError;
    fn try_from(document: GraphDocument) -> Result<Self, GraphError> {
        check_surface(document.surface)?;
        let (nodes, links) = (BTreeMap::new(), BTreeMap::new());
        let mut graph = Self { nodes, links, surface: document.surface };
        for NodeRecord { id, node } in document.nodes {
            graph.add(Some(id), node)?;
        }
        for Link { from, to } in document.links {
            graph.connect(from, to)?;
        }
        Ok(graph)
    }
}

fn check_kind(kind: &NodeKind) -> Result<(), GraphError> {
    if let NodeKind::ColorRamp { stops, .. } = kind {
        if !(2..=MAX_RAMP_STOPS).contains(&stops.len()) {
            return Err(GraphError::Invalid("a color ramp needs 2 to 16 stops"));
        }
        if !stops
            .iter()
            .all(|s| (0.0..=1.0).contains(&s.position) && s.color.iter().all(|c| c.is_finite()))
            || !stops.is_sorted_by_key(|s| s.position)
        {
            return Err(GraphError::Invalid(
                "ramp stops need ascending positions from 0 to 1 and finite colours",
            ));
        }
    }
    Ok(())
}

fn check_surface(surface: SurfaceMode) -> Result<(), GraphError> {
    if surface.is_valid() {
        Ok(())
    } else {
        Err(GraphError::Invalid("the cutoff must be from 0 to 1"))
    }
}

fn check_value(kind: &NodeKind, name: &str, value: SocketValue) -> Result<(), GraphError> {
    let input = find_input(kind, name)?;
    if !matches!(input.default, InputDefault::Constant(_)) {
        return Err(GraphError::Invalid("this input has no constant; connect something to it"));
    }
    if value.value_type() != input.ty {
        return Err(GraphError::Mismatch { from: value.value_type(), to: input.ty });
    }
    if value.components().iter().any(|x| !x.is_finite()) {
        return Err(GraphError::Invalid("values must be finite"));
    }
    Ok(())
}

fn find_input(kind: &NodeKind, name: &str) -> Result<&'static InputSpec, GraphError> {
    kind.input(name).ok_or_else(|| GraphError::NoInput {
        node: kind.name(),
        socket: name.to_owned(),
        has: kind.inputs().iter().map(|s| s.name).collect(),
    })
}

fn find_output(kind: &NodeKind, name: &str) -> Result<&'static OutputSpec, GraphError> {
    kind.output(name).ok_or_else(|| GraphError::NoOutput {
        node: kind.name(),
        socket: name.to_owned(),
        has: kind.outputs().iter().map(|s| s.name).collect(),
    })
}

impl MaterialGraph {
    pub fn surface(&self) -> SurfaceMode {
        self.surface
    }
    /// Whether the finished surface depends on colours or the second set of UVs of the mesh.
    pub fn uses_more_corners(&self) -> bool {
        self.nodes.values().any(|n| n.kind == NodeKind::VertexColor)
            || self.links.values().any(|from| from.socket == "uv_2")
    }
    /// Whether something in the graph is unknown to versions of Aether before opacity.
    pub fn has_opacity_or_more_corners(&self) -> bool {
        !self.surface.is_opaque()
            || self.uses_more_corners()
            || self.links.keys().any(|to| to.socket == "opacity")
            || self.nodes.values().any(|n| n.values.contains_key("opacity"))
    }
    pub fn nodes(&self) -> impl Iterator<Item = (NodeId, &Node)> {
        self.nodes.iter().map(|(&id, node)| (id, node))
    }
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }
    /// All links, as `(from, to)`.
    pub fn links(&self) -> impl Iterator<Item = (&SocketId, &SocketId)> {
        self.links.iter().map(|(to, from)| (from, to))
    }
    /// The output that feeds an input.
    pub fn source(&self, node: NodeId, input: &str) -> Option<&SocketId> {
        self.links.get(&SocketId::new(node, input))
    }
    /// The node that describes the finished surface.
    pub fn output_node(&self) -> Option<NodeId> {
        self.nodes().find(|(_, n)| n.kind == NodeKind::PrincipledBsdf).map(|(id, _)| id)
    }
    /// Base colour and emitted light where inputs without a link are used as they are and
    /// linked ones count with the value they have when nothing is connected.
    pub fn plain_colors(&self) -> Option<[[f32; 3]; 2]> {
        let node = self.node(self.output_node()?)?;
        let inputs = node.kind.inputs();
        let value = |name: &str| {
            let input = inputs.iter().find(|input| input.name == name)?;
            Some(node.value(input)?.components())
        };
        let [r, g, b, _] = value("base_color")?;
        let light = value("emissive").unwrap_or_default();
        let strength = value("emissive_strength").map_or(1.0, |v| v[0]);
        Some([[r, g, b], [0, 1, 2].map(|i| light[i] * strength)])
    }
    /// Images used by any node.
    pub fn images(&self) -> BTreeSet<ImageId> {
        self.nodes
            .values()
            .filter_map(|n| match n.kind {
                NodeKind::ImageTexture { image, .. } => image,
                _ => None,
            })
            .collect()
    }

    fn get(&self, id: NodeId) -> Result<&Node, GraphError> {
        self.nodes.get(&id).ok_or(GraphError::NoNode(id))
    }
    fn get_mut(&mut self, id: NodeId) -> Result<&mut Node, GraphError> {
        self.nodes.get_mut(&id).ok_or(GraphError::NoNode(id))
    }

    /// The ID that a new node gets.
    pub fn next_id(&self) -> NodeId {
        NodeId(self.nodes.keys().next_back().map_or(1, |id| id.0.saturating_add(1)))
    }

    fn add(&mut self, id: Option<NodeId>, node: Node) -> Result<NodeId, GraphError> {
        let id = id.unwrap_or_else(|| self.next_id());
        if self.nodes.contains_key(&id) {
            return Err(GraphError::NodeExists(id));
        }
        if self.nodes.len() >= MAX_NODES {
            return Err(GraphError::Invalid("a graph can have at most 256 nodes"));
        }
        if !node.position.iter().all(|x| x.is_finite()) {
            return Err(GraphError::Invalid("node positions must be finite"));
        }
        check_kind(&node.kind)?;
        for (name, &value) in &node.values {
            check_value(&node.kind, name, value)?;
        }
        self.nodes.insert(id, node);
        Ok(id)
    }

    /// Checks whether a link would be accepted.
    pub fn can_connect(&self, from: &SocketId, to: &SocketId) -> Result<(), GraphError> {
        let output = find_output(&self.get(from.node)?.kind, &from.socket)?;
        let input = find_input(&self.get(to.node)?.kind, &to.socket)?;
        if !input.connectable {
            return Err(GraphError::Invalid("this setting only takes a value"));
        }
        if !output.ty.converts_to(input.ty) {
            return Err(GraphError::Mismatch { from: output.ty, to: input.ty });
        }
        // The link closes a cycle if its source already depends on its target.
        let mut open = vec![from.node];
        let mut seen = BTreeSet::new();
        while let Some(id) = open.pop() {
            if id == to.node {
                return Err(GraphError::Cycle);
            }
            if seen.insert(id) {
                open.extend(self.inputs_of(id).map(|(_, source)| source.node));
            }
        }
        Ok(())
    }

    /// The links into a node.
    fn inputs_of(&self, id: NodeId) -> impl Iterator<Item = (&SocketId, &SocketId)> {
        let first = SocketId::new(id, "");
        self.links.range(first..).take_while(move |(to, _)| to.node == id)
    }

    fn connect(&mut self, from: SocketId, to: SocketId) -> Result<(), GraphError> {
        self.can_connect(&from, &to)?;
        self.links.insert(to, from);
        Ok(())
    }

    /// Applies an edit, and returns the ID of the node it added. After an error the graph is
    /// unchanged.
    pub fn apply(&mut self, edit: &GraphEdit) -> Result<Option<NodeId>, GraphError> {
        match edit {
            GraphEdit::AddNode { id, node } => return self.add(*id, node.clone()).map(Some),
            GraphEdit::RemoveNode { id } => {
                self.get(*id)?;
                self.nodes.remove(id);
                self.links.retain(|to, from| to.node != *id && from.node != *id);
            }
            GraphEdit::SetKind { id, kind } => {
                check_kind(kind)?;
                let node = self.get_mut(*id)?;
                node.kind = kind.clone();
                node.values.retain(|name, value| check_value(kind, name, *value).is_ok());
                let links = std::mem::take(&mut self.links);
                for (to, from) in links {
                    // Fails only for sockets that changed.
                    let _ = self.connect(from, to);
                }
            }
            GraphEdit::MoveNode { id, position } => {
                if !position.iter().all(|x| x.is_finite()) {
                    return Err(GraphError::Invalid("node positions must be finite"));
                }
                self.get_mut(*id)?.position = *position;
            }
            GraphEdit::SetValue { input, value } => {
                let node = self.get_mut(input.node)?;
                check_value(&node.kind, &input.socket, *value)?;
                match node.values.get_mut(&input.socket) {
                    Some(current) => *current = *value,
                    None => {
                        node.values.insert(input.socket.clone(), *value);
                    }
                }
            }
            GraphEdit::Connect { from, to } => self.connect(from.clone(), to.clone())?,
            GraphEdit::Disconnect { to } => {
                if self.links.remove(to).is_none() {
                    return Err(GraphError::Invalid("nothing is connected to this input"));
                }
            }
            GraphEdit::SetSurface { surface } => {
                check_surface(*surface)?;
                self.surface = *surface;
            }
            GraphEdit::Replace { graph } => self.clone_from(graph),
        }
        Ok(None)
    }
}
