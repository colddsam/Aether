//! IGES 5.3 files: trimmed surfaces and solids. Written are solids with flat faces.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::TAU;
use std::fmt::Write;
use std::sync::Arc;

use aether_asset::rig::BonePose;
use glam::{DAffine3, DMat3, DVec2, DVec3};

use crate::cad::{self, Budget, Curve, Face, Knots, Surface, chain, placement, with_weights};
use crate::{Error, Model};

const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug)]
enum Value {
    Number(f64),
    Text(String),
    Nothing,
}

/// An object of the file: its line in the directory, and its numbers.
struct Entity {
    kind: i64,
    form: i64,
    matrix: i64,
    color: i64,
    /// Not shown.
    is_blank: bool,
    /// Whether it is only a part of another one.
    is_part: bool,
    label: String,
    values: Vec<Value>,
}

struct File {
    entities: BTreeMap<i64, Entity>,
    budget: Budget,
    /// Points along the edges of solids, by list and number.
    edges: HashMap<(i64, usize), Arc<Vec<DVec3>>>,
}

fn broken() -> Error {
    Error::damaged("an entity lacks something")
}

/// Splits the text of a section at its delimiters. Texts say how long they are, as in `3Habc`.
fn split(text: &[u8], comma: u8, end: u8) -> Vec<Value> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        while text.get(at) == Some(&b' ') {
            at += 1;
        }
        let digits = text[at..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && text.get(at + digits) == Some(&b'H') {
            let count: usize = std::str::from_utf8(&text[at..at + digits])
                .ok()
                .and_then(|t| t.parse().ok())
                .unwrap_or(0);
            let start = at + digits + 1;
            let stop = start.saturating_add(count).min(text.len());
            out.push(Value::Text(String::from_utf8_lossy(&text[start..stop]).into_owned()));
            at = stop;
            while at < text.len() && text[at] != comma && text[at] != end {
                at += 1;
            }
        } else {
            let start = at;
            while at < text.len() && text[at] != comma && text[at] != end {
                at += 1;
            }
            let word: String = String::from_utf8_lossy(&text[start..at])
                .chars()
                .filter(|c| !c.is_whitespace())
                .map(|c| if matches!(c, 'D' | 'd') { 'E' } else { c })
                .collect();
            out.push(match word.parse::<f64>() {
                Ok(v) if v.is_finite() => Value::Number(v),
                _ => Value::Nothing,
            });
        }
        if text.get(at) == Some(&end) {
            break;
        }
        at += 1;
    }
    out
}

fn parse(data: &[u8]) -> Result<(File, f64), Error> {
    let mut sections: HashMap<u8, Vec<&[u8]>> = HashMap::new();
    for line in data.split(|c| *c == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(letter) = line.get(72) {
            sections.entry(*letter).or_default().push(line);
        }
    }
    let part = |letter: u8| sections.get(&letter).cloned().unwrap_or_default();
    let (global, directory, parameters) = (part(b'G'), part(b'D'), part(b'P'));
    if global.is_empty() || directory.len() < 2 {
        return Err(Error::damaged("it is not an IGES file"));
    }
    let global: Vec<u8> = global.iter().flat_map(|l| &l[..72]).copied().collect();
    let (mut comma, mut end) = (b',', b';');
    let mut start = 0;
    if global.starts_with(b"1H") {
        comma = *global.get(2).ok_or_else(broken)?;
        start = 3;
    }
    if global[start..].starts_with(&[comma, b'1', b'H']) {
        end = *global.get(start + 3).ok_or_else(broken)?;
    }
    let values = split(&global, comma, end);
    let number = |i: usize| match values.get(i) {
        Some(Value::Number(v)) => Some(*v),
        _ => None,
    };
    let unit = match number(13).unwrap_or(2.0) as i64 {
        1 => 0.0254,
        3 => match values.get(14) {
            Some(Value::Text(name)) => match name.trim().to_ascii_uppercase().as_str() {
                "IN" | "INCH" => 0.0254,
                "FT" => 0.3048,
                "M" => 1.0,
                "CM" => 0.01,
                "KM" => 1000.0,
                _ => 0.001,
            },
            _ => 0.001,
        },
        4 => 0.3048,
        5 => 1609.344,
        6 => 1.0,
        7 => 1000.0,
        8 => 0.0254e-3,
        9 => 1e-6,
        10 => 0.01,
        11 => 0.0254e-6,
        _ => 0.001,
    };
    let unit = unit / number(12).filter(|s| *s > 0.0).unwrap_or(1.0);

    let mut entities = BTreeMap::new();
    for (i, pair) in directory.as_chunks::<2>().0.iter().enumerate() {
        let field = |line: usize, field: usize| {
            std::str::from_utf8(&pair[line][field * 8..field * 8 + 8]).unwrap_or("").trim()
        };
        let int = |l: usize, f: usize| field(l, f).parse::<i64>().unwrap_or(0);
        let (first, count) = (int(0, 1), int(1, 3));
        let lines = usize::try_from(first - 1).ok().zip(usize::try_from(count).ok());
        let lines = lines.and_then(|(a, n)| parameters.get(a..a.checked_add(n)?)).unwrap_or(&[]);
        let text: Vec<u8> = lines.iter().flat_map(|l| &l[..64]).copied().collect();
        let status = format!("{:0>8}", field(0, 8).replace(' ', "0"));
        let entity = Entity {
            kind: int(0, 0),
            form: int(1, 4),
            matrix: int(0, 6),
            color: int(1, 2),
            is_blank: status.starts_with("01"),
            // Members of groups are still shown by themselves.
            is_part: matches!(status.get(2..4), Some("01" | "03")),
            label: field(1, 7).to_owned(),
            values: split(&text, comma, end),
        };
        entities.insert(i as i64 * 2 + 1, entity);
    }
    Ok((File { entities, budget: Budget::default(), edges: HashMap::new() }, unit))
}

