//! Turns logic graphs into Rhai source that people can read.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub use aether_core::logic_graph::*;

use aether_core::asset::NodeId;
use aether_core::asset::material_graph::SocketId;

/// Paths that meet again are written out once for each, so a small graph could grow without end.
const MOST_LINES: usize = 5000;

/// Writes the script that does what the graph says.
pub fn compile(graph: &LogicGraph) -> Result<String, String> {
    let mut writer = Writer { graph, out: String::new(), lines: 0, known: Vec::new() };
    writer.variables()?;
    for (header, matches) in EVENTS {
        let events: Vec<NodeId> =
            graph.nodes().filter(|(_, n)| matches(&n.kind)).map(|(id, _)| id).collect();
        if events.is_empty() {
            continue;
        }
        writer.line(0, format!("fn {header} {{"))?;
        for id in events {
            writer.event(id)?;
        }
        writer.line(0, "}".to_owned())?;
    }
    Ok(writer.out)
}

type Matches = fn(&LogicKind) -> bool;
const EVENTS: [(&str, Matches); 4] = [
    ("on_start()", |k| *k == LogicKind::OnStart),
    ("on_fixed_update(dt)", |k| *k == LogicKind::OnFixedUpdate),
    ("on_collision_enter(hit)", |k| *k == LogicKind::OnCollisionEnter),
    ("on_key_pressed(key)", |k| matches!(k, LogicKind::OnKeyPressed { .. })),
];

struct Writer<'a> {
    graph: &'a LogicGraph,
    out: String,
    lines: usize,
    /// Nodes whose outputs exist at this point, by block.
    known: Vec<BTreeSet<NodeId>>,
}

