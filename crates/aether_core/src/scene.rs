//! The scene: a `hecs` archetype world plus stable IDs and an ordered hierarchy.
//!
//! Mutating methods are `pub(crate)`: outside this crate the only way to change
//! a scene is to dispatch an [`crate::EngineCommand`].

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use aether_asset::material_graph::{GraphEdit, GraphError, MaterialGraph, NodeId};
use aether_asset::{BakedMesh, Compiled, ImageId, TriangleMesh};
#[cfg(feature = "editing")]
use aether_dcc::{BMesh, DccError, RenderMesh};
use glam::{Affine3A, Quat, Vec3};
use hecs::{Component, World};
use thiserror::Error;

use crate::audio::*;
use crate::components::*;
use crate::logic_graph::{LogicEdit, LogicError};
use crate::materials::*;
use crate::mesh::{primitive_bounds, primitive_mesh};
use crate::physics::*;
use crate::scripts::*;
use crate::splats::{SplatAsset, SplatCloud, SplatId};

#[derive(Debug, Error, PartialEq)]
pub enum SceneError {
    #[error("entity {0} does not exist")]
    NotFound(EntityId),
    #[error("entity id {0} is already in use")]
    DuplicateId(EntityId),
    #[error("entity id must be between 1 and {max}", max = Scene::MAX_ID)]
    InvalidId,
    #[error("cannot parent {child} to {parent}: that would create a cycle")]
    Cycle { child: EntityId, parent: EntityId },
    #[error("sibling index {index} is out of range (0 to {len})")]
    IndexOutOfRange { index: usize, len: usize },
    #[error("{0}")]
    InvalidValue(&'static str),
    #[error("{0}")]
    NotAllowed(&'static str),
    #[error("this graphics device cannot run {0}")]
    Unavailable(String),
    #[error("entity {0} has no mesh to edit")]
    NoMesh(EntityId),
    #[cfg(feature = "editing")]
    #[error(transparent)]
    Modeling(#[from] DccError),
    #[error("material graph {0} does not exist")]
    NoGraph(GraphId),
    #[error("image {} does not exist", .0.0)]
    NoImage(ImageId),
    #[error("capture {0} does not exist")]
    NoSplats(SplatId),
    #[error("sound {0} does not exist")]
    NoSound(SoundId),
    #[error("script {0} does not exist")]
    NoScript(ScriptId),
    #[error("logic graph: {0}")]
    Logic(#[from] LogicError),
    #[error("asset id {0} is already in use or out of range")]
    AssetId(u64),
    #[error("material graph: {0}")]
    Graph(#[from] GraphError),
}

struct Name(String);
struct Visible(bool);
struct Links {
    parent: Option<EntityId>,
    children: Vec<EntityId>,
}

/// Axis-aligned bounding box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub const EMPTY: Self =
        Self { min: Vec3::splat(f32::INFINITY), max: Vec3::splat(f32::NEG_INFINITY) };

    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Self {
        points.into_iter().fold(Self::EMPTY, |a, p| Self { min: a.min.min(p), max: a.max.max(p) })
    }
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }
    pub fn half_size(&self) -> Vec3 {
        (self.max - self.min) * 0.5
    }
    pub fn union(&self, other: &Self) -> Self {
        Self { min: self.min.min(other.min), max: self.max.max(other.max) }
    }
    pub fn corners(&self) -> [Vec3; 8] {
        std::array::from_fn(|i| {
            Vec3::new(
                if i & 1 == 0 { self.min.x } else { self.max.x },
                if i & 2 == 0 { self.min.y } else { self.max.y },
                if i & 4 == 0 { self.min.z } else { self.max.z },
            )
        })
    }
    pub fn transformed(&self, m: &Affine3A) -> Self {
        self.corners().iter().fold(Self::EMPTY, |acc, &c| {
            let p = m.transform_point3(c);
            Self { min: acc.min.min(p), max: acc.max.max(p) }
        })
    }
}

/// Triangles of a mesh.
#[derive(Clone, Copy, Debug)]
pub enum Geometry<'a> {
    Primitive(Primitive),
    Custom(&'a TriangleMesh),
}

impl<'a> Geometry<'a> {
    pub fn positions(&self) -> &'a [Vec3] {
        match self {
            Self::Primitive(p) => &primitive_mesh(*p).positions,
            Self::Custom(mesh) => &mesh.positions,
        }
    }
    pub fn indices(&self) -> &'a [u32] {
        match self {
            Self::Primitive(p) => &primitive_mesh(*p).indices,
            Self::Custom(mesh) => &mesh.indices,
        }
    }
}

/// One renderable, as handed to visitors of [`Scene::for_each_mesh`].
#[derive(Clone, Copy, Debug)]
pub struct MeshInstance<'a> {
    pub id: EntityId,
    pub geometry: Geometry<'a>,
    /// Prepared data of the mesh, if it still has the shape that it was baked with.
    pub baked: Option<&'a Arc<BakedMesh>>,
    /// Local-space bounds.
    pub bounds: Aabb,
    pub material: Material,
    /// Replaces `material`.
    pub graph: Option<GraphId>,
    pub world: Affine3A,
}

/// Triangles and bounds of a mesh that is not a primitive, rebuilt after its shape changes.
struct Tessellation {
    mesh: Shown,
    bounds: Aabb,
    /// Stamp of the mesh it was built from. That of `mesh` differs once a soft body has bent it.
    source: u64,
}

enum Shown {
    #[cfg(feature = "editing")]
    Edited(Box<RenderMesh>),
    /// Shared until a soft body bends it.
    Baked(Arc<TriangleMesh>),
}

impl Shown {
    fn triangles(&self) -> &TriangleMesh {
        match self {
            #[cfg(feature = "editing")]
            Self::Edited(mesh) => mesh,
            Self::Baked(mesh) => mesh,
        }
    }
    fn triangles_mut(&mut self) -> &mut TriangleMesh {
        match self {
            #[cfg(feature = "editing")]
            Self::Edited(mesh) => mesh,
            Self::Baked(mesh) => Arc::make_mut(mesh),
        }
    }
}

