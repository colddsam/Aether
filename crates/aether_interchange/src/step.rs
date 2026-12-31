//! STEP files (ISO 10303-21) with boundary representations, as in the application protocols 203,
//! 214 and 242. Written are solids with flat faces.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use aether_asset::rig::BonePose;
use glam::{DAffine3, DVec3};

use crate::cad::{self, Budget, Curve, Face, Knots, Surface, chain, placement, with_weights};
use crate::model::Node;
use crate::{Error, Model};

const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 100_000;

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Number(f64),
    Text(String),
    /// Written between dots.
    Word(String),
    Link(u64),
    List(Vec<Value>),
    /// A value with the name of its type.
    Typed(String, Vec<Value>),
    /// `$` and `*`.
    Nothing,
}

impl Value {
    fn number(&self) -> Option<f64> {
        match self {
            Self::Number(v) if v.is_finite() => Some(*v),
            Self::Typed(_, v) => v.first()?.number(),
            _ => None,
        }
    }
    fn link(&self) -> Option<u64> {
        if let Self::Link(id) = self { Some(*id) } else { None }
    }
    fn list(&self) -> &[Self] {
        if let Self::List(list) = self { list } else { &[] }
    }
    fn text(&self) -> &str {
        if let Self::Text(text) | Self::Word(text) = self { text } else { "" }
    }
    fn links(&self) -> Vec<u64> {
        self.list().iter().filter_map(Self::link).collect()
    }
}

/// An entity has one name with values, or several.
type Entity = Vec<(String, Vec<Value>)>;

struct Parser<'a> {
    data: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn skip(&mut self) {
        while let Some(c) = self.data.get(self.at) {
            if c.is_ascii_whitespace() {
                self.at += 1;
            } else if self.data[self.at..].starts_with(b"/*") {
                let end = self.data[self.at + 2..].windows(2).position(|w| w == b"*/");
                self.at = end.map_or(self.data.len(), |e| self.at + e + 4);
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> u8 {
        self.skip();
        self.data.get(self.at).copied().unwrap_or(0)
    }

    fn take(&mut self, c: u8) -> Result<(), Error> {
        if self.peek() == c {
            self.at += 1;
            return Ok(());
        }
        Err(Error::damaged(format!("{:?} is missing at byte {}", char::from(c), self.at)))
    }

    fn word(&mut self) -> String {
        self.skip();
        let start = self.at;
        while self
            .data
            .get(self.at)
            .is_some_and(|c| c.is_ascii_alphanumeric() || b"_-!".contains(c))
        {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.data[start..self.at]).to_ascii_uppercase()
    }

    fn values(&mut self, depth: usize) -> Result<Vec<Value>, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Limit("the lists of the file are nested too deeply"));
        }
        self.take(b'(')?;
        let mut out = Vec::new();
        loop {
            match self.peek() {
                b')' => {
                    self.at += 1;
                    return Ok(out);
                }
                b',' => self.at += 1,
                0 => return Err(Error::damaged("the file ends too early")),
                _ => out.push(self.value(depth)?),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        let c = self.peek();
        Ok(match c {
            b'(' => Value::List(self.values(depth + 1)?),
            b'$' | b'*' => {
                self.at += 1;
                Value::Nothing
            }
            b'#' => {
                self.at += 1;
                Value::Link(self.word().parse().map_err(Error::damaged)?)
            }
            b'\'' | b'"' => Value::Text(self.quoted(c)?),
            b'.' if !self.data.get(self.at + 1).is_some_and(u8::is_ascii_digit) => {
                self.at += 1;
                let word = self.word();
                self.take(b'.')?;
                Value::Word(word)
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                let start = self.at;
                let is_part = |c: &u8| c.is_ascii_digit() || b"+-.eE".contains(c);
                while self.data.get(self.at).is_some_and(is_part) {
                    self.at += 1;
                }
                let text = std::str::from_utf8(&self.data[start..self.at]).unwrap_or("");
                Value::Number(
                    text.parse().map_err(|_| Error::damaged(format!("{text:?} is no number")))?,
                )
            }
            _ => {
                let name = self.word();
                if name.is_empty() {
                    let at = self.at;
                    return Err(Error::damaged(format!("byte {at} makes no sense")));
                }
                Value::Typed(name, self.values(depth + 1)?)
            }
        })
    }

    fn quoted(&mut self, quote: u8) -> Result<String, Error> {
        self.at += 1;
        let mut raw = Vec::new();
        loop {
            match self.data.get(self.at..) {
                Some([a, b, ..]) if *a == quote && *b == quote => {
                    raw.push(quote);
                    self.at += 2;
                }
                Some([a, ..]) => {
                    self.at += 1;
                    if *a == quote {
                        return Ok(unescape(&String::from_utf8_lossy(&raw)));
                    }
                    raw.push(*a);
                }
                _ => return Err(Error::damaged("a text has no end")),
            }
        }
    }
}

/// Letters outside of ASCII are written as `\X2\00E4\X0\` or `\X\E4`.
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let wide = [("\\X2\\", 4), ("\\X4\\", 8)].into_iter().find(|(s, _)| rest.starts_with(s));
        if let Some((start, width)) = wide {
            let inner = &rest[start.len()..];
            let end = inner.find("\\X0\\").unwrap_or(inner.len());
            let digits: Vec<char> = inner[..end].chars().collect();
            let codes: Vec<u32> = digits
                .chunks(width)
                .filter_map(|d| u32::from_str_radix(&d.iter().collect::<String>(), 16).ok())
                .collect();
            if width == 4 {
                let units: Vec<u16> = codes.iter().map(|c| *c as u16).collect();
                out.push_str(&String::from_utf16_lossy(&units));
            } else {
                out.extend(codes.into_iter().filter_map(char::from_u32));
            }
            rest = inner.get(end + 4..).unwrap_or("");
        } else if let Some(code) = rest.strip_prefix("\\X\\").and_then(|r| r.get(..2)) {
            out.extend(u8::from_str_radix(code, 16).ok().map(char::from));
            rest = &rest[5..];
        } else {
            out.push('\\');
            rest = rest[1..].strip_prefix('\\').unwrap_or(&rest[1..]);
        }
    }
    out + rest
}

