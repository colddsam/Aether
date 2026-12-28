//! The scene: a `hecs` archetype world plus stable IDs and an ordered hierarchy.
//!
//! Mutating methods are `pub(crate)`: outside this crate the only way to change
//! a scene is to dispatch an [`crate::EngineCommand`].

use std::collections::HashMap;

use glam::{Affine3A, Vec3};
use hecs::{Component, World};
use thiserror::Error;

use crate::components::*;
use crate::mesh::primitive_bounds;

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

/// One renderable, as handed to visitors of [`Scene::for_each_mesh`].
#[derive(Clone, Copy, Debug)]
pub struct MeshInstance {
    pub id: EntityId,
    pub primitive: Primitive,
    pub material: Material,
    pub world: Affine3A,
}

pub struct Scene {
    world: World,
    ids: HashMap<EntityId, hecs::Entity>,
    roots: Vec<EntityId>,
    next_id: u64,
    pub(crate) name: String,
    pub(crate) environment: Environment,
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
    pub fn mesh(&self, id: EntityId) -> Option<Primitive> {
        self.copied(id)
    }
    pub fn material(&self, id: EntityId) -> Option<Material> {
        self.copied(id)
    }
    pub fn light(&self, id: EntityId) -> Option<Light> {
        self.copied(id)
    }
    pub fn camera(&self, id: EntityId) -> Option<Camera> {
        self.copied(id)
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
            light: self.light(id),
            camera: self.camera(id),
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

    /// World-space bounds of this entity's own mesh.
    pub fn mesh_bounds(&self, id: EntityId) -> Option<Aabb> {
        Some(primitive_bounds(self.mesh(id)?).transformed(&self.world_transform(id)?))
    }

    /// World-space bounds of every mesh in the scene, or [`Aabb::EMPTY`].
    pub fn bounds(&self) -> Aabb {
        self.ids.keys().filter_map(|&id| self.mesh_bounds(id)).fold(Aabb::EMPTY, |a, b| a.union(&b))
    }

    /// Visits every visible mesh without allocating.
    pub fn for_each_mesh(&self, mut visit: impl FnMut(MeshInstance)) {
        let mut query = self.world.query::<(
            &EntityId,
            &Primitive,
            Option<&Material>,
            &WorldTransform,
            &EffectiveVisible,
        )>();
        for (&id, &primitive, material, world, visible) in query.iter() {
            if visible.0 {
                visit(MeshInstance {
                    id,
                    primitive,
                    material: material.copied().unwrap_or_default(),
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

        let mut builder = hecs::EntityBuilder::new();
        builder
            .add(*id)
            .add(Name(entity.name.clone()))
            .add(normalized(entity.transform))
            .add(WorldTransform(Affine3A::IDENTITY))
            .add(Visible(entity.visible))
            .add(EffectiveVisible(entity.visible))
            .add(Links { parent: *parent, children: Vec::new() });
        if let Some(c) = entity.mesh {
            builder.add(c);
        }
        if let Some(c) = entity.material {
            builder.add(c);
        }
        if let Some(c) = entity.light {
            builder.add(c);
        }
        if let Some(c) = entity.camera {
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
    Ok(())
}

fn validate_desc(d: &EntityDesc) -> Result<(), SceneError> {
    validate_name(&d.name)?;
    validate_transform(&d.transform)?;
    d.material.as_ref().map_or(Ok(()), validate_material)?;
    d.light.as_ref().map_or(Ok(()), validate_light)?;
    d.camera.as_ref().map_or(Ok(()), validate_camera)
}
