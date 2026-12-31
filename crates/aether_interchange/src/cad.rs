//! Solids as CAD programs store them: faces on exact surfaces, cut out by curves. They become
//! polygons here. Curves are sampled once for both faces that meet there, so nothing gapes.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use aether_dcc::glb::GlbMaterial;
use glam::{DAffine3, DMat3, DVec2, DVec3, DVec4, Vec3};

use crate::model::{Mesh, Node, Surface as Material};
use crate::textures::{decode_srgb, encode_srgb};
use crate::{Error, Model, polygon};

/// Turn between two samples of a curve, and the most between corners of a triangle.
const TURN: f64 = PI / 16.0;
const MAX_TRIANGLES: usize = 4_000_000;
/// Triangles of one face.
const MAX_FACE: usize = 200_000;

/// Counts the work for a file. Small files can refer to the same parts so often that following
/// them would never end.
#[derive(Default)]
pub(crate) struct Budget {
    parts: Cell<u64>,
    points: Cell<u64>,
    /// Finding the triangles of a face takes the square of its points.
    pairs: Cell<u64>,
}

impl Budget {
    fn add(sum: &Cell<u64>, by: u64, most: u64, error: &'static str) -> Result<(), Error> {
        sum.set(sum.get().saturating_add(by));
        if sum.get() <= most { Ok(()) } else { Err(Error::Limit(error)) }
    }

    /// Follows one part.
    pub fn spend(&self) -> Result<(), Error> {
        Self::add(&self.parts, 1, 20_000_000, TOO_NESTED)
    }

    /// Copies the points of an edge to a face.
    pub fn spend_points(&self, count: usize) -> Result<(), Error> {
        Self::add(&self.points, count as u64, 200_000_000, "the outlines have too many points")
    }

    /// Fills a face.
    pub fn spend_face(&self, loops: &[Vec<DVec3>]) -> Result<(), Error> {
        let count = loops.iter().map(Vec::len).sum::<usize>() as u64;
        let pairs = count.saturating_mul(count);
        Self::add(&self.pairs, pairs, 20_000_000_000, "the faces have too many holes or corners")
    }
}

const TOO_NESTED: &str = "the parts of the file refer to each other too often";
/// Curves of one chain, with those inside of others.
const MAX_CHAIN: usize = 10_000;

/// Joins curves, but not without end.
pub(crate) fn chain(all: Vec<Curve>) -> Result<Curve, Error> {
    let size = all.iter().map(Curve::size).fold(0, usize::saturating_add);
    match size {
        0 => Err(Error::damaged("a curve has no parts")),
        1..=MAX_CHAIN => Ok(Curve::Chain(all)),
        _ => Err(Error::Limit(TOO_NESTED)),
    }
}

/// The basis functions of a spline that are not 0 at `t`, and the first of them.
#[derive(Clone, Debug)]
pub(crate) struct Knots {
    degree: usize,
    knots: Vec<f64>,
}

impl Knots {
    /// `count` is how many control points there are.
    pub fn new(degree: usize, knots: Vec<f64>, count: usize) -> Result<Self, Error> {
        let is_whole = (1..=25).contains(&degree)
            && count > degree
            && knots.len() == count + degree + 1
            && knots.iter().all(|k| k.is_finite())
            && knots.windows(2).all(|k| k[0] <= k[1])
            && knots[degree] < knots[count];
        if is_whole {
            Ok(Self { degree, knots })
        } else {
            Err(Error::damaged("a spline has wrong knots"))
        }
    }

    pub fn range(&self) -> [f64; 2] {
        [self.knots[self.degree], self.knots[self.knots.len() - 1 - self.degree]]
    }

    fn basis(&self, t: f64) -> (usize, Vec<f64>) {
        let (p, u) = (self.degree, &self.knots);
        let last = u.len() - p - 2;
        let [low, high] = self.range();
        let t = t.clamp(low, high);
        let span = u.partition_point(|k| *k <= t).saturating_sub(1).clamp(p, last);
        // The last span can be empty, too.
        let span = (p..=span).rev().find(|&s| u[s] < u[s + 1]).unwrap_or(span);
        let mut out = vec![1.0; p + 1];
        let (mut left, mut right) = (vec![0.0; p + 1], vec![0.0; p + 1]);
        for j in 1..=p {
            left[j] = t - u[span + 1 - j];
            right[j] = u[span + j] - t;
            let mut saved = 0.0;
            for r in 0..j {
                let sum = right[r + 1] + left[j - r];
                let part = if sum == 0.0 { 0.0 } else { out[r] / sum };
                out[r] = saved + right[r + 1] * part;
                saved = left[j - r] * part;
            }
            out[j] = saved;
        }
        (span - p, out)
    }

