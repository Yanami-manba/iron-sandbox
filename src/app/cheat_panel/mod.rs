// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Pure state, layout, hit-testing, and widget logic for the floating in-game
//! RA2: Yuri's Revenge Cheat Console (offline Skirmish & Campaign only, gated
//! on Allow cheat codes).
//!
//! This module lives at `Layer::Leaf`: it owns no `AppState` or `SimRuntime`
//! references and returns typed [`CheatPanelAction`] values for
//! `app::cheat_panel_runtime` to validate and apply against the simulation.

pub mod strategic_airdrop_ui;
pub mod view;

use winit::event::MouseButton;
use winit::keyboard::{Key, NamedKey};

use crate::assets::csf_file::CsfFile;
use crate::rules::locomotor_type::SpeedType;
use crate::rules::object_type::ObjectCategory;
use crate::rules::ruleset::RuleSet;
use crate::sim::ai_doctrine::{
    AiBuildMode, AiDoctrineState, AiProdSpeed, AiProfileSet, AiScriptProfile, AiSpawnAllegiance,
    MAX_AI_TACTICAL_BEACONS, presets_for_side_in_set,
};
use crate::sim::armory::ARMORY_SLOTS;
use crate::sim::cheats::{
    CheatFlags, MAX_DAMAGE_SCALE, MAX_MONEY_TARGET, MUT_IRON_DURATION_SECS_MAX,
    MUT_IRON_DURATION_SECS_MIN, MUT_IRON_RADIUS_MAX, MUT_IRON_RADIUS_MIN, TrainerAction,
    trainer_superweapon_launchable,
};
use crate::sim::house_state::HouseDifficulty;
use crate::sim::skirmish_cheats::MAX_SPAWN_COUNT;
use crate::util::time::{Duration, Instant};

pub const SPAWN_VISIBLE_ROWS: usize = 7;
pub const SUPER_VISIBLE_ROWS: usize = 6;
/// The panel's fixed logical height fits this many computer rows; the rest are not drawn and the list does not scroll.
pub const AI_VISIBLE_ROWS: usize = 8;
/// The three difficulty buttons left to right. Layout, hit testing and drawing all index this array, so they cannot disagree about which button is which.
pub const AI_DIFFICULTY_ORDER: [HouseDifficulty; 3] = [
    HouseDifficulty::Easy,
    HouseDifficulty::Normal,
    HouseDifficulty::Hard,
];

pub const fn ai_difficulty_label(difficulty: HouseDifficulty) -> &'static str {
    match difficulty {
        HouseDifficulty::Easy => "简单",
        HouseDifficulty::Normal => "中等",
        HouseDifficulty::Hard => "冷酷",
    }
}

const PANEL_LOGICAL_W: f32 = 556.0;
const PANEL_LOGICAL_H: f32 = 620.0;
const BANNER_EXTRA_H: f32 = 30.0;

pub const CONSOLE_ISOLATION_FONT_SCALE: f32 = 0.62;
pub const CONSOLE_ISOLATION_NOTICE_LINES: [&str; 4] = [
    "非原版gamemd.exe/Syringe；与VERA20K/EA/Speeder&Mentalmeisters(https://mentalomega.com)无关",
    "请勿将《心灵终结》或任何Mod的Bug提给MO制作组/VERA20K；请至本仓Issues反馈",
    "NOT gamemd.exe/Syringe; unaffiliated w/ VERA20K, EA & Speeder & Mentalmeisters",
    "Please do not report Mental Omega or mod bugs upstream; report at: https://github.com/Yanami-manba/iron-sandbox/issues",
];
const CHIP_LOGICAL_W: f32 = 108.0;
const CHIP_LOGICAL_H: f32 = 26.0;
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(420);
const INSTANT_WIN_CONFIRM_WINDOW: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CheatPanelTheme {
    #[default]
    Allied,
    Soviet,
    Yuri,
}

impl CheatPanelTheme {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Allied => "盟军指挥控制台 [钢铁沙盒]",
            Self::Soviet => "苏军指挥控制台 [钢铁沙盒]",
            Self::Yuri => "尤里指挥控制台 [钢铁沙盒]",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PanelRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PanelRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub fn inset(self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            (self.w - 2.0 * dx).max(0.0),
            (self.h - 2.0 * dy).max(0.0),
        )
    }
}

/// Curated 1-click iconic 4-side Ares-compatible units/heroes for the Tech Loadout quick-attach grid.
pub const QUICK_TECH_UNITS: [(&str, &str); 12] = [
    ("TANY", "谭雅"),
    ("MTNK", "灰熊坦克"),
    ("MGTK", "幻影坦克"),
    ("SREF", "光棱坦克"),
    ("BFRT", "战斗要塞"),
    ("AEGIS", "神盾巡洋舰"),
    ("APOC", "天启坦克"),
    ("BORIS", "鲍里斯"),
    ("ZEP", "基洛夫空艇"),
    ("YURIX", "尤里 X"),
    ("MIND", "精神控制车"),
    ("DISK", "镭射幽浮"),
];

/// Top-level primary category tabs (Level 1 — fixed 5 wide primary tabs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrimaryTab {
    #[default]
    General,
    TechArmory,
    Mutators,
    HelperAi,
    SpawnSw,
}

impl PrimaryTab {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::TechArmory,
        Self::Mutators,
        Self::HelperAi,
        Self::SpawnSw,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::General => 0,
            Self::TechArmory => 1,
            Self::Mutators => 2,
            Self::HelperAi => 3,
            Self::SpawnSw => 4,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "综合修改",
            Self::TechArmory => "科技军械",
            Self::Mutators => "词条突变",
            Self::HelperAi => "辅助AI",
            Self::SpawnSw => "刷兵超武",
        }
    }

    pub const fn default_sub_tab(self) -> CheatTab {
        match self {
            Self::General => CheatTab::General,
            Self::TechArmory => CheatTab::TechLoadout,
            Self::Mutators => CheatTab::Mutators,
            Self::HelperAi => CheatTab::HelperDeploy,
            Self::SpawnSw => CheatTab::Spawn,
        }
    }

    pub const fn sub_tabs(self) -> &'static [CheatTab] {
        match self {
            Self::General => &[CheatTab::General, CheatTab::AmmoRank, CheatTab::Combat],
            Self::TechArmory => &[CheatTab::TechLoadout, CheatTab::Armory],
            Self::Mutators => &[
                CheatTab::Mutators,
                CheatTab::EnemyMutators,
                CheatTab::EventsRts,
            ],
            Self::HelperAi => &[CheatTab::HelperDeploy, CheatTab::WarDirector, CheatTab::Ai],
            Self::SpawnSw => &[CheatTab::Spawn, CheatTab::Superweapons],
        }
    }

    pub const fn has_sub_tabs(self) -> bool {
        self.sub_tabs().len() > 1
    }
}

/// Active leaf page (Level 2 sub-tab under a [`PrimaryTab`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CheatTab {
    #[default]
    General,
    AmmoRank,
    Combat,
    TechLoadout,
    Armory,
    Mutators,
    EnemyMutators,
    EventsRts,
    HelperDeploy,
    WarDirector,
    Ai,
    Spawn,
    Superweapons,
}

impl CheatTab {
    pub const fn primary(self) -> PrimaryTab {
        match self {
            Self::General | Self::AmmoRank | Self::Combat => PrimaryTab::General,
            Self::TechLoadout | Self::Armory => PrimaryTab::TechArmory,
            Self::Mutators | Self::EnemyMutators | Self::EventsRts => PrimaryTab::Mutators,
            Self::HelperDeploy | Self::WarDirector | Self::Ai => PrimaryTab::HelperAi,
            Self::Spawn | Self::Superweapons => PrimaryTab::SpawnSw,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "经济与建造",
            Self::AmmoRank => "弹药与晋升",
            Self::Combat => "战斗与箱子",
            Self::TechLoadout => "阵营科技配装",
            Self::Armory => "指挥官军械库",
            Self::Mutators => "钢铁长城与词条",
            Self::EnemyMutators => "敌方AI突变",
            Self::EventsRts => "战场事件与编队",
            Self::HelperDeploy => "AI预设与投放",
            Self::WarDirector => "AI策略与脚本",
            Self::Ai => "原版电脑难度",
            Self::Spawn => "刷兵与建筑",
            Self::Superweapons => "超级武器",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpawnFilter {
    #[default]
    All,
    Hero,
    Infantry,
    Vehicle,
    Ship,
    Aircraft,
    Building,
}

impl SpawnFilter {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Hero,
        Self::Infantry,
        Self::Vehicle,
        Self::Ship,
        Self::Aircraft,
        Self::Building,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Hero => "限定英雄",
            Self::Infantry => "步兵",
            Self::Vehicle => "战车",
            Self::Ship => "海军",
            Self::Aircraft => "空军",
            Self::Building => "建筑",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::All => "全",
            Self::Hero => "英",
            Self::Infantry => "步",
            Self::Vehicle => "车",
            Self::Ship => "海",
            Self::Aircraft => "空",
            Self::Building => "建",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpawnFaction {
    #[default]
    All,
    Allied,
    Soviet,
    ThirdSide,
    FourthSide,
    TechNeutral,
}

impl SpawnFaction {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Allied,
        Self::Soviet,
        Self::ThirdSide,
        Self::FourthSide,
        Self::TechNeutral,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Allied => "盟军",
            Self::Soviet => "苏军",
            Self::ThirdSide => "第三阵营",
            Self::FourthSide => "第四阵营",
            Self::TechNeutral => "科技中立",
        }
    }

    pub const fn matches_mask(self, mask: u8) -> bool {
        match self {
            Self::All => true,
            Self::Allied => (mask & (1 << 0)) != 0,
            Self::Soviet => (mask & (1 << 1)) != 0,
            Self::ThirdSide => (mask & (1 << 2)) != 0,
            Self::FourthSide => (mask & (1 << 3)) != 0,
            Self::TechNeutral => (mask & (1 << 4)) != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFieldId {
    MoneyAmount,
    DamageScale,
    SuperSearch,
    SpawnSearch,
    SpawnCount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheatToggle {
    InfiniteMoney,
    InfinitePower,
    InstantBuild,
    BuildAnywhere,
    IgnoreBuildLimit,
    TechAll,
    TechBoost,
    RevealMap,
    Invincible,
    InfiniteOre,
    UntrainableGainXp,
    InfiniteAmmo,
    AirNoReload,
    OvercapVetEnabled,
    SpawnInheritRank,
    ProtectOreAndTechOil,
    GlobalHotkeysEnabled,
    CleanRecordingMode,
    OneHitKill,
    InstantSuperweapons,
    AutoRepairBuildings,
    AutoRepairUnits,
    AutoRepeatProd,
    ChronoFactoryExit,
    BuildOnRuins,
    MutNuclearSurge,
    MutDeathIronCurtain,
    MutAntiMindControl,
    MutPermaIronCurtain,
    MutPermaForceShield,
    MutStealthArmy,
    MutLastStand,
    MutVampiric,
    MutRapidVet,
    MutHeroicAura,
    MutThorns,
    MicroEnabled,
    MicroAutoRetreat,
    MicroHarvesterRescue,
    MicroAutoEngage,
    DirectorCrateDrops,
    DirectorAllyWaves,
    DirectorEnemyWaves,
    ArmyTemplateEnabled,
}

impl CheatToggle {
    pub const CORE_ECONOMY: [Self; 6] = [
        Self::InfinitePower,
        Self::RevealMap,
        Self::BuildAnywhere,
        Self::IgnoreBuildLimit,
        Self::InfiniteOre,
        Self::UntrainableGainXp,
    ];

    pub const MUTATORS: [Self; 11] = [
        Self::MutNuclearSurge,
        Self::MutDeathIronCurtain,
        Self::MutAntiMindControl,
        Self::MutPermaIronCurtain,
        Self::MutPermaForceShield,
        Self::MutStealthArmy,
        Self::MutLastStand,
        Self::MutVampiric,
        Self::MutRapidVet,
        Self::MutHeroicAura,
        Self::MutThorns,
    ];

    pub const MICRO_PILOT: [Self; 4] = [
        Self::MicroEnabled,
        Self::MicroAutoRetreat,
        Self::MicroHarvesterRescue,
        Self::MicroAutoEngage,
    ];

    pub const DIRECTOR_EVENTS: [Self; 3] = [
        Self::DirectorCrateDrops,
        Self::DirectorAllyWaves,
        Self::DirectorEnemyWaves,
    ];

    pub const FAST_BUILD_TOGGLES: [Self; 3] = [
        Self::ChronoFactoryExit,
        Self::AutoRepeatProd,
        Self::BuildOnRuins,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::InfiniteMoney => "无限金钱",
            Self::InfinitePower => "无限电力",
            Self::InstantBuild => "瞬间建造",
            Self::BuildAnywhere => "随处建造",
            Self::IgnoreBuildLimit => "无视建造数量上限",
            Self::TechAll => "解锁全科技",
            Self::TechBoost => "最高科技级",
            Self::RevealMap => "地图全开",
            Self::Invincible => "无敌模式",
            Self::InfiniteOre => "无限矿脉",
            Self::UntrainableGainXp => "允许不可训练单位获取经验",
            Self::InfiniteAmmo => "无限弹药",
            Self::AirNoReload => "空军免返航",
            Self::OvercapVetEnabled => "启用超限晋升 (Lv.5 战神)",
            Self::SpawnInheritRank => "刷出继承出厂军衔 (同步出厂初始等级)",
            Self::ProtectOreAndTechOil => "保护矿脉/油井",
            Self::GlobalHotkeysEnabled => "全局热键",
            Self::CleanRecordingMode => "纯净录屏",
            Self::OneHitKill => "一击必杀",
            Self::InstantSuperweapons => "极速充能",
            Self::AutoRepairBuildings => "建筑自动维修",
            Self::AutoRepairUnits => "部队自动回血",
            Self::AutoRepeatProd => "产线自动循环",
            Self::ChronoFactoryExit => "超时空出厂",
            Self::BuildOnRuins => "废墟可建",
            Self::MutNuclearSurge => "核能狂潮",
            Self::MutDeathIronCurtain => "亡语铁幕",
            Self::MutAntiMindControl => "钢铁防心控",
            Self::MutPermaIronCurtain => "常驻铁幕",
            Self::MutPermaForceShield => "常驻力场护盾",
            Self::MutStealthArmy => "全军隐形",
            Self::MutLastStand => "绝地反击(<30%)",
            Self::MutVampiric => "嗜血吸血(30%)",
            Self::MutRapidVet => "光速三星",
            Self::MutHeroicAura => "英雄光环",
            Self::MutThorns => "荆棘反伤(25%)",
            Self::MicroEnabled => "启用微操副驾",
            Self::MicroAutoRetreat => "残血自动撤修",
            Self::MicroHarvesterRescue => "采矿车遇袭急撤",
            Self::MicroAutoEngage => "空闲自动接敌",
            Self::DirectorCrateDrops => "空投补给(20s)",
            Self::DirectorAllyWaves => "联军增援(45s)",
            Self::DirectorEnemyWaves => "敌军潮汐(40s)",
            Self::ArmyTemplateEnabled => "编队自动补兵",
        }
    }

    pub const fn is_set(self, flags: &CheatFlags) -> bool {
        match self {
            Self::InfiniteMoney => flags.infinite_money,
            Self::InfinitePower => flags.infinite_power,
            Self::InstantBuild => flags.instant_build,
            Self::BuildAnywhere => flags.build_anywhere,
            Self::IgnoreBuildLimit => flags.ignore_build_limit,
            Self::TechAll => flags.tech_all,
            Self::TechBoost => flags.tech_boost,
            Self::RevealMap => flags.reveal_map,
            Self::Invincible => flags.invincible,
            Self::InfiniteOre => flags.infinite_ore,
            Self::UntrainableGainXp => flags.untrainable_gain_xp,
            Self::InfiniteAmmo => flags.infinite_ammo,
            Self::AirNoReload => flags.air_no_reload,
            Self::OvercapVetEnabled => flags.overcap_vet_enabled,
            Self::SpawnInheritRank => flags.spawn_inherit_rank,
            Self::ProtectOreAndTechOil => flags.protect_ore_and_tech_oil,
            Self::GlobalHotkeysEnabled => flags.global_hotkeys_enabled,
            Self::CleanRecordingMode => flags.clean_recording_mode,
            Self::OneHitKill => flags.one_hit_kill,
            Self::InstantSuperweapons => flags.instant_superweapons,
            Self::AutoRepairBuildings => flags.auto_repair_buildings,
            Self::AutoRepairUnits => flags.auto_repair_units,
            Self::AutoRepeatProd => flags.auto_repeat_prod,
            Self::ChronoFactoryExit => flags.chrono_factory_exit,
            Self::BuildOnRuins => flags.build_on_ruins,
            Self::MutNuclearSurge => flags.mut_nuclear_surge,
            Self::MutDeathIronCurtain => flags.mut_death_iron_curtain,
            Self::MutAntiMindControl => flags.mut_anti_mind_control,
            Self::MutPermaIronCurtain => flags.mut_perma_iron_curtain,
            Self::MutPermaForceShield => flags.mut_perma_force_shield,
            Self::MutStealthArmy => flags.mut_stealth_army,
            Self::MutLastStand => flags.mut_last_stand,
            Self::MutVampiric => flags.mut_vampiric,
            Self::MutRapidVet => flags.mut_rapid_vet,
            Self::MutHeroicAura => flags.mut_heroic_aura,
            Self::MutThorns => flags.mut_thorns,
            Self::MicroEnabled => flags.micro_enabled,
            Self::MicroAutoRetreat => flags.micro_auto_retreat,
            Self::MicroHarvesterRescue => flags.micro_harvester_rescue,
            Self::MicroAutoEngage => flags.micro_auto_engage,
            Self::DirectorCrateDrops => flags.director_crate_drops,
            Self::DirectorAllyWaves => flags.director_ally_waves,
            Self::DirectorEnemyWaves => flags.director_enemy_waves,
            Self::ArmyTemplateEnabled => flags.army_template_enabled,
        }
    }

    pub fn flip(self, flags: &mut CheatFlags, money_target: i32) {
        match self {
            Self::InfiniteMoney => {
                flags.infinite_money = !flags.infinite_money;
                if flags.infinite_money {
                    flags.money_target = money_target.clamp(1_000, MAX_MONEY_TARGET);
                }
            }
            Self::InfinitePower => flags.infinite_power = !flags.infinite_power,
            Self::InstantBuild => {
                flags.instant_build = !flags.instant_build;
                flags.build_speed_mode = if flags.instant_build { 4 } else { 0 };
            }
            Self::BuildAnywhere => flags.build_anywhere = !flags.build_anywhere,
            Self::IgnoreBuildLimit => flags.ignore_build_limit = !flags.ignore_build_limit,
            Self::TechAll => flags.tech_all = !flags.tech_all,
            Self::TechBoost => flags.tech_boost = !flags.tech_boost,
            Self::RevealMap => flags.reveal_map = !flags.reveal_map,
            Self::Invincible => flags.invincible = !flags.invincible,
            Self::InfiniteOre => flags.infinite_ore = !flags.infinite_ore,
            Self::UntrainableGainXp => flags.untrainable_gain_xp = !flags.untrainable_gain_xp,
            Self::InfiniteAmmo => flags.infinite_ammo = !flags.infinite_ammo,
            Self::AirNoReload => flags.air_no_reload = !flags.air_no_reload,
            Self::OvercapVetEnabled => flags.overcap_vet_enabled = !flags.overcap_vet_enabled,
            Self::SpawnInheritRank => flags.spawn_inherit_rank = !flags.spawn_inherit_rank,
            Self::ProtectOreAndTechOil => {
                flags.protect_ore_and_tech_oil = !flags.protect_ore_and_tech_oil;
            }
            Self::GlobalHotkeysEnabled => {
                flags.global_hotkeys_enabled = !flags.global_hotkeys_enabled;
            }
            Self::CleanRecordingMode => {
                flags.clean_recording_mode = !flags.clean_recording_mode;
            }
            Self::OneHitKill => flags.one_hit_kill = !flags.one_hit_kill,
            Self::InstantSuperweapons => {
                flags.instant_superweapons = !flags.instant_superweapons;
                flags.sw_player_rate = if flags.instant_superweapons { 5 } else { 1 };
            }
            Self::AutoRepairBuildings => {
                flags.auto_repair_buildings = !flags.auto_repair_buildings;
            }
            Self::AutoRepairUnits => flags.auto_repair_units = !flags.auto_repair_units,
            Self::AutoRepeatProd => flags.auto_repeat_prod = !flags.auto_repeat_prod,
            Self::ChronoFactoryExit => flags.chrono_factory_exit = !flags.chrono_factory_exit,
            Self::BuildOnRuins => flags.build_on_ruins = !flags.build_on_ruins,
            Self::MutNuclearSurge => flags.mut_nuclear_surge = !flags.mut_nuclear_surge,
            Self::MutDeathIronCurtain => {
                flags.mut_death_iron_curtain = !flags.mut_death_iron_curtain;
            }
            Self::MutAntiMindControl => {
                flags.mut_anti_mind_control = !flags.mut_anti_mind_control;
            }
            Self::MutPermaIronCurtain => {
                flags.mut_perma_iron_curtain = !flags.mut_perma_iron_curtain;
                if flags.mut_perma_iron_curtain {
                    flags.mut_perma_force_shield = false;
                }
            }
            Self::MutPermaForceShield => {
                flags.mut_perma_force_shield = !flags.mut_perma_force_shield;
                if flags.mut_perma_force_shield {
                    flags.mut_perma_iron_curtain = false;
                }
            }
            Self::MutStealthArmy => flags.mut_stealth_army = !flags.mut_stealth_army,
            Self::MutLastStand => flags.mut_last_stand = !flags.mut_last_stand,
            Self::MutVampiric => flags.mut_vampiric = !flags.mut_vampiric,
            Self::MutRapidVet => flags.mut_rapid_vet = !flags.mut_rapid_vet,
            Self::MutHeroicAura => flags.mut_heroic_aura = !flags.mut_heroic_aura,
            Self::MutThorns => flags.mut_thorns = !flags.mut_thorns,
            Self::MicroEnabled => {
                flags.micro_enabled = !flags.micro_enabled;
                if flags.micro_enabled
                    && !flags.micro_auto_retreat
                    && !flags.micro_harvester_rescue
                    && !flags.micro_auto_engage
                {
                    flags.micro_auto_retreat = true;
                    flags.micro_harvester_rescue = true;
                }
            }
            Self::MicroAutoRetreat => flags.micro_auto_retreat = !flags.micro_auto_retreat,
            Self::MicroHarvesterRescue => {
                flags.micro_harvester_rescue = !flags.micro_harvester_rescue;
            }
            Self::MicroAutoEngage => flags.micro_auto_engage = !flags.micro_auto_engage,
            Self::DirectorCrateDrops => flags.director_crate_drops = !flags.director_crate_drops,
            Self::DirectorAllyWaves => flags.director_ally_waves = !flags.director_ally_waves,
            Self::DirectorEnemyWaves => flags.director_enemy_waves = !flags.director_enemy_waves,
            Self::ArmyTemplateEnabled => {
                flags.army_template_enabled = !flags.army_template_enabled;
            }
        }
    }
}

pub const fn helper_ai_faction_label(faction: u8) -> &'static str {
    match faction {
        0 => "阵营: 同己方",
        1 => "阵营: 盟军",
        2 => "阵营: 苏军",
        3 => "阵营: 尤里",
        4 => "阵营: 第四阵营",
        5 => "阵营: 随机四阵营",
        _ => "阵营: 同己方",
    }
}

pub const fn mutator_scope_label(scope: u8) -> &'static str {
    match scope {
        0 => "生效: 仅己方",
        1 => "生效: 敌我共享",
        2 => "生效: 仅敌方",
        _ => "生效: 仅己方",
    }
}

pub const fn helper_ai_mode_label(normal_mode: bool) -> &'static str {
    if normal_mode {
        "模式:正常协战"
    } else {
        "模式:凶残暴铺"
    }
}

pub const fn helper_ai_stance_label(stance: u8) -> &'static str {
    match stance {
        0 => "均衡自治",
        1 => "固守协防",
        2 => "全力进攻",
        _ => "均衡自治",
    }
}

pub const fn build_speed_mode_label(mode: u8) -> &'static str {
    match mode {
        0 => "原版 1x",
        1 => "己方 2x",
        2 => "己方 5x",
        3 => "己方 10x",
        4 => "0秒极速",
        _ => "原版 1x",
    }
}

pub const fn build_speed_scope_label(scope: u8) -> &'static str {
    match scope {
        1 => "仅建筑",
        2 => "仅单位",
        _ => "建筑+单位",
    }
}

pub const fn game_speed_mode_label(mode: u8) -> &'static str {
    match mode {
        0 => "0.5x 慢速",
        2 => "2x 加速",
        3 => "4x 极速",
        _ => "1x 原速",
    }
}

pub const fn spawn_regen_mult_label(mode: u8) -> &'static str {
    match mode {
        1 => "2x",
        2 => "4x",
        3 => "8x",
        4 => "秒重生",
        _ => "1x",
    }
}

pub const fn initial_vet_level_label(level: u8) -> &'static str {
    match level {
        1 => "Lv.1老兵",
        2 => "Lv.2精英",
        3 => "Lv.3王牌",
        4 => "Lv.4传奇",
        5 => "Lv.5战神",
        _ => "Lv.0新兵",
    }
}

pub const fn heal_rate_mult_label(mode: u8) -> &'static str {
    match mode {
        1 => "2x",
        2 => "3x",
        3 => "5x",
        4 => "10x",
        _ => "1x",
    }
}

pub const fn sw_player_rate_label(rate: u8) -> &'static str {
    match rate {
        0 => "0.5x",
        2 => "2x",
        3 => "4x",
        4 => "8x",
        5 => "极速",
        _ => "1x",
    }
}

pub const fn sw_ai_rate_label(rate: u8) -> &'static str {
    match rate {
        0 => "禁用",
        1 => "0.5x",
        3 => "2x",
        4 => "4x",
        _ => "1x",
    }
}

pub const fn sw_charge_cap_label(cap: u8) -> &'static str {
    match cap {
        3 => "3发",
        5 => "5发",
        10 => "10发",
        99 => "99发",
        _ => "关闭",
    }
}

pub const fn sw_formation_mode_label(mode: u8) -> &'static str {
    match mode {
        1 => "直线轰炸",
        2 => "矩形覆盖",
        3 => "圆形阵型",
        _ => "自由画笔",
    }
}

