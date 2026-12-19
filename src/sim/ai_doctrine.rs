// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Single-player AI System Overhaul: 40 Faction AI Doctrine Presets, decoupled
//! Build Mode / Production Speed / Script Profile controls, per-house doctrine
//! assignments, and multi-target Tactical Beacons (up to 8).
//!
//! Pure deterministic simulation types — no render/UI/audio dependencies.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::rules::object_type::{ObjectCategory, ObjectType};
use crate::rules::ruleset::RuleSet;
use crate::sim::houses::Houses;
use crate::sim::intern::InternedId;

#[path = "ai_doctrine_ext.rs"]
mod ai_doctrine_ext;
pub use ai_doctrine_ext::*;

/// Maximum number of simultaneous active tactical beacons (`GroundAttack` /
/// `AirSuperiority` / `DefendRally`).
pub const MAX_AI_TACTICAL_BEACONS: usize = 8;

/// Diplomatic allegiance of a dynamically deployed AI commander.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiSpawnAllegiance {
    /// Allied with the human player (`友方辅助AI`).
    #[default]
    AllyHelper = 0,
    /// Allied with enemy AI houses, hostile to the player (`敌方增援AI`).
    EnemyReinforcement = 1,
    /// Hostile to everyone in a free-for-all (`独立混战军阀`).
    IndependentWarlord = 2,
}

impl AiSpawnAllegiance {
    pub const ALL: [Self; 3] = [
        Self::AllyHelper,
        Self::EnemyReinforcement,
        Self::IndependentWarlord,
    ];

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::EnemyReinforcement,
            2 => Self::IndependentWarlord,
            _ => Self::AllyHelper,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::AllyHelper => Self::EnemyReinforcement,
            Self::EnemyReinforcement => Self::IndependentWarlord,
            Self::IndependentWarlord => Self::AllyHelper,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::AllyHelper => "友方辅助AI",
            Self::EnemyReinforcement => "敌方增援AI",
            Self::IndependentWarlord => "独立混战军阀",
        }
    }

    pub const fn short_label_zh(self) -> &'static str {
        match self {
            Self::AllyHelper => "友方",
            Self::EnemyReinforcement => "敌方",
            Self::IndependentWarlord => "混战",
        }
    }
}

/// Base construction mode, decoupled from [`AiProdSpeed`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiBuildMode {
    /// Vanilla base planning: no cliff-jumping, no clutter bulldozing, standard factory caps.
    #[default]
    Conservative = 0,
    /// Aggressive expansion: cliff-jumping placement, clutter bulldozing, dense multi-factory spam.
    BugRush = 1,
}

impl AiBuildMode {
    pub const ALL: [Self; 2] = [Self::Conservative, Self::BugRush];

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::BugRush,
            _ => Self::Conservative,
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Conservative => Self::BugRush,
            Self::BugRush => Self::Conservative,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Conservative => "保守建设",
            Self::BugRush => "Bug级暴铺建设",
        }
    }

    pub const fn short_label_zh(self) -> &'static str {
        match self {
            Self::Conservative => "保守",
            Self::BugRush => "暴铺",
        }
    }

    /// Whether AI placement may jump cliffs/elevation tiers.
    pub const fn allows_cliff_jump(self) -> bool {
        matches!(self, Self::BugRush)
    }

    /// Whether AI base construction may bulldoze non-protected map clutter/ruins.
    pub const fn allows_clutter_bulldoze(self) -> bool {
        matches!(self, Self::BugRush)
    }

    /// Whether AI base planner expands ultra-dense multiple factories.
    pub const fn allows_dense_multi_factory(self) -> bool {
        matches!(self, Self::BugRush)
    }
}

/// AI production speed multiplier, strictly decoupled from [`AiBuildMode`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiProdSpeed {
    /// Vanilla 1x build speed.
    #[default]
    Normal1x = 0,
    /// 2x faster production (`build_time / 2`).
    Fast2x = 1,
    /// 4x faster production (`build_time / 4`).
    Ultra4x = 2,
    /// +1000% burst production (`build_time / 11`).
    Burst1000 = 3,
}

impl AiProdSpeed {
    pub const ALL: [Self; 4] = [
        Self::Normal1x,
        Self::Fast2x,
        Self::Ultra4x,
        Self::Burst1000,
    ];

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Fast2x,
            2 => Self::Ultra4x,
            3 => Self::Burst1000,
            _ => Self::Normal1x,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Normal1x => Self::Fast2x,
            Self::Fast2x => Self::Ultra4x,
            Self::Ultra4x => Self::Burst1000,
            Self::Burst1000 => Self::Normal1x,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Normal1x => "标准困难电脑",
            Self::Fast2x => "2倍生产速度",
            Self::Ultra4x => "4倍生产速度",
            Self::Burst1000 => "Bug级建造",
        }
    }

    /// Default [`AiBuildMode`] paired with this preset tier when selected in the UI.
    /// `Burst1000` ("Bug级建造") automatically enables rule-breaking construction
    /// (`BugRush`), while the first three tiers default to standard `Conservative`
    /// construction (still manually overridable via `AiSetBuildMode`).
    pub const fn default_build_mode(self) -> AiBuildMode {
        match self {
            Self::Burst1000 => AiBuildMode::BugRush,
            Self::Normal1x | Self::Fast2x | Self::Ultra4x => AiBuildMode::Conservative,
        }
    }

    /// Starting credits for a newly spawned dynamic AI under this tier.
    pub const fn starting_credits(self, bug_rush: bool) -> i32 {
        match self {
            Self::Normal1x => {
                if bug_rush {
                    30_000
                } else {
                    15_000
                }
            }
            Self::Fast2x => {
                if bug_rush {
                    40_000
                } else {
                    30_000
                }
            }
            Self::Ultra4x => 45_000,
            Self::Burst1000 => 65_000,
        }
    }

    /// Periodic anti-stall credit stipend `(min_balance, grant_amount, every_frames)`
    /// for Skirmish dynamic AIs (which still mine ore normally).
    pub const fn credit_stipend(self, bug_rush: bool) -> (i32, i32, u32) {
        match self {
            Self::Normal1x => {
                if bug_rush {
                    (12_000, 10_000, 90)
                } else {
                    (3_000, 2_500, 150)
                }
            }
            Self::Fast2x => (18_000, 14_000, 60),
            Self::Ultra4x => (30_000, 24_000, 40),
            Self::Burst1000 => (50_000, 40_000, 15),
        }
    }

    /// Deterministic zero-mining quantitative income `(credits_per_sec, balance_cap)`
    /// for dynamically summoned Campaign AIs (evaluated at 15 native logic ticks/sec
    /// with exact remainder retention and strict cap clamping).
    pub const fn campaign_quantitative_income(self, bug_rush: bool) -> (i32, i32) {
        match self {
            Self::Normal1x => {
                if bug_rush {
                    (360, 18_000)
                } else {
                    (180, 10_000)
                }
            }
            Self::Fast2x => (450, 18_000),
            Self::Ultra4x => (1_000, 32_000),
            Self::Burst1000 => (3_000, 60_000),
        }
    }

    /// Per-house live combat unit soft cap (anti-lag & anti-traffic-jam guardrail).
    pub const fn per_house_combat_cap(self) -> usize {
        match self {
            Self::Normal1x => 48,
            Self::Fast2x => 72,
            Self::Ultra4x => 96,
            Self::Burst1000 => 110,
        }
    }

    /// Global live combat unit budget shared across ALL dynamic AI houses combined so
    /// deploying 3-5 high-tier / Bug-grade AIs stays fluid instead of pathfinding-lagging.
    pub const fn global_dynamic_ai_combat_budget(self) -> usize {
        match self {
            Self::Normal1x => 180,
            Self::Fast2x => 220,
            Self::Ultra4x => 260,
            Self::Burst1000 => 280,
        }
    }

    /// Default `(primary_sw_cap, secondary_sw_cap)` target counts for dynamic AI houses
    /// across all 4 speed tiers when superweapons are enabled:
    /// - `1x`: 1 primary + 1 secondary (rebuilds missing/evicted stock nodes)
    /// - `2x`: 2 primary + 1 secondary
    /// - `4x`: 3 primary + 2 secondary
    /// - `11x` / `bug_rush`: 5 primary + 3 secondary
    pub const fn superweapon_caps(self, bug_rush: bool) -> (usize, usize) {
        if bug_rush || matches!(self, Self::Burst1000) {
            return (5, 3);
        }
        match self {
            Self::Normal1x => (1, 1),
            Self::Fast2x => (2, 1),
            Self::Ultra4x => (3, 2),
            Self::Burst1000 => (5, 3),
        }
    }

    /// Extra industrial / superweapon expansion caps for this tier:
    /// `Some((wf_cap, rax_cap, air_cap, sw_cap, sec_sw_cap, max_plan_nodes))`.
    /// Returns `None` for standard Hard AI (`Normal1x` + `Conservative`) so it follows
    /// normal base planning without multi-factory spam.
    /// Even in `Burst1000` ("Bug级建造"), caps stay strictly bounded (`<= 72` nodes,
    /// `<= 6` War Factories) so construction feels aggressively rule-breaking without
    /// drowning the simulation in 200+ idle factories.
    pub const fn extra_factory_caps(
        self,
        bug_rush: bool,
    ) -> Option<(usize, usize, usize, usize, usize, usize)> {
        if bug_rush || matches!(self, Self::Burst1000) {
            return Some((6, 4, 3, 5, 3, 72));
        }
        match self {
            Self::Normal1x => None,
            Self::Fast2x => Some((2, 2, 2, 2, 1, 56)),
            Self::Ultra4x => Some((4, 3, 2, 3, 2, 64)),
            Self::Burst1000 => Some((6, 4, 3, 5, 3, 72)),
        }
    }

    /// Tier-scaled `(t2_bonus, t3_bonus)` score boosts in unit selection so higher tiers
    /// field authentic high-tech armies instead of cheap laggy T1 swarms.
    pub const fn t2_t3_score_bonus(self) -> (u32, u32) {
        match self {
            Self::Normal1x => (45, 85),
            Self::Fast2x => (60, 110),
            Self::Ultra4x => (75, 135),
            Self::Burst1000 => (90, 165),
        }
    }

    /// Whether this tier automatically keeps dynamic AI power topped up via `AuxPower`
    /// if burst construction ever dips into low power.
    pub const fn auto_power_guarantee(self) -> bool {
        matches!(self, Self::Burst1000)
    }

    /// Integer production speed multiplier (`1`, `2`, `4`, `11`).
    pub const fn speed_multiplier(self) -> u16 {
        match self {
            Self::Normal1x => 1,
            Self::Fast2x => 2,
            Self::Ultra4x => 4,
            Self::Burst1000 => 11,
        }
    }

    /// 16.16 fixed-point `module_build_time` factor for `HouseState::set_module_build_time`.
    /// `Normal1x` returns `None` to leave vanilla timing untouched.
    pub const fn build_time_factor(self) -> Option<i64> {
        match self {
            Self::Normal1x => None,
            Self::Fast2x => Some((1_i64 << 16) / 2),
            Self::Ultra4x => Some((1_i64 << 16) / 4),
            Self::Burst1000 => Some((1_i64 << 16) / 11),
        }
    }
}

/// High-level AI script / tactical behavior profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiScriptProfile {
    /// Vanilla `ai*.ini` / `aimd.ini` trigger & taskforce scripting.
    #[default]
    VanillaScript = 0,
    /// Autonomous combined-arms tactical coordination.
    AutonomousTactical = 1,
    /// Defensive frontline hold & escort around base / defend beacons.
    FrontlineHold = 2,
    /// Eco-tech rush straight into T3 labs, epic units, and superweapons.
    TechRush = 3,
    /// High-priority decapitation strikes targeting enemy ConYards, Labs, and Superweapons.
    Decapitation = 4,
}

impl AiScriptProfile {
    pub const ALL: [Self; 5] = [
        Self::VanillaScript,
        Self::AutonomousTactical,
        Self::FrontlineHold,
        Self::TechRush,
        Self::Decapitation,
    ];

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::AutonomousTactical,
            2 => Self::FrontlineHold,
            3 => Self::TechRush,
            4 => Self::Decapitation,
            _ => Self::VanillaScript,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::VanillaScript => Self::AutonomousTactical,
            Self::AutonomousTactical => Self::FrontlineHold,
            Self::FrontlineHold => Self::TechRush,
            Self::TechRush => Self::Decapitation,
            Self::Decapitation => Self::VanillaScript,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::VanillaScript => "原版剧本(自动识别)",
            Self::AutonomousTactical => "全自动战术协同",
            Self::FrontlineHold => "前线填线协防",
            Self::TechRush => "直奔高科决战",
            Self::Decapitation => "重点斩首突袭",
        }
    }

    pub const fn short_label_zh(self) -> &'static str {
        match self {
            Self::VanillaScript => "原版剧本",
            Self::AutonomousTactical => "战术自主",
            Self::FrontlineHold => "前线协防",
            Self::TechRush => "高科决战",
            Self::Decapitation => "重点斩首",
        }
    }

    /// Attack wave threshold adjustment relative to a preset's base threshold.
    pub const fn threshold_delta(self) -> i8 {
        match self {
            Self::VanillaScript => 0,
            Self::AutonomousTactical => -1,
            Self::FrontlineHold => 4,
            Self::TechRush => 3,
            Self::Decapitation => -2,
        }
    }
}

/// Tech progression tempo for an AI doctrine preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiTechTempo {
    /// Early-game T1 unit flood and continuous pressure.
    T1Spam = 0,
    /// Balanced T2 mid-game mechanized / combined-arms timing.
    #[default]
    T2Mid = 1,
    /// Fast climb to T3 Battle Lab / Tech Center, heavy armor, air, and epics.
    T3HighTech = 2,
}

impl AiTechTempo {
    pub const ALL: [Self; 3] = [Self::T1Spam, Self::T2Mid, Self::T3HighTech];

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::T1Spam => "T1速攻",
            Self::T2Mid => "T2中期",
            Self::T3HighTech => "T3高科",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::T1Spam => "T1",
            Self::T2Mid => "T2",
            Self::T3HighTech => "T3",
        }
    }
}

/// Relative production role weights (`0..=100` each) guiding AI unit choices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct AiRoleWeights {
    pub infantry: u8,
    pub light_armor: u8,
    pub heavy_armor: u8,
    pub artillery: u8,
    pub anti_air: u8,
    pub fighter: u8,
    pub bomber: u8,
    pub superweapon: u8,
}

impl AiRoleWeights {
    pub const fn new(
        infantry: u8,
        light_armor: u8,
        heavy_armor: u8,
        artillery: u8,
        anti_air: u8,
        fighter: u8,
        bomber: u8,
        superweapon: u8,
    ) -> Self {
        Self {
            infantry,
            light_armor,
            heavy_armor,
            artillery,
            anti_air,
            fighter,
            bomber,
            superweapon,
        }
    }

    pub const fn total(&self) -> u32 {
        self.infantry as u32
            + self.light_armor as u32
            + self.heavy_armor as u32
            + self.artillery as u32
            + self.anti_air as u32
            + self.fighter as u32
            + self.bomber as u32
            + self.superweapon as u32
    }

    /// Short Chinese role tag of the highest weight axis for compact UI badges.
    pub const fn dominant_role_zh(&self) -> &'static str {
        let mut best = self.infantry;
        let mut tag = "步兵";
        if self.light_armor > best {
            best = self.light_armor;
            tag = "轻甲";
        }
        if self.heavy_armor > best {
            best = self.heavy_armor;
            tag = "重甲";
        }
        if self.artillery > best {
            best = self.artillery;
            tag = "炮兵";
        }
        if self.anti_air > best {
            best = self.anti_air;
            tag = "防空";
        }
        if self.fighter > best {
            best = self.fighter;
            tag = "制空";
        }
        if self.bomber > best {
            best = self.bomber;
            tag = "重轰";
        }
        if self.superweapon > best {
            tag = "超武";
        }
        tag
    }
}

/// One of the 5 core, attribute-driven AI tactical styles shared across all 4 factions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiTacticalStyle {
    /// 1. 地面全装甲 + 兵营只出飞行步兵
    #[default]
    ArmorPlusFlyingInfantry = 0,
    /// 2. 地面步坦协同推进
    InfantryArmorCombined = 1,
    /// 3. 地面防御建筑延展攻击 + 装甲层层推进
    BunkerCrawlArmorPush = 2,
    /// 4. 大量机场空军进攻 + 重工偏好装甲飞行单位
    MassAirAndFlyingArmor = 3,
    /// 5. 大量海军 + 大量机场空军 + 重工优先两栖单位
    NavalAirAmphibious = 4,
}

impl AiTacticalStyle {
    pub const ALL: [Self; 5] = [
        Self::ArmorPlusFlyingInfantry,
        Self::InfantryArmorCombined,
        Self::BunkerCrawlArmorPush,
        Self::MassAirAndFlyingArmor,
        Self::NavalAirAmphibious,
    ];

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::ArmorPlusFlyingInfantry => "全装甲 · 兵营只出飞行兵（重甲主力 + 飞行步兵）",
            Self::InfantryArmorCombined => "步坦协同推进（地面步兵阵线 + 主战装甲配合）",
            Self::BunkerCrawlArmorPush => "防御延伸 · 装甲推进（防御塔朝敌延展 + 装甲层层推线）",
            Self::MassAirAndFlyingArmor => "大量机场 · 装甲飞行重工（多机场空军 + 重工飞行载具）",
            Self::NavalAirAmphibious => "海空协同 · 两栖重工（多船厂海军 + 多机场 + 两栖载具）",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::ArmorPlusFlyingInfantry => "全甲飞兵",
            Self::InfantryArmorCombined => "步坦协同",
            Self::BunkerCrawlArmorPush => "推塔装甲",
            Self::MassAirAndFlyingArmor => "空军飞甲",
            Self::NavalAirAmphibious => "海空两栖",
        }
    }
}

/// Whether `obj` is a flying / jumpjet / hover-airborne unit (flying infantry like Rocketeers,
/// or War-Factory armored fliers like Kirovs, Discs, Gunships, Cryocopters, etc.).
pub fn is_flying_unit(obj: &ObjectType) -> bool {
    use crate::rules::locomotor_type::{LocomotorKind, SpeedType};
    obj.jumpjet
        || obj.considered_aircraft
        || matches!(obj.locomotor, LocomotorKind::Jumpjet | LocomotorKind::Fly)
        || obj.speed_type == SpeedType::Winged
}

/// Whether `obj` is an amphibious or hover ground/sea vehicle capable of crossing water
/// to support naval operations (excluding water-only ships and pure aircraft).
pub fn is_amphibious_unit(obj: &ObjectType) -> bool {
    use crate::rules::locomotor_type::{LocomotorKind, MovementZone, SpeedType};
    if obj.naval || is_flying_unit(obj) {
        return false;
    }
    matches!(obj.speed_type, SpeedType::Amphibious | SpeedType::Hover)
        || obj.locomotor == LocomotorKind::Hover
        || matches!(
            obj.movement_zone,
            MovementZone::Amphibious
                | MovementZone::AmphibiousCrusher
                | MovementZone::AmphibiousDestroyer
        )
}

/// Static definition of one of the 20 core AI tactical doctrines (5 core styles × 4 factions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiDoctrinePreset {
    pub id: &'static str,
    pub name_zh: &'static str,
    /// `0` = Allied, `1` = Soviet, `2` = Yuri/3rd, `3` = 4th Side.
    pub side_index: i32,
    /// Preferred subfaction country ID when spawning this side.
    pub country_hint: &'static str,
    pub style: AiTacticalStyle,
    pub tempo: AiTechTempo,
    /// Optional legacy unit hints (empty for pure engine-attribute-driven core doctrines).
    pub preferred_units: &'static [&'static str],
    pub weights: AiRoleWeights,
    /// Minimum assembled combat units before launching a coordinated attack wave.
    pub attack_threshold: u8,
    /// Optional extended commander production, staging, and micro-control schema
    /// (`&AiPresetExt::EMPTY` on built-in vanilla YR presets).
    pub ext: &'static AiPresetExt,
}

impl AiDoctrinePreset {
    pub const fn side_label_zh(&self) -> &'static str {
        side_name_zh(self.side_index)
    }

    /// Rank (0 = highest priority) of `type_id` in `preferred_units`, case-insensitive.
    pub fn preferred_unit_rank(&self, type_id: &str) -> Option<usize> {
        self.preferred_units
            .iter()
            .position(|u| u.eq_ignore_ascii_case(type_id))
    }

    pub fn matches_preferred_unit(&self, type_id: &str) -> bool {
        self.preferred_unit_rank(type_id).is_some()
    }

    /// Effective attack threshold adjusted by the active [`AiScriptProfile`].
    pub const fn effective_attack_threshold(&self, profile: AiScriptProfile) -> u8 {
        let adjusted = self.attack_threshold as i16 + profile.threshold_delta() as i16;
        if adjusted < 2 {
            2
        } else if adjusted > 40 {
            40
        } else {
            adjusted as u8
        }
    }
}

/// Ruleset tactical profile catalog selector (external `require_all_types` 4-side pack vs built-in `yr_vanilla`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiProfileSet {
    /// External 4-side tactical pack activated when its `require_all_types` header matches `RuleSet`.
    CustomFourSide = 0,
    /// Built-in 3-faction Vanilla Yuri's Revenge tactical catalog + 10 universal 4th-side pure-attribute presets.
    #[default]
    YrVanilla = 1,
}

/// Check whether `type_or_country_id` exists in `rules` as an object type, country, superweapon, or weapon.
pub fn ruleset_contains_profile_symbol(rules: &RuleSet, type_or_country_id: &str) -> bool {
    let trimmed = type_or_country_id.trim();
    !trimmed.is_empty()
        && (rules.object(trimmed).is_some()
            || rules.country_index(trimmed).is_some()
            || rules.super_weapon(trimmed).is_some()
            || rules.weapon(trimmed).is_some())
}

impl AiProfileSet {
    /// Detect the appropriate tactical profile set from the loaded `RuleSet` by matching external
    /// `profiles/*.toml` packs via their `require_all_types` header (silently skipping unmatched
    /// packs when playing vanilla YR or another mod).
    ///
    /// Pure function of `rules` and the read-once catalog: it never stores the match in process
    /// state, so every caller derives the same answer from its own `RuleSet`.
    pub fn detect(rules: &RuleSet) -> Self {
        if matched_custom_pack(rules).is_some() {
            Self::CustomFourSide
        } else {
            Self::YrVanilla
        }
    }
}

/// Human-readable Chinese faction name for `side_index` (`0..=3`) under `set`.
pub fn side_name_zh_for_set(side_index: i32, set: AiProfileSet) -> &'static str {
    let idx = side_index.clamp(0, 3) as usize;
    match set {
        AiProfileSet::CustomFourSide => {
            if let Some(pack) = active_custom_pack()
                && let Some(names) = pack.side_names_zh
            {
                return names[idx];
            }
            ["盟军", "苏军", "第三阵营", "第四阵营"][idx]
        }
        AiProfileSet::YrVanilla => ["盟军", "苏军", "尤里", "第四阵营"][idx],
    }
}