struct File {
    entities: BTreeMap<u64, Entity>,
    /// Points along each edge, so that both of its faces have the same.
    edges: RefCell<HashMap<u64, Arc<Vec<DVec3>>>>,
    surfaces: RefCell<HashMap<u64, Arc<Surface>>>,
    budget: Budget,
    /// Radians of one unit of angles.
    angle: f64,
}

fn parse(data: &[u8]) -> Result<File, Error> {
    if !data.trim_ascii_start().starts_with(b"ISO-10303-21") {
        return Err(Error::damaged("it is not a STEP file"));
    }
    let start = data.windows(5).position(|w| w.eq_ignore_ascii_case(b"DATA;"));
    let start = start.ok_or_else(|| Error::damaged("it has no data"))?;
    let mut parser = Parser { data, at: start + 5 };
    let mut entities = BTreeMap::new();
    loop {
        if parser.peek() != b'#' {
            // Files can have several parts with data.
            let word = parser.word();
            let more = data[parser.at..].windows(5).position(|w| w.eq_ignore_ascii_case(b"DATA;"));
            match more {
                Some(more) if word == "ENDSEC" => parser.at += more + 5,
                _ if word == "ENDSEC" => break,
                _ => return Err(Error::damaged(format!("byte {} makes no sense", parser.at))),
            }
            continue;
        }
        parser.at += 1;
        let id: u64 = parser.word().parse().map_err(Error::damaged)?;
        parser.take(b'=')?;
        let mut entity = Vec::new();
        if parser.peek() == b'(' {
            parser.at += 1;
            while parser.peek() != b')' {
                let name = parser.word();
                if name.is_empty() {
                    return Err(Error::damaged(format!("byte {} makes no sense", parser.at)));
                }
                entity.push((name, parser.values(0)?));
            }
            parser.at += 1;
        } else {
            entity.push((parser.word(), parser.values(0)?));
        }
        parser.take(b';')?;
        entities.insert(id, entity);
    }
    Ok(File {
        entities,
        edges: RefCell::default(),
        surfaces: RefCell::default(),
        budget: Budget::default(),
        angle: 1.0,
    })
}

const BROKEN: &str = "an entity lacks something";

fn broken() -> Error {
    Error::damaged(BROKEN)
}

