//! A declarative render graph: passes state what they read and write, and the graph works out
//! the order, drops passes nobody needs, and lets textures with separate lifetimes share memory.
//!
//! A graph is compiled when a view is created or its settings change. Running a frame only
//! walks the finished pass list, so it allocates nothing.

use thiserror::Error;

/// One version of a texture or buffer. Every write makes a new version, so passes that need the
/// content from before or after a write can say so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ResourceId(u32);

/// A pass, in order of registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PassId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureDesc {
    pub label: &'static str,
    /// Width, height, and depth or layers.
    pub size: [u32; 3],
    pub format: wgpu::TextureFormat,
    pub samples: u32,
    pub mips: u32,
    pub dimension: wgpu::TextureDimension,
    pub usage: wgpu::TextureUsages,
}

impl TextureDesc {
    /// Whether one texture can serve both, given that their lifetimes do not overlap.
    fn matches(&self, other: &Self) -> bool {
        Self { label: "", ..*self } == Self { label: "", ..*other }
    }

    fn create(&self, device: &wgpu::Device) -> wgpu::Texture {
        let [width, height, depth_or_array_layers] = self.size;
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(self.label),
            size: wgpu::Extent3d { width, height, depth_or_array_layers },
            mip_level_count: self.mips,
            sample_count: self.samples,
            dimension: self.dimension,
            format: self.format,
            usage: self.usage,
            view_formats: &[],
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Needed within a frame only.
    Transient(TextureDesc),
    /// Kept for the next frame, with last frame's content in a second texture.
    History(TextureDesc),
    /// Owned by someone else, and only tracked for ordering.
    Imported,
}

struct Resource {
    label: &'static str,
    kind: Kind,
}

struct Version {
    resource: usize,
    /// The version that this one was made from.
    before: Option<ResourceId>,
    /// Has content without any pass writing it.
    ready: bool,
}

struct PassNode<P> {
    payload: P,
    reads: Vec<ResourceId>,
    writes: Vec<ResourceId>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GraphError {
    #[error("{0} is read, but no pass writes it")]
    Unwritten(&'static str),
    #[error("two passes write the same version of {0}")]
    WrittenTwice(&'static str),
    #[error("some passes wait for each other")]
    Cycle,
}

/// Collects passes and resources. `P` identifies a pass to whoever runs the graph.
pub struct GraphBuilder<P> {
    resources: Vec<Resource>,
    versions: Vec<Version>,
    passes: Vec<PassNode<P>>,
}

impl<P> Default for GraphBuilder<P> {
    fn default() -> Self {
        Self { resources: Vec::new(), versions: Vec::new(), passes: Vec::new() }
    }
}

impl<P: Copy> GraphBuilder<P> {
    fn add(&mut self, label: &'static str, kind: Kind, ready: bool) -> ResourceId {
        self.resources.push(Resource { label, kind });
        self.version(self.resources.len() - 1, None, ready)
    }

    fn version(&mut self, resource: usize, before: Option<ResourceId>, ready: bool) -> ResourceId {
        self.versions.push(Version { resource, before, ready });
        ResourceId(self.versions.len() as u32 - 1)
    }

    /// A texture that lives within one frame. Its first pass must overwrite it completely.
    pub fn texture(&mut self, desc: TextureDesc) -> ResourceId {
        self.add(desc.label, Kind::Transient(desc), false)
    }

    /// A texture whose content from the previous frame stays readable: `[previous, current]`.
    pub fn history(&mut self, desc: TextureDesc) -> [ResourceId; 2] {
        let previous = self.add(desc.label, Kind::History(desc), true);
        // Not derived from `previous`: they are two textures.
        let current = self.version(self.resources.len() - 1, None, false);
        [previous, current]
    }

    /// Something owned outside of the graph that already has content.
    pub fn import(&mut self, label: &'static str) -> ResourceId {
        self.add(label, Kind::Imported, true)
    }

    /// The resource after another pass has changed it. Passes that use `id` run before that.
    pub fn next(&mut self, id: ResourceId) -> ResourceId {
        self.version(self.versions[id.0 as usize].resource, Some(id), false)
    }

    /// Registers a pass. The order of registration only breaks ties.
    pub fn pass(&mut self, payload: P, reads: &[ResourceId], writes: &[ResourceId]) -> PassId {
        let (reads, writes) = (reads.to_vec(), writes.to_vec());
        self.passes.push(PassNode { payload, reads, writes });
        PassId(self.passes.len() as u32 - 1)
    }

    fn label(&self, id: ResourceId) -> &'static str {
        self.resources[self.versions[id.0 as usize].resource].label
    }

    /// Orders the passes that contribute to `outputs`.
    pub fn compile(self, outputs: &[ResourceId]) -> Result<RenderGraph<P>, GraphError> {
        let mut writer = vec![None; self.versions.len()];
        for (pass, node) in self.passes.iter().enumerate() {
            for &id in &node.writes {
                if writer[id.0 as usize].replace(pass).is_some() {
                    return Err(GraphError::WrittenTwice(self.label(id)));
                }
            }
        }
        // What a pass needs before it can run: its inputs, and what it modifies.
        let mut needs: Vec<Vec<usize>> = Vec::with_capacity(self.passes.len());
        for node in &self.passes {
            let modified = node.writes.iter().filter_map(|id| self.versions[id.0 as usize].before);
            let mut found = Vec::new();
            for id in node.reads.iter().copied().chain(modified) {
                match writer[id.0 as usize] {
                    Some(pass) => found.push(pass),
                    None if self.versions[id.0 as usize].ready => {}
                    None => return Err(GraphError::Unwritten(self.label(id))),
                }
            }
            needs.push(found);
        }

        let mut used = vec![false; self.passes.len()];
        let mut open = Vec::new();
        for &id in outputs {
            open.push(writer[id.0 as usize].ok_or(GraphError::Unwritten(self.label(id)))?);
        }
        while let Some(pass) = open.pop() {
            if !std::mem::replace(&mut used[pass], true) {
                open.extend(&needs[pass]);
            }
        }

        // A pass that changes a resource must also wait for those that read it before.
        for (pass, node) in self.passes.iter().enumerate() {
            for before in node.writes.iter().filter_map(|id| self.versions[id.0 as usize].before) {
                let readers = self.passes.iter().enumerate().filter(|(other, reader)| {
                    *other != pass && used[*other] && reader.reads.contains(&before)
                });
                needs[pass].extend(readers.map(|(other, _)| other));
            }
        }

        let total = used.iter().filter(|u| **u).count();
        let mut done = vec![false; self.passes.len()];
        let mut order: Vec<usize> = Vec::with_capacity(total);
        while order.len() < total {
            let ready = (0..self.passes.len())
                .find(|&p| used[p] && !done[p] && needs[p].iter().all(|&n| done[n]))
                .ok_or(GraphError::Cycle)?;
            done[ready] = true;
            order.push(ready);
        }

        let (slots, places) = self.assign_slots(&order, outputs);
        Ok(RenderGraph {
            passes: order.iter().map(|&p| self.passes[p].payload).collect(),
            slots,
            places: self.versions.iter().map(|v| places[v.resource]).collect(),
            previous: self
                .versions
                .iter()
                .map(|v| v.ready && matches!(self.resources[v.resource].kind, Kind::History(_)))
                .collect(),
        })
    }

    /// Gives every texture in use a slot; transient ones share slots where possible.
    fn assign_slots(
        &self,
        order: &[usize],
        outputs: &[ResourceId],
    ) -> (Vec<Slot>, Vec<Option<usize>>) {
        let mut lifetimes: Vec<Option<[usize; 2]>> = vec![None; self.resources.len()];
        let mut extend = |id: ResourceId, at: usize| {
            let lifetime = &mut lifetimes[self.versions[id.0 as usize].resource];
            *lifetime = Some(match *lifetime {
                Some([first, last]) => [first.min(at), last.max(at)],
                None => [at, at],
            });
        };
        for (at, &pass) in order.iter().enumerate() {
            let node = &self.passes[pass];
            node.reads.iter().chain(&node.writes).for_each(|&id| extend(id, at));
        }
        // Outputs are used after the last pass.
        outputs.iter().for_each(|&id| extend(id, order.len()));

        let mut by_start: Vec<usize> = (0..self.resources.len()).collect();
        by_start.sort_by_key(|&r| lifetimes[r].map(|l| l[0]));
        let mut slots: Vec<Slot> = Vec::new();
        let mut busy_until: Vec<usize> = Vec::new();
        let mut places = vec![None; self.resources.len()];
        for resource in by_start {
            let Some([first, last]) = lifetimes[resource] else { continue };
            let (desc, history) = match self.resources[resource].kind {
                Kind::Transient(desc) => (desc, false),
                Kind::History(desc) => (desc, true),
                Kind::Imported => continue,
            };
            let free = slots.iter().zip(&busy_until).position(|(slot, &until)| {
                !history && !slot.history && until < first && slot.desc.matches(&desc)
            });
            let place = free.unwrap_or_else(|| {
                slots.push(Slot { desc, history });
                busy_until.push(0);
                slots.len() - 1
            });
            busy_until[place] = last;
            places[resource] = Some(place);
        }
        (slots, places)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    desc: TextureDesc,
    history: bool,
}

/// A compiled graph: what to run, in order, and which textures that takes.
pub struct RenderGraph<P> {
    passes: Vec<P>,
    slots: Vec<Slot>,
    /// The slot of each resource version, if it has one.
    places: Vec<Option<usize>>,
    /// Whether a version is last frame's content of a history texture.
    previous: Vec<bool>,
}

impl<P: Copy> RenderGraph<P> {
    pub fn passes(&self) -> &[P] {
        &self.passes
    }
    /// How many textures the graph takes, counting history twice.
    pub fn texture_count(&self) -> usize {
        self.slots.iter().map(|s| 1 + usize::from(s.history)).sum()
    }
}

/// The textures of a compiled graph.
#[derive(Default)]
pub struct Textures {
    slots: Vec<(Slot, [wgpu::Texture; 2])>,
}

impl Textures {
    /// Creates what the graph needs, taking textures from `old` where they fit.
    pub fn new<P>(device: &wgpu::Device, graph: &RenderGraph<P>, old: Self) -> Self {
        let mut pool = old.slots;
        let slots = graph.slots.iter().map(|slot| {
            let found = pool
                .iter()
                .position(|(s, _)| s.history == slot.history && s.desc.matches(&slot.desc));
            let textures = match found {
                Some(i) => pool.swap_remove(i).1,
                None => {
                    let first = slot.desc.create(device);
                    let second =
                        if slot.history { slot.desc.create(device) } else { first.clone() };
                    [first, second]
                }
            };
            (*slot, textures)
        });
        Self { slots: slots.collect() }
    }

    /// The texture behind a resource. History textures swap roles between even and odd frames.
    pub fn get<P>(
        &self,
        graph: &RenderGraph<P>,
        id: ResourceId,
        odd_frame: bool,
    ) -> Option<&wgpu::Texture> {
        let place = (*graph.places.get(id.0 as usize)?)?;
        let previous = graph.previous[id.0 as usize];
        Some(&self.slots[place].1[usize::from(odd_frame != previous)])
    }

    /// Approximate GPU memory in bytes.
    pub fn bytes(&self) -> u64 {
        let size = |(slot, _): &(Slot, _)| {
            let TextureDesc { size: [w, h, d], format, samples, mips, .. } = slot.desc;
            let texel = u64::from(format.block_copy_size(None).unwrap_or(4) * samples);
            let base = u64::from(w) * u64::from(h) * u64::from(d) * texel;
            let all = if mips > 1 { base * 4 / 3 } else { base };
            all * (1 + u64::from(slot.history))
        };
        self.slots.iter().map(size).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(label: &'static str) -> TextureDesc {
        TextureDesc {
            label,
            size: [64, 64, 1],
            format: wgpu::TextureFormat::Rgba8Unorm,
            samples: 1,
            mips: 1,
            dimension: wgpu::TextureDimension::D2,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        }
    }

    #[test]
    fn passes_run_after_what_they_need_whatever_the_registration_order() {
        let mut graph = GraphBuilder::default();
        let depth = graph.texture(desc("depth"));
        let color = graph.texture(desc("color"));
        let output = graph.texture(desc("output"));
        graph.pass("tone", &[color], &[output]);
        graph.pass("light", &[depth], &[color]);
        graph.pass("geometry", &[], &[depth]);
        let graph = graph.compile(&[output]).unwrap();
        assert_eq!(graph.passes(), ["geometry", "light", "tone"]);
    }

    #[test]
    fn readers_of_an_old_version_run_before_it_changes() {
        let mut graph = GraphBuilder::default();
        let color = graph.texture(desc("color"));
        let lit = graph.next(color);
        let copy = graph.texture(desc("copy"));
        let output = graph.texture(desc("output"));
        graph.pass("add light", &[], &[lit]);
        graph.pass("copy", &[color], &[copy]);
        graph.pass("draw", &[], &[color]);
        graph.pass("show", &[lit, copy], &[output]);
        let graph = graph.compile(&[output]).unwrap();
        assert_eq!(graph.passes(), ["draw", "copy", "add light", "show"]);
    }

    #[test]
    fn unneeded_passes_and_their_textures_are_dropped() {
        let mut graph = GraphBuilder::default();
        let unused = graph.texture(desc("unused"));
        let output = graph.texture(desc("output"));
        graph.pass("debug", &[], &[unused]);
        graph.pass("draw", &[], &[output]);
        let graph = graph.compile(&[output]).unwrap();
        assert_eq!((graph.passes(), graph.texture_count()), (&["draw"][..], 1));
    }

    #[test]
    fn textures_share_memory_only_when_their_lifetimes_are_apart() {
        let mut graph = GraphBuilder::default();
        let chain: Vec<_> = (0..5).map(|_| graph.texture(desc("step"))).collect();
        graph.pass(0, &[], &[chain[0]]);
        for i in 1..5 {
            graph.pass(i, &[chain[i - 1]], &[chain[i]]);
        }
        let other = graph.texture(TextureDesc { size: [32, 32, 1], ..desc("small") });
        let output = graph.import("window");
        let output = graph.next(output);
        graph.pass(5, &[chain[4]], &[other]);
        graph.pass(6, &[other], &[output]);
        let graph = graph.compile(&[output]).unwrap();
        // Two alternate along the chain; the smaller one cannot join.
        assert_eq!(graph.texture_count(), 3);
        let place = |id: ResourceId| graph.places[id.0 as usize];
        assert_eq!(place(chain[0]), place(chain[2]));
        assert_ne!(place(chain[0]), place(chain[1]));
        assert_eq!(place(output), None);
    }

    #[test]
    fn history_is_readable_before_it_is_written_and_never_shared() {
        let mut graph = GraphBuilder::default();
        let [previous, current] = graph.history(desc("history"));
        let scratch = graph.texture(desc("scratch"));
        let output = graph.texture(desc("output"));
        graph.pass("draw", &[], &[scratch]);
        graph.pass("resolve", &[previous, scratch], &[current]);
        graph.pass("show", &[current], &[output]);
        let graph = graph.compile(&[output]).unwrap();
        assert_eq!(graph.passes(), ["draw", "resolve", "show"]);
        assert_eq!(graph.texture_count(), 3, "the output reuses the scratch texture");
    }

    #[test]
    fn mistakes_are_reported() {
        let mut graph = GraphBuilder::default();
        let (a, b) = (graph.texture(desc("a")), graph.texture(desc("b")));
        graph.pass(0, &[a], &[b]);
        assert_eq!(graph.compile(&[b]).err(), Some(GraphError::Unwritten("a")));

        let mut graph = GraphBuilder::default();
        let (a, b) = (graph.texture(desc("a")), graph.texture(desc("b")));
        graph.pass(0, &[a], &[b]);
        graph.pass(1, &[b], &[a]);
        assert_eq!(graph.compile(&[b]).err(), Some(GraphError::Cycle));

        let mut graph = GraphBuilder::default();
        let a = graph.texture(desc("a"));
        graph.pass(0, &[], &[a]);
        graph.pass(1, &[], &[a]);
        assert_eq!(graph.compile(&[a]).err(), Some(GraphError::WrittenTwice("a")));
    }
}
