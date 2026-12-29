//! Gameplay logic as a graph of nodes. Flow links say what happens next, and the other links
//! carry values. `aether_script::visual_graph` turns a graph into a script.

use std::collections::{BTreeMap, BTreeSet};

use aether_asset::NodeId;
use aether_asset::material_graph::{Link, SocketId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::audio::SynthPreset;
use crate::components::Primitive;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LogicType {
    /// What happens next.
    Flow,
    Number,
    Vector,
    Bool,
    Text,
    Entity,
}

impl LogicType {
    /// Types that variables can have.
    pub const VALUES: [Self; 4] = [Self::Number, Self::Vector, Self::Bool, Self::Text];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Flow => "Flow",
            Self::Number => "Number",
            Self::Vector => "Vector",
            Self::Bool => "Yes or no",
            Self::Text => "Text",
            Self::Entity => "Entity",
        }
    }

    /// Every value can be shown as text; otherwise types have to be the same.
    pub fn converts_to(self, to: Self) -> bool {
        self == to || (to == Self::Text && self != Self::Flow)
    }
}

/// A constant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum LogicValue {
    Bool(bool),
    Number(f32),
    Vector([f32; 3]),
    Text(String),
}

impl LogicValue {
    pub fn logic_type(&self) -> LogicType {
        match self {
            Self::Bool(_) => LogicType::Bool,
            Self::Number(_) => LogicType::Number,
            Self::Vector(_) => LogicType::Vector,
            Self::Text(_) => LogicType::Text,
        }
    }
}

/// What an input uses while nothing is connected.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LogicDefault {
    Bool(bool),
    Number(f32),
    Vector([f32; 3]),
    Text(&'static str),
    /// The entity that runs the script.
    Itself,
    /// Flow inputs.
    Nothing,
}

impl LogicDefault {
    pub const fn logic_type(self) -> LogicType {
        match self {
            Self::Bool(_) => LogicType::Bool,
            Self::Number(_) => LogicType::Number,
            Self::Vector(_) => LogicType::Vector,
            Self::Text(_) => LogicType::Text,
            Self::Itself => LogicType::Entity,
            Self::Nothing => LogicType::Flow,
        }
    }
    pub fn value(self) -> Option<LogicValue> {
        Some(match self {
            Self::Bool(v) => LogicValue::Bool(v),
            Self::Number(v) => LogicValue::Number(v),
            Self::Vector(v) => LogicValue::Vector(v),
            Self::Text(v) => LogicValue::Text(v.to_owned()),
            Self::Itself | Self::Nothing => return None,
        })
    }
}

macro_rules! named {
    ($(#[$meta:meta])* $name:ident { $($(#[$about:meta])* $variant:ident = $label:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($(#[$about])* $variant),+ }
        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];
            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => $label),+ }
            }
        }
    };
}

named!(MathOp {
    Add = "Add",
    Subtract = "Subtract",
    Multiply = "Multiply",
    Divide = "Divide",
    Modulo = "Modulo",
    Power = "Power",
    Minimum = "Minimum",
    Maximum = "Maximum",
    /// Uses only `a`, in degrees.
    Sine = "Sine",
    /// Uses only `a`, in degrees.
    Cosine = "Cosine",
    /// Uses only `a`.
    Absolute = "Absolute",
    /// Uses only `a`.
    Floor = "Round down",
});

impl MathOp {
    pub const fn uses_b(self) -> bool {
        !matches!(self, Self::Sine | Self::Cosine | Self::Absolute | Self::Floor)
    }
}

named!(CompareOp {
    Less = "Less than",
    LessOrEqual = "At most",
    Greater = "Greater than",
    GreaterOrEqual = "At least",
    Equal = "Equal to",
    NotEqual = "Not equal to",
});

named!(LogicOp {
    And = "And",
    Or = "Or",
    /// Uses only `a`.
    Not = "Not",
});