impl Tessellation {
    fn new(source: &MeshSource) -> Option<Self> {
        let mesh = match source {
            MeshSource::Primitive(_) => return None,
            #[cfg(feature = "editing")]
            MeshSource::Custom(mesh) => Shown::Edited(Box::new(RenderMesh::new(mesh))),
            MeshSource::Baked(mesh) => Shown::Baked(mesh.triangles.clone()),
        };
        let triangles = mesh.triangles();
        Some(Self { bounds: bounds_of(&triangles.positions), source: triangles.stamp, mesh })
    }

    fn update(&mut self, source: &MeshSource) {
        #[cfg(feature = "editing")]
        if let (Shown::Edited(shown), MeshSource::Custom(mesh)) = (&mut self.mesh, source) {
            if self.source != mesh.shape_stamp() {
                shown.rebuild(mesh);
                self.source = mesh.shape_stamp();
                self.bounds = bounds_of(&shown.positions);
            }
            return;
        }
        let is_same = matches!((&self.mesh, source), (Shown::Baked(_), MeshSource::Baked(mesh))
            if mesh.triangles.stamp == self.source);
        if !is_same && let Some(new) = Self::new(source) {
            *self = new;
        }
    }
}

pub struct Scene {
    world: World,
    ids: HashMap<EntityId, hecs::Entity>,
    roots: Vec<EntityId>,
    next_id: u64,
    pub(crate) name: String,
    pub(crate) environment: Environment,
    graphs: BTreeMap<GraphId, GraphAsset>,
    images: BTreeMap<ImageId, ImageAsset>,
    splats: BTreeMap<SplatId, SplatAsset>,
    sounds: BTreeMap<SoundId, SoundAsset>,
    scripts: BTreeMap<ScriptId, ScriptAsset>,
    next_asset: u64,
    /// Reused traversal stack: `(entity, parent world transform, parent visible)`.
    stack: Vec<(EntityId, Affine3A, bool)>,
}

/// Visibility after taking hidden ancestors into account.
struct EffectiveVisible(bool);

impl Default for Scene {
    fn default() -> Self {
        Self {
            world: World::new(),
            ids: HashMap::new(),
            roots: Vec::new(),
            next_id: 1,
            name: "Untitled".to_owned(),
            environment: Environment::default(),
            graphs: BTreeMap::new(),
            images: BTreeMap::new(),
            splats: BTreeMap::new(),
            sounds: BTreeMap::new(),
            scripts: BTreeMap::new(),
            next_asset: 1,
            stack: Vec::new(),
        }
    }
}

impl Scene {
    /// Largest usable ID: the largest integer that JSON clients can represent exactly.
    pub const MAX_ID: u64 = (1 << 53) - 1;

    pub(crate) fn new(name: String, environment: Environment) -> Self {
        Self { name, environment, ..Self::default() }
    }

    // ---- queries -------------------------------------------------------------------