impl File {
    /// The values of an entity under one of its names.
    fn get(&self, id: u64, name: &str) -> Option<&[Value]> {
        self.entities.get(&id)?.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_slice())
    }

    fn is(&self, id: u64, name: &str) -> bool {
        self.get(id, name).is_some()
    }

    /// The first name and its values.
    fn one(&self, id: u64) -> Result<(&str, &[Value]), Error> {
        let entity = self.entities.get(&id).and_then(|e| e.first());
        let (name, values) = entity.ok_or_else(|| Error::damaged(format!("#{id} is missing")))?;
        Ok((name, values))
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = (u64, &'a [Value])> {
        self.entities.keys().filter_map(move |&id| Some((id, self.get(id, name)?)))
    }

    fn vector(&self, id: u64) -> Result<DVec3, Error> {
        let (_, v) = self.one(id)?;
        let numbers: Vec<f64> = v.iter().flat_map(Value::list).filter_map(Value::number).collect();
        match *numbers {
            [x, y, z] => Ok(DVec3::new(x, y, z)),
            [x, y] => Ok(DVec3::new(x, y, 0.0)),
            _ => Err(broken()),
        }
    }

    fn at(&self, values: &[Value], i: usize) -> Result<u64, Error> {
        values.get(i).and_then(Value::link).ok_or_else(broken)
    }

    fn number(&self, values: &[Value], i: usize) -> Result<f64, Error> {
        values.get(i).and_then(Value::number).ok_or_else(broken)
    }

    /// An axis placement. X, Y and Z have length 1.
    fn place(&self, id: u64) -> Result<DAffine3, Error> {
        let (_, v) = self.one(id)?;
        let origin = self.vector(self.at(v, 1)?)?;
        let way = |i: usize| v.get(i).and_then(Value::link).and_then(|id| self.vector(id).ok());
        Ok(placement(origin, way(2), way(3)))
    }

    fn curve(&self, id: u64, depth: usize) -> Result<Curve, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::damaged("curves refer to each other"));
        }
        self.budget.spend()?;
        if let Some(knots) = self.get(id, "B_SPLINE_CURVE_WITH_KNOTS") {
            // Alone it has all values, and else only its own.
            let (base, own) = match self.get(id, "B_SPLINE_CURVE") {
                Some(base) => (base, knots),
                None => (knots.get(1..).ok_or_else(broken)?, knots.get(6..).ok_or_else(broken)?),
            };
            let degree = self.number(base, 0)? as usize;
            let points = base.get(1).ok_or_else(broken)?.links();
            let points = points.into_iter().map(|p| self.vector(p)).collect::<Result<_, _>>()?;
            let weights = self.get(id, "RATIONAL_B_SPLINE_CURVE");
            let weights = weights
                .and_then(|w| w.first())
                .map(|w| w.list().iter().filter_map(Value::number).collect());
            return Curve::spline(degree, knots_of(own, 0, 1)?, points, weights);
        }
        let (name, v) = self.one(id)?;
        Ok(match name {
            "LINE" => {
                let origin = self.vector(self.at(v, 1)?)?;
                let (_, way) = self.one(self.at(v, 2)?)?;
                let direction = self.vector(self.at(way, 1)?)?.normalize_or(DVec3::X);
                Curve::Line { origin, direction: direction * self.number(way, 2)? }
            }
            "CIRCLE" | "ELLIPSE" => {
                let place = self.place(self.at(v, 1)?)?;
                let a = self.number(v, 2)?;
                let b = if name == "CIRCLE" { a } else { self.number(v, 3)? };
                if a <= 0.0 || b <= 0.0 {
                    return Err(broken());
                }
                Curve::Ellipse { place: place * DAffine3::from_scale(DVec3::new(a, b, 1.0)) }
            }
            "POLYLINE" => {
                let points = v.get(1).ok_or_else(broken)?.links();
                let points: Vec<DVec3> =
                    points.into_iter().map(|p| self.vector(p)).collect::<Result<_, _>>()?;
                if points.len() < 2 {
                    return Err(broken());
                }
                Curve::Lines(points)
            }
            // The curve in space is right, and those on the surfaces say the same.
            "SURFACE_CURVE" | "SEAM_CURVE" | "INTERSECTION_CURVE" => {
                self.curve(self.at(v, 1)?, depth + 1)?
            }
            "TRIMMED_CURVE" => {
                let curve = Arc::new(self.curve(self.at(v, 1)?, depth + 1)?);
                let is_line = matches!(*curve, Curve::Line { .. });
                let end = |i: usize| {
                    let all = v.get(i)?.list();
                    let number = all.iter().find_map(Value::number);
                    let unit =
                        if matches!(*curve, Curve::Ellipse { .. }) { self.angle } else { 1.0 };
                    if let Some(number) = number {
                        return Some(number * unit);
                    }
                    let point = self.vector(all.iter().find_map(Value::link)?).ok()?;
                    is_line.then(|| curve_parameter(&curve, point))
                };
                let (mut from, mut to) =
                    end(2).zip(end(3)).ok_or_else(|| Error::unsupported("a cut curve"))?;
                if v.get(4).is_some_and(|s| s.text() == "F") {
                    std::mem::swap(&mut from, &mut to);
                }
                if matches!(*curve, Curve::Ellipse { .. }) && to <= from {
                    to += std::f64::consts::TAU;
                }
                Curve::Part { curve, from, to }
            }
            "COMPOSITE_CURVE" => {
                let mut all = Vec::new();
                for id in v.get(1).ok_or_else(broken)?.links() {
                    let (_, segment) = self.one(id)?;
                    let curve = self.curve(self.at(segment, 2)?, depth + 1)?;
                    let [from, to] = curve.range();
                    let is_forward = segment.get(1).is_none_or(|s| s.text() != "F");
                    let (from, to) = if is_forward { (from, to) } else { (to, from) };
                    all.push(Curve::Part { curve: Arc::new(curve), from, to });
                }
                chain(all)?
            }
            other => return Err(Error::unsupported(format!("curves of the kind {other}"))),
        })
    }

    fn surface(&self, id: u64, depth: usize) -> Result<Arc<Surface>, Error> {
        if let Some(known) = self.surfaces.borrow().get(&id) {
            return Ok(known.clone());
        }
        let new = Arc::new(self.read_surface(id, depth)?);
        self.surfaces.borrow_mut().insert(id, new.clone());
        Ok(new)
    }

    fn read_surface(&self, id: u64, depth: usize) -> Result<Surface, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::damaged("surfaces refer to each other"));
        }
        if let Some(knots) = self.get(id, "B_SPLINE_SURFACE_WITH_KNOTS") {
            let (base, own) = match self.get(id, "B_SPLINE_SURFACE") {
                Some(base) => (base, knots),
                None => (knots.get(1..).ok_or_else(broken)?, knots.get(8..).ok_or_else(broken)?),
            };
            let degrees = [self.number(base, 0)? as usize, self.number(base, 1)? as usize];
            let rows = base.get(2).ok_or_else(broken)?.list();
            let width = rows.first().map_or(0, |r| r.list().len());
            if width == 0 || rows.iter().any(|r| r.links().len() != width) {
                return Err(broken());
            }
            let points = rows.iter().flat_map(Value::links).map(|p| self.vector(p));
            let points = points.collect::<Result<Vec<_>, _>>()?;
            let weights = self.get(id, "RATIONAL_B_SPLINE_SURFACE").and_then(|w| w.first());
            let weights = weights.map(|w| {
                w.list().iter().flat_map(Value::list).filter_map(Value::number).collect::<Vec<_>>()
            });
            return Ok(Surface::Spline {
                u: Knots::new(degrees[0], knots_of(own, 0, 2)?, rows.len())?,
                v: Knots::new(degrees[1], knots_of(own, 1, 3)?, width)?,
                points: with_weights(points, weights)?,
            });
        }
        let (name, v) = self.one(id)?;
        let place = || self.place(self.at(v, 1)?);
        let size = |i: usize| {
            let size = self.number(v, i)?;
            if size > 0.0 { Ok(size) } else { Err(broken()) }
        };
        Ok(match name {
            "PLANE" => Surface::Plane { place: place()? },
            "CYLINDRICAL_SURFACE" => Surface::Cylinder { place: place()?, radius: size(2)? },
            "CONICAL_SURFACE" => {
                let slope = (self.number(v, 3)? * self.angle).tan();
                Surface::Cone { place: place()?, radius: self.number(v, 2)?.max(0.0), slope }
            }
            "SPHERICAL_SURFACE" => Surface::Sphere { place: place()?, radius: size(2)? },
            "TOROIDAL_SURFACE" | "DEGENERATE_TOROIDAL_SURFACE" => {
                Surface::Torus { place: place()?, major: size(2)?, minor: size(3)? }
            }
            "SURFACE_OF_LINEAR_EXTRUSION" => {
                let (_, way) = self.one(self.at(v, 2)?)?;
                let along = self.vector(self.at(way, 1)?)?.normalize_or(DVec3::Z);
                let curve = self.curve(self.at(v, 1)?, depth + 1)?;
                Surface::Extrusion { curve, along: along * self.number(way, 2)? }
            }
            "SURFACE_OF_REVOLUTION" => {
                let curve = self.curve(self.at(v, 1)?, depth + 1)?;
                let place = self.place(self.at(v, 2)?)?;
                Surface::Revolution { curve, place, angles: [0.0, std::f64::consts::TAU] }
            }
            // Its edges say where it ends.
            "RECTANGULAR_TRIMMED_SURFACE" | "CURVE_BOUNDED_SURFACE" => {
                self.surface(self.at(v, 1)?, depth + 1)?.as_ref().clone()
            }
            other => return Err(Error::unsupported(format!("surfaces of the kind {other}"))),
        })
    }

    fn vertex(&self, id: u64) -> Result<DVec3, Error> {
        let (_, v) = self.one(id)?;
        self.vector(self.at(v, 1)?)
    }

    fn edge(&self, id: u64) -> Result<Arc<Vec<DVec3>>, Error> {
        if let Some(known) = self.edges.borrow().get(&id) {
            return Ok(known.clone());
        }
        let v = self.get(id, "EDGE_CURVE").ok_or_else(broken)?;
        let (start, end) = (self.vertex(self.at(v, 1)?)?, self.vertex(self.at(v, 2)?)?);
        let is_forward = v.get(4).is_none_or(|s| s.text() != "F");
        let curve = self.curve(self.at(v, 3)?, 0)?;
        let points = if is_forward {
            curve.between(start, end)
        } else {
            let mut points = curve.between(end, start);
            points.reverse();
            points
        };
        let points = Arc::new(points);
        self.edges.borrow_mut().insert(id, points.clone());
        Ok(points)
    }

    fn face(&self, id: u64, color: Option<[f32; 3]>, depth: usize) -> Result<Face, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::damaged("a face refers to itself"));
        }
        let (name, v) = self.one(id)?;
        if name == "ORIENTED_FACE" {
            let mut face = self.face(self.at(v, 2)?, color, depth + 1)?;
            if v.get(3).is_some_and(|s| s.text() == "F") {
                face.is_forward = !face.is_forward;
            }
            return Ok(face);
        }
        let mut loops = Vec::new();
        for bound in v.get(1).ok_or_else(broken)?.links() {
            let (_, bound) = self.one(bound)?;
            let is_forward = bound.get(2).is_none_or(|s| s.text() != "F");
            let (kind, v) = self.one(self.at(bound, 1)?)?;
            let mut points: Vec<DVec3> = Vec::new();
            match kind {
                "EDGE_LOOP" => {
                    for edge in v.get(1).ok_or_else(broken)?.links() {
                        let (_, edge) = self.one(edge)?;
                        let all = self.edge(self.at(edge, 3)?)?;
                        self.budget.spend_points(all.len())?;
                        let is_forward = edge.get(4).is_none_or(|s| s.text() != "F");
                        if is_forward {
                            points.extend(&all[..all.len() - 1]);
                        } else {
                            points.extend(all[1..].iter().rev());
                        }
                    }
                }
                "POLY_LOOP" => {
                    for p in v.get(1).ok_or_else(broken)?.links() {
                        points.push(self.vector(p)?);
                    }
                }
                // Only a point, such as the pole of a ball.
                _ => continue,
            }
            if !is_forward {
                points.reverse();
            }
            loops.push(points);
        }
        self.budget.spend_face(&loops)?;
        let is_poly = name == "FACE" || !matches!(v.get(2), Some(Value::Link(_)));
        let surface = if is_poly {
            // Faces of simple solids only have corners.
            let points = loops.first().ok_or_else(broken)?;
            let first = *points.first().ok_or_else(broken)?;
            let normal = points
                .windows(2)
                .fold(DVec3::ZERO, |sum, p| sum + (p[0] - first).cross(p[1] - first));
            Arc::new(Surface::Plane { place: placement(first, Some(normal), None) })
        } else {
            self.surface(self.at(v, 2)?, 0)?
        };
        let is_forward = is_poly || v.get(3).is_none_or(|s| s.text() != "F");
        Ok(Face { surface, loops, is_forward, color })
    }

    /// Faces of a shell, with whether it is turned around.
    fn shell(&self, id: u64) -> Result<(Vec<u64>, bool), Error> {
        let (name, v) = self.one(id)?;
        if name.starts_with("ORIENTED_") {
            let (faces, is_turned) = self.shell_of(self.at(v, 2)?)?;
            return Ok((faces, is_turned != v.get(3).is_some_and(|s| s.text() == "F")));
        }
        self.shell_of(id)
    }

    fn shell_of(&self, id: u64) -> Result<(Vec<u64>, bool), Error> {
        let (_, v) = self.one(id)?;
        Ok((v.get(1).ok_or_else(broken)?.links(), false))
    }

    /// The colour that a style ends in.
    fn color(&self, id: u64, depth: usize) -> Option<[f32; 3]> {
        if depth > 12 {
            return None;
        }
        let (name, v) = self.one(id).ok()?;
        match name {
            "COLOUR_RGB" => {
                let c = |i| v.get(i).and_then(Value::number).map(|c| c as f32);
                return Some([c(1)?, c(2)?, c(3)?]);
            }
            "DRAUGHTING_PRE_DEFINED_COLOUR" => {
                return Some(match v.first()?.text() {
                    "red" => [1.0, 0.0, 0.0],
                    "green" => [0.0, 1.0, 0.0],
                    "blue" => [0.0, 0.0, 1.0],
                    "yellow" => [1.0, 1.0, 0.0],
                    "magenta" => [1.0, 0.0, 1.0],
                    "cyan" => [0.0, 1.0, 1.0],
                    "black" => [0.0; 3],
                    _ => [1.0; 3],
                });
            }
            // Lines have colours of their own.
            "CURVE_STYLE" | "POINT_STYLE" => return None,
            _ => {}
        }
        let links = v.iter().flat_map(|v| match v {
            Value::Link(id) => vec![*id],
            other => other.links(),
        });
        links.into_iter().find_map(|id| self.color(id, depth + 1))
    }

    /// Metres of one unit in a representation, by its context.
    fn unit(&self, representation: u64) -> f64 {
        let context = self.one(representation).ok().and_then(|(_, v)| v.last()?.link());
        let units = context.and_then(|c| self.get(c, "GLOBAL_UNIT_ASSIGNED_CONTEXT"));
        let units = units.and_then(|u| u.first()).map(Value::links).unwrap_or_default();
        let length = units.into_iter().find(|&u| self.is(u, "LENGTH_UNIT"));
        length.and_then(|u| self.size_of(u, 0)).unwrap_or(0.001)
    }

    fn size_of(&self, unit: u64, depth: usize) -> Option<f64> {
        if let Some(si) = self.get(unit, "SI_UNIT") {
            return Some(match si.first()?.text() {
                "KILO" => 1e3,
                "HECTO" => 1e2,
                "DECA" => 1e1,
                "DECI" => 1e-1,
                "CENTI" => 1e-2,
                "MILLI" => 1e-3,
                "MICRO" => 1e-6,
                "NANO" => 1e-9,
                _ => 1.0,
            });
        }
        let (_, measure) =
            self.one(self.get(unit, "CONVERSION_BASED_UNIT")?.get(1)?.link()?).ok()?;
        let base = measure.get(1)?.link()?;
        (depth < 4).then_some(measure.first()?.number()? * self.size_of(base, depth + 1)?)
    }
}