impl Entity {
    /// A number after the one for the kind.
    fn number(&self, i: usize) -> Result<f64, Error> {
        match i.checked_add(1).and_then(|i| self.values.get(i)) {
            Some(Value::Number(v)) => Ok(*v),
            // What is left out counts as 0.
            Some(_) => Ok(0.0),
            None => Err(broken()),
        }
    }
    fn int(&self, i: usize) -> Result<i64, Error> {
        Ok(self.number(i)? as i64)
    }
    fn count(&self, i: usize) -> Result<usize, Error> {
        usize::try_from(self.int(i)?).ok().filter(|n| *n <= self.values.len()).ok_or_else(broken)
    }
    /// A number of something in another list, from 1.
    fn index(&self, i: usize) -> Result<usize, Error> {
        usize::try_from(self.int(i)?).map_err(|_| broken())
    }
    fn vector(&self, i: usize) -> Result<DVec3, Error> {
        // Numbers of files can be as large as they like.
        let at = |by: usize| i.checked_add(by).ok_or_else(broken).and_then(|i| self.number(i));
        Ok(DVec3::new(at(0)?, at(1)?, at(2)?))
    }
    fn numbers(&self, from: usize, count: usize) -> Result<Vec<f64>, Error> {
        (from..from + count).map(|i| self.number(i)).collect()
    }
}

impl File {
    fn get(&self, id: i64) -> Result<&Entity, Error> {
        self.entities
            .get(&id.abs())
            .ok_or_else(|| Error::damaged(format!("entity {id} is missing")))
    }

    fn matrix(&self, id: i64, depth: usize) -> Result<DAffine3, Error> {
        if id <= 0 || depth > MAX_DEPTH {
            return Ok(DAffine3::IDENTITY);
        }
        let e = self.get(id)?;
        let v = e.numbers(0, 12)?;
        let own = DAffine3 {
            matrix3: DMat3::from_cols_array(&[
                v[0], v[4], v[8], v[1], v[5], v[9], v[2], v[6], v[10],
            ]),
            translation: DVec3::new(v[3], v[7], v[11]),
        };
        Ok(self.matrix(e.matrix, depth + 1)? * own)
    }

    fn point(&self, id: i64) -> Result<DVec3, Error> {
        let e = self.get(id)?;
        let v = e.vector(0)?;
        let m = self.matrix(e.matrix, 0)?;
        Ok(if e.kind == 123 { m.transform_vector3(v) } else { m.transform_point3(v) })
    }