/// Human-readable Chinese faction name for `side_index` (`0..=3`).
pub const fn side_name_zh(side_index: i32) -> &'static str {
    match side_index {
        0 => "盟军",
        1 => "苏军",
        2 => "尤里/三阵营",
        3 => "第四阵营",
        _ => "盟军",
    }
}

/// Owned representation of an external TOML tactical doctrine entry prior to interning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAiDoctrinePreset {
    pub id: String,
    pub name_zh: String,
    pub side_index: i32,
    pub country_hint: String,
    pub style: AiTacticalStyle,
    pub tempo: AiTechTempo,
    pub preferred_units: Vec<String>,
    pub weights: AiRoleWeights,
    pub attack_threshold: u8,
    pub ext: OwnedAiPresetExt,
}

/// Optional mod-specific ID tuning lists parsed from `[tuning]` in an external `profiles/*.toml`.
/// When absent (e.g. vanilla YR or unconfigured mod), all slices are empty and the engine falls
/// back 100% to pure attribute/DPS inference.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedAiProfileTuning {
    pub non_combat_aircraft: Vec<String>,
    pub tower_rush_turrets: Vec<String>,
    pub summon_portals: Vec<String>,
    pub portal_elites: Vec<String>,
    pub tank_evolution: Vec<String>,
    pub side_super_units: [Vec<String>; 4],
    pub side_superweapons: [Vec<String>; 4],
    pub quick_tech_units: Vec<String>,
    pub campaign_heroes: Vec<String>,
    pub warhead_emp_overrides: Vec<OwnedAiWarheadEmpOverride>,
    pub side_paradrop_planes: [String; 4],
    pub side_light_airdrop_infantry: [Vec<String>; 4],
    pub side_light_airdrop_vehicles: [Vec<String>; 4],
}

/// Static interned view of [`OwnedAiProfileTuning`] for zero-allocation runtime queries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AiProfileTuning {
    pub non_combat_aircraft: &'static [&'static str],
    pub tower_rush_turrets: &'static [&'static str],
    pub summon_portals: &'static [&'static str],
    pub portal_elites: &'static [&'static str],
    pub tank_evolution: &'static [&'static str],
    pub side_super_units: [&'static [&'static str]; 4],
    pub side_superweapons: [&'static [&'static str]; 4],
    pub quick_tech_units: &'static [&'static str],
    pub campaign_heroes: &'static [&'static str],
    pub warhead_emp_overrides: &'static [AiWarheadEmpOverride],
    pub side_paradrop_planes: [&'static str; 4],
    pub side_light_airdrop_infantry: [&'static [&'static str]; 4],
    pub side_light_airdrop_vehicles: [&'static [&'static str]; 4],
}

impl AiProfileTuning {
    pub const EMPTY: Self = Self {
        non_combat_aircraft: &[],
        tower_rush_turrets: &[],
        summon_portals: &[],
        portal_elites: &[],
        tank_evolution: &[],
        side_super_units: [&[]; 4],
        side_superweapons: [&[]; 4],
        quick_tech_units: &[],
        campaign_heroes: &[],
        warhead_emp_overrides: &[],
        side_paradrop_planes: [""; 4],
        side_light_airdrop_infantry: [&[]; 4],
        side_light_airdrop_vehicles: [&[]; 4],
    };
}

/// Full parsed external `profiles/*.toml` pack (header requirements, optional side labels,
/// optional `[tuning]` lists, and `[[presets]]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedAiProfilePack {
    pub profile_set: AiProfileSet,
    pub require_all_types: Vec<String>,
    pub side_names_zh: Option<[String; 4]>,
    pub tuning: OwnedAiProfileTuning,
    pub presets: Vec<OwnedAiDoctrinePreset>,
}

impl ParsedAiProfilePack {
    /// Whether this pack's `require_all_types` header matches `rules`.
    pub fn matches_rules(&self, rules: &RuleSet) -> bool {
        if !self.require_all_types.is_empty() {
            self.require_all_types
                .iter()
                .all(|sym| ruleset_contains_profile_symbol(rules, sym))
        } else {
            self.profile_set == AiProfileSet::CustomFourSide
                && rules.allocated_sides().count() >= 4
                && !self.presets.is_empty()
        }
    }
}

const EMBEDDED_YR_EXAMPLE_TOML: (&str, &str) = (
    "yr_example.toml",
    include_str!("../../packaging/profiles/yr_example.toml"),
);

fn parse_tactical_style_str(raw: &str) -> Result<AiTacticalStyle, String> {
    match raw.trim() {
        "ArmorPlusFlyingInfantry" | "armor_flyinf" | "armor_fly" => {
            Ok(AiTacticalStyle::ArmorPlusFlyingInfantry)
        }
        "InfantryArmorCombined" | "inf_armor" | "combined_arms" => {
            Ok(AiTacticalStyle::InfantryArmorCombined)
        }
        "BunkerCrawlArmorPush" | "bunker_armor" | "bunker_crawl" => {
            Ok(AiTacticalStyle::BunkerCrawlArmorPush)
        }
        "MassAirAndFlyingArmor" | "mass_air" => Ok(AiTacticalStyle::MassAirAndFlyingArmor),
        "NavalAirAmphibious" | "naval_air_amphib" | "naval_air" => {
            Ok(AiTacticalStyle::NavalAirAmphibious)
        }
        other => Err(format!("unknown AiTacticalStyle '{other}'")),
    }
}

fn parse_tech_tempo_str(raw: &str) -> Result<AiTechTempo, String> {
    match raw.trim() {
        "T1Spam" | "T1" => Ok(AiTechTempo::T1Spam),
        "T2Mid" | "T2" => Ok(AiTechTempo::T2Mid),
        "T3HighTech" | "T3" => Ok(AiTechTempo::T3HighTech),
        other => Err(format!("unknown AiTechTempo '{other}'")),
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if ch == '#' && !in_quotes {
            return line[..idx].trim();
        }
    }
    line.trim()
}

fn parse_toml_quoted_string(val: &str, line_no: usize) -> Result<String, String> {
    let trimmed = val.trim();
    if trimmed.len() < 2 || !trimmed.starts_with('"') || !trimmed.ends_with('"') {
        return Err(format!("line {line_no}: expected quoted string, got '{trimmed}'"));
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('b') => out.push('\u{0008}'),
                Some('f') => out.push('\u{000C}'),
                Some('u') => {
                    let mut hex = String::with_capacity(4);
                    for _ in 0..4 {
                        let Some(h) = chars.next() else {
                            return Err(format!("line {line_no}: truncated \\u escape"));
                        };
                        if !h.is_ascii_hexdigit() {
                            return Err(format!("line {line_no}: invalid \\u hex digit '{h}'"));
                        }
                        hex.push(h);
                    }
                    let code = u32::from_str_radix(&hex, 16)
                        .map_err(|_| format!("line {line_no}: invalid \\u{hex} escape"))?;
                    let decoded = char::from_u32(code)
                        .ok_or_else(|| format!("line {line_no}: invalid Unicode scalar \\u{hex}"))?;
                    out.push(decoded);
                }
                Some('U') => {
                    let mut hex = String::with_capacity(8);
                    for _ in 0..8 {
                        let Some(h) = chars.next() else {
                            return Err(format!("line {line_no}: truncated \\U escape"));
                        };
                        if !h.is_ascii_hexdigit() {
                            return Err(format!("line {line_no}: invalid \\U hex digit '{h}'"));
                        }
                        hex.push(h);
                    }
                    let code = u32::from_str_radix(&hex, 16)
                        .map_err(|_| format!("line {line_no}: invalid \\U{hex} escape"))?;
                    let decoded = char::from_u32(code)
                        .ok_or_else(|| format!("line {line_no}: invalid Unicode scalar \\U{hex}"))?;
                    out.push(decoded);
                }
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn parse_toml_string_array(val: &str, line_no: usize) -> Result<Vec<String>, String> {
    let trimmed = val.trim();
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return Err(format!("line {line_no}: expected string array '[...]', got '{trimmed}'"));
    }
    let body = trimmed[1..trimmed.len() - 1].trim();
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in body.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            cur.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            cur.push(ch);
            continue;
        }
        if ch == ',' && !in_quotes {
            let piece = cur.trim();
            if !piece.is_empty() {
                items.push(parse_toml_quoted_string(piece, line_no)?);
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    if in_quotes {
        return Err(format!("line {line_no}: unterminated quote in array"));
    }
    let tail = cur.trim();
    if !tail.is_empty() {
        items.push(parse_toml_quoted_string(tail, line_no)?);
    }
    Ok(items)
}

/// Parse an external `profiles/*.toml` plaintext tactical profile pack, including optional
/// `require_all_types = [...]`, `side_names_zh = [...]`, `[tuning]`, `[[presets]]`, and
/// extended `AiPresetExt` queues, factory caps, payloads, airdrops, periodic spawns, and micro lists.
///
/// Tolerates UTF-8 BOM (`\u{feff}` from Windows Notepad), `#` comments, multi-line arrays,
/// inline tables, and subtables, returning a descriptive `Err` instead of panicking on malformed edits.
pub fn parse_ai_profile_toml_pack(toml_text: &str) -> Result<ParsedAiProfilePack, String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum QueueKind {
        Infantry,
        Vehicle,
        Aircraft,
        Naval,
        Defense,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Root,
        Tuning,
        TuningWarheadEmpOverride,
        Preset,
        PresetWeights,
        PresetExt,
        PresetFactoryCaps,
        PresetQueue(QueueKind),
        PresetUnitCaps,
        PresetScaledUnitCap,
        PresetTransportPayload,
        PresetGunnerLoadout,
        PresetAirdrop,
        PresetPeriodicSpawn,
        PresetUnmannedHijack,
        PresetMultiGunship,
        PresetStrategicAirdrop,
        PresetChronoDefensePush,
        PresetDeployShieldHunter,
    }

    let clean_text = toml_text.strip_prefix('\u{feff}').unwrap_or(toml_text);
    let mut profile_set: Option<AiProfileSet> = None;
    let mut require_all_types: Vec<String> = Vec::new();
    let mut side_names_zh: Option<[String; 4]> = None;
    let mut tuning = OwnedAiProfileTuning::default();
    let mut section = Section::Root;
    let mut presets: Vec<OwnedAiDoctrinePreset> = Vec::new();
    let mut pending_expr: Option<(Section, String, usize, String)> = None;

    let default_preset = || OwnedAiDoctrinePreset {
        id: String::new(),
        name_zh: String::new(),
        side_index: 0,
        country_hint: String::new(),
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T2Mid,
        preferred_units: Vec::new(),
        weights: AiRoleWeights::new(50, 50, 50, 50, 50, 25, 25, 35),
        attack_threshold: 8,
        ext: OwnedAiPresetExt::default(),
    };

    let validate_preset = |p: &OwnedAiDoctrinePreset, line_no: usize| -> Result<(), String> {
        if p.id.trim().is_empty() || p.name_zh.trim().is_empty() {
            return Err(format!(
                "line {line_no}: [[presets]] entry missing 'id' or 'name_zh'"
            ));
        }
        for tp in &p.ext.transport_payloads {
            if tp.transport_type.trim().is_empty() {
                return Err(format!(
                    "line {line_no}: preset '{}' has transport_payloads entry missing 'transport_type'",
                    p.id
                ));
            }
        }
        for ad in &p.ext.airdrop_reinforcements {
            if ad.transport_type.trim().is_empty() {
                return Err(format!(
                    "line {line_no}: preset '{}' has airdrop_reinforcements entry missing 'transport_type'",
                    p.id
                ));
            }
        }
        for ps in &p.ext.building_periodic_spawns {
            if ps.composition.is_empty() {
                return Err(format!(
                    "line {line_no}: preset '{}' has building_periodic_spawns entry with empty 'composition'",
                    p.id
                ));
            }
        }
        for sh in &p.ext.deploy_shield_hunters {
            if sh.attack_type.trim().is_empty() || sh.shield_type.trim().is_empty() {
                return Err(format!(
                    "line {line_no}: preset '{}' has deploy_shield_hunters entry missing 'attack_type' or 'shield_type'",
                    p.id
                ));
            }
        }
        for sc in &p.ext.scaled_unit_caps {
            if sc.type_id.trim().is_empty() {
                return Err(format!(
                    "line {line_no}: preset '{}' has scaled_unit_caps entry missing 'type'",
                    p.id
                ));
            }
        }
        if let Some(push) = &p.ext.chrono_defense_push {
            push.validate(line_no)?;
        }
        for gl in &p.ext.gunner_loadouts {
            if gl.unit_type.trim().is_empty() || gl.weapon_slots.is_empty() {
                return Err(format!(
                    "line {line_no}: preset '{}' has gunner_loadouts entry missing 'unit_type' or 'weapon_slots'",
                    p.id
                ));
            }
        }
        for uh in &p.ext.unmanned_hijack_events {
            if uh.hijacker_type.trim().is_empty() || uh.candidate_vehicles.is_empty() {
                return Err(format!(
                    "line {line_no}: preset '{}' has unmanned_hijack_events entry missing 'hijacker_type' or 'candidate_vehicles'",
                    p.id
                ));
            }
        }
        for mg in &p.ext.multi_gunship_spawns {
            if mg.gunship_type.trim().is_empty() {
                return Err(format!(
                    "line {line_no}: preset '{}' has multi_gunship_spawns entry missing 'gunship_type'",
                    p.id
                ));
            }
        }
        Ok(())
    };

    let apply_kv = |sec: Section,
                        key: &str,
                        line_no: usize,
                        val: ai_doctrine_ext::TomlVal,
                        prof_set: &mut Option<AiProfileSet>,
                        req_types: &mut Vec<String>,
                        side_lbls: &mut Option<[String; 4]>,
                        tun: &mut OwnedAiProfileTuning,
                        pres: &mut Vec<OwnedAiDoctrinePreset>|
     -> Result<(), String> {
        use ai_doctrine_ext::{
            apply_airdrop_kv, apply_chrono_defense_push_kv, apply_deploy_shield_hunter_kv,
            apply_factory_caps_kv, apply_gunner_loadout_kv, apply_multi_gunship_kv,
            apply_periodic_spawn_kv, apply_preset_ext_kv, apply_scaled_unit_cap_kv,
            apply_strategic_airdrop_kv, apply_transport_payload_kv, apply_unmanned_hijack_kv,
            apply_warhead_emp_override_kv, parse_warhead_emp_overrides_val, val_as_four_string_vecs,
            val_as_i64, val_as_string, val_as_string_vec,
        };
        match sec {
            Section::Root => match key {
                "profile_set" => {
                    let s = val_as_string(&val, line_no, key)?;
                    *prof_set = Some(match s.trim().to_ascii_lowercase().as_str() {
                        "custom_4side" | "four_side" | "four_faction" | "4side" => {
                            AiProfileSet::CustomFourSide
                        }
                        "yr" | "yr_vanilla" | "vanilla_yr" => AiProfileSet::YrVanilla,
                        other => {
                            return Err(format!("line {line_no}: unknown profile_set '{other}'"));
                        }
                    });
                    Ok(())
                }
                "require_all_types" => {
                    if !req_types.is_empty() {
                        return Err(format!(
                            "line {line_no}: duplicate 'require_all_types' key in profile pack"
                        ));
                    }
                    *req_types = val_as_string_vec(&val, line_no, key)?;
                    Ok(())
                }
                "side_names_zh" => {
                    let arr = val_as_string_vec(&val, line_no, key)?;
                    if arr.len() != 4 {
                        return Err(format!(
                            "line {line_no}: side_names_zh must have 4 entries, got {}",
                            arr.len()
                        ));
                    }
                    let mut out: [String; 4] = Default::default();
                    for (slot, s) in out.iter_mut().zip(arr) {
                        *slot = s;
                    }
                    *side_lbls = Some(out);
                    Ok(())
                }
                other => Err(format!("line {line_no}: unknown root key '{other}'")),
            },
            Section::Tuning => {
                match key {
                    "non_combat_aircraft" => {
                        tun.non_combat_aircraft = val_as_string_vec(&val, line_no, key)?;
                    }
                    "tower_rush_turrets" => {
                        tun.tower_rush_turrets = val_as_string_vec(&val, line_no, key)?;
                    }
                    "summon_portals" => {
                        tun.summon_portals = val_as_string_vec(&val, line_no, key)?;
                    }
                    "portal_elites" => {
                        tun.portal_elites = val_as_string_vec(&val, line_no, key)?;
                    }
                    "tank_evolution" => {
                        tun.tank_evolution = val_as_string_vec(&val, line_no, key)?;
                    }
                    "side0_super_units" => {
                        tun.side_super_units[0] = val_as_string_vec(&val, line_no, key)?;
                    }
                    "side1_super_units" => {
                        tun.side_super_units[1] = val_as_string_vec(&val, line_no, key)?;
                    }
                    "side2_super_units" => {
                        tun.side_super_units[2] = val_as_string_vec(&val, line_no, key)?;
                    }
                    "side3_super_units" => {
                        tun.side_super_units[3] = val_as_string_vec(&val, line_no, key)?;
                    }
                    "side0_superweapons" => {
                        tun.side_superweapons[0] = val_as_string_vec(&val, line_no, key)?;
                    }
                    "side1_superweapons" => {
                        tun.side_superweapons[1] = val_as_string_vec(&val, line_no, key)?;
                    }
                    "side2_superweapons" => {
                        tun.side_superweapons[2] = val_as_string_vec(&val, line_no, key)?;
                    }
                    "side3_superweapons" => {
                        tun.side_superweapons[3] = val_as_string_vec(&val, line_no, key)?;
                    }
                    "quick_tech_units" => {
                        tun.quick_tech_units = val_as_string_vec(&val, line_no, key)?;
                    }
                    "campaign_heroes" => {
                        tun.campaign_heroes = val_as_string_vec(&val, line_no, key)?;
                    }
                    "warhead_emp_overrides" => {
                        tun.warhead_emp_overrides = parse_warhead_emp_overrides_val(&val, line_no)?;
                    }
                    "side_paradrop_planes" => {
                        let arr = val_as_string_vec(&val, line_no, key)?;
                        if arr.len() != 4 {
                            return Err(format!(
                                "line {line_no}: side_paradrop_planes must have 4 entries, got {}",
                                arr.len()
                            ));
                        }
                        for (slot, s) in tun.side_paradrop_planes.iter_mut().zip(arr) {
                            *slot = s;
                        }
                    }
                    "side0_paradrop_plane" => {
                        tun.side_paradrop_planes[0] = val_as_string(&val, line_no, key)?;
                    }
                    "side1_paradrop_plane" => {
                        tun.side_paradrop_planes[1] = val_as_string(&val, line_no, key)?;
                    }
                    "side2_paradrop_plane" => {
                        tun.side_paradrop_planes[2] = val_as_string(&val, line_no, key)?;
                    }
                    "side3_paradrop_plane" => {
                        tun.side_paradrop_planes[3] = val_as_string(&val, line_no, key)?;
                    }
                    "side_light_airdrop_infantry" => {
                        tun.side_light_airdrop_infantry =
                            val_as_four_string_vecs(&val, line_no, key)?;
                    }
                    "side0_light_airdrop_infantry" => {
                        tun.side_light_airdrop_infantry[0] =
                            val_as_string_vec(&val, line_no, key)?;
                    }
                    "side1_light_airdrop_infantry" => {
                        tun.side_light_airdrop_infantry[1] =
                            val_as_string_vec(&val, line_no, key)?;
                    }
                    "side2_light_airdrop_infantry" => {
                        tun.side_light_airdrop_infantry[2] =
                            val_as_string_vec(&val, line_no, key)?;
                    }
                    "side3_light_airdrop_infantry" => {
                        tun.side_light_airdrop_infantry[3] =
                            val_as_string_vec(&val, line_no, key)?;
                    }
                    "side_light_airdrop_vehicles" => {
                        tun.side_light_airdrop_vehicles =
                            val_as_four_string_vecs(&val, line_no, key)?;
                    }
                    "side0_light_airdrop_vehicles" => {
                        tun.side_light_airdrop_vehicles[0] =
                            val_as_string_vec(&val, line_no, key)?;
                    }
                    "side1_light_airdrop_vehicles" => {
                        tun.side_light_airdrop_vehicles[1] =
                            val_as_string_vec(&val, line_no, key)?;
                    }
                    "side2_light_airdrop_vehicles" => {
                        tun.side_light_airdrop_vehicles[2] =
                            val_as_string_vec(&val, line_no, key)?;
                    }
                    "side3_light_airdrop_vehicles" => {
                        tun.side_light_airdrop_vehicles[3] =
                            val_as_string_vec(&val, line_no, key)?;
                    }
                    other => {
                        return Err(format!("line {line_no}: unknown [tuning] key '{other}'"));
                    }
                }
                Ok(())
            }
            Section::TuningWarheadEmpOverride => {
                let item = tun.warhead_emp_overrides.last_mut().ok_or_else(|| {
                    format!(
                        "line {line_no}: warhead_emp_overrides key without [[tuning.warhead_emp_overrides]]"
                    )
                })?;
                apply_warhead_emp_override_kv(item, key, &val, line_no)
            }
            Section::Preset => {
                let cur = pres
                    .last_mut()
                    .ok_or_else(|| format!("line {line_no}: key '{key}' outside [[presets]]"))?;
                match key {
                    "id" => cur.id = val_as_string(&val, line_no, key)?,
                    "name_zh" => cur.name_zh = val_as_string(&val, line_no, key)?,
                    "side_index" => {
                        let idx = val_as_i64(&val, line_no, key)?;
                        if !(0..=3).contains(&idx) {
                            return Err(format!(
                                "line {line_no}: side_index {idx} out of range 0..=3"
                            ));
                        }
                        cur.side_index = idx as i32;
                    }
                    "country_hint" => cur.country_hint = val_as_string(&val, line_no, key)?,
                    "style" => {
                        let s = val_as_string(&val, line_no, key)?;
                        cur.style = parse_tactical_style_str(&s)
                            .map_err(|e| format!("line {line_no}: {e}"))?;
                    }
                    "tempo" => {
                        let s = val_as_string(&val, line_no, key)?;
                        cur.tempo =
                            parse_tech_tempo_str(&s).map_err(|e| format!("line {line_no}: {e}"))?;
                    }
                    "attack_threshold" => {
                        let thr = val_as_i64(&val, line_no, key)?;
                        if !(0..=255).contains(&thr) {
                            return Err(format!(
                                "line {line_no}: invalid attack_threshold '{thr}'"
                            ));
                        }
                        cur.attack_threshold = (thr as u8).clamp(2, 40);
                    }
                    "preferred_units" => {
                        cur.preferred_units = val_as_string_vec(&val, line_no, key)?;
                    }
                    other => {
                        if !apply_preset_ext_kv(&mut cur.ext, other, &val, line_no)? {
                            return Err(format!("line {line_no}: unknown preset key '{other}'"));
                        }
                    }
                }
                Ok(())
            }
            Section::PresetExt => {
                let cur = pres
                    .last_mut()
                    .ok_or_else(|| format!("line {line_no}: key '{key}' outside [[presets]]"))?;
                if !apply_preset_ext_kv(&mut cur.ext, key, &val, line_no)? {
                    return Err(format!(
                        "line {line_no}: unknown [presets.ext] key '{key}'"
                    ));
                }
                Ok(())
            }
            Section::PresetWeights => {
                let cur = pres
                    .last_mut()
                    .ok_or_else(|| format!("line {line_no}: weight '{key}' outside [[presets]]"))?;
                let raw_w = val_as_i64(&val, line_no, key)?;
                if raw_w < 0 {
                    return Err(format!("line {line_no}: negative weight '{raw_w}'"));
                }
                let w_val = raw_w.min(100) as u8;
                match key {
                    "infantry" => cur.weights.infantry = w_val,
                    "light_armor" => cur.weights.light_armor = w_val,
                    "heavy_armor" => cur.weights.heavy_armor = w_val,
                    "artillery" => cur.weights.artillery = w_val,
                    "anti_air" => cur.weights.anti_air = w_val,
                    "fighter" => cur.weights.fighter = w_val,
                    "bomber" => cur.weights.bomber = w_val,
                    "superweapon" => cur.weights.superweapon = w_val,
                    other => return Err(format!("line {line_no}: unknown weight key '{other}'")),
                }
                Ok(())
            }
            Section::PresetFactoryCaps => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: factory_caps '{key}' outside [[presets]]")
                })?;
                apply_factory_caps_kv(&mut cur.ext.factory_caps, key, &val, line_no)
            }
            Section::PresetQueue(qkind) => {
                let cur = pres
                    .last_mut()
                    .ok_or_else(|| format!("line {line_no}: queue '{key}' outside [[presets]]"))?;
                let w = val_as_i64(&val, line_no, key)?;
                if w <= 0 || w > u16::MAX as i64 {
                    return Err(format!(
                        "line {line_no}: queue weight {w} out of range 1..=65535"
                    ));
                }
                let q = match qkind {
                    QueueKind::Infantry => &mut cur.ext.infantry_queue,
                    QueueKind::Vehicle => &mut cur.ext.vehicle_queue,
                    QueueKind::Aircraft => &mut cur.ext.aircraft_queue,
                    QueueKind::Naval => &mut cur.ext.naval_queue,
                    QueueKind::Defense => &mut cur.ext.defense_queue,
                };
                if let Some(existing) = q.iter_mut().find(|i| i.type_id.eq_ignore_ascii_case(key))
                {
                    existing.weight = w as u16;
                } else {
                    q.push(OwnedAiRatioItem {
                        type_id: key.to_owned(),
                        weight: w as u16,
                    });
                }
                Ok(())
            }
            Section::PresetUnitCaps => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: unit_caps '{key}' outside [[presets]]")
                })?;
                let cap = val_as_i64(&val, line_no, key)?;
                if !(0..=u16::MAX as i64).contains(&cap) {
                    return Err(format!("line {line_no}: unit_cap {cap} out of range"));
                }
                if let Some(existing) = cur
                    .ext
                    .unit_caps
                    .iter_mut()
                    .find(|i| i.type_id.eq_ignore_ascii_case(key))
                {
                    existing.max_alive = cap as u16;
                } else {
                    cur.ext.unit_caps.push(OwnedAiUnitCap {
                        type_id: key.to_owned(),
                        max_alive: cap as u16,
                    });
                }
                Ok(())
            }
            Section::PresetTransportPayload => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: transport_payloads outside [[presets]]")
                })?;
                let item = cur.ext.transport_payloads.last_mut().ok_or_else(|| {
                    format!("line {line_no}: transport_payloads key without [[presets.transport_payloads]]")
                })?;
                apply_transport_payload_kv(item, key, &val, line_no)
            }
            Section::PresetAirdrop => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: airdrop_reinforcements outside [[presets]]")
                })?;
                let item = cur.ext.airdrop_reinforcements.last_mut().ok_or_else(|| {
                    format!("line {line_no}: airdrop_reinforcements key without [[presets.airdrop_reinforcements]]")
                })?;
                apply_airdrop_kv(item, key, &val, line_no)
            }
            Section::PresetPeriodicSpawn => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: building_periodic_spawns outside [[presets]]")
                })?;
                let item = cur.ext.building_periodic_spawns.last_mut().ok_or_else(|| {
                    format!("line {line_no}: building_periodic_spawns key without [[presets.building_periodic_spawns]]")
                })?;
                apply_periodic_spawn_kv(item, key, &val, line_no)
            }
            Section::PresetDeployShieldHunter => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: deploy_shield_hunters outside [[presets]]")
                })?;
                let item = cur.ext.deploy_shield_hunters.last_mut().ok_or_else(|| {
                    format!("line {line_no}: deploy_shield_hunters key without [[presets.deploy_shield_hunters]]")
                })?;
                apply_deploy_shield_hunter_kv(item, key, &val, line_no)
            }
            Section::PresetScaledUnitCap => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: scaled_unit_caps outside [[presets]]")
                })?;
                let item = cur.ext.scaled_unit_caps.last_mut().ok_or_else(|| {
                    format!("line {line_no}: scaled_unit_caps key without [[presets.scaled_unit_caps]]")
                })?;
                apply_scaled_unit_cap_kv(item, key, &val, line_no)
            }
            Section::PresetGunnerLoadout => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: gunner_loadouts outside [[presets]]")
                })?;
                let item = cur.ext.gunner_loadouts.last_mut().ok_or_else(|| {
                    format!("line {line_no}: gunner_loadouts key without [[presets.gunner_loadouts]]")
                })?;
                apply_gunner_loadout_kv(item, key, &val, line_no)
            }
            Section::PresetUnmannedHijack => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: unmanned_hijack_events outside [[presets]]")
                })?;
                let item = cur.ext.unmanned_hijack_events.last_mut().ok_or_else(|| {
                    format!("line {line_no}: unmanned_hijack_events key without [[presets.unmanned_hijack_events]]")
                })?;
                apply_unmanned_hijack_kv(item, key, &val, line_no)
            }
            Section::PresetMultiGunship => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: multi_gunship_spawns outside [[presets]]")
                })?;
                let item = cur.ext.multi_gunship_spawns.last_mut().ok_or_else(|| {
                    format!("line {line_no}: multi_gunship_spawns key without [[presets.multi_gunship_spawns]]")
                })?;
                apply_multi_gunship_kv(item, key, &val, line_no)
            }
            Section::PresetStrategicAirdrop => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: strategic_airdrop outside [[presets]]")
                })?;
                let item = cur
                    .ext
                    .strategic_airdrop
                    .get_or_insert_with(OwnedAiStrategicAirdropRule::default);
                apply_strategic_airdrop_kv(item, key, &val, line_no)
            }
            Section::PresetChronoDefensePush => {
                let cur = pres.last_mut().ok_or_else(|| {
                    format!("line {line_no}: chrono_defense_push outside [[presets]]")
                })?;
                let item = cur.ext.chrono_defense_push.get_or_insert_default();
                apply_chrono_defense_push_kv(item, key, &val, line_no)
            }
        }
    };

    for (raw_idx, raw_line) in clean_text.lines().enumerate() {
        let line_no = raw_idx + 1;
        let line = strip_toml_comment(raw_line);
        if line.is_empty() {
            continue;
        }

        if let Some((expr_sec, key, start_line, mut buf)) = pending_expr.take() {
            buf.push(' ');
            buf.push_str(line);
            if ai_doctrine_ext::is_toml_value_balanced(&buf, line_no)? {
                let parsed = ai_doctrine_ext::parse_toml_val(&buf, start_line)?;
                apply_kv(
                    expr_sec,
                    &key,
                    start_line,
                    parsed,
                    &mut profile_set,
                    &mut require_all_types,
                    &mut side_names_zh,
                    &mut tuning,
                    &mut presets,
                )?;
            } else {
                pending_expr = Some((expr_sec, key, start_line, buf));
            }
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            let ensure_preset = |pres: &[OwnedAiDoctrinePreset]| -> Result<(), String> {
                if pres.is_empty() {
                    Err(format!("line {line_no}: '{line}' must follow [[presets]]"))
                } else {
                    Ok(())
                }
            };
            match line {
                "[tuning]" => {
                    section = Section::Tuning;
                }
                "[[tuning.warhead_emp_overrides]]" => {
                    tuning
                        .warhead_emp_overrides
                        .push(OwnedAiWarheadEmpOverride::default());
                    section = Section::TuningWarheadEmpOverride;
                }
                "[[presets]]" => {
                    if let Some(prev) = presets.last() {
                        validate_preset(prev, line_no)?;
                    }
                    presets.push(default_preset());
                    section = Section::Preset;
                }
                "[presets.weights]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetWeights;
                }
                "[presets.ext]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetExt;
                }
                "[presets.factory_caps]" | "[presets.ext.factory_caps]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetFactoryCaps;
                }
                "[presets.infantry_queue]" | "[presets.ext.infantry_queue]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetQueue(QueueKind::Infantry);
                }
                "[presets.vehicle_queue]" | "[presets.ext.vehicle_queue]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetQueue(QueueKind::Vehicle);
                }
                "[presets.aircraft_queue]" | "[presets.ext.aircraft_queue]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetQueue(QueueKind::Aircraft);
                }
                "[presets.naval_queue]" | "[presets.ext.naval_queue]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetQueue(QueueKind::Naval);
                }
                "[presets.defense_queue]" | "[presets.ext.defense_queue]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetQueue(QueueKind::Defense);
                }
                "[presets.unit_caps]" | "[presets.ext.unit_caps]" => {
                    ensure_preset(&presets)?;
                    section = Section::PresetUnitCaps;
                }
                "[[presets.transport_payloads]]" | "[[presets.ext.transport_payloads]]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext
                        .transport_payloads
                        .push(OwnedAiTransportPayload::default());
                    section = Section::PresetTransportPayload;
                }
                "[[presets.airdrop_reinforcements]]" | "[[presets.ext.airdrop_reinforcements]]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext
                        .airdrop_reinforcements
                        .push(OwnedAiAirdropReinforcement::default());
                    section = Section::PresetAirdrop;
                }
                "[[presets.building_periodic_spawns]]"
                | "[[presets.ext.building_periodic_spawns]]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext
                        .building_periodic_spawns
                        .push(OwnedAiPeriodicSpawn::default());
                    section = Section::PresetPeriodicSpawn;
                }
                "[[presets.deploy_shield_hunters]]" | "[[presets.ext.deploy_shield_hunters]]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext
                        .deploy_shield_hunters
                        .push(OwnedAiDeployShieldHunter::default());
                    section = Section::PresetDeployShieldHunter;
                }
                "[[presets.scaled_unit_caps]]" | "[[presets.ext.scaled_unit_caps]]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext
                        .scaled_unit_caps
                        .push(OwnedAiScaledUnitCap::default());
                    section = Section::PresetScaledUnitCap;
                }
                "[[presets.gunner_loadouts]]" | "[[presets.ext.gunner_loadouts]]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext
                        .gunner_loadouts
                        .push(OwnedAiGunnerLoadout::default());
                    section = Section::PresetGunnerLoadout;
                }
                "[[presets.unmanned_hijack_events]]"
                | "[[presets.ext.unmanned_hijack_events]]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext
                        .unmanned_hijack_events
                        .push(OwnedAiUnmannedHijackEvent::default());
                    section = Section::PresetUnmannedHijack;
                }
                "[[presets.multi_gunship_spawns]]" | "[[presets.ext.multi_gunship_spawns]]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext
                        .multi_gunship_spawns
                        .push(OwnedAiMultiGunshipSpawn::default());
                    section = Section::PresetMultiGunship;
                }
                "[presets.strategic_airdrop]" | "[presets.ext.strategic_airdrop]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    if cur.ext.strategic_airdrop.is_none() {
                        cur.ext.strategic_airdrop = Some(OwnedAiStrategicAirdropRule::default());
                    }
                    section = Section::PresetStrategicAirdrop;
                }
                "[presets.chrono_defense_push]" | "[presets.ext.chrono_defense_push]" => {
                    let cur = presets.last_mut().ok_or_else(|| {
                        format!("line {line_no}: '{line}' must follow [[presets]]")
                    })?;
                    cur.ext.chrono_defense_push.get_or_insert_default();
                    section = Section::PresetChronoDefensePush;
                }
                _ => {
                    return Err(format!(
                        "line {line_no}: unsupported TOML table header '{line}'"
                    ));
                }
            }
            continue;
        }
        if line.starts_with('[') {
            return Err(format!(
                "line {line_no}: unsupported TOML table header '{line}'"
            ));
        }

        let Some((raw_k, raw_v)) = line.split_once('=') else {
            return Err(format!("line {line_no}: expected 'key = value', got '{line}'"));
        };
        let key = ai_doctrine_ext::parse_table_key(raw_k, line_no)?;
        let val = raw_v.trim();

        if !ai_doctrine_ext::is_toml_value_balanced(val, line_no)? {
            pending_expr = Some((section, key, line_no, val.to_owned()));
            continue;
        }

        let parsed = ai_doctrine_ext::parse_toml_val(val, line_no)?;
        apply_kv(
            section,
            &key,
            line_no,
            parsed,
            &mut profile_set,
            &mut require_all_types,
            &mut side_names_zh,
            &mut tuning,
            &mut presets,
        )?;
    }

    if pending_expr.is_some() {
        return Err("unclosed multi-line array or inline table at EOF".to_string());
    }
    if let Some(prev) = presets.last() {
        validate_preset(prev, clean_text.lines().count().max(1))?;
    }
    for ov in &tuning.warhead_emp_overrides {
        if ov.warhead.trim().is_empty() {
            return Err(
                "[[tuning.warhead_emp_overrides]] entry missing required 'warhead' field"
                    .to_string(),
            );
        }
    }
    let resolved_set = profile_set.unwrap_or(if !require_all_types.is_empty() {
        AiProfileSet::CustomFourSide
    } else {
        AiProfileSet::YrVanilla
    });
    Ok(ParsedAiProfilePack {
        profile_set: resolved_set,
        require_all_types,
        side_names_zh,
        tuning,
        presets,
    })
}