fn curve_parameter(curve: &Curve, point: DVec3) -> f64 {
    match curve {
        Curve::Line { origin, direction } => {
            (point - *origin).dot(*direction) / direction.length_squared().max(1e-300)
        }
        _ => 0.0,
    }
}

/// Knots are written once, with how often they count.
fn knots_of(values: &[Value], counts: usize, knots: usize) -> Result<Vec<f64>, Error> {
    let numbers = |i: usize| {
        values.get(i).map(|v| v.list().iter().filter_map(Value::number).collect::<Vec<f64>>())
    };
    let (counts, knots) = numbers(counts).zip(numbers(knots)).ok_or_else(broken)?;
    let mut out = Vec::new();
    for (count, knot) in counts.into_iter().zip(knots) {
        if !(0.0..=64.0).contains(&count) {
            return Err(broken());
        }
        out.extend(std::iter::repeat_n(knot, count as usize));
    }
    Ok(out)
}

struct Tree<'a> {
    file: &'a File,
    model: Model,
    colors: HashMap<u64, [f32; 3]>,
    /// Representations that go with each other.
    same: HashMap<u64, Vec<u64>>,
    /// Products inside of others: which, and where.
    parts: HashMap<u64, Vec<(u64, DAffine3)>>,
    shape_of: HashMap<u64, u64>,
    lost: BTreeMap<String, usize>,
    /// Solids that were made before, by entity and unit.
    known: HashMap<(u64, u64), Node>,
}