    fn curve(&self, id: i64, depth: usize) -> Result<Curve, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::damaged("curves refer to each other"));
        }
        self.budget.spend()?;
        let e = self.get(id)?;
        let curve = match e.kind {
            110 => {
                let (a, b) = (e.vector(0)?, e.vector(3)?);
                Curve::Line { origin: a, direction: b - a }
            }
            100 => {
                let v = e.numbers(0, 7)?;
                let center = DVec3::new(v[1], v[2], v[0]);
                let (a, b) =
                    (DVec2::new(v[3] - v[1], v[4] - v[2]), DVec2::new(v[5] - v[1], v[6] - v[2]));
                let radius = a.length();
                if radius <= 0.0 {
                    return Err(broken());
                }
                let place = DAffine3::from_translation(center)
                    * DAffine3::from_scale(DVec3::new(radius, radius, 1.0));
                let from = a.to_angle();
                let mut to = b.to_angle();
                while to <= from + 1e-9 {
                    to += TAU;
                }
                Curve::Part { curve: Arc::new(Curve::Ellipse { place }), from, to }
            }
            104 => {
                let v = e.numbers(0, 11)?;
                let (a, c, f) = (v[0], v[2], v[5]);
                let is_simple =
                    v[1] == 0.0 && v[3] == 0.0 && v[4] == 0.0 && -f / a > 0.0 && -f / c > 0.0;
                if !is_simple {
                    return Err(Error::unsupported("open or tilted conics"));
                }
                let size = DVec3::new((-f / a).sqrt(), (-f / c).sqrt(), 1.0);
                let place =
                    DAffine3::from_translation(DVec3::Z * v[6]) * DAffine3::from_scale(size);
                let angle = |x: f64, y: f64| (y / size.y).atan2(x / size.x);
                let (from, mut to) = (angle(v[7], v[8]), angle(v[9], v[10]));
                while to <= from + 1e-9 {
                    to += TAU;
                }
                Curve::Part { curve: Arc::new(Curve::Ellipse { place }), from, to }
            }
            106 if matches!(e.form, 11..=13 | 63) => {
                let n = e.count(1)?;
                let points: Vec<DVec3> = if e.int(0)? == 1 {
                    let z = e.number(2)?;
                    let v = e.numbers(3, n * 2)?;
                    v.as_chunks::<2>().0.iter().map(|p| DVec3::new(p[0], p[1], z)).collect()
                } else {
                    let width = if e.int(0)? == 3 { 6 } else { 3 };
                    let v = e.numbers(2, n * width)?;
                    v.chunks_exact(width).map(|p| DVec3::new(p[0], p[1], p[2])).collect()
                };
                if points.len() < 2 {
                    return Err(broken());
                }
                Curve::Lines(points)
            }
            102 => {
                let n = e.count(0)?;
                let all = (1..=n)
                    .map(|i| self.curve(e.int(i)?, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                chain(all)?
            }
            126 => {
                let (k, m) = (e.count(0)?, e.count(1)?);
                let (knots, count) = (k + m + 2, k + 1);
                let points = e.numbers(6 + knots + count, count * 3)?;
                let points = points.as_chunks::<3>().0.iter().map(|p| DVec3::from(*p)).collect();
                let weights = e.numbers(6 + knots, count)?;
                let curve = Curve::spline(m, e.numbers(6, knots)?, points, Some(weights))?;
                let ends = e.numbers(6 + knots + count * 4, 2)?;
                let [low, high] = curve.range();
                let (from, to) = (ends[0].clamp(low, high), ends[1].clamp(low, high));
                if from < to { Curve::Part { curve: Arc::new(curve), from, to } } else { curve }
            }
            other => return Err(Error::unsupported(format!("curves of the kind {other}"))),
        };
        let place = self.matrix(e.matrix, 0)?;
        Ok(if place == DAffine3::IDENTITY {
            curve
        } else {
            Curve::Moved { curve: Arc::new(curve), place }
        })
    }

    /// A surface, and whether its parameters are in the other order than here.
    fn surface(&self, id: i64) -> Result<(Surface, bool), Error> {
        let e = self.get(id)?;
        let place = |axis: usize, x: usize| {
            let way = |i: usize| match e.int(i) {
                Ok(id) if id != 0 => self.point(id).map(Some),
                _ => Ok(None),
            };
            Ok::<_, Error>(placement(self.point(e.int(0)?)?, way(axis)?, way(x)?))
        };
        let size = |i: usize| {
            let size = e.number(i)?;
            if size > 0.0 { Ok(size) } else { Err(broken()) }
        };
        let mut is_swapped = false;
        let surface = match e.kind {
            108 => {
                let (normal, d) = (e.vector(0)?, e.number(3)?);
                let origin = normal * d / normal.length_squared().max(1e-300);
                Surface::Plane { place: placement(origin, Some(normal), None) }
            }
            190 => Surface::Plane { place: place(1, 2)? },
            192 => Surface::Cylinder { place: place(1, 3)?, radius: size(2)? },
            194 => {
                let slope = e.number(3)?.to_radians().tan();
                Surface::Cone { place: place(1, 4)?, radius: e.number(2)?.max(0.0), slope }
            }
            196 => Surface::Sphere { place: place(2, 3)?, radius: size(1)? },
            198 => Surface::Torus { place: place(1, 4)?, major: size(2)?, minor: size(3)? },
            120 => {
                is_swapped = true;
                let axis = self.curve(e.int(0)?, 0)?;
                let (a, b) = (axis.at(0.0), axis.at(1.0));
                let curve = self.curve(e.int(1)?, 0)?;
                let angles = [e.number(2)?, e.number(3)?];
                Surface::Revolution { curve, place: placement(a, Some(b - a), None), angles }
            }
            122 => {
                let curve = self.curve(e.int(0)?, 0)?;
                let along = e.vector(1)? - curve.at(curve.range()[0]);
                Surface::Extrusion { curve, along }
            }
            128 => {
                let (k1, k2, m1, m2) = (e.count(0)?, e.count(1)?, e.count(2)?, e.count(3)?);
                let (width, height) = (k1 + 1, k2 + 1);
                let count = width.checked_mul(height).filter(|c| *c <= e.values.len());
                let count = count.ok_or_else(broken)?;
                let (first, second) = (k1 + m1 + 2, k2 + m2 + 2);
                let after = 9 + first + second;
                let weights = e.numbers(after, count)?;
                let points = e.numbers(after + count, count * 3)?;
                let points = points.as_chunks::<3>().0;
                // The first direction changes fastest there.
                let order = || (0..width).flat_map(|i| (0..height).map(move |j| j * width + i));
                Surface::Spline {
                    u: Knots::new(m1, e.numbers(9, first)?, width)?,
                    v: Knots::new(m2, e.numbers(9 + first, second)?, height)?,
                    points: with_weights(
                        order().map(|i| DVec3::from(points[i])).collect(),
                        Some(order().map(|i| weights[i]).collect()),
                    )?,
                }
            }
            other => return Err(Error::unsupported(format!("surfaces of the kind {other}"))),
        };
        Ok((surface.moved(self.matrix(e.matrix, 0)?), is_swapped))
    }

    /// Points of a curve that is given in the parameters of a surface.
    fn lifted(&self, curve: i64, surface: &(Surface, bool)) -> Result<Vec<DVec3>, Error> {
        let points = self.curve(curve, 0)?.all_samples();
        let (surface, is_swapped) = surface;
        let ends =
            if let Surface::Extrusion { curve, .. } = surface { curve.range() } else { [0.0, 1.0] };
        let to = |p: DVec3| {
            if *is_swapped {
                DVec2::new(p.y, p.x)
            } else {
                DVec2::new(ends[0] + p.x * (ends[1] - ends[0]), p.y)
            }
        };
        // Straight ways between parameters are not straight on the surface.
        let mut out = Vec::new();
        for pair in points.windows(2) {
            let count = if matches!(surface, Surface::Plane { .. }) { 1 } else { 8 };
            out.extend(
                (0..count).map(|i| {
                    surface.at(to(pair[0].lerp(pair[1], f64::from(i) / f64::from(count))))
                }),
            );
        }
        out.extend(points.last().map(|p| surface.at(to(*p))));
        Ok(out)
    }

    /// Points around a hole or an outline, from the entity 141 or 142.
    fn boundary(&self, id: i64, surface: &(Surface, bool)) -> Result<Vec<DVec3>, Error> {
        let e = self.get(id)?;
        match e.kind {
            142 => {
                let (flat, space) = (e.int(2)?, e.int(3)?);
                if space != 0 {
                    Ok(self.curve(space, 0)?.all_samples())
                } else {
                    self.lifted(flat, surface)
                }
            }
            141 => {
                let mut out = Vec::new();
                let mut at = 4;
                for _ in 0..e.count(3)? {
                    let mut points = self.curve(e.int(at)?, 0)?.all_samples();
                    self.budget.spend_points(points.len())?;
                    if e.int(at + 1)? == 2 {
                        points.reverse();
                    }
                    out.extend(points);
                    at += 3 + e.count(at + 2)?;
                }
                Ok(out)
            }
            _ => Err(broken()),
        }
    }

    /// Whether an outline goes around its surface with the face on its left. Only the curve in the
    /// parameters of the surface tells.
    fn is_left(&self, id: i64, surface: &(Surface, bool)) -> Result<bool, Error> {
        let e = self.get(id)?;
        if e.kind != 142 || e.int(2)? == 0 {
            return Ok(true);
        }
        let points = self.curve(e.int(2)?, 0)?.all_samples();
        let next = points.iter().cycle().skip(1);
        let area: f64 = points.iter().zip(next).map(|(a, b)| a.x * b.y - a.y * b.x).sum();
        Ok((area >= 0.0) != surface.1)
    }

    fn color(&self, e: &Entity) -> Option<[f32; 3]> {
        Some(match e.color {
            1 => [0.0; 3],
            2 => [1.0, 0.0, 0.0],
            3 => [0.0, 1.0, 0.0],
            4 => [0.0, 0.0, 1.0],
            5 => [1.0, 1.0, 0.0],
            6 => [1.0, 0.0, 1.0],
            7 => [0.0, 1.0, 1.0],
            8 => [1.0; 3],
            c if c < 0 => {
                let c = self.get(c).ok().filter(|c| c.kind == 314)?.vector(0).ok()?;
                (c / 100.0).as_vec3().to_array()
            }
            _ => return None,
        })
    }

    fn trimmed(&self, id: i64) -> Result<Face, Error> {
        let e = self.get(id)?;
        let color = self.color(e);
        let mut loops = Vec::new();
        let mut is_forward = true;
        let surface = match e.kind {
            144 => {
                let surface = self.surface(e.int(0)?)?;
                if e.int(1)? != 0 {
                    loops.push(self.boundary(e.int(3)?, &surface)?);
                    is_forward = self.is_left(e.int(3)?, &surface)?;
                }
                for i in 0..e.count(2)? {
                    loops.push(self.boundary(e.int(4 + i)?, &surface)?);
                }
                surface
            }
            143 => {
                let surface = self.surface(e.int(1)?)?;
                for i in 0..e.count(2)? {
                    loops.push(self.boundary(e.int(3 + i)?, &surface)?);
                }
                surface
            }
            _ => self.surface(id)?,
        };
        self.budget.spend_face(&loops)?;
        let (surface, _) = surface;
        let face = Face { surface: Arc::new(surface), loops, is_forward, color };
        let is_own = matches!(e.kind, 143 | 144);
        Ok(if is_own { face.moved(self.matrix(e.matrix, 0)?) } else { face })
    }

    fn edge(&mut self, list: i64, number: usize) -> Result<Arc<Vec<DVec3>>, Error> {
        if let Some(known) = self.edges.get(&(list, number)) {
            return Ok(known.clone());
        }
        let e = self.get(list)?;
        let at = number.checked_sub(1).and_then(|n| n.checked_mul(5)?.checked_add(1));
        let at = at.filter(|at| *at < e.values.len()).ok_or_else(broken)?;
        let vertex = |i: usize| {
            let (list, number) = (self.get(e.int(i)?)?, e.index(i + 1)?);
            let at = number.checked_sub(1).and_then(|n| n.checked_mul(3)?.checked_add(1));
            list.vector(at.ok_or_else(broken)?)
        };
        let (start, end) = (vertex(at + 1)?, vertex(at + 3)?);
        let mut points = self.curve(e.int(at)?, 0)?.all_samples();
        // The curve is the edge, with both ends as the vertices say.
        let last = points.len() - 1;
        (points[0], points[last]) = (start, end);
        let points = Arc::new(points);
        self.edges.insert((list, number), points.clone());
        Ok(points)
    }

    fn shell(&mut self, id: i64, faces: &mut Vec<Face>, lost: &mut Lost) -> Result<(), Error> {
        let e = self.get(id)?;
        let color = self.color(e);
        let place = self.matrix(e.matrix, 0)?;
        let all = (0..e.count(0)?)
            .map(|i| Ok((e.int(1 + i * 2)?, e.int(2 + i * 2)? != 0)))
            .collect::<Result<Vec<_>, Error>>()?;
        for (face, is_forward) in all {
            match self.face(face, is_forward) {
                Ok(face) => {
                    faces.push(Face { color: face.color.or(color), ..face.moved(place) });
                }
                Err(error) => *lost.entry(error.to_string()).or_default() += 1,
            }
        }
        Ok(())
    }

    fn face(&mut self, id: i64, is_forward: bool) -> Result<Face, Error> {
        let e = self.get(id)?;
        let color = self.color(e);
        let (surface, _) = self.surface(e.int(0)?)?;
        let all = (0..e.count(1)?).map(|i| e.int(3 + i)).collect::<Result<Vec<_>, _>>()?;
        let mut loops = Vec::new();
        for id in all {
            let e = self.get(id)?;
            let mut edges = Vec::new();
            let mut at = 1;
            for _ in 0..e.count(0)? {
                let (kind, list, number) = (e.int(at)?, e.int(at + 1)?, e.index(at + 2)?);
                if kind == 0 {
                    edges.push((list, number, e.int(at + 3)? != 0));
                }
                at += 5 + e.count(at + 4)? * 2;
            }
            let mut points = Vec::new();
            for (list, number, is_forward) in edges {
                let edge = self.edge(list, number)?;
                self.budget.spend_points(edge.len())?;
                if is_forward {
                    points.extend(&edge[..edge.len() - 1]);
                } else {
                    points.extend(edge[1..].iter().rev());
                }
            }
            loops.push(points);
        }
        self.budget.spend_face(&loops)?;
        Ok(Face { surface: Arc::new(surface), loops, is_forward, color })
    }
}

