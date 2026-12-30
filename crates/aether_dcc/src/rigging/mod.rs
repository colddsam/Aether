//! Building skeletons and tying meshes to them.

mod clips;
mod edit;
mod heat;
mod weights;

pub use clips::{
    BoneKey, ClipEdit, EditedClips, LONGEST_CLIP, SAME_MOMENT, ShapeKey, edit_clips, key_times,
};
pub use edit::{EditedRig, Home, NewBone, RigEdit, edit_rig, new_rig};
pub use heat::{WeightJob, automatic_weights, bone_lines};
pub use weights::{PaintWeights, VertexWeights, WeightEdit, WeightStroke, edit_weights};