pub(crate) fn read(data: &[u8], name: &str) -> Result<Model, Error> {
    let mut file = parse(data)?;
    // Angles are in radians, unless the file says that they are in degrees.
    let degrees = file.all("PLANE_ANGLE_UNIT").any(|(id, _)| file.is(id, "CONVERSION_BASED_UNIT"));
    let is_assigned = file.all("GLOBAL_UNIT_ASSIGNED_CONTEXT").any(|(_, v)| {
        let units = v.first().map(Value::links).unwrap_or_default();
        units.iter().any(|&u| file.is(u, "PLANE_ANGLE_UNIT") && file.is(u, "CONVERSION_BASED_UNIT"))
    });
    if degrees && is_assigned {
        file.angle = std::f64::consts::PI / 180.0;
    }
    let file = &file;
    let mut tree = Tree {
        file,
        model: Model::default(),
        colors: HashMap::new(),
        same: HashMap::new(),
        parts: HashMap::new(),
        shape_of: HashMap::new(),
        lost: BTreeMap::new(),
        known: HashMap::new(),
    };
    for kind in ["STYLED_ITEM", "OVER_RIDING_STYLED_ITEM"] {
        for (_, v) in file.all(kind) {
            let styles = v.get(1).map(Value::links).unwrap_or_default();
            let color = styles.into_iter().find_map(|s| file.color(s, 0));
            if let (Some(item), Some(color)) = (v.get(2).and_then(Value::link), color) {
                tree.colors.insert(item, color);
            }
        }
    }
    for (_, v) in file.all("SHAPE_DEFINITION_REPRESENTATION") {
        let (Some(shape), Some(representation)) =
            (v.first().and_then(Value::link), v.get(1).and_then(Value::link))
        else {
            continue;
        };
        if let Some(product) =
            file.get(shape, "PRODUCT_DEFINITION_SHAPE").and_then(|v| v.get(2)?.link())
        {
            tree.shape_of.insert(product, representation);
        }
    }
    for (id, v) in file.all("SHAPE_REPRESENTATION_RELATIONSHIP") {
        // Those with a transform place parts, which comes below.
        let v = file.get(id, "REPRESENTATION_RELATIONSHIP").unwrap_or(v);
        if file.is(id, "REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION") {
            continue;
        }
        if let (Some(a), Some(b)) = (v.get(2).and_then(Value::link), v.get(3).and_then(Value::link))
        {
            tree.same.entry(a).or_default().push(b);
            tree.same.entry(b).or_default().push(a);
        }
    }
    let mut places: HashMap<u64, DAffine3> = HashMap::new();
    for (_, v) in file.all("CONTEXT_DEPENDENT_SHAPE_REPRESENTATION") {
        let usage = v.get(1).and_then(Value::link);
        let usage = usage.and_then(|u| file.get(u, "PRODUCT_DEFINITION_SHAPE")?.get(2)?.link());
        let relation = v.first().and_then(Value::link);
        if let (Some(usage), Some(relation)) = (usage, relation)
            && let Some(place) = tree.relation_place(relation, usage)
        {
            places.insert(usage, place);
        }
    }
    let mut inside: HashSet<u64> = HashSet::new();
    for (id, v) in file.all("NEXT_ASSEMBLY_USAGE_OCCURRENCE") {
        if let (Some(whole), Some(part)) =
            (v.get(3).and_then(Value::link), v.get(4).and_then(Value::link))
        {
            let place = places.get(&id).copied().unwrap_or(DAffine3::IDENTITY);
            tree.parts.entry(whole).or_default().push((part, place));
            inside.insert(part);
        }
    }
    let mut roots: Vec<u64> =
        tree.shape_of.keys().copied().filter(|p| !inside.contains(p)).collect();
    roots.sort_unstable();
    for product in roots {
        tree.product(product, None, DAffine3::IDENTITY, 0)?;
    }
    if tree.model.nodes.iter().all(|n| n.mesh.is_none()) {
        // Some files only have solids, without saying of what.
        tree.model.nodes.clear();
        let kinds =
            ["MANIFOLD_SOLID_BREP", "BREP_WITH_VOIDS", "FACETED_BREP", "SHELL_BASED_SURFACE_MODEL"];
        let representation = file.entities.iter().find_map(|(id, e)| {
            e.iter().any(|(n, _)| n.ends_with("SHAPE_REPRESENTATION")).then_some(*id)
        });
        let unit = representation.map_or(0.001, |r| file.unit(r));
        for (id, _) in kinds.iter().flat_map(|k| file.all(k)) {
            tree.item(id, None, unit, name, 0)?;
        }
    }
    let Tree { mut model, lost, .. } = tree;
    if model.nodes.iter().all(|n| n.mesh.is_none()) {
        let why: Vec<&str> = lost.keys().map(String::as_str).collect();
        let why = if why.is_empty() { String::new() } else { format!(" ({})", why.join(", ")) };
        return Err(Error::unsupported(format!("the file has no solids that can be read{why}")));
    }
    for (what, count) in lost {
        model.warnings.push(format!("{count} parts were left out: {what}"));
    }
    model.wrap(name, BonePose { rotation: crate::stl::upright(), ..BonePose::IDENTITY });
    Ok(model)
}