    /// Where pieces begin and end.
    fn breaks(&self) -> Vec<f64> {
        let mut out = self.knots[self.degree..self.knots.len() - self.degree].to_vec();
        out.dedup();
        out
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Curve {
    /// The parameter is the distance along the direction.
    Line {
        origin: DVec3,
        direction: DVec3,
    },
    /// The first two axes of the place have the two radii as lengths.
    Ellipse {
        place: DAffine3,
    },
    /// Points with weights in the last number.
    Spline {
        knots: Knots,
        points: Vec<DVec4>,
    },
    Lines(Vec<DVec3>),
    /// A part of a curve, between two parameters.
    Part {
        curve: Arc<Curve>,
        from: f64,
        to: f64,
    },
    /// Curves one after the other, each 1 long.
    Chain(Vec<Curve>),
    Moved {
        curve: Arc<Curve>,
        place: DAffine3,
    },
}

fn from_weights(sum: DVec4) -> DVec3 {
    if sum.w.abs() < 1e-300 { sum.truncate() } else { sum.truncate() / sum.w }
}

impl Curve {
    pub fn spline(
        degree: usize,
        knots: Vec<f64>,
        points: Vec<DVec3>,
        weights: Option<Vec<f64>>,
    ) -> Result<Self, Error> {
        let knots = Knots::new(degree, knots, points.len())?;
        let points = with_weights(points, weights)?;
        Ok(Self::Spline { knots, points })
    }

    fn size(&self) -> usize {
        match self {
            Self::Chain(all) => all.iter().map(Self::size).sum(),
            Self::Part { curve, .. } | Self::Moved { curve, .. } => curve.size(),
            _ => 1,
        }
    }

    pub fn range(&self) -> [f64; 2] {
        match self {
            Self::Line { .. } => [0.0, 1.0],
            Self::Ellipse { .. } => [0.0, TAU],
            Self::Spline { knots, .. } => knots.range(),
            Self::Lines(points) => [0.0, points.len().saturating_sub(1) as f64],
            Self::Part { from, to, .. } => [*from, *to],
            Self::Chain(all) => [0.0, all.len() as f64],
            Self::Moved { curve, .. } => curve.range(),
        }
    }

    pub fn at(&self, t: f64) -> DVec3 {
        match self {
            Self::Line { origin, direction } => *origin + *direction * t,
            Self::Ellipse { place } => place.transform_point3(DVec3::new(t.cos(), t.sin(), 0.0)),
            Self::Spline { knots, points } => {
                let (first, basis) = knots.basis(t);
                from_weights(basis.iter().zip(&points[first..]).map(|(b, p)| *p * *b).sum())
            }
            Self::Lines(points) => {
                let i = (t.max(0.0) as usize).min(points.len().saturating_sub(2));
                let next = points.get(i + 1).unwrap_or(&points[i]);
                points[i].lerp(*next, t - i as f64)
            }
            Self::Part { curve, .. } => curve.at(t),
            Self::Chain(all) => {
                let i = (t.max(0.0) as usize).min(all.len() - 1);
                let [from, to] = all[i].range();
                all[i].at(from + (to - from) * (t - i as f64))
            }
            Self::Moved { curve, place } => place.transform_point3(curve.at(t)),
        }
    }

    fn is_closed(&self) -> bool {
        let [a, b] = self.range();
        match self {
            Self::Line { .. } => false,
            Self::Ellipse { .. } => true,
            Self::Moved { curve, .. } => curve.is_closed(),
            _ => self.at(a).distance(self.at(b)) < 1e-9 * (1.0 + self.at(a).length()),
        }
    }

    /// The parameter of the nearest point.
    fn find(&self, p: DVec3) -> f64 {
        match self {
            Self::Line { origin, direction } => {
                (p - *origin).dot(*direction) / direction.length_squared().max(1e-300)
            }
            Self::Ellipse { place } => {
                let q = place.inverse().transform_point3(p);
                q.y.atan2(q.x).rem_euclid(TAU)
            }
            Self::Moved { curve, place } => curve.find(place.inverse().transform_point3(p)),
            _ => {
                let stops = self.stops();
                let mut best = (f64::INFINITY, stops[0]);
                let mut step = 0.0f64;
                for pair in stops.windows(2) {
                    for i in 0..=8 {
                        let t = pair[0] + (pair[1] - pair[0]) * f64::from(i) / 8.0;
                        let d = self.at(t).distance_squared(p);
                        if d < best.0 {
                            best = (d, t);
                            step = (pair[1] - pair[0]) / 8.0;
                        }
                    }
                }
                let [low, high] = self.range();
                while step > (high - low).abs() * 1e-13 {
                    let mut is_better = false;
                    for t in [best.1 - step, best.1 + step] {
                        let t = t.clamp(low.min(high), low.max(high));
                        let d = self.at(t).distance_squared(p);
                        if d < best.0 {
                            (best, is_better) = ((d, t), true);
                        }
                    }
                    if !is_better {
                        step *= 0.5;
                    }
                }
                best.1
            }
        }
    }

    /// Parameters between which the curve is smooth.
    fn stops(&self) -> Vec<f64> {
        let whole = self.range();
        match self {
            Self::Spline { knots, .. } => knots.breaks(),
            Self::Lines(points) => (0..points.len()).map(|i| i as f64).collect(),
            Self::Chain(all) => {
                let mut out = Vec::new();
                for (i, c) in all.iter().enumerate() {
                    let [a, b] = c.range();
                    let inner = c.stops().into_iter();
                    out.extend(inner.map(|t| i as f64 + (t - a) / (b - a)));
                }
                out.sort_by(f64::total_cmp);
                out.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
                out
            }
            Self::Part { curve, from, to } => {
                let (low, high) = (from.min(*to), from.max(*to));
                let mut out = vec![low];
                out.extend(curve.stops().into_iter().filter(|t| *t > low && *t < high));
                out.push(high);
                if from > to {
                    out.reverse();
                }
                out
            }
            Self::Moved { curve, .. } => curve.stops(),
            _ => whole.to_vec(),
        }
    }

    fn is_straight(&self) -> bool {
        match self {
            Self::Line { .. } | Self::Lines(_) => true,
            Self::Spline { knots, .. } => knots.degree == 1,
            Self::Part { curve, .. } | Self::Moved { curve, .. } => curve.is_straight(),
            _ => false,
        }
    }

    /// Points from one parameter to another, both included.
    fn samples(&self, from: f64, to: f64) -> Vec<DVec3> {
        let mut stops = vec![from];
        let (low, high) = (from.min(to), from.max(to));
        let gap = (high - low) * 1e-9;
        let mut inner = self.stops();
        inner.retain(|t| *t > low + gap && *t < high - gap);
        if from > to {
            inner.reverse();
        }
        stops.extend(inner);
        stops.push(to);
        let mut out = vec![self.at(from)];
        for pair in stops.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let count = if self.is_straight() {
                1
            } else {
                // As many as the curve turns between points close together.
                let tests: Vec<DVec3> =
                    (0..=16).map(|i| self.at(a + (b - a) * f64::from(i) / 16.0)).collect();
                let ways: Vec<DVec3> = tests.windows(2).map(|p| p[1] - p[0]).collect();
                let turn: f64 = ways
                    .windows(2)
                    .filter(|w| w[0].length() > 1e-12 && w[1].length() > 1e-12)
                    .map(|w| w[0].angle_between(w[1]))
                    .sum();
                // 15 of 16 turns were seen.
                (turn * 16.0 / 15.0 / TURN - 1e-3).ceil().clamp(1.0, 256.0) as usize
            };
            out.extend((1..=count).map(|i| self.at(a + (b - a) * i as f64 / count as f64)));
        }
        out
    }

    pub fn all_samples(&self) -> Vec<DVec3> {
        let [a, b] = self.range();
        self.samples(a, b)
    }

    /// Points from one place on the curve to another, in its direction. The ends are exact.
    pub fn between(&self, start: DVec3, end: DVec3) -> Vec<DVec3> {
        if let Self::Line { .. } = self {
            return vec![start, end];
        }
        let [low, high] = self.range();
        let is_closed = self.is_closed();
        let same = start.distance(end) <= 1e-9 * (1.0 + start.length());
        let (from, mut to) = (self.find(start), self.find(end));
        let mut out = if is_closed && (same || to <= from + (high - low) * 1e-9) {
            if let Self::Ellipse { .. } = self {
                while to <= from + 1e-9 {
                    to += TAU;
                }
                self.samples(from, to)
            } else {
                let mut out = self.samples(from, high);
                out.extend(self.samples(low, to).into_iter().skip(1));
                out
            }
        } else {
            self.samples(from, to)
        };
        // Curves that only begin and end there have no part of no length.
        out.dedup_by(|b, a| a.distance(*b) < 1e-12);
        let last = out.len() - 1;
        out[0] = start;
        if last == 0 {
            out.push(end);
        } else {
            out[last] = end;
        }
        out
    }
}

pub(crate) fn with_weights(
    points: Vec<DVec3>,
    weights: Option<Vec<f64>>,
) -> Result<Vec<DVec4>, Error> {
    if points.iter().any(|p| !p.is_finite()) {
        return Err(Error::damaged("a spline has points that are not finite"));
    }
    match weights {
        None => Ok(points.into_iter().map(|p| p.extend(1.0)).collect()),
        Some(w) if w.len() == points.len() && w.iter().all(|w| w.is_finite() && *w > 0.0) => {
            Ok(points.into_iter().zip(w).map(|(p, w)| (p * w).extend(w)).collect())
        }
        Some(_) => Err(Error::damaged("a spline has wrong weights")),
    }
}

/// Places have the axis of the surface as Z.
#[derive(Clone, Debug)]
pub(crate) enum Surface {
    Plane {
        place: DAffine3,
    },
    Cylinder {
        place: DAffine3,
        radius: f64,
    },
    /// The radius at the origin, and how much it grows with each unit along the axis.
    Cone {
        place: DAffine3,
        radius: f64,
        slope: f64,
    },
    Sphere {
        place: DAffine3,
        radius: f64,
    },
    Torus {
        place: DAffine3,
        major: f64,
        minor: f64,
    },
    /// Points go along the second direction first.
    Spline {
        u: Knots,
        v: Knots,
        points: Vec<DVec4>,
    },
    /// The first parameter goes along the curve.
    Extrusion {
        curve: Curve,
        along: DVec3,
    },
    /// The first parameter is the angle. Z of the place is the axis.
    Revolution {
        curve: Curve,
        place: DAffine3,
        angles: [f64; 2],
    },
}

impl Surface {
    /// The surface somewhere else, or in another size.
    pub fn moved(&self, by: DAffine3) -> Self {
        let mut out = self.clone();
        match &mut out {
            Self::Plane { place }
            | Self::Cylinder { place, .. }
            | Self::Cone { place, .. }
            | Self::Sphere { place, .. }
            | Self::Torus { place, .. } => *place = by * *place,
            Self::Spline { points, .. } => {
                for p in points {
                    *p = (by.transform_vector3(p.truncate()) + by.translation * p.w).extend(p.w);
                }
            }
            Self::Extrusion { curve, along } => {
                *curve = Curve::Moved { curve: Arc::new(curve.clone()), place: by };
                *along = by.transform_vector3(*along);
            }
            Self::Revolution { curve, place, .. } => {
                *curve = Curve::Moved { curve: Arc::new(curve.clone()), place: by };
                *place = by * *place;
            }
        }
        out
    }

