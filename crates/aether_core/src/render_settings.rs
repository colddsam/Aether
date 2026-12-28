//! How the viewport is rendered. These settings belong to the session, not to the scene: they
//! go through the command bus like every other change, but are neither saved nor undone.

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
    /// The best one for the tier.
    #[default]
    Auto,
    /// Light from the sky only, without shadows.
    Off,
    /// Rays through the image. Needs Tier 1; what the camera does not see has no influence.
    Ssgi,
    /// Rays through the scene that share their results. Needs Tier 2.
    Restir,
}

impl GiMode {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Off, Self::Ssgi, Self::Restir];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Off => "Off",
            Self::Ssgi => "Screen space",
            Self::Restir => "ReSTIR",
        }
    }
    /// The lowest tier that has it.
    pub const fn needs(self) -> RenderTier {
        match self {
            Self::Auto | Self::Off => RenderTier::Tier0,
            Self::Ssgi => RenderTier::Tier1,
            Self::Restir => RenderTier::Tier2,
        }
    }
    /// What this means in a tier; never `Auto`.
    pub fn resolve(self, tier: RenderTier) -> Self {
        match (self, tier) {
            (Self::Off, _) | (_, RenderTier::Tier0) => Self::Off,
            (Self::Ssgi, _) | (_, RenderTier::Tier1) => Self::Ssgi,
            _ => Self::Restir,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderSettings {
    /// `None` picks the tier that suits the device.
    pub tier: Option<RenderTier>,
    /// Temporal anti-aliasing.
    pub taa: bool,
    pub debug_view: DebugView,
    pub gi: GiMode,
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
            memory_budget: 2048,
        }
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
    /// Graphics memory in MiB that the profiler compares the renderer's own use with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_budget: Option<u32>,
}

impl RenderSettings {
    pub fn apply(&mut self, options: &RenderOptions) {
        self.taa = options.taa.unwrap_or(self.taa);
        self.debug_view = options.debug_view.unwrap_or(self.debug_view);
        self.gi = options.gi.unwrap_or(self.gi);
        self.memory_budget = options.memory_budget.unwrap_or(self.memory_budget).max(1);
    }
}