/// Positions of a model are metres, so only the origin of a place is scaled.
fn pose(place: DAffine3) -> BonePose {
    let (scale, rotation, translation) = place.to_scale_rotation_translation();
    BonePose {
        translation: translation.as_vec3(),
        rotation: rotation.as_quat(),
        scale: scale.as_vec3(),
    }
}

impl Tree<'_> {
    /// Where a part is in the whole, in metres.
    fn relation_place(&self, relation: u64, usage: u64) -> Option<DAffine3> {
        let file = self.file;
        let with = file.get(relation, "REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION")?;
        let ends = file.get(relation, "REPRESENTATION_RELATIONSHIP")?;
        let transform = file.get(with.first()?.link()?, "ITEM_DEFINED_TRANSFORMATION")?;
        let (a, b) = (transform.get(2)?.link()?, transform.get(3)?.link()?);
        let (first, second) = (ends.get(2)?.link()?, ends.get(3)?.link()?);
        // Programs differ in the order, so the shape of the part decides.
        let part = file.get(usage, "NEXT_ASSEMBLY_USAGE_OCCURRENCE")?.get(4)?.link()?;
        let shape = *self.shape_of.get(&part)?;
        let is_part = |r: u64| r == shape || self.same.get(&shape).is_some_and(|s| s.contains(&r));
        let holds = |r: u64, item: u64| {
            file.one(r).is_ok_and(|(_, v)| v.get(1).is_some_and(|i| i.links().contains(&item)))
        };
        let is_first_part = is_part(first) || !is_part(second);
        // The first place belongs to the first shape, unless it is only listed in the other.
        let is_swapped = holds(second, a) && !holds(first, a);
        let (from, to) = if is_first_part == is_swapped { (b, a) } else { (a, b) };
        let (part, whole) = if is_first_part { (first, second) } else { (second, first) };
        let scaled = |place: DAffine3, unit: f64| DAffine3 {
            translation: place.translation * unit,
            ..place
        };
        let from = scaled(file.place(from).ok()?, file.unit(part));
        let to = scaled(file.place(to).ok()?, file.unit(whole));
        Some(to * from.inverse())
    }

    fn name_of(&self, product: u64) -> String {
        let file = self.file;
        let name = || {
            let formation = file.one(product).ok()?.1.get(2)?.link()?;
            let product = file.one(formation).ok()?.1.get(2)?.link()?;
            let v = file.get(product, "PRODUCT")?;
            let name = if v.get(1)?.text().is_empty() { v.first()? } else { v.get(1)? };
            Some(name.text().to_owned())
        };
        name().filter(|n| !n.is_empty()).unwrap_or_else(|| "Part".to_owned())
    }

    fn push(&mut self, node: Node) -> Result<usize, Error> {
        if self.model.nodes.len() >= MAX_NODES {
            return Err(Error::Limit("the file has too many objects (at most 100000)"));
        }
        self.model.nodes.push(node);
        Ok(self.model.nodes.len() - 1)
    }

    fn product(
        &mut self,
        product: u64,
        parent: Option<usize>,
        place: DAffine3,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(Error::damaged("a part is inside of itself"));
        }
        self.file.budget.spend()?;
        let name = self.name_of(product);
        let at = self.push(Node { pose: pose(place), ..Node::new(&*name, parent) })?;
        if let Some(&shape) = self.shape_of.get(&product) {
            self.representation(shape, at, &name)?;
        }
        for (part, place) in self.parts.get(&product).cloned().unwrap_or_default() {
            self.product(part, Some(at), place, depth + 1)?;
        }
        Ok(())
    }

    fn representation(&mut self, shape: u64, at: usize, name: &str) -> Result<(), Error> {
        let mut all = vec![shape];
        let mut i = 0;
        while i < all.len() {
            for other in self.same.get(&all[i]).into_iter().flatten() {
                if !all.contains(other) {
                    all.push(*other);
                }
            }
            i += 1;
        }
        for shape in all {
            let unit = self.file.unit(shape);
            let (_, v) = self.file.one(shape)?;
            for item in v.get(1).map(Value::links).unwrap_or_default() {
                self.item(item, Some(at), unit, name, 0)?;
            }
        }
        Ok(())
    }

    fn item(
        &mut self,
        id: u64,
        parent: Option<usize>,
        unit: f64,
        name: &str,
        depth: usize,
    ) -> Result<(), Error> {
        let file = self.file;
        file.budget.spend()?;
        let (kind, v) = file.one(id)?;
        let shells = match kind {
            "MANIFOLD_SOLID_BREP" | "FACETED_BREP" => vec![file.at(v, 1)?],
            "BREP_WITH_VOIDS" => {
                let mut all = vec![file.at(v, 1)?];
                all.extend(v.get(2).ok_or_else(broken)?.links());
                all
            }
            "SHELL_BASED_SURFACE_MODEL" | "FACE_BASED_SURFACE_MODEL" => {
                v.get(1).ok_or_else(broken)?.links()
            }
            "MAPPED_ITEM" if depth < MAX_DEPTH => {
                let (_, map) = file.one(file.at(v, 1)?)?;
                let (from, to) = (file.place(file.at(map, 0)?)?, file.place(file.at(v, 2)?)?);
                let shape = file.at(map, 1)?;
                let own = file.unit(shape);
                let scaled =
                    |p: DAffine3, unit: f64| DAffine3 { translation: p.translation * unit, ..p };
                let place = scaled(to, unit) * scaled(from, own).inverse();
                let at = self.push(Node { pose: pose(place), ..Node::new(name, parent) })?;
                let (_, shape) = file.one(shape)?;
                for item in shape.get(1).map(Value::links).unwrap_or_default() {
                    self.item(item, Some(at), own, name, depth + 1)?;
                }
                return Ok(());
            }
            // Places are part of every shape.
            "AXIS2_PLACEMENT_3D" | "CARTESIAN_POINT" => return Ok(()),
            other => {
                *self.lost.entry(format!("{other} is not supported")).or_default() += 1;
                return Ok(());
            }
        };
        if let Some(known) = self.known.get(&(id, unit.to_bits())) {
            let node = Node { parent, ..known.clone() };
            self.push(node)?;
            return Ok(());
        }
        let usual = self.colors.get(&id).copied();
        let mut faces = Vec::new();
        for shell in shells {
            let (all, is_turned) = file.shell(shell)?;
            let usual = self.colors.get(&shell).copied().or(usual);
            for face in all {
                let color = self.colors.get(&face).copied().or(usual);
                match file.face(face, color, 0) {
                    Ok(mut face) => {
                        face.is_forward ^= is_turned;
                        faces.push(face.moved(DAffine3::from_scale(DVec3::splat(unit))));
                    }
                    Err(error) => *self.lost.entry(error.to_string()).or_default() += 1,
                }
            }
        }
        let label = v.first().map(Value::text).filter(|t| !t.is_empty() && *t != "NONE");
        let before = self.model.nodes.len();
        let lost =
            cad::solid(&mut self.model, label.unwrap_or(name), parent, &faces, usual, false)?;
        if lost > 0 {
            *self.lost.entry("faces without a usable outline".to_owned()).or_default() += lost;
        }
        if let Some(node) = self.model.nodes.get(before) {
            self.known.insert((id, unit.to_bits()), node.clone());
        }
        Ok(())
    }
}