type Lost = BTreeMap<String, usize>;

struct Reader {
    file: File,
    model: Model,
    lost: Lost,
    name: String,
}

pub(crate) fn read(data: &[u8], name: &str) -> Result<Model, Error> {
    let (file, unit) = parse(data)?;
    let mut reader =
        Reader { file, model: Model::default(), lost: Lost::new(), name: name.to_owned() };
    let top: Vec<i64> = reader
        .file
        .entities
        .iter()
        .filter(|(_, e)| !e.is_blank && !e.is_part && e.kind != 308)
        .map(|(id, _)| *id)
        .collect();
    reader.add(&top, DAffine3::from_scale(DVec3::splat(unit)), 0)?;
    let Reader { mut model, lost, .. } = reader;
    if model.nodes.is_empty() {
        let why: Vec<&str> = lost.keys().map(String::as_str).collect();
        let why = if why.is_empty() { String::new() } else { format!(" ({})", why.join(", ")) };
        return Err(Error::unsupported(format!("the file has no surfaces that can be read{why}")));
    }
    for (what, count) in lost {
        model.warnings.push(format!("{count} parts were left out: {what}"));
    }
    model.wrap(name, BonePose { rotation: crate::stl::upright(), ..BonePose::IDENTITY });
    Ok(model)
}