    pub fn len(&self) -> usize {
        self.ids.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
    pub fn contains(&self, id: EntityId) -> bool {
        self.ids.contains_key(&id)
    }
    pub fn scene_name(&self) -> &str {
        &self.name
    }
    pub fn environment(&self) -> &Environment {
        &self.environment
    }
    pub fn roots(&self) -> &[EntityId] {
        &self.roots
    }

    fn handle(&self, id: EntityId) -> Result<hecs::Entity, SceneError> {
        self.ids.get(&id).copied().ok_or(SceneError::NotFound(id))
    }

    fn copied<T: Component + Copy>(&self, id: EntityId) -> Option<T> {
        self.world.get::<&T>(*self.ids.get(&id)?).ok().map(|c| *c)
    }

    pub fn name(&self, id: EntityId) -> Option<hecs::Ref<'_, str>> {
        let name = self.world.get::<&Name>(*self.ids.get(&id)?).ok()?;
        Some(hecs::Ref::map(name, |n| n.0.as_str()))
    }
    pub fn transform(&self, id: EntityId) -> Option<Transform> {
        self.copied(id)
    }
    pub fn world_transform(&self, id: EntityId) -> Option<Affine3A> {
        self.copied::<WorldTransform>(id).map(|w| w.0)
    }
    pub fn has_mesh(&self, id: EntityId) -> bool {
        self.ids.get(&id).is_some_and(|&e| self.world.get::<&MeshSource>(e).is_ok())
    }
    /// The entity's mesh; editable ones are shared, not copied.
    pub fn mesh(&self, id: EntityId) -> Option<MeshSource> {
        self.world.get::<&MeshSource>(*self.ids.get(&id)?).ok().map(|m| (*m).clone())
    }
    /// The entity's editable mesh.
    #[cfg(feature = "editing")]
    pub fn editable_mesh(&self, id: EntityId) -> Option<hecs::Ref<'_, BMesh>> {
        let source = self.world.get::<&MeshSource>(*self.ids.get(&id)?).ok()?;
        source.custom()?;
        Some(hecs::Ref::map(source, |m| match m {
            MeshSource::Custom(mesh) => mesh.as_ref(),
            // Checked above.
            _ => unreachable!(),
        }))
    }
    /// Triangles of the entity's editable mesh.
    #[cfg(feature = "editing")]
    pub fn render_mesh(&self, id: EntityId) -> Option<hecs::Ref<'_, RenderMesh>> {
        let cache = self.world.get::<&Tessellation>(*self.ids.get(&id)?).ok()?;
        if matches!(cache.mesh, Shown::Baked(_)) {
            return None;
        }
        Some(hecs::Ref::map(cache, |t| match &t.mesh {
            Shown::Edited(mesh) => mesh.as_ref(),
            // Checked above.
            Shown::Baked(_) => unreachable!(),
        }))
    }
    /// Triangles of the entity's mesh as they are shown, unless it is a primitive.
    pub fn triangles(&self, id: EntityId) -> Option<hecs::Ref<'_, TriangleMesh>> {
        let cache = self.world.get::<&Tessellation>(*self.ids.get(&id)?).ok()?;
        Some(hecs::Ref::map(cache, |t| t.mesh.triangles()))
    }
    pub fn material(&self, id: EntityId) -> Option<Material> {
        self.copied(id)
    }
    pub fn material_graph(&self, id: EntityId) -> Option<GraphId> {
        self.copied(id)
    }
    pub fn light(&self, id: EntityId) -> Option<Light> {
        self.copied(id)
    }
    pub fn camera(&self, id: EntityId) -> Option<Camera> {
        self.copied(id)
    }
    /// The capture that an entity shows.
    pub fn shown_splats(&self, id: EntityId) -> Option<SplatId> {
        self.copied(id)
    }
    pub fn body(&self, id: EntityId) -> Option<Body> {
        self.copied(id)
    }
    pub fn joint(&self, id: EntityId) -> Option<Joint> {
        self.copied(id)
    }
    pub fn soft_body(&self, id: EntityId) -> Option<SoftBody> {
        self.copied(id)
    }
    pub fn character(&self, id: EntityId) -> Option<Character> {
        self.copied(id)
    }
    pub fn audio_source(&self, id: EntityId) -> Option<AudioSource> {
        self.copied(id)
    }
    pub fn audio_listener(&self, id: EntityId) -> Option<AudioListener> {
        self.copied(id)
    }
    /// Every entity with an audio source.
    pub fn audio_sources(&self) -> Vec<EntityId> {
        let mut ids = Vec::new();
        self.collect_with::<AudioSource>(&mut ids);
        ids
    }
    /// Every entity with a camera, in the order they were made.
    pub fn cameras(&self) -> Vec<EntityId> {
        let mut ids = Vec::new();
        self.collect_with::<Camera>(&mut ids);
        ids
    }
    /// The script that an entity runs.
    pub fn script(&self, id: EntityId) -> Option<ScriptId> {
        self.copied(id)
    }
    /// Collects every entity with a component of this type, in the order of their IDs.
    pub fn collect_with<T: Component>(&self, out: &mut Vec<EntityId>) {
        out.clear();
        out.extend(self.world.query::<&EntityId>().with::<&T>().iter().copied());
        out.sort_unstable();
    }
    pub fn is_visible(&self, id: EntityId) -> bool {
        self.ids.get(&id).is_some_and(|&e| self.world.get::<&Visible>(e).is_ok_and(|v| v.0))
    }
    pub fn parent(&self, id: EntityId) -> Option<EntityId> {
        self.world.get::<&Links>(*self.ids.get(&id)?).ok()?.parent
    }
    pub fn children(&self, id: EntityId) -> Option<hecs::Ref<'_, [EntityId]>> {
        let links = self.world.get::<&Links>(*self.ids.get(&id)?).ok()?;
        Some(hecs::Ref::map(links, |l| l.children.as_slice()))
    }

    /// Position of the entity among its siblings.
    pub fn sibling_index(&self, id: EntityId) -> Option<usize> {
        match self.parent(id) {
            Some(parent) => self.children(parent)?.iter().position(|&c| c == id),
            None => self.roots.iter().position(|&c| c == id),
        }
    }

    /// True if `ancestor` is `id` or one of its ancestors.
    pub fn is_ancestor_or_self(&self, ancestor: EntityId, id: EntityId) -> bool {
        let mut current = Some(id);
        while let Some(c) = current {
            if c == ancestor {
                return true;
            }
            current = self.parent(c);
        }
        false
    }

    pub fn describe(&self, id: EntityId) -> Option<EntityDesc> {
        Some(EntityDesc {
            name: self.name(id)?.to_string(),
            transform: self.transform(id)?,
            visible: self.is_visible(id),
            mesh: self.mesh(id),
            material: self.material(id),
            material_graph: self.material_graph(id),
            light: self.light(id),
            camera: self.camera(id),
            splats: self.shown_splats(id),
            body: self.body(id),
            joint: self.joint(id),
            soft_body: self.soft_body(id),
            character: self.character(id),
            audio_source: self.audio_source(id),
            audio_listener: self.audio_listener(id),
            script: self.script(id),
        })
    }

    /// Records of the entity and all descendants, parents before children.
    pub fn subtree(&self, id: EntityId) -> Vec<EntityRecord> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            let (Some(entity), Some(index)) = (self.describe(current), self.sibling_index(current))
            else {
                continue;
            };
            out.push(EntityRecord { id: current, parent: self.parent(current), index, entity });
            if let Some(children) = self.children(current) {
                stack.extend(children.iter().rev());
            }
        }
        out
    }

    /// Records of the whole scene in hierarchy order.
    pub fn records(&self) -> Vec<EntityRecord> {
        self.roots.iter().flat_map(|&r| self.subtree(r)).collect()
    }

    /// World-space bounds of this entity's own mesh, or otherwise of its capture.
    pub fn mesh_bounds(&self, id: EntityId) -> Option<Aabb> {
        let handle = *self.ids.get(&id)?;
        let bounds = match self.world.get::<&MeshSource>(handle).as_deref() {
            Ok(MeshSource::Primitive(p)) => primitive_bounds(*p),
            Ok(_) => self.world.get::<&Tessellation>(handle).ok()?.bounds,
            Err(_) => self.splats.get(&self.shown_splats(id)?)?.cloud.bounds(),
        };
        (!bounds.is_empty()).then_some(bounds)?;
        Some(bounds.transformed(&self.world_transform(id)?))
    }

    /// World-space bounds of every mesh and capture in the scene, or [`Aabb::EMPTY`].
    pub fn bounds(&self) -> Aabb {
        self.ids.keys().filter_map(|&id| self.mesh_bounds(id)).fold(Aabb::EMPTY, |a, b| a.union(&b))
    }

    /// Visits every visible mesh without allocating.
    pub fn for_each_mesh(&self, mut visit: impl FnMut(MeshInstance<'_>)) {
        let mut query = self.world.query::<(
            &EntityId,
            &MeshSource,
            Option<&Tessellation>,
            Option<&Material>,
            Option<&GraphId>,
            &WorldTransform,
            &EffectiveVisible,
        )>();
        for (&id, source, custom, material, graph, world, visible) in query.iter() {
            let (geometry, bounds) = match (source, custom) {
                (MeshSource::Primitive(p), _) => (Geometry::Primitive(*p), primitive_bounds(*p)),
                (_, Some(t)) => (Geometry::Custom(t.mesh.triangles()), t.bounds),
                (_, None) => continue,
            };
            let baked = match (source, &geometry) {
                (MeshSource::Baked(baked), Geometry::Custom(shown))
                    if baked.triangles.stamp == shown.stamp =>
                {
                    Some(baked)
                }
                _ => None,
            };
            if visible.0 && !bounds.is_empty() {
                visit(MeshInstance {
                    id,
                    geometry,
                    baked,
                    bounds,
                    material: material.copied().unwrap_or_default(),
                    graph: graph.copied(),
                    world: world.0,
                });
            }
        }
    }

    /// Visits every visible light without allocating.
    pub fn for_each_light(&self, mut visit: impl FnMut(EntityId, Light, Affine3A)) {
        let mut query =
            self.world.query::<(&EntityId, &Light, &WorldTransform, &EffectiveVisible)>();
        for (&id, &light, world, visible) in query.iter() {
            if visible.0 {
                visit(id, light, world.0);
            }
        }
    }

    /// Visits every visible capture without allocating.
    pub fn for_each_splats(&self, mut visit: impl FnMut(EntityId, &SplatCloud, Affine3A)) {
        let mut query =
            self.world.query::<(&EntityId, &SplatId, &WorldTransform, &EffectiveVisible)>();
        for (&id, splats, world, visible) in query.iter() {
            if visible.0
                && let Some(asset) = self.splats.get(splats)
            {
                visit(id, &asset.cloud, world.0);
            }
        }
    }

    // ---- mutation (command implementation only) --------------------------------------

    fn siblings_mut(
        &mut self,
        parent: Option<EntityId>,
        edit: impl FnOnce(&mut Vec<EntityId>),
    ) -> Result<(), SceneError> {
        match parent {
            None => edit(&mut self.roots),
            Some(p) => {
                let handle = self.handle(p)?;
                let mut links =
                    self.world.get::<&mut Links>(handle).map_err(|_| SceneError::NotFound(p))?;
                edit(&mut links.children);
            }
        }
        Ok(())
    }

    fn sibling_count(&self, parent: Option<EntityId>) -> Result<usize, SceneError> {
        match parent {
            None => Ok(self.roots.len()),
            Some(p) => self.children(p).map(|c| c.len()).ok_or(SceneError::NotFound(p)),
        }
    }

    /// The ID the next spawned entity will get.
    pub fn next_id(&self) -> EntityId {
        EntityId(self.next_id)
    }

    pub(crate) fn insert(&mut self, record: &EntityRecord) -> Result<(), SceneError> {
        let EntityRecord { id, parent, index, entity } = record;
        if id.0 == 0 || id.0 > Self::MAX_ID {
            return Err(SceneError::InvalidId);
        }
        if self.contains(*id) {
            return Err(SceneError::DuplicateId(*id));
        }
        let len = self.sibling_count(*parent)?;
        if *index > len {
            return Err(SceneError::IndexOutOfRange { index: *index, len });
        }
        validate_desc(entity)?;
        entity.material_graph.map_or(Ok(()), |g| self.check_graph(g))?;
        entity.splats.map_or(Ok(()), |s| self.check_splats(s))?;
        entity.audio_source.as_ref().map_or(Ok(()), |s| s.validate(self))?;
        entity.script.map_or(Ok(()), |s| self.check_script(s))?;

        let mut builder = hecs::EntityBuilder::new();
        builder
            .add(*id)
            .add(Name(entity.name.clone()))
            .add(normalized(entity.transform))
            .add(WorldTransform(Affine3A::IDENTITY))
            .add(Visible(entity.visible))
            .add(EffectiveVisible(entity.visible))
            .add(Links { parent: *parent, children: Vec::new() });
        if let Some(c) = entity.mesh.clone() {
            builder.add(c);
        }
        if let Some(c) = entity.material {
            builder.add(c);
        }
        if let Some(c) = entity.material_graph {
            builder.add(c);
        }
        if let Some(c) = entity.light {
            builder.add(c);
        }
        if let Some(c) = entity.camera {
            builder.add(c);
        }
        if let Some(c) = entity.splats {
            builder.add(c);
        }
        if let Some(c) = entity.body {
            builder.add(c);
        }
        if let Some(c) = entity.joint {
            builder.add(c);
        }
        if let Some(c) = entity.soft_body {
            builder.add(c);
        }
        if let Some(c) = entity.character {
            builder.add(c);
        }
        if let Some(c) = entity.audio_source {
            builder.add(c);
        }
        if let Some(c) = entity.audio_listener {
            builder.add(c);
        }
        if let Some(c) = entity.script {
            builder.add(c);
        }
        let handle = self.world.spawn(builder.build());
        self.ids.insert(*id, handle);
        self.siblings_mut(*parent, |s| s.insert(*index, *id))?;
        self.next_id = self.next_id.max(id.0 + 1);
        Ok(())
    }

    /// Removes an entity with its descendants and returns their records.
    pub(crate) fn remove(&mut self, id: EntityId) -> Result<Vec<EntityRecord>, SceneError> {
        self.handle(id)?;
        let records = self.subtree(id);
        self.siblings_mut(self.parent(id), |s| s.retain(|&c| c != id))?;
        for record in &records {
            if let Some(handle) = self.ids.remove(&record.id) {
                let _ = self.world.despawn(handle);
            }
        }
        Ok(records)
    }

    pub(crate) fn reparent(
        &mut self,
        id: EntityId,
        parent: Option<EntityId>,
        index: Option<usize>,
    ) -> Result<(), SceneError> {
        let handle = self.handle(id)?;
        if let Some(p) = parent {
            self.handle(p)?;
            if self.is_ancestor_or_self(id, p) {
                return Err(SceneError::Cycle { child: id, parent: p });
            }
        }
        let old_parent = self.parent(id);
        // `index` refers to the sibling list after the entity has been taken out of it.
        let len = self.sibling_count(parent)? - usize::from(old_parent == parent);
        let index = index.unwrap_or(len);
        if index > len {
            return Err(SceneError::IndexOutOfRange { index, len });
        }
        self.siblings_mut(old_parent, |s| s.retain(|&c| c != id))?;
        self.siblings_mut(parent, |s| s.insert(index, id))?;
        if let Ok(mut links) = self.world.get::<&mut Links>(handle) {
            links.parent = parent;
        }
        Ok(())
    }

    pub(crate) fn set_name(&mut self, id: EntityId, name: String) -> Result<String, SceneError> {
        validate_name(&name)?;
        let handle = self.handle(id)?;
        let mut current =
            self.world.get::<&mut Name>(handle).map_err(|_| SceneError::NotFound(id))?;
        Ok(std::mem::replace(&mut current.0, name))
    }

    pub(crate) fn set_visible(&mut self, id: EntityId, visible: bool) -> Result<bool, SceneError> {
        let handle = self.handle(id)?;
        let mut current =
            self.world.get::<&mut Visible>(handle).map_err(|_| SceneError::NotFound(id))?;
        Ok(std::mem::replace(&mut current.0, visible))
    }

    pub(crate) fn set_transform(
        &mut self,
        id: EntityId,
        transform: Transform,
    ) -> Result<Transform, SceneError> {
        validate_transform(&transform)?;
        let handle = self.handle(id)?;
        let mut current =
            self.world.get::<&mut Transform>(handle).map_err(|_| SceneError::NotFound(id))?;
        Ok(std::mem::replace(&mut *current, normalized(transform)))
    }

    /// Sets, replaces or (with `None`) removes an optional component; returns the old value.
    pub(crate) fn set_component<T: Component + Copy>(
        &mut self,
        id: EntityId,
        value: Option<T>,
    ) -> Result<Option<T>, SceneError> {
        let handle = self.handle(id)?;
        let old = self.copied::<T>(id);
        match (value, old) {
            // In place: no archetype move while a slider is dragged.
            (Some(v), Some(_)) => {
                if let Ok(mut current) = self.world.get::<&mut T>(handle) {
                    *current = v;
                }
            }
            (Some(v), None) => {
                self.world.insert_one(handle, v).map_err(|_| SceneError::NotFound(id))?;
            }
            (None, _) => {
                let _ = self.world.remove_one::<T>(handle);
            }
        }
        Ok(old)
    }

    // ---- material graphs, images and captures --------------------------------------------------

    pub fn graphs(&self) -> impl Iterator<Item = (GraphId, &GraphAsset)> {
        self.graphs.iter().map(|(&id, asset)| (id, asset))
    }
    pub fn graph(&self, id: GraphId) -> Option<&GraphAsset> {
        self.graphs.get(&id)
    }
    pub fn images(&self) -> impl Iterator<Item = (ImageId, &ImageAsset)> {
        self.images.iter().map(|(&id, asset)| (id, asset))
    }
    pub fn image(&self, id: ImageId) -> Option<&ImageAsset> {
        self.images.get(&id)
    }
    pub fn splats(&self) -> impl Iterator<Item = (SplatId, &SplatAsset)> {
        self.splats.iter().map(|(&id, asset)| (id, asset))
    }
    /// Whether any entity has this capture, visible or not.
    pub fn shows_splats(&self, id: SplatId) -> bool {
        self.world.query::<&SplatId>().iter().any(|shown| *shown == id)
    }
    pub fn sounds(&self) -> impl Iterator<Item = (SoundId, &SoundAsset)> {
        self.sounds.iter().map(|(&id, asset)| (id, asset))
    }
    pub fn sound(&self, id: SoundId) -> Option<&SoundAsset> {
        self.sounds.get(&id)
    }
    pub fn scripts(&self) -> impl Iterator<Item = (ScriptId, &ScriptAsset)> {
        self.scripts.iter().map(|(&id, asset)| (id, asset))
    }
    pub fn script_asset(&self, id: ScriptId) -> Option<&ScriptAsset> {
        self.scripts.get(&id)
    }
    /// The ID the next new graph, image, capture, sound or script will get.
    pub fn next_asset_id(&self) -> u64 {
        self.next_asset
    }
    /// Entities that use a graph.
    pub fn graph_users(&self, graph: GraphId) -> Vec<EntityId> {
        let mut users: Vec<EntityId> = self
            .world
            .query::<(&EntityId, &GraphId)>()
            .iter()
            .filter(|(_, g)| **g == graph)
            .map(|(&id, _)| id)
            .collect();
        users.sort_unstable();
        users
    }

    pub(crate) fn check_graph(&self, id: GraphId) -> Result<(), SceneError> {
        if self.graphs.contains_key(&id) { Ok(()) } else { Err(SceneError::NoGraph(id)) }
    }

    fn check_images(&self, graph: &MaterialGraph) -> Result<(), SceneError> {
        match graph.images().iter().find(|id| !self.images.contains_key(id)) {
            Some(&id) => Err(SceneError::NoImage(id)),
            None => Ok(()),
        }
    }

    /// Accepts an unused ID, or picks the next one.
    fn claim_asset_id(&mut self, id: Option<u64>) -> Result<u64, SceneError> {
        let id = id.unwrap_or(self.next_asset);
        let taken = self.graphs.contains_key(&GraphId(id))
            || self.images.contains_key(&ImageId(id))
            || self.splats.contains_key(&SplatId(id))
            || self.sounds.contains_key(&SoundId(id))
            || self.scripts.contains_key(&ScriptId(id));
        if id == 0 || id > Self::MAX_ID || taken {
            return Err(SceneError::AssetId(id));
        }
        self.next_asset = self.next_asset.max(id + 1);
        Ok(id)
    }

    pub(crate) fn add_graph(
        &mut self,
        id: Option<GraphId>,
        name: &str,
        graph: Arc<MaterialGraph>,
        compiled: Option<Arc<Compiled>>,
    ) -> Result<GraphId, SceneError> {
        validate_name(name)?;
        self.check_images(&graph)?;
        let id = GraphId(self.claim_asset_id(id.map(|g| g.0))?);
        let asset = GraphAsset { compiled, ..GraphAsset::new(name.to_owned(), graph) };
        self.graphs.insert(id, asset);
        Ok(id)
    }

    pub(crate) fn remove_graph(&mut self, id: GraphId) -> Result<GraphAsset, SceneError> {
        self.check_graph(id)?;
        if !self.graph_users(id).is_empty() {
            return Err(SceneError::NotAllowed(
                "the material graph is still assigned to an entity; assign another one first",
            ));
        }
        self.graphs.remove(&id).ok_or(SceneError::NoGraph(id))
    }

    /// Applies all edits or none. Returns the graph before them and the nodes they added.
    pub(crate) fn edit_graph(
        &mut self,
        id: GraphId,
        edits: &[GraphEdit],
    ) -> Result<(Arc<MaterialGraph>, Vec<Option<NodeId>>), SceneError> {
        let old = self.graphs.get(&id).ok_or(SceneError::NoGraph(id))?;
        let mut graph = old.graph.as_ref().clone();
        let added = edits.iter().map(|e| graph.apply(e)).collect::<Result<Vec<_>, _>>()?;
        self.check_images(&graph)?;
        let new = GraphAsset::new(old.name.clone(), Arc::new(graph));
        let old = self.graphs.insert(id, new).ok_or(SceneError::NoGraph(id))?;
        Ok((old.graph, added))
    }

    pub(crate) fn rename_graph(&mut self, id: GraphId, name: String) -> Result<String, SceneError> {
        validate_name(&name)?;
        let asset = self.graphs.get_mut(&id).ok_or(SceneError::NoGraph(id))?;
        Ok(std::mem::replace(&mut asset.name, name))
    }

    pub(crate) fn add_image(
        &mut self,
        id: Option<ImageId>,
        image: ImageAsset,
    ) -> Result<ImageId, SceneError> {
        validate_name(&image.name)?;
        let id = ImageId(self.claim_asset_id(id.map(|i| i.0))?);
        self.images.insert(id, image);
        Ok(id)
    }

    pub(crate) fn remove_image(&mut self, id: ImageId) -> Result<ImageAsset, SceneError> {
        if self.graphs.values().any(|g| g.graph.images().contains(&id)) {
            return Err(SceneError::NotAllowed("the image is still used by a material graph"));
        }
        self.images.remove(&id).ok_or(SceneError::NoImage(id))
    }

    pub(crate) fn check_script(&self, id: ScriptId) -> Result<(), SceneError> {
        if self.scripts.contains_key(&id) { Ok(()) } else { Err(SceneError::NoScript(id)) }
    }

    fn script_mut(&mut self, id: ScriptId) -> Result<&mut ScriptAsset, SceneError> {
        self.scripts.get_mut(&id).ok_or(SceneError::NoScript(id))
    }

    fn check_new_script_name(&self, id: Option<ScriptId>, name: &str) -> Result<(), SceneError> {
        check_script_name(name)?;
        let is_taken = |(other, script): (&ScriptId, &ScriptAsset)| {
            Some(*other) != id && script.name.eq_ignore_ascii_case(name)
        };
        if self.scripts.iter().any(is_taken) {
            return Err(SceneError::NotAllowed("another script has this name"));
        }
        Ok(())
    }

    pub(crate) fn add_script(
        &mut self,
        id: Option<ScriptId>,
        script: ScriptAsset,
    ) -> Result<ScriptId, SceneError> {
        self.check_new_script_name(None, &script.name)?;
        script.source.validate()?;
        let id = ScriptId(self.claim_asset_id(id.map(|s| s.0))?);
        self.scripts.insert(id, script);
        Ok(id)
    }

    pub(crate) fn remove_script(&mut self, id: ScriptId) -> Result<ScriptAsset, SceneError> {
        if self.world.query::<&ScriptId>().iter().any(|s| *s == id) {
            return Err(SceneError::NotAllowed("an entity still runs the script"));
        }
        self.scripts.remove(&id).ok_or(SceneError::NoScript(id))
    }

    pub(crate) fn rename_script(
        &mut self,
        id: ScriptId,
        name: String,
    ) -> Result<String, SceneError> {
        self.check_new_script_name(Some(id), &name)?;
        Ok(std::mem::replace(&mut self.script_mut(id)?.name, name))
    }

    pub(crate) fn set_script_source(
        &mut self,
        id: ScriptId,
        source: ScriptSource,
    ) -> Result<ScriptSource, SceneError> {
        source.validate()?;
        Ok(std::mem::replace(&mut self.script_mut(id)?.source, source))
    }

    /// Applies all edits or none. Returns the source before them and the nodes they added.
    pub(crate) fn edit_script_graph(
        &mut self,
        id: ScriptId,
        edits: &[LogicEdit],
    ) -> Result<(ScriptSource, Vec<Option<NodeId>>), SceneError> {
        let script = self.script_mut(id)?;
        let ScriptSource::Graph { graph } = &script.source else {
            return Err(SceneError::NotAllowed("this script is text and has no graph"));
        };
        let mut graph = graph.as_ref().clone();
        let added = edits.iter().map(|e| graph.apply(e)).collect::<Result<Vec<_>, _>>()?;
        Ok((std::mem::replace(&mut script.source, ScriptSource::graph(graph)), added))
    }

    pub(crate) fn check_sound(&self, id: SoundId) -> Result<(), SceneError> {
        if self.sounds.contains_key(&id) { Ok(()) } else { Err(SceneError::NoSound(id)) }
    }

    pub(crate) fn add_sound(
        &mut self,
        id: Option<SoundId>,
        sound: SoundAsset,
    ) -> Result<SoundId, SceneError> {
        validate_name(&sound.name)?;
        let id = SoundId(self.claim_asset_id(id.map(|s| s.0))?);
        self.sounds.insert(id, sound);
        Ok(id)
    }

    pub(crate) fn remove_sound(&mut self, id: SoundId) -> Result<SoundAsset, SceneError> {
        let sound = Sound::Clip { clip: id };
        if self.world.query::<&AudioSource>().iter().any(|s| s.sound == sound) {
            return Err(SceneError::NotAllowed("an audio source still plays the sound"));
        }
        self.sounds.remove(&id).ok_or(SceneError::NoSound(id))
    }

    pub(crate) fn check_splats(&self, id: SplatId) -> Result<(), SceneError> {
        if self.splats.contains_key(&id) { Ok(()) } else { Err(SceneError::NoSplats(id)) }
    }

    pub(crate) fn add_splats(
        &mut self,
        id: Option<SplatId>,
        asset: SplatAsset,
    ) -> Result<SplatId, SceneError> {
        validate_name(&asset.name)?;
        let id = SplatId(self.claim_asset_id(id.map(|s| s.0))?);
        self.splats.insert(id, asset);
        Ok(id)
    }

    pub(crate) fn remove_splats(&mut self, id: SplatId) -> Result<SplatAsset, SceneError> {
        if self.shows_splats(id) {
            return Err(SceneError::NotAllowed("the capture is still shown by an entity"));
        }
        self.splats.remove(&id).ok_or(SceneError::NoSplats(id))
    }

    /// Sets or removes the mesh; returns the old one.
    pub(crate) fn set_mesh(
        &mut self,
        id: EntityId,
        mesh: Option<MeshSource>,
    ) -> Result<Option<MeshSource>, SceneError> {
        let handle = self.handle(id)?;
        let old = self.mesh(id);
        match mesh {
            Some(mesh) => {
                self.world.insert_one(handle, mesh).map_err(|_| SceneError::NotFound(id))?;
            }
            None => {
                let _ = self.world.remove_one::<MeshSource>(handle);
            }
        }
        Ok(old)
    }

    #[cfg(feature = "editing")]
    /// Edits the entity's own mesh in place. Copies it first only if something shares it.
    pub(crate) fn edit_mesh<R>(
        &mut self,
        id: EntityId,
        edit: impl FnOnce(&mut BMesh) -> Result<R, DccError>,
    ) -> Result<R, SceneError> {
        let handle = self.handle(id)?;
        match self.world.get::<&mut MeshSource>(handle).as_deref_mut() {
            Ok(MeshSource::Custom(mesh)) => Ok(edit(Arc::make_mut(mesh))?),
            _ => Err(SceneError::NoMesh(id)),
        }
    }

    /// Moves an entity to a place in the world, keeping its scale. Allocates nothing.
    pub(crate) fn place(&mut self, id: EntityId, position: Vec3, rotation: Quat) {
        let mut parents = Affine3A::IDENTITY;
        let mut parent = self.parent(id);
        while let Some(p) = parent {
            // World transforms may be out of date while bodies move one after another.
            parents = self.transform(p).unwrap_or_default().affine() * parents;
            parent = self.parent(p);
        }
        let Some(&handle) = self.ids.get(&id) else { return };
        let Ok(mut local) = self.world.get::<&mut Transform>(handle) else { return };
        if parents == Affine3A::IDENTITY {
            (local.translation, local.rotation) = (position, rotation);
        } else {
            let world = Affine3A::from_rotation_translation(rotation, position);
            let placed = Transform::from_affine(&(parents.inverse() * world));
            if validate_transform(&placed).is_ok() {
                (local.translation, local.rotation) = (placed.translation, placed.rotation);
            }
        }
    }

    /// The place of an entity in the world, also if something moved since the last refresh.
    pub fn current_transform(&self, id: EntityId) -> Option<Affine3A> {
        let mut world = self.transform(id)?.affine();
        let mut parent = self.parent(id);
        while let Some(p) = parent {
            world = self.transform(p)?.affine() * world;
            parent = self.parent(p);
        }
        Some(world)
    }

    /// Bends the triangles of a mesh without changing the mesh itself.
    pub(crate) fn deform(&mut self, id: EntityId, points: &[Vec3], point_of: &[u32]) {
        let Some(&handle) = self.ids.get(&id) else { return };
        let Ok(mut cache) = self.world.get::<&mut Tessellation>(handle) else { return };
        if point_of.len() == cache.mesh.triangles().positions.len() {
            cache.mesh.triangles_mut().deform(points, point_of);
            cache.bounds = bounds_of(points);
        }
    }

    /// Brings derived data up to date after commands ran.
    pub(crate) fn refresh(&mut self) {
        self.update_world_transforms();
        let mut stale = Vec::new();
        for (entity, source, cache) in
            self.world.query_mut::<(hecs::Entity, &MeshSource, Option<&mut Tessellation>)>()
        {
            match (source, cache) {
                (MeshSource::Primitive(_), None) => {}
                (MeshSource::Primitive(_), Some(_)) => stale.push((entity, None)),
                (_, Some(cache)) => cache.update(source),
                (_, None) => stale.push((entity, Tessellation::new(source))),
            }
        }
        for (entity, _) in
            self.world.query_mut::<(hecs::Entity, &Tessellation)>().without::<&MeshSource>()
        {
            stale.push((entity, None));
        }
        for (entity, cache) in stale {
            let _ = match cache {
                Some(cache) => self.world.insert_one(entity, cache).is_ok(),
                None => self.world.remove_one::<Tessellation>(entity).is_ok(),
            };
        }
    }

    /// Recomputes world transforms and inherited visibility for the whole hierarchy.
    pub(crate) fn update_world_transforms(&mut self) {
        let mut stack = std::mem::take(&mut self.stack);
        stack.clear();
        stack.extend(self.roots.iter().map(|&r| (r, Affine3A::IDENTITY, true)));
        while let Some((id, parent, parent_visible)) = stack.pop() {
            let Some(&handle) = self.ids.get(&id) else { continue };
            let Ok((local, world, visible, effective, links)) = self.world.query_one_mut::<(
                &Transform,
                &mut WorldTransform,
                &Visible,
                &mut EffectiveVisible,
                &Links,
            )>(handle) else {
                continue;
            };
            world.0 = parent * local.affine();
            effective.0 = parent_visible && visible.0;
            stack.extend(links.children.iter().map(|&c| (c, world.0, effective.0)));
        }
        self.stack = stack;
    }
}

