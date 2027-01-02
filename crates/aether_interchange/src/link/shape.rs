//! Meshes with several materials, which are one object in other programs and several entities
//! here.

use std::collections::{BTreeMap, HashMap, HashSet};

use aether_asset::rig::PointWeights;
use aether_core::MeshSource;
use aether_dcc::data::{ShapeDocument, TiesDocument};
use aether_dcc::{BMesh, MeshDocument};

use super::package::Shape;
use crate::Error;

const SELECTED: u32 = 1;

/// The faces of one slot.
pub(super) struct Part {
    pub slot: u32,
    pub mesh: MeshDocument,
}

/// The mesh as it would be saved, without what was selected.
pub(super) fn document(mesh: &MeshSource) -> Option<MeshDocument> {
    let mut doc = match mesh {
        MeshSource::Custom(mesh) => MeshDocument::from(&**mesh),
        // Built-in shapes are triangles only, so they take the way of files.
        MeshSource::Primitive(_) => {
            let mesh = crate::model::polygons(mesh);
            let (mesh, _) = mesh.part(0, &mut 0).ok()??;
            MeshDocument::from(&mesh)
        }
        MeshSource::Baked(_) => return None,
    };
    clean(&mut doc);
    Some(doc)
}

/// Forgets the selection, and edges that were only listed for it.
fn clean(doc: &mut MeshDocument) {
    doc.vert_flags.clear();
    doc.select_mode = Default::default();
    doc.face_flags.iter_mut().for_each(|f| *f &= !SELECTED);
    if doc.face_flags.iter().all(|f| *f == 0) {
        doc.face_flags.clear();
    }
    if doc.edge_flags.iter().any(|f| f & SELECTED != 0) {
        let mut in_face = HashSet::new();
        let mut start = 0;
        for &size in &doc.face_sizes {
            let face = &doc.face_verts[start..start + size as usize];
            for (i, &a) in face.iter().enumerate() {
                let b = face[(i + 1) % face.len()];
                in_face.insert([a.min(b), a.max(b)]);
            }
            start += size as usize;
        }
        let edges = std::mem::take(&mut doc.edges);
        let flags = std::mem::take(&mut doc.edge_flags);
        for (&edge, flag) in edges.as_chunks::<2>().0.iter().zip(flags) {
            let flag = flag & !SELECTED;
            if flag != 0 || !in_face.contains(&edge) {
                doc.edges.extend(edge);
                doc.edge_flags.push(flag);
            }
        }
        if doc.edge_flags.iter().all(|f| *f == 0) {
            doc.edge_flags.clear();
        }
    }
}

/// Gives a mesh the colours and further UVs of another one. Whether it could: the faces have to
/// be the same.
pub(super) fn carry(from: &MeshDocument, to: &mut MeshDocument) -> bool {
    let is_same = from.face_sizes == to.face_sizes && from.face_verts == to.face_verts;
    if is_same {
        to.more_uvs.clone_from(&from.more_uvs);
        to.colors.clone_from(&from.colors);
    }
    is_same
}

/// Gives points back the bones that the other program had to leave out, where it kept the
/// strongest ones as they were. The names tell which bone each number means. Returns whether all
/// points have theirs again.
pub(super) fn carry_bones(
    (own, own_names): (&TiesDocument, &[String]),
    (to, names): (&mut TiesDocument, &[String]),
) -> bool {
    if own.per_vertex == 4 {
        return true;
    }
    let numbers: Option<Vec<u32>> =
        own_names.iter().map(|own| names.iter().position(|n| n == own).map(|i| i as u32)).collect();
    let (Some(numbers), 4) = (numbers, to.per_vertex) else { return false };
    let (own_count, count) = (own.rows().len(), to.rows().len());
    let Some(own) = own.renamed(&numbers).filter(|_| own_count == count) else { return false };
    let named = |bones: &[u32], weights: &[u32]| {
        let mut all: Vec<[u32; 2]> =
            bones.iter().zip(weights).filter(|(_, w)| **w > 0).map(|(b, w)| [*b, *w]).collect();
        all.sort_unstable();
        all
    };
    let few = own.with_four().0;
    let mut out = TiesDocument { per_vertex: 8, shapes: to.shapes.clone(), ..Default::default() };
    let mut is_all = true;
    for ((now, sent), full) in to.rows().zip(few.rows()).zip(own.rows()) {
        let is_same = named(now.0, now.1) == named(sent.0, sent.1);
        is_all &= is_same;
        let (bones, weights) = if is_same { full } else { now };
        for (list, row) in [(&mut out.bones, bones), (&mut out.weights, weights)] {
            list.extend(row);
            list.resize(list.len().next_multiple_of(8), 0);
        }
    }
    *to = out;
    is_all
}

