//! Shadows of every light but the sun. Their maps are tiles of one texture: one for a spot, and
//! one for each side of a box around other lights. Which lights get how much of it depends on
//! the view. A tile is only drawn again when something in it has changed.

use aether_core::glam::camera::rh::{proj, view};
use aether_core::glam::{Mat4, Vec3, Vec4};
use aether_core::{Aabb, EntityId, GraphId};
use bytemuck::{Pod, Zeroable};

use crate::camera::CameraView;
use crate::extract::MeshKey;
use crate::gpu_types::LampGpu;
use crate::shadows::SHADOW_FORMAT;
use aether_core::RenderTier;

/// Also in `/shaders/lamp_shadows.wgsl`.
pub const MAX_LAMP_VIEWS: usize = 96;
/// Width of the smallest tile. Those of others are twice, four or eight times as wide.
const LEAST: u32 = 128;
/// Widest cone that fits into one tile, in degrees.
const WIDEST_CONE: f32 = 120.0;
/// Values of `LampGpu::shadow` for lights without tiles.
const NO_ROOM: f32 = -1.0;
const CASTS_NONE: f32 = -2.0;

/// A light as the scene has it, next to what shaders get.
#[derive(Clone, Copy, Debug)]
pub struct Lamp {
    pub id: EntityId,
    pub position: Vec3,
    /// Where it shines, or any direction for a point.
    pub ahead: Vec3,
    pub range: f32,
    /// The whole cone of a spot in degrees, 180 for an area and 360 for a point.
    pub angle: f32,
    /// Radius of a ball that makes shadows as soft.
    pub radius: f32,
    pub casts_shadow: bool,
}

impl Lamp {
    fn views(&self) -> u32 {
        match self.angle {
            a if a <= WIDEST_CONE => 1,
            // Nothing gets behind them.
            a if a <= 180.0 => 5,
            _ => 6,
        }
    }

    /// The axes of the box around it. The shader works them out in the same way.
    fn axes(&self) -> [Vec3; 3] {
        let up = if self.ahead.y.abs() > 0.99 { Vec3::X } else { Vec3::Y };
        let x = self.ahead.cross(up).normalize();
        [x, x.cross(self.ahead), self.ahead]
    }

    fn near(&self) -> f32 {
        (self.range * 0.002).clamp(0.01, 0.1).min(self.range * 0.5)
    }

    /// What one tile shows, and the size of a texel at a distance of 1.
    fn view(&self, number: u32, tile: u32) -> (Mat4, f32) {
        let [x, y, ahead] = self.axes();
        let (towards, up) =
            [(ahead, y), (x, y), (-x, y), (y, ahead), (-y, ahead), (-ahead, y)][number as usize];
        let half = if self.views() == 1 { (self.angle * 0.5).to_radians().tan() } else { 1.0 };
        // Wider, so that filters near the edge find what they need.
        let half = half * tile as f32 / (tile - 2 * self.margin(tile)) as f32;
        let project = proj::directx::perspective(2.0 * half.atan(), 1.0, self.near(), self.range);
        (project * view::look_to_mat4(self.position, towards, up), 2.0 * half / tile as f32)
    }

    /// Texels at each edge of a tile that only filters read.
    fn margin(&self, tile: u32) -> u32 {
        if self.radius > 0.0 && self.views() == 1 { tile / 8 } else { 3 }
    }
}

/// Something that casts shadows, by its place in the instance buffer.
#[derive(Clone, Copy)]
pub struct Caster {
    pub instance: u32,
    pub mesh: MeshKey,
    /// In the world.
    pub bounds: Aabb,
    /// Differs when its place or shape does.
    pub stamp: u64,
    /// If it has holes where its material is too clear, the nodes of that material.
    pub holes: Option<Option<GraphId>>,
    /// Simplified triangles, and how far they are from the real ones.
    pub simple: Option<([u32; 2], f32)>,
}