fn text(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn number(value: f32) -> String {
    let mut out = format!("{value}");
    if !out.contains('.') {
        out.push_str(".0");
    }
    if value < 0.0 { format!("({out})") } else { out }
}

fn constant(value: &LogicValue) -> String {
    match value {
        LogicValue::Bool(v) => v.to_string(),
        LogicValue::Number(v) => number(*v),
        LogicValue::Vector(v) => {
            let [x, y, z] = v.map(|v| number(v).trim_matches(['(', ')']).to_owned());
            format!("vec3({x}, {y}, {z})")
        }
        LogicValue::Text(v) => text(v),
    }
}

/// Whether the outputs of the node come from running it instead of from asking.
fn runs(kind: &LogicKind) -> bool {
    kind.is_event() || kind.inputs().iter().any(|i| i.default == LogicDefault::Nothing)
}

impl Writer<'_> {
    fn line(&mut self, depth: usize, line: String) -> Result<(), String> {
        self.lines += 1;
        if self.lines > MOST_LINES {
            return Err("the graph gets too long; many paths lead to the same nodes".to_owned());
        }
        for _ in 0..depth {
            self.out.push_str("    ");
        }
        self.out.push_str(&line);
        self.out.push('\n');
        Ok(())
    }

    /// Every variable starts empty.
    fn variables(&mut self) -> Result<(), String> {
        let mut variables: BTreeMap<&str, LogicType> = BTreeMap::new();
        for (_, node) in self.graph.nodes() {
            if let LogicKind::GetVariable { variable, value_type }
            | LogicKind::SetVariable { variable, value_type } = &node.kind
            {
                let known = *variables.entry(variable).or_insert(*value_type);
                if known != *value_type {
                    return Err(format!(
                        "the variable {variable} cannot be both {} and {}",
                        known.name(),
                        value_type.name()
                    ));
                }
            }
        }
        for (name, ty) in &variables {
            let value = match ty {
                LogicType::Vector => "vec3(0, 0, 0)",
                LogicType::Bool => "false",
                LogicType::Text => "\"\"",
                _ => "0.0",
            };
            self.line(0, format!("let {name} = {value};"))?;
        }
        if !variables.is_empty() {
            self.line(0, String::new())?;
        }
        Ok(())
    }

    fn event(&mut self, id: NodeId) -> Result<(), String> {
        let Some(node) = self.graph.node(id) else { return Ok(()) };
        self.known.push([id].into());
        if let LogicKind::OnKeyPressed { key } = &node.kind {
            self.line(1, format!("if key == {} {{", text(&key.to_ascii_lowercase())))?;
            self.follow(id, "next", 2)?;
            self.line(1, "}".to_owned())?;
        } else {
            self.follow(id, "next", 1)?;
        }
        self.known.pop();
        Ok(())
    }

    /// Writes everything that a flow output leads to, as a block of its own.
    fn block(&mut self, id: NodeId, output: &str, depth: usize) -> Result<(), String> {
        self.known.push(BTreeSet::new());
        let result = self.follow(id, output, depth);
        self.known.pop();
        result
    }

    fn follow(&mut self, id: NodeId, output: &str, depth: usize) -> Result<(), String> {
        let mut next = self.graph.next(id, output);
        while let Some(id) = next {
            self.action(id, depth)?;
            // These have written what follows them.
            let kind = self.graph.node(id).map(|n| &n.kind);
            next = match kind {
                Some(LogicKind::Branch | LogicKind::Sequence) => None,
                Some(LogicKind::ForLoop) => self.graph.next(id, "done"),
                _ => self.graph.next(id, "next"),
            };
        }
        Ok(())
    }

    fn action(&mut self, id: NodeId, depth: usize) -> Result<(), String> {
        let Some(node) = self.graph.node(id) else { return Ok(()) };
        // Values that this action uses more than once get a name; others are written in place.
        let mut uses = BTreeMap::new();
        let mut order = Vec::new();
        for input in node.kind.inputs() {
            self.count(id, input.name, &mut uses, &mut order);
        }
        let mut named = BTreeSet::new();
        for source in order {
            let kind = self.graph.node(source).map(|n| &n.kind);
            let has_parts = matches!(kind, Some(LogicKind::Raycast));
            if uses[&source] > 1 || has_parts {
                let value = self.ask(source, &named)?;
                self.line(depth, format!("let n{} = {value};", source.0))?;
                named.insert(source);
            }
        }
        let input = |name: &str| self.input(id, name, &named);
        let line = match &node.kind {
            LogicKind::Branch => {
                let condition = input("condition")?;
                self.line(depth, format!("if {condition} {{"))?;
                self.block(id, "yes", depth + 1)?;
                if self.graph.next(id, "no").is_some() {
                    self.line(depth, "} else {".to_owned())?;
                    self.block(id, "no", depth + 1)?;
                }
                return self.line(depth, "}".to_owned());
            }
            LogicKind::ForLoop => {
                let (first, last) = (input("first")?, input("last")?);
                let i = id.0;
                self.line(depth, format!("for i{i} in ({first}).to_int()..=({last}).to_int() {{"))?;
                self.known.push([id].into());
                self.follow(id, "body", depth + 1)?;
                self.known.pop();
                return self.line(depth, "}".to_owned());
            }
            LogicKind::Sequence => {
                for output in ["first", "second", "third"] {
                    self.follow(id, output, depth)?;
                }
                return Ok(());
            }
            LogicKind::SetVariable { variable, .. } => {
                format!("this.{variable} = {}", input("value")?)
            }
            LogicKind::SetPosition => {
                format!("{}.set_position({})", input("entity")?, input("position")?)
            }
            LogicKind::MoveBy => format!("{}.move_by({})", input("entity")?, input("offset")?),
            LogicKind::SetRotation => {
                format!("{}.set_rotation({})", input("entity")?, input("degrees")?)
            }
            LogicKind::SetVelocity => {
                format!("{}.set_velocity({})", input("entity")?, input("velocity")?)
            }
            LogicKind::Walk => format!("{}.walk({})", input("entity")?, input("velocity")?),
            LogicKind::ApplyImpulse => {
                format!("physics.apply_impulse({}, {})", input("entity")?, input("impulse")?)
            }
            LogicKind::PlaySound { sound } => format!(
                "audio.play_3d({}, {}, {})",
                text(sound),
                input("position")?,
                input("volume")?
            ),
            LogicKind::PlaySynth { preset } => {
                let name = preset.name().to_lowercase();
                format!("audio.play_synth({}, {})", text(&name), input("position")?)
            }
            LogicKind::Spawn { shape, falls } => {
                let (shape, position) = (text(&shape.name().to_lowercase()), input("position")?);
                let mut line = format!("let n{} = scene.spawn(", id.0);
                let _ = if *falls {
                    write!(line, "{shape}, {position})")
                } else {
                    write!(line, "#{{ mesh: {shape}, position: {position} }})")
                };
                if let Some(block) = self.known.last_mut() {
                    block.insert(id);
                }
                line
            }
            LogicKind::Despawn => format!("scene.despawn({})", input("entity")?),
            LogicKind::Log => format!("log.info({})", input("message")?),
            other => return Err(format!("{} cannot follow another node", other.name())),
        };
        self.line(depth, format!("{line};"))
    }

    /// Counts how often each value node is needed, those that others need first.
    fn count(
        &self,
        id: NodeId,
        input: &str,
        uses: &mut BTreeMap<NodeId, u32>,
        order: &mut Vec<NodeId>,
    ) {
        let Some(from) = self.graph.source(id, input) else { return };
        let Some(node) = self.graph.node(from.node) else { return };
        if runs(&node.kind) {
            return;
        }
        let count = uses.entry(from.node).or_insert(0);
        *count += 1;
        if *count > 1 {
            return;
        }
        for input in node.kind.inputs() {
            if !node.kind.ignores(input.name) {
                self.count(from.node, input.name, uses, order);
            }
        }
        order.push(from.node);
    }

    fn input(&self, id: NodeId, name: &str, named: &BTreeSet<NodeId>) -> Result<String, String> {
        let Some(node) = self.graph.node(id) else { return Ok(String::new()) };
        let Some(spec) = node.kind.inputs().iter().find(|i| i.name == name) else {
            return Err(format!("{} has no input {name}", node.kind.name()));
        };
        let Some(from) = self.graph.source(id, name) else {
            return Ok(match node.value(spec) {
                Some(value) => constant(&value),
                None => "entity".to_owned(),
            });
        };
        let value = self.output(from, named)?;
        let ty = self
            .graph
            .node(from.node)
            .and_then(|n| n.kind.outputs().iter().find(|o| o.name == from.socket).map(|o| o.ty));
        if spec.default.logic_type() == LogicType::Text && ty != Some(LogicType::Text) {
            return Ok(format!("({value}).to_string()"));
        }
        Ok(value)
    }

    fn output(&self, from: &SocketId, named: &BTreeSet<NodeId>) -> Result<String, String> {
        let id = from.node;
        let Some(node) = self.graph.node(id) else { return Err("a node is missing".to_owned()) };
        if runs(&node.kind) {
            if !self.known.iter().any(|block| block.contains(&id)) {
                return Err(format!(
                    "{} (node {}) is used where it has not run",
                    node.kind.name(),
                    id.0
                ));
            }
            return Ok(match (&node.kind, from.socket.as_str()) {
                (LogicKind::OnFixedUpdate, _) => "dt".to_owned(),
                (LogicKind::OnCollisionEnter, "other") => "hit.other".to_owned(),
                (LogicKind::OnCollisionEnter, "point") => "hit.point".to_owned(),
                (LogicKind::OnCollisionEnter, _) => "hit.impulse".to_owned(),
                (LogicKind::ForLoop, _) => format!("i{}.to_float()", id.0),
                _ => format!("n{}", id.0),
            });
        }
        let value = if named.contains(&id) { format!("n{}", id.0) } else { self.ask(id, named)? };
        Ok(match node.kind {
            LogicKind::Raycast | LogicKind::SplitVector => format!("{value}.{}", from.socket),
            _ => value,
        })
    }

    /// The value of a node, written out.
    fn ask(&self, id: NodeId, named: &BTreeSet<NodeId>) -> Result<String, String> {
        let Some(node) = self.graph.node(id) else { return Err("a node is missing".to_owned()) };
        let input = |name: &str| self.input(id, name, named);
        Ok(match &node.kind {
            LogicKind::Number | LogicKind::Vector | LogicKind::Text => input("value")?,
            LogicKind::Math { operation } => {
                let a = input("a")?;
                let b = if operation.uses_b() { input("b")? } else { String::new() };
                match operation {
                    MathOp::Add => format!("({a} + {b})"),
                    MathOp::Subtract => format!("({a} - {b})"),
                    MathOp::Multiply => format!("({a} * {b})"),
                    MathOp::Divide => format!("({a} / {b})"),
                    MathOp::Modulo => format!("({a} % {b})"),
                    MathOp::Power => format!("({a} ** {b})"),
                    MathOp::Minimum => format!("min({a}, {b})"),
                    MathOp::Maximum => format!("max({a}, {b})"),
                    MathOp::Sine => format!("sin(to_radians({a}))"),
                    MathOp::Cosine => format!("cos(to_radians({a}))"),
                    MathOp::Absolute => format!("abs({a})"),
                    MathOp::Floor => format!("floor({a})"),
                }
            }
            LogicKind::Compare { operation } => {
                let sign = match operation {
                    CompareOp::Less => "<",
                    CompareOp::LessOrEqual => "<=",
                    CompareOp::Greater => ">",
                    CompareOp::GreaterOrEqual => ">=",
                    CompareOp::Equal => "==",
                    CompareOp::NotEqual => "!=",
                };
                format!("({} {sign} {})", input("a")?, input("b")?)
            }
            LogicKind::Logic { operation } => match operation {
                LogicOp::And => format!("({} && {})", input("a")?, input("b")?),
                LogicOp::Or => format!("({} || {})", input("a")?, input("b")?),
                LogicOp::Not => format!("!{}", input("a")?),
            },
            LogicKind::Random => format!("random({}, {})", input("least")?, input("most")?),
            LogicKind::MakeVector => {
                format!("vec3({}, {}, {})", input("x")?, input("y")?, input("z")?)
            }
            LogicKind::SplitVector => input("vector")?,
            LogicKind::VectorMath { operation } => match operation {
                VectorOp::Add => format!("({} + {})", input("a")?, input("b")?),
                VectorOp::Subtract => format!("({} - {})", input("a")?, input("b")?),
                VectorOp::Cross => format!("cross({}, {})", input("a")?, input("b")?),
                VectorOp::Normalize => format!("normalize({})", input("a")?),
            },
            LogicKind::ScaleVector => format!("({} * {})", input("vector")?, input("factor")?),
            LogicKind::VectorLength => format!("length({})", input("vector")?),
            LogicKind::GetVariable { variable, .. } => format!("this.{variable}"),
            LogicKind::Itself => "entity".to_owned(),
            LogicKind::FindEntity => format!("scene.find({})", input("name")?),
            LogicKind::GetPosition => format!("{}.get_position()", input("entity")?),
            LogicKind::GetVelocity => format!("{}.get_velocity()", input("entity")?),
            LogicKind::GetForward => format!("{}.forward()", input("entity")?),
            LogicKind::IsGrounded => format!("{}.is_grounded()", input("entity")?),
            LogicKind::Time => "scene.time".to_owned(),
            LogicKind::InputAxis { axis } => format!("input.axis({})", text(axis)),
            LogicKind::IsKeyDown { key } => format!("input.is_key_down({})", text(key)),
            LogicKind::Raycast => format!(
                "physics.raycast({}, {}, {})",
                input("origin")?,
                input("direction")?,
                input("reach")?
            ),
            other => return Err(format!("{} has no value", other.name())),
        })
    }
}