/// Cuts a mesh into one for each material that is used.
pub(super) fn split(shape: &Shape) -> Result<Vec<Part>, Error> {
    let doc = &shape.data;
    let faces = doc.face_sizes.len();
    let corners = doc.face_sizes.iter().map(|&s| s as usize).sum::<usize>();
    let count = doc.positions.len() / 3;
    let fits = |len: usize, wanted: usize| len == 0 || len == wanted;
    let is_whole = fits(shape.slots.len(), faces)
        && corners == doc.face_verts.len()
        && fits(doc.uvs.len(), 2 * corners)
        && (corners == 0 || doc.more_uvs.len().is_multiple_of(2 * corners))
        && fits(doc.colors.len(), 4 * corners)
        && fits(doc.face_flags.len(), faces)
        && doc.edges.len().is_multiple_of(2)
        && fits(doc.edge_flags.len(), doc.edges.len() / 2)
        && doc.face_verts.iter().chain(&doc.edges).all(|&v| (v as usize) < count);
    if !is_whole {
        return Err(Error::damaged("a mesh has lists that do not fit each other"));
    }
    let ties = doc.ties.as_ref();
    let bones = shape.joints.len();
    let ties_fit = ties.is_none_or(|t| {
        t.is_whole()
            && fits(t.bones.len(), t.per_vertex as usize * count)
            && t.bones.iter().all(|&b| (b as usize) < bones)
            && t.shapes.iter().all(|s| {
                usize::from(s.morph) < shape.shapes.len()
                    && s.shifts.len() == 3 * s.verts.len()
                    && s.verts.windows(2).all(|v| v[0] < v[1])
                    && s.verts.last().is_none_or(|&v| (v as usize) < count)
            })
    });
    if !ties_fit {
        return Err(Error::damaged("a mesh has weights or shapes that do not fit"));
    }
    let slot = |face: usize| shape.slots.get(face).copied().unwrap_or(0);
    let mut used: Vec<u32> = (0..faces).map(slot).collect();
    used.sort_unstable();
    used.dedup();
    if used.is_empty() {
        used.push(0);
    }
    let first = used[0];
    let is_single = used.len() == 1;
    // Each further set is as long as the first one would be.
    let sets = || doc.more_uvs.chunks_exact((2 * corners).max(1));
    let mut out = Vec::with_capacity(used.len());
    for wanted in used {
        // Which point of the whole mesh each one was.
        let mut origin: Vec<u32> = if is_single { (0..count as u32).collect() } else { vec![] };
        let mut number: HashMap<u32, u32> = origin.iter().map(|&v| (v, v)).collect();
        let mut part = MeshDocument::default();
        let mut more_uvs = vec![Vec::new(); sets().len()];
        let mut seen = HashSet::new();
        let mut start = 0;
        for face in 0..faces {
            let range = start..start + doc.face_sizes[face] as usize;
            start = range.end;
            if slot(face) != wanted {
                continue;
            }
            let mut key = doc.face_verts[range.clone()].to_vec();
            key.sort_unstable();
            key.dedup();
            if key.len() < 3 || key.len() != range.len() {
                continue;
            }
            // Two faces with the same points need points of their own.
            let is_double = !seen.insert(key);
            for &v in &doc.face_verts[range.clone()] {
                let mut add = || {
                    origin.push(v);
                    origin.len() as u32 - 1
                };
                let v = if is_double { add() } else { *number.entry(v).or_insert_with(add) };
                part.face_verts.push(v);
            }
            part.face_sizes.push(range.len() as u32);
            if !doc.uvs.is_empty() {
                part.uvs.extend(&doc.uvs[2 * range.start..2 * range.end]);
            }
            for (out, set) in more_uvs.iter_mut().zip(sets()) {
                out.extend(&set[2 * range.start..2 * range.end]);
            }
            if !doc.colors.is_empty() {
                part.colors.extend(&doc.colors[4 * range.start..4 * range.end]);
            }
            part.face_flags.push(doc.face_flags.get(face).copied().unwrap_or(0) & !SELECTED);
        }
        // Points and edges without a face go to the first part.
        if !is_single && wanted == first {
            let in_face: HashSet<u32> = doc.face_verts.iter().copied().collect();
            for v in (0..count as u32).filter(|v| !in_face.contains(v)) {
                number.insert(v, origin.len() as u32);
                origin.push(v);
            }
        }
        for (i, [a, b]) in doc.edges.as_chunks::<2>().0.iter().enumerate() {
            if let (Some(&a), Some(&b)) = (number.get(a), number.get(b))
                && a != b
            {
                part.edges.extend([a, b]);
                part.edge_flags.push(doc.edge_flags.get(i).copied().unwrap_or(0) & !SELECTED);
            }
        }
        let positions = doc.positions.as_chunks::<3>().0;
        part.more_uvs = more_uvs.concat();
        part.positions = origin.iter().flat_map(|&v| positions[v as usize]).collect();
        part.ties = ties.map(|t| pick(t, &origin));
        let mesh = BMesh::try_from(&part).map_err(Error::Damaged)?;
        let mut mesh = MeshDocument::from(&mesh);
        clean(&mut mesh);
        out.push(Part { slot: wanted, mesh });
    }
    Ok(out)
}