/// Parse an external `profiles/*.toml` plaintext tactical profile table into `(profile_set, presets)`.
pub fn parse_ai_profile_toml(
    toml_text: &str,
) -> Result<(AiProfileSet, Vec<OwnedAiDoctrinePreset>), String> {
    let pack = parse_ai_profile_toml_pack(toml_text)?;
    Ok((pack.profile_set, pack.presets))
}

fn leak_string_slice(list: Vec<String>) -> &'static [&'static str] {
    if list.is_empty() {
        return &[];
    }
    let leaked: Vec<&'static str> = list
        .into_iter()
        .map(|s| -> &'static str { Box::leak(s.into_boxed_str()) })
        .collect();
    Box::leak(leaked.into_boxed_slice())
}

fn leak_owned_tuning(owned: OwnedAiProfileTuning) -> AiProfileTuning {
    let [su0, su1, su2, su3] = owned.side_super_units;
    let [sw0, sw1, sw2, sw3] = owned.side_superweapons;
    let [pp0, pp1, pp2, pp3] = owned.side_paradrop_planes;
    let [ai0, ai1, ai2, ai3] = owned.side_light_airdrop_infantry;
    let [av0, av1, av2, av3] = owned.side_light_airdrop_vehicles;
    AiProfileTuning {
        non_combat_aircraft: leak_string_slice(owned.non_combat_aircraft),
        tower_rush_turrets: leak_string_slice(owned.tower_rush_turrets),
        summon_portals: leak_string_slice(owned.summon_portals),
        portal_elites: leak_string_slice(owned.portal_elites),
        tank_evolution: leak_string_slice(owned.tank_evolution),
        side_super_units: [
            leak_string_slice(su0),
            leak_string_slice(su1),
            leak_string_slice(su2),
            leak_string_slice(su3),
        ],
        side_superweapons: [
            leak_string_slice(sw0),
            leak_string_slice(sw1),
            leak_string_slice(sw2),
            leak_string_slice(sw3),
        ],
        quick_tech_units: leak_string_slice(owned.quick_tech_units),
        campaign_heroes: leak_string_slice(owned.campaign_heroes),
        warhead_emp_overrides: ai_doctrine_ext::leak_emp_override_slice(
            owned.warhead_emp_overrides,
        ),
        side_paradrop_planes: [
            ai_doctrine_ext::leak_str(pp0),
            ai_doctrine_ext::leak_str(pp1),
            ai_doctrine_ext::leak_str(pp2),
            ai_doctrine_ext::leak_str(pp3),
        ],
        side_light_airdrop_infantry: [
            leak_string_slice(ai0),
            leak_string_slice(ai1),
            leak_string_slice(ai2),
            leak_string_slice(ai3),
        ],
        side_light_airdrop_vehicles: [
            leak_string_slice(av0),
            leak_string_slice(av1),
            leak_string_slice(av2),
            leak_string_slice(av3),
        ],
    }
}

fn leak_owned_preset(owned: OwnedAiDoctrinePreset) -> AiDoctrinePreset {
    AiDoctrinePreset {
        id: Box::leak(owned.id.into_boxed_str()),
        name_zh: Box::leak(owned.name_zh.into_boxed_str()),
        side_index: owned.side_index,
        country_hint: Box::leak(owned.country_hint.into_boxed_str()),
        style: owned.style,
        tempo: owned.tempo,
        preferred_units: leak_string_slice(owned.preferred_units),
        weights: owned.weights,
        attack_threshold: owned.attack_threshold,
        ext: ai_doctrine_ext::leak_owned_preset_ext(owned.ext),
    }
}

fn merge_owned_presets(target: &mut Vec<OwnedAiDoctrinePreset>, incoming: Vec<OwnedAiDoctrinePreset>) {
    for entry in incoming {
        if let Some(existing) = target
            .iter_mut()
            .find(|p| p.id.eq_ignore_ascii_case(&entry.id))
        {
            *existing = entry;
        } else {
            target.push(entry);
        }
    }
}

fn is_ci_subset(sub: &[String], sup: &[String]) -> bool {
    !sub.is_empty()
        && !sup.is_empty()
        && sub
            .iter()
            .all(|needle| sup.iter().any(|hay| hay.eq_ignore_ascii_case(needle)))
}

fn packs_share_ruleset_family(a: &ParsedAiProfilePack, b: &ParsedAiProfilePack) -> bool {
    if a.profile_set != b.profile_set {
        return false;
    }
    if a.require_all_types.is_empty() && b.require_all_types.is_empty() {
        return true;
    }
    // Exact case-insensitive set equality is a true equivalence relation (reflexive,
    // symmetric, transitive): it guarantees filename-order-independent grouping and
    // never weakens a stricter `require_all_types` signature when merging packs.
    is_ci_subset(&a.require_all_types, &b.require_all_types)
        && is_ci_subset(&b.require_all_types, &a.require_all_types)
}

fn merge_unique_tuning_list(dst: &mut Vec<String>, incoming: &[String]) {
    if incoming.is_empty() {
        return;
    }
    let mut merged = Vec::with_capacity(incoming.len() + dst.len());
    for s in incoming {
        if !merged.iter().any(|e: &String| e.eq_ignore_ascii_case(s)) {
            merged.push(s.clone());
        }
    }
    for s in dst.iter() {
        if !merged.iter().any(|e: &String| e.eq_ignore_ascii_case(s)) {
            merged.push(s.clone());
        }
    }
    *dst = merged;
}

/// Deterministically merge compatible external `profiles/*.toml` packs per side (`0..=3`) so a
/// specialized pack defining a subset of sides (e.g. Side 0 & Side 1 General presets) cleanly
/// overrides Side 0 & Side 1 while preserving Side 2 & Side 3 (and side labels / tuning) from a
/// broader 4-side base pack in the same `profiles/` folder.
///
/// Unrelated mod packs with disjoint `require_all_types` signatures remain separate entries.
pub fn merge_compatible_custom_packs(packs: Vec<ParsedAiProfilePack>) -> Vec<ParsedAiProfilePack> {
    if packs.len() <= 1 {
        return packs;
    }
    let mut groups: Vec<Vec<(usize, ParsedAiProfilePack)>> = Vec::new();
    for (file_idx, pack) in packs.into_iter().enumerate() {
        if let Some(grp) = groups
            .iter_mut()
            .find(|g| g.iter().any(|(_, existing)| packs_share_ruleset_family(existing, &pack)))
        {
            grp.push((file_idx, pack));
        } else {
            groups.push(vec![(file_idx, pack)]);
        }
    }

    let side_mask_of = |pack: &ParsedAiProfilePack| -> u8 {
        let mut mask = 0u8;
        for p in &pack.presets {
            if (0..=3).contains(&p.side_index) {
                mask |= 1u8 << (p.side_index as u8);
            }
        }
        mask
    };

    let mut out = Vec::with_capacity(groups.len());
    for mut group in groups {
        if group.len() == 1 {
            out.push(group.pop().unwrap().1);
            continue;
        }
        // Layer full 4-side base packs first, then more specialized partial-side / `ext` packs on top,
        // breaking ties deterministically by alphabetical filename order (`file_idx`).
        group.sort_by_key(|(file_idx, pack)| {
            let sides = side_mask_of(pack).count_ones() as usize;
            let is_partial = sides > 0 && sides < 4;
            let has_ext = pack.presets.iter().any(|p| !p.ext.is_empty());
            (is_partial, has_ext, 4usize.saturating_sub(sides), *file_idx)
        });

        let mut merged_req: Vec<String> = Vec::new();
        let mut merged_side_names: Option<[String; 4]> = None;
        let mut merged_tuning = OwnedAiProfileTuning::default();
        let mut side_buckets: [Vec<OwnedAiDoctrinePreset>; 4] = Default::default();
        let mut resolved_set = AiProfileSet::CustomFourSide;

        for (_, pack) in group {
            resolved_set = pack.profile_set;
            if !pack.require_all_types.is_empty()
                && (merged_req.is_empty() || pack.require_all_types.len() < merged_req.len())
            {
                merged_req = pack.require_all_types.clone();
            }
            let mask = side_mask_of(&pack);
            if let Some(names) = &pack.side_names_zh {
                if let Some(cur) = &mut merged_side_names {
                    for s in 0..4 {
                        if mask == 0b1111 || (mask & (1u8 << s)) != 0 {
                            cur[s] = names[s].clone();
                        }
                    }
                } else {
                    merged_side_names = Some(names.clone());
                }
            }
            for s in 0..4 {
                if (mask & (1u8 << s)) != 0 {
                    side_buckets[s].clear();
                    for p in &pack.presets {
                        if p.side_index == s as i32 {
                            merge_owned_presets(&mut side_buckets[s], vec![p.clone()]);
                        }
                    }
                }
            }
            merge_unique_tuning_list(
                &mut merged_tuning.non_combat_aircraft,
                &pack.tuning.non_combat_aircraft,
            );
            merge_unique_tuning_list(
                &mut merged_tuning.tower_rush_turrets,
                &pack.tuning.tower_rush_turrets,
            );
            merge_unique_tuning_list(
                &mut merged_tuning.summon_portals,
                &pack.tuning.summon_portals,
            );
            merge_unique_tuning_list(
                &mut merged_tuning.portal_elites,
                &pack.tuning.portal_elites,
            );
            merge_unique_tuning_list(
                &mut merged_tuning.tank_evolution,
                &pack.tuning.tank_evolution,
            );
            merge_unique_tuning_list(
                &mut merged_tuning.campaign_heroes,
                &pack.tuning.campaign_heroes,
            );
            if !pack.tuning.quick_tech_units.is_empty() {
                merged_tuning.quick_tech_units = pack.tuning.quick_tech_units.clone();
            }
            for s in 0..4 {
                if !pack.tuning.side_super_units[s].is_empty() {
                    merged_tuning.side_super_units[s] = pack.tuning.side_super_units[s].clone();
                }
                if !pack.tuning.side_superweapons[s].is_empty() {
                    merged_tuning.side_superweapons[s] = pack.tuning.side_superweapons[s].clone();
                }
                if !pack.tuning.side_paradrop_planes[s].is_empty() {
                    merged_tuning.side_paradrop_planes[s] =
                        pack.tuning.side_paradrop_planes[s].clone();
                }
                if !pack.tuning.side_light_airdrop_infantry[s].is_empty() {
                    merged_tuning.side_light_airdrop_infantry[s] =
                        pack.tuning.side_light_airdrop_infantry[s].clone();
                }
                if !pack.tuning.side_light_airdrop_vehicles[s].is_empty() {
                    merged_tuning.side_light_airdrop_vehicles[s] =
                        pack.tuning.side_light_airdrop_vehicles[s].clone();
                }
            }
            for ovr in &pack.tuning.warhead_emp_overrides {
                if let Some(existing) = merged_tuning
                    .warhead_emp_overrides
                    .iter_mut()
                    .find(|e| e.warhead.eq_ignore_ascii_case(&ovr.warhead))
                {
                    *existing = ovr.clone();
                } else {
                    merged_tuning.warhead_emp_overrides.push(ovr.clone());
                }
            }
        }

        let mut presets = Vec::new();
        for bucket in side_buckets {
            presets.extend(bucket);
        }
        out.push(ParsedAiProfilePack {
            profile_set: resolved_set,
            require_all_types: merged_req,
            side_names_zh: merged_side_names,
            tuning: merged_tuning,
            presets,
        });
    }
    out
}

struct LeakedCustomProfilePack {
    require_all_types: &'static [&'static str],
    side_names_zh: Option<[&'static str; 4]>,
    tuning: AiProfileTuning,
    presets: &'static [AiDoctrinePreset],
}

fn leaked_pack_matches_rules(pack: &LeakedCustomProfilePack, rules: &RuleSet) -> bool {
    if !pack.require_all_types.is_empty() {
        pack.require_all_types
            .iter()
            .all(|sym| ruleset_contains_profile_symbol(rules, sym))
    } else {
        rules.allocated_sides().count() >= 4 && !pack.presets.is_empty()
    }
}

fn leak_custom_pack(pack: ParsedAiProfilePack) -> LeakedCustomProfilePack {
    let side_names_zh = pack.side_names_zh.map(|arr| {
        arr.map(|s| -> &'static str { Box::leak(s.into_boxed_str()) })
    });
    let presets_vec: Vec<AiDoctrinePreset> =
        pack.presets.into_iter().map(leak_owned_preset).collect();
    LeakedCustomProfilePack {
        require_all_types: leak_string_slice(pack.require_all_types),
        side_names_zh,
        tuning: leak_owned_tuning(pack.tuning),
        presets: Box::leak(presets_vec.into_boxed_slice()),
    }
}

struct LoadedAiCatalog {
    custom_packs: &'static [LeakedCustomProfilePack],
    yr_vanilla: &'static [AiDoctrinePreset],
}

fn candidate_external_ai_profile_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let push_profile_dirs = |dirs: &mut Vec<std::path::PathBuf>, base: &std::path::Path| {
            if !base.join("ra2.mix").is_file()
                && !base.join("ra2md.mix").is_file()
                && !base.join("gamemd.exe").is_file()
                && !base.join("Syringe.exe").is_file()
                && !base.join("rulesmd.ini").is_file()
            {
                for sub in ["profiles", "ai_profiles"] {
                    let cand = base.join(sub);
                    if !dirs.iter().any(|existing| existing == &cand) {
                        dirs.push(cand);
                    }
                }
            }
        };
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            push_profile_dirs(&mut dirs, exe_dir);
        }
        if let Ok(cwd) = std::env::current_dir() {
            push_profile_dirs(&mut dirs, &cwd);
        }
        #[cfg(test)]
        {
            if let Some(root) = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(|p| p.parent())
            {
                dirs.push(root.join("packaging").join("profiles"));
                dirs.push(root.join("packaging").join("ai_profiles"));
            }
        }
    }
    dirs
}

