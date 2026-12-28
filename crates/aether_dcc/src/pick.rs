//! Finds mesh elements under the cursor and inside screen rectangles.

use glam::{Mat4, Vec2, Vec3};

use crate::mesh::*;
use crate::render_mesh::RenderMesh;
use crate::sculpt::Bvh;

/// How the mesh appears on screen. Pixel coordinates start at the top left.
#[derive(Clone, Copy, Debug)]
pub struct ScreenView {
    /// From the mesh's local space to clip space.
    pub to_clip: Mat4,
    /// The camera in the mesh's local space.
    pub eye: Vec3,
    /// Viewport size in pixels.
    pub size: Vec2,
}

impl ScreenView {
    /// `None` for points behind the camera.
    pub fn project(&self, point: Vec3) -> Option<Vec2> {
        let clip = self.to_clip * point.extend(1.0);
        let ndc = clip.truncate().truncate() / clip.w;
        (clip.w > 1e-6).then(|| (ndc * Vec2::new(0.5, -0.5) + 0.5) * self.size)
    }

    /// Direction from the eye through a pixel, not normalized.
    pub fn ray(&self, pixel: Vec2) -> Vec3 {
        let ndc = (pixel / self.size - 0.5) * Vec2::new(2.0, -2.0);
        // Depth 1 is the near plane.
        self.to_clip.inverse().project_point3(ndc.extend(1.0)) - self.eye
    }
}

/// Answers pick queries for one state of a mesh.
#[derive(Clone, Debug)]
pub struct Picker {
    bvh: Bvh,
    stamp: u64,
}

impl Picker {
    pub fn new(triangles: &RenderMesh) -> Self {
        let bvh = Bvh::new(&triangles.positions, &triangles.indices);
        Self { bvh, stamp: triangles.stamp }
    }

    /// False if the mesh changed since this picker was built.
    pub fn matches(&self, triangles: &RenderMesh) -> bool {
        self.stamp == triangles.stamp
    }

    /// The face hit by a local ray, with its distance in units of the direction.
    pub fn face(&self, t: &RenderMesh, origin: Vec3, direction: Vec3) -> Option<(FaceId, f32)> {
        let hit = self.bvh.raycast(&t.positions, &t.indices, origin, direction, f32::INFINITY)?;
        Some((t.triangle_faces[hit.triangle as usize], hit.t))
    }

    /// Whether nothing covers a point of the surface.
    fn is_visible(&self, t: &RenderMesh, view: &ScreenView, point: Vec3) -> bool {
        // The surface around the point itself must not count as covering it.
        let limit = 0.998;
        self.bvh.raycast(&t.positions, &t.indices, view.eye, point - view.eye, limit).is_none()
    }

    /// Index of the candidate nearest to the cursor on screen that nothing covers.
    fn nearest(
        &self,
        t: &RenderMesh,
        view: &ScreenView,
        see_through: bool,
        candidates: impl Iterator<Item = (f32, Vec3, u32)>,
    ) -> Option<u32> {
        let mut found: Vec<_> = candidates.collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found
            .into_iter()
            .find(|&(_, point, _)| see_through || self.is_visible(t, view, point))
            .map(|(.., index)| index)
    }

    /// The edge nearest to the cursor, at most `reach` pixels away.
    pub fn edge_at(
        &self,
        mesh: &BMesh,
        t: &RenderMesh,
        view: &ScreenView,
        cursor: Vec2,
        reach: f32,
        see_through: bool,
    ) -> Option<u32> {
        let edges = mesh.edges().filter_map(|(id, e)| {
            let [a, b] = e.verts().map(|v| mesh.position(v));
            let (pa, pb) = (view.project(a)?, view.project(b)?);
            let along = pb - pa;
            let s = ((cursor - pa).dot(along) / along.length_squared().max(1e-12)).clamp(0.0, 1.0);
            let distance = (pa + along * s).distance(cursor);
            // Interpolating on screen is not exact in depth, but close enough for the
            // visibility test of a point near the cursor.
            (distance <= reach).then(|| (distance, a.lerp(b, s), index_of(id)))
        });
        self.nearest(t, view, see_through, edges)
    }

    /// The element of the active mode nearest to the cursor, at most `reach` pixels away.
    pub fn element_at(
        &self,
        mesh: &BMesh,
        t: &RenderMesh,
        view: &ScreenView,
        cursor: Vec2,
        reach: f32,
        see_through: bool,
    ) -> Option<u32> {
        match mesh.mode() {
            SelectMode::Vertex => {
                let verts = mesh.verts().filter_map(|(id, v)| {
                    let distance = view.project(v.position)?.distance(cursor);
                    (distance <= reach).then(|| (distance, v.position, index_of(id)))
                });
                self.nearest(t, view, see_through, verts)
            }
            SelectMode::Edge => self.edge_at(mesh, t, view, cursor, reach, see_through),
            SelectMode::Face => self.face(t, view.eye, view.ray(cursor)).map(|(f, _)| index_of(f)),
        }
    }

    /// The elements of the active mode inside a rectangle: vertices, edges with both ends, and
    /// faces with their centre in it.
    pub fn elements_in(
        &self,
        mesh: &BMesh,
        t: &RenderMesh,
        view: &ScreenView,
        [min, max]: [Vec2; 2],
        see_through: bool,
    ) -> Vec<u32> {
        let inside =
            |point| view.project(point).is_some_and(|p| p.cmpge(min).all() && p.cmple(max).all());
        let visible = |point| see_through || self.is_visible(t, view, point);
        match mesh.mode() {
            SelectMode::Vertex => mesh
                .verts()
                .filter(|(_, v)| inside(v.position) && visible(v.position))
                .map(|(id, _)| index_of(id))
                .collect(),
            SelectMode::Edge => mesh
                .edges()
                .filter(|(_, e)| {
                    let [a, b] = e.verts().map(|v| mesh.position(v));
                    inside(a) && inside(b) && visible((a + b) * 0.5)
                })
                .map(|(id, _)| index_of(id))
                .collect(),
            SelectMode::Face => mesh
                .faces()
                .filter(|&(id, _)| {
                    let center = mesh.face_center(id);
                    inside(center) && visible(center)
                })
                .map(|(id, _)| index_of(id))
                .collect(),
        }
    }
}