pub const AI_INCOME_PRESETS: [u16; 7] = [25, 50, 100, 150, 200, 300, 400];
pub const ROF_PRESETS: [u8; 4] = [10, 5, 2, 1];
pub const SW_CHARGE_CAP_PRESETS: [u8; 5] = [0, 3, 5, 10, 99];
pub const SW_FORMATION_SPACINGS: [u8; 4] = [4, 6, 8, 12];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelButton {
    MoneyAdd,
    MoneySet,
    MoneyQuick50k,
    MoneyQuick500k,
    AiIncomePreset(u16),
    GameSpeedPreset(u8),
    BuildSpeedScope(u8),
    RofMinus,
    RofPlus,
    RofCycle,
    RofPreset(u8),
    SpawnRegenPreset(u8),
    InitialVetPreset(u8),
    HealRatePreset(u8),
    DamageMinus,
    DamagePlus,
    DamagePreset(u16),
    CrateFirepower,
    CrateArmor,
    CrateSpeed,
    CrateTriple,
    HealAll,
    VeteranAll,
    PromoteSelected,
    SuperweaponsReady,
    RevealOnce,
    HealSelected,
    CaptureSelected,
    IronSelected,
    BuffSelectedHp,
    SellSelected,
    TeleportSelectedMap,
    RecallSelectedToBase,
    MutPresetIronWall,
    MutClearAll,
    MutScopeCycle,
    MutIronRadiusMinus,
    MutIronRadiusCycle,
    MutIronRadiusPlus,
    MutIronDurMinus,
    MutIronDurCycle,
    MutIronDurPlus,
    HelperDeployAtBase,
    HelperDeployOnMap,
    HelperDraftArmy,
    HelperAbsorbAll,
    HelperDismissAll,
    HelperAllySwToggle,
    AiSetAllegiance(AiSpawnAllegiance),
    AiSelectSide(i32),
    AiSelectDoctrineSlot(usize),
    AiSetBuildMode(AiBuildMode),
    AiSetProdSpeed(AiProdSpeed),
    AiToggleFighterAa,
    AiToggleUnitCap,
    AiSetScriptProfile(AiScriptProfile),
    AiToggleFighterAaBoost,
    AiBeaconAddGround,
    AiBeaconAddAirStrike,
    AiBeaconAddAir,
    AiBeaconAddDefend,
    AiBeaconRemoveSlot(usize),
    AiBeaconClearAll,
    AiHelperAllOutAttack,
    BuildSpeedPreset(u8),
    DirHelperSwSalvo,
    DirSnapshotTemplate,
    DirClearTemplate,
    DirSelectIdleCombat,
    DirSelectHarvesters,
    ProtectSelectedToggle,
    ProtectClickMap,
    ProtectClearAll,
    RecordCustomAiSquad,
    ClearCustomAiSquad,
    StrategicAirdropSetPlanes(u8),
    StrategicAirdropTogglePlanes,
    StrategicAirdropSetCustomSquad(bool),
    StrategicAirdropToggleCustomSquad,
    StrategicAirdropCameraCenter,
    StrategicAirdropClickMap,
    InstantWinMatch,
    SwPlayerRateCycle,
    SwAllyRateCycle,
    SwEnemyRateCycle,
    SwChargeCapPreset(u8),
    SwFormationMode(u8),
    SwFormationSpacing(u8),
    SuperGrantAll,
    SuperClearGranted,
    SuperSearchClear,
    SuperRow(usize),
    SuperScrollUp,
    SuperScrollDown,
    SuperScrollTrack,
    SuperFireSelected,
    SuperGrantSelected,
    SuperRevokeSelected,
    SpawnSearchClear,
    SpawnFilter(SpawnFilter),
    SpawnFaction(SpawnFaction),
    SpawnRow(usize),
    SpawnScrollUp,
    SpawnScrollDown,
    SpawnScrollTrack,
    SpawnOwnerPrev,
    SpawnOwnerNext,
    SpawnOwnerResetMe,
    SpawnCountPreset(u16),
    SpawnClickMap,
    SpawnAtBase,
    SpawnToggleLoadout,
    TechPresetCycle,
    TechToggleBypassMapLock,
    TechToggleSwFallback,
    TechToggleIgnorePrereq,
    TechClearCustomUnits,
    TechQuickUnitToggle(usize),
    ArmoryToggleSandbox,
    ArmorySelectSide(u8),
    ArmoryCycleSlot(usize),
    ArmoryResetSlot(usize),
    ArmoryTogglePerk(u8),
    EnemyMutToggle(u8),
    EnemyMutClearAll,
    EnemyMutPresetPortals,
    EnemyMutPresetHell,
    CancelSpawn,
    AiDifficulty(usize, HouseDifficulty),
    SaveDefaultConfig,
    LoadSavedProfile,
    ToggleGlobalHotkeys,
    ToggleCleanRecording,
    ToggleMassBattleFastRender,
    ResetAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    CollapsedChip,
    TitleBar,
    CloseButton,
    PrimaryTab(PrimaryTab),
    Tab(CheatTab),
    TextField(TextFieldId),
    Toggle(CheatToggle),
    Button(PanelButton),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnCatalogEntry {
    pub id: String,
    pub display_name: String,
    pub category: SpawnFilter,
    pub faction_mask: u8,
    pub is_hero: bool,
    search_haystack: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnHouseEntry {
    /// Canonical house name in `Simulation::houses()`.
    pub house_key: String,
    /// Player-facing label shown in the "Give to:" selector.
    pub display_name: String,
    /// House colour swatch `[r, g, b]` from the match's `[Colors]` palette.
    pub color_rgb: [u8; 3],
    pub is_local: bool,
}

/// One computer house on the AI tab.
///
/// `house_key` is the canonical key the trainer resolves; `display_name` is for the panel only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiComputerEntry {
    pub house_key: String,
    pub display_name: String,
    pub color_rgb: [u8; 3],
    pub difficulty: HouseDifficulty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuperweaponCatalogEntry {
    pub id: String,
    pub display_name: String,
    search_haystack: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuperweaponStatusEntry {
    pub id: String,
    pub active: bool,
    pub ready: bool,
    pub suspended: bool,
    pub progress_pct: u8,
    pub trainer_granted: bool,
    /// Banked stockpile shots (`超武蓄能库`); rendered as a `×N` badge when > 0.
    pub stored_charges: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheatPanelSnapshot {
    pub theme: CheatPanelTheme,
    pub flags: CheatFlags,
    /// Current `[VERA] MassBattleFastRender=` / live in-game fast mass-battle
    /// render-pass batching toggle state (pure render option, outside `src/sim/`).
    pub mass_battle_fast_render: bool,
    pub credits: i32,
    pub selected_units: usize,
    pub helper_ai_count: usize,
    pub helper_ai_boost_secs: u32,
    pub war_entities: usize,
    pub war_living_ai: usize,
    pub war_warlords: usize,
    pub helper_beacon: Option<(u8, u16, u16)>,
    pub ai_profile_set: AiProfileSet,
    pub ai_doctrine: AiDoctrineState,
    pub army_template_summary: String,
    pub protected_entity_count: usize,
    pub custom_ai_squad_summary: String,
    pub commander_profile: crate::sim::armory::CommanderProfile,
    pub armory_slot_available_counts: [u8; 24],
    pub quick_tech_units: Vec<(String, String)>,
    pub enemy_portal_count: usize,
    pub active_spawn_prompt: Option<String>,
    pub houses: Vec<SpawnHouseEntry>,
    pub superweapons: Vec<SuperweaponStatusEntry>,
    /// Living, non-observer computer houses the AI tab can retune.
    pub ai_computers: Vec<AiComputerEntry>,
    /// Tactical battlefield area in window pixels (used to anchor the collapsed
    /// `[CHEATS]` chip next to the sidebar and default panel placement).
    pub viewport: PanelRect,
    /// Scaled battle-frame bounds in window pixels (used to scale and clamp the
    /// panel clear of zoomed letterbox bars).
    pub frame_bounds: PanelRect,
    /// Full window bounds in window pixels.
    pub window_size: [f32; 2],
    /// Window pixels per logical panel pixel.
    pub scale: f32,
}

impl Default for CheatPanelSnapshot {
    fn default() -> Self {
        Self {
            theme: CheatPanelTheme::Allied,
            flags: CheatFlags::default(),
            mass_battle_fast_render: false,
            credits: 0,
            selected_units: 0,
            helper_ai_count: 0,
            helper_ai_boost_secs: 0,
            war_entities: 0,
            war_living_ai: 0,
            war_warlords: 0,
            helper_beacon: None,
            ai_profile_set: AiProfileSet::default(),
            ai_doctrine: AiDoctrineState::default(),
            army_template_summary: "未锁定编队模板".to_owned(),
            protected_entity_count: 0,
            custom_ai_squad_summary: "未录制AI自定义编队".to_owned(),
            commander_profile: crate::sim::armory::CommanderProfile::default(),
            armory_slot_available_counts: [0; 24],
            quick_tech_units: Vec::new(),
            enemy_portal_count: 0,
            active_spawn_prompt: None,
            houses: Vec::new(),
            superweapons: Vec::new(),
            ai_computers: Vec::new(),
            viewport: PanelRect::new(0.0, 0.0, 800.0, 600.0),
            frame_bounds: PanelRect::new(0.0, 0.0, 800.0, 600.0),
            window_size: [800.0, 600.0],
            scale: 1.0,
        }
    }
}

impl CheatPanelSnapshot {
    pub fn quick_tech_unit_at(&self, idx: usize) -> Option<(&str, &str)> {
        if self.quick_tech_units.is_empty() {
            QUICK_TECH_UNITS.get(idx).copied()
        } else {
            self.quick_tech_units
                .get(idx)
                .map(|(id, name)| (id.as_str(), name.as_str()))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheatPanelAction {
    ToggleFlag {
        toggle: CheatToggle,
        money_target: i32,
    },
    SetDamageScale(u16),
    SetMoneyTarget(i32),
    SetAiIncomePct(u16),
    SetGameSpeedMode(u8),
    SetBuildSpeedScope(u8),
    SetRofScaleTenths(u8),
    SetSpawnRegenMult(u8),
    SetInitialVetLevel(u8),
    SetHealRateMult(u8),
    CycleSwPlayerRate,
    CycleSwAllyRate,
    CycleSwEnemyRate,
    ToggleHelperAllySw,
    SetSwChargeCap(u8),
    SetSwFormationMode(u8),
    SetSwFormationSpacing(u8),
    SaveDefaultConfig,
    LoadSavedProfile,
    ToggleMassBattleFastRender,
    Action(TrainerAction),
    AddCredits(i32),
    SetCredits(i32),
    FireSuperweapon {
        sw_id: String,
    },
    GrantSuperweapon {
        sw_id: String,
    },
    RevokeSuperweapon {
        sw_id: String,
    },
    GrantAllSuperweapons,
    ClearGrantedSuperweapons,
    ArmMapSpawn {
        type_id: String,
        count: u16,
        target_house: Option<String>,
        target_label: Option<String>,
    },
    SpawnAtBase {
        type_id: String,
        count: u16,
        target_house: Option<String>,
        target_label: Option<String>,
    },
    CancelMapSpawn,
    SetAiDifficulty {
        house_key: String,
        difficulty: HouseDifficulty,
    },
    ApplyMutatorPresetIronWall,
    ClearMutators,
    CycleMutatorScope,
    SetMutIronRadius(u8),
    SetMutIronDurationSecs(u16),
    ArmTeleportSelected,
    DeployHelperAiAtBase,
    ArmDeployHelperAiOnMap,
    CycleHelperAiStance,
    DismissAllDynamicAis,
    AiSetAllegiance(AiSpawnAllegiance),
    AiSelectSide(i32),
    AiSelectDoctrine(String),
    AiSetBuildMode(AiBuildMode),
    AiSetProdSpeed(AiProdSpeed),
    AiToggleFighterAa,
    AiToggleUnitCap,
    AiSetScriptProfile(AiScriptProfile),
    AiToggleFighterAaBoost,
    ArmHelperAttackBeacon,
    ArmHelperAirStrike,
    ArmHelperAirBeacon,
    ArmHelperDefendBeacon,
    RemoveTacticalBeacon(u32),
    ClearTacticalBeacons,
    AiHelperAllOutAttack,
    SetBuildSpeedMode(u8),
    TechPresetCycle,
    TechToggleBypassMapLock,
    TechToggleSwFallback,
    TechToggleIgnorePrereq,
    TechToggleCustomUnit(String),
    TechClearCustomUnits,
    ArmoryToggleSandbox,
    ArmoryCycleSlot(String),
    ArmoryResetSlot(String),
    ArmoryTogglePerk(u8),
    EnemyMutToggle(u8),
    EnemyMutClearAll,
    EnemyMutPresetPortals,
    EnemyMutPresetHell,
    ToggleProtectSelected,
    ArmProtectEntityOnMap,
    ClearProtectedEntities,
    RecordCustomAiSquad,
    ClearCustomAiSquad,
    LaunchStrategicAirdropCameraCenter {
        plane_count: u8,
        use_custom_squad: bool,
    },
    ArmStrategicAirdrop {
        plane_count: u8,
        use_custom_squad: bool,
    },
    InstantWinMatch,
    ResetAll,
}

/// Complete geometry of every interactive control for one frame. Both rendering
/// (`view.rs`) and pointer hit-testing read this exact layout so visual bounds
/// and click rects never diverge.
pub struct PanelLayout {
    pub scale: f32,
    pub collapsed_chip: PanelRect,
    pub collapsed_banner: PanelRect,
    pub panel: PanelRect,
    pub title_bar: PanelRect,
    pub credits_meter: PanelRect,
    pub close_btn: PanelRect,
    pub tabs: [(PrimaryTab, PanelRect); 5],
    pub sub_bar: PanelRect,
    pub sub_tabs: [Option<(CheatTab, PanelRect)>; 3],
    pub sub_tab_count: usize,
    // Tech Loadout sub-tab (科技军械 -> 阵营科技配装)
    pub tech_top_group: PanelRect,
    pub tech_top_header: PanelRect,
    pub tech_preset_btn: PanelRect,
    pub tech_clear_custom_btn: PanelRect,
    pub tech_bypass_lock_btn: PanelRect,
    pub tech_sw_fallback_btn: PanelRect,
    pub tech_ignore_prereq_btn: PanelRect,
    pub tech_quick_group: PanelRect,
    pub tech_quick_header: PanelRect,
    pub tech_quick_btns: [PanelRect; 12],
    // Commander Armory 2.0 sub-tab (科技军械 -> 指挥官军械库)
    pub armory_top_group: PanelRect,
    pub armory_top_header: PanelRect,
    pub armory_sandbox_btn: PanelRect,
    pub armory_mode_badge: PanelRect,
    pub armory_side_btns: [PanelRect; 4],
    pub armory_slots_group: PanelRect,
    pub armory_slots_header: PanelRect,
    pub armory_slot_labels: [PanelRect; 6],
    pub armory_slot_cycle_btns: [PanelRect; 6],
    pub armory_slot_reset_btns: [PanelRect; 6],
    pub armory_bottom_group: PanelRect,
    pub armory_bottom_header: PanelRect,
    pub armory_perk_btns: [PanelRect; 4],
    pub armory_stats_box: PanelRect,
    // Enemy AI Mutation 2.0 sub-tab (词条突变 -> 敌方AI突变)
    pub emut_combat_group: PanelRect,
    pub emut_combat_header: PanelRect,
    pub emut_combat_btns: [PanelRect; 6],
    pub emut_bldg_group: PanelRect,
    pub emut_bldg_header: PanelRect,
    pub emut_bldg_btns: [PanelRect; 5],
    pub emut_rp_mult_badge: PanelRect,
    pub emut_preset_group: PanelRect,
    pub emut_preset_header: PanelRect,
    pub emut_clear_btn: PanelRect,
    pub emut_portal_preset_btn: PanelRect,
    pub emut_hell_preset_btn: PanelRect,
    // Sub-tab 1A: 经济与建造 (General)
    pub money_group: PanelRect,
    pub money_group_header: PanelRect,
    pub money_field: PanelRect,
    pub money_add_btn: PanelRect,
    pub money_set_btn: PanelRect,
    pub money_50k_btn: PanelRect,
    pub money_500k_btn: PanelRect,
    pub toggles_group: PanelRect,
    pub toggles_group_header: PanelRect,
    pub general_toggles: [(CheatToggle, PanelRect); 6],
    pub pace_group: PanelRect,
    pub pace_group_header: PanelRect,
    pub ai_income_label: PanelRect,
    pub ai_income_btns: [(u16, PanelRect); 7],
    pub game_speed_label: PanelRect,
    pub game_speed_btns: [(u8, PanelRect); 4],
    pub build_group: PanelRect,
    pub build_group_header: PanelRect,
    pub build_speed_btns: [(u8, PanelRect); 5],
    pub build_scope_label: PanelRect,
    pub build_scope_btns: [(u8, PanelRect); 3],
    pub build_toggles: [(CheatToggle, PanelRect); 3],
    // Sub-tab 1B: 弹药与晋升 (AmmoRank)
    pub ammo_group: PanelRect,
    pub ammo_group_header: PanelRect,
    pub air_no_reload_toggle: PanelRect,
    pub rof_minus_btn: PanelRect,
    pub rof_val_btn: PanelRect,
    pub rof_plus_btn: PanelRect,
    pub rof_preset_label: PanelRect,
    pub rof_preset_btns: [(u8, PanelRect); 4],
    pub spawn_regen_label: PanelRect,
    pub spawn_regen_btns: [(u8, PanelRect); 5],
    pub rank_group: PanelRect,
    pub rank_group_header: PanelRect,
    pub overcap_vet_toggle: PanelRect,
    pub init_vet_label: PanelRect,
    pub init_vet_btns: [(u8, PanelRect); 6],
    pub rank_summary_box: PanelRect,
    pub heal_group: PanelRect,
    pub heal_group_header: PanelRect,
    pub heal_rate_label: PanelRect,
    pub heal_rate_btns: [(u8, PanelRect); 5],
    pub heal_auto_bldg_toggle: PanelRect,
    pub heal_auto_unit_toggle: PanelRect,
    // Sub-tab 1C: 战斗与箱子 (Combat)
    pub damage_group: PanelRect,
    pub damage_group_header: PanelRect,
    pub damage_minus_btn: PanelRect,
    pub damage_field: PanelRect,
    pub damage_plus_btn: PanelRect,
    pub combat_onehit_toggle: PanelRect,
    pub damage_presets: [(u16, PanelRect); 6],
    pub crate_group: PanelRect,
    pub crate_group_header: PanelRect,
    pub crate_fp_btn: PanelRect,
    pub crate_armor_btn: PanelRect,
    pub crate_speed_btn: PanelRect,
    pub crate_triple_btn: PanelRect,
    pub actions_group: PanelRect,
    pub actions_group_header: PanelRect,
    pub heal_all_btn: PanelRect,
    pub superweapons_btn: PanelRect,
    pub veteran_all_btn: PanelRect,
    pub promote_selected_btn: PanelRect,
    pub reveal_once_btn: PanelRect,
    pub heal_selected_btn: PanelRect,
    pub capture_selected_btn: PanelRect,
    pub iron_selected_btn: PanelRect,
    pub buff_selected_hp_btn: PanelRect,
    pub sell_selected_btn: PanelRect,
    pub teleport_selected_btn: PanelRect,
    pub recall_selected_btn: PanelRect,
    pub combat_micro_group: PanelRect,
    pub combat_micro_header: PanelRect,
    pub combat_micro_toggles: [(CheatToggle, PanelRect); 4],
    pub combat_template_toggle_btn: PanelRect,
    pub combat_template_snap_btn: PanelRect,
    pub combat_template_clr_btn: PanelRect,
    pub combat_sel_idle_btn: PanelRect,
    pub combat_sel_harv_btn: PanelRect,
    // Mutators tab
    pub mut_controls_group: PanelRect,
    pub mut_controls_header: PanelRect,
    pub mut_preset_iron_btn: PanelRect,
    pub mut_clear_btn: PanelRect,
    pub mut_scope_btn: PanelRect,
    pub mut_iron_radius_minus_btn: PanelRect,
    pub mut_iron_radius_val_btn: PanelRect,
    pub mut_iron_radius_plus_btn: PanelRect,
    pub mut_iron_dur_minus_btn: PanelRect,
    pub mut_iron_dur_val_btn: PanelRect,
    pub mut_iron_dur_plus_btn: PanelRect,
    pub mut_toggles_group: PanelRect,
    pub mut_toggles_header: PanelRect,
    pub mut_toggles: [(CheatToggle, PanelRect); 11],
    // Helper AI Preset & Deploy Sub-Tab (辅助AI -> AI预设与投放)
    pub ai_preset_group: PanelRect,
    pub ai_preset_header: PanelRect,
    pub ai_allegiance_label: PanelRect,
    pub ai_allegiance_btns: [(AiSpawnAllegiance, PanelRect); 3],
    pub ai_side_label: PanelRect,
    pub ai_side_btns: [(i32, PanelRect); 4],
    pub ai_doctrine_btns: [PanelRect; 10],
    pub ai_deploy_group: PanelRect,
    pub ai_deploy_header: PanelRect,
    pub helper_deploy_map_btn: PanelRect,
    pub helper_deploy_base_btn: PanelRect,
    pub helper_draft_btn: PanelRect,
    pub helper_absorb_btn: PanelRect,
    pub helper_dismiss_btn: PanelRect,
    pub ai_matrix_group: PanelRect,
    pub ai_matrix_header: PanelRect,
    pub ai_build_mode_label: PanelRect,
    pub ai_build_mode_btns: [(AiBuildMode, PanelRect); 2],
    pub ai_prod_speed_label: PanelRect,
    pub ai_prod_speed_btns: [(AiProdSpeed, PanelRect); 4],
    pub helper_protect_ore_toggle: PanelRect,
    pub helper_ally_sw_btn: PanelRect,
    pub ai_fighter_aa_btn: PanelRect,
    pub ai_unit_cap_btn: PanelRect,
    // AI Strategy & Multi-Beacon Sub-Tab (辅助AI -> AI策略与脚本)
    pub ai_script_group: PanelRect,
    pub ai_script_header: PanelRect,
    pub ai_script_btns: [(AiScriptProfile, PanelRect); 5],
    pub ai_fighter_boost_btn: PanelRect,
    pub ai_beacons_group: PanelRect,
    pub ai_beacons_header: PanelRect,
    pub ai_beacon_ground_btn: PanelRect,
    pub ai_beacon_air_strike_btn: PanelRect,
    pub ai_beacon_air_btn: PanelRect,
    pub ai_beacon_defend_btn: PanelRect,
    pub ai_all_out_attack_btn: PanelRect,
    pub dir_sw_salvo_btn: PanelRect,
    pub ai_beacon_clear_btn: PanelRect,
    pub ai_beacon_list_box: PanelRect,
    pub ai_beacon_rows: [PanelRect; MAX_AI_TACTICAL_BEACONS],
    pub ai_beacon_revoke_btns: [PanelRect; MAX_AI_TACTICAL_BEACONS],
    // Battlefield Events & Modern RTS Sub-Tab (词条突变 -> 战场事件与编队)
    pub dir_events_group: PanelRect,
    pub dir_events_header: PanelRect,
    pub dir_event_toggles: [(CheatToggle, PanelRect); 3],
    pub dir_rts_group: PanelRect,
    pub dir_rts_header: PanelRect,
    pub dir_template_toggle: PanelRect,
    pub dir_template_snap_btn: PanelRect,
    pub dir_template_clr_btn: PanelRect,
    pub dir_sel_idle_btn: PanelRect,
    pub dir_sel_harv_btn: PanelRect,
    pub dir_qol_group: PanelRect,
    pub dir_qol_header: PanelRect,
    pub dir_protect_sel_btn: PanelRect,
    pub dir_protect_map_btn: PanelRect,
    pub dir_protect_clr_btn: PanelRect,
    pub dir_ai_squad_rec_btn: PanelRect,
    pub dir_ai_squad_clr_btn: PanelRect,
    pub dir_instant_win_btn: PanelRect,
    pub dir_qol_hint_box: PanelRect,
    pub strategic_airdrop: strategic_airdrop_ui::StrategicAirdropLayout,
    // Superweapons Sub-Tab (刷兵超武 -> 超级武器)
    pub super_controls_group: PanelRect,
    pub super_controls_header: PanelRect,
    pub sw_player_rate_btn: PanelRect,
    pub sw_ally_rate_btn: PanelRect,
    pub sw_enemy_rate_btn: PanelRect,
    pub sw_cap_label: PanelRect,
    pub sw_cap_btns: [(u8, PanelRect); 5],
    pub sw_form_label: PanelRect,
    pub sw_form_btns: [(u8, PanelRect); 4],
    pub sw_spacing_label: PanelRect,
    pub sw_spacing_btns: [(u8, PanelRect); 4],
    pub super_charge_all_btn: PanelRect,
    pub super_grant_all_btn: PanelRect,
    pub super_clear_btn: PanelRect,
    pub super_search_field: PanelRect,
    pub super_search_clear_btn: PanelRect,
    pub super_list_box: PanelRect,
    pub super_rows: [PanelRect; SUPER_VISIBLE_ROWS],
    pub super_scroll_up_btn: PanelRect,
    pub super_scroll_track: PanelRect,
    pub super_scroll_down_btn: PanelRect,
    pub super_fire_btn: PanelRect,
    pub super_grant_btn: PanelRect,
    pub super_revoke_btn: PanelRect,
    // Spawn Sub-Tab (刷兵超武 -> 刷兵与建筑)
    pub spawn_search_field: PanelRect,
    pub spawn_search_clear_btn: PanelRect,
    pub spawn_filters: [(SpawnFilter, PanelRect); 7],
    pub spawn_factions: [(SpawnFaction, PanelRect); 6],
    pub spawn_list_box: PanelRect,
    pub spawn_rows: [PanelRect; SPAWN_VISIBLE_ROWS],
    pub spawn_scroll_up_btn: PanelRect,
    pub spawn_scroll_track: PanelRect,
    pub spawn_scroll_down_btn: PanelRect,
    pub spawn_owner_label: PanelRect,
    pub spawn_owner_prev_btn: PanelRect,
    pub spawn_owner_pill: PanelRect,
    pub spawn_owner_next_btn: PanelRect,
    pub spawn_owner_me_btn: PanelRect,
    pub spawn_count_label: PanelRect,
    pub spawn_count_field: PanelRect,
    pub spawn_count_presets: [(u16, PanelRect); 6],
    pub spawn_inherit_rank_toggle: PanelRect,
    pub spawn_click_map_btn: PanelRect,
    pub spawn_at_base_btn: PanelRect,
    pub spawn_attach_tech_btn: PanelRect,
    // AI tab
    pub ai_group: PanelRect,
    pub ai_group_header: PanelRect,
    /// Name bar of each visible computer row, top to bottom.
    pub ai_rows: [PanelRect; AI_VISIBLE_ROWS],
    /// Difficulty buttons: `[row][index into AI_DIFFICULTY_ORDER]`.
    pub ai_difficulty_btns: [[PanelRect; 3]; AI_VISIBLE_ROWS],
    // Shared overlays/footer (Global Utility Strip + Status Bar)
    pub spawn_banner: PanelRect,
    pub cancel_spawn_btn: PanelRect,
    pub footer: PanelRect,
    pub save_default_btn: PanelRect,
    pub load_saved_btn: PanelRect,
    pub hotkeys_btn: PanelRect,
    pub clean_rec_btn: PanelRect,
    pub fast_render_btn: PanelRect,
    pub reset_btn: PanelRect,
    pub status_box: PanelRect,
    pub disclaimer_rects: [PanelRect; 4],
}

pub struct CheatPanelState {
    data: CheatPanelData,
    view: view::CheatPanelView,
}

pub(super) struct CheatPanelData {
    pub(super) admitted: bool,
    pub(super) open: bool,
    pub(super) tab: CheatTab,
    last_sub_tabs: [CheatTab; 5],
    pos_override: Option<[f32; 2]>,
    chip_pos_override: Option<[f32; 2]>,
    pub(super) dragging: Option<([f32; 2], [f32; 2])>,
    chip_drag_pending: Option<([f32; 2], [f32; 2])>,
    chip_dragging: Option<[f32; 2]>,
    dragging_scrollbar: bool,
    dragging_super_scrollbar: bool,
    pub(super) focused_field: Option<TextFieldId>,
    pub(super) hovered: Option<HitTarget>,
    pub(super) pressed: Option<HitTarget>,
    consumed_buttons: u8,
    pub(super) money_input: String,
    pub(super) damage_input: String,
    pub(super) super_search: String,
    pub(super) super_scroll: usize,
    pub(super) selected_super_id: Option<String>,
    last_super_row_click: Option<(usize, Instant)>,
    pub(super) super_catalog: Vec<SuperweaponCatalogEntry>,
    pub(super) filtered_super_indices: Vec<usize>,
    pub(super) spawn_search: String,
    pub(super) spawn_count_input: String,
    pub(super) spawn_filter: SpawnFilter,
    pub(super) spawn_faction: SpawnFaction,
    pub(super) armory_side: u8,
    pub(super) spawn_scroll: usize,
    pub(super) selected_spawn_id: Option<String>,
    pub(super) selected_spawn_owner: Option<String>,
    last_row_click: Option<(usize, Instant)>,
    last_title_click: Option<Instant>,
    pub(super) instant_win_confirm_until: Option<Instant>,
    pub(super) strategic_airdrop_planes: u8,
    pub(super) strategic_airdrop_use_custom_squad: bool,
    pub(super) catalog: Vec<SpawnCatalogEntry>,
    catalog_rules_hash: Option<u64>,
    pub(super) filtered_indices: Vec<usize>,
    pub(super) snapshot: CheatPanelSnapshot,
    pub(super) status_message: String,
    pub(super) revision: u64,
    pending_actions: Vec<CheatPanelAction>,
    pending_mass_battle_fast_render: Option<bool>,
}

impl Default for CheatPanelState {
    fn default() -> Self {
        Self::new()
    }
}

fn button_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1 << 0,
        MouseButton::Right => 1 << 1,
        MouseButton::Middle => 1 << 2,
        MouseButton::Back => 1 << 3,
        MouseButton::Forward => 1 << 4,
        MouseButton::Other(_) => 1 << 5,
    }
}

impl CheatPanelState {
    pub fn new() -> Self {
        Self {
            data: CheatPanelData::new(),
            view: view::CheatPanelView::new(),
        }
    }

    pub fn admitted(&self) -> bool {
        self.data.admitted
    }

    pub fn is_open(&self) -> bool {
        self.data.is_open()
    }

    pub fn active_tab(&self) -> CheatTab {
        self.data.tab
    }

    pub fn strategic_airdrop_planes(&self) -> u8 {
        strategic_airdrop_ui::normalize_strategic_airdrop_planes(self.data.strategic_airdrop_planes)
    }

    pub fn strategic_airdrop_use_custom_squad(&self) -> bool {
        self.data.strategic_airdrop_use_custom_squad
    }

    pub fn is_typing(&self) -> bool {
        self.data.is_typing()
    }

    pub fn is_dragging(&self) -> bool {
        self.data.is_dragging()
    }

    pub fn revision(&self) -> u64 {
        self.data.revision()
    }

    pub fn queue_action(&mut self, action: CheatPanelAction) {
        self.data.pending_actions.push(action);
        self.data.touch();
    }

    pub fn has_pending_actions(&self) -> bool {
        !self.data.pending_actions.is_empty()
    }

    pub fn take_pending_actions(&mut self) -> Vec<CheatPanelAction> {
        std::mem::take(&mut self.data.pending_actions)
    }

    pub fn set_pending_mass_battle_fast_render(&mut self, enabled: bool) {
        self.data.pending_mass_battle_fast_render = Some(enabled);
        self.data.snapshot.mass_battle_fast_render = enabled;
        self.data.touch();
    }

    pub fn take_pending_mass_battle_fast_render(&mut self) -> Option<bool> {
        self.data.pending_mass_battle_fast_render.take()
    }

    pub fn reset_for_new_match(&mut self) {
        self.data.reset_for_new_match();
        self.view.clear_cache();
    }

    pub fn set_admitted(&mut self, admitted: bool) {
        if self.data.set_admitted(admitted) {
            self.view.clear_cache();
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_open(&mut self, open: bool) {
        self.data.set_open(open);
    }

    pub fn toggle_open(&mut self) -> bool {
        self.data.toggle_open()
    }

    pub fn cancel_gesture(&mut self) {
        self.data.cancel_gesture();
    }

    pub fn set_status(&mut self, message: impl Into<String>) {
        self.data.set_status(message);
    }

    pub fn snapshot(&self) -> &CheatPanelSnapshot {
        &self.data.snapshot
    }

    pub fn sync_snapshot(&mut self, snapshot: CheatPanelSnapshot) {
        self.data.sync_snapshot(snapshot);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync_collapsed_snapshot(
        &mut self,
        theme: CheatPanelTheme,
        flags: CheatFlags,
        active_spawn_prompt: Option<String>,
        viewport: PanelRect,
        frame_bounds: PanelRect,
        window_size: [f32; 2],
        scale: f32,
    ) {
        self.data.sync_collapsed_snapshot(
            theme,
            flags,
            active_spawn_prompt,
            viewport,
            frame_bounds,
            window_size,
            scale,
        );
    }

    pub fn needs_catalog(&self, rules_hash: u64) -> bool {
        self.data.needs_catalog(rules_hash)
    }

    pub fn install_catalog(
        &mut self,
        catalog: Vec<SpawnCatalogEntry>,
        super_catalog: Vec<SuperweaponCatalogEntry>,
        rules_hash: u64,
    ) {
        self.data.install_catalog(catalog, super_catalog, rules_hash);
    }

    #[cfg(test)]
    pub fn ensure_catalog(&mut self, rules: &RuleSet, csf: Option<&CsfFile>) {
        self.data.ensure_catalog(rules, csf);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn layout(&self) -> PanelLayout {
        self.data.layout()
    }

    pub fn contains_point(&self, px: f32, py: f32) -> bool {
        self.data.contains_point(px, py)
    }

    pub fn focused_field_rect(&self) -> Option<PanelRect> {
        self.data.focused_field_rect()
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn focused_field_ime_state(&self) -> Option<(&str, usize, bool)> {
        self.data.focused_field_ime_state()
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn backspace_focused(&mut self) {
        self.data.backspace_focused();
    }

    pub fn pointer_moved(&mut self, px: f32, py: f32) -> bool {
        self.data.pointer_moved(px, py)
    }

    pub fn pointer_button(
        &mut self,
        px: f32,
        py: f32,
        button: MouseButton,
        pressed: bool,
    ) -> (bool, Option<CheatPanelAction>) {
        self.data.pointer_button(px, py, button, pressed)
    }

    pub fn mouse_wheel(&mut self, px: f32, py: f32, lines: f32) -> bool {
        self.data.mouse_wheel(px, py, lines)
    }

    pub fn key_escape(&mut self) -> bool {
        self.data.key_escape()
    }

    pub fn key_press(
        &mut self,
        logical: &Key,
        text: Option<&str>,
        ctrl_or_meta: bool,
    ) -> (bool, Option<CheatPanelAction>) {
        self.data.key_press(logical, text, ctrl_or_meta)
    }

    pub fn insert_text(&mut self, text: &str) -> bool {
        self.data.insert_text(text)
    }
}

impl CheatPanelData {
    fn new() -> Self {
        Self {
            admitted: false,
            open: false,
            tab: CheatTab::General,
            last_sub_tabs: [
                CheatTab::General,
                CheatTab::TechLoadout,
                CheatTab::Mutators,
                CheatTab::HelperDeploy,
                CheatTab::Spawn,
            ],
            pos_override: None,
            chip_pos_override: None,
            dragging: None,
            chip_drag_pending: None,
            chip_dragging: None,
            dragging_scrollbar: false,
            dragging_super_scrollbar: false,
            focused_field: None,
            hovered: None,
            pressed: None,
            consumed_buttons: 0,
            money_input: "50000".to_owned(),
            damage_input: "1".to_owned(),
            super_search: String::new(),
            super_scroll: 0,
            selected_super_id: None,
            last_super_row_click: None,
            super_catalog: Vec::new(),
            filtered_super_indices: Vec::new(),
            spawn_search: String::new(),
            spawn_count_input: "10".to_owned(),
            spawn_filter: SpawnFilter::All,
            spawn_faction: SpawnFaction::All,
            armory_side: 0,
            spawn_scroll: 0,
            selected_spawn_id: None,
            selected_spawn_owner: None,
            last_row_click: None,
            last_title_click: None,
            instant_win_confirm_until: None,
            strategic_airdrop_planes: strategic_airdrop_ui::STRATEGIC_AIRDROP_PLANES_10,
            strategic_airdrop_use_custom_squad: false,
            catalog: Vec::new(),
            catalog_rules_hash: None,
            filtered_indices: Vec::new(),
            snapshot: CheatPanelSnapshot::default(),
            status_message: "按 Ctrl+Alt+C 开关指挥控制台".to_owned(),
            revision: 1,
            pending_actions: Vec::new(),
            pending_mass_battle_fast_render: None,
        }
    }

    fn is_open(&self) -> bool {
        self.admitted && self.open
    }

    fn is_typing(&self) -> bool {
        self.is_open() && self.focused_field.is_some()
    }

    pub(super) fn is_dragging(&self) -> bool {
        self.admitted
            && (self.dragging.is_some()
                || self.chip_dragging.is_some()
                || self.dragging_scrollbar
                || self.dragging_super_scrollbar)
    }

    fn revision(&self) -> u64 {
        if self.admitted { self.revision } else { 0 }
    }

    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1).max(1);
    }

    fn blur_focused_field(&mut self) -> bool {
        let Some(prev) = self.focused_field.take() else {
            return false;
        };
        if prev == TextFieldId::DamageScale {
            self.damage_input = self.snapshot.flags.damage_scale.max(1).to_string();
        }
        true
    }

    fn cancel_gesture(&mut self) {
        let changed = self.dragging.take().is_some()
            | self.chip_drag_pending.take().is_some()
            | self.chip_dragging.take().is_some()
            | std::mem::take(&mut self.dragging_scrollbar)
            | std::mem::take(&mut self.dragging_super_scrollbar)
            | self.pressed.take().is_some()
            | (self.consumed_buttons != 0)
            | self.blur_focused_field();
        self.consumed_buttons = 0;
        self.last_title_click = None;
        if changed {
            self.touch();
        }
    }

    fn reset_for_new_match(&mut self) {
        self.admitted = false;
        self.open = false;
        self.tab = CheatTab::General;
        self.last_sub_tabs = [
            CheatTab::General,
            CheatTab::TechLoadout,
            CheatTab::Mutators,
            CheatTab::HelperDeploy,
            CheatTab::Spawn,
        ];
        self.dragging = None;
        self.chip_drag_pending = None;
        self.chip_dragging = None;
        self.dragging_scrollbar = false;
        self.dragging_super_scrollbar = false;
        self.focused_field = None;
        self.hovered = None;
        self.pressed = None;
        self.consumed_buttons = 0;
        self.money_input = "50000".to_owned();
        self.damage_input = "1".to_owned();
        self.super_search.clear();
        self.super_scroll = 0;
        self.selected_super_id = None;
        self.last_super_row_click = None;
        self.super_catalog.clear();
        self.filtered_super_indices.clear();
        self.spawn_search.clear();
        self.spawn_count_input = "10".to_owned();
        self.spawn_filter = SpawnFilter::All;
        self.spawn_faction = SpawnFaction::All;
        self.armory_side = 0;
        self.spawn_scroll = 0;
        self.selected_spawn_owner = None;
        self.last_row_click = None;
        self.last_title_click = None;
        self.instant_win_confirm_until = None;
        self.strategic_airdrop_planes = strategic_airdrop_ui::STRATEGIC_AIRDROP_PLANES_10;
        self.strategic_airdrop_use_custom_squad = false;
        self.catalog.clear();
        self.catalog_rules_hash = None;
        self.filtered_indices.clear();
        self.selected_spawn_id = None;
        self.pending_actions.clear();
        self.snapshot = CheatPanelSnapshot::default();
        self.status_message = "按 Ctrl+Alt+C 开关指挥控制台".to_owned();
        self.touch();
    }

    fn set_admitted(&mut self, admitted: bool) -> bool {
        if self.admitted == admitted {
            if !admitted {
                // Always purge stale queued actions or double-click state even if already unadmitted.
                self.pending_actions.clear();
                self.last_row_click = None;
                self.last_super_row_click = None;
            }
            return false;
        }
        self.admitted = admitted;
        let cleared = !admitted;
        if cleared {
            self.open = false;
            self.dragging = None;
            self.chip_drag_pending = None;
            self.chip_dragging = None;
            self.dragging_scrollbar = false;
            self.dragging_super_scrollbar = false;
            self.blur_focused_field();
            self.hovered = None;
            self.pressed = None;
            self.consumed_buttons = 0;
            self.instant_win_confirm_until = None;
            self.last_row_click = None;
            self.last_super_row_click = None;
            self.pending_actions.clear();
        }
        self.touch();
        cleared
    }

    fn set_open(&mut self, open: bool) {
        if !self.admitted {
            return;
        }
        if self.open != open {
            self.open = open;
            if !open {
                self.blur_focused_field();
                self.dragging = None;
                self.chip_drag_pending = None;
                self.chip_dragging = None;
                self.dragging_scrollbar = false;
                self.dragging_super_scrollbar = false;
                self.pressed = None;
                self.hovered = None;
                self.consumed_buttons = 0;
                self.instant_win_confirm_until = None;
                self.last_row_click = None;
                self.last_super_row_click = None;
            }
            self.touch();
        }
    }

    fn toggle_open(&mut self) -> bool {
        if !self.admitted {
            return false;
        }
        let next = !self.open;
        self.set_open(next);
        next
    }

    pub(super) fn instant_win_confirm_armed(&self) -> bool {
        self.instant_win_confirm_until
            .is_some_and(|until| Instant::now() <= until)
    }

    fn set_status(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self.status_message != message {
            self.status_message = message;
            self.touch();
        }
    }

    fn sync_snapshot(&mut self, snapshot: CheatPanelSnapshot) {
        let damage_changed = self.snapshot.flags.damage_scale != snapshot.flags.damage_scale;
        if self.snapshot != snapshot {
            self.snapshot = snapshot;
            if damage_changed && self.focused_field != Some(TextFieldId::DamageScale) {
                self.damage_input = self.snapshot.flags.damage_scale.max(1).to_string();
            }
            if let Some(selected) = self.selected_spawn_owner.as_deref()
                && !self
                    .snapshot
                    .houses
                    .iter()
                    .any(|h| h.house_key.eq_ignore_ascii_case(selected))
            {
                self.selected_spawn_owner = None;
            }
            self.touch();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_collapsed_snapshot(
        &mut self,
        theme: CheatPanelTheme,
        flags: CheatFlags,
        active_spawn_prompt: Option<String>,
        viewport: PanelRect,
        frame_bounds: PanelRect,
        window_size: [f32; 2],
        scale: f32,
    ) {
        let damage_changed = self.snapshot.flags.damage_scale != flags.damage_scale;
        let changed = self.snapshot.theme != theme
            || self.snapshot.flags != flags
            || self.snapshot.active_spawn_prompt != active_spawn_prompt
            || self.snapshot.viewport != viewport
            || self.snapshot.frame_bounds != frame_bounds
            || self.snapshot.window_size != window_size
            || self.snapshot.scale != scale;
        if changed {
            self.snapshot.theme = theme;
            self.snapshot.flags = flags;
            self.snapshot.active_spawn_prompt = active_spawn_prompt;
            self.snapshot.viewport = viewport;
            self.snapshot.frame_bounds = frame_bounds;
            self.snapshot.window_size = window_size;
            self.snapshot.scale = scale;
            if damage_changed && self.focused_field != Some(TextFieldId::DamageScale) {
                self.damage_input = self.snapshot.flags.damage_scale.max(1).to_string();
            }
            self.touch();
        }
    }

    fn needs_catalog(&self, rules_hash: u64) -> bool {
        self.catalog_rules_hash != Some(rules_hash)
    }

    fn install_catalog(
        &mut self,
        catalog: Vec<SpawnCatalogEntry>,
        super_catalog: Vec<SuperweaponCatalogEntry>,
        rules_hash: u64,
    ) {
        self.catalog = catalog;
        self.super_catalog = super_catalog;
        self.catalog_rules_hash = Some(rules_hash);
        self.last_row_click = None;
        self.last_super_row_click = None;
        self.rebuild_filtered_spawn();
        self.rebuild_filtered_super();
        self.touch();
    }

    #[cfg(test)]
    fn ensure_catalog(&mut self, rules: &RuleSet, csf: Option<&CsfFile>) {
        let hash = rules.simulation_config_hash();
        if !self.needs_catalog(hash) {
            return;
        }
        self.install_catalog(
            build_spawn_catalog(rules, csf),
            build_superweapon_catalog(rules, csf),
            hash,
        );
    }

    pub(super) fn active_toggle_count(&self) -> usize {
        let f = self.snapshot.flags;
        usize::from(f.infinite_power)
            + usize::from(f.instant_build)
            + usize::from(f.damage_scale > 1)
            + usize::from(f.reveal_map)
            + usize::from(f.build_anywhere)
            + usize::from(f.ignore_build_limit)
            + usize::from(f.game_speed_mode != 1)
            + usize::from(f.air_no_reload)
            + usize::from(f.effective_rof_scale_tenths() < 10)
            + usize::from(f.spawn_regen_mult > 0)
            + usize::from(f.overcap_vet_enabled)
            + usize::from(f.initial_vet_level > 0)
            + usize::from(f.heal_rate_mult > 0)
            + usize::from(f.spawn_inherit_rank)
            + usize::from(f.sw_player_rate != 1 || f.instant_superweapons)
            + usize::from(f.sw_ally_rate != 2)
            + usize::from(f.sw_enemy_rate != 2)
            + usize::from(f.sw_charge_cap > 0)
            + usize::from(f.ai_income_pct.is_some())
            + usize::from(f.one_hit_kill)
            + usize::from(f.auto_repair_buildings)
            + usize::from(f.auto_repair_units)
            + usize::from(f.auto_repeat_prod)
            + usize::from(f.build_speed_mode > 0 && !f.instant_build)
            + usize::from(f.chrono_factory_exit)
            + usize::from(f.build_on_ruins)
            + usize::from(f.director_crate_drops)
            + usize::from(f.director_ally_waves)
            + usize::from(f.director_enemy_waves)
            + usize::from(f.army_template_enabled)
            + usize::from(f.mut_nuclear_surge)
            + usize::from(f.mut_death_iron_curtain)
            + usize::from(f.mut_anti_mind_control)
            + usize::from(f.mut_perma_iron_curtain)
            + usize::from(f.mut_perma_force_shield)
            + usize::from(f.mut_stealth_army)
            + usize::from(f.mut_last_stand)
            + usize::from(f.mut_vampiric)
            + usize::from(f.mut_rapid_vet)
            + usize::from(f.mut_heroic_aura)
            + usize::from(f.mut_thorns)
            + usize::from(f.micro_enabled)
    }

    pub(super) fn active_spawn_owner(&self) -> Option<&SpawnHouseEntry> {
        if let Some(selected) = self.selected_spawn_owner.as_deref()
            && let Some(entry) = self
                .snapshot
                .houses
                .iter()
                .find(|h| h.house_key.eq_ignore_ascii_case(selected))
        {
            return Some(entry);
        }
        self.snapshot.houses.iter().find(|h| h.is_local)
    }

    fn spawn_target_house_and_label(&self) -> (Option<String>, Option<String>) {
        match self.active_spawn_owner() {
            Some(entry) if !entry.is_local => (
                Some(entry.house_key.clone()),
                Some(entry.display_name.clone()),
            ),
            _ => (None, None),
        }
    }

    fn step_spawn_owner(&mut self, delta: isize) {
        let len = self.snapshot.houses.len();
        if len <= 1 {
            return;
        }
        let current_idx = self
            .selected_spawn_owner
            .as_deref()
            .and_then(|sel| {
                self.snapshot
                    .houses
                    .iter()
                    .position(|h| h.house_key.eq_ignore_ascii_case(sel))
            })
            .or_else(|| self.snapshot.houses.iter().position(|h| h.is_local))
            .unwrap_or(0);
        let next_idx = ((current_idx as isize + delta).rem_euclid(len as isize)) as usize;
        let next = &self.snapshot.houses[next_idx];
        self.selected_spawn_owner = if next.is_local {
            None
        } else {
            Some(next.house_key.clone())
        };
    }

    fn parsed_money_add(&self) -> i32 {
        self.money_input
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|&v| v > 0)
            .unwrap_or(50_000)
            .clamp(1, MAX_MONEY_TARGET)
    }

    fn parsed_money_set(&self) -> i32 {
        self.money_input
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|&v| v >= 0)
            .unwrap_or(50_000)
            .clamp(0, MAX_MONEY_TARGET)
    }

    fn parsed_damage_scale(&self) -> u16 {
        self.damage_input
            .trim()
            .parse::<u16>()
            .unwrap_or(1)
            .clamp(1, MAX_DAMAGE_SCALE)
    }

    pub(super) fn parsed_spawn_count(&self) -> u16 {
        self.spawn_count_input
            .trim()
            .parse::<u16>()
            .unwrap_or(10)
            .clamp(1, MAX_SPAWN_COUNT)
    }

    pub(super) fn resolved_spawn_id(&self) -> Option<&str> {
        if let Some(selected) = self.selected_spawn_id.as_deref()
            && self
                .filtered_indices
                .iter()
                .any(|&idx| self.catalog[idx].id.eq_ignore_ascii_case(selected))
        {
            return Some(selected);
        }
        if let Some(&first) = self.filtered_indices.first() {
            return Some(self.catalog[first].id.as_str());
        }
        let typed = self.spawn_search.trim();
        if !typed.is_empty() {
            if let Some(exact) = self
                .catalog
                .iter()
                .find(|entry| entry.id.eq_ignore_ascii_case(typed))
            {
                return Some(exact.id.as_str());
            }
            return Some(typed);
        }
        None
    }

    fn rebuild_filtered_spawn(&mut self) {
        let query = self.spawn_search.trim().to_ascii_lowercase();
        let filter = self.spawn_filter;
        let faction = self.spawn_faction;
        self.filtered_indices.clear();
        for (idx, entry) in self.catalog.iter().enumerate() {
            let matches_cat = match filter {
                SpawnFilter::All => true,
                SpawnFilter::Hero => entry.is_hero,
                other => entry.category == other,
            };
            if !matches_cat {
                continue;
            }
            if !faction.matches_mask(entry.faction_mask) {
                continue;
            }
            if !query.is_empty() && !entry.search_haystack.contains(&query) {
                continue;
            }
            self.filtered_indices.push(idx);
        }
        let max_scroll = self
            .filtered_indices
            .len()
            .saturating_sub(SPAWN_VISIBLE_ROWS);
        self.spawn_scroll = self.spawn_scroll.min(max_scroll);
        let exact_filtered = (!query.is_empty())
            .then(|| {
                self.filtered_indices
                    .iter()
                    .copied()
                    .find(|&i| self.catalog[i].id.eq_ignore_ascii_case(&query))
            })
            .flatten();
        if let Some(exact_idx) = exact_filtered {
            self.selected_spawn_id = Some(self.catalog[exact_idx].id.clone());
        } else if self.selected_spawn_id.as_deref().is_none_or(|sel| {
            !self
                .filtered_indices
                .iter()
                .any(|&i| self.catalog[i].id.eq_ignore_ascii_case(sel))
        }) {
            self.selected_spawn_id = self
                .filtered_indices
                .first()
                .map(|&i| self.catalog[i].id.clone());
        }
    }

    fn scroll_to_track_y(&mut self, py: f32) {
        let max_scroll = self
            .filtered_indices
            .len()
            .saturating_sub(SPAWN_VISIBLE_ROWS);
        if max_scroll == 0 {
            return;
        }
        let track = self.layout().spawn_scroll_track;
        if track.h <= 1.0 {
            return;
        }
        let frac = ((py - track.y) / track.h).clamp(0.0, 1.0);
        let next = (frac * max_scroll as f32).round() as usize;
        let next = next.min(max_scroll);
        if next != self.spawn_scroll {
            self.spawn_scroll = next;
            self.touch();
        }
    }

    pub(super) fn resolved_super_entry(&self) -> Option<&SuperweaponCatalogEntry> {
        if let Some(selected) = self.selected_super_id.as_deref()
            && let Some(&idx) = self
                .filtered_super_indices
                .iter()
                .find(|&&i| self.super_catalog[i].id.eq_ignore_ascii_case(selected))
        {
            return Some(&self.super_catalog[idx]);
        }
        if let Some(&first) = self.filtered_super_indices.first() {
            return Some(&self.super_catalog[first]);
        }
        let typed = self.super_search.trim();
        if !typed.is_empty() {
            return self
                .super_catalog
                .iter()
                .find(|entry| entry.id.eq_ignore_ascii_case(typed));
        }
        None
    }

    pub(super) fn super_status(&self, id: &str) -> Option<&SuperweaponStatusEntry> {
        self.snapshot
            .superweapons
            .iter()
            .find(|entry| entry.id.eq_ignore_ascii_case(id))
    }

    fn rebuild_filtered_super(&mut self) {
        let query = self.super_search.trim().to_ascii_lowercase();
        self.filtered_super_indices.clear();
        for (idx, entry) in self.super_catalog.iter().enumerate() {
            if !query.is_empty() && !entry.search_haystack.contains(&query) {
                continue;
            }
            self.filtered_super_indices.push(idx);
        }
        let max_scroll = self
            .filtered_super_indices
            .len()
            .saturating_sub(SUPER_VISIBLE_ROWS);
        self.super_scroll = self.super_scroll.min(max_scroll);
        let exact_filtered = (!query.is_empty())
            .then(|| {
                self.filtered_super_indices
                    .iter()
                    .copied()
                    .find(|&i| self.super_catalog[i].id.eq_ignore_ascii_case(&query))
            })
            .flatten();
        if let Some(exact_idx) = exact_filtered {
            self.selected_super_id = Some(self.super_catalog[exact_idx].id.clone());
        } else if self.selected_super_id.as_deref().is_none_or(|sel| {
            !self
                .filtered_super_indices
                .iter()
                .any(|&i| self.super_catalog[i].id.eq_ignore_ascii_case(sel))
        }) {
            self.selected_super_id = self
                .filtered_super_indices
                .first()
                .map(|&i| self.super_catalog[i].id.clone());
        }
    }

    fn scroll_super_to_track_y(&mut self, py: f32) {
        let max_scroll = self
            .filtered_super_indices
            .len()
            .saturating_sub(SUPER_VISIBLE_ROWS);
        if max_scroll == 0 {
            return;
        }
        let track = self.layout().super_scroll_track;
        if track.h <= 1.0 {
            return;
        }
        let frac = ((py - track.y) / track.h).clamp(0.0, 1.0);
        let next = (frac * max_scroll as f32).round() as usize;
        let next = next.min(max_scroll);
        if next != self.super_scroll {
            self.super_scroll = next;
            self.touch();
        }
    }

    fn fire_selected_superweapon(&self) -> Option<CheatPanelAction> {
        let entry = self.resolved_super_entry()?;
        Some(CheatPanelAction::FireSuperweapon {
            sw_id: entry.id.clone(),
        })
    }

    fn layout_metrics(&self) -> (PanelRect, f32, f32) {
        let vp = self.snapshot.viewport;
        let win_w = self.snapshot.window_size[0].max(vp.right()).max(320.0);
        let win_h = self.snapshot.window_size[1].max(vp.bottom()).max(240.0);
        let bounds = if self.snapshot.frame_bounds.w > 0.0 && self.snapshot.frame_bounds.h > 0.0 {
            self.snapshot.frame_bounds
        } else {
            PanelRect::new(0.0, 0.0, win_w, win_h)
        };
        let logical_h = PANEL_LOGICAL_H
            + if self.snapshot.active_spawn_prompt.is_some() {
                BANNER_EXTRA_H
            } else {
                0.0
            };
        let margin = 8.0;
        let avail_w = (bounds.w - 2.0 * margin).max(200.0);
        let avail_h = (bounds.h - 2.0 * margin).max(200.0);
        let requested_s = self.snapshot.scale.clamp(0.75, 2.25);
        let max_fit_s = (avail_w / PANEL_LOGICAL_W).min(avail_h / logical_h);
        let s = requested_s.min(max_fit_s).max(0.5);
        (bounds, s, logical_h)
    }

    fn clamp_chip_pos(&self, raw: [f32; 2]) -> [f32; 2] {
        let (bounds, s, _) = self.layout_metrics();
        let chip_w = CHIP_LOGICAL_W * s;
        let chip_h = CHIP_LOGICAL_H * s;
        let chip_min_x = bounds.x + 4.0;
        let chip_max_x = (bounds.right() - chip_w - 4.0).max(chip_min_x);
        let chip_min_y = bounds.y + 4.0;
        let chip_max_y = (bounds.bottom() - chip_h - 4.0).max(chip_min_y);
        [
            raw[0].clamp(chip_min_x, chip_max_x),
            raw[1].clamp(chip_min_y, chip_max_y),
        ]
    }

    fn clamp_panel_pos(&self, raw: [f32; 2]) -> [f32; 2] {
        let (bounds, s, logical_h) = self.layout_metrics();
        let panel_w = PANEL_LOGICAL_W * s;
        let panel_h = logical_h * s;
        // Free movement across the entire battle frame (including over
        // the sidebar and partially tucked past left/right/bottom edges)
        // while always keeping a grabbable portion of the title bar on screen.
        let keep_x = (110.0 * s).min(panel_w);
        let keep_y = (36.0 * s).min(panel_h);
        let free_min_x = bounds.x + keep_x - panel_w;
        let free_max_x = bounds.right() - keep_x;
        let free_min_y = bounds.y;
        let free_max_y = (bounds.bottom() - keep_y).max(free_min_y);
        [
            raw[0].clamp(free_min_x, free_max_x),
            raw[1].clamp(free_min_y, free_max_y),
        ]
    }

    pub(super) fn layout(&self) -> PanelLayout {
        let vp = self.snapshot.viewport;
        let (bounds, s, logical_h) = self.layout_metrics();

        let chip_w = CHIP_LOGICAL_W * s;
        let chip_h = CHIP_LOGICAL_H * s;
        let default_chip = self.clamp_chip_pos([vp.right() - chip_w - 8.0 * s, vp.y + 24.0 * s]);
        let [chip_x, chip_y] = self.clamp_chip_pos(self.chip_pos_override.unwrap_or(default_chip));
        let collapsed_chip = PanelRect::new(chip_x, chip_y, chip_w, chip_h);
        let banner_h = 24.0 * s;
        let banner_w = (360.0 * s).min((bounds.w - 8.0).max(40.0));
        let banner_min_x = bounds.x + 4.0;
        let banner_max_x = (bounds.right() - banner_w - 4.0).max(banner_min_x);
        let banner_x = (chip_x + chip_w - banner_w).clamp(banner_min_x, banner_max_x);
        let below_y = chip_y + chip_h + 4.0 * s;
        let banner_y = if below_y + banner_h <= bounds.bottom() - 4.0 {
            below_y
        } else {
            (chip_y - banner_h - 4.0 * s).max(bounds.y + 4.0)
        };
        let collapsed_banner = PanelRect::new(banner_x, banner_y, banner_w, banner_h);

        let panel_w = PANEL_LOGICAL_W * s;
        let panel_h = logical_h * s;
        let fit_min_x = bounds.x + 4.0;
        let fit_max_x = (bounds.right() - panel_w - 4.0).max(fit_min_x);
        let fit_min_y = bounds.y + 4.0;
        let fit_max_y = (bounds.bottom() - panel_h - 4.0).max(fit_min_y);
        let default_x = (vp.right() - panel_w - 10.0 * s).clamp(fit_min_x, fit_max_x);
        let default_y = (vp.y + 10.0 * s).clamp(fit_min_y, fit_max_y);
        let [panel_x, panel_y] = match self.pos_override {
            None => [default_x, default_y],
            Some(raw) => self.clamp_panel_pos(raw),
        };
        let panel = PanelRect::new(panel_x, panel_y, panel_w, panel_h);

        let pad = 12.0 * s;
        let inner_x = panel.x + pad;
        let inner_w = panel.w - 2.0 * pad; // 420 * s

        // Title bar (RA2 command header).
        let title_h = 30.0 * s;
        let title_bar = PanelRect::new(panel.x + 4.0 * s, panel.y + 4.0 * s, panel.w - 8.0 * s, title_h);
        let close_w = 24.0 * s;
        let close_btn = PanelRect::new(
            title_bar.right() - close_w - 4.0 * s,
            title_bar.y + 4.0 * s,
            close_w,
            title_h - 8.0 * s,
        );
        let meter_w = 112.0 * s;
        let credits_meter = PanelRect::new(
            close_btn.x - meter_w - 6.0 * s,
            title_bar.y + 4.0 * s,
            meter_w,
            title_h - 8.0 * s,
        );

        // Level-1 Primary Tabs row (5 wide Chinese categories).
        let tabs_y = title_bar.bottom() + 4.0 * s;
        let tab_h = 26.0 * s;
        let tab_gap = 4.0 * s;
        let tab_w = (inner_w - 4.0 * tab_gap) / 5.0;
        let tabs = std::array::from_fn(|i| {
            (
                PrimaryTab::ALL[i],
                PanelRect::new(
                    inner_x + i as f32 * (tab_w + tab_gap),
                    tabs_y,
                    tab_w,
                    tab_h,
                ),
            )
        });

        // Level-2 Sub-Tabs bar (shown under all 5 multi-page primary categories).
        let active_primary = self.tab.primary();
        let sub_slice = active_primary.sub_tabs();
        let has_sub = active_primary.has_sub_tabs();
        let sub_bar_y = tabs_y + tab_h + 4.0 * s;
        let sub_bar_h = 24.0 * s;
        let sub_bar = PanelRect::new(inner_x, sub_bar_y, inner_w, sub_bar_h);
        let mut sub_tabs: [Option<(CheatTab, PanelRect)>; 3] = [None; 3];
        let sub_tab_count = if has_sub { sub_slice.len().min(3) } else { 0 };
        if sub_tab_count > 0 {
            let sub_pad = 3.0 * s;
            let sub_gap = 4.0 * s;
            let sub_w =
                (inner_w - 2.0 * sub_pad - (sub_tab_count as f32 - 1.0) * sub_gap)
                    / sub_tab_count as f32;
            for (i, &st) in sub_slice.iter().take(3).enumerate() {
                sub_tabs[i] = Some((
                    st,
                    PanelRect::new(
                        inner_x + sub_pad + i as f32 * (sub_w + sub_gap),
                        sub_bar_y + 2.0 * s,
                        sub_w,
                        sub_bar_h - 4.0 * s,
                    ),
                ));
            }
        }

        // Body origin below Level-2 sub-bar (panel.y + 98 * s).
        let body_y = sub_bar.bottom() + 6.0 * s;
        // Global Utility Strip + CRT Status + 4-Line Bilingual Isolation Notice Footer (footer_h = 116 * s).
        let footer_h = 116.0 * s;
        let footer = PanelRect::new(
            panel.x + 4.0 * s,
            panel.bottom() - footer_h - 4.0 * s,
            panel.w - 8.0 * s,
            footer_h,
        );
        let util_pad = 6.0 * s;
        let util_gap = 4.0 * s;
        let util_row_y = footer.y + 4.0 * s;
        let util_row_h = 23.0 * s;
        let util_inner_w = footer.w - 2.0 * util_pad;
        let util_btn_w = (util_inner_w - 5.0 * util_gap) / 6.0;
        let save_default_btn = PanelRect::new(footer.x + util_pad, util_row_y, util_btn_w, util_row_h);
        let load_saved_btn = PanelRect::new(save_default_btn.right() + util_gap, util_row_y, util_btn_w, util_row_h);
        let hotkeys_btn = PanelRect::new(
            load_saved_btn.right() + util_gap,
            util_row_y,
            util_btn_w,
            util_row_h,
        );
        let clean_rec_btn = PanelRect::new(
            hotkeys_btn.right() + util_gap,
            util_row_y,
            util_btn_w,
            util_row_h,
        );
        let fast_render_btn = PanelRect::new(
            clean_rec_btn.right() + util_gap,
            util_row_y,
            util_btn_w,
            util_row_h,
        );
        let reset_btn = PanelRect::new(
            fast_render_btn.right() + util_gap,
            util_row_y,
            util_btn_w,
            util_row_h,
        );
        let status_box = PanelRect::new(
            footer.x + util_pad,
            util_row_y + util_row_h + 4.0 * s,
            util_inner_w,
            20.0 * s,
        );
        let disclaimer_base_y = status_box.bottom() + 3.0 * s;
        let disclaimer_row_h = 13.5 * s;
        let disclaimer_rects: [PanelRect; 4] = std::array::from_fn(|i| {
            PanelRect::new(
                footer.x + util_pad,
                disclaimer_base_y + i as f32 * (disclaimer_row_h + 0.5 * s),
                util_inner_w,
                disclaimer_row_h,
            )
        });
        let spawn_banner = PanelRect::new(inner_x, footer.y - 30.0 * s, inner_w, 26.0 * s);
        let cancel_w = 64.0 * s;
        let cancel_spawn_btn = PanelRect::new(
            spawn_banner.right() - cancel_w - 4.0 * s,
            spawn_banner.y + 3.0 * s,
            cancel_w,
            spawn_banner.h - 6.0 * s,
        );

        // --- Shared group padding metrics ---
        let g_pad = 8.0 * s;
        let g_inner_x = inner_x + g_pad;
        let g_inner_w = inner_w - 2.0 * g_pad; // 516 * s
        let gap = 6.0 * s;
        let small_gap = 4.0 * s;
        let col_gap = 8.0 * s;
        let col_w = (g_inner_w - col_gap) * 0.5; // 254 * s
        let t3_w = (g_inner_w - 2.0 * gap) / 3.0;

        // =========================================================================
        // Sub-tab 1A: 经济与建造 (CheatTab::General)  [y: 98 .. 492 <= 500]
        // =========================================================================
        let money_group = PanelRect::new(inner_x, body_y, inner_w, 60.0 * s);
        let money_group_header = PanelRect::new(g_inner_x, money_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let m_row_y = money_group.y + 25.0 * s;
        let m_row_h = 27.0 * s;
        let add_w = 64.0 * s;
        let set_w = 54.0 * s;
        let q50_w = 66.0 * s;
        let q500_w = 70.0 * s;
        let money_field_w = g_inner_w - add_w - set_w - q50_w - q500_w - 4.0 * gap;
        let money_field = PanelRect::new(g_inner_x, m_row_y, money_field_w, m_row_h);
        let money_add_btn = PanelRect::new(money_field.right() + gap, m_row_y, add_w, m_row_h);
        let money_set_btn = PanelRect::new(money_add_btn.right() + gap, m_row_y, set_w, m_row_h);
        let money_50k_btn = PanelRect::new(money_set_btn.right() + gap, m_row_y, q50_w, m_row_h);
        let money_500k_btn = PanelRect::new(money_50k_btn.right() + gap, m_row_y, q500_w, m_row_h);

        let toggles_group = PanelRect::new(inner_x, money_group.bottom() + 6.0 * s, inner_w, 98.0 * s);
        let toggles_group_header =
            PanelRect::new(g_inner_x, toggles_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let card_h = 30.0 * s;
        let row_gap = 6.0 * s;
        let grid_y = toggles_group.y + 25.0 * s;
        let general_toggles = std::array::from_fn(|i| {
            let col = i % 3;
            let row = i / 3;
            (
                CheatToggle::CORE_ECONOMY[i],
                PanelRect::new(
                    g_inner_x + col as f32 * (t3_w + gap),
                    grid_y + row as f32 * (card_h + row_gap),
                    t3_w,
                    card_h,
                ),
            )
        });

        let pace_group = PanelRect::new(inner_x, toggles_group.bottom() + 6.0 * s, inner_w, 86.0 * s);
        let pace_group_header =
            PanelRect::new(g_inner_x, pace_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let pace_lbl_w = 72.0 * s;
        let pace_r0_y = pace_group.y + 25.0 * s;
        let pace_r1_y = pace_r0_y + 25.0 * s + 5.0 * s;
        let ai_income_label = PanelRect::new(g_inner_x, pace_r0_y, pace_lbl_w, 25.0 * s);
        let aii_x = ai_income_label.right() + small_gap;
        let aii_w = (g_inner_x + g_inner_w - aii_x - 6.0 * small_gap) / 7.0;
        let ai_income_btns: [(u16, PanelRect); 7] = std::array::from_fn(|i| {
            (
                AI_INCOME_PRESETS[i],
                PanelRect::new(aii_x + i as f32 * (aii_w + small_gap), pace_r0_y, aii_w, 25.0 * s),
            )
        });
        let game_speed_label = PanelRect::new(g_inner_x, pace_r1_y, pace_lbl_w, 25.0 * s);
        let gs_x = game_speed_label.right() + small_gap;
        let gs_w = (g_inner_x + g_inner_w - gs_x - 3.0 * small_gap) / 4.0;
        let game_speed_btns: [(u8, PanelRect); 4] = std::array::from_fn(|i| {
            (
                i as u8,
                PanelRect::new(gs_x + i as f32 * (gs_w + small_gap), pace_r1_y, gs_w, 25.0 * s),
            )
        });

        let build_group = PanelRect::new(inner_x, pace_group.bottom() + 6.0 * s, inner_w, 126.0 * s);
        let build_group_header =
            PanelRect::new(g_inner_x, build_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let bs_row0_y = build_group.y + 25.0 * s;
        let bs_btn_h = 27.0 * s;
        let bs_w = (g_inner_w - 4.0 * small_gap) / 5.0;
        let build_speed_btns: [(u8, PanelRect); 5] = std::array::from_fn(|i| {
            (
                i as u8,
                PanelRect::new(g_inner_x + i as f32 * (bs_w + small_gap), bs_row0_y, bs_w, bs_btn_h),
            )
        });
        let bs_row1_y = bs_row0_y + bs_btn_h + 6.0 * s;
        let scope_lbl_w = 78.0 * s;
        let build_scope_label = PanelRect::new(g_inner_x, bs_row1_y, scope_lbl_w, 25.0 * s);
        let sc_x = build_scope_label.right() + small_gap;
        let sc_w = (g_inner_x + g_inner_w - sc_x - 2.0 * small_gap) / 3.0;
        let build_scope_btns: [(u8, PanelRect); 3] = std::array::from_fn(|i| {
            (
                i as u8,
                PanelRect::new(sc_x + i as f32 * (sc_w + small_gap), bs_row1_y, sc_w, 25.0 * s),
            )
        });
        let bs_row2_y = bs_row1_y + 25.0 * s + 6.0 * s;
        let bs_tog_h = 30.0 * s;
        let build_toggles = std::array::from_fn(|i| {
            (
                CheatToggle::FAST_BUILD_TOGGLES[i],
                PanelRect::new(g_inner_x + i as f32 * (t3_w + gap), bs_row2_y, t3_w, bs_tog_h),
            )
        });

        // =========================================================================
        // Sub-tab 1B: 弹药与晋升 (CheatTab::AmmoRank)  [y: 98 .. 492 <= 500]
        // =========================================================================
        let ammo_group = PanelRect::new(inner_x, body_y, inner_w, 128.0 * s);
        let ammo_group_header =
            PanelRect::new(g_inner_x, ammo_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let am_r0_y = ammo_group.y + 25.0 * s;
        let am_r0_h = 28.0 * s;
        let air_w = 196.0 * s;
        let air_no_reload_toggle = PanelRect::new(g_inner_x, am_r0_y, air_w, am_r0_h);
        let rof_x = air_no_reload_toggle.right() + col_gap;
        let rof_total_w = g_inner_x + g_inner_w - rof_x;
        let rof_step_w = 46.0 * s;
        let rof_val_w = rof_total_w - 2.0 * rof_step_w - 2.0 * small_gap;
        let rof_minus_btn = PanelRect::new(rof_x, am_r0_y, rof_step_w, am_r0_h);
        let rof_val_btn = PanelRect::new(rof_minus_btn.right() + small_gap, am_r0_y, rof_val_w, am_r0_h);
        let rof_plus_btn = PanelRect::new(rof_val_btn.right() + small_gap, am_r0_y, rof_step_w, am_r0_h);

        let am_r1_y = am_r0_y + am_r0_h + 6.0 * s;
        let rof_preset_label = PanelRect::new(g_inner_x, am_r1_y, 72.0 * s, 26.0 * s);
        let rp_x = rof_preset_label.right() + small_gap;
        let rp_w = (g_inner_x + g_inner_w - rp_x - 3.0 * small_gap) / 4.0;
        let rof_preset_btns: [(u8, PanelRect); 4] = std::array::from_fn(|i| {
            (
                ROF_PRESETS[i],
                PanelRect::new(rp_x + i as f32 * (rp_w + small_gap), am_r1_y, rp_w, 26.0 * s),
            )
        });

        let am_r2_y = am_r1_y + 26.0 * s + 6.0 * s;
        let spawn_regen_label = PanelRect::new(g_inner_x, am_r2_y, 96.0 * s, 26.0 * s);
        let sr_x = spawn_regen_label.right() + small_gap;
        let sr_w = (g_inner_x + g_inner_w - sr_x - 4.0 * small_gap) / 5.0;
        let spawn_regen_btns: [(u8, PanelRect); 5] = std::array::from_fn(|i| {
            (
                i as u8,
                PanelRect::new(sr_x + i as f32 * (sr_w + small_gap), am_r2_y, sr_w, 26.0 * s),
            )
        });

        let rank_group = PanelRect::new(inner_x, ammo_group.bottom() + 6.0 * s, inner_w, 152.0 * s);
        let rank_group_header =
            PanelRect::new(g_inner_x, rank_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let rk_r0_y = rank_group.y + 24.0 * s;
        let overcap_vet_toggle = PanelRect::new(g_inner_x, rk_r0_y, g_inner_w, 28.0 * s);
        let rk_r1_y = rk_r0_y + 28.0 * s + 5.0 * s;
        let init_vet_label = PanelRect::new(g_inner_x, rk_r1_y, 76.0 * s, 27.0 * s);
        let iv_x = init_vet_label.right() + small_gap;
        let iv_w = (g_inner_x + g_inner_w - iv_x - 5.0 * small_gap) / 6.0;
        let init_vet_btns: [(u8, PanelRect); 6] = std::array::from_fn(|i| {
            (
                i as u8,
                PanelRect::new(iv_x + i as f32 * (iv_w + small_gap), rk_r1_y, iv_w, 27.0 * s),
            )
        });
        let rk_r2_y = rk_r1_y + 27.0 * s + 5.0 * s;
        let rank_summary_box = PanelRect::new(g_inner_x, rk_r2_y, g_inner_w, 56.0 * s);

        let heal_group = PanelRect::new(inner_x, rank_group.bottom() + 6.0 * s, inner_w, 100.0 * s);
        let heal_group_header =
            PanelRect::new(g_inner_x, heal_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let hl_r0_y = heal_group.y + 25.0 * s;
        let heal_rate_label = PanelRect::new(g_inner_x, hl_r0_y, 96.0 * s, 28.0 * s);
        let hr_x = heal_rate_label.right() + small_gap;
        let hr_w = (g_inner_x + g_inner_w - hr_x - 4.0 * small_gap) / 5.0;
        let heal_rate_btns: [(u8, PanelRect); 5] = std::array::from_fn(|i| {
            (
                i as u8,
                PanelRect::new(hr_x + i as f32 * (hr_w + small_gap), hl_r0_y, hr_w, 28.0 * s),
            )
        });
        let hl_r1_y = hl_r0_y + 28.0 * s + 6.0 * s;
        let heal_auto_bldg_toggle = PanelRect::new(g_inner_x, hl_r1_y, col_w, 32.0 * s);
        let heal_auto_unit_toggle =
            PanelRect::new(heal_auto_bldg_toggle.right() + col_gap, hl_r1_y, col_w, 32.0 * s);

        // =========================================================================
        // Sub-tab 1C: 战斗与箱子 (CheatTab::Combat)  [y: 98 .. 492 <= 500]
        // =========================================================================
        let damage_group = PanelRect::new(inner_x, body_y, inner_w, 82.0 * s);
        let damage_group_header = PanelRect::new(g_inner_x, damage_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let d_row_y = damage_group.y + 24.0 * s;
        let d_row_h = 24.0 * s;
        let step_w = 32.0 * s;
        let dmg_field_w = 72.0 * s;
        let damage_minus_btn = PanelRect::new(g_inner_x, d_row_y, step_w, d_row_h);
        let damage_field = PanelRect::new(damage_minus_btn.right() + gap, d_row_y, dmg_field_w, d_row_h);
        let damage_plus_btn = PanelRect::new(damage_field.right() + gap, d_row_y, step_w, d_row_h);
        let onehit_x = damage_plus_btn.right() + 10.0 * s;
        let combat_onehit_toggle = PanelRect::new(
            onehit_x,
            d_row_y,
            (g_inner_x + g_inner_w - onehit_x).max(80.0 * s),
            d_row_h,
        );
        let dp_y = d_row_y + d_row_h + 5.0 * s;
        let dp_h = 23.0 * s;
        let dp_w = (g_inner_w - 5.0 * gap) / 6.0;
        let mut damage_presets = [1_u16, 2, 5, 10, 50, 100].map(|p| (p, PanelRect::default()));
        for (i, (_, rect)) in damage_presets.iter_mut().enumerate() {
            *rect = PanelRect::new(g_inner_x + i as f32 * (dp_w + gap), dp_y, dp_w, dp_h);
        }

        let crate_group = PanelRect::new(inner_x, damage_group.bottom() + 6.0 * s, inner_w, 58.0 * s);
        let crate_group_header =
            PanelRect::new(g_inner_x, crate_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let cr_y = crate_group.y + 25.0 * s;
        let cr_h = 26.0 * s;
        let cr_w = (g_inner_w - 3.0 * small_gap) / 4.0;
        let crate_fp_btn = PanelRect::new(g_inner_x, cr_y, cr_w, cr_h);
        let crate_armor_btn = PanelRect::new(crate_fp_btn.right() + small_gap, cr_y, cr_w, cr_h);
        let crate_speed_btn = PanelRect::new(crate_armor_btn.right() + small_gap, cr_y, cr_w, cr_h);
        let crate_triple_btn = PanelRect::new(crate_speed_btn.right() + small_gap, cr_y, cr_w, cr_h);

        let actions_group = PanelRect::new(inner_x, crate_group.bottom() + 6.0 * s, inner_w, 114.0 * s);
        let actions_group_header =
            PanelRect::new(g_inner_x, actions_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let act_y = actions_group.y + 25.0 * s;
        let act_h = 25.0 * s;
        let act_row_gap = 4.0 * s;
        let act_col_gap = 5.0 * s;
        let act_col_w = (g_inner_w - 3.0 * act_col_gap) / 4.0;
        let act_cell = |col: usize, row: usize| {
            PanelRect::new(
                g_inner_x + col as f32 * (act_col_w + act_col_gap),
                act_y + row as f32 * (act_h + act_row_gap),
                act_col_w,
                act_h,
            )
        };
        let heal_all_btn = act_cell(0, 0);
        let veteran_all_btn = act_cell(1, 0);
        let superweapons_btn = act_cell(2, 0);
        let reveal_once_btn = act_cell(3, 0);
        let heal_selected_btn = act_cell(0, 1);
        let promote_selected_btn = act_cell(1, 1);
        let iron_selected_btn = act_cell(2, 1);
        let buff_selected_hp_btn = act_cell(3, 1);
        let capture_selected_btn = act_cell(0, 2);
        let sell_selected_btn = act_cell(1, 2);
        let teleport_selected_btn = act_cell(2, 2);
        let recall_selected_btn = act_cell(3, 2);

        let combat_micro_group =
            PanelRect::new(inner_x, actions_group.bottom() + 6.0 * s, inner_w, 120.0 * s);
        let combat_micro_header =
            PanelRect::new(g_inner_x, combat_micro_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let cm_y = combat_micro_group.y + 25.0 * s;
        let cm_h = 26.0 * s;
        let cm_gap = 4.0 * s;
        let combat_micro_toggles = std::array::from_fn(|i| {
            let col = i % 2;
            let row = i / 2;
            (
                CheatToggle::MICRO_PILOT[i],
                PanelRect::new(
                    g_inner_x + col as f32 * (col_w + col_gap),
                    cm_y + row as f32 * (cm_h + cm_gap),
                    col_w,
                    cm_h,
                ),
            )
        });
        let cm_r2_y = cm_y + 2.0 * (cm_h + cm_gap);
        let cm_r2_h = 27.0 * s;
        let cm5_w = (g_inner_w - 4.0 * small_gap) / 5.0;
        let combat_template_toggle_btn = PanelRect::new(g_inner_x, cm_r2_y, cm5_w, cm_r2_h);
        let combat_template_snap_btn =
            PanelRect::new(combat_template_toggle_btn.right() + small_gap, cm_r2_y, cm5_w, cm_r2_h);
        let combat_template_clr_btn =
            PanelRect::new(combat_template_snap_btn.right() + small_gap, cm_r2_y, cm5_w, cm_r2_h);
        let combat_sel_idle_btn =
            PanelRect::new(combat_template_clr_btn.right() + small_gap, cm_r2_y, cm5_w, cm_r2_h);
        let combat_sel_harv_btn =
            PanelRect::new(combat_sel_idle_btn.right() + small_gap, cm_r2_y, cm5_w, cm_r2_h);

        // --- Mutators Tab (词条突变 -> 钢铁长城与词条) ---
        let mut_controls_group = PanelRect::new(inner_x, body_y, inner_w, 98.0 * s);
        let mut_controls_header =
            PanelRect::new(g_inner_x, mut_controls_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let mc_y = mut_controls_group.y + 24.0 * s;
        let mc_h = 28.0 * s;
        let mc_w = (g_inner_w - 2.0 * gap) / 3.0;
        let mut_preset_iron_btn = PanelRect::new(g_inner_x, mc_y, mc_w, mc_h);
        let mut_clear_btn = PanelRect::new(mut_preset_iron_btn.right() + gap, mc_y, mc_w, mc_h);
        let mut_scope_btn = PanelRect::new(mut_clear_btn.right() + gap, mc_y, mc_w, mc_h);

        let mc_row1_y = mc_y + mc_h + 6.0 * s;
        let step_btn_w = 30.0 * s;
        let step_gap = 4.0 * s;
        let half_val_w = col_w - 2.0 * step_btn_w - 2.0 * step_gap;
        let mut_iron_radius_minus_btn = PanelRect::new(g_inner_x, mc_row1_y, step_btn_w, mc_h);
        let mut_iron_radius_val_btn = PanelRect::new(
            mut_iron_radius_minus_btn.right() + step_gap,
            mc_row1_y,
            half_val_w,
            mc_h,
        );
        let mut_iron_radius_plus_btn = PanelRect::new(
            mut_iron_radius_val_btn.right() + step_gap,
            mc_row1_y,
            step_btn_w,
            mc_h,
        );
        let dur_x = g_inner_x + col_w + col_gap;
        let mut_iron_dur_minus_btn = PanelRect::new(dur_x, mc_row1_y, step_btn_w, mc_h);
        let mut_iron_dur_val_btn = PanelRect::new(
            mut_iron_dur_minus_btn.right() + step_gap,
            mc_row1_y,
            half_val_w,
            mc_h,
        );
        let mut_iron_dur_plus_btn = PanelRect::new(
            mut_iron_dur_val_btn.right() + step_gap,
            mc_row1_y,
            step_btn_w,
            mc_h,
        );

        let mut_toggles_group =
            PanelRect::new(inner_x, mut_controls_group.bottom() + 6.0 * s, inner_w, 236.0 * s);
        let mut_toggles_header =
            PanelRect::new(g_inner_x, mut_toggles_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let mut_grid_y = mut_toggles_group.y + 25.0 * s;
        let mut_card_h = 29.0 * s;
        let mut_row_gap = 5.0 * s;
        let mut_toggles = std::array::from_fn(|i| {
            let col = i % 2;
            let row = i / 2;
            (
                CheatToggle::MUTATORS[i],
                PanelRect::new(
                    g_inner_x + col as f32 * (col_w + col_gap),
                    mut_grid_y + row as f32 * (mut_card_h + mut_row_gap),
                    col_w,
                    mut_card_h,
                ),
            )
        });

        // --- Tech Loadout Sub-Tab (科技军械 -> 阵营科技配装) ---
        let tech_top_group = PanelRect::new(inner_x, body_y, inner_w, 102.0 * s);
        let tech_top_header =
            PanelRect::new(g_inner_x, tech_top_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let t_r0_y = tech_top_group.y + 26.0 * s;
        let t_r1_y = t_r0_y + 30.0 * s + 7.0 * s;
        let tech_clear_w = 112.0 * s;
        let tech_preset_btn = PanelRect::new(g_inner_x, t_r0_y, g_inner_w - tech_clear_w - gap, 30.0 * s);
        let tech_clear_custom_btn =
            PanelRect::new(tech_preset_btn.right() + gap, t_r0_y, tech_clear_w, 30.0 * s);
        let tech_bypass_lock_btn = PanelRect::new(g_inner_x, t_r1_y, t3_w, 30.0 * s);
        let tech_sw_fallback_btn =
            PanelRect::new(tech_bypass_lock_btn.right() + gap, t_r1_y, t3_w, 30.0 * s);
        let tech_ignore_prereq_btn =
            PanelRect::new(tech_sw_fallback_btn.right() + gap, t_r1_y, t3_w, 30.0 * s);

        let tech_quick_group =
            PanelRect::new(inner_x, tech_top_group.bottom() + 8.0 * s, inner_w, 186.0 * s);
        let tech_quick_header =
            PanelRect::new(g_inner_x, tech_quick_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let tq_y = tech_quick_group.y + 26.0 * s;
        let tq_h = 32.0 * s;
        let tq_gap = 6.0 * s;
        let tech_quick_btns: [PanelRect; 12] = std::array::from_fn(|i| {
            let col = i % 3;
            let row = i / 3;
            PanelRect::new(
                g_inner_x + col as f32 * (t3_w + gap),
                tq_y + row as f32 * (tq_h + tq_gap),
                t3_w,
                tq_h,
            )
        });

        // =========================================================================
        // Commander Armory 2.0 Sub-Tab (科技军械 -> 指挥官军械库)  [y: 98 .. 492]
        // =========================================================================
        let armory_top_group = PanelRect::new(inner_x, body_y, inner_w, 86.0 * s);
        let armory_top_header =
            PanelRect::new(g_inner_x, armory_top_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let at_r0_y = armory_top_group.y + 24.0 * s;
        let at_r0_h = 25.0 * s;
        let armory_sandbox_btn = PanelRect::new(g_inner_x, at_r0_y, 268.0 * s, at_r0_h);
        let armory_mode_badge = PanelRect::new(
            armory_sandbox_btn.right() + gap,
            at_r0_y,
            g_inner_x + g_inner_w - (armory_sandbox_btn.right() + gap),
            at_r0_h,
        );
        let at_r1_y = at_r0_y + at_r0_h + 5.0 * s;
        let as4_w = (g_inner_w - 3.0 * small_gap) / 4.0;
        let armory_side_btns: [PanelRect; 4] = std::array::from_fn(|i| {
            PanelRect::new(g_inner_x + i as f32 * (as4_w + small_gap), at_r1_y, as4_w, 25.0 * s)
        });

        let armory_slots_group =
            PanelRect::new(inner_x, armory_top_group.bottom() + 6.0 * s, inner_w, 194.0 * s);
        let armory_slots_header =
            PanelRect::new(g_inner_x, armory_slots_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let sl_y = armory_slots_group.y + 24.0 * s;
        let sl_h = 25.0 * s;
        let sl_pitch = 27.0 * s;
        let sl_lbl_w = 76.0 * s;
        let sl_rst_w = 50.0 * s;
        let sl_cyc_w = g_inner_w - sl_lbl_w - sl_rst_w - 2.0 * small_gap;
        let armory_slot_labels: [PanelRect; 6] = std::array::from_fn(|i| {
            PanelRect::new(g_inner_x, sl_y + i as f32 * sl_pitch, sl_lbl_w, sl_h)
        });
        let armory_slot_cycle_btns: [PanelRect; 6] = std::array::from_fn(|i| {
            PanelRect::new(
                g_inner_x + sl_lbl_w + small_gap,
                sl_y + i as f32 * sl_pitch,
                sl_cyc_w,
                sl_h,
            )
        });
        let armory_slot_reset_btns: [PanelRect; 6] = std::array::from_fn(|i| {
            PanelRect::new(
                g_inner_x + sl_lbl_w + sl_cyc_w + 2.0 * small_gap,
                sl_y + i as f32 * sl_pitch,
                sl_rst_w,
                sl_h,
            )
        });

        let armory_bottom_group =
            PanelRect::new(inner_x, armory_slots_group.bottom() + 6.0 * s, inner_w, 102.0 * s);
        let armory_bottom_header =
            PanelRect::new(g_inner_x, armory_bottom_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let ab_p_y = armory_bottom_group.y + 24.0 * s;
        let armory_perk_btns: [PanelRect; 4] = std::array::from_fn(|i| {
            PanelRect::new(g_inner_x + i as f32 * (as4_w + small_gap), ab_p_y, as4_w, 24.0 * s)
        });
        let armory_stats_box = PanelRect::new(
            g_inner_x,
            ab_p_y + 24.0 * s + 5.0 * s,
            g_inner_w,
            43.0 * s,
        );

        // =========================================================================
        // Enemy AI Mutation 2.0 Sub-Tab (词条突变 -> 敌方AI突变)  [y: 98 .. 446]
        // =========================================================================
        let emut_combat_group = PanelRect::new(inner_x, body_y, inner_w, 132.0 * s);
        let emut_combat_header =
            PanelRect::new(g_inner_x, emut_combat_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let emc_y = emut_combat_group.y + 24.0 * s;
        let emc_h = 30.0 * s;
        let emc_gap = 5.0 * s;
        let emut_combat_btns: [PanelRect; 6] = std::array::from_fn(|i| {
            let col = i % 2;
            let row = i / 2;
            PanelRect::new(
                g_inner_x + col as f32 * (col_w + col_gap),
                emc_y + row as f32 * (emc_h + emc_gap),
                col_w,
                emc_h,
            )
        });

        let emut_bldg_group =
            PanelRect::new(inner_x, emut_combat_group.bottom() + 8.0 * s, inner_w, 132.0 * s);
        let emut_bldg_header =
            PanelRect::new(g_inner_x, emut_bldg_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let emb_y = emut_bldg_group.y + 24.0 * s;
        let emb_h = 30.0 * s;
        let emut_bldg_btns: [PanelRect; 5] = std::array::from_fn(|i| {
            let col = i % 2;
            let row = i / 2;
            PanelRect::new(
                g_inner_x + col as f32 * (col_w + col_gap),
                emb_y + row as f32 * (emb_h + emc_gap),
                col_w,
                emb_h,
            )
        });
        let emut_rp_mult_badge = PanelRect::new(
            g_inner_x + col_w + col_gap,
            emb_y + 2.0 * (emb_h + emc_gap),
            col_w,
            emb_h,
        );

        let emut_preset_group =
            PanelRect::new(inner_x, emut_bldg_group.bottom() + 8.0 * s, inner_w, 66.0 * s);
        let emut_preset_header =
            PanelRect::new(g_inner_x, emut_preset_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let emp_y = emut_preset_group.y + 26.0 * s;
        let emut_clear_btn = PanelRect::new(g_inner_x, emp_y, t3_w, 30.0 * s);
        let emut_portal_preset_btn =
            PanelRect::new(emut_clear_btn.right() + gap, emp_y, t3_w, 30.0 * s);
        let emut_hell_preset_btn =
            PanelRect::new(emut_portal_preset_btn.right() + gap, emp_y, t3_w, 30.0 * s);

        // =========================================================================
        // Helper AI Preset & Deploy Sub-Tab (辅助AI -> AI预设与投放)  [y: 98 .. 492]
        // =========================================================================
        let ai_preset_group = PanelRect::new(inner_x, body_y, inner_w, 204.0 * s);
        let ai_preset_header =
            PanelRect::new(g_inner_x, ai_preset_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let ap_lbl_w = 64.0 * s;
        let ap_r0_y = ai_preset_group.y + 24.0 * s;
        let ap_r0_h = 24.0 * s;
        let ai_allegiance_label = PanelRect::new(g_inner_x, ap_r0_y, ap_lbl_w, ap_r0_h);
        let al_x = ai_allegiance_label.right() + small_gap;
        let al_w = (g_inner_x + g_inner_w - al_x - 2.0 * small_gap) / 3.0;
        let ai_allegiance_btns: [(AiSpawnAllegiance, PanelRect); 3] = std::array::from_fn(|i| {
            (
                AiSpawnAllegiance::ALL[i],
                PanelRect::new(al_x + i as f32 * (al_w + small_gap), ap_r0_y, al_w, ap_r0_h),
            )
        });

        let ap_r1_y = ap_r0_y + ap_r0_h + 4.0 * s;
        let ai_side_label = PanelRect::new(g_inner_x, ap_r1_y, ap_lbl_w, ap_r0_h);
        let sd_x = ai_side_label.right() + small_gap;
        let sd_w = (g_inner_x + g_inner_w - sd_x - 3.0 * small_gap) / 4.0;
        let ai_side_btns: [(i32, PanelRect); 4] = std::array::from_fn(|i| {
            (
                i as i32,
                PanelRect::new(sd_x + i as f32 * (sd_w + small_gap), ap_r1_y, sd_w, ap_r0_h),
            )
        });

        let ap_grid_y = ap_r1_y + ap_r0_h + 5.0 * s;
        let doc_h = 22.0 * s;
        let doc_gap = 2.0 * s;
        let doc_col_w = (g_inner_w - small_gap) * 0.5;
        let ai_doctrine_btns: [PanelRect; 10] = std::array::from_fn(|idx| {
            let col = idx % 2;
            let row = idx / 2;
            PanelRect::new(
                g_inner_x + col as f32 * (doc_col_w + small_gap),
                ap_grid_y + row as f32 * (doc_h + doc_gap),
                doc_col_w,
                doc_h,
            )
        });

        let ai_deploy_group =
            PanelRect::new(inner_x, ai_preset_group.bottom() + 6.0 * s, inner_w, 60.0 * s);
        let ai_deploy_header =
            PanelRect::new(g_inner_x, ai_deploy_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let dep_y = ai_deploy_group.y + 25.0 * s;
        let dep_h = 28.0 * s;
        let w_map = 114.0 * s;
        let w_base = 104.0 * s;
        let w_draft = 88.0 * s;
        let w_abs = 96.0 * s;
        let w_dis = g_inner_w - w_map - w_base - w_draft - w_abs - 4.0 * small_gap;
        let helper_deploy_map_btn = PanelRect::new(g_inner_x, dep_y, w_map, dep_h);
        let helper_deploy_base_btn =
            PanelRect::new(helper_deploy_map_btn.right() + small_gap, dep_y, w_base, dep_h);
        let helper_draft_btn =
            PanelRect::new(helper_deploy_base_btn.right() + small_gap, dep_y, w_draft, dep_h);
        let helper_absorb_btn =
            PanelRect::new(helper_draft_btn.right() + small_gap, dep_y, w_abs, dep_h);
        let helper_dismiss_btn =
            PanelRect::new(helper_absorb_btn.right() + small_gap, dep_y, w_dis, dep_h);

        let ai_matrix_group =
            PanelRect::new(inner_x, ai_deploy_group.bottom() + 6.0 * s, inner_w, 118.0 * s);
        let ai_matrix_header =
            PanelRect::new(g_inner_x, ai_matrix_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let mx_r0_y = ai_matrix_group.y + 24.0 * s;
        let mx_h = 25.0 * s;
        let ai_build_mode_label = PanelRect::new(g_inner_x, mx_r0_y, ap_lbl_w, mx_h);
        let bm_x = ai_build_mode_label.right() + small_gap;
        let bm_w = (g_inner_x + g_inner_w - bm_x - gap) * 0.5;
        let ai_build_mode_btns: [(AiBuildMode, PanelRect); 2] = std::array::from_fn(|i| {
            (
                AiBuildMode::ALL[i],
                PanelRect::new(bm_x + i as f32 * (bm_w + gap), mx_r0_y, bm_w, mx_h),
            )
        });

        let mx_r1_y = mx_r0_y + mx_h + 5.0 * s;
        let ai_prod_speed_label = PanelRect::new(g_inner_x, mx_r1_y, ap_lbl_w, mx_h);
        let ps_x = ai_prod_speed_label.right() + small_gap;
        let ps_w = (g_inner_x + g_inner_w - ps_x - 3.0 * small_gap) / 4.0;
        let ai_prod_speed_btns: [(AiProdSpeed, PanelRect); 4] = std::array::from_fn(|i| {
            (
                AiProdSpeed::ALL[i],
                PanelRect::new(ps_x + i as f32 * (ps_w + small_gap), mx_r1_y, ps_w, mx_h),
            )
        });

        let mx_r2_y = mx_r1_y + mx_h + 5.0 * s;
        let mx_r2_h = 28.0 * s;
        let t4_w = (g_inner_w - 3.0 * small_gap) / 4.0;
        let helper_protect_ore_toggle = PanelRect::new(g_inner_x, mx_r2_y, t4_w, mx_r2_h);
        let helper_ally_sw_btn =
            PanelRect::new(helper_protect_ore_toggle.right() + small_gap, mx_r2_y, t4_w, mx_r2_h);
        let ai_fighter_aa_btn =
            PanelRect::new(helper_ally_sw_btn.right() + small_gap, mx_r2_y, t4_w, mx_r2_h);
        let ai_unit_cap_btn =
            PanelRect::new(ai_fighter_aa_btn.right() + small_gap, mx_r2_y, t4_w, mx_r2_h);

        // =========================================================================
        // AI Strategy & Multi-Beacon Sub-Tab (辅助AI -> AI策略与脚本)  [y: 98 .. 492]
        // =========================================================================
        let ai_script_group = PanelRect::new(inner_x, body_y, inner_w, 98.0 * s);
        let ai_script_header =
            PanelRect::new(g_inner_x, ai_script_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let sc_r0_y = ai_script_group.y + 25.0 * s;
        let sc_r0_h = 28.0 * s;
        let sc5_w = (g_inner_w - 4.0 * small_gap) / 5.0;
        let ai_script_btns: [(AiScriptProfile, PanelRect); 5] = std::array::from_fn(|i| {
            (
                AiScriptProfile::ALL[i],
                PanelRect::new(g_inner_x + i as f32 * (sc5_w + small_gap), sc_r0_y, sc5_w, sc_r0_h),
            )
        });
        let ai_fighter_boost_btn =
            PanelRect::new(g_inner_x, sc_r0_y + sc_r0_h + 6.0 * s, g_inner_w, 30.0 * s);

        let ai_beacons_group =
            PanelRect::new(inner_x, ai_script_group.bottom() + 8.0 * s, inner_w, 288.0 * s);
        let ai_beacons_header =
            PanelRect::new(g_inner_x, ai_beacons_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let bc_r0_y = ai_beacons_group.y + 25.0 * s;
        let bc_r0_h = 27.0 * s;
        let bw_gnd = 68.0 * s;
        let bw_stk = 92.0 * s;
        let bw_air = 64.0 * s;
        let bw_def = 56.0 * s;
        let bw_aoa = 74.0 * s;
        let bw_sw = 74.0 * s;
        let bw_clr =
            g_inner_w - bw_gnd - bw_stk - bw_air - bw_def - bw_aoa - bw_sw - 6.0 * small_gap;
        let ai_beacon_ground_btn = PanelRect::new(g_inner_x, bc_r0_y, bw_gnd, bc_r0_h);
        let ai_beacon_air_strike_btn =
            PanelRect::new(ai_beacon_ground_btn.right() + small_gap, bc_r0_y, bw_stk, bc_r0_h);
        let ai_beacon_air_btn =
            PanelRect::new(ai_beacon_air_strike_btn.right() + small_gap, bc_r0_y, bw_air, bc_r0_h);
        let ai_beacon_defend_btn =
            PanelRect::new(ai_beacon_air_btn.right() + small_gap, bc_r0_y, bw_def, bc_r0_h);
        let ai_all_out_attack_btn =
            PanelRect::new(ai_beacon_defend_btn.right() + small_gap, bc_r0_y, bw_aoa, bc_r0_h);
        let dir_sw_salvo_btn =
            PanelRect::new(ai_all_out_attack_btn.right() + small_gap, bc_r0_y, bw_sw, bc_r0_h);
        let ai_beacon_clear_btn =
            PanelRect::new(dir_sw_salvo_btn.right() + small_gap, bc_r0_y, bw_clr, bc_r0_h);

        let bc_list_y = bc_r0_y + bc_r0_h + 6.0 * s;
        let ai_beacon_list_box = PanelRect::new(g_inner_x, bc_list_y, g_inner_w, 222.0 * s);
        let bc_row_h = 25.0 * s;
        let bc_row_pitch = 27.0 * s;
        let bc_rev_w = 56.0 * s;
        let bc_inner_x = ai_beacon_list_box.x + 5.0 * s;
        let bc_inner_w = ai_beacon_list_box.w - 10.0 * s;
        let ai_beacon_rows: [PanelRect; MAX_AI_TACTICAL_BEACONS] = std::array::from_fn(|i| {
            PanelRect::new(
                bc_inner_x,
                ai_beacon_list_box.y + 4.0 * s + i as f32 * bc_row_pitch,
                bc_inner_w - bc_rev_w - 6.0 * s,
                bc_row_h,
            )
        });
        let ai_beacon_revoke_btns: [PanelRect; MAX_AI_TACTICAL_BEACONS] = std::array::from_fn(|i| {
            PanelRect::new(
                ai_beacon_rows[i].right() + 6.0 * s,
                ai_beacon_rows[i].y + 1.0 * s,
                bc_rev_w,
                bc_row_h - 2.0 * s,
            )
        });

        let d3_w = (g_inner_w - 2.0 * gap) / 3.0;

        // --- Battlefield Events & Modern RTS Sub-Tab (词条突变 -> 战场事件与编队) ---
        let dir_events_group = PanelRect::new(inner_x, body_y, inner_w, 58.0 * s);
        let dir_events_header =
            PanelRect::new(g_inner_x, dir_events_group.y + 4.0 * s, g_inner_w, 15.0 * s);
        let de_y = dir_events_group.y + 23.0 * s;
        let de_h = 29.0 * s;
        let dir_event_toggles = std::array::from_fn(|i| {
            (
                CheatToggle::DIRECTOR_EVENTS[i],
                PanelRect::new(g_inner_x + i as f32 * (d3_w + gap), de_y, d3_w, de_h),
            )
        });

        let dir_rts_group =
            PanelRect::new(inner_x, dir_events_group.bottom() + 5.0 * s, inner_w, 88.0 * s);
        let dir_rts_header =
            PanelRect::new(g_inner_x, dir_rts_group.y + 4.0 * s, g_inner_w, 15.0 * s);
        let dr0_y = dir_rts_group.y + 23.0 * s;
        let dr1_y = dr0_y + 27.0 * s + 4.0 * s;
        let dir_template_toggle = PanelRect::new(g_inner_x, dr0_y, d3_w, 27.0 * s);
        let dir_template_snap_btn =
            PanelRect::new(dir_template_toggle.right() + gap, dr0_y, d3_w, 27.0 * s);
        let dir_template_clr_btn =
            PanelRect::new(dir_template_snap_btn.right() + gap, dr0_y, d3_w, 27.0 * s);
        let d2_w = (g_inner_w - gap) / 2.0;
        let dir_sel_idle_btn = PanelRect::new(g_inner_x, dr1_y, d2_w, 27.0 * s);
        let dir_sel_harv_btn =
            PanelRect::new(dir_sel_idle_btn.right() + gap, dr1_y, d2_w, 27.0 * s);

        let events_airdrop_top_y = dir_rts_group.bottom() + 5.0 * s;
        let events_airdrop_bottom_y = events_airdrop_top_y + 84.0 * s;

        let dir_qol_group =
            PanelRect::new(inner_x, events_airdrop_bottom_y + 5.0 * s, inner_w, 151.0 * s);
        let dir_qol_header =
            PanelRect::new(g_inner_x, dir_qol_group.y + 4.0 * s, g_inner_w, 15.0 * s);
        let dq0_y = dir_qol_group.y + 23.0 * s;
        let dq_btn_h = 26.0 * s;
        let dq1_y = dq0_y + dq_btn_h + 4.0 * s;
        let dir_protect_sel_btn = PanelRect::new(g_inner_x, dq0_y, d3_w, dq_btn_h);
        let dir_protect_map_btn =
            PanelRect::new(dir_protect_sel_btn.right() + gap, dq0_y, d3_w, dq_btn_h);
        let dir_protect_clr_btn =
            PanelRect::new(dir_protect_map_btn.right() + gap, dq0_y, d3_w, dq_btn_h);
        let dir_ai_squad_rec_btn = PanelRect::new(g_inner_x, dq1_y, d3_w, dq_btn_h);
        let dir_ai_squad_clr_btn =
            PanelRect::new(dir_ai_squad_rec_btn.right() + gap, dq1_y, d3_w, dq_btn_h);
        let dir_instant_win_btn =
            PanelRect::new(dir_ai_squad_clr_btn.right() + gap, dq1_y, d3_w, dq_btn_h);
        let dir_qol_hint_box =
            PanelRect::new(g_inner_x, dq1_y + dq_btn_h + 5.0 * s, g_inner_w, 61.0 * s);

        // =========================================================================
        // Sub-tab 5B: 超级武器 (CheatTab::Superweapons)  [y: 98 .. 482 <= 500]
        // =========================================================================
        let super_controls_group = PanelRect::new(inner_x, body_y, inner_w, 148.0 * s);
        let super_controls_header =
            PanelRect::new(g_inner_x, super_controls_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let sw_r0_y = super_controls_group.y + 24.0 * s;
        let sw_r_h = 26.0 * s;
        let sw_player_rate_btn = PanelRect::new(g_inner_x, sw_r0_y, t3_w, sw_r_h);
        let sw_ally_rate_btn = PanelRect::new(sw_player_rate_btn.right() + gap, sw_r0_y, t3_w, sw_r_h);
        let sw_enemy_rate_btn = PanelRect::new(sw_ally_rate_btn.right() + gap, sw_r0_y, t3_w, sw_r_h);

        let sw_r1_y = sw_r0_y + sw_r_h + 4.0 * s;
        let sw_cap_label = PanelRect::new(g_inner_x, sw_r1_y, 76.0 * s, sw_r_h);
        let swc_x = sw_cap_label.right() + small_gap;
        let swc_w = (g_inner_x + g_inner_w - swc_x - 4.0 * small_gap) / 5.0;
        let sw_cap_btns: [(u8, PanelRect); 5] = std::array::from_fn(|i| {
            (
                SW_CHARGE_CAP_PRESETS[i],
                PanelRect::new(swc_x + i as f32 * (swc_w + small_gap), sw_r1_y, swc_w, sw_r_h),
            )
        });

        let sw_r2_y = sw_r1_y + sw_r_h + 4.0 * s;
        let sw_form_label = PanelRect::new(g_inner_x, sw_r2_y, 84.0 * s, sw_r_h);
        let swf_x = sw_form_label.right() + small_gap;
        let swf_w = (g_inner_x + g_inner_w - swf_x - 3.0 * small_gap) / 4.0;
        let sw_form_btns: [(u8, PanelRect); 4] = std::array::from_fn(|i| {
            (
                i as u8,
                PanelRect::new(swf_x + i as f32 * (swf_w + small_gap), sw_r2_y, swf_w, sw_r_h),
            )
        });

        let sw_r3_y = sw_r2_y + sw_r_h + 4.0 * s;
        let sw_spacing_label = PanelRect::new(g_inner_x, sw_r3_y, 40.0 * s, sw_r_h);
        let sws_x = sw_spacing_label.right() + small_gap;
        let sws_w = 50.0 * s;
        let sw_spacing_btns: [(u8, PanelRect); 4] = std::array::from_fn(|i| {
            (
                SW_FORMATION_SPACINGS[i],
                PanelRect::new(sws_x + i as f32 * (sws_w + small_gap), sw_r3_y, sws_w, sw_r_h),
            )
        });
        let sw_act_x = sw_spacing_btns[3].1.right() + 8.0 * s;
        let sw_act_w = (g_inner_x + g_inner_w - sw_act_x - 2.0 * small_gap) / 3.0;
        let super_charge_all_btn = PanelRect::new(sw_act_x, sw_r3_y, sw_act_w, sw_r_h);
        let super_grant_all_btn =
            PanelRect::new(super_charge_all_btn.right() + small_gap, sw_r3_y, sw_act_w, sw_r_h);
        let super_clear_btn =
            PanelRect::new(super_grant_all_btn.right() + small_gap, sw_r3_y, sw_act_w, sw_r_h);

        let super_search_y = super_controls_group.bottom() + 6.0 * s;
        let search_h = 24.0 * s;
        let clear_w = 54.0 * s;
        let super_search_field =
            PanelRect::new(inner_x, super_search_y, inner_w - clear_w - gap, search_h);
        let super_search_clear_btn =
            PanelRect::new(super_search_field.right() + gap, super_search_y, clear_w, search_h);

        let super_list_y = super_search_field.bottom() + 5.0 * s;
        let super_row_h = 25.0 * s;
        let super_list_h = super_row_h * SUPER_VISIBLE_ROWS as f32 + 6.0 * s;
        let super_list_box = PanelRect::new(inner_x, super_list_y, inner_w, super_list_h);
        let sb_w = 20.0 * s;
        let sb_btn_h = 20.0 * s;
        let super_sb_x = super_list_box.right() - sb_w - 2.0 * s;
        let super_scroll_up_btn =
            PanelRect::new(super_sb_x, super_list_box.y + 2.0 * s, sb_w, sb_btn_h);
        let super_scroll_down_btn = PanelRect::new(
            super_sb_x,
            super_list_box.bottom() - sb_btn_h - 2.0 * s,
            sb_w,
            sb_btn_h,
        );
        let super_scroll_track = PanelRect::new(
            super_sb_x,
            super_scroll_up_btn.bottom() + 2.0 * s,
            sb_w,
            (super_scroll_down_btn.y - super_scroll_up_btn.bottom() - 4.0 * s).max(16.0 * s),
        );
        let super_row_w = (inner_w - sb_w - 7.0 * s).max(60.0);
        let super_rows = std::array::from_fn(|i| {
            PanelRect::new(
                super_list_box.x + 3.0 * s,
                super_list_box.y + 3.0 * s + i as f32 * super_row_h,
                super_row_w,
                super_row_h,
            )
        });

        let super_bar_y = super_list_box.bottom() + 6.0 * s;
        let super_bar_h = 32.0 * s;
        let super_fire_btn = PanelRect::new(inner_x, super_bar_y, 240.0 * s, super_bar_h);
        let super_grant_btn =
            PanelRect::new(super_fire_btn.right() + gap, super_bar_y, 130.0 * s, super_bar_h);
        let super_revoke_btn = PanelRect::new(
            super_grant_btn.right() + gap,
            super_bar_y,
            (inner_x + inner_w - (super_grant_btn.right() + gap)).max(60.0 * s),
            super_bar_h,
        );

        // =========================================================================
        // Sub-tab 5A: 刷兵与建筑 (CheatTab::Spawn)  [y: 98 .. 484 <= 500]
        // =========================================================================
        let spawn_search_field =
            PanelRect::new(inner_x, body_y, inner_w - clear_w - gap, search_h);
        let spawn_search_clear_btn =
            PanelRect::new(spawn_search_field.right() + gap, body_y, clear_w, search_h);

        let filter_y = spawn_search_field.bottom() + 4.0 * s;
        let filter_h = 22.0 * s;
        let filter_gap = 3.0 * s;
        let filter_w = (inner_w - 6.0 * filter_gap) / 7.0;
        let spawn_filters = std::array::from_fn(|i| {
            (
                SpawnFilter::ALL[i],
                PanelRect::new(
                    inner_x + i as f32 * (filter_w + filter_gap),
                    filter_y,
                    filter_w,
                    filter_h,
                ),
            )
        });

        let faction_y = filter_y + filter_h + 4.0 * s;
        let faction_h = 22.0 * s;
        let faction_gap = 4.0 * s;
        let faction_w = (inner_w - 5.0 * faction_gap) / 6.0;
        let spawn_factions = std::array::from_fn(|i| {
            (
                SpawnFaction::ALL[i],
                PanelRect::new(
                    inner_x + i as f32 * (faction_w + faction_gap),
                    faction_y,
                    faction_w,
                    faction_h,
                ),
            )
        });

        let list_y = faction_y + faction_h + 4.0 * s;
        let row_h = 20.0 * s;
        let list_h = row_h * SPAWN_VISIBLE_ROWS as f32 + 5.0 * s;
        let spawn_list_box = PanelRect::new(inner_x, list_y, inner_w, list_h);
        let sb_x = spawn_list_box.right() - sb_w - 2.0 * s;
        let spawn_scroll_up_btn = PanelRect::new(sb_x, spawn_list_box.y + 2.0 * s, sb_w, sb_btn_h);
        let spawn_scroll_down_btn = PanelRect::new(
            sb_x,
            spawn_list_box.bottom() - sb_btn_h - 2.0 * s,
            sb_w,
            sb_btn_h,
        );
        let spawn_scroll_track = PanelRect::new(
            sb_x,
            spawn_scroll_up_btn.bottom() + 2.0 * s,
            sb_w,
            (spawn_scroll_down_btn.y - spawn_scroll_up_btn.bottom() - 4.0 * s).max(16.0 * s),
        );
        let row_w = (inner_w - sb_w - 7.0 * s).max(60.0);
        let spawn_rows = std::array::from_fn(|i| {
            PanelRect::new(
                spawn_list_box.x + 3.0 * s,
                spawn_list_box.y + 2.5 * s + i as f32 * row_h,
                row_w,
                row_h,
            )
        });

        // Give-to / House owner row.
        let owner_y = spawn_list_box.bottom() + 5.0 * s;
        let owner_h = 25.0 * s;
        let spawn_owner_label = PanelRect::new(inner_x, owner_y, 58.0 * s, owner_h);
        let arrow_w = 26.0 * s;
        let me_w = 48.0 * s;
        let spawn_owner_prev_btn = PanelRect::new(spawn_owner_label.right() + small_gap, owner_y, arrow_w, owner_h);
        let pill_w = inner_w - spawn_owner_label.w - 2.0 * arrow_w - me_w - 3.0 * small_gap - gap;
        let spawn_owner_pill = PanelRect::new(spawn_owner_prev_btn.right() + small_gap, owner_y, pill_w, owner_h);
        let spawn_owner_next_btn = PanelRect::new(spawn_owner_pill.right() + small_gap, owner_y, arrow_w, owner_h);
        let spawn_owner_me_btn = PanelRect::new(spawn_owner_next_btn.right() + gap, owner_y, me_w, owner_h);

        // Count row (1..=2000).
        let count_y = owner_y + owner_h + 5.0 * s;
        let count_h = 25.0 * s;
        let spawn_count_label = PanelRect::new(inner_x, count_y, 48.0 * s, count_h);
        let spawn_count_field =
            PanelRect::new(spawn_count_label.right() + small_gap, count_y, 58.0 * s, count_h);
        let cp_x = spawn_count_field.right() + gap;
        let cp_w = ((inner_x + inner_w - cp_x) - 5.0 * small_gap) / 6.0;
        let mut spawn_count_presets =
            [1_u16, 10, 50, 200, 1_000, MAX_SPAWN_COUNT].map(|c| (c, PanelRect::default()));
        for (i, (_, rect)) in spawn_count_presets.iter_mut().enumerate() {
            *rect = PanelRect::new(cp_x + i as f32 * (cp_w + small_gap), count_y, cp_w, count_h);
        }

        // Inherit rank toggle row.
        let inherit_y = count_y + count_h + 5.0 * s;
        let spawn_inherit_rank_toggle = PanelRect::new(inner_x, inherit_y, inner_w, 27.0 * s);

        // Launch buttons row (+ Tech Loadout attach button).
        let spawn_btn_y = inherit_y + 27.0 * s + 5.0 * s;
        let spawn_btn_h = 29.0 * s;
        let attach_w = 104.0 * s;
        let at_base_w = 108.0 * s;
        let spawn_click_map_btn = PanelRect::new(
            inner_x,
            spawn_btn_y,
            inner_w - at_base_w - attach_w - 12.0 * s,
            spawn_btn_h,
        );
        let spawn_at_base_btn =
            PanelRect::new(spawn_click_map_btn.right() + 6.0 * s, spawn_btn_y, at_base_w, spawn_btn_h);
        let spawn_attach_tech_btn =
            PanelRect::new(spawn_at_base_btn.right() + 6.0 * s, spawn_btn_y, attach_w, spawn_btn_h);

        let spawn_airdrop_row_y = spawn_click_map_btn.bottom() + 6.0 * s;
        let strategic_airdrop = strategic_airdrop_ui::StrategicAirdropLayout::compute(
            s,
            inner_x,
            inner_w,
            g_inner_x,
            g_inner_w,
            gap,
            small_gap,
            events_airdrop_top_y,
            spawn_airdrop_row_y,
        );

        // AI tab
        let ai_row_pitch = 26.0 * s;
        let ai_row_h = 24.0 * s;
        let ai_btn_w = 54.0 * s;
        let ai_btn_gap = 4.0 * s;
        let ai_btn_h = 22.0 * s;
        let ai_row_y = body_y + 27.0 * s;
        let ai_buttons_w = 3.0 * ai_btn_w + 2.0 * ai_btn_gap;
        let ai_name_w = (g_inner_w - ai_buttons_w - ai_btn_gap).max(80.0 * s);
        let ai_group = PanelRect::new(
            inner_x,
            body_y,
            inner_w,
            27.0 * s + ai_row_pitch * (AI_VISIBLE_ROWS - 1) as f32 + ai_row_h + 5.0 * s,
        );
        let ai_group_header = PanelRect::new(g_inner_x, ai_group.y + 5.0 * s, g_inner_w, 16.0 * s);
        let ai_rows: [PanelRect; AI_VISIBLE_ROWS] = std::array::from_fn(|i| {
            PanelRect::new(
                g_inner_x,
                ai_row_y + i as f32 * ai_row_pitch,
                ai_name_w,
                ai_row_h,
            )
        });
        let ai_difficulty_btns: [[PanelRect; 3]; AI_VISIBLE_ROWS] = std::array::from_fn(|i| {
            let row_y = ai_row_y + i as f32 * ai_row_pitch;
            let btn_y = row_y + (ai_row_h - ai_btn_h) * 0.5;
            std::array::from_fn(|d| {
                PanelRect::new(
                    g_inner_x + ai_name_w + ai_btn_gap + d as f32 * (ai_btn_w + ai_btn_gap),
                    btn_y,
                    ai_btn_w,
                    ai_btn_h,
                )
            })
        });

        PanelLayout {
            scale: s,
            collapsed_chip,
            collapsed_banner,
            panel,
            title_bar,
            credits_meter,
            close_btn,
            tabs,
            sub_bar,
            sub_tabs,
            sub_tab_count,
            tech_top_group,
            tech_top_header,
            tech_preset_btn,
            tech_clear_custom_btn,
            tech_bypass_lock_btn,
            tech_sw_fallback_btn,
            tech_ignore_prereq_btn,
            tech_quick_group,
            tech_quick_header,
            tech_quick_btns,
            armory_top_group,
            armory_top_header,
            armory_sandbox_btn,
            armory_mode_badge,
            armory_side_btns,
            armory_slots_group,
            armory_slots_header,
            armory_slot_labels,
            armory_slot_cycle_btns,
            armory_slot_reset_btns,
            armory_bottom_group,
            armory_bottom_header,
            armory_perk_btns,
            armory_stats_box,
            emut_combat_group,
            emut_combat_header,
            emut_combat_btns,
            emut_bldg_group,
            emut_bldg_header,
            emut_bldg_btns,
            emut_rp_mult_badge,
            emut_preset_group,
            emut_preset_header,
            emut_clear_btn,
            emut_portal_preset_btn,
            emut_hell_preset_btn,
            money_group,
            money_group_header,
            money_field,
            money_add_btn,
            money_set_btn,
            money_50k_btn,
            money_500k_btn,
            toggles_group,
            toggles_group_header,
            general_toggles,
            pace_group,
            pace_group_header,
            ai_income_label,
            ai_income_btns,
            game_speed_label,
            game_speed_btns,
            build_group,
            build_group_header,
            build_speed_btns,
            build_scope_label,
            build_scope_btns,
            build_toggles,
            ammo_group,
            ammo_group_header,
            air_no_reload_toggle,
            rof_minus_btn,
            rof_val_btn,
            rof_plus_btn,
            rof_preset_label,
            rof_preset_btns,
            spawn_regen_label,
            spawn_regen_btns,
            rank_group,
            rank_group_header,
            overcap_vet_toggle,
            init_vet_label,
            init_vet_btns,
            rank_summary_box,
            heal_group,
            heal_group_header,
            heal_rate_label,
            heal_rate_btns,
            heal_auto_bldg_toggle,
            heal_auto_unit_toggle,
            damage_group,
            damage_group_header,
            damage_minus_btn,
            damage_field,
            damage_plus_btn,
            combat_onehit_toggle,
            damage_presets,
            crate_group,
            crate_group_header,
            crate_fp_btn,
            crate_armor_btn,
            crate_speed_btn,
            crate_triple_btn,
            actions_group,
            actions_group_header,
            heal_all_btn,
            superweapons_btn,
            veteran_all_btn,
            promote_selected_btn,
            reveal_once_btn,
            heal_selected_btn,
            capture_selected_btn,
            iron_selected_btn,
            buff_selected_hp_btn,
            sell_selected_btn,
            teleport_selected_btn,
            recall_selected_btn,
            combat_micro_group,
            combat_micro_header,
            combat_micro_toggles,
            combat_template_toggle_btn,
            combat_template_snap_btn,
            combat_template_clr_btn,
            combat_sel_idle_btn,
            combat_sel_harv_btn,
            mut_controls_group,
            mut_controls_header,
            mut_preset_iron_btn,
            mut_clear_btn,
            mut_scope_btn,
            mut_iron_radius_minus_btn,
            mut_iron_radius_val_btn,
            mut_iron_radius_plus_btn,
            mut_iron_dur_minus_btn,
            mut_iron_dur_val_btn,
            mut_iron_dur_plus_btn,
            mut_toggles_group,
            mut_toggles_header,
            mut_toggles,
            ai_preset_group,
            ai_preset_header,
            ai_allegiance_label,
            ai_allegiance_btns,
            ai_side_label,
            ai_side_btns,
            ai_doctrine_btns,
            ai_deploy_group,
            ai_deploy_header,
            helper_deploy_map_btn,
            helper_deploy_base_btn,
            helper_draft_btn,
            helper_absorb_btn,
            helper_dismiss_btn,
            ai_matrix_group,
            ai_matrix_header,
            ai_build_mode_label,
            ai_build_mode_btns,
            ai_prod_speed_label,
            ai_prod_speed_btns,
            helper_protect_ore_toggle,
            helper_ally_sw_btn,
            ai_fighter_aa_btn,
            ai_unit_cap_btn,
            ai_script_group,
            ai_script_header,
            ai_script_btns,
            ai_fighter_boost_btn,
            ai_beacons_group,
            ai_beacons_header,
            ai_beacon_ground_btn,
            ai_beacon_air_strike_btn,
            ai_beacon_air_btn,
            ai_beacon_defend_btn,
            ai_all_out_attack_btn,
            dir_sw_salvo_btn,
            ai_beacon_clear_btn,
            ai_beacon_list_box,
            ai_beacon_rows,
            ai_beacon_revoke_btns,
            dir_events_group,
            dir_events_header,
            dir_event_toggles,
            dir_rts_group,
            dir_rts_header,
            dir_template_toggle,
            dir_template_snap_btn,
            dir_template_clr_btn,
            dir_sel_idle_btn,
            dir_sel_harv_btn,
            dir_qol_group,
            dir_qol_header,
            dir_protect_sel_btn,
            dir_protect_map_btn,
            dir_protect_clr_btn,
            dir_ai_squad_rec_btn,
            dir_ai_squad_clr_btn,
            dir_instant_win_btn,
            dir_qol_hint_box,
            strategic_airdrop,
            super_controls_group,
            super_controls_header,
            sw_player_rate_btn,
            sw_ally_rate_btn,
            sw_enemy_rate_btn,
            sw_cap_label,
            sw_cap_btns,
            sw_form_label,
            sw_form_btns,
            sw_spacing_label,
            sw_spacing_btns,
            super_charge_all_btn,
            super_grant_all_btn,
            super_clear_btn,
            super_search_field,
            super_search_clear_btn,
            super_list_box,
            super_rows,
            super_scroll_up_btn,
            super_scroll_track,
            super_scroll_down_btn,
            super_fire_btn,
            super_grant_btn,
            super_revoke_btn,
            spawn_search_field,
            spawn_search_clear_btn,
            spawn_filters,
            spawn_factions,
            spawn_list_box,
            spawn_rows,
            spawn_scroll_up_btn,
            spawn_scroll_track,
            spawn_scroll_down_btn,
            spawn_owner_label,
            spawn_owner_prev_btn,
            spawn_owner_pill,
            spawn_owner_next_btn,
            spawn_owner_me_btn,
            spawn_count_label,
            spawn_count_field,
            spawn_count_presets,
            spawn_inherit_rank_toggle,
            spawn_click_map_btn,
            spawn_at_base_btn,
            spawn_attach_tech_btn,
            ai_group,
            ai_group_header,
            ai_rows,
            ai_difficulty_btns,
            spawn_banner,
            cancel_spawn_btn,
            footer,
            save_default_btn,
            load_saved_btn,
            hotkeys_btn,
            clean_rec_btn,
            fast_render_btn,
            reset_btn,
            status_box,
            disclaimer_rects,
        }
    }

    /// Whether window-pixel point `(px, py)` lies on the visible chip or panel.
    fn contains_point(&self, px: f32, py: f32) -> bool {
        if !self.admitted {
            return false;
        }
        if !self.open && self.snapshot.flags.clean_recording_mode {
            return false;
        }
        let layout = self.layout();
        if self.open {
            layout.panel.contains(px, py)
        } else {
            layout.collapsed_chip.contains(px, py)
        }
    }

    fn focused_field_rect(&self) -> Option<PanelRect> {
        if !self.is_typing() {
            return None;
        }
        let layout = self.layout();
        match self.focused_field? {
            TextFieldId::MoneyAmount => {
                (self.tab == CheatTab::General).then_some(layout.money_field)
            }
            TextFieldId::DamageScale => {
                (self.tab == CheatTab::Combat).then_some(layout.damage_field)
            }
            TextFieldId::SuperSearch => {
                (self.tab == CheatTab::Superweapons).then_some(layout.super_search_field)
            }
            TextFieldId::SpawnSearch => {
                (self.tab == CheatTab::Spawn).then_some(layout.spawn_search_field)
            }
            TextFieldId::SpawnCount => {
                (self.tab == CheatTab::Spawn).then_some(layout.spawn_count_field)
            }
        }
    }

    fn focused_field_ime_state(&self) -> Option<(&str, usize, bool)> {
        if !self.is_typing() {
            return None;
        }
        let field = self.focused_field?;
        let text = match field {
            TextFieldId::MoneyAmount => self.money_input.as_str(),
            TextFieldId::DamageScale => self.damage_input.as_str(),
            TextFieldId::SuperSearch => self.super_search.as_str(),
            TextFieldId::SpawnSearch => self.spawn_search.as_str(),
            TextFieldId::SpawnCount => self.spawn_count_input.as_str(),
        };
        let numeric = matches!(
            field,
            TextFieldId::MoneyAmount | TextFieldId::DamageScale | TextFieldId::SpawnCount
        );
        Some((text, text.chars().count(), numeric))
    }

    fn backspace_focused(&mut self) {
        let Some(field) = self.focused_field else {
            return;
        };
        if self.field_mut(field).pop().is_some() {
            if field == TextFieldId::SpawnSearch {
                self.rebuild_filtered_spawn();
            } else if field == TextFieldId::SuperSearch {
                self.rebuild_filtered_super();
            }
            self.touch();
        }
    }

    fn hit_test(&self, px: f32, py: f32) -> Option<HitTarget> {
        if !self.admitted {
            return None;
        }
        let layout = self.layout();
        if !self.open {
            if self.snapshot.flags.clean_recording_mode {
                return None;
            }
            return layout
                .collapsed_chip
                .contains(px, py)
                .then_some(HitTarget::CollapsedChip);
        }
        if !layout.panel.contains(px, py) {
            return None;
        }
        if layout.close_btn.contains(px, py) {
            return Some(HitTarget::CloseButton);
        }
        if layout.title_bar.contains(px, py) {
            return Some(HitTarget::TitleBar);
        }
        for &(primary, rect) in &layout.tabs {
            if rect.contains(px, py) {
                return Some(HitTarget::PrimaryTab(primary));
            }
        }
        for &(sub_tab, rect) in layout.sub_tabs.iter().take(layout.sub_tab_count).flatten() {
            if rect.contains(px, py) {
                return Some(HitTarget::Tab(sub_tab));
            }
        }
        if self.snapshot.active_spawn_prompt.is_some() && layout.cancel_spawn_btn.contains(px, py) {
            return Some(HitTarget::Button(PanelButton::CancelSpawn));
        }
        for (rect, btn) in [
            (layout.save_default_btn, PanelButton::SaveDefaultConfig),
            (layout.load_saved_btn, PanelButton::LoadSavedProfile),
            (layout.hotkeys_btn, PanelButton::ToggleGlobalHotkeys),
            (layout.clean_rec_btn, PanelButton::ToggleCleanRecording),
            (layout.fast_render_btn, PanelButton::ToggleMassBattleFastRender),
            (layout.reset_btn, PanelButton::ResetAll),
        ] {
            if rect.contains(px, py) {
                return Some(HitTarget::Button(btn));
            }
        }
        match self.tab {
            CheatTab::General => {
                if layout.money_field.contains(px, py) {
                    return Some(HitTarget::TextField(TextFieldId::MoneyAmount));
                }
                for (rect, btn) in [
                    (layout.money_add_btn, PanelButton::MoneyAdd),
                    (layout.money_set_btn, PanelButton::MoneySet),
                    (layout.money_50k_btn, PanelButton::MoneyQuick50k),
                    (layout.money_500k_btn, PanelButton::MoneyQuick500k),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
                for &(toggle, rect) in &layout.general_toggles {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Toggle(toggle));
                    }
                }
                for &(pct, rect) in &layout.ai_income_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::AiIncomePreset(pct)));
                    }
                }
                for &(mode, rect) in &layout.game_speed_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::GameSpeedPreset(mode)));
                    }
                }
                for &(mode, rect) in &layout.build_speed_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::BuildSpeedPreset(mode)));
                    }
                }
                for &(scope, rect) in &layout.build_scope_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::BuildSpeedScope(scope)));
                    }
                }
                for &(toggle, rect) in &layout.build_toggles {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Toggle(toggle));
                    }
                }
            }
            CheatTab::AmmoRank => {
                if layout.air_no_reload_toggle.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::AirNoReload));
                }
                for (rect, btn) in [
                    (layout.rof_minus_btn, PanelButton::RofMinus),
                    (layout.rof_val_btn, PanelButton::RofCycle),
                    (layout.rof_plus_btn, PanelButton::RofPlus),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
                for &(tenths, rect) in &layout.rof_preset_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::RofPreset(tenths)));
                    }
                }
                for &(mode, rect) in &layout.spawn_regen_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::SpawnRegenPreset(mode)));
                    }
                }
                if layout.overcap_vet_toggle.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::OvercapVetEnabled));
                }
                for &(lvl, rect) in &layout.init_vet_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::InitialVetPreset(lvl)));
                    }
                }
                for &(mode, rect) in &layout.heal_rate_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::HealRatePreset(mode)));
                    }
                }
                if layout.heal_auto_bldg_toggle.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::AutoRepairBuildings));
                }
                if layout.heal_auto_unit_toggle.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::AutoRepairUnits));
                }
            }
            CheatTab::Combat => {
                if layout.damage_minus_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::DamageMinus));
                }
                if layout.damage_field.contains(px, py) {
                    return Some(HitTarget::TextField(TextFieldId::DamageScale));
                }
                if layout.damage_plus_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::DamagePlus));
                }
                if layout.combat_onehit_toggle.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::OneHitKill));
                }
                for &(preset, rect) in &layout.damage_presets {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::DamagePreset(preset)));
                    }
                }
                for (rect, btn) in [
                    (layout.crate_fp_btn, PanelButton::CrateFirepower),
                    (layout.crate_armor_btn, PanelButton::CrateArmor),
                    (layout.crate_speed_btn, PanelButton::CrateSpeed),
                    (layout.crate_triple_btn, PanelButton::CrateTriple),
                    (layout.heal_all_btn, PanelButton::HealAll),
                    (layout.superweapons_btn, PanelButton::SuperweaponsReady),
                    (layout.veteran_all_btn, PanelButton::VeteranAll),
                    (layout.promote_selected_btn, PanelButton::PromoteSelected),
                    (layout.reveal_once_btn, PanelButton::RevealOnce),
                    (layout.heal_selected_btn, PanelButton::HealSelected),
                    (layout.capture_selected_btn, PanelButton::CaptureSelected),
                    (layout.iron_selected_btn, PanelButton::IronSelected),
                    (layout.buff_selected_hp_btn, PanelButton::BuffSelectedHp),
                    (layout.sell_selected_btn, PanelButton::SellSelected),
                    (layout.teleport_selected_btn, PanelButton::TeleportSelectedMap),
                    (layout.recall_selected_btn, PanelButton::RecallSelectedToBase),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
                for &(toggle, rect) in &layout.combat_micro_toggles {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Toggle(toggle));
                    }
                }
                if layout.combat_template_toggle_btn.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::ArmyTemplateEnabled));
                }
                for (rect, btn) in [
                    (layout.combat_template_snap_btn, PanelButton::DirSnapshotTemplate),
                    (layout.combat_template_clr_btn, PanelButton::DirClearTemplate),
                    (layout.combat_sel_idle_btn, PanelButton::DirSelectIdleCombat),
                    (layout.combat_sel_harv_btn, PanelButton::DirSelectHarvesters),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
            }
            CheatTab::TechLoadout => {
                for (rect, btn) in [
                    (layout.tech_preset_btn, PanelButton::TechPresetCycle),
                    (layout.tech_clear_custom_btn, PanelButton::TechClearCustomUnits),
                    (layout.tech_bypass_lock_btn, PanelButton::TechToggleBypassMapLock),
                    (layout.tech_sw_fallback_btn, PanelButton::TechToggleSwFallback),
                    (layout.tech_ignore_prereq_btn, PanelButton::TechToggleIgnorePrereq),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
                for (idx, rect) in layout.tech_quick_btns.iter().enumerate() {
                    if self.snapshot.quick_tech_unit_at(idx).is_some() && rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::TechQuickUnitToggle(idx)));
                    }
                }
            }
            CheatTab::Armory => {
                if layout.armory_sandbox_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::ArmoryToggleSandbox));
                }
                for (i, rect) in layout.armory_side_btns.iter().enumerate() {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::ArmorySelectSide(i as u8)));
                    }
                }
                for (i, rect) in layout.armory_slot_cycle_btns.iter().enumerate() {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::ArmoryCycleSlot(i)));
                    }
                }
                for (i, rect) in layout.armory_slot_reset_btns.iter().enumerate() {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::ArmoryResetSlot(i)));
                    }
                }
                for (i, rect) in layout.armory_perk_btns.iter().enumerate() {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::ArmoryTogglePerk(i as u8)));
                    }
                }
            }
            CheatTab::EnemyMutators => {
                // Combat mutators: 0..=3 (existing) + 8 (avenger) + 9 (transmutation)
                const COMBAT_IDS: [u8; 6] = [0, 1, 2, 3, 8, 9];
                for (i, rect) in layout.emut_combat_btns.iter().enumerate() {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::EnemyMutToggle(COMBAT_IDS[i])));
                    }
                }
                // Building mutators: 4..=7 (existing) + 10 (tower_rush)
                const BLDG_IDS: [u8; 5] = [4, 5, 6, 7, 10];
                for (i, rect) in layout.emut_bldg_btns.iter().enumerate() {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::EnemyMutToggle(BLDG_IDS[i])));
                    }
                }
                for (rect, btn) in [
                    (layout.emut_clear_btn, PanelButton::EnemyMutClearAll),
                    (layout.emut_portal_preset_btn, PanelButton::EnemyMutPresetPortals),
                    (layout.emut_hell_preset_btn, PanelButton::EnemyMutPresetHell),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
            }
            CheatTab::Mutators => {
                for (rect, btn) in [
                    (layout.mut_preset_iron_btn, PanelButton::MutPresetIronWall),
                    (layout.mut_clear_btn, PanelButton::MutClearAll),
                    (layout.mut_scope_btn, PanelButton::MutScopeCycle),
                    (layout.mut_iron_radius_minus_btn, PanelButton::MutIronRadiusMinus),
                    (layout.mut_iron_radius_val_btn, PanelButton::MutIronRadiusCycle),
                    (layout.mut_iron_radius_plus_btn, PanelButton::MutIronRadiusPlus),
                    (layout.mut_iron_dur_minus_btn, PanelButton::MutIronDurMinus),
                    (layout.mut_iron_dur_val_btn, PanelButton::MutIronDurCycle),
                    (layout.mut_iron_dur_plus_btn, PanelButton::MutIronDurPlus),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
                for &(toggle, rect) in &layout.mut_toggles {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Toggle(toggle));
                    }
                }
            }
            CheatTab::HelperDeploy => {
                for &(allegiance, rect) in &layout.ai_allegiance_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::AiSetAllegiance(allegiance)));
                    }
                }
                for &(side, rect) in &layout.ai_side_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::AiSelectSide(side)));
                    }
                }
                for (i, rect) in layout.ai_doctrine_btns.iter().enumerate() {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::AiSelectDoctrineSlot(i)));
                    }
                }
                for &(mode, rect) in &layout.ai_build_mode_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::AiSetBuildMode(mode)));
                    }
                }
                for &(speed, rect) in &layout.ai_prod_speed_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::AiSetProdSpeed(speed)));
                    }
                }
                if layout.helper_protect_ore_toggle.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::ProtectOreAndTechOil));
                }
                for (rect, btn) in [
                    (layout.helper_deploy_map_btn, PanelButton::HelperDeployOnMap),
                    (layout.helper_deploy_base_btn, PanelButton::HelperDeployAtBase),
                    (layout.helper_draft_btn, PanelButton::HelperDraftArmy),
                    (layout.helper_absorb_btn, PanelButton::HelperAbsorbAll),
                    (layout.helper_dismiss_btn, PanelButton::HelperDismissAll),
                    (layout.helper_ally_sw_btn, PanelButton::HelperAllySwToggle),
                    (layout.ai_fighter_aa_btn, PanelButton::AiToggleFighterAa),
                    (layout.ai_unit_cap_btn, PanelButton::AiToggleUnitCap),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
            }
            CheatTab::WarDirector => {
                for &(profile, rect) in &layout.ai_script_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::AiSetScriptProfile(profile)));
                    }
                }
                if layout.ai_fighter_boost_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::AiToggleFighterAaBoost));
                }
                for (rect, btn) in [
                    (layout.ai_beacon_ground_btn, PanelButton::AiBeaconAddGround),
                    (layout.ai_beacon_air_strike_btn, PanelButton::AiBeaconAddAirStrike),
                    (layout.ai_beacon_air_btn, PanelButton::AiBeaconAddAir),
                    (layout.ai_beacon_defend_btn, PanelButton::AiBeaconAddDefend),
                    (layout.ai_all_out_attack_btn, PanelButton::AiHelperAllOutAttack),
                    (layout.dir_sw_salvo_btn, PanelButton::DirHelperSwSalvo),
                    (layout.ai_beacon_clear_btn, PanelButton::AiBeaconClearAll),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
                for (slot, rect) in layout.ai_beacon_revoke_btns.iter().enumerate() {
                    if slot < self.snapshot.ai_doctrine.beacons.len() && rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::AiBeaconRemoveSlot(slot)));
                    }
                }
            }
            CheatTab::EventsRts => {
                if layout.dir_template_toggle.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::ArmyTemplateEnabled));
                }
                for &(toggle, rect) in &layout.dir_event_toggles {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Toggle(toggle));
                    }
                }
                for (rect, btn) in [
                    (layout.dir_template_snap_btn, PanelButton::DirSnapshotTemplate),
                    (layout.dir_template_clr_btn, PanelButton::DirClearTemplate),
                    (layout.dir_sel_idle_btn, PanelButton::DirSelectIdleCombat),
                    (layout.dir_sel_harv_btn, PanelButton::DirSelectHarvesters),
                    (layout.dir_protect_sel_btn, PanelButton::ProtectSelectedToggle),
                    (layout.dir_protect_map_btn, PanelButton::ProtectClickMap),
                    (layout.dir_protect_clr_btn, PanelButton::ProtectClearAll),
                    (layout.dir_ai_squad_rec_btn, PanelButton::RecordCustomAiSquad),
                    (layout.dir_ai_squad_clr_btn, PanelButton::ClearCustomAiSquad),
                    (layout.dir_instant_win_btn, PanelButton::InstantWinMatch),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
                if let Some(hit) = layout.strategic_airdrop.hit_test_events_rts(px, py) {
                    return Some(hit);
                }
            }
            CheatTab::Superweapons => {
                for (rect, btn) in [
                    (layout.sw_player_rate_btn, PanelButton::SwPlayerRateCycle),
                    (layout.sw_ally_rate_btn, PanelButton::SwAllyRateCycle),
                    (layout.sw_enemy_rate_btn, PanelButton::SwEnemyRateCycle),
                    (layout.super_charge_all_btn, PanelButton::SuperweaponsReady),
                    (layout.super_grant_all_btn, PanelButton::SuperGrantAll),
                    (layout.super_clear_btn, PanelButton::SuperClearGranted),
                    (layout.super_search_clear_btn, PanelButton::SuperSearchClear),
                    (layout.super_scroll_up_btn, PanelButton::SuperScrollUp),
                    (layout.super_scroll_down_btn, PanelButton::SuperScrollDown),
                    (layout.super_scroll_track, PanelButton::SuperScrollTrack),
                    (layout.super_fire_btn, PanelButton::SuperFireSelected),
                    (layout.super_grant_btn, PanelButton::SuperGrantSelected),
                    (layout.super_revoke_btn, PanelButton::SuperRevokeSelected),
                ] {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(btn));
                    }
                }
                for &(cap, rect) in &layout.sw_cap_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::SwChargeCapPreset(cap)));
                    }
                }
                for &(mode, rect) in &layout.sw_form_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::SwFormationMode(mode)));
                    }
                }
                for &(sp, rect) in &layout.sw_spacing_btns {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::SwFormationSpacing(sp)));
                    }
                }
                if layout.super_search_field.contains(px, py) {
                    return Some(HitTarget::TextField(TextFieldId::SuperSearch));
                }
                for (slot, &rect) in layout.super_rows.iter().enumerate() {
                    if rect.contains(px, py)
                        && self.super_scroll + slot < self.filtered_super_indices.len()
                    {
                        return Some(HitTarget::Button(PanelButton::SuperRow(slot)));
                    }
                }
            }
            CheatTab::Spawn => {
                if layout.spawn_search_field.contains(px, py) {
                    return Some(HitTarget::TextField(TextFieldId::SpawnSearch));
                }
                if layout.spawn_search_clear_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnSearchClear));
                }
                for &(filter, rect) in &layout.spawn_filters {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::SpawnFilter(filter)));
                    }
                }
                for &(faction, rect) in &layout.spawn_factions {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::SpawnFaction(faction)));
                    }
                }
                if layout.spawn_scroll_up_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnScrollUp));
                }
                if layout.spawn_scroll_down_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnScrollDown));
                }
                if layout.spawn_scroll_track.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnScrollTrack));
                }
                for (slot, &rect) in layout.spawn_rows.iter().enumerate() {
                    if rect.contains(px, py)
                        && self.spawn_scroll + slot < self.filtered_indices.len()
                    {
                        return Some(HitTarget::Button(PanelButton::SpawnRow(slot)));
                    }
                }
                if layout.spawn_owner_prev_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnOwnerPrev));
                }
                if layout.spawn_owner_pill.contains(px, py)
                    || layout.spawn_owner_next_btn.contains(px, py)
                {
                    return Some(HitTarget::Button(PanelButton::SpawnOwnerNext));
                }
                if layout.spawn_owner_me_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnOwnerResetMe));
                }
                if layout.spawn_count_field.contains(px, py) {
                    return Some(HitTarget::TextField(TextFieldId::SpawnCount));
                }
                for &(preset, rect) in &layout.spawn_count_presets {
                    if rect.contains(px, py) {
                        return Some(HitTarget::Button(PanelButton::SpawnCountPreset(preset)));
                    }
                }
                if layout.spawn_inherit_rank_toggle.contains(px, py) {
                    return Some(HitTarget::Toggle(CheatToggle::SpawnInheritRank));
                }
                if layout.spawn_click_map_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnClickMap));
                }
                if layout.spawn_at_base_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnAtBase));
                }
                if layout.spawn_attach_tech_btn.contains(px, py) {
                    return Some(HitTarget::Button(PanelButton::SpawnToggleLoadout));
                }
                if let Some(hit) = layout.strategic_airdrop.hit_test_spawn(px, py) {
                    return Some(hit);
                }
            }
            CheatTab::Ai => {
                for (slot, buttons) in layout.ai_difficulty_btns.iter().enumerate() {
                    // A row past the filled list cannot be clicked; an empty row falls through as panel drag background.
                    if slot >= self.snapshot.ai_computers.len() {
                        break;
                    }
                    for (index, &rect) in buttons.iter().enumerate() {
                        if rect.contains(px, py) {
                            return Some(HitTarget::Button(PanelButton::AiDifficulty(
                                slot,
                                AI_DIFFICULTY_ORDER[index],
                            )));
                        }
                    }
                }
            }
        }
        None
    }

    /// Update hover state, panel/chip dragging, or scrollbar thumb dragging.
    /// Returns `true` only while actively dragging so hovering never freezes
    /// an ongoing battlefield selection drag or right-drag camera pan.
    fn pointer_moved(&mut self, px: f32, py: f32) -> bool {
        if !self.admitted {
            return false;
        }
        if let Some(([dx, dy], [start_x, start_y])) = self.dragging {
            let threshold = 4.0 * self.layout_metrics().1;
            if (px - start_x).abs() > threshold || (py - start_y).abs() > threshold {
                self.last_title_click = None;
            }
            let next = self.clamp_panel_pos([px - dx, py - dy]);
            if self.pos_override != Some(next) {
                self.pos_override = Some(next);
                self.touch();
            }
            return true;
        }
        if let Some([dx, dy]) = self.chip_dragging {
            let next = self.clamp_chip_pos([px - dx, py - dy]);
            if self.chip_pos_override != Some(next) {
                self.chip_pos_override = Some(next);
                self.touch();
            }
            return true;
        }
        if let Some(([start_x, start_y], [origin_x, origin_y])) = self.chip_drag_pending {
            let threshold = 4.0 * self.layout_metrics().1;
            if (px - start_x).abs() > threshold || (py - start_y).abs() > threshold {
                self.chip_drag_pending = None;
                self.pressed = None;
                let offset = [start_x - origin_x, start_y - origin_y];
                self.chip_dragging = Some(offset);
                self.chip_pos_override = Some(self.clamp_chip_pos([px - offset[0], py - offset[1]]));
                self.touch();
                return true;
            }
        }
        if self.dragging_scrollbar {
            self.scroll_to_track_y(py);
            return true;
        }
        if self.dragging_super_scrollbar {
            self.scroll_super_to_track_y(py);
            return true;
        }
        let next_hover = self.hit_test(px, py);
        if self.hovered != next_hover {
            self.hovered = next_hover;
            self.touch();
        }
        false
    }

    /// Handle a pointer button press/release at window pixel `(px, py)`.
    /// Returns `(consumed, Option<CheatPanelAction>)`.
    fn pointer_button(
        &mut self,
        px: f32,
        py: f32,
        button: MouseButton,
        pressed: bool,
    ) -> (bool, Option<CheatPanelAction>) {
        if !self.admitted {
            return (false, None);
        }
        let bit = button_bit(button);
        if pressed {
            if self.is_dragging() && button != MouseButton::Left {
                self.consumed_buttons |= bit;
                return (true, None);
            }
            let inside = self.contains_point(px, py);
            if !inside {
                self.consumed_buttons &= !bit;
                self.last_title_click = None;
                if self.blur_focused_field() {
                    self.touch();
                }
                if button == MouseButton::Left {
                    self.pressed = None;
                    self.chip_drag_pending = None;
                }
                return (false, None);
            }
            self.consumed_buttons |= bit;
            if button != MouseButton::Left {
                self.last_title_click = None;
                if self.blur_focused_field() {
                    self.touch();
                }
                return (true, None);
            }
            let hit = self.hit_test(px, py);
            self.hovered = hit;
            self.pressed = hit;
            if hit != Some(HitTarget::TitleBar) {
                self.last_title_click = None;
            }
            match hit {
                Some(HitTarget::CollapsedChip) => {
                    let chip = self.layout().collapsed_chip;
                    self.chip_drag_pending = Some(([px, py], [chip.x, chip.y]));
                }
                Some(HitTarget::TitleBar) => {
                    let now = Instant::now();
                    let double_clicked = self.last_title_click.is_some_and(|at| {
                        now.saturating_duration_since(at) <= DOUBLE_CLICK_WINDOW
                    });
                    if double_clicked {
                        self.last_title_click = None;
                        self.pos_override = None;
                        self.dragging = None;
                        self.blur_focused_field();
                    } else {
                        self.last_title_click = Some(now);
                        let panel = self.layout().panel;
                        self.dragging = Some(([px - panel.x, py - panel.y], [px, py]));
                        self.blur_focused_field();
                    }
                }
                None if self.open => {
                    // Dragging any non-interactive panel surface (borders, group
                    // headers, empty background, footer) moves the console freely.
                    let panel = self.layout().panel;
                    self.dragging = Some(([px - panel.x, py - panel.y], [px, py]));
                    self.blur_focused_field();
                }
                Some(HitTarget::Button(PanelButton::SpawnScrollTrack)) => {
                    self.dragging_scrollbar = true;
                    self.blur_focused_field();
                    self.scroll_to_track_y(py);
                }
                Some(HitTarget::Button(PanelButton::SuperScrollTrack)) => {
                    self.dragging_super_scrollbar = true;
                    self.blur_focused_field();
                    self.scroll_super_to_track_y(py);
                }
                Some(HitTarget::TextField(field)) => {
                    if self.focused_field != Some(field) {
                        self.blur_focused_field();
                        self.focused_field = Some(field);
                    }
                }
                _ => {
                    self.blur_focused_field();
                }
            }
            self.touch();
            return (true, None);
        }

        // Release: consume iff this button press originated on the panel.
        let owned = (self.consumed_buttons & bit) != 0;
        self.consumed_buttons &= !bit;
        if button != MouseButton::Left {
            return (owned, None);
        }
        self.chip_drag_pending = None;
        let was_dragging = self.dragging.take().is_some()
            | self.chip_dragging.take().is_some()
            | std::mem::take(&mut self.dragging_scrollbar)
            | std::mem::take(&mut self.dragging_super_scrollbar);
        let started = self.pressed.take();
        let hit = self.hit_test(px, py);
        if self.hovered != hit {
            self.hovered = hit;
            self.touch();
        }
        if !owned && !was_dragging && started.is_none() {
            return (false, None);
        }
        if was_dragging {
            self.touch();
            return (true, None);
        }
        let Some(target) = started else {
            return (true, None);
        };
        let action = if Some(target) == hit {
            self.activate(target)
        } else {
            None
        };
        self.touch();
        (true, action)
    }

    /// Scroll the Spawn tab's unit list when the pointer is over the panel.
    fn mouse_wheel(&mut self, px: f32, py: f32, lines: f32) -> bool {
        if !self.is_open() {
            return false;
        }
        if !self.contains_point(px, py) {
            return false;
        }
        if !lines.is_finite() || lines == 0.0 {
            return true;
        }
        if self.tab == CheatTab::Spawn && !self.filtered_indices.is_empty() {
            let max_scroll = self
                .filtered_indices
                .len()
                .saturating_sub(SPAWN_VISIBLE_ROWS);
            let step = (lines.abs().round().min(max_scroll.max(1) as f32) as usize).max(1);
            let next = if lines > 0.0 {
                self.spawn_scroll.saturating_sub(step)
            } else {
                self.spawn_scroll.saturating_add(step).min(max_scroll)
            };
            if next != self.spawn_scroll {
                self.spawn_scroll = next;
                self.pressed = None;
                self.touch();
            }
        } else if self.tab == CheatTab::Superweapons && !self.filtered_super_indices.is_empty() {
            let max_scroll = self
                .filtered_super_indices
                .len()
                .saturating_sub(SUPER_VISIBLE_ROWS);
            let step = (lines.abs().round().min(max_scroll.max(1) as f32) as usize).max(1);
            let next = if lines > 0.0 {
                self.super_scroll.saturating_sub(step)
            } else {
                self.super_scroll.saturating_add(step).min(max_scroll)
            };
            if next != self.super_scroll {
                self.super_scroll = next;
                self.pressed = None;
                self.touch();
            }
        }
        true
    }

    /// Handle Escape while the panel is open: unfocuses an active text box
    /// first, otherwise closes the panel.
    fn key_escape(&mut self) -> bool {
        if !self.is_open() {
            return false;
        }
        if self.blur_focused_field() {
            self.touch();
            return true;
        }
        self.set_open(false);
        true
    }

    /// Handle a key press while a text field in the panel is focused.
    /// Returns `(consumed, Option<CheatPanelAction>)`.
    fn key_press(
        &mut self,
        logical: &Key,
        text: Option<&str>,
        ctrl_or_meta: bool,
    ) -> (bool, Option<CheatPanelAction>) {
        if !self.is_open() {
            return (false, None);
        }
        let Some(field) = self.focused_field else {
            return (false, None);
        };
        match logical {
            Key::Named(NamedKey::Escape) => {
                self.blur_focused_field();
                self.touch();
                (true, None)
            }
            Key::Named(NamedKey::Tab) => {
                let next = next_field(self.tab, field);
                if next != field {
                    self.blur_focused_field();
                    self.focused_field = Some(next);
                }
                self.touch();
                (true, None)
            }
            Key::Named(NamedKey::Enter) => {
                let action = self.submit_field(field);
                self.touch();
                (true, action)
            }
            Key::Named(NamedKey::Backspace) => {
                let buf = self.field_mut(field);
                if ctrl_or_meta {
                    buf.clear();
                } else {
                    buf.pop();
                }
                if field == TextFieldId::SpawnSearch {
                    self.rebuild_filtered_spawn();
                } else if field == TextFieldId::SuperSearch {
                    self.rebuild_filtered_super();
                }
                self.touch();
                (true, None)
            }
            Key::Named(NamedKey::Delete) => {
                self.field_mut(field).clear();
                if field == TextFieldId::SpawnSearch {
                    self.rebuild_filtered_spawn();
                } else if field == TextFieldId::SuperSearch {
                    self.rebuild_filtered_super();
                }
                self.touch();
                (true, None)
            }
            _ => {
                if ctrl_or_meta {
                    return (true, None);
                }
                if let Some(inserted) = text {
                    self.insert_text(inserted);
                }
                (true, None)
            }
        }
    }

    /// Insert committed IME or keyboard text into the focused field.
    fn insert_text(&mut self, text: &str) -> bool {
        let Some(field) = self.focused_field else {
            return false;
        };
        let mut changed = false;
        let max_len = match field {
            TextFieldId::MoneyAmount => 9,
            TextFieldId::DamageScale => 3,
            TextFieldId::SpawnCount => 4,
            TextFieldId::SuperSearch | TextFieldId::SpawnSearch => 32,
        };
        let numeric = matches!(
            field,
            TextFieldId::MoneyAmount | TextFieldId::DamageScale | TextFieldId::SpawnCount
        );
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if numeric && !ch.is_ascii_digit() {
                continue;
            }
            let buf = self.field_mut(field);
            if buf.chars().count() < max_len {
                buf.push(ch);
                changed = true;
            }
        }
        if changed {
            if field == TextFieldId::SpawnSearch {
                self.rebuild_filtered_spawn();
            } else if field == TextFieldId::SuperSearch {
                self.rebuild_filtered_super();
            }
            self.touch();
        }
        true
    }

    fn field_mut(&mut self, field: TextFieldId) -> &mut String {
        match field {
            TextFieldId::MoneyAmount => &mut self.money_input,
            TextFieldId::DamageScale => &mut self.damage_input,
            TextFieldId::SuperSearch => &mut self.super_search,
            TextFieldId::SpawnSearch => &mut self.spawn_search,
            TextFieldId::SpawnCount => &mut self.spawn_count_input,
        }
    }

    fn arm_current_map_spawn(&mut self) -> Option<CheatPanelAction> {
        let type_id = self.resolved_spawn_id()?.to_owned();
        let count = self.parsed_spawn_count();
        self.spawn_count_input = count.to_string();
        let (target_house, target_label) = self.spawn_target_house_and_label();
        Some(CheatPanelAction::ArmMapSpawn {
            type_id,
            count,
            target_house,
            target_label,
        })
    }

    fn submit_field(&mut self, field: TextFieldId) -> Option<CheatPanelAction> {
        match field {
            TextFieldId::MoneyAmount => {
                if self.snapshot.flags.infinite_money {
                    let amount = self.parsed_money_set();
                    self.money_input = amount.to_string();
                    Some(CheatPanelAction::SetMoneyTarget(amount))
                } else {
                    let amount = self.parsed_money_add();
                    self.money_input = amount.to_string();
                    Some(CheatPanelAction::AddCredits(amount))
                }
            }
            TextFieldId::DamageScale => {
                let scale = self.parsed_damage_scale();
                self.snapshot.flags.damage_scale = scale;
                self.damage_input = scale.to_string();
                Some(CheatPanelAction::SetDamageScale(scale))
            }
            TextFieldId::SuperSearch => {
                self.focused_field = None;
                self.fire_selected_superweapon()
            }
            TextFieldId::SpawnSearch | TextFieldId::SpawnCount => {
                self.focused_field = None;
                self.arm_current_map_spawn()
            }
        }
    }

    fn activate(&mut self, target: HitTarget) -> Option<CheatPanelAction> {
        if target != HitTarget::Button(PanelButton::InstantWinMatch) {
            self.instant_win_confirm_until = None;
        }
        match target {
            HitTarget::CollapsedChip => {
                self.open = true;
                None
            }
            HitTarget::CloseButton => {
                self.set_open(false);
                None
            }
            HitTarget::TitleBar | HitTarget::TextField(_) => None,
            HitTarget::PrimaryTab(primary) => {
                let target_tab = self.last_sub_tabs[primary.index()];
                if self.tab != target_tab {
                    self.tab = target_tab;
                    self.blur_focused_field();
                }
                None
            }
            HitTarget::Tab(tab) => {
                self.last_sub_tabs[tab.primary().index()] = tab;
                if self.tab != tab {
                    self.tab = tab;
                    self.blur_focused_field();
                }
                None
            }
            HitTarget::Toggle(toggle) => Some(CheatPanelAction::ToggleFlag {
                toggle,
                money_target: self.parsed_money_add(),
            }),
            HitTarget::Button(button) => match button {
                PanelButton::MoneyAdd => {
                    let amount = self.parsed_money_add();
                    self.money_input = amount.to_string();
                    Some(CheatPanelAction::AddCredits(amount))
                }
                PanelButton::MoneySet => {
                    let amount = self.parsed_money_set();
                    self.money_input = amount.to_string();
                    Some(CheatPanelAction::SetCredits(amount))
                }
                PanelButton::MoneyQuick50k => Some(CheatPanelAction::AddCredits(50_000)),
                PanelButton::MoneyQuick500k => Some(CheatPanelAction::AddCredits(500_000)),
                PanelButton::AiIncomePreset(pct) => Some(CheatPanelAction::SetAiIncomePct(pct)),
                PanelButton::GameSpeedPreset(mode) => {
                    Some(CheatPanelAction::SetGameSpeedMode(mode))
                }
                PanelButton::BuildSpeedScope(scope) => {
                    Some(CheatPanelAction::SetBuildSpeedScope(scope))
                }
                PanelButton::RofMinus => {
                    let cur = self.snapshot.flags.effective_rof_scale_tenths();
                    let next = cur.saturating_sub(1).max(1);
                    self.snapshot.flags.rof_scale_tenths = next;
                    Some(CheatPanelAction::SetRofScaleTenths(next))
                }
                PanelButton::RofPlus => {
                    let cur = self.snapshot.flags.effective_rof_scale_tenths();
                    let next = (cur + 1).min(10);
                    self.snapshot.flags.rof_scale_tenths = next;
                    Some(CheatPanelAction::SetRofScaleTenths(next))
                }
                PanelButton::RofCycle => {
                    let cur = self.snapshot.flags.effective_rof_scale_tenths();
                    let next = match cur {
                        10 => 5,
                        5 => 2,
                        2 => 1,
                        _ => 10,
                    };
                    self.snapshot.flags.rof_scale_tenths = next;
                    Some(CheatPanelAction::SetRofScaleTenths(next))
                }
                PanelButton::RofPreset(tenths) => {
                    let clamped = tenths.clamp(1, 10);
                    self.snapshot.flags.rof_scale_tenths = clamped;
                    Some(CheatPanelAction::SetRofScaleTenths(clamped))
                }
                PanelButton::SpawnRegenPreset(mode) => {
                    Some(CheatPanelAction::SetSpawnRegenMult(mode))
                }
                PanelButton::InitialVetPreset(level) => {
                    Some(CheatPanelAction::SetInitialVetLevel(level))
                }
                PanelButton::HealRatePreset(mode) => Some(CheatPanelAction::SetHealRateMult(mode)),
                PanelButton::CrateFirepower => {
                    Some(CheatPanelAction::Action(TrainerAction::CrateFirepowerSelected))
                }
                PanelButton::CrateArmor => {
                    Some(CheatPanelAction::Action(TrainerAction::CrateArmorSelected))
                }
                PanelButton::CrateSpeed => {
                    Some(CheatPanelAction::Action(TrainerAction::CrateSpeedSelected))
                }
                PanelButton::CrateTriple => {
                    Some(CheatPanelAction::Action(TrainerAction::CrateTripleSelected))
                }
                PanelButton::RecallSelectedToBase => {
                    Some(CheatPanelAction::Action(TrainerAction::RecallSelectedToBase))
                }
                PanelButton::DamageMinus => {
                    let next = self
                        .snapshot
                        .flags
                        .damage_scale
                        .max(1)
                        .saturating_sub(1)
                        .max(1);
                    self.snapshot.flags.damage_scale = next;
                    self.damage_input = next.to_string();
                    Some(CheatPanelAction::SetDamageScale(next))
                }
                PanelButton::DamagePlus => {
                    let next = (self.snapshot.flags.damage_scale.max(1) + 1).min(MAX_DAMAGE_SCALE);
                    self.snapshot.flags.damage_scale = next;
                    self.damage_input = next.to_string();
                    Some(CheatPanelAction::SetDamageScale(next))
                }
                PanelButton::DamagePreset(scale) => {
                    let clamped = scale.clamp(1, MAX_DAMAGE_SCALE);
                    self.snapshot.flags.damage_scale = clamped;
                    self.damage_input = clamped.to_string();
                    Some(CheatPanelAction::SetDamageScale(clamped))
                }
                PanelButton::HealAll => Some(CheatPanelAction::Action(TrainerAction::HealAll)),
                PanelButton::VeteranAll => Some(CheatPanelAction::Action(TrainerAction::VeteranAll)),
                PanelButton::PromoteSelected => {
                    Some(CheatPanelAction::Action(TrainerAction::PromoteSelected))
                }
                PanelButton::SuperweaponsReady => {
                    Some(CheatPanelAction::Action(TrainerAction::SuperweaponsReady))
                }
                PanelButton::RevealOnce => {
                    Some(CheatPanelAction::Action(TrainerAction::RevealMapOnce))
                }
                PanelButton::HealSelected => {
                    Some(CheatPanelAction::Action(TrainerAction::HealSelected))
                }
                PanelButton::CaptureSelected => {
                    Some(CheatPanelAction::Action(TrainerAction::CaptureSelected))
                }
                PanelButton::IronSelected => {
                    Some(CheatPanelAction::Action(TrainerAction::IronSelected))
                }
                PanelButton::BuffSelectedHp => {
                    Some(CheatPanelAction::Action(TrainerAction::BuffSelectedHp))
                }
                PanelButton::SellSelected => {
                    Some(CheatPanelAction::Action(TrainerAction::SellSelected))
                }
                PanelButton::TeleportSelectedMap => Some(CheatPanelAction::ArmTeleportSelected),
                PanelButton::MutPresetIronWall => Some(CheatPanelAction::ApplyMutatorPresetIronWall),
                PanelButton::MutClearAll => Some(CheatPanelAction::ClearMutators),
                PanelButton::MutScopeCycle => Some(CheatPanelAction::CycleMutatorScope),
                PanelButton::MutIronRadiusMinus => {
                    let cur = self.snapshot.flags.effective_mut_iron_radius();
                    let next = cur.saturating_sub(1).max(MUT_IRON_RADIUS_MIN);
                    self.snapshot.flags.mut_iron_radius = next;
                    Some(CheatPanelAction::SetMutIronRadius(next))
                }
                PanelButton::MutIronRadiusPlus => {
                    let cur = self.snapshot.flags.effective_mut_iron_radius();
                    let next = cur.saturating_add(1).min(MUT_IRON_RADIUS_MAX);
                    self.snapshot.flags.mut_iron_radius = next;
                    Some(CheatPanelAction::SetMutIronRadius(next))
                }
                PanelButton::MutIronRadiusCycle => {
                    const PRESETS: [u8; 5] = [1, 3, 5, 8, 12];
                    let cur = self.snapshot.flags.effective_mut_iron_radius();
                    let next = PRESETS.iter().copied().find(|&p| p > cur).unwrap_or(PRESETS[0]);
                    self.snapshot.flags.mut_iron_radius = next;
                    Some(CheatPanelAction::SetMutIronRadius(next))
                }
                PanelButton::MutIronDurMinus => {
                    let cur = self.snapshot.flags.effective_mut_iron_duration_secs();
                    let next = cur.saturating_sub(2).max(MUT_IRON_DURATION_SECS_MIN);
                    self.snapshot.flags.mut_iron_duration_secs = next;
                    Some(CheatPanelAction::SetMutIronDurationSecs(next))
                }
                PanelButton::MutIronDurPlus => {
                    let cur = self.snapshot.flags.effective_mut_iron_duration_secs();
                    let next = cur.saturating_add(2).min(MUT_IRON_DURATION_SECS_MAX);
                    self.snapshot.flags.mut_iron_duration_secs = next;
                    Some(CheatPanelAction::SetMutIronDurationSecs(next))
                }
                PanelButton::MutIronDurCycle => {
                    const PRESETS: [u16; 7] = [4, 6, 10, 14, 20, 30, 40];
                    let cur = self.snapshot.flags.effective_mut_iron_duration_secs();
                    let next = PRESETS.iter().copied().find(|&p| p > cur).unwrap_or(PRESETS[0]);
                    self.snapshot.flags.mut_iron_duration_secs = next;
                    Some(CheatPanelAction::SetMutIronDurationSecs(next))
                }
                PanelButton::HelperDeployAtBase => Some(CheatPanelAction::DeployHelperAiAtBase),
                PanelButton::HelperDeployOnMap => Some(CheatPanelAction::ArmDeployHelperAiOnMap),
                PanelButton::HelperDraftArmy => {
                    Some(CheatPanelAction::Action(TrainerAction::DraftHelperAiArmy))
                }
                PanelButton::HelperAbsorbAll => {
                    Some(CheatPanelAction::Action(TrainerAction::AbsorbHelperAi))
                }
                PanelButton::HelperDismissAll => Some(CheatPanelAction::DismissAllDynamicAis),
                PanelButton::HelperAllySwToggle => Some(CheatPanelAction::ToggleHelperAllySw),
                PanelButton::AiSetAllegiance(a) => {
                    self.snapshot.ai_doctrine.selected_allegiance = a;
                    Some(CheatPanelAction::AiSetAllegiance(a))
                }
                PanelButton::AiSelectSide(side) => {
                    let set = self.snapshot.ai_profile_set;
                    self.snapshot.ai_doctrine.select_side_in_set(side, set);
                    Some(CheatPanelAction::AiSelectSide(side))
                }
                PanelButton::AiSelectDoctrineSlot(slot_idx) => {
                    let side = self.snapshot.ai_doctrine.selected_side;
                    let set = self.snapshot.ai_profile_set;
                    let preset = presets_for_side_in_set(side, set).nth(slot_idx)?;
                    self.snapshot.ai_doctrine.select_doctrine(preset.id);
                    Some(CheatPanelAction::AiSelectDoctrine(preset.id.to_owned()))
                }
                PanelButton::AiSetBuildMode(mode) => {
                    self.snapshot.ai_doctrine.build_mode = mode;
                    Some(CheatPanelAction::AiSetBuildMode(mode))
                }
                PanelButton::AiSetProdSpeed(speed) => {
                    self.snapshot.ai_doctrine.prod_speed = speed;
                    Some(CheatPanelAction::AiSetProdSpeed(speed))
                }
                PanelButton::AiToggleFighterAa => {
                    self.snapshot.ai_doctrine.allow_ai_fighter_aa =
                        !self.snapshot.ai_doctrine.allow_ai_fighter_aa;
                    Some(CheatPanelAction::AiToggleFighterAa)
                }
                PanelButton::AiToggleUnitCap => {
                    self.snapshot.ai_doctrine.enforce_unit_cap =
                        !self.snapshot.ai_doctrine.enforce_unit_cap;
                    Some(CheatPanelAction::AiToggleUnitCap)
                }
                PanelButton::AiSetScriptProfile(profile) => {
                    self.snapshot.ai_doctrine.script_profile = profile;
                    Some(CheatPanelAction::AiSetScriptProfile(profile))
                }
                PanelButton::AiToggleFighterAaBoost => {
                    self.snapshot.ai_doctrine.fighter_aa_boost =
                        !self.snapshot.ai_doctrine.fighter_aa_boost;
                    Some(CheatPanelAction::AiToggleFighterAaBoost)
                }
                PanelButton::AiBeaconAddGround => Some(CheatPanelAction::ArmHelperAttackBeacon),
                PanelButton::AiBeaconAddAirStrike => Some(CheatPanelAction::ArmHelperAirStrike),
                PanelButton::AiBeaconAddAir => Some(CheatPanelAction::ArmHelperAirBeacon),
                PanelButton::AiBeaconAddDefend => Some(CheatPanelAction::ArmHelperDefendBeacon),
                PanelButton::AiBeaconRemoveSlot(slot) => {
                    let id = self.snapshot.ai_doctrine.beacons.get(slot)?.id;
                    Some(CheatPanelAction::RemoveTacticalBeacon(id))
                }
                PanelButton::AiBeaconClearAll => Some(CheatPanelAction::ClearTacticalBeacons),
                PanelButton::AiHelperAllOutAttack => Some(CheatPanelAction::AiHelperAllOutAttack),
                PanelButton::BuildSpeedPreset(mode) => {
                    Some(CheatPanelAction::SetBuildSpeedMode(mode))
                }
                PanelButton::SwPlayerRateCycle => Some(CheatPanelAction::CycleSwPlayerRate),
                PanelButton::SwAllyRateCycle => Some(CheatPanelAction::CycleSwAllyRate),
                PanelButton::SwEnemyRateCycle => Some(CheatPanelAction::CycleSwEnemyRate),
                PanelButton::SwChargeCapPreset(cap) => Some(CheatPanelAction::SetSwChargeCap(cap)),
                PanelButton::SwFormationMode(mode) => {
                    Some(CheatPanelAction::SetSwFormationMode(mode))
                }
                PanelButton::SwFormationSpacing(spacing) => {
                    Some(CheatPanelAction::SetSwFormationSpacing(spacing))
                }
                PanelButton::DirHelperSwSalvo => Some(CheatPanelAction::Action(
                    TrainerAction::HelperAiSuperweaponSalvo,
                )),
                PanelButton::DirSnapshotTemplate => Some(CheatPanelAction::Action(
                    TrainerAction::SnapshotArmyTemplate,
                )),
                PanelButton::DirClearTemplate => {
                    Some(CheatPanelAction::Action(TrainerAction::ClearArmyTemplate))
                }
                PanelButton::DirSelectIdleCombat => {
                    Some(CheatPanelAction::Action(TrainerAction::SelectIdleCombat))
                }
                PanelButton::DirSelectHarvesters => {
                    Some(CheatPanelAction::Action(TrainerAction::SelectAllHarvesters))
                }
                PanelButton::ProtectSelectedToggle => {
                    Some(CheatPanelAction::ToggleProtectSelected)
                }
                PanelButton::ProtectClickMap => Some(CheatPanelAction::ArmProtectEntityOnMap),
                PanelButton::ProtectClearAll => Some(CheatPanelAction::ClearProtectedEntities),
                PanelButton::RecordCustomAiSquad => Some(CheatPanelAction::RecordCustomAiSquad),
                PanelButton::ClearCustomAiSquad => Some(CheatPanelAction::ClearCustomAiSquad),
                PanelButton::StrategicAirdropSetPlanes(planes) => {
                    let norm = strategic_airdrop_ui::normalize_strategic_airdrop_planes(planes);
                    self.strategic_airdrop_planes = norm;
                    self.set_status(format!(
                        "战略空降师团规模已设为: {}",
                        strategic_airdrop_ui::strategic_airdrop_planes_label(norm)
                    ));
                    None
                }
                PanelButton::StrategicAirdropTogglePlanes => {
                    let next = strategic_airdrop_ui::toggle_strategic_airdrop_planes(
                        self.strategic_airdrop_planes,
                    );
                    self.strategic_airdrop_planes = next;
                    self.set_status(format!(
                        "战略空降师团规模已切为: {}",
                        strategic_airdrop_ui::strategic_airdrop_planes_label(next)
                    ));
                    None
                }
                PanelButton::StrategicAirdropSetCustomSquad(use_custom) => {
                    self.strategic_airdrop_use_custom_squad = use_custom;
                    self.set_status(format!(
                        "战略空降师团配比已切为: {}",
                        strategic_airdrop_ui::strategic_airdrop_squad_label(use_custom)
                    ));
                    None
                }
                PanelButton::StrategicAirdropToggleCustomSquad => {
                    let next = !self.strategic_airdrop_use_custom_squad;
                    self.strategic_airdrop_use_custom_squad = next;
                    self.set_status(format!(
                        "战略空降师团配比已切为: {}",
                        strategic_airdrop_ui::strategic_airdrop_squad_label(next)
                    ));
                    None
                }
                PanelButton::StrategicAirdropCameraCenter => {
                    Some(CheatPanelAction::LaunchStrategicAirdropCameraCenter {
                        plane_count: strategic_airdrop_ui::normalize_strategic_airdrop_planes(
                            self.strategic_airdrop_planes,
                        ),
                        use_custom_squad: self.strategic_airdrop_use_custom_squad,
                    })
                }
                PanelButton::StrategicAirdropClickMap => {
                    Some(CheatPanelAction::ArmStrategicAirdrop {
                        plane_count: strategic_airdrop_ui::normalize_strategic_airdrop_planes(
                            self.strategic_airdrop_planes,
                        ),
                        use_custom_squad: self.strategic_airdrop_use_custom_squad,
                    })
                }
                PanelButton::InstantWinMatch => {
                    if self.instant_win_confirm_armed() {
                        self.instant_win_confirm_until = None;
                        Some(CheatPanelAction::InstantWinMatch)
                    } else {
                        self.instant_win_confirm_until =
                            Some(Instant::now() + INSTANT_WIN_CONFIRM_WINDOW);
                        self.set_status(
                            "防误触确认：请在 4 秒内再次点击【再点确认通关!】立即结算本局胜利",
                        );
                        None
                    }
                }
                PanelButton::SuperGrantAll => Some(CheatPanelAction::GrantAllSuperweapons),
                PanelButton::SuperClearGranted => Some(CheatPanelAction::ClearGrantedSuperweapons),
                PanelButton::SuperSearchClear => {
                    if !self.super_search.is_empty() {
                        self.super_search.clear();
                        self.rebuild_filtered_super();
                    }
                    None
                }
                PanelButton::SuperScrollUp => {
                    self.super_scroll = self.super_scroll.saturating_sub(2);
                    None
                }
                PanelButton::SuperScrollDown => {
                    let max_scroll = self
                        .filtered_super_indices
                        .len()
                        .saturating_sub(SUPER_VISIBLE_ROWS);
                    self.super_scroll = (self.super_scroll + 2).min(max_scroll);
                    None
                }
                PanelButton::SuperScrollTrack => None,
                PanelButton::SuperRow(slot) => {
                    let list_idx = self.super_scroll + slot;
                    let &catalog_idx = self.filtered_super_indices.get(list_idx)?;
                    let id = self.super_catalog[catalog_idx].id.clone();
                    let now = Instant::now();
                    let is_double_click = self.last_super_row_click.is_some_and(|(prev, at)| {
                        prev == catalog_idx && now.saturating_duration_since(at) <= DOUBLE_CLICK_WINDOW
                    });
                    self.selected_super_id = Some(id);
                    if is_double_click {
                        self.last_super_row_click = None;
                        self.fire_selected_superweapon()
                    } else {
                        self.last_super_row_click = Some((catalog_idx, now));
                        None
                    }
                }
                PanelButton::SuperFireSelected => self.fire_selected_superweapon(),
                PanelButton::SuperGrantSelected => {
                    let entry = self.resolved_super_entry()?;
                    Some(CheatPanelAction::GrantSuperweapon {
                        sw_id: entry.id.clone(),
                    })
                }
                PanelButton::SuperRevokeSelected => {
                    let entry = self.resolved_super_entry()?;
                    Some(CheatPanelAction::RevokeSuperweapon {
                        sw_id: entry.id.clone(),
                    })
                }
                PanelButton::SpawnSearchClear => {
                    if !self.spawn_search.is_empty() {
                        self.spawn_search.clear();
                        self.rebuild_filtered_spawn();
                    }
                    None
                }
                PanelButton::SpawnFilter(filter) => {
                    self.spawn_filter = filter;
                    self.spawn_scroll = 0;
                    self.rebuild_filtered_spawn();
                    None
                }
                PanelButton::SpawnFaction(faction) => {
                    self.spawn_faction = faction;
                    self.spawn_scroll = 0;
                    self.rebuild_filtered_spawn();
                    None
                }
                PanelButton::SpawnScrollUp => {
                    self.spawn_scroll = self.spawn_scroll.saturating_sub(3);
                    None
                }
                PanelButton::SpawnScrollDown => {
                    let max_scroll = self
                        .filtered_indices
                        .len()
                        .saturating_sub(SPAWN_VISIBLE_ROWS);
                    self.spawn_scroll = (self.spawn_scroll + 3).min(max_scroll);
                    None
                }
                PanelButton::SpawnScrollTrack => None,
                PanelButton::SpawnRow(slot) => {
                    let list_idx = self.spawn_scroll + slot;
                    let &catalog_idx = self.filtered_indices.get(list_idx)?;
                    let id = self.catalog[catalog_idx].id.clone();
                    let now = Instant::now();
                    let is_double_click = self.last_row_click.is_some_and(|(prev, at)| {
                        prev == catalog_idx && now.saturating_duration_since(at) <= DOUBLE_CLICK_WINDOW
                    });
                    self.selected_spawn_id = Some(id);
                    if is_double_click {
                        self.last_row_click = None;
                        self.arm_current_map_spawn()
                    } else {
                        self.last_row_click = Some((catalog_idx, now));
                        None
                    }
                }
                PanelButton::SpawnOwnerPrev => {
                    self.step_spawn_owner(-1);
                    None
                }
                PanelButton::SpawnOwnerNext => {
                    self.step_spawn_owner(1);
                    None
                }
                PanelButton::SpawnOwnerResetMe => {
                    self.selected_spawn_owner = None;
                    None
                }
                PanelButton::SpawnCountPreset(count) => {
                    self.spawn_count_input = count.clamp(1, MAX_SPAWN_COUNT).to_string();
                    None
                }
                PanelButton::SpawnClickMap => self.arm_current_map_spawn(),
                PanelButton::SpawnAtBase => {
                    let type_id = self.resolved_spawn_id()?.to_owned();
                    let count = self.parsed_spawn_count();
                    self.spawn_count_input = count.to_string();
                    let (target_house, target_label) = self.spawn_target_house_and_label();
                    Some(CheatPanelAction::SpawnAtBase {
                        type_id,
                        count,
                        target_house,
                        target_label,
                    })
                }
                PanelButton::SpawnToggleLoadout => {
                    let type_id = self.resolved_spawn_id()?.to_owned();
                    Some(CheatPanelAction::TechToggleCustomUnit(type_id))
                }
                PanelButton::TechPresetCycle => Some(CheatPanelAction::TechPresetCycle),
                PanelButton::TechToggleBypassMapLock => {
                    Some(CheatPanelAction::TechToggleBypassMapLock)
                }
                PanelButton::TechToggleSwFallback => Some(CheatPanelAction::TechToggleSwFallback),
                PanelButton::TechToggleIgnorePrereq => {
                    Some(CheatPanelAction::TechToggleIgnorePrereq)
                }
                PanelButton::TechClearCustomUnits => Some(CheatPanelAction::TechClearCustomUnits),
                PanelButton::TechQuickUnitToggle(idx) => {
                    let (id, _) = self.snapshot.quick_tech_unit_at(idx)?;
                    Some(CheatPanelAction::TechToggleCustomUnit(id.to_owned()))
                }
                PanelButton::ArmoryToggleSandbox => Some(CheatPanelAction::ArmoryToggleSandbox),
                PanelButton::ArmorySelectSide(side) => {
                    self.armory_side = side.min(3);
                    None
                }
                PanelButton::ArmoryCycleSlot(row) => {
                    let idx = (self.armory_side.min(3) as usize) * 6 + row;
                    let slot = ARMORY_SLOTS.get(idx)?;
                    Some(CheatPanelAction::ArmoryCycleSlot(slot.key.to_owned()))
                }
                PanelButton::ArmoryResetSlot(row) => {
                    let idx = (self.armory_side.min(3) as usize) * 6 + row;
                    let slot = ARMORY_SLOTS.get(idx)?;
                    Some(CheatPanelAction::ArmoryResetSlot(slot.key.to_owned()))
                }
                PanelButton::ArmoryTogglePerk(perk) => {
                    Some(CheatPanelAction::ArmoryTogglePerk(perk))
                }
                PanelButton::EnemyMutToggle(idx) => Some(CheatPanelAction::EnemyMutToggle(idx)),
                PanelButton::EnemyMutClearAll => Some(CheatPanelAction::EnemyMutClearAll),
                PanelButton::EnemyMutPresetPortals => Some(CheatPanelAction::EnemyMutPresetPortals),
                PanelButton::EnemyMutPresetHell => Some(CheatPanelAction::EnemyMutPresetHell),
                PanelButton::CancelSpawn => Some(CheatPanelAction::CancelMapSpawn),
                PanelButton::AiDifficulty(slot, difficulty) => {
                    let entry = self.snapshot.ai_computers.get(slot)?;
                    Some(CheatPanelAction::SetAiDifficulty {
                        house_key: entry.house_key.clone(),
                        difficulty,
                    })
                }
                PanelButton::SaveDefaultConfig => Some(CheatPanelAction::SaveDefaultConfig),
                PanelButton::LoadSavedProfile => Some(CheatPanelAction::LoadSavedProfile),
                PanelButton::ToggleGlobalHotkeys => Some(CheatPanelAction::ToggleFlag {
                    toggle: CheatToggle::GlobalHotkeysEnabled,
                    money_target: self.parsed_money_add(),
                }),
                PanelButton::ToggleCleanRecording => Some(CheatPanelAction::ToggleFlag {
                    toggle: CheatToggle::CleanRecordingMode,
                    money_target: self.parsed_money_add(),
                }),
                PanelButton::ToggleMassBattleFastRender => {
                    Some(CheatPanelAction::ToggleMassBattleFastRender)
                }
                PanelButton::ResetAll => {
                    self.damage_input = "1".to_owned();
                    Some(CheatPanelAction::ResetAll)
                }
            },
        }
    }
}

