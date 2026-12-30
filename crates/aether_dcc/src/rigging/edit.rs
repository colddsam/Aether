//! Changes to the bones of a rig. Meshes keep their shape, and clips keep their movement
//! relative to the resting pose, whatever happens to the bones.

use aether_asset::rig::{Bone, BonePose, Channel, Clip, Interpolation, Property, Rig};
use glam::{Affine3A, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::ops::DccError;

pub(super) const LONGEST_NAME: usize = 128;

/// A bone to be made. Its place is relative to the parent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct NewBone {
    /// Different from those of the other bones.
    pub name: String,
    /// Index of an earlier bone, or null for a root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u16>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 3]"))]
    pub translation: Vec3,
    /// Unit quaternion, `[x, y, z, w]`.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(with = "[f32; 4]"))]
    pub rotation: Quat,
}

/// One change to a skeleton. Bones are given by their index after the changes before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum RigEdit {
    /// Add a bone as the last one. Skins of the rig know it from then on, without any weight.
    AddBone(NewBone),
    /// Remove a bone. Its children, weights and what hangs on it go to its parent, or to its
    /// first child if it has none.
    RemoveBone {
        bone: u16,
    },
    RenameBone {
        bone: u16,
        name: String,
    },
    /// Hang a bone below another one, or make it a root with null. It stays where it is. Bones
    /// are renumbered if the new parent came later.
    SetParent {
        bone: u16,
        parent: Option<u16>,
    },
    /// Change where a bone rests, relative to its parent. Meshes keep their shape. What is
    /// omitted stays.
    SetRest {
        bone: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schema", schemars(with = "Option<[f32; 3]>"))]
        translation: Option<Vec3>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schema", schemars(with = "Option<[f32; 4]>"))]
        rotation: Option<Quat>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schema", schemars(with = "Option<[f32; 3]>"))]
        scale: Option<Vec3>,
        /// Leave the bones below where they are instead of taking them along.
        #[serde(default)]
        keep_children: bool,
    },
}

/// What became of a bone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Home {
    /// Its new index, or that of the bone that took its place.
    pub bone: u16,
    pub removed: bool,
    /// The way from a removed bone to the one that took its place.
    pub way: Affine3A,
}

pub struct EditedRig {
    pub rig: Rig,
    /// For each bone that there was.
    pub homes: Vec<Home>,
}

/// Makes a rig that only has bones.
pub fn new_rig(bones: &[NewBone]) -> Result<Rig, DccError> {
    let mut rig = Rig::default();
    for bone in bones {
        add(&mut rig, bone)?;
    }
    rig.validate()?;
    Ok(rig)
}

pub fn edit_rig(rig: &Rig, edits: &[RigEdit]) -> Result<EditedRig, DccError> {
    let stay = |bone| Home { bone, removed: false, way: Affine3A::IDENTITY };
    let homes = (0..rig.bones.len() as u16).map(stay).collect();
    let mut edited = EditedRig { rig: rig.clone(), homes };
    for edit in edits {
        edited.apply(edit)?;
    }
    edited.rig.validate()?;
    Ok(edited)
}

fn check_name(rig: &Rig, name: &str) -> Result<(), DccError> {
    if name.trim().is_empty() || name.chars().count() > LONGEST_NAME {
        return Err("bones need names of 1 to 128 characters".into());
    }
    if rig.bone_named(name).is_some() {
        return Err(DccError::Refused(format!("there already is a bone named {name}")));
    }
    Ok(())
}

pub(super) fn unit(rotation: Quat) -> Result<Quat, DccError> {
    if !rotation.is_finite() || rotation.length_squared() < 1e-6 {
        return Err("the rotation of a bone must be finite and not zero".into());
    }
    Ok(rotation.normalize())
}

fn pose(affine: &Affine3A) -> BonePose {
    let (scale, rotation, translation) = affine.to_scale_rotation_translation();
    BonePose { translation, rotation: rotation.normalize(), scale }
}

fn inverse(place: &Affine3A) -> Result<Affine3A, DccError> {
    let back = place.inverse();
    if place.matrix3.determinant() == 0.0 || !back.is_finite() {
        return Err("bones cannot be edited while one of them has no size".into());
    }
    Ok(back)
}

fn add(rig: &mut Rig, new: &NewBone) -> Result<(), DccError> {
    check_name(rig, &new.name)?;
    if rig.bones.len() >= Rig::MAX_BONES {
        return Err("a rig can have at most 4096 bones".into());
    }
    if new.parent.is_some_and(|p| usize::from(p) >= rig.bones.len()) {
        return Err("the parent of a bone has to be an earlier one".into());
    }
    let rest =
        BonePose { translation: new.translation, rotation: unit(new.rotation)?, scale: Vec3::ONE };
    rig.bones.push(Bone { name: new.name.clone(), parent: new.parent, rest });
    Ok(())
}

