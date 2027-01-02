//! Automatic weights: heat flows from each bone into the surface near it and spreads there
//! (Baran and Popović 2007, "Automatic Rigging and Animation of 3D Characters").

use aether_asset::rig::{PointWeights, Rig};
use glam::{DVec3, Vec3};

use crate::mesh::*;
use crate::render_mesh::RenderMesh;
use crate::sculpt::Bvh;

/// What each bone of a rig spans while it rests: lines to its children, or for the last of a
/// chain a line half as long as the one that leads to it.
pub fn bone_lines(rig: &Rig) -> Vec<Vec<[Vec3; 2]>> {
    let at: Vec<Vec3> = rig.rest_places().iter().map(|p| p.translation.into()).collect();
    let mut lines = vec![Vec::new(); rig.bones.len()];
    for (bone, &end) in rig.bones.iter().zip(&at) {
        if let Some(parent) = bone.parent {
            lines[usize::from(parent)].push([at[usize::from(parent)], end]);
        }
    }
    for ((lines, bone), &start) in lines.iter_mut().zip(&rig.bones).zip(&at) {
        if lines.is_empty() {
            let along = bone.parent.map_or(Vec3::ZERO, |p| start - at[usize::from(p)]);
            lines.push([start, start + along * 0.5]);
        }
    }
    lines
}

/// The nearest point of a line.
pub(super) fn nearest([a, b]: [Vec3; 2], p: Vec3) -> Vec3 {
    let along = b - a;
    let length = along.length_squared();
    if length == 0.0 { a } else { a + along * ((p - a).dot(along) / length).clamp(0.0, 1.0) }
}

/// A symmetric matrix whose rows add up to zero, without its diagonal.
struct Links {
    starts: Vec<u32>,
    to: Vec<(u32, f64)>,
}

/// How well heat flows between neighbours (cotangent weights), and the area around each vertex.
fn conduct(positions: &[Vec3], indices: &[u32]) -> (Links, Vec<f64>) {
    let mut pairs = Vec::with_capacity(indices.len() * 2);
    let mut areas = vec![0.0; positions.len()];
    for corners in indices.as_chunks::<3>().0 {
        let [a, b, c] = corners.map(|i| positions[i as usize].as_dvec3());
        let area = (b - a).cross(c - a).length() / 2.0;
        corners.iter().for_each(|&i| areas[i as usize] += area / 3.0);
        for k in 0..3 {
            let [i, j, apex] = [corners[k], corners[(k + 1) % 3], corners[(k + 2) % 3]];
            let [p, q, r]: [DVec3; 3] = [i, j, apex].map(|i| positions[i as usize].as_dvec3());
            let (u, v) = (p - r, q - r);
            // Wide angles would cool their neighbours, which gives weights below zero.
            let flow = (u.dot(v) / u.cross(v).length().max(1e-12)).clamp(0.0, 1e4) / 2.0;
            pairs.extend([(i, j, flow), (j, i, flow)]);
        }
    }
    pairs.sort_unstable_by_key(|&(i, j, _)| (i, j));
    let mut links = Links { starts: vec![0; positions.len() + 1], to: Vec::new() };
    let mut last = None;
    for (i, j, flow) in pairs {
        if last == Some((i, j))
            && let Some(known) = links.to.last_mut()
        {
            known.1 += flow;
        } else {
            links.to.push((j, flow));
            links.starts[i as usize + 1] += 1;
        }
        last = Some((i, j));
    }
    for i in 0..positions.len() {
        links.starts[i + 1] += links.starts[i];
    }
    (links, areas)
}

impl Links {
    fn of(&self, i: usize) -> &[(u32, f64)] {
        &self.to[self.starts[i] as usize..self.starts[i + 1] as usize]
    }
}

/// Bones that are solved at the same time. They share the matrix, which costs the most to read.
const LANES: usize = 8;
/// Vertices that find their bones in one step of a job.
const VERTICES_AT_ONCE: usize = 256;
/// More rounds than any sane mesh needs.
const MOST_ROUNDS: usize = 200;
/// Temperatures go from 0 to 1. Once none changes by more than this, they are done.
const FINE_ENOUGH: f32 = 2e-4;

type Lanes = [f32; LANES];
/// Smaller numbers do not matter, but processors take long to compute with the smallest.
const NOTHING: f32 = 1e-18;