/// Text between quotes, with letters outside of ASCII as codes.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            c if c.is_control() => {}
            c => {
                let mut units = [0; 2];
                out.push_str("\\X2\\");
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "{unit:04X}");
                }
                out.push_str("\\X0\\");
            }
        }
    }
    out
}

struct Writer {
    out: String,
    last: usize,
}

impl Writer {
    fn add(&mut self, text: &str) -> usize {
        self.last += 1;
        // Writing to a string cannot fail.
        let _ = writeln!(self.out, "#{}={text};", self.last);
        self.last
    }

    fn vector(&mut self, kind: &str, v: DVec3) -> usize {
        self.add(&format!("{kind}('',({},{},{}))", real(v.x), real(v.y), real(v.z)))
    }

    fn list(ids: &[usize]) -> String {
        let all: Vec<String> = ids.iter().map(|i| format!("#{i}")).collect();
        all.join(",")
    }
}

/// Numbers have to have a point.
fn real(v: f64) -> String {
    let text = format!("{v:?}").to_uppercase();
    if text.contains('.') { text } else { text.replacen('E', ".E", 1) }
}

pub(crate) fn write(model: &Model, stem: &str) -> Result<Vec<u8>, Error> {
    let solids = cad::facets(model)?;
    let name = escape(stem);
    let mut w = Writer { out: String::new(), last: 0 };
    let context =
        w.add("APPLICATION_CONTEXT('core data for automotive mechanical design processes')");
    w.add(&format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{context})"
    ));
    let product_context = w.add(&format!("PRODUCT_CONTEXT('',#{context},'mechanical')"));
    let product = w.add(&format!("PRODUCT('{name}','{name}','',(#{product_context}))"));
    w.add(&format!("PRODUCT_RELATED_PRODUCT_CATEGORY('part','',(#{product}))"));
    let formation = w.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
    let design =
        w.add(&format!("PRODUCT_DEFINITION_CONTEXT('part definition',#{context},'design')"));
    let definition = w.add(&format!("PRODUCT_DEFINITION('design','',#{formation},#{design})"));
    let shape = w.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
    let length = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
    let angle = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
    let solid_angle = w.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
    let accuracy = w.add(&format!(
        "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-4),#{length},'distance_accuracy_value','')"
    ));
    let units = w.add(&format!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{accuracy}))\
         GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle},#{solid_angle}))\
         REPRESENTATION_CONTEXT('','3D'))"
    ));
    let origin = w.vector("CARTESIAN_POINT", DVec3::ZERO);
    let (z, x) = (w.vector("DIRECTION", DVec3::Z), w.vector("DIRECTION", DVec3::X));
    let origin = w.add(&format!("AXIS2_PLACEMENT_3D('',#{origin},#{z},#{x})"));
    let (mut closed, mut open, mut styles) = (Vec::new(), Vec::new(), Vec::new());
    for solid in &solids {
        let points: Vec<usize> =
            solid.points.iter().map(|p| w.vector("CARTESIAN_POINT", *p)).collect();
        let vertices: Vec<usize> =
            points.iter().map(|p| w.add(&format!("VERTEX_POINT('',#{p})"))).collect();
        let mut edges = Vec::with_capacity(solid.edges.len());
        for &[a, b] in &solid.edges {
            let way = solid.points[b] - solid.points[a];
            let direction = w.vector("DIRECTION", way.normalize_or(DVec3::X));
            let vector = w.add(&format!("VECTOR('',#{direction},1.0)"));
            let line = w.add(&format!("LINE('',#{},#{vector})", points[a]));
            edges.push(
                w.add(&format!("EDGE_CURVE('',#{},#{},#{line},.T.)", vertices[a], vertices[b])),
            );
        }
        let mut faces = Vec::with_capacity(solid.faces.len());
        for face in &solid.faces {
            let around: Vec<usize> = face
                .edges
                .iter()
                .map(|(e, is_forward)| {
                    let sense = if *is_forward { "T" } else { "F" };
                    w.add(&format!("ORIENTED_EDGE('',*,*,#{},.{sense}.)", edges[*e]))
                })
                .collect();
            let edge_loop = w.add(&format!("EDGE_LOOP('',({}))", Writer::list(&around)));
            let bound = w.add(&format!("FACE_OUTER_BOUND('',#{edge_loop},.T.)"));
            let normal = w.vector("DIRECTION", face.normal);
            let first = solid.points[face.corners[0]];
            let x = (solid.points[face.corners[1]] - first).normalize_or(DVec3::X);
            let x = w.vector("DIRECTION", x);
            let place = w.add(&format!(
                "AXIS2_PLACEMENT_3D('',#{},#{normal},#{x})",
                points[face.corners[0]]
            ));
            let plane = w.add(&format!("PLANE('',#{place})"));
            faces.push(w.add(&format!("ADVANCED_FACE('',(#{bound}),#{plane},.T.)")));
        }
        let (label, faces) = (escape(&solid.name), Writer::list(&faces));
        let item = if solid.is_closed {
            let shell = w.add(&format!("CLOSED_SHELL('',({faces}))"));
            let item = w.add(&format!("MANIFOLD_SOLID_BREP('{label}',#{shell})"));
            closed.push(item);
            item
        } else {
            let shell = w.add(&format!("OPEN_SHELL('',({faces}))"));
            let item = w.add(&format!("SHELL_BASED_SURFACE_MODEL('{label}',(#{shell}))"));
            open.push(item);
            item
        };
        let [r, g, b] = solid.color.map(|c| real(c.into()));
        let color = w.add(&format!("COLOUR_RGB('',{r},{g},{b})"));
        let fill = w.add(&format!("FILL_AREA_STYLE_COLOUR('',#{color})"));
        let fill = w.add(&format!("FILL_AREA_STYLE('',(#{fill}))"));
        let fill = w.add(&format!("SURFACE_STYLE_FILL_AREA(#{fill})"));
        let side = w.add(&format!("SURFACE_SIDE_STYLE('',(#{fill}))"));
        let usage = w.add(&format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
        let style = w.add(&format!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))"));
        styles.push(w.add(&format!("STYLED_ITEM('color',(#{style}),#{item})")));
    }
    let main = w.add(&format!("SHAPE_REPRESENTATION('{name}',(#{origin}),#{units})"));
    w.add(&format!("SHAPE_DEFINITION_REPRESENTATION(#{shape},#{main})"));
    for (kind, items) in [("ADVANCED_BREP", &closed), ("MANIFOLD_SURFACE", &open)]
        .into_iter()
        .filter(|k| !k.1.is_empty())
    {
        let all = Writer::list(items);
        let other =
            w.add(&format!("{kind}_SHAPE_REPRESENTATION('{name}',(#{origin},{all}),#{units})"));
        w.add(&format!("SHAPE_REPRESENTATION_RELATIONSHIP('','',#{main},#{other})"));
    }
    w.add(&format!(
        "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({}),#{units})",
        Writer::list(&styles)
    ));
    // The time of the export is left out, so that equal scenes give equal files.
    let head = format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('Aether Engine'),'2;1');\nFILE_NAME('{name}',\
         '1970-01-01T00:00:00',(''),(''),'Aether Engine','Aether Engine','');\n\
         FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));\nENDSEC;\nDATA;\n"
    );
    Ok(format!("{head}{}ENDSEC;\nEND-ISO-10303-21;\n", w.out).into_bytes())
}