named!(VectorOp {
    Add = "Add",
    Subtract = "Subtract",
    Cross = "Cross product",
    /// Uses only `a`: the same direction with length 1.
    Normalize = "Normalize",
});

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LogicKind {
    // ---- events
    /// Once, when the scene starts to play or the entity appears.
    OnStart,
    /// 60 times per second.
    OnFixedUpdate,
    /// When the entity's body begins to touch another one.
    OnCollisionEnter,
    /// Keys are named like `a`, `space`, `enter`, `up`.
    OnKeyPressed {
        key: String,
    },
    // ---- flow
    Branch,
    /// Runs `body` for every whole number from `first` to `last`, then `done`.
    ForLoop,
    Sequence,
    // ---- values
    Number,
    Vector,
    Text,
    Math {
        operation: MathOp,
    },
    Compare {
        operation: CompareOp,
    },
    Logic {
        operation: LogicOp,
    },
    /// A new number every time.
    Random,
    MakeVector,
    SplitVector,
    VectorMath {
        operation: VectorOp,
    },
    /// Multiplies a vector by a number.
    ScaleVector,
    VectorLength,
    GetVariable {
        variable: String,
        value_type: LogicType,
    },
    // ---- the world
    Itself,
    /// The first entity with a name.
    FindEntity,
    GetPosition,
    GetVelocity,
    /// Where the entity looks.
    GetForward,
    IsGrounded,
    /// Seconds since the start.
    Time,
    /// `horizontal` (A and D, or left and right) or `vertical` (W and S, or up and down).
    InputAxis {
        axis: String,
    },
    IsKeyDown {
        key: String,
    },
    Raycast,
    // ---- actions
    SetVariable {
        variable: String,
        value_type: LogicType,
    },
    SetPosition,
    MoveBy,
    /// Angles around X, Y and Z in degrees.
    SetRotation,
    SetVelocity,
    ApplyImpulse,
    /// Moves a character. An upward speed makes it jump if it stands on something.
    Walk,
    /// Plays a sound file of the scene.
    PlaySound {
        sound: String,
    },
    PlaySynth {
        preset: SynthPreset,
    },
    Spawn {
        shape: Primitive,
        falls: bool,
    },
    Despawn,
    Log,
}

pub struct LogicInput {
    pub name: &'static str,
    pub default: LogicDefault,
}
pub struct LogicOutput {
    pub name: &'static str,
    pub ty: LogicType,
}

const fn input(name: &'static str, default: LogicDefault) -> LogicInput {
    LogicInput { name, default }
}
const fn output(name: &'static str, ty: LogicType) -> LogicOutput {
    LogicOutput { name, ty }
}