/// How heat flows between the vertices of a mesh, or between groups of them.
struct Level {
    starts: Vec<u32>,
    to: Vec<(u32, f32)>,
    /// One divided by all that flows out of each vertex.
    inverse: Vec<f32>,
    /// The group of each vertex in the next level.
    groups: Vec<u32>,
}

impl Level {
    fn new(links: &Links, heat: &[f64]) -> Self {
        let out = |i: usize| heat[i] + links.of(i).iter().map(|l| l.1).sum::<f64>();
        let inverse = (0..heat.len()).map(|i| (1.0 / out(i).max(1e-30)) as f32).collect();
        let to = links.to.iter().map(|&(j, flow)| (j, flow as f32)).collect();
        Self { starts: links.starts.clone(), to, inverse, groups: Vec::new() }
    }

    /// `rest = source - A x`
    fn rest(&self, source: &[Lanes], x: &[Lanes], rest: &mut [Lanes]) {
        let rows = source.iter().zip(x).zip(&self.inverse).zip(self.starts.windows(2));
        for (rest, (((source, own), inverse), ends)) in rest.iter_mut().zip(rows) {
            let mut sum = *source;
            for k in 0..LANES {
                sum[k] -= own[k] / inverse;
            }
            for &(j, flow) in &self.to[ends[0] as usize..ends[1] as usize] {
                let other = &x[j as usize];
                for k in 0..LANES {
                    sum[k] += flow * other[k];
                }
            }
            *rest = sum;
        }
    }

    /// Evens out differences between neighbours.
    fn smooth(&self, rest: &[Lanes], x: &mut [Lanes]) {
        for ((x, rest), inverse) in x.iter_mut().zip(rest).zip(&self.inverse) {
            for k in 0..LANES {
                x[k] += 0.7 * inverse * rest[k];
            }
        }
    }
}

/// Joins each vertex with the neighbour that it exchanges the most heat with.
fn pairs(links: &Links, heat: &[f64]) -> (Vec<u32>, usize) {
    let mut groups = vec![u32::MAX; heat.len()];
    let mut count = 0;
    for i in 0..heat.len() {
        if groups[i] != u32::MAX {
            continue;
        }
        let free = links.of(i).iter().filter(|(j, _)| groups[*j as usize] == u32::MAX);
        let nearest = free.filter(|(j, _)| *j as usize != i).max_by(|a, b| a.1.total_cmp(&b.1));
        groups[i] = count;
        if let Some(&(j, flow)) = nearest
            && flow > 0.0
        {
            groups[j as usize] = count;
        }
        count += 1;
    }
    (groups, count as usize)
}

/// The flow between groups is that between their members.
fn join(links: &Links, heat: &[f64], groups: &[u32], count: usize) -> (Links, Vec<f64>) {
    let mut sums = vec![0.0; count];
    let mut members = vec![Vec::new(); count];
    for (i, &group) in groups.iter().enumerate() {
        sums[group as usize] += heat[i];
        members[group as usize].push(i);
    }
    let mut joined = Links { starts: vec![0], to: Vec::with_capacity(links.to.len() / 2) };
    // Where the flow to a group is in the list, if this group has any.
    let mut places = vec![usize::MAX; count];
    for (group, members) in members.iter().enumerate() {
        let start = joined.to.len();
        for &(j, flow) in members.iter().flat_map(|&i| links.of(i)) {
            let other = groups[j as usize];
            if other as usize == group {
                continue;
            }
            let place = &mut places[other as usize];
            if *place == usize::MAX || *place < start {
                *place = joined.to.len();
                joined.to.push((other, 0.0));
            }
            joined.to[*place].1 += flow;
        }
        joined.starts.push(joined.to.len() as u32);
    }
    (joined, sums)
}

/// The mesh and ever coarser groups of its vertices, over which heat gets far in few rounds.
fn levels(mut links: Links, mut heat: Vec<f64>) -> Vec<Level> {
    let mut levels = Vec::new();
    loop {
        let mut level = Level::new(&links, &heat);
        let (first, count) = pairs(&links, &heat);
        let (joined, sums) = join(&links, &heat, &first, count);
        let (second, count) = pairs(&joined, &sums);
        let is_last = heat.len() < 32 || count * 4 > heat.len() * 3;
        if !is_last {
            level.groups = first.iter().map(|&g| second[g as usize]).collect();
        }
        levels.push(level);
        if is_last {
            return levels;
        }
        (links, heat) = join(&joined, &sums, &second, count);
    }
}

/// Memory for one level of a solver.
#[derive(Clone)]
struct Room {
    source: Vec<Lanes>,
    x: Vec<Lanes>,
    rest: Vec<Lanes>,
}