    pub fn at(&self, uv: DVec2) -> DVec3 {
        let (u, v) = (uv.x, uv.y);
        let round = |radius: f64, z: f64| DVec3::new(u.cos() * radius, u.sin() * radius, z);
        match self {
            Self::Plane { place } => place.transform_point3(DVec3::new(u, v, 0.0)),
            Self::Cylinder { place, radius } => place.transform_point3(round(*radius, v)),
            Self::Cone { place, radius, slope } => {
                place.transform_point3(round(radius + v * slope, v))
            }
            Self::Sphere { place, radius } => {
                place.transform_point3(round(radius * v.cos(), radius * v.sin()))
            }
            Self::Torus { place, major, minor } => {
                place.transform_point3(round(major + minor * v.cos(), minor * v.sin()))
            }
            Self::Spline { u: ku, v: kv, points } => {
                let width = kv.knots.len() - kv.degree - 1;
                let ((i, a), (j, b)) = (ku.basis(u), kv.basis(v));
                let mut sum = DVec4::ZERO;
                for (di, a) in a.iter().enumerate() {
                    let row = &points[(i + di) * width + j..];
                    sum += b.iter().zip(row).map(|(b, p)| *p * *b).sum::<DVec4>() * *a;
                }
                from_weights(sum)
            }
            Self::Extrusion { curve, along } => curve.at(u) + *along * v,
            Self::Revolution { curve, place, .. } => {
                let p = place.inverse().transform_point3(curve.at(v));
                place.transform_point3(DMat3::from_rotation_z(u) * p)
            }
        }
    }

    /// How far the parameters go, for surfaces that end.
    fn range(&self) -> Option<[DVec2; 2]> {
        let all = |a: [f64; 2], b: [f64; 2]| Some([DVec2::new(a[0], b[0]), DVec2::new(a[1], b[1])]);
        match self {
            Self::Sphere { .. } => all([0.0, TAU], [-PI / 2.0, PI / 2.0]),
            Self::Torus { .. } => all([0.0, TAU], [0.0, TAU]),
            Self::Spline { u, v, .. } => all(u.range(), v.range()),
            Self::Extrusion { curve: Curve::Line { .. }, .. } => None,
            Self::Extrusion { curve, .. } => all(curve.range(), [0.0, 1.0]),
            Self::Revolution { curve: Curve::Line { .. }, .. } => None,
            Self::Revolution { curve, angles, .. } => all(*angles, curve.range()),
            _ => None,
        }
    }

    /// After which distance each parameter is at the same place again, or 0.
    fn periods(&self) -> DVec2 {
        match self {
            Self::Plane { .. } => DVec2::ZERO,
            Self::Cylinder { .. } | Self::Cone { .. } | Self::Sphere { .. } => DVec2::new(TAU, 0.0),
            Self::Torus { .. } => DVec2::splat(TAU),
            Self::Extrusion { curve, .. } => {
                let [a, b] = curve.range();
                DVec2::new(if curve.is_closed() { b - a } else { 0.0 }, 0.0)
            }
            Self::Revolution { curve, .. } => {
                let [a, b] = curve.range();
                DVec2::new(TAU, if curve.is_closed() { b - a } else { 0.0 })
            }
            Self::Spline { u, v, .. } => {
                let ([a, b], [c, d]) = (u.range(), v.range());
                let meets = |f: &dyn Fn(f64) -> [DVec2; 2]| {
                    let size = self.at(DVec2::new(a, c)).distance(self.at(DVec2::new(b, d)));
                    let ends = (0..=8).map(|i| f(f64::from(i) / 8.0).map(|p| self.at(p)));
                    let mut size = size;
                    let mut gap = 0.0f64;
                    let mut last: Option<DVec3> = None;
                    for [p, q] in ends {
                        gap = gap.max(p.distance(q));
                        size += last.map_or(0.0, |l| l.distance(p));
                        last = Some(p);
                    }
                    gap < 1e-6 * size
                };
                let along = |t: f64, low: f64, high: f64| low + (high - low) * t;
                DVec2::new(
                    if meets(&|t| [a, b].map(|u| DVec2::new(u, along(t, c, d)))) {
                        b - a
                    } else {
                        0.0
                    },
                    if meets(&|t| [c, d].map(|v| DVec2::new(along(t, a, b), v))) {
                        d - c
                    } else {
                        0.0
                    },
                )
            }
        }
    }

    /// Brings parameters that went around back to where splines are defined.
    fn wrapped(&self, uv: DVec2, periods: DVec2) -> DVec2 {
        let Some([low, high]) = self.range() else { return uv };
        let wrap = |v: f64, low: f64, high: f64, period: f64| {
            if period > 0.0 && (v < low || v > high) {
                low + (v - low).rem_euclid(period)
            } else {
                v
            }
        };
        DVec2::new(wrap(uv.x, low.x, high.x, periods.x), wrap(uv.y, low.y, high.y, periods.y))
    }

    /// Both directions of the surface, for one unit of each parameter.
    fn ways(&self, uv: DVec2, periods: DVec2) -> [DVec3; 2] {
        let range = self.range();
        [DVec2::X, DVec2::Y].map(|axis| {
            let size = range.map_or(1.0, |[a, b]| (b - a).dot(axis).abs().max(1e-9));
            let step = axis * size * 1e-5;
            let (mut from, mut to) = (uv - step, uv + step);
            if let Some([low, high]) = range
                && periods.dot(axis) == 0.0
            {
                (from, to) = (from.clamp(low, high), to.clamp(low, high));
            }
            let way = self.at(self.wrapped(to, periods)) - self.at(self.wrapped(from, periods));
            way / (to - from).dot(axis).max(1e-300)
        })
    }