impl LogicKind {
    /// Every kind once, for menus.
    pub fn all() -> Vec<Self> {
        let text = str::to_owned;
        let variable = || text("score");
        let value_type = LogicType::Number;
        vec![
            Self::OnStart,
            Self::OnFixedUpdate,
            Self::OnCollisionEnter,
            Self::OnKeyPressed { key: text("space") },
            Self::Branch,
            Self::ForLoop,
            Self::Sequence,
            Self::Number,
            Self::Vector,
            Self::Text,
            Self::Math { operation: MathOp::Add },
            Self::Compare { operation: CompareOp::Less },
            Self::Logic { operation: LogicOp::And },
            Self::Random,
            Self::MakeVector,
            Self::SplitVector,
            Self::VectorMath { operation: VectorOp::Add },
            Self::ScaleVector,
            Self::VectorLength,
            Self::GetVariable { variable: variable(), value_type },
            Self::SetVariable { variable: variable(), value_type },
            Self::Itself,
            Self::FindEntity,
            Self::GetPosition,
            Self::GetVelocity,
            Self::GetForward,
            Self::IsGrounded,
            Self::Time,
            Self::InputAxis { axis: text("horizontal") },
            Self::IsKeyDown { key: text("w") },
            Self::Raycast,
            Self::SetPosition,
            Self::MoveBy,
            Self::SetRotation,
            Self::SetVelocity,
            Self::ApplyImpulse,
            Self::Walk,
            Self::PlaySound { sound: String::new() },
            Self::PlaySynth { preset: SynthPreset::Impact },
            Self::Spawn { shape: Primitive::Cube, falls: true },
            Self::Despawn,
            Self::Log,
        ]
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::OnStart => "On start",
            Self::OnFixedUpdate => "On fixed update",
            Self::OnCollisionEnter => "On collision enter",
            Self::OnKeyPressed { .. } => "On key pressed",
            Self::Branch => "Branch",
            Self::ForLoop => "For loop",
            Self::Sequence => "Sequence",
            Self::Number => "Number",
            Self::Vector => "Vector",
            Self::Text => "Text",
            Self::Math { .. } => "Math",
            Self::Compare { .. } => "Compare",
            Self::Logic { .. } => "Logic",
            Self::Random => "Random",
            Self::MakeVector => "Make vector",
            Self::SplitVector => "Split vector",
            Self::VectorMath { .. } => "Vector math",
            Self::ScaleVector => "Scale vector",
            Self::VectorLength => "Vector length",
            Self::GetVariable { .. } => "Get variable",
            Self::SetVariable { .. } => "Set variable",
            Self::Itself => "This entity",
            Self::FindEntity => "Find entity",
            Self::GetPosition => "Get position",
            Self::GetVelocity => "Get velocity",
            Self::GetForward => "Get forward",
            Self::IsGrounded => "Is grounded",
            Self::Time => "Time",
            Self::InputAxis { .. } => "Input axis",
            Self::IsKeyDown { .. } => "Is key down",
            Self::Raycast => "Raycast",
            Self::SetPosition => "Set position",
            Self::MoveBy => "Move by",
            Self::SetRotation => "Set rotation",
            Self::SetVelocity => "Set velocity",
            Self::ApplyImpulse => "Apply impulse",
            Self::Walk => "Walk",
            Self::PlaySound { .. } => "Play sound",
            Self::PlaySynth { .. } => "Play synth",
            Self::Spawn { .. } => "Spawn",
            Self::Despawn => "Despawn",
            Self::Log => "Log",
        }
    }

    pub const fn is_event(&self) -> bool {
        matches!(
            self,
            Self::OnStart
                | Self::OnFixedUpdate
                | Self::OnCollisionEnter
                | Self::OnKeyPressed { .. }
        )
    }

    pub fn inputs(&self) -> &'static [LogicInput] {
        use LogicDefault::{Bool, Itself, Nothing, Number, Text, Vector};
        const ZERO: LogicDefault = Vector([0.0; 3]);
        const FLOW: LogicInput = input("flow", Nothing);
        const ENTITY: LogicInput = input("entity", Itself);
        match self {
            Self::OnStart
            | Self::OnFixedUpdate
            | Self::OnCollisionEnter
            | Self::OnKeyPressed { .. }
            | Self::Itself
            | Self::Time
            | Self::InputAxis { .. }
            | Self::IsKeyDown { .. }
            | Self::GetVariable { .. } => &[],
            Self::Branch => const { &[FLOW, input("condition", Bool(true))] },
            Self::ForLoop => {
                const { &[FLOW, input("first", Number(1.0)), input("last", Number(3.0))] }
            }
            Self::Sequence => const { &[FLOW] },
            Self::Number => const { &[input("value", Number(0.0))] },
            Self::Vector => const { &[input("value", ZERO)] },
            Self::Text => const { &[input("value", Text(""))] },
            Self::Math { .. } | Self::Compare { .. } => {
                const { &[input("a", Number(0.0)), input("b", Number(0.0))] }
            }
            Self::Logic { .. } => const { &[input("a", Bool(false)), input("b", Bool(false))] },
            Self::Random => const { &[input("least", Number(0.0)), input("most", Number(1.0))] },
            Self::MakeVector => {
                const { &[input("x", Number(0.0)), input("y", Number(0.0)), input("z", Number(0.0))] }
            }
            Self::SplitVector | Self::VectorLength => const { &[input("vector", ZERO)] },
            Self::VectorMath { .. } => const { &[input("a", ZERO), input("b", ZERO)] },
            Self::ScaleVector => const { &[input("vector", ZERO), input("factor", Number(1.0))] },
            Self::SetVariable { value_type, .. } => match value_type {
                LogicType::Vector => const { &[FLOW, input("value", ZERO)] },
                LogicType::Bool => const { &[FLOW, input("value", Bool(false))] },
                LogicType::Text => const { &[FLOW, input("value", Text(""))] },
                _ => const { &[FLOW, input("value", Number(0.0))] },
            },
            Self::FindEntity => const { &[input("name", Text(""))] },
            Self::GetPosition | Self::GetVelocity | Self::GetForward | Self::IsGrounded => {
                const { &[ENTITY] }
            }
            Self::Raycast => {
                const {
                    &[
                        input("origin", ZERO),
                        input("direction", Vector([0.0, -1.0, 0.0])),
                        input("reach", Number(10.0)),
                    ]
                }
            }
            Self::SetPosition => const { &[FLOW, ENTITY, input("position", ZERO)] },
            Self::MoveBy => const { &[FLOW, ENTITY, input("offset", ZERO)] },
            Self::SetRotation => const { &[FLOW, ENTITY, input("degrees", ZERO)] },
            Self::SetVelocity | Self::Walk => const { &[FLOW, ENTITY, input("velocity", ZERO)] },
            Self::ApplyImpulse => {
                const { &[FLOW, ENTITY, input("impulse", Vector([0.0, 5.0, 0.0]))] }
            }
            Self::PlaySound { .. } => {
                const { &[FLOW, input("position", ZERO), input("volume", Number(1.0))] }
            }
            Self::PlaySynth { .. } => const { &[FLOW, input("position", ZERO)] },
            Self::Spawn { .. } => const { &[FLOW, input("position", Vector([0.0, 3.0, 0.0]))] },
            Self::Despawn => const { &[FLOW, ENTITY] },
            Self::Log => const { &[FLOW, input("message", Text("Hello"))] },
        }
    }

    pub fn outputs(&self) -> &'static [LogicOutput] {
        use LogicType::{Bool, Entity, Flow, Number, Text, Vector};
        const NEXT: LogicOutput = output("next", Flow);
        match self {
            Self::OnStart | Self::OnKeyPressed { .. } => const { &[NEXT] },
            Self::OnFixedUpdate => const { &[NEXT, output("seconds", Number)] },
            Self::OnCollisionEnter => {
                const {
                    &[
                        NEXT,
                        output("other", Entity),
                        output("point", Vector),
                        output("strength", Number),
                    ]
                }
            }
            Self::Branch => const { &[output("yes", Flow), output("no", Flow)] },
            Self::ForLoop => {
                const { &[output("body", Flow), output("done", Flow), output("index", Number)] }
            }
            Self::Sequence => {
                const { &[output("first", Flow), output("second", Flow), output("third", Flow)] }
            }
            Self::Number
            | Self::Math { .. }
            | Self::Random
            | Self::VectorLength
            | Self::Time
            | Self::InputAxis { .. } => const { &[output("value", Number)] },
            Self::Vector
            | Self::MakeVector
            | Self::VectorMath { .. }
            | Self::ScaleVector
            | Self::GetPosition
            | Self::GetVelocity
            | Self::GetForward => const { &[output("value", Vector)] },
            Self::Text => const { &[output("value", Text)] },
            Self::Compare { .. }
            | Self::Logic { .. }
            | Self::IsGrounded
            | Self::IsKeyDown { .. } => const { &[output("value", Bool)] },
            Self::SplitVector => {
                const { &[output("x", Number), output("y", Number), output("z", Number)] }
            }
            Self::GetVariable { value_type, .. } => match value_type {
                Vector => const { &[output("value", Vector)] },
                Bool => const { &[output("value", Bool)] },
                Text => const { &[output("value", Text)] },
                _ => const { &[output("value", Number)] },
            },
            Self::Itself | Self::FindEntity => const { &[output("entity", Entity)] },
            Self::Raycast => {
                const {
                    &[
                        output("hit", Bool),
                        output("entity", Entity),
                        output("point", Vector),
                        output("normal", Vector),
                        output("distance", Number),
                    ]
                }
            }
            Self::Spawn { .. } => const { &[NEXT, output("entity", Entity)] },
            Self::SetVariable { .. }
            | Self::SetPosition
            | Self::MoveBy
            | Self::SetRotation
            | Self::SetVelocity
            | Self::ApplyImpulse
            | Self::Walk
            | Self::PlaySound { .. }
            | Self::PlaySynth { .. }
            | Self::Despawn
            | Self::Log => const { &[NEXT] },
        }
    }

    /// Whether the operation ignores this input.
    pub fn ignores(&self, input: &str) -> bool {
        input == "b"
            && match self {
                Self::Math { operation } => !operation.uses_b(),
                Self::Logic { operation } => *operation == LogicOp::Not,
                Self::VectorMath { operation } => *operation == VectorOp::Normalize,
                _ => false,
            }
    }

    fn check(&self) -> Result<(), LogicError> {
        let is_name = |name: &str| {
            let mut chars = name.chars();
            name.len() <= 40
                && chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        match self {
            Self::GetVariable { variable, value_type }
            | Self::SetVariable { variable, value_type } => {
                if !is_name(variable) {
                    return Err(LogicError::Invalid(
                        "a variable's name needs letters, digits and _, and starts with a letter",
                    ));
                }
                if !LogicType::VALUES.contains(value_type) {
                    return Err(LogicError::Invalid(
                        "a variable is a number, a vector, a bool or a text",
                    ));
                }
            }
            Self::OnKeyPressed { key: text }
            | Self::IsKeyDown { key: text }
            | Self::InputAxis { axis: text }
            | Self::PlaySound { sound: text }
                if text.len() > 200 =>
            {
                return Err(LogicError::Invalid("this name is too long"));
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LogicNode {
    pub kind: LogicKind,
    /// Place on the editor's canvas.
    #[serde(default)]
    pub position: [f32; 2],
    /// Constants of unconnected inputs that differ from their defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, LogicValue>,
}

impl LogicNode {
    pub fn new(kind: LogicKind) -> Self {
        Self { kind, position: [0.0; 2], values: BTreeMap::new() }
    }
    /// The constant that an input uses while it is not connected, if it has one.
    pub fn value(&self, input: &LogicInput) -> Option<LogicValue> {
        self.values.get(input.name).cloned().or_else(|| input.default.value())
    }
}

#[derive(Clone, Debug, Error, PartialEq)]
pub enum LogicError {
    #[error("node {} does not exist", .0.0)]
    NoNode(NodeId),
    #[error("node {} already exists", .0.0)]
    NodeExists(NodeId),
    #[error("{node} has no input called {socket}; its inputs are: {has}")]
    NoInput { node: &'static str, socket: String, has: String },
    #[error("{node} has no output called {socket}; its outputs are: {has}")]
    NoOutput { node: &'static str, socket: String, has: String },
    #[error("{} output cannot feed {} input", .from.name(), .to.name())]
    Mismatch { from: LogicType, to: LogicType },
    #[error("this link would make the graph depend on itself; use a For loop to repeat something")]
    Cycle,
    #[error("{0}")]
    Invalid(&'static str),
}

/// One change to a logic graph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum LogicEdit {
    AddNode {
        /// Omit to have one assigned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<NodeId>,
        node: LogicNode,
    },
    /// Remove a node with its links.
    RemoveNode {
        id: NodeId,
    },
    /// Change the type or settings of a node. Links to sockets that no longer fit are removed.
    SetKind {
        id: NodeId,
        kind: LogicKind,
    },
    MoveNode {
        id: NodeId,
        position: [f32; 2],
    },
    /// Set the constant of an input.
    SetValue {
        input: SocketId,
        value: LogicValue,
    },
    /// Link an output to an input. An input takes one value and a flow output leads to one
    /// node, so this replaces the previous link.
    Connect {
        from: SocketId,
        to: SocketId,
    },
    Disconnect {
        from: SocketId,
        to: SocketId,
    },
    /// Replace the whole graph.
    Replace {
        graph: LogicGraph,
    },
}

/// The serialized form keeps nodes and links as plain lists.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "LogicGraph"))]
#[serde(deny_unknown_fields)]
struct GraphDocument {
    nodes: Vec<NodeRecord>,
    #[serde(default)]
    links: Vec<Link>,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "LogicNodeRecord"))]
struct NodeRecord {
    id: NodeId,
    #[serde(flatten)]
    node: LogicNode,
}

/// A valid graph: links join existing sockets of matching types and never form a cycle.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "GraphDocument", into = "GraphDocument")]
pub struct LogicGraph {
    nodes: BTreeMap<NodeId, LogicNode>,
    /// From outputs to inputs.
    links: BTreeSet<(SocketId, SocketId)>,
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for LogicGraph {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "LogicGraph".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        GraphDocument::json_schema(generator)
    }
}

const MAX_NODES: usize = 512;

impl From<LogicGraph> for GraphDocument {
    fn from(graph: LogicGraph) -> Self {
        Self {
            nodes: graph.nodes.into_iter().map(|(id, node)| NodeRecord { id, node }).collect(),
            links: graph.links.into_iter().map(|(from, to)| Link { from, to }).collect(),
        }
    }
}

impl TryFrom<GraphDocument> for LogicGraph {
    type Error = LogicError;
    fn try_from(document: GraphDocument) -> Result<Self, LogicError> {
        let mut graph = Self::default();
        for NodeRecord { id, node } in document.nodes {
            graph.add(Some(id), node)?;
        }
        for Link { from, to } in document.links {
            graph.connect(from, to)?;
        }
        Ok(graph)
    }
}

fn find_input(kind: &LogicKind, name: &str) -> Result<&'static LogicInput, LogicError> {
    let inputs = kind.inputs();
    inputs.iter().find(|i| i.name == name).ok_or_else(|| LogicError::NoInput {
        node: kind.name(),
        socket: name.to_owned(),
        has: inputs.iter().map(|i| i.name).collect::<Vec<_>>().join(", "),
    })
}

fn find_output(kind: &LogicKind, name: &str) -> Result<&'static LogicOutput, LogicError> {
    let outputs = kind.outputs();
    outputs.iter().find(|o| o.name == name).ok_or_else(|| LogicError::NoOutput {
        node: kind.name(),
        socket: name.to_owned(),
        has: outputs.iter().map(|o| o.name).collect::<Vec<_>>().join(", "),
    })
}

fn check_value(kind: &LogicKind, name: &str, value: &LogicValue) -> Result<(), LogicError> {
    let (from, to) = (value.logic_type(), find_input(kind, name)?.default.logic_type());
    if from != to {
        return Err(LogicError::Mismatch { from, to });
    }
    match value {
        LogicValue::Number(v) if !v.is_finite() => {
            Err(LogicError::Invalid("values must be finite"))
        }
        LogicValue::Vector(v) if !v.iter().all(|v| v.is_finite()) => {
            Err(LogicError::Invalid("values must be finite"))
        }
        LogicValue::Text(text) if text.len() > 10_000 => {
            Err(LogicError::Invalid("this text is too long"))
        }
        _ => Ok(()),
    }
}

impl LogicGraph {
    pub fn nodes(&self) -> impl Iterator<Item = (NodeId, &LogicNode)> {
        self.nodes.iter().map(|(&id, node)| (id, node))
    }
    pub fn node(&self, id: NodeId) -> Option<&LogicNode> {
        self.nodes.get(&id)
    }
    /// All links, as `(from, to)`.
    pub fn links(&self) -> impl Iterator<Item = (&SocketId, &SocketId)> {
        self.links.iter().map(|(from, to)| (from, to))
    }
    /// The output that feeds an input that carries a value.
    pub fn source(&self, node: NodeId, input: &str) -> Option<&SocketId> {
        self.links().find(|(_, to)| to.node == node && to.socket == input).map(|(from, _)| from)
    }
    /// The node that a flow output leads to.
    pub fn next(&self, node: NodeId, output: &str) -> Option<NodeId> {
        self.links()
            .find(|(from, _)| from.node == node && from.socket == output)
            .map(|(_, to)| to.node)
    }

    fn get(&self, id: NodeId) -> Result<&LogicNode, LogicError> {
        self.nodes.get(&id).ok_or(LogicError::NoNode(id))
    }
    fn get_mut(&mut self, id: NodeId) -> Result<&mut LogicNode, LogicError> {
        self.nodes.get_mut(&id).ok_or(LogicError::NoNode(id))
    }

    fn add(&mut self, id: Option<NodeId>, node: LogicNode) -> Result<NodeId, LogicError> {
        let next = || NodeId(self.nodes.keys().next_back().map_or(1, |id| id.0.saturating_add(1)));
        let id = id.unwrap_or_else(next);
        if self.nodes.contains_key(&id) {
            return Err(LogicError::NodeExists(id));
        }
        if self.nodes.len() >= MAX_NODES {
            return Err(LogicError::Invalid("a graph can have at most 512 nodes"));
        }
        if !node.position.iter().all(|x| x.is_finite()) {
            return Err(LogicError::Invalid("node positions must be finite"));
        }
        node.kind.check()?;
        for (name, value) in &node.values {
            check_value(&node.kind, name, value)?;
        }
        self.nodes.insert(id, node);
        Ok(id)
    }

    fn types(&self, from: &SocketId, to: &SocketId) -> Result<[LogicType; 2], LogicError> {
        let output = find_output(&self.get(from.node)?.kind, &from.socket)?;
        let input = find_input(&self.get(to.node)?.kind, &to.socket)?;
        Ok([output.ty, input.default.logic_type()])
    }

    /// Checks whether a link would be accepted.
    pub fn can_connect(&self, from: &SocketId, to: &SocketId) -> Result<(), LogicError> {
        let [output, input] = self.types(from, to)?;
        if !output.converts_to(input) {
            return Err(LogicError::Mismatch { from: output, to: input });
        }
        // The link closes a cycle if its target already leads to its source.
        let mut open = vec![to.node];
        let mut seen = BTreeSet::new();
        while let Some(id) = open.pop() {
            if id == from.node {
                return Err(LogicError::Cycle);
            }
            if seen.insert(id) {
                let first = (SocketId::new(id, ""), SocketId::new(NodeId(0), ""));
                let links = self.links.range(first..).take_while(|(from, _)| from.node == id);
                open.extend(links.map(|(_, to)| to.node));
            }
        }
        Ok(())
    }

    fn connect(&mut self, from: SocketId, to: SocketId) -> Result<(), LogicError> {
        self.can_connect(&from, &to)?;
        if self.types(&from, &to)?[0] == LogicType::Flow {
            self.links.retain(|(other, _)| *other != from);
        } else {
            self.links.retain(|(_, other)| *other != to);
        }
        self.links.insert((from, to));
        Ok(())
    }

    /// Applies one edit. Returns the ID of the node it added.
    pub fn apply(&mut self, edit: &LogicEdit) -> Result<Option<NodeId>, LogicError> {
        match edit {
            LogicEdit::AddNode { id, node } => return self.add(*id, node.clone()).map(Some),
            LogicEdit::RemoveNode { id } => {
                self.nodes.remove(id).ok_or(LogicError::NoNode(*id))?;
                self.links.retain(|(from, to)| from.node != *id && to.node != *id);
            }
            LogicEdit::SetKind { id, kind } => {
                kind.check()?;
                let node = self.get_mut(*id)?;
                node.kind = kind.clone();
                node.values.retain(|name, value| check_value(kind, name, value).is_ok());
                let links = std::mem::take(&mut self.links);
                self.links = links
                    .into_iter()
                    .filter(|(from, to)| {
                        self.types(from, to).is_ok_and(|[from, to]| from.converts_to(to))
                    })
                    .collect();
            }
            LogicEdit::MoveNode { id, position } => {
                if !position.iter().all(|x| x.is_finite()) {
                    return Err(LogicError::Invalid("node positions must be finite"));
                }
                self.get_mut(*id)?.position = *position;
            }
            LogicEdit::SetValue { input, value } => {
                let node = self.get_mut(input.node)?;
                check_value(&node.kind, &input.socket, value)?;
                node.values.insert(input.socket.clone(), value.clone());
            }
            LogicEdit::Connect { from, to } => self.connect(from.clone(), to.clone())?,
            LogicEdit::Disconnect { from, to } => {
                if !self.links.remove(&(from.clone(), to.clone())) {
                    return Err(LogicError::Invalid("there is no such link"));
                }
            }
            LogicEdit::Replace { graph } => *self = graph.clone(),
        }
        Ok(None)
    }
}