fn next_field(tab: CheatTab, current: TextFieldId) -> TextFieldId {
    match tab {
        CheatTab::General => TextFieldId::MoneyAmount,
        CheatTab::Combat => TextFieldId::DamageScale,
        CheatTab::Superweapons => TextFieldId::SuperSearch,
        CheatTab::Spawn => match current {
            TextFieldId::SpawnSearch => TextFieldId::SpawnCount,
            _ => TextFieldId::SpawnSearch,
        },
        CheatTab::Ai
        | CheatTab::AmmoRank
        | CheatTab::TechLoadout
        | CheatTab::Armory
        | CheatTab::Mutators
        | CheatTab::EnemyMutators
        | CheatTab::HelperDeploy
        | CheatTab::WarDirector
        | CheatTab::EventsRts => current,
    }
}

/// Build the searchable superweapon catalog from the active scenario's rules
/// and CSF strings in `[SuperWeaponTypes]` list order, excluding internal
/// second-stage `PostClick` entries (e.g. Chrono Warp) and `NoEffect` entries.
pub fn build_superweapon_catalog(
    rules: &RuleSet,
    csf: Option<&CsfFile>,
) -> Vec<SuperweaponCatalogEntry> {
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in &rules.super_weapon_order {
        let Some(sw) = trainer_superweapon_launchable(rules, id) else {
            continue;
        };
        let key = sw.id.to_ascii_uppercase();
        if !seen.insert(key) {
            continue;
        }
        let display_name = sw
            .ui_name
            .as_deref()
            .and_then(|label| csf.and_then(|table| table.get(label)))
            .unwrap_or(sw.id.as_str())
            .to_owned();
        let search_haystack = format!(
            "{} {}",
            sw.id.to_ascii_lowercase(),
            display_name.to_ascii_lowercase()
        );
        entries.push(SuperweaponCatalogEntry {
            id: sw.id.clone(),
            display_name,
            search_haystack,
        });
    }
    // Disambiguate entries that share an identical localized display name
    // (such as retail ParaDropSpecial and AmerParaDropSpecial both using
    // "Paradrop") by appending a concise tag derived from their rules ID.
    let mut name_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for entry in &entries {
        *name_counts
            .entry(entry.display_name.to_ascii_lowercase())
            .or_insert(0) += 1;
    }
    for entry in &mut entries {
        if name_counts
            .get(&entry.display_name.to_ascii_lowercase())
            .copied()
            .unwrap_or(0)
            > 1
        {
            let short = entry
                .id
                .strip_suffix("Special")
                .or_else(|| entry.id.strip_suffix("special"))
                .filter(|s| !s.is_empty())
                .unwrap_or(entry.id.as_str());
            if !short.eq_ignore_ascii_case(&entry.display_name) {
                entry.display_name = format!("{} ({short})", entry.display_name);
                entry.search_haystack = format!(
                    "{} {}",
                    entry.id.to_ascii_lowercase(),
                    entry.display_name.to_ascii_lowercase()
                );
            }
        }
    }
    entries
}