    pub fn normal(&self, uv: DVec2, periods: DVec2) -> DVec3 {
        let cross = |uv: DVec2| {
            let [a, b] = self.ways(uv, periods);
            let n = a.cross(b);
            let (a, b) = (a.length(), b.length());
            // Where one direction has no length but for rounding, the other side of the surface
            // could seem to be up.
            let is_pole = a.min(b) < 1e-7 * a.max(b);
            (!is_pole && n.length() > 1e-9 * a * b).then(|| n.normalize())
        };
        if let Some(n) = cross(uv) {
            return n;
        }
        // At poles, the normal is that of places close by.
        let middle = self.range().map_or(DVec2::ZERO, |[a, b]| (a + b) / 2.0);
        cross(uv + (middle - uv) * 1e-3 * DVec2::Y)
            .or_else(|| cross(uv + (middle - uv) * 1e-3 * DVec2::X))
            .unwrap_or(DVec3::Z)
    }

    /// The parameters of a place on the surface. `None` in the first means that every value is
    /// right, as at the pole of a ball.
    fn find(&self, p: DVec3, near: Option<DVec2>, periods: DVec2) -> (Option<f64>, f64) {
        let turned = |q: DVec3, size: f64| {
            (q.truncate().length() > 1e-7 * size.abs().max(1e-9)).then(|| q.y.atan2(q.x))
        };
        match self {
            Self::Plane { place } => {
                let q = place.inverse().transform_point3(p);
                (Some(q.x), q.y)
            }
            Self::Cylinder { place, radius } => {
                let q = place.inverse().transform_point3(p);
                (turned(q, *radius), q.z)
            }
            Self::Cone { place, radius, slope } => {
                let q = place.inverse().transform_point3(p);
                (turned(q, radius.abs() + (q.z * slope).abs()), q.z)
            }
            Self::Sphere { place, radius } => {
                let q = place.inverse().transform_point3(p);
                (turned(q, *radius), (q.z / q.length().max(1e-300)).clamp(-1.0, 1.0).asin())
            }
            Self::Torus { place, major, .. } => {
                let q = place.inverse().transform_point3(p);
                (turned(q, *major), q.z.atan2(q.truncate().length() - major))
            }
            _ => {
                let uv = self.search(p, near, periods);
                let [a, b] = self.ways(uv, periods);
                let is_pole = a.length() < 1e-6 * b.length();
                ((!is_pole).then_some(uv.x), uv.y)
            }
        }
    }

    fn search(&self, p: DVec3, near: Option<DVec2>, periods: DVec2) -> DVec2 {
        let [low, high] = self.range().unwrap_or([DVec2::splat(-1.0), DVec2::ONE]);
        let is_open = self.range().is_none();
        let miss = |uv: DVec2| self.at(uv).distance_squared(p);
        let newton = |mut uv: DVec2| {
            let mut best = miss(uv);
            for _ in 0..30 {
                let [a, b] = self.ways(uv, periods);
                let away = p - self.at(uv);
                let (aa, ab, bb) = (a.dot(a), a.dot(b), b.dot(b));
                let det = aa * bb - ab * ab;
                if det.abs() < 1e-24 * (aa * bb).max(1e-300) {
                    break;
                }
                let (ra, rb) = (a.dot(away), b.dot(away));
                let mut step = DVec2::new(ra * bb - rb * ab, rb * aa - ra * ab) / det;
                let mut moved = false;
                for _ in 0..12 {
                    let mut new = uv + step;
                    if !is_open {
                        new = self.wrapped(new, periods).clamp(low, high);
                    }
                    let d = miss(new);
                    if d < best {
                        (uv, best, moved) = (new, d, true);
                        break;
                    }
                    step *= 0.5;
                }
                if !moved {
                    break;
                }
            }
            (best, uv)
        };
        let size = 1.0 + p.length();
        if let Some(near) = near {
            let (d, uv) = newton(self.wrapped(near, periods));
            if d.sqrt() < 1e-7 * size {
                return uv;
            }
        }
        let mut starts: Vec<(f64, DVec2)> = Vec::new();
        let stops = |k: &Knots| {
            let breaks = k.breaks();
            let n = (24 / breaks.len().max(1)).max(3);
            let mut out = Vec::new();
            for b in breaks.windows(2) {
                out.extend((0..n).map(|i| b[0] + (b[1] - b[0]) * i as f64 / n as f64));
            }
            out.extend(breaks.last());
            // Large surfaces have so many pieces that these alone are dense.
            let skip = out.len().div_ceil(200);
            out.into_iter().step_by(skip).collect::<Vec<f64>>()
        };
        let even = |a: f64, b: f64| {
            (0..=24).map(|i| a + (b - a) * f64::from(i) / 24.0).collect::<Vec<f64>>()
        };
        let (us, vs) = match self {
            Self::Spline { u, v, .. } => (stops(u), stops(v)),
            _ => (even(low.x, high.x), even(low.y, high.y)),
        };
        for &u in &us {
            for &v in &vs {
                let uv = DVec2::new(u, v);
                starts.push((miss(uv), uv));
            }
        }
        starts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best = (f64::INFINITY, low);
        for (_, uv) in starts.into_iter().take(4) {
            let found = newton(uv);
            if found.0 < best.0 {
                best = found;
            }
            if best.0.sqrt() < 1e-7 * size {
                break;
            }
        }
        best.1
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Face {
    pub surface: Arc<Surface>,
    /// Points around the face and its holes, the first not repeated. None means all of a
    /// surface that ends by itself.
    pub loops: Vec<Vec<DVec3>>,
    /// Whether the outside is where the normal of the surface points.
    pub is_forward: bool,
    /// sRGB.
    pub color: Option<[f32; 3]>,
}

impl Face {
    /// The face somewhere else, or in another size.
    pub fn moved(self, by: DAffine3) -> Self {
        let mut loops = self.loops;
        loops.iter_mut().flatten().for_each(|p| *p = by.transform_point3(*p));
        // Mirrors turn the normal of the surface, but not what is outside.
        let is_forward = self.is_forward == (by.matrix3.determinant() >= 0.0);
        Self { surface: Arc::new(self.surface.moved(by)), loops, is_forward, ..self }
    }
}

/// Numbers of points, where those closer than about `grid` are the same.
#[derive(Default)]
struct Weld {
    known: HashMap<[i64; 3], u32>,
    grid: f64,
}

impl Weld {
    fn new(grid: f64) -> Self {
        Self { known: HashMap::new(), grid }
    }

    /// The number of the point that is there, or else `new`, which is remembered.
    fn find(&mut self, p: DVec3, new: u32) -> u32 {
        let key = (p / self.grid).round().to_array().map(|v| v as i64);
        // Neighbouring cells hold points that were rounded the other way.
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    let at =
                        [(key[0], x), (key[1], y), (key[2], z)].map(|(k, d)| k.saturating_add(d));
                    if let Some(known) = self.known.get(&at) {
                        return *known;
                    }
                }
            }
        }
        self.known.insert(key, new);
        new
    }
}

/// Corners along the side of the plane that is one point of the surface, up to `u`. They are as
/// dense as those of circles, so that triangles go straight to the point.
fn pole_side(pole: Corner, u: f64) -> impl Iterator<Item = Corner> {
    let count = ((u - pole.uv.x).abs() / TURN).ceil().clamp(1.0, 256.0) as usize;
    (1..=count).map(move |i| {
        let u = pole.uv.x + (u - pole.uv.x) * i as f64 / count as f64;
        Corner { uv: DVec2::new(u, pole.uv.y), ..pole }
    })
}