impl EditedRig {
    fn check(&self, bone: u16) -> Result<usize, DccError> {
        let index = usize::from(bone);
        if index >= self.rig.bones.len() {
            return Err(DccError::Refused(format!("the rig has no bone {bone}")));
        }
        Ok(index)
    }

    fn apply(&mut self, edit: &RigEdit) -> Result<(), DccError> {
        match edit {
            RigEdit::AddBone(new) => {
                add(&mut self.rig, new)?;
                let bone = self.rig.bones.len() - 1;
                let back = inverse(&self.rig.rest_places()[bone])?;
                for skin in &mut self.rig.skins {
                    skin.bones.push(bone as u16);
                    skin.binds.push(back * inverse(&skin.to_mesh)?);
                }
                Ok(())
            }
            RigEdit::RenameBone { bone, name } => {
                let bone = self.check(*bone)?;
                if self.rig.bones[bone].name != *name {
                    check_name(&self.rig, name)?;
                    self.rig.bones[bone].name.clone_from(name);
                }
                Ok(())
            }
            &RigEdit::RemoveBone { bone } => self.remove(bone),
            &RigEdit::SetParent { bone, parent } => self.set_parent(bone, parent),
            &RigEdit::SetRest { bone, translation, rotation, scale, keep_children } => {
                let index = self.check(bone)?;
                let before = self.rig.bones.clone();
                let places = self.rig.rest_places();
                let rest = &mut self.rig.bones[index].rest;
                rest.translation = translation.unwrap_or(rest.translation);
                rest.rotation = rotation.map_or(Ok(rest.rotation), unit)?;
                rest.scale = scale.unwrap_or(rest.scale);
                if keep_children {
                    let above = before[index].parent;
                    let above = above.map_or(Affine3A::IDENTITY, |p| places[usize::from(p)]);
                    let back = inverse(&(above * self.rig.bones[index].rest.affine()))?;
                    for (child, place) in self.rig.bones.iter_mut().zip(&places) {
                        if child.parent == Some(bone) {
                            child.rest = pose(&(back * *place));
                        }
                    }
                }
                self.settle(&before, &places)
            }
        }
    }

    fn set_parent(&mut self, bone: u16, parent: Option<u16>) -> Result<(), DccError> {
        let index = self.check(bone)?;
        let before = self.rig.bones.clone();
        let places = self.rig.rest_places();
        let mut back = Affine3A::IDENTITY;
        if let Some(parent) = parent {
            back = inverse(&places[self.check(parent)?])?;
            if self.rig.is_below(parent, bone) {
                return Err("a bone cannot hang below itself".into());
            }
        }
        if before[index].parent == parent {
            return Ok(());
        }
        self.rig.bones[index].parent = parent;
        self.rig.bones[index].rest = pose(&(back * places[index]));
        // Places can only be worked out once parents come first again.
        let order = self.order();
        let sort = |all: &[Affine3A]| order.iter().map(|&b| all[b]).collect::<Vec<_>>();
        let (places, before) =
            (sort(&places), order.iter().map(|&b| before[b].clone()).collect::<Vec<_>>());
        self.renumber(&order);
        self.settle(&before, &places)
    }

    fn remove(&mut self, bone: u16) -> Result<(), DccError> {
        let index = self.check(bone)?;
        let removed = self.rig.bones[index].clone();
        let is_child = |b: &Bone| b.parent == Some(bone);
        let child = self.rig.bones.iter().position(is_child).map(|i| i as u16);
        let other = (0..self.rig.bones.len() as u16).find(|&b| b != bone);
        let Some(heir) = removed.parent.or(child).or(other) else {
            return Err("a rig needs at least one bone".into());
        };
        let before = self.rig.bones.clone();
        let places = self.rig.rest_places();
        let way = inverse(&places[usize::from(heir)])? * places[index];
        for child in self.rig.bones.iter_mut().filter(|b| b.parent == Some(bone)) {
            child.parent = removed.parent;
            child.rest = pose(&(removed.rest.affine() * child.rest.affine()));
        }
        self.settle(&before, &places)?;
        // A skin may then have the same bone twice, which moves its points all the same.
        for skin in &mut self.rig.skins {
            for (of, bind) in skin.bones.iter_mut().zip(&mut skin.binds) {
                if *of == bone {
                    (*of, *bind) = (heir, way * *bind);
                }
            }
        }
        for clip in &mut self.rig.clips {
            let is_left = |c: &&Channel| c.property == Property::Weight || c.bone != bone;
            let left = clip.channels().iter().filter(is_left).cloned().collect();
            *clip = Clip::new(std::mem::take(&mut clip.name), left);
        }
        for home in self.homes.iter_mut().filter(|h| h.bone == bone) {
            *home = Home { bone: heir, removed: true, way: way * home.way };
        }
        let order: Vec<usize> = (0..self.rig.bones.len()).filter(|&b| b != index).collect();
        self.renumber(&order);
        Ok(())
    }