/// The ties of some points, in their order.
fn pick(ties: &TiesDocument, origin: &[u32]) -> TiesDocument {
    let width = ties.per_vertex as usize;
    let rows = |all: &[u32]| -> Vec<u32> {
        let row = |&v: &u32| all[v as usize * width..][..width].iter().copied();
        if all.is_empty() { vec![] } else { origin.iter().flat_map(row).collect() }
    };
    let shapes = ties.shapes.iter().map(|s| {
        let by: HashMap<u32, [f32; 3]> =
            s.verts.iter().copied().zip(s.shifts.as_chunks::<3>().0.iter().copied()).collect();
        let (mut verts, mut shifts) = (Vec::new(), Vec::new());
        for (to, from) in (0..).zip(origin) {
            if let Some(by) = by.get(from) {
                verts.push(to);
                shifts.extend(by);
            }
        }
        ShapeDocument { morph: s.morph, verts, shifts }
    });
    TiesDocument {
        per_vertex: ties.per_vertex,
        bones: rows(&ties.bones),
        weights: rows(&ties.weights),
        shapes: shapes.collect(),
    }
}

/// Puts parts together again. Points of different parts become one if they are at the same place
/// and move alike.
pub(super) fn join(mut parts: Vec<Part>) -> (MeshDocument, Vec<u32>) {
    if parts.len() == 1 {
        let Part { slot, mesh } = parts.remove(0);
        let slots = if slot == 0 { vec![] } else { vec![slot; mesh.face_sizes.len()] };
        return (mesh, slots);
    }
    let (mut out, mut slots) = (MeshDocument::default(), Vec::new());
    let mut known: HashMap<PointKey, u32> = HashMap::new();
    let mut edges: BTreeMap<[u32; 2], u32> = BTreeMap::new();
    let mut shapes: BTreeMap<u16, BTreeMap<u32, [f32; 3]>> = BTreeMap::new();
    let width = parts.iter().filter_map(|p| Some(p.mesh.ties.as_ref()?.per_vertex)).max();
    let width = width.unwrap_or(4) as usize;
    let mut ties = TiesDocument { per_vertex: width as u32, ..TiesDocument::default() };
    let has = |f: fn(&MeshDocument) -> bool| parts.iter().any(|p| f(&p.mesh));
    let (has_uvs, has_ties) = (has(|m| !m.uvs.is_empty()), has(|m| m.ties.is_some()));
    let has_weights = has(|m| m.ties.as_ref().is_some_and(|t| !t.weights.is_empty()));
    let layers = || parts.iter().map(|p| p.mesh.corner_layers());
    let has_colors = layers().any(|l| l.colors);
    let mut more_uvs = vec![Vec::new(); layers().map(|l| l.uv_sets - 1).max().unwrap_or(0)];
    for Part { slot, mesh } in &parts {
        let mut own = HashMap::new();
        let at = |i: usize| mesh.positions.as_chunks::<3>().0[i];
        let numbers: Vec<u32> = keys(mesh)
            .into_iter()
            .enumerate()
            .map(|(i, key)| {
                let next = (out.positions.len() / 3) as u32;
                // Points of the same part stay apart.
                let number = known.remove(&key).unwrap_or(next);
                if number == next {
                    out.positions.extend(at(i));
                    if has_weights {
                        let (bones, weights) = key.1.split_at(MOST);
                        ties.bones.extend(&bones[..width]);
                        let start = ties.weights.len();
                        ties.weights.extend(&weights[..width]);
                        // Without weights, everything follows the first bone.
                        if weights[0] == 0 {
                            ties.weights[start] = 65535;
                        }
                    }
                    for (morph, by) in &key.2 {
                        shapes.entry(*morph).or_default().insert(next, by.map(f32::from_bits));
                    }
                }
                own.entry(key).or_insert(number);
                number
            })
            .collect();
        known.extend(own);
        out.face_sizes.extend(&mesh.face_sizes);
        out.face_verts.extend(mesh.face_verts.iter().map(|&v| numbers[v as usize]));
        slots.extend(vec![*slot; mesh.face_sizes.len()]);
        if has_uvs {
            let start = out.uvs.len();
            out.uvs.extend(&mesh.uvs);
            out.uvs.resize(start + 2 * mesh.face_verts.len(), 0.0);
        }
        for corner in (0..mesh.face_verts.len()).map(|c| mesh.corner(c)) {
            for (out, uv) in more_uvs.iter_mut().zip(&corner.uvs[1..]) {
                out.extend(uv.to_array());
            }
            if has_colors {
                out.colors.extend(corner.color.to_array());
            }
        }
        let start = out.face_flags.len();
        out.face_flags.extend(&mesh.face_flags);
        out.face_flags.resize(start + mesh.face_sizes.len(), 0);
        for (i, edge) in mesh.edges.as_chunks::<2>().0.iter().enumerate() {
            let [a, b] = edge.map(|v| numbers[v as usize]);
            let flags = mesh.edge_flags.get(i).copied().unwrap_or(0);
            *edges.entry([a.min(b), a.max(b)]).or_default() |= flags;
        }
    }
    out.more_uvs = more_uvs.concat();
    out.edge_flags = edges.values().copied().collect();
    out.edges = edges.into_keys().collect::<Vec<_>>().into_flattened();
    let shapes = shapes.into_iter().map(|(morph, moved)| {
        let (verts, by): (Vec<u32>, Vec<[f32; 3]>) = moved.into_iter().unzip();
        ShapeDocument { morph, verts, shifts: by.into_flattened() }
    });
    ties.shapes = shapes.collect();
    out.ties = has_ties.then_some(ties);
    (out, slots)
}