/// What shaders know about a tile.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LampViewGpu {
    view_proj: [[f32; 4]; 4],
    /// Corner and width in the texture from 0 to 1, and the size of a texel at a distance of 1.
    place: [f32; 4],
    /// Nearest and farthest distance, and the width of the margin as part of the texture.
    depth: [f32; 4],
}

/// Bytes of that.
pub const LAMP_VIEW_BYTES: usize = size_of::<LampViewGpu>();

#[derive(Clone, Copy, Debug, PartialEq)]
struct Tile {
    lamp: EntityId,
    number: u32,
    corner: [u32; 2],
    width: u32,
    view_proj: Mat4,
    /// Of everything that is drawn into it.
    sum: u64,
}

/// A light that gets shadows.
#[derive(Clone, Copy)]
struct Chosen {
    /// In the list of lights.
    light: usize,
    lamp: Lamp,
    /// How large it is on the screen, in pixels.
    size: f32,
    score: f32,
    width: u32,
}

/// Draws of one tile.
pub struct Redraw {
    pub view: usize,
    pub corner: [u32; 2],
    pub width: u32,
    /// Where its draws are.
    pub draws: std::ops::Range<usize>,
}

/// Something to draw into a tile.
#[derive(Clone, Copy, Debug)]
pub struct Draw {
    pub mesh: MeshKey,
    pub instances: [u32; 2],
    pub holes: Option<Option<GraphId>>,
    /// Simplified triangles to draw instead.
    pub simple: Option<[u32; 2]>,
}

struct Atlas {
    view: wgpu::TextureView,
    bytes: u64,
}

/// The shadow maps of one view of the scene.
pub struct LampShadows {
    /// Made when a light first needs it.
    atlas: Option<Atlas>,
    blank: wgpu::TextureView,
    uniform: wgpu::Buffer,
    size: u32,
    most_views: u32,
    chosen: Vec<Chosen>,
    tiles: Vec<Tile>,
    before: Vec<Tile>,
    near_by: Vec<u32>,
    views: Vec<LampViewGpu>,
    pub redraws: Vec<Redraw>,
    pub draws: Vec<Draw>,
    /// Lights in view that there was no room for.
    pub left_out: u32,
}

/// What a view looks at.
pub struct Seen<'a> {
    pub camera: &'a CameraView,
    pub view_proj: Mat4,
    /// In pixels.
    pub height: f32,
}

fn mix(sum: u64, value: u64) -> u64 {
    (sum.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95)
}

/// A checksum of plain numbers.
pub fn sum_of(start: u64, data: &[u8]) -> u64 {
    data.as_chunks::<4>().0.iter().fold(start, |sum, v| mix(sum, u32::from_ne_bytes(*v).into()))
}

impl LampShadows {
    fn limits(tier: RenderTier) -> (u32, u32) {
        if tier == RenderTier::Tier0 { (2048, 32) } else { (4096, MAX_LAMP_VIEWS as u32) }
    }

    pub fn new(device: &wgpu::Device, tier: RenderTier) -> Self {
        let (size, most_views) = Self::limits(tier);
        Self {
            atlas: None,
            blank: map(device, 1),
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("lamp shadow views"),
                size: (MAX_LAMP_VIEWS * size_of::<LampViewGpu>()) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            size,
            most_views,
            chosen: Vec::new(),
            tiles: Vec::new(),
            before: Vec::new(),
            near_by: Vec::new(),
            views: Vec::new(),
            redraws: Vec::new(),
            draws: Vec::new(),
            left_out: 0,
        }
    }

    /// Whether they can go on in a view with this tier.
    pub fn suits(&self, tier: RenderTier) -> bool {
        (self.size, self.most_views) == Self::limits(tier)
    }