    /// Keeps meshes and movements as they were after bones got other resting places.
    fn settle(&mut self, before: &[Bone], places: &[Affine3A]) -> Result<(), DccError> {
        let new_places = self.rig.rest_places();
        for skin in &mut self.rig.skins {
            for (&bone, bind) in skin.bones.iter().zip(&mut skin.binds) {
                let (old, new) = (&places[usize::from(bone)], &new_places[usize::from(bone)]);
                if old != new {
                    *bind = inverse(new)? * *old * *bind;
                }
            }
        }
        let rests: Vec<[BonePose; 2]> =
            before.iter().zip(&self.rig.bones).map(|(old, new)| [old.rest, new.rest]).collect();
        for clip in &mut self.rig.clips {
            let moves =
                |c: &Channel| c.property != Property::Weight && differ(&rests[usize::from(c.bone)]);
            if !clip.channels().iter().any(moves) {
                continue;
            }
            let mut channels = clip.channels().to_vec();
            for channel in channels.iter_mut().filter(|c| moves(c)) {
                carry(channel, &rests[usize::from(channel.bone)])?;
            }
            *clip = Clip::new(std::mem::take(&mut clip.name), channels);
        }
        Ok(())
    }

    /// Old numbers of the bones in an order that has parents first. Others keep their order.
    fn order(&self) -> Vec<usize> {
        let bones = &self.rig.bones;
        let mut order = Vec::with_capacity(bones.len());
        let mut placed = vec![false; bones.len()];
        while order.len() < bones.len() {
            for (i, bone) in bones.iter().enumerate() {
                if !placed[i] && bone.parent.is_none_or(|p| placed[usize::from(p)]) {
                    placed[i] = true;
                    order.push(i);
                }
            }
        }
        order
    }

    /// Puts bones into an order, given by their old numbers. Nothing may use those left out.
    fn renumber(&mut self, order: &[usize]) {
        let mut numbers = vec![0u16; self.rig.bones.len()];
        for (new, &old) in order.iter().enumerate() {
            numbers[old] = new as u16;
        }
        let update = |bone: &mut u16| *bone = numbers[usize::from(*bone)];
        self.rig.bones = order.iter().map(|&b| self.rig.bones[b].clone()).collect();
        self.rig.bones.iter_mut().filter_map(|b| b.parent.as_mut()).for_each(update);
        self.rig.skins.iter_mut().flat_map(|s| &mut s.bones).for_each(update);
        self.homes.iter_mut().for_each(|h| update(&mut h.bone));
        for clip in &mut self.rig.clips {
            let mut channels = clip.channels().to_vec();
            for channel in channels.iter_mut().filter(|c| c.property != Property::Weight) {
                update(&mut channel.bone);
            }
            *clip = Clip::new(std::mem::take(&mut clip.name), channels);
        }
    }
}

fn differ([old, new]: &[BonePose; 2]) -> bool {
    old != new
}

/// Lets the keys of a bone differ from its new resting pose as they did from the old one.
fn carry(channel: &mut Channel, [old, new]: &[BonePose; 2]) -> Result<(), DccError> {
    let way = new.affine() * inverse(&old.affine())?;
    let turn = new.rotation * old.rotation.inverse();
    let growth = new.scale / old.scale;
    let width = channel.width();
    let parts = if channel.interpolation == Interpolation::Cubic { 3 } else { 1 };
    for (i, value) in channel.values.chunks_exact_mut(width).enumerate() {
        // Around the value of a cubic key are its tangents, which have no place.
        let is_tangent = parts == 3 && i % 3 != 1;
        match channel.property {
            Property::Translation => {
                let v = Vec3::from_slice(value);
                let v = if is_tangent { way.transform_vector3(v) } else { way.transform_point3(v) };
                value.copy_from_slice(&v.to_array());
            }
            // The product is linear, so it also suits tangents.
            Property::Rotation => {
                value.copy_from_slice(&(turn * Quat::from_slice(value)).to_array());
            }
            Property::Scale => {
                value.copy_from_slice(&(Vec3::from_slice(value) * growth).to_array());
            }
            Property::Weight => {}
        }
    }
    Ok(())
}