fn embedded_ai_catalog() -> &'static LoadedAiCatalog {
    use std::sync::OnceLock;
    static EMBEDDED: OnceLock<LoadedAiCatalog> = OnceLock::new();
    EMBEDDED.get_or_init(|| {
        let mut yr_owned = Vec::with_capacity(40);
        match parse_ai_profile_toml_pack(EMBEDDED_YR_EXAMPLE_TOML.1) {
            Ok(pack) => merge_owned_presets(&mut yr_owned, pack.presets),
            Err(err) => log::error!(
                "embedded AI profile {} failed to parse: {err}",
                EMBEDDED_YR_EXAMPLE_TOML.0
            ),
        }
        let yr_vec: Vec<AiDoctrinePreset> =
            yr_owned.into_iter().map(leak_owned_preset).collect();
        LoadedAiCatalog {
            custom_packs: &[],
            yr_vanilla: Box::leak(yr_vec.into_boxed_slice()),
        }
    })
}

fn loaded_ai_catalog() -> &'static LoadedAiCatalog {
    use std::sync::OnceLock;
    static CATALOG: OnceLock<LoadedAiCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut yr_owned = Vec::with_capacity(40);
        match parse_ai_profile_toml_pack(EMBEDDED_YR_EXAMPLE_TOML.1) {
            Ok(pack) => merge_owned_presets(&mut yr_owned, pack.presets),
            Err(err) => log::error!(
                "embedded AI profile {} failed to parse: {err}",
                EMBEDDED_YR_EXAMPLE_TOML.0
            ),
        }
        let mut custom_packs_owned: Vec<ParsedAiProfilePack> = Vec::new();

        // Scan external user-customizable `profiles/*.toml` (and legacy `ai_profiles/*.toml`).
        #[cfg(not(target_arch = "wasm32"))]
        for dir in candidate_external_ai_profile_dirs() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut files: Vec<std::path::PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
                })
                .collect();
            files.sort();
            for path in files {
                match std::fs::read_to_string(&path) {
                    Ok(content) => match parse_ai_profile_toml_pack(&content) {
                        Ok(pack) => {
                            if pack.profile_set == AiProfileSet::YrVanilla
                                && pack.require_all_types.is_empty()
                            {
                                merge_owned_presets(&mut yr_owned, pack.presets);
                            } else {
                                custom_packs_owned.push(pack);
                            }
                        }
                        Err(err) => {
                            log::warn!(
                                "ignoring malformed external AI profile {:?}: {}",
                                path.file_name().unwrap_or_default(),
                                err
                            );
                        }
                    },
                    Err(err) => {
                        log::warn!(
                            "could not read external AI profile {:?}: {}",
                            path.file_name().unwrap_or_default(),
                            err
                        );
                    }
                }
            }
        }

        // Merge compatible same-family custom packs per side (e.g. a standalone Side 0/1 Generals
        // pack overriding Side 0 & Side 1 while preserving Side 2 & Side 3 from a 4-side tuning pack),
        // then prioritize packs with explicit `require_all_types` signatures ahead of generic packs.
        let mut merged_custom = merge_compatible_custom_packs(custom_packs_owned);
        merged_custom.sort_by_key(|p| p.require_all_types.is_empty());
        let custom_leaked: Vec<LeakedCustomProfilePack> =
            merged_custom.into_iter().map(leak_custom_pack).collect();
        let yr_vec: Vec<AiDoctrinePreset> =
            yr_owned.into_iter().map(leak_owned_preset).collect();
        LoadedAiCatalog {
            custom_packs: Box::leak(custom_leaked.into_boxed_slice()),
            yr_vanilla: Box::leak(yr_vec.into_boxed_slice()),
        }
    })
}

/// The first loaded external pack whose `require_all_types` header matches `rules`.
fn matched_custom_pack(rules: &RuleSet) -> Option<&'static LeakedCustomProfilePack> {
    loaded_ai_catalog()
        .custom_packs
        .iter()
        .find(|pack| leaked_pack_matches_rules(pack, rules))
}

/// The pack that set-scoped queries (`AiProfileSet::CustomFourSide` without a `RuleSet`) read:
/// the first loaded external pack (signed `require_all_types` packs sort first). Callers get
/// `CustomFourSide` only from `AiProfileSet::detect(rules)`, so with one installed pack this is
/// exactly the matched pack; prefer the `*_for_rules` queries when a `RuleSet` is at hand.
fn active_custom_pack() -> Option<&'static LeakedCustomProfilePack> {
    loaded_ai_catalog().custom_packs.first()
}

/// Active `[tuning]` lists for `rules` from the first matching external `profiles/*.toml` pack,
/// or empty slices (`AiProfileTuning::EMPTY`) when playing vanilla YR or when no `[tuning]` table
/// is configured.
pub fn active_profile_tuning_for_rules(rules: &RuleSet) -> AiProfileTuning {
    matched_custom_pack(rules).map_or(AiProfileTuning::EMPTY, |pack| pack.tuning)
}

/// `[tuning]` table without a `RuleSet`: always empty (pure-attribute fallback), since the active
/// pack is derived per call from rules. Use [`active_profile_tuning_for_rules`] instead.
pub fn active_profile_tuning() -> AiProfileTuning {
    AiProfileTuning::EMPTY
}

/// Whether `type_id` is listed in `[tuning].non_combat_aircraft` for the active `RuleSet`.
pub fn is_tuned_non_combat_aircraft(rules: &RuleSet, type_id: &str) -> bool {
    active_profile_tuning_for_rules(rules)
        .non_combat_aircraft
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(type_id))
}

/// Look up an optional offline warhead EMP stun override `(duration, cap)` configured in
/// `[tuning].warhead_emp_overrides` for the external profile pack matching `rules`.
pub fn find_warhead_emp_override(rules: &RuleSet, warhead_id: &str) -> Option<(i32, i32)> {
    let q = warhead_id.trim();
    if q.is_empty() {
        return None;
    }
    active_profile_tuning_for_rules(rules)
        .warhead_emp_overrides
        .iter()
        .find(|entry| entry.warhead.eq_ignore_ascii_case(q))
        .map(|entry| (entry.duration, entry.cap))
}

/// All loaded presets for the active external 4-side pack (falls back to built-in `yr_example.toml`
/// presets when no external 4-side pack is installed).
pub fn all_custom_four_side_presets() -> &'static [AiDoctrinePreset] {
    active_custom_pack()
        .filter(|p| !p.presets.is_empty())
        .map_or_else(all_yr_vanilla_presets, |p| p.presets)
}

/// All 40 loaded Vanilla Yuri's Revenge + universal 4th-side tactical doctrine presets (10 per side).
pub fn all_yr_vanilla_presets() -> &'static [AiDoctrinePreset] {
    loaded_ai_catalog().yr_vanilla
}

/// Map legacy preset IDs cleanly onto active 40-preset IDs (`(custom_id, yr_fallback_id)`) so
/// older saved configs (`commander_armory.json`) and tests resolve seamlessly with or without
/// external 4-side tuning packs.
fn legacy_doctrine_aliases(id: &str) -> Option<(&'static str, &'static str)> {
    let lower = id.to_ascii_lowercase();
    let prefix = if lower.starts_with("allied_") || lower.starts_with("yr_allied_") {
        "allied"
    } else if lower.starts_with("soviet_") || lower.starts_with("yr_soviet_") {
        "soviet"
    } else if lower.starts_with("side3_") || lower.starts_with("yr_yuri_") {
        "side3"
    } else if lower.starts_with("side4_") || lower.starts_with("yr_side4_") {
        "side4"
    } else {
        return None;
    };
    let suffix = if lower.contains("naval") || lower.contains("amphib") {
        "naval_air_amphib"
    } else if lower.contains("air")
        || lower.contains("bomber")
        || lower.contains("kirov")
        || lower.contains("ufo")
    {
        "mass_air"
    } else if lower.contains("turtle")
        || lower.contains("fortress")
        || lower.contains("tower")
        || lower.contains("artillery")
        || lower.contains("bunker")
    {
        "bunker_armor"
    } else if lower.contains("t3")
        || lower.contains("mirage")
        || lower.contains("iron_curtain")
        || lower.contains("heavy")
        || lower.contains("flyinf")
    {
        "armor_flyinf"
    } else {
        "inf_armor"
    };
    match (prefix, suffix) {
        ("allied", "armor_flyinf") => Some(("allied_armor_flyinf", "yr_allied_armor_flyinf")),
        ("allied", "inf_armor") => Some(("allied_inf_armor", "yr_allied_inf_armor")),
        ("allied", "bunker_armor") => Some(("allied_bunker_armor", "yr_allied_bunker_armor")),
        ("allied", "mass_air") => Some(("allied_mass_air", "yr_allied_mass_air")),
        ("allied", "naval_air_amphib") => {
            Some(("allied_naval_air_amphib", "yr_allied_naval_air_amphib"))
        }
        ("soviet", "armor_flyinf") => Some(("soviet_armor_flyinf", "yr_soviet_armor_flyinf")),
        ("soviet", "inf_armor") => Some(("soviet_inf_armor", "yr_soviet_inf_armor")),
        ("soviet", "bunker_armor") => Some(("soviet_bunker_armor", "yr_soviet_bunker_armor")),
        ("soviet", "mass_air") => Some(("soviet_mass_air", "yr_soviet_mass_air")),
        ("soviet", "naval_air_amphib") => {
            Some(("soviet_naval_air_amphib", "yr_soviet_naval_air_amphib"))
        }
        ("side3", "armor_flyinf") => Some(("side3_armor_flyinf", "yr_yuri_armor_flyinf")),
        ("side3", "inf_armor") => Some(("side3_inf_armor", "yr_yuri_inf_armor")),
        ("side3", "bunker_armor") => Some(("side3_bunker_armor", "yr_yuri_bunker_armor")),
        ("side3", "mass_air") => Some(("side3_mass_air", "yr_yuri_mass_air")),
        ("side3", "naval_air_amphib") => {
            Some(("side3_naval_air_amphib", "yr_yuri_naval_air_amphib"))
        }
        ("side4", "armor_flyinf") => Some(("side4_armor_flyinf", "yr_side4_armor_flyinf")),
        ("side4", "inf_armor") => Some(("side4_inf_armor", "yr_side4_inf_armor")),
        ("side4", "bunker_armor") => Some(("side4_bunker_armor", "yr_side4_bunker_armor")),
        ("side4", "mass_air") => Some(("side4_mass_air", "yr_side4_mass_air")),
        ("side4", "naval_air_amphib") => {
            Some(("side4_naval_air_amphib", "yr_side4_naval_air_amphib"))
        }
        _ => None,
    }
}

/// Look up an AI doctrine preset by its stable string ID, optionally restricting
/// lookup to compile-time embedded presets (used in online/replay contexts so local
/// user edits in `profiles/*.toml` never diverge across peers).
pub fn find_doctrine_preset_with_disk(
    id: &str,
    allow_external_disk: bool,
) -> Option<&'static AiDoctrinePreset> {
    let cat = if allow_external_disk {
        loaded_ai_catalog()
    } else {
        embedded_ai_catalog()
    };
    find_preset_in_catalog(cat, None, id)
}

/// Exact ID in `preferred` pack, then legacy/default alias into `preferred` pack (when a custom
/// pack matched `rules`), then the built-in catalog and any loaded pack, then legacy alias in the
/// built-in catalog.
fn find_preset_in_catalog(
    cat: &'static LoadedAiCatalog,
    preferred: Option<&'static LeakedCustomProfilePack>,
    id: &str,
) -> Option<&'static AiDoctrinePreset> {
    if let Some(pack) = preferred {
        if let Some(exact) = pack.presets.iter().find(|p| p.id.eq_ignore_ascii_case(id)) {
            return Some(exact);
        }
        if let Some((custom_alias, _)) = legacy_doctrine_aliases(id) {
            let alias_side = if custom_alias.starts_with("allied_") {
                0
            } else if custom_alias.starts_with("soviet_") {
                1
            } else if custom_alias.starts_with("side3_") {
                2
            } else {
                3
            };
            let alias_style = if custom_alias.ends_with("_naval_air_amphib") {
                AiTacticalStyle::NavalAirAmphibious
            } else if custom_alias.ends_with("_mass_air") {
                AiTacticalStyle::MassAirAndFlyingArmor
            } else if custom_alias.ends_with("_bunker_armor") {
                AiTacticalStyle::BunkerCrawlArmorPush
            } else if custom_alias.ends_with("_armor_flyinf") {
                AiTacticalStyle::ArmorPlusFlyingInfantry
            } else {
                AiTacticalStyle::InfantryArmorCombined
            };
            if let Some(mapped) = pack
                .presets
                .iter()
                .find(|p| p.id.eq_ignore_ascii_case(custom_alias))
                .or_else(|| {
                    pack.presets
                        .iter()
                        .find(|p| p.side_index == alias_side && p.style == alias_style)
                })
                .or_else(|| pack.presets.iter().find(|p| p.side_index == alias_side))
            {
                return Some(mapped);
            }
        }
    }
    cat.yr_vanilla
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(id))
        .or_else(|| {
            cat.custom_packs
                .iter()
                .flat_map(|pack| pack.presets.iter())
                .find(|p| p.id.eq_ignore_ascii_case(id))
        })
        .or_else(|| {
            let (_, yr_alias) = legacy_doctrine_aliases(id)?;
            cat.yr_vanilla
                .iter()
                .find(|p| p.id.eq_ignore_ascii_case(yr_alias))
        })
}

/// Look up a preset by ID, preferring the external pack that matches `rules` (legacy aliases
/// resolve into that pack when one matches, else into the built-in catalog).
pub fn find_doctrine_preset_for_rules(
    id: &str,
    rules: &RuleSet,
) -> Option<&'static AiDoctrinePreset> {
    find_preset_in_catalog(loaded_ai_catalog(), matched_custom_pack(rules), id)
}

/// Look up an AI doctrine preset by its stable string ID across loaded TOML
/// catalogs, with legacy alias fallback.
pub fn find_doctrine_preset(id: &str) -> Option<&'static AiDoctrinePreset> {
    find_doctrine_preset_with_disk(id, true)
}

/// Iterate over all tactical doctrine presets belonging to `side_index` (`0..=3`)
/// in the specified [`AiProfileSet`] (falling back to built-in presets for any side
/// not defined by a partial external pack).
pub fn presets_for_side_in_set(
    side_index: i32,
    set: AiProfileSet,
) -> impl Iterator<Item = &'static AiDoctrinePreset> {
    let clamped = side_index.clamp(0, 3);
    let custom = all_custom_four_side_presets();
    let slice = if set == AiProfileSet::CustomFourSide
        && custom.iter().any(|p| p.side_index == clamped)
    {
        custom
    } else {
        all_yr_vanilla_presets()
    };
    slice.iter().filter(move |p| p.side_index == clamped)
}

/// Iterate over the built-in catalog's presets for `side_index` (`0..=3`). Without a `RuleSet`
/// no external pack applies; use [`presets_for_side_for_rules`] to include a matched pack.
pub fn presets_for_side(side_index: i32) -> impl Iterator<Item = &'static AiDoctrinePreset> {
    presets_for_side_in_set(side_index, AiProfileSet::YrVanilla)
}

/// Presets for `side_index` (`0..=3`) from the external pack matching `rules` (if that pack
/// defines at least one preset for `side_index`), or the built-in catalog otherwise.
pub fn presets_for_side_for_rules(
    side_index: i32,
    rules: &RuleSet,
) -> impl Iterator<Item = &'static AiDoctrinePreset> {
    let clamped = side_index.clamp(0, 3);
    let slice = matched_custom_pack(rules)
        .filter(|p| p.presets.iter().any(|pr| pr.side_index == clamped))
        .map_or_else(all_yr_vanilla_presets, |p| p.presets);
    slice.iter().filter(move |p| p.side_index == clamped)
}

/// Emergency static fallback preset used only if the embedded catalog ever
/// failed to parse and produced an empty slice, avoiding unchecked `[0]` indexing.
static EMERGENCY_FALLBACK_PRESET: AiDoctrinePreset = AiDoctrinePreset {
    id: "yr_allied_inf_armor",
    name_zh: "均衡合成",
    side_index: 0,
    country_hint: "",
    style: AiTacticalStyle::InfantryArmorCombined,
    tempo: AiTechTempo::T2Mid,
    preferred_units: &[],
    weights: AiRoleWeights::new(25, 20, 25, 10, 10, 5, 3, 2),
    attack_threshold: 10,
    ext: &AiPresetExt::EMPTY,
};

/// Default doctrine preset for `side_index` (`0..=3`) in `set`.
pub fn default_preset_for_side_in_set(
    side_index: i32,
    set: AiProfileSet,
) -> &'static AiDoctrinePreset {
    let clamped = side_index.clamp(0, 3);
    if set == AiProfileSet::CustomFourSide
        && let Some(first_inf_armor) = presets_for_side_in_set(clamped, set)
            .find(|p| p.style == AiTacticalStyle::InfantryArmorCombined)
            .or_else(|| presets_for_side_in_set(clamped, set).next())
    {
        return first_inf_armor;
    }
    let wanted = match clamped {
        0 => "yr_allied_inf_armor",
        1 => "yr_soviet_inf_armor",
        2 => "yr_yuri_inf_armor",
        _ => "yr_side4_inf_armor",
    };
    find_doctrine_preset(wanted)
        .or_else(|| presets_for_side_in_set(clamped, AiProfileSet::YrVanilla).next())
        .or_else(|| all_yr_vanilla_presets().first())
        .unwrap_or(&EMERGENCY_FALLBACK_PRESET)
}

/// Default built-in doctrine preset for `side_index` (`0..=3`). Without a `RuleSet` no external
/// pack applies; use [`default_preset_for_side_for_rules`] to honor a matched pack.
pub fn default_preset_for_side(side_index: i32) -> &'static AiDoctrinePreset {
    default_preset_for_side_in_set(side_index, AiProfileSet::YrVanilla)
}

/// Default doctrine preset for `side_index` (`0..=3`) from the external pack matching `rules`
/// (its first `InfantryArmorCombined` preset for the side, else its first preset for the side),
/// falling back to the built-in default.
pub fn default_preset_for_side_for_rules(
    side_index: i32,
    rules: &RuleSet,
) -> &'static AiDoctrinePreset {
    let clamped = side_index.clamp(0, 3);
    if let Some(pack) = matched_custom_pack(rules) {
        let side = || pack.presets.iter().filter(|p| p.side_index == clamped);
        if let Some(found) = side()
            .find(|p| p.style == AiTacticalStyle::InfantryArmorCombined)
            .or_else(|| side().next())
        {
            return found;
        }
    }
    default_preset_for_side(clamped)
}