impl Reader {
    fn add(&mut self, all: &[i64], place: DAffine3, depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH || self.model.nodes.len() > 100_000 {
            return Err(Error::Limit("the parts of the file are nested too deeply"));
        }
        // Surfaces that belong to others are not shown again.
        let kinds: HashSet<i64> =
            all.iter().filter_map(|id| self.file.entities.get(&id.abs())).map(|e| e.kind).collect();
        let is_trimmed = kinds.iter().any(|k| matches!(k, 143 | 144 | 186 | 514));
        let mut sheet: Vec<Face> = Vec::new();
        for &id in all {
            self.file.budget.spend()?;
            let e = self.file.get(id)?;
            let color = self.file.color(e);
            let label = if e.label.is_empty() { self.name.clone() } else { e.label.clone() };
            match e.kind {
                186 | 514 => {
                    let mut faces = Vec::new();
                    let mut shells = vec![id];
                    if e.kind == 186 {
                        let own = self.file.matrix(e.matrix, 0)?;
                        shells = vec![e.int(0)?];
                        shells.extend((0..e.count(2)?).filter_map(|i| e.int(3 + i * 2).ok()));
                        // Whether the shell looks outwards.
                        let mut senses = vec![e.int(1)? != 0];
                        senses.extend(
                            (0..e.count(2)?).filter_map(|i| Some(e.int(4 + i * 2).ok()? != 0)),
                        );
                        for (shell, is_forward) in shells.iter().zip(senses) {
                            let before = faces.len();
                            self.file.shell(*shell, &mut faces, &mut self.lost)?;
                            for face in &mut faces[before..] {
                                *face = face.clone().moved(own);
                                face.is_forward ^= !is_forward;
                            }
                        }
                    } else {
                        self.file.shell(id, &mut faces, &mut self.lost)?;
                    }
                    let faces: Vec<Face> = faces.into_iter().map(|f| f.moved(place)).collect();
                    let lost = cad::solid(&mut self.model, &label, None, &faces, color, false)?;
                    self.lose(lost);
                }
                143 | 144 => self.sheet(id, place, &mut sheet),
                108 | 120 | 122 | 128 | 190..=198 if !is_trimmed => {
                    self.sheet(id, place, &mut sheet)
                }
                408 => {
                    let part = e.int(0)?;
                    let size = e.number(4).ok().filter(|s| *s > 0.0).unwrap_or(1.0);
                    let own = self.file.matrix(e.matrix, 0)?
                        * DAffine3::from_translation(e.vector(1)?)
                        * DAffine3::from_scale(DVec3::splat(size));
                    let part = self.file.get(part)?;
                    let inside = (0..part.count(2)?)
                        .map(|i| part.int(3 + i))
                        .collect::<Result<Vec<_>, _>>()?;
                    self.add(&inside, place * own, depth + 1)?;
                }
                // Curves, points, texts, and what others refer to.
                _ => {}
            }
        }
        if !sheet.is_empty() {
            let name = self.name.clone();
            let lost = cad::solid(&mut self.model, &name, None, &sheet, None, true)?;
            self.lose(lost);
        }
        Ok(())
    }

