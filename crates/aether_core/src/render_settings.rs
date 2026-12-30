//! How the scene is rendered. These settings go through the command bus like every other change,
//! but are not undone. Those in [`SceneRendering`] are saved with the scene, so that exported
//! games look like the editor; the others belong to the session.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// What the renderer may ask of the graphics device.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RenderTier {
    /// Forward+ rendering that works everywhere, including browsers.
    #[default]
    Tier0,
    /// GPU-driven meshlets and a visibility buffer.
    Tier1,
    /// Everything: meshlet LODs, ReSTIR and volumetric fog.
    Tier2,
}

impl RenderTier {
    pub const ALL: [Self; 3] = [Self::Tier0, Self::Tier1, Self::Tier2];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Tier0 => "Tier 0",
            Self::Tier1 => "Tier 1",
            Self::Tier2 => "Tier 2",
        }
    }
}

/// What the viewport shows: the finished image, or something the renderer works with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DebugView {
    #[default]
    Lit,
    /// A colour for each meshlet. Needs Tier 1.
    Meshlets,
    /// A colour for each triangle. Needs Tier 1.
    Triangles,
    /// How many triangles are drawn over each other.
    Overdraw,
    /// The depth pyramid that hidden meshlets are found with. Needs Tier 1.
    HiZ,
    /// World-space normals.
    Normals,
}

impl DebugView {
    pub const ALL: [Self; 6] =
        [Self::Lit, Self::Meshlets, Self::Triangles, Self::Overdraw, Self::HiZ, Self::Normals];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Lit => "Lit",
            Self::Meshlets => "Meshlets",
            Self::Triangles => "Triangles",
            Self::Overdraw => "Overdraw",
            Self::HiZ => "Hi-Z",
            Self::Normals => "Normals",
        }
    }
    pub fn works_in(self, tier: RenderTier) -> bool {
        tier > RenderTier::Tier0 || !matches!(self, Self::Meshlets | Self::Triangles | Self::HiZ)
    }
}

/// How light that surfaces reflect onto each other is computed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GiMode {
    /// The best one for the tier and the device, see [`GiMode::resolve_on`].
    #[default]
    Auto,
    /// Light from the sky only, without shadows.
    Off,
    /// Rays through the image. Needs Tier 1; what the camera does not see has no influence.
    Ssgi,
    /// Rays that distance fields of the meshes guide past empty space. Needs Tier 1. Also sees
    /// what is outside of the image, and gives reflections.
    Sdf,
    /// Rays through the scene that share their results. Needs Tier 2.
    Restir,
}

impl GiMode {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Off, Self::Ssgi, Self::Sdf, Self::Restir];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Off => "Off",
            Self::Ssgi => "Screen space",
            Self::Sdf => "Distance fields",
            Self::Restir => "ReSTIR",
        }
    }
    /// The lowest tier that has it.
    pub const fn needs(self) -> RenderTier {
        match self {
            Self::Auto | Self::Off => RenderTier::Tier0,
            Self::Ssgi | Self::Sdf => RenderTier::Tier1,
            Self::Restir => RenderTier::Tier2,
        }
    }
    /// What this means in a tier on a device that nothing is known of; never `Auto`.
    pub fn resolve(self, tier: RenderTier) -> Self {
        match (self, tier) {
            (Self::Off, _) | (_, RenderTier::Tier0) => Self::Off,
            (Self::Sdf, _) => Self::Sdf,
            (Self::Ssgi, _) | (_, RenderTier::Tier1) => Self::Ssgi,
            _ => Self::Restir,
        }
    }
    /// What this means in a tier on a device; never `Auto`. Distance fields look better than
    /// screen space, but only graphics cards of their own are fast enough to prefer them.
    pub fn resolve_on(self, tier: RenderTier, support: &RenderSupport) -> Self {
        match (self, tier) {
            (Self::Auto | Self::Restir, RenderTier::Tier1) if support.is_strong() => Self::Sdf,
            _ => self.resolve(tier),
        }
    }
}

/// Which tiers the graphics device can run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderSupport {
    /// Used unless another tier is chosen.
    pub automatic: RenderTier,
    pub best: RenderTier,
    /// Why higher tiers than `best` are not available.
    pub missing: Cow<'static, str>,
}

impl RenderSupport {
    /// Whether the device has power to spare for light.
    pub fn is_strong(&self) -> bool {
        self.automatic >= RenderTier::Tier2
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderSettings {
    /// `None` picks the tier that suits the device.
    pub tier: Option<RenderTier>,
    /// Temporal anti-aliasing.
    pub taa: bool,
    pub debug_view: DebugView,
    pub gi: GiMode,
    /// Whether games do less than that on devices that are too weak for it.
    pub adapt_to_device: bool,
    /// How much graphics memory the renderer should stay below, in MiB. Only shown, not enforced.
    pub memory_budget: u32,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            tier: None,
            taa: true,
            debug_view: DebugView::Lit,
            gi: GiMode::Auto,
            adapt_to_device: true,
            memory_budget: 2048,
        }
    }
}

/// The settings that a scene file keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SceneRendering {
    /// Null picks the tier that suits the device. So does a tier that the device does not have.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<RenderTier>,
    /// Temporal anti-aliasing.
    pub taa: bool,
    /// How reflected light is computed, as far as the tier in use has it.
    pub gi: GiMode,
    /// Whether games use a lower tier and cheaper light on devices that are too weak for these
    /// choices. Without it, they do what was chosen on every device that can.
    pub adapt_to_device: bool,
}

impl Default for SceneRendering {
    fn default() -> Self {
        RenderSettings::default().of_scene()
    }
}

impl SceneRendering {
    /// A small number for each choice, 0 for the usual one.
    pub(crate) fn code(self) -> u64 {
        let tier = self.tier.map_or(0, |t| t as u64 + 1);
        u64::from(!self.taa)
            | tier << 1
            | (self.gi as u64) << 3
            | u64::from(!self.adapt_to_device) << 6
    }
}

/// Changes to some of the settings; omitted ones stay as they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RenderOptions {
    /// Temporal anti-aliasing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taa: Option<bool>,
    /// What the viewport shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug_view: Option<DebugView>,
    /// How reflected light is computed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gi: Option<GiMode>,
    /// Whether games do less than what was chosen on devices that are too weak for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapt_to_device: Option<bool>,
    /// Graphics memory in MiB that the profiler compares the renderer's own use with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_budget: Option<u32>,
}

impl RenderSettings {
    /// The part that is saved.
    pub fn of_scene(&self) -> SceneRendering {
        SceneRendering {
            tier: self.tier,
            taa: self.taa,
            gi: self.gi,
            adapt_to_device: self.adapt_to_device,
        }
    }

    pub(crate) fn take_over(&mut self, scene: SceneRendering) {
        let SceneRendering { tier, taa, gi, adapt_to_device } = scene;
        *self = Self { tier, taa, gi, adapt_to_device, ..*self };
    }

    pub fn apply(&mut self, options: &RenderOptions) {
        self.taa = options.taa.unwrap_or(self.taa);
        self.debug_view = options.debug_view.unwrap_or(self.debug_view);
        self.gi = options.gi.unwrap_or(self.gi);
        self.adapt_to_device = options.adapt_to_device.unwrap_or(self.adapt_to_device);
        self.memory_budget = options.memory_budget.unwrap_or(self.memory_budget).max(1);
    }
}