/// Tactical beacon role placed on the battlefield to guide allied/dynamic AI forces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiBeaconKind {
    /// Distribute ground assault squads & strike craft across active ground beacons.
    #[default]
    GroundAttack = 0,
    /// Direct AA units and air-to-air interceptors to patrol & contest airspace.
    AirSuperiority = 1,
    /// Rally and hold defensive forces around this position.
    DefendRally = 2,
    /// Surgical air-strike decapitation squad (3-5 ready ground-capable aircraft/fliers)
    /// targeting a specific hostile ground structure, ground unit, or naval vessel.
    AirStrike = 3,
}

impl AiBeaconKind {
    pub const ALL: [Self; 4] = [
        Self::GroundAttack,
        Self::AirSuperiority,
        Self::DefendRally,
        Self::AirStrike,
    ];

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::AirSuperiority,
            2 => Self::DefendRally,
            3 => Self::AirStrike,
            _ => Self::GroundAttack,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::GroundAttack => "对地进攻",
            Self::AirSuperiority => "区域制空",
            Self::DefendRally => "固守集结",
            Self::AirStrike => "空袭斩首(机队)",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::GroundAttack => "攻",
            Self::AirSuperiority => "空",
            Self::DefendRally => "守",
            Self::AirStrike => "斩",
        }
    }
}

/// One active tactical beacon coordinate on the map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct AiTacticalBeacon {
    pub id: u32,
    pub kind: AiBeaconKind,
    pub cell: (i32, i32),
    /// Optional locked hostile entity ID for surgical [`AiBeaconKind::AirStrike`] beacons.
    #[serde(default)]
    pub target_entity_id: Option<u64>,
    /// Optional house registration index scoping this beacon to one managed AI house
    /// (`None` = broadcast to all managed dynamic AI houses).
    #[serde(default)]
    pub target_house_idx: Option<u8>,
}

/// Full runtime & persisted configuration for the AI System Overhaul.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiDoctrineState {
    pub selected_allegiance: AiSpawnAllegiance,
    /// Selected faction side filter (`0=Allied, 1=Soviet, 2=ThirdSide, 3=FourthSide`).
    pub selected_side: i32,
    /// Selected doctrine preset ID from [`AI_DOCTRINE_PRESETS`].
    pub selected_doctrine_id: String,
    /// Decoupled base building mode (`Conservative` vs `BugRush`).
    pub build_mode: AiBuildMode,
    /// Decoupled production speed (`1x` / `2x` / `4x` / `Burst1000`).
    pub prod_speed: AiProdSpeed,
    /// Default tactical script profile for managed AI houses.
    pub script_profile: AiScriptProfile,
    /// Allow AI AA-capable fighters to scramble & engage enemy aircraft.
    pub allow_ai_fighter_aa: bool,
    /// Boost all AI fighters/interceptors to actively perform air-to-air interception & CAP.
    pub fighter_aa_boost: bool,
    /// Optional per-house anti-lag combat unit cap toggle (OFF by default = unlimited;
    /// when enabled, each dynamic AI independently respects its tier's per-house cap with
    /// NO shared global cap across houses).
    #[serde(default)]
    pub enforce_unit_cap: bool,
    /// Optional per-house unit cap override keyed by native house registration index (`u8`):
    /// `0` = explicitly unlimited for that house, `N > 0` = independent per-house cap `N`.
    #[serde(default)]
    pub house_unit_caps: BTreeMap<u8, u16>,
    /// Optional per-house economy rate override (percent, e.g. `100` = 1x, `200` = 2x)
    /// keyed by native house registration index (`u8`), for future per-AI economy controls.
    #[serde(default)]
    pub house_economy_rates: BTreeMap<u8, u16>,
    /// Per-house doctrine preset IDs keyed by native house registration index (`u8`).
    pub house_doctrines: BTreeMap<u8, String>,
    /// Per-house spawn allegiance keyed by native house registration index (`u8`).
    pub house_allegiances: BTreeMap<u8, AiSpawnAllegiance>,
    /// Per-house optional script profile override keyed by house index (`u8`).
    pub house_scripts: BTreeMap<u8, AiScriptProfile>,
    /// Active multi-target tactical beacons (maximum [`MAX_AI_TACTICAL_BEACONS`] = 8).
    pub beacons: Vec<AiTacticalBeacon>,
    /// Monotonic beacon ID allocator.
    pub next_beacon_id: u32,
}

impl Default for AiDoctrineState {
    fn default() -> Self {
        Self {
            selected_allegiance: AiSpawnAllegiance::AllyHelper,
            selected_side: 0,
            selected_doctrine_id: default_preset_for_side(0).id.to_string(),
            build_mode: AiBuildMode::Conservative,
            prod_speed: AiProdSpeed::Normal1x,
            script_profile: AiScriptProfile::VanillaScript,
            allow_ai_fighter_aa: false,
            fighter_aa_boost: false,
            enforce_unit_cap: false,
            house_unit_caps: BTreeMap::new(),
            house_economy_rates: BTreeMap::new(),
            house_doctrines: BTreeMap::new(),
            house_allegiances: BTreeMap::new(),
            house_scripts: BTreeMap::new(),
            beacons: Vec::new(),
            next_beacon_id: 1,
        }
    }
}

impl AiDoctrineState {
    /// Currently selected doctrine preset (respecting `selected_side` across custom
    /// and built-in packs before falling back to global lookup or side default).
    pub fn selected_preset(&self) -> &'static AiDoctrinePreset {
        let clamped = self.selected_side.clamp(0, 3);
        presets_for_side_in_set(clamped, AiProfileSet::CustomFourSide)
            .find(|p| p.id.eq_ignore_ascii_case(&self.selected_doctrine_id))
            .or_else(|| {
                presets_for_side_in_set(clamped, AiProfileSet::YrVanilla)
                    .find(|p| p.id.eq_ignore_ascii_case(&self.selected_doctrine_id))
            })
            .or_else(|| find_doctrine_preset(&self.selected_doctrine_id))
            .unwrap_or_else(|| default_preset_for_side(clamped))
    }

    /// Change selected side (`0..=3`) and ensure `selected_doctrine_id` belongs to that side
    /// within `set`.
    pub fn select_side_in_set(&mut self, side: i32, set: AiProfileSet) {
        let clamped = side.clamp(0, 3);
        self.selected_side = clamped;
        let matches_set_and_side = presets_for_side_in_set(clamped, set)
            .any(|p| p.id.eq_ignore_ascii_case(&self.selected_doctrine_id));
        if !matches_set_and_side {
            self.selected_doctrine_id = default_preset_for_side_in_set(clamped, set).id.to_string();
        }
    }

    /// Change selected side (`0..=3`) and ensure `selected_doctrine_id` belongs to that side.
    pub fn select_side(&mut self, side: i32) {
        let clamped = side.clamp(0, 3);
        self.selected_side = clamped;
        if find_doctrine_preset(&self.selected_doctrine_id)
            .is_none_or(|p| p.side_index != clamped)
        {
            self.selected_doctrine_id = default_preset_for_side(clamped).id.to_string();
        }
    }

    /// Select a doctrine preset by ID; returns `true` if recognized.
    pub fn select_doctrine(&mut self, id: &str) -> bool {
        if let Some(preset) = find_doctrine_preset(id) {
            self.selected_side = preset.side_index;
            self.selected_doctrine_id = preset.id.to_string();
            true
        } else {
            false
        }
    }

    /// Assign a doctrine preset and allegiance to a house by its native registration index (`u8`).
    pub fn assign_house_doctrine(
        &mut self,
        house_idx: u8,
        doctrine_id: &str,
        allegiance: AiSpawnAllegiance,
    ) {
        let resolved_id = find_doctrine_preset(doctrine_id)
            .map(|p| p.id)
            .unwrap_or_else(|| self.selected_preset().id);
        self.house_doctrines
            .insert(house_idx, resolved_id.to_string());
        self.house_allegiances.insert(house_idx, allegiance);
    }

    /// Assign an explicit script profile override to a specific house.
    pub fn assign_house_script(&mut self, house_idx: u8, profile: AiScriptProfile) {
        self.house_scripts.insert(house_idx, profile);
    }

    /// Remove per-house tracking entries when a dynamic AI house is dismissed.
    pub fn remove_house(&mut self, house_idx: u8) {
        self.house_doctrines.remove(&house_idx);
        self.house_allegiances.remove(&house_idx);
        self.house_scripts.remove(&house_idx);
        self.house_unit_caps.remove(&house_idx);
        self.house_economy_rates.remove(&house_idx);
    }

    /// Clear all per-house dynamic assignments (e.g. on match reset or dismiss-all).
    pub fn clear_dynamic_houses(&mut self) {
        self.house_doctrines.clear();
        self.house_allegiances.clear();
        self.house_scripts.clear();
        self.house_unit_caps.clear();
        self.house_economy_rates.clear();
    }

    /// Resolve the optional per-house live combat unit cap for `house_idx`.
    /// Returns `None` when the master `enforce_unit_cap` switch is OFF (default = unlimited)
    /// or when `house_unit_caps` explicitly overrides that house to `0`, or `Some(cap)` when
    /// per-house capping is active.
    pub fn effective_unit_cap_for_house_idx(&self, house_idx: Option<u8>) -> Option<usize> {
        if !self.enforce_unit_cap {
            return None;
        }
        if let Some(idx) = house_idx
            && let Some(&override_cap) = self.house_unit_caps.get(&idx)
        {
            return (override_cap > 0).then_some(usize::from(override_cap));
        }
        Some(self.prod_speed.per_house_combat_cap())
    }

    /// Resolve the optional per-house live combat unit cap for `owner` (`InternedId`).
    pub fn effective_unit_cap_for_house(
        &self,
        houses: &Houses,
        owner: InternedId,
    ) -> Option<usize> {
        self.effective_unit_cap_for_house_idx(Self::house_index_of(houses, owner))
    }

    /// Apply persisted user doctrine settings without clobbering live dynamic houses or beacons.
    pub fn apply_saved_settings(&mut self, saved: &Self) {
        self.selected_allegiance = saved.selected_allegiance;
        self.selected_side = saved.selected_side.clamp(0, 3);
        self.selected_doctrine_id = saved.selected_doctrine_id.clone();
        self.build_mode = saved.build_mode;
        self.prod_speed = saved.prod_speed;
        self.script_profile = saved.script_profile;
        self.allow_ai_fighter_aa = saved.allow_ai_fighter_aa;
        self.fighter_aa_boost = saved.fighter_aa_boost;
        self.enforce_unit_cap = saved.enforce_unit_cap;
    }

    /// Look up the assigned doctrine preset for `house_idx`.
    pub fn doctrine_for_house_idx(&self, house_idx: u8) -> Option<&'static AiDoctrinePreset> {
        self.house_doctrines
            .get(&house_idx)
            .and_then(|id| find_doctrine_preset(id))
    }

    /// Look up the assigned allegiance for `house_idx`.
    pub fn allegiance_for_house_idx(&self, house_idx: u8) -> Option<AiSpawnAllegiance> {
        self.house_allegiances.get(&house_idx).copied()
    }

    /// Resolve effective script profile for `house_idx` (per-house override or global default).
    pub fn script_for_house_idx(&self, house_idx: u8) -> AiScriptProfile {
        self.house_scripts
            .get(&house_idx)
            .copied()
            .unwrap_or(self.script_profile)
    }

    /// Resolve the native `u8` registration index of `owner` in `houses`.
    pub fn house_index_of(houses: &Houses, owner: InternedId) -> Option<u8> {
        houses
            .order()
            .iter()
            .position(|id| *id == owner)
            .and_then(|idx| u8::try_from(idx).ok())
    }

    /// Look up the assigned doctrine preset for an `InternedId` house, optionally
    /// restricting lookup to embedded presets when `allow_external_disk` is `false`.
    pub fn doctrine_for_house_with_disk(
        &self,
        houses: &Houses,
        owner: InternedId,
        allow_external_disk: bool,
    ) -> Option<&'static AiDoctrinePreset> {
        let idx = Self::house_index_of(houses, owner)?;
        self.house_doctrines
            .get(&idx)
            .and_then(|id| find_doctrine_preset_with_disk(id, allow_external_disk))
    }

    /// Look up the assigned doctrine preset for an `InternedId` house.
    pub fn doctrine_for_house(
        &self,
        houses: &Houses,
        owner: InternedId,
    ) -> Option<&'static AiDoctrinePreset> {
        self.doctrine_for_house_with_disk(houses, owner, true)
    }

    /// Look up the assigned doctrine preset for an `InternedId` house, preferring
    /// any external `profiles/*.toml` pack whose `require_all_types` matches `rules`.
    pub fn doctrine_for_house_for_rules(
        &self,
        houses: &Houses,
        owner: InternedId,
        rules: &RuleSet,
    ) -> Option<&'static AiDoctrinePreset> {
        let idx = Self::house_index_of(houses, owner)?;
        self.house_doctrines
            .get(&idx)
            .and_then(|id| find_doctrine_preset_for_rules(id, rules))
    }

    /// Resolve effective script profile for an `InternedId` house.
    pub fn script_for_house(&self, houses: &Houses, owner: InternedId) -> AiScriptProfile {
        Self::house_index_of(houses, owner)
            .map(|idx| self.script_for_house_idx(idx))
            .unwrap_or(self.script_profile)
    }

    /// Add a new tactical beacon up to [`MAX_AI_TACTICAL_BEACONS`] (8).
    /// Returns `Some(beacon)` on success, or `None` if already at the 8-beacon cap.
    pub fn add_beacon(&mut self, kind: AiBeaconKind, cell: (i32, i32)) -> Option<AiTacticalBeacon> {
        if self.beacons.len() >= MAX_AI_TACTICAL_BEACONS {
            return None;
        }
        let id = self.next_beacon_id.max(1);
        self.next_beacon_id = id.saturating_add(1);
        let beacon = AiTacticalBeacon {
            id,
            kind,
            cell,
            target_entity_id: None,
            target_house_idx: None,
        };
        self.beacons.push(beacon);
        Some(beacon)
    }

    /// Add a beacon, evicting the oldest beacon if already at the 8-beacon cap.
    pub fn add_beacon_replacing_oldest(
        &mut self,
        kind: AiBeaconKind,
        cell: (i32, i32),
    ) -> AiTacticalBeacon {
        self.add_beacon_with_target_replacing_oldest(kind, cell, None)
    }

    /// Add a beacon with an optional locked entity target (used by [`AiBeaconKind::AirStrike`]),
    /// evicting the oldest beacon if already at the 8-beacon cap.
    pub fn add_beacon_with_target_replacing_oldest(
        &mut self,
        kind: AiBeaconKind,
        cell: (i32, i32),
        target_entity_id: Option<u64>,
    ) -> AiTacticalBeacon {
        while self.beacons.len() >= MAX_AI_TACTICAL_BEACONS {
            self.beacons.remove(0);
        }
        let id = self.next_beacon_id.max(1);
        self.next_beacon_id = id.saturating_add(1);
        let beacon = AiTacticalBeacon {
            id,
            kind,
            cell,
            target_entity_id,
            target_house_idx: None,
        };
        self.beacons.push(beacon);
        beacon
    }

    /// Remove a single tactical beacon by its unique `id`. Returns `true` if removed.
    pub fn remove_beacon(&mut self, id: u32) -> bool {
        if let Some(pos) = self.beacons.iter().position(|b| b.id == id) {
            self.beacons.remove(pos);
            true
        } else {
            false
        }
    }

    /// Clear all active tactical beacons.
    pub fn clear_beacons(&mut self) {
        self.beacons.clear();
    }

    /// Iterate over all active beacons of a specific [`AiBeaconKind`].
    pub fn beacons_of_kind(&self, kind: AiBeaconKind) -> impl Iterator<Item = &AiTacticalBeacon> {
        self.beacons.iter().filter(move |b| b.kind == kind)
    }

    /// Deterministically distribute a unit/team (`seed`) across active beacons of `kind`.
    pub fn pick_beacon_for_seed(
        &self,
        kind: AiBeaconKind,
        seed: u64,
    ) -> Option<AiTacticalBeacon> {
        let count = self.beacons.iter().filter(|b| b.kind == kind).count();
        if count == 0 {
            return None;
        }
        let target_idx = (seed as usize) % count;
        self.beacons
            .iter()
            .filter(|b| b.kind == kind)
            .nth(target_idx)
            .copied()
    }

    /// Find the nearest active beacon of `kind` to `(cell_x, cell_y)`.
    pub fn nearest_beacon_of_kind(
        &self,
        kind: AiBeaconKind,
        cell: (i32, i32),
    ) -> Option<AiTacticalBeacon> {
        self.beacons
            .iter()
            .filter(|b| b.kind == kind)
            .min_by_key(|b| {
                let dx = (b.cell.0 - cell.0) as i64;
                let dy = (b.cell.1 - cell.1) as i64;
                dx * dx + dy * dy
            })
            .copied()
    }

    /// Clamp/validate deserialized fields so malformed JSON never panics.
    pub fn sanitize(&mut self) {
        self.selected_side = self.selected_side.clamp(0, 3);
        if find_doctrine_preset(&self.selected_doctrine_id).is_none() {
            self.selected_doctrine_id = default_preset_for_side(self.selected_side).id.to_string();
        }
        if self.beacons.len() > MAX_AI_TACTICAL_BEACONS {
            self.beacons.truncate(MAX_AI_TACTICAL_BEACONS);
        }
        let max_id = self.beacons.iter().map(|b| b.id).max().unwrap_or(0);
        if self.next_beacon_id <= max_id {
            self.next_beacon_id = max_id.saturating_add(1).max(1);
        }
    }

    /// Optional `[tuning]` lists from the external `profiles/*.toml` pack matched against `rules`.
    /// Returns empty slices when playing vanilla YR or when `[tuning]` is omitted.
    pub fn active_tuning(&self, rules: &RuleSet) -> AiProfileTuning {
        active_profile_tuning_for_rules(rules)
    }

    pub fn non_combat_aircraft(&self, rules: &RuleSet) -> &'static [&'static str] {
        active_profile_tuning_for_rules(rules).non_combat_aircraft
    }

    pub fn tower_rush_turrets(&self, rules: &RuleSet) -> &'static [&'static str] {
        active_profile_tuning_for_rules(rules).tower_rush_turrets
    }

    pub fn summon_portals(&self, rules: &RuleSet) -> &'static [&'static str] {
        active_profile_tuning_for_rules(rules).summon_portals
    }

    pub fn portal_elites(&self, rules: &RuleSet) -> &'static [&'static str] {
        active_profile_tuning_for_rules(rules).portal_elites
    }

    pub fn tank_evolution(&self, rules: &RuleSet) -> &'static [&'static str] {
        active_profile_tuning_for_rules(rules).tank_evolution
    }
}

/// Minimum effective offensive DPS (at 15 FPS) required for a ground/air vehicle to be
/// classified as a Main Battle / Artillery combat vehicle rather than an auxiliary/support
/// vehicle (ECM jammer, sensor, mobile gap generator, repair truck, or pure mind-control unit).
pub const MIN_MAIN_BATTLE_VEHICLE_DPS: f64 = 6.0;

fn weapon_direct_combat_dps(
    wp: &crate::rules::weapon_type::WeaponType,
    rules: &RuleSet,
) -> f64 {
    if wp.never_use || wp.ares_apply_damage == Some(false) {
        return 0.0;
    }
    let wh = wp.warhead.as_deref().and_then(|name| rules.warhead(name));
    if let Some(w) = wh {
        if w.temporal || w.ivan_bomb || w.airstrike {
            return 24.0;
        }
        // Pure mind-control or Magnetron locomotor lift without high direct kinetic damage
        // is a specialist tactical controller rather than a main battle line tank.
        if (w.mind_control || w.is_locomotor) && wp.damage <= 25 && wp.ambient_damage <= 0 {
            return 2.0;
        }
    }
    let raw_damage = if wp.damage > 0 {
        wp.damage
    } else if (wp.is_sonic || wp.is_mag_beam) && wp.ambient_damage > 0 {
        wp.ambient_damage
    } else if wp.damage == 0
        && wh.is_some_and(|w| w.verses_f64[..9].iter().any(|&v| v > 0.0))
    {
        // Active non-`NeverUse` tactical debuff/freeze/attach-effect weapon (e.g. Cryo beam):
        // returns small auxiliary credit (`1.5 < MIN_MAIN_BATTLE_VEHICLE_DPS`) so it is strictly
        // capped as a `1..=3` support vehicle behind MBTs while not treated as a 0-weapon truck.
        return 1.5;
    } else {
        return 0.0;
    };
    let avg_verses = wh.map_or(1.0, |w| {
        w.verses_f64[..9].iter().map(|v| v.max(0.0)).sum::<f64>() / 9.0
    });
    let burst = wp.burst.max(1) as f64;
    let rof = wp.rof.max(1) as f64;
    let wave_mult = if wp.is_sonic || (wp.is_mag_beam && wp.ambient_damage > 0) {
        1.5
    } else {
        1.0
    };
    (raw_damage as f64) * burst * avg_verses * wave_mult * 15.0 / rof
}

/// Compute real effective offensive DPS (at 15 frames/sec) for a single `WeaponType`,
/// folding `Damage`, `Burst`, `ROF`, mean warhead `Verses`, sonic/beam ambient damage,
/// and 1-level projectile `AirburstWeapon` / `ShrapnelWeapon` sub-munitions.
pub fn weapon_effective_combat_dps(
    wp: &crate::rules::weapon_type::WeaponType,
    rules: &RuleSet,
) -> f64 {
    if wp.never_use || wp.ares_apply_damage == Some(false) {
        return 0.0;
    }
    let base = weapon_direct_combat_dps(wp, rules);
    let sub_bonus = rules.weapon_projectile(wp).map_or(0.0, |proj| {
        let rof = wp.rof.max(1) as f64;
        let airburst = proj
            .airburst_weapon
            .as_deref()
            .and_then(|id| rules.weapon(id))
            .map_or(0.0, |sub| {
                let d = weapon_direct_combat_dps(sub, rules);
                if d > 0.0 {
                    d.max((sub.damage.max(0) as f64) * 15.0 / rof)
                } else {
                    0.0
                }
            });
        let shrapnel = proj
            .shrapnel_weapon
            .as_deref()
            .and_then(|id| rules.weapon(id))
            .map_or(0.0, |sub| {
                let cnt = proj.shrapnel_count.clamp(1, 6) as f64;
                weapon_direct_combat_dps(sub, rules) * cnt * 0.35
            });
        airburst + shrapnel
    });
    base + sub_bonus
}