    fn sheet(&mut self, id: i64, place: DAffine3, sheet: &mut Vec<Face>) {
        match self.file.trimmed(id) {
            Ok(face) => sheet.push(face.moved(place)),
            Err(error) => *self.lost.entry(error.to_string()).or_default() += 1,
        }
    }

    fn lose(&mut self, count: usize) {
        if count > 0 {
            *self.lost.entry("faces without a usable outline".to_owned()).or_default() += count;
        }
    }
}

/// Entities while they are written. Numbers of the directory are odd.
#[derive(Default)]
struct Writer {
    directory: String,
    parameters: String,
    entities: usize,
    lines: usize,
}

fn text(t: &str) -> String {
    let t: String =
        t.chars().map(|c| if c.is_ascii() && !c.is_control() { c } else { '_' }).collect();
    format!("{}H{t}", t.len())
}

/// Cuts values into lines of at most `width`. Texts can go on in the next line.
fn wrap(values: &[String], width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for (i, value) in values.iter().enumerate() {
        let value = format!("{value}{}", if i + 1 == values.len() { ';' } else { ',' });
        let used = lines[lines.len() - 1].len();
        if used + value.len() > width && value.len() <= width {
            lines.push(String::new());
        }
        for c in value.chars() {
            if lines[lines.len() - 1].len() == width {
                lines.push(String::new());
            }
            let last = lines.len() - 1;
            lines[last].push(c);
        }
    }
    lines
}

