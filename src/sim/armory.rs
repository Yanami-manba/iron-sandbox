// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Offline Campaign Entertainment Tech Loadout, Commander Armory
//! (Achievements, Research Points, 2-choose-1 Faction Tech Branches, Unit Perks),
//! and Enemy AI Mutation / Building-Production Mutation (Summon Portals) state.
//!
//! Persisted cleanly to `commander_armory.json` next to the executable so player
//! loadouts, achievements, and selected tech branches carry seamlessly across
//! 4-side Ares-compatible campaigns and skirmishes without editing any `.map` file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::rules::object_type::{ObjectCategory, ObjectType};
use crate::rules::prerequisite::Prerequisite;
use crate::rules::ruleset::RuleSet;
use crate::sim::entity_store::EntityStore;
use crate::sim::house_state::HouseState;
use crate::sim::intern::StringInterner;

/// Maximum custom attached units in a player's personal tech loadout.
pub const MAX_CUSTOM_LOADOUT_UNITS: usize = 32;

/// Faction-scoped tech tree presets (avoids flooding the sidebar with 300+ off-faction units).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum TechPreset {
    /// Vanilla map/mod tech rules (no faction override).
    #[default]
    Vanilla = 0,
    /// Unlock all subfactions + faction super-units/heroes of the player's current side (normal tech tree!).
    CurrentSideFull = 1,
    /// Allied all subfactions + Allied heroes/super-units.
    AlliedFull = 2,
    /// Soviet all subfactions + Soviet heroes/super-units.
    SovietFull = 3,
    /// Third side full tech tree + side special units.
    ThirdSideFull = 4,
    /// Fourth side full tech tree + side special units.
    FourthSideFull = 5,
}

impl TechPreset {
    pub const ALL: [Self; 6] = [
        Self::Vanilla,
        Self::CurrentSideFull,
        Self::AlliedFull,
        Self::SovietFull,
        Self::ThirdSideFull,
        Self::FourthSideFull,
    ];

    pub const fn next(self) -> Self {
        match self {
            Self::Vanilla => Self::CurrentSideFull,
            Self::CurrentSideFull => Self::AlliedFull,
            Self::AlliedFull => Self::SovietFull,
            Self::SovietFull => Self::ThirdSideFull,
            Self::ThirdSideFull => Self::FourthSideFull,
            Self::FourthSideFull => Self::Vanilla,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Vanilla => "原版规则",
            Self::CurrentSideFull => "本阵营全子阵营+英雄",
            Self::AlliedFull => "盟军全科技+英雄",
            Self::SovietFull => "苏军全科技+英雄",
            Self::ThirdSideFull => "尤里全科技+英雄",
            Self::FourthSideFull => "第四阵营全科技+英雄",
        }
    }

    /// Resolve which side (`0..=3`) this preset unlocks, given the player's own side.
    pub const fn target_side(self, player_side: i32) -> Option<u8> {
        match self {
            Self::Vanilla => None,
            Self::CurrentSideFull => {
                if player_side >= 0 && player_side < 4 {
                    Some(player_side as u8)
                } else {
                    Some(0)
                }
            }
            Self::AlliedFull => Some(0),
            Self::SovietFull => Some(1),
            Self::ThirdSideFull => Some(2),
            Self::FourthSideFull => Some(3),
        }
    }
}

/// Player's tech loadout & campaign map-lock bypass settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TechLoadoutConfig {
    pub preset: TechPreset,
    /// Restore original base-rules TechLevel / BuildLimit / Owner when a `.map` locks tech.
    pub bypass_map_tech_lock: bool,
    /// Automatically grant the player's side superweapons once a T3 Tech Center/Lab is built,
    /// even if the campaign `.map` disabled or altered the superweapon buildings.
    pub bypass_map_sw_fallback: bool,
    /// Optional sandbox toggle: ignore building prerequisites for loadout/preset units.
    pub ignore_prerequisites: bool,
    /// Extra custom unit/building/hero IDs attached by the player (saved across campaigns).
    pub custom_units: Vec<String>,
}

impl Default for TechLoadoutConfig {
    fn default() -> Self {
        Self {
            preset: TechPreset::Vanilla,
            bypass_map_tech_lock: false,
            bypass_map_sw_fallback: false,
            ignore_prerequisites: false,
            custom_units: Vec::new(),
        }
    }
}

impl TechLoadoutConfig {
    pub fn is_any_override_active(&self) -> bool {
        self.preset != TechPreset::Vanilla
            || self.bypass_map_tech_lock
            || self.bypass_map_sw_fallback
            || !self.custom_units.is_empty()
    }

    pub fn has_custom_unit(&self, id: &str) -> bool {
        self.custom_units.iter().any(|u| u.eq_ignore_ascii_case(id))
    }

    /// Toggle a custom unit ID in/out of the personal loadout. Returns `true` if now added.
    pub fn toggle_custom_unit(&mut self, id: &str) -> bool {
        if let Some(pos) = self
            .custom_units
            .iter()
            .position(|u| u.eq_ignore_ascii_case(id))
        {
            self.custom_units.remove(pos);
            false
        } else {
            if self.custom_units.len() >= MAX_CUSTOM_LOADOUT_UNITS {
                self.custom_units.remove(0);
            }
            self.custom_units.push(id.to_ascii_uppercase());
            true
        }
    }
}

/// Lifetime player statistics tracked across offline campaigns and skirmishes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArmoryStats {
    pub total_kills: u64,
    pub total_vehicles_built: u64,
    pub total_infantry_built: u64,
    pub total_superweapons_fired: u64,
    pub t3_reached_matches: u64,
    pub hero_kills: u64,
    pub matches_won: u64,
    pub matches_won_no_godmode: u64,
}

/// Concrete Commander Armory milestones that earn Research Points (RP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmoryAchievement {
    FirstBlood100 = 0,
    Slayer500 = 1,
    TankFactory30 = 2,
    InfantryWave50 = 3,
    SuperweaponMaster3 = 4,
    TechCenterMaster = 5,
    HeroHunter = 6,
    FirstVictory = 7,
    FairCommander = 8,
    Warlord2000 = 9,
}

impl ArmoryAchievement {
    pub const ALL: [Self; 10] = [
        Self::FirstBlood100,
        Self::Slayer500,
        Self::TankFactory30,
        Self::InfantryWave50,
        Self::SuperweaponMaster3,
        Self::TechCenterMaster,
        Self::HeroHunter,
        Self::FirstVictory,
        Self::FairCommander,
        Self::Warlord2000,
    ];

    pub const fn bit(self) -> u32 {
        1_u32 << (self as u8)
    }

    pub const fn reward_rp(self) -> u32 {
        match self {
            Self::FirstBlood100 => 2,
            Self::Slayer500 => 3,
            Self::TankFactory30 => 2,
            Self::InfantryWave50 => 2,
            Self::SuperweaponMaster3 => 2,
            Self::TechCenterMaster => 2,
            Self::HeroHunter => 3,
            Self::FirstVictory => 3,
            Self::FairCommander => 4,
            Self::Warlord2000 => 5,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::FirstBlood100 => "百战老兵 (击毁100敌军)",
            Self::Slayer500 => "钢铁收割 (击毁500敌军)",
            Self::TankFactory30 => "装甲洪流 (生产30战车)",
            Self::InfantryWave50 => "人海战术 (训练50步兵)",
            Self::SuperweaponMaster3 => "天雷滚滚 (释放3次超武)",
            Self::TechCenterMaster => "高科先驱 (建成T3高科)",
            Self::HeroHunter => "屠神者 (击杀史诗/英雄)",
            Self::FirstVictory => "旗开得胜 (赢得1场对局)",
            Self::FairCommander => "硬核指挥 (无无敌获胜)",
            Self::Warlord2000 => "终极元帅 (击毁2000敌军)",
        }
    }

    pub const fn is_met(self, s: &ArmoryStats) -> bool {
        match self {
            Self::FirstBlood100 => s.total_kills >= 100,
            Self::Slayer500 => s.total_kills >= 500,
            Self::TankFactory30 => s.total_vehicles_built >= 30,
            Self::InfantryWave50 => s.total_infantry_built >= 50,
            Self::SuperweaponMaster3 => s.total_superweapons_fired >= 3,
            Self::TechCenterMaster => s.t3_reached_matches >= 1,
            Self::HeroHunter => s.hero_kills >= 1,
            Self::FirstVictory => s.matches_won >= 1,
            Self::FairCommander => s.matches_won_no_godmode >= 1,
            Self::Warlord2000 => s.total_kills >= 2000,
        }
    }

    /// `(current, target)` progress values for UI progress bars.
    pub const fn progress(self, s: &ArmoryStats) -> (u64, u64) {
        match self {
            Self::FirstBlood100 => (s.total_kills, 100),
            Self::Slayer500 => (s.total_kills, 500),
            Self::TankFactory30 => (s.total_vehicles_built, 30),
            Self::InfantryWave50 => (s.total_infantry_built, 50),
            Self::SuperweaponMaster3 => (s.total_superweapons_fired, 3),
            Self::TechCenterMaster => (s.t3_reached_matches, 1),
            Self::HeroHunter => (s.hero_kills, 1),
            Self::FirstVictory => (s.matches_won, 1),
            Self::FairCommander => (s.matches_won_no_godmode, 1),
            Self::Warlord2000 => (s.total_kills, 2000),
        }
    }
}

/// Concrete Commander Armory unit slot categories in Armory 2.0 (6 slots per faction).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ArmoryUnitSlot {
    Infantry = 0,
    MainBattle = 1,
    SpecOps = 2,
    Artillery = 3,
    AirForce = 4,
    EpicUnit = 5,
}

impl ArmoryUnitSlot {
    pub const ALL: [Self; 6] = [
        Self::Infantry,
        Self::MainBattle,
        Self::SpecOps,
        Self::Artillery,
        Self::AirForce,
        Self::EpicUnit,
    ];

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Infantry => "步兵",
            Self::MainBattle => "主战",
            Self::SpecOps => "特种突击",
            Self::Artillery => "远程火炮",
            Self::AirForce => "空军",
            Self::EpicUnit => "史诗巨兽",
        }
    }
}

/// 12 Classic 4-Faction Refit Blueprints (zero extra assets, works on stock 4-side Ares rules).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ClassicRefitKind {
    /// Allied Cryo Refit: slow + stack to 3s deep freeze + vulnerable (+30% dmg taken).
    AlliedCryoRefit = 0,
    /// Allied Optical Laser Refit: stacking armor shred up to +48% damage taken.
    AlliedOpticalLaserRefit = 1,
    /// Allied Refractive Armor Refit: -25% damage taken + slow shield/HP regen.
    AlliedRefractiveArmorRefit = 2,
    /// Soviet Nuclear Weapons Refit: nuclear splash + residual radiation.
    SovietNuclearWeaponsRefit = 3,
    /// Soviet Built-in Iron Curtain Refit: vehicles <45% HP auto-trigger 6s real Iron Curtain.
    SovietBuiltinIronRefit = 4,
    /// Soviet Tesla EMP Refit: arc bounce + 1.5s brief EMP stun.
    SovietTeslaEmpRefit = 5,
    /// Side 3 Magnetic Slow Refit: hit slows 40% + -30% ROF.
    Side3SlowBeamRefit = 6,
    /// Side 3 Bio-Execute & Contagion Refit: <20% HP execute + killed enemies spawn genetic cloud / Brutes.
    Side3BioContagionRefit = 7,
    /// Side 3 Psionic Energy Beam Refit: 2.5-cell psionic energy splash.
    Side3EnergySplashRefit = 8,
    /// Side 4 Full Anti-Mind Control: immune to mind control & confusion + backlash damage/stun to caster.
    FourthSideFullAntiMindRefit = 9,
    /// Side 4 EMP Pulse Refit: 2s real EMP stun on hit.
    Side4EmpPulseRefit = 10,
    /// Side 4 Heavy Defense & Plasma Refit: 2.5-cell plasma splash, repairable heavy defenses, zero blind spot.
    Side4HeavyDefenseRefit = 11,
}

/// Selectable Armory 2.0 blueprint effect (pure stock-compatible Classic Refit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmoryBlueprintKind {
    ClassicRefit(ClassicRefitKind),
}

/// Static definition of one selectable blueprint inside an Armory 2.0 Unit Slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArmoryBlueprintDef {
    pub id: &'static str,
    pub name_zh: &'static str,
    pub summary_zh: &'static str,
    pub kind: ArmoryBlueprintKind,
    pub rp_cost: u32,
}