/// Compute real effective offensive DPS for a vehicle/unit across all weapon slots
/// (including `IsGattling=yes` multi-stage weapons) and 1-level `Spawns=` carrier/missile children.
pub fn vehicle_effective_combat_dps(obj: &ObjectType, rules: &RuleSet) -> f64 {
    let mut best_dps = 0.0_f64;
    let mut second_dps = 0.0_f64;
    let mut has_suicide_weapon = false;
    let mut has_seismic_deploy_weapon = false;
    for wp in obj
        .weapon_list
        .iter()
        .flatten()
        .filter_map(|id| rules.weapon(id))
    {
        if wp.suicide && wp.damage > 0 {
            has_suicide_weapon = true;
        }
        if obj.deploy_fire
            && obj.deploys_into.is_none()
            && obj.cost >= 1500
            && (wp.fire_once || wp.area_fire || wp.damage >= 200)
        {
            has_seismic_deploy_weapon = true;
        }
        let d = weapon_effective_combat_dps(wp, rules);
        if d > best_dps {
            second_dps = best_dps;
            best_dps = d;
        } else if d > second_dps {
            second_dps = d;
        }
    }
    let direct = best_dps + second_dps * 0.35;
    // Credit dedicated demolition / suicide vehicles (`Suicide=yes` weapon or high-cost
    // single-shot `DeployFire=yes` seismic demolition vehicles) — NEVER plain `Explodes=yes`
    // 0-weapon deployable trucks!
    let demo_dps = if direct < MIN_MAIN_BATTLE_VEHICLE_DPS
        && (has_suicide_weapon || has_seismic_deploy_weapon)
    {
        25.0
    } else {
        0.0
    };
    let spawn_dps = if obj.spawns_number > 0 {
        obj.spawns
            .as_deref()
            .and_then(|child_id| rules.object(child_id))
            .map_or(0.0, |child| {
                let child_max = child
                    .weapon_list
                    .iter()
                    .flatten()
                    .filter_map(|id| rules.weapon(id))
                    .map(|w| weapon_effective_combat_dps(w, rules))
                    .fold(0.0_f64, f64::max);
                let child_dps = if child_max > 0.0 {
                    child_max
                } else if child.missile_spawn || child.explodes {
                    18.0
                } else {
                    0.0
                };
                (obj.spawns_number as f64) * child_dps
            })
    } else {
        0.0
    };
    direct + demo_dps + spawn_dps
}

/// Whether `obj` is an auxiliary/support vehicle (e.g. Mobile Gap Generator, Sensor Array,
/// Repair IFV, ECM/Debuff Emitter, or low-DPS Mind-Control specialist) that should support
/// main battle armor in small numbers (`1..=3`) rather than replacing Main Battle Tanks.
pub fn is_auxiliary_support_vehicle(obj: &ObjectType, rules: &RuleSet) -> bool {
    if obj.category != ObjectCategory::Vehicle || obj.harvester || obj.resource_gatherer {
        return false;
    }
    vehicle_effective_combat_dps(obj, rules) < MIN_MAIN_BATTLE_VEHICLE_DPS
}

/// Score a candidate `ObjectType` against an [`AiDoctrinePreset`] and [`AiScriptProfile`]
/// for AI production selection (`ai_unit_choice`).
///
/// Higher score means stronger alignment with the house's doctrine:
/// - Explicit `preferred_units` entries receive a strong priority bonus (stronger for earlier slots).
/// - Role weights (`infantry`, `light_armor`, `heavy_armor`, `artillery`, `anti_air`, `fighter`,
///   `bomber`) shape non-listed units by their real stats & warhead effective DPS.
/// - Auxiliary/support vehicles (`effective_dps < 6.0`) are separated from Main Battle Tanks
///   so high-cost/high-HP 0-DPS support trucks never masquerade as `heavy_armor`.
/// - `AiTechTempo` + `AiScriptProfile` bias tech-level preference (T1 spam vs T3 high-tech).
pub fn score_unit_for_doctrine(
    preset: &AiDoctrinePreset,
    profile: AiScriptProfile,
    obj: &ObjectType,
    rules: &RuleSet,
) -> u32 {
    let mut score: u32 = 10;
    let is_aux_vehicle = is_auxiliary_support_vehicle(obj, rules);

    // 1. Direct preferred-unit hit (rank 0 gets highest bonus; capped for low-DPS support vehicles).
    if let Some(rank) = preset.preferred_unit_rank(&obj.id) {
        let rank_bonus = 240_u32.saturating_sub((rank as u32).saturating_mul(16)).max(90);
        score = score.saturating_add(if is_aux_vehicle {
            rank_bonus.min(55)
        } else {
            rank_bonus
        });
    }

    // 2. Role weight alignment inferred from ObjectType stats & warhead effective DPS.
    let w = preset.weights;
    let is_aa = obj
        .weapon_list
        .iter()
        .flatten()
        .filter_map(|id| rules.weapon(id))
        .filter_map(|wp| rules.weapon_projectile(wp))
        .any(|p| p.aa);
    let max_range = obj
        .weapon_list
        .iter()
        .flatten()
        .filter_map(|id| rules.weapon(id))
        .map(|wp| wp.range_leptons)
        .max()
        .unwrap_or(0);
    let is_artillery = !is_aux_vehicle && (max_range >= 9 * 256 || obj.spawns.is_some());

    let flying = is_flying_unit(obj);
    let amphibious = is_amphibious_unit(obj);

    match obj.category {
        ObjectCategory::Infantry => {
            score = score.saturating_add(w.infantry as u32);
            if is_aa {
                score = score.saturating_add((w.anti_air as u32) / 2);
            }
            match preset.style {
                AiTacticalStyle::ArmorPlusFlyingInfantry => {
                    if flying {
                        score = score.saturating_add(260);
                    } else {
                        score = (score / 3).max(6);
                    }
                }
                AiTacticalStyle::MassAirAndFlyingArmor => {
                    if flying {
                        score = score.saturating_add(160);
                    }
                }
                AiTacticalStyle::NavalAirAmphibious => {
                    if amphibious || flying {
                        score = score.saturating_add(160);
                    }
                }
                AiTacticalStyle::InfantryArmorCombined | AiTacticalStyle::BunkerCrawlArmorPush => {}
            }
        }
        ObjectCategory::Vehicle => {
            if is_aux_vehicle {
                // Auxiliary / support vehicle (low/zero warhead effective DPS): modest support
                // weight regardless of high Cost or Strength so MBTs always form the battle line.
                score = score.saturating_add(((w.light_armor as u32) / 3).max(8));
            } else {
                let eff_dps = vehicle_effective_combat_dps(obj, rules);
                let dps_bonus = ((eff_dps * 1.1) as u32).min(60);
                if obj.naval {
                    // Naval combat vessels built from Shipyard.
                    score = score.saturating_add(match preset.style {
                        AiTacticalStyle::NavalAirAmphibious => 240,
                        _ => 70,
                    });
                } else if is_artillery {
                    score = score.saturating_add(w.artillery as u32);
                } else if obj.cost >= 1100 || obj.strength >= 450 {
                    score = score.saturating_add(w.heavy_armor as u32);
                } else {
                    score = score.saturating_add(w.light_armor as u32);
                }
                score = score.saturating_add(dps_bonus);
            }
            if is_aa {
                score = score.saturating_add((w.anti_air as u32) / 2);
            }
            if !is_aux_vehicle {
                match preset.style {
                    AiTacticalStyle::ArmorPlusFlyingInfantry => {
                        if !flying && !obj.naval {
                            score = score.saturating_add(110);
                        } else if flying {
                            score = score.saturating_sub(40).max(5);
                        }
                    }
                    AiTacticalStyle::MassAirAndFlyingArmor => {
                        if flying {
                            // Strong preference for armored flying vehicles from War Factory!
                            score = score.saturating_add(260);
                        }
                    }
                    AiTacticalStyle::NavalAirAmphibious => {
                        if amphibious {
                            // Strong preference for amphibious/hover vehicles from War Factory!
                            score = score.saturating_add(260);
                        } else if flying {
                            // Secondary preference: flying vehicles can also cross water with the fleet.
                            score = score.saturating_add(140);
                        }
                    }
                    AiTacticalStyle::InfantryArmorCombined | AiTacticalStyle::BunkerCrawlArmorPush => {
                        if flying {
                            score = score.saturating_add(5);
                        }
                    }
                }
            }
        }
        ObjectCategory::Aircraft => {
            if obj.fighter && obj.cost <= 1600 {
                score = score.saturating_add(w.fighter as u32);
            } else {
                score = score.saturating_add(w.bomber as u32);
            }
            if is_aa {
                score = score.saturating_add((w.anti_air as u32) / 2 + (w.fighter as u32) / 3);
            }
            if matches!(
                preset.style,
                AiTacticalStyle::MassAirAndFlyingArmor | AiTacticalStyle::NavalAirAmphibious
            ) {
                score = score.saturating_add(160);
            }
        }
        ObjectCategory::Building => {
            if obj.super_weapon.is_some() {
                score = score.saturating_add(w.superweapon as u32);
            }
        }
    }

    // 3. Tech tempo + script profile tech-level affinity.
    let tl = obj.tech_level.max(0);
    let effective_tempo = match profile {
        AiScriptProfile::TechRush => AiTechTempo::T3HighTech,
        _ => preset.tempo,
    };
    let tempo_bonus = match effective_tempo {
        AiTechTempo::T1Spam => {
            if tl <= 3 {
                45
            } else if tl <= 6 {
                15
            } else {
                0
            }
        }
        AiTechTempo::T2Mid => {
            if (4..=7).contains(&tl) {
                35
            } else if tl >= 8 {
                20
            } else {
                10
            }
        }
        AiTechTempo::T3HighTech => {
            if tl >= 8 {
                60
            } else if tl >= 5 {
                20
            } else {
                0
            }
        }
    };
    // 4. Dampen utility/scout units (dogs, engineers, spies) so AI builds real combat squads
    // instead of flooding dozens of dogs or non-combatants.
    if obj.engineer
        || obj.agent
        || obj.infiltrate
        || (obj.category == ObjectCategory::Infantry && obj.detect_disguise && obj.cost <= 300)
    {
        return (score / 4).max(4);
    }
    score.saturating_add(tempo_bonus)
}