/// Numbers have to have a point.
fn real(v: f64) -> String {
    let text = format!("{v:?}").to_uppercase();
    if text.contains('.') { text } else { text.replacen('E', ".E", 1) }
}

impl Writer {
    fn add(
        &mut self,
        kind: u32,
        form: u32,
        is_part: bool,
        color: i64,
        label: &str,
        values: &[String],
    ) -> usize {
        let id = self.entities * 2 + 1;
        self.entities += 1;
        let mut all = vec![kind.to_string()];
        all.extend_from_slice(values);
        let lines = wrap(&all, 64);
        let status = if is_part { "00010000" } else { "00000000" };
        // Writing to a string cannot fail.
        let _ = writeln!(
            self.directory,
            "{kind:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{status}D{id:>7}",
            self.lines + 1,
            0,
            0,
            0,
            0,
            0,
            0
        );
        let _ = writeln!(
            self.directory,
            "{kind:>8}{:>8}{color:>8}{:>8}{form:>8}{:>8}{:>8}{label:>8}{:>8}D{:>7}",
            0,
            lines.len(),
            "",
            "",
            0,
            id + 1
        );
        for line in lines {
            self.lines += 1;
            let _ = writeln!(self.parameters, "{line:<64}{id:>8}P{:>7}", self.lines);
        }
        id
    }
}