/// Resolve side bitmask (`bit 0=Allied, bit 1=Soviet, bit 2=ThirdSide, bit 3=FourthSide`)
/// for a country/owner token using both `RuleSet` `[Sides]` and standard YR fallbacks.
fn country_token_side_bit(rules: &RuleSet, country: &str) -> u8 {
    let trimmed = country.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if let Some(side) = rules.country_side_index(trimmed)
        && side.0 < 4
    {
        return 1_u8 << side.0;
    }
    match trimmed.to_ascii_uppercase().as_str() {
        "AMERICANS" | "ALLIANCE" | "FRENCH" | "GERMANS" | "BRITISH" | "KOREANS" | "GDI" => 1 << 0,
        "RUSSIANS" | "CONFEDERATION" | "AFRICANS" | "ARABS" | "IRAQ" | "LIBYA" | "CUBA" | "NOD" => {
            1 << 1
        }
        "YURICOUNTRY" | "YURI" | "THIRDSIDE" => 1 << 2,
        "FOURTHSIDE" => 1 << 3,
        _ => 0,
    }
}

fn live_prereq_sides_mask(
    rules: &RuleSet,
    obj: &crate::rules::object_type::ObjectType,
) -> u8 {
    use crate::rules::base_tech_manifest::token_side_bit;
    use crate::rules::prerequisite::Prerequisite;

    let mut mask = 0_u8;
    let mut collect = |entry: Prerequisite| match entry {
        Prerequisite::Building(index) => {
            if let Some(bt) = rules.building_type_at(index) {
                mask |= token_side_bit(&bt.id.to_ascii_uppercase());
            }
        }
        Prerequisite::GenericGroup(_) => {
            if let Some(group) = rules.ares_prerequisite_group(entry) {
                for &member in group.members() {
                    if let Prerequisite::Building(index) = member
                        && let Some(bt) = rules.building_type_at(index)
                    {
                        mask |= token_side_bit(&bt.id.to_ascii_uppercase());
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

fn classify_playable_sides_mask(
    rules: &RuleSet,
    obj: &crate::rules::object_type::ObjectType,
    key_upper: &str,
) -> u8 {
    use crate::rules::base_tech_manifest::token_side_bit;

    // 1) Curated/profile-tuned/inferred special heroes & epic units map to their canonical faction.
    if let Some(side) =
        crate::sim::armory::curated_side_super_unit_side_for_rules(key_upper, rules)
    {
        return 1_u8 << side.min(3);
    }
    // 2) Civilian / tech-neutral structures (CA* like CAAIRP/CAOILD/CAHOSP) belong in TechNeutral.
    if obj.civilian
        || (obj.category == ObjectCategory::Building && key_upper.starts_with("CA"))
    {
        return 0;
    }
    // 3) Explicit RA2/YR cross-prefix structures.
    let explicit_side = match key_upper {
        "NASAM" | "ATESLA" | "GTGCAN" => 1_u8 << 0,
        "TESLA" => 1_u8 << 1,
        "NACLON" => 1_u8 << 2,
        _ => 0,
    };
    if explicit_side != 0 {
        return explicit_side;
    }

    let base_entry = rules.base_tech_manifest().get(key_upper);
    let mut mask = base_entry.map_or(0, |e| e.owner_sides_mask & 0x0F);
    if mask == 0 {
        for c in &obj.owner {
            mask |= country_token_side_bit(rules, c);
        }
        if !obj.required_houses.is_empty() {
            let mut req_mask = 0_u8;
            for c in &obj.required_houses {
                req_mask |= country_token_side_bit(rules, c);
            }
            if req_mask != 0 {
                mask = if mask == 0 { req_mask } else { mask & req_mask };
            }
        }
    }

    let prereq_mask = base_entry
        .map_or(0, |e| e.prerequisite_sides_mask & 0x0F);
    let prereq_mask = if prereq_mask != 0 {
        prereq_mask
    } else {
        live_prereq_sides_mask(rules, obj) & 0x0F
    };

    // 4) Multi-owner buildings and shared-Owner units (ADOG/DOG/YURI/LCRF/SAPC/YHVR)
    // list countries across multiple sides in `Owner=` so captured factories work. Narrow multi-side entries by
    // `Prerequisite=` first, then building ID prefix. Unbuildable multi-side props/animals/planes
    // (TL < 0 or TL >= 11 with no faction prerequisite) fall cleanly into TechNeutral (`0`).
    if mask.count_ones() > 1 {
        if prereq_mask != 0 && (mask & prereq_mask) != 0 {
            mask &= prereq_mask;
        } else if obj.category == ObjectCategory::Building {
            let prefix_mask = token_side_bit(key_upper);
            if prefix_mask != 0 && (mask & prefix_mask) != 0 {
                mask &= prefix_mask;
            }
        } else {
            let base_tl = base_entry.map_or(obj.tech_level, |e| e.tech_level);
            if !(0..=10).contains(&base_tl) {
                return 0;
            }
        }
    }

    if mask == 0 {
        if prereq_mask != 0 {
            mask = prereq_mask;
        } else if obj.category == ObjectCategory::Building {
            mask = token_side_bit(key_upper);
        }
    }
    mask & 0x0F
}

fn is_useful_spawn_building(
    obj: &crate::rules::object_type::ObjectType,
    rules: &RuleSet,
    key_upper: &str,
    playable_sides_mask: u8,
) -> bool {
    if obj.strength <= 0 || obj.insignificant {
        return false;
    }
    if key_upper.contains("DUMMY")
        || key_upper.contains("RUBBLE")
        || key_upper.starts_with("GALITE")
        || key_upper.starts_with("NALITE")
        || key_upper.starts_with("CALITE")
        || key_upper.starts_with("NEGLAMP")
        || key_upper.starts_with("INVISO")
    {
        return false;
    }
    let base_entry = rules.base_tech_manifest().get(key_upper);
    // Playable faction structures (Allied / Soviet / ThirdSide / FourthSide).
    if playable_sides_mask != 0 && !obj.civilian {
        let buildable_in_base = base_entry.is_some_and(|e| e.tech_level >= 0);
        if obj.tech_level >= 0
            || buildable_in_base
            || obj.build_cat.is_some()
            || obj.cost > 0
            || obj.super_weapon.is_some()
            || obj.super_weapon2.is_some()
            || obj.factory_plant
            || obj.is_base_defense
            || obj.undeploys_into.is_some()
            || obj.weapons_factory
            || obj.refinery
            || obj.power > 0
        {
            return true;
        }
    }
    // Useful Tech Neutral buildings (Oil Derrick, Tech Hospital, Tech Airport,
    // Tech Machine Shop, Tech Outpost, Tech Power Plant, Tech Secret Lab, etc.).
    if obj.wall {
        return false;
    }
    if obj.produce_cash_amount > 0
        || obj.produce_cash_startup > 0
        || obj.hospital
        || obj.unit_repair
        || obj.unit_reload
        || obj.super_weapon.is_some()
        || obj.super_weapon2.is_some()
        || obj.radar
        || obj.spy_sat
        || obj.refinery
        || obj.factory_plant
        || obj.power > 0
        || obj.is_base_defense
        || (obj.capturable && obj.needs_engineer && !obj.can_occupy_fire)
    {
        return true;
    }
    matches!(
        key_upper,
        "CAOILD"
            | "CAHOSP"
            | "CATHOSP"
            | "CAAIRP"
            | "CAMACH"
            | "CAOUTP"
            | "CAPOWR"
            | "CASLAB"
    )
}

/// Build the searchable unit & building catalog from the active scenario's rules
/// and CSF strings. Lists infantry, vehicles, ships, aircraft, and useful
/// playable/tech-neutral buildings while filtering out useless civilian props,
/// houses, lamps, and dummy structures.
pub fn build_spawn_catalog(
    rules: &RuleSet,
    csf: Option<&CsfFile>,
) -> Vec<SpawnCatalogEntry> {
    let tuning = crate::sim::ai_doctrine::active_profile_tuning_for_rules(rules);
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for category in [
        ObjectCategory::Vehicle,
        ObjectCategory::Infantry,
        ObjectCategory::Aircraft,
        ObjectCategory::Building,
    ] {
        for id in rules.type_array_ids(category) {
            let Some(obj) = rules.object_in_category(category, id) else {
                continue;
            };
            if obj.strength <= 0 {
                continue;
            }
            let key = obj.id.to_ascii_uppercase();
            let playable_sides_mask = classify_playable_sides_mask(rules, obj, &key);
            if category == ObjectCategory::Building
                && !is_useful_spawn_building(obj, rules, &key, playable_sides_mask)
            {
                continue;
            }
            let in_tuning_hero = tuning
                .campaign_heroes
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&key));
            let is_hero = category != ObjectCategory::Building
                && (is_curated_campaign_hero(&key)
                    || in_tuning_hero
                    || crate::sim::armory::curated_side_super_unit_side_for_rules(&key, rules)
                        .is_some()
                    || (obj.build_limit == 1 && obj.strength >= 150)
                    || (obj.cost >= 1800 && obj.strength >= 600));
            if !seen.insert(key.clone()) {
                continue;
            }
            let display_name = obj
                .ui_name
                .as_deref()
                .and_then(|label| csf.and_then(|table| table.get(label)))
                .or(obj.name.as_deref())
                .unwrap_or(obj.id.as_str())
                .to_owned();
            let filter_cat = match category {
                ObjectCategory::Infantry => SpawnFilter::Infantry,
                ObjectCategory::Aircraft => SpawnFilter::Aircraft,
                ObjectCategory::Building => SpawnFilter::Building,
                ObjectCategory::Vehicle => {
                    if obj.naval || matches!(obj.speed_type, SpeedType::Float) {
                        SpawnFilter::Ship
                    } else {
                        SpawnFilter::Vehicle
                    }
                }
            };
            let faction_mask = if playable_sides_mask != 0 {
                playable_sides_mask
            } else {
                1 << 4 // TechNeutral
            };
            let search_haystack = format!(
                "{} {}",
                obj.id.to_ascii_lowercase(),
                display_name.to_ascii_lowercase()
            );
            entries.push(SpawnCatalogEntry {
                id: obj.id.clone(),
                display_name,
                category: filter_cat,
                faction_mask,
                is_hero,
                search_haystack,
            });
        }
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    entries
}

/// Curated campaign-exclusive heroes, prototype super-tanks,
/// and legendary boss units surfaced under the one-click `限定英雄` spawn filter.
fn is_curated_campaign_hero(id_upper: &str) -> bool {
    matches!(
        id_upper,
        "TANY" | "BORIS" | "YURIX" | "YURIPR" | "GHOST" | "SNIPE"
    )
}

#[cfg(all(test, tests_app_leaf))]
mod tests {
    use super::*;
    use crate::rules::ini_parser::IniFile;

    fn sample_rules() -> RuleSet {
        RuleSet::from_ini(&IniFile::from_str(
            "\
[InfantryTypes]
0=E1
[VehicleTypes]
0=MTNK
1=SUB
[AircraftTypes]
0=ORCA
[SuperWeaponTypes]
0=NukeSpecial
1=IronCurtainSpecial
2=LightningStormSpecial
3=ChronoSphereSpecial
4=ChronoWarpSpecial
5=ForceShieldSpecial
6=GeneticMutatorSpecial
7=PsychicDominatorSpecial
8=DummySpecial
[E1]
Name=GI
Strength=125
[MTNK]
Name=Grizzly Battle Tank
Strength=300
[SUB]
Name=Typhoon Attack Sub
Strength=600
Naval=yes
SpeedType=Float
[ORCA]
Name=Harrier
Strength=150
[NukeSpecial]
Name=Nuclear Missile
Type=MultiMissile
Action=Nuke
RechargeTime=5
[IronCurtainSpecial]
Name=Iron Curtain
Type=IronCurtain
Action=IronCurtain
RechargeTime=5
[LightningStormSpecial]
Name=Lightning Storm
Type=LightningStorm
Action=LightningStorm
RechargeTime=5
[ChronoSphereSpecial]
Name=Chronosphere
Type=ChronoSphere
Action=ChronoSphere
PreClick=yes
RechargeTime=5
[ChronoWarpSpecial]
Name=Chrono Warp
Type=ChronoWarp
Action=ChronoWarp
PostClick=yes
PreDependent=ChronoSphere
RechargeTime=1
[ForceShieldSpecial]
Name=Force Shield
Type=ForceShield
Action=ForceShield
RechargeTime=3
[GeneticMutatorSpecial]
Name=Genetic Mutator
Type=GeneticConverter
Action=GeneticConverter
RechargeTime=5
[PsychicDominatorSpecial]
Name=Psychic Dominator
Type=PsychicDominator
Action=PsychicDominator
RechargeTime=5
[DummySpecial]
Name=Dummy
Type=NoEffect
Action=None
RechargeTime=1
",
        ))
        .unwrap()
    }

    fn sample_houses() -> Vec<SpawnHouseEntry> {
        vec![
            SpawnHouseEntry {
                house_key: "Allies".to_owned(),
                display_name: "Me (America)".to_owned(),
                color_rgb: [64, 144, 255],
                is_local: true,
            },
            SpawnHouseEntry {
                house_key: "Soviet".to_owned(),
                display_name: "AI: Russia".to_owned(),
                color_rgb: [232, 48, 48],
                is_local: false,
            },
            SpawnHouseEntry {
                house_key: "Neutral".to_owned(),
                display_name: "Neutral".to_owned(),
                color_rgb: [200, 200, 200],
                is_local: false,
            },
        ]
    }

    fn open_state() -> CheatPanelState {
        let mut state = CheatPanelState::new();
        state.set_admitted(true);
        state.ensure_catalog(&sample_rules(), None);
        state.sync_snapshot(CheatPanelSnapshot {
            houses: sample_houses(),
            ..Default::default()
        });
        state.set_open(true);
        state
    }

    #[test]
    fn fast_render_button_clicks_emit_toggle_action_and_pending_state() {
        let mut state = open_state();
        let btn = state.layout().fast_render_btn;
        let cx = btn.x + btn.w * 0.5;
        let cy = btn.y + btn.h * 0.5;
        assert_eq!(
            state.pointer_button(cx, cy, MouseButton::Left, true),
            (true, None)
        );
        assert_eq!(
            state.pointer_button(cx, cy, MouseButton::Left, false),
            (true, Some(CheatPanelAction::ToggleMassBattleFastRender))
        );
        assert_eq!(state.take_pending_mass_battle_fast_render(), None);
        state.set_pending_mass_battle_fast_render(true);
        assert!(state.snapshot().mass_battle_fast_render);
        assert_eq!(state.take_pending_mass_battle_fast_render(), Some(true));
        assert_eq!(state.take_pending_mass_battle_fast_render(), None);
    }

    #[test]
    fn collapsed_chip_click_opens_panel_and_close_button_closes_it() {
        let mut state = CheatPanelState::new();
        state.set_admitted(true);
        let chip = state.layout().collapsed_chip;
        let cx = chip.x + chip.w * 0.5;
        let cy = chip.y + chip.h * 0.5;
        assert_eq!(
            state.pointer_button(cx, cy, MouseButton::Left, true),
            (true, None)
        );
        assert_eq!(
            state.pointer_button(cx, cy, MouseButton::Left, false),
            (true, None)
        );
        assert!(state.is_open());

        let close = state.layout().close_btn;
        let bx = close.x + close.w * 0.5;
        let by = close.y + close.h * 0.5;
        assert_eq!(
            state.pointer_button(bx, by, MouseButton::Left, true),
            (true, None)
        );
        assert_eq!(
            state.pointer_button(bx, by, MouseButton::Left, false),
            (true, None)
        );
        assert!(!state.is_open());
    }

    #[test]
    fn general_tab_toggles_and_money_typing_emit_actions() {
        let mut state = open_state();
        let layout = state.layout();
        // Focus money field, clear it, type 25000, hit Enter.
        let mf = layout.money_field;
        state.pointer_button(mf.x + 4.0, mf.y + 4.0, MouseButton::Left, true);
        state.pointer_button(mf.x + 4.0, mf.y + 4.0, MouseButton::Left, false);
        assert_eq!(state.data.focused_field, Some(TextFieldId::MoneyAmount));
        state.key_press(&Key::Named(NamedKey::Delete), None, false);
        state.insert_text("25a000");
        assert_eq!(state.data.money_input, "25000");
        let (consumed, action) = state.key_press(&Key::Named(NamedKey::Enter), None, false);
        assert!(consumed);
        assert_eq!(action, Some(CheatPanelAction::AddCredits(25_000)));

        // Toggle IgnoreBuildLimit card (core economy toggle on General tab).
        let (_, ib_rect) = layout
            .general_toggles
            .iter()
            .find(|(t, _)| *t == CheatToggle::IgnoreBuildLimit)
            .copied()
            .unwrap();
        state.pointer_button(ib_rect.x + 8.0, ib_rect.y + 8.0, MouseButton::Left, true);
        let (consumed, action) =
            state.pointer_button(ib_rect.x + 8.0, ib_rect.y + 8.0, MouseButton::Left, false);
        assert!(consumed);
        assert_eq!(
            action,
            Some(CheatPanelAction::ToggleFlag {
                toggle: CheatToggle::IgnoreBuildLimit,
                money_target: 25_000,
            })
        );
    }

    #[test]
    fn spawn_tab_filters_owner_selector_2000_cap_and_spawn_actions() {
        let mut state = open_state();
        assert_eq!(state.data.catalog.len(), 4);
        // Switch to SpawnSw primary tab (defaults to CheatTab::Spawn).
        let spawn_tab = state.layout().tabs[PrimaryTab::SpawnSw.index()].1;
        state.pointer_button(spawn_tab.x + 5.0, spawn_tab.y + 5.0, MouseButton::Left, true);
        state.pointer_button(spawn_tab.x + 5.0, spawn_tab.y + 5.0, MouseButton::Left, false);
        assert_eq!(state.data.tab, CheatTab::Spawn);

        // Filter to Naval.
        let ship_btn = state
            .layout()
            .spawn_filters
            .iter()
            .find(|(f, _)| *f == SpawnFilter::Ship)
            .unwrap()
            .1;
        state.pointer_button(ship_btn.x + 4.0, ship_btn.y + 4.0, MouseButton::Left, true);
        state.pointer_button(ship_btn.x + 4.0, ship_btn.y + 4.0, MouseButton::Left, false);
        assert_eq!(state.data.filtered_indices.len(), 1);
        assert_eq!(state.data.resolved_spawn_id(), Some("SUB"));

        // Switch back to All, search "grizz", pick 2000 preset, select AI: Russia as recipient.
        let all_btn = state.layout().spawn_filters[0].1;
        state.pointer_button(all_btn.x + 4.0, all_btn.y + 4.0, MouseButton::Left, true);
        state.pointer_button(all_btn.x + 4.0, all_btn.y + 4.0, MouseButton::Left, false);
        let sf = state.layout().spawn_search_field;
        state.pointer_button(sf.x + 4.0, sf.y + 4.0, MouseButton::Left, true);
        state.pointer_button(sf.x + 4.0, sf.y + 4.0, MouseButton::Left, false);
        state.insert_text("grizz");
        assert_eq!(state.data.resolved_spawn_id(), Some("MTNK"));

        // Click 2000 count preset.
        let preset_2000 = state.layout().spawn_count_presets[5].1;
        state.pointer_button(
            preset_2000.x + 4.0,
            preset_2000.y + 4.0,
            MouseButton::Left,
            true,
        );
        state.pointer_button(
            preset_2000.x + 4.0,
            preset_2000.y + 4.0,
            MouseButton::Left,
            false,
        );
        assert_eq!(state.data.parsed_spawn_count(), 2_000);

        // Click next owner -> Soviet ("AI: Russia").
        let next_owner = state.layout().spawn_owner_next_btn;
        state.pointer_button(
            next_owner.x + 4.0,
            next_owner.y + 4.0,
            MouseButton::Left,
            true,
        );
        state.pointer_button(
            next_owner.x + 4.0,
            next_owner.y + 4.0,
            MouseButton::Left,
            false,
        );

        let base_btn = state.layout().spawn_at_base_btn;
        state.pointer_button(base_btn.x + 4.0, base_btn.y + 4.0, MouseButton::Left, true);
        let (consumed, action) =
            state.pointer_button(base_btn.x + 4.0, base_btn.y + 4.0, MouseButton::Left, false);
        assert!(consumed);
        assert_eq!(
            action,
            Some(CheatPanelAction::SpawnAtBase {
                type_id: "MTNK".to_owned(),
                count: 2_000,
                target_house: Some("Soviet".to_owned()),
                target_label: Some("AI: Russia".to_owned()),
            })
        );

        // Click "Me" resets owner back to local player, and Clear wipes search.
        let me_btn = state.layout().spawn_owner_me_btn;
        state.pointer_button(me_btn.x + 4.0, me_btn.y + 4.0, MouseButton::Left, true);
        state.pointer_button(me_btn.x + 4.0, me_btn.y + 4.0, MouseButton::Left, false);
        assert!(state.data.selected_spawn_owner.is_none());

        let clear_btn = state.layout().spawn_search_clear_btn;
        state.pointer_button(clear_btn.x + 4.0, clear_btn.y + 4.0, MouseButton::Left, true);
        state.pointer_button(clear_btn.x + 4.0, clear_btn.y + 4.0, MouseButton::Left, false);
        assert!(state.data.spawn_search.is_empty());
        assert_eq!(state.data.filtered_indices.len(), 4);
    }

    #[test]
    fn ai_tab_click_emits_set_ai_difficulty_for_the_row_house() {
        let mut state = open_state();
        let mut snap = state.snapshot().clone();
        snap.ai_computers = vec![
            AiComputerEntry {
                house_key: "Soviet".to_owned(),
                display_name: "AI #1 (Russia)".to_owned(),
                color_rgb: [232, 48, 48],
                difficulty: HouseDifficulty::Normal,
            },
            AiComputerEntry {
                house_key: "Yuri".to_owned(),
                display_name: "AI #2 (Yuri)".to_owned(),
                color_rgb: [160, 32, 160],
                difficulty: HouseDifficulty::Easy,
            },
        ];
        state.sync_snapshot(snap);

        // Switch to HelperAi primary tab, then Ai sub-tab (index 2).
        let helper_tab = state.layout().tabs[PrimaryTab::HelperAi.index()].1;
        state.pointer_button(helper_tab.x + 4.0, helper_tab.y + 4.0, MouseButton::Left, true);
        state.pointer_button(helper_tab.x + 4.0, helper_tab.y + 4.0, MouseButton::Left, false);
        let ai_sub = state.layout().sub_tabs[2].unwrap().1;
        state.pointer_button(ai_sub.x + 4.0, ai_sub.y + 4.0, MouseButton::Left, true);
        state.pointer_button(ai_sub.x + 4.0, ai_sub.y + 4.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::Ai);

        // Row 1 is Yuri; index 2 of AI_DIFFICULTY_ORDER is Hard.
        let hard = state.layout().ai_difficulty_btns[1][2];
        state.pointer_button(hard.x + 4.0, hard.y + 4.0, MouseButton::Left, true);
        let (consumed, action) =
            state.pointer_button(hard.x + 4.0, hard.y + 4.0, MouseButton::Left, false);
        assert!(consumed);
        assert_eq!(
            action,
            Some(CheatPanelAction::SetAiDifficulty {
                house_key: "Yuri".to_owned(),
                difficulty: HouseDifficulty::Hard,
            })
        );

        // Render the AI tab once to cover the drawing branch.
        let font = crate::render::bit_font::tests::make_vector_test_font();
        assert!(view::rebuild_for_test(&mut state, &font));

        // A row without a computer must not hit a button; that would emit an
        // action for a row that does not exist.
        let empty = state.layout().ai_difficulty_btns[2][0];
        assert!(state.data.hit_test(empty.x + 4.0, empty.y + 4.0).is_none());
    }

    #[test]
    fn escape_unfocuses_text_field_before_closing_panel() {
        let mut state = open_state();
        state.data.focused_field = Some(TextFieldId::MoneyAmount);
        assert!(state.key_escape());
        assert!(state.is_open());
        assert!(state.data.focused_field.is_none());
        assert!(state.key_escape());
        assert!(!state.is_open());
    }

    #[test]
    fn unadmitted_panel_ignores_all_input_and_stays_hidden() {
        let mut state = CheatPanelState::new();
        assert!(!state.toggle_open());
        let chip = state.layout().collapsed_chip;
        assert_eq!(
            state.pointer_button(chip.x + 4.0, chip.y + 4.0, MouseButton::Left, true),
            (false, None)
        );
        assert!(!state.key_escape());
    }

    #[test]
    fn layout_never_overlaps_across_resolutions_scales_and_letterbox() {
        let cases = [
            (
                [640.0, 480.0],
                PanelRect::new(0.0, 0.0, 640.0, 480.0),
                PanelRect::new(0.0, 0.0, 472.0, 480.0),
                1.0,
            ),
            (
                [1280.0, 720.0],
                PanelRect::new(0.0, 0.0, 1280.0, 720.0),
                PanelRect::new(0.0, 0.0, 960.0, 720.0),
                2.0,
            ),
            (
                [1920.0, 1080.0],
                PanelRect::new(0.0, 0.0, 1920.0, 1080.0),
                PanelRect::new(0.0, 0.0, 1600.0, 1080.0),
                1.5,
            ),
            (
                [1920.0, 1080.0],
                PanelRect::new(240.0, 40.0, 1440.0, 1000.0),
                PanelRect::new(240.0, 40.0, 1200.0, 1000.0),
                2.0,
            ),
        ];
        for (window_size, frame_bounds, viewport, scale) in cases {
            for prompt in [
                None,
                Some("CLICK MAP: 2000x MTNK -> AI: Russia (Right-click/Esc cancels)".to_owned()),
            ] {
                let mut state = open_state();
                state.sync_snapshot(CheatPanelSnapshot {
                    active_spawn_prompt: prompt.clone(),
                    viewport,
                    frame_bounds,
                    window_size,
                    scale,
                    houses: sample_houses(),
                    ..Default::default()
                });
                for override_pos in [
                    None,
                    Some([-200.0, -50.0]),
                    Some([window_size[0] + 200.0, window_size[1] + 200.0]),
                ] {
                    state.data.pos_override = override_pos;
                    let l = state.layout();
                    if override_pos.is_none() {
                        assert!(
                            l.panel.x >= frame_bounds.x
                                && l.panel.y >= frame_bounds.y
                                && l.panel.right() <= frame_bounds.right() + 0.01
                                && l.panel.bottom() <= frame_bounds.bottom() + 0.01,
                            "default panel {:?} escaped frame {:?}",
                            l.panel,
                            frame_bounds
                        );
                    } else {
                        // Freely dragged panel always keeps a grabbable portion of
                        // its title bar inside `frame_bounds`.
                        let visible_x0 = l.title_bar.x.max(frame_bounds.x);
                        let visible_x1 = l.title_bar.right().min(frame_bounds.right());
                        assert!(
                            visible_x1 - visible_x0 >= 80.0 * l.scale
                                && l.title_bar.y >= frame_bounds.y
                                && l.title_bar.bottom() <= frame_bounds.bottom() + 0.01,
                            "dragged title bar {:?} lost outside frame {:?}",
                            l.title_bar,
                            frame_bounds
                        );
                    }
                    assert!(
                        l.collapsed_chip.x >= frame_bounds.x
                            && l.collapsed_chip.y >= frame_bounds.y
                            && l.collapsed_chip.right() <= frame_bounds.right() + 0.01
                            && l.collapsed_chip.bottom() <= frame_bounds.bottom() + 0.01,
                        "chip {:?} escaped frame {:?}",
                        l.collapsed_chip,
                        frame_bounds
                    );
                    let bottom_limit = if prompt.is_some() {
                        assert!(
                            l.spawn_banner.bottom() <= l.footer.y + 0.01,
                            "banner {:?} overlaps footer {:?}",
                            l.spawn_banner,
                            l.footer
                        );
                        l.spawn_banner.y
                    } else {
                        l.footer.y
                    };
                    assert!(
                        l.toggles_group.bottom() <= bottom_limit + 0.01,
                        "general toggles group {:?} overlaps bottom limit {}",
                        l.toggles_group,
                        bottom_limit
                    );
                    assert!(
                        l.general_toggles[5].1.bottom() <= l.toggles_group.bottom() + 0.01,
                        "general toggles overflow group"
                    );
                    assert!(
                        l.build_group.bottom() <= bottom_limit + 0.01,
                        "general build group {:?} overlaps bottom limit {}",
                        l.build_group,
                        bottom_limit
                    );
                    assert!(
                        l.heal_group.bottom() <= bottom_limit + 0.01,
                        "ammo/rank heal group {:?} overlaps bottom limit {}",
                        l.heal_group,
                        bottom_limit
                    );
                    assert!(
                        l.combat_micro_group.bottom() <= bottom_limit + 0.01,
                        "combat micro group {:?} overlaps bottom limit {}",
                        l.combat_micro_group,
                        bottom_limit
                    );
                    assert!(
                        l.recall_selected_btn.bottom() <= l.actions_group.bottom() + 0.01,
                        "combat action buttons overflow group"
                    );
                    assert!(
                        l.super_fire_btn.bottom() <= bottom_limit + 0.01,
                        "superweapons launch bar {:?} overlaps bottom limit {}",
                        l.super_fire_btn,
                        bottom_limit
                    );
                    assert!(l.super_clear_btn.right() <= l.super_controls_group.right() + 0.01);
                    assert!(l.super_revoke_btn.right() <= l.panel.right() + 0.01);
                    assert!(l.tabs[4].1.right() <= l.panel.right() + 0.01);
                    assert!(
                        l.spawn_click_map_btn.bottom() <= bottom_limit + 0.01,
                        "spawn buttons {:?} overlap bottom limit {}",
                        l.spawn_click_map_btn,
                        bottom_limit
                    );
                    assert!(l.money_500k_btn.right() <= l.money_group.right() + 0.01);
                    assert!(l.damage_presets[5].1.right() <= l.damage_group.right() + 0.01);
                    assert!(l.spawn_owner_me_btn.right() <= l.panel.right() + 0.01);
                    assert!(l.spawn_count_presets[5].1.right() <= l.panel.right() + 0.01);
                    assert!(l.spawn_at_base_btn.right() <= l.panel.right() + 0.01);
                    assert!(l.reset_btn.right() <= l.footer.right() + 0.01);
                    assert!(l.status_box.bottom() <= l.footer.bottom() + 0.01);
                    for dr in &l.disclaimer_rects {
                        assert!(dr.bottom() <= l.footer.bottom() + 0.01);
                    }
                    assert!(
                        l.ai_matrix_group.bottom() <= bottom_limit + 0.01,
                        "AI preset/matrix group {:?} overlaps bottom limit {}",
                        l.ai_matrix_group,
                        bottom_limit
                    );
                    assert!(
                        l.ai_doctrine_btns[9].bottom() <= l.ai_preset_group.bottom() + 0.01,
                        "AI doctrine buttons overflow group"
                    );
                    assert!(
                        l.ai_beacons_group.bottom() <= bottom_limit + 0.01,
                        "AI beacons group {:?} overlaps bottom limit {}",
                        l.ai_beacons_group,
                        bottom_limit
                    );
                    assert!(
                        l.ai_beacon_rows[MAX_AI_TACTICAL_BEACONS - 1].bottom()
                            <= l.ai_beacon_list_box.bottom() + 0.01,
                        "AI beacon rows overflow list box"
                    );
                    assert!(
                        l.armory_bottom_group.bottom() <= bottom_limit + 0.01,
                        "armory 2.0 bottom group overlaps bottom limit"
                    );
                    assert!(
                        l.armory_slot_reset_btns[5].bottom() <= l.armory_slots_group.bottom() + 0.01,
                        "armory 2.0 slot rows overflow slots group"
                    );
                    assert!(
                        l.mut_toggles_group.bottom() <= bottom_limit + 0.01,
                        "mutator toggles group overlaps bottom limit"
                    );
                    assert!(
                        l.emut_preset_group.bottom() <= bottom_limit + 0.01,
                        "enemy mutator 2.0 preset group overlaps bottom limit"
                    );
                    assert!(
                        l.emut_combat_btns[5].bottom() <= l.emut_combat_group.bottom() + 0.01,
                        "enemy mutator 2.0 combat grid overflows group"
                    );
                    assert!(
                        l.emut_rp_mult_badge.bottom() <= l.emut_bldg_group.bottom() + 0.01,
                        "enemy mutator 2.0 building grid overflows group"
                    );
                    assert!(
                        l.ai_group.bottom() <= bottom_limit + 0.01,
                        "AI group {:?} overlaps bottom limit {}",
                        l.ai_group,
                        bottom_limit
                    );
                    assert!(
                        l.ai_rows[AI_VISIBLE_ROWS - 1].bottom() <= l.ai_group.bottom() + 0.01,
                        "AI rows overflow group"
                    );
                    assert!(
                        l.ai_difficulty_btns[AI_VISIBLE_ROWS - 1][2].right()
                            <= l.panel.right() + 0.01
                    );
                }
            }
        }
    }

    #[test]
    fn view_invalidates_on_atlas_generation_and_noto_change() {
        let mut state = open_state();
        let mut font_a = crate::render::bit_font::tests::make_vector_test_font();
        assert!(view::rebuild_for_test(&mut state, &font_a));
        assert!(!view::rebuild_for_test(&mut state, &font_a));

        font_a.set_noto(true);
        assert!(view::rebuild_for_test(&mut state, &font_a));
        assert!(!view::rebuild_for_test(&mut state, &font_a));

        // Switching faction theme invalidates the view too.
        let mut snap = state.snapshot().clone();
        snap.theme = CheatPanelTheme::Yuri;
        state.sync_snapshot(snap);
        assert!(view::rebuild_for_test(&mut state, &font_a));
        assert!(!view::rebuild_for_test(&mut state, &font_a));

        // A freshly constructed BitFont (as after graphics recovery / atlas reset)
        // carries a distinct atlas epoch and forces a rebuild.
        let mut font_b = crate::render::bit_font::tests::make_vector_test_font();
        font_b.set_noto(true);
        assert!(!std::sync::Weak::ptr_eq(
            &font_a.atlas_epoch(),
            &font_b.atlas_epoch()
        ));
        assert!(view::rebuild_for_test(&mut state, &font_b));
        assert!(!view::rebuild_for_test(&mut state, &font_b));
    }

    #[test]
    fn pointer_capture_preserves_external_drags_and_consumes_panel_owned_releases() {
        let mut state = open_state();
        let l = state.layout();
        let inside_x = l.panel.x + 2.0;
        let inside_y = l.panel.y + l.panel.h * 0.5;
        let outside_x = l.panel.x - 40.0;
        let outside_y = l.panel.y + 40.0;

        // Hovering over the panel does NOT hijack pointer motion (only title drag does).
        assert!(!state.pointer_moved(inside_x, inside_y));

        // Releasing an external battlefield left or right drag over the panel
        // is NOT consumed so the battlefield can finish the drag/pan.
        assert_eq!(
            state.pointer_button(inside_x, inside_y, MouseButton::Left, false),
            (false, None)
        );
        assert_eq!(
            state.pointer_button(inside_x, inside_y, MouseButton::Right, false),
            (false, None)
        );

        // Pressing empty panel interior consumes both press and outside release.
        assert_eq!(
            state.pointer_button(inside_x, inside_y, MouseButton::Left, true),
            (true, None)
        );
        assert_eq!(
            state.pointer_button(outside_x, outside_y, MouseButton::Left, false),
            (true, None)
        );

        // Pressing right button inside panel consumes outside release too.
        assert_eq!(
            state.pointer_button(inside_x, inside_y, MouseButton::Right, true),
            (true, None)
        );
        assert_eq!(
            state.pointer_button(outside_x, outside_y, MouseButton::Right, false),
            (true, None)
        );

        // Title-bar drag owns pointer_moved until release or cancel_gesture.
        let tb = l.title_bar;
        assert_eq!(
            state.pointer_button(tb.x + 12.0, tb.y + 10.0, MouseButton::Left, true),
            (true, None)
        );
        assert!(state.is_dragging());
        assert!(state.pointer_moved(tb.x + 24.0, tb.y + 20.0));
        state.cancel_gesture();
        assert!(!state.is_dragging());
        assert!(!state.pointer_moved(tb.x + 30.0, tb.y + 20.0));
        assert_eq!(
            state.pointer_button(tb.x + 30.0, tb.y + 20.0, MouseButton::Left, false),
            (false, None)
        );

        // Grabbing empty panel background/frame also moves the console freely.
        let before = state.layout().panel;
        assert_eq!(
            state.pointer_button(before.x + 3.0, before.y + before.h * 0.5, MouseButton::Left, true),
            (true, None)
        );
        assert!(state.is_dragging());
        assert!(state.pointer_moved(before.x - 47.0, before.y + before.h * 0.5 + 35.0));
        let moved = state.layout().panel;
        assert!((moved.x - (before.x - 50.0)).abs() < 0.5);
        assert!((moved.y - (before.y + 35.0)).abs() < 0.5);
        assert_eq!(
            state.pointer_button(before.x - 47.0, before.y + before.h * 0.5 + 35.0, MouseButton::Left, false),
            (true, None)
        );
        assert!(!state.is_dragging());

        // Collapsed [CHEATS] chip can also be dragged freely without opening it.
        state.set_open(false);
        let chip = state.layout().collapsed_chip;
        assert_eq!(
            state.pointer_button(chip.x + 10.0, chip.y + 10.0, MouseButton::Left, true),
            (true, None)
        );
        assert!(state.pointer_moved(chip.x - 80.0, chip.y + 60.0));
        assert!(state.is_dragging());
        assert_eq!(
            state.pointer_button(chip.x - 80.0, chip.y + 60.0, MouseButton::Left, false),
            (true, None)
        );
        assert!(!state.is_open());
        let chip_after = state.layout().collapsed_chip;
        assert!((chip_after.x - (chip.x - 90.0)).abs() < 0.5);
        assert!((chip_after.y - (chip.y + 50.0)).abs() < 0.5);
    }

    #[test]
    fn money_set_zero_damage_blur_and_reset_for_new_match() {
        let mut state = open_state();
        let l = state.layout();
        // Type "0" in MoneyAmount and click Set -> emits SetCredits(0).
        let mf = l.money_field;
        state.pointer_button(mf.x + 4.0, mf.y + 4.0, MouseButton::Left, true);
        state.pointer_button(mf.x + 4.0, mf.y + 4.0, MouseButton::Left, false);
        state.key_press(&Key::Named(NamedKey::Delete), None, false);
        state.insert_text("0");
        let set_btn = l.money_set_btn;
        state.pointer_button(set_btn.x + 4.0, set_btn.y + 4.0, MouseButton::Left, true);
        let (consumed, action) =
            state.pointer_button(set_btn.x + 4.0, set_btn.y + 4.0, MouseButton::Left, false);
        assert!(consumed);
        assert_eq!(action, Some(CheatPanelAction::SetCredits(0)));
        assert_eq!(state.data.money_input, "0");

        // Switch to Combat sub-tab (sub_tabs[2] under General), type "99" in DamageScale, blur without Enter -> reverts to "1".
        let combat_tab = l.sub_tabs[2].unwrap().1;
        state.pointer_button(combat_tab.x + 4.0, combat_tab.y + 4.0, MouseButton::Left, true);
        state.pointer_button(combat_tab.x + 4.0, combat_tab.y + 4.0, MouseButton::Left, false);
        let df = state.layout().damage_field;
        state.pointer_button(df.x + 4.0, df.y + 4.0, MouseButton::Left, true);
        state.pointer_button(df.x + 4.0, df.y + 4.0, MouseButton::Left, false);
        state.key_press(&Key::Named(NamedKey::Delete), None, false);
        state.insert_text("99");
        assert_eq!(state.data.damage_input, "99");
        assert!(state.key_escape());
        assert_eq!(state.data.damage_input, "1");

        // Submit "5" with Enter -> emits SetDamageScale(5) and persists after blur.
        state.pointer_button(df.x + 4.0, df.y + 4.0, MouseButton::Left, true);
        state.pointer_button(df.x + 4.0, df.y + 4.0, MouseButton::Left, false);
        state.key_press(&Key::Named(NamedKey::Delete), None, false);
        state.insert_text("5");
        let (_, action) = state.key_press(&Key::Named(NamedKey::Enter), None, false);
        assert_eq!(action, Some(CheatPanelAction::SetDamageScale(5)));
        state.cancel_gesture();
        assert_eq!(state.data.damage_input, "5");

        // reset_for_new_match clears all user inputs, queued actions, owner, and filters.
        state.queue_action(CheatPanelAction::ResetAll);
        state.data.spawn_search = "ZEP".to_owned();
        state.data.spawn_count_input = "2000".to_owned();
        state.data.spawn_filter = SpawnFilter::Aircraft;
        state.data.selected_spawn_owner = Some("Soviet".to_owned());
        state.reset_for_new_match();
        assert_eq!(state.data.money_input, "50000");
        assert_eq!(state.data.damage_input, "1");
        assert_eq!(state.data.spawn_search, "");
        assert_eq!(state.data.spawn_count_input, "10");
        assert_eq!(state.data.spawn_filter, SpawnFilter::All);
        assert!(state.data.selected_spawn_owner.is_none());
        assert!(!state.has_pending_actions());
    }

    #[test]
    fn focused_field_rect_and_ime_state_track_active_tab_and_field() {
        let mut state = open_state();
        assert!(state.focused_field_rect().is_none());
        assert!(state.focused_field_ime_state().is_none());

        let mf = state.layout().money_field;
        state.pointer_button(mf.x + 4.0, mf.y + 4.0, MouseButton::Left, true);
        state.pointer_button(mf.x + 4.0, mf.y + 4.0, MouseButton::Left, false);
        assert_eq!(state.focused_field_rect(), Some(mf));
        assert_eq!(state.focused_field_ime_state(), Some(("50000", 5, true)));
        state.backspace_focused();
        assert_eq!(state.focused_field_ime_state(), Some(("5000", 4, true)));

        let spawn_tab = state.layout().tabs[PrimaryTab::SpawnSw.index()].1;
        state.pointer_button(spawn_tab.x + 4.0, spawn_tab.y + 4.0, MouseButton::Left, true);
        state.pointer_button(spawn_tab.x + 4.0, spawn_tab.y + 4.0, MouseButton::Left, false);
        assert!(state.focused_field_rect().is_none());
        let sf = state.layout().spawn_search_field;
        state.pointer_button(sf.x + 4.0, sf.y + 4.0, MouseButton::Left, true);
        state.pointer_button(sf.x + 4.0, sf.y + 4.0, MouseButton::Left, false);
        state.insert_text("MTNK");
        assert_eq!(state.focused_field_rect(), Some(sf));
        assert_eq!(state.focused_field_ime_state(), Some(("MTNK", 4, false)));
    }

    #[test]
    fn spawn_search_exact_id_yields_to_explicit_row_click_and_filter() {
        let mut state = open_state();
        let rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(
            "[InfantryTypes]\n0=ADOG\n1=DOG\n[VehicleTypes]\n0=MTNK\n\
             [ADOG]\nName=Attack Dog\nStrength=100\n\
             [DOG]\nName=Attack Dog\nStrength=100\n\
             [MTNK]\nName=Grizzly Tank\nStrength=300\n",
        ))
        .unwrap();
        state.ensure_catalog(&rules, None);

        // Open Spawn tab, search "dog" -> both ADOG and DOG match, exact ID "DOG" is initial default.
        let spawn_tab = state.layout().tabs[PrimaryTab::SpawnSw.index()].1;
        state.pointer_button(spawn_tab.x + 4.0, spawn_tab.y + 4.0, MouseButton::Left, true);
        state.pointer_button(spawn_tab.x + 4.0, spawn_tab.y + 4.0, MouseButton::Left, false);
        let sf = state.layout().spawn_search_field;
        state.pointer_button(sf.x + 4.0, sf.y + 4.0, MouseButton::Left, true);
        state.pointer_button(sf.x + 4.0, sf.y + 4.0, MouseButton::Left, false);
        state.insert_text("dog");
        assert_eq!(state.data.filtered_indices.len(), 2);
        assert_eq!(state.data.resolved_spawn_id(), Some("DOG"));

        // Clicking row 0 ("ADOG") MUST override the search text's exact match on "DOG".
        let row0 = state.layout().spawn_rows[0];
        assert_eq!(
            state.data.catalog[state.data.filtered_indices[0]].id,
            "ADOG"
        );
        state.pointer_button(row0.x + 6.0, row0.y + 6.0, MouseButton::Left, true);
        state.pointer_button(row0.x + 6.0, row0.y + 6.0, MouseButton::Left, false);
        assert_eq!(state.data.resolved_spawn_id(), Some("ADOG"));

        let spawn_btn = state.layout().spawn_click_map_btn;
        state.pointer_button(spawn_btn.x + 6.0, spawn_btn.y + 6.0, MouseButton::Left, true);
        let (_, action) =
            state.pointer_button(spawn_btn.x + 6.0, spawn_btn.y + 6.0, MouseButton::Left, false);
        assert_eq!(
            action,
            Some(CheatPanelAction::ArmMapSpawn {
                type_id: "ADOG".to_owned(),
                count: 10,
                target_house: None,
                target_label: None,
            })
        );

        // Switching filter to Vehicles with "dog" still typed yields zero vehicle matches
        // rather than silently hijacking via an unrelated row.
        let veh_btn = state
            .layout()
            .spawn_filters
            .iter()
            .find(|(f, _)| *f == SpawnFilter::Vehicle)
            .unwrap()
            .1;
        state.pointer_button(veh_btn.x + 4.0, veh_btn.y + 4.0, MouseButton::Left, true);
        state.pointer_button(veh_btn.x + 4.0, veh_btn.y + 4.0, MouseButton::Left, false);
        assert!(state.data.filtered_indices.is_empty());
    }

    #[test]
    fn title_bar_double_click_resets_but_quick_drag_regrab_does_not() {
        let mut state = open_state();
        let default_panel = state.layout().panel;
        let tb = state.layout().title_bar;

        // Drag the title bar significantly, release, then immediately re-grab within 420ms.
        state.pointer_button(tb.x + 20.0, tb.y + 10.0, MouseButton::Left, true);
        assert!(state.pointer_moved(tb.x - 100.0, tb.y + 60.0));
        let dragged_panel = state.layout().panel;
        assert!((dragged_panel.x - (default_panel.x - 120.0)).abs() < 1.0);
        state.pointer_button(tb.x - 100.0, tb.y + 60.0, MouseButton::Left, false);

        // Immediate re-grab on the moved title bar must NOT falsely reset to default.
        let tb2 = state.layout().title_bar;
        state.pointer_button(tb2.x + 20.0, tb2.y + 10.0, MouseButton::Left, true);
        assert!(state.data.pos_override.is_some());
        assert!(state.data.dragging.is_some());
        state.pointer_button(tb2.x + 20.0, tb2.y + 10.0, MouseButton::Left, false);

        // A true stationary double-click on the title bar resets back to default position.
        state.pointer_button(tb2.x + 20.0, tb2.y + 10.0, MouseButton::Left, true);
        state.pointer_button(tb2.x + 20.0, tb2.y + 10.0, MouseButton::Left, false);
        assert!(state.data.pos_override.is_none());
        assert!((state.layout().panel.x - default_panel.x).abs() < 0.5);
    }

    #[test]
    fn clamped_drag_non_left_capture_banner_flip_and_collapsed_snapshot_stability() {
        let mut state = open_state();
        let tb = state.layout().title_bar;

        // Dragging way past the right/bottom edge stores a clamped override and stops
        // bumping revision on further overshoot moves.
        state.pointer_button(tb.x + 20.0, tb.y + 10.0, MouseButton::Left, true);
        assert!(state.pointer_moved(4000.0, 4000.0));
        let clamped_panel = state.layout().panel;
        assert_eq!(
            state.data.pos_override,
            Some([clamped_panel.x, clamped_panel.y])
        );
        let rev_at_edge = state.revision();
        assert!(state.pointer_moved(4500.0, 4500.0));
        assert_eq!(state.revision(), rev_at_edge);

        // Non-left button presses outside the panel while dragging are consumed (no camera pan).
        assert_eq!(
            state.pointer_button(5.0, 5.0, MouseButton::Right, true),
            (true, None)
        );
        assert_eq!(
            state.pointer_button(5.0, 5.0, MouseButton::Right, false),
            (true, None)
        );
        state.pointer_button(4500.0, 4500.0, MouseButton::Left, false);

        // Dragging the Spawn scrollbar track scrolls the list without activating title drag.
        let mut ini = String::from("[InfantryTypes]\n");
        for i in 0..20 {
            ini.push_str(&format!("{i}=U{i:02}\n"));
        }
        for i in 0..20 {
            ini.push_str(&format!("[U{i:02}]\nName=Unit {i:02}\nStrength=100\n"));
        }
        let rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(&ini)).unwrap();
        state.ensure_catalog(&rules, None);
        state.data.pos_override = None;
        let spawn_tab = state.layout().tabs[PrimaryTab::SpawnSw.index()].1;
        state.pointer_button(spawn_tab.x + 4.0, spawn_tab.y + 4.0, MouseButton::Left, true);
        state.pointer_button(spawn_tab.x + 4.0, spawn_tab.y + 4.0, MouseButton::Left, false);
        let track = state.layout().spawn_scroll_track;
        state.pointer_button(
            track.x + track.w * 0.5,
            track.y + track.h * 0.9,
            MouseButton::Left,
            true,
        );
        assert!(state.is_dragging());
        assert!(state.data.dragging.is_none());
        assert!(state.data.spawn_scroll > 0);
        state.pointer_button(
            track.x + track.w * 0.5,
            track.y + track.h * 0.9,
            MouseButton::Left,
            false,
        );

        // Collapsed chip dragged to bottom edge flips the armed spawn banner above the chip.
        state.set_open(false);
        let mut snap = state.snapshot().clone();
        snap.active_spawn_prompt = Some("CLICK MAP: 10x MTNK".to_owned());
        state.sync_snapshot(snap);
        let chip = state.layout().collapsed_chip;
        state.pointer_button(chip.x + 8.0, chip.y + 8.0, MouseButton::Left, true);
        assert!(state.pointer_moved(20.0, 2000.0));
        state.pointer_button(20.0, 2000.0, MouseButton::Left, false);
        let l = state.layout();
        assert!(
            l.collapsed_banner.bottom() <= l.collapsed_chip.y + 0.5,
            "banner {:?} should flip above chip {:?} near bottom edge",
            l.collapsed_banner,
            l.collapsed_chip
        );
        assert!(l.collapsed_banner.x >= 4.0 && l.collapsed_banner.w >= 300.0);

        // Repeated sync_collapsed_snapshot with unchanged chip fields keeps revision steady.
        let s = state.snapshot().clone();
        let rev_before = state.revision();
        state.sync_collapsed_snapshot(
            s.theme,
            s.flags,
            s.active_spawn_prompt.clone(),
            s.viewport,
            s.frame_bounds,
            s.window_size,
            s.scale,
        );
        assert_eq!(state.revision(), rev_before);
    }

    #[test]
    fn superweapons_tab_search_scroll_double_click_fire_and_grant_revoke() {
        let mut state = open_state();
        // 7 launchable superweapons (ChronoWarpSpecial PostClick and DummySpecial NoEffect excluded).
        assert_eq!(state.data.super_catalog.len(), 7);
        assert!(
            state
                .data
                .super_catalog
                .iter()
                .all(|e| e.id != "ChronoWarpSpecial" && e.id != "DummySpecial")
        );

        // Switch to SpawnSw primary tab, then Superweapons sub-tab (index 1).
        let sw_primary = state.layout().tabs[PrimaryTab::SpawnSw.index()].1;
        state.pointer_button(sw_primary.x + 4.0, sw_primary.y + 4.0, MouseButton::Left, true);
        state.pointer_button(sw_primary.x + 4.0, sw_primary.y + 4.0, MouseButton::Left, false);
        let sw_sub = state.layout().sub_tabs[1].unwrap().1;
        state.pointer_button(sw_sub.x + 4.0, sw_sub.y + 4.0, MouseButton::Left, true);
        state.pointer_button(sw_sub.x + 4.0, sw_sub.y + 4.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::Superweapons);

        // Cycle player SW recharge rate button.
        let sw_rate = state.layout().sw_player_rate_btn;
        state.pointer_button(sw_rate.x + 8.0, sw_rate.y + 8.0, MouseButton::Left, true);
        let (_, action) =
            state.pointer_button(sw_rate.x + 8.0, sw_rate.y + 8.0, MouseButton::Left, false);
        assert_eq!(action, Some(CheatPanelAction::CycleSwPlayerRate));

        // Grant All & Clear buttons emit the expected actions.
        let grant_all = state.layout().super_grant_all_btn;
        state.pointer_button(grant_all.x + 4.0, grant_all.y + 4.0, MouseButton::Left, true);
        let (_, action) =
            state.pointer_button(grant_all.x + 4.0, grant_all.y + 4.0, MouseButton::Left, false);
        assert_eq!(action, Some(CheatPanelAction::GrantAllSuperweapons));

        let clear = state.layout().super_clear_btn;
        state.pointer_button(clear.x + 4.0, clear.y + 4.0, MouseButton::Left, true);
        let (_, action) =
            state.pointer_button(clear.x + 4.0, clear.y + 4.0, MouseButton::Left, false);
        assert_eq!(action, Some(CheatPanelAction::ClearGrantedSuperweapons));

        // Wheel scroll works on Superweapons list (7 items > 6 visible rows -> max_scroll = 1).
        let list = state.layout().super_list_box;
        assert!(state.mouse_wheel(list.x + 10.0, list.y + 10.0, -1.0));
        assert_eq!(state.data.super_scroll, 1);
        assert!(state.mouse_wheel(list.x + 10.0, list.y + 10.0, 1.0));
        assert_eq!(state.data.super_scroll, 0);

        // Double-clicking row 2 (LightningStormSpecial) fires immediately.
        let row2 = state.layout().super_rows[2];
        state.pointer_button(row2.x + 8.0, row2.y + 8.0, MouseButton::Left, true);
        let (_, first) =
            state.pointer_button(row2.x + 8.0, row2.y + 8.0, MouseButton::Left, false);
        assert_eq!(first, None);
        state.pointer_button(row2.x + 8.0, row2.y + 8.0, MouseButton::Left, true);
        let (_, second) =
            state.pointer_button(row2.x + 8.0, row2.y + 8.0, MouseButton::Left, false);
        assert_eq!(
            second,
            Some(CheatPanelAction::FireSuperweapon {
                sw_id: "LightningStormSpecial".to_owned(),
            })
        );

        // Search "chrono" -> filters to Chronosphere; Grant & Revoke & Enter emit actions.
        let sf = state.layout().super_search_field;
        state.pointer_button(sf.x + 4.0, sf.y + 4.0, MouseButton::Left, true);
        state.pointer_button(sf.x + 4.0, sf.y + 4.0, MouseButton::Left, false);
        state.insert_text("chrono");
        assert_eq!(state.data.filtered_super_indices.len(), 1);
        let (consumed, enter_action) = state.key_press(&Key::Named(NamedKey::Enter), None, false);
        assert!(consumed);
        assert_eq!(
            enter_action,
            Some(CheatPanelAction::FireSuperweapon {
                sw_id: "ChronoSphereSpecial".to_owned(),
            })
        );

        let grant = state.layout().super_grant_btn;
        state.pointer_button(grant.x + 4.0, grant.y + 4.0, MouseButton::Left, true);
        let (_, action) =
            state.pointer_button(grant.x + 4.0, grant.y + 4.0, MouseButton::Left, false);
        assert_eq!(
            action,
            Some(CheatPanelAction::GrantSuperweapon {
                sw_id: "ChronoSphereSpecial".to_owned(),
            })
        );

        let revoke = state.layout().super_revoke_btn;
        state.pointer_button(revoke.x + 4.0, revoke.y + 4.0, MouseButton::Left, true);
        let (_, action) =
            state.pointer_button(revoke.x + 4.0, revoke.y + 4.0, MouseButton::Left, false);
        assert_eq!(
            action,
            Some(CheatPanelAction::RevokeSuperweapon {
                sw_id: "ChronoSphereSpecial".to_owned(),
            })
        );

        let clear_search = state.layout().super_search_clear_btn;
        state.pointer_button(clear_search.x + 4.0, clear_search.y + 4.0, MouseButton::Left, true);
        state.pointer_button(clear_search.x + 4.0, clear_search.y + 4.0, MouseButton::Left, false);
        assert!(state.data.super_search.is_empty());
        assert_eq!(state.data.filtered_super_indices.len(), 7);

        let track = state.layout().super_scroll_track;
        state.pointer_button(track.x + track.w * 0.5, track.y + track.h * 0.9, MouseButton::Left, true);
        assert!(state.is_dragging() && state.data.dragging.is_none());
        assert_eq!(state.data.super_scroll, 1);
        state.pointer_button(track.x + track.w * 0.5, track.y + track.h * 0.9, MouseButton::Left, false);
        assert!(!state.is_dragging());

        let mut snap = state.snapshot().clone();
        snap.superweapons = vec![
            SuperweaponStatusEntry { id: "NukeSpecial".into(), active: true, ready: true, suspended: false, progress_pct: 100, trainer_granted: true, stored_charges: 3 },
            SuperweaponStatusEntry { id: "IronCurtainSpecial".into(), active: true, ready: false, suspended: false, progress_pct: 42, trainer_granted: false, stored_charges: 0 },
            SuperweaponStatusEntry { id: "LightningStormSpecial".into(), active: true, ready: false, suspended: true, progress_pct: 80, trainer_granted: false, stored_charges: 0 },
        ];
        state.sync_snapshot(snap);
        let font = crate::render::bit_font::tests::make_vector_test_font();
        assert!(view::rebuild_for_test(&mut state, &font));
        assert!(!view::rebuild_for_test(&mut state, &font));

        state.data.super_search = "nuke".to_owned();
        state.reset_for_new_match();
        assert!(state.data.super_search.is_empty() && state.data.super_scroll == 0);
        assert!(state.data.selected_super_id.is_none() && state.data.super_catalog.is_empty());

        let dup_rules = RuleSet::from_ini(&IniFile::from_str(
            "[SuperWeaponTypes]\n0=ParaDropSpecial\n1=AmerParaDropSpecial\n\
             [ParaDropSpecial]\nUIName=Name:Para\nType=ParaDrop\nAction=ParaDrop\n\
             [AmerParaDropSpecial]\nUIName=Name:Para\nType=AmerParaDrop\nAction=AmerParaDrop\n",
        )).unwrap();
        let csf = crate::assets::csf_file::test_csf(&[("Name:Para", "Paradrop")]);
        let catalog = build_superweapon_catalog(&dup_rules, Some(&csf));
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[0].display_name, "Paradrop");
        assert_eq!(catalog[1].display_name, "Paradrop (AmerParaDrop)");
    }

    #[test]
    fn helper_mode_toggle_and_hero_spawn_filter() {
        let hero_rules = RuleSet::from_ini(&IniFile::from_str(
            "[InfantryTypes]\n0=E1\n1=TANY\n2=BORIS\n\
             [VehicleTypes]\n0=MTNK\n1=HERO_TANK\n2=PROTO_HVY\n\
             [E1]\nName=GI\nStrength=125\n\
             [TANY]\nName=Tanya\nStrength=350\nBuildLimit=1\n\
             [BORIS]\nName=Boris\nStrength=500\nBuildLimit=1\n\
             [MTNK]\nName=Grizzly\nStrength=300\n\
             [HERO_TANK]\nName=Prototype Heavy Tank\nStrength=5000\nBuildLimit=1\n\
             [PROTO_HVY]\nName=Heavy Prototype Tank\nStrength=640\nCost=2000\n",
        ))
        .unwrap();
        let catalog = build_spawn_catalog(&hero_rules, None);
        let heroes: Vec<&str> = catalog
            .iter()
            .filter(|e| e.is_hero)
            .map(|e| e.id.as_str())
            .collect();
        assert!(heroes.contains(&"TANY"));
        assert!(heroes.contains(&"BORIS"));
        assert!(heroes.contains(&"HERO_TANK"));
        assert!(heroes.contains(&"PROTO_HVY"));
        assert!(!heroes.contains(&"E1"));
        assert!(!heroes.contains(&"MTNK"));

        // Verify HelperModeToggle label helper
        assert_eq!(helper_ai_mode_label(false), "模式:凶残暴铺");
        assert_eq!(helper_ai_mode_label(true), "模式:正常协战");
    }

    #[test]
    fn two_level_tabs_switch_remember_and_render_all_sub_pages() {
        let mut state = open_state();
        let font = crate::render::bit_font::tests::make_vector_test_font();

        // Fixed 5 Primary Tabs.
        assert_eq!(PrimaryTab::ALL.len(), 5);
        // Default: PrimaryTab::General -> CheatTab::General with 3 sub-tabs.
        assert_eq!(state.active_tab(), CheatTab::General);
        let l = state.layout();
        assert_eq!(l.sub_tab_count, 3);
        assert_eq!(l.sub_tabs[0].unwrap().0, CheatTab::General);
        assert_eq!(l.sub_tabs[1].unwrap().0, CheatTab::AmmoRank);
        assert_eq!(l.sub_tabs[2].unwrap().0, CheatTab::Combat);

        // Click Level-2 sub-tab "弹药与晋升".
        let ar_rect = l.sub_tabs[1].unwrap().1;
        state.pointer_button(ar_rect.x + 6.0, ar_rect.y + 6.0, MouseButton::Left, true);
        state.pointer_button(ar_rect.x + 6.0, ar_rect.y + 6.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::AmmoRank);
        assert!(view::rebuild_for_test(&mut state, &font));

        // Switch to Level-1 "刷兵超武" (2 sub-tabs: 刷兵与建筑 | 超级武器).
        let spawn_primary = state.layout().tabs[PrimaryTab::SpawnSw.index()].1;
        state.pointer_button(spawn_primary.x + 6.0, spawn_primary.y + 6.0, MouseButton::Left, true);
        state.pointer_button(spawn_primary.x + 6.0, spawn_primary.y + 6.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::Spawn);
        assert_eq!(state.layout().sub_tab_count, 2);
        assert!(view::rebuild_for_test(&mut state, &font));

        // Switch back to Level-1 "综合修改" -> remembers "弹药与晋升"!
        let gen_primary = state.layout().tabs[PrimaryTab::General.index()].1;
        state.pointer_button(gen_primary.x + 6.0, gen_primary.y + 6.0, MouseButton::Left, true);
        state.pointer_button(gen_primary.x + 6.0, gen_primary.y + 6.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::AmmoRank);

        // Render and verify geometry for every PrimaryTab & SubTab.
        for primary in PrimaryTab::ALL {
            let pr = state.layout().tabs[primary.index()].1;
            state.pointer_button(pr.x + 6.0, pr.y + 6.0, MouseButton::Left, true);
            state.pointer_button(pr.x + 6.0, pr.y + 6.0, MouseButton::Left, false);
            for (idx, &sub) in primary.sub_tabs().iter().enumerate() {
                let sr = state.layout().sub_tabs[idx].unwrap().1;
                state.pointer_button(sr.x + 6.0, sr.y + 6.0, MouseButton::Left, true);
                state.pointer_button(sr.x + 6.0, sr.y + 6.0, MouseButton::Left, false);
                assert_eq!(state.active_tab(), sub);
                let cur = state.layout();
                assert!(cur.footer.bottom() <= cur.panel.bottom() + 0.01);
                view::rebuild_for_test(&mut state, &font);
            }
        }
    }

    #[test]
    fn building_and_faction_spawn_filters_exclude_civilian_props_and_keep_tech_neutral() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[BuildingTypes]\n0=GAPOWR\n1=NAPOWR\n2=YAPOWR\n3=S4POWR\n4=CAOILD\n5=CAHOSP\n6=CAHOUSE1\n7=GALITE01\n8=DUMMYBLDG\n\
             [GAPOWR]\nName=Allied Power Plant\nStrength=750\nTechLevel=1\nCost=800\nPower=200\nOwner=Americans\n\
             [NAPOWR]\nName=Tesla Reactor\nStrength=750\nTechLevel=1\nCost=600\nPower=150\nOwner=Russians\n\
             [YAPOWR]\nName=Bio Reactor\nStrength=750\nTechLevel=1\nCost=600\nPower=150\nOwner=YuriCountry\n\
             [S4POWR]\nName=Windtrap\nStrength=750\nTechLevel=1\nCost=600\nPower=150\nOwner=FourthCountry\n\
             [CAOILD]\nName=Tech Oil Derrick\nStrength=1000\nTechLevel=-1\nCapturable=yes\nNeedsEngineer=yes\nProduceCashAmount=20\n\
             [CAHOSP]\nName=Tech Hospital\nStrength=1000\nTechLevel=-1\nCapturable=yes\nNeedsEngineer=yes\nHospital=yes\n\
             [CAHOUSE1]\nName=Civilian House\nStrength=400\nTechLevel=-1\nCivilian=yes\nCanOccupyFire=yes\n\
             [GALITE01]\nName=Light Post\nStrength=50\nTechLevel=-1\n\
             [DUMMYBLDG]\nName=Dummy Trigger\nStrength=100\nTechLevel=-1\nInsignificant=yes\n",
        )).unwrap();

        let catalog = build_spawn_catalog(&rules, None);
        let ids: Vec<&str> = catalog.iter().map(|e| e.id.as_str()).collect();
        for ok_id in ["GAPOWR", "NAPOWR", "YAPOWR", "S4POWR", "CAOILD", "CAHOSP"] {
            assert!(ids.contains(&ok_id), "missing {ok_id}");
        }
        assert!(!ids.contains(&"CAHOUSE1") && !ids.contains(&"GALITE01") && !ids.contains(&"DUMMYBLDG"));

        let mut state = open_state();
        state.ensure_catalog(&rules, None);
        let spawn_tab = state.layout().tabs[PrimaryTab::SpawnSw.index()].1;
        state.pointer_button(spawn_tab.x + 5.0, spawn_tab.y + 5.0, MouseButton::Left, true);
        state.pointer_button(spawn_tab.x + 5.0, spawn_tab.y + 5.0, MouseButton::Left, false);

        let bldg_btn = state.layout().spawn_filters.iter().find(|(f, _)| *f == SpawnFilter::Building).unwrap().1;
        state.pointer_button(bldg_btn.x + 4.0, bldg_btn.y + 4.0, MouseButton::Left, true);
        state.pointer_button(bldg_btn.x + 4.0, bldg_btn.y + 4.0, MouseButton::Left, false);
        let tech_btn = state.layout().spawn_factions.iter().find(|(f, _)| *f == SpawnFaction::TechNeutral).unwrap().1;
        state.pointer_button(tech_btn.x + 4.0, tech_btn.y + 4.0, MouseButton::Left, true);
        state.pointer_button(tech_btn.x + 4.0, tech_btn.y + 4.0, MouseButton::Left, false);

        let matched: Vec<&str> = state.data.filtered_indices.iter().map(|&i| state.data.catalog[i].id.as_str()).collect();
        assert_eq!(matched, vec!["CAHOSP", "CAOILD"]);
    }

    #[test]
    fn spawn_catalog_narrows_multi_owner_buildings_cross_prefix_and_animals() {
        let ini_str = "\
[Sides]\nGDI=AlliedSubA,AlliedSubB,AlliedSubC\nNod=SovietSubA,SovietSubB,SovietSubC\nThirdSide=FactionC1,FactionC2,FactionC3\nFourthSide=FactionD1,FactionD2,FactionD3\n\
[BuildingTypes]\n0=GACNST\n1=GAPILE\n2=GAWEAP\n3=NASAM\n4=NACLON\n5=GAFWLL\n6=NAWEAP\n7=CAAIRP\n\
[InfantryTypes]\n0=ADOG\n1=DOG\n2=COW\n3=SIDE4_HERO\n\
[GACNST]\nStrength=1000\nOwner=AlliedSubA,AlliedSubB,AlliedSubC\n\
[GAPILE]\nStrength=600\nOwner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1\nPrerequisite=GACNST\nTechLevel=1\n\
[GAWEAP]\nStrength=1000\nOwner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1\nPrerequisite=GACNST\nTechLevel=3\n\
[NASAM]\nStrength=600\nOwner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1\nPrerequisite=GAPILE,GACNST\nTechLevel=5\n\
[NACLON]\nStrength=1000\nOwner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1\nPrerequisite=YACNST\nTechLevel=9\n\
[GAFWLL]\nStrength=400\nOwner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1\nPrerequisite=YACNST\nTechLevel=2\n\
[NAWEAP]\nStrength=1000\nOwner=AlliedSubA,AlliedSubB,AlliedSubC,SovietSubA,SovietSubB,SovietSubC,FactionC1,FactionD1\nPrerequisite=NACNST\nTechLevel=3\n\
[CAAIRP]\nStrength=1000\nOwner=AlliedSubA,SovietSubA,FactionC1\nTechLevel=11\nCapturable=yes\nNeedsEngineer=yes\n\
[ADOG]\nStrength=100\nOwner=AlliedSubA,SovietSubA,FactionC1,FactionD1\nPrerequisite=GAPILE\nTechLevel=2\n\
[DOG]\nStrength=100\nOwner=AlliedSubA,SovietSubA,FactionC1,FactionD1\nPrerequisite=NAHAND\nTechLevel=2\n\
[COW]\nStrength=50\nOwner=AlliedSubA,SovietSubA,FactionC1\nTechLevel=11\n\
[SIDE4_HERO]\nStrength=450\nCost=1800\nBuildLimit=1\nC4=yes\nOwner=FactionD1\nTechLevel=10\n";
        let ini = crate::rules::ini_parser::IniFile::from_str(ini_str);
        let manifest = crate::rules::base_tech_manifest::BaseTechManifest::from_base_ini(&ini);
        let mut rules = RuleSet::from_ini(&ini).unwrap();
        rules.set_base_tech_manifest(manifest);
        let catalog = build_spawn_catalog(&rules, None);
        let mask_of = |id: &str| {
            catalog.iter().find(|e| e.id.eq_ignore_ascii_case(id)).map(|e| e.faction_mask).unwrap_or(0)
        };
        assert_eq!(mask_of("GAWEAP"), 1 << 0, "GAWEAP must appear ONLY in Allied");
        assert_eq!(mask_of("NASAM"), 1 << 0, "NASAM Patriot must appear ONLY in Allied");
        assert_eq!(mask_of("ADOG"), 1 << 0, "ADOG must appear ONLY in Allied");
        assert_eq!(mask_of("NAWEAP"), 1 << 1, "NAWEAP must appear ONLY in Soviet");
        assert_eq!(mask_of("DOG"), 1 << 1, "DOG must appear ONLY in Soviet");
        assert_eq!(mask_of("NACLON"), 1 << 2, "NACLON must appear ONLY in Side 2");
        assert_eq!(mask_of("GAFWLL"), 1 << 2, "GAFWLL must appear ONLY in Side 2");
        assert_eq!(mask_of("CAAIRP"), 1 << 4, "CAAIRP must appear ONLY in TechNeutral");
        assert_eq!(mask_of("COW"), 1 << 4, "COW animal must appear ONLY in TechNeutral");
        let hero_entry = catalog.iter().find(|e| e.id == "SIDE4_HERO").unwrap();
        assert_eq!(hero_entry.faction_mask, 1 << 3, "SIDE4_HERO must map to Side 3");
        assert!(hero_entry.is_hero, "SIDE4_HERO must appear under Hero filter");
    }

    #[test]
    fn clean_recording_mode_hides_collapsed_chip_and_ignores_clicks() {
        let mut state = CheatPanelState::new();
        state.set_admitted(true);
        let mut snap = state.snapshot().clone();
        snap.flags.clean_recording_mode = true;
        state.sync_snapshot(snap);

        let chip = state.layout().collapsed_chip;
        assert!(!state.contains_point(chip.x + 4.0, chip.y + 4.0));
        assert_eq!(
            state.pointer_button(chip.x + 4.0, chip.y + 4.0, MouseButton::Left, true),
            (false, None)
        );
        // Ctrl+Alt+C (toggle_open) still opens the panel even in clean recording mode.
        assert!(state.toggle_open());
        assert!(state.is_open());
    }

    #[test]
    fn wave2_ai_doctrine_armory2_and_enemy_mutators2_interact_and_render() {
        use crate::sim::ai_doctrine::AiBeaconKind;
        let mut state = open_state();
        let font = crate::render::bit_font::tests::make_vector_test_font();

        // 1. HelperAi -> AI预设与投放: allegiance, side, 40 doctrines, decoupled mode & speed.
        let helper_tab = state.layout().tabs[PrimaryTab::HelperAi.index()].1;
        state.pointer_button(helper_tab.x + 5.0, helper_tab.y + 5.0, MouseButton::Left, true);
        state.pointer_button(helper_tab.x + 5.0, helper_tab.y + 5.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::HelperDeploy);
        assert_eq!(CheatTab::HelperDeploy.label(), "AI预设与投放");

        let l = state.layout();
        let enemy_al = l.ai_allegiance_btns[1].1;
        state.pointer_button(enemy_al.x + 4.0, enemy_al.y + 4.0, MouseButton::Left, true);
        let (_, act) =
            state.pointer_button(enemy_al.x + 4.0, enemy_al.y + 4.0, MouseButton::Left, false);
        assert_eq!(
            act,
            Some(CheatPanelAction::AiSetAllegiance(
                AiSpawnAllegiance::EnemyReinforcement
            ))
        );

        let soviet_btn = l.ai_side_btns[1].1;
        state.pointer_button(soviet_btn.x + 4.0, soviet_btn.y + 4.0, MouseButton::Left, true);
        let (_, act) =
            state.pointer_button(soviet_btn.x + 4.0, soviet_btn.y + 4.0, MouseButton::Left, false);
        assert_eq!(act, Some(CheatPanelAction::AiSelectSide(1)));

        let doc9 = l.ai_doctrine_btns[9];
        state.pointer_button(doc9.x + 4.0, doc9.y + 4.0, MouseButton::Left, true);
        let (_, act) = state.pointer_button(doc9.x + 4.0, doc9.y + 4.0, MouseButton::Left, false);
        assert!(matches!(act, Some(CheatPanelAction::AiSelectDoctrine(_))));

        let bug_mode = l.ai_build_mode_btns[1].1;
        state.pointer_button(bug_mode.x + 4.0, bug_mode.y + 4.0, MouseButton::Left, true);
        let (_, act) =
            state.pointer_button(bug_mode.x + 4.0, bug_mode.y + 4.0, MouseButton::Left, false);
        assert_eq!(
            act,
            Some(CheatPanelAction::AiSetBuildMode(AiBuildMode::BugRush))
        );

        let speed_4x = l.ai_prod_speed_btns[2].1;
        state.pointer_button(speed_4x.x + 4.0, speed_4x.y + 4.0, MouseButton::Left, true);
        let (_, act) =
            state.pointer_button(speed_4x.x + 4.0, speed_4x.y + 4.0, MouseButton::Left, false);
        assert_eq!(
            act,
            Some(CheatPanelAction::AiSetProdSpeed(AiProdSpeed::Ultra4x))
        );
        assert!(view::rebuild_for_test(&mut state, &font));

        // 2. HelperAi -> AI策略与脚本: script profiles, fighter AA boost, 8 beacons + revoke.
        let strat_sub = state.layout().sub_tabs[1].unwrap().1;
        state.pointer_button(strat_sub.x + 5.0, strat_sub.y + 5.0, MouseButton::Left, true);
        state.pointer_button(strat_sub.x + 5.0, strat_sub.y + 5.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::WarDirector);
        assert_eq!(CheatTab::WarDirector.label(), "AI策略与脚本");

        let mut snap = state.snapshot().clone();
        let b1 = snap
            .ai_doctrine
            .add_beacon(AiBeaconKind::GroundAttack, (40, 50))
            .unwrap();
        let _b2 = snap
            .ai_doctrine
            .add_beacon(AiBeaconKind::AirSuperiority, (80, 90))
            .unwrap();
        state.sync_snapshot(snap);
        assert!(view::rebuild_for_test(&mut state, &font));

        let rev0 = state.layout().ai_beacon_revoke_btns[0];
        state.pointer_button(rev0.x + 4.0, rev0.y + 4.0, MouseButton::Left, true);
        let (_, act) = state.pointer_button(rev0.x + 4.0, rev0.y + 4.0, MouseButton::Left, false);
        assert_eq!(act, Some(CheatPanelAction::RemoveTacticalBeacon(b1.id)));

        // 3. TechArmory -> Armory 2.0: faction selector, slot cycle/reset, active slot badge.
        let tech_tab = state.layout().tabs[PrimaryTab::TechArmory.index()].1;
        state.pointer_button(tech_tab.x + 5.0, tech_tab.y + 5.0, MouseButton::Left, true);
        state.pointer_button(tech_tab.x + 5.0, tech_tab.y + 5.0, MouseButton::Left, false);
        let arm_sub = state.layout().sub_tabs[1].unwrap().1;
        state.pointer_button(arm_sub.x + 5.0, arm_sub.y + 5.0, MouseButton::Left, true);
        state.pointer_button(arm_sub.x + 5.0, arm_sub.y + 5.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::Armory);

        let side_fourth = state.layout().armory_side_btns[3];
        state.pointer_button(side_fourth.x + 4.0, side_fourth.y + 4.0, MouseButton::Left, true);
        state.pointer_button(side_fourth.x + 4.0, side_fourth.y + 4.0, MouseButton::Left, false);
        assert_eq!(state.data.armory_side, 3);
        let cyc0 = state.layout().armory_slot_cycle_btns[0];
        state.pointer_button(cyc0.x + 4.0, cyc0.y + 4.0, MouseButton::Left, true);
        let (_, act) = state.pointer_button(cyc0.x + 4.0, cyc0.y + 4.0, MouseButton::Left, false);
        assert_eq!(
            act,
            Some(CheatPanelAction::ArmoryCycleSlot("side4_infantry".to_owned()))
        );
        assert!(view::rebuild_for_test(&mut state, &font));

        // 4. Mutators -> Enemy Mutators 2.0: Avenger (8), Transmutation (9), Tower Rush (10).
        let mut_tab = state.layout().tabs[PrimaryTab::Mutators.index()].1;
        state.pointer_button(mut_tab.x + 5.0, mut_tab.y + 5.0, MouseButton::Left, true);
        state.pointer_button(mut_tab.x + 5.0, mut_tab.y + 5.0, MouseButton::Left, false);
        let emut_sub = state.layout().sub_tabs[1].unwrap().1;
        state.pointer_button(emut_sub.x + 5.0, emut_sub.y + 5.0, MouseButton::Left, true);
        state.pointer_button(emut_sub.x + 5.0, emut_sub.y + 5.0, MouseButton::Left, false);
        assert_eq!(state.active_tab(), CheatTab::EnemyMutators);

        let avenger_btn = state.layout().emut_combat_btns[4];
        state.pointer_button(avenger_btn.x + 4.0, avenger_btn.y + 4.0, MouseButton::Left, true);
        let (_, act) = state.pointer_button(
            avenger_btn.x + 4.0,
            avenger_btn.y + 4.0,
            MouseButton::Left,
            false,
        );
        assert_eq!(act, Some(CheatPanelAction::EnemyMutToggle(8)));

        let tower_btn = state.layout().emut_bldg_btns[4];
        state.pointer_button(tower_btn.x + 4.0, tower_btn.y + 4.0, MouseButton::Left, true);
        let (_, act) = state.pointer_button(
            tower_btn.x + 4.0,
            tower_btn.y + 4.0,
            MouseButton::Left,
            false,
        );
        assert_eq!(act, Some(CheatPanelAction::EnemyMutToggle(10)));
        assert!(view::rebuild_for_test(&mut state, &font));

        // Verify 4-line bilingual notice footer fits completely without ellipsis truncation
        // and carries all required markers (gamemd.exe/Syringe, mentalomega.com, MO, Issues URL).
        let joined = CONSOLE_ISOLATION_NOTICE_LINES.join("\n");
        for marker in [
            "gamemd.exe/Syringe",
            "https://mentalomega.com",
            "心灵终结",
            "请至本仓Issues反馈",
            "Mental Omega",
            "mod bugs upstream",
            "report at:",
            "https://github.com/Yanami-manba/iron-sandbox/issues",
        ] {
            assert!(
                joined.contains(marker),
                "console notice footer missing marker {marker:?}"
            );
        }
        let l = state.layout();
        let eff_s = (l.scale * CONSOLE_ISOLATION_FONT_SCALE).max(0.35);
        for (idx, line) in CONSOLE_ISOLATION_NOTICE_LINES.iter().enumerate() {
            let inset_rect = l.disclaimer_rects[idx].inset(4.0 * l.scale, 0.5 * l.scale);
            let max_font_w = ((inset_rect.w / eff_s).floor() as u32).max(1);
            assert!(
                font.text_width(line) <= max_font_w,
                "footer line {idx} ({} px > {max_font_w} px) would truncate: {line:?}",
                font.text_width(line)
            );
        }
    }

    #[test]
    fn events_rts_qol_buttons_and_double_confirm_instant_win_work() {
        let mut state = open_state();
        let font = crate::render::bit_font::tests::make_vector_test_font();

        let mut_tab = state.layout().tabs[PrimaryTab::Mutators.index()].1;
        state.pointer_button(mut_tab.x + 5.0, mut_tab.y + 5.0, MouseButton::Left, true);
        state.pointer_button(mut_tab.x + 5.0, mut_tab.y + 5.0, MouseButton::Left, false);
        let events_sub = state.layout().sub_tabs[2].unwrap().1;
        state.pointer_button(
            events_sub.x + 5.0,
            events_sub.y + 5.0,
            MouseButton::Left,
            true,
        );
        state.pointer_button(
            events_sub.x + 5.0,
            events_sub.y + 5.0,
            MouseButton::Left,
            false,
        );
        assert_eq!(state.active_tab(), CheatTab::EventsRts);
        assert!(view::rebuild_for_test(&mut state, &font));

        let click_btn = |state: &mut CheatPanelState, rect: PanelRect| {
            state.pointer_button(rect.x + 4.0, rect.y + 4.0, MouseButton::Left, true);
            state
                .pointer_button(rect.x + 4.0, rect.y + 4.0, MouseButton::Left, false)
                .1
        };

        let l = state.layout();
        assert!(l.dir_qol_group.bottom() <= l.footer.y);
        assert_eq!(
            click_btn(&mut state, l.dir_protect_sel_btn),
            Some(CheatPanelAction::ToggleProtectSelected)
        );
        assert_eq!(
            click_btn(&mut state, l.dir_protect_map_btn),
            Some(CheatPanelAction::ArmProtectEntityOnMap)
        );
        assert_eq!(
            click_btn(&mut state, l.dir_protect_clr_btn),
            Some(CheatPanelAction::ClearProtectedEntities)
        );
        assert_eq!(
            click_btn(&mut state, l.dir_ai_squad_rec_btn),
            Some(CheatPanelAction::RecordCustomAiSquad)
        );
        assert_eq!(
            click_btn(&mut state, l.dir_ai_squad_clr_btn),
            Some(CheatPanelAction::ClearCustomAiSquad)
        );

        // First click on Instant Win arms confirmation without triggering victory.
        assert_eq!(click_btn(&mut state, l.dir_instant_win_btn), None);
        assert!(state.data.instant_win_confirm_armed());
        assert!(view::rebuild_for_test(&mut state, &font));

        // Clicking an unrelated button disarms the confirmation window.
        let _ = click_btn(&mut state, l.dir_ai_squad_clr_btn);
        assert!(!state.data.instant_win_confirm_armed());

        // Two consecutive clicks on Instant Win confirm and emit InstantWinMatch.
        assert_eq!(click_btn(&mut state, l.dir_instant_win_btn), None);
        assert!(state.data.instant_win_confirm_armed());
        assert_eq!(
            click_btn(&mut state, l.dir_instant_win_btn),
            Some(CheatPanelAction::InstantWinMatch)
        );
        assert!(!state.data.instant_win_confirm_armed());

        // Dynamic quick_tech_units in snapshot drive TechLoadout button clicks and rendering,
        // while empty quick_tech_units falls back to QUICK_TECH_UNITS.
        let tech_tab = state.layout().tabs[PrimaryTab::TechArmory.index()].1;
        let _ = click_btn(&mut state, tech_tab);
        assert_eq!(state.active_tab(), CheatTab::TechLoadout);
        let q0 = state.layout().tech_quick_btns[0];
        assert_eq!(
            click_btn(&mut state, q0),
            Some(CheatPanelAction::TechToggleCustomUnit("TANY".to_owned()))
        );
        let mut snap = state.snapshot().clone();
        snap.quick_tech_units = vec![
            ("CUSTOM_HERO_A".to_owned(), "特种英雄A".to_owned()),
            ("CUSTOM_TANK_B".to_owned(), "重型原型车B".to_owned()),
        ];
        state.sync_snapshot(snap);
        assert!(view::rebuild_for_test(&mut state, &font));
        let q5 = state.layout().tech_quick_btns[5];
        assert_eq!(
            click_btn(&mut state, q0),
            Some(CheatPanelAction::TechToggleCustomUnit("CUSTOM_HERO_A".to_owned()))
        );
        assert_eq!(click_btn(&mut state, q5), None);
    }
}