/// Polygons of faces that share their points.
#[derive(Default)]
pub(crate) struct Builder {
    mesh: Mesh,
    known: Weld,
    colors: Vec<Option<[u32; 3]>>,
    grid: f64,
    pub lost: usize,
}

/// A corner of the triangles of one face.
#[derive(Clone, Copy)]
struct Corner {
    uv: DVec2,
    at: DVec3,
}

impl Builder {
    /// `size` is about how large the solid is.
    pub fn new(size: f64) -> Self {
        let grid = (size * 1e-7).max(1e-12);
        Self { grid, known: Weld::new(grid), ..Self::default() }
    }

    fn point(&mut self, p: DVec3) -> u32 {
        let new = self.mesh.points.len() as u32;
        let found = self.known.find(p, new);
        if found == new {
            self.mesh.points.push(p.as_vec3());
        }
        found
    }

    pub fn add(&mut self, face: &Face) -> Result<(), Error> {
        let color = face.color.map(|c| c.map(f32::to_bits));
        let slot = self.colors.iter().position(|c| *c == color).unwrap_or_else(|| {
            self.colors.push(color);
            self.colors.len() - 1
        });
        let periods = face.surface.periods();
        let before = self.mesh.sizes.len();
        let mut loops = face.loops.clone();
        for l in &mut loops {
            l.dedup_by(|a, b| a.distance(*b) < self.grid);
            while l.len() > 1 && l[0].distance(l[l.len() - 1]) < self.grid {
                l.pop();
            }
        }
        loops.retain(|l| l.len() > 1);
        if let (Surface::Plane { .. }, [outline]) = (&*face.surface, &*loops)
            && (3..=64).contains(&outline.len())
        {
            // Flat faces stay polygons, which are good to edit.
            let corners: Vec<u32> = outline.iter().map(|p| self.point(*p)).collect();
            let normal = face.surface.normal(DVec2::ZERO, periods);
            let normal = if face.is_forward { normal } else { -normal };
            let area = (0..outline.len()).fold(DVec3::ZERO, |sum, i| {
                sum + (outline[i] - outline[0]).cross(outline[(i + 1) % outline.len()] - outline[0])
            });
            if area.length() < self.grid * self.grid {
                return Ok(());
            }
            // Loops are drawn in the wrong direction by some programs.
            let corners =
                if area.dot(normal) < 0.0 { corners.into_iter().rev().collect() } else { corners };
            self.mesh.normals.extend(corners.iter().map(|_| normal.as_vec3()));
            self.mesh.push_face(corners);
        } else {
            match self.cut(face, &loops, periods) {
                Some(triangles) => {
                    for t in triangles {
                        let mut points = t.map(|c| self.point(c.at));
                        if points[0] == points[1]
                            || points[1] == points[2]
                            || points[2] == points[0]
                        {
                            continue;
                        }
                        let mut normals = t.map(|c| face.surface.normal(c.uv, periods));
                        if !face.is_forward {
                            points.reverse();
                            normals.reverse();
                            normals = normals.map(|n| -n);
                        }
                        self.mesh.normals.extend(normals.map(|n| n.as_vec3()));
                        self.mesh.push_face(points);
                    }
                }
                None => self.lost += 1,
            }
        }
        self.mesh.slots.resize(self.mesh.sizes.len(), slot as u32);
        if self.mesh.sizes.len() > MAX_TRIANGLES {
            return Err(Error::Limit("the solids need too many triangles"));
        }
        if self.mesh.sizes.len() == before && !loops.is_empty() {
            self.lost += 1;
        }
        Ok(())
    }

    /// Loops in the plane of the parameters, with whatever goes around closed at a seam.
    fn flatten(
        &self,
        face: &Face,
        loops: &[Vec<DVec3>],
        periods: DVec2,
    ) -> Option<Vec<Vec<Corner>>> {
        let surface = &face.surface;
        let unwrap = |v: f64, near: f64, period: f64| {
            if period > 0.0 { v + ((near - v) / period).round() * period } else { v }
        };
        let mut closed: Vec<Vec<Corner>> = Vec::new();
        let mut around: Vec<(Vec<Corner>, DVec2)> = Vec::new();
        for points in loops {
            // Begin where the first parameter is known.
            let start = points.iter().position(|p| surface.find(*p, None, periods).0.is_some())?;
            let mut out: Vec<Corner> = Vec::with_capacity(points.len() + 2);
            let mut pole: Option<Corner> = None;
            for at in points[start..].iter().chain(&points[..=start]) {
                let last = out.last().copied();
                let (u, v) = surface.find(*at, last.map(|l| l.uv), periods);
                let v = last.map_or(v, |l| unwrap(v, l.uv.y, periods.y));
                let Some(u) = u else {
                    let uv = DVec2::new(last?.uv.x, v);
                    out.push(Corner { uv, at: *at });
                    pole = Some(Corner { uv, at: *at });
                    continue;
                };
                let mut u = last.map_or(u, |l| unwrap(u, l.uv.x, periods.x));
                if let Some(p) = pole.take() {
                    // The pole is a whole side of the plane. The face is on the left of the
                    // outline, which says in which direction to follow that side.
                    let is_left = (p.uv.y > v) == face.is_forward;
                    if periods.x > 0.0 {
                        let gap = periods.x * 1e-6;
                        let turn = (if is_left { p.uv.x - u } else { u - p.uv.x } - gap)
                            .rem_euclid(periods.x)
                            + gap;
                        u = if is_left { p.uv.x - turn } else { p.uv.x + turn };
                    }
                    out.extend(pole_side(p, u));
                }
                out.push(Corner { uv: DVec2::new(u, v), at: *at });
            }
            let last = out.pop()?;
            let gone = last.uv - out[0].uv;
            let turns = |d: f64, period: f64| {
                if period > 0.0 { (d / period).round() * period } else { 0.0 }
            };
            let turns = DVec2::new(turns(gone.x, periods.x), turns(gone.y, periods.y));
            if turns == DVec2::ZERO {
                closed.push(out);
            } else {
                out.push(Corner { uv: out[0].uv + turns, at: out[0].at });
                around.push((out, turns));
            }
        }
        if loops.is_empty() {
            let [low, high] = surface.range()?;
            let steps = |a: f64, b: f64, is_u: bool| {
                let count = if matches!(
                    **surface,
                    Surface::Sphere { .. } | Surface::Torus { .. } | Surface::Revolution { .. }
                ) && (is_u || !matches!(**surface, Surface::Revolution { .. }))
                {
                    ((b - a) / TURN).ceil().max(1.0) as usize
                } else {
                    32
                };
                (0..count).map(move |i| a + (b - a) * i as f64 / count as f64).collect::<Vec<_>>()
            };
            let (us, vs) = (steps(low.x, high.x, true), steps(low.y, high.y, false));
            let mut out: Vec<DVec2> = us.iter().map(|&u| DVec2::new(u, low.y)).collect();
            out.extend(vs.iter().map(|&v| DVec2::new(high.x, v)));
            out.extend(us.iter().map(|&u| DVec2::new(low.x + high.x - u, high.y)));
            out.extend(vs.iter().map(|&v| DVec2::new(low.x, low.y + high.y - v)));
            let corner = |uv| Corner { uv, at: surface.at(uv) };
            closed.push(out.into_iter().map(corner).collect());
        }
        // Rings around the surface are joined in pairs, or end at a pole.
        while let Some((mut a, turn)) = around.pop() {
            let other =
                around.iter().position(|(_, t)| (*t + turn).length() < 1e-6 * turn.length());
            if let Some(other) = other {
                let (b, _) = around.swap_remove(other);
                // Start the second where the first ends.
                let end = a[a.len() - 1].uv;
                let main = |v: DVec2| if turn.x != 0.0 { v.x } else { v.y };
                let mut ring = b[..b.len() - 1].to_vec();
                let gap = |c: &Corner| {
                    let d = main(c.uv - end) / main(turn);
                    (d - d.round()).abs()
                };
                let first =
                    (0..ring.len()).min_by(|&i, &j| gap(&ring[i]).total_cmp(&gap(&ring[j])))?;
                for c in &mut ring[..first] {
                    c.uv -= turn;
                }
                ring.rotate_left(first);
                let shift = turn * (main(end - ring[0].uv) / main(turn)).round();
                ring.iter_mut().for_each(|c| c.uv += shift);
                ring.push(Corner { uv: ring[0].uv - turn, at: ring[0].at });
                a.extend(ring);
                closed.push(a);
            } else {
                if turn.x == 0.0 {
                    return None;
                }
                // What is on the left of the loop belongs to the face.
                let is_up = (turn.x > 0.0) == face.is_forward;
                let v = match &**surface {
                    Surface::Sphere { .. } => {
                        if is_up {
                            PI / 2.0
                        } else {
                            -PI / 2.0
                        }
                    }
                    Surface::Cone { radius, slope, .. } if *slope != 0.0 => -radius / slope,
                    _ => {
                        let [low, high] = surface.range()?;
                        if is_up { high.y } else { low.y }
                    }
                };
                let (from, to) = (a[0].uv.x, a[a.len() - 1].uv.x);
                let at = surface.at(DVec2::new(from, v));
                let pole = Corner { uv: DVec2::new(to, v), at };
                a.push(pole);
                a.extend(pole_side(pole, from));
                closed.push(a);
            }
        }
        Some(closed)
    }