/// Finds roughly which `x` the source of the first level belongs to.
fn guess(levels: &[Level], rooms: &mut [Room]) {
    let ([level, coarser @ ..], [room, others @ ..]) = (levels, rooms) else { return };
    let Room { source, x, rest } = room;
    x.fill([0.0; LANES]);
    level.smooth(source, x);
    let Some(next) = others.first_mut() else {
        for _ in 0..16 {
            level.rest(source, x, rest);
            level.smooth(rest, x);
        }
        return;
    };
    level.rest(source, x, rest);
    next.source.fill([0.0; LANES]);
    for (rest, &group) in rest.iter().zip(&level.groups) {
        let sum = &mut next.source[group as usize];
        for k in 0..LANES {
            sum[k] += rest[k];
        }
    }
    guess(coarser, others);
    for (x, &group) in x.iter_mut().zip(&level.groups) {
        let more = &others[0].x[group as usize];
        for k in 0..LANES {
            // Groups are stiffer than what they stand for.
            x[k] += 1.5 * more[k];
        }
    }
    level.rest(source, x, rest);
    level.smooth(rest, x);
}

fn dot(a: &[Lanes], b: &[Lanes]) -> [f64; LANES] {
    let mut sum = [0.0; LANES];
    // Single precision is enough for some hundred numbers, but not for all.
    for (a, b) in a.chunks(256).zip(b.chunks(256)) {
        let mut part = [0.0f32; LANES];
        for (a, b) in a.iter().zip(b) {
            for k in 0..LANES {
                part[k] += a[k] * b[k];
            }
        }
        for k in 0..LANES {
            sum[k] += f64::from(part[k]);
        }
    }
    sum
}

/// Finds the temperatures at which as much heat comes in as flows on, for some bones at once, by
/// conjugate gradients.
struct Solver {
    bones: Vec<u16>,
    x: Vec<Lanes>,
    way: Vec<Lanes>,
    product: Vec<Lanes>,
    /// The first has what is still missing as its source.
    rooms: Vec<Room>,
    size: [f64; LANES],
    rounds: usize,
}

impl Solver {
    /// `heated` has the vertices that each of the bones heats, and how strongly.
    fn new(levels: &[Level], heated: Vec<(u16, Vec<(u32, f64)>)>) -> Self {
        let room = |level: &Level| {
            let empty = vec![[0.0; LANES]; level.inverse.len()];
            Room { source: empty.clone(), x: empty.clone(), rest: empty }
        };
        let mut rooms: Vec<Room> = levels.iter().map(room).collect();
        for (k, (_, heated)) in heated.iter().enumerate() {
            for &(i, heat) in heated {
                rooms[0].source[i as usize][k] = heat as f32;
            }
        }
        let empty = rooms[0].x.clone();
        let bones = heated.iter().map(|h| h.0).collect();
        let (way, product) = (empty.clone(), empty.clone());
        Self { bones, x: empty, way, product, rooms, size: [0.0; LANES], rounds: 0 }
    }

    /// Comes a step closer. Returns true once the temperatures stay as they are.
    fn advance(&mut self, levels: &[Level]) -> bool {
        guess(levels, &mut self.rooms);
        let Self { x, way, product, rooms, size, .. } = self;
        let Room { source: missing, x: guessed, .. } = &mut rooms[0];
        let next = dot(missing, guessed);
        let share = |a: f64, b: f64| if a > 0.0 && b > 0.0 { (a / b) as f32 } else { 0.0 };
        let turn: Lanes = std::array::from_fn(|k| share(next[k], size[k]));
        *size = next;
        for (way, guessed) in way.iter_mut().zip(guessed.iter()) {
            for k in 0..LANES {
                let sum = guessed[k] + way[k] * turn[k];
                way[k] = if sum.abs() < NOTHING { 0.0 } else { sum };
            }
        }
        // The other way round, as it is subtracted from nothing.
        guessed.fill([0.0; LANES]);
        levels[0].rest(guessed, way, product);
        let slope = dot(way, product);
        let step: Lanes = std::array::from_fn(|k| share(next[k], -slope[k]));
        let mut change = 0.0f32;
        let parts = x.iter_mut().zip(missing).zip(way.iter().zip(product.iter()));
        for ((x, missing), (way, product)) in parts {
            for k in 0..LANES {
                let more = step[k] * way[k];
                x[k] += more;
                change = change.max(more.abs());
                let left = missing[k] + step[k] * product[k];
                missing[k] = if left.abs() < NOTHING { 0.0 } else { left };
            }
        }
        self.rounds += 1;
        change < FINE_ENOUGH || self.rounds == MOST_ROUNDS
    }
}