    pub fn view(&self) -> &wgpu::TextureView {
        self.atlas.as_ref().map_or(&self.blank, |a| &a.view)
    }
    pub fn uniform(&self) -> &wgpu::Buffer {
        &self.uniform
    }
    pub fn bytes(&self) -> u64 {
        self.atlas.as_ref().map_or(0, |a| a.bytes)
    }

    /// Chooses tiles for this frame and tells the lights about them. Returns whether the texture
    /// is new, so that it has to be bound again.
    pub fn plan(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        seen: &Seen<'_>,
        lamps: &[Lamp],
        lights: &mut [LampGpu],
        casters: &[Caster],
    ) -> bool {
        self.choose(seen, lamps, lights);
        self.place(lights);
        self.find_changes(casters);
        if self.tiles.is_empty() {
            return false;
        }
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&self.views));
        let is_new = self.atlas.is_none();
        if is_new {
            let bytes = u64::from(self.size) * u64::from(self.size) * 4;
            self.atlas = Some(Atlas { view: map(device, self.size), bytes });
        }
        is_new
    }

    /// Matrices of the tiles, by their number.
    pub fn matrices(&self) -> impl Iterator<Item = Mat4> {
        self.tiles.iter().map(|t| t.view_proj)
    }

    /// Finds the lights that matter most, and how wide their tiles may be.
    fn choose(&mut self, seen: &Seen<'_>, lamps: &[Lamp], lights: &mut [LampGpu]) {
        std::mem::swap(&mut self.tiles, &mut self.before);
        self.chosen.clear();
        self.left_out = 0;
        let pixels = seen.height * 0.5 * seen.camera.projection(1.0).y_axis.y;
        for (i, (lamp, light)) in lamps.iter().zip(lights).enumerate() {
            let none = if lamp.casts_shadow { NO_ROOM } else { CASTS_NONE };
            light.shadow = [none, 0.0, lamp.radius, 0.0];
            if !lamp.casts_shadow || !is_visible(seen, lamp) {
                continue;
            }
            let distance = match seen.camera.is_flat() {
                true => 1.0,
                // Lights around the camera are seen as large as from their edge.
                false => lamp.position.distance(seen.camera.eye).max(0.25 * lamp.range),
            };
            let size = 2.0 * lamp.range * pixels / distance.max(1e-3);
            let had = self.before.iter().find(|t| t.lamp == lamp.id).map(|t| t.width);
            // Lights that are about as large do not take it from each other all the time.
            let score = if had.is_some() { size * 1.25 } else { size };
            let width = had.unwrap_or(0);
            self.chosen.push(Chosen { light: i, lamp: *lamp, size, score, width });
        }
        self.chosen.sort_unstable_by(|a, b| {
            b.score.total_cmp(&a.score).then_with(|| a.lamp.id.cmp(&b.lamp.id))
        });

        // Everything is counted in the smallest tiles.
        let mut room = (self.size / LEAST).pow(2);
        let mut views = self.most_views;
        let left_out = &mut self.left_out;
        self.chosen.retain(|c| {
            let needed = c.lamp.views();
            let fits = needed <= views && needed <= room;
            if fits {
                views -= needed;
                room -= needed;
            } else {
                *left_out += 1;
            }
            fits
        });
        for c in &mut self.chosen {
            let count = c.lamp.views();
            let most = if count == 1 { 1024 } else { 512 };
            // Each side of a box covers about half of what the light does.
            let wanted = if count == 1 { c.size } else { c.size * 0.5 };
            let keeps =
                c.width > 0 && (0.7 * c.width as f32..2.8 * c.width as f32).contains(&wanted);
            if !keeps {
                c.width = LEAST;
                while c.width < most && (c.width * 2) as f32 <= wanted * 1.41 {
                    c.width *= 2;
                }
            }
            // What the smallest tile needs has been set aside for all of them.
            loop {
                let more = ((c.width / LEAST).pow(2) - 1) * count;
                if more <= room {
                    room -= more;
                    break;
                }
                c.width /= 2;
            }
        }
    }

    /// Puts tiles next to each other, from large to small, which leaves no gaps.
    fn place(&mut self, lights: &mut [LampGpu]) {
        self.chosen.sort_unstable_by_key(|c| (std::cmp::Reverse(c.width), c.lamp.id));
        self.tiles.clear();
        self.views.clear();
        let mut at = 0;
        for c in &self.chosen {
            let count = c.lamp.views();
            lights[c.light].shadow = [self.tiles.len() as f32, count as f32, c.lamp.radius, 0.0];
            for number in 0..count {
                let corner = [spread(at), spread(at >> 1)].map(|v| v * LEAST);
                at += (c.width / LEAST).pow(2);
                let (view_proj, texel) = c.lamp.view(number, c.width);
                let (lamp, width) = (c.lamp.id, c.width);
                self.tiles.push(Tile { lamp, number, corner, width, view_proj, sum: 0 });
                let part = |texels: u32| texels as f32 / self.size as f32;
                self.views.push(LampViewGpu {
                    view_proj: view_proj.to_cols_array_2d(),
                    place: [part(corner[0]), part(corner[1]), part(width), texel],
                    depth: [c.lamp.near(), c.lamp.range, part(c.lamp.margin(width)), 0.0],
                });
            }
        }
    }

    /// Finds the tiles that do not look as they did, and what to draw into them.
    fn find_changes(&mut self, casters: &[Caster]) {
        self.redraws.clear();
        self.draws.clear();
        let mut next = 0;
        for c in &self.chosen {
            let Lamp { position, range, .. } = c.lamp;
            self.near_by.clear();
            self.near_by.extend((0..).zip(casters).filter_map(|(i, caster)| {
                let nearest = position.clamp(caster.bounds.min, caster.bounds.max);
                (nearest.distance_squared(position) < range * range).then_some(i)
            }));
            for number in 0..c.lamp.views() {
                let (view, first) = (next, self.draws.len());
                next += 1;
                let tile = &mut self.tiles[view];
                let texel = self.views[view].place[3];
                let matrix: &[[f32; 4]; 4] = &tile.view_proj.to_cols_array_2d();
                let mut sum = sum_of(0, bytemuck::bytes_of(matrix));
                for &i in &self.near_by {
                    let caster = &casters[i as usize];
                    if !touches(&tile.view_proj, &caster.bounds) {
                        continue;
                    }
                    // The nearer something is to the light, the more of it a texel shows.
                    let nearest = position.clamp(caster.bounds.min, caster.bounds.max);
                    let distance = nearest.distance(position).max(c.lamp.near());
                    let simple = caster.simple.filter(|(_, e)| *e <= 0.5 * texel * distance);
                    let simple = simple.map(|(triangles, _)| triangles);
                    sum = mix(mix(sum, caster.stamp), simple.map_or(0, |t| u64::from(t[0]) + 1));
                    match self.draws[first..].last_mut() {
                        // Equal shapes in a row are drawn at once.
                        Some(last)
                            if last.instances[1] == caster.instance
                                && last.mesh == caster.mesh
                                && last.holes == caster.holes
                                && last.simple == simple =>
                        {
                            last.instances[1] += 1;
                        }
                        _ => self.draws.push(Draw {
                            mesh: caster.mesh,
                            instances: [caster.instance, caster.instance + 1],
                            holes: caster.holes,
                            simple,
                        }),
                    }
                }
                tile.sum = sum;
                let is_same = |old: &&Tile| (old.lamp, old.number) == (tile.lamp, number);
                if self.before.iter().find(is_same) == Some(tile) {
                    self.draws.truncate(first);
                } else {
                    let draws = first..self.draws.len();
                    let (corner, width) = (tile.corner, tile.width);
                    self.redraws.push(Redraw { view, corner, width, draws });
                }
            }
        }
    }
}