    fn cut(&self, face: &Face, loops: &[Vec<DVec3>], periods: DVec2) -> Option<Vec<[Corner; 3]>> {
        let surface = &face.surface;
        let mut loops = self.flatten(face, loops, periods)?;
        let area = |l: &[Corner]| {
            (0..l.len()).map(|i| l[i].uv.perp_dot(l[(i + 1) % l.len()].uv)).sum::<f64>() / 2.0
        };
        // Lengths in the plane should be about those on the surface.
        let middle = loops.iter().flatten().map(|c| c.uv).sum::<DVec2>()
            / loops.iter().map(Vec::len).sum::<usize>().max(1) as f64;
        let mut scale = DVec2::ONE;
        for uv in loops.iter().flatten().step_by(7).map(|c| c.uv).chain([middle]) {
            let [a, b] = surface.ways(uv, periods);
            scale = scale.max(DVec2::new(a.length(), b.length()));
        }
        let largest = (0..loops.len())
            .max_by(|&a, &b| area(&loops[a]).abs().total_cmp(&area(&loops[b]).abs()))?;
        let outline = loops.swap_remove(largest);
        // Holes of surfaces that go around can be a whole turn away.
        let center = |l: &[Corner]| l.iter().map(|c| c.uv).sum::<DVec2>() / l.len() as f64;
        let at = center(&outline);
        for hole in &mut loops {
            let away = at - center(hole);
            let shift = |d: f64, p: f64| if p > 0.0 { (d / p).round() * p } else { 0.0 };
            let by = DVec2::new(shift(away.x, periods.x), shift(away.y, periods.y));
            hole.iter_mut().for_each(|c| c.uv += by);
        }
        let mut corners: Vec<Corner> = Vec::new();
        let mut add = |mut l: Vec<Corner>, is_left: bool| {
            if (area(&l) > 0.0) != is_left {
                l.reverse();
            }
            let first = corners.len();
            corners.extend(l);
            (first..corners.len()).collect::<Vec<usize>>()
        };
        let outline = add(outline, true);
        let holes: Vec<Vec<usize>> =
            loops.into_iter().filter(|l| l.len() > 2).map(|l| add(l, false)).collect();
        let flat: Vec<DVec2> = corners.iter().map(|c| c.uv * scale).collect();
        let ring = polygon::bridge(&flat, outline, holes);
        let mut triangles = polygon::cut(&flat, ring);
        if triangles.is_empty() {
            return None;
        }
        let mut flat = flat;
        relax(&flat, &mut triangles);
        if !matches!(**surface, Surface::Plane { .. }) {
            self.refine(surface, periods, scale, &mut corners, &mut flat, &mut triangles);
        }
        Some(triangles.into_iter().map(|t| t.map(|i| corners[i])).collect())
    }

    /// Splits edges inside of the face until the triangles follow the surface. Both triangles at
    /// an edge do the same, so there are no gaps.
    fn refine(
        &self,
        surface: &Surface,
        periods: DVec2,
        scale: DVec2,
        corners: &mut Vec<Corner>,
        flat: &mut Vec<DVec2>,
        triangles: &mut Vec<[usize; 3]>,
    ) {
        let mut normals: Vec<DVec3> =
            corners.iter().map(|c| surface.normal(c.uv, periods)).collect();
        for _ in 0..10 {
            let mut uses: HashMap<[usize; 2], u32> = HashMap::new();
            for t in triangles.iter() {
                for i in 0..3 {
                    *uses.entry(edge(t[i], t[(i + 1) % 3])).or_default() += 1;
                }
            }
            let mut split: BTreeMap<[usize; 2], usize> = BTreeMap::new();
            let mut inner: Vec<[usize; 2]> =
                uses.into_iter().filter(|(_, n)| *n == 2).map(|(e, _)| e).collect();
            inner.sort_unstable();
            for e in inner {
                let [a, b] = e.map(|i| corners[i]);
                let uv = (a.uv + b.uv) / 2.0;
                let normal = surface.normal(uv, periods);
                let turn =
                    normals[e[0]].angle_between(normal) + normal.angle_between(normals[e[1]]);
                if turn > TURN * 1.5 && a.at.distance(b.at) > self.grid * 3000.0
                    || (turn > TURN * 1.5 && a.uv.distance(b.uv) > 1.0)
                {
                    let at = surface.at(surface.wrapped(uv, periods));
                    split.insert(e, corners.len());
                    corners.push(Corner { uv, at });
                    flat.push(uv * scale);
                    normals.push(normal);
                }
            }
            if split.is_empty() || triangles.len() > MAX_FACE {
                break;
            }
            let mut out = Vec::with_capacity(triangles.len() * 2);
            for t in triangles.iter() {
                let mid = [0, 1, 2].map(|i| split.get(&edge(t[i], t[(i + 1) % 3])).copied());
                match mid.iter().flatten().count() {
                    0 => out.push(*t),
                    3 => {
                        let [a, b, c] = mid.map(|m| m.unwrap_or(0));
                        out.extend([[t[0], a, c], [a, t[1], b], [c, b, t[2]], [a, b, c]]);
                    }
                    1 => {
                        let i = mid.iter().position(Option::is_some).unwrap_or(0);
                        let (m, a, b, c) =
                            (mid[i].unwrap_or(0), t[i], t[(i + 1) % 3], t[(i + 2) % 3]);
                        out.extend([[a, m, c], [m, b, c]]);
                    }
                    _ => {
                        // The edge that stays whole comes first.
                        let i = mid.iter().position(Option::is_none).unwrap_or(0);
                        let (a, b, c) = (t[i], t[(i + 1) % 3], t[(i + 2) % 3]);
                        let (m, n) = (mid[(i + 1) % 3].unwrap_or(0), mid[(i + 2) % 3].unwrap_or(0));
                        out.extend([[a, b, m], [a, m, n], [n, m, c]]);
                    }
                }
            }
            *triangles = out;
            relax(flat, triangles);
        }
    }