enum Stage {
    Conduct,
    Surround,
    /// Vertices from this one on still have to find their bones.
    Look(usize),
    Prepare,
    Solve(Option<Box<Solver>>),
    Done,
}

/// Works out automatic weights in many short steps, so that nothing has to wait for them. Can be
/// sent to another thread.
pub struct WeightJob {
    bones: Vec<Vec<[Vec3; 2]>>,
    positions: Vec<Vec3>,
    indices: Vec<u32>,
    size: f32,
    links: Links,
    areas: Vec<f64>,
    surface: Option<Bvh>,
    /// For each bone, the vertices that it heats and how strongly.
    heated: Vec<Vec<(u32, f64)>>,
    /// How strongly each vertex is heated.
    heat: Vec<f64>,
    levels: Vec<Level>,
    /// Bones that heat something and are not solved yet.
    waiting: Vec<(u16, Vec<(u32, f64)>)>,
    influences: Vec<Vec<(u16, f32)>>,
    near: Vec<(f32, u16, Vec3)>,
    stage: Stage,
    /// Pieces of work that are done, out of about how many.
    done: usize,
    all: usize,
}

impl WeightJob {
    /// `bones` are the lines that each bone spans, in the space of the mesh.
    pub fn new(mesh: &BMesh, bones: Vec<Vec<[Vec3; 2]>>) -> Self {
        let positions: Vec<Vec3> = mesh.verts.values().map(|v| v.position).collect();
        let mut numbers = slotmap::SecondaryMap::with_capacity(positions.len());
        for (i, v) in mesh.verts.keys().enumerate() {
            numbers.insert(v, i as u32);
        }
        let triangles = RenderMesh::new(mesh);
        let indices: Vec<u32> =
            triangles.indices.iter().map(|&i| numbers[triangles.sources[i as usize]]).collect();
        let (min, max) = positions
            .iter()
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
        let all = positions.len().div_ceil(VERTICES_AT_ONCE) + bones.len().div_ceil(LANES) * 25;
        Self {
            size: (max - min).length().max(1e-6),
            links: Links { starts: Vec::new(), to: Vec::new() },
            areas: Vec::new(),
            surface: None,
            heated: vec![Vec::new(); bones.len()],
            heat: vec![0.0; positions.len()],
            levels: Vec::new(),
            waiting: Vec::new(),
            influences: vec![Vec::new(); positions.len()],
            near: Vec::with_capacity(bones.len()),
            stage: Stage::Conduct,
            done: 0,
            all,
            bones,
            positions,
            indices,
        }
    }

    /// Does the next piece of work. Returns true once there is none left.
    pub fn advance(&mut self) -> bool {
        self.done += 1;
        match &mut self.stage {
            Stage::Conduct => {
                (self.links, self.areas) = conduct(&self.positions, &self.indices);
                self.stage = Stage::Surround;
            }
            Stage::Surround => {
                self.surface = Some(Bvh::new(&self.positions, &self.indices));
                self.stage = Stage::Look(0);
            }
            Stage::Look(start) => {
                let start = *start;
                let end = (start + VERTICES_AT_ONCE).min(self.positions.len());
                self.look(start..end);
                let is_last = end == self.positions.len();
                self.stage = if is_last { Stage::Prepare } else { Stage::Look(end) };
            }
            Stage::Prepare => {
                let none = Links { starts: Vec::new(), to: Vec::new() };
                let links = std::mem::replace(&mut self.links, none);
                self.levels = levels(links, std::mem::take(&mut self.heat));
                let heated = std::mem::take(&mut self.heated);
                self.waiting = (0u16..).zip(heated).filter(|(_, h)| !h.is_empty()).collect();
                self.stage = Stage::Solve(None);
            }
            Stage::Solve(solver @ None) => {
                if self.waiting.is_empty() {
                    self.stage = Stage::Done;
                    return true;
                }
                let next = self.waiting.drain(..self.waiting.len().min(LANES)).collect();
                *solver = Some(Box::new(Solver::new(&self.levels, next)));
            }
            Stage::Solve(state @ Some(_)) => {
                if state.as_mut().is_some_and(|solver| solver.advance(&self.levels))
                    && let Some(solver) = state.take()
                {
                    for (influences, x) in self.influences.iter_mut().zip(&solver.x) {
                        // Traces of far bones would only take the place of others.
                        let warm = solver.bones.iter().zip(x).map(|(&bone, x)| (bone, *x));
                        influences.extend(warm.filter(|(_, warmth)| *warmth > 0.005));
                    }
                }
            }
            Stage::Done => return true,
        }
        false
    }