/// Every second bit: one of the two coordinates of a place on a Z-shaped curve.
fn spread(mut v: u32) -> u32 {
    v &= 0x5555_5555;
    v = (v | v >> 1) & 0x3333_3333;
    v = (v | v >> 2) & 0x0f0f_0f0f;
    v = (v | v >> 4) & 0x00ff_00ff;
    (v | v >> 8) & 0xffff
}

fn map(device: &wgpu::Device, size: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lamp shadow maps"),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SHADOW_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&Default::default())
}

/// Whether a light reaches anything between the sides of the view.
fn is_visible(seen: &Seen<'_>, lamp: &Lamp) -> bool {
    let rows = seen.view_proj.transpose();
    let (x, y, w) = (rows.x_axis, rows.y_axis, rows.w_axis);
    let place = lamp.position.extend(1.0);
    let sides = [w + x, w - x, w + y, w - y];
    let inside = |side: &Vec4| side.dot(place) >= -lamp.range * side.truncate().length().max(1e-12);
    let depth = (lamp.position - seen.camera.eye).dot(seen.camera.forward());
    sides.iter().all(inside) && depth > -lamp.range
}

/// Whether something can be seen in a tile.
fn touches(view_proj: &Mat4, bounds: &Aabb) -> bool {
    let corners = bounds.corners().map(|c| *view_proj * c.extend(1.0));
    let all = |outside: fn(&Vec4) -> bool| corners.iter().all(outside);
    !(all(|c| c.x > c.w)
        || all(|c| c.x < -c.w)
        || all(|c| c.y > c.w)
        || all(|c| c.y < -c.w)
        || all(|c| c.w <= 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp(id: u64, x: f32, angle: f32) -> Lamp {
        Lamp {
            id: EntityId(id),
            position: Vec3::new(x, 2.0, 0.0),
            ahead: Vec3::NEG_Y,
            range: 8.0,
            angle,
            radius: 0.0,
            casts_shadow: true,
        }
    }

    #[test]
    fn every_direction_falls_into_a_tile() {
        for ahead in [Vec3::NEG_Y, Vec3::NEG_Z, Vec3::new(0.3, -0.7, 0.5).normalize()] {
            for (angle, radius) in [(360.0, 0.0), (180.0, 0.5), (100.0, 0.0)] {
                let lamp = Lamp { ahead, radius, ..lamp(1, 0.5, angle) };
                let views: Vec<_> = (0..lamp.views()).map(|n| lamp.view(n, 256).0).collect();
                for i in 0..2000u32 {
                    let share = |step: u32| (i * step % 2003) as f32 / 2002.0 * 2.0 - 1.0;
                    let way = Vec3::new(share(1), share(67), share(1009)).normalize_or(ahead);
                    if way.dot(ahead) < (angle * 0.5).to_radians().cos() {
                        continue;
                    }
                    let at = lamp.position + way * 3.0;
                    let is_in = |m: &Mat4| {
                        let clip = *m * at.extend(1.0);
                        let p = clip.truncate() / clip.w;
                        clip.w > 0.0 && p.x.abs() < 1.0 && p.y.abs() < 1.0 && p.z > 0.0 && p.z < 1.0
                    };
                    assert!(views.iter().any(is_in), "{way} of {angle} around {ahead}");
                }
            }
        }
    }

    #[test]
    fn tiles_never_overlap() {
        // Widths from large to small, as they are placed.
        let mut at = 0u32;
        let mut taken = vec![false; 32 * 32];
        for width in [8u32, 8, 4, 4, 4, 2, 2, 1, 1, 1] {
            let corner = [spread(at), spread(at >> 1)];
            at += width * width;
            for y in corner[1]..corner[1] + width {
                for x in corner[0]..corner[0] + width {
                    let place = &mut taken[(y * 32 + x) as usize];
                    assert!(!std::mem::replace(place, true), "{width} at {corner:?}");
                }
            }
        }
    }
}