/// Static definition of one Faction Unit Slot (6 slots per faction × 4 factions = 24 slots).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArmorySlotDef {
    pub key: &'static str,
    pub side: u8,
    pub slot: ArmoryUnitSlot,
    pub required_tier: u8,
    /// Stock 4-side Ares unit ID(s) replaced 1-to-1 when a blueprint is selected in this slot.
    pub base_unit_ids: &'static [&'static str],
    pub blueprints: &'static [ArmoryBlueprintDef],
}

/// All 24 Armory 2.0 slots provide pure zero-asset `ClassicRefit` stat/effect chips that work across
/// stock Yuri's Revenge and any 3/4-faction Ares/Phobos-compliant ruleset.
pub const ARMORY_SLOTS: &[ArmorySlotDef] = &[
    // --- Allied (side 0) ---
    ArmorySlotDef {
        key: "allied_infantry",
        side: 0,
        slot: ArmoryUnitSlot::Infantry,
        required_tier: 1,
        base_unit_ids: &["E1", "GGI", "CLEG"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_allied_cryo",
            name_zh: "深寒冷冻改装",
            summary_zh: "攻击减速叠层3秒深冻+易伤",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::AlliedCryoRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "allied_mbt",
        side: 0,
        slot: ArmoryUnitSlot::MainBattle,
        required_tier: 2,
        base_unit_ids: &["MTNK", "MGTK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_allied_laser",
            name_zh: "聚焦光学激光改装",
            summary_zh: "叠层破甲最高+48%承伤",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::AlliedOpticalLaserRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "allied_specops",
        side: 0,
        slot: ArmoryUnitSlot::SpecOps,
        required_tier: 2,
        base_unit_ids: &["FV", "SREF"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_allied_refractive",
            name_zh: "复合折射装甲改装",
            summary_zh: "-25%承伤+护盾缓回",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::AlliedRefractiveArmorRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "allied_artillery",
        side: 0,
        slot: ArmoryUnitSlot::Artillery,
        required_tier: 3,
        base_unit_ids: &["SREF", "TNKD"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_allied_artillery_laser",
            name_zh: "远程棱镜聚焦校准",
            summary_zh: "火炮命中叠层破甲+48%承伤",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::AlliedOpticalLaserRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "allied_air",
        side: 0,
        slot: ArmoryUnitSlot::AirForce,
        required_tier: 2,
        base_unit_ids: &["ORCA", "BEAG", "SHAD"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_allied_air_cryo",
            name_zh: "航空低温制导改装",
            summary_zh: "空袭命中附带冷冻减速与易伤",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::AlliedCryoRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "allied_epic",
        side: 0,
        slot: ArmoryUnitSlot::EpicUnit,
        required_tier: 3,
        base_unit_ids: &["BFRT", "MGTK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_allied_epic_armor",
            name_zh: "重装要塞折射护盾",
            summary_zh: "重型旗舰享受-25%承伤与战地自愈",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::AlliedRefractiveArmorRefit),
            rp_cost: 2,
        }],
    },
    // --- Soviet (side 1) ---
    ArmorySlotDef {
        key: "soviet_infantry",
        side: 1,
        slot: ArmoryUnitSlot::Infantry,
        required_tier: 1,
        base_unit_ids: &["E2", "FLAKT", "DESO", "SHK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_soviet_inf_tesla",
            name_zh: "高压磁暴线圈配装",
            summary_zh: "磁暴/主力步兵附带电弧与短暂EMP",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::SovietTeslaEmpRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "soviet_mbt",
        side: 1,
        slot: ArmoryUnitSlot::MainBattle,
        required_tier: 2,
        base_unit_ids: &["HTNK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_soviet_iron",
            name_zh: "内置铁幕保护变体",
            summary_zh: "载具血量<45%自动触发6秒真铁幕",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::SovietBuiltinIronRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "soviet_specops",
        side: 1,
        slot: ArmoryUnitSlot::SpecOps,
        required_tier: 2,
        base_unit_ids: &["TTNK", "HTK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_soviet_tesla_emp",
            name_zh: "磁能EMP变体",
            summary_zh: "电弧弹射+1.5秒短暂EMP瘫痪",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::SovietTeslaEmpRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "soviet_artillery",
        side: 1,
        slot: ArmoryUnitSlot::Artillery,
        required_tier: 3,
        base_unit_ids: &["V3"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_soviet_artillery_nuke",
            name_zh: "战术贫铀核子装药",
            summary_zh: "远程重炮附带核子溅射与残余辐射",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::SovietNuclearWeaponsRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "soviet_air",
        side: 1,
        slot: ArmoryUnitSlot::AirForce,
        required_tier: 3,
        base_unit_ids: &["ZEP", "SCHP"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_soviet_nuclear",
            name_zh: "武器核子化变体",
            summary_zh: "战机/空军附带核爆溅射与辐射",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::SovietNuclearWeaponsRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "soviet_epic",
        side: 1,
        slot: ArmoryUnitSlot::EpicUnit,
        required_tier: 3,
        base_unit_ids: &["APOC"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_soviet_epic_iron",
            name_zh: "天启应急铁幕核心",
            summary_zh: "重装决战装甲低血量自动触发6秒铁幕",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::SovietBuiltinIronRefit),
            rp_cost: 2,
        }],
    },
    // --- Side 2 (3rd Faction) ---
    ArmorySlotDef {
        key: "side3_infantry",
        side: 2,
        slot: ArmoryUnitSlot::Infantry,
        required_tier: 1,
        base_unit_ids: &["INIT", "BRUTE", "VIRUS"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side3_genetic",
            name_zh: "基因传染改装",
            summary_zh: "<20%斩杀并爆发基因云转狂兽人",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side3BioContagionRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side3_mbt",
        side: 2,
        slot: ArmoryUnitSlot::MainBattle,
        required_tier: 2,
        base_unit_ids: &["LTNK", "YTNK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side3_magnetron",
            name_zh: "磁控减速改装",
            summary_zh: "命中减速40%并降目标30%射速",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side3SlowBeamRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side3_specops",
        side: 2,
        slot: ArmoryUnitSlot::SpecOps,
        required_tier: 3,
        base_unit_ids: &["YURI", "MIND"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side3_psibeam",
            name_zh: "高能束穿透改装",
            summary_zh: "2.5格范围心灵能束穿透溅射",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side3EnergySplashRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side3_artillery",
        side: 2,
        slot: ArmoryUnitSlot::Artillery,
        required_tier: 3,
        base_unit_ids: &["TELE", "CAOS"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side3_artillery_slow",
            name_zh: "引力阻尼磁控场",
            summary_zh: "远程磁电命中减速40%并压制射速",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side3SlowBeamRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side3_air",
        side: 2,
        slot: ArmoryUnitSlot::AirForce,
        required_tier: 3,
        base_unit_ids: &["DISK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side3_air_psibeam",
            name_zh: "悬浮碟聚能束折射",
            summary_zh: "空中光束附带2.5格高能溅射",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side3EnergySplashRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side3_epic",
        side: 2,
        slot: ArmoryUnitSlot::EpicUnit,
        required_tier: 3,
        base_unit_ids: &["MIND", "DISK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side3_epic_bio",
            name_zh: "精神支配基因共振",
            summary_zh: "重装主力附加<20%生命斩杀与突变",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side3BioContagionRefit),
            rp_cost: 2,
        }],
    },
    // --- Side 4 (4th Faction) ---
    ArmorySlotDef {
        key: "side4_infantry",
        side: 3,
        slot: ArmoryUnitSlot::Infantry,
        required_tier: 1,
        base_unit_ids: &["E1", "E2"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side4_antimind",
            name_zh: "全军免疫心控改装",
            summary_zh: "免疫心控混乱并反噬施法者",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::FourthSideFullAntiMindRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side4_mbt",
        side: 3,
        slot: ArmoryUnitSlot::MainBattle,
        required_tier: 2,
        base_unit_ids: &["MTNK", "HTNK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side4_emp_stinger",
            name_zh: "EMP脉冲瘫痪改装",
            summary_zh: "命中附带2秒真实EMP瘫痪",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side4EmpPulseRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side4_specops",
        side: 3,
        slot: ArmoryUnitSlot::SpecOps,
        required_tier: 3,
        base_unit_ids: &["FV", "HTK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side4_ion_cutter",
            name_zh: "离子切割武器改装",
            summary_zh: "2.5格切割溅射+重防可修无盲区",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side4HeavyDefenseRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side4_artillery",
        side: 3,
        slot: ArmoryUnitSlot::Artillery,
        required_tier: 3,
        base_unit_ids: &["HTNK", "V3"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side4_artillery_emp",
            name_zh: "超导电磁脉冲弹头",
            summary_zh: "重炮命中附带2秒真实EMP瘫痪",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side4EmpPulseRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side4_air",
        side: 3,
        slot: ArmoryUnitSlot::AirForce,
        required_tier: 3,
        base_unit_ids: &["ORCA", "SCHP"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side4_air_plasma",
            name_zh: "旋翼等离子切割阵列",
            summary_zh: "空军攻击附带2.5格等离子溅射",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::Side4HeavyDefenseRefit),
            rp_cost: 2,
        }],
    },
    ArmorySlotDef {
        key: "side4_epic",
        side: 3,
        slot: ArmoryUnitSlot::EpicUnit,
        required_tier: 3,
        base_unit_ids: &["APOC", "MGTK"],
        blueprints: &[ArmoryBlueprintDef {
            id: "refit_side4_epic_antimind",
            name_zh: "纳米神经反制护盾",
            summary_zh: "史诗旗舰免疫心控混乱并反噬控制源",
            kind: ArmoryBlueprintKind::ClassicRefit(ClassicRefitKind::FourthSideFullAntiMindRefit),
            rp_cost: 2,
        }],
    },
];

pub fn armory_slot_by_key(key: &str) -> Option<&'static ArmorySlotDef> {
    ARMORY_SLOTS.iter().find(|s| s.key == key)
}

pub fn armory_slots_for_side(side: u8) -> impl Iterator<Item = &'static ArmorySlotDef> {
    ARMORY_SLOTS.iter().filter(move |s| s.side == side)
}

pub fn armory_blueprint_by_id(id: &str) -> Option<(&'static ArmorySlotDef, &'static ArmoryBlueprintDef)> {
    for slot in ARMORY_SLOTS {
        for bp in slot.blueprints {
            if bp.id.eq_ignore_ascii_case(id) {
                return Some((slot, bp));
            }
        }
    }
    None
}

/// Return available Classic Refit blueprints for `slot_key`.
pub fn available_blueprints_for_slot(
    slot_key: &str,
    _rules: &RuleSet,
) -> Vec<&'static ArmoryBlueprintDef> {
    let Some(slot) = armory_slot_by_key(slot_key) else {
        return Vec::new();
    };
    slot.blueprints.iter().collect()
}

/// RP multiplier earned from active Enemy AI Mutations (`0 => 1.0x, 1..=2 => 1.5x, 3..=5 => 2.0x, 6+ => 3.0x`).
pub const fn mutation_rp_multiplier_tenths(active_mutators: usize) -> u32 {
    match active_mutators {
        0 => 10,
        1..=2 => 15,
        3..=5 => 20,
        _ => 30,
    }
}

/// Commander Armory state (persisted alongside tech loadout).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommanderArmory {
    pub stats: ArmoryStats,
    /// Bitmask of unlocked [`ArmoryAchievement`] items.
    pub unlocked_achievements: u32,
    /// Starting free RP so new players can immediately pick 1 branch or perk to taste the system.
    pub bonus_rp: u32,
    /// Sandbox direct-access switch: ignore RP cost and allow picking any branch/perk freely.
    pub sandbox_unlock_all: bool,
    /// Faction 2-choose-1 tech branches (`0`=None, `1`=Branch A, `2`=Branch B).
    pub allied_branch: u8,
    pub soviet_branch: u8,
    pub side3_branch: u8,
    pub side4_branch: u8,
    /// Universal commander unit upgrade perks (2 RP each).
    pub perk_composite_armor: bool,
    pub perk_ap_shells: bool,
    pub perk_nano_repair: bool,
    pub perk_anti_mind: bool,
    /// Armory 2.0: Unit Slot Classic Refit Blueprint selection (`slot_key -> blueprint_id`).
    /// Absent key means `Default` (original stock unit). Persisted in `commander_armory.json`.
    pub slot_blueprints: BTreeMap<String, String>,
    /// Bonus RP earned via Enemy Mutation RP Multiplier (1.5x / 2x / 3x).
    pub mutation_bonus_rp: u32,
}

impl Default for CommanderArmory {
    fn default() -> Self {
        Self {
            stats: ArmoryStats::default(),
            unlocked_achievements: 0,
            bonus_rp: 4, // Give new commanders 4 starter RP so they can immediately try 2 upgrades/branches!
            sandbox_unlock_all: false,
            allied_branch: 0,
            soviet_branch: 0,
            side3_branch: 0,
            side4_branch: 0,
            perk_composite_armor: false,
            perk_ap_shells: false,
            perk_nano_repair: false,
            perk_anti_mind: false,
            slot_blueprints: BTreeMap::new(),
            mutation_bonus_rp: 0,
        }
    }
}

/// Legacy 2-choose-1 branch RP cost is zeroed so Armory 2.0 slots never lose RP to stale saves.
pub const ARMORY_BRANCH_COST_RP: u32 = 0;
pub const ARMORY_PERK_COST_RP: u32 = 2;

/// Convert a `TechLevel` (`1..=10`) to an Armory tier (`<=4`→1, `5..=7`→2, `>=8`→3).
pub const fn tech_level_to_tier(tech_level: i32) -> u8 {
    if tech_level <= 4 {
        1
    } else if tech_level <= 7 {
        2
    } else {
        3
    }
}

impl CommanderArmory {
    /// Clear legacy `*_branch` fields from stale `commander_armory.json` saves (refunding any RP).
    pub fn clear_legacy_branches(&mut self) {
        self.allied_branch = 0;
        self.soviet_branch = 0;
        self.side3_branch = 0;
        self.side4_branch = 0;
    }

    pub fn total_earned_rp(&self) -> u32 {
        let mut rp = self.bonus_rp.saturating_add(self.mutation_bonus_rp);
        for ach in ArmoryAchievement::ALL {
            if self.unlocked_achievements & ach.bit() != 0 {
                rp = rp.saturating_add(ach.reward_rp());
            }
        }
        rp
    }

    pub fn spent_rp(&self) -> u32 {
        let branches = u32::from(self.allied_branch > 0)
            + u32::from(self.soviet_branch > 0)
            + u32::from(self.side3_branch > 0)
            + u32::from(self.side4_branch > 0);
        let perks = u32::from(self.perk_composite_armor)
            + u32::from(self.perk_ap_shells)
            + u32::from(self.perk_nano_repair)
            + u32::from(self.perk_anti_mind);
        let blueprints: u32 = self
            .slot_blueprints
            .values()
            .filter_map(|bp_id| armory_blueprint_by_id(bp_id).map(|(_, bp)| bp.rp_cost))
            .sum();
        branches * ARMORY_BRANCH_COST_RP + perks * ARMORY_PERK_COST_RP + blueprints
    }

    /// Evaluate achievements with optional Enemy Mutation RP Multiplier bonus.
    pub fn evaluate_achievements_with_mutations(&mut self, active_mutators: usize) -> Vec<&'static str> {
        let mut newly = Vec::new();
        let mult_tenths = mutation_rp_multiplier_tenths(active_mutators);
        for ach in ArmoryAchievement::ALL {
            if self.unlocked_achievements & ach.bit() == 0 && ach.is_met(&self.stats) {
                self.unlocked_achievements |= ach.bit();
                if mult_tenths > 10 {
                    let base = ach.reward_rp();
                    let scaled = (base * mult_tenths + 5) / 10;
                    self.mutation_bonus_rp = self
                        .mutation_bonus_rp
                        .saturating_add(scaled.saturating_sub(base));
                }
                newly.push(ach.title());
            }
        }
        newly
    }

    /// Currently selected blueprint for `slot_key`, if any (None = original default).
    pub fn selected_blueprint(&self, slot_key: &str) -> Option<&'static ArmoryBlueprintDef> {
        let bp_id = self.slot_blueprints.get(slot_key)?;
        let (slot, bp) = armory_blueprint_by_id(bp_id)?;
        (slot.key == slot_key).then_some(bp)
    }

    /// Select or clear (`None`) the blueprint for `slot_key`, enforcing RP cost unless `sandbox_unlock_all`.
    pub fn select_blueprint(
        &mut self,
        slot_key: &str,
        blueprint_id: Option<&str>,
    ) -> Result<Option<&'static ArmoryBlueprintDef>, &'static str> {
        let Some(slot) = armory_slot_by_key(slot_key) else {
            return Err("未知军械库槽位");
        };
        let Some(bp_id) = blueprint_id else {
            self.slot_blueprints.remove(slot_key);
            return Ok(None);
        };
        let Some(bp) = slot
            .blueprints
            .iter()
            .find(|b| b.id.eq_ignore_ascii_case(bp_id))
        else {
            return Err("该槽位无此蓝图");
        };
        let prev_cost = self
            .selected_blueprint(slot_key)
            .map_or(0, |old| old.rp_cost);
        let needed = bp.rp_cost.saturating_sub(prev_cost);
        if needed > 0 && !self.sandbox_unlock_all && self.available_rp() < needed {
            return Err("研发点不足 (需 2 RP，可打成就赚取或开启沙盒直通)");
        }
        self.slot_blueprints
            .insert(slot_key.to_string(), bp.id.to_string());
        Ok(Some(bp))
    }

    /// Cycle a Unit Slot through `[Default, available blueprints in rules...]`.
    pub fn cycle_slot_blueprint(
        &mut self,
        slot_key: &str,
        rules: &RuleSet,
    ) -> Result<Option<&'static ArmoryBlueprintDef>, &'static str> {
        let avail = available_blueprints_for_slot(slot_key, rules);
        if avail.is_empty() {
            self.slot_blueprints.remove(slot_key);
            return Ok(None);
        }
        let cur_idx = self
            .selected_blueprint(slot_key)
            .and_then(|cur| avail.iter().position(|b| b.id == cur.id));
        let next_id = match cur_idx {
            None => Some(avail[0].id),
            Some(i) if i + 1 < avail.len() => Some(avail[i + 1].id),
            Some(_) => None,
        };
        self.select_blueprint(slot_key, next_id)
    }

    /// Whether a specific Classic Refit Blueprint is currently equipped in any slot.
    pub fn has_refit(&self, kind: ClassicRefitKind) -> bool {
        self.slot_blueprints.values().any(|bp_id| {
            armory_blueprint_by_id(bp_id)
                .is_some_and(|(_, bp)| bp.kind == ArmoryBlueprintKind::ClassicRefit(kind))
        })
    }

    pub fn available_rp(&self) -> u32 {
        self.total_earned_rp().saturating_sub(self.spent_rp())
    }

    pub fn unlocked_achievement_count(&self) -> usize {
        ArmoryAchievement::ALL
            .iter()
            .filter(|a| self.unlocked_achievements & a.bit() != 0)
            .count()
    }

    /// Evaluate all achievements against current stats; returns titles of newly unlocked ones.
    pub fn evaluate_achievements(&mut self) -> Vec<&'static str> {
        let mut newly = Vec::new();
        for ach in ArmoryAchievement::ALL {
            if self.unlocked_achievements & ach.bit() == 0 && ach.is_met(&self.stats) {
                self.unlocked_achievements |= ach.bit();
                newly.push(ach.title());
            }
        }
        newly
    }

    /// Cycle a faction branch (`0 -> 1 -> 2 -> 0`), enforcing RP when `sandbox_unlock_all` is false.
    pub fn cycle_branch(&mut self, side: u8) -> Result<u8, &'static str> {
        let cur = match side {
            0 => self.allied_branch,
            1 => self.soviet_branch,
            2 => self.side3_branch,
            _ => self.side4_branch,
        };
        let next = (cur % 3 + 1) % 3;
        if cur == 0 && next > 0 && !self.sandbox_unlock_all && self.available_rp() < ARMORY_BRANCH_COST_RP {
            return Err("研发点不足 (需 2 RP，可打成就赚取或开启沙盒直通)");
        }
        match side {
            0 => self.allied_branch = next,
            1 => self.soviet_branch = next,
            2 => self.side3_branch = next,
            _ => self.side4_branch = next,
        }
        Ok(next)
    }

    /// Toggle one of the 4 universal perks (`0..=3`), enforcing RP when `sandbox_unlock_all` is false.
    pub fn toggle_perk(&mut self, perk_idx: u8) -> Result<bool, &'static str> {
        let current = match perk_idx {
            0 => self.perk_composite_armor,
            1 => self.perk_ap_shells,
            2 => self.perk_nano_repair,
            _ => self.perk_anti_mind,
        };
        if !current && !self.sandbox_unlock_all && self.available_rp() < ARMORY_PERK_COST_RP {
            return Err("研发点不足 (需 2 RP，可打成就赚取或开启沙盒直通)");
        }
        let next = !current;
        match perk_idx {
            0 => self.perk_composite_armor = next,
            1 => self.perk_ap_shells = next,
            2 => self.perk_nano_repair = next,
            _ => self.perk_anti_mind = next,
        }
        Ok(next)
    }

    /// Return the 4-side Ares-compatible unit IDs unlocked by the currently selected armory branches.
    /// Excludes cameo-less internal units.
    pub fn branch_unlocked_unit_ids(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        match self.allied_branch {
            1 => out.extend_from_slice(&["BFRT", "TANY"]),
            2 => out.extend_from_slice(&["SREF", "MGTK"]),
            _ => {}
        }
        match self.soviet_branch {
            1 => out.extend_from_slice(&["APOC", "ZEP"]),
            2 => out.extend_from_slice(&["BORIS", "TTNK"]),
            _ => {}
        }
        match self.side3_branch {
            1 => out.extend_from_slice(&["MIND"]),
            2 => out.extend_from_slice(&["DISK", "TELE"]),
            _ => {}
        }
        match self.side4_branch {
            1 => out.extend_from_slice(&["SREF", "BFRT"]),
            2 => out.extend_from_slice(&["APOC", "ZEP"]),
            _ => {}
        }
        out
    }

    pub fn unlocks_unit(&self, id: &str) -> bool {
        self.branch_unlocked_unit_ids()
            .iter()
            .any(|u| u.eq_ignore_ascii_case(id))
    }

    pub const fn branch_label(side: u8, branch: u8) -> &'static str {
        match (side, branch) {
            (0, 1) => "盟军:重装突击分支",
            (0, 2) => "盟军:高能机动分支",
            (0, _) => "盟军分支: 未装备",
            (1, 1) => "苏军:重甲巨兽分支",
            (1, 2) => "苏军:铁幕突击分支",
            (1, _) => "苏军分支: 未装备",
            (2, 1) => "第三阵营:精神控制分支",
            (2, 2) => "第三阵营:高能浮空分支",
            (2, _) => "第三阵营分支: 未装备",
            (_, 1) => "第四阵营:机动先锋分支",
            (_, 2) => "第四阵营:重装攻坚分支",
            (_, _) => "第四阵营分支: 未装备",
        }
    }
}

/// Enemy AI Mutators & Building Production Mutations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnemyMutationFlags {
    /// Enemy units take 33% less damage (~+50% effective durability).
    pub enemy_armor_boost: bool,
    /// Enemy units deal +50% damage.
    pub enemy_damage_boost: bool,
    /// Enemy units and buildings slowly regenerate HP.
    pub enemy_regen: bool,
    /// Enemy units grant nearby enemy allies Iron Curtain on death.
    pub enemy_death_iron: bool,
    /// Deep building mutation: enemy AIs build physical Summon Portals (high-tier tech structures)
    /// that periodically warp in elite assault waves until the player destroys the portal!
    pub enemy_summon_portals: bool,
    /// Enemy AIs actively construct and fire superweapons even in campaign maps.
    pub enemy_sw_mutation: bool,
    /// Enemy factories periodically warp/deploy elite & cross-faction epic assault squads.
    pub enemy_epic_units: bool,
    /// Upgrade quiet campaign enemy AIs into dynamic hyper-expanding bosses.
    pub enemy_hyper_expand: bool,
    // --- Enemy Mutators 2.0 ---
    /// `复仇战士`: dead enemy units buff nearby living enemy units with stacking FP/ROF/speed/DR.
    pub avenger: bool,
    /// `基因裂变`: enemy unit killing a player unit evolves in-place into a higher-tier vehicle/epic unit.
    pub transmutation: bool,
    /// `前线空投炮塔`: enemy periodically air-drops/constructs forward defense turret clusters near the frontline.
    pub tower_rush: bool,
}