const MOST: usize = PointWeights::MOST;

/// Its place, bones and weights, and how shapes move it.
type PointKey = ([u32; 3], [u32; 2 * MOST], Vec<(u16, [u32; 3])>);

/// What has to be equal for two points to be one.
fn keys(mesh: &MeshDocument) -> Vec<PointKey> {
    let ties = mesh.ties.clone().unwrap_or_default();
    let rows: Vec<_> = ties.rows().collect();
    let mut shifts: BTreeMap<u32, Vec<(u16, [u32; 3])>> = BTreeMap::new();
    for s in &ties.shapes {
        for (&v, by) in s.verts.iter().zip(s.shifts.as_chunks::<3>().0) {
            shifts.entry(v).or_default().push((s.morph, by.map(f32::to_bits)));
        }
    }
    let key = |(i, at): (usize, &[f32; 3])| {
        let mut tie = [0; 2 * MOST];
        if let Some((b, w)) = rows.get(i) {
            tie[..b.len()].copy_from_slice(b);
            tie[MOST..][..w.len()].copy_from_slice(w);
        }
        // Adding zero turns -0 into +0.
        let at = at.map(|x| (x + 0.0).to_bits());
        (at, tie, shifts.remove(&(i as u32)).unwrap_or_default())
    };
    mesh.positions.as_chunks::<3>().0.iter().enumerate().map(key).collect()
}