pub(crate) fn bounds_of(positions: &[Vec3]) -> Aabb {
    Aabb::from_points(positions.iter().copied())
}

fn normalized(mut t: Transform) -> Transform {
    // Leave already-unit rotations bit-exact so undo restores identical values.
    if !t.rotation.is_normalized() {
        t.rotation = t.rotation.normalize();
    }
    t
}

fn validate_name(name: &str) -> Result<(), SceneError> {
    if name.trim().is_empty() {
        return Err(SceneError::InvalidValue("name must not be empty"));
    }
    if name.chars().count() > 128 {
        return Err(SceneError::InvalidValue("name must be at most 128 characters"));
    }
    Ok(())
}

pub(crate) fn validate_transform(t: &Transform) -> Result<(), SceneError> {
    if !(t.translation.is_finite() && t.rotation.is_finite() && t.scale.is_finite()) {
        return Err(SceneError::InvalidValue("transform values must be finite"));
    }
    if t.rotation.length_squared() < 1e-6 {
        return Err(SceneError::InvalidValue("rotation quaternion must not be zero"));
    }
    Ok(())
}

fn unit_range(v: f32) -> bool {
    (0.0..=1.0).contains(&v)
}

fn non_negative(v: Vec3) -> bool {
    v.is_finite() && v.min_element() >= 0.0
}