impl EnemyMutationFlags {
    pub fn active_count(&self) -> usize {
        usize::from(self.enemy_armor_boost)
            + usize::from(self.enemy_damage_boost)
            + usize::from(self.enemy_regen)
            + usize::from(self.enemy_death_iron)
            + usize::from(self.enemy_summon_portals)
            + usize::from(self.enemy_sw_mutation)
            + usize::from(self.enemy_epic_units)
            + usize::from(self.enemy_hyper_expand)
            + usize::from(self.avenger)
            + usize::from(self.transmutation)
            + usize::from(self.tower_rush)
    }

    /// RP multiplier in tenths (`10=1.0x, 15=1.5x, 20=2.0x, 30=3.0x`).
    pub fn rp_multiplier_tenths(&self) -> u32 {
        mutation_rp_multiplier_tenths(self.active_count())
    }
}

/// Combined disk-persisted profile saved to `commander_armory.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommanderProfile {
    pub tech: TechLoadoutConfig,
    pub armory: CommanderArmory,
    pub enemy_mutations: EnemyMutationFlags,
    /// Saved trainer flags, restored only on explicit profile load.
    pub default_cheats: crate::sim::cheats::CheatFlags,
    /// Saved offline match default AI Doctrine & Strategy configuration (`存为开局默认配置`).
    pub default_ai_doctrine: crate::sim::ai_doctrine::AiDoctrineState,
}