    /// Lets each vertex take heat from the nearest bone that it sees through the inside.
    fn look(&mut self, vertices: std::ops::Range<usize>) {
        let Self { positions, indices, size, near, heated, heat, .. } = self;
        let (size, bones) = (*size, &self.bones);
        let Some(surface) = &self.surface else { return };
        let sees = |from: Vec3, to: Vec3| {
            let way = to - from;
            let skip = (size * 1e-4 / way.length().max(1e-12)).min(0.5);
            let hit = surface.raycast(positions, indices, from + way * skip, way, 1.0 - 2.0 * skip);
            hit.is_none()
        };
        let least_area = f64::from(size * size) * 1e-12;
        for i in vertices {
            let p = positions[i];
            near.clear();
            near.extend((0u16..).zip(bones).filter_map(|(bone, lines)| {
                let points = lines.iter().map(|&line| nearest(line, p));
                let far = |point: &Vec3| point.distance_squared(p);
                let point = points.min_by(|a, b| far(a).total_cmp(&far(b)))?;
                Some((point.distance(p), bone, point))
            }));
            near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            // If it sees none, the nearest has to do.
            let first = near.iter().position(|&(_, _, point)| sees(p, point)).unwrap_or(0);
            let Some(&(distance, ..)) = near.get(first) else { continue };
            // Where two bones meet, both are as near.
            let tie = distance + size * 1e-4;
            let sharing = near[first..].iter().take_while(|n| n.0 <= tie).count();
            let distance = f64::from(distance.max(size * 1e-3));
            let strength = self.areas[i].max(least_area) / (distance * distance);
            heat[i] = strength;
            for &(_, bone, _) in &near[first..first + sharing] {
                heated[usize::from(bone)].push((i as u32, strength / sharing as f64));
            }
        }
    }

    /// About how much is done, from 0 to 1.
    pub fn progress(&self) -> f32 {
        if matches!(self.stage, Stage::Done) {
            return 1.0;
        }
        (self.done as f32 / self.all as f32).min(0.99)
    }

    /// Does all that is left.
    pub fn finish(mut self) -> Vec<PointWeights> {
        while !self.advance() {}
        self.influences.iter_mut().map(|i| PointWeights::strongest(i, 4)).collect()
    }
}

/// Weights for all vertices of a mesh, in their order. `bones` are the lines that each bone
/// spans, in the space of the mesh; the weights use their indices.
pub fn automatic_weights(mesh: &BMesh, bones: &[Vec<[Vec3; 2]>]) -> Vec<PointWeights> {
    WeightJob::new(mesh, bones.to_vec()).finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DccOp, Shape};

    /// If all bones give heat, it is as warm as they are everywhere. Each alone is not that easy
    /// to solve, so the sum shows how exact they are.
    #[test]
    fn the_heat_of_all_bones_adds_up() {
        let mut mesh = Shape::Cylinder { radius: 0.3, height: 3.0, segments: 24 }.build().unwrap();
        DccOp::Subdivide { levels: 3 }.run(&mut mesh).unwrap();
        let line = |i: i32| vec![[i, i + 1].map(|y| Vec3::Y * (y as f32 * 0.3 - 1.5))];
        let mut job = WeightJob::new(&mesh, (0..10).map(line).collect());
        while !matches!(job.stage, Stage::Solve(_)) {
            job.advance();
        }
        let levels = &job.levels;
        assert!(levels.len() > 2, "{} levels", levels.len());
        let mut sums = vec![0.0f32; mesh.vert_count()];
        while !job.waiting.is_empty() {
            let next = job.waiting.drain(..job.waiting.len().min(LANES)).collect();
            let mut solver = Solver::new(levels, next);
            while !solver.advance(levels) {}
            assert!(solver.rounds < 40, "{} rounds", solver.rounds);
            sums.iter_mut().zip(&solver.x).for_each(|(sum, x)| *sum += x.iter().sum::<f32>());
        }
        let worst = sums.iter().map(|s| (s - 1.0).abs()).fold(0.0, f32::max);
        assert!(worst < 2e-3, "{worst}");
    }
}