    pub fn finish(self) -> (Mesh, Vec<Option<[f32; 3]>>) {
        let colors = self.colors.iter().map(|c| c.map(|c| c.map(f32::from_bits))).collect();
        let mut mesh = self.mesh;
        if self.colors.len() < 2 {
            mesh.slots.clear();
        }
        (mesh, colors)
    }
}

fn edge(a: usize, b: usize) -> [usize; 2] {
    [a.min(b), a.max(b)]
}

/// Turns edges between two triangles where that makes them less thin.
fn relax(points: &[DVec2], triangles: &mut [[usize; 3]]) {
    let mut at: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (i, t) in triangles.iter().enumerate() {
        for k in 0..3 {
            at.entry(edge(t[k], t[(k + 1) % 3])).or_default().push(i);
        }
    }
    let mut open: VecDeque<[usize; 2]> =
        at.iter().filter(|(_, t)| t.len() == 2).map(|(e, _)| *e).collect();
    open.make_contiguous().sort_unstable();
    let mut waiting: HashSet<[usize; 2]> = open.iter().copied().collect();
    let mut budget = triangles.len() * 20;
    while let Some(e) = open.pop_front() {
        waiting.remove(&e);
        if budget == 0 {
            break;
        }
        budget -= 1;
        let Some(&[s, t]) = at.get(&e).map(Vec::as_slice).and_then(|v| v.first_chunk::<2>()) else {
            continue;
        };
        let apex = |t: [usize; 3]| t.into_iter().find(|v| !e.contains(v));
        let (Some(c), Some(d)) = (apex(triangles[s]), apex(triangles[t])) else { continue };
        if c == d || at.contains_key(&edge(c, d)) {
            continue;
        }
        // Keep the directions: `a` to `b` is how the first triangle goes.
        let i = triangles[s].iter().position(|v| *v == c).unwrap_or(0);
        let (a, b) = (triangles[s][(i + 1) % 3], triangles[s][(i + 2) % 3]);
        let area =
            |x: usize, y: usize, z: usize| (points[y] - points[x]).perp_dot(points[z] - points[x]);
        if area(c, a, d) <= 0.0 || area(c, d, b) <= 0.0 {
            continue;
        }
        let angle = |x: usize, y: usize, z: usize| {
            let (p, q) = (points[y] - points[x], points[z] - points[x]);
            p.perp_dot(q).abs().atan2(p.dot(q))
        };
        if angle(c, a, b) + angle(d, a, b) <= PI + 1e-9 {
            continue;
        }
        triangles[s] = [c, a, d];
        triangles[t] = [c, d, b];
        at.remove(&e);
        at.insert(edge(c, d), vec![s, t]);
        let mut hand_over = |e: [usize; 2], from: usize, to: usize| {
            if let Some(v) = at.get_mut(&e) {
                v.iter_mut().filter(|t| **t == from).for_each(|t| *t = to);
            }
        };
        // The first keeps c-a and gets a-d, the second gets b-c and keeps d-b.
        hand_over(edge(a, d), t, s);
        hand_over(edge(b, c), s, t);
        for e in [edge(a, d), edge(b, c), edge(c, a), edge(d, b)] {
            if at.get(&e).is_some_and(|t| t.len() == 2) && waiting.insert(e) {
                open.push_back(e);
            }
        }
    }
}

/// Turns faces around until neighbours look to the same side, and closed parts outwards. Surfaces
/// that do not belong to a solid do not say where outside is.
fn agree(mesh: &mut Mesh) {
    let ranges: Vec<std::ops::Range<usize>> = mesh.faces().collect();
    let mut at: HashMap<[u32; 2], Vec<(usize, bool)>> = HashMap::new();
    for (f, range) in ranges.iter().enumerate() {
        let c = &mesh.corners[range.clone()];
        for i in 0..c.len() {
            let (a, b) = (c[i], c[(i + 1) % c.len()]);
            at.entry([a.min(b), a.max(b)]).or_default().push((f, a < b));
        }
    }
    let mut is_turned: Vec<Option<bool>> = vec![None; ranges.len()];
    for first in 0..ranges.len() {
        if is_turned[first].is_some() {
            continue;
        }
        is_turned[first] = Some(false);
        let (mut part, mut next, mut is_closed) = (vec![first], 0, true);
        while next < part.len() {
            let f = part[next];
            next += 1;
            let own = is_turned[f] == Some(true);
            let c = &mesh.corners[ranges[f].clone()];
            for i in 0..c.len() {
                let (a, b) = (c[i], c[(i + 1) % c.len()]);
                let Some(&[s, t]) = at
                    .get(&[a.min(b), a.max(b)])
                    .map(Vec::as_slice)
                    .and_then(|v| if v.len() == 2 { v.first_chunk::<2>() } else { None })
                else {
                    is_closed = false;
                    continue;
                };
                let (other, way) = if s.0 == f { t } else { s };
                if is_turned[other].is_none() {
                    is_turned[other] = Some(own != (way == (a < b)));
                    part.push(other);
                }
            }
        }
        let is_wrong = if is_closed {
            let origin = mesh.points[mesh.corners[ranges[first].start] as usize].as_dvec3();
            let mut volume = 0.0;
            for &f in &part {
                let c = &mesh.corners[ranges[f].clone()];
                let p = |i: usize| mesh.points[c[i] as usize].as_dvec3() - origin;
                let own: f64 = (1..c.len() - 1).map(|i| p(0).dot(p(i).cross(p(i + 1)))).sum();
                volume += if is_turned[f] == Some(true) { -own } else { own };
            }
            volume < 0.0
        } else {
            // As few as possible.
            part.iter().filter(|f| is_turned[**f] == Some(true)).count() * 2 > part.len()
        };
        if is_wrong {
            for f in part {
                is_turned[f] = is_turned[f].map(|t| !t);
            }
        }
    }
    for (range, _) in ranges.into_iter().zip(is_turned).filter(|(_, t)| *t == Some(true)) {
        mesh.corners[range.clone()].reverse();
        mesh.normals[range.clone()].reverse();
        mesh.normals[range].iter_mut().for_each(|n| *n = -*n);
    }
}