impl CommanderProfile {
    /// Resolve the default profile path using the same active settings directory
    /// contract as `VERA.INI`, single-instance locking, and logs.
    pub fn default_path() -> PathBuf {
        let dir = crate::util::config::active_settings_dir_for_runtime();
        let _ = std::fs::create_dir_all(&dir);
        dir.join("commander_armory.json")
    }

    pub fn load_from_disk() -> Result<Self, String> {
        let path = Self::default_path();
        let text = std::fs::read_to_string(&path)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let mut profile: Self = serde_json::from_str(&text)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        profile.armory.clear_legacy_branches();
        Ok(profile)
    }

    pub fn save_to_disk(&self) -> Result<(), String> {
        #[cfg(any(test, feature = "test-support"))]
        {
            let _ = self;
            Ok(())
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            let path = Self::default_path();
            let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
            crate::util::file_system::create_dir_all(parent)
                .map_err(|err| format!("create_dir_all {}: {err}", parent.display()))?;
            let json = serde_json::to_string_pretty(self)
                .map_err(|err| format!("serialize commander profile: {err}"))?;
            crate::util::file_system::write_staged(parent, json.as_bytes(), |stage| {
                crate::util::file_system::rename(stage, &path)
            })
            .map_err(|err| format!("write_staged {}: {err}", path.display()))?;
            Ok(())
        }
    }
}

/// Curated 4-side Ares-compatible faction super-units / heroes associated with each playable side (`0..=3`).
/// Uses only icons resolved directly from
/// the player's local game directory — this engine ships zero custom game art or icon assets —
/// so faction presets cleanly include iconic heroes/super-units even when
/// campaign maps or base rules set `Owner=` empty or `TechLevel=11`.
pub fn curated_side_super_unit_side(id: &str) -> Option<u8> {
    let u = id.to_ascii_uppercase();
    match u.as_str() {
        "TANY" | "BFRT" => Some(0),
        "BORIS" | "APOC" => Some(1),
        "YURIX" => Some(2),
        _ => None,
    }
}

/// Rule-aware faction super-unit / hero side resolver (`0..=3`):
/// 1. Consults optional external `profiles/*.toml` `[tuning].side0_super_units..side3_super_units`.
/// 2. Consults stock [`curated_side_super_unit_side`].
/// 3. Falls back to generic `ObjectType` attribute inference (non-building, non-harvester, non-MCV,
///    non-`AILOCK` combat unit with `BuildLimit == 1 && (C4 || Cost >= 1500 || Strength >= 400)`
///    belonging to a single playable side `0..=3`).
pub fn curated_side_super_unit_side_for_rules(id: &str, rules: &RuleSet) -> Option<u8> {
    let tuning = crate::sim::ai_doctrine::active_profile_tuning_for_rules(rules);
    for (side_idx, list) in tuning.side_super_units.iter().enumerate() {
        if list.iter().any(|cand| cand.eq_ignore_ascii_case(id)) {
            return Some(side_idx as u8);
        }
    }
    if let Some(obj) = rules.object(id) {
        let up_obj = obj.id.to_ascii_uppercase();
        if let Some(entry) = rules.base_tech_manifest().get(&up_obj)
            && !entry.has_ai_lock
            && entry.has_explicit_owner
            && (entry.owner_sides_mask & 0x0F).count_ones() == 1
        {
            // When a ruleset explicitly assigns a unit to a single side in BaseTechManifest,
            // respect that side rather than letting stock ID fallbacks override it.
            if curated_side_super_unit_side(id).is_some() {
                return Some((entry.owner_sides_mask & 0x0F).trailing_zeros() as u8);
            }
        }
    }
    if let Some(side) = curated_side_super_unit_side(id) {
        return Some(side);
    }
    let obj = rules.object(id)?;
    let up = obj.id.to_ascii_uppercase();
    if obj.category == ObjectCategory::Building
        || obj.civilian
        || is_dummy_or_internal_id(&up)
        || obj.spawned
        || obj.missile_spawn
        || obj.engineer
        || obj.harvester
        || obj.resource_gatherer
        || obj.deploys_into.is_some()
        || rules
            .general
            .base_unit_types
            .iter()
            .any(|b| b.eq_ignore_ascii_case(&obj.id))
    {
        return None;
    }
    let base_entry = rules.base_tech_manifest().get(&up);
    if base_entry.is_some_and(|e| e.has_ai_lock) {
        return None;
    }
    let has_ailock_prereq = obj.prerequisite.iter().any(|&p| {
        if let Prerequisite::Building(idx) = p {
            rules.building_type_at(idx).is_some_and(|bt| {
                bt.tech_level < 0 && bt.cost <= 0 && !bt.construction_yard && !bt.capturable
            })
        } else {
            false
        }
    });
    if has_ailock_prereq {
        return None;
    }
    let base_bl = base_entry.map_or(obj.build_limit, |e| e.build_limit);
    let is_bl1 = obj.build_limit == 1 || base_bl == 1;
    if !is_bl1
        || !(obj.c4 || obj.cost >= 1500 || obj.strength >= 400)
        || !(obj.c4 || object_has_offensive_weapon(obj, rules))
    {
        return None;
    }
    let mut mask = infer_unit_side_mask_without_curated(obj, &up, rules) & 0x0F;
    if mask == 0 {
        mask = side_mask_from_object_prerequisites(obj, rules) & 0x0F;
    }
    (mask.count_ones() == 1).then(|| mask.trailing_zeros() as u8)
}

fn side_mask_from_id_prefix(up: &str) -> u8 {
    crate::rules::base_tech_manifest::token_side_bit(up)
}

fn side_mask_from_object_prerequisites(obj: &ObjectType, rules: &RuleSet) -> u8 {
    let mut mask = 0_u8;
    let mut collect = |entry: Prerequisite| match entry {
        Prerequisite::Building(index) => {
            if let Some(bt) = rules.building_type_at(index) {
                mask |= side_mask_from_id_prefix(&bt.id.to_ascii_uppercase());
            }
        }
        Prerequisite::GenericGroup(_) => {
            if let Some(group) = rules.ares_prerequisite_group(entry) {
                for &member in group.members() {
                    if let Prerequisite::Building(index) = member
                        && let Some(bt) = rules.building_type_at(index)
                    {
                        mask |= side_mask_from_id_prefix(&bt.id.to_ascii_uppercase());
                    }
                }
            }
        }
        Prerequisite::Group(_) => {}
    };
    for &entry in &obj.prerequisite {
        collect(entry);
    }
    for list in obj.ares_prerequisite_lists() {
        for &entry in list {
            collect(entry);
        }
    }
    mask
}

fn infer_unit_side_mask_without_curated(obj: &ObjectType, up: &str, rules: &RuleSet) -> u8 {
    let explicit_override_mask = match up {
        "NASAM" | "ATESLA" | "GTGCAN" => 1_u8 << 0,
        "TESLA" => 1_u8 << 1,
        "NACLON" => 1_u8 << 2,
        _ => 0,
    };
    if let Some(entry) = rules.base_tech_manifest().get(up) {
        if entry.has_ai_lock || !entry.has_explicit_owner || entry.owner_sides_mask == 0 {
            return 0;
        }
        let mut mask = entry.owner_sides_mask;
        // Respect explicit single-side owner assignment in BaseTechManifest before any
        // stock cross-prefix fallback so custom rulesets reassigning stock IDs are honored.
        if mask.count_ones() == 1 {
            return mask;
        }
        if explicit_override_mask != 0 && (mask & explicit_override_mask) != 0 {
            return explicit_override_mask;
        }
        // Multi-side buildings and shared-Owner units often list every country so captured
        // factories work; ALWAYS narrow by `Prerequisite=` first (accurate even for legacy
        // cross-prefix IDs like NASAM/NACLON), falling back to building prefix
        // only when no faction-specific prerequisite exists.
        if mask.count_ones() > 1 {
            let prereq_mask = if entry.prerequisite_sides_mask != 0 {
                entry.prerequisite_sides_mask
            } else {
                side_mask_from_object_prerequisites(obj, rules)
            };
            if prereq_mask != 0 && (mask & prereq_mask) != 0 {
                mask &= prereq_mask;
            } else if obj.category == ObjectCategory::Building {
                let prefix_mask = side_mask_from_id_prefix(up);
                if prefix_mask != 0 && (mask & prefix_mask) != 0 {
                    mask &= prefix_mask;
                }
            }
        }
        return mask;
    }
    if explicit_override_mask != 0 {
        return explicit_override_mask;
    }
    let prereq_mask = side_mask_from_object_prerequisites(obj, rules);
    if prereq_mask != 0 {
        return prereq_mask;
    }
    // Fallback prefix classification for non-manifest test rules.
    side_mask_from_id_prefix(up)
}

/// Classify a TechnoType into one of the 4 playable sides (`0=Allied, 1=Soviet, 2=ThirdSide, 3=FourthSide`)
/// using pre-map `BaseTechManifest` + prerequisite/prefix conventions, avoiding civilian/dummy/AI-only clutter.
pub fn infer_unit_side_mask(obj: &ObjectType, rules: &RuleSet) -> u8 {
    // Exclude dummy / AI-only / do-not-use / civilian clutter!
    // Restrict `CA*` filtering to buildings so `CA*`-prefixed vehicles (e.g. `CARR`) are preserved.
    let up = obj.id.to_ascii_uppercase();
    if obj.civilian
        || is_dummy_or_internal_id(&up)
        || (obj.category == ObjectCategory::Building && up.starts_with("CA"))
    {
        return 0;
    }
    if rules
        .base_tech_manifest()
        .get(&up)
        .is_some_and(|e| e.has_ai_lock)
    {
        return 0;
    }
    if let Some(side) = curated_side_super_unit_side_for_rules(&up, rules) {
        return 1_u8 << side;
    }
    infer_unit_side_mask_without_curated(obj, &up, rules)
}

fn is_t2_building_id(type_name: &str, rules: &RuleSet) -> bool {
    if let Some(bt) = rules.object_in_category(ObjectCategory::Building, type_name) {
        let bt_up = bt.id.to_ascii_uppercase();
        let tl = rules
            .base_tech_manifest()
            .get(&bt_up)
            .or_else(|| rules.base_tech_manifest().get(&bt.id))
            .map_or(bt.tech_level, |e| e.tech_level);
        return (5..=10).contains(&tl) || bt.radar;
    }
    let up = type_name.to_ascii_uppercase();
    matches!(up.as_str(), "GAAIRC" | "NARADR" | "NAPSIS" | "YATECH")
}

fn is_t3_building_id(type_name: &str, rules: &RuleSet) -> bool {
    let up = type_name.to_ascii_uppercase();
    if let Some(bt) = rules.object_in_category(ObjectCategory::Building, type_name) {
        let bt_up = bt.id.to_ascii_uppercase();
        let tl = rules
            .base_tech_manifest()
            .get(&bt_up)
            .or_else(|| rules.base_tech_manifest().get(&bt.id))
            .map_or(bt.tech_level, |e| e.tech_level);
        return (8..=10).contains(&tl)
            || (matches!(up.as_str(), "GATECH" | "NATECH") && (7..=10).contains(&tl));
    }
    matches!(up.as_str(), "GATECH" | "NATECH")
}

/// Whether `house` owns a T2 radar/command/airfield tech building (or installed upgrade) on the map.
pub fn house_owns_t2_tech(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
) -> bool {
    if house_owns_t3_tech(entities, interner, rules, house) {
        return true;
    }
    for &id in house.base_projection().buildings() {
        let Some(b) = entities.get(id) else {
            continue;
        };
        if b.lifecycle.in_limbo() {
            continue;
        }
        if is_t2_building_id(interner.resolve(b.type_ref()), rules) {
            return true;
        }
        if b.building_upgrades()
            .types()
            .iter()
            .flatten()
            .any(|&upg| is_t2_building_id(interner.resolve(upg), rules))
        {
            return true;
        }
    }
    false
}