pub(crate) fn validate_material(m: &Material) -> Result<(), SceneError> {
    if !unit_range(m.metallic) || !unit_range(m.roughness) {
        return Err(SceneError::InvalidValue("metallic and roughness must be between 0 and 1"));
    }
    if !non_negative(m.base_color) || m.base_color.max_element() > 1.0 {
        return Err(SceneError::InvalidValue("base_color channels must be between 0 and 1"));
    }
    if !non_negative(m.emissive) || !(m.emissive_strength.is_finite() && m.emissive_strength >= 0.0)
    {
        return Err(SceneError::InvalidValue("emissive values must be finite and not negative"));
    }
    Ok(())
}

pub(crate) fn validate_light(l: &Light) -> Result<(), SceneError> {
    if !non_negative(l.color) || !(l.intensity.is_finite() && l.intensity >= 0.0) {
        return Err(SceneError::InvalidValue(
            "light colour and intensity must be finite and not negative",
        ));
    }
    if let LightKind::Point { range } = l.kind
        && !(range.is_finite() && range > 0.0)
    {
        return Err(SceneError::InvalidValue("light range must be greater than 0"));
    }
    Ok(())
}

pub(crate) fn validate_camera(c: &Camera) -> Result<(), SceneError> {
    if !(1.0..=170.0).contains(&c.fov_y_degrees) {
        return Err(SceneError::InvalidValue("fov_y_degrees must be between 1 and 170"));
    }
    if !(c.near.is_finite() && c.near >= 0.001) {
        return Err(SceneError::InvalidValue("near must be at least 0.001"));
    }
    Ok(())
}