pub(crate) fn write(model: &Model, stem: &str) -> Result<Vec<u8>, Error> {
    let solids = cad::facets(model)?;
    let mut w = Writer::default();
    let mut far = 1.0f64;
    for solid in &solids {
        let vector = |v: DVec3| v.to_array().map(real);
        far = solid.points.iter().fold(far, |m, p| m.max(p.abs().max_element()));
        let color = solid.color.map(|c| real(f64::from(c) * 100.0)).to_vec();
        let color = -(w.add(314, 0, false, 8, "", &color) as i64);
        let mut values = vec![solid.points.len().to_string()];
        values.extend(solid.points.iter().flat_map(|p| vector(*p)));
        let vertices = w.add(502, 1, true, 0, "", &values);
        let mut values = vec![solid.edges.len().to_string()];
        for [a, b] in &solid.edges {
            let line: Vec<String> =
                [solid.points[*a], solid.points[*b]].into_iter().flat_map(vector).collect();
            let line = w.add(110, 0, true, 0, "", &line);
            values.extend([line, vertices, a + 1, vertices, b + 1].map(|v| v.to_string()));
        }
        let edges = w.add(504, 1, true, 0, "", &values);
        let mut shell = vec![solid.faces.len().to_string()];
        for face in &solid.faces {
            let mut values = vec![face.edges.len().to_string()];
            for (edge, is_forward) in &face.edges {
                let way = usize::from(*is_forward);
                values.extend([0, edges, edge + 1, way, 0].map(|v| v.to_string()));
            }
            let around = w.add(508, 1, true, 0, "", &values);
            let point = w.add(116, 0, true, 0, "", &{
                let mut v = vector(solid.points[face.corners[0]]).to_vec();
                v.push("0".to_owned());
                v
            });
            let normal = w.add(123, 0, true, 0, "", &vector(face.normal));
            let plane = w.add(190, 0, true, 0, "", &[point, normal].map(|v| v.to_string()));
            let face =
                w.add(510, 1, true, color, "", &[plane, 1, 1, around].map(|v| v.to_string()));
            shell.extend([face, 1].map(|v| v.to_string()));
        }
        let label: String =
            solid.name.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        if solid.is_closed {
            let shell = w.add(514, 1, true, color, "", &shell);
            w.add(186, 0, false, color, &label, &[shell, 1, 0].map(|v| v.to_string()));
        } else {
            w.add(514, 2, false, color, &label, &shell);
        }
    }
    let name = text(stem);
    // The date is left out, so that equal scenes give equal files.
    let global = [
        "1H,",
        "1H;",
        &name,
        &name,
        &text("Aether Engine"),
        &text("Aether Engine"),
        "32",
        "38",
        "6",
        "308",
        "15",
        &name,
        "1.0",
        "2",
        "2HMM",
        "1",
        "0.01",
        "15H19700101.000000",
        "0.0001",
        &real(far),
        "0H",
        "0H",
        "11",
        "0",
        "15H19700101.000000",
        "0H",
    ]
    .map(str::to_owned);
    let mut out = format!("{:<72}S{:>7}\n", "Aether Engine", 1);
    let global = wrap(&global, 72);
    for (i, line) in global.iter().enumerate() {
        let _ = writeln!(out, "{line:<72}G{:>7}", i + 1);
    }
    out.push_str(&w.directory);
    out.push_str(&w.parameters);
    let count = format!("S{:>7}G{:>7}D{:>7}P{:>7}", 1, global.len(), w.entities * 2, w.lines);
    let _ = writeln!(out, "{count:<72}T{:>7}", 1);
    Ok(out.into_bytes())
}