/// Whether `house` owns a T3 Tech Center / Battle Lab / Plug / Expansion building (or installed
/// `PowersUpBuilding=` high-tier upgrade) on the map.
pub fn house_owns_t3_tech(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
) -> bool {
    for &id in house.base_projection().buildings() {
        let Some(b) = entities.get(id) else {
            continue;
        };
        if b.lifecycle.in_limbo() {
            continue;
        }
        if is_t3_building_id(interner.resolve(b.type_ref()), rules) {
            return true;
        }
        if b.building_upgrades()
            .types()
            .iter()
            .flatten()
            .any(|&upg| is_t3_building_id(interner.resolve(upg), rules))
        {
            return true;
        }
    }
    false
}

/// Iconic side superweapons granted by `bypass_map_sw_fallback` once a player reaches T3.
pub fn side_fallback_superweapons(side: i32) -> &'static [&'static str] {
    match side {
        0 => &["LightningStormSpecial", "ChronoSphereSpecial"],
        1 => &["NukeSpecial", "IronCurtainSpecial"],
        2 => &["PsychicDominatorSpecial", "GeneticMutatorSpecial"],
        3 => &["LightningStormSpecial", "IronCurtainSpecial"],
        _ => &["LightningStormSpecial", "NukeSpecial"],
    }
}

/// Rule-aware T3 fallback superweapon discovery for `side`:
/// 1. Consults optional external `profiles/*.toml` `[tuning].side0_superweapons..side3_superweapons`
///    (filtered to superweapons present in `rules`).
/// 2. Dynamically discovers up to 2 terminal superweapons on `side`'s buildings in `rules`,
///    ranked descending by `(TechLevel, Cost, RechargeTime)`.
/// 3. Falls back to stock [`side_fallback_superweapons`] entries present in `rules`.
pub fn side_fallback_superweapons_for_rules(side: i32, rules: &RuleSet) -> Vec<String> {
    if (0..4).contains(&side) {
        let tuned = crate::sim::ai_doctrine::active_profile_tuning_for_rules(rules)
            .side_superweapons[side as usize];
        if !tuned.is_empty() {
            let matched: Vec<String> = tuned
                .iter()
                .filter(|sw_id| rules.super_weapon(sw_id).is_some())
                .map(|sw_id| (*sw_id).to_string())
                .collect();
            if !matched.is_empty() {
                return matched;
            }
        }
    }

    let side_bit = if (0..4).contains(&side) {
        1_u8 << (side as u8)
    } else {
        0
    };
    let mut candidates: Vec<(i32, i32, i32, String)> = Vec::new();
    for id in rules.type_array_ids(ObjectCategory::Building) {
        let Some(bt) = rules.object_in_category(ObjectCategory::Building, id) else {
            continue;
        };
        let (base_tl, ai_lock) = dynamic_discovery_base_tl_and_ailock(bt, rules);
        if ai_lock || is_dummy_or_internal_id(&bt.id) {
            continue;
        }
        if side_bit != 0 {
            let mask = infer_unit_side_mask(bt, rules);
            let side_ok = if mask != 0 {
                (mask & side_bit) != 0
            } else {
                bt.ai_base_planning_side == side
            };
            if !side_ok {
                continue;
            }
        }
        if !crate::sim::ai_buildable::is_terminal_superweapon_building(rules, bt, base_tl) {
            continue;
        }
        for sw_name in [bt.super_weapon.as_deref(), bt.super_weapon2.as_deref()]
            .into_iter()
            .flatten()
        {
            let Some(sw) = rules.super_weapon(sw_name) else {
                continue;
            };
            if sw.post_click {
                continue;
            }
            candidates.push((base_tl, bt.cost, sw.recharge_time_frames, sw.id.clone()));
        }
    }
    candidates.sort_by(|a, b| (b.0, b.1, b.2, &a.3).cmp(&(a.0, a.1, a.2, &b.3)));
    let mut discovered: Vec<String> = Vec::new();
    for (_, _, _, sw_id) in candidates {
        if !discovered.iter().any(|existing| existing.eq_ignore_ascii_case(&sw_id)) {
            discovered.push(sw_id);
            if discovered.len() >= 2 {
                break;
            }
        }
    }
    if !discovered.is_empty() {
        return discovered;
    }

    side_fallback_superweapons(side)
        .iter()
        .filter(|sw_id| rules.super_weapon(sw_id).is_some())
        .map(|sw_id| (*sw_id).to_string())
        .collect()
}

fn dynamic_discovery_base_tl_and_ailock(obj: &ObjectType, rules: &RuleSet) -> (i32, bool) {
    let entry = rules.base_tech_manifest().get(&obj.id);
    let tl = entry.map_or(obj.tech_level, |e| e.tech_level);
    let ai_lock = obj.civilian || entry.is_some_and(|e| e.has_ai_lock);
    (tl, ai_lock)
}

fn is_dummy_or_internal_id(id: &str) -> bool {
    let up = id.to_ascii_uppercase();
    up == "AI"
        || up.ends_with("_AI")
        || up.starts_with("AI_")
        || up.starts_with("FAKE")
        || up.starts_with("F_")
        || up.contains("DUMMY")
        || up.contains("PARADROP")
}

fn object_has_offensive_weapon(obj: &ObjectType, rules: &RuleSet) -> bool {
    if obj.spawns.is_some() {
        return true;
    }
    for slot in 0..2 {
        let Some(wp_id) = obj.weapon_at(slot) else {
            continue;
        };
        let Some(wp) = rules.weapon(wp_id) else {
            continue;
        };
        let Some(wh) = rules.weapon_warhead(wp) else {
            if wp.damage > 0 {
                return true;
            }
            continue;
        };
        if wh.mind_control || wh.temporal {
            return true;
        }
        if wp.damage > 0 && wh.verses_f64.iter().any(|&v| v > 0.0) {
            return true;
        }
    }
    false
}

fn object_matches_faction(
    obj: &ObjectType,
    rules: &RuleSet,
    side: i32,
    country_opt: Option<&str>,
) -> bool {
    if let Some(country) = country_opt.filter(|c| !c.is_empty())
        && rules.country_index(country).is_some()
    {
        let bit = rules.country_owner_mask(country);
        if !crate::sim::ai_buildable::owner_allows(obj, bit, rules) {
            return false;
        }
    }
    if (0..4).contains(&side) {
        let side_mask = infer_unit_side_mask(obj, rules);
        if side_mask != 0 {
            return (side_mask & (1_u8 << (side as u8))) != 0;
        }
    }
    true
}

/// Dynamically discover ground base-defense turrets for `side` / `country_opt` from `rules`
/// (`IsBaseDefense=yes` or armed defensive structures, sorted ascending by `(TechLevel, Cost)`,
/// honoring optional external `profiles/*.toml` `[tuning].tower_rush_turrets` when matched).
pub fn discover_faction_tower_rush_turrets(
    rules: &RuleSet,
    side: i32,
    country_opt: Option<&str>,
) -> Vec<String> {
    let tuned = crate::sim::ai_doctrine::active_profile_tuning_for_rules(rules).tower_rush_turrets;
    if !tuned.is_empty() {
        let mut matched: Vec<String> = tuned
            .iter()
            .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
            .filter(|obj| object_matches_faction(obj, rules, side, country_opt))
            .map(|obj| obj.id.clone())
            .collect();
        if matched.is_empty() {
            matched = tuned
                .iter()
                .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
                .map(|obj| obj.id.clone())
                .collect();
        }
        if !matched.is_empty() {
            return matched;
        }
    }
    let any_buildable_tl = rules
        .type_array_ids(ObjectCategory::Building)
        .iter()
        .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
        .any(|o| {
            let (tl, lock) = dynamic_discovery_base_tl_and_ailock(o, rules);
            !lock && (1..=10).contains(&tl)
        });

    let collect = |strict_faction: bool, require_base_def_flag: bool| -> Vec<(i32, i32, String)> {
        let mut out = Vec::new();
        for id in rules.type_array_ids(ObjectCategory::Building) {
            let Some(obj) = rules.object_in_category(ObjectCategory::Building, id) else {
                continue;
            };
            let (tl, ai_lock) = dynamic_discovery_base_tl_and_ailock(obj, rules);
            if ai_lock
                || obj.civilian
                || is_dummy_or_internal_id(&obj.id)
                || obj.wall
                || obj.naval
                || obj.water_bound
                || obj.construction_yard
                || obj.refinery
                || obj.factory_type().is_some()
                || obj.super_weapon.is_some()
                || obj.super_weapon2.is_some()
                || obj.building_upgrade().host().is_some()
                || obj.cost <= 0
                || obj.strength <= 0
                || tl < 0
                || tl > 10
                || (any_buildable_tl && !(1..=10).contains(&tl))
            {
                continue;
            }
            if require_base_def_flag {
                if !obj.is_base_defense || !object_has_offensive_weapon(obj, rules) {
                    continue;
                }
            } else if !object_has_offensive_weapon(obj, rules) {
                continue;
            }
            if strict_faction && !object_matches_faction(obj, rules, side, country_opt) {
                continue;
            }
            out.push((tl.max(0), obj.cost, obj.id.clone()));
        }
        out.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
        out.dedup_by(|a, b| a.2.eq_ignore_ascii_case(&b.2));
        out
    };

    let mut found = collect(true, true);
    if found.is_empty() {
        found = collect(true, false);
    }
    if found.is_empty() {
        found = collect(false, true);
    }
    if found.is_empty() {
        found = collect(false, false);
    }
    found.into_iter().map(|(_, _, id)| id).collect()
}

/// Dynamically discover physical Summon Portal buildings for `side` / `country_opt` from `rules`,
/// preferring teleporter/cloning/superweapon/high-tech/factory structures sorted descending by `(tier, TechLevel, Cost)`
/// (honoring optional external `profiles/*.toml` `[tuning].summon_portals` when matched).
pub fn discover_faction_summon_portals(
    rules: &RuleSet,
    side: i32,
    country_opt: Option<&str>,
) -> Vec<String> {
    let tuned = crate::sim::ai_doctrine::active_profile_tuning_for_rules(rules).summon_portals;
    if !tuned.is_empty() {
        let mut matched: Vec<String> = tuned
            .iter()
            .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
            .filter(|obj| object_matches_faction(obj, rules, side, country_opt))
            .map(|obj| obj.id.clone())
            .collect();
        if matched.is_empty() {
            matched = tuned
                .iter()
                .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
                .map(|obj| obj.id.clone())
                .collect();
        }
        if !matched.is_empty() {
            return matched;
        }
    }
    let any_buildable_tl = rules
        .type_array_ids(ObjectCategory::Building)
        .iter()
        .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
        .any(|o| {
            let (tl, lock) = dynamic_discovery_base_tl_and_ailock(o, rules);
            !lock && (1..=10).contains(&tl)
        });

    let collect = |strict_faction: bool| -> Vec<(i32, i32, i32, String)> {
        let mut out = Vec::new();
        for id in rules.type_array_ids(ObjectCategory::Building) {
            let Some(obj) = rules.object_in_category(ObjectCategory::Building, id) else {
                continue;
            };
            let (tl, ai_lock) = dynamic_discovery_base_tl_and_ailock(obj, rules);
            if ai_lock
                || obj.civilian
                || is_dummy_or_internal_id(&obj.id)
                || obj.wall
                || obj.is_base_defense
                || obj.naval
                || obj.water_bound
                || obj.construction_yard
                || obj.refinery
                || obj.building_upgrade().host().is_some()
                || obj.strength <= 0
                || tl < 0
                || tl > 10
                || (any_buildable_tl && !(1..=10).contains(&tl))
            {
                continue;
            }
            if strict_faction && !object_matches_faction(obj, rules, side, country_opt) {
                continue;
            }
            let portal_role =
                if obj.cloning || obj.super_weapon.is_some() || obj.super_weapon2.is_some() {
                3
            } else if tl >= 7
                || rules
                    .build_tech_types
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(&obj.id))
            {
                2
            } else if obj.factory_type().is_some() || obj.radar {
                1
            } else {
                0
            };
            if portal_role == 0 {
                continue;
            }
            out.push((portal_role, tl.max(0), obj.cost, obj.id.clone()));
        }
        out.sort_by(|a, b| (b.0, b.1, b.2, &a.3).cmp(&(a.0, a.1, a.2, &b.3)));
        out.dedup_by(|a, b| a.3.eq_ignore_ascii_case(&b.3));
        out
    };

    let mut found = collect(true);
    if found.is_empty() {
        found = collect(false);
    }
    found.into_iter().take(6).map(|(_, _, _, id)| id).collect()
}