pub(crate) fn validate_environment(e: &Environment) -> Result<(), SceneError> {
    if !(non_negative(e.zenith) && non_negative(e.horizon) && non_negative(e.ground)) {
        return Err(SceneError::InvalidValue("sky colours must be finite and not negative"));
    }
    if !(e.ambient.is_finite() && e.ambient >= 0.0) || !(-16.0..=16.0).contains(&e.exposure) {
        return Err(SceneError::InvalidValue(
            "ambient must not be negative and exposure must be between -16 and 16",
        ));
    }
    e.physics.validate()?;
    e.audio.validate()?;
    let f = &e.fog;
    let amounts = [f.density, f.height_falloff];
    if !(amounts.iter().all(|v| (0.0..=10.0).contains(v))
        && f.base_height.is_finite()
        && (-0.95..=0.95).contains(&f.anisotropy)
        && non_negative(f.color)
        && f.color.max_element() <= 1.0)
    {
        return Err(SceneError::InvalidValue(
            "fog density and falloff must be from 0 to 10, anisotropy from -0.95 to 0.95 and its \
             colour from 0 to 1",
        ));
    }
    Ok(())
}

fn validate_desc(d: &EntityDesc) -> Result<(), SceneError> {
    validate_name(&d.name)?;
    validate_transform(&d.transform)?;
    d.material.as_ref().map_or(Ok(()), validate_material)?;
    d.light.as_ref().map_or(Ok(()), validate_light)?;
    d.camera.as_ref().map_or(Ok(()), validate_camera)?;
    d.body.as_ref().map_or(Ok(()), Body::validate)?;
    d.joint.as_ref().map_or(Ok(()), Joint::validate)?;
    d.soft_body.as_ref().map_or(Ok(()), SoftBody::validate)?;
    d.character.as_ref().map_or(Ok(()), Character::validate)?;
    d.audio_listener.as_ref().map_or(Ok(()), AudioListener::validate)
}
