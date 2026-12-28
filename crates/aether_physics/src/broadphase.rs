//! Finds pairs of colliders that are close to each other with a grid in a hash table.

use aether_core::Aabb;
use glam::{IVec3, Vec3};

/// Colliders that would fill more cells are compared with all others instead.
const MOST_CELLS: i32 = 27;

#[derive(Default)]
pub struct Broadphase {
    cell: f32,
    /// First entry of each bucket.
    starts: Vec<u32>,
    entries: Vec<(IVec3, u32)>,
    large: Vec<u32>,
    pub pairs: Vec<(u32, u32)>,
}

fn overlaps(a: &Aabb, b: &Aabb) -> bool {
    a.min.cmple(b.max).all() && b.min.cmple(a.max).all()
}

fn hash(cell: IVec3) -> usize {
    let h = (cell.x as u32).wrapping_mul(0x9e37_79b1)
        ^ (cell.y as u32).wrapping_mul(0x85eb_ca77)
        ^ (cell.z as u32).wrapping_mul(0xc2b2_ae3d);
    (h ^ (h >> 15)) as usize
}

impl Broadphase {
    fn cells(&self, bounds: &Aabb) -> (IVec3, IVec3) {
        let limit = Vec3::splat(1e9);
        let of = |p: Vec3| (p / self.cell).floor().clamp(-limit, limit).as_ivec3();
        (of(bounds.min), of(bounds.max))
    }

    /// Fills `pairs`, sorted and each once. `wanted` decides which can collide at all.
    pub fn update(&mut self, bounds: &[Aabb], wanted: impl Fn(u32, u32) -> bool) {
        // Cells of about twice the typical size keep most colliders in few of them.
        let sizes = || bounds.iter().filter(|b| !b.is_empty()).map(|b| b.half_size());
        let count = sizes().count().max(1) as f32;
        let mean = sizes().map(|s| s.max_element().max(1e-3).ln()).sum::<f32>() / count;
        self.cell = (mean.exp() * 4.0).clamp(1e-2, 1e4);
        self.large.clear();
        self.pairs.clear();
        let mut total = 0;
        let is_large = |(min, max): (IVec3, IVec3)| {
            let n = max.as_i64vec3() - min.as_i64vec3() + 1;
            n.x * n.y * n.z > i64::from(MOST_CELLS)
        };
        for (i, b) in bounds.iter().enumerate().filter(|(_, b)| !b.is_empty()) {
            let range = self.cells(b);
            if is_large(range) {
                self.large.push(i as u32);
            } else {
                total += (range.1 - range.0 + 1).element_product() as usize;
            }
        }
        // Counting sort by bucket.
        let buckets = (total * 2).next_power_of_two().max(16);
        self.starts.clear();
        self.starts.resize(buckets + 1, 0);
        self.entries.clear();
        self.entries.resize(total, (IVec3::ZERO, 0));
        for pass in 0..2 {
            for (i, b) in bounds.iter().enumerate().filter(|(_, b)| !b.is_empty()) {
                let range = self.cells(b);
                if is_large(range) {
                    continue;
                }
                for_cells(range, |cell| {
                    let bucket = hash(cell) & (buckets - 1);
                    if pass == 0 {
                        self.starts[bucket] += 1;
                    } else {
                        self.starts[bucket] -= 1;
                        self.entries[self.starts[bucket] as usize] = (cell, i as u32);
                    }
                });
            }
            if pass == 0 {
                let mut sum = 0;
                for start in &mut self.starts {
                    sum += *start;
                    *start = sum;
                }
            }
        }

        for bucket in self.starts.windows(2) {
            let entries = &self.entries[bucket[0] as usize..bucket[1] as usize];
            for (k, &(cell, i)) in entries.iter().enumerate() {
                for &(other, j) in &entries[k + 1..] {
                    let (a, b) = (&bounds[i as usize], &bounds[j as usize]);
                    if cell != other || !overlaps(a, b) || !wanted(i, j) {
                        continue;
                    }
                    // Of the cells that both are in, only the first reports them.
                    if (a.min.max(b.min) / self.cell).floor().as_ivec3() == cell {
                        self.pairs.push((i.min(j), i.max(j)));
                    }
                }
            }
        }
        for (k, &i) in self.large.iter().enumerate() {
            for (j, b) in bounds.iter().enumerate().filter(|(_, b)| !b.is_empty()) {
                let j = j as u32;
                // Two large ones meet once.
                if i == j || self.large[..k].contains(&j) {
                    continue;
                }
                if overlaps(&bounds[i as usize], b) && wanted(i, j) {
                    self.pairs.push((i.min(j), i.max(j)));
                }
            }
        }
        self.pairs.sort_unstable();
    }
}

fn for_cells((min, max): (IVec3, IVec3), mut visit: impl FnMut(IVec3)) {
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                visit(IVec3::new(x, y, z));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_same_pairs_as_comparing_everything() {
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };
        let mut bounds: Vec<Aabb> = (0..600)
            .map(|i| {
                let min = Vec3::new(random(), random(), random()) * 20.0 - 10.0;
                let size = if i % 50 == 0 { 15.0 } else { 1.0 };
                Aabb { min, max: min + Vec3::new(random(), random(), random()) * size }
            })
            .collect();
        bounds[17] = Aabb::EMPTY;
        let mut expected = Vec::new();
        for i in 0..bounds.len() {
            for j in i + 1..bounds.len() {
                let filled = !bounds[i].is_empty() && !bounds[j].is_empty();
                if filled && overlaps(&bounds[i], &bounds[j]) && (i + j) % 3 > 0 {
                    expected.push((i as u32, j as u32));
                }
            }
        }
        let mut broadphase = Broadphase::default();
        broadphase.update(&bounds, |i, j| (i + j) % 3 > 0);
        assert!(expected.len() > 100);
        assert_eq!(broadphase.pairs, expected);
    }
}