/// Dynamically discover high-tier combat units for Enemy Summon Portals / Epic Waves from `rules`
/// (honoring optional external `profiles/*.toml` `[tuning].portal_elites` when matched).
pub fn discover_faction_portal_elite_pool(
    rules: &RuleSet,
    side: i32,
    country_opt: Option<&str>,
) -> Vec<String> {
    let tuned = crate::sim::ai_doctrine::active_profile_tuning_for_rules(rules).portal_elites;
    if !tuned.is_empty() {
        let mut matched: Vec<String> = tuned
            .iter()
            .filter_map(|id| rules.object(id))
            .filter(|obj| obj.category != ObjectCategory::Building && object_matches_faction(obj, rules, side, country_opt))
            .map(|obj| obj.id.clone())
            .collect();
        if matched.is_empty() {
            matched = tuned
                .iter()
                .filter_map(|id| rules.object(id))
                .filter(|obj| obj.category != ObjectCategory::Building)
                .map(|obj| obj.id.clone())
                .collect();
        }
        if !matched.is_empty() {
            return matched;
        }
    }
    const CATS: [ObjectCategory; 3] = [
        ObjectCategory::Vehicle,
        ObjectCategory::Infantry,
        ObjectCategory::Aircraft,
    ];
    let any_buildable_tl = CATS.iter().any(|&cat| {
        rules
            .type_array_ids(cat)
            .iter()
            .filter_map(|id| rules.object_in_category(cat, id))
            .any(|o| {
                let (tl, lock) = dynamic_discovery_base_tl_and_ailock(o, rules);
                !lock && (1..=10).contains(&tl)
            })
    });

    let collect = |strict_faction: bool, min_tl: i32, min_cost: i32| -> Vec<(i32, i32, i32, String)> {
        let mut out = Vec::new();
        for &cat in &CATS {
            for id in rules.type_array_ids(cat) {
                let Some(obj) = rules.object_in_category(cat, id) else {
                    continue;
                };
                let (tl, ai_lock) = dynamic_discovery_base_tl_and_ailock(obj, rules);
                let is_mcv = obj.deploys_into.is_some()
                    || rules
                        .general
                        .base_unit_types
                        .iter()
                        .any(|b| b.eq_ignore_ascii_case(&obj.id));
                if ai_lock
                    || obj.civilian
                    || is_dummy_or_internal_id(&obj.id)
                    || is_mcv
                    || obj.naval
                    || obj.water_bound
                    || obj.harvester
                    || obj.resource_gatherer
                    || obj.spawned
                    || obj.missile_spawn
                    || obj.carryall
                    || obj.engineer
                    || obj.strength < 100
                    || obj.cost < min_cost
                    || tl < 0
                    || tl > 10
                    || (any_buildable_tl && (tl < min_tl || !(1..=10).contains(&tl)))
                {
                    continue;
                }
                if !object_has_offensive_weapon(obj, rules) {
                    continue;
                }
                if strict_faction && !object_matches_faction(obj, rules, side, country_opt) {
                    continue;
                }
                out.push((tl.max(0), obj.cost, obj.strength, obj.id.clone()));
            }
        }
        out.sort_by(|a, b| (b.0, b.1, b.2, &a.3).cmp(&(a.0, a.1, a.2, &b.3)));
        out.dedup_by(|a, b| a.3.eq_ignore_ascii_case(&b.3));
        out
    };

    let mut found = collect(true, 4, 600);
    if found.is_empty() {
        found = collect(true, 1, 300);
    }
    if found.is_empty() {
        found = collect(true, 1, 200);
    }
    if found.is_empty() {
        found = collect(false, 4, 600);
    }
    if found.is_empty() {
        found = collect(false, 1, 200);
    }
    found.into_iter().take(10).map(|(_, _, _, id)| id).collect()
}

/// Dynamically discover a 4-stage ascending `(TechLevel, Cost, Strength)` land combat vehicle
/// evolution chain from `rules` for `transmutation` (`infantry_killer=true` starts at the MBT base tier,
/// honoring optional external `profiles/*.toml` `[tuning].tank_evolution` when matched).
pub fn discover_transmutation_chain(
    rules: &RuleSet,
    side: i32,
    country_opt: Option<&str>,
    infantry_killer: bool,
) -> Vec<String> {
    let tuned = crate::sim::ai_doctrine::active_profile_tuning_for_rules(rules).tank_evolution;
    if !tuned.is_empty() {
        let mut matched: Vec<String> = tuned
            .iter()
            .filter_map(|id| rules.object_in_category(ObjectCategory::Vehicle, id))
            .filter(|obj| object_matches_faction(obj, rules, side, country_opt))
            .map(|obj| obj.id.clone())
            .collect();
        if matched.is_empty() {
            matched = tuned
                .iter()
                .filter_map(|id| rules.object_in_category(ObjectCategory::Vehicle, id))
                .map(|obj| obj.id.clone())
                .collect();
        }
        if !matched.is_empty() {
            return if infantry_killer {
                vec![matched[0].clone()]
            } else {
                matched
            };
        }
    }
    let any_buildable_tl = rules
        .type_array_ids(ObjectCategory::Vehicle)
        .iter()
        .filter_map(|id| rules.object_in_category(ObjectCategory::Vehicle, id))
        .any(|o| {
            let (tl, lock) = dynamic_discovery_base_tl_and_ailock(o, rules);
            !lock && (1..=10).contains(&tl) && !o.naval && !crate::sim::ai_doctrine::is_flying_unit(o)
        });

    let collect = |strict_faction: bool| -> Vec<(i32, i32, i32, String)> {
        let mut out = Vec::new();
        for id in rules.type_array_ids(ObjectCategory::Vehicle) {
            let Some(obj) = rules.object_in_category(ObjectCategory::Vehicle, id) else {
                continue;
            };
            let (tl, ai_lock) = dynamic_discovery_base_tl_and_ailock(obj, rules);
            let is_mcv = obj.deploys_into.is_some()
                || rules
                    .general
                    .base_unit_types
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(&obj.id));
            if ai_lock
                || obj.civilian
                || is_dummy_or_internal_id(&obj.id)
                || is_mcv
                || obj.naval
                || obj.water_bound
                || crate::sim::ai_doctrine::is_flying_unit(obj)
                || obj.harvester
                || obj.resource_gatherer
                || obj.spawned
                || obj.missile_spawn
                || obj.passengers > 0
                || obj.cost < 400
                || obj.strength < 150
                || tl < 0
                || tl > 10
                || (any_buildable_tl && !(1..=10).contains(&tl))
            {
                continue;
            }
            if !object_has_offensive_weapon(obj, rules) {
                continue;
            }
            if strict_faction && !object_matches_faction(obj, rules, side, country_opt) {
                continue;
            }
            out.push((tl.max(0), obj.cost, obj.strength, obj.id.clone()));
        }
        out.sort_by(|a, b| (a.0, a.1, a.2, &a.3).cmp(&(b.0, b.1, b.2, &b.3)));
        out.dedup_by(|a, b| a.3.eq_ignore_ascii_case(&b.3));
        out
    };

    let mut ranked = collect(true);
    if ranked.is_empty() {
        ranked = collect(false);
    }
    if ranked.is_empty() {
        return Vec::new();
    }
    // Start the 4-stage ladder at main-battle-tank weight (cost >= 650) when heavier tiers exist,
    // skipping light scouts/drones so infantry evolve into a real tank. Never drop the sole MBT
    // when it is the final ranked candidate.
    let mbt_start = match ranked.iter().position(|&(_, cost, _, _)| cost >= 650) {
        Some(idx) if infantry_killer => idx,
        Some(idx) if ranked.len().saturating_sub(idx) >= 2 => idx,
        Some(idx) => idx.saturating_sub(1),
        None => 0,
    };
    let slice = &ranked[mbt_start..];
    let stages: Vec<String> = if slice.len() <= 4 {
        slice.iter().map(|(_, _, _, id)| id.clone()).collect()
    } else {
        let last = slice.len() - 1;
        let indices = [0, last / 3, (last * 2) / 3, last];
        let mut picked = Vec::with_capacity(4);
        for idx in indices {
            let id = &slice[idx].3;
            if !picked.iter().any(|p: &String| p.eq_ignore_ascii_case(id)) {
                picked.push(id.clone());
            }
        }
        picked
    };
    if infantry_killer {
        stages.into_iter().take(2).collect()
    } else {
        stages
    }
}

/// How a unit is admitted by the player's Tech Loadout / Armory / Map-Lock Bypass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TechGrantKind {
    /// No special tech override applies; fall through to standard engine rules.
    None,
    /// Admitted by a faction preset (`本阵营全子阵营+英雄` / etc.) — respects normal tech tree!
    PresetNormalTree,
    /// Admitted by Armory Branch, Super-Unit Preset, or Custom Attached Loadout — binds to natural tier (T1/T2/T3) + matching factory!
    TierBoundSpecial { required_tier: u8 },
}

/// Evaluate whether `obj` is granted to the human player by Tech Loadout / Armory / Map-Lock Bypass.
pub fn evaluate_player_tech_grant(
    obj: &ObjectType,
    house: &HouseState,
    rules: &RuleSet,
    loadout: &TechLoadoutConfig,
    armory: &CommanderArmory,
) -> TechGrantKind {
    let base_entry = rules.base_tech_manifest().get(&obj.id);
    let base_tl = base_entry.map_or(obj.tech_level, |e| e.tech_level);
    let natural_tier = |tl: i32| -> u8 {
        if tl >= 8 || tl < 0 {
            3
        } else if tl >= 5 {
            2
        } else {
            1
        }
    };

    // 1. Custom attached loadout unit -> always admitted at its natural tech tier!
    if loadout.has_custom_unit(&obj.id) {
        return TechGrantKind::TierBoundSpecial {
            required_tier: natural_tier(base_tl),
        };
    }

    // 2. Commander Armory Tech Branch unlock -> admitted at T3 (or natural tier)!
    if armory.unlocks_unit(&obj.id) {
        return TechGrantKind::TierBoundSpecial {
            required_tier: natural_tier(base_tl),
        };
    }

    // 3. Faction Tech Preset (`本阵营全子阵营+英雄`, `盟军全科技+英雄`, etc.)
    if let Some(target_side) = loadout.preset.target_side(house.side_index()) {
        let side_bit = 1_u8 << target_side;
        let unit_sides = infer_unit_side_mask(obj, rules);
        if unit_sides & side_bit != 0 {
            // Super-units / heroes (tuned, stock curated, or generic BuildLimit=1 hero/prototype) -> unlock at T3!
            if curated_side_super_unit_side_for_rules(&obj.id, rules) == Some(target_side) {
                return TechGrantKind::TierBoundSpecial { required_tier: 3 };
            }
            // Normal buildable unit/building of that side (base TL 1..=10)
            if (1..=10).contains(&base_tl) {
                return TechGrantKind::PresetNormalTree;
            }
        }
    }

    TechGrantKind::None
}

#[cfg(all(test, tests_sim_a_b))]
mod tests {
    use super::*;
    use crate::rules::base_tech_manifest::BaseTechManifest;
    use crate::rules::ini_parser::IniFile;
    use crate::sim::world::Simulation;