#[cfg(all(test, tests_sim_a_b))]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn forty_yr_example_toml_presets_ten_per_side_unique_ids() {
        let yr_presets = all_yr_vanilla_presets();
        assert_eq!(yr_presets.len(), 40);

        const RETAIL_YR_ALLOWLIST: &[&str] = &[
            "E1", "GGI", "JUMPJET", "CLEG", "SNIPE", "TANY", "MTNK", "FV", "ROBO", "TNKD",
            "MGTK", "SREF", "BFRT", "CARR", "AEGIS", "DEST", "DLPH", "ORCA", "BEAG", "E2",
            "FLAKT", "SHK", "DESO", "TERROR", "IVAN", "BORIS", "HTNK", "HTK", "DRON", "V3",
            "TTNK", "DTRUCK", "APOC", "ZEP", "SCHP", "DRED", "SUB", "HYD", "SQD", "INIT",
            "BRUTE", "VIRUS", "YURIPR", "YURIX", "LTNK", "YTNK", "CAOS", "TELE", "MIND",
            "DISK", "BSUB",
        ];
        let mut ids = BTreeSet::new();
        let mut counts = [0usize; 4];
        for p in yr_presets {
            assert!(ids.insert(p.id), "yr_vanilla duplicate preset id: {}", p.id);
            assert!(!p.name_zh.is_empty(), "yr_vanilla empty name for {}", p.id);
            assert!(
                (0..=3).contains(&p.side_index),
                "yr_vanilla bad side_index {} for {}",
                p.side_index,
                p.id
            );
            assert!(p.weights.total() > 0, "yr_vanilla zero weights for {}", p.id);
            assert!(
                p.attack_threshold >= 2,
                "yr_vanilla threshold too low for {}",
                p.id
            );
            assert_eq!(
                p.ext,
                &AiPresetExt::EMPTY,
                "built-in yr_vanilla preset {} must carry &AiPresetExt::EMPTY",
                p.id
            );
            for &u in p.preferred_units {
                assert!(
                    RETAIL_YR_ALLOWLIST
                        .iter()
                        .any(|allowed| allowed.eq_ignore_ascii_case(u)),
                    "non-retail unit id {u} found in built-in preset {}",
                    p.id
                );
            }
            counts[p.side_index as usize] += 1;
        }
        assert_eq!(counts, [10, 10, 10, 10], "yr_vanilla must have 10 presets per side");
        for side in 0..=3 {
            assert_eq!(
                presets_for_side_in_set(side, AiProfileSet::YrVanilla).count(),
                10
            );
            assert_eq!(
                default_preset_for_side_in_set(side, AiProfileSet::YrVanilla).side_index,
                side
            );
        }
    }

    #[test]
    fn toml_parser_accepts_bom_require_all_types_tuning_and_rejects_malformed_input() {
        let sample = "\u{feff}# UTF-8 BOM + comment\n\
            profile_set = \"four_side\"\n\
            require_all_types = [\"MOD_CNST\", \"CustomCountryA\"]\n\
            side_names_zh = [\"盟军\", \"苏军\", \"扩展三\", \"扩展四\"]\n\
            [tuning]\n\
            non_combat_aircraft = [\"SUPP_JET\"]\n\
            tower_rush_turrets = [\"MOD_TURR\"]\n\
            summon_portals = [\"MOD_PORTAL\"]\n\
            portal_elites = [\"MOD_ELITE\"]\n\
            tank_evolution = [\"MOD_T1\", \"MOD_T2\", \"MOD_T3\"]\n\
            side0_super_units = [\"TANY\", \"APOC\"]\n\
            side1_super_units = [\"BORIS\"]\n\
            side2_super_units = [\"YURIPR\"]\n\
            side3_super_units = [\"MOD_EPIC\"]\n\
            side0_superweapons = [\"LightningStormSpecial\", \"ChronoSphereSpecial\"]\n\
            side1_superweapons = [\"NukeSpecial\", \"IronCurtainSpecial\"]\n\
            side2_superweapons = [\"PsychicDominatorSpecial\", \"GeneticConverterSpecial\"]\n\
            side3_superweapons = [\"MOD_SW_A\", \"MOD_SW_B\"]\n\
            quick_tech_units = [\"TANY\", \"BORIS\", \"YURIPR\", \"APOC\"]\n\
            campaign_heroes = [\"TANY\", \"BORIS\", \"YURIPR\", \"MOD_HERO\"]\n\
            [[presets]]\n\
            id = \"custom_test_doc\"\n\
            name_zh = \"自定义测试战术\"\n\
            side_index = 2\n\
            country_hint = \"CustomCountryA\"\n\
            style = \"ArmorPlusFlyingInfantry\"\n\
            tempo = \"T3HighTech\"\n\
            attack_threshold = 9\n\
            preferred_units = [\n\
                \"YTNK\", # inline comment\n\
                \"TELE\"\n\
            ]\n\
            [presets.weights]\n\
            infantry = 15\n\
            heavy_armor = 99\n";
        let pack = parse_ai_profile_toml_pack(sample).expect("valid BOM TOML pack");
        assert_eq!(pack.profile_set, AiProfileSet::CustomFourSide);
        assert_eq!(pack.require_all_types, vec!["MOD_CNST", "CustomCountryA"]);
        assert_eq!(pack.tuning.non_combat_aircraft, vec!["SUPP_JET"]);
        assert_eq!(pack.tuning.tank_evolution, vec!["MOD_T1", "MOD_T2", "MOD_T3"]);
        assert_eq!(pack.tuning.side_super_units[0], vec!["TANY", "APOC"]);
        assert_eq!(pack.tuning.side_super_units[3], vec!["MOD_EPIC"]);
        assert_eq!(
            pack.tuning.side_superweapons[0],
            vec!["LightningStormSpecial", "ChronoSphereSpecial"]
        );
        assert_eq!(pack.tuning.side_superweapons[3], vec!["MOD_SW_A", "MOD_SW_B"]);
        assert_eq!(
            pack.tuning.quick_tech_units,
            vec!["TANY", "BORIS", "YURIPR", "APOC"]
        );
        assert_eq!(
            pack.tuning.campaign_heroes,
            vec!["TANY", "BORIS", "YURIPR", "MOD_HERO"]
        );
        assert_eq!(pack.presets.len(), 1);
        assert_eq!(pack.presets[0].id, "custom_test_doc");
        assert_eq!(pack.presets[0].preferred_units, vec!["YTNK", "TELE"]);
        assert_eq!(pack.presets[0].weights.heavy_armor, 99);

        // Vanilla YR ruleset lacks MOD_CNST / CustomCountryA -> pack silently skipped!
        let yr_rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(
            "[Countries]\n0=Americans\n1=Russians\n2=YuriCountry\n\
             [BuildingTypes]\n0=GACNST\n[GACNST]\nConstructionYard=yes\n",
        ))
        .unwrap();
        assert!(!pack.matches_rules(&yr_rules));

        // Mod ruleset containing both MOD_CNST and CustomCountryA -> pack auto-activates!
        let mod_rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(
            "[Countries]\n0=Americans\n1=Russians\n2=CustomCountryA\n\
             [BuildingTypes]\n0=MOD_CNST\n[MOD_CNST]\nConstructionYard=yes\n",
        ))
        .unwrap();
        assert!(pack.matches_rules(&mod_rules));

        // Detection is a pure function of rules: no process state survives the call, so a
        // vanilla lookup after a modded detect still answers with the built-in catalog.
        let _ = AiProfileSet::detect(&mod_rules);
        assert_eq!(AiProfileSet::detect(&yr_rules), AiProfileSet::YrVanilla);
        for side in 0..4 {
            assert_eq!(
                default_preset_for_side_for_rules(side, &yr_rules).id,
                default_preset_for_side(side).id
            );
            assert!(presets_for_side_for_rules(side, &yr_rules).count() >= 1);
        }
        assert_eq!(active_profile_tuning_for_rules(&yr_rules), AiProfileTuning::EMPTY);
        assert_eq!(active_profile_tuning(), AiProfileTuning::EMPTY);
        assert!(parse_ai_profile_toml("[[presets]]\nid = \"missing_name\"").is_err());
        assert!(parse_ai_profile_toml("profile_set = \"unknown_mod\"").is_err());
    }

    #[test]
    fn warhead_effective_dps_separates_main_battle_tank_from_expensive_support_vehicle() {
        let ini = "\
[Countries]
0=Americans
[Warheads]
0=APWH
1=EMPWH
[APWH]
Verses=100%,100%,90%,80%,80%,80%,65%,45%,30%,0%,0%
[EMPWH]
Verses=2%,2%,2%,2%,2%,2%,1%,1%,1%,0%,0%
[WeaponTypes]
0=MBTGUN
1=EMPAURA
2=HEALBEAM
[MBTGUN]
Damage=90
ROF=45
Range=6
Warhead=APWH
[EMPAURA]
Damage=10
ROF=60
Range=8
Warhead=EMPWH
[HEALBEAM]
Damage=-50
ROF=30
Range=5
Warhead=APWH
[VehicleTypes]
0=REAL_MBT
1=EXPENSIVE_ECM
2=REPAIR_TRUCK
[REAL_MBT]
TechLevel=6
Cost=1200
Strength=520
Primary=MBTGUN
[EXPENSIVE_ECM]
TechLevel=8
Cost=1800
Strength=750
Primary=EMPAURA
[REPAIR_TRUCK]
TechLevel=5
Cost=1400
Strength=600
Primary=HEALBEAM
";
        let rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(ini)).unwrap();
        let mbt = rules.object("REAL_MBT").unwrap();
        let ecm = rules.object("EXPENSIVE_ECM").unwrap();
        let rep = rules.object("REPAIR_TRUCK").unwrap();

        assert!(vehicle_effective_combat_dps(mbt, &rules) > 20.0);
        assert!(!is_auxiliary_support_vehicle(mbt, &rules));
        assert!(is_auxiliary_support_vehicle(ecm, &rules));
        assert!(is_auxiliary_support_vehicle(rep, &rules));

        let armor_doc = find_doctrine_preset("allied_armor_flyinf").unwrap();
        let mbt_score =
            score_unit_for_doctrine(armor_doc, AiScriptProfile::VanillaScript, mbt, &rules);
        let ecm_score =
            score_unit_for_doctrine(armor_doc, AiScriptProfile::VanillaScript, ecm, &rules);
        let rep_score =
            score_unit_for_doctrine(armor_doc, AiScriptProfile::VanillaScript, rep, &rules);
        assert!(
            mbt_score > ecm_score * 2 && mbt_score > rep_score * 2,
            "Main Battle Tank ({mbt_score}) must dramatically outscore expensive low-DPS ECM ({ecm_score}) and repair ({rep_score}) vehicles"
        );
    }

    #[test]
    fn build_mode_and_prod_speed_are_decoupled() {
        let mut state = AiDoctrineState::default();
        assert_eq!(state.build_mode, AiBuildMode::Conservative);
        assert_eq!(state.prod_speed, AiProdSpeed::Normal1x);
        assert!(!state.build_mode.allows_cliff_jump());
        assert!(!state.build_mode.allows_clutter_bulldoze());
        assert!(!state.build_mode.allows_dense_multi_factory());
        assert_eq!(state.prod_speed.build_time_factor(), None);

        // Conservative build mode + Burst1000 speed must stay conservative!
        state.prod_speed = AiProdSpeed::Burst1000;
        assert!(!state.build_mode.allows_cliff_jump());
        assert!(!state.build_mode.allows_clutter_bulldoze());
        assert_eq!(state.prod_speed.speed_multiplier(), 11);
        assert_eq!(
            state.prod_speed.build_time_factor(),
            Some((1_i64 << 16) / 11)
        );

        // BugRush build mode + Normal1x speed must enable cliff-jump/bulldoze without speed cheat!
        state.build_mode = AiBuildMode::BugRush;
        state.prod_speed = AiProdSpeed::Normal1x;
        assert!(state.build_mode.allows_cliff_jump());
        assert!(state.build_mode.allows_clutter_bulldoze());
        assert!(state.build_mode.allows_dense_multi_factory());
        assert_eq!(state.prod_speed.build_time_factor(), None);
    }

    #[test]
    fn tactical_beacons_cap_add_remove_clear_and_distribute() {
        let mut state = AiDoctrineState::default();
        let mut ids = Vec::new();
        for i in 0..MAX_AI_TACTICAL_BEACONS {
            let kind = match i % 3 {
                0 => AiBeaconKind::GroundAttack,
                1 => AiBeaconKind::AirSuperiority,
                _ => AiBeaconKind::DefendRally,
            };
            let b = state
                .add_beacon(kind, (10 + i as i32, 20 + i as i32))
                .expect("should accept up to 8 beacons");
            ids.push(b.id);
        }
        assert_eq!(state.beacons.len(), 8);
        // 9th beacon rejected by cap
        assert!(state.add_beacon(AiBeaconKind::GroundAttack, (99, 99)).is_none());
        assert_eq!(state.beacons.len(), 8);

        // Distribution across multiple GroundAttack beacons (indices 0, 3, 6 -> 3 beacons)
        let g0 = state
            .pick_beacon_for_seed(AiBeaconKind::GroundAttack, 0)
            .unwrap();
        let g1 = state
            .pick_beacon_for_seed(AiBeaconKind::GroundAttack, 1)
            .unwrap();
        let g2 = state
            .pick_beacon_for_seed(AiBeaconKind::GroundAttack, 2)
            .unwrap();
        assert_ne!(g0.id, g1.id);
        assert_ne!(g1.id, g2.id);

        // Remove single beacon frees slot
        assert!(state.remove_beacon(ids[2]));
        assert!(!state.remove_beacon(ids[2]));
        assert_eq!(state.beacons.len(), 7);
        assert!(state.add_beacon(AiBeaconKind::DefendRally, (50, 50)).is_some());
        assert_eq!(state.beacons.len(), 8);

        // Clear all
        state.clear_beacons();
        assert!(state.beacons.is_empty());
    }

    #[test]
    fn serde_roundtrip_and_sanitize() {
        let mut state = AiDoctrineState::default();
        assert!(state.select_doctrine("side4_mass_air"));
        assert_eq!(state.selected_side, 3);
        let expected_soviet_id = find_doctrine_preset("soviet_armor_flyinf").unwrap().id;
        state.assign_house_doctrine(
            4,
            "soviet_armor_flyinf",
            AiSpawnAllegiance::EnemyReinforcement,
        );
        state.add_beacon(AiBeaconKind::AirSuperiority, (42, 77));

        let json = serde_json::to_string(&state).unwrap();
        let mut decoded: AiDoctrineState = serde_json::from_str(&json).unwrap();
        decoded.sanitize();
        assert_eq!(decoded, state);
        assert_eq!(
            decoded.doctrine_for_house_idx(4).unwrap().id,
            expected_soviet_id
        );
        // Legacy ID alias resolves cleanly without breaking older configs.
        assert_eq!(
            find_doctrine_preset("soviet_t3_heavy_push").unwrap().id,
            expected_soviet_id
        );
    }

    #[test]
    fn doctrine_unit_scoring_matches_five_core_tactical_styles() {
        let ini = "\
[Countries]
0=Americans
1=Russians
[Warheads]
0=WH
[WH]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=AGPROJ
1=AAPROJ
[AGPROJ]
AG=yes
AA=no
[AAPROJ]
AG=yes
AA=yes
[WeaponTypes]
0=GUN
1=AAWPN
[GUN]
Damage=40
Range=5
ROF=30
Warhead=WH
Projectile=AGPROJ
[AAWPN]
Damage=50
Range=7
ROF=25
Warhead=WH
Projectile=AAPROJ
[InfantryTypes]
0=E1
1=JUMPJET
[E1]
TechLevel=1
Cost=200
Strength=125
Primary=GUN
[JUMPJET]
TechLevel=4
Cost=600
Strength=150
JumpJet=yes
Primary=AAWPN
[VehicleTypes]
0=APOC
1=ZEP
2=HOVERTNK
[APOC]
TechLevel=9
Cost=1750
Strength=800
Primary=AAWPN
[ZEP]
TechLevel=7
Cost=2000
Strength=2000
JumpJet=yes
ConsideredAircraft=yes
Primary=GUN
[HOVERTNK]
TechLevel=5
Cost=1000
Strength=400
SpeedType=Amphibious
MovementZone=AmphibiousCrusher
Primary=GUN
";
        let rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(ini))
            .expect("rules");
        let e1 = rules.object("E1").unwrap();
        let jumpjet = rules.object("JUMPJET").unwrap();
        let apoc = rules.object("APOC").unwrap();
        let zep = rules.object("ZEP").unwrap();
        let hover = rules.object("HOVERTNK").unwrap();

        // 1. Armor + Flying Infantry: prefers flying infantry over ground infantry, heavy ground armor over air vehicle.
        let armor_fly = find_doctrine_preset("allied_armor_flyinf").unwrap();
        assert!(
            score_unit_for_doctrine(armor_fly, AiScriptProfile::VanillaScript, jumpjet, &rules)
                > score_unit_for_doctrine(armor_fly, AiScriptProfile::VanillaScript, e1, &rules) * 10
        );
        assert!(
            score_unit_for_doctrine(armor_fly, AiScriptProfile::VanillaScript, apoc, &rules)
                > score_unit_for_doctrine(armor_fly, AiScriptProfile::VanillaScript, zep, &rules)
        );

        // 2. Mass Air + Flying Armor: War Factory strongly prefers armored flying vehicles.
        let mass_air = find_doctrine_preset("soviet_mass_air").unwrap();
        assert!(
            score_unit_for_doctrine(mass_air, AiScriptProfile::VanillaScript, zep, &rules)
                > score_unit_for_doctrine(mass_air, AiScriptProfile::VanillaScript, apoc, &rules)
        );

        // 3. Naval + Air + Amphibious: War Factory strongly prefers amphibious vehicles.
        let naval_amphib = find_doctrine_preset("allied_naval_air_amphib").unwrap();
        assert!(is_amphibious_unit(hover));
        assert!(!is_amphibious_unit(apoc));
        assert!(
            score_unit_for_doctrine(naval_amphib, AiScriptProfile::VanillaScript, hover, &rules)
                > score_unit_for_doctrine(naval_amphib, AiScriptProfile::VanillaScript, apoc, &rules)
        );
    }

    #[test]
    fn script_profile_adjusts_effective_attack_threshold() {
        let balanced = find_doctrine_preset("allied_inf_armor").unwrap();
        let vanilla = balanced.effective_attack_threshold(AiScriptProfile::VanillaScript);
        let decap = balanced.effective_attack_threshold(AiScriptProfile::Decapitation);
        let hold = balanced.effective_attack_threshold(AiScriptProfile::FrontlineHold);
        assert!(decap < vanilla);
        assert!(hold > vanilla);
    }

    #[test]
    fn all_loaded_presets_fit_compact_two_column_ui_budget() {
        for p in all_custom_four_side_presets()
            .iter()
            .chain(all_yr_vanilla_presets())
        {
            assert!(
                !p.name_zh.is_empty() && p.name_zh.chars().count() <= 16,
                "preset {} label {:?} outside 2-column UI budget",
                p.id,
                p.name_zh
            );
        }
    }

    #[test]
    fn four_ai_difficulty_presets_and_anti_lag_caps_are_consistent() {
        assert_eq!(AiProdSpeed::Normal1x.label_zh(), "标准困难电脑");
        assert_eq!(AiProdSpeed::Fast2x.label_zh(), "2倍生产速度");
        assert_eq!(AiProdSpeed::Ultra4x.label_zh(), "4倍生产速度");
        assert_eq!(AiProdSpeed::Burst1000.label_zh(), "Bug级建造");

        // Bug级建造 auto-pairs with BugRush; first three tiers default to Conservative.
        assert_eq!(AiProdSpeed::Normal1x.default_build_mode(), AiBuildMode::Conservative);
        assert_eq!(AiProdSpeed::Fast2x.default_build_mode(), AiBuildMode::Conservative);
        assert_eq!(AiProdSpeed::Ultra4x.default_build_mode(), AiBuildMode::Conservative);
        assert_eq!(AiProdSpeed::Burst1000.default_build_mode(), AiBuildMode::BugRush);

        // Factory expansion scales strictly by tier and keeps Bug级建造 bounded <= 72 nodes.
        assert_eq!(AiProdSpeed::Normal1x.extra_factory_caps(false), None);
        let (wf2, _, _, _, _, nodes2) = AiProdSpeed::Fast2x.extra_factory_caps(false).unwrap();
        let (wf4, _, _, _, _, nodes4) = AiProdSpeed::Ultra4x.extra_factory_caps(false).unwrap();
        let (wfb, _, _, _, _, nodesb) = AiProdSpeed::Burst1000.extra_factory_caps(true).unwrap();
        assert!(wf2 < wf4 && wf4 < wfb && wfb <= 6);
        assert!(nodes2 <= 64 && nodes4 <= 64 && nodesb <= 72);

        // Anti-lag per-house & global combat unit ceilings stay strictly bounded.
        assert!(AiProdSpeed::Normal1x.per_house_combat_cap() < AiProdSpeed::Fast2x.per_house_combat_cap());
        assert!(AiProdSpeed::Fast2x.per_house_combat_cap() < AiProdSpeed::Ultra4x.per_house_combat_cap());
        assert!(AiProdSpeed::Ultra4x.per_house_combat_cap() < AiProdSpeed::Burst1000.per_house_combat_cap());
        assert!(AiProdSpeed::Burst1000.per_house_combat_cap() <= 110);
        assert!(AiProdSpeed::Burst1000.global_dynamic_ai_combat_budget() <= 280);
        assert!(AiProdSpeed::Burst1000.auto_power_guarantee());
        assert!(!AiProdSpeed::Ultra4x.auto_power_guarantee());
    }

    #[test]
    fn gattling_multistage_and_airburst_weapons_score_as_mbts_while_explodes_0weapon_truck_is_aux() {
        let ini = "\
[Countries]
0=Americans
[Warheads]
0=APWH
[APWH]
Verses=100%,100%,90%,80%,80%,80%,65%,45%,30%,0%,0%
[Projectiles]
0=PlasmaProj
[PlasmaProj]
AG=yes
AirburstWeapon=PlasmaBurstW
[WeaponTypes]
0=StageZeroW
1=HeavyStageThreeW
2=PlasmaCarrierW
3=PlasmaBurstW
[StageZeroW]
Damage=1
ROF=60
Range=6
Warhead=APWH
[HeavyStageThreeW]
Damage=120
Burst=2
ROF=50
Range=7
Warhead=APWH
[PlasmaCarrierW]
Damage=1
ROF=60
Range=6
Warhead=APWH
Projectile=PlasmaProj
[PlasmaBurstW]
Damage=110
ROF=60
Range=6
Warhead=APWH
[VehicleTypes]
0=GATTLING_HEAVY
1=AIRBURST_HEAVY
2=UNARMED_DEPLOY_TRUCK
[GATTLING_HEAVY]
TechLevel=8
Cost=1800
Strength=700
IsGattling=yes
TurretCount=1
WeaponCount=4
Weapon1=StageZeroW
Weapon3=HeavyStageThreeW
[AIRBURST_HEAVY]
TechLevel=9
Cost=2000
Strength=850
Primary=PlasmaCarrierW
[UNARMED_DEPLOY_TRUCK]
TechLevel=7
Cost=1750
Strength=600
Explodes=yes
DeploysInto=SOME_TURRET
";
        let rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(ini)).unwrap();
        let gatt = rules.object("GATTLING_HEAVY").unwrap();
        let airb = rules.object("AIRBURST_HEAVY").unwrap();
        let truck = rules.object("UNARMED_DEPLOY_TRUCK").unwrap();

        assert!(vehicle_effective_combat_dps(gatt, &rules) > 30.0);
        assert!(vehicle_effective_combat_dps(airb, &rules) > 15.0);
        assert_eq!(vehicle_effective_combat_dps(truck, &rules), 0.0);
        assert!(!is_auxiliary_support_vehicle(gatt, &rules));
        assert!(!is_auxiliary_support_vehicle(airb, &rules));
        assert!(is_auxiliary_support_vehicle(truck, &rules));
    }

    #[test]
    fn extended_commander_toml_schema_and_helpers_parse_and_query_cleanly() {
        let toml = r#"
            profile_set = "four_side"
            require_all_types = ["GACNST", "NACNST", "YACNST", "SYN_CNST4"]

            [tuning]
            warhead_emp_overrides = [{ warhead = "SYN_EMP_FRAG_WH", duration = 90, cap = 150 }]
            side_paradrop_planes = ["SYN_PD_0", "SYN_PD_1", "SYN_PD_2", "SYN_PD_3"]
            side0_light_airdrop_infantry = ["E1", "GGI"]
            side1_light_airdrop_infantry = ["E2", "FLAKT"]
            side2_light_airdrop_infantry = ["INIT", "BRUTE"]
            side3_light_airdrop_infantry = ["SYN_INF_A"]
            side0_light_airdrop_vehicles = ["MTNK", "FV"]
            side1_light_airdrop_vehicles = ["HTNK", "HTK"]
            side2_light_airdrop_vehicles = ["LTNK", "YTNK"]
            side3_light_airdrop_vehicles = ["SYN_VEH_A"]

            [[presets]]
            id = "syn_elite_commander"
            name_zh = "合成精锐师团"
            side_index = 0
            country_hint = "Americans"
            style = "naval_air"
            tempo = "T3HighTech"
            attack_threshold = 8
            preferred_units = ["MTNK", "BFRT"]
            bypass_campaign_tech_cap = true
            cross_subfaction = true
            strict_queues = true
            defense_after_production = true
            defense_build_time_multiplier = 0.20
            defense_power_drain_multiplier = 0.20
            defense_crawl = true
            bypass_build_limit_types = ["SYN_TOWER_H"]
            forbidden_buildings = ["GAGAP"]
            pre_t3_only_units = ["SYN_EARLY_FEINT"]
            seizer_hit_and_run_units = ["SYN_HIT_RUN_JET"]
            disable_default_offensive_chrono = true
            abductor_auto_release_units = ["SYN_ABDUCTOR"]
            high_threat_only_units = ["SYN_SNIPER_TNK"]
            building_hunter_units = ["SYN_SIEGE_APC"]
            decapitation_units = ["SYN_DECAP_SUB"]
            kamikaze_rush_units = ["SYN_DEMO_BOAT"]
            frontline_defense_anchor_types = ["SYN_TOWER_H"]
            vehicle_queue = [
                { type_id = "MTNK", weight = 3 },
                { type_id = "BFRT", weight = 2 },
            ]
            infantry_queue = [
                { type_id = "TANY", weight = 1 },
                { type_id = "GGI", weight = 10 },
            ]
            aircraft_queue = [
                { type_id = "BEAG", weight = 4 },
                { type_id = "ORCA", weight = 4 },
            ]
            naval_queue = [
                { type_id = "DEST", weight = 3 },
                { type_id = "SYN_FRIGATE_ATK", weight = 3 },
            ]
            defense_queue = [
                { type_id = "GTGCAN", weight = 4 },
                { type_id = "SYN_TOWER_H", weight = 4 },
            ]
            unit_caps = [
                { type_id = "TANY", max_alive = 1 },
                { type_id = "ORCA", max_alive = 3 },
                { type_id = "SYN_FERRY_BOAT", max_alive = 0 },
            ]
            scaled_unit_caps = [
                { type = "SYN_SKY_FORTRESS", caps = [1, 2, 3, 5] },
            ]
            gunner_loadouts = [
                { unit_type = "SYN_GUNNER_RIG", weapon_slots = [2, 5, 7, 19] },
            ]
            strategic_airdrop = { plane_count = 10, base_interval_frames = 2400, extra_vehicles = ["SYN_GUNNER_RIG"] }
            deploy_shield_hunters = [
                { attack_type = "SYN_FRIGATE_ATK", shield_type = "SYN_FRIGATE_SHD", engage_range_leptons = 2176, shield_hp_pct = 50 },
            ]
            [presets.factory_caps]
            war_factory = 3
            barracks = 3
            airfield = 1
            runway = 4
            shipyard = 3
            runway_types = ["SYN_RUNWAY"]
            [[presets.transport_payloads]]
            transport_type = "BFRT"
            overcapacity = true
            replace_initial_payload = true
            passengers = [["GGI", 4], ["SNIPE", 2], ["E1", 2]]
            [[presets.airdrop_reinforcements]]
            transport_type = "SYN_DROPSHIP"
            passengers = [["E1", 6]]
            base_interval_frames = 1800
            anchor_buildings = ["GAAIRC"]
            [[presets.building_periodic_spawns]]
            anchor_buildings = ["GACSPH"]
            composition = [["MTNK", 3], ["BFRT", 3], ["SREF", 3]]
            interval_frames = 675
            maintain_count = true
            chrono_strike = true
            is_naval_staging = false
            [[presets.building_periodic_spawns]]
            anchor_buildings = ["GAYARD"]
            ferry_transport_type = "SYN_FERRY_BOAT"
            composition = [["MTNK", 2], ["SREF", 2]]
            interval_frames = 1200
            maintain_count = false
            spawn_at_frontline_defense = true
            drop_pod_frontline = true
            [[presets.unmanned_hijack_events]]
            anchor_buildings = ["SYN_TOWER_H"]
            hijacker_type = "SYN_HIJACKER"
            candidate_vehicles = ["SYN_LOOT_TANK"]
            interval_frames = 1350
            count = 1
            [[presets.multi_gunship_spawns]]
            anchor_buildings = ["SYN_GUNSHIP_TOWER"]
            gunship_type = "SYN_HEAVY_GUNSHIP"
            wave_count = 4
            max_alive = 8
            min_sector_spacing_cells = 14
            interval_frames = 900
            [presets.weights]
            infantry = 70
            heavy_armor = 100
        "#;

        let pack = parse_ai_profile_toml_pack(toml).expect("parse extended commander preset");
        assert_eq!(pack.tuning.warhead_emp_overrides.len(), 1);
        assert_eq!(pack.tuning.warhead_emp_overrides[0].warhead, "SYN_EMP_FRAG_WH");
        assert_eq!(pack.tuning.warhead_emp_overrides[0].duration, 90);
        assert_eq!(pack.tuning.warhead_emp_overrides[0].cap, 150);
        assert_eq!(
            pack.tuning.side_paradrop_planes,
            [
                "SYN_PD_0".to_string(),
                "SYN_PD_1".to_string(),
                "SYN_PD_2".to_string(),
                "SYN_PD_3".to_string()
            ]
        );
        assert_eq!(pack.tuning.side_light_airdrop_infantry[0], vec!["E1", "GGI"]);
        assert_eq!(pack.tuning.side_light_airdrop_vehicles[0], vec!["MTNK", "FV"]);

        assert_eq!(pack.presets.len(), 1);
        let leaked = leak_owned_preset(pack.presets[0].clone());
        assert_eq!(leaked.style, AiTacticalStyle::NavalAirAmphibious);

        let ext = leaked.ext;
        assert!(ext.bypass_campaign_tech_cap);
        assert!(ext.cross_subfaction);
        assert!(ext.strict_queues);
        assert!(ext.defense_after_production);
        assert_eq!(ext.defense_build_time_pct, 20);
        assert_eq!(ext.defense_power_drain_pct, 20);
        assert!(ext.defense_crawl);
        assert!(ext.disable_default_offensive_chrono);
        assert!(ext.is_in_defense_queue("gtgcan"));
        assert!(ext.is_in_defense_queue("SYN_TOWER_H"));
        assert!(!ext.is_in_defense_queue("MTNK"));
        assert_eq!(ext.factory_caps.war_factory, Some(3));
        assert_eq!(ext.factory_caps.barracks, Some(3));
        assert_eq!(ext.factory_caps.airfield, Some(1));
        assert_eq!(ext.factory_caps.runway, Some(4));
        assert_eq!(ext.factory_caps.shipyard, Some(3));
        assert!(ext.is_runway_type("syn_runway"));
        assert!(!ext.is_runway_type("GAAIRC"));
        assert!(ext.bypasses_build_limit("syn_tower_h"));
        assert!(
            ext.bypasses_build_limit("syn_sky_fortress"),
            "scaled_unit_caps entries must also bypass ruleset BuildLimit"
        );
        assert!(!ext.bypasses_build_limit("GTGCAN"));
        assert!(ext.forbids_building("gagap"));
        assert!(!ext.forbids_building("GACSPH"));
        assert_eq!(ext.unit_cap_for("tany"), Some(1));
        assert_eq!(ext.unit_cap_for("ORCA"), Some(3));
        assert_eq!(ext.unit_cap_for("syn_ferry_boat"), Some(0));
        assert_eq!(ext.unit_cap_for("MTNK"), None);
        assert_eq!(ext.effective_unit_cap("syn_sky_fortress", 0), Some(1));
        assert_eq!(ext.effective_unit_cap("syn_sky_fortress", 1), Some(2));
        assert_eq!(ext.effective_unit_cap("syn_sky_fortress", 2), Some(3));
        assert_eq!(ext.effective_unit_cap("syn_sky_fortress", 3), Some(5));
        assert_eq!(ext.effective_unit_cap("syn_sky_fortress", 9), Some(5));
        assert_eq!(ext.effective_unit_cap("ORCA", 2), Some(3));
        assert_eq!(ext.effective_unit_cap("syn_ferry_boat", 0), Some(0));
        assert!(ext.is_pre_t3_only_unit("syn_early_feint"));
        assert!(!ext.is_pre_t3_only_unit("GGI"));
        assert!(ext.is_seizer_hit_and_run_unit("syn_hit_run_jet"));
        assert!(ext.is_multi_gunship_unit("syn_heavy_gunship"));
        assert!(ext.is_special_micro_aircraft("syn_hit_run_jet"));
        assert!(ext.is_special_micro_aircraft("syn_heavy_gunship"));
        assert!(!ext.is_special_micro_aircraft("ORCA"));

        let gl = ext
            .find_gunner_loadout("syn_gunner_rig")
            .expect("gunner loadout");
        assert_eq!(gl.weapon_slots, &[2, 5, 7, 19]);
        let sa = ext.strategic_airdrop.expect("strategic airdrop");
        assert_eq!(sa.plane_count, 10);
        assert_eq!(sa.base_interval_frames, 2400);
        assert_eq!(sa.extra_vehicles, &["SYN_GUNNER_RIG"]);

        // `explicitly_queues_unit` matches unit production queues (not defense/anchors).
        assert!(ext.explicitly_queues_unit("mtnk"));
        assert!(ext.explicitly_queues_unit("GGI"));
        assert!(ext.explicitly_queues_unit("BEAG"));
        assert!(ext.explicitly_queues_unit("SYN_FRIGATE_ATK"));
        assert!(!ext.explicitly_queues_unit("GTGCAN"));
        assert!(!ext.explicitly_queues_unit("SYN_FRIGATE_SHD"));

        // `is_whitelisted_type` & `is_explicitly_whitelisted_unit` match across all queues, caps,
        // scaled caps, pre-t3 feints, gunner loadouts, payloads, airdrops, periodic spawns + ferries,
        // hijacks, multi-gunships, seizers, strategic airdrop extras, shield hunters, and micro lists.
        for sym in [
            "MTNK",
            "bfrt",
            "tany",
            "beag",
            "dest",
            "gtgcan",
            "syn_tower_h",
            "syn_runway",
            "snipe",
            "syn_dropship",
            "gaairc",
            "gacsph",
            "sref",
            "syn_frigate_atk",
            "syn_frigate_shd",
            "syn_abductor",
            "syn_sniper_tnk",
            "syn_siege_apc",
            "syn_decap_sub",
            "syn_demo_boat",
            "syn_sky_fortress",
            "syn_early_feint",
            "syn_gunner_rig",
            "syn_ferry_boat",
            "syn_hijacker",
            "syn_loot_tank",
            "syn_gunship_tower",
            "syn_heavy_gunship",
            "syn_hit_run_jet",
        ] {
            assert!(
                ext.is_whitelisted_type(sym) && ext.is_explicitly_whitelisted_unit(sym),
                "expected '{sym}' to be whitelisted"
            );
        }
        assert!(!ext.is_whitelisted_type("GAGAP"));
        assert!(!ext.is_whitelisted_type("UNLISTED_UNIT"));

        let payload = ext.payload_for("bfrt").expect("BFRT payload");
        assert!(payload.overcapacity);
        assert!(payload.replace_initial_payload);
        assert_eq!(payload.passengers, &[("GGI", 4), ("SNIPE", 2), ("E1", 2)]);
        assert!(ext.payload_for("MTNK").is_none());
        assert_eq!(ext.airdrop_reinforcements.len(), 1);
        assert_eq!(ext.airdrop_reinforcements[0].base_interval_frames, 1800);
        assert_eq!(ext.building_periodic_spawns.len(), 2);
        assert!(ext.building_periodic_spawns[0].chrono_strike);
        assert_eq!(ext.building_periodic_spawns[1].ferry_transport_type, "SYN_FERRY_BOAT");
        assert!(ext.building_periodic_spawns[1].spawn_at_frontline_defense);
        assert!(ext.building_periodic_spawns[1].drop_pod_frontline);
        assert_eq!(ext.unmanned_hijack_events.len(), 1);
        assert_eq!(ext.unmanned_hijack_events[0].count, 1);
        assert_eq!(ext.multi_gunship_spawns.len(), 1);
        assert_eq!(ext.multi_gunship_spawns[0].min_sector_spacing_cells, 14);
        assert_eq!(ext.deploy_shield_hunters.len(), 1);
        assert_eq!(ext.deploy_shield_hunters[0].engage_range_leptons, 2176);
        assert_eq!(ext.deploy_shield_hunters[0].shield_hp_pct, 50);
    }

    #[test]
    fn multi_pack_merge_overrides_partial_sides_deterministically_while_preserving_other_sides() {
        let base_4side_toml = r#"
            profile_set = "four_side"
            require_all_types = ["GACNST", "NACNST", "YACNST", "SYN_CNST4"]
            side_names_zh = ["盟军", "苏军", "扩展三", "扩展四"]
            [tuning]
            tower_rush_turrets = ["BASE_TURR_0", "BASE_TURR_3"]
            side0_superweapons = ["LightningStormSpecial", "ChronoSphereSpecial"]
            side1_superweapons = ["NukeSpecial", "IronCurtainSpecial"]
            side2_superweapons = ["PsychicDominatorSpecial", "GeneticConverterSpecial"]
            side3_superweapons = ["SYN_SW_A", "SYN_SW_B"]

            [[presets]]
            id = "base_side0_old_a"
            name_zh = "旧版盟军A"
            side_index = 0
            country_hint = "CountryA"
            style = "InfantryArmorCombined"
            tempo = "T2Mid"
            [[presets]]
            id = "base_side0_old_b"
            name_zh = "旧版盟军B"
            side_index = 0
            country_hint = "CountryA"
            style = "MassAirAndFlyingArmor"
            tempo = "T3HighTech"
            [[presets]]
            id = "base_side1_old_a"
            name_zh = "旧版苏军A"
            side_index = 1
            country_hint = "Russians"
            style = "InfantryArmorCombined"
            tempo = "T2Mid"
            [[presets]]
            id = "base_side2_keep"
            name_zh = "保留三阵营"
            side_index = 2
            country_hint = "YuriCountry"
            style = "BunkerCrawlArmorPush"
            tempo = "T3HighTech"
            [[presets]]
            id = "base_side3_keep"
            name_zh = "保留四阵营"
            side_index = 3
            country_hint = "CountryD"
            style = "ArmorPlusFlyingInfantry"
            tempo = "T3HighTech"
        "#;

        let generals_2side_toml = r#"
            profile_set = "four_side"
            require_all_types = ["GACNST", "NACNST", "YACNST", "SYN_CNST4"]
            [tuning]
            tower_rush_turrets = ["GEN_TURR_0"]

            [[presets]]
            id = "gen_allied_1"
            name_zh = "盟军专精一"
            side_index = 0
            country_hint = "CountryA"
            style = "InfantryArmorCombined"
            tempo = "T3HighTech"
            strict_queues = true
            [[presets]]
            id = "gen_allied_2"
            name_zh = "盟军专精二"
            side_index = 0
            country_hint = "CountryA"
            style = "MassAirAndFlyingArmor"
            tempo = "T3HighTech"
            strict_queues = true
            [[presets]]
            id = "gen_soviet_1"
            name_zh = "苏军专精一"
            side_index = 1
            country_hint = "Russians"
            style = "BunkerCrawlArmorPush"
            tempo = "T3HighTech"
            strict_queues = true
        "#;

        let unrelated_mod_toml = r#"
            profile_set = "four_side"
            require_all_types = ["OTHER_MOD_CY"]
            [[presets]]
            id = "other_mod_preset"
            name_zh = "异构模组战术"
            side_index = 0
            country_hint = ""
            style = "InfantryArmorCombined"
            tempo = "T2Mid"
        "#;

        let base_pack = parse_ai_profile_toml_pack(base_4side_toml).unwrap();
        let gen_pack = parse_ai_profile_toml_pack(generals_2side_toml).unwrap();
        let other_pack = parse_ai_profile_toml_pack(unrelated_mod_toml).unwrap();

        // Both `[gen_pack, base_pack]` (alphabetical `allied_*` before `four_side_*`) and
        // `[base_pack, gen_pack]` must produce the exact same merged pack!
        for merged_list in [
            merge_compatible_custom_packs(vec![
                gen_pack.clone(),
                base_pack.clone(),
                other_pack.clone(),
            ]),
            merge_compatible_custom_packs(vec![
                base_pack.clone(),
                gen_pack.clone(),
                other_pack.clone(),
            ]),
        ] {
            assert_eq!(merged_list.len(), 2, "unrelated mod pack must stay separate");
            let main = &merged_list[0];
            assert_eq!(
                main.require_all_types,
                vec!["GACNST", "NACNST", "YACNST", "SYN_CNST4"]
            );
            assert_eq!(
                main.side_names_zh.as_ref().unwrap(),
                &[
                    "盟军".to_string(),
                    "苏军".to_string(),
                    "扩展三".to_string(),
                    "扩展四".to_string()
                ]
            );
            let ids: Vec<&str> = main.presets.iter().map(|p| p.id.as_str()).collect();
            assert_eq!(
                ids,
                vec![
                    "gen_allied_1",
                    "gen_allied_2",
                    "gen_soviet_1",
                    "base_side2_keep",
                    "base_side3_keep",
                ]
            );
            assert_eq!(
                main.tuning.side_superweapons[3],
                vec!["SYN_SW_A", "SYN_SW_B"]
            );
            assert!(main.tuning.tower_rush_turrets.contains(&"GEN_TURR_0".to_string()));
            assert!(main.tuning.tower_rush_turrets.contains(&"BASE_TURR_3".to_string()));
        }

        // Strict subset/bridging signatures `[A]`, `[A, B]`, `[B]` must NEVER merge
        // or weaken stricter `require_all_types` constraints, regardless of input order!
        let pack_a = parse_ai_profile_toml_pack(
            "profile_set = \"four_side\"\nrequire_all_types = [\"TYPE_A\"]\n[[presets]]\nid = \"p_a\"\nname_zh = \"甲\"\nside_index = 0\nstyle = \"InfantryArmorCombined\"\ntempo = \"T2Mid\"\n",
        )
        .unwrap();
        let pack_ab = parse_ai_profile_toml_pack(
            "profile_set = \"four_side\"\nrequire_all_types = [\"TYPE_A\", \"TYPE_B\"]\n[[presets]]\nid = \"p_ab\"\nname_zh = \"甲乙\"\nside_index = 0\nstyle = \"InfantryArmorCombined\"\ntempo = \"T2Mid\"\n",
        )
        .unwrap();
        let pack_b = parse_ai_profile_toml_pack(
            "profile_set = \"four_side\"\nrequire_all_types = [\"TYPE_B\"]\n[[presets]]\nid = \"p_b\"\nname_zh = \"乙\"\nside_index = 0\nstyle = \"InfantryArmorCombined\"\ntempo = \"T2Mid\"\n",
        )
        .unwrap();
        for perm in [
            vec![pack_a.clone(), pack_ab.clone(), pack_b.clone()],
            vec![pack_a.clone(), pack_b.clone(), pack_ab.clone()],
            vec![pack_ab.clone(), pack_a.clone(), pack_b.clone()],
            vec![pack_ab.clone(), pack_b.clone(), pack_a.clone()],
            vec![pack_b.clone(), pack_a.clone(), pack_ab.clone()],
            vec![pack_b.clone(), pack_ab.clone(), pack_a.clone()],
        ] {
            let res = merge_compatible_custom_packs(perm);
            assert_eq!(
                res.len(),
                3,
                "bridging/superset signatures must stay distinct and never weaken require_all_types"
            );
            let mut pairs: Vec<(Vec<String>, Vec<String>)> = res
                .into_iter()
                .map(|p| {
                    (
                        p.require_all_types,
                        p.presets.into_iter().map(|pr| pr.id).collect(),
                    )
                })
                .collect();
            pairs.sort();
            assert_eq!(
                pairs,
                vec![
                    (vec!["TYPE_A".to_string()], vec!["p_a".to_string()]),
                    (
                        vec!["TYPE_A".to_string(), "TYPE_B".to_string()],
                        vec!["p_ab".to_string()],
                    ),
                    (vec!["TYPE_B".to_string()], vec!["p_b".to_string()]),
                ]
            );
        }
    }

    #[test]
    fn optional_readonly_external_mod_and_tuning_pack_tech_chain_and_scoring() {
        let Ok(toml_path) = std::env::var("IRON_SANDBOX_READONLY_TUNING_TOML") else {
            return;
        };
        let tuning_path = std::path::Path::new(&toml_path);
        if !tuning_path.is_file() {
            return;
        }
        let content = std::fs::read_to_string(tuning_path).expect("read external tuning toml");
        let base_pack = parse_ai_profile_toml_pack(&content).expect("parse external tuning toml");
        let pack = if let Ok(override_toml) = std::env::var("IRON_SANDBOX_READONLY_OVERRIDE_TOML")
            && std::path::Path::new(&override_toml).is_file()
        {
            let ov_content =
                std::fs::read_to_string(&override_toml).expect("read external override toml");
            let ov_pack =
                parse_ai_profile_toml_pack(&ov_content).expect("parse external override toml");
            let mut merged = merge_compatible_custom_packs(vec![ov_pack, base_pack]);
            assert_eq!(merged.len(), 1, "override and base packs must merge into 1 family");
            merged.pop().unwrap()
        } else {
            base_pack
        };

        // External packs may define `1..=10` presets on each populated side (e.g. 4 Allied + 4 Soviet,
        // or 4 + 4 + 10 + 10 across 4 sides).
        assert!(!pack.presets.is_empty(), "external pack must define >= 1 preset");
        let mut side_counts = [0usize; 4];
        for p in &pack.presets {
            assert!((0..=3).contains(&p.side_index));
            assert!(!p.name_zh.is_empty() && p.name_zh.chars().count() <= 16);
            side_counts[p.side_index as usize] += 1;
        }
        for (side_idx, &cnt) in side_counts.iter().enumerate() {
            assert!(
                cnt <= 10,
                "side {side_idx} defined {cnt} presets (> 10 two-column UI slots)"
            );
        }

        let Ok(mod_dir) = std::env::var("IRON_SANDBOX_READONLY_MOD_DIR") else {
            return;
        };
        let mod_path = std::path::Path::new(&mod_dir);
        if !mod_path.is_dir() {
            return;
        }

        let folder = crate::util::mod_package::ModFolder::open(mod_path, None)
            .expect("open readonly mod folder");
        let definition = crate::assets::mod_definition::ModDefinition::read(&folder)
            .expect("read mod definition");
        let base_ini_cfg = crate::util::ini_roots::IniRootConfig::default();
        let resources =
            crate::assets::asset_manager::mod_resources(&folder, &definition, &base_ini_cfg)
                .expect("resolve mod resources");
        let ares = resources
            .effective_ares(crate::util::ares_launch::AresSetting::Auto)
            .expect("effective ares setting");
        let assets = crate::assets::asset_manager::AssetManager::with_mod_and_ares(
            mod_path,
            Some(&folder),
            crate::assets::asset_manager::MediaArchiveMode::STOCK_DIGITAL,
            ares,
            &resources.archives,
        )
        .and_then(|a| a.with_resource_config(&resources))
        .expect("mount readonly mod archives");
        let startup = crate::rules::retail_sources::RetailRulesSources::select(&assets)
            .expect("select mod rules sources")
            .into_startup(Default::default(), Default::default())
            .expect("load mod startup rules");
        let (Some(rules), _, _) = startup.into_parts() else {
            panic!("expected compatibility rules projection");
        };

        assert!(
            pack.matches_rules(&rules),
            "external tuning pack require_all_types must match target ruleset"
        );

        // Verify all [tuning] super-unit, superweapon, quick-tech, and hero IDs resolve in rules!
        for (side_idx, su_list) in pack.tuning.side_super_units.iter().enumerate() {
            assert!(
                !su_list.is_empty(),
                "side{side_idx}_super_units should not be empty"
            );
            for uid in su_list {
                assert!(
                    rules.object(uid).is_some(),
                    "side{side_idx}_super_units entry '{uid}' missing in ruleset"
                );
            }
        }
        for (side_idx, sw_list) in pack.tuning.side_superweapons.iter().enumerate() {
            assert_eq!(
                sw_list.len(),
                2,
                "side{side_idx}_superweapons expected 2 entries"
            );
            for sw_id in sw_list {
                assert!(
                    rules.super_weapon(sw_id).is_some(),
                    "side{side_idx}_superweapons entry '{sw_id}' missing in ruleset"
                );
            }
        }
        assert_eq!(pack.tuning.quick_tech_units.len(), 12);
        for uid in &pack.tuning.quick_tech_units {
            assert!(
                rules.object(uid).is_some(),
                "quick_tech_units entry '{uid}' missing in ruleset"
            );
        }
        assert!(!pack.tuning.campaign_heroes.is_empty());
        for uid in &pack.tuning.campaign_heroes {
            assert!(
                rules.object(uid).is_some(),
                "campaign_heroes entry '{uid}' missing in ruleset"
            );
        }
        for ovr in &pack.tuning.warhead_emp_overrides {
            assert!(
                rules.warhead(&ovr.warhead).is_some(),
                "warhead_emp_overrides warhead '{}' missing in ruleset",
                ovr.warhead
            );
            assert!(ovr.duration > 0);
        }
        for (side_idx, plane_id) in pack.tuning.side_paradrop_planes.iter().enumerate() {
            if !plane_id.is_empty() {
                assert!(
                    rules.object(plane_id).is_some(),
                    "side_paradrop_planes[{side_idx}] '{plane_id}' missing in ruleset"
                );
            }
        }
        for (side_idx, inf_list) in pack.tuning.side_light_airdrop_infantry.iter().enumerate() {
            for uid in inf_list {
                assert!(
                    rules.object(uid).is_some(),
                    "side{side_idx}_light_airdrop_infantry '{uid}' missing in ruleset"
                );
            }
        }
        for (side_idx, veh_list) in pack.tuning.side_light_airdrop_vehicles.iter().enumerate() {
            for uid in veh_list {
                assert!(
                    rules.object(uid).is_some(),
                    "side{side_idx}_light_airdrop_vehicles '{uid}' missing in ruleset"
                );
            }
        }

        let assert_obj = |preset_id: &str, field: &str, sym: &str| {
            assert!(
                rules.object(sym).is_some(),
                "preset '{preset_id}' {field} symbol '{sym}' missing in ruleset"
            );
        };

        // Verify every referenced subfaction climbs a valid tech + plug chain & ranks superweapons,
        // and every unit/building ID across `preferred_units` + `AiPresetExt` resolves in `rules`!
        let mut checked_countries = std::collections::BTreeSet::new();
        for p in &pack.presets {
            if !p.country_hint.is_empty() && checked_countries.insert(p.country_hint.clone()) {
                assert!(
                    rules.country_index(&p.country_hint).is_some(),
                    "preset '{}' country_hint '{}' missing in ruleset",
                    p.id,
                    p.country_hint
                );
                let masks = crate::sim::ai_buildable::CountryBuildMasks::for_country(
                    &rules,
                    &p.country_hint,
                );
                let chain = crate::sim::ai_buildable::infer_reverse_prerequisite_tech_chain(
                    &rules,
                    |ty| ty.tech_level,
                    10,
                    masks,
                    p.side_index,
                    false,
                    true,
                );
                let chain_ids: Vec<&str> = chain
                    .iter()
                    .filter_map(|&idx| rules.building_type_at(idx).map(|t| t.id.as_str()))
                    .collect();
                assert!(
                    chain_ids.len() >= 5,
                    "country {} (side {}) tech chain too short: {:?}",
                    p.country_hint,
                    p.side_index,
                    chain_ids
                );
                for (pos, &b_idx) in chain.iter().enumerate() {
                    let b = rules.building_type_at(b_idx).unwrap();
                    if let Some(host_id) = b.building_upgrade().host() {
                        let host_pos = chain_ids
                            .iter()
                            .position(|&cid| cid.eq_ignore_ascii_case(host_id))
                            .unwrap_or_else(|| {
                                panic!(
                                    "country {} plug {} missing host {} in {:?}",
                                    p.country_hint, b.id, host_id, chain_ids
                                )
                            });
                        assert!(
                            host_pos < pos,
                            "country {} host {} must precede plug {} in {:?}",
                            p.country_hint,
                            host_id,
                            b.id,
                            chain_ids
                        );
                    }
                }
                let sws = crate::sim::ai_buildable::rank_faction_superweapon_buildings(
                    &rules,
                    |ty| ty.tech_level,
                    10,
                    masks,
                    p.side_index,
                    true,
                );
                assert_eq!(
                    sws.len(),
                    2,
                    "country {} (side {}) expected 2 terminal superweapons, got {:?}",
                    p.country_hint,
                    p.side_index,
                    sws.iter()
                        .filter_map(|&i| rules.building_type_at(i).map(|t| &t.id))
                        .collect::<Vec<_>>()
                );
            }

            let leaked = leak_owned_preset(p.clone());
            for uid in &p.preferred_units {
                let obj = rules
                    .object(uid)
                    .unwrap_or_else(|| panic!("preset {} missing unit {}", p.id, uid));
                assert!(
                    !obj.spawned
                        && !obj.missile_spawn
                        && obj.build_limit != 0
                        && obj.selectable
                        && !rules
                            .base_tech_manifest()
                            .get(&obj.id)
                            .is_some_and(|e| e.has_ai_lock),
                    "preset {} preferred unit {} is non-selectable/spawned/AILOCK!",
                    p.id,
                    uid
                );
                let sc = score_unit_for_doctrine(
                    &leaked,
                    AiScriptProfile::AutonomousTactical,
                    obj,
                    &rules,
                );
                let min_expected = if is_auxiliary_support_vehicle(obj, &rules) {
                    50
                } else {
                    90
                };
                assert!(
                    sc >= min_expected,
                    "preset {} unit {} scored too low: {sc} (< {min_expected})",
                    p.id,
                    uid
                );
            }

            let ext = &p.ext;
            for r in &ext.factory_caps.runway_types {
                assert_obj(&p.id, "runway_types", r);
            }
            for item in ext
                .infantry_queue
                .iter()
                .chain(&ext.vehicle_queue)
                .chain(&ext.aircraft_queue)
                .chain(&ext.naval_queue)
                .chain(&ext.defense_queue)
            {
                assert!(item.weight >= 1);
                assert_obj(&p.id, "queue", &item.type_id);
                assert!(leaked.ext.is_whitelisted_type(&item.type_id));
            }
            for cap in &ext.unit_caps {
                assert_obj(&p.id, "unit_caps", &cap.type_id);
            }
            for sc in &ext.scaled_unit_caps {
                assert_obj(&p.id, "scaled_unit_caps", &sc.type_id);
                assert!(leaked.ext.bypasses_build_limit(&sc.type_id));
            }
            for sym in ext
                .bypass_build_limit_types
                .iter()
                .chain(&ext.forbidden_buildings)
                .chain(&ext.pre_t3_only_units)
                .chain(&ext.seizer_hit_and_run_units)
                .chain(&ext.abductor_auto_release_units)
                .chain(&ext.high_threat_only_units)
                .chain(&ext.building_hunter_units)
                .chain(&ext.decapitation_units)
                .chain(&ext.kamikaze_rush_units)
                .chain(&ext.frontline_defense_anchor_types)
            {
                assert_obj(&p.id, "ext_list", sym);
            }
            for gl in &ext.gunner_loadouts {
                assert_obj(&p.id, "gunner_loadouts.unit_type", &gl.unit_type);
                let obj = rules.object(&gl.unit_type).unwrap();
                for &slot in &gl.weapon_slots {
                    assert!(
                        (slot as usize) < obj.weapon_list.len()
                            && obj.weapon_list[slot as usize].is_some(),
                        "preset '{}' gunner_loadouts '{}' weapon slot {} out of bounds or empty",
                        p.id,
                        gl.unit_type,
                        slot
                    );
                }
            }
            for tp in &ext.transport_payloads {
                assert_obj(&p.id, "transport_payloads.transport_type", &tp.transport_type);
                for (pid, cnt) in &tp.passengers {
                    assert!(*cnt >= 1);
                    assert_obj(&p.id, "transport_payloads.passengers", pid);
                }
            }
            for ad in &ext.airdrop_reinforcements {
                assert_obj(&p.id, "airdrop_reinforcements.transport_type", &ad.transport_type);
                for (pid, cnt) in &ad.passengers {
                    assert!(*cnt >= 1);
                    assert_obj(&p.id, "airdrop_reinforcements.passengers", pid);
                }
                for anc in &ad.anchor_buildings {
                    assert_obj(&p.id, "airdrop_reinforcements.anchor_buildings", anc);
                }
            }
            for ps in &ext.building_periodic_spawns {
                for anc in &ps.anchor_buildings {
                    assert_obj(&p.id, "building_periodic_spawns.anchor_buildings", anc);
                }
                if !ps.ferry_transport_type.is_empty() {
                    assert_obj(
                        &p.id,
                        "building_periodic_spawns.ferry_transport_type",
                        &ps.ferry_transport_type,
                    );
                }
                for (cid, cnt) in &ps.composition {
                    assert!(*cnt >= 1);
                    assert_obj(&p.id, "building_periodic_spawns.composition", cid);
                }
            }
            for uh in &ext.unmanned_hijack_events {
                for anc in &uh.anchor_buildings {
                    assert_obj(&p.id, "unmanned_hijack_events.anchor_buildings", anc);
                }
                assert_obj(&p.id, "unmanned_hijack_events.hijacker_type", &uh.hijacker_type);
                for cv in &uh.candidate_vehicles {
                    assert_obj(&p.id, "unmanned_hijack_events.candidate_vehicles", cv);
                }
            }
            for mg in &ext.multi_gunship_spawns {
                for anc in &mg.anchor_buildings {
                    assert_obj(&p.id, "multi_gunship_spawns.anchor_buildings", anc);
                }
                assert_obj(&p.id, "multi_gunship_spawns.gunship_type", &mg.gunship_type);
            }
            if let Some(sa) = &ext.strategic_airdrop {
                for ev in &sa.extra_vehicles {
                    assert_obj(&p.id, "strategic_airdrop.extra_vehicles", ev);
                }
            }
            for sh in &ext.deploy_shield_hunters {
                assert_obj(&p.id, "deploy_shield_hunters.attack_type", &sh.attack_type);
                assert_obj(&p.id, "deploy_shield_hunters.shield_type", &sh.shield_type);
            }
        }
        assert!(!checked_countries.is_empty());
    }

    #[path = "../../ai_doctrine_extra_tests.rs"]
    mod extra_tests;
}