/// Makes a mesh of the faces of a solid, or of a sheet of surfaces that do not know where outside
/// is. Returns how many could not be made.
pub(crate) fn solid(
    model: &mut Model,
    name: &str,
    parent: Option<usize>,
    faces: &[Face],
    usual: Option<[f32; 3]>,
    is_sheet: bool,
) -> Result<usize, Error> {
    let all = || faces.iter().flat_map(|f| f.loops.iter().flatten());
    let low = all().fold(DVec3::INFINITY, |m, p| m.min(*p));
    let high = all().fold(DVec3::NEG_INFINITY, |m, p| m.max(*p));
    let size = if low.is_finite() && high.is_finite() { (high - low).length() } else { 1.0 };
    let mut builder = Builder::new(size);
    for face in faces {
        builder.add(face)?;
    }
    let lost = builder.lost;
    let (mut mesh, colors) = builder.finish();
    if is_sheet {
        agree(&mut mesh);
    }
    if mesh.sizes.is_empty() {
        return Ok(lost.max(1));
    }
    let materials = colors.into_iter().map(|c| c.or(usual).map(|c| material(model, c))).collect();
    let mut node = Node::new(name, parent);
    (node.mesh, node.materials) = (Some(Arc::new(mesh)), materials);
    model.nodes.push(node);
    Ok(lost)
}

fn material(model: &mut Model, color: [f32; 3]) -> usize {
    let base_color = Vec3::from_array(color.map(|c| decode_srgb(c.clamp(0.0, 1.0))));
    let values = GlbMaterial { base_color, ..GlbMaterial::default() };
    if let Some(known) = model.materials.iter().position(|m| m.values == values) {
        return known;
    }
    let name = format!("Color {}", model.materials.len() + 1);
    model.materials.push(Material { name, values });
    model.materials.len() - 1
}

/// A place with Z along the axis, and X as near to the other direction as possible.
pub(crate) fn placement(origin: DVec3, axis: Option<DVec3>, x: Option<DVec3>) -> DAffine3 {
    let z = axis.and_then(DVec3::try_normalize).unwrap_or(DVec3::Z);
    let x = x.unwrap_or(DVec3::X);
    let x = (x - z * x.dot(z)).try_normalize().filter(|x| x.dot(z).abs() < 1e-6);
    let x = x.unwrap_or_else(|| z.any_orthonormal_vector());
    DAffine3 { matrix3: DMat3::from_cols(x, z.cross(x), z), translation: origin }
}

/// A mesh as flat faces with shared edges, for writing.
pub(crate) struct Facets {
    pub name: String,
    pub points: Vec<DVec3>,
    pub faces: Vec<Facet>,
    pub edges: Vec<[usize; 2]>,
    /// Whether every edge has two faces that go along it in different directions.
    pub is_closed: bool,
    pub color: [f32; 3],
}

pub(crate) struct Facet {
    /// Edges, and whether the face goes along them from the first to the second point.
    pub edges: Vec<(usize, bool)>,
    pub corners: Vec<usize>,
    pub normal: DVec3,
}

/// All meshes where they are shown, in millimetres with Z up.
pub(crate) fn facets(model: &Model) -> Result<Vec<Facets>, Error> {
    let mut out = Vec::new();
    for shown in model.shown_meshes() {
        let mesh = &shown.mesh;
        // Points at the same place are one, or faces would not share edges. Those at the seams of
        // round shapes differ in their last digits.
        let low = mesh.points.iter().fold(Vec3::INFINITY, |m, p| m.min(*p));
        let high = mesh.points.iter().fold(Vec3::NEG_INFINITY, |m, p| m.max(*p));
        let far = low.abs().max(high.abs()).max_element();
        let mut known = Weld::new((f64::from(far) * 1e-6).max(1e-12));
        let mut points: Vec<DVec3> = Vec::new();
        let mut number: Vec<usize> = Vec::with_capacity(mesh.points.len());
        for p in &mesh.points {
            let p = p.as_dvec3();
            let new = points.len() as u32;
            let found = known.find(p, new);
            if found == new {
                points.push(DVec3::new(p.x, -p.z, p.y) * 1000.0);
            }
            number.push(found as usize);
        }
        let mut polygons: Vec<Vec<usize>> = Vec::new();
        for range in mesh.faces() {
            let corners: Vec<usize> =
                mesh.corners[range].iter().map(|&c| number[c as usize]).collect();
            if normal_of(&points, &corners).is_some_and(|(_, is_flat)| is_flat) {
                polygons.push(corners);
                continue;
            }
            let flat: Vec<Vec3> = corners.iter().map(|&c| points[c].as_vec3()).collect();
            polygons.extend(
                polygon::triangulate(&flat).into_iter().map(|t| t.map(|i| corners[i]).to_vec()),
            );
        }
        // Welding can leave two triangles back to back, which enclose nothing.
        let mut sides: HashMap<Vec<usize>, i32> = HashMap::new();
        let side = |c: &[usize]| {
            let first = (0..c.len()).min_by_key(|&i| c[i]).unwrap_or(0);
            let mut sorted = c.to_vec();
            sorted.sort_unstable();
            (sorted, if c[(first + 1) % c.len()] < c[(first + 2) % c.len()] { 1 } else { -1 })
        };
        for (sorted, way) in polygons.iter().filter(|p| p.len() == 3).map(|p| side(p)) {
            *sides.entry(sorted).or_default() += way;
        }
        polygons.retain(|p| {
            if p.len() != 3 {
                return true;
            }
            let (sorted, way) = side(p);
            let Some(left) = sides.get_mut(&sorted).filter(|n| **n * way > 0) else {
                return false;
            };
            *left -= way;
            true
        });
        let mut edges: Vec<[usize; 2]> = Vec::new();
        let mut edge_of: HashMap<[usize; 2], usize> = HashMap::new();
        let mut uses: Vec<[u32; 2]> = Vec::new();
        let mut faces = Vec::new();
        for corners in polygons {
            let Some((normal, _)) = normal_of(&points, &corners) else { continue };
            let around = (0..corners.len()).map(|i| {
                let (a, b) = (corners[i], corners[(i + 1) % corners.len()]);
                let known = *edge_of.entry(edge(a, b)).or_insert_with(|| {
                    edges.push([a, b]);
                    uses.push([0; 2]);
                    edges.len() - 1
                });
                let is_forward = edges[known][0] == a;
                uses[known][usize::from(is_forward)] += 1;
                (known, is_forward)
            });
            faces.push(Facet { edges: around.collect(), corners, normal });
        }
        if faces.is_empty() {
            continue;
        }
        let values = shown.materials.first().copied().flatten().map(|m| &model.materials[m].values);
        let color = values.map_or(Vec3::splat(0.8), |v| v.base_color);
        out.push(Facets {
            name: model.nodes[shown.node].name.clone(),
            points,
            faces,
            edges,
            is_closed: uses.iter().all(|u| *u == [1, 1]),
            color: color.to_array().map(encode_srgb),
        });
    }
    if out.is_empty() { Err(Error::Empty) } else { Ok(out) }
}

/// The normal of a polygon, and whether all points are in its plane.
fn normal_of(points: &[DVec3], corners: &[usize]) -> Option<(DVec3, bool)> {
    let distinct: HashSet<&usize> = corners.iter().collect();
    if corners.len() < 3 || distinct.len() != corners.len() {
        return None;
    }
    let first = points[corners[0]];
    let sum = (1..corners.len() - 1).fold(DVec3::ZERO, |sum, i| {
        sum + (points[corners[i]] - first).cross(points[corners[i + 1]] - first)
    });
    let normal = sum.try_normalize()?;
    let size = corners.iter().map(|&c| points[c].distance(first)).fold(0.0, f64::max);
    let off = corners.iter().map(|&c| (points[c] - first).dot(normal).abs()).fold(0.0, f64::max);
    Some((normal, off <= size * 1e-5))
}