    #[test]
    fn a4_house_owns_t3_tech_scans_installed_building_upgrades_and_drops_natech() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[General]\nBaseUnit=AMCV\n\
             [BuildingTypes]\n0=YATECH\n1=YATECH_PLUG\n2=S4TECH\n3=S4TECH_PLUG\n4=HOST_T1\n5=PLUG_T3\n6=LOW_BLDG\n\
             [YATECH]\nStrength=800\nTechLevel=5\nUpgrades=1\n\
             [YATECH_PLUG]\nStrength=400\nTechLevel=8\nPowersUpBuilding=YATECH\n\
             [S4TECH]\nStrength=800\nTechLevel=5\nUpgrades=1\n\
             [S4TECH_PLUG]\nStrength=400\nTechLevel=8\nPowersUpBuilding=S4TECH\n\
             [HOST_T1]\nStrength=500\nTechLevel=2\nUpgrades=1\n\
             [PLUG_T3]\nStrength=300\nTechLevel=8\nPowersUpBuilding=HOST_T1\n\
             [LOW_BLDG]\nStrength=500\nTechLevel=1\n",
        ))
        .unwrap();

        // 1) Side 2: YATECH alone is T2, installing YATECH_PLUG promotes to T3.
        let mut sim = Simulation::new();
        let eps = sim.interner.intern("ThirdHouse");
        sim.houses
            .register(HouseState::new(eps, 2, None, true, 0, 10));
        let yatech_id = sim.spawn_object("YATECH", "ThirdHouse", 10, 10, 0, &rules).unwrap();
        let h_eps = sim.houses.get(&eps).unwrap();
        assert!(house_owns_t2_tech(&sim.substrate.entities, &sim.interner, &rules, h_eps));
        assert!(!house_owns_t3_tech(&sim.substrate.entities, &sim.interner, &rules, h_eps));
        let plug_id = sim.interner.intern("YATECH_PLUG");
        sim.substrate
            .entities
            .get_mut(yatech_id)
            .unwrap()
            .set_building_upgrades_for_test(1, [Some(plug_id), None, None]);
        let h_eps = sim.houses.get(&eps).unwrap();
        assert!(house_owns_t3_tech(&sim.substrate.entities, &sim.interner, &rules, h_eps));

        // 2) Side 3: S4TECH alone is T2, installing S4TECH_PLUG promotes to T3.
        let side4_h = sim.interner.intern("FourthHouse");
        sim.houses
            .register(HouseState::new(side4_h, 3, None, true, 0, 10));
        let s4tech_id = sim.spawn_object("S4TECH", "FourthHouse", 20, 10, 0, &rules).unwrap();
        let h_side4 = sim.houses.get(&side4_h).unwrap();
        assert!(house_owns_t2_tech(&sim.substrate.entities, &sim.interner, &rules, h_side4));
        assert!(!house_owns_t3_tech(&sim.substrate.entities, &sim.interner, &rules, h_side4));
        let s4plug_id = sim.interner.intern("S4TECH_PLUG");
        sim.substrate
            .entities
            .get_mut(s4tech_id)
            .unwrap()
            .set_building_upgrades_for_test(1, [None, Some(s4plug_id), None]);
        let h_side4 = sim.houses.get(&side4_h).unwrap();
        assert!(house_owns_t3_tech(&sim.substrate.entities, &sim.interner, &rules, h_side4));

        // 3) Generic TL>=8 upgrade on a TL=2 host grants both T2 and T3; nonexistent NATECH does not.
        let other = sim.interner.intern("Other");
        sim.houses
            .register(HouseState::new(other, 1, None, true, 0, 10));
        sim.spawn_object("LOW_BLDG", "Other", 30, 10, 0, &rules).unwrap();
        let host_id = sim.spawn_object("HOST_T1", "Other", 34, 10, 0, &rules).unwrap();
        let h_other = sim.houses.get(&other).unwrap();
        assert!(!house_owns_t3_tech(&sim.substrate.entities, &sim.interner, &rules, h_other));
        assert!(!house_owns_t2_tech(&sim.substrate.entities, &sim.interner, &rules, h_other));
        let plug_t3 = sim.interner.intern("PLUG_T3");
        sim.substrate
            .entities
            .get_mut(host_id)
            .unwrap()
            .set_building_upgrades_for_test(1, [Some(plug_t3), None, None]);
        let h_other = sim.houses.get(&other).unwrap();
        assert!(house_owns_t3_tech(&sim.substrate.entities, &sim.interner, &rules, h_other));
        assert!(house_owns_t2_tech(&sim.substrate.entities, &sim.interner, &rules, h_other));
    }

    #[test]
    fn a5_infer_unit_side_mask_preserves_carr_blocks_neutral_req_and_narrows_prereqs() {
        let ini_str = "\
[Sides]
GDI=AlliedSubA,AlliedSubB,AlliedSubC
Nod=SovietSubA,SovietSubB,SovietSubC
ThirdSide=FactionC1,FactionC2,FactionC3
FourthSide=FactionD1,FactionD2,FactionD3
Neutral=Neutral

[General]
BaseUnit=AMCV

[BuildingTypes]
0=GAPILE
1=NAHAND
2=YABRCK
3=ATESLA
4=GTGCAN
5=TESLA
6=CASLAB

[InfantryTypes]
0=ADOG
1=YURI

[VehicleTypes]
0=CARR
1=SIDE3_INF
2=LOCKED_T3

[GAPILE]
Strength=500
Owner=AlliedSubA,AlliedSubB,AlliedSubC
TechLevel=1

[NAHAND]
Strength=500
Owner=SovietSubA,SovietSubB,SovietSubC
TechLevel=1

[YABRCK]
Strength=500
Owner=FactionC1,FactionC2,FactionC3
TechLevel=1

[ATESLA]
Strength=600
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
TechLevel=6

[GTGCAN]
Strength=700
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
TechLevel=9

[TESLA]
Strength=600
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
TechLevel=6

[CASLAB]
Strength=500
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
TechLevel=5

[ADOG]
Strength=100
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
Prerequisite=GAPILE
TechLevel=2

[YURI]
Strength=150
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
Prerequisite=YABRCK
TechLevel=8

[CARR]
Strength=800
Owner=AlliedSubA,AlliedSubB,AlliedSubC
TechLevel=10

[SIDE3_INF]
Strength=600
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
RequiredHouses=Neutral
Prerequisite=FACTORY,CASLAB
TechLevel=10

[LOCKED_T3]
Strength=800
Owner=AlliedSubA,AlliedSubB,AlliedSubC
Prerequisite=AILOCK
TechLevel=9
";
        let ini = IniFile::from_str(ini_str);
        let manifest = BaseTechManifest::from_base_ini(&ini);
        let mut rules = RuleSet::from_ini(&ini).unwrap();
        rules.set_base_tech_manifest(manifest);

        assert_eq!(infer_unit_side_mask(rules.object("CARR").unwrap(), &rules), 1 << 0);
        assert_eq!(infer_unit_side_mask(rules.object("CASLAB").unwrap(), &rules), 0);
        assert_eq!(infer_unit_side_mask(rules.object("SIDE3_INF").unwrap(), &rules), 0);
        assert_eq!(infer_unit_side_mask(rules.object("ATESLA").unwrap(), &rules), 1 << 0);
        assert_eq!(infer_unit_side_mask(rules.object("GTGCAN").unwrap(), &rules), 1 << 0);
        assert_eq!(infer_unit_side_mask(rules.object("TESLA").unwrap(), &rules), 1 << 1);
        assert_eq!(infer_unit_side_mask(rules.object("ADOG").unwrap(), &rules), 1 << 0);
        assert_eq!(infer_unit_side_mask(rules.object("YURI").unwrap(), &rules), 1 << 2);
        assert_eq!(infer_unit_side_mask(rules.object("LOCKED_T3").unwrap(), &rules), 0);
    }

    #[test]
    fn cross_prefix_buildings_and_multi_owner_units_classify_accurately() {
        let ini_str = "\
[Sides]
GDI=AlliedSubA,AlliedSubB,AlliedSubC
Nod=SovietSubA,SovietSubB,SovietSubC
ThirdSide=FactionC1,FactionC2,FactionC3
FourthSide=FactionD1,FactionD2,FactionD3

[BuildingTypes]
0=GACNST
1=GAPILE
2=YACNST
3=YABRCK
4=SIDE3_SUPP
5=NASAM
6=NACLON
7=GAFWLL
8=NATBNK
9=GAWEAP
10=NAWEAP

[InfantryTypes]
0=VIRUS
1=ADOG
2=DOG

[GACNST]
Strength=1000
Owner=AlliedSubA,AlliedSubB,AlliedSubC

[GAPILE]
Strength=600
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=GACNST
TechLevel=1

[YACNST]
Strength=1000
Owner=FactionC1,FactionC2,FactionC3

[YABRCK]
Strength=600
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=YACNST
TechLevel=1

[SIDE3_SUPP]
Strength=600
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=YACNST
TechLevel=3

[NASAM]
Name=Patriot Missiles
Strength=600
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=GAPILE,GACNST
TechLevel=5

[NACLON]
Name=Cloning Vats
Strength=1000
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=YACNST
TechLevel=9

[GAFWLL]
Name=Fortified Wall
Strength=400
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=YACNST
TechLevel=2

[NATBNK]
Name=Tank Bunker
Strength=900
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=YACNST,SIDE3_SUPP
TechLevel=3

[GAWEAP]
Strength=1000
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=GACNST
TechLevel=3

[NAWEAP]
Strength=1000
Owner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1
Prerequisite=NACNST
TechLevel=3

[VIRUS]
Strength=125
Owner=FactionC1,FactionC2,FactionC3
Prerequisite=YABRCK,NACLON
TechLevel=7

[ADOG]
Strength=100
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
Prerequisite=GAPILE
TechLevel=2

[DOG]
Strength=100
Owner=AlliedSubA,SovietSubA,FactionC1,FactionD1
Prerequisite=NAHAND
TechLevel=2
";
        let ini = IniFile::from_str(ini_str);
        let manifest = BaseTechManifest::from_base_ini(&ini);
        let mut rules = RuleSet::from_ini(&ini).unwrap();
        rules.set_base_tech_manifest(manifest);

        assert_eq!(infer_unit_side_mask(rules.object("NASAM").unwrap(), &rules), 1 << 0, "Patriot Missiles must be Allied, not Soviet");
        assert_eq!(infer_unit_side_mask(rules.object("NACLON").unwrap(), &rules), 1 << 2, "Cloning Vats must be Side 2, not Soviet");
        assert_eq!(infer_unit_side_mask(rules.object("GAFWLL").unwrap(), &rules), 1 << 2, "Fortified Wall with YACNST prerequisite must be Side 2, not Allied");
        assert_eq!(infer_unit_side_mask(rules.object("NATBNK").unwrap(), &rules), 1 << 2, "Tank Bunker must be Side 2, not Soviet");
        assert_eq!(infer_unit_side_mask(rules.object("GAWEAP").unwrap(), &rules), 1 << 0);
        assert_eq!(infer_unit_side_mask(rules.object("NAWEAP").unwrap(), &rules), 1 << 1);
        assert_eq!(infer_unit_side_mask(rules.object("VIRUS").unwrap(), &rules), 1 << 2);
        assert_eq!(infer_unit_side_mask(rules.object("ADOG").unwrap(), &rules), 1 << 0);
        assert_eq!(infer_unit_side_mask(rules.object("DOG").unwrap(), &rules), 1 << 1);
    }

    #[test]
    fn legacy_branches_zero_rp_cost_and_drop_cameoless_units() {
        assert_eq!(ARMORY_BRANCH_COST_RP, 0);
        let mut armory = CommanderArmory::default();
        armory.allied_branch = 2;
        armory.soviet_branch = 1;
        armory.side3_branch = 1;
        armory.side4_branch = 2;

        // Legacy branches never trap RP and never unlock cameo-less units.
        assert_eq!(armory.spent_rp(), 0);
        let unlocked = armory.branch_unlocked_unit_ids();
                assert!(!unlocked.contains(&"YURIX"));

        armory.clear_legacy_branches();
        assert_eq!(armory.allied_branch, 0);
        assert_eq!(armory.soviet_branch, 0);
        assert_eq!(armory.side3_branch, 0);
        assert_eq!(armory.side4_branch, 0);

        let sample_rules = RuleSet::from_ini(&IniFile::from_str(
            "[General]\nBaseUnit=AMCV\n\
             [Warheads]\n0=AP\n[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [Projectiles]\n0=Cannon\n[Cannon]\n\
             [120mm]\nDamage=50\nROF=40\nRange=6\nProjectile=Cannon\nWarhead=AP\n\
             [BuildingTypes]\n0=DEF1\n1=PORT1\n\
             [VehicleTypes]\n0=LTNK\n1=HTNK\n2=APOC\n\
             [DEF1]\nStrength=600\nCost=600\nTechLevel=2\nIsBaseDefense=yes\nPrimary=120mm\n\
             [PORT1]\nStrength=1000\nCost=2000\nTechLevel=8\nCloning=yes\n\
             [LTNK]\nStrength=300\nCost=700\nTechLevel=4\nPrimary=120mm\n\
             [HTNK]\nStrength=450\nCost=900\nTechLevel=5\nPrimary=120mm\n\
             [APOC]\nStrength=800\nCost=1750\nTechLevel=9\nPrimary=120mm\n",
        ))
        .unwrap();
        assert_eq!(
            discover_faction_tower_rush_turrets(&sample_rules, 0, None),
            vec!["DEF1".to_string()]
        );
        assert_eq!(
            discover_faction_summon_portals(&sample_rules, 0, None),
            vec!["PORT1".to_string()]
        );
        assert!(
            discover_faction_portal_elite_pool(&sample_rules, 1, None)
                .iter()
                .any(|id| id == "APOC")
        );
        assert_eq!(
            discover_transmutation_chain(&sample_rules, 1, None, false),
            vec!["LTNK".to_string(), "HTNK".to_string(), "APOC".to_string()]
        );
    }

    #[test]
    fn b2_all_24_armory_slots_provide_pure_classic_refits_with_zero_fictional_ids() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[General]\nBaseUnit=AMCV\n\
             [Sides]\nGDI=Americans\nNod=Russians\nThirdSide=YuriCountry\nFourthSide=Side4Country\n\
             [Countries]\n0=Americans\n1=Russians\n2=YuriCountry\n3=Side4Country\n\
             [Warheads]\n0=AP\n[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [Projectiles]\n0=Cannon\n[Cannon]\n\
             [HeroGun]\nDamage=120\nROF=30\nRange=6\nProjectile=Cannon\nWarhead=AP\n\
             [SuperWeaponTypes]\n0=Side4StormSpecial\n1=Side4ShieldSpecial\n\
             [Side4StormSpecial]\nType=LightningStorm\nRechargeTime=10\nDisableableFromShell=yes\n\
             [Side4ShieldSpecial]\nType=IronCurtain\nRechargeTime=8\nDisableableFromShell=yes\n\
             [BuildingTypes]\n0=S4SW1\n1=S4SW2\n\
             [VehicleTypes]\n0=MTNK\n1=HTNK\n2=LTNK\n3=S4HERO\n\
             [S4SW1]\nStrength=1000\nCost=5000\nTechLevel=10\nOwner=Side4Country\nSuperWeapon=Side4StormSpecial\n\
             [S4SW2]\nStrength=1000\nCost=4500\nTechLevel=10\nOwner=Side4Country\nSuperWeapon=Side4ShieldSpecial\n\
             [MTNK]\nStrength=300\nTechLevel=2\n\
             [HTNK]\nStrength=400\nTechLevel=2\n\
             [LTNK]\nStrength=250\nTechLevel=2\n\
             [S4HERO]\nStrength=800\nCost=2000\nTechLevel=-1\nBuildLimit=1\nOwner=Side4Country\nPrimary=HeroGun\n",
        ))
        .unwrap();

        assert_eq!(ARMORY_SLOTS.len(), 24);
        for slot in ARMORY_SLOTS {
            let avail = available_blueprints_for_slot(slot.key, &rules);
            assert!(
                !avail.is_empty(),
                "slot {} must expose at least 1 ClassicRefit blueprint in stock rules",
                slot.key
            );
            for bp in avail {
                assert!(matches!(bp.kind, ArmoryBlueprintKind::ClassicRefit(_)));
            }
        }

        let mut armory = CommanderArmory::default();
        armory.sandbox_unlock_all = true;
        armory
            .select_blueprint("soviet_mbt", Some("refit_soviet_iron"))
            .unwrap();
        assert!(armory.has_refit(ClassicRefitKind::SovietBuiltinIronRefit));

        // Verify generic BuildLimit=1 hero inference & dynamic Side-3/4 terminal superweapon fallback!
        assert_eq!(curated_side_super_unit_side_for_rules("S4HERO", &rules), Some(3));
        assert_eq!(infer_unit_side_mask(rules.object("S4HERO").unwrap(), &rules), 1 << 3);
        assert_eq!(
            side_fallback_superweapons_for_rules(3, &rules),
            vec!["Side4StormSpecial".to_string(), "Side4ShieldSpecial".to_string()]
        );
    }

    #[test]
    fn phase3_armory_rp_saturation_and_discovery_rejects_unarmed_tl_neg1_and_water_bound() {
        let mut armory = CommanderArmory::default();
        armory.bonus_rp = u32::MAX;
        armory.unlocked_achievements = u32::MAX;
        assert_eq!(armory.total_earned_rp(), u32::MAX);

        let rules = RuleSet::from_ini(&crate::sim::arena_fixture::clear_ground_ini(
            "[Countries]\n0=Americans\n\
             [Sides]\nGDI=Americans\n\
             [Americans]\nSide=GDI\n\
             [Warheads]\n0=SA\n\
             [SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [Projectiles]\n0=Inviso\n\
             [Inviso]\nInviso=yes\n\
             [Gun]\nDamage=50\nROF=30\nRange=6\nProjectile=Inviso\nWarhead=SA\n\
             [BuildingTypes]\n0=UNARMED_DEF\n1=TL_NEG_PROP\n2=GOOD_TURRET\n\
             [VehicleTypes]\n0=WATER_TANK\n1=UNARMED_VAN\n2=GOOD_TANK\n\
             [UNARMED_DEF]\nStrength=400\nCost=500\nTechLevel=-1\nIsBaseDefense=yes\nOwner=Americans\n\
             [TL_NEG_PROP]\nStrength=400\nCost=500\nTechLevel=-1\nOwner=Americans\n\
             [GOOD_TURRET]\nStrength=600\nCost=800\nTechLevel=3\nIsBaseDefense=yes\nPrimary=Gun\nOwner=Americans\n\
             [WATER_TANK]\nStrength=500\nCost=1200\nTechLevel=5\nWaterBound=yes\nPrimary=Gun\nOwner=Americans\n\
             [UNARMED_VAN]\nStrength=500\nCost=900\nTechLevel=-1\nOwner=Americans\n\
             [GOOD_TANK]\nStrength=500\nCost=900\nTechLevel=5\nPrimary=Gun\nOwner=Americans\n",
        ))
        .unwrap();

        let turrets = discover_faction_tower_rush_turrets(&rules, 0, Some("Americans"));
        assert_eq!(turrets, vec!["GOOD_TURRET".to_string()]);
        let elites = discover_faction_portal_elite_pool(&rules, 0, Some("Americans"));
        assert_eq!(elites, vec!["GOOD_TANK".to_string()]);
        let evo = discover_transmutation_chain(&rules, 0, Some("Americans"), false);
        assert_eq!(evo, vec!["GOOD_TANK".to_string()]);
    }

    #[test]
    fn phase3_r5_armory_fixes_branch_overflow_samurai_id_superweapon2_faction_first_and_mbt_tail() {
        // 1) Malformed persisted branch == 255 must not overflow in cycle_branch.
        let mut armory = CommanderArmory::default();
        armory.sandbox_unlock_all = true;
        armory.allied_branch = u8::MAX;
        assert_eq!(armory.cycle_branch(0).unwrap(), 1);

        // 2) SAMURAI (ending in "AI") is preserved, super_weapon2 is honored for portal/turret,
        //    mod single-side TESLA & TL=1 NATECH override stock fallbacks, faction-owned armed
        //    structure beats foreign flagged defense, and sole trailing MBT is preserved!
        let ini_str = "\
[Sides]
GDI=AlliedA
Nod=SovietA
ThirdSide=Side3A
FourthSide=Side4A

[Countries]
0=AlliedA
1=SovietA
2=Side3A
3=Side4A

[AlliedA]
Side=GDI

[SovietA]
Side=Nod

[Side3A]
Side=ThirdSide

[Side4A]
Side=FourthSide

[General]
BaseUnit=AMCV

[Warheads]
0=AP
[AP]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%

[Projectiles]
0=Cannon
[Cannon]

[Gun]
Damage=60
ROF=30
Range=6
Projectile=Cannon
Warhead=AP

[SuperWeaponTypes]
0=SecSw
[SecSw]
Type=Nuke
RechargeTime=5

[BuildingTypes]
0=TESLA
1=NATECH
2=SW2_PORTAL
3=FOREIGN_DEF
4=ALLIED_ARMED

[VehicleTypes]
0=SCOUT1
1=SCOUT2
2=SCOUT3
3=SAMURAI
4=FOREIGN_TANK

[TESLA]
Strength=600
Cost=1000
TechLevel=5
Owner=Side4A
IsBaseDefense=yes
Primary=Gun

[NATECH]
Strength=500
Cost=500
TechLevel=1
Owner=SovietA

[SW2_PORTAL]
Strength=1000
Cost=2000
TechLevel=3
Owner=AlliedA
SuperWeapon2=SecSw
Primary=Gun

[FOREIGN_DEF]
Strength=600
Cost=700
TechLevel=3
Owner=SovietA
IsBaseDefense=yes
Primary=Gun

[ALLIED_ARMED]
Strength=600
Cost=700
TechLevel=3
Owner=AlliedA
Primary=Gun

[SCOUT1]
Strength=200
Cost=400
TechLevel=1
Owner=AlliedA
Primary=Gun

[SCOUT2]
Strength=220
Cost=500
TechLevel=2
Owner=AlliedA
Primary=Gun

[SCOUT3]
Strength=240
Cost=600
TechLevel=3
Owner=AlliedA
Primary=Gun

[SAMURAI]
Strength=500
Cost=900
TechLevel=5
Owner=AlliedA
Primary=Gun

[FOREIGN_TANK]
Strength=800
Cost=1600
TechLevel=9
Owner=SovietA
Primary=Gun
";
        let ini = IniFile::from_str(ini_str);
        let manifest = BaseTechManifest::from_base_ini(&ini);
        let mut rules = RuleSet::from_ini(&ini).unwrap();
        rules.set_base_tech_manifest(manifest);

        // Single-side mod TESLA belongs to Side 3 (not stock Side 1); TL=1 NATECH is NOT T3.
        assert_eq!(infer_unit_side_mask(rules.object("TESLA").unwrap(), &rules), 1 << 3);
        assert!(!is_t3_building_id("NATECH", &rules));

        // SAMURAI is not stripped by AI-dummy check and is included as sole trailing MBT!
        assert_eq!(infer_unit_side_mask(rules.object("SAMURAI").unwrap(), &rules), 1 << 0);
        let inf_evo = discover_transmutation_chain(&rules, 0, Some("AlliedA"), true);
        assert_eq!(inf_evo, vec!["SAMURAI".to_string()]);
        let veh_evo = discover_transmutation_chain(&rules, 0, Some("AlliedA"), false);
        assert_eq!(veh_evo, vec!["SCOUT3".to_string(), "SAMURAI".to_string()]);

        // SW2_PORTAL (super_weapon2) is discovered as portal and excluded from tower rush turrets.
        let portals = discover_faction_summon_portals(&rules, 0, Some("AlliedA"));
        assert!(portals.iter().any(|id| id == "SW2_PORTAL"), "got {portals:?}");
        let turrets = discover_faction_tower_rush_turrets(&rules, 0, Some("AlliedA"));
        assert_eq!(
            turrets,
            vec!["ALLIED_ARMED".to_string()],
            "faction armed structure must beat foreign flagged defense and exclude super_weapon2 building"
        );
        // Domestic 250-cost unit must beat foreign 1600-cost tank in portal elite discovery.
        let elite_ini = "\
[Sides]
GDI=AlliedA
Nod=SovietA
[Countries]
0=AlliedA
1=SovietA
[AlliedA]
Side=GDI
[SovietA]
Side=Nod
[Warheads]
0=AP
[AP]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=Cannon
[Cannon]
[Gun]
Damage=40
ROF=30
Range=5
Projectile=Cannon
Warhead=AP
[VehicleTypes]
0=CHEAP_DOMESTIC
1=EXPENSIVE_FOREIGN
[CHEAP_DOMESTIC]
Strength=150
Cost=250
TechLevel=1
Owner=AlliedA
Primary=Gun
[EXPENSIVE_FOREIGN]
Strength=800
Cost=1600
TechLevel=9
Owner=SovietA
Primary=Gun
";
        let e_ini = IniFile::from_str(elite_ini);
        let e_manifest = BaseTechManifest::from_base_ini(&e_ini);
        let mut e_rules = RuleSet::from_ini(&e_ini).unwrap();
        e_rules.set_base_tech_manifest(e_manifest);
        assert_eq!(
            discover_faction_portal_elite_pool(&e_rules, 0, Some("AlliedA")),
            vec!["CHEAP_DOMESTIC".to_string()]
        );

        // Stock TL=7 GATECH/NATECH must still be recognized as T3, while a repurposed
        // TL=1 NATECH must be rejected and generic TL=8..=10 labs accepted.
        let t3_ini = "\
[BuildingTypes]
0=GATECH
1=NATECH
2=MODLAB
[GATECH]
Strength=500
TechLevel=7
[NATECH]
Strength=500
TechLevel=1
[MODLAB]
Strength=500
TechLevel=8
";
        let t3_file = IniFile::from_str(t3_ini);
        let t3_manifest = BaseTechManifest::from_base_ini(&t3_file);
        let mut t3_rules = RuleSet::from_ini(&t3_file).unwrap();
        t3_rules.set_base_tech_manifest(t3_manifest);
        assert!(is_t3_building_id("GATECH", &t3_rules), "stock TL=7 GATECH must be T3");
        assert!(!is_t3_building_id("NATECH", &t3_rules), "repurposed TL=1 NATECH must not be T3");
        assert!(is_t3_building_id("MODLAB", &t3_rules), "generic TL=8 lab must be T3");
    }
}
