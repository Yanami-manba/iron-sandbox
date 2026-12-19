// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Opt-in offline trainer, adapted from @1372704087's PR #2083.
//!
//! This intentionally changes gameplay only when the app explicitly admits an
//! offline session (Skirmish or Campaign with Allow cheat codes enabled, or an
//! active `debug-tools` session). Construction, load, replay, and network
//! contexts deny all writes, and trainer state is never saved as control state.
//! Per-entity event logging remains behind `debug-tools`.
//! Effects use their existing owners. In particular invincibility never
//! rewrites Iron Curtain timers, and power keeps its real assessed totals.

use crate::sim::entity_store::EntityStore;
use crate::sim::houses::Houses;
use crate::sim::intern::InternedId;
use crate::sim::power_system::PowerStates;
use crate::sim::scenario_session::ScenarioSession;
#[cfg(feature = "debug-tools")]
use crate::sim::world::ObjectSubstrate;
use crate::sim::world::Simulation;
use crate::sim::world::entities_mut_and_interner;
use crate::sim::world::gated::DebugTools;

#[path = "cheats_general_ai.rs"]
mod cheats_general_ai;
#[path = "cheats_strategic_airdrop.rs"]
mod cheats_strategic_airdrop;
#[path = "cheats_marshal_events.rs"]
mod cheats_marshal_events;
#[path = "cheats_script_leases.rs"]
mod cheats_script_leases;
#[cfg(all(test, tests_sim_c_g))]
#[path = "cheats_perf_bench_tests.rs"]
mod cheats_perf_bench_tests;
#[cfg(all(test, tests_sim_c_g))]
#[path = "headless_stress_and_interface_tests.rs"]
mod headless_stress_and_interface_tests;

#[derive(Debug, Clone)]
pub(super) enum FrontlinePushTarget {
    None,
    Fixed((u16, u16)),
    Beacons(Vec<(u16, u16)>),
}

pub const MAX_MONEY_TARGET: i32 = 1_000_000_000;
pub const MAX_DAMAGE_SCALE: u16 = 100;

/// Original contributor's wire switches, all inert by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CheatFlags {
    pub infinite_money: bool,
    pub money_target: i32,
    pub infinite_power: bool,
    pub instant_build: bool,
    pub invincible: bool,
    pub damage_scale: u16,
    pub reveal_map: bool,
    /// Skip technology/country/prerequisite gates, retaining build limits.
    pub tech_all: bool,
    /// Lift the normal technology-level cap, retaining other gates.
    pub tech_boost: bool,
    /// Skip ground/proximity admission, retaining occupancy and map bounds.
    pub build_anywhere: bool,
    /// Keep all granted superweapons of the local player charged to 100% Ready.
    pub instant_superweapons: bool,
    /// A harvester cuts a bale without lowering the cell's ore density, so an
    /// ore field never runs dry. Only the harvest path reads it; craters and
    /// other reduction sources still remove ore.
    pub infinite_ore: bool,
    /// Enable optional offline engine and AI compatibility behavior.
    pub compat_sandbox_fixes: bool,
    /// Allow local units and structures with Trainable=no to gain kill XP.
    pub untrainable_gain_xp: bool,
    /// Percent of a refinery deposit a computer house is paid. `None` keeps the
    /// retail payment, so older payloads and snapshots decode unchanged.
    pub ai_income_pct: Option<u16>,
    // --- Single-player sandbox & QoL extensions ---
    /// Skip per-type BuildLimit checks for the local player (`无视建造数量上限`).
    pub ignore_build_limit: bool,
    /// Game simulation speed multiplier mode: `0=0.5x, 1=1x(default), 2=2x, 3=4x`.
    pub game_speed_mode: u8,
    /// Which production queues receive `build_speed_mode`: `0=建筑+单位, 1=仅建筑, 2=仅单位`.
    pub build_speed_scope: u8,
    /// Aircraft / ammo-clipped player units never consume ammo (`空军免返航`).
    pub air_no_reload: bool,
    /// Player weapon ROF cooldown scale in tenths: `10=1.0x (default)` down to `1=0.1x (10x fire rate)`.
    pub rof_scale_tenths: u8,
    /// Player SpawnManager sub-unit / missile regeneration multiplier: `0=1x, 1=2x, 2=4x, 3=8x, 4=秒重生`.
    pub spawn_regen_mult: u8,
    /// Enable Overcap Veterancy progression (`Lv.3 王牌 / Lv.4 传奇 / Lv.5 战神`).
    pub overcap_vet_enabled: bool,
    /// Starting rank (`0..=5`) for newly produced player units (and trainer-spawned units when `spawn_inherit_rank` is true).
    pub initial_vet_level: u8,
    /// Hospital / service depot / airfield / mechanic / building & veteran heal rate multiplier:
    /// `0=1x, 1=2x, 2=3x, 3=5x, 4=10x`.
    pub heal_rate_mult: u8,
    /// Trainer-spawned player units inherit `initial_vet_level` (`刷兵继承出厂军衔`).
    pub spawn_inherit_rank: bool,
    /// Player superweapon recharge rate: `0=0.5x, 1=1x(default), 2=2x, 3=4x, 4=8x, 5=极速`.
    pub sw_player_rate: u8,
    /// Allied / Helper AI superweapon recharge rate: `0=禁用, 1=0.5x, 2=1x(default), 3=2x, 4=4x`.
    pub sw_ally_rate: u8,
    /// Enemy AI superweapon recharge rate: `0=禁用, 1=0.5x, 2=1x(default), 3=2x, 4=4x`.
    pub sw_enemy_rate: u8,
    /// Player superweapon stockpile cap: `0=关闭, 3=3发, 5=5发, 10=10发, 99=99发`.
    pub sw_charge_cap: u8,
    /// Superweapon Shift+Drag formation mode: `0=自由画笔, 1=直线轰炸, 2=矩形覆盖, 3=圆形阵型`.
    pub sw_formation_mode: u8,
    /// Superweapon formation spacing in cells: `4, 6(default), 8, 12`.
    pub sw_formation_spacing: u8,
    /// Protect ore/gems, tech oil derricks, and tech hospitals during dynamic AI clutter bulldozing (default `true`).
    pub protect_ore_and_tech_oil: bool,
    /// Global trainer hotkeys master switch (default `true`; when `false`, only `Ctrl+Alt+C` remains active).
    pub global_hotkeys_enabled: bool,
    /// Hide the floating top-right trainer badge for clean recording (default `false`).
    pub clean_recording_mode: bool,
    pub one_hit_kill: bool,
    pub infinite_ammo: bool,
    pub auto_repair_buildings: bool,
    pub auto_repair_units: bool,
    pub auto_repeat_prod: bool,
    /// Player-only build acceleration mode:
    /// 0=Vanilla 1x, 1=2x, 2=5x, 3=10x, 4=Instant (0-cooldown).
    pub build_speed_mode: u8,
    /// Chrono-warp freshly exited player mobile units clear of the factory door
    /// so high-speed / instant build never jams War Factories or Barracks.
    pub chrono_factory_exit: bool,
    /// Allow building structures and deploying MCVs on top of destroyed building
    /// rubble, neutral urban ruins, trees/rocks, and debris overlays (auto-clearing
    /// them on placement). Applies to player and player's Helper AI houses.
    pub build_on_ruins: bool,
    /// Allied Helper AI tactical stance: 0=Balanced, 1=Defensive Escort, 2=All-Out Assault.
    pub helper_ai_stance: u8,
    /// Faction choice for next deployed Helper AI:
    /// 0=MatchPlayer, 1=Allied(0), 2=Soviet(1), 3=ThirdSide(2), 4=FourthSide(3), 5=Random4.
    pub helper_ai_faction: u8,
    /// Auxiliary Helper AI power profile:
    /// false (default) = Brutal Blitz (凶残暴铺: +1000% sprint, 4x hyper-build, cross-cliff, auto-bulldoze, unlimited SW)
    /// true            = Normal Co-op (正常协战: vanilla 1x build speed, normal tech/factory caps, no cross-cliff/bulldoze cheat)
    pub helper_ai_normal_mode: bool,
    /// Dynamic Battlefield Director toggles (all default OFF).
    pub director_crate_drops: bool,
    pub director_ally_waves: bool,
    pub director_enemy_waves: bool,
    /// Automatically replenish player combat units up to the saved army template.
    pub army_template_enabled: bool,
    // --- Challenge mutators (0=PlayerOnly, 1=Shared, 2=EnemyOnly) ---
    pub mutator_scope: u8,
    /// Steel Great Wall death Iron Curtain splash radius in cells (0 = default 3, valid 1..=12).
    pub mut_iron_radius: u8,
    /// Steel Great Wall Iron Curtain duration in seconds (0 = default 14s / 210f, valid 4..=40s).
    pub mut_iron_duration_secs: u16,
    pub mut_nuclear_surge: bool,
    pub mut_death_iron_curtain: bool,
    pub mut_anti_mind_control: bool,
    pub mut_perma_iron_curtain: bool,
    pub mut_perma_force_shield: bool,
    pub mut_stealth_army: bool,
    pub mut_last_stand: bool,
    pub mut_vampiric: bool,
    pub mut_rapid_vet: bool,
    pub mut_heroic_aura: bool,
    pub mut_thorns: bool,
    // --- Precision MicroPilot co-pilot ---
    pub micro_enabled: bool,
    pub micro_auto_retreat: bool,
    pub micro_harvester_rescue: bool,
    pub micro_auto_engage: bool,
}

impl Default for CheatFlags {
    fn default() -> Self {
        Self {
            infinite_money: false,
            money_target: 0,
            infinite_power: false,
            instant_build: false,
            invincible: false,
            damage_scale: 0,
            reveal_map: false,
            tech_all: false,
            tech_boost: false,
            build_anywhere: false,
            instant_superweapons: false,
            infinite_ore: false,
            compat_sandbox_fixes: false,
            untrainable_gain_xp: false,
            ai_income_pct: None,
            ignore_build_limit: false,
            game_speed_mode: 1,
            build_speed_scope: 0,
            air_no_reload: false,
            rof_scale_tenths: 10,
            spawn_regen_mult: 0,
            overcap_vet_enabled: false,
            initial_vet_level: 0,
            heal_rate_mult: 0,
            spawn_inherit_rank: false,
            sw_player_rate: 1,
            sw_ally_rate: 2,
            sw_enemy_rate: 2,
            sw_charge_cap: 0,
            sw_formation_mode: 0,
            sw_formation_spacing: 6,
            protect_ore_and_tech_oil: true,
            global_hotkeys_enabled: true,
            clean_recording_mode: false,
            one_hit_kill: false,
            infinite_ammo: false,
            auto_repair_buildings: false,
            auto_repair_units: false,
            auto_repeat_prod: false,
            build_speed_mode: 0,
            chrono_factory_exit: false,
            build_on_ruins: false,
            helper_ai_stance: 0,
            helper_ai_faction: 0,
            helper_ai_normal_mode: false,
            director_crate_drops: false,
            director_ally_waves: false,
            director_enemy_waves: false,
            army_template_enabled: false,
            mutator_scope: 0,
            mut_iron_radius: 0,
            mut_iron_duration_secs: 0,
            mut_nuclear_surge: false,
            mut_death_iron_curtain: false,
            mut_anti_mind_control: false,
            mut_perma_iron_curtain: false,
            mut_perma_force_shield: false,
            mut_stealth_army: false,
            mut_last_stand: false,
            mut_vampiric: false,
            mut_rapid_vet: false,
            mut_heroic_aura: false,
            mut_thorns: false,
            micro_enabled: false,
            micro_auto_retreat: false,
            micro_harvester_rescue: false,
            micro_auto_engage: false,
        }
    }
}

/// Trainer percent range for [`CheatFlags::ai_income_pct`]. The lower bound
/// keeps a computer's income meaningful; the upper one keeps deposits inside
/// an i32 after scaling.
pub const AI_INCOME_PCT_MIN: u16 = 25;
pub const AI_INCOME_PCT_MAX: u16 = 400;
pub const MUT_IRON_RADIUS_MIN: u8 = 1;
pub const MUT_IRON_RADIUS_MAX: u8 = 12;
pub const DEFAULT_MUT_IRON_RADIUS: u8 = 3;
pub const MUT_IRON_DURATION_SECS_MIN: u16 = 4;
pub const MUT_IRON_DURATION_SECS_MAX: u16 = 40;
pub const DEFAULT_MUT_IRON_DURATION_SECS: u16 = 14;

impl CheatFlags {
    fn normalized(mut self) -> Self {
        self.money_target = self.money_target.clamp(0, MAX_MONEY_TARGET);
        self.damage_scale = self.damage_scale.min(MAX_DAMAGE_SCALE);
        self.mutator_scope = self.mutator_scope.min(2);
        if self.mut_iron_radius != 0 {
            self.mut_iron_radius = self
                .mut_iron_radius
                .clamp(MUT_IRON_RADIUS_MIN, MUT_IRON_RADIUS_MAX);
        }
        if self.mut_iron_duration_secs != 0 {
            self.mut_iron_duration_secs = self
                .mut_iron_duration_secs
                .clamp(MUT_IRON_DURATION_SECS_MIN, MUT_IRON_DURATION_SECS_MAX);
        }
        self.build_speed_mode = self.build_speed_mode.min(4);
        self.build_speed_scope = self.build_speed_scope.min(2);
        self.game_speed_mode = self.game_speed_mode.min(3);
        self.rof_scale_tenths = if self.rof_scale_tenths == 0 {
            10
        } else {
            self.rof_scale_tenths.clamp(1, 10)
        };
        self.spawn_regen_mult = self.spawn_regen_mult.min(4);
        self.initial_vet_level = self.initial_vet_level.min(5);
        self.heal_rate_mult = self.heal_rate_mult.min(4);
        self.sw_player_rate = self.sw_player_rate.min(5);
        self.sw_ally_rate = self.sw_ally_rate.min(4);
        self.sw_enemy_rate = self.sw_enemy_rate.min(4);
        self.sw_charge_cap = self.sw_charge_cap.min(99);
        self.sw_formation_mode = self.sw_formation_mode.min(3);
        self.sw_formation_spacing = if self.sw_formation_spacing == 0 {
            6
        } else {
            self.sw_formation_spacing.clamp(2, 16)
        };
        self.helper_ai_stance = self.helper_ai_stance.min(2);
        self.helper_ai_faction = self.helper_ai_faction.min(5);
        if self.build_speed_mode == 4 {
            self.instant_build = true;
        } else if self.instant_build && self.build_speed_mode == 0 {
            self.build_speed_mode = 4;
        }
        // Zero and 100 both name the retail payment: an explicit client value
        // of either must not stay as a percent that active() would ignore.
        self.ai_income_pct = match self.ai_income_pct {
            None | Some(0) | Some(100) => None,
            Some(percent) => Some(percent.clamp(AI_INCOME_PCT_MIN, AI_INCOME_PCT_MAX)),
        };
        self
    }

    /// The effective computer-deposit percent: an unset field reads as retail.
    pub fn ai_income_percent(self) -> u16 {
        self.ai_income_pct.unwrap_or(100)
    }

    /// Effective game speed multiplier in percent (`50`, `100`, `200`, `400`).
    pub const fn game_speed_multiplier_pct(self) -> u16 {
        match self.game_speed_mode {
            0 => 50,
            2 => 200,
            3 => 400,
            _ => 100,
        }
    }

    /// Effective weapon ROF cooldown scale in tenths (`1..=10`, default `10` = 1.0x).
    pub const fn effective_rof_scale_tenths(self) -> u8 {
        if self.rof_scale_tenths == 0 || self.rof_scale_tenths > 10 {
            10
        } else {
            self.rof_scale_tenths
        }
    }

    /// Effective healing / repair multiplier (`1`, `2`, `3`, `5`, `10`).
    pub const fn heal_rate_multiplier(self) -> u32 {
        match self.heal_rate_mult {
            1 => 2,
            2 => 3,
            3 => 5,
            4 => 10,
            _ => 1,
        }
    }

    /// Effective superweapon formation spacing in cells (default `6`).
    pub const fn effective_sw_formation_spacing(self) -> u8 {
        if self.sw_formation_spacing == 0 {
            6
        } else {
            self.sw_formation_spacing
        }
    }

    /// Effective Steel Great Wall death Iron Curtain splash radius in cells (1..=12, default 3).
    pub const fn effective_mut_iron_radius(self) -> u8 {
        if self.mut_iron_radius == 0 {
            DEFAULT_MUT_IRON_RADIUS
        } else if self.mut_iron_radius < MUT_IRON_RADIUS_MIN {
            MUT_IRON_RADIUS_MIN
        } else if self.mut_iron_radius > MUT_IRON_RADIUS_MAX {
            MUT_IRON_RADIUS_MAX
        } else {
            self.mut_iron_radius
        }
    }

    /// Effective Steel Great Wall Iron Curtain duration in seconds (4..=40, default 14).
    pub const fn effective_mut_iron_duration_secs(self) -> u16 {
        if self.mut_iron_duration_secs == 0 {
            DEFAULT_MUT_IRON_DURATION_SECS
        } else if self.mut_iron_duration_secs < MUT_IRON_DURATION_SECS_MIN {
            MUT_IRON_DURATION_SECS_MIN
        } else if self.mut_iron_duration_secs > MUT_IRON_DURATION_SECS_MAX {
            MUT_IRON_DURATION_SECS_MAX
        } else {
            self.mut_iron_duration_secs
        }
    }

    /// Effective Steel Great Wall Iron Curtain duration in simulation frames (15 fps: 60..=600, default 210).
    pub const fn effective_mut_iron_duration_frames(self) -> i32 {
        self.effective_mut_iron_duration_secs() as i32 * 15
    }

    pub fn any_mutator_active(self) -> bool {
        self.mut_nuclear_surge
            || self.mut_death_iron_curtain
            || self.mut_anti_mind_control
            || self.mut_perma_iron_curtain
            || self.mut_perma_force_shield
            || self.mut_stealth_army
            || self.mut_last_stand
            || self.mut_vampiric
            || self.mut_rapid_vet
            || self.mut_heroic_aura
            || self.mut_thorns
    }

    fn active(self) -> bool {
        self.infinite_money
            || self.infinite_power
            || self.instant_build
            || self.invincible
            || self.damage_scale > 1
            || self.reveal_map
            || self.tech_all
            || self.tech_boost
            || self.build_anywhere
            || self.instant_superweapons
            || self.compat_sandbox_fixes
            || self.untrainable_gain_xp
            || self.infinite_ore
            || self.ai_income_percent() != 100
            || self.ignore_build_limit
            || self.game_speed_mode != 1
            || self.air_no_reload
            || self.effective_rof_scale_tenths() != 10
            || self.spawn_regen_mult != 0
            || self.overcap_vet_enabled
            || self.initial_vet_level != 0
            || self.heal_rate_mult != 0
            || self.spawn_inherit_rank
            || self.sw_player_rate != 1
            || self.sw_ally_rate != 2
            || self.sw_enemy_rate != 2
            || self.sw_charge_cap != 0
            || self.sw_formation_mode != 0
            || self.one_hit_kill
            || self.infinite_ammo
            || self.auto_repair_buildings
            || self.auto_repair_units
            || self.auto_repeat_prod
            || self.build_speed_mode > 0
            || self.chrono_factory_exit
            || self.build_on_ruins
            || self.director_crate_drops
            || self.director_ally_waves
            || self.director_enemy_waves
            || self.army_template_enabled
            || self.any_mutator_active()
            || self.micro_enabled
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrainerAction {
    HealAll,
    VeteranAll,
    PromoteSelected,
    SuperweaponsReady,
    RevealMapOnce,
    HealSelected,
    CaptureSelected,
    IronSelected,
    BuffSelectedHp,
    SellSelected,
    RecallSelectedToBase,
    FundHelperAi,
    DraftHelperAiArmy,
    AbsorbHelperAi,
    HelperAiSuperweaponSalvo,
    ClearHelperAiBeacon,
    SnapshotArmyTemplate,
    ClearArmyTemplate,
    SelectIdleCombat,
    SelectAllHarvesters,
    CrateFirepowerSelected,
    CrateArmorSelected,
    CrateSpeedSelected,
    CrateTripleSelected,
    DismissAllHelperAi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DebugSessionContext {
    #[default]
    Disabled,
    Offline,
    Network,
    Replay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DebugToolsError {
    #[error("trainer is disabled outside an explicitly admitted offline match")]
    Unavailable,
    #[error("trainer requires the current living local human house")]
    NoLocalHouse,
    #[error("trainer target is not a computer house")]
    NotAiHouse,
    #[error("trainer target house is not in this match")]
    UnknownHouse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrainerSuperGrant {
    type_id: InternedId,
    prev_active: bool,
    prev_can_lose: bool,
    prev_one_time: bool,
}

#[derive(Clone, Default)]
struct DynamicAiUnlockedTlCache(Option<crate::sim::world::TypeTechLevels>);

impl std::fmt::Debug for DynamicAiUnlockedTlCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynamicAiUnlockedTlCache")
            .field("populated", &self.0.is_some())
            .finish()
    }
}

/// The opt-in offline trainer's state. Its fields stay private: the crates
/// above the world only hand it back to the build checks
/// (`can_build`, `can_place_building_at`) through `Simulation::debug_tools`.
#[derive(Debug, Clone, Default)]
pub struct DebugToolsState {
    context: DebugSessionContext,
    pub(crate) flags: CheatFlags,
    owner: Option<InternedId>,
    pending: u32,
    #[cfg(feature = "debug-tools")]
    event_logging: bool,
    modified: bool,
    sandbox_activated: bool,
    replay_locked: bool,
    granted_supers: Vec<TrainerSuperGrant>,
    #[cfg(feature = "debug-tools")]
    logged_entities: Vec<u64>,
    anti_mc_cd: std::collections::BTreeMap<u64, u32>,
    last_stand_cd: std::collections::BTreeMap<u64, u32>,
    micro_retreat_cd: std::collections::BTreeMap<u64, u32>,
    last_auto_prod: std::collections::BTreeMap<u8, InternedId>,
    thorns_active: bool,
    pub(crate) helper_ai_houses: Vec<InternedId>,
    /// `(house, base_plan_type_index)` for dynamic-AI buildings observed dead/missing on
    /// the exact synchronous placement call (e.g. self-consuming/dummy defense items), so
    /// the AI never loops rebuilding them every second without banning combat-destroyed defenses.
    pub(crate) vanished_on_placement_buildings: std::collections::BTreeSet<(InternedId, i32)>,
    helper_ai_boost_until: std::collections::BTreeMap<InternedId, u32>,
    helper_ai_counter: u32,
    /// Optional tactical beacon for Helper AI: `(mode: 1=Attack | 2=Defend, rx, ry)`.
    helper_ai_beacon: Option<(u8, u16, u16)>,
    /// Independent FFA Warlord AI houses spawned by the 200-AI War Director.
    warlord_ai_houses: Vec<InternedId>,
    warlord_ai_counter: u32,
    /// Target counts per unit type ID for Auto-Maintain Army Template.
    army_template: std::collections::BTreeMap<String, usize>,
    director_wave_num: u32,
    /// Frame-paced batch spawn queues so "+批量AI" / Shift+Drag never freeze the UI frame.
    pending_helper_spawns: std::collections::VecDeque<(u16, u16)>,
    pending_warlord_spawns: u32,
    pending_enemy_reinforcement_spawns: u32,
    pending_doctrine_spawns: std::collections::VecDeque<(
        (u16, u16),
        crate::sim::ai_doctrine::AiSpawnAllegiance,
        i32,
        String,
    )>,
    enemy_reinforcement_ai_houses: Vec<InternedId>,
    enemy_reinforcement_ai_counter: u32,
    /// AI System Overhaul state: 40 doctrines, decoupled build mode & prod speed,
    /// script profile, fighter AA settings, and up to 8 multi-target tactical beacons.
    ai_doctrine: crate::sim::ai_doctrine::AiDoctrineState,
    /// Overcap Veterancy levels (`3=王牌, 4=传奇, 5=战神`) keyed by entity ID.
    overcap_ranks: std::collections::BTreeMap<u64, u8>,
    /// Extra kill XP accumulated beyond Elite (`2.0`) for overcap progression (`Lv.3..=Lv.5`).
    overcap_xp: std::collections::BTreeMap<u64, f64>,
    /// Newly trickled dynamic AI house names awaiting app-side team-color registration.
    pending_dynamic_ai_colors: Vec<String>,
    /// Persistent Tech Loadout, Commander Armory (achievements/RP/branches/perks),
    /// and Enemy AI Mutation settings loaded from `commander_armory.json`.
    commander_profile: crate::sim::armory::CommanderProfile,
    /// Live physical Summon Portal buildings constructed by mutated enemy AIs: `(entity_id, enemy_house)`.
    enemy_summon_portals: Vec<(u64, InternedId)>,
    /// Per-match guards so T3 / victory achievements credit cleanly once per match.
    armory_t3_credited: bool,
    armory_used_godmode: bool,
    armory_victory_credited: bool,
    armory_last_prod_vehicles: i32,
    armory_last_prod_infantry: i32,
    /// Pending Armory / Enemy Mutation toast messages polled by the UI panel.
    pending_toasts: Vec<String>,
    // --- Armory 2.0 Classic Refit & Enemy Mutators 2.0 runtime state ---
    /// `AlliedCryoRefit`: `entity_id -> (stacks 1..=3, expires_frame)`.
    refit_cryo_stacks: std::collections::BTreeMap<u64, (u8, u32)>,
    /// `AlliedOpticalLaserRefit`: `entity_id -> (stacks 1..=6, expires_frame)` (+8% dmg taken per stack, max +48%).
    refit_laser_shred: std::collections::BTreeMap<u64, (u8, u32)>,
    /// `Side3SlowBeamRefit`: `entity_id -> expires_frame` (-40% speed, -30% ROF).
    refit_magnetron_until: std::collections::BTreeMap<u64, u32>,
    /// Per-entity cooldowns for Armory 2.0 refit procs keyed by `(entity_id, refit_kind)`.
    refit_proc_cd: std::collections::BTreeMap<(u64, crate::sim::armory::ClassicRefitKind), u32>,
    /// `EnemyMutationFlags::avenger`: `entity_id -> stacks (1..=5)` on surviving enemy units.
    enemy_avenger_stacks: std::collections::BTreeMap<u64, u8>,
    /// Cooldown per enemy house for `EnemyMutationFlags::transmutation` evolutions.
    enemy_transmute_cd: std::collections::BTreeMap<InternedId, u32>,
    /// Anti-deadlock linger tracker for dynamic AI ground combat units inside their base core:
    /// `entity_id -> first_seen_in_base_frame`.
    dynamic_ai_base_linger: std::collections::BTreeMap<u64, u32>,
    /// Houses currently allied with the local player (refreshed every `apply_debug_tools`),
    /// so session-free predicates like [`trainer_ai_sw_disabled`] classify allies exactly.
    player_allied_houses: Vec<InternedId>,
    /// Distinguishes an uninitialized alliance cache from a valid empty FFA cache.
    player_allied_houses_ready: bool,
    /// Bounded queue of deferred `transmutation` evolutions `(killer_id, killer_owner)`,
    /// executed safely at the next `apply_debug_tools` (never inside the kill callback).
    pending_transmutations: Vec<(u64, InternedId)>,
    /// Bounded queue of deferred `Side3BioContagionRefit` infantry spawns `(owner, vx, vy)`,
    /// executed safely at the next `apply_debug_tools` (never inside the kill callback).
    pending_bio_contagion_spawns: Vec<(InternedId, u16, u16)>,
    /// Living `tower_rush` turrets dropped by enemy mutations (global cap 12).
    enemy_tower_rush_turrets: Vec<u64>,
    /// Set when tactical beacons are added/removed/cleared so the next dynamic AI tick
    /// immediately detaches stale teams and redirects ALL active combat units (no circling).
    beacon_retarget_pending: bool,
    /// Surgical air-strike decapitation squads (`AiBeaconKind::AirStrike`):
    /// `beacon_id -> (created_frame, target_entity_id, assigned_unit_ids)`.
    air_strike_squads: std::collections::BTreeMap<u32, (u32, u64, Vec<u64>)>,
    /// Set when `ai_doctrine.prod_speed` changes so the very next `apply_debug_tools`
    /// frame immediately refreshes in-progress factory build rates for all dynamic AIs.
    dynamic_ai_prod_rate_dirty: bool,
    /// Entities explicitly marked as protected mission objectives by the player:
    /// permanently invulnerable to damage/mind-control and excluded from Helper AI / air-strike targeting.
    pub(crate) protected_entity_ids: std::collections::BTreeSet<u64>,
    /// Player-recorded custom AI squad lineup (`UNIT_ID -> desired_count_weight`) steered onto Helper AIs.
    custom_ai_squad: std::collections::BTreeMap<String, u16>,
    /// Cached unlocked `TypeTechLevels` (restoring base `1..=10` non-`AILOCK` non-civilian types)
    /// for dynamically spawned sandbox AIs on campaign maps that override `TechLevel=-1`.
    dynamic_ai_unlocked_tl: DynamicAiUnlockedTlCache,
    /// Per-house runtime state for extended General AI doctrines (`AiPresetExt`: overcapacity
    /// `OpenTopped` payloads, tier-scaled airdrops, `3x3` Chrono staging, and specialized micro).
    general_ai: cheats_general_ai::GeneralAiRuntimeState,
    /// Runtime state for player & AI Marshal Mass Strategic Airdrop Divisions (`8..=10` planes).
    strategic_airdrop: cheats_strategic_airdrop::StrategicAirdropRuntimeState,
    /// Runtime state for Marshal / Side-2 / Side-3 periodic ferries, gunner loadouts, unmanned
    /// vehicle hijack events, 1-victim mind-control RTB micro, and 4-sector heavy gunship waves.
    marshal_events: cheats_marshal_events::MarshalEventsRuntimeState,
    /// Offline-only Preset Compliance Audit ring buffer, production source tally, and
    /// Short-lived Marshal script-control leases (never serialized, never hashed, never active online/in replays).
    script_leases: cheats_script_leases::ScriptLeaseRuntimeState,
    /// Last binary frame where persistent `flags.reveal_map` synced `FogState` via
    /// `reveal_map_for_owner` (so shroud-gated aircraft, cursor, guard, and SW targeting stay in sync).
    reveal_map_last_synced_frame: Option<u32>,
    /// Consecutive stationary-cell stall tracker for offline AI harvesters:
    /// `entity_id -> (cell, mission, stationary_since_frame)`.
    pub(crate) offline_harvester_stall:
        std::collections::BTreeMap<u64, ((u16, u16), Option<crate::sim::mission::MissionType>, u32)>,
    /// Exact frame-based fractional credit accumulator for Campaign dynamic AI quantitative
    /// economy: `house_id -> (last_credited_frame, remainder_numerator_mod_15)`.
    pub(crate) campaign_econ_acc: std::collections::BTreeMap<InternedId, (u32, u64)>,
}

impl DebugToolsState {
    /// Return the unlocked `TypeTechLevels` view for dynamically spawned sandbox AIs
    /// (consulting per-house `bypass_campaign_tech_cap` overrides first, then standard `1..=10`
    /// dynamic AI unlocks, and falling back to `fallback` for human players and scripted houses).
    pub fn dynamic_ai_type_tech_levels<'a>(
        &'a self,
        fallback: &'a crate::sim::world::TypeTechLevels,
        owner: InternedId,
    ) -> &'a crate::sim::world::TypeTechLevels {
        if trainer_is_dynamic_ai_house(self, owner) {
            if let Some(house_tl) = self.general_ai.house_unlocked_tl.get(&owner) {
                return house_tl;
            }
            if let Some(ref unlocked) = self.dynamic_ai_unlocked_tl.0 {
                return unlocked;
            }
        }
        fallback
    }
}

/// Outcome of deploying a surgical air-strike decapitation beacon (`AiBeaconKind::AirStrike`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AirStrikeDispatchResult {
    pub beacon: Option<crate::sim::ai_doctrine::AiTacticalBeacon>,
    pub dispatched: usize,
    pub target_name: Option<String>,
    pub found_target: bool,
}

/// Maximum number of ready ground-capable aircraft/flying units drafted per `AirStrike` target.
const MAX_AIR_STRIKE_SQUAD: usize = 5;
/// Timeout (frames, 30s at 15fps) after which an unresolved `AirStrike` beacon auto-clears.
const AIR_STRIKE_TIMEOUT_FRAMES: u32 = 450;

/// Compute `(r_start, r_end)` search radius bounds for dynamic AI outer-belt exits/evacuations.
/// Ensures sprawling `BugRush` bases (e.g. `base_half >= 18..24`) NEVER collapse back inside the
/// building cluster (`r_start = min_dist.max(base_half + 3)`, `r_end = (base_half + 12).max(max_dist)`).
fn outer_belt_radius_bounds(
    base_half: i32,
    min_dist: i32,
    max_dist: i32,
    map_max_dim: i32,
) -> (i32, i32) {
    let map_cap = map_max_dim.max(48);
    let r_start = min_dist.max(base_half + 3).min(map_cap);
    let r_end = (base_half + 12).max(max_dist).clamp(r_start, map_cap);
    (r_start, r_end)
}

/// Classified hostile entity for AA/AG-safe & reachability-aware dynamic AI targeting.
#[derive(Clone, Copy)]
struct DynamicEnemyTarget {
    id: u64,
    rx: i32,
    ry: i32,
    is_struct: bool,
    is_airborne: bool,
}

/// Inspect a unit's primary/secondary weapons to determine `(can_aa, can_ag)` using real
/// projectile flags (`AA` / `AG` / `AAOnly`) from the loaded `RuleSet`.
fn unit_weapon_aa_ag(
    interner: &crate::sim::intern::StringInterner,
    e: &crate::sim::game_entity::GameEntity,
    rules: &crate::rules::ruleset::RuleSet,
) -> (bool, bool) {
    let Some(obj) = interner.object_type(e.type_ref(), rules) else {
        return (false, true);
    };
    let mut can_aa = false;
    let mut can_ag = false;
    let mut saw_weapon = false;
    for wp_id in [obj.primary(), obj.weapon_at(1)].into_iter().flatten() {
        let Some(wp) = rules.weapon(wp_id) else {
            continue;
        };
        saw_weapon = true;
        if let Some(proj) = rules.weapon_projectile(wp) {
            if proj.aa || proj.aa_only {
                can_aa = true;
            }
            if proj.ag && !proj.aa_only {
                can_ag = true;
            }
        } else {
            can_ag = true;
        }
    }
    if obj.spawns.is_some() {
        can_ag = true;
        saw_weapon = true;
    }
    if !saw_weapon {
        return (false, false);
    }
    if !can_aa && !can_ag {
        can_ag = true;
    }
    (can_aa, can_ag)
}

/// Whether a unit can move/reach `target_cell` (airborne/hover/flyers always can; land units
/// check `ZoneGrid` ground connectivity, testing a 2-cell adjacent ring around buildings).
fn dynamic_unit_can_reach_target(
    zone_grid: Option<&crate::sim::pathfinding::zone_map::ZoneGrid>,
    interner: &crate::sim::intern::StringInterner,
    e: &crate::sim::game_entity::GameEntity,
    target_cell: (u16, u16),
    is_struct: bool,
    map_w: u16,
    map_h: u16,
    rules: &crate::rules::ruleset::RuleSet,
) -> bool {
    use crate::map::entities::EntityCategory;
    use crate::rules::locomotor_type::MovementZone;
    use crate::sim::sim_geo::MovementLayer;

    if e.category() == EntityCategory::Aircraft {
        return true;
    }
    let Some(obj) = interner.object_type(e.type_ref(), rules) else {
        return true;
    };
    if obj.jumpjet
        || obj.considered_aircraft
        || matches!(
            obj.movement_zone,
            MovementZone::Fly | MovementZone::Amphibious | MovementZone::AmphibiousCrusher | MovementZone::AmphibiousDestroyer
        )
    {
        return true;
    }
    let Some(zg) = zone_grid else {
        return true;
    };
    let from = (e.position.rx(), e.position.ry());
    if zg.can_reach(
        obj.movement_zone,
        from,
        MovementLayer::Ground,
        target_cell,
        MovementLayer::Ground,
    ) {
        return true;
    }
    if is_struct {
        let tx = i32::from(target_cell.0);
        let ty = i32::from(target_cell.1);
        let mw = i32::from(map_w).max(1);
        let mh = i32::from(map_h).max(1);
        for (dx, dy) in [
            (-2, 0), (2, 0), (0, -2), (0, 2),
            (-2, -2), (2, -2), (-2, 2), (2, 2),
            (-1, 0), (1, 0), (0, -1), (0, 1),
        ] {
            let nx = tx + dx;
            let ny = ty + dy;
            if nx >= 0
                && ny >= 0
                && nx < mw
                && ny < mh
                && zg.can_reach(
                    obj.movement_zone,
                    from,
                    MovementLayer::Ground,
                    (nx as u16, ny as u16),
                    MovementLayer::Ground,
                )
            {
                return true;
            }
        }
    }
    false
}

/// Whether `e` is a long-range ground/hover siege or artillery unit that should prioritize
/// enemy buildings and base defenses over chasing mobile infantry.
fn is_siege_artillery_unit(
    interner: &crate::sim::intern::StringInterner,
    e: &crate::sim::game_entity::GameEntity,
    rules: &crate::rules::ruleset::RuleSet,
) -> bool {
    use crate::map::entities::EntityCategory;
    if !matches!(e.category(), EntityCategory::Unit | EntityCategory::Infantry) {
        return false;
    }
    let Some(obj) = interner.object_type(e.type_ref(), rules) else {
        return false;
    };
    if obj.naval || crate::sim::ai_doctrine::is_flying_unit(obj) {
        return false;
    }
    if obj.spawns.is_some() {
        return true;
    }
    for wp_id in [obj.primary(), obj.weapon_at(1)].into_iter().flatten() {
        let Some(wp) = rules.weapon(wp_id) else {
            continue;
        };
        // 7.5 cells = 7.5 * 256 = 1920 leptons.
        let long_range = wp.range_leptons >= 1920;
        let is_artillery_arc = rules
            .weapon_projectile(wp)
            .is_some_and(|p| (p.ag && !p.aa_only) && (p.arcing || long_range));
        let long_ag = long_range
            && rules
                .weapon_projectile(wp)
                .is_none_or(|p| p.ag && !p.aa_only);
        if !(is_artillery_arc || long_ag) {
            continue;
        }
        let hurts_structures = rules.weapon_warhead(wp).is_none_or(|wh| {
            !wh.mind_control
                && !wh.temporal
                && (wh.verses_f64[6..=8].iter().any(|&v| v > 0.0)
                    || wh.verses_f64.iter().any(|&v| v > 0.0))
        });
        if hurts_structures {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy)]
struct UnitPickProfile {
    can_aa: bool,
    can_ag: bool,
    is_siege: bool,
    /// `Some(mz)` when land `ZoneGrid` reachability applies (non-aircraft/jumpjet/amphibious);
    /// `None` when the unit can always reach any cell (flyer/amphibious/unknown).
    reach_mz: Option<crate::rules::locomotor_type::MovementZone>,
}

fn compute_unit_pick_profile(
    interner: &crate::sim::intern::StringInterner,
    e: &crate::sim::game_entity::GameEntity,
    rules: &crate::rules::ruleset::RuleSet,
) -> UnitPickProfile {
    use crate::map::entities::EntityCategory;
    use crate::rules::locomotor_type::MovementZone;

    let (can_aa, can_ag) = unit_weapon_aa_ag(interner, e, rules);
    let is_siege = is_siege_artillery_unit(interner, e, rules);
    let reach_mz = if e.category() == EntityCategory::Aircraft {
        None
    } else if let Some(obj) = interner.object_type(e.type_ref(), rules) {
        if obj.jumpjet
            || obj.considered_aircraft
            || matches!(
                obj.movement_zone,
                MovementZone::Fly
                    | MovementZone::Amphibious
                    | MovementZone::AmphibiousCrusher
                    | MovementZone::AmphibiousDestroyer
            )
        {
            None
        } else {
            Some(obj.movement_zone)
        }
    } else {
        None
    };
    UnitPickProfile {
        can_aa,
        can_ag,
        is_siege,
        reach_mz,
    }
}

/// Pick the best AA/AG-compatible & land-reachable hostile target for unit `e` from `enemies`.
fn pick_compatible_enemy_for_unit(
    e: &crate::sim::game_entity::GameEntity,
    enemies: &[DynamicEnemyTarget],
    anchor: (i32, i32),
    max_radius_sq: Option<i32>,
    zone_grid: Option<&crate::sim::pathfinding::zone_map::ZoneGrid>,
    interner: &crate::sim::intern::StringInterner,
    map_w: u16,
    map_h: u16,
    rules: &crate::rules::ruleset::RuleSet,
) -> Option<DynamicEnemyTarget> {
    let profile = compute_unit_pick_profile(interner, e, rules);
    pick_compatible_enemy_with_profile(e, profile, enemies, anchor, max_radius_sq, zone_grid, map_w, map_h)
}

fn pick_compatible_enemy_with_profile(
    e: &crate::sim::game_entity::GameEntity,
    profile: UnitPickProfile,
    enemies: &[DynamicEnemyTarget],
    anchor: (i32, i32),
    max_radius_sq: Option<i32>,
    zone_grid: Option<&crate::sim::pathfinding::zone_map::ZoneGrid>,
    map_w: u16,
    map_h: u16,
) -> Option<DynamicEnemyTarget> {
    use crate::sim::pathfinding::zone_map::ZONE_INVALID;
    use crate::sim::sim_geo::MovementLayer;

    if !profile.can_aa && !profile.can_ag {
        return None;
    }
    let ux = i32::from(e.position.rx());
    let uy = i32::from(e.position.ry());
    // Hoist ZoneMap & source zone lookup ONCE per unit instead of repeating inside O(T) enemy loop!
    let zone_map = profile
        .reach_mz
        .and_then(|mz| zone_grid.and_then(|zg| zg.map_for(mz)));
    let from_zone = zone_map.map(|zm| zm.zone_at(e.position.rx(), e.position.ry(), MovementLayer::Ground));
    let pure_land = zone_grid.is_some() && profile.reach_mz.is_some();
    let mw = i32::from(map_w).max(1);
    let mh = i32::from(map_h).max(1);

    let mut best_reachable: Option<(i32, DynamicEnemyTarget)> = None;
    let mut best_any: Option<(i32, DynamicEnemyTarget)> = None;

    for &t in enemies {
        if t.is_airborne && !profile.can_aa {
            continue;
        }
        if !t.is_airborne && !profile.can_ag {
            continue;
        }
        let adx = t.rx - anchor.0;
        let ady = t.ry - anchor.1;
        let anchor_d2 = adx * adx + ady * ady;
        if let Some(max_r2) = max_radius_sq
            && anchor_d2 > max_r2
        {
            continue;
        }
        let udx = t.rx - ux;
        let udy = t.ry - uy;
        let unit_d2 = udx * udx + udy * udy;
        // Blend anchor proximity + unit proximity; long-range siege units heavily prioritize
        // enemy buildings & base defenses instead of chasing fast infantry across the map.
        let mut score = anchor_d2 / 2 + unit_d2 / 2;
        if !t.is_struct && !t.is_airborne {
            score = score.saturating_add(if profile.is_siege { 1_800 } else { 36 });
        }
        // Shard deterministically across close equidistant targets so squads fan out.
        let shard_jitter = (((e.stable_id() ^ t.id) % 5) as i32) * 16;
        score = score.saturating_add(shard_jitter);

        // Short-circuit expensive ZoneGrid reachability checks whenever `best_reachable` already
        // beats `score` (neither `best_reachable` nor the fallback `best_any` could win).
        if best_reachable.is_some_and(|(b, _)| score >= b) {
            continue;
        }
        let reachable = if t.is_airborne {
            true
        } else if let (Some(zm), Some(za)) = (zone_map, from_zone) {
            if za == ZONE_INVALID {
                false
            } else {
                let tx = t.rx.max(0);
                let ty = t.ry.max(0);
                if zm.zone_at(tx as u16, ty as u16, MovementLayer::Ground) == za {
                    true
                } else if t.is_struct {
                    let mut adj_ok = false;
                    for (dx, dy) in [
                        (-2, 0), (2, 0), (0, -2), (0, 2),
                        (-2, -2), (2, -2), (-2, 2), (2, 2),
                        (-1, 0), (1, 0), (0, -1), (0, 1),
                    ] {
                        let nx = tx + dx;
                        let ny = ty + dy;
                        if nx >= 0
                            && ny >= 0
                            && nx < mw
                            && ny < mh
                            && zm.zone_at(nx as u16, ny as u16, MovementLayer::Ground) == za
                        {
                            adj_ok = true;
                            break;
                        }
                    }
                    adj_ok
                } else {
                    false
                }
            }
        } else {
            true
        };
        if reachable {
            best_reachable = Some((score, t));
        } else if !pure_land && best_any.is_none_or(|(b, _)| score < b) {
            best_any = Some((score, t));
        }
    }
    if pure_land {
        best_reachable.map(|(_, t)| t)
    } else {
        best_reachable.or(best_any).map(|(_, t)| t)
    }
}

/// Build up to `max_targets` distinct hostile targets sorted closest-first from `(pbx, pby)`,
/// preferring structures and spatially separated positions (>= 6 cells apart) so empty-beacon
/// dynamic AI armies shard across multiple enemy lanes instead of jamming onto one ramp.
fn select_sharded_hostile_targets(
    enemies: &[DynamicEnemyTarget],
    pbx: i32,
    pby: i32,
    max_targets: usize,
) -> Vec<DynamicEnemyTarget> {
    let mut ranked: Vec<DynamicEnemyTarget> = enemies
        .iter()
        .copied()
        .filter(|t| !t.is_airborne)
        .collect();
    ranked.sort_by_key(|t| {
        let dx = t.rx - pbx;
        let dy = t.ry - pby;
        let dist = dx * dx + dy * dy;
        let score = if t.is_struct { dist } else { dist + 100 };
        (score, t.id)
    });
    let mut picked: Vec<DynamicEnemyTarget> = Vec::new();
    for cand in &ranked {
        if picked.len() >= max_targets {
            break;
        }
        let too_close = picked.iter().any(|p| {
            let dx = cand.rx - p.rx;
            let dy = cand.ry - p.ry;
            dx * dx + dy * dy < 36
        });
        if !too_close {
            picked.push(*cand);
        }
    }
    if picked.len() < 2 {
        for cand in &ranked {
            if picked.len() >= max_targets.min(4) {
                break;
            }
            if !picked.iter().any(|p| p.id == cand.id) {
                picked.push(*cand);
            }
        }
    }
    picked
}

/// +1000% build speed (11x speed => 1/11th build time in Q16.16) for Helper AI
/// during its temporary deployment sprint buff.
const HELPER_AI_SPRINT_BUILD_FACTOR: i64 = (1_i64 << 16) / 11;
/// Permanent +500% baseline build speed (6x speed => 1/6th build time in Q16.16)
/// for dynamic Helper/Warlord AI after its initial landing sprint expires!
const HELPER_AI_BASELINE_BUILD_FACTOR: i64 = (1_i64 << 16) / 6;
/// Duration of the initial landing +1000% build-speed buff (120 seconds @ 15fps).
const HELPER_AI_LANDING_BOOST_FRAMES: u32 = 1800;
/// Bonus +1000% build-speed refresh when funding Helper AI (+60 seconds @ 15fps).
const HELPER_AI_FUND_BOOST_FRAMES: u32 = 900;

impl DebugToolsState {
    pub(crate) fn is_offline(&self) -> bool {
        self.context == DebugSessionContext::Offline
    }

    pub(crate) fn offline_sandbox_active(&self) -> bool {
        self.context == DebugSessionContext::Offline && self.sandbox_activated
    }

    pub(crate) fn sandbox_compat_active(&self) -> bool {
        self.offline_sandbox_active() && self.flags.compat_sandbox_fixes
    }

    /// Read the active AI Doctrine & Strategy state (40 presets, build mode, prod speed,
    /// script profile, fighter AA flags, and up to 8 tactical beacons).
    pub fn ai_doctrine(&self) -> &crate::sim::ai_doctrine::AiDoctrineState {
        &self.ai_doctrine
    }

    /// Mutably access the active AI Doctrine & Strategy state.
    pub fn ai_doctrine_mut(&mut self) -> &mut crate::sim::ai_doctrine::AiDoctrineState {
        &mut self.ai_doctrine
    }

    /// Test-only: install trainer flags without the offline admission gate.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_cheat_flags_for_test(&mut self, flags: CheatFlags) {
        self.flags = flags.normalized();
        self.sandbox_activated = self.flags != CheatFlags::default();
    }
}

impl Simulation {
    pub fn debug_session_context(&self) -> DebugSessionContext {
        self.debug_tools.context
    }

    /// Trusted runtime admission. Changing context drops all transient controls
    /// and hooks; repeating it does no work. It does not make a modified match
    /// suitable for deterministic recording again.
    pub fn set_debug_session_context(&mut self, context: DebugSessionContext) {
        if self.debug_tools.context == context
            || (self.debug_tools.replay_locked && context != DebugSessionContext::Replay)
        {
            return;
        }
        self.clear_debug_tools();
        self.debug_tools.context = context;
        self.debug_tools.replay_locked |= context == DebugSessionContext::Replay;
        if context == DebugSessionContext::Offline {
            self.adopt_saved_dynamic_ai_houses();
            self.reconcile_saved_trainer_super_grants();
        }
    }

    /// Re-adopt any saved dynamic AI houses (`AllyAI_<n>`, `EnemyAI_<n>`, `Warlord_<n>`)
    /// when admitting an offline session (e.g. after `.sav` load) so helper/enemy/warlord AI
    /// counts, counters, `module_build_time`, and `sandbox_activated` runtime ticks stay
    /// continuous across save/load without activating player balance `CheatFlags`.
    fn adopt_saved_dynamic_ai_houses(&mut self) {
        let mut helpers = Vec::new();
        let mut enemies = Vec::new();
        let mut warlords = Vec::new();
        let mut max_helper = 0u32;
        let mut max_enemy = 0u32;
        let mut max_warlord = 0u32;
        for &house_id in self.houses.order() {
            let Some(house) = self.houses.get(&house_id) else {
                continue;
            };
            let is_living_ai = !house.player_control() && !house.is_defeated();
            let name = self.interner.resolve(house_id);
            if let Some(num) = name
                .strip_prefix("AllyAI_")
                .and_then(|s| s.parse::<u32>().ok())
            {
                max_helper = max_helper.max(num);
                if is_living_ai {
                    helpers.push(house_id);
                }
            } else if let Some(num) = name
                .strip_prefix("EnemyAI_")
                .and_then(|s| s.parse::<u32>().ok())
            {
                max_enemy = max_enemy.max(num);
                if is_living_ai {
                    enemies.push(house_id);
                }
            } else if let Some(num) = name
                .strip_prefix("Warlord_")
                .and_then(|s| s.parse::<u32>().ok())
            {
                max_warlord = max_warlord.max(num);
                if is_living_ai {
                    warlords.push(house_id);
                }
            }
        }
        self.debug_tools.helper_ai_houses = helpers;
        self.debug_tools.enemy_reinforcement_ai_houses = enemies;
        self.debug_tools.warlord_ai_houses = warlords;
        self.debug_tools.helper_ai_counter = max_helper;
        self.debug_tools.enemy_reinforcement_ai_counter = max_enemy;
        self.debug_tools.warlord_ai_counter = max_warlord;

        let has_dynamic_ai = !self.debug_tools.helper_ai_houses.is_empty()
            || !self.debug_tools.enemy_reinforcement_ai_houses.is_empty()
            || !self.debug_tools.warlord_ai_houses.is_empty();
        if has_dynamic_ai {
            if let Some(owner) = debug_local_owner(&self.session, &self.houses) {
                self.bind_trainer_owner(owner);
            }
            self.debug_tools.sandbox_activated = true;
            self.debug_tools.modified = true;
            self.debug_tools.dynamic_ai_prod_rate_dirty = true;
            let prod_factor = self.debug_tools.ai_doctrine.prod_speed.build_time_factor();
            let all_dynamic: Vec<InternedId> = self
                .debug_tools
                .helper_ai_houses
                .iter()
                .chain(self.debug_tools.enemy_reinforcement_ai_houses.iter())
                .chain(self.debug_tools.warlord_ai_houses.iter())
                .copied()
                .collect();
            for ai_id in all_dynamic {
                if let Some(house) = self.houses.get_mut(&ai_id)
                    && !house.is_defeated()
                {
                    house.set_module_build_time(prod_factor);
                }
            }
        }
    }

    /// Reconcile `debug_tools.granted_supers` from persisted `SuperWeaponInstance`
    /// trainer grant baselines after `.sav` load so permanent trainer superweapons
    /// remain revocable without touching campaign trigger-granted (`TAction 34`) powers.
    fn reconcile_saved_trainer_super_grants(&mut self) {
        if self.debug_tools.context != DebugSessionContext::Offline
            || self.session.execution_topology().is_lockstep()
        {
            return;
        }
        let Some(owner) = self
            .debug_tools
            .owner
            .or_else(|| debug_local_owner(&self.session, &self.houses))
        else {
            return;
        };
        let mut restored = Vec::new();
        if let Some(weapons) = self.super_weapons.get(&owner) {
            for (&type_id, instance) in weapons {
                if instance.is_active()
                    && let Some((prev_active, prev_can_lose, prev_one_time)) =
                        instance.trainer_grant_origin()
                    && !self
                        .debug_tools
                        .granted_supers
                        .iter()
                        .any(|grant| grant.type_id == type_id)
                {
                    restored.push(TrainerSuperGrant {
                        type_id,
                        prev_active,
                        prev_can_lose,
                        prev_one_time,
                    });
                }
            }
        }
        if !restored.is_empty() {
            self.debug_tools.granted_supers.extend(restored);
            self.bind_trainer_owner(owner);
            self.debug_tools.sandbox_activated = true;
            self.debug_tools.modified = true;
        }
    }

    /// Whether the living local house still carries any persisted trainer superweapon
    /// grant baseline (`trainer_grant_mask`) loaded from `.sav`.
    pub fn has_persisted_trainer_super_grants(&self) -> bool {
        let Some(owner) = self
            .debug_tools
            .owner
            .or_else(|| debug_local_owner(&self.session, &self.houses))
        else {
            return false;
        };
        self.super_weapons.get(&owner).is_some_and(|weapons| {
            weapons
                .values()
                .any(|inst| inst.is_active() && inst.trainer_grant_origin().is_some())
        })
    }

    /// Whether `section` (or its paired `PreClick` source) currently carries a
    /// persisted trainer grant provenance bit on the local house, usable even
    /// while `DebugSessionContext::Disabled` (e.g., `.sav` load with cheats off).
    pub fn has_persisted_trainer_super_grant_for_section(
        &self,
        rules: &crate::rules::ruleset::RuleSet,
        section: &str,
    ) -> bool {
        let Some(owner) = self
            .debug_tools
            .owner
            .or_else(|| debug_local_owner(&self.session, &self.houses))
        else {
            return false;
        };
        let Some(weapons) = self.super_weapons.get(&owner) else {
            return false;
        };
        let has_origin_id = |type_id: InternedId| {
            weapons
                .get(&type_id)
                .is_some_and(|inst| inst.is_active() && inst.trainer_grant_origin().is_some())
        };
        if self.interner.get(section).is_some_and(has_origin_id) {
            return true;
        }
        let Some(sw) = rules.super_weapon(section) else {
            return false;
        };
        crate::sim::superweapon::paired_pre_click_source(
            &self.interner,
            &self.houses,
            &self.super_weapons,
            rules,
            owner,
            sw,
        )
        .is_some_and(has_origin_id)
    }

    /// Revoke any `.sav`-persisted trainer superweapon grants when cheats are disabled
    /// (leaving building-backed and campaign `TAction 34` superweapons intact).
    /// Whether any house currently carries a persisted trainer superweapon grant
    /// (outside Replay context) waiting for `rules`-backed revocation.
    fn has_any_persisted_trainer_super_grants(&self) -> bool {
        if self.debug_tools.context == DebugSessionContext::Replay {
            return false;
        }
        self.houses.order().iter().any(|&hid| {
            self.super_weapons.get(&hid).is_some_and(|weapons| {
                weapons
                    .values()
                    .any(|inst| inst.trainer_grant_origin().is_some())
            })
        })
    }

    pub fn revoke_persisted_trainer_super_grants_when_disabled(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> usize {
        if self.debug_tools.context == DebugSessionContext::Replay {
            return 0;
        }
        let mut to_revoke: Vec<(InternedId, InternedId, bool, bool, bool)> = Vec::new();
        for &house_id in self.houses.order() {
            if let Some(weapons) = self.super_weapons.get(&house_id) {
                for (&type_id, inst) in weapons {
                    if let Some((prev_active, prev_can_lose, prev_one_time)) =
                        inst.trainer_grant_origin()
                    {
                        to_revoke.push((
                            house_id,
                            type_id,
                            prev_active,
                            prev_can_lose,
                            prev_one_time,
                        ));
                    }
                }
            }
        }
        let mut revoked = 0usize;
        let mut any_deactivated = false;
        for (owner, type_id, prev_active, prev_can_lose, prev_one_time) in to_revoke {
            any_deactivated |= crate::sim::superweapon::revoke_super_for_trainer(
                &mut self.substrate,
                &self.interner,
                &self.session,
                &mut self.sound_events,
                &mut self.houses,
                &mut self.power_states,
                &mut self.super_weapons,
                rules,
                owner,
                type_id,
                prev_active,
                prev_can_lose,
                prev_one_time,
            );
            revoked += 1;
        }
        self.debug_tools.granted_supers.clear();
        if any_deactivated {
            let mut effects = crate::sim::world::FrameEffects::empty();
            self.apply_call_follow_ups(rules, &mut effects);
        }
        if revoked > 0 {
            self.note_revision();
        }
        revoked
    }

    /// Offline admission alone does not activate sandbox behavior.
    pub fn offline_sandbox_active(&self) -> bool {
        self.debug_tools.offline_sandbox_active() && !self.session.execution_topology().is_lockstep()
    }

    pub(crate) fn sandbox_compat_active(&self) -> bool {
        self.offline_sandbox_active() && self.debug_tools.flags.compat_sandbox_fixes
    }

    /// Bind `owner` as the trainer's local house when unbound, re-syncing per-house trainer
    /// modifiers (full power, scoped build time, heal-rate multiplier) and requesting a
    /// sidebar tech-tree recheck. Does NOT mark the match as modified.
    fn bind_trainer_owner(&mut self, owner: InternedId) {
        if self.debug_tools.owner == Some(owner) {
            return;
        }
        if self.debug_tools.owner.is_some() {
            return;
        }
        self.debug_tools.owner = Some(owner);
        let flags = self.debug_tools.flags;
        if flags != CheatFlags::default() {
            for (&id, power) in self.power_states.iter_mut() {
                power.set_debug_full_power(id == owner && flags.infinite_power);
            }
            if let Some(house) = self.houses.get_mut(&owner) {
                let factor = match flags.build_speed_mode {
                    1 => Some((1_i64 << 16) / 2),
                    2 => Some((1_i64 << 16) / 5),
                    3 => Some((1_i64 << 16) / 10),
                    _ => None,
                };
                house.set_module_build_time_scoped(factor, flags.build_speed_scope);
                house.set_trainer_heal_rate_multiplier(flags.heal_rate_multiplier());
            }
            self.houses.request_house_tech_tree_recheck(owner);
        } else if !self
            .debug_tools
            .commander_profile
            .armory
            .slot_blueprints
            .is_empty()
            || self.debug_tools.commander_profile.tech.preset
                != crate::sim::armory::TechPreset::Vanilla
        {
            self.houses.request_house_tech_tree_recheck(owner);
        }
    }

    fn activate_sandbox(&mut self, owner: InternedId) {
        self.bind_trainer_owner(owner);
        self.debug_tools.sandbox_activated = true;
        self.debug_tools.modified = true;
    }

    /// Exact (alliance-graph aware) variant of [`trainer_ai_sw_disabled`] for callers holding
    /// the whole `Simulation` (`superweapon/fire.rs`, `vera_commander`, `ai_base_building`).
    pub fn trainer_ai_sw_disabled(&self, owner: InternedId) -> bool {
        let flags = self.debug_tools.flags;
        if self.debug_tools.context != DebugSessionContext::Offline
            || self.session.execution_topology().is_lockstep()
            || (flags.sw_ally_rate != 0 && flags.sw_enemy_rate != 0)
        {
            return false;
        }
        let Some(house) = self.houses.get(&owner) else {
            return false;
        };
        if house.is_controlled_by_human(self.session.rule_policy()) {
            return false;
        }
        let player = self
            .debug_tools
            .owner
            .or_else(|| debug_local_owner(&self.session, &self.houses));
        if player == Some(owner) {
            return false;
        }
        let is_ally = self.debug_tools.helper_ai_houses.contains(&owner)
            || player.is_some_and(|p| self.house_alliances.is_allied(&self.interner, p, owner));
        if is_ally {
            flags.sw_ally_rate == 0
        } else {
            flags.sw_enemy_rate == 0
        }
    }

    pub fn clear_debug_tools(&mut self) {
        self.note_revision();
        let old_owner = self.debug_tools.owner;
        let old_tech_owner = old_owner.filter(|_| {
            self.debug_tools.flags.tech_all
                || self.debug_tools.flags.tech_boost
                || self.debug_tools.flags.ignore_build_limit
        });
        let old_granted_supers = std::mem::take(&mut self.debug_tools.granted_supers);
        let old_helpers = std::mem::take(&mut self.debug_tools.helper_ai_houses);
        let old_enemy_reinforcements =
            std::mem::take(&mut self.debug_tools.enemy_reinforcement_ai_houses);
        let old_warlords = std::mem::take(&mut self.debug_tools.warlord_ai_houses);
        let old_overcap = std::mem::take(&mut self.debug_tools.overcap_ranks);
        let modified = self.debug_tools.modified;
        let replay_locked = self.debug_tools.replay_locked;
        #[cfg(feature = "debug-tools")]
        let logged = std::mem::take(&mut self.debug_tools.logged_entities);
        self.debug_tools = DebugToolsState {
            modified,
            replay_locked,
            context: if replay_locked {
                DebugSessionContext::Replay
            } else {
                DebugSessionContext::Disabled
            },
            ..Default::default()
        };
        for (_, power) in self.power_states.iter_mut() {
            power.set_debug_full_power(false);
            power.set_offline_preset_ext(None);
        }
        if let Some(owner) = old_owner
            && !old_granted_supers.is_empty()
        {
            for grant in old_granted_supers {
                let had_scripted_grant =
                    grant.prev_active && (!grant.prev_can_lose || grant.prev_one_time);
                if !had_scripted_grant && !grant.prev_active {
                    Simulation::release_super_anim(
                        &mut self.substrate,
                        &mut self.super_weapons,
                        owner,
                        grant.type_id,
                    );
                }
                // Preserve `instance.trainer_grant_mask` here so the next `rules`-backed
                // `revoke_persisted_trainer_super_grants_when_disabled(rules)` pass can
                // cleanly deactivate buildingless grants, charge-drain & paired PostClicks.
            }
            self.houses.request_house_tech_tree_recheck(owner);
        }
        if let Some(owner) = old_owner
            && let Some(house) = self.houses.get_mut(&owner)
        {
            house.set_module_build_time(None);
            house.set_trainer_heal_rate_multiplier(1);
        }
        for helper_id in old_helpers
            .into_iter()
            .chain(old_enemy_reinforcements)
            .chain(old_warlords)
        {
            if let Some(house) = self.houses.get_mut(&helper_id) {
                house.set_module_build_time(None);
            }
        }
        for (entity_id, _) in old_overcap {
            if let Some(entity) = self.substrate.entities.get_mut(entity_id) {
                entity.veterancy.set_overcap_level(0);
            }
        }
        if let Some(owner) = old_tech_owner {
            self.houses.request_house_tech_tree_recheck(owner);
        }
        #[cfg(feature = "debug-tools")]
        for id in logged {
            if let Some(entity) = self.substrate.entities.get_mut(id) {
                entity.set_debug_logging(false);
            }
        }
    }

    pub fn trainer_modified(&self) -> bool {
        trainer_modified(&self.debug_tools)
    }
}

pub fn trainer_modified(debug_tools: &DebugTools) -> bool {
    debug_tools.modified
}

fn is_non_observer_house(session: &ScenarioSession, owner: InternedId) -> bool {
    !session.is_observer_house(owner)
}

fn debug_local_owner(session: &ScenarioSession, houses: &Houses) -> Option<InternedId> {
    session.current_house().filter(|owner| {
        is_non_observer_house(session, *owner)
            && houses.get(owner).is_some_and(|house| {
                !house.is_defeated() && house.is_controlled_by_human(session.rule_policy())
            })
    })
}

fn promotion_target(
    entity: &crate::sim::game_entity::GameEntity,
    owner: InternedId,
    allow_overcap: bool,
) -> bool {
    entity.owner() == owner
        && entity.lifecycle.object_alive()
        && !entity.death.is_dying()
        && entity.category() != crate::map::entities::EntityCategory::Structure
        && entity.seldom.selection.is_selected()
        && if allow_overcap {
            entity.veterancy.overcap_level() < 5
        } else {
            entity.veterancy.rank_kind() != crate::sim::combat::veterancy::VeterancyRank::Elite
        }
}

fn trainer_write_owner(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
) -> Result<InternedId, DebugToolsError> {
    if debug_tools.context != DebugSessionContext::Offline
        || session.execution_topology().is_lockstep()
    {
        return Err(DebugToolsError::Unavailable);
    }
    debug_local_owner(session, houses).ok_or(DebugToolsError::NoLocalHouse)
}

impl Simulation {
    pub fn trainer_available(&self) -> bool {
        trainer_available(&self.session, &self.debug_tools, &self.houses)
    }
}

pub fn trainer_available(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
) -> bool {
    trainer_write_owner(session, debug_tools, houses).is_ok()
}

pub fn trainer_unavailable_reason(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
) -> Option<&'static str> {
    match debug_tools.context {
        DebugSessionContext::Disabled => Some("No offline debug session is active"),
        DebugSessionContext::Network => Some("Trainer is disabled in network sessions"),
        DebugSessionContext::Replay => Some("Trainer is disabled during replay"),
        DebugSessionContext::Offline if session.execution_topology().is_lockstep() => {
            Some("Trainer is disabled in network sessions")
        }
        DebugSessionContext::Offline if debug_local_owner(session, houses).is_none() => {
            Some("No living local human house")
        }
        DebugSessionContext::Offline => None,
    }
}

impl Simulation {
    pub fn cheat_flags(&self) -> CheatFlags {
        cheat_flags(&self.debug_tools)
    }
}

pub fn cheat_flags(debug_tools: &DebugTools) -> CheatFlags {
    debug_tools.flags
}

pub fn trainer_owner(debug_tools: &DebugTools) -> Option<InternedId> {
    debug_tools.owner
}

pub fn trainer_power_forced(debug_tools: &DebugTools, power_states: &PowerStates) -> bool {
    debug_tools.flags.infinite_power
        && debug_tools
            .owner
            .and_then(|owner| power_states.get(&owner))
            .is_some_and(|power| power.is_low_power())
}

impl Simulation {
    pub fn debug_reveal_map(&self) -> bool {
        debug_reveal_map(&self.session, &self.debug_tools, &self.houses)
    }
}

pub fn debug_reveal_map(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
) -> bool {
    trainer_available(session, debug_tools, houses) && debug_tools.flags.reveal_map
}

/// Scale one refinery deposit by the trainer's computer-income percent. A
/// human deposit, an unset percent and every non-offline context keep the
/// exact bales the dock drained.
pub fn scaled_ai_deposit_bales(
    bales: i32,
    owner: InternedId,
    debug_tools: &DebugTools,
    session: &ScenarioSession,
    houses: &Houses,
) -> i32 {
    let percent = debug_tools.flags.ai_income_percent();
    let policy = session.rule_policy();
    let Some(house) = houses.get(&owner) else {
        return bales;
    };
    // A house that is not a computer (a human, a passive neutral, or the Brutal
    // commander playing with player rules) keeps the retail payment, matching
    // the other AI-economy rules in the simulation.
    if bales <= 0
        || percent == 100
        || debug_tools.context != DebugSessionContext::Offline
        || house.is_controlled_by_human(policy)
        || house.multiplay_passive()
        || house.commander_uses_player_rules(policy)
    {
        return bales;
    }
    // Whole bales cannot express a fraction; round half up and keep a paid load
    // worth at least one bale so a low percent cannot swallow a tiny deposit.
    let scaled = (i64::from(bales) * i64::from(percent) + 50) / 100;
    i32::try_from(scaled).unwrap_or(bales).max(1)
}

impl Simulation {
    pub fn set_cheat_flags(&mut self, flags: CheatFlags) -> Result<(), DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        let flags = flags.normalized();
        if flags.active() {
            self.activate_sandbox(owner);
        } else if !self.offline_sandbox_active() && flags == self.debug_tools.flags {
            return Ok(());
        }
        let old = self.debug_tools.flags;
        self.debug_tools.flags = flags;
        for (&id, power) in self.power_states.iter_mut() {
            power.set_debug_full_power(id == owner && flags.infinite_power);
        }
        if let Some(house) = self.houses.get_mut(&owner) {
            let factor = match flags.build_speed_mode {
                1 => Some((1_i64 << 16) / 2),
                2 => Some((1_i64 << 16) / 5),
                3 => Some((1_i64 << 16) / 10),
                _ => None,
            };
            house.set_module_build_time_scoped(factor, flags.build_speed_scope);
            house.set_trainer_heal_rate_multiplier(flags.heal_rate_multiplier());
        }
        if old.tech_all != flags.tech_all
            || old.tech_boost != flags.tech_boost
            || old.ignore_build_limit != flags.ignore_build_limit
        {
            self.houses.request_house_tech_tree_recheck(owner);
        }
        Ok(())
    }

    /// Check the live selection before ending an unmodified replay.
    pub fn trainer_can_promote_selected(&self) -> bool {
        let allow_overcap = self.debug_tools.flags.overcap_vet_enabled;
        trainer_write_owner(&self.session, &self.debug_tools, &self.houses).is_ok_and(|owner| {
            self.substrate
                .entities
                .values()
                .any(|entity| promotion_target(entity, owner, allow_overcap))
        })
    }

    pub fn request_trainer_action(&mut self, action: TrainerAction) -> Result<(), DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        self.debug_tools.pending |= match action {
            TrainerAction::HealAll => 1 << 0,
            TrainerAction::VeteranAll => 1 << 1,
            TrainerAction::SuperweaponsReady => 1 << 2,
            TrainerAction::PromoteSelected => 1 << 3,
            TrainerAction::RevealMapOnce => 1 << 4,
            TrainerAction::HealSelected => 1 << 5,
            TrainerAction::CaptureSelected => 1 << 6,
            TrainerAction::IronSelected => 1 << 7,
            TrainerAction::BuffSelectedHp => 1 << 8,
            TrainerAction::SellSelected => 1 << 9,
            TrainerAction::RecallSelectedToBase => 1 << 10,
            TrainerAction::FundHelperAi => 1 << 11,
            TrainerAction::DraftHelperAiArmy => 1 << 12,
            TrainerAction::AbsorbHelperAi => 1 << 13,
            TrainerAction::HelperAiSuperweaponSalvo => 1 << 14,
            TrainerAction::ClearHelperAiBeacon => 1 << 15,
            TrainerAction::SnapshotArmyTemplate => 1 << 16,
            TrainerAction::ClearArmyTemplate => 1 << 17,
            TrainerAction::SelectIdleCombat => 1 << 18,
            TrainerAction::SelectAllHarvesters => 1 << 19,
            TrainerAction::CrateFirepowerSelected => 1 << 20,
            TrainerAction::CrateArmorSelected => 1 << 21,
            TrainerAction::CrateSpeedSelected => 1 << 22,
            TrainerAction::CrateTripleSelected => 1 << 23,
            TrainerAction::DismissAllHelperAi => 1 << 24,
        };
        self.activate_sandbox(owner);
        Ok(())
    }

    /// Add `amount` credits to the living local house in an admitted offline
    /// session (Skirmish or Campaign), clamping safely against `MAX_MONEY_TARGET`.
    pub fn trainer_add_credits(&mut self, amount: i32) -> Result<i32, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(owner);
        self.note_revision();
        let current = self.houses[&owner].economy().credits();
        let delta = if amount >= 0 {
            let room = MAX_MONEY_TARGET.saturating_sub(current).max(0);
            amount.min(room)
        } else {
            let floor = current.saturating_neg().min(0);
            amount.max(floor)
        };
        if delta != 0 {
            crate::sim::credit_income::add_credits(&mut self.houses, owner, delta);
        }
        Ok(self.houses[&owner].economy().credits())
    }

    /// Set the living local house's credit balance to `target` (clamped to
    /// `0..=MAX_MONEY_TARGET`) in an admitted offline session.
    pub fn trainer_set_credits(&mut self, target: i32) -> Result<i32, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(owner);
        self.note_revision();
        let clamped = target.clamp(0, MAX_MONEY_TARGET);
        let current = self.houses[&owner].economy().credits();
        let delta = clamped.wrapping_sub(current);
        if delta != 0 {
            crate::sim::credit_income::add_credits(&mut self.houses, owner, delta);
        }
        Ok(self.houses[&owner].economy().credits())
    }

    fn trainer_ai_target(
        &self,
        target: &str,
    ) -> Result<(InternedId, &crate::sim::house_state::HouseState), DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let house = self
            .houses
            .in_order()
            .find(|house| self.interner.resolve(house.name()).eq_ignore_ascii_case(target))
            .ok_or(DebugToolsError::UnknownHouse)?;
        if house.is_controlled_by_human(self.session.rule_policy())
            || house.is_defeated()
            || house.multiplay_passive()
            || !is_non_observer_house(&self.session, house.name())
            || matches!(
                self.interner.resolve(house.name()),
                "Neutral" | "Civilian" | "Passive" | "Special"
            )
        {
            return Err(DebugToolsError::NotAiHouse);
        }
        Ok((owner, house))
    }

    /// Check a queued change against the live house before closing the replay.
    pub fn trainer_ai_difficulty(
        &self,
        target: &str,
    ) -> Result<crate::sim::house_state::HouseDifficulty, DebugToolsError> {
        self.trainer_ai_target(target).map(|(_, house)| house.difficulty())
    }

    /// Point one computer house at another difficulty while the match runs.
    /// The row rewrites the house's live combat biases and every
    /// difficulty-indexed AI table; leaving Hard also drops the Brutal VERA
    /// commander, a Hard-only seat. This is a trainer write, so it is refused
    /// outside an admitted offline session and closes replay recording instead
    /// of entering the command stream.
    pub fn trainer_set_ai_difficulty(
        &mut self,
        target: &str,
        difficulty: crate::sim::house_state::HouseDifficulty,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<crate::sim::house_state::HouseDifficulty, DebugToolsError> {
        let (owner, house) = self.trainer_ai_target(target)?;
        let target_id = house.name();
        let previous = house.difficulty();
        let country = house.country();
        let policy = self.session.rule_policy();
        if previous == difficulty {
            return Ok(previous);
        }
        let country_biases = country.map_or_else(
            crate::rules::ruleset::CountryDifficultyBiases::default,
            |id| rules.country_difficulty_biases(self.interner.resolve(id)),
        );
        let Some(house) = self.houses.get_mut(&target_id) else {
            return Err(DebugToolsError::UnknownHouse);
        };
        house.set_difficulty_live(difficulty, rules, country_biases, policy);
        self.activate_sandbox(owner);
        self.note_revision();
        Ok(previous)
    }

    fn resolve_trainer_spawn_houses(
        &self,
        target_house: Option<&str>,
    ) -> Result<(InternedId, InternedId), &'static str> {
        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)
            .map_err(|_| "VERA:CheatUnavailable")?;
        let recipient = match target_house.map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => {
                let Some(id) = self.interner.get(name) else {
                    return Err("VERA:CheatUnavailable");
                };
                if !self.houses.get(&id).is_some_and(|house| !house.is_defeated())
                    || !is_non_observer_house(&self.session, id)
                {
                    return Err("VERA:CheatUnavailable");
                }
                id
            }
            None => local_owner,
        };
        Ok((local_owner, recipient))
    }

    /// Read-only pre-check for [`Self::trainer_spawn_units`], so callers can
    /// reject invalid types, bounds, or missing base anchors before closing
    /// replay recording or taking a mutable simulation handle.
    pub fn can_trainer_spawn_units(
        &self,
        type_id: &str,
        count: u16,
        at: Option<(u16, u16)>,
        target_house: Option<&str>,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<(), &'static str> {
        let (_local_owner, recipient) = self.resolve_trainer_spawn_houses(target_house)?;
        self.validate_skirmish_spawn_plan(recipient, type_id, count, at, rules)?;
        Ok(())
    }

    /// Spawn units for the living local house (or another non-observer house
    /// when `target_house` is given) in an admitted offline session (both
    /// offline Skirmish and Campaign), reusing the skirmish spawn placer.
    pub fn trainer_spawn_units(
        &mut self,
        type_id: &str,
        count: u16,
        at: Option<(u16, u16)>,
        target_house: Option<&str>,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<crate::sim::skirmish_cheats::CheatEffect, &'static str> {
        let (local_owner, recipient) = self.resolve_trainer_spawn_houses(target_house)?;
        self.validate_skirmish_spawn_plan(recipient, type_id, count, at, rules)?;
        self.activate_sandbox(local_owner);
        let result = self.spawn_skirmish_units(recipient, type_id, count, at, rules);
        let mut effects = crate::sim::world::FrameEffects::empty();
        self.flush_trainer_follow_ups(rules, &mut effects);
        result
    }

    /// Whether `type_id` is currently an active trainer-granted superweapon for
    /// the living local house.
    pub fn trainer_has_granted_superweapon_id(&self, type_id: InternedId) -> bool {
        let Ok(owner) = trainer_write_owner(&self.session, &self.debug_tools, &self.houses) else {
            return false;
        };
        let in_list = self.debug_tools.owner == Some(owner)
            && self
                .debug_tools
                .granted_supers
                .iter()
                .any(|grant| grant.type_id == type_id);
        self.super_weapons
            .get(&owner)
            .and_then(|weapons| weapons.get(&type_id))
            .is_some_and(|instance| {
                instance.is_active() && (in_list || instance.trainer_grant_origin().is_some())
            })
    }

    /// Whether `sw_id` is currently an active trainer-granted superweapon for
    /// the living local house.
    pub fn trainer_has_granted_superweapon(&self, sw_id: &str) -> bool {
        let Some(type_id) = self.interner.get(sw_id) else {
            return false;
        };
        self.trainer_has_granted_superweapon_id(type_id)
    }

    /// Whether `sw_id` (or its paired `PreClick` source when `sw_id` is a
    /// `PostClick` stage like Chrono Warp) is currently an active trainer grant.
    pub fn trainer_has_granted_or_paired_superweapon(
        &self,
        rules: &crate::rules::ruleset::RuleSet,
        sw_id: &str,
    ) -> bool {
        if self.trainer_has_granted_superweapon(sw_id) {
            return true;
        }
        let Ok(owner) = trainer_write_owner(&self.session, &self.debug_tools, &self.houses) else {
            return false;
        };
        let Some(sw) = rules.super_weapon(sw_id) else {
            return false;
        };
        crate::sim::superweapon::paired_pre_click_source(
            &self.interner,
            &self.houses,
            &self.super_weapons,
            rules,
            owner,
            sw,
        )
        .is_some_and(|pre_id| self.trainer_has_granted_superweapon_id(pre_id))
    }

    /// Whether any trainer-granted superweapon is currently active for the
    /// living local house (read-only pre-check before taking a write lock).
    pub fn has_any_trainer_granted_superweapon(&self) -> bool {
        let Ok(owner) = trainer_write_owner(&self.session, &self.debug_tools, &self.houses) else {
            return false;
        };
        let Some(weapons) = self.super_weapons.get(&owner) else {
            return false;
        };
        let in_list = self.debug_tools.owner == Some(owner)
            && self
                .debug_tools
                .granted_supers
                .iter()
                .any(|grant| weapons.get(&grant.type_id).is_some_and(|i| i.is_active()));
        in_list
            || weapons
                .values()
                .any(|instance| instance.is_active() && instance.trainer_grant_origin().is_some())
    }

    /// Grant (or upgrade) a launchable superweapon to the living local house and
    /// charge it to 100% Ready immediately. When `one_time` is true and the
    /// house did not already own the superweapon, it consumes after one launch;
    /// when false, it stays permanently on the sidebar until revoked or reset.
    pub fn trainer_grant_superweapon(
        &mut self,
        sw_id: &str,
        one_time: bool,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<InternedId, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let sw = trainer_superweapon_launchable(rules, sw_id)
            .ok_or(DebugToolsError::Unavailable)?;
        let type_id = self.interner.intern(&sw.id);
        let receipt = crate::sim::superweapon::grant_super_for_trainer(
            &self.interner,
            &self.session,
            &mut self.substrate,
            &mut self.houses,
            &mut self.super_weapons,
            rules,
            owner,
            type_id,
            one_time,
        )
        .ok_or(DebugToolsError::Unavailable)?;
        if receipt.modified_ownership
            && !self
                .debug_tools
                .granted_supers
                .iter()
                .any(|grant| grant.type_id == type_id)
        {
            self.debug_tools.granted_supers.push(TrainerSuperGrant {
                type_id,
                prev_active: receipt.prev_active,
                prev_can_lose: receipt.prev_can_lose,
                prev_one_time: receipt.prev_one_time,
            });
        }
        self.activate_sandbox(owner);
        self.note_revision();
        Ok(type_id)
    }

    /// Grant (or upgrade) a launchable superweapon to the living local house, starting on
    /// normal recharge (`ready_now = false`, used by `bypass_map_sw_fallback` so T3 fallback
    /// superweapons charge normally instead of arriving 100% ready).
    pub fn trainer_grant_superweapon_charging(
        &mut self,
        sw_id: &str,
        one_time: bool,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<InternedId, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let sw = trainer_superweapon_launchable(rules, sw_id)
            .ok_or(DebugToolsError::Unavailable)?;
        let type_id = self.interner.intern(&sw.id);
        let receipt = crate::sim::superweapon::grant_super_for_trainer_charging(
            &self.interner,
            &self.session,
            &mut self.substrate,
            &mut self.houses,
            &mut self.super_weapons,
            rules,
            owner,
            type_id,
            one_time,
        )
        .ok_or(DebugToolsError::Unavailable)?;
        if receipt.modified_ownership
            && !self
                .debug_tools
                .granted_supers
                .iter()
                .any(|grant| grant.type_id == type_id)
        {
            self.debug_tools.granted_supers.push(TrainerSuperGrant {
                type_id,
                prev_active: receipt.prev_active,
                prev_can_lose: receipt.prev_can_lose,
                prev_one_time: receipt.prev_one_time,
            });
        }
        self.activate_sandbox(owner);
        self.note_revision();
        Ok(type_id)
    }

    /// Grant every launchable superweapon in the active ruleset permanently to
    /// the local house, charged 100% Ready immediately.
    pub fn trainer_grant_all_superweapons(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<usize, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let ids: Vec<String> = rules
            .super_weapon_order
            .iter()
            .filter_map(|id| trainer_superweapon_launchable(rules, id).map(|sw| sw.id.clone()))
            .collect();
        let mut count = 0usize;
        for sw_id in ids {
            let type_id = self.interner.intern(&sw_id);
            if let Some(receipt) = crate::sim::superweapon::grant_super_for_trainer(
                &self.interner,
                &self.session,
                &mut self.substrate,
                &mut self.houses,
                &mut self.super_weapons,
                rules,
                owner,
                type_id,
                false,
            ) {
                if receipt.modified_ownership
                    && !self
                        .debug_tools
                        .granted_supers
                        .iter()
                        .any(|grant| grant.type_id == type_id)
                {
                    self.debug_tools.granted_supers.push(TrainerSuperGrant {
                        type_id,
                        prev_active: receipt.prev_active,
                        prev_can_lose: receipt.prev_can_lose,
                        prev_one_time: receipt.prev_one_time,
                    });
                }
                count += 1;
            }
        }
        if count > 0 {
            self.activate_sandbox(owner);
            self.note_revision();
        }
        Ok(count)
    }

    /// Revoke a single trainer-granted superweapon for the local house.
    /// Restores pre-trainer ownership flags, keeping superweapons backed by a
    /// live owned building or a prior campaign trigger grant active while
    /// deactivating building-less trainer grants immediately.
    pub fn trainer_revoke_superweapon(
        &mut self,
        sw_id: &str,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<bool, DebugToolsError> {
        self.reconcile_saved_trainer_super_grants();
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let Some(type_id) = self.interner.get(sw_id) else {
            return Ok(false);
        };
        let Some(pos) = self
            .debug_tools
            .granted_supers
            .iter()
            .position(|grant| grant.type_id == type_id)
        else {
            return Ok(false);
        };
        let grant = self.debug_tools.granted_supers.remove(pos);
        let deactivated = crate::sim::superweapon::revoke_super_for_trainer(
            &mut self.substrate,
            &self.interner,
            &self.session,
            &mut self.sound_events,
            &mut self.houses,
            &mut self.power_states,
            &mut self.super_weapons,
            rules,
            owner,
            grant.type_id,
            grant.prev_active,
            grant.prev_can_lose,
            grant.prev_one_time,
        );
        if deactivated {
            self.apply_call_follow_ups(rules, &mut crate::sim::world::FrameEffects::empty());
        }
        self.note_revision();
        Ok(true)
    }

    /// Revoke every trainer-granted superweapon for the local house, keeping
    /// any superweapon provided by a real owned building or a prior campaign
    /// trigger grant.
    pub fn trainer_clear_granted_superweapons(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<usize, DebugToolsError> {
        self.reconcile_saved_trainer_super_grants();
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let granted = std::mem::take(&mut self.debug_tools.granted_supers);
        let count = granted.len();
        let mut any_deactivated = false;
        for grant in granted {
            any_deactivated |= crate::sim::superweapon::revoke_super_for_trainer(
                &mut self.substrate,
                &self.interner,
                &self.session,
                &mut self.sound_events,
                &mut self.houses,
                &mut self.power_states,
                &mut self.super_weapons,
                rules,
                owner,
                grant.type_id,
                grant.prev_active,
                grant.prev_can_lose,
                grant.prev_one_time,
            );
        }
        if any_deactivated {
            self.apply_call_follow_ups(rules, &mut crate::sim::world::FrameEffects::empty());
        }
        if count > 0 {
            self.note_revision();
        }
        Ok(count)
    }

    /// At the existing master-frame boundary; queued actions are consumed once.
    pub fn apply_debug_tools(&mut self, rules: &crate::rules::ruleset::RuleSet) {
        #[cfg(feature = "debug-tools")]
        Self::refresh_debug_event_selection(&mut self.debug_tools, &mut self.substrate);
        let Ok(owner) = trainer_write_owner(&self.session, &self.debug_tools, &self.houses) else {
            if self.debug_tools.owner.is_some()
                || self.debug_tools.pending != 0
                || self.has_any_persisted_trainer_super_grants()
            {
                let _ = self.revoke_persisted_trainer_super_grants_when_disabled(rules);
                self.clear_debug_tools();
            }
            return;
        };
        if self.debug_tools.owner.is_some_and(|old| old != owner) {
            let _ = self.revoke_persisted_trainer_super_grants_when_disabled(rules);
            self.clear_debug_tools();
            return;
        }
        if !self.offline_sandbox_active() {
            return;
        }
        self.ensure_dynamic_ai_unlocked_tl(rules);
        let frame_now = self.session.binary_frame();
        if frame_now % 15 == 0 || !self.debug_tools.player_allied_houses_ready {
            let allied: Vec<InternedId> = self
                .houses
                .order()
                .iter()
                .copied()
                .filter(|&hid| {
                    hid != owner && self.house_alliances.is_allied(&self.interner, owner, hid)
                })
                .collect();
            self.debug_tools.player_allied_houses = allied;
            self.debug_tools.player_allied_houses_ready = true;
        }
        if !self.debug_tools.protected_entity_ids.is_empty() {
            let ents = &self.substrate.entities;
            self.debug_tools
                .protected_entity_ids
                .retain(|&id| ents.get(id).is_some_and(|e| e.lifecycle.object_alive()));
        }
        if !self.debug_tools.granted_supers.is_empty() {
            let super_weapons = &self.super_weapons;
            self.debug_tools.granted_supers.retain(|grant| {
                super_weapons
                    .get(&owner)
                    .and_then(|weapons| weapons.get(&grant.type_id))
                    .is_some_and(|instance| instance.is_active())
            });
        }
        let flags = self.debug_tools.flags;
        let pending = std::mem::take(&mut self.debug_tools.pending);
        if !flags.active()
            && pending == 0
            && self.debug_tools.helper_ai_houses.is_empty()
            && self.debug_tools.warlord_ai_houses.is_empty()
            && self.debug_tools.enemy_reinforcement_ai_houses.is_empty()
            && self.debug_tools.pending_helper_spawns.is_empty()
            && self.debug_tools.pending_warlord_spawns == 0
            && self.debug_tools.pending_enemy_reinforcement_spawns == 0
            && self.debug_tools.pending_doctrine_spawns.is_empty()
            && self.debug_tools.strategic_airdrop.active_planes.is_empty()
            && self
                .debug_tools
                .strategic_airdrop
                .pending_ai_touchdown_orders
                .is_empty()
        {
            // A1: default CheatFlags must never starve the Armory / achievements / enemy
            // mutations tick, deferred Mutators 2.0 work, or non-Ares trainer EMP decay.
            self.decay_non_ares_trainer_emp(rules);
            self.run_deferred_transmutations(owner, rules);
            self.run_deferred_bio_contagion_spawns(owner, rules);
            if frame_now % 15 == 0 {
                self.tick_armory_and_enemy_mutations(owner, flags, frame_now, rules);
            }
            return;
        }
        self.note_revision();
        self.decay_non_ares_trainer_emp(rules);
        self.run_deferred_transmutations(owner, rules);
        self.run_deferred_bio_contagion_spawns(owner, rules);
        if flags.infinite_money
            && let Some(house) = self.houses.get_mut(&owner)
            && house.economy().credits() < flags.money_target
        {
            // Add_Credits is the existing balance owner. Modulo subtraction
            // reaches the bounded target even from a native negative balance.
            let shortfall = flags.money_target.wrapping_sub(house.economy().credits());
            house.economy_mut().add_credits(shortfall);
        }
        let frame = self.session.binary_frame();
        if flags.instant_superweapons {
            for (type_id, instance) in self.super_weapons.house_instances_mut(&owner) {
                if let Some(sw) = rules.super_weapon(self.interner.resolve(*type_id))
                    && instance.needs_debug_instant_charge(sw, frame)
                {
                    instance.debug_charge_full(sw, frame);
                }
            }
        }
        // Infinite ammo / Air no-reload for local player units/aircraft.
        if flags.infinite_ammo || flags.air_no_reload {
            for entity in self.substrate.entities.values_mut() {
                if entity.owner() == owner
                    && entity.lifecycle.object_alive()
                    && !entity.death.is_dying()
                    && let Some(ammo) = entity.ammo_mut()
                    && ammo.max() > 0
                    && ammo.current() < ammo.max()
                {
                    ammo.refill();
                }
            }
        }
        // Smooth auto-repair for buildings & units.
        if (flags.auto_repair_buildings && frame % 6 == 0)
            || (flags.auto_repair_units && frame % 8 == 0)
        {
            let do_bldg = flags.auto_repair_buildings && frame % 6 == 0;
            let do_unit = flags.auto_repair_units && frame % 8 == 0;
            let mut healed_structure = false;
            let (entities, interner) =
                entities_mut_and_interner(&mut self.substrate.entities, &self.interner);
            for entity in entities.values_mut() {
                if entity.owner() != owner
                    || !entity.lifecycle.object_alive()
                    || entity.death.is_dying()
                    || entity.health.current() <= 0
                {
                    continue;
                }
                let is_bldg =
                    entity.category() == crate::map::entities::EntityCategory::Structure;
                if (is_bldg && !do_bldg) || (!is_bldg && !do_unit) {
                    continue;
                }
                if let Some(object) = interner.object_type(entity.type_ref(), rules)
                    && entity.health.current() < object.strength
                {
                    let step = if is_bldg {
                        (object.strength / 50).max(4)
                    } else {
                        (object.strength / 40).max(3)
                    };
                    let next = entity.health.current().saturating_add(step).min(object.strength);
                    entity.health.set(next);
                    healed_structure |= is_bldg;
                }
            }
            if healed_structure {
                Self::invalidate_house_power(&self.houses, &mut self.power_states, owner, true);
            }
        }
        // Periodic Challenge Mutators (Perma Iron, Perma Shield, Stealth Army, Nuclear Surge, Heroic Aura).
        if flags.any_mutator_active() {
            self.apply_periodic_mutators(owner, flags, frame, rules);
        }
        // Keep simulation `FogState` & enemy discovery synced with persistent `flags.reveal_map`
        // so human aircraft firing-cell search, Guard target discovery, cursor attacks, and
        // `FireIntoShroud=no` superweapons match the visually revealed map.
        if flags.reveal_map {
            if self
                .debug_tools
                .reveal_map_last_synced_frame
                .is_none_or(|prev| frame < prev || frame.saturating_sub(prev) >= 30)
            {
                self.debug_tools.reveal_map_last_synced_frame = Some(frame);
                self.reveal_map_for_owner(owner, rules);
            }
        } else {
            self.debug_tools.reveal_map_last_synced_frame = None;
        }
        // Auto-Repeat Production (mobile factory tabs only).
        if flags.auto_repeat_prod {
            self.apply_auto_repeat_production(owner, flags, frame, rules);
        }
        // Precision MicroPilot Co-Pilot.
        if flags.micro_enabled && frame % 12 == 0 {
            self.apply_micro_pilot(owner, flags, frame, rules);
        }
        // Drain frame-paced batch AI queues smoothly (up to 2 Helpers + 2 Warlords per tick)
        // so clicking "+批量AI" / "+混战军阀" never freezes the UI thread.
        for _ in 0..2 {
            let Some(cell) = self.debug_tools.pending_helper_spawns.pop_front() else {
                break;
            };
            if self.houses.order().len() >= crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT {
                self.debug_tools.pending_helper_spawns.clear();
                break;
            }
            if let Ok((house_key, _)) = self.trainer_deploy_helper_ai(Some(cell), rules) {
                self.debug_tools.pending_dynamic_ai_colors.push(house_key);
            }
        }
        for _ in 0..2 {
            if self.debug_tools.pending_warlord_spawns == 0 {
                break;
            }
            if self.houses.order().len() >= crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT {
                self.debug_tools.pending_warlord_spawns = 0;
                break;
            }
            self.debug_tools.pending_warlord_spawns -= 1;
            if let Some((house_key, _)) = self.spawn_single_warlord_ai(owner, rules) {
                self.debug_tools.pending_dynamic_ai_colors.push(house_key);
            }
        }
        for _ in 0..2 {
            if self.debug_tools.pending_enemy_reinforcement_spawns == 0 {
                break;
            }
            if self.houses.order().len() >= crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT {
                self.debug_tools.pending_enemy_reinforcement_spawns = 0;
                break;
            }
            self.debug_tools.pending_enemy_reinforcement_spawns -= 1;
            if let Some((house_key, _)) = self.spawn_single_enemy_reinforcement_ai(owner, rules) {
                self.debug_tools.pending_dynamic_ai_colors.push(house_key);
            }
        }
        for _ in 0..2 {
            let Some((cell, allegiance, side, doctrine_id)) =
                self.debug_tools.pending_doctrine_spawns.pop_front()
            else {
                break;
            };
            if self.houses.order().len() >= crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT {
                self.debug_tools.pending_doctrine_spawns.clear();
                break;
            }
            let _ = self.trainer_spawn_dynamic_ai_at_cell(
                Some(cell),
                allegiance,
                side,
                Some(&doctrine_id),
                rules,
            );
        }
        // Flush dynamic AI factory build-rate refresh on the very next frame after
        // switching `ai_doctrine.prod_speed` (0-frame latency for in-progress builds).
        if std::mem::take(&mut self.debug_tools.dynamic_ai_prod_rate_dirty) {
            let all_dynamic: Vec<InternedId> = self
                .debug_tools
                .helper_ai_houses
                .iter()
                .chain(self.debug_tools.enemy_reinforcement_ai_houses.iter())
                .chain(self.debug_tools.warlord_ai_houses.iter())
                .copied()
                .collect();
            for ai_id in all_dynamic {
                if let Some(house) = self.houses.get_mut(&ai_id)
                    && !house.is_defeated()
                {
                    let country_name = self.interner.resolve(house.house_type_id());
                    apply_dynamic_ai_build_time_factor(
                        house,
                        self.debug_tools.ai_doctrine.prod_speed,
                        rules,
                        country_name,
                    );
                    crate::sim::production::refresh_factory_rates_for_house(
                        &self.substrate.entities,
                        &self.interner,
                        &mut self.production,
                        &self.houses,
                        &self.power_states,
                        rules,
                        ai_id,
                    );
                }
            }
        }
        // General AI (`AiPresetExt`) per-frame runtime: overcapacity OpenTopped payloads,
        // tier-scaled airdrops, pure periodic & 3x3 two-stage ChronoSphere->ChronoWarp ambushes,
        // 7 specialized micro scripts, and `11x` (`Burst1000`) 20-unit forced wave push.
        if !self.debug_tools.helper_ai_houses.is_empty()
            || !self.debug_tools.warlord_ai_houses.is_empty()
            || !self.debug_tools.enemy_reinforcement_ai_houses.is_empty()
            || !self.debug_tools.strategic_airdrop.active_planes.is_empty()
            || !self
                .debug_tools
                .strategic_airdrop
                .pending_ai_touchdown_orders
                .is_empty()
        {
            self.tick_general_ai_runtime(owner, frame, rules);
        }
        // Allied Helper AI MCV tactical stance & beacon controller (plus Warlord & Enemy Reinforcement maintenance).
        let helper_cadence = if self.debug_tools.helper_ai_houses.len() > 16 {
            30
        } else {
            20
        };
        if (!self.debug_tools.helper_ai_houses.is_empty()
            || !self.debug_tools.warlord_ai_houses.is_empty()
            || !self.debug_tools.enemy_reinforcement_ai_houses.is_empty())
            && frame % helper_cadence == 0
        {
            self.apply_helper_ai_stance(owner, flags, frame, rules);
        }
        // Dynamic AI Rally Pass (every 75 frames = 5s @ 15fps):
        // Assign fan-shaped outer rally points facing enemy (12-18 cells out) so units exit
        // normally through real factory doorways and roll cleanly out of the base without
        // spawning out of thin air or teleporting.
        if (!self.debug_tools.helper_ai_houses.is_empty()
            || !self.debug_tools.warlord_ai_houses.is_empty()
            || !self.debug_tools.enemy_reinforcement_ai_houses.is_empty())
            && frame % 75 == 0
        {
            self.assign_dynamic_ai_outer_rally_points(owner, rules);
        }
        // Auto-Maintain Army Template production replacer.
        if flags.army_template_enabled
            && !self.debug_tools.army_template.is_empty()
            && frame % 25 == 0
        {
            self.apply_army_template(owner, rules);
        }
        // Dynamic Battlefield Director (crate drops, ally reinforcements, enemy tide waves).
        if (flags.director_crate_drops || flags.director_ally_waves || flags.director_enemy_waves)
            && frame % 15 == 0
        {
            self.apply_battlefield_director(owner, flags, frame, rules);
        }
        // Commander Armory (T3 fallback SW, achievements, nano-repair) & Enemy AI Mutations (Summon Portals, Epic Waves, Regen, Hyper-Expand).
        if frame % 15 == 0 {
            self.tick_armory_and_enemy_mutations(owner, flags, frame, rules);
        }
        if pending & (1 << 0) != 0 {
            let mut healed_structure = false;
            let (entities, interner) =
                entities_mut_and_interner(&mut self.substrate.entities, &self.interner);
            for entity in entities.values_mut() {
                if entity.owner() != owner
                    || !entity.lifecycle.object_alive()
                    || entity.death.is_dying()
                    || entity.health.current() <= 0
                {
                    continue;
                }
                if let Some(object) = interner.object_type(entity.type_ref(), rules)
                    && object.strength > entity.health.current()
                {
                    entity.health.set(object.strength);
                    healed_structure |=
                        entity.category() == crate::map::entities::EntityCategory::Structure;
                }
            }
            // The paused action bypasses Building AI's ordinary health sample.
            // Ask the existing House owner to refresh retained generation even
            // if the building's next live AI visit is gated.
            if healed_structure {
                Self::invalidate_house_power(&self.houses, &mut self.power_states, owner, true);
            }
        }
        if pending & (1 << 1) != 0 {
            for entity in self.substrate.entities.values_mut() {
                if entity.owner() == owner
                    && entity.lifecycle.object_alive()
                    && !entity.death.is_dying()
                    && entity.category() != crate::map::entities::EntityCategory::Structure
                {
                    entity.veterancy.set_elite();
                }
            }
        }
        if pending & (1 << 2) != 0 {
            let sw_cap = u16::from(flags.sw_charge_cap);
            for (type_id, instance) in self.super_weapons.house_instances_mut(&owner) {
                if let Some(sw) = rules.super_weapon(self.interner.resolve(*type_id)) {
                    instance.debug_charge_full(sw, frame);
                    if sw_cap > 0 {
                        instance.debug_fill_stockpile(sw, sw_cap);
                    }
                }
            }
        }
        if pending & (1 << 3) != 0 {
            let allow_overcap = flags.overcap_vet_enabled;
            let targets: Vec<u64> = self
                .substrate
                .entities
                .values()
                .filter(|entity| promotion_target(entity, owner, allow_overcap))
                .map(|entity| entity.stable_id())
                .collect();
            for id in targets {
                let current = self.trainer_overcap_rank(id);
                let cap = if allow_overcap { 5 } else { 2 };
                if current < cap {
                    let _ = self.trainer_promote_unit_one_step(id);
                }
            }
        }
        if pending & (1 << 4) != 0 {
            self.reveal_map_for_owner(owner, rules);
        }
        // Heal Selected (friendly or any selected entity to full strength).
        if pending & (1 << 5) != 0 {
            let mut healed_structure_owners = std::collections::BTreeSet::new();
            let (entities, interner) =
                entities_mut_and_interner(&mut self.substrate.entities, &self.interner);
            for entity in entities.values_mut() {
                if !entity.seldom.selection.is_selected()
                    || !entity.lifecycle.object_alive()
                    || entity.death.is_dying()
                    || entity.health.current() <= 0
                {
                    continue;
                }
                if let Some(object) = interner.object_type(entity.type_ref(), rules)
                    && object.strength > entity.health.current()
                {
                    entity.health.set(object.strength);
                    if entity.category() == crate::map::entities::EntityCategory::Structure {
                        healed_structure_owners.insert(entity.owner());
                    }
                }
            }
            for healed_owner in healed_structure_owners {
                Self::invalidate_house_power(&self.houses, &mut self.power_states, healed_owner, true);
            }
        }
        // Capture Selected (convert selected enemy/neutral units & buildings to player).
        if pending & (1 << 6) != 0 {
            let targets: Vec<u64> = self
                .substrate
                .entities
                .values()
                .filter(|e| {
                    e.seldom.selection.is_selected()
                        && e.owner() != owner
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                })
                .map(|e| e.stable_id())
                .collect();
            for id in targets {
                self.change_owner_with_rules(
                    id,
                    owner,
                    rules,
                    None,
                    &mut crate::sim::world::FrameEffects::empty(),
                );
            }
        }
        // Iron Curtain Selected (12 seconds = 180 frames, safe for infantry!).
        if pending & (1 << 7) != 0 {
            let iron_frames = self.debug_tools.flags.effective_mut_iron_duration_frames();
            for entity in self.substrate.entities.values_mut() {
                if entity.seldom.selection.is_selected()
                    && entity.lifecycle.object_alive()
                    && !entity.death.is_dying()
                {
                    crate::sim::superweapon::invulnerability::apply_invulnerability(
                        entity,
                        frame,
                        iron_frames,
                        crate::sim::superweapon::invulnerability::InvulnKind::IronCurtain,
                    );
                }
            }
        }
        // Buff Selected HP x3 (overcharge current HP up to 3x max strength).
        if pending & (1 << 8) != 0 {
            let mut buffed_structure_owners = std::collections::BTreeSet::new();
            let (entities, interner) =
                entities_mut_and_interner(&mut self.substrate.entities, &self.interner);
            for entity in entities.values_mut() {
                if !entity.seldom.selection.is_selected()
                    || !entity.lifecycle.object_alive()
                    || entity.death.is_dying()
                    || entity.health.current() <= 0
                {
                    continue;
                }
                let Some(object) = interner.object_type(entity.type_ref(), rules) else {
                    continue;
                };
                let target = object.strength.max(1).saturating_mul(3).min(1_000_000);
                if entity.health.current() < target {
                    entity.health.set(target);
                    if entity.category() == crate::map::entities::EntityCategory::Structure {
                        buffed_structure_owners.insert(entity.owner());
                    }
                }
            }
            for buffed_owner in buffed_structure_owners {
                Self::invalidate_house_power(&self.houses, &mut self.power_states, buffed_owner, true);
            }
        }
        // Force Sell Selected (owned buildings and mobile units).
        if pending & (1 << 9) != 0 {
            let targets: Vec<(u64, crate::map::entities::EntityCategory)> = self
                .substrate
                .entities
                .values()
                .filter(|e| {
                    e.seldom.selection.is_selected()
                        && e.owner() == owner
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                })
                .map(|e| (e.stable_id(), e.category()))
                .collect();
            for (id, cat) in targets {
                if cat == crate::map::entities::EntityCategory::Structure {
                    let _ = crate::sim::production::sell_back(
                        self,
                        rules,
                        id,
                        crate::sim::production::SellOrder::Player,
                        None,
                        &mut crate::sim::world::FrameEffects::empty(),
                    );
                } else {
                    let mut effects = crate::sim::world::FrameEffects::empty();
                    let _ = crate::sim::production::foot_on_sold(
                        self,
                        rules,
                        id,
                        crate::sim::world::UninitContext::new(rules).with_effects(&mut effects),
                    );
                }
            }
        }
        // Recall Selected mobile units back to player base via instant synchronous ground relocation
        // (zero Teleport piggyback locomotor, preserving hero C4 & weapon readiness).
        if pending & (1 << 10) != 0 {
            if let Some(base_cell) = self.trainer_base_anchor(owner) {
                let targets: Vec<u64> = self
                    .substrate
                    .entities
                    .values()
                    .filter(|e| {
                        e.seldom.selection.is_selected()
                            && e.owner() == owner
                            && e.lifecycle.object_alive()
                            && !e.lifecycle.in_limbo()
                            && !e.death.is_dying()
                            && e.passenger_role().transporter().is_none()
                            && matches!(
                                e.category(),
                                crate::map::entities::EntityCategory::Infantry
                                    | crate::map::entities::EntityCategory::Unit
                            )
                    })
                    .map(|e| e.stable_id())
                    .collect();
                let _ = self.trainer_relocate_ground_units_to_cell(&targets, base_cell, rules);
            }
        }
        // Fund all living Helper AI houses (+$20,000 each); production speed stays strictly driven
        // by decoupled `ai_doctrine.prod_speed` (never clobbered by legacy `helper_ai_normal_mode`).
        if pending & (1 << 11) != 0 {
            let helpers = self.debug_tools.helper_ai_houses.clone();
            let now = self.session.binary_frame();
            let burst_speed = self.debug_tools.ai_doctrine.prod_speed
                == crate::sim::ai_doctrine::AiProdSpeed::Burst1000;
            for helper_id in helpers {
                if self
                    .houses
                    .get(&helper_id)
                    .is_some_and(|h| !h.is_defeated())
                {
                    crate::sim::credit_income::add_credits(&mut self.houses, helper_id, 20_000);
                    if burst_speed {
                        let prev_until = self
                            .debug_tools
                            .helper_ai_boost_until
                            .get(&helper_id)
                            .copied()
                            .unwrap_or(now);
                        let next_until = prev_until
                            .max(now)
                            .saturating_add(HELPER_AI_FUND_BOOST_FRAMES);
                        self.debug_tools
                            .helper_ai_boost_until
                            .insert(helper_id, next_until);
                    }
                }
            }
        }
        // Draft Helper AI frontline combat units to player (keeping buildings, harvesters & MCVs).
        if pending & (1 << 12) != 0 {
            let helpers = self.debug_tools.helper_ai_houses.clone();
            let draft_ids: Vec<u64> = self
                .substrate
                .entities
                .values()
                .filter(|e| {
                    helpers.contains(&e.owner())
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                        && e.category() != crate::map::entities::EntityCategory::Structure
                        && !e.is_harvester(self.substrate.miners.get(e.stable_id()))
                        && !rules
                            .general
                            .base_unit_types
                            .iter()
                            .any(|bu| self.interner.resolve(e.type_ref()).eq_ignore_ascii_case(bu))
                })
                .map(|e| e.stable_id())
                .collect();
            for id in draft_ids {
                self.change_owner_with_rules(
                    id,
                    owner,
                    rules,
                    None,
                    &mut crate::sim::world::FrameEffects::empty(),
                );
            }
        }
        // Absorb ALL Helper AI buildings & units into player's house cleanly.
        if pending & (1 << 13) != 0 {
            let helpers = std::mem::take(&mut self.debug_tools.helper_ai_houses);
            self.debug_tools.helper_ai_boost_until.clear();
            self.debug_tools.air_strike_squads.clear();
            self.debug_tools
                .ai_doctrine
                .beacons
                .retain(|b| b.kind != crate::sim::ai_doctrine::AiBeaconKind::AirStrike);
            for &helper_id in &helpers {
                if let Some(idx) =
                    crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&self.houses, helper_id)
                {
                    self.debug_tools.ai_doctrine.remove_house(idx);
                }
                if let Some(power) = self.power_states.get_mut(&helper_id) {
                    power.set_debug_full_power(false);
                }
                if let Some(house) = self.houses.get_mut(&helper_id) {
                    house.set_module_build_time(None);
                }
            }
            let absorb_ids: Vec<u64> = self
                .substrate
                .entities
                .values()
                .filter(|e| {
                    helpers.contains(&e.owner())
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                })
                .map(|e| e.stable_id())
                .collect();
            for id in absorb_ids {
                self.change_owner_with_rules(
                    id,
                    owner,
                    rules,
                    None,
                    &mut crate::sim::world::FrameEffects::empty(),
                );
            }
        }
        // Coordinated Helper AI Superweapon Salvo (fire all ready Helper AI superweapons now,
        // unless Helper AI superweapons are disabled via `sw_ally_rate == 0`).
        if pending & (1 << 14) != 0 && flags.sw_ally_rate != 0 {
            let helpers = self.debug_tools.helper_ai_houses.clone();
            let reg = rules.overlay_registry();
            for helper_id in helpers {
                if self
                    .houses
                    .get(&helper_id)
                    .is_some_and(|h| !h.is_defeated())
                {
                    let mut effects = crate::sim::world::FrameEffects::empty();
                    crate::sim::superweapon::ai_fire::try_fire(
                        self,
                        rules,
                        helper_id,
                        Some(reg),
                        &mut effects,
                    );
                }
            }
        }
        // Clear ALL active Helper AI tactical beacons (both multi-beacons and legacy single beacon).
        if pending & (1 << 15) != 0 {
            self.debug_tools.ai_doctrine.clear_beacons();
            self.debug_tools.air_strike_squads.clear();
            self.debug_tools.helper_ai_beacon = None;
            self.debug_tools.beacon_retarget_pending = true;
        }
        // Snapshot currently selected player mobile units as Auto-Maintain Army Template.
        if pending & (1 << 16) != 0 {
            let mut template = std::collections::BTreeMap::<String, usize>::new();
            for e in self.substrate.entities.values() {
                if e.owner() != owner
                    || !e.lifecycle.object_alive()
                    || e.lifecycle.in_limbo()
                    || e.death.is_dying()
                    || !e.seldom.selection.is_selected()
                    || e.category() == crate::map::entities::EntityCategory::Structure
                {
                    continue;
                }
                let type_name = self.interner.resolve(e.type_ref()).to_owned();
                *template.entry(type_name).or_insert(0) += 1;
            }
            if !template.is_empty() {
                self.debug_tools.army_template = template;
                self.debug_tools.flags.army_template_enabled = true;
            }
        }
        // Clear saved Army Template.
        if pending & (1 << 17) != 0 {
            self.debug_tools.army_template.clear();
            self.debug_tools.flags.army_template_enabled = false;
        }
        // Smart-Select: all idle living player combat units (Ground/Air, non-harvester, non-MCV).
        if pending & (1 << 18) != 0 {
            use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
            use crate::sim::mission::MissionType;
            let miners = &self.substrate.miners;
            let interner = &self.interner;
            for e in self.substrate.entities.values_mut() {
                let is_idle_combat = e.owner() == owner
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && matches!(
                        e.category(),
                        EntityCategory::Unit | EntityCategory::Infantry | EntityCategory::Aircraft
                    )
                    && !e.is_harvester(miners.get(e.stable_id()))
                    && !rules
                        .general
                        .base_unit_types
                        .iter()
                        .any(|bu| interner.resolve(e.type_ref()).eq_ignore_ascii_case(bu))
                    && matches!(
                        e.mission.current().known(),
                        Some(MissionType::Guard | MissionType::AreaGuard | MissionType::Stop)
                    );
                if is_idle_combat {
                    e.seldom.selection.select();
                } else if e.seldom.selection.is_selected() {
                    e.seldom.selection.deselect();
                }
            }
        }
        // Smart-Select: all living player harvesters/miners.
        if pending & (1 << 19) != 0 {
            let miners = &self.substrate.miners;
            for e in self.substrate.entities.values_mut() {
                let is_my_harv = e.owner() == owner
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && e.is_harvester(miners.get(e.stable_id()));
                if is_my_harv {
                    e.seldom.selection.select();
                } else if e.seldom.selection.is_selected() {
                    e.seldom.selection.deselect();
                }
            }
        }
        // Native Crate Buffs (bits 20..=23): fixed strong non-stacking tier + native crate sound.
        if pending & ((1 << 20) | (1 << 21) | (1 << 22) | (1 << 23)) != 0 {
            const TRAINER_CRATE_FIREPOWER: f64 = 1.35; // +35% Firepower
            const TRAINER_CRATE_ARMOR: f64 = 1.0 / 0.65; // +35% Damage Reduction
            const TRAINER_CRATE_SPEED: f64 = 1.25; // +25% Move Speed
            let triple = pending & (1 << 23) != 0;
            let want_fp = triple || (pending & (1 << 20) != 0);
            let want_armor = triple || (pending & (1 << 21) != 0);
            let want_speed = triple || (pending & (1 << 22) != 0);
            let ares = rules.ares_form();
            let mut sound_pos: Option<crate::sim::components::Position> = None;
            let (entities, interner) =
                entities_mut_and_interner(&mut self.substrate.entities, &self.interner);
            for entity in entities.values_mut() {
                if entity.owner() != owner
                    || !entity.lifecycle.object_alive()
                    || entity.death.is_dying()
                    || !entity.seldom.selection.is_selected()
                {
                    continue;
                }
                let mut changed = false;
                if want_fp {
                    changed |= entity
                        .seldom
                        .crate_multipliers
                        .apply_trainer_firepower_floor(TRAINER_CRATE_FIREPOWER);
                }
                if want_armor {
                    changed |= entity
                        .seldom
                        .crate_multipliers
                        .apply_trainer_armor_floor(TRAINER_CRATE_ARMOR);
                }
                if want_speed && entity.category().is_foot() {
                    changed |= entity
                        .foot_speed
                        .apply_trainer_speed_floor(TRAINER_CRATE_SPEED);
                }
                if changed {
                    if ares {
                        entity.recompute_ares_attached_stats(rules, interner);
                    }
                    if sound_pos.is_none() {
                        sound_pos = Some(entity.position);
                    }
                }
            }
            if let Some(pos) = sound_pos {
                let sound_name = if want_fp {
                    rules.general.crate_fire_sound.as_deref()
                } else if want_armor {
                    rules.general.crate_armour_sound.as_deref()
                } else {
                    rules.general.crate_speed_sound.as_deref()
                }
                .or(rules.general.crate_fire_sound.as_deref())
                .or(rules.general.crate_armour_sound.as_deref())
                .or(rules.general.crate_speed_sound.as_deref());
                if let Some(sound) = sound_name {
                    self.sound_events
                        .emit(crate::sim::world::SimSoundEvent::voc_at_for(
                            rules.sound_name(sound),
                            Some([owner, owner]),
                            &pos,
                        ));
                }
            }
        }
        // Dismiss All Helper AI (bit 24).
        if pending & (1 << 24) != 0 {
            let _ = self.trainer_dismiss_all_helper_ais(rules);
        }
        let mut effects = crate::sim::world::FrameEffects::empty();
        self.flush_trainer_follow_ups(rules, &mut effects);
    }

    /// Drain any `call_follow_ups` and `discovery_follow_ups`/`anims` follow-ups
    /// produced by frame-start `apply_debug_tools` or frame-external `trainer_*`
    /// mutations so `master_frame.rs` frame-boundary invariants never panic.
    pub(crate) fn flush_trainer_follow_ups(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
        effects: &mut crate::sim::world::FrameEffects<'_>,
    ) {
        for _ in 0..8 {
            let had_call = !self.substrate.call_follow_ups.is_empty();
            if had_call {
                self.apply_call_follow_ups(rules, effects);
            }
            let had_world = super::world::has_world_follow_ups(
                &self.substrate.anims,
                &self.substrate.discovery_follow_ups,
            );
            if had_world {
                self.apply_world_follow_ups(rules, effects);
            }
            if !had_call && !had_world {
                break;
            }
        }
    }

    /// Whether frame-paced batch AI spawns have new house names awaiting color assignment.
    pub fn has_pending_dynamic_ai_colors(&self) -> bool {
        !self.debug_tools.pending_dynamic_ai_colors.is_empty()
    }

    /// Drain newly trickled dynamic AI house names for app-side color registration.
    pub fn take_pending_dynamic_ai_colors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.debug_tools.pending_dynamic_ai_colors)
    }

    /// Number of currently living Helper AI houses deployed by the player.
    pub fn trainer_helper_ai_count(&self) -> usize {
        self.debug_tools
            .helper_ai_houses
            .iter()
            .filter(|id| self.houses.get(id).is_some_and(|h| !h.is_defeated()))
            .count()
    }

    /// Maximum remaining seconds of the Helper AI +1000% build-speed sprint buff
    /// across all living Helper AI houses (0 when none are currently boosted).
    pub fn trainer_helper_ai_boost_secs(&self) -> u32 {
        let now = self.session.binary_frame();
        self.debug_tools
            .helper_ai_houses
            .iter()
            .filter(|id| self.houses.get(id).is_some_and(|h| !h.is_defeated()))
            .filter_map(|id| self.debug_tools.helper_ai_boost_until.get(id).copied())
            .filter(|&until| until > now)
            .map(|until| (until.saturating_sub(now) + 14) / 15)
            .max()
            .unwrap_or(0)
    }

    /// Teleport all selected friendly ground units (`Infantry | Unit`) synchronously to distinct
    /// passable cells around `cell` without attaching a 60-frame `LocomotorKind::Teleport` piggyback
    /// (preventing hero/Tanya `Walk` locomotor & C4 `Sabotage` corruption).
    pub fn trainer_teleport_selected_to(
        &mut self,
        cell: (u16, u16),
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<usize, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(owner);
        self.note_revision();
        let targets: Vec<u64> = self
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.seldom.selection.is_selected()
                    && e.owner() == owner
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && e.passenger_role().transporter().is_none()
                    && matches!(
                        e.category(),
                        crate::map::entities::EntityCategory::Infantry
                            | crate::map::entities::EntityCategory::Unit
                    )
            })
            .map(|e| e.stable_id())
            .collect();
        let moved = self.trainer_relocate_ground_units_to_cell(&targets, cell, rules);
        let mut effects = crate::sim::world::FrameEffects::empty();
        self.flush_trainer_follow_ups(rules, &mut effects);
        Ok(moved)
    }

    /// Toggle permanent mission-objective protection (`protected_entity_ids`) on all currently
    /// selected live entities (units or buildings of any house).
    /// Returns `(affected_count, now_protected, total_protected_count)`.
    pub fn trainer_toggle_protect_selected(&mut self) -> Result<(usize, bool, usize), DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(owner);
        self.note_revision();
        let mut selected: Vec<u64> = self
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.seldom.selection.is_selected()
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
            })
            .map(|e| e.stable_id())
            .collect();
        selected.sort_unstable();
        if selected.is_empty() {
            return Ok((0, false, self.debug_tools.protected_entity_ids.len()));
        }
        let all_protected = selected
            .iter()
            .all(|id| self.debug_tools.protected_entity_ids.contains(id));
        let now_protected = !all_protected;
        for &id in &selected {
            if now_protected {
                self.debug_tools.protected_entity_ids.insert(id);
            } else {
                self.debug_tools.protected_entity_ids.remove(&id);
            }
        }
        Ok((
            selected.len(),
            now_protected,
            self.debug_tools.protected_entity_ids.len(),
        ))
    }

    /// Toggle permanent mission-objective protection on the entity occupying/nearest `cell`
    /// (works even on unselectable allied/neutral campaign objective structures).
    /// Returns `Ok(Some((entity_id, type_id, now_protected)))` when a live entity was found.
    pub fn trainer_toggle_protect_at_cell(
        &mut self,
        cell: (u16, u16),
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<Option<(u64, String, bool)>, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(owner);
        self.note_revision();

        let target_x = i32::from(cell.0);
        let target_y = i32::from(cell.1);
        let mut best: Option<(i32, u64, String)> = None;
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            let ex = i32::from(e.position.rx());
            let ey = i32::from(e.position.ry());
            let type_name = self.interner.resolve(e.type_ref()).to_owned();
            let mut rank_opt: Option<i32> = None;
            if e.category() == crate::map::entities::EntityCategory::Structure
                && let Some(obj) = self.interner.object_type(e.type_ref(), rules)
            {
                let covers_cell = obj.foundation.cell_offsets().into_iter().any(|(dx, dy)| {
                    ex + i32::from(dx) == target_x && ey + i32::from(dy) == target_y
                });
                if covers_cell {
                    rank_opt = Some(0);
                }
            }
            if rank_opt.is_none() {
                let cheb = (ex - target_x).abs().max((ey - target_y).abs());
                if cheb == 0 {
                    rank_opt = Some(1);
                } else if cheb <= 1 {
                    rank_opt = Some(2 + cheb);
                }
            }
            if let Some(rank) = rank_opt
                && best.as_ref().is_none_or(|(b_rank, b_id, _)| (rank, e.stable_id()) < (*b_rank, *b_id))
            {
                best = Some((rank, e.stable_id(), type_name));
            }
        }
        let Some((_, id, type_name)) = best else {
            return Ok(None);
        };
        let now_protected = if self.debug_tools.protected_entity_ids.remove(&id) {
            false
        } else {
            self.debug_tools.protected_entity_ids.insert(id);
            true
        };
        Ok(Some((id, type_name, now_protected)))
    }

    /// Clear all protected mission-objective marks; returns how many entities were cleared.
    pub fn trainer_clear_protected_entities(&mut self) -> Result<usize, DebugToolsError> {
        let _ = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let count = self.debug_tools.protected_entity_ids.len();
        if count > 0 {
            self.debug_tools.protected_entity_ids.clear();
            self.note_revision();
        }
        Ok(count)
    }

    /// Number of currently protected entities.
    pub fn trainer_protected_entity_count(&self) -> usize {
        self.debug_tools.protected_entity_ids.len()
    }

    /// Whether `entity_id` is marked as a protected objective in an active offline session.
    pub fn trainer_is_entity_protected(&self, entity_id: u64) -> bool {
        self.debug_tools.context == DebugSessionContext::Offline
            && self.debug_tools.protected_entity_ids.contains(&entity_id)
    }

    /// Cleanly trigger immediate local player victory in offline single-player (draining any
    /// active campaign `AllowWin` tag blockers first).
    pub fn trainer_instant_win_match(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<bool, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(owner);
        self.note_revision();
        let frame = self.session.binary_frame() as i32;
        if let Some(house) = self.houses.get_mut(&owner) {
            for _ in 0..256 {
                house.removed_allow_win_tag(frame);
            }
        }
        let mut effects = crate::sim::world::FrameEffects::empty();
        let won = self.flag_house_to_win(owner, rules, false, &mut effects);
        self.apply_call_follow_ups(rules, &mut effects);
        Ok(won)
    }

    /// Record currently selected mobile combat units into `custom_ai_squad` so Helper AIs
    /// prioritize producing and attacking with the player's chosen squad lineup.
    pub fn trainer_record_selected_as_ai_squad(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<usize, DebugToolsError> {
        use crate::map::entities::EntityCategory;
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(owner);
        self.note_revision();
        let mut lineup: std::collections::BTreeMap<String, u16> = std::collections::BTreeMap::new();
        let mut recorded_units = 0usize;
        for e in self.substrate.entities.values() {
            if !e.seldom.selection.is_selected()
                || !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || !matches!(
                    e.category(),
                    EntityCategory::Infantry | EntityCategory::Unit | EntityCategory::Aircraft
                )
                || e.is_harvester(self.substrate.miners.get(e.stable_id()))
            {
                continue;
            }
            let Some(obj) = self.interner.object_type(e.type_ref(), rules) else {
                continue;
            };
            if obj.harvester
                || obj.resource_gatherer
                || obj.deploys_into.is_some()
                || rules
                    .general
                    .base_unit_types
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(&obj.id))
            {
                continue;
            }
            let key = obj.id.to_ascii_uppercase();
            if lineup.len() >= 32 && !lineup.contains_key(&key) {
                continue;
            }
            let slot = lineup.entry(key).or_insert(0);
            *slot = slot.saturating_add(1).min(64);
            recorded_units += 1;
        }
        if !lineup.is_empty() {
            self.debug_tools.custom_ai_squad = lineup;
        }
        Ok(recorded_units)
    }

    /// Clear the custom recorded Helper AI squad lineup; returns how many distinct unit types were cleared.
    pub fn trainer_clear_custom_ai_squad(&mut self) -> Result<usize, DebugToolsError> {
        let _ = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let count = self.debug_tools.custom_ai_squad.len();
        if count > 0 {
            self.debug_tools.custom_ai_squad.clear();
            self.note_revision();
        }
        Ok(count)
    }

    /// Read the active custom Helper AI squad lineup (`UNIT_ID -> desired_count_weight`).
    pub fn trainer_custom_ai_squad(&self) -> &std::collections::BTreeMap<String, u16> {
        &self.debug_tools.custom_ai_squad
    }

    /// Human-readable summary of the recorded custom Helper AI squad lineup (e.g. `"MTNK×4, E1×6"`).
    pub fn trainer_custom_ai_squad_summary(&self) -> String {
        self.debug_tools
            .custom_ai_squad
            .iter()
            .map(|(id, count)| format!("{id}×{count}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Build an unlocked `TypeTechLevels` view for dynamic AI base-plan calculation on campaign
    /// maps (restoring standard `1..=10` non-`AILOCK` types from `BaseTechManifest` or `obj.tech_level`
    /// so campaign `TechLevel=-1/11` overrides never freeze dynamic AIs after 1 power plant).
    /// When `rules.base_tech_manifest()` is empty (synthetic tests using runtime `TAction 106` locks),
    /// also restores `self.type_tech_levels` for non-civilian `1..=10` rule types.
    fn prepare_dynamic_ai_unlocked_tech_levels(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> crate::sim::world::TypeTechLevels {
        use crate::rules::object_type::ObjectCategory;
        let sync_world_tl = rules.base_tech_manifest().is_empty();
        let saved_tl = (!sync_world_tl).then(|| self.type_tech_levels.clone());
        let mut to_restore: Vec<(String, i32)> = Vec::new();
        for cat in [
            ObjectCategory::Building,
            ObjectCategory::Infantry,
            ObjectCategory::Vehicle,
            ObjectCategory::Aircraft,
        ] {
            for id in rules.type_array_ids(cat) {
                let Some(obj) = rules.object_in_category(cat, id) else {
                    continue;
                };
                if obj.civilian {
                    continue;
                }
                let base_entry = rules.base_tech_manifest().get(&obj.id);
                if base_entry.is_some_and(|e| e.has_ai_lock) {
                    continue;
                }
                let base_tl = base_entry.map_or(obj.tech_level, |e| e.tech_level);
                if (1..=10).contains(&base_tl) {
                    let cur = self.object_tech_level(obj);
                    if !(1..=10).contains(&cur) {
                        to_restore.push((obj.id.clone(), base_tl));
                    }
                }
            }
        }
        for (id, base_tl) in to_restore {
            let _ = self.set_object_type_tech_level(&id, base_tl, rules);
        }
        let unlocked = self.type_tech_levels.clone();
        if let Some(prev) = saved_tl {
            self.type_tech_levels = prev;
        }
        self.debug_tools.dynamic_ai_unlocked_tl.0 = Some(unlocked.clone());
        unlocked
    }

    /// Lazily populate `dynamic_ai_unlocked_tl` after `.sav` load whenever living
    /// dynamic AI houses exist, so campaign `TechLevel=-1/11` locks never starve
    /// restored dynamic AIs of base `1..=10` faction tech trees.
    fn ensure_dynamic_ai_unlocked_tl(&mut self, rules: &crate::rules::ruleset::RuleSet) {
        let has_dynamic_ai = !self.debug_tools.helper_ai_houses.is_empty()
            || !self.debug_tools.warlord_ai_houses.is_empty()
            || !self.debug_tools.enemy_reinforcement_ai_houses.is_empty();
        if has_dynamic_ai && self.debug_tools.dynamic_ai_unlocked_tl.0.is_none() {
            let _ = self.prepare_dynamic_ai_unlocked_tech_levels(rules);
        }
    }

    /// Effective `TypeTechLevels` for `owner`: restores base `1..=10` non-`AILOCK` non-civilian
    /// rule `TechLevel`s for dynamically spawned sandbox AIs while leaving human/scripted houses untouched.
    pub fn trainer_effective_type_tech_levels(
        &self,
        owner: InternedId,
    ) -> &crate::sim::world::TypeTechLevels {
        self.debug_tools
            .dynamic_ai_type_tech_levels(&self.type_tech_levels, owner)
    }

    /// Deploy a live Allied Co-Op Helper AI house + MCV at `at` (or near player base).
    /// Returns `(house_key, mcv_type_id)` so the app layer can register an allied remap color.
    pub fn trainer_deploy_helper_ai(
        &mut self,
        at: Option<(u16, u16)>,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<(String, String), DebugToolsError> {
        use crate::sim::command::MegaMissionTarget;
        use crate::sim::house_state::{HouseDifficulty, HouseState, HouseUiName};
        use crate::sim::mission::MissionType;

        use crate::sim::base_plan::pack_base_plan_cell;
        use crate::sim::base_plan_generation::{preflight_recalc, recalc_base_plan};

        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(local_owner);
        self.note_revision();

        let (local_side, raw_country_name, tech_level) = {
            let local_house = self
                .houses
                .get(&local_owner)
                .ok_or(DebugToolsError::NoLocalHouse)?;
            let country_name = local_house
                .country()
                .map(|cid| self.interner.resolve(cid).to_owned());
            (
                local_house.side_index(),
                country_name,
                local_house.tech_level().max(10),
            )
        };

        let profile = crate::rules::vera_ai::AiProfile::Vera;
        let super_weapons = true;

        // Resolve desired faction (0=MatchPlayer, 1=Allied, 2=Soviet, 3=Side3, 4=Side4, 5=Random4).
        let (pref_country, target_side) = match self.debug_tools.flags.helper_ai_faction {
            1 => (None, 0),
            2 => (None, 1),
            3 => (None, 2),
            4 => (None, 3),
            5 => (None, (self.debug_tools.helper_ai_counter % 4) as i32),
            _ => (raw_country_name.as_deref(), local_side),
        };

        // Resolve a guaranteed buildable country (campaign player houses can lack a
        // [Countries] entry or fail preflight_recalc, which would leave BasePlan empty!).
        let (country_name, side_index) = resolve_helper_buildable_country_with_rng(
            rules,
            pref_country,
            target_side,
            HouseDifficulty::Hard,
            profile,
            super_weapons,
            Some(&mut self.scenario_rng),
        );
        let country_id = Some(self.interner.intern(&country_name));

        // Resolve the faction's real MCV (`BaseUnit=`) from rules (AMCV / SMCV / PCV / FMV ...).
        let mcv_type = resolve_helper_mcv_type(rules, &country_name, side_index);
        let yard_type = rules
            .object(&mcv_type)
            .and_then(|o| o.deploys_into.as_deref())
            .map(str::to_owned);

        // Pick anchor cell: clicked map cell or an offset spot beside the player's base.
        let desired_cell = at.unwrap_or_else(|| {
            let (bx, by) = self
                .trainer_base_anchor(local_owner)
                .unwrap_or((self.session.map_width() / 2, self.session.map_height() / 2));
            let max_x = self.session.map_width().saturating_sub(6).max(3);
            let max_y = self.session.map_height().saturating_sub(6).max(3);
            (
                bx.saturating_add(7).min(max_x),
                by.saturating_add(5).min(max_y),
            )
        });

        // Spiral-search a verified clear 4x4 foundation so the MCV unfolds immediately
        // instead of stalling on "MCV deploy blocked".
        let deploy_origin = yard_type
            .as_deref()
            .and_then(|yt| {
                self.find_clear_helper_deploy_origin(desired_cell, yt, local_owner, rules)
            })
            .unwrap_or(desired_cell);
        let mcv_cell = self.helper_mcv_cell_for_origin(deploy_origin, yard_type.as_deref(), rules);

        let (idx_num, house_key, name_id) = self.next_unique_dynamic_house_name("AllyAI", 0);
        let array_index = self.houses.order().len() as i32;
        let frame = self.session.binary_frame();
        let policy = self.session.rule_policy();

        let normal_mode = self.debug_tools.flags.helper_ai_normal_mode;
        let starting_credits = if normal_mode { 20_000 } else { 60_000 };
        let mut house = HouseState::new(
            name_id,
            side_index,
            country_id,
            false,
            starting_credits,
            tech_level,
        );
        if !self.super_weapons.as_map().contains_key(&name_id) {
            crate::sim::superweapon::construct_house_supers(
                &mut self.interner,
                &mut self.native_unique_ids,
                &mut self.super_weapons,
                frame,
                rules,
                name_id,
                false,
            );
        }
        if self.houses.values().any(|h| h.native_scenario_name().is_some()) {
            house.initialize_scenario_name("Computer");
        }
        house.set_ui_name(HouseUiName::handle(&format!("辅助AI #{idx_num}")));
        let country_biases = rules.country_difficulty_biases(&country_name);
        house.set_difficulty(
            HouseDifficulty::Hard,
            &rules.general,
            country_biases,
            policy,
            array_index,
            frame as i32,
        );
        house.play_ai_profile(profile, rules, array_index, frame as i32);
        house.stamp_computer_iq(rules.general.max_iq_levels);
        house.resolve_multiplay_passive(rules, Some(&country_name));
        house.project_country_mults(rules, &self.interner);
        // CRITICAL: activate all 4 AI latches so Factory_AI, AutoBaseBuilding, and Teams run immediately!
        house.enable_ai_deploy_latches();
        house.enable_scripted_autocreate();
        // Temporary landing sprint buff only in Brutal Blitz mode; Normal Co-op stays fair 1x!
        if normal_mode {
            apply_dynamic_ai_build_time_factor(
                &mut house,
                crate::sim::ai_doctrine::AiProdSpeed::Normal1x,
                rules,
                &country_name,
            );
        } else {
            house.set_module_build_time(Some(HELPER_AI_SPRINT_BUILD_FACTOR));
        }
        house.set_base_center(mcv_cell);

        // Pre-generate full AI BasePlan right now so it works in BOTH Skirmish and Campaign!
        if preflight_recalc(
            rules,
            &country_name,
            side_index,
            HouseDifficulty::Hard,
            profile,
            super_weapons,
        )
        .is_ok()
        {
            let commander = house.plays_commander();
            let allow_helper_sw = super_weapons && self.debug_tools.flags.sw_ally_rate != 0;
            let helper_preset = {
                let sel = crate::sim::ai_doctrine::find_doctrine_preset_for_rules(
                    &self.debug_tools.ai_doctrine.selected_doctrine_id,
                    rules,
                )
                .unwrap_or_else(|| {
                    crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                        self.debug_tools.ai_doctrine.selected_side,
                        rules,
                    )
                });
                if sel.side_index == side_index {
                    sel
                } else {
                    crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                        side_index.clamp(0, 3),
                        rules,
                    )
                }
            };
            let unlocked_tl = self.prepare_dynamic_ai_unlocked_tech_levels_for_house(
                Some(name_id),
                Some(helper_preset),
                rules,
            );
            recalc_base_plan(
                house.base_plan_mut(),
                rules,
                &unlocked_tl,
                &country_name,
                side_index,
                HouseDifficulty::Hard,
                profile,
                commander,
                tech_level,
                allow_helper_sw,
                &mut self.scenario_rng,
            );
            optimize_dynamic_base_plan_tech_climb(
                house.base_plan_mut(),
                rules,
                &unlocked_tl,
                tech_level,
                &country_name,
                side_index,
                allow_helper_sw,
                !normal_mode
                    && self
                        .debug_tools
                        .ai_doctrine
                        .build_mode
                        .allows_dense_multi_factory(),
                helper_preset.style,
                self.session.uses_campaign_world(),
            );
            // Anchor Node 0 at `deploy_origin` (exact ConYard top-left cell, NOT mcv_cell!)
            // so the AI does NOT waste its first build slot constructing a redundant 2nd ConYard.
            house
                .base_plan_mut()
                .anchor_first_node(pack_base_plan_cell(
                    i32::from(deploy_origin.0),
                    i32::from(deploy_origin.1),
                ));
            house.anchor_base_plan(deploy_origin);
        }
        let plan_nodes = house.base_plan().nodes().len();
        let plays_cmd = house.plays_commander();
        self.houses.register(house);
        // Campaign maps (e.g. maps that power scripted bases via hidden map generators)
        // sometimes override standard faction power plants to `Power=0` or negative.
        // Grant newly spawned dynamic AIs a baseline Ares `AuxPower` reserve in that
        // case so they do not sit permanently in low power once they build Refineries
        // and War Factories.
        if rules.ares_form()
            && !dynamic_ai_has_positive_early_power_plant(rules, &country_name, side_index)
        {
            self.power_states.house_mut(name_id).add_aux_power(10_000);
        }

        // Mutual alliance with local player and all of player's existing allies.
        let allies_to_link: Vec<InternedId> = self
            .houses
            .order()
            .iter()
            .copied()
            .filter(|&other| {
                other != name_id
                    && (other == local_owner
                        || self.house_alliances.is_allied(&self.interner, local_owner, other))
            })
            .collect();
        for other in allies_to_link {
            let mut effects = crate::sim::world::FrameEffects::empty();
            self.make_ally(name_id, other, rules, None, &mut effects, false);
            self.make_ally(other, name_id, rules, None, &mut effects, false);
        }

        // Spawn the MCV on a foundation re-verified for the registered house, snap it to
        // `DeployFacing=` and unfold it into a Construction Yard on this same frame.
        let deployed = self.trainer_spawn_and_deploy_dynamic_mcv(
            name_id,
            &mcv_type,
            yard_type.as_deref(),
            deploy_origin,
            rules,
        );
        if !deployed {
            let mcv_id = self
                .substrate
                .entities
                .values()
                .find(|e| {
                    e.owner() == name_id
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.seldom.mcv_deploy_pending.is_pending()
                })
                .map(|e| e.stable_id());
            if let Some(mcv_id) = mcv_id {
                let mut effects = crate::sim::world::FrameEffects::empty();
                let _ = self.apply_megamission_command(
                    mcv_id,
                    MissionType::Unload,
                    None,
                    None,
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
            }
        }
        // Re-anchor Node 0 to the actual deployed Construction Yard's exact top-left cell!
        if let Some(yard_pos) = self.find_house_yard_cell(name_id, rules)
            && let Some(h) = self.houses.get_mut(&name_id)
        {
            h.base_plan_mut().anchor_first_node(pack_base_plan_cell(
                i32::from(yard_pos.0),
                i32::from(yard_pos.1),
            ));
            h.anchor_base_plan(yard_pos);
        }
        let mode_str = if normal_mode {
            "normal_coop"
        } else {
            "brutal_blitz"
        };
        let sprint_str = if normal_mode { "0s" } else { "120s" };
        log::info!(
            "HelperAI {house_key} spawned: country={country_name}, side={side_index}, mcv={mcv_type}, cell={mcv_cell:?}, deployed={deployed}, plan_nodes={plan_nodes}, commander={plays_cmd}, mode={mode_str}, sprint_1000pct={sprint_str}"
        );
        self.debug_tools.helper_ai_houses.push(name_id);
        if let Some(h) = self.houses.get_mut(&name_id) {
            h.mark_paranoid_exempt();
        }
        if let Some(house_idx) =
            crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&self.houses, name_id)
        {
            let preset = {
                let sel = crate::sim::ai_doctrine::find_doctrine_preset_for_rules(
                    &self.debug_tools.ai_doctrine.selected_doctrine_id,
                    rules,
                )
                .unwrap_or_else(|| {
                    crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                        self.debug_tools.ai_doctrine.selected_side,
                        rules,
                    )
                });
                if sel.side_index == side_index {
                    sel
                } else {
                    crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                        side_index.clamp(0, 3),
                        rules,
                    )
                }
            };
            let script = self.debug_tools.ai_doctrine.script_profile;
            self.debug_tools.ai_doctrine.assign_house_doctrine(
                house_idx,
                preset.id,
                crate::sim::ai_doctrine::AiSpawnAllegiance::AllyHelper,
            );
            self.debug_tools
                .ai_doctrine
                .assign_house_script(house_idx, script);
        }
        if !normal_mode {
            self.debug_tools
                .helper_ai_boost_until
                .insert(name_id, frame.saturating_add(HELPER_AI_LANDING_BOOST_FRAMES));
        }
        // Reset team-creation timer immediately (stock `set_difficulty` staggers by
        // `175 * array_index`, which would silence AI #28 for 5.5 minutes and AI #200 for 39 minutes!).
        self.restart_house_team_creation(name_id, frame as i32, 30 + ((idx_num % 45) as i32));
        // CRITICAL: seed anger & assign nearest living enemy house immediately so active
        // team scripts (GatherAtFriendlyBase / GatherAtEnemyBase) march TOWARD enemies, never backwards!
        self.seed_dynamic_ai_enemy(name_id, Some(local_owner), rules);
        let mut effects = crate::sim::world::FrameEffects::empty();
        self.flush_trainer_follow_ups(rules, &mut effects);
        Ok((house_key, mcv_type))
    }

    /// Batch-deploy `count` Allied Helper AI houses across reflected golden-angle spots
    /// (never piling up on impassable map edges). Spawns up to 2 immediately and queues
    /// the rest at 2 per frame so clicking "+批量AI" causes zero UI freeze!
    pub fn trainer_deploy_helper_ai_batch(
        &mut self,
        count: usize,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<Vec<(String, String)>, DebugToolsError> {
        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let map_w = i32::from(self.session.map_width()).max(32);
        let map_h = i32::from(self.session.map_height()).max(32);
        let (bx, by) = self
            .trainer_base_anchor(local_owner)
            .unwrap_or(((map_w / 2) as u16, (map_h / 2) as u16));
        let min_x = 10_i32;
        let max_x = (map_w - 12).max(min_x + 4);
        let min_y = 10_i32;
        let max_y = (map_h - 12).max(min_y + 4);
        let span_x = (max_x - min_x).max(1);
        let span_y = (max_y - min_y).max(1);

        // Helper: bounce out-of-bounds coordinates back inside the playfield instead of clamping to edge!
        let reflect = |val: i32, lo: i32, span: i32| -> u16 {
            let m = (val - lo).rem_euclid(span * 2);
            let folded = if m <= span { m } else { span * 2 - m };
            (lo + folded) as u16
        };

        let base_idx = self.debug_tools.helper_ai_counter as usize;
        let mut deployed = Vec::with_capacity(count.min(2));
        let mut queued = 0usize;
        for i in 0..count {
            if self.houses.order().len() + queued >= crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT {
                break;
            }
            let seq = (base_idx + i) as f64;
            let angle = seq * 2.399963229728653; // golden-angle spiral
            let radius = 12.0 + (i as f64) * 5.5 + ((base_idx % 8) as f64) * 2.5;
            let raw_x = (f64::from(bx) + radius * libm::cos(angle)).round() as i32;
            let raw_y = (f64::from(by) + radius * libm::sin(angle)).round() as i32;
            let cell = (reflect(raw_x, min_x, span_x), reflect(raw_y, min_y, span_y));
            if i < 2 {
                if let Ok(pair) = self.trainer_deploy_helper_ai(Some(cell), rules) {
                    deployed.push(pair);
                }
            } else {
                self.debug_tools.pending_helper_spawns.push_back(cell);
                queued += 1;
            }
        }
        Ok(deployed)
    }

    /// Spawn a single independent FFA Warlord AI house (used both immediately and by
    /// the frame-paced batch queue).
    fn spawn_single_warlord_ai(
        &mut self,
        local_owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<(String, String)> {
        use crate::sim::base_plan::pack_base_plan_cell;
        use crate::sim::base_plan_generation::{preflight_recalc, recalc_base_plan};
        use crate::sim::house_state::{HouseDifficulty, HouseState, HouseUiName};

        if self.houses.order().len() >= crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT {
            return None;
        }
        let map_w = i32::from(self.session.map_width()).max(40);
        let map_h = i32::from(self.session.map_height()).max(40);
        let profile = crate::rules::vera_ai::AiProfile::Vera;
        let super_weapons = true;
        let tech_level = self
            .houses
            .get(&local_owner)
            .map_or(10, |h| h.tech_level().max(10));
        let frame = self.session.binary_frame();
        let policy = self.session.rule_policy();

        let (idx_num, house_key, name_id) = self.next_unique_dynamic_house_name("Warlord", 2);
        let side_want = ((idx_num - 1) % 4) as i32;
        let (country_name, side_index) = resolve_helper_buildable_country_with_rng(
            rules,
            None,
            side_want,
            HouseDifficulty::Hard,
            profile,
            super_weapons,
            Some(&mut self.scenario_rng),
        );
        let country_id = Some(self.interner.intern(&country_name));
        let mcv_type = resolve_helper_mcv_type(rules, &country_name, side_index);
        let yard_type = rules
            .object(&mcv_type)
            .and_then(|o| o.deploys_into.as_deref())
            .map(str::to_owned);

        // Spread warlords evenly over the playfield interior using low-discrepancy hash.
        let hx = ((idx_num.wrapping_mul(2654435761) >> 16) as i32).rem_euclid((map_w - 22).max(8)) + 11;
        let hy = ((idx_num.wrapping_mul(1597334677) >> 16) as i32).rem_euclid((map_h - 22).max(8)) + 11;
        let desired = (hx as u16, hy as u16);

        let array_index = self.houses.order().len() as i32;
        let deploy_origin = yard_type
            .as_deref()
            .and_then(|yt| {
                self.find_clear_helper_deploy_origin(desired, yt, local_owner, rules)
                    .or_else(|| {
                        self.find_clear_helper_deploy_origin(
                            ((map_w / 2) as u16, (map_h / 2) as u16),
                            yt,
                            local_owner,
                            rules,
                        )
                    })
            })
            .unwrap_or(desired);

        let normal_mode = self.debug_tools.flags.helper_ai_normal_mode;
        let starting_credits = if normal_mode { 20_000 } else { 60_000 };
        let mut house = HouseState::new(
            name_id,
            side_index,
            country_id,
            false,
            starting_credits,
            tech_level,
        );
        if !self.super_weapons.as_map().contains_key(&name_id) {
            crate::sim::superweapon::construct_house_supers(
                &mut self.interner,
                &mut self.native_unique_ids,
                &mut self.super_weapons,
                frame,
                rules,
                name_id,
                false,
            );
        }
        if self.houses.values().any(|h| h.native_scenario_name().is_some()) {
            house.initialize_scenario_name("Computer");
        }
        house.set_ui_name(HouseUiName::handle(&format!("军阀AI #{idx_num}")));
        let country_biases = rules.country_difficulty_biases(&country_name);
        house.set_difficulty(
            HouseDifficulty::Hard,
            &rules.general,
            country_biases,
            policy,
            array_index,
            frame as i32,
        );
        house.play_ai_profile(profile, rules, array_index, frame as i32);
        house.stamp_computer_iq(rules.general.max_iq_levels);
        house.resolve_multiplay_passive(rules, Some(&country_name));
        house.project_country_mults(rules, &self.interner);
        house.enable_ai_deploy_latches();
        house.enable_scripted_autocreate();
        house.set_module_build_time(Some(HELPER_AI_SPRINT_BUILD_FACTOR));
        house.set_base_center(deploy_origin);

        if preflight_recalc(
            rules,
            &country_name,
            side_index,
            HouseDifficulty::Hard,
            profile,
            super_weapons,
        )
        .is_ok()
        {
            let commander = house.plays_commander();
            let warlord_preset = crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                side_index.clamp(0, 3),
                rules,
            );
            let unlocked_tl = self.prepare_dynamic_ai_unlocked_tech_levels_for_house(
                Some(name_id),
                Some(warlord_preset),
                rules,
            );
            recalc_base_plan(
                house.base_plan_mut(),
                rules,
                &unlocked_tl,
                &country_name,
                side_index,
                HouseDifficulty::Hard,
                profile,
                commander,
                tech_level,
                super_weapons,
                &mut self.scenario_rng,
            );
            optimize_dynamic_base_plan_tech_climb(
                house.base_plan_mut(),
                rules,
                &unlocked_tl,
                tech_level,
                &country_name,
                side_index,
                super_weapons,
                self.debug_tools
                    .ai_doctrine
                    .build_mode
                    .allows_dense_multi_factory(),
                warlord_preset.style,
                self.session.uses_campaign_world(),
            );
            house.base_plan_mut().anchor_first_node(pack_base_plan_cell(
                i32::from(deploy_origin.0),
                i32::from(deploy_origin.1),
            ));
            house.anchor_base_plan(deploy_origin);
        }
        self.houses.register(house);
        // Campaign maps (e.g. maps that power scripted bases via hidden map generators)
        // sometimes override standard faction power plants to `Power=0` or negative.
        // Grant newly spawned dynamic AIs a baseline Ares `AuxPower` reserve in that
        // case so they do not sit permanently in low power once they build Refineries
        // and War Factories.
        if rules.ares_form()
            && !dynamic_ai_has_positive_early_power_plant(rules, &country_name, side_index)
        {
            self.power_states.house_mut(name_id).add_aux_power(10_000);
        }

        // Spawn MCV (foundation re-verified for the new house) and deploy on the same frame.
        let _ = self.trainer_spawn_and_deploy_dynamic_mcv(
            name_id,
            &mcv_type,
            yard_type.as_deref(),
            deploy_origin,
            rules,
        );
        if let Some(yard_pos) = self.find_house_yard_cell(name_id, rules)
            && let Some(h) = self.houses.get_mut(&name_id)
        {
            h.base_plan_mut().anchor_first_node(pack_base_plan_cell(
                i32::from(yard_pos.0),
                i32::from(yard_pos.1),
            ));
            h.anchor_base_plan(yard_pos);
        }

        self.debug_tools.warlord_ai_houses.push(name_id);
        if let Some(h) = self.houses.get_mut(&name_id) {
            h.mark_paranoid_exempt();
        }
        if let Some(house_idx) =
            crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&self.houses, name_id)
        {
            let preset = crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                side_index.clamp(0, 3),
                rules,
            );
            let script = self.debug_tools.ai_doctrine.script_profile;
            self.debug_tools.ai_doctrine.assign_house_doctrine(
                house_idx,
                preset.id,
                crate::sim::ai_doctrine::AiSpawnAllegiance::IndependentWarlord,
            );
            self.debug_tools
                .ai_doctrine
                .assign_house_script(house_idx, script);
        }
        self.debug_tools
            .helper_ai_boost_until
            .insert(name_id, frame.saturating_add(1350)); // 90s +1000% sprint
        self.restart_house_team_creation(name_id, frame as i32, 30 + ((idx_num % 60) as i32));
        self.seed_dynamic_ai_enemy(name_id, None, rules);
        Some((house_key, mcv_type))
    }

    /// Spawn `count` independent FFA Warlord AI houses smoothly across frames (up to 2
    /// immediately + remaining queued at 2/tick for zero UI freeze).
    pub fn trainer_spawn_warlord_ais(
        &mut self,
        count: usize,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<Vec<(String, String)>, DebugToolsError> {
        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(local_owner);
        self.note_revision();

        let immediate = count.min(2);
        let mut spawned = Vec::with_capacity(immediate);
        for _ in 0..immediate {
            if let Some(pair) = self.spawn_single_warlord_ai(local_owner, rules) {
                spawned.push(pair);
            }
        }
        let remaining = count.saturating_sub(immediate) as u32;
        if remaining > 0 {
            self.debug_tools.pending_warlord_spawns = self
                .debug_tools
                .pending_warlord_spawns
                .saturating_add(remaining);
        }
        Ok(spawned)
    }

    /// Spawn a single enemy reinforcement AI house allied with the existing enemy coalition
    /// (hostile to the local human player and all Helper AIs, NOT an FFA Warlord).
    fn spawn_single_enemy_reinforcement_ai(
        &mut self,
        local_owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<(String, String)> {
        use crate::sim::base_plan::pack_base_plan_cell;
        use crate::sim::base_plan_generation::{preflight_recalc, recalc_base_plan};
        use crate::sim::house_state::{HouseDifficulty, HouseState, HouseUiName};

        if self.houses.order().len() >= crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT {
            return None;
        }
        let map_w = i32::from(self.session.map_width()).max(40);
        let map_h = i32::from(self.session.map_height()).max(40);
        let profile = crate::rules::vera_ai::AiProfile::Vera;
        let super_weapons = self.debug_tools.flags.sw_enemy_rate != 0;
        let tech_level = self
            .houses
            .get(&local_owner)
            .map_or(10, |h| h.tech_level().max(10));
        let frame = self.session.binary_frame();
        let policy = self.session.rule_policy();

        let (idx_num, house_key, name_id) = self.next_unique_dynamic_house_name("EnemyAI", 1);
        let side_want = ((idx_num - 1) % 4) as i32;
        let (country_name, side_index) = resolve_helper_buildable_country_with_rng(
            rules,
            None,
            side_want,
            HouseDifficulty::Hard,
            profile,
            super_weapons,
            Some(&mut self.scenario_rng),
        );
        let country_id = Some(self.interner.intern(&country_name));
        let mcv_type = resolve_helper_mcv_type(rules, &country_name, side_index);
        let yard_type = rules
            .object(&mcv_type)
            .and_then(|o| o.deploys_into.as_deref())
            .map(str::to_owned);

        // Prefer spawning near existing enemy bases (or opposite side from player) so enemy
        // reinforcements join the enemy front cleanly.
        let enemy_anchors: Vec<(u16, u16)> = self
            .houses
            .order()
            .iter()
            .copied()
            .filter(|&other| {
                other != local_owner
                    && !self.debug_tools.helper_ai_houses.contains(&other)
                    && !self.debug_tools.warlord_ai_houses.contains(&other)
                    && !self
                        .house_alliances
                        .is_allied(&self.interner, local_owner, other)
                    && self
                        .houses
                        .get(&other)
                        .is_some_and(|h| !h.is_defeated())
                    && !self.house_is_passive_or_parent(other, rules)
            })
            .filter_map(|eid| self.find_house_yard_cell(eid, rules))
            .collect();
        let desired = if !enemy_anchors.is_empty() {
            let anchor = enemy_anchors[(idx_num as usize - 1) % enemy_anchors.len()];
            let ox = ((idx_num as i32 % 5) - 2) * 6;
            let oy = (((idx_num as i32 / 5) % 5) - 2) * 6;
            (
                (i32::from(anchor.0) + ox).clamp(8, (map_w - 9).max(8)) as u16,
                (i32::from(anchor.1) + oy).clamp(8, (map_h - 9).max(8)) as u16,
            )
        } else {
            let hx = ((idx_num.wrapping_mul(2246822519) >> 16) as i32)
                .rem_euclid((map_w - 22).max(8))
                + 11;
            let hy = ((idx_num.wrapping_mul(3266489917) >> 16) as i32)
                .rem_euclid((map_h - 22).max(8))
                + 11;
            (hx as u16, hy as u16)
        };

        let array_index = self.houses.order().len() as i32;
        let deploy_origin = yard_type
            .as_deref()
            .and_then(|yt| {
                self.find_clear_helper_deploy_origin(desired, yt, local_owner, rules)
                    .or_else(|| {
                        self.find_clear_helper_deploy_origin(
                            ((map_w / 2) as u16, (map_h / 2) as u16),
                            yt,
                            local_owner,
                            rules,
                        )
                    })
            })
            .unwrap_or(desired);

        let mut house = HouseState::new(
            name_id,
            side_index,
            country_id,
            false,
            50_000,
            tech_level,
        );
        if !self.super_weapons.as_map().contains_key(&name_id) {
            crate::sim::superweapon::construct_house_supers(
                &mut self.interner,
                &mut self.native_unique_ids,
                &mut self.super_weapons,
                frame,
                rules,
                name_id,
                false,
            );
        }
        if self.houses.values().any(|h| h.native_scenario_name().is_some()) {
            house.initialize_scenario_name("Computer");
        }
        house.set_ui_name(HouseUiName::handle(&format!("敌军增援 #{idx_num}")));
        let country_biases = rules.country_difficulty_biases(&country_name);
        house.set_difficulty(
            HouseDifficulty::Hard,
            &rules.general,
            country_biases,
            policy,
            array_index,
            frame as i32,
        );
        house.play_ai_profile(profile, rules, array_index, frame as i32);
        house.stamp_computer_iq(rules.general.max_iq_levels);
        house.resolve_multiplay_passive(rules, Some(&country_name));
        house.project_country_mults(rules, &self.interner);
        house.enable_ai_deploy_latches();
        house.enable_scripted_autocreate();
        house.set_module_build_time(Some(HELPER_AI_BASELINE_BUILD_FACTOR));
        house.set_base_center(deploy_origin);

        if preflight_recalc(
            rules,
            &country_name,
            side_index,
            HouseDifficulty::Hard,
            profile,
            super_weapons,
        )
        .is_ok()
        {
            let commander = house.plays_commander();
            let enemy_preset = crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                side_index.clamp(0, 3),
                rules,
            );
            let unlocked_tl = self.prepare_dynamic_ai_unlocked_tech_levels_for_house(
                Some(name_id),
                Some(enemy_preset),
                rules,
            );
            recalc_base_plan(
                house.base_plan_mut(),
                rules,
                &unlocked_tl,
                &country_name,
                side_index,
                HouseDifficulty::Hard,
                profile,
                commander,
                tech_level,
                super_weapons,
                &mut self.scenario_rng,
            );
            optimize_dynamic_base_plan_tech_climb(
                house.base_plan_mut(),
                rules,
                &unlocked_tl,
                tech_level,
                &country_name,
                side_index,
                super_weapons,
                self.debug_tools
                    .ai_doctrine
                    .build_mode
                    .allows_dense_multi_factory(),
                enemy_preset.style,
                self.session.uses_campaign_world(),
            );
            house.base_plan_mut().anchor_first_node(pack_base_plan_cell(
                i32::from(deploy_origin.0),
                i32::from(deploy_origin.1),
            ));
            house.anchor_base_plan(deploy_origin);
        }
        self.houses.register(house);
        // Campaign maps (e.g. maps that power scripted bases via hidden map generators)
        // sometimes override standard faction power plants to `Power=0` or negative.
        // Grant newly spawned dynamic AIs a baseline Ares `AuxPower` reserve in that
        // case so they do not sit permanently in low power once they build Refineries
        // and War Factories.
        if rules.ares_form()
            && !dynamic_ai_has_positive_early_power_plant(rules, &country_name, side_index)
        {
            self.power_states.house_mut(name_id).add_aux_power(10_000);
        }

        // Mutual alliance with existing enemy coalition (all non-passive, non-human,
        // non-Helper-AI, non-Warlord houses hostile to the player + previous enemy reinforcements).
        let enemy_coalition: Vec<InternedId> = self
            .houses
            .order()
            .iter()
            .copied()
            .filter(|&other| {
                other != name_id
                    && other != local_owner
                    && !self.debug_tools.helper_ai_houses.contains(&other)
                    && !self.debug_tools.warlord_ai_houses.contains(&other)
                    && !self
                        .house_alliances
                        .is_allied(&self.interner, local_owner, other)
                    && !self.house_is_passive_or_parent(other, rules)
                    && self.houses.get(&other).is_some_and(|h| {
                        !h.is_defeated()
                            && !h.multiplay_passive()
                            && !h.is_controlled_by_human(policy)
                    })
            })
            .collect();
        for other in enemy_coalition {
            let mut effects = crate::sim::world::FrameEffects::empty();
            self.make_ally(name_id, other, rules, None, &mut effects, false);
            self.make_ally(other, name_id, rules, None, &mut effects, false);
        }

        // Spawn MCV (foundation re-verified for the new house) and deploy on the same frame.
        let _ = self.trainer_spawn_and_deploy_dynamic_mcv(
            name_id,
            &mcv_type,
            yard_type.as_deref(),
            deploy_origin,
            rules,
        );
        if let Some(yard_pos) = self.find_house_yard_cell(name_id, rules)
            && let Some(h) = self.houses.get_mut(&name_id)
        {
            h.base_plan_mut().anchor_first_node(pack_base_plan_cell(
                i32::from(yard_pos.0),
                i32::from(yard_pos.1),
            ));
            h.anchor_base_plan(yard_pos);
        }

        self.debug_tools.enemy_reinforcement_ai_houses.push(name_id);
        if let Some(house_idx) =
            crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&self.houses, name_id)
        {
            let preset = crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                side_index.clamp(0, 3),
                rules,
            );
            let script = self.debug_tools.ai_doctrine.script_profile;
            self.debug_tools.ai_doctrine.assign_house_doctrine(
                house_idx,
                preset.id,
                crate::sim::ai_doctrine::AiSpawnAllegiance::EnemyReinforcement,
            );
            self.debug_tools
                .ai_doctrine
                .assign_house_script(house_idx, script);
        }
        self.restart_house_team_creation(name_id, frame as i32, 30 + ((idx_num % 60) as i32));
        self.seed_dynamic_ai_enemy(name_id, Some(local_owner), rules);
        Some((house_key, mcv_type))
    }

    /// Spawn `count` enemy reinforcement AI houses allied with existing enemy coalition
    /// (hostile to the local human player and all Helper AIs, NOT FFA Warlords).
    pub fn trainer_spawn_enemy_reinforcement_ais(
        &mut self,
        count: usize,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<Vec<(String, String)>, DebugToolsError> {
        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(local_owner);
        self.note_revision();

        let immediate = count.min(2);
        let mut spawned = Vec::with_capacity(immediate);
        for _ in 0..immediate {
            if let Some(pair) = self.spawn_single_enemy_reinforcement_ai(local_owner, rules) {
                spawned.push(pair);
            }
        }
        let remaining = count.saturating_sub(immediate) as u32;
        if remaining > 0 {
            self.debug_tools.pending_enemy_reinforcement_spawns = self
                .debug_tools
                .pending_enemy_reinforcement_spawns
                .saturating_add(remaining);
        }
        Ok(spawned)
    }

    /// Dismiss all dynamically spawned Helper AI houses cleanly (removing their entities and marking defeated).
    pub fn trainer_dismiss_all_helper_ais(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<usize, DebugToolsError> {
        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(local_owner);
        self.note_revision();

        self.debug_tools.pending_helper_spawns.clear();
        self.debug_tools
            .pending_doctrine_spawns
            .retain(|(_, allegiance, _, _)| {
                *allegiance != crate::sim::ai_doctrine::AiSpawnAllegiance::AllyHelper
            });
        self.debug_tools.helper_ai_beacon = None;
        self.debug_tools.air_strike_squads.clear();
        self.debug_tools
            .ai_doctrine
            .beacons
            .retain(|b| b.kind != crate::sim::ai_doctrine::AiBeaconKind::AirStrike);
        let helpers = std::mem::take(&mut self.debug_tools.helper_ai_houses);
        let mut dismissed = 0usize;
        let mut effects = crate::sim::world::FrameEffects::empty();
        for helper_id in helpers {
            self.debug_tools.helper_ai_boost_until.remove(&helper_id);
            if let Some(idx) =
                crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&self.houses, helper_id)
            {
                self.debug_tools.ai_doctrine.remove_house(idx);
            }
            if let Some(power) = self.power_states.get_mut(&helper_id) {
                power.set_debug_full_power(false);
                power.set_offline_preset_ext(None);
            }
            self.cleanup_marshal_events_for_dismissed_house(helper_id, rules, &mut effects);
            let entity_ids: Vec<u64> = self
                .substrate
                .entities
                .values()
                .filter(|e| e.owner() == helper_id)
                .map(|e| e.stable_id())
                .collect();
            for eid in entity_ids {
                self.detach_dynamic_ai_member(eid);
                let ctx = crate::sim::world::UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(eid, ctx);
            }
            if let Some(house) = self.houses.get_mut(&helper_id) {
                house.set_module_build_time(None);
                house.mark_defeated();
                house.mark_map_clear();
                dismissed += 1;
            }
        }
        let started = self.session.started();
        self.process_pending_delete_with(rules, &mut effects, 1, started);
        Ok(dismissed)
    }

    /// Read the active AI Doctrine & Strategy state (40 presets, build mode, prod speed,
    /// script profile, fighter AA settings, and multi-target tactical beacons).
    pub fn trainer_ai_doctrine(&self) -> &crate::sim::ai_doctrine::AiDoctrineState {
        &self.debug_tools.ai_doctrine
    }

    /// Mutate the active AI Doctrine & Strategy state, sanitize invariants, and immediately
    /// sync the decoupled `AiProdSpeed` to every living dynamic AI house.
    pub fn trainer_update_ai_doctrine<F, R>(&mut self, f: F) -> Result<R, DebugToolsError>
    where
        F: FnOnce(&mut crate::sim::ai_doctrine::AiDoctrineState) -> R,
    {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        self.activate_sandbox(owner);
        let old_script = self.debug_tools.ai_doctrine.script_profile;
        let old_prod_speed = self.debug_tools.ai_doctrine.prod_speed;
        let out = f(&mut self.debug_tools.ai_doctrine);
        self.debug_tools.ai_doctrine.sanitize();
        self.debug_tools.general_ai.house_unlocked_tl.clear();
        if self.debug_tools.ai_doctrine.prod_speed != old_prod_speed {
            self.debug_tools.dynamic_ai_prod_rate_dirty = true;
            let prod_factor = self.debug_tools.ai_doctrine.prod_speed.build_time_factor();
            let all_dynamic: Vec<InternedId> = self
                .debug_tools
                .helper_ai_houses
                .iter()
                .chain(self.debug_tools.enemy_reinforcement_ai_houses.iter())
                .chain(self.debug_tools.warlord_ai_houses.iter())
                .copied()
                .collect();
            for ai_id in all_dynamic {
                if let Some(house) = self.houses.get_mut(&ai_id)
                    && !house.is_defeated()
                {
                    house.set_module_build_time(prod_factor);
                }
            }
        }
        // C3: if global `script_profile` changed, sync/clear existing per-house overrides so
        // switching `AiScriptProfile` immediately takes effect on already-spawned AIs!
        if self.debug_tools.ai_doctrine.script_profile != old_script {
            let new_script = self.debug_tools.ai_doctrine.script_profile;
            for script in self.debug_tools.ai_doctrine.house_scripts.values_mut() {
                *script = new_script;
            }
        }
        Ok(out)
    }

    /// Allocate a guaranteed-unused dynamic AI house key (`{prefix}_{n}`) so save/load
    /// (which resets transient `debug_tools` counters while preserving saved `houses` and
    /// `super_weapons`) can never collide with an existing House or trigger `install_house` panic.
    fn next_unique_dynamic_house_name(
        &mut self,
        prefix: &str,
        counter_kind: u8,
    ) -> (u32, String, InternedId) {
        let mut n = match counter_kind {
            0 => self.debug_tools.helper_ai_counter,
            1 => self.debug_tools.enemy_reinforcement_ai_counter,
            _ => self.debug_tools.warlord_ai_counter,
        };
        loop {
            n = n.saturating_add(1);
            let cand = format!("{prefix}_{n}");
            let occupied = self.interner.get(&cand).is_some_and(|id| {
                self.houses.get(&id).is_some() || self.super_weapons.as_map().contains_key(&id)
            });
            if !occupied {
                match counter_kind {
                    0 => self.debug_tools.helper_ai_counter = n,
                    1 => self.debug_tools.enemy_reinforcement_ai_counter = n,
                    _ => self.debug_tools.warlord_ai_counter = n,
                }
                let id = self.interner.intern(&cand);
                return (n, cand, id);
            }
        }
    }

    /// Spawn a single dynamic AI house at `cell` (or near base / interior if `None`) with
    /// explicit `allegiance` (`AllyHelper` / `EnemyReinforcement` / `IndependentWarlord`),
    /// `side` (`0..=3`), and `doctrine_id` (from the 40-preset catalog).
    pub fn trainer_spawn_dynamic_ai_at_cell(
        &mut self,
        cell: Option<(u16, u16)>,
        allegiance: crate::sim::ai_doctrine::AiSpawnAllegiance,
        side: i32,
        doctrine_id: Option<&str>,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<(String, String), DebugToolsError> {
        use crate::sim::ai_doctrine::{
            AiSpawnAllegiance, default_preset_for_side_for_rules, find_doctrine_preset_for_rules,
        };
        use crate::sim::base_plan::pack_base_plan_cell;
        use crate::sim::base_plan_generation::{preflight_recalc, recalc_base_plan};
        use crate::sim::house_state::{HouseDifficulty, HouseState, HouseUiName};

        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(local_owner);
        self.note_revision();

        if self.houses.order().len() >= crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT {
            return Err(DebugToolsError::Unavailable);
        }
        let preset = doctrine_id
            .and_then(|id| {
                find_doctrine_preset_for_rules(id, rules)
                    .or_else(|| crate::sim::ai_doctrine::find_doctrine_preset(id))
            })
            .unwrap_or_else(|| default_preset_for_side_for_rules(side.clamp(0, 3), rules));
        let side_want = preset.side_index;
        let profile = crate::rules::vera_ai::AiProfile::Vera;
        let allow_sw = match allegiance {
            AiSpawnAllegiance::AllyHelper => self.debug_tools.flags.sw_ally_rate != 0,
            AiSpawnAllegiance::EnemyReinforcement => self.debug_tools.flags.sw_enemy_rate != 0,
            AiSpawnAllegiance::IndependentWarlord => true,
        };
        let preferred_country = (!preset.country_hint.is_empty()).then_some(preset.country_hint);
        let (country_name, side_index) = resolve_helper_buildable_country_with_rng(
            rules,
            preferred_country,
            side_want,
            HouseDifficulty::Hard,
            profile,
            allow_sw,
            Some(&mut self.scenario_rng),
        );
        let country_id = Some(self.interner.intern(&country_name));
        let mcv_type = resolve_helper_mcv_type(rules, &country_name, side_index);
        let yard_type = rules
            .object(&mcv_type)
            .and_then(|o| o.deploys_into.as_deref())
            .map(str::to_owned);

        let map_w = i32::from(self.session.map_width()).max(40);
        let map_h = i32::from(self.session.map_height()).max(40);
        let desired = cell.unwrap_or_else(|| {
            let (bx, by) = self
                .trainer_base_anchor(local_owner)
                .unwrap_or(((map_w / 2) as u16, (map_h / 2) as u16));
            (
                bx.saturating_add(7).min((map_w - 6).max(3) as u16),
                by.saturating_add(5).min((map_h - 6).max(3) as u16),
            )
        });
        let deploy_origin = yard_type
            .as_deref()
            .and_then(|yt| {
                self.find_clear_helper_deploy_origin(desired, yt, local_owner, rules)
                    .or_else(|| {
                        self.find_clear_helper_deploy_origin(
                            ((map_w / 2) as u16, (map_h / 2) as u16),
                            yt,
                            local_owner,
                            rules,
                        )
                    })
            })
            .unwrap_or(desired);

        let (house_key, ui_label, name_id) = match allegiance {
            AiSpawnAllegiance::AllyHelper => {
                let (n, key, id) = self.next_unique_dynamic_house_name("AllyAI", 0);
                (
                    key,
                    format!("友军AI #{n} [{}·{}]", country_name, preset.style.short_tag()),
                    id,
                )
            }
            AiSpawnAllegiance::EnemyReinforcement => {
                let (n, key, id) = self.next_unique_dynamic_house_name("EnemyAI", 1);
                (
                    key,
                    format!("敌军增援 #{n} [{}·{}]", country_name, preset.style.short_tag()),
                    id,
                )
            }
            AiSpawnAllegiance::IndependentWarlord => {
                let (n, key, id) = self.next_unique_dynamic_house_name("Warlord", 2);
                (
                    key,
                    format!("独立军阀 #{n} [{}·{}]", country_name, preset.style.short_tag()),
                    id,
                )
            }
        };
        let array_index = self.houses.order().len() as i32;
        let frame = self.session.binary_frame();
        let policy = self.session.rule_policy();
        let tech_level = self
            .houses
            .get(&local_owner)
            .map_or(10, |h| h.tech_level().max(10));
        let build_mode = self.debug_tools.ai_doctrine.build_mode;
        let prod_speed = self.debug_tools.ai_doctrine.prod_speed;
        let script_profile = self.debug_tools.ai_doctrine.script_profile;
        let starting_credits =
            prod_speed.starting_credits(build_mode.allows_dense_multi_factory());
        let unlocked_tl = self.prepare_dynamic_ai_unlocked_tech_levels_for_house(
            Some(name_id),
            Some(preset),
            rules,
        );

        let mut house = HouseState::new(
            name_id,
            side_index,
            country_id,
            false,
            starting_credits,
            tech_level,
        );
        if !self.super_weapons.as_map().contains_key(&name_id) {
            crate::sim::superweapon::construct_house_supers(
                &mut self.interner,
                &mut self.native_unique_ids,
                &mut self.super_weapons,
                frame,
                rules,
                name_id,
                false,
            );
        }
        if self.houses.values().any(|h| h.native_scenario_name().is_some()) {
            house.initialize_scenario_name("Computer");
        }
        house.set_ui_name(HouseUiName::handle(&ui_label));
        let country_biases = rules.country_difficulty_biases(&country_name);
        house.set_difficulty(
            HouseDifficulty::Hard,
            &rules.general,
            country_biases,
            policy,
            array_index,
            frame as i32,
        );
        house.play_ai_profile(profile, rules, array_index, frame as i32);
        house.stamp_computer_iq(rules.general.max_iq_levels);
        house.resolve_multiplay_passive(rules, Some(&country_name));
        house.project_country_mults(rules, &self.interner);
        house.enable_ai_deploy_latches();
        house.enable_scripted_autocreate();
        apply_dynamic_ai_build_time_factor(&mut house, prod_speed, rules, &country_name);
        house.set_base_center(deploy_origin);

        if preflight_recalc(
            rules,
            &country_name,
            side_index,
            HouseDifficulty::Hard,
            profile,
            allow_sw,
        )
        .is_ok()
        {
            let commander = house.plays_commander();
            recalc_base_plan(
                house.base_plan_mut(),
                rules,
                &unlocked_tl,
                &country_name,
                side_index,
                HouseDifficulty::Hard,
                profile,
                commander,
                tech_level,
                allow_sw,
                &mut self.scenario_rng,
            );
            optimize_dynamic_base_plan_tech_climb(
                house.base_plan_mut(),
                rules,
                &unlocked_tl,
                tech_level,
                &country_name,
                side_index,
                allow_sw,
                build_mode.allows_dense_multi_factory(),
                preset.style,
                self.session.uses_campaign_world(),
            );
            house.base_plan_mut().anchor_first_node(pack_base_plan_cell(
                i32::from(deploy_origin.0),
                i32::from(deploy_origin.1),
            ));
            house.anchor_base_plan(deploy_origin);
        }
        self.houses.register(house);
        // Campaign maps (e.g. maps that power scripted bases via hidden map generators)
        // sometimes override standard faction power plants to `Power=0` or negative.
        // Grant newly spawned dynamic AIs a baseline Ares `AuxPower` reserve in that
        // case so they do not sit permanently in low power once they build Refineries
        // and War Factories.
        if rules.ares_form()
            && !dynamic_ai_has_positive_early_power_plant(rules, &country_name, side_index)
        {
            self.power_states.house_mut(name_id).add_aux_power(10_000);
        }

        // Configure alliances per allegiance.
        match allegiance {
            AiSpawnAllegiance::AllyHelper => {
                let allies: Vec<InternedId> = self
                    .houses
                    .order()
                    .iter()
                    .copied()
                    .filter(|&other| {
                        other != name_id
                            && (other == local_owner
                                || self
                                    .house_alliances
                                    .is_allied(&self.interner, local_owner, other))
                    })
                    .collect();
                for other in allies {
                    let mut effects = crate::sim::world::FrameEffects::empty();
                    self.make_ally(name_id, other, rules, None, &mut effects, false);
                    self.make_ally(other, name_id, rules, None, &mut effects, false);
                }
                self.debug_tools.helper_ai_houses.push(name_id);
        if let Some(h) = self.houses.get_mut(&name_id) {
            h.mark_paranoid_exempt();
        }
            }
            AiSpawnAllegiance::EnemyReinforcement => {
                let coalition: Vec<InternedId> = self
                    .houses
                    .order()
                    .iter()
                    .copied()
                    .filter(|&other| {
                        other != name_id
                            && other != local_owner
                            && !self.debug_tools.helper_ai_houses.contains(&other)
                            && !self.debug_tools.warlord_ai_houses.contains(&other)
                            && !self
                                .house_alliances
                                .is_allied(&self.interner, local_owner, other)
                            && !self.house_is_passive_or_parent(other, rules)
                            && self.houses.get(&other).is_some_and(|h| {
                                !h.is_defeated()
                                    && !h.multiplay_passive()
                                    && !h.is_controlled_by_human(policy)
                            })
                    })
                    .collect();
                for other in coalition {
                    let mut effects = crate::sim::world::FrameEffects::empty();
                    self.make_ally(name_id, other, rules, None, &mut effects, false);
                    self.make_ally(other, name_id, rules, None, &mut effects, false);
                }
                self.debug_tools.enemy_reinforcement_ai_houses.push(name_id);
            }
            AiSpawnAllegiance::IndependentWarlord => {
                self.debug_tools.warlord_ai_houses.push(name_id);
        if let Some(h) = self.houses.get_mut(&name_id) {
            h.mark_paranoid_exempt();
        }
            }
        }

        if let Some(house_idx) =
            crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&self.houses, name_id)
        {
            self.debug_tools
                .ai_doctrine
                .assign_house_doctrine(house_idx, preset.id, allegiance);
            self.debug_tools
                .ai_doctrine
                .assign_house_script(house_idx, script_profile);
        }

        // Spawn MCV (foundation re-verified for `name_id`) and deploy on the same frame
        // (snapping `DeployFacing=` so custom MCVs unfold immediately).
        let _ = self.trainer_spawn_and_deploy_dynamic_mcv(
            name_id,
            &mcv_type,
            yard_type.as_deref(),
            deploy_origin,
            rules,
        );
        if let Some(yard_pos) = self.find_house_yard_cell(name_id, rules)
            && let Some(h) = self.houses.get_mut(&name_id)
        {
            h.base_plan_mut().anchor_first_node(pack_base_plan_cell(
                i32::from(yard_pos.0),
                i32::from(yard_pos.1),
            ));
            h.anchor_base_plan(yard_pos);
        }
        self.restart_house_team_creation(name_id, frame as i32, 30);
        let target_enemy = matches!(allegiance, AiSpawnAllegiance::EnemyReinforcement)
            .then_some(local_owner);
        self.seed_dynamic_ai_enemy(name_id, target_enemy, rules);
        self.debug_tools
            .pending_dynamic_ai_colors
            .push(house_key.clone());
        let mut effects = crate::sim::world::FrameEffects::empty();
        self.flush_trainer_follow_ups(rules, &mut effects);
        Ok((house_key, mcv_type))
    }

    /// Batch-deploy dynamic AIs at multiple clicked/dragged cell coordinates (up to 4
    /// immediately + remaining trickled smoothly across frames).
    pub fn trainer_spawn_dynamic_ais_at_cells(
        &mut self,
        cells: &[(u16, u16)],
        allegiance: crate::sim::ai_doctrine::AiSpawnAllegiance,
        side: i32,
        doctrine_id: Option<&str>,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<Vec<(String, String)>, DebugToolsError> {
        let _ = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        let resolved_id = doctrine_id
            .and_then(|id| crate::sim::ai_doctrine::find_doctrine_preset_for_rules(id, rules))
            .unwrap_or_else(|| {
                crate::sim::ai_doctrine::default_preset_for_side_for_rules(
                    side.clamp(0, 3),
                    rules,
                )
            })
            .id
            .to_string();
        let mut spawned = Vec::new();
        for (i, &cell) in cells.iter().enumerate() {
            if i < 4 {
                if let Ok(pair) = self.trainer_spawn_dynamic_ai_at_cell(
                    Some(cell),
                    allegiance,
                    side,
                    Some(&resolved_id),
                    rules,
                ) {
                    spawned.push(pair);
                }
            } else {
                self.debug_tools.pending_doctrine_spawns.push_back((
                    cell,
                    allegiance,
                    side,
                    resolved_id.clone(),
                ));
            }
        }
        Ok(spawned)
    }

    /// Add a multi-target tactical beacon (up to 8 active beacons, evicting oldest when full).
    pub fn trainer_add_tactical_beacon(
        &mut self,
        kind: crate::sim::ai_doctrine::AiBeaconKind,
        cell: (i32, i32),
    ) -> Result<crate::sim::ai_doctrine::AiTacticalBeacon, DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        self.activate_sandbox(owner);
        let max_x = i32::from(self.session.map_width().saturating_sub(1));
        let max_y = i32::from(self.session.map_height().saturating_sub(1));
        let clamped_cell = (cell.0.clamp(0, max_x), cell.1.clamp(0, max_y));
        let prev_ground_defend_ids: Vec<u32> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .filter(|b| {
                matches!(
                    b.kind,
                    crate::sim::ai_doctrine::AiBeaconKind::GroundAttack
                        | crate::sim::ai_doctrine::AiBeaconKind::DefendRally
                )
            })
            .map(|b| b.id)
            .collect();
        let beacon = self
            .debug_tools
            .ai_doctrine
            .add_beacon_replacing_oldest(kind, clamped_cell);
        let active_ids: std::collections::HashSet<u32> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .map(|b| b.id)
            .collect();
        let evicted_ground_or_defend = prev_ground_defend_ids
            .iter()
            .any(|id| !active_ids.contains(id));
        self.debug_tools
            .air_strike_squads
            .retain(|bid, _| active_ids.contains(bid));
        // Rebuild the legacy single-beacon cache from the surviving ground/defend beacons
        // so evicting an older ground/defend beacon never leaves a dangling reference.
        let prev_legacy = self.debug_tools.helper_ai_beacon;
        self.debug_tools.helper_ai_beacon = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .rev()
            .find_map(|b| match b.kind {
                crate::sim::ai_doctrine::AiBeaconKind::GroundAttack => {
                    Some((1, b.cell.0.clamp(0, u16::MAX as i32) as u16, b.cell.1.clamp(0, u16::MAX as i32) as u16))
                }
                crate::sim::ai_doctrine::AiBeaconKind::DefendRally => {
                    Some((2, b.cell.0.clamp(0, u16::MAX as i32) as u16, b.cell.1.clamp(0, u16::MAX as i32) as u16))
                }
                _ => None,
            });
        if matches!(
            kind,
            crate::sim::ai_doctrine::AiBeaconKind::GroundAttack
                | crate::sim::ai_doctrine::AiBeaconKind::DefendRally
        ) || evicted_ground_or_defend
            || self.debug_tools.helper_ai_beacon != prev_legacy
        {
            self.debug_tools.beacon_retarget_pending = true;
        }
        Ok(beacon)
    }

    /// Deploy a surgical air-strike decapitation beacon (`AiBeaconKind::AirStrike`):
    /// locks onto the nearest hostile ground structure / ground unit / naval vessel within
    /// 6 cells of `cell` (never airborne enemies!), drafts 3..=5 ready ground-capable Helper AI
    /// aircraft/flying units (`ammo > 0`), and dispatches them directly without disturbing
    /// ground armies.
    pub fn trainer_add_air_strike_beacon(
        &mut self,
        cell: (i32, i32),
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<AirStrikeDispatchResult, DebugToolsError> {
        use crate::map::entities::EntityCategory;
        use crate::sim::ai_doctrine::AiBeaconKind;

        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        self.activate_sandbox(local_owner);

        let terrain_ref = self.map.resolved_terrain.as_ref();
        // 1. Find nearest hostile non-airborne structure, ground unit, or naval vessel within 6 cells.
        let mut best_target: Option<(i32, u64, (i32, i32), String)> = None;
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || self.debug_tools.protected_entity_ids.contains(&e.stable_id())
            {
                continue;
            }
            if !matches!(
                e.category(),
                EntityCategory::Structure | EntityCategory::Unit | EntityCategory::Infantry
            ) {
                continue;
            }
            let e_owner = e.owner();
            if e_owner == local_owner
                || self
                    .house_alliances
                    .is_allied(&self.interner, local_owner, e_owner)
                || self.debug_tools.helper_ai_houses.contains(&e_owner)
                || self.house_is_passive_or_parent(e_owner, rules)
            {
                continue;
            }
            let e_owner_name = self.interner.resolve(e_owner);
            if matches!(e_owner_name, "Neutral" | "Civilian" | "Passive" | "Special") {
                continue;
            }
            let Some(obj) = self.interner.object_type(e.type_ref(), rules) else {
                continue;
            };
            // Never lock airborne targets for single-point surgical strike (AirSuperiority handles air).
            let fh = crate::sim::movement::air_movement::current_fly_height(e, terrain_ref);
            if crate::sim::air_interception::is_airborne_enemy_type(obj, fh) {
                continue;
            }
            // Skip cloaked enemies and enemies hidden under shroud/fog (unless map reveal is on).
            if e.cloak().is_some_and(|c| c.is_fully_cloaked()) {
                continue;
            }
            if !self.debug_reveal_map()
                && self.fog.width() > 0
                && self.fog.height() > 0
                && !self.fog.shows_objects_to(
                    local_owner,
                    e.position.rx(),
                    e.position.ry(),
                    false,
                    terrain_ref,
                )
            {
                continue;
            }
            let ex = i32::from(e.position.rx());
            let ey = i32::from(e.position.ry());
            let dist_u64 = i64::from(ex)
                .abs_diff(i64::from(cell.0))
                .max(i64::from(ey).abs_diff(i64::from(cell.1)));
            if dist_u64 > 6 {
                continue;
            }
            let dist = dist_u64 as i32;
            // Slight priority bias toward structures (Superweapons, ConYards, Tech Labs, Towers).
            let rank = dist * 4 + if e.category() == EntityCategory::Structure { 0 } else { 2 };
            if best_target.as_ref().is_none_or(|b| rank < b.0) {
                best_target = Some((rank, e.stable_id(), (ex, ey), obj.id.clone()));
            }
        }

        let Some((_, target_id, target_cell, target_name)) = best_target else {
            return Ok(AirStrikeDispatchResult {
                beacon: None,
                dispatched: 0,
                target_name: None,
                found_target: false,
            });
        };

        let frame = self.session.binary_frame();
        let beacon = self
            .debug_tools
            .ai_doctrine
            .add_beacon_with_target_replacing_oldest(
                AiBeaconKind::AirStrike,
                target_cell,
                Some(target_id),
            );
        // Evict stale squad entries whose beacon was evicted by the 8-beacon cap.
        let active_ids: std::collections::HashSet<u32> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .map(|b| b.id)
            .collect();
        self.debug_tools
            .air_strike_squads
            .retain(|bid, _| active_ids.contains(bid));

        let dispatched = self.dispatch_air_strike_squad_for_beacon(
            beacon.id,
            target_id,
            target_cell,
            frame,
            rules,
        );
        Ok(AirStrikeDispatchResult {
            beacon: Some(beacon),
            dispatched,
            target_name: Some(target_name),
            found_target: true,
        })
    }

    /// Whether `e` is a ready, ground-capable Helper AI air/flying unit eligible for a
    /// surgical air-strike decapitation squad (never steals dry/rearming aircraft or pure-AA units).
    fn is_ready_air_strike_unit(
        &self,
        e: &crate::sim::game_entity::GameEntity,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<i32> {
        use crate::rules::object_type::ObjectCategory;
        use crate::sim::mission::MissionType;

        if !e.lifecycle.object_alive()
            || e.lifecycle.in_limbo()
            || e.death.is_dying()
            || e.is_mission_only()
            || e.seldom.airstrike.is_linked()
            || e.berserk.is_active()
            || e.is_warping_in()
            || self.is_general_ai_special_controlled_unit(e.stable_id(), rules)
            || self.substrate.entities.is_under_emp(e.stable_id())
        {
            return None;
        }
        let obj = self.interner.object_type(e.type_ref(), rules)?;
        let is_air_platform = obj.category == ObjectCategory::Aircraft
            || crate::sim::ai_doctrine::is_flying_unit(obj);
        if !is_air_platform
            || obj.spawned
            || obj.missile_spawn
            || obj.carryall
            || obj.harvester
            || obj.resource_gatherer
            || obj.deploys_into.is_some()
        {
            return None;
        }
        // Exclude pure non-lethal recon/support aircraft (camera, never-use, temporal, mind-control, psychedelic, parasite).
        let is_support_wp = |wp_id: &str| -> bool {
            rules.weapon(wp_id).is_some_and(|w| {
                w.camera
                    || w.never_use
                    || rules.weapon_warhead(w).is_some_and(|wh| {
                        wh.temporal || wh.mind_control || wh.psychedelic || wh.parasite
                    })
            })
        };
        let prim_support = obj.primary().is_some_and(is_support_wp);
        let sec_support = obj.weapon_at(1).is_none_or(is_support_wp);
        if prim_support && sec_support && obj.spawns.is_none() {
            return None;
        }
        // Never pull dry, grounded-rearming, or damaged-returning (`MissionType::Enter`) aircraft!
        let fly_height = crate::sim::movement::air_movement::current_fly_height(
            e,
            self.map.resolved_terrain.as_ref(),
        );
        let ammo_cur = e.ammo().map_or(-1, |a| a.current());
        if obj.ammo > 0 && (ammo_cur <= 0 || (fly_height <= 0 && ammo_cur < obj.ammo)) {
            return None;
        }
        if e.mission.current().known() == Some(MissionType::Enter)
            && (e.health.current() * 2 < obj.strength.max(1)
                || (obj.ammo > 0 && ammo_cur < obj.ammo))
        {
            return None;
        }
        // Must be able to engage ground/naval targets (`AG=yes` weapon or carrier spawns).
        let (_, ag) = unit_weapon_aa_ag(&self.interner, e, rules);
        if !ag && obj.spawns.is_none() {
            return None;
        }
        // Priority rank: 0 = fixed-wing/aircraft, 1 = heavy flying vehicle, 2 = flying infantry.
        let tier = match obj.category {
            ObjectCategory::Aircraft => 0,
            ObjectCategory::Vehicle => 1,
            _ => 2,
        };
        Some(tier)
    }

    /// Draft up to [`MAX_AIR_STRIKE_SQUAD`] (5) ready Helper AI air/flying units for `beacon_id`
    /// and send them on a surgical `Attack(Entity(target_id))` strike.
    fn dispatch_air_strike_squad_for_beacon(
        &mut self,
        beacon_id: u32,
        target_id: u64,
        target_cell: (i32, i32),
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> usize {
        use crate::sim::combat::TargetKind;
        use crate::sim::mission::MissionType;

        let helpers_set: std::collections::HashSet<InternedId> =
            self.debug_tools.helper_ai_houses.iter().copied().collect();
        if helpers_set.is_empty() {
            self.debug_tools
                .air_strike_squads
                .entry(beacon_id)
                .or_insert_with(|| (frame, target_id, Vec::new()));
            return 0;
        }

        // Collect units already locked into OTHER active air-strike beacons.
        let mut busy_elsewhere: std::collections::HashSet<u64> = std::collections::HashSet::new();
        for (&bid, (_, _, members)) in &self.debug_tools.air_strike_squads {
            if bid != beacon_id {
                busy_elsewhere.extend(members.iter().copied());
            }
        }

        let (created_frame, mut squad) = self
            .debug_tools
            .air_strike_squads
            .get(&beacon_id)
            .map(|(cf, _, m)| (*cf, m.clone()))
            .unwrap_or((frame, Vec::new()));

        // Keep only living, still-armed members in this squad (dry aircraft are released to rearm!).
        squad.retain(|&uid| {
            self.substrate
                .entities
                .get(uid)
                .is_some_and(|e| helpers_set.contains(&e.owner()) && self.is_ready_air_strike_unit(e, rules).is_some())
        });

        let already_in: std::collections::HashSet<u64> = squad.iter().copied().collect();
        if squad.len() < MAX_AIR_STRIKE_SQUAD {
            let mut candidates: Vec<(i32, i32, u64)> = Vec::new();
            for e in self.substrate.entities.values() {
                let uid = e.stable_id();
                if !helpers_set.contains(&e.owner())
                    || already_in.contains(&uid)
                    || busy_elsewhere.contains(&uid)
                {
                    continue;
                }
                let Some(tier) = self.is_ready_air_strike_unit(e, rules) else {
                    continue;
                };
                let dist = (i32::from(e.position.rx()) - target_cell.0)
                    .abs()
                    .max((i32::from(e.position.ry()) - target_cell.1).abs());
                candidates.push((tier, dist, uid));
            }
            candidates.sort_by_key(|&(tier, dist, uid)| (tier, dist, uid));
            for (_, _, uid) in candidates
                .into_iter()
                .take(MAX_AIR_STRIKE_SQUAD.saturating_sub(squad.len()))
            {
                squad.push(uid);
            }
        }

        // Issue surgical Attack(Entity(target_id)) to every drafted air-strike unit.
        let mut effects = crate::sim::world::FrameEffects::empty();
        for &uid in &squad {
            self.detach_dynamic_ai_member(uid);
            let needs_order = self.substrate.entities.get(uid).is_some_and(|e| {
                e.attack_target.target() != Some(TargetKind::Entity(target_id))
                    || e.mission.current().known() != Some(MissionType::Attack)
            });
            if needs_order {
                let _ = self.assign_target_represented(
                    uid,
                    Some(TargetKind::Entity(target_id)),
                    rules,
                    &mut effects,
                );
                crate::sim::mission::authority::queue_mission(
                    &mut self.substrate.entities,
                    uid,
                    MissionType::Attack,
                );
            }
        }

        let count = squad.len();
        self.debug_tools
            .air_strike_squads
            .insert(beacon_id, (created_frame, target_id, squad));
        count
    }

    /// Periodic maintenance for all active surgical `AirStrike` beacons:
    /// auto-clears completed/dead/cloaked/captured/timed-out beacons (releasing surviving
    /// aircraft back to normal ops), releases dry aircraft to rearm, and keeps active squads
    /// locked onto their target.
    fn tick_air_strike_squads(
        &mut self,
        local_owner: InternedId,
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::sim::ai_doctrine::AiBeaconKind;

        let strike_beacons: Vec<(u32, Option<u64>, (i32, i32))> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .filter(|b| b.kind == AiBeaconKind::AirStrike)
            .map(|b| (b.id, b.target_entity_id, b.cell))
            .collect();

        let mut finished: Vec<u32> = Vec::new();
        for (bid, target_opt, fallback_cell) in strike_beacons {
            let Some(target_id) = target_opt else {
                finished.push(bid);
                continue;
            };
            let created_frame = self
                .debug_tools
                .air_strike_squads
                .get(&bid)
                .map_or(frame, |&(cf, _, _)| cf);
            if frame.saturating_sub(created_frame) >= AIR_STRIKE_TIMEOUT_FRAMES {
                finished.push(bid);
                continue;
            }
            let target_live_cell = self.substrate.entities.get(target_id).and_then(|t| {
                if !t.lifecycle.object_alive()
                    || t.lifecycle.in_limbo()
                    || t.death.is_dying()
                    || t.cloak().is_some_and(|c| c.is_fully_cloaked())
                    || self.debug_tools.protected_entity_ids.contains(&target_id)
                {
                    return None;
                }
                let towner = t.owner();
                if towner == local_owner
                    || self
                        .house_alliances
                        .is_allied(&self.interner, local_owner, towner)
                    || self.debug_tools.helper_ai_houses.contains(&towner)
                    || self.house_is_passive_or_parent(towner, rules)
                    || matches!(
                        self.interner.resolve(towner),
                        "Neutral" | "Civilian" | "Passive" | "Special"
                    )
                {
                    return None;
                }
                Some((i32::from(t.position.rx()), i32::from(t.position.ry())))
            });
            let Some(live_cell) = target_live_cell else {
                finished.push(bid);
                continue;
            };
            // Keep beacon cell synced with moving ground/naval target.
            if let Some(b) = self
                .debug_tools
                .ai_doctrine
                .beacons
                .iter_mut()
                .find(|b| b.id == bid)
            {
                b.cell = live_cell;
            }
            let _ = self.dispatch_air_strike_squad_for_beacon(
                bid,
                target_id,
                if live_cell != (0, 0) {
                    live_cell
                } else {
                    fallback_cell
                },
                created_frame,
                rules,
            );
        }

        let mut effects = crate::sim::world::FrameEffects::empty();
        for bid in finished {
            self.debug_tools.ai_doctrine.remove_beacon(bid);
            if let Some((_, target_id, members)) = self.debug_tools.air_strike_squads.remove(&bid) {
                for uid in members {
                    let should_release = self.substrate.entities.get(uid).and_then(|e| {
                        (e.lifecycle.object_alive()
                            && !e.lifecycle.in_limbo()
                            && !e.death.is_dying()
                            && e.attack_target.target()
                                == Some(crate::sim::combat::TargetKind::Entity(target_id)))
                        .then_some(e.category())
                    });
                    if let Some(cat) = should_release {
                        let _ = self.assign_target_represented(uid, None, rules, &mut effects);
                        if cat == crate::map::entities::EntityCategory::Aircraft {
                            crate::sim::aircraft::enter_idle_mode_for(
                                self,
                                uid,
                                rules,
                                &mut effects,
                            );
                        } else {
                            crate::sim::mission::authority::queue_mission(
                                &mut self.substrate.entities,
                                uid,
                                crate::sim::mission::MissionType::Guard,
                            );
                        }
                    }
                }
            }
        }
        // Prune orphan entries whose beacon was manually revoked.
        let active_ids: std::collections::HashSet<u32> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .map(|b| b.id)
            .collect();
        self.debug_tools
            .air_strike_squads
            .retain(|bid, _| active_ids.contains(bid));
    }

    /// Remove a single tactical beacon by its unique `id`.
    pub fn trainer_remove_tactical_beacon(&mut self, id: u32) -> Result<bool, DebugToolsError> {
        let _ = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        let removed = self.debug_tools.ai_doctrine.remove_beacon(id);
        // C3: recompute legacy `helper_ai_beacon` from remaining GroundAttack/DefendRally beacons
        // so removing a single beacon never leaves a ghost legacy beacon behind!
        self.debug_tools.helper_ai_beacon = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .rev()
            .find_map(|b| match b.kind {
                crate::sim::ai_doctrine::AiBeaconKind::GroundAttack => {
                    Some((1, b.cell.0.max(0) as u16, b.cell.1.max(0) as u16))
                }
                crate::sim::ai_doctrine::AiBeaconKind::DefendRally => {
                    Some((2, b.cell.0.max(0) as u16, b.cell.1.max(0) as u16))
                }
                crate::sim::ai_doctrine::AiBeaconKind::AirSuperiority
                | crate::sim::ai_doctrine::AiBeaconKind::AirStrike => None,
            });
        self.debug_tools.air_strike_squads.remove(&id);
        if removed {
            self.debug_tools.beacon_retarget_pending = true;
        }
        Ok(removed)
    }

    /// Clear all active multi-target tactical beacons.
    pub fn trainer_clear_tactical_beacons(&mut self) -> Result<(), DebugToolsError> {
        let _ = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        self.debug_tools.ai_doctrine.clear_beacons();
        self.debug_tools.air_strike_squads.clear();
        self.debug_tools.helper_ai_beacon = None;
        self.debug_tools.beacon_retarget_pending = true;
        Ok(())
    }

    /// Cleanly drop a dynamic AI unit from any stale/forming team before issuing a direct
    /// beacon/all-out-attack order so `team_ai` never yanks it back to base.
    fn detach_dynamic_ai_member(&mut self, entity_id: u64) {
        if let Some(team_id) = self.team_script_vm.team_of(entity_id) {
            let _ = self.team_script_vm.drop_member(team_id, entity_id, None);
        }
    }

    /// One-click "全军出击": immediately detach ALL living Helper AI combat units from
    /// stale/forming teams and launch an AA/AG-safe, reachability-aware synchronized assault
    /// toward active GroundAttack beacons or hostile bases!
    pub fn trainer_helper_all_out_attack(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<usize, DebugToolsError> {
        use crate::map::entities::EntityCategory;
        use crate::sim::combat::TargetKind;
        use crate::sim::command::MegaMissionTarget;
        use crate::sim::mission::MissionType;
        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        let helpers_set: std::collections::HashSet<InternedId> = self
            .debug_tools
            .helper_ai_houses
            .iter()
            .copied()
            .collect();
        if helpers_set.is_empty() {
            return Ok(0);
        }
        let terrain = self.map.resolved_terrain.as_ref();
        let map_w = self.session.map_width();
        let map_h = self.session.map_height();
        let air_strike_locked: std::collections::HashSet<u64> = self
            .debug_tools
            .air_strike_squads
            .values()
            .flat_map(|(_, _, members)| members.iter().copied())
            .collect();
        let mut enemies: Vec<DynamicEnemyTarget> = Vec::new();
        let mut combat_ids: Vec<u64> = Vec::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            let eo = e.owner();
            if helpers_set.contains(&eo) {
                if !air_strike_locked.contains(&e.stable_id())
                    && matches!(
                        e.category(),
                        EntityCategory::Unit | EntityCategory::Infantry | EntityCategory::Aircraft
                    )
                    && !e.is_harvester(self.substrate.miners.get(e.stable_id()))
                    && !rules.general.base_unit_types.iter().any(|bu| {
                        self.interner.resolve(e.type_ref()).eq_ignore_ascii_case(bu)
                    })
                {
                    combat_ids.push(e.stable_id());
                }
            } else if eo != local_owner
                && !self.debug_tools.protected_entity_ids.contains(&e.stable_id())
                && !self.house_alliances.is_allied(&self.interner, local_owner, eo)
                && !e.cloak().is_some_and(|c| c.is_fully_cloaked())
                && !matches!(
                    self.interner.resolve(eo),
                    "Neutral" | "Civilian" | "Passive" | "Special"
                )
                && self.houses.contains_key(&eo)
                && !self.house_is_passive_or_parent(eo, rules)
            {
                let is_airborne = self
                    .interner
                    .object_type(e.type_ref(), rules)
                    .is_some_and(|obj| {
                        let fh = crate::sim::movement::air_movement::current_fly_height(e, terrain);
                        crate::sim::air_interception::is_airborne_enemy_type(obj, fh)
                    });
                enemies.push(DynamicEnemyTarget {
                    id: e.stable_id(),
                    rx: i32::from(e.position.rx()),
                    ry: i32::from(e.position.ry()),
                    is_struct: e.category() == EntityCategory::Structure,
                    is_airborne,
                });
            }
        }
        if combat_ids.is_empty() {
            return Ok(0);
        }
        let ground_beacons: Vec<(u16, u16)> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .filter(|b| b.kind == crate::sim::ai_doctrine::AiBeaconKind::GroundAttack)
            .map(|b| (b.cell.0.max(0) as u16, b.cell.1.max(0) as u16))
            .collect();
        let fallback_anchor = self
            .trainer_base_anchor(local_owner)
            .unwrap_or((map_w / 2, map_h / 2));

        let mut attack_orders: Vec<(u64, u64)> = Vec::new();
        let mut attack_move_orders: Vec<(u64, u16, u16)> = Vec::new();
        for &id in &combat_ids {
            let Some(e) = self.substrate.entities.get(id) else {
                continue;
            };
            if !ground_beacons.is_empty() {
                let (bx, by) = ground_beacons[(id as usize) % ground_beacons.len()];
                if let Some(t) = pick_compatible_enemy_for_unit(
                    e,
                    &enemies,
                    (i32::from(bx), i32::from(by)),
                    Some(14 * 14),
                    self.zone_grid(),
                    &self.interner,
                    map_w,
                    map_h,
                    rules,
                ) {
                    attack_orders.push((id, t.id));
                } else {
                    attack_move_orders.push((id, bx, by));
                }
            } else if let Some(t) = pick_compatible_enemy_for_unit(
                e,
                &enemies,
                (i32::from(fallback_anchor.0), i32::from(fallback_anchor.1)),
                None,
                self.zone_grid(),
                &self.interner,
                map_w,
                map_h,
                rules,
            ) {
                if t.is_airborne || (t.is_struct && is_siege_artillery_unit(&self.interner, e, rules)) {
                    attack_orders.push((id, t.id));
                } else {
                    attack_move_orders.push((id, t.rx.max(0) as u16, t.ry.max(0) as u16));
                }
            }
        }
        let dispatched = attack_orders.len() + attack_move_orders.len();
        for (id, rx, ry) in attack_move_orders {
            self.detach_dynamic_ai_member(id);
            let _ = self.apply_megamission_command(
                id,
                MissionType::AttackMove,
                None,
                Some(TargetKind::Cell(rx, ry)),
                MegaMissionTarget::Null,
                rules,
                &mut crate::sim::world::FrameEffects::empty(),
            );
        }
        for (id, target_id) in attack_orders {
            self.detach_dynamic_ai_member(id);
            let _ = self.apply_megamission_command(
                id,
                MissionType::Attack,
                Some(TargetKind::Entity(target_id)),
                None,
                MegaMissionTarget::Null,
                rules,
                &mut crate::sim::world::FrameEffects::empty(),
            );
        }
        Ok(dispatched)
    }

    /// Dismiss ALL dynamically spawned AI houses (Helper AI + Enemy Reinforcement AI +
    /// Independent Warlords), cleanly removing their entities and marking their houses defeated.
    pub fn trainer_dismiss_all_dynamic_ais(
        &mut self,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<usize, DebugToolsError> {
        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(local_owner);
        self.note_revision();

        self.debug_tools.pending_helper_spawns.clear();
        self.debug_tools.pending_warlord_spawns = 0;
        self.debug_tools.pending_enemy_reinforcement_spawns = 0;
        self.debug_tools.pending_doctrine_spawns.clear();
        self.debug_tools.helper_ai_beacon = None;
        self.debug_tools.air_strike_squads.clear();
        self.debug_tools
            .ai_doctrine
            .beacons
            .retain(|b| b.kind != crate::sim::ai_doctrine::AiBeaconKind::AirStrike);
        self.debug_tools.ai_doctrine.clear_dynamic_houses();

        let hostile_dynamic: std::collections::HashSet<InternedId> = self
            .debug_tools
            .enemy_reinforcement_ai_houses
            .iter()
            .chain(self.debug_tools.warlord_ai_houses.iter())
            .copied()
            .collect();
        let all_ids: Vec<InternedId> = std::mem::take(&mut self.debug_tools.helper_ai_houses)
            .into_iter()
            .chain(std::mem::take(
                &mut self.debug_tools.enemy_reinforcement_ai_houses,
            ))
            .chain(std::mem::take(&mut self.debug_tools.warlord_ai_houses))
            .collect();
        let mut dismissed = 0usize;
        let mut dismissed_hostile = 0usize;
        let mut effects = crate::sim::world::FrameEffects::empty();
        for ai_id in all_ids {
            self.debug_tools.helper_ai_boost_until.remove(&ai_id);
            if let Some(power) = self.power_states.get_mut(&ai_id) {
                power.set_debug_full_power(false);
                power.set_offline_preset_ext(None);
            }
            self.cleanup_marshal_events_for_dismissed_house(ai_id, rules, &mut effects);
            let entity_ids: Vec<u64> = self
                .substrate
                .entities
                .values()
                .filter(|e| e.owner() == ai_id)
                .map(|e| e.stable_id())
                .collect();
            for eid in entity_ids {
                self.detach_dynamic_ai_member(eid);
                let ctx = crate::sim::world::UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(eid, ctx);
            }
            if let Some(house) = self.houses.get_mut(&ai_id) {
                house.set_module_build_time(None);
                house.mark_defeated();
                house.mark_map_clear();
                dismissed += 1;
                if hostile_dynamic.contains(&ai_id) {
                    dismissed_hostile += 1;
                }
            }
        }
        let started = self.session.started();
        self.process_pending_delete_with(rules, &mut effects, 1, started);
        // In non-campaign elimination matches, `mark_defeated()` bypasses `MPlayer_Defeated`;
        // if dismissing dynamic enemy/warlord AIs eliminated the last remaining hostile house,
        // award victory to `local_owner` immediately so the match never hangs on 0 enemies.
        if dismissed_hostile > 0
            && !self.session.uses_campaign_world()
            && self.houses.get(&local_owner).is_some_and(|h| !h.is_defeated() && !h.has_won())
        {
            let any_hostile_alive = self.houses.order().iter().copied().any(|hid| {
                hid != local_owner
                    && !self.house_alliances.is_allied(&self.interner, local_owner, hid)
                    && !self.house_is_passive_or_parent(hid, rules)
                    && self
                        .houses
                        .get(&hid)
                        .is_some_and(|h| !h.is_defeated() && !h.multiplay_passive())
            });
            if !any_hostile_alive {
                let _ = self.flag_house_to_win(local_owner, rules, false, &mut effects);
                self.apply_call_follow_ups(rules, &mut effects);
            }
        }
        Ok(dismissed)
    }

    /// Load and apply a saved profile only on explicit user request.
    pub fn trainer_load_saved_profile(&mut self) -> Result<(), String> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)
            .map_err(|err| err.to_string())?;
        let profile = crate::sim::armory::CommanderProfile::load_from_disk()?;
        let flags = profile.default_cheats;
        let mut doctrine = profile.default_ai_doctrine.clone();
        doctrine.clear_dynamic_houses();
        doctrine.clear_beacons();
        self.debug_tools.commander_profile = profile;
        self.trainer_update_ai_doctrine(|current| current.apply_saved_settings(&doctrine))
            .map_err(|err| err.to_string())?;
        self.set_cheat_flags(flags).map_err(|err| err.to_string())?;
        self.debug_tools.enemy_avenger_stacks.clear();
        self.houses.request_house_tech_tree_recheck(owner);
        Ok(())
    }

    /// Save the current `CheatFlags` and `AiDoctrineState` into `commander_profile` and persist to
    /// `commander_armory.json`, for explicit reuse in a later match.
    pub fn trainer_save_default_config(&mut self) -> Result<(), DebugToolsError> {
        let _ = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.debug_tools.commander_profile.default_cheats = self.debug_tools.flags.normalized();
        let mut doctrine = self.debug_tools.ai_doctrine.clone();
        doctrine.clear_dynamic_houses();
        doctrine.clear_beacons();
        doctrine.sanitize();
        self.debug_tools.commander_profile.default_ai_doctrine = doctrine;
        match self.debug_tools.commander_profile.save_to_disk() {
            Ok(()) => {
                self.debug_tools
                    .pending_toasts
                    .push("已保存自定义配置快照 (commander_armory.json)，需手动点击读取生效".to_string());
            }
            Err(err) => {
                self.debug_tools
                    .pending_toasts
                    .push(format!("保存配置快照失败 (commander_armory.json): {err}"));
            }
        }
        Ok(())
    }

    /// Effective veterancy rank (`0..=5`) for `entity_id`, combining stock rank (`0..=2`)
    /// with Overcap Veterancy (`3=王牌, 4=传奇, 5=战神`).
    pub fn trainer_overcap_rank(&self, entity_id: u64) -> u8 {
        if let Some(&overcap) = self.debug_tools.overcap_ranks.get(&entity_id) {
            return overcap.clamp(3, 5);
        }
        let Some(entity) = self.substrate.entities.get(entity_id) else {
            return 0;
        };
        match entity.veterancy.rank_kind() {
            crate::sim::combat::veterancy::VeterancyRank::Rookie => 0,
            crate::sim::combat::veterancy::VeterancyRank::Veteran => 1,
            crate::sim::combat::veterancy::VeterancyRank::Elite => 2,
        }
    }

    /// Promote a single living non-structure entity one step (`0->1->2->3->4->5`).
    /// Strictly gated on `DebugSessionContext::Offline` (non-lockstep) so online/replay
    /// contexts can never mutate unit veterancy through this public entry point.
    pub fn trainer_promote_unit_one_step(&mut self, entity_id: u64) -> Option<u8> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses).ok()?;
        let current = self.trainer_overcap_rank(entity_id);
        if current >= 5 {
            return None;
        }
        let entity = self.substrate.entities.get(entity_id)?;
        if !entity.lifecycle.object_alive()
            || entity.death.is_dying()
            || entity.category() == crate::map::entities::EntityCategory::Structure
        {
            return None;
        }
        self.note_revision();
        self.activate_sandbox(owner);
        let entity = self.substrate.entities.get_mut(entity_id)?;
        let next = current + 1;
        match next {
            1 => {
                entity.veterancy.set_veteran();
                entity.veterancy.set_overcap_level(0);
                self.debug_tools.overcap_ranks.remove(&entity_id);
            }
            2 => {
                entity.veterancy.set_elite();
                entity.veterancy.set_overcap_level(0);
                self.debug_tools.overcap_ranks.remove(&entity_id);
            }
            3..=5 => {
                entity.veterancy.set_elite();
                entity.veterancy.set_overcap_level(next);
                self.debug_tools.overcap_ranks.insert(entity_id, next);
                let xp_floor = match next {
                    3 => 1.0,
                    4 => 2.5,
                    _ => 4.5,
                };
                let entry = self.debug_tools.overcap_xp.entry(entity_id).or_insert(0.0);
                if *entry < xp_floor {
                    *entry = xp_floor;
                }
            }
            _ => return None,
        }
        self.note_revision();
        Some(next)
    }

    /// Apply configured `initial_vet_level` (`0..=5`) to a newly produced (or rank-inherited)
    /// player mobile entity, never lowering an existing rank.
    pub(crate) fn trainer_apply_initial_vet_level(&mut self, entity_id: u64) {
        if !trainer_available(&self.session, &self.debug_tools, &self.houses) {
            return;
        }
        let target = self.debug_tools.flags.initial_vet_level.min(5);
        if target == 0 {
            return;
        }
        let Some(local_owner) = self
            .debug_tools
            .owner
            .or_else(|| debug_local_owner(&self.session, &self.houses))
        else {
            return;
        };
        let current = self.trainer_overcap_rank(entity_id);
        if current >= target {
            return;
        }
        let Some(entity) = self.substrate.entities.get_mut(entity_id) else {
            return;
        };
        if entity.owner() != local_owner
            || entity.category() == crate::map::entities::EntityCategory::Structure
        {
            return;
        }
        match target {
            1 => {
                entity.veterancy.set_veteran();
            }
            2 => {
                entity.veterancy.set_elite();
            }
            3..=5 => {
                entity.veterancy.set_elite();
                entity.veterancy.set_overcap_level(target);
                self.debug_tools.overcap_ranks.insert(entity_id, target);
                let xp_floor = match target {
                    3 => 1.0,
                    4 => 2.5,
                    _ => 4.5,
                };
                let entry = self.debug_tools.overcap_xp.entry(entity_id).or_insert(0.0);
                if *entry < xp_floor {
                    *entry = xp_floor;
                }
            }
            _ => {}
        }
    }

    /// Clean up faction-specific offline trainer auxiliary state when a living entity
    /// changes owner (e.g. mind control or capture), while preserving its live
    /// overcap rank and experience.
    pub(crate) fn trainer_on_entity_owner_changed(&mut self, entity_id: u64) {
        self.debug_tools.enemy_avenger_stacks.remove(&entity_id);
        self.debug_tools
            .pending_transmutations
            .retain(|&(id, _)| id != entity_id);
        self.debug_tools
            .enemy_summon_portals
            .retain(|&(id, _)| id != entity_id);
        self.debug_tools
            .enemy_tower_rush_turrets
            .retain(|&id| id != entity_id);
        self.debug_tools
            .general_ai
            .chrono_staged_units
            .remove(&entity_id);
    }

    /// Accumulate Overcap Veterancy kill XP beyond Elite (`Lv.3 王牌 / Lv.4 传奇 / Lv.5 战神`)
    /// when `overcap_vet_enabled` is enabled in an offline session, plus:
    /// - opt-in kill XP for local untrainable types
    /// - Armory 2.0 `Side3BioContagionRefit` kill contagion (spawns friendly Brute)
    /// - Enemy Mutators 2.0 `avenger` (`复仇战士`) & `transmutation` (`基因裂变`).
    pub(crate) fn trainer_record_overcap_kill_xp(
        &mut self,
        victim_id: u64,
        source: crate::sim::combat::KillSource,
        victim_cost: i32,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::sim::armory::ClassicRefitKind;

        // Always prune dead victim from overcap / refit / avenger maps so IDs never linger.
        self.debug_tools.overcap_ranks.remove(&victim_id);
        self.debug_tools.overcap_xp.remove(&victim_id);
        self.debug_tools.refit_cryo_stacks.remove(&victim_id);
        self.debug_tools.refit_laser_shred.remove(&victim_id);
        self.debug_tools.refit_magnetron_until.remove(&victim_id);
        self.debug_tools
            .refit_proc_cd
            .retain(|&(eid, _), _| eid != victim_id);
        self.debug_tools.enemy_avenger_stacks.remove(&victim_id);
        if !self.offline_sandbox_active() {
            return;
        }
        let Some(local_owner) = self.debug_tools.owner else {
            return;
        };
        let frame = self.session.binary_frame();
        let victim_info = self.substrate.entities.get(victim_id).map(|v| {
            (
                v.owner(),
                v.veterancy.rank_kind(),
                v.position.rx(),
                v.position.ry(),
                v.category(),
            )
        });

        // --- Enemy Mutator 2.0: Avenger (`复仇战士`) ---
        // Dead enemy unit buffs nearby living enemy units within 6 cells (up to 5 stacks).
        if self.debug_tools.commander_profile.enemy_mutations.avenger
            && let Some((v_owner, _, vx, vy, v_cat)) = victim_info
            && v_cat != EntityCategory::Structure
            && v_owner != local_owner
            && !self.debug_tools.helper_ai_houses.contains(&v_owner)
            && !self
                .house_alliances
                .is_allied(&self.interner, local_owner, v_owner)
            && !self.house_is_passive_or_parent(v_owner, rules)
            && self
                .houses
                .get(&v_owner)
                .is_some_and(|h| !h.is_human() && !h.multiplay_passive())
        {
            let vx = i64::from(vx);
            let vy = i64::from(vy);
            let mut nearby_allies = std::collections::BTreeSet::new();
            let inf_ids = self
                .substrate
                .entities
                .owned_ids(v_owner, EntityCategory::Infantry);
            let veh_ids = self
                .substrate
                .entities
                .owned_ids(v_owner, EntityCategory::Unit);
            let air_ids = self
                .substrate
                .entities
                .owned_ids(v_owner, EntityCategory::Aircraft);
            if inf_ids.len() + veh_ids.len() + air_ids.len() <= 160 {
                for &eid in inf_ids.iter().chain(veh_ids.iter()).chain(air_ids.iter()) {
                    if eid == victim_id {
                        continue;
                    }
                    if let Some(e) = self.substrate.entities.get(eid)
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                    {
                        let dx = i64::from(e.position.rx()) - vx;
                        let dy = i64::from(e.position.ry()) - vy;
                        if dx * dx + dy * dy <= 36 {
                            nearby_allies.insert(eid);
                        }
                    }
                }
            } else {
                // Expand grid window by 1 cell (±7) so units transitioning across cell
                // boundaries (`r=6 -> r=7`) are never missed, while filtering strictly by
                // exact `edx^2 + edy^2 <= 36`.
                let min_x = (vx - 7).max(0) as u16;
                let max_x = (vx + 7).min(i64::from(u16::MAX)) as u16;
                let min_y = (vy - 7).max(0) as u16;
                let max_y = (vy + 7).min(i64::from(u16::MAX)) as u16;
                for cy in min_y..=max_y {
                    for cx in min_x..=max_x {
                        let Some(cell_occ) = self.substrate.occupancy.get(cx, cy) else {
                            continue;
                        };
                        for layer in [
                            crate::sim::sim_geo::MovementLayer::Ground,
                            crate::sim::sim_geo::MovementLayer::Bridge,
                        ] {
                            for occ in cell_occ.iter_layer(layer) {
                                if occ.entity_id == victim_id {
                                    continue;
                                }
                                if let Some(e) = self.substrate.entities.get(occ.entity_id)
                                    && e.owner() == v_owner
                                    && e.lifecycle.object_alive()
                                    && !e.lifecycle.in_limbo()
                                    && !e.death.is_dying()
                                    && e.category() != EntityCategory::Structure
                                {
                                    let edx = i64::from(e.position.rx()) - vx;
                                    let edy = i64::from(e.position.ry()) - vy;
                                    if edx * edx + edy * edy <= 36 {
                                        nearby_allies.insert(e.stable_id());
                                    }
                                }
                            }
                        }
                    }
                }
                // Airborne aircraft plus non-cell-marked infantry/vehicles (airborne
                // Jumpjets, paratroopers, burrowed Tunnel units) are not in `occupancy`.
                for &eid in air_ids {
                    if eid == victim_id {
                        continue;
                    }
                    if let Some(e) = self.substrate.entities.get(eid)
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                    {
                        let dx = i64::from(e.position.rx()) - vx;
                        let dy = i64::from(e.position.ry()) - vy;
                        if dx * dx + dy * dy <= 36 {
                            nearby_allies.insert(eid);
                        }
                    }
                }
                for &eid in inf_ids.iter().chain(veh_ids.iter()) {
                    if eid == victim_id {
                        continue;
                    }
                    if let Some(e) = self.substrate.entities.get(eid)
                        && !e.lifecycle.cell_marked()
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                    {
                        let dx = i64::from(e.position.rx()) - vx;
                        let dy = i64::from(e.position.ry()) - vy;
                        if dx * dx + dy * dy <= 36 {
                            nearby_allies.insert(eid);
                        }
                    }
                }
            }
            for aid in nearby_allies {
                let stacks = self
                    .debug_tools
                    .enemy_avenger_stacks
                    .entry(aid)
                    .or_insert(0);
                *stacks = (*stacks + 1).min(5);
                // Movement speed bonus (+10%/stack, up to 5 stacks) is applied dynamically in
                // `trainer_refit_speed_pct` rather than mutating `foot_speed.crate_multiplier`,
                // preserving speed-crate eligibility and cleanly reverting on toggle-off / S/L.
            }
        }

        let crate::sim::combat::KillSource::Techno(Some(raw_killer_id)) = source else {
            return;
        };
        let killer_id = self
            .substrate
            .entities
            .get(raw_killer_id)
            .and_then(|e| e.seldom.spawn_owner_id.owner())
            .unwrap_or(raw_killer_id);
        let Some((killer_owner, killer_type, killer_rank, killer_cat, kx, ky)) =
            self.substrate.entities.get(killer_id).map(|k| {
                (
                    k.owner(),
                    k.type_ref(),
                    k.veterancy.rank_kind(),
                    k.category(),
                    k.position.rx(),
                    k.position.ry(),
                )
            })
        else {
            return;
        };
        let Some((victim_owner, victim_rank, vx, vy, _)) = victim_info else {
            return;
        };
        if self
            .house_alliances
            .is_allied(&self.interner, killer_owner, victim_owner)
        {
            return;
        }

        if self.debug_tools.flags.untrainable_gain_xp
            && killer_owner == local_owner
            && let Some(obj) = self.interner.object_type(killer_type, rules)
            && !obj.trainable
        {
            let cost = rules.cost_of(obj, None);
            let points = crate::sim::combat::veterancy::kill_award_points(
                victim_cost,
                victim_rank,
                false,
            );
            if let Some(killer) = self.substrate.entities.get_mut(killer_id) {
                killer.veterancy.award_kill(
                    cost,
                    points,
                    true,
                    rules.general.veteran_ratio,
                    rules.general.veteran_cap,
                );
            }
        }

        let killer_name = self.interner.resolve(killer_type).to_owned();

        // --- Armory 2.0 Refit: Side 3 Bio-Execute & Contagion (spawn mutated/melee infantry on killing land infantry) ---
        if killer_owner == local_owner
            && victim_info.is_some_and(|(_, _, _, _, vc)| vc == EntityCategory::Infantry)
            && self
                .debug_tools
                .commander_profile
                .armory
                .has_refit(ClassicRefitKind::Side3BioContagionRefit)
            && refit_matches_attacker(
                ClassicRefitKind::Side3BioContagionRefit,
                killer_cat,
                &killer_name,
                rules,
            )
            && self
                .map
                .resolved_terrain
                .as_ref()
                .and_then(|t| t.cell(vx, vy))
                .is_none_or(|c| {
                    c.land_type != crate::rules::terrain_rules::LandType::Water as u8
                })
        {
            let cd_key = (0_u64, ClassicRefitKind::Side3BioContagionRefit);
            let cd_ok = self
                .debug_tools
                .refit_proc_cd
                .get(&cd_key)
                .is_none_or(|&until| frame >= until);
            // Defer entity spawning out of the kill callback into the next `apply_debug_tools`.
            if cd_ok && self.debug_tools.pending_bio_contagion_spawns.len() < 16 {
                self.debug_tools
                    .refit_proc_cd
                    .insert(cd_key, frame.saturating_add(45));
                self.debug_tools
                    .pending_bio_contagion_spawns
                    .push((local_owner, vx, vy));
            }
        }

        // --- Enemy Mutator 2.0: Transmutation (`基因裂变`) ---
        // Enemy mobile unit killing a player unit evolves in-place into a higher-tier vehicle/epic unit!
        if self
            .debug_tools
            .commander_profile
            .enemy_mutations
            .transmutation
            && victim_owner == local_owner
            && killer_owner != local_owner
            && !self.debug_tools.helper_ai_houses.contains(&killer_owner)
            && killer_cat != EntityCategory::Structure
            && !self.house_is_passive_or_parent(killer_owner, rules)
            && self
                .houses
                .get(&killer_owner)
                .is_some_and(|h| !h.is_human() && !h.multiplay_passive())
        {
            let cd_ok = self
                .debug_tools
                .enemy_transmute_cd
                .get(&killer_owner)
                .is_none_or(|&until| frame >= until);
            // NEVER mutate/remove entities inside the kill callback: queue a bounded,
            // deduplicated deferred evolution executed at the next `apply_debug_tools`.
            // Cooldown is only charged when an eligible evolution actually succeeds.
            if cd_ok
                && self.debug_tools.pending_transmutations.len() < 16
                && !self
                    .debug_tools
                    .pending_transmutations
                    .iter()
                    .any(|&(id, _)| id == killer_id)
            {
                self.debug_tools
                    .pending_transmutations
                    .push((killer_id, killer_owner));
            }
            let _ = (kx, ky, &killer_name);
        }

        // --- Overcap Veterancy Kill XP beyond Elite ---
        if !self.debug_tools.flags.overcap_vet_enabled
            || killer_owner != local_owner
            || killer_cat == EntityCategory::Structure
            || killer_rank != crate::sim::combat::veterancy::VeterancyRank::Elite
        {
            return;
        }
        let killer_cost = self
            .interner
            .object_type(killer_type, rules)
            .map_or(500, |obj| rules.cost_of(obj, None))
            .max(100) as f64;
        let victim_rank_mult = match victim_rank {
            crate::sim::combat::veterancy::VeterancyRank::Rookie => 1.0,
            crate::sim::combat::veterancy::VeterancyRank::Veteran => 2.0,
            crate::sim::combat::veterancy::VeterancyRank::Elite => 3.0,
        };
        let vet_ratio = rules.general.veteran_ratio.max(0.5);
        let delta_xp =
            (f64::from(victim_cost.max(100)) * victim_rank_mult) / (killer_cost * vet_ratio);
        let total_xp = {
            let entry = self.debug_tools.overcap_xp.entry(killer_id).or_insert(0.0);
            *entry += delta_xp;
            *entry
        };
        let new_rank = if total_xp >= 4.5 {
            5
        } else if total_xp >= 2.5 {
            4
        } else if total_xp >= 1.0 {
            3
        } else {
            0
        };
        let current = self.trainer_overcap_rank(killer_id);
        if new_rank > current
            && let Some(entity) = self.substrate.entities.get_mut(killer_id)
        {
            entity.veterancy.set_elite();
            entity.veterancy.set_overcap_level(new_rank);
            self.debug_tools.overcap_ranks.insert(killer_id, new_rank);
        }
    }

    /// Resolve the generic mutant/heavy melee infantry type for `Side3BioContagionRefit`
    /// purely from rule attributes (`[General] MutateExplosion`/`[InfantryTypes]` with
    /// `NotHuman=yes` or `CanC4=no` + short-range melee weapon & uncrushable/high-HP),
    /// never hardcoding any third-party Mod or unit ID.
    fn resolve_bio_contagion_infantry_id(
        &self,
        owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<String> {
        let country_name = self
            .houses
            .get(&owner)
            .and_then(|h| h.country())
            .map(|c| self.interner.resolve(c));
        let mut best: Option<(i32, &str)> = None;
        for name in &rules.infantry_ids {
            let Some(obj) = rules.object(name) else {
                continue;
            };
            if !obj.not_human
                && !obj.organic
                && !obj.can_be_occupied
                && obj.strength < 250
            {
                continue;
            }
            if (obj.detect_disguise && obj.cost <= 300)
                || obj.civilian
                || obj.infiltrate
                || obj.engineer
                || obj.saboteur()
                || obj.cost <= 0
            {
                continue;
            }
            let Some(wpn_name) = obj.primary() else {
                continue;
            };
            let Some(wpn) = rules.weapon(wpn_name) else {
                continue;
            };
            if wpn.damage <= 0 || wpn.range_leptons > 3 * 256 {
                continue;
            }
            let mut score = obj.strength.min(1000);
            if obj.not_human {
                score += 500;
            }
            if !obj.crushable {
                score += 300;
            }
            if wpn.range_leptons <= 2 * 256 {
                score += 200;
            }
            if country_name.is_some_and(|cn| obj.owner.iter().any(|o| o.eq_ignore_ascii_case(cn))) {
                score += 400;
            }
            if best.is_none_or(|(bs, _)| score > bs) {
                best = Some((score, name.as_str()));
            }
        }
        best.map(|(_, name)| name.to_owned())
    }

    /// Execute deferred `Side3BioContagionRefit` infantry spawns outside any kill callback.
    pub(crate) fn run_deferred_bio_contagion_spawns(
        &mut self,
        owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> usize {
        if self.debug_tools.pending_bio_contagion_spawns.is_empty() {
            return 0;
        }
        let queue = std::mem::take(&mut self.debug_tools.pending_bio_contagion_spawns);
        if !self
            .debug_tools
            .commander_profile
            .armory
            .has_refit(crate::sim::armory::ClassicRefitKind::Side3BioContagionRefit)
        {
            return 0;
        }
        let Some(unit_id) = self.resolve_bio_contagion_infantry_id(owner, rules) else {
            return 0;
        };
        let mut spawned = 0;
        for (spawn_owner, vx, vy) in queue {
            if spawn_owner != owner {
                continue;
            }
            if self
                .spawn_skirmish_units(owner, &unit_id, 1, Some((vx, vy)), rules)
                .is_ok()
            {
                spawned += 1;
            }
        }
        spawned
    }

    /// Execute deferred Mutators 2.0 `transmutation` evolutions outside any kill callback.
    /// Only land, non-naval, non-air, non-transport mobile enemy units evolve; the evolved unit
    /// is spawned FIRST (`placed > 0`) and only then the old unit is cleanly limbo'd & removed.
    /// Evolution follows the enemy house's own faction chain (`side_index()`).
    pub(crate) fn run_deferred_transmutations(
        &mut self,
        owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> usize {
        use crate::map::entities::EntityCategory;
        use crate::rules::locomotor_type::MovementZone;
        if self.debug_tools.pending_transmutations.is_empty() {
            return 0;
        }
        let queue = std::mem::take(&mut self.debug_tools.pending_transmutations);
        if !self
            .debug_tools
            .commander_profile
            .enemy_mutations
            .transmutation
        {
            return 0;
        }
        let mut evolved = 0;
        let frame = self.session.binary_frame();
        for (killer_id, killer_owner) in queue {
            if killer_owner == owner
                || self.debug_tools.helper_ai_houses.contains(&killer_owner)
                || self
                    .house_alliances
                    .is_allied(&self.interner, owner, killer_owner)
                || self.house_is_passive_or_parent(killer_owner, rules)
            {
                continue;
            }
            if self
                .debug_tools
                .enemy_transmute_cd
                .get(&killer_owner)
                .is_some_and(|&until| frame < until)
            {
                continue;
            }
            let Some((cat, type_ref, rx, ry)) = self.substrate.entities.get(killer_id).and_then(|k| {
                (k.owner() == killer_owner
                    && k.lifecycle.object_alive()
                    && !k.lifecycle.in_limbo()
                    && !k.death.is_dying()
                    && k.health.current() > 0
                    && k.passenger_role().transporter().is_none()
                    && k.bunker.link().installed_in().is_none())
                .then(|| (k.category(), k.type_ref(), k.position.rx(), k.position.ry()))
            }) else {
                continue;
            };
            if !matches!(cat, EntityCategory::Unit | EntityCategory::Infantry) {
                continue;
            }
            let Some(obj) = self.interner.object_type(type_ref, rules) else {
                continue;
            };
            if obj.naval
                || obj.jumpjet
                || obj.considered_aircraft
                || obj.balloon_hover
                || obj.movement_zone == MovementZone::Fly
                || obj.passengers > 0
                || obj.harvester
            {
                continue;
            }
            let killer_name = obj.id.to_ascii_uppercase();
            let (side, country_name) = self
                .houses
                .get(&killer_owner)
                .map(|h| {
                    let cname = h
                        .country()
                        .map(|cid| self.interner.resolve(cid).to_owned());
                    (h.side_index(), cname)
                })
                .unwrap_or((0, None));
            let chain = crate::sim::armory::discover_transmutation_chain(
                rules,
                side,
                country_name.as_deref(),
                cat == EntityCategory::Infantry,
            );
            if chain.is_empty() || obj.build_limit == 1 {
                continue;
            }
            if cat == EntityCategory::Unit
                && chain
                    .last()
                    .is_some_and(|top| top.eq_ignore_ascii_case(&killer_name))
            {
                continue;
            }
            // Pick the next tier above the killer within its dynamically discovered faction chain.
            let next_type_opt = if cat == EntityCategory::Infantry {
                chain
                    .iter()
                    .find(|id| rules.object(id).is_some())
                    .map(String::as_str)
            } else if let Some(pos) = chain
                .iter()
                .position(|id| id.eq_ignore_ascii_case(&killer_name))
            {
                chain[pos + 1..]
                    .iter()
                    .find(|id| rules.object(id).is_some())
                    .map(String::as_str)
            } else {
                let cur_tl = rules
                    .base_tech_manifest()
                    .get(&obj.id)
                    .map_or(obj.tech_level, |e| e.tech_level)
                    .max(0);
                chain
                    .iter()
                    .find(|id| {
                        rules.object(id).is_some_and(|cand| {
                            let cand_tl = rules
                                .base_tech_manifest()
                                .get(&cand.id)
                                .map_or(cand.tech_level, |e| e.tech_level)
                                .max(0);
                            (cand_tl, cand.cost, cand.strength)
                                > (cur_tl, obj.cost, obj.strength)
                        })
                    })
                    .map(String::as_str)
            };
            let Some(next_type) = next_type_opt else {
                continue;
            };
            let placed = matches!(
                self.spawn_skirmish_units(killer_owner, next_type, 1, Some((rx, ry)), rules),
                Ok(crate::sim::skirmish_cheats::CheatEffect::Spawned { placed, .. }) if placed > 0
            );
            if !placed {
                continue;
            }
            let mut effects = crate::sim::world::FrameEffects::empty();
            let ctx = crate::sim::world::UninitContext::new(rules).with_effects(&mut effects);
            let _ = self.techno_limbo_with_context(killer_id, ctx);
            self.substrate.entities.remove(killer_id);
            self.debug_tools.enemy_avenger_stacks.remove(&killer_id);
            self.debug_tools.overcap_ranks.remove(&killer_id);
            self.debug_tools.dynamic_ai_base_linger.remove(&killer_id);
            self.debug_tools
                .enemy_transmute_cd
                .insert(killer_owner, frame.saturating_add(90));
            evolved += 1;
        }
        evolved
    }

    fn find_house_yard_cell(
        &self,
        owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<(u16, u16)> {
        let mut fallback: Option<(u16, u16)> = None;
        for e in self.substrate.entities.values() {
            if e.owner() == owner
                && e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && e.category() == crate::map::entities::EntityCategory::Structure
            {
                let pos = (e.position.rx(), e.position.ry());
                if self
                    .interner
                    .object_type(e.type_ref(), rules)
                    .is_some_and(|o| o.construction_yard)
                {
                    return Some(pos);
                }
                fallback.get_or_insert(pos);
            }
        }
        fallback
    }

    /// Set a map-clicked tactical beacon for Helper AI squads (`1 = Attack`, `2 = Defend`).
    pub fn trainer_set_helper_beacon(
        &mut self,
        mode: u8,
        cell: (u16, u16),
    ) -> Result<(), DebugToolsError> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.activate_sandbox(owner);
        self.note_revision();
        self.debug_tools.helper_ai_beacon = if mode == 1 || mode == 2 {
            Some((mode, cell.0, cell.1))
        } else {
            None
        };
        Ok(())
    }

    pub fn trainer_helper_beacon(&self) -> Option<(u8, u16, u16)> {
        self.debug_tools.helper_ai_beacon
    }

    /// Live telemetry snapshot for the War Director tab:
    /// `(total_entities, living_ai_houses, helper_ai_count, warlord_ai_count)`.
    pub fn trainer_war_telemetry(&self) -> (usize, usize, usize, usize) {
        let total_entities = self.substrate.entities.len();
        let policy = self.session.rule_policy();
        let living_ai = self
            .houses
            .order()
            .iter()
            .filter(|id| {
                self.houses.get(id).is_some_and(|h| {
                    !h.is_defeated() && !h.multiplay_passive() && !h.is_controlled_by_human(policy)
                })
            })
            .count();
        let helpers = self.trainer_helper_ai_count();
        let warlords = self
            .debug_tools
            .warlord_ai_houses
            .iter()
            .filter(|id| self.houses.get(id).is_some_and(|h| !h.is_defeated()))
            .count();
        (total_entities, living_ai, helpers, warlords)
    }

    pub fn trainer_army_template_summary(&self) -> String {
        if self.debug_tools.army_template.is_empty() {
            "未锁定编队模板".to_owned()
        } else {
            let kinds = self.debug_tools.army_template.len();
            let total: usize = self.debug_tools.army_template.values().sum();
            format!("模板: {kinds}种/{total}单位")
        }
    }

    /// Build a single-pass `O(E)` map of live entities per house: `(rx, ry, has_structure)`.
    fn collect_live_house_positions(&self) -> std::collections::HashMap<InternedId, (u16, u16, bool)> {
        let mut live_pos: std::collections::HashMap<InternedId, (u16, u16, bool)> =
            std::collections::HashMap::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            let is_struct = e.category() == crate::map::entities::EntityCategory::Structure;
            let owner = e.owner();
            let entry = live_pos.entry(owner).or_insert((
                e.position.rx(),
                e.position.ry(),
                is_struct,
            ));
            if is_struct && !entry.2 {
                *entry = (e.position.rx(), e.position.ry(), true);
            }
        }
        live_pos
    }

    /// Whether `house_id` is passive directly or via a `MultiplayPassive=true`
    /// `ParentCountry=` ancestor (e.g. `Special2` inheriting from `Special`).
    fn house_is_passive_or_parent(
        &self,
        house_id: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> bool {
        house_is_effective_passive(&self.houses, &self.interner, rules, house_id)
    }

    /// Seed initial anger scores and assign the nearest living hostile house with
    /// real on-map forces for a dynamically spawned Helper AI or Warlord AI house
    /// so active team scripts never gather toward `(0, 0)` or back toward base.
    fn seed_dynamic_ai_enemy(
        &mut self,
        ai_id: InternedId,
        allied_anchor: Option<InternedId>,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        let live_pos = self.collect_live_house_positions();
        let hostiles: Vec<InternedId> = self
            .houses
            .order()
            .iter()
            .copied()
            .filter(|&other| {
                other != ai_id
                    && allied_anchor != Some(other)
                    && !self.house_alliances.is_allied(&self.interner, ai_id, other)
                    && !matches!(
                        self.interner.resolve(other),
                        "Neutral" | "Civilian" | "Passive" | "Special"
                    )
                    && live_pos.contains_key(&other)
                    && self
                        .houses
                        .get(&other)
                        .is_some_and(|h| !h.is_defeated())
                    && !self.house_is_passive_or_parent(other, rules)
            })
            .collect();
        if let Some(house) = self.houses.get_mut(&ai_id) {
            for &enemy_id in &hostiles {
                house.add_anger(enemy_id, 100);
            }
        }
        for &enemy_id in &hostiles {
            if let Some(enemy_house) = self.houses.get_mut(&enemy_id) {
                enemy_house.add_anger(ai_id, 100);
            }
        }
        self.refresh_dynamic_ai_enemy_with_live_pos(ai_id, &live_pos, rules);
    }

    /// Ensure a dynamically spawned AI house always points `enemy_house` at a living,
    /// non-allied, non-passive hostile house that actually owns live on-map forces,
    /// using a precomputed `O(E)` `live_pos` snapshot so 50~200 AIs stay `O(E + H)`.
    fn refresh_dynamic_ai_enemy_with_live_pos(
        &mut self,
        ai_id: InternedId,
        live_pos: &std::collections::HashMap<InternedId, (u16, u16, bool)>,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        let is_valid_live_hostile = |cand_id: InternedId| -> bool {
            cand_id != ai_id
                && !self.house_alliances.is_allied(&self.interner, ai_id, cand_id)
                && !matches!(
                    self.interner.resolve(cand_id),
                    "Neutral" | "Civilian" | "Passive" | "Special"
                )
                && live_pos.contains_key(&cand_id)
                && self
                    .houses
                    .get(&cand_id)
                    .is_some_and(|h| !h.is_defeated())
                && !self.house_is_passive_or_parent(cand_id, rules)
        };

        let needs_pick = self.houses.get(&ai_id).is_some_and(|h| {
            h.enemy_house().is_none_or(|cur| {
                !is_valid_live_hostile(cur)
                    || self
                        .houses
                        .get(&cur)
                        .is_none_or(|eh| eh.base_center().is_none_or(|c| c == (0, 0)))
                        && self.houses.order().iter().any(|&other| {
                            is_valid_live_hostile(other)
                                && self.houses.get(&other).is_some_and(|oh| {
                                    oh.base_center().is_some_and(|c| c != (0, 0))
                                })
                        })
            })
        });
        if !needs_pick {
            return;
        }
        let own_center = self
            .houses
            .get(&ai_id)
            .map(|h| h.base_center().unwrap_or_else(|| h.base_origin()))
            .unwrap_or((0, 0));
        let ox = i32::from(own_center.0);
        let oy = i32::from(own_center.1);

        // Key: (tier: 0 = has non-zero base_center, 1 = has live structure, 2 = live units only; dist_sq)
        let mut best: Option<((u8, i32), InternedId)> = None;
        for &cand_id in self.houses.order() {
            if !is_valid_live_hostile(cand_id) {
                continue;
            }
            let Some(cand) = self.houses.get(&cand_id) else {
                continue;
            };
            let base_c = cand.base_center().filter(|&c| c != (0, 0));
            let (tier, (cx, cy)) = if let Some((bx, by)) = base_c {
                (0u8, (bx, by))
            } else if let Some(&(ex, ey, is_struct)) = live_pos.get(&cand_id) {
                (if is_struct { 1u8 } else { 2u8 }, (ex, ey))
            } else {
                continue;
            };
            let dx = i32::from(cx) - ox;
            let dy = i32::from(cy) - oy;
            let key = (tier, dx * dx + dy * dy);
            if best.is_none_or(|(bk, _)| key < bk) {
                best = Some((key, cand_id));
            }
        }
        if let Some((_, target_enemy)) = best
            && let Some(house) = self.houses.get_mut(&ai_id)
        {
            let max_other = house
                .grudge_scores()
                .iter()
                .filter(|&(&id, _)| id != target_enemy)
                .map(|(_, &s)| s)
                .max()
                .unwrap_or(0);
            let cur_score = house
                .grudge_scores()
                .get(&target_enemy)
                .copied()
                .unwrap_or(0);
            let want = (max_other + 200).max(200);
            if cur_score < want {
                house.add_anger(target_enemy, want - cur_score);
            }
            house.assign_enemy(Some(target_enemy));
        }
    }

    fn find_clear_helper_deploy_origin(
        &self,
        center: (u16, u16),
        yard_type: &str,
        owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<(u16, u16)> {
        let yard = rules.object(yard_type)?;
        let map_w = i32::from(self.session.map_width());
        let map_h = i32::from(self.session.map_height());
        let cx = i32::from(center.0);
        let cy = i32::from(center.1);
        for radius in 0..=14_i32 {
            let step = if radius > 4 { 2 } else { 1 };
            let mut dy = -radius;
            while dy <= radius {
                let mut dx = -radius;
                while dx <= radius {
                    if dx.abs().max(dy.abs()) == radius {
                        let tx = cx + dx;
                        let ty = cy + dy;
                        if tx >= 2 && ty >= 2 && tx < map_w - 5 && ty < map_h - 5 {
                            let origin = (tx as i16, ty as i16);
                            if crate::sim::build_site::can_place_building_at(
                                self.playfield_bounds(),
                                self.object_placement_scope_depth(),
                                &self.substrate.occupancy,
                                &self.substrate.raw_cell_occupation,
                                &self.substrate.entities,
                                &self.interner,
                                &self.terrain_objects,
                                &self.session,
                                &self.debug_tools,
                                &self.houses,
                                self.map.resolved_terrain.as_ref(),
                                self.map.overlay_grid.as_ref(),
                                rules,
                                Some(rules.overlay_registry()),
                                yard,
                                origin,
                                Some(owner),
                                None,
                                None,
                            ) {
                                return Some((tx as u16, ty as u16));
                            }
                        }
                    }
                    dx += step;
                }
                dy += step;
            }
        }
        None
    }

    /// The MCV cell whose `DeploysInto=` foundation origin is `origin`: the exact
    /// inverse of `deploy_origin_from_unit_cell` (one cell south-east only for a
    /// foundation wider/taller than 2), clamped to the map interior.
    fn helper_mcv_cell_for_origin(
        &self,
        origin: (u16, u16),
        yard_type: Option<&str>,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> (u16, u16) {
        let big = yard_type
            .and_then(|yt| rules.object(yt))
            .is_none_or(|yard| {
                let (w, h) = yard.foundation.dimensions();
                w > 2 || h > 2
            });
        let off = u16::from(big);
        (
            origin.0.saturating_add(off).min(self.session.map_width().saturating_sub(2)),
            origin.1.saturating_add(off).min(self.session.map_height().saturating_sub(2)),
        )
    }

    /// Snap a dynamic AI MCV's body to its yard's `DeployFacing=` so `deploy_mcv`
    /// unfolds on this very frame instead of starting a turn that a later order
    /// could interrupt. Never touches an MCV that is already mid-deploy.
    fn trainer_align_mcv_deploy_facing(
        &mut self,
        mcv_id: u64,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        let frame = self.session.binary_frame();
        let Some(deploy_facing) = self.substrate.entities.get(mcv_id).and_then(|e| {
            crate::sim::mcv_deploy::deploys_into(&self.interner, e, rules)
                .map(|yard| yard.deploy_facing)
        }) else {
            return;
        };
        if let Some(e) = self.substrate.entities.get_mut(mcv_id)
            && e.lifecycle.object_alive()
            && !e.lifecycle.in_limbo()
            && !e.death.is_dying()
            && !e.seldom.mcv_deploy_pending.is_pending()
        {
            let _ = e.body_facing.snap(u16::from(deploy_facing) << 8, frame);
        }
    }

    /// Spawn a freshly registered dynamic AI house's MCV on a clear foundation that is
    /// re-validated for the NEW house (`name_id`, overlay registry included), snap it to
    /// `DeployFacing=` and unfold it on the same frame; falls back to a silent relocation
    /// onto another verified foundation. Returns whether a deploy was accepted (started).
    fn trainer_spawn_and_deploy_dynamic_mcv(
        &mut self,
        name_id: InternedId,
        mcv_type: &str,
        yard_type: Option<&str>,
        desired: (u16, u16),
        rules: &crate::rules::ruleset::RuleSet,
    ) -> bool {
        let map_mid = (
            (self.session.map_width() / 2).max(4),
            (self.session.map_height() / 2).max(4),
        );
        let origin = yard_type
            .and_then(|yt| {
                self.find_clear_helper_deploy_origin(desired, yt, name_id, rules)
                    .or_else(|| self.find_clear_helper_deploy_origin(map_mid, yt, name_id, rules))
            })
            .unwrap_or(desired);
        let mcv_cell = self.helper_mcv_cell_for_origin(origin, yard_type, rules);
        let _ = self.spawn_skirmish_units(name_id, mcv_type, 1, Some(mcv_cell), rules);
        let mut exact_mcv = None;
        let mut fallback_mcv = None;
        for e in self.substrate.entities.values() {
            if e.owner() == name_id && e.lifecycle.object_alive() && !e.lifecycle.in_limbo() {
                if self
                    .interner
                    .resolve(e.type_ref())
                    .eq_ignore_ascii_case(mcv_type)
                {
                    exact_mcv = Some(e.stable_id());
                    break;
                }
                if fallback_mcv.is_none() {
                    fallback_mcv = Some(e.stable_id());
                }
            }
        }
        let spawned_mcv = exact_mcv.or(fallback_mcv);
        let Some(mcv_id) = spawned_mcv else {
            return false;
        };
        let mut effects = crate::sim::world::FrameEffects::empty();
        self.trainer_align_mcv_deploy_facing(mcv_id, rules);
        let registry = rules.overlay_registry();
        let mut deployed = self.deploy_mcv(mcv_id, rules, Some(registry), &mut effects);
        if !deployed
            && let Some(yt) = yard_type
            && let Some(alt) = self
                .find_clear_helper_deploy_origin(mcv_cell, yt, name_id, rules)
                .or_else(|| self.find_clear_helper_deploy_origin(map_mid, yt, name_id, rules))
        {
            let dest = self.helper_mcv_cell_for_origin(alt, yard_type, rules);
            if self.trainer_relocate_ground_unit_silently(mcv_id, dest, rules) {
                self.trainer_align_mcv_deploy_facing(mcv_id, rules);
                deployed = self.deploy_mcv(mcv_id, rules, Some(registry), &mut effects);
            }
        }
        deployed
    }

    fn apply_helper_ai_stance(
        &mut self,
        local_owner: InternedId,
        flags: CheatFlags,
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        use crate::sim::base_plan::pack_base_plan_cell;
        use crate::sim::combat::TargetKind;
        use crate::sim::command::MegaMissionTarget;
        use crate::sim::mission::MissionType;

        // Retain only living Helper AI and Warlord AI houses, and expire sprint buffs cleanly.
        let houses = &self.houses;
        self.debug_tools
            .helper_ai_houses
            .retain(|id| houses.get(id).is_some_and(|h| !h.is_defeated()));
        self.debug_tools
            .warlord_ai_houses
            .retain(|id| houses.get(id).is_some_and(|h| !h.is_defeated()));
        self.debug_tools
            .enemy_reinforcement_ai_houses
            .retain(|id| houses.get(id).is_some_and(|h| !h.is_defeated()));
        self.debug_tools
            .helper_ai_boost_until
            .retain(|id, _| houses.get(id).is_some_and(|h| !h.is_defeated()));

        let helpers = self.debug_tools.helper_ai_houses.clone();
        let warlords = self.debug_tools.warlord_ai_houses.clone();
        let enemy_reinforcements = self.debug_tools.enemy_reinforcement_ai_houses.clone();
        if helpers.is_empty() && warlords.is_empty() && enemy_reinforcements.is_empty() {
            return;
        }
        let helpers_set: std::collections::HashSet<InternedId> =
            helpers.iter().copied().collect();
        let dynamic_set: std::collections::HashSet<InternedId> = helpers
            .iter()
            .copied()
            .chain(warlords.iter().copied())
            .chain(enemy_reinforcements.iter().copied())
            .collect();
        let prod_speed_now = self.debug_tools.ai_doctrine.prod_speed;
        let track_harvesters = prod_speed_now == crate::sim::ai_doctrine::AiProdSpeed::Normal1x;
        // Pre-resolve dynamic house presets & commander flags ONCE per stance tick (eliminates
        // ~3,000 repeated `find_doctrine_preset_for_rules` scans across the entity loops below).
        let dynamic_house_presets: std::collections::HashMap<
            InternedId,
            Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset>,
        > = helpers
            .iter()
            .chain(warlords.iter())
            .chain(enemy_reinforcements.iter())
            .map(|&hid| (hid, self.dynamic_ai_house_preset(hid, rules)))
            .collect();
        let dynamic_plays_commander: std::collections::HashMap<InternedId, bool> = dynamic_set
            .iter()
            .map(|&hid| (hid, self.houses.get(&hid).is_some_and(|h| h.plays_commander())))
            .collect();

        // Single O(E) scan: collect live house positions, enemies, base bounding boxes,
        // live harvester flags, and any undeployed dynamic AI MCVs in one pass (eliminates
        // O(H * E) lag with 8~200 AIs!).
        let mut live_pos: std::collections::HashMap<InternedId, (u16, u16, bool)> =
            std::collections::HashMap::new();
        let mut unpacked_mcvs: std::collections::HashMap<InternedId, (u64, (u16, u16), String)> =
            std::collections::HashMap::new();
        let mut has_live_harvester_set: std::collections::HashSet<InternedId> =
            std::collections::HashSet::new();
        let mut has_live_base_set: std::collections::HashSet<InternedId> =
            std::collections::HashSet::new();
        let mut base_struct_bounds: std::collections::HashMap<InternedId, (i32, i32, i32, i32)> =
            std::collections::HashMap::new();
        let mut base_any_bounds: std::collections::HashMap<InternedId, (i32, i32, i32, i32)> =
            std::collections::HashMap::new();
        let mut enemies: Vec<DynamicEnemyTarget> = Vec::new();
        let mut valid_enemy_owner_cache: std::collections::BTreeMap<InternedId, bool> =
            std::collections::BTreeMap::new();
        let terrain_ref = self.map.resolved_terrain.as_ref();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.death.is_dying() {
                continue;
            }
            let e_owner = e.owner();
            let is_dynamic_owner = dynamic_set.contains(&e_owner);
            if track_harvesters
                && is_dynamic_owner
                && e.is_harvester(self.substrate.miners.get(e.stable_id()))
            {
                has_live_harvester_set.insert(e_owner);
            }
            if e.lifecycle.in_limbo() {
                continue;
            }
            let is_struct = e.category() == EntityCategory::Structure;
            let rx = e.position.rx();
            let ry = e.position.ry();
            let entry = live_pos.entry(e_owner).or_insert((rx, ry, is_struct));
            if is_struct && !entry.2 {
                *entry = (rx, ry, true);
            }
            if is_dynamic_owner {
                let xi = i32::from(rx);
                let yi = i32::from(ry);
                let any_b = base_any_bounds.entry(e_owner).or_insert((xi, xi, yi, yi));
                any_b.0 = any_b.0.min(xi);
                any_b.1 = any_b.1.max(xi);
                any_b.2 = any_b.2.min(yi);
                any_b.3 = any_b.3.max(yi);
                if is_struct {
                    has_live_base_set.insert(e_owner);
                    let sb = base_struct_bounds.entry(e_owner).or_insert((xi, xi, yi, yi));
                    sb.0 = sb.0.min(xi);
                    sb.1 = sb.1.max(xi);
                    sb.2 = sb.2.min(yi);
                    sb.3 = sb.3.max(yi);
                }
                if crate::sim::mcv_deploy::is_mcv(&self.interner, e, rules) {
                    has_live_base_set.insert(e_owner);
                    if !unpacked_mcvs.contains_key(&e_owner)
                        && !e.seldom.mcv_deploy_pending.is_pending()
                        && let Some(yard) = self
                            .interner
                            .object_type(e.type_ref(), rules)
                            .and_then(|o| o.deploys_into.clone())
                    {
                        unpacked_mcvs.insert(e_owner, (e.stable_id(), (rx, ry), yard));
                    }
                }
            }
            if !helpers.is_empty()
                && !self.debug_tools.protected_entity_ids.contains(&e.stable_id())
                && !e.cloak().is_some_and(|c| c.is_fully_cloaked())
            {
                let enemy_owner_ok = *valid_enemy_owner_cache.entry(e_owner).or_insert_with(|| {
                    e_owner != local_owner
                        && !helpers_set.contains(&e_owner)
                        && !self.house_alliances.is_allied(&self.interner, local_owner, e_owner)
                        && !matches!(
                            self.interner.resolve(e_owner),
                            "Neutral" | "Civilian" | "Passive" | "Special"
                        )
                        && self.houses.contains_key(&e_owner)
                        && !self.house_is_passive_or_parent(e_owner, rules)
                });
                if enemy_owner_ok {
                    let is_airborne = self
                        .interner
                        .object_type(e.type_ref(), rules)
                        .is_some_and(|obj| {
                            let fh = crate::sim::movement::air_movement::current_fly_height(e, terrain_ref);
                            crate::sim::air_interception::is_airborne_enemy_type(obj, fh)
                        });
                    enemies.push(DynamicEnemyTarget {
                        id: e.stable_id(),
                        rx: i32::from(rx),
                        ry: i32::from(ry),
                        is_struct,
                        is_airborne,
                    });
                }
            }
        }

        // Continuous high-tempo logistics stipend every maintenance tick (~1.3-2s) so
        // 16+ parallel factories + 12+ superweapons never run dry or stall construction.
        let grant_stipend = true;
        let map_mid = (
            self.session.map_width() / 2,
            self.session.map_height() / 2,
        );
        let mut recovered_mcvs = 0usize;

        // Unified maintenance for ALL dynamic AIs (Helper, Warlord, Enemy Reinforcement):
        // cleanly decoupled `AiBuildMode` (Conservative vs BugRush) and `AiProdSpeed` (1x/2x/4x/Burst1000)!
        let prod_speed = self.debug_tools.ai_doctrine.prod_speed;
        let allow_bulldoze = self.debug_tools.ai_doctrine.build_mode.allows_clutter_bulldoze();
        let rate_dirty = std::mem::take(&mut self.debug_tools.dynamic_ai_prod_rate_dirty);
        for &ai_id in helpers
            .iter()
            .chain(warlords.iter())
            .chain(enemy_reinforcements.iter())
        {
            self.refresh_dynamic_ai_enemy_with_live_pos(ai_id, &live_pos, rules);
            let is_hyper = trainer_is_hyper_ai_house(&self.debug_tools, ai_id);
            if let Some(house) = self.houses.get_mut(&ai_id) {
                let country_name = self.interner.resolve(house.house_type_id());
                house.enable_ai_deploy_latches();
                house.enable_scripted_autocreate();
                apply_dynamic_ai_build_time_factor(house, prod_speed, rules, country_name);
                // Always keep dynamic AI in mode 0 (simultaneous base + unit production).
                house.ai_production_mut().set_mode(0);
            }
            if rate_dirty {
                crate::sim::production::refresh_factory_rates_for_house(
                    &self.substrate.entities,
                    &self.interner,
                    &mut self.production,
                    &self.houses,
                    &self.power_states,
                    rules,
                    ai_id,
                );
            }
            if trainer_uses_campaign_quantitative_economy(&self.debug_tools, &self.session, ai_id) {
                // Campaign dynamic AI: deterministic zero-mining quantitative economy.
                // Accumulates exact integer credits from actual elapsed simulation frames
                // at 15 logic ticks/sec with remainder retention, clamped to `balance_cap`,
                // and resets remainder whenever capped or wiped out so income never banks
                // or overshoots.
                const LOGIC_TICKS_PER_SEC: u64 = 15;
                let (credits_per_sec, balance_cap) =
                    prod_speed.campaign_quantitative_income(is_hyper);
                let current_money = crate::sim::credit_income::available_money(&self.houses, ai_id);
                let has_live_base = has_live_base_set.contains(&ai_id);
                let acc = self
                    .debug_tools
                    .campaign_econ_acc
                    .entry(ai_id)
                    .or_insert((frame, 0));
                if !grant_stipend || !has_live_base || current_money >= balance_cap {
                    *acc = (frame, 0);
                } else {
                    let elapsed_frames = frame.saturating_sub(acc.0);
                    let total_num = acc
                        .1
                        .saturating_add(u64::from(elapsed_frames) * (credits_per_sec.max(0) as u64));
                    let whole = (total_num / LOGIC_TICKS_PER_SEC).min(i32::MAX as u64) as i32;
                    let rem = total_num % LOGIC_TICKS_PER_SEC;
                    let headroom = balance_cap.saturating_sub(current_money).max(0);
                    let grant = whole.min(headroom);
                    if grant > 0 {
                        crate::sim::credit_income::add_credits(&mut self.houses, ai_id, grant);
                    }
                    let next_rem = if grant >= headroom { 0 } else { rem };
                    *acc = (frame, next_rem);
                }
            } else {
                // Skirmish dynamic AI: preserve native mining + anti-stall stipend.
                let helper_cadence = if helpers.len() > 16 { 30 } else { 20 };
                let (mut min_bal, mut grant_amt, mut every_frames) =
                    prod_speed.credit_stipend(is_hyper);
                if prod_speed == crate::sim::ai_doctrine::AiProdSpeed::Normal1x
                    && !has_live_harvester_set.contains(&ai_id)
                {
                    min_bal = min_bal.max(10_000);
                    grant_amt = grant_amt.max(6_000);
                    every_frames = every_frames.min(80);
                }
                let stipend_due = every_frames <= helper_cadence
                    || (frame / helper_cadence) % (every_frames / helper_cadence).max(1) == 0;
                if grant_stipend
                    && stipend_due
                    && crate::sim::credit_income::available_money(&self.houses, ai_id) < min_bal
                {
                    crate::sim::credit_income::add_credits(&mut self.houses, ai_id, grant_amt);
                }
            }
            // "Bug级建造" rule-breaking power guarantee: if burst construction ever dips
            // into low power, top up `AuxPower` in Ares rules or force full power in
            // non-Ares rules (where `recalculate_power_for_owner` ignores `aux_power`).
            if prod_speed.auto_power_guarantee() && frame % 30 == 0 {
                if rules.ares_form() {
                    let low_pwr = self
                        .power_states
                        .get(&ai_id)
                        .is_some_and(crate::sim::power_system::PowerState::has_low_power);
                    if low_pwr {
                        self.power_states.house_mut(ai_id).add_aux_power(2_500);
                    }
                } else {
                    self.power_states.house_mut(ai_id).set_debug_full_power(true);
                }
            } else if !rules.ares_form()
                && !prod_speed.auto_power_guarantee()
                && let Some(power) = self.power_states.get_mut(&ai_id)
            {
                power.set_debug_full_power(false);
            }
            // Recover stalled MCVs for BOTH Helper AIs and Warlords (capped at 4/tick for 60fps).
            let needs_deploy = self
                .houses
                .get(&ai_id)
                .is_some_and(|h| h.build_const_order().is_empty());
            if needs_deploy
                && recovered_mcvs < 4
                && let Some((mcv_id, pos, yard_type)) = unpacked_mcvs.remove(&ai_id)
            {
                recovered_mcvs += 1;
                let mut effects = crate::sim::world::FrameEffects::empty();
                let registry = rules.overlay_registry();
                self.trainer_align_mcv_deploy_facing(mcv_id, rules);
                let mut ok = self.deploy_mcv(mcv_id, rules, Some(registry), &mut effects);
                if !ok
                    && let Some(origin) = self
                        .find_clear_helper_deploy_origin(pos, &yard_type, ai_id, rules)
                        .or_else(|| {
                            self.find_clear_helper_deploy_origin(map_mid, &yard_type, ai_id, rules)
                        })
                {
                    let dest = self.helper_mcv_cell_for_origin(origin, Some(&yard_type), rules);
                    // C2: synchronous, instant, telefrag-free, silent ground relocation before MCV deploy!
                    if self.trainer_relocate_ground_unit_silently(mcv_id, dest, rules) {
                        self.trainer_align_mcv_deploy_facing(mcv_id, rules);
                        ok = self.deploy_mcv(mcv_id, rules, Some(registry), &mut effects);
                    }
                }
                if ok
                    && let Some(yard_pos) = self.find_house_yard_cell(ai_id, rules)
                    && let Some(h) = self.houses.get_mut(&ai_id)
                {
                    h.base_plan_mut().anchor_first_node(pack_base_plan_cell(
                        i32::from(yard_pos.0),
                        i32::from(yard_pos.1),
                    ));
                    h.anchor_base_plan(yard_pos);
                }
            }
        }

        if self.debug_tools.campaign_econ_acc.len() > 64 {
            self.debug_tools
                .campaign_econ_acc
                .retain(|hid, _| dynamic_set.contains(hid));
        }

        // Steer living Helper AI factories toward the player's recorded `custom_ai_squad` lineup when active.
        if !helpers.is_empty() && !self.debug_tools.custom_ai_squad.is_empty() {
            self.enqueue_custom_ai_squad_for_helpers(&helpers, rules);
        }

        // Active Base-Perimeter Auto-Bulldozer (every 60 frames = 4s):
        // Strictly gated on decoupled `AiBuildMode::BugRush` (`allows_clutter_bulldoze()`).
        if frame % 60 == 0 && allow_bulldoze {
            let mut other_dynamic = warlords.clone();
            other_dynamic.extend_from_slice(&enemy_reinforcements);
            self.bulldoze_dynamic_ai_base_clutter(&helpers, &other_dynamic, rules);
        }

        let mut attack_move_orders: Vec<(u64, u16, u16)> = Vec::new();
        let mut move_orders: Vec<(u64, u16, u16)> = Vec::new();
        let mut attack_orders: Vec<(u64, u64)> = Vec::new();
        // Maintain `dynamic_ai_base_linger` timestamps directly here so zombie-staging
        // breakouts stay live even without `evacuate_dynamic_ai_base_deadlocks` running.
        {
            let mut base_cores: std::collections::HashMap<InternedId, (i32, i32, i32, i32, i32, i32)> =
                std::collections::HashMap::with_capacity(dynamic_set.len());
            for &ai_id in helpers
                .iter()
                .chain(warlords.iter())
                .chain(enemy_reinforcements.iter())
            {
                let bounds = if recovered_mcvs > 0 {
                    self.trainer_dynamic_ai_base_bounds_and_dir(ai_id, rules)
                        .map(|(min_x, max_x, min_y, max_y, _, _)| (min_x, max_x, min_y, max_y))
                } else {
                    base_struct_bounds
                        .get(&ai_id)
                        .or_else(|| base_any_bounds.get(&ai_id))
                        .copied()
                };
                if let Some((min_x, max_x, min_y, max_y)) = bounds {
                    let cx = (min_x + max_x) / 2;
                    let cy = (min_y + max_y) / 2;
                    base_cores.insert(ai_id, (min_x - 3, max_x + 3, min_y - 3, max_y + 3, cx, cy));
                }
            }
            let mut live_ground_ids: std::collections::HashSet<u64> =
                std::collections::HashSet::new();
            let mut in_base_units: Vec<(u64, InternedId)> = Vec::new();
            let mut outside_base_ids: Vec<u64> = Vec::new();
            for e in self.substrate.entities.values() {
                if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                    continue;
                }
                let e_owner = e.owner();
                let Some(&(bx0, bx1, by0, by1, cx, cy)) = base_cores.get(&e_owner) else {
                    continue;
                };
                if !matches!(e.category(), EntityCategory::Unit | EntityCategory::Infantry) {
                    continue;
                }
                let id = e.stable_id();
                let preset_opt = dynamic_house_presets.get(&e_owner).copied().flatten();
                if e.is_harvester(self.substrate.miners.get(id))
                    || self.is_general_ai_special_controlled_with_preset(e, preset_opt)
                {
                    continue;
                }
                let Some(obj) = self.interner.object_type(e.type_ref(), rules) else {
                    continue;
                };
                if obj.naval
                    || obj.harvester
                    || obj.jumpjet
                    || obj.considered_aircraft
                    || obj.balloon_hover
                    || obj.movement_zone == crate::rules::locomotor_type::MovementZone::Fly
                    || rules
                        .general
                        .base_unit_types
                        .iter()
                        .any(|bu| obj.id.eq_ignore_ascii_case(bu))
                {
                    continue;
                }
                live_ground_ids.insert(id);
                let ux = i32::from(e.position.rx());
                let uy = i32::from(e.position.ry());
                let dcx = ux - cx;
                let dcy = uy - cy;
                let in_core = (ux >= bx0 && ux <= bx1 && uy >= by0 && uy <= by1)
                    || (dcx * dcx + dcy * dcy <= 10 * 10);
                if in_core {
                    in_base_units.push((id, e_owner));
                } else {
                    outside_base_ids.push(id);
                }
            }
            self.debug_tools
                .dynamic_ai_base_linger
                .retain(|id, _| live_ground_ids.contains(id));
            for id in outside_base_ids {
                self.debug_tools.dynamic_ai_base_linger.remove(&id);
            }
            for &(id, _) in &in_base_units {
                self.debug_tools
                    .dynamic_ai_base_linger
                    .entry(id)
                    .or_insert(frame);
            }

            // Break zombie team staging for Warlord & Enemy Reinforcement units stuck in base.
            // Because `dynamic_ai_base_linger` was just pruned to an exact subset of `in_base_units`,
            // iterating `in_base_units` in original entity order is 100% equivalent to re-scanning
            // the entire EntityStore while eliminating a full O(E) pass!
            if !warlords.is_empty() || !enemy_reinforcements.is_empty() {
                let other_set: std::collections::HashSet<InternedId> = warlords
                    .iter()
                    .chain(enemy_reinforcements.iter())
                    .copied()
                    .collect();
                let linger = &self.debug_tools.dynamic_ai_base_linger;
                let mut nearest_hostile_cache: std::collections::BTreeMap<
                    InternedId,
                    Option<(u16, u16)>,
                > = std::collections::BTreeMap::new();
                let mut zombie_other: Vec<(u64, InternedId)> = Vec::new();
                for (id, uowner) in in_base_units {
                    if !other_set.contains(&uowner) {
                        continue;
                    }
                    let Some(e) = self.substrate.entities.get(id) else {
                        continue;
                    };
                    let plays_cmd = dynamic_plays_commander
                        .get(&uowner)
                        .copied()
                        .unwrap_or(false);
                    let limit = if plays_cmd { 240 } else { 105 };
                    if !linger
                        .get(&id)
                        .is_some_and(|&first| frame.saturating_sub(first) >= limit)
                    {
                        continue;
                    }
                    if plays_cmd
                        && !matches!(
                            e.mission.current().known(),
                            Some(
                                MissionType::Guard
                                    | MissionType::AreaGuard
                                    | MissionType::Move
                            )
                        )
                    {
                        continue;
                    }
                    zombie_other.push((id, uowner));
                }
                for (uid, uowner) in zombie_other {
                    let target_cell = *nearest_hostile_cache
                        .entry(uowner)
                        .or_insert_with(|| self.trainer_nearest_hostile_cell(uowner, rules));
                    if let Some((tx, ty)) = target_cell {
                        attack_move_orders.push((uid, tx, ty));
                    }
                }
            }
        }

        // Always maintain surgical AirStrike decapitation squads even after all helpers
        // have been defeated so expired beacons & squad locks never leak.
        self.tick_air_strike_squads(local_owner, frame, rules);
        if helpers.is_empty() {
            for (id, rx, ry) in attack_move_orders {
                self.detach_dynamic_ai_member(id);
                let _ = self.apply_megamission_command(
                    id,
                    MissionType::AttackMove,
                    None,
                    Some(TargetKind::Cell(rx, ry)),
                    MegaMissionTarget::Null,
                    rules,
                    &mut crate::sim::world::FrameEffects::empty(),
                );
            }
            return;
        }
        let air_strike_locked: std::collections::HashSet<u64> = self
            .debug_tools
            .air_strike_squads
            .values()
            .flat_map(|(_, _, members)| members.iter().copied())
            .collect();

        let map_w = self.session.map_width();
        let map_h = self.session.map_height();
        let active_beacon = self.debug_tools.helper_ai_beacon;
        let mut ground_beacons: Vec<(u16, u16)> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .filter(|b| b.kind == crate::sim::ai_doctrine::AiBeaconKind::GroundAttack)
            .map(|b| (b.cell.0.max(0) as u16, b.cell.1.max(0) as u16))
            .collect();
        if ground_beacons.is_empty()
            && let Some((1, bx, by)) = active_beacon
        {
            ground_beacons.push((bx, by));
        }
        let defend_beacons: Vec<(u16, u16)> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .filter(|b| b.kind == crate::sim::ai_doctrine::AiBeaconKind::DefendRally)
            .map(|b| (b.cell.0.max(0) as u16, b.cell.1.max(0) as u16))
            .collect();
        let has_ground_beacons = !ground_beacons.is_empty();
        let anchor = if let Some(&first_g) = ground_beacons.first() {
            first_g
        } else if let Some(&first_d) = defend_beacons.first() {
            first_d
        } else if let Some((_, bx, by)) = active_beacon {
            (bx, by)
        } else {
            match self.trainer_base_anchor(local_owner) {
                Some(base) => base,
                None => {
                    // Preserve `beacon_retarget_pending` until a usable anchor exists,
                    // while still dispatching independent warlord/reinforcement orders.
                    for (id, rx, ry) in attack_move_orders {
                        self.detach_dynamic_ai_member(id);
                        let _ = self.apply_megamission_command(
                            id,
                            MissionType::AttackMove,
                            None,
                            Some(TargetKind::Cell(rx, ry)),
                            MegaMissionTarget::Null,
                            rules,
                            &mut crate::sim::world::FrameEffects::empty(),
                        );
                    }
                    return;
                }
            }
        };
        let beacon_retarget_now = std::mem::take(&mut self.debug_tools.beacon_retarget_pending);
        let pbx = i32::from(anchor.0);
        let pby = i32::from(anchor.1);

        // Tactical Beacon overrides stance: GroundAttack -> Assault (2), DefendRally -> Defend (1).
        let effective_mode = if has_ground_beacons {
            2
        } else if !defend_beacons.is_empty() {
            1
        } else {
            match active_beacon {
                Some((1, _, _)) => 2,
                Some((2, _, _)) => 1,
                _ => flags.helper_ai_stance,
            }
        };

        let linger_map = &self.debug_tools.dynamic_ai_base_linger;
        let can_override_team = |entity_id: u64, force_beacon: bool| -> bool {
            if force_beacon || self.team_script_vm.team_of(entity_id).is_none() {
                return true;
            }
            // Break zombie team staging if lingering inside base core >= 7s (105 frames).
            linger_map
                .get(&entity_id)
                .is_some_and(|&first| frame.saturating_sub(first) >= 105)
        };

        let doctrine_threshold = {
            let preset = helpers
                .first()
                .and_then(|&h| self.debug_tools.ai_doctrine.doctrine_for_house(&self.houses, h))
                .unwrap_or_else(|| self.debug_tools.ai_doctrine.selected_preset());
            let script = helpers
                .first()
                .map(|&h| self.debug_tools.ai_doctrine.script_for_house(&self.houses, h))
                .unwrap_or(self.debug_tools.ai_doctrine.script_profile);
            usize::from(preset.effective_attack_threshold(script)).clamp(2, 12)
        };
        let sharded_targets = select_sharded_hostile_targets(&enemies, pbx, pby, 8);

        if effective_mode == 0 {
            // Balanced Free-Fight: keep launch responsive (2..=4 units, never stalled waiting for 12),
            // strictly respect AA/AG & ZoneGrid reachability, detach zombie teams so they never get
            // yanked back home, AND handle beacon-clear retargeting cleanly without circling!
            if !enemies.is_empty() {
                let mut zombie_staged: Vec<u64> = Vec::new();
                let mut unattached_idle: Vec<u64> = Vec::new();
                for e in self.substrate.entities.values() {
                    let e_owner = e.owner();
                    if !helpers_set.contains(&e_owner)
                        || !e.lifecycle.object_alive()
                        || e.lifecycle.in_limbo()
                        || e.death.is_dying()
                        || !matches!(
                            e.category(),
                            EntityCategory::Unit | EntityCategory::Infantry | EntityCategory::Aircraft
                        )
                        || e.is_harvester(self.substrate.miners.get(e.stable_id()))
                        || rules
                            .general
                            .base_unit_types
                            .iter()
                            .any(|bu| self.interner.resolve(e.type_ref()).eq_ignore_ascii_case(bu))
                    {
                        continue;
                    }
                    let id = e.stable_id();
                    let preset_opt = dynamic_house_presets.get(&e_owner).copied().flatten();
                    if air_strike_locked.contains(&id)
                        || self.is_general_ai_special_controlled_with_preset(e, preset_opt)
                    {
                        continue;
                    }
                    let commander_led = dynamic_plays_commander
                        .get(&e_owner)
                        .copied()
                        .unwrap_or(false);
                    let linger_limit = if commander_led { 240 } else { 105 };
                    let is_lingering = linger_map
                        .get(&id)
                        .is_some_and(|&first| frame.saturating_sub(first) >= linger_limit);
                    let in_idle_or_circling_move = matches!(
                        e.mission.current().known(),
                        Some(MissionType::Guard | MissionType::AreaGuard | MissionType::Move)
                    );
                    if beacon_retarget_now
                        || (is_lingering
                            && (self.team_script_vm.team_of(id).is_some()
                                || in_idle_or_circling_move))
                    {
                        zombie_staged.push(id);
                    } else if !commander_led
                        && self.team_script_vm.team_of(id).is_none()
                        && matches!(
                            e.mission.current().known(),
                            Some(MissionType::Guard | MissionType::AreaGuard)
                        )
                    {
                        unattached_idle.push(id);
                    }
                }
                let mut pick_profile_cache: std::collections::HashMap<
                    (EntityCategory, InternedId),
                    UnitPickProfile,
                > = std::collections::HashMap::new();
                let zone_grid = self.zone_grid();
                for id in zombie_staged {
                    let Some(e) = self.substrate.entities.get(id) else {
                        continue;
                    };
                    let profile = *pick_profile_cache
                        .entry((e.category(), e.type_ref()))
                        .or_insert_with(|| compute_unit_pick_profile(&self.interner, e, rules));
                    if let Some(t) = pick_compatible_enemy_with_profile(
                        e,
                        profile,
                        &enemies,
                        (pbx, pby),
                        None,
                        zone_grid,
                        map_w,
                        map_h,
                    ) {
                        if t.is_airborne || (t.is_struct && profile.is_siege) {
                            attack_orders.push((id, t.id));
                        } else {
                            attack_move_orders.push((id, t.rx.max(0) as u16, t.ry.max(0) as u16));
                        }
                    } else if !sharded_targets.is_empty() {
                        let t = sharded_targets[(id as usize) % sharded_targets.len()];
                        attack_move_orders.push((id, t.rx.max(0) as u16, t.ry.max(0) as u16));
                    }
                }
                let free_threshold = doctrine_threshold.min(4).max(2);
                if unattached_idle.len() >= free_threshold {
                    for id in unattached_idle {
                        let Some(e) = self.substrate.entities.get(id) else {
                            continue;
                        };
                        let shard_anchor = if !sharded_targets.is_empty() {
                            let s = sharded_targets[(id as usize) % sharded_targets.len()];
                            (s.rx, s.ry)
                        } else {
                            (pbx, pby)
                        };
                        let profile = *pick_profile_cache
                            .entry((e.category(), e.type_ref()))
                            .or_insert_with(|| compute_unit_pick_profile(&self.interner, e, rules));
                        if let Some(t) = pick_compatible_enemy_with_profile(
                            e,
                            profile,
                            &enemies,
                            shard_anchor,
                            None,
                            zone_grid,
                            map_w,
                            map_h,
                        ) {
                            if t.is_airborne || (t.is_struct && profile.is_siege) {
                                attack_orders.push((id, t.id));
                            } else {
                                attack_move_orders.push((
                                    id,
                                    t.rx.max(0) as u16,
                                    t.ry.max(0) as u16,
                                ));
                            }
                        }
                    }
                }
            }
        } else if effective_mode == 1 {
            // Defensive Escort (or Defend Beacon): intercept AA/AG-compatible enemies within 24 cells
            // of anchor, otherwise rally Helper AI combat units across active defend beacons (or anchor).
            for e in self.substrate.entities.values() {
                let id = e.stable_id();
                if air_strike_locked.contains(&id)
                    || self.is_general_ai_special_controlled_unit(id, rules)
                    || !helpers_set.contains(&e.owner())
                    || !e.lifecycle.object_alive()
                    || e.lifecycle.in_limbo()
                    || e.death.is_dying()
                    || !matches!(e.category(), EntityCategory::Unit | EntityCategory::Infantry)
                    || !can_override_team(
                        id,
                        beacon_retarget_now || active_beacon.is_some() || !defend_beacons.is_empty(),
                    )
                    || e.is_harvester(self.substrate.miners.get(id))
                    || rules
                        .general
                        .base_unit_types
                        .iter()
                        .any(|bu| self.interner.resolve(e.type_ref()).eq_ignore_ascii_case(bu))
                {
                    continue;
                }
                if let Some(threat) = pick_compatible_enemy_for_unit(
                    e,
                    &enemies,
                    (pbx, pby),
                    Some(24 * 24),
                    self.zone_grid(),
                    &self.interner,
                    map_w,
                    map_h,
                    rules,
                ) {
                    if beacon_retarget_now
                        || !matches!(e.mission.current().known(), Some(MissionType::Attack))
                    {
                        attack_orders.push((id, threat.id));
                    }
                } else {
                    let rally = if !defend_beacons.is_empty() {
                        defend_beacons[(id as usize) % defend_beacons.len()]
                    } else {
                        anchor
                    };
                    let dx = i32::from(e.position.rx()) - i32::from(rally.0);
                    let dy = i32::from(e.position.ry()) - i32::from(rally.1);
                    if beacon_retarget_now || dx * dx + dy * dy > 16 * 16 {
                        move_orders.push((id, rally.0, rally.1));
                    }
                }
            }
        } else if effective_mode == 2 {
            // All-Out Assault (or Multi-Target GroundAttack Beacons):
            // Push idle Helper AI combat squads, break zombie-staged units (>=7s), AND when beacons
            // change (`beacon_retarget_now`) immediately redirect ALL in-transit combat units so
            // replacing Beacon 1 -> Beacon 2 NEVER causes circling!
            let idle_combat: Vec<u64> = self
                .substrate
                .entities
                .values()
                .filter(|e| {
                    let id = e.stable_id();
                    if air_strike_locked.contains(&id)
                        || self.is_general_ai_special_controlled_unit(id, rules)
                    {
                        return false;
                    }
                    let is_zombie = linger_map
                        .get(&id)
                        .is_some_and(|&first| frame.saturating_sub(first) >= 105);
                    helpers_set.contains(&e.owner())
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                        && matches!(
                            e.category(),
                            EntityCategory::Unit
                                | EntityCategory::Infantry
                                | EntityCategory::Aircraft
                        )
                        && can_override_team(
                            id,
                            beacon_retarget_now || has_ground_beacons || active_beacon.is_some(),
                        )
                        && !e.is_harvester(self.substrate.miners.get(id))
                        && !rules.general.base_unit_types.iter().any(|bu| {
                            self.interner.resolve(e.type_ref()).eq_ignore_ascii_case(bu)
                        })
                        && (beacon_retarget_now
                            || is_zombie
                            || matches!(
                                e.mission.current().known(),
                                Some(MissionType::Guard | MissionType::AreaGuard)
                            ))
                })
                .map(|e| e.stable_id())
                .collect();
            let min_squad = if beacon_retarget_now || has_ground_beacons || active_beacon.is_some()
            {
                1
            } else {
                doctrine_threshold.min(4).max(2)
            };
            if idle_combat.len() >= min_squad {
                if !ground_beacons.is_empty() {
                    // Deterministic Entity-ID sharding across all active GroundAttack beacons
                    // with strict AA/AG & ZoneGrid reachability filtering!
                    for id in idle_combat {
                        let Some(e) = self.substrate.entities.get(id) else {
                            continue;
                        };
                        let (bx, by) = ground_beacons[(id as usize) % ground_beacons.len()];
                        let is_naval = self
                            .interner
                            .object_type(e.type_ref(), rules)
                            .is_some_and(|o| o.naval);
                        if is_naval {
                            let ship_pos = (e.position.rx(), e.position.ry());
                            if let Some((wx, wy)) =
                                self.trainer_naval_water_cell_near(id, ship_pos, (bx, by), 18)
                            {
                                attack_move_orders.push((id, wx, wy));
                            }
                            continue;
                        }
                        if let Some(t) = pick_compatible_enemy_for_unit(
                            e,
                            &enemies,
                            (i32::from(bx), i32::from(by)),
                            Some(12 * 12),
                            self.zone_grid(),
                            &self.interner,
                            map_w,
                            map_h,
                            rules,
                        ) {
                            attack_orders.push((id, t.id));
                        } else {
                            attack_move_orders.push((id, bx, by));
                        }
                    }
                } else if !enemies.is_empty() {
                    for id in idle_combat {
                        let Some(e) = self.substrate.entities.get(id) else {
                            continue;
                        };
                        if let Some(t) = pick_compatible_enemy_for_unit(
                            e,
                            &enemies,
                            (pbx, pby),
                            None,
                            self.zone_grid(),
                            &self.interner,
                            map_w,
                            map_h,
                            rules,
                        ) {
                            if t.is_airborne
                                || (t.is_struct && is_siege_artillery_unit(&self.interner, e, rules))
                            {
                                attack_orders.push((id, t.id));
                            } else {
                                attack_move_orders.push((
                                    id,
                                    t.rx.max(0) as u16,
                                    t.ry.max(0) as u16,
                                ));
                            }
                        } else if !sharded_targets.is_empty() {
                            let t = sharded_targets[(id as usize) % sharded_targets.len()];
                            attack_move_orders.push((id, t.rx.max(0) as u16, t.ry.max(0) as u16));
                        }
                    }
                } else if active_beacon.is_some() {
                    for id in idle_combat {
                        attack_move_orders.push((id, anchor.0, anchor.1));
                    }
                }
            }
        }

        for (id, rx, ry) in attack_move_orders {
            self.detach_dynamic_ai_member(id);
            let _ = self.apply_megamission_command(
                id,
                MissionType::AttackMove,
                None,
                Some(TargetKind::Cell(rx, ry)),
                MegaMissionTarget::Null,
                rules,
                &mut crate::sim::world::FrameEffects::empty(),
            );
        }
        for (id, rx, ry) in move_orders {
            self.detach_dynamic_ai_member(id);
            let _ = self.apply_megamission_command(
                id,
                MissionType::Move,
                None,
                Some(TargetKind::Cell(rx, ry)),
                MegaMissionTarget::Null,
                rules,
                &mut crate::sim::world::FrameEffects::empty(),
            );
        }
        for (id, target_id) in attack_orders {
            self.detach_dynamic_ai_member(id);
            let _ = self.apply_megamission_command(
                id,
                MissionType::Attack,
                Some(TargetKind::Entity(target_id)),
                None,
                MegaMissionTarget::Null,
                rules,
                &mut crate::sim::world::FrameEffects::empty(),
            );
        }
    }

    /// Whether `house` is a dynamic offline trainer AI house (Helper, Warlord, or Enemy Reinforcement).
    pub fn trainer_is_dynamic_ai_house(&self, house: InternedId) -> bool {
        self.debug_tools.context == DebugSessionContext::Offline
            && (self.debug_tools.helper_ai_houses.contains(&house)
                || self.debug_tools.warlord_ai_houses.contains(&house)
                || self
                    .debug_tools
                    .enemy_reinforcement_ai_houses
                    .contains(&house))
    }

    /// Whether `house` is an offline dynamically summoned Campaign AI house using
    /// deterministic zero-mining quantitative economy (at most 1 PROC prerequisite
    /// refinery, 0 harvesters/slaves, exact elapsed-frame quantitative income).
    pub fn trainer_uses_campaign_quantitative_economy(&self, house: InternedId) -> bool {
        trainer_uses_campaign_quantitative_economy(&self.debug_tools, &self.session, house)
    }

    /// Whether `house` is a dynamic AI house whose active preset explicitly disables War Factories
    /// (`factory_caps.war_factory == Some(0)`).
    pub fn trainer_dynamic_ai_war_factory_disabled(
        &self,
        house: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> bool {
        crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(
            &self.debug_tools,
            &self.houses,
            rules,
            house,
        )
        .is_some_and(|p| p.ext.factory_caps.war_factory == Some(0))
    }

    /// Whether `house` is a dynamic offline trainer Allied Helper AI house (`AllyAI_#`).
    pub fn trainer_is_helper_ai_house_id(&self, house: InternedId) -> bool {
        self.debug_tools.context == DebugSessionContext::Offline
            && self.debug_tools.helper_ai_houses.contains(&house)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn register_helper_ai_house_for_test(&mut self, house: InternedId) {
        self.debug_tools.helper_ai_houses.push(house);
        if let Some(h) = self.houses.get_mut(&house) {
            h.mark_paranoid_exempt();
        }
    }

    /// Steer idle Helper AI factories toward the player's recorded `custom_ai_squad` composition.
    fn enqueue_custom_ai_squad_for_helpers(
        &mut self,
        helpers: &[InternedId],
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::rules::object_type::ObjectCategory;
        use crate::sim::production::{CanBuild, ProductionCategory, ProductionSelection, can_build};

        let squad: Vec<(String, u16)> = self
            .debug_tools
            .custom_ai_squad
            .iter()
            .map(|(k, &v)| (k.clone(), v.max(1)))
            .collect();
        if squad.is_empty() {
            return;
        }
        for &helper_id in helpers {
            if self.houses.get(&helper_id).is_none_or(|h| h.is_defeated()) {
                continue;
            }
            let mut live_counts: std::collections::HashMap<String, u32> =
                std::collections::HashMap::new();
            for e in self.substrate.entities.values() {
                if e.owner() == helper_id
                    && e.lifecycle.object_alive()
                    && !e.death.is_dying()
                {
                    let key = self.interner.resolve(e.type_ref()).to_ascii_uppercase();
                    *live_counts.entry(key).or_insert(0) += 1;
                }
            }
            let mut best_per_cat: [Option<(u64, ProductionSelection)>; 4] =
                [None, None, None, None];
            for (type_id, weight) in &squad {
                let Some(obj) = rules.object(type_id) else {
                    continue;
                };
                let (slot, cat) = match obj.category {
                    ObjectCategory::Infantry => (0, ProductionCategory::Infantry),
                    ObjectCategory::Vehicle if obj.naval => (2, ProductionCategory::Ship),
                    ObjectCategory::Vehicle => (1, ProductionCategory::Vehicle),
                    ObjectCategory::Aircraft => (3, ProductionCategory::Aircraft),
                    ObjectCategory::Building => continue,
                };
                let factory = self.production.factories().view(helper_id, cat);
                let idle = factory.is_none_or(|f| f.object.is_none() && f.queue.is_empty());
                if !idle {
                    continue;
                }
                if can_build(
                    &self.substrate.entities,
                    &self.interner,
                    &self.type_tech_levels,
                    &self.production,
                    &self.session,
                    &self.debug_tools,
                    &self.houses,
                    &self.trigger_runtime,
                    &self.ext_modules,
                    rules,
                    helper_id,
                    obj,
                    false,
                    false,
                ) != CanBuild::Yes
                {
                    continue;
                }
                let cost =
                    crate::sim::world::cost_of(&self.interner, &self.houses, helper_id, obj, rules);
                let affordable =
                    crate::sim::credit_income::available_money(&self.houses, helper_id)
                        >= cost.max(1);
                if !affordable {
                    continue;
                }
                let Some(sel) = ProductionSelection::for_type(rules, obj) else {
                    continue;
                };
                let live = u64::from(live_counts.get(&obj.id.to_ascii_uppercase()).copied().unwrap_or(0));
                let ratio_scaled = (live * 1_000) / u64::from(*weight).max(1);
                if best_per_cat[slot]
                    .as_ref()
                    .is_none_or(|(best_r, _)| ratio_scaled < *best_r)
                {
                    best_per_cat[slot] = Some((ratio_scaled, sel));
                }
            }
            for (_, sel) in best_per_cat.into_iter().flatten() {
                let mut effects = crate::sim::world::FrameEffects::empty();
                let _ = crate::sim::production::enqueue_selected(
                    self,
                    rules,
                    helper_id,
                    sel,
                    &mut effects,
                    false,
                );
            }
        }
    }

    /// Active player-placed `GroundAttack` beacons for a dynamic Helper AI house (empty for all
    /// other houses). Used so VERA commander's `lead_navy` cooperates with player attack beacons.
    pub fn helper_ai_ground_beacons(&self, owner: InternedId) -> Vec<(u16, u16)> {
        if self.debug_tools.context != DebugSessionContext::Offline
            || !self.debug_tools.helper_ai_houses.contains(&owner)
        {
            return Vec::new();
        }
        let mut beacons: Vec<(u16, u16)> = self
            .debug_tools
            .ai_doctrine
            .beacons
            .iter()
            .filter(|b| b.kind == crate::sim::ai_doctrine::AiBeaconKind::GroundAttack)
            .map(|b| (b.cell.0.max(0) as u16, b.cell.1.max(0) as u16))
            .collect();
        if beacons.is_empty()
            && let Some((1, bx, by)) = self.debug_tools.helper_ai_beacon
        {
            beacons.push((bx, by));
        }
        beacons
    }

    /// Find a reachable coastal water cell near `target` in the same `Water` connectivity zone as
    /// `ship_pos`, fanned deterministically across distinct water cells by `ship_id` so ships
    /// attacking a land/island beacon never stack on one cell or drive onto unreachable land.
    fn trainer_naval_water_cell_near(
        &self,
        ship_id: u64,
        ship_pos: (u16, u16),
        target: (u16, u16),
        max_radius: i32,
    ) -> Option<(u16, u16)> {
        use crate::rules::locomotor_type::MovementZone;
        use crate::sim::movement::locomotor::MovementLayer;
        let wm = self.map.zone_grid.as_ref()?.map_for(MovementZone::Water)?;
        let ship_zone = wm.zone_at(ship_pos.0, ship_pos.1, MovementLayer::Ground);
        if ship_zone == 0 {
            return None;
        }
        let map_w = i32::from(self.session.map_width());
        let map_h = i32::from(self.session.map_height());
        let tx = i32::from(target.0);
        let ty = i32::from(target.1);
        let mut coastal: Vec<(u16, u16)> = Vec::new();
        for r in 1..=max_radius {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let cx = tx + dx;
                    let cy = ty + dy;
                    if cx < 1 || cy < 1 || cx + 1 >= map_w || cy + 1 >= map_h {
                        continue;
                    }
                    let (ux, uy) = (cx as u16, cy as u16);
                    if wm.zone_at(ux, uy, MovementLayer::Ground) == ship_zone {
                        // Keep spacing >= 2 cells between picked coastal slots so ships spread out.
                        if coastal.iter().all(|&(ox, oy)| {
                            (i32::from(ox) - cx).abs().max((i32::from(oy) - cy).abs()) >= 2
                        }) {
                            coastal.push((ux, uy));
                            if coastal.len() >= 18 {
                                return Some(coastal[(ship_id as usize) % coastal.len()]);
                            }
                        }
                    }
                }
            }
            if coastal.len() >= 6 {
                break;
            }
        }
        if coastal.is_empty() {
            None
        } else {
            Some(coastal[(ship_id as usize) % coastal.len()])
        }
    }

    /// Nearest hostile structure or unit cell for `ai_house` (used to orient outer rally arcs and push orders).
    fn trainer_nearest_hostile_cell(
        &self,
        ai_house: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<(u16, u16)> {
        let mut bx_sum: i64 = 0;
        let mut by_sum: i64 = 0;
        let mut b_cnt: i64 = 0;
        for e in self.substrate.entities.values() {
            if e.owner() == ai_house
                && e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && !e.death.is_dying()
                && e.category() == crate::map::entities::EntityCategory::Structure
            {
                bx_sum += i64::from(e.position.rx());
                by_sum += i64::from(e.position.ry());
                b_cnt += 1;
            }
        }
        let (cx, cy) = if b_cnt > 0 {
            ((bx_sum / b_cnt) as i32, (by_sum / b_cnt) as i32)
        } else {
            (
                i32::from(self.session.map_width()) / 2,
                i32::from(self.session.map_height()) / 2,
            )
        };
        let mut best_reachable: Option<(i32, u16, u16)> = None;
        let mut best_any: Option<(i32, u16, u16)> = None;
        let zone_grid = self.zone_grid();
        let origin_cell = (cx.max(0) as u16, cy.max(0) as u16);
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || (self.debug_tools.helper_ai_houses.contains(&ai_house)
                    && self.debug_tools.protected_entity_ids.contains(&e.stable_id()))
            {
                continue;
            }
            if e.category() == crate::map::entities::EntityCategory::Aircraft
                || e.cloak().is_some_and(|c| c.is_fully_cloaked())
            {
                continue;
            }
            let eo = e.owner();
            if eo == ai_house || self.house_alliances.is_allied(&self.interner, ai_house, eo) {
                continue;
            }
            if self
                .houses
                .get(&eo)
                .is_some_and(|h| h.is_defeated())
                || self.house_is_passive_or_parent(eo, rules)
            {
                continue;
            }
            if self
                .interner
                .object_type(e.type_ref(), rules)
                .is_some_and(|obj| {
                    obj.bridge_repair_hut
                        || obj.immune
                        || !obj.legal_target
                        || obj.wall
                        || obj.invisible_in_game
                        || obj.insignificant
                })
            {
                continue;
            }
            let ex = i32::from(e.position.rx());
            let ey = i32::from(e.position.ry());
            let dx = ex - cx;
            let dy = ey - cy;
            let penalty = if e.category() == crate::map::entities::EntityCategory::Structure {
                0
            } else {
                100
            };
            let score = dx * dx + dy * dy + penalty;
            let reachable = zone_grid.is_none_or(|zg| {
                zg.can_reach(
                    crate::rules::locomotor_type::MovementZone::Normal,
                    origin_cell,
                    crate::sim::sim_geo::MovementLayer::Ground,
                    (e.position.rx(), e.position.ry()),
                    crate::sim::sim_geo::MovementLayer::Ground,
                )
            });
            if reachable {
                if best_reachable.is_none_or(|(b, _, _)| score < b) {
                    best_reachable = Some((score, e.position.rx(), e.position.ry()));
                }
            } else if best_any.is_none_or(|(b, _, _)| score < b) {
                best_any = Some((score, e.position.rx(), e.position.ry()));
            }
        }
        best_reachable.or(best_any).map(|(_, rx, ry)| (rx, ry))
    }

    /// Compute `(min_x, max_x, min_y, max_y, dir_x, dir_y)` for a dynamic AI house's structure cluster,
    /// with `(dir_x, dir_y)` normalized to face active `GroundAttack` beacons (for Helper AI) or nearest enemy.
    fn trainer_dynamic_ai_base_bounds_and_dir(
        &self,
        ai_house: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<(i32, i32, i32, i32, f32, f32)> {
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        let mut found_struct = false;
        for e in self.substrate.entities.values() {
            if e.owner() == ai_house
                && e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && !e.death.is_dying()
                && e.category() == crate::map::entities::EntityCategory::Structure
            {
                let x = i32::from(e.position.rx());
                let y = i32::from(e.position.ry());
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                found_struct = true;
            }
        }
        if !found_struct {
            for e in self.substrate.entities.values() {
                if e.owner() == ai_house
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                {
                    let x = i32::from(e.position.rx());
                    let y = i32::from(e.position.ry());
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        if min_x > max_x {
            return None;
        }
        let cx = (min_x + max_x) / 2;
        let cy = (min_y + max_y) / 2;
        let is_helper = self.debug_tools.helper_ai_houses.contains(&ai_house);
        let aim = if is_helper {
            self.debug_tools
                .ai_doctrine
                .beacons
                .iter()
                .find(|b| b.kind == crate::sim::ai_doctrine::AiBeaconKind::GroundAttack)
                .map(|b| (b.cell.0.max(0) as u16, b.cell.1.max(0) as u16))
                .or_else(|| {
                    self.debug_tools
                        .helper_ai_beacon
                        .filter(|(m, _, _)| *m == 1)
                        .map(|(_, bx, by)| (bx, by))
                })
                .or_else(|| self.trainer_nearest_hostile_cell(ai_house, rules))
        } else {
            self.trainer_nearest_hostile_cell(ai_house, rules)
        }
        .unwrap_or((
            (self.session.map_width() / 2).max(4),
            (self.session.map_height() / 2).max(4),
        ));
        let vx = (i32::from(aim.0) - cx) as f32;
        let vy = (i32::from(aim.1) - cy) as f32;
        let len = libm::sqrtf(vx * vx + vy * vy);
        let (dx, dy) = if len > 0.5 {
            (vx / len, vy / len)
        } else {
            (1.0, 0.0)
        };
        Some((min_x, max_x, min_y, max_y, dx, dy))
    }

    /// Check whether `(rx, ry)` is genuinely open, passable ground for a unit with `speed_type`
    /// and `movement_zone` (no cliffs, water, walls, bridges, trees, buildings, or unit crowding).
    fn trainer_cell_open_for_ground_unit(
        &self,
        rx: u16,
        ry: u16,
        speed_type: crate::rules::locomotor_type::SpeedType,
        movement_zone: crate::rules::locomotor_type::MovementZone,
        rules: &crate::rules::ruleset::RuleSet,
        reserved: &[(u16, u16)],
    ) -> bool {
        use crate::sim::cell_rect::{
            CellPassabilityArgs, CellRef, cell_passability_map, check_cell_passability,
        };
        use crate::sim::movement::locomotor::MovementLayer;
        let (map_w, map_h) = self
            .map
            .resolved_terrain
            .as_ref()
            .map(|t| (t.width(), t.height()))
            .unwrap_or((self.session.map_width(), self.session.map_height()));
        if rx < 2 || ry < 2 || rx + 2 >= map_w || ry + 2 >= map_h {
            return false;
        }
        if reserved.iter().any(|&(ox, oy)| {
            (i32::from(ox) - i32::from(rx)).abs() <= 1 && (i32::from(oy) - i32::from(ry)).abs() <= 1
        }) {
            return false;
        }
        if !self
            .substrate
            .occupancy
            .is_empty_on_layer(rx, ry, MovementLayer::Ground)
        {
            return false;
        }
        if self.terrain_objects.cell_index().contains_key(&(rx, ry)) {
            return false;
        }
        if let Some(terrain) = self.map.resolved_terrain.as_ref() {
            let Some(cell) = terrain.cell(rx, ry) else {
                return false;
            };
            if let Some(bounds) = self.playfield_bounds()
                && !bounds.contains_height_aware_packed(
                    i32::from(cell.rx),
                    i32::from(cell.ry),
                    cell.level as i8,
                    cell.slope_type,
                )
            {
                return false;
            }
            if cell.bridge_facts.has_structural_bridge() {
                return false;
            }
            if self
                .map
                .overlay_grid
                .as_ref()
                .and_then(|grid| grid.cell(rx, ry).overlay_id)
                .is_some_and(|id| {
                    rules
                        .overlay_registry()
                        .flags(id)
                        .is_none_or(|flags| !flags.tiberium)
                })
            {
                return false;
            }
            let passability = CellPassabilityArgs {
                speed_type,
                ignore_infantry: false,
                ignore_vehicles: false,
                zone: None,
                movement_zone,
                level: None,
                is_bridge: false,
            };
            if !check_cell_passability(
                &CellRef::Real(cell),
                passability,
                &cell_passability_map(
                    &self.substrate.raw_cell_occupation,
                    self.map.zone_grid.as_ref(),
                    self.map.resolved_terrain.as_ref(),
                    self.map.overlay_grid.as_ref(),
                ),
            )
            .admits()
            {
                return false;
            }
        }
        // Reject cells already surrounded by a unit cluster (>= 3 ground units within 1 cell).
        let rxi = i32::from(rx);
        let ryi = i32::from(ry);
        let mut nearby_units = 0usize;
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            let dx = (i32::from(e.position.rx()) - rxi).abs();
            let dy = (i32::from(e.position.ry()) - ryi).abs();
            if e.category() == crate::map::entities::EntityCategory::Structure {
                if dx <= 2 && dy <= 2 {
                    return false;
                }
            } else if dx <= 1 && dy <= 1 {
                nearby_units += 1;
                if nearby_units >= 3 {
                    return false;
                }
            }
        }
        true
    }

    /// Collect live non-wall, visible structure cells owned by other allied (non-passive) houses
    /// so outer rally points swing cleanly around neighboring allied bases instead of rallying inside them.
    fn trainer_allied_structure_cells(
        &self,
        ai_house: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Vec<(i32, i32)> {
        let mut cells = Vec::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.category() != crate::map::entities::EntityCategory::Structure
            {
                continue;
            }
            let owner = e.owner();
            if owner == ai_house
                || !self.house_alliances.is_allied(&self.interner, ai_house, owner)
                || self.house_is_passive_or_parent(owner, rules)
            {
                continue;
            }
            if self
                .interner
                .object_type(e.type_ref(), rules)
                .is_some_and(|bt| bt.invisible_in_game || bt.wall)
            {
                continue;
            }
            cells.push((i32::from(e.position.rx()), i32::from(e.position.ry())));
        }
        cells
    }

    /// Find a genuinely open, passable outer-belt cell (`min_dist..=max_dist` from base center,
    /// strictly outside the structure cluster bounding box) fanned across a wide arc facing the enemy.
    #[allow(clippy::too_many_arguments)]
    fn trainer_find_open_outer_belt_cell(
        &self,
        ai_house: InternedId,
        seed: usize,
        min_dist: i32,
        max_dist: i32,
        speed_type: crate::rules::locomotor_type::SpeedType,
        movement_zone: crate::rules::locomotor_type::MovementZone,
        rules: &crate::rules::ruleset::RuleSet,
        reserved: &[(u16, u16)],
    ) -> Option<(u16, u16)> {
        let (min_x, max_x, min_y, max_y, dir_x, dir_y) =
            self.trainer_dynamic_ai_base_bounds_and_dir(ai_house, rules)?;
        let ally_structs = self.trainer_allied_structure_cells(ai_house, rules);
        let cx = (min_x + max_x) / 2;
        let cy = (min_y + max_y) / 2;
        let base_half = ((max_x - min_x).max(max_y - min_y) / 2).max(4);
        let base_angle = libm::atan2f(dir_y, dir_x);
        // Wide fan arc in degrees: starts with a deterministic lateral fan offset from `seed`
        // so factories / spawned units spread ~4 cells apart across the perimeter instead of stacking,
        // then sweeps wider angles (up to 180°) in case the enemy-facing side is blocked by a cliff!
        const FAN_SLOTS_DEG: [f32; 9] = [0.0, 18.0, -18.0, 36.0, -36.0, 54.0, -54.0, 72.0, -72.0];
        const FALLBACK_DEG: [f32; 7] = [90.0, -90.0, 115.0, -115.0, 145.0, -145.0, 180.0];
        let start_slot = seed % FAN_SLOTS_DEG.len();
        let map_max_dim = i32::from(self.session.map_width().max(self.session.map_height()));
        let (r_start, r_end) = outer_belt_radius_bounds(base_half, min_dist, max_dist, map_max_dim);
        // C2: prefer cells in the same Ground ZoneGrid connectivity zone as the frontline/enemy
        // (avoids isolated cliff plateaus and islands on pass 0; falls back cleanly on pass 1).
        let preferred_zone = self.map.zone_grid.as_ref().and_then(|zg| {
            let zm = zg.map_for(movement_zone)?;
            let aim = self.trainer_nearest_hostile_cell(ai_house, rules)?;
            let z = zm.zone_at(
                aim.0,
                aim.1,
                crate::sim::movement::locomotor::MovementLayer::Ground,
            );
            (z != 0).then_some(z)
        });

        for pass in 0..2 {
            let mut r = r_start;
            while r <= r_end {
                let fan_iter = (0..FAN_SLOTS_DEG.len())
                    .map(|i| FAN_SLOTS_DEG[(start_slot + i) % FAN_SLOTS_DEG.len()])
                    .chain(FALLBACK_DEG.iter().copied());
                for deg in fan_iter {
                    let ang = base_angle + deg.to_radians();
                    let tx = cx + (libm::cosf(ang) * r as f32).round() as i32;
                    let ty = cy + (libm::sinf(ang) * r as f32).round() as i32;
                    // Strictly outside own factory cluster bounding box (padded by 2 cells on pass 0)
                    // and clear of neighboring allied bases (8-cell margin on pass 0).
                    let pad = if pass == 0 { 2 } else { 0 };
                    if tx >= min_x - pad && tx <= max_x + pad && ty >= min_y - pad && ty <= max_y + pad {
                        continue;
                    }
                    if pass == 0
                        && ally_structs
                            .iter()
                            .any(|&(sx, sy)| (tx - sx).abs() <= 8 && (ty - sy).abs() <= 8)
                    {
                        continue;
                    }
                    let (Ok(rx), Ok(ry)) = (u16::try_from(tx), u16::try_from(ty)) else {
                        continue;
                    };
                    if pass == 0
                        && let Some(want_zone) = preferred_zone
                        && let Some(zm) = self
                            .map
                            .zone_grid
                            .as_ref()
                            .and_then(|zg| zg.map_for(movement_zone))
                        && zm.zone_at(
                            rx,
                            ry,
                            crate::sim::movement::locomotor::MovementLayer::Ground,
                        ) != want_zone
                    {
                        continue;
                    }
                    if self.trainer_cell_open_for_ground_unit(
                        rx,
                        ry,
                        speed_type,
                        movement_zone,
                        rules,
                        reserved,
                    ) {
                        return Some((rx, ry));
                    }
                }
                r += 2;
            }
        }
        None
    }

    /// Assign fan-shaped outer rally points (12–18 cells out facing the enemy, ~4 cells apart by
    /// factory index) to every War Factory and Barracks owned by a dynamic/helper AI house.
    pub(crate) fn assign_dynamic_ai_outer_rally_points(
        &mut self,
        _local_owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::rules::object_type::FactoryType;
        use crate::sim::combat::TargetKind;
        if self.debug_tools.context != DebugSessionContext::Offline {
            return;
        }
        let mut dynamic_houses: Vec<InternedId> = self.debug_tools.helper_ai_houses.clone();
        dynamic_houses.extend_from_slice(&self.debug_tools.warlord_ai_houses);
        dynamic_houses.extend_from_slice(&self.debug_tools.enemy_reinforcement_ai_houses);
        if dynamic_houses.is_empty() {
            return;
        }
        let dynamic_set: std::collections::HashSet<InternedId> =
            dynamic_houses.iter().copied().collect();

        // Single O(N) pass: collect base bounds, ground factories, and all structure cells by
        // owner instead of rescanning the entity store O(H * N) times.
        let mut struct_bounds: std::collections::HashMap<InternedId, (i32, i32, i32, i32)> =
            std::collections::HashMap::new();
        let mut any_bounds: std::collections::HashMap<InternedId, (i32, i32, i32, i32)> =
            std::collections::HashMap::new();
        let mut factories_by_house: std::collections::HashMap<
            InternedId,
            Vec<(u64, bool, Option<(u16, u16)>)>,
        > = std::collections::HashMap::new();
        let mut structs_by_owner: std::collections::BTreeMap<InternedId, Vec<(i32, i32)>> =
            std::collections::BTreeMap::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            let eo = e.owner();
            let xi = i32::from(e.position.rx());
            let yi = i32::from(e.position.ry());
            let is_struct = e.category() == crate::map::entities::EntityCategory::Structure;
            if dynamic_set.contains(&eo) {
                let ab = any_bounds.entry(eo).or_insert((xi, xi, yi, yi));
                ab.0 = ab.0.min(xi);
                ab.1 = ab.1.max(xi);
                ab.2 = ab.2.min(yi);
                ab.3 = ab.3.max(yi);
                if is_struct {
                    let sb = struct_bounds.entry(eo).or_insert((xi, xi, yi, yi));
                    sb.0 = sb.0.min(xi);
                    sb.1 = sb.1.max(xi);
                    sb.2 = sb.2.min(yi);
                    sb.3 = sb.3.max(yi);
                    if let Some(obj) = self.interner.object_type(e.type_ref(), rules)
                        && !obj.naval
                    {
                        let is_inf_factory = match obj.factory_type() {
                            Some(FactoryType::UnitType) => Some(false),
                            Some(FactoryType::InfantryType) => Some(true),
                            _ => None,
                        };
                        if let Some(is_inf) = is_inf_factory {
                            factories_by_house.entry(eo).or_default().push((
                                e.stable_id(),
                                is_inf,
                                e.rally_cell(),
                            ));
                        }
                    }
                }
            }
            if is_struct
                && !self.house_is_passive_or_parent(eo, rules)
                && self
                    .interner
                    .object_type(e.type_ref(), rules)
                    .is_none_or(|bt| !(bt.invisible_in_game || bt.wall))
            {
                structs_by_owner.entry(eo).or_default().push((xi, yi));
            }
        }

        for ai_house in dynamic_houses {
            let Some((min_x, max_x, min_y, max_y)) = struct_bounds
                .get(&ai_house)
                .or_else(|| any_bounds.get(&ai_house))
                .copied()
            else {
                continue;
            };
            let cx = (min_x + max_x) / 2;
            let cy = (min_y + max_y) / 2;
            let mut factories = factories_by_house.remove(&ai_house).unwrap_or_default();
            if factories.is_empty() {
                continue;
            }
            factories.sort_by_key(|&(id, _, _)| id);
            let forward_anchor = self.dynamic_ai_forward_defense_anchor(ai_house, rules);
            let mut ally_structs: Vec<(i32, i32)> = Vec::new();
            for (&other_owner, cells) in &structs_by_owner {
                if other_owner != ai_house
                    && self
                        .house_alliances
                        .is_allied(&self.interner, ai_house, other_owner)
                {
                    ally_structs.extend_from_slice(cells);
                }
            }
            let mut reserved: Vec<(u16, u16)> = Vec::new();
            for (idx, (fid, is_inf_factory, current_rally)) in factories.into_iter().enumerate() {
                // Keep rally only if it is outside own factory cluster, clear of allied bases, AND >= 10 cells out
                // (or within 7 cells of `forward_anchor` when `frontline_defense_anchor_types` is active).
                let needs_rally = match current_rally {
                    None => true,
                    Some((rx, ry)) => {
                        let rxi = i32::from(rx);
                        let ryi = i32::from(ry);
                        if let Some((fx, fy)) = forward_anchor {
                            let fdx = rxi - i32::from(fx);
                            let fdy = ryi - i32::from(fy);
                            fdx * fdx + fdy * fdy > 7 * 7
                        } else {
                            let inside_box = rxi >= min_x - 3
                                && rxi <= max_x + 3
                                && ryi >= min_y - 3
                                && ryi <= max_y + 3;
                            let inside_ally = ally_structs
                                .iter()
                                .any(|&(sx, sy)| (rxi - sx).abs() <= 8 && (ryi - sy).abs() <= 8);
                            let dx = rxi - cx;
                            let dy = ryi - cy;
                            inside_box || inside_ally || (dx * dx + dy * dy < 10 * 10)
                        }
                    }
                };
                if !needs_rally {
                    if let Some(c) = current_rally {
                        reserved.push(c);
                    }
                    continue;
                }
                let speed_type = if is_inf_factory {
                    crate::rules::locomotor_type::SpeedType::Foot
                } else {
                    crate::rules::locomotor_type::SpeedType::Track
                };
                let movement_zone = if is_inf_factory {
                    crate::rules::locomotor_type::MovementZone::Infantry
                } else {
                    crate::rules::locomotor_type::MovementZone::Normal
                };
                let chosen_rally = forward_anchor
                    .and_then(|fwd| {
                        self.find_rally_cell_near_forward_anchor(
                            ai_house,
                            fwd,
                            idx,
                            speed_type,
                            movement_zone,
                            rules,
                            &reserved,
                        )
                    })
                    .or_else(|| {
                        self.trainer_find_open_outer_belt_cell(
                            ai_house,
                            idx,
                            12,
                            18,
                            speed_type,
                            movement_zone,
                            rules,
                            &reserved,
                        )
                    });
                if let Some((rx, ry)) = chosen_rally {
                    if let Some(factory) = self.substrate.entities.get_mut(fid) {
                        factory.set_archive_target(Some(TargetKind::Cell(rx, ry)));
                    }
                    reserved.push((rx, ry));
                }
            }
        }
    }

    /// For dynamic/helper AI factories (vehicles AND infantry), determine whether a newly produced
    /// Ensures dynamic AI producers have an outer fan-shaped rally point (12–18 cells out facing
    /// the enemy) upon unit completion, then returns `None` so every vehicle and infantry always
    /// exits naturally through its real factory doorway (never popping out of thin air in open ground).
    pub(crate) fn trainer_outer_belt_exit_cell(
        &mut self,
        producer_owner: InternedId,
        producer_id: u64,
        stable_id: u64,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Option<(u16, u16)> {
        if !self.trainer_is_dynamic_ai_house(producer_owner) {
            return None;
        }
        let (product_type_ref, product_cat) = self
            .substrate
            .entities
            .get(stable_id)
            .map(|e| (e.type_ref(), e.category()))?;
        if !matches!(
            product_cat,
            crate::map::entities::EntityCategory::Unit
                | crate::map::entities::EntityCategory::Infantry
        ) {
            return None;
        }
        let obj = self.interner.object_type(product_type_ref, rules)?;
        if obj.naval
            || obj.harvester
            || obj.jumpjet
            || obj.considered_aircraft
            || obj.balloon_hover
            || obj.movement_zone == crate::rules::locomotor_type::MovementZone::Fly
            || rules
                .general
                .base_unit_types
                .iter()
                .any(|bu| obj.id.eq_ignore_ascii_case(bu))
        {
            return None;
        }
        let speed_type = obj.speed_type;
        let movement_zone = obj.movement_zone;

        // Ensure producer has a fan-shaped outer rally point immediately upon first unit exit.
        let producer_pos = self
            .substrate
            .entities
            .get(producer_id)
            .map(|p| (i32::from(p.position.rx()), i32::from(p.position.ry()), p.rally_cell()));
        if let Some((px, py, rally)) = producer_pos {
            let needs_rally = match rally {
                None => true,
                Some((rx, ry)) => {
                    let dx = i32::from(rx) - px;
                    let dy = i32::from(ry) - py;
                    dx * dx + dy * dy < 10 * 10
                }
            };
            if needs_rally
                && let Some((rrx, rry)) = self.trainer_find_open_outer_belt_cell(
                    producer_owner,
                    producer_id as usize,
                    12,
                    18,
                    speed_type,
                    movement_zone,
                    rules,
                    &[],
                )
                && let Some(prod) = self.substrate.entities.get_mut(producer_id)
            {
                prod.set_archive_target(Some(crate::sim::combat::TargetKind::Cell(rrx, rry)));
            }
        }
        // Always exit through the real War Factory / Barracks doorway instead of spawning in open fields.
        None
    }

    /// Issue an immediate `AttackMove` order for a dynamic AI combat unit toward its sharded
    /// `GroundAttack` beacon (for Helper AI) or nearest enemy base so it rolls out immediately.
    pub(super) fn trainer_resolve_frontline_push_target_for_house(
        &self,
        owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> FrontlinePushTarget {
        if self.debug_tools.helper_ai_houses.contains(&owner) {
            let ground_beacons: Vec<(u16, u16)> = self
                .debug_tools
                .ai_doctrine
                .beacons
                .iter()
                .filter(|b| b.kind == crate::sim::ai_doctrine::AiBeaconKind::GroundAttack)
                .map(|b| (b.cell.0.max(0) as u16, b.cell.1.max(0) as u16))
                .collect();
            if !ground_beacons.is_empty() {
                return FrontlinePushTarget::Beacons(ground_beacons);
            }
            if let Some((1, bx, by)) = self.debug_tools.helper_ai_beacon {
                return FrontlinePushTarget::Fixed((bx, by));
            }
        }
        match self.trainer_nearest_hostile_cell(owner, rules) {
            Some(cell) => FrontlinePushTarget::Fixed(cell),
            None => FrontlinePushTarget::None,
        }
    }

    pub(super) fn trainer_issue_frontline_push_order_with_target(
        &mut self,
        entity_id: u64,
        target: &FrontlinePushTarget,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::sim::combat::TargetKind;
        use crate::sim::command::MegaMissionTarget;
        use crate::sim::mission::MissionType;
        if self.substrate.entities.get(entity_id).is_none() {
            return;
        }
        let target_cell = match target {
            FrontlinePushTarget::None => None,
            FrontlinePushTarget::Fixed(cell) => Some(*cell),
            FrontlinePushTarget::Beacons(beacons) if !beacons.is_empty() => {
                Some(beacons[(entity_id as usize) % beacons.len()])
            }
            FrontlinePushTarget::Beacons(_) => None,
        };
        if let Some((tx, ty)) = target_cell {
            let _ = self.apply_megamission_command(
                entity_id,
                MissionType::AttackMove,
                None,
                Some(TargetKind::Cell(tx, ty)),
                MegaMissionTarget::Null,
                rules,
                &mut crate::sim::world::FrameEffects::empty(),
            );
        }
    }

    pub(crate) fn trainer_issue_frontline_push_order(
        &mut self,
        entity_id: u64,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        let Some(owner) = self.substrate.entities.get(entity_id).map(|e| e.owner()) else {
            return;
        };
        let target = self.trainer_resolve_frontline_push_target_for_house(owner, rules);
        self.trainer_issue_frontline_push_order_with_target(entity_id, &target, rules);
    }

    /// Lightweight Base Deadlock Chrono-Evacuation pass (runs every 5s / 75 frames):
    /// tracks dynamic AI ground combat units (both vehicles AND infantry) lingering inside their
    /// base core; if a unit stays in base > 15s (225 frames) and is boxed in by friendly units
    /// (or > 25s in a cliff-ringed bowl), chrono-evacuates it to an open passable outer-ring cell
    /// facing the enemy (12–22 cells out) and immediately issues `AttackMove` toward the frontline.
    #[allow(dead_code)]
    pub(crate) fn evacuate_dynamic_ai_base_deadlocks(
        &mut self,
        _local_owner: InternedId,
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> usize {
        use crate::map::entities::EntityCategory;
        if self.debug_tools.context != DebugSessionContext::Offline {
            return 0;
        }
        let mut dynamic_houses: Vec<InternedId> = self.debug_tools.helper_ai_houses.clone();
        dynamic_houses.extend_from_slice(&self.debug_tools.warlord_ai_houses);
        dynamic_houses.extend_from_slice(&self.debug_tools.enemy_reinforcement_ai_houses);
        if dynamic_houses.is_empty() {
            self.debug_tools.dynamic_ai_base_linger.clear();
            return 0;
        }

        let mut house_boxes: std::collections::HashMap<InternedId, (i32, i32, i32, i32, i32, i32)> =
            std::collections::HashMap::new();
        for &h in &dynamic_houses {
            if let Some((min_x, max_x, min_y, max_y, _, _)) =
                self.trainer_dynamic_ai_base_bounds_and_dir(h, rules)
            {
                let cx = (min_x + max_x) / 2;
                let cy = (min_y + max_y) / 2;
                house_boxes.insert(h, (min_x - 3, max_x + 3, min_y - 3, max_y + 3, cx, cy));
            }
        }
        if house_boxes.is_empty() {
            return 0;
        }

        // Snapshot live dynamic AI ground combat units (vehicles AND infantry) with positions.
        let mut live_combat: Vec<(
            u64,
            InternedId,
            i32,
            i32,
            bool,
            crate::rules::locomotor_type::SpeedType,
            crate::rules::locomotor_type::MovementZone,
        )> = Vec::new();
        let mut live_ids: std::collections::HashSet<u64> = std::collections::HashSet::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            if !house_boxes.contains_key(&e.owner()) {
                continue;
            }
            let is_inf = match e.category() {
                EntityCategory::Unit => false,
                EntityCategory::Infantry => true,
                _ => continue,
            };
            let id = e.stable_id();
            if e.is_harvester(self.substrate.miners.get(id))
                || self.is_general_ai_special_controlled_unit(id, rules)
            {
                continue;
            }
            let Some(obj) = self.interner.object_type(e.type_ref(), rules) else {
                continue;
            };
            if obj.naval
                || obj.harvester
                || obj.jumpjet
                || obj.considered_aircraft
                || obj.balloon_hover
                || obj.movement_zone == crate::rules::locomotor_type::MovementZone::Fly
                || rules
                    .general
                    .base_unit_types
                    .iter()
                    .any(|bu| obj.id.eq_ignore_ascii_case(bu))
            {
                continue;
            }
            live_ids.insert(id);
            live_combat.push((
                id,
                e.owner(),
                i32::from(e.position.rx()),
                i32::from(e.position.ry()),
                is_inf,
                obj.speed_type,
                obj.movement_zone,
            ));
        }

        // Prune dead/non-combat IDs from linger map.
        self.debug_tools
            .dynamic_ai_base_linger
            .retain(|id, _| live_ids.contains(id));

        // Update linger timestamps and find evacuation candidates (>15s in base + boxed in).
        let mut candidates: Vec<(
            u64,
            InternedId,
            bool,
            crate::rules::locomotor_type::SpeedType,
            crate::rules::locomotor_type::MovementZone,
        )> = Vec::new();
        for &(id, owner, ux, uy, is_inf, speed_type, movement_zone) in &live_combat {
            let Some(&(bx0, bx1, by0, by1, cx, cy)) = house_boxes.get(&owner) else {
                continue;
            };
            let dcx = ux - cx;
            let dcy = uy - cy;
            let in_base_core =
                (ux >= bx0 && ux <= bx1 && uy >= by0 && uy <= by1) || (dcx * dcx + dcy * dcy <= 10 * 10);
            if !in_base_core {
                self.debug_tools.dynamic_ai_base_linger.remove(&id);
                continue;
            }
            let first = *self
                .debug_tools
                .dynamic_ai_base_linger
                .entry(id)
                .or_insert(frame);
            let lingered = frame.saturating_sub(first);
            if lingered < 225 {
                continue;
            }
            // Count friendly ground units within 2 cells (boxed-in check).
            let mut friendly_neighbors = 0usize;
            for &(oid, oowner, ox, oy, _, _, _) in &live_combat {
                if oid != id && oowner == owner && (ox - ux).abs() <= 2 && (oy - uy).abs() <= 2 {
                    friendly_neighbors += 1;
                    if friendly_neighbors >= 2 {
                        break;
                    }
                }
            }
            if friendly_neighbors >= 2 || lingered >= 375 {
                candidates.push((id, owner, is_inf, speed_type, movement_zone));
            }
        }

        let sweep_salt = (frame / 75) as usize;
        let mut reserved: Vec<(u16, u16)> = Vec::new();
        let mut evacuated = 0usize;
        for (idx, (id, owner, _is_inf, speed_type, movement_zone)) in
            candidates.into_iter().take(48).enumerate()
        {
            let Some((rx, ry)) = self.trainer_find_open_outer_belt_cell(
                owner,
                (id as usize).wrapping_add(sweep_salt).wrapping_add(idx),
                12,
                22,
                speed_type,
                movement_zone,
                rules,
                &reserved,
            ) else {
                continue;
            };
            if self.trainer_relocate_ground_unit_silently(id, (rx, ry), rules) {
                reserved.push((rx, ry));
                self.debug_tools.dynamic_ai_base_linger.remove(&id);
                self.trainer_issue_frontline_push_order(id, rules);
                evacuated += 1;
            }
        }
        evacuated
    }

    /// Synchronous, hero-safe, multi-unit ground relocation around `center`:
    /// - Deterministic spiral search around `center` so multiple selected units land on distinct
    ///   passable ground cells without failing or stacking;
    /// - Cleanly releases old `Walk`/`Drive` head/track & raw subcell occupation bits, resets
    ///   `attack_target`, `destination` (`NavCom`), `mega_mission`, and active C4 `Sabotage` state,
    ///   rebuilds a clean idle `LocomotorState::from_object_type` (ZERO `LocomotorKind::Teleport`
    ///   piggyback!), and transitions immediately to `MissionType::Guard`.
    pub(crate) fn trainer_relocate_ground_units_to_cell(
        &mut self,
        unit_ids: &[u64],
        center: (u16, u16),
        rules: &crate::rules::ruleset::RuleSet,
    ) -> usize {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        use crate::sim::movement::PerCellReason;
        use crate::sim::movement::infantry_entry::{EntryQueryMode, InfantryEntryArgs};
        use crate::sim::movement::locomotor::MovementLayer;

        if unit_ids.is_empty() {
            return 0;
        }
        let map_w = self
            .map
            .resolved_terrain
            .as_ref()
            .map_or(self.session.map_width(), |t| t.width())
            .max(1);
        let map_h = self
            .map
            .resolved_terrain
            .as_ref()
            .map_or(self.session.map_height(), |t| t.height())
            .max(1);
        let mut spiral_offsets: Vec<(i32, i32)> = Vec::with_capacity(485);
        spiral_offsets.push((0, 0));
        for r in 1..=10_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) == r {
                        spiral_offsets.push((dx, dy));
                    }
                }
            }
        }
        let mut reserved_cells: std::collections::BTreeSet<(u16, u16)> =
            std::collections::BTreeSet::new();
        let mut moved = 0usize;

        for &id in unit_ids {
            let Some((cat, old_cell, old_coord)) =
                self.substrate.entities.get(id).and_then(|e| {
                    let valid = e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                        && !e.is_warped_out()
                        && !e.is_warping_in()
                        && !e.chrono_warp_latch()
                        && e.passenger_role().transporter().is_none()
                        && matches!(e.category(), EntityCategory::Infantry | EntityCategory::Unit)
                        && !crate::sim::movement::air_movement::is_high_flying(
                            e,
                            self.map.resolved_terrain.as_ref(),
                            Some((rules, &self.interner)),
                        );
                    valid.then(|| {
                        (
                            e.category(),
                            (e.position.rx(), e.position.ry()),
                            crate::sim::movement::ground_pose::object_location(
                                e,
                                self.map.resolved_terrain.as_ref(),
                            ),
                        )
                    })
                })
            else {
                continue;
            };

            let mut chosen_dest: Option<(u16, u16)> = None;
            for &(dx, dy) in &spiral_offsets {
                let cx = i32::from(center.0) + dx;
                let cy = i32::from(center.1) + dy;
                if cx < 0 || cy < 0 || cx >= i32::from(map_w) || cy >= i32::from(map_h) {
                    continue;
                }
                let cand = (cx as u16, cy as u16);
                if reserved_cells.contains(&cand) {
                    continue;
                }
                if self.playfield_bounds().is_some()
                    && !crate::sim::cell_rect::cell_is_in_playfield_height_aware(
                        (cx, cy),
                        self.playfield_bounds(),
                        self.map.resolved_terrain.as_ref(),
                    )
                {
                    continue;
                }
                let has_bridge = self.map.resolved_terrain.as_ref().is_some_and(|t| {
                    t.cell(cand.0, cand.1)
                        .is_some_and(|c| c.bridge_facts.has_structural_bridge())
                });
                let check_layer = if has_bridge {
                    MovementLayer::Bridge
                } else {
                    MovementLayer::Ground
                };
                if cand != old_cell
                    && !self
                        .substrate
                        .occupancy
                        .is_empty_on_layer(cand.0, cand.1, check_layer)
                {
                    continue;
                }
                if self.map.resolved_terrain.is_some()
                    && cand != old_cell
                    && crate::sim::world::mover_can_enter(
                        self.playfield_bounds(),
                        self.object_placement_scope_depth(),
                        &self.substrate.occupancy,
                        &self.substrate.raw_cell_occupation,
                        &self.substrate.entities,
                        &self.substrate.slave_managers,
                        &self.interner,
                        &self.terrain_objects,
                        &self.session,
                        &self.debug_tools,
                        &self.fog,
                        &self.house_alliances,
                        &*self.team_script_vm,
                        &self.houses,
                        self.map.resolved_terrain.as_ref(),
                        self.map.overlay_grid.as_ref(),
                        &self.ares_firestorm,
                        id,
                        (cand.0 as i16, cand.1 as i16),
                        InfantryEntryArgs::REPAIR,
                        EntryQueryMode::CheckLocomotor,
                        rules,
                    )
                    .map_or(true, |rc| rc != 0)
                {
                    continue;
                }
                chosen_dest = Some(cand);
                break;
            }

            let Some(dest) = chosen_dest else {
                continue;
            };
            reserved_cells.insert(dest);

            // 1. Release old Walk/Drive head/track & raw subcell occupation bits and stop motion.
            crate::sim::movement::locomotor_owner::locomotor_mark_all_occupation_bits(
                &mut self.substrate,
                &mut self.lifecycle_test_events,
                &self.map.path_grid,
                &self.map.resolved_terrain,
                id,
                false,
                rules.ares_form(),
            );
            if cat == EntityCategory::Unit && self.map.resolved_terrain.is_some() {
                crate::sim::movement::force_track(
                    self.playfield_bounds(),
                    self.playfield_size_height(),
                    &mut self.substrate,
                    &self.map.path_grid,
                    &self.map.resolved_terrain,
                    &self.map.shared_cell_dummy,
                    self.map.overlay_grid.as_ref(),
                    id,
                    -1,
                    old_coord,
                    rules,
                    None,
                );
            }
            Self::object_raw_receiver_at(
                &mut self.substrate,
                &self.map.path_grid,
                &self.map.resolved_terrain,
                id,
                old_coord,
                false,
                rules.ares_form(),
            );
            let mut effects = crate::sim::world::FrameEffects::empty();
            let _ = self.assign_target_represented(id, None, rules, &mut effects);
            let _ = self.assign_destination_represented(id, None, rules, &mut effects);
            self.ext_modules.motions_mut().end_push(id);
            let _ = self.foot_mark_remove(id, rules, None);

            // 2. Compute clean ground/bridge destination coordinate and reconstruct idle locomotor.
            let mut dest_coord = crate::sim::movement::target_cell_coord(
                dest.0,
                dest.1,
                self.map
                    .resolved_terrain
                    .as_ref()
                    .map(crate::map::resolved_terrain::NativeCellQuery::canonical)
                    .as_ref(),
            );
            let on_bridge = self.map.resolved_terrain.as_ref().is_some_and(|terrain| {
                let cells = crate::map::resolved_terrain::NativeCellQuery::canonical(terrain);
                let cell_id = cells.lookup_world(dest_coord.x, dest_coord.y);
                if cells.flags(cell_id) & 0x100 != 0 {
                    dest_coord.z = crate::sim::movement::ground_pose::deck_surface_z(
                        &cells,
                        cell_id,
                        dest_coord.z,
                    );
                    true
                } else {
                    false
                }
            });
            let frame = self.session.binary_frame();
            self.substrate.entities.resume_foot_occupation(id);
            let obj_opt = self
                .substrate
                .entities
                .get(id)
                .and_then(|e| self.interner.object_type(e.type_ref(), rules))
                .cloned();
            if let Some(entity) = self.substrate.entities.get_mut(id) {
                entity.on_bridge.store(on_bridge);
                entity.set_archive_target(None);
                entity.seldom.mega_mission = Default::default();
                entity
                    .foot_speed
                    .set_speed_fraction(crate::util::fixed_math::SimFixed::ZERO);
                if let Some(ref obj) = obj_opt {
                    let mut fresh_loco =
                        crate::sim::movement::locomotor::LocomotorState::from_object_type(
                            obj, frame,
                        );
                    fresh_loco.store_ground_layer(on_bridge);
                    entity.locomotor = Some(fresh_loco);
                }
            }

            // 3. Place at destination, commit raw occupation & cell mark, and settle on Guard.
            self.foot_set_location_marked(id, dest_coord, rules, None);
            self.set_object_height(id, 0, rules, &mut effects);
            Self::object_raw_receiver_at(
                &mut self.substrate,
                &self.map.path_grid,
                &self.map.resolved_terrain,
                id,
                dest_coord,
                true,
                rules.ares_form(),
            );
            let _ = self.foot_mark_put(id, rules, None);
            let _ = self.per_cell_process(id, PerCellReason::Arrival, rules, None, &mut effects);
            let _ = self.assign_target_represented(id, None, rules, &mut effects);
            let _ = self.assign_destination_represented(id, None, rules, &mut effects);
            if let Some(entity) = self.substrate.entities.get_mut(id) {
                entity.mission.assign_transition(
                    crate::sim::mission::MissionId::from_known(
                        crate::sim::mission::MissionType::Guard,
                    ),
                    frame,
                );
            }
            self.apply_call_follow_ups(rules, &mut effects);
            moved += 1;
        }
        moved
    }

    /// C2: synchronous, instant, telefrag-free, silent ground relocation helper for dynamic AI
    /// deadlock evacuation and stalled-MCV recovery. Replaces `chrono_warp_to_cell` so units never
    /// freeze 60 frames, never telefrag passing friendlies, never wipe `AttackMove`, and land
    /// immediately on the same frame!
    pub(crate) fn trainer_relocate_ground_unit_silently(
        &mut self,
        id: u64,
        dest: (u16, u16),
        rules: &crate::rules::ruleset::RuleSet,
    ) -> bool {
        use crate::sim::movement::PerCellReason;
        use crate::sim::movement::locomotor::MovementLayer;
        if !self
            .substrate
            .occupancy
            .is_empty_on_layer(dest.0, dest.1, MovementLayer::Ground)
        {
            return false;
        }
        let Some(alive_ground) = self.substrate.entities.get(id).map(|e| {
            e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && !e.death.is_dying()
                && matches!(
                    e.category(),
                    crate::map::entities::EntityCategory::Unit
                        | crate::map::entities::EntityCategory::Infantry
                )
        }) else {
            return false;
        };
        if !alive_ground {
            return false;
        }
        let coord = crate::sim::movement::target_cell_coord(
            dest.0,
            dest.1,
            self.map
                .resolved_terrain
                .as_ref()
                .map(crate::map::resolved_terrain::NativeCellQuery::canonical)
                .as_ref(),
        );
        let mut effects = crate::sim::world::FrameEffects::empty();
        let _ = self.foot_mark_remove(id, rules, None);
        self.foot_set_location_marked(id, coord, rules, None);
        self.set_object_height(id, 0, rules, &mut effects);
        let _ = self.foot_mark_put(id, rules, None);
        let _ = self.per_cell_process(id, PerCellReason::Arrival, rules, None, &mut effects);
        true
    }

    /// Auto-Maintain Army Template: counts living player mobile units per type and
    /// queues replacements on idle factories whenever any type drops below its target count.
    fn apply_army_template(
        &mut self,
        owner: InternedId,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::rules::object_type::ObjectCategory;
        use crate::sim::production::{ProductionCategory, ProductionSelection};

        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for e in self.substrate.entities.values() {
            if e.owner() == owner
                && e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && !e.death.is_dying()
                && e.category() != crate::map::entities::EntityCategory::Structure
            {
                *counts.entry(self.interner.resolve(e.type_ref())).or_insert(0) += 1;
            }
        }
        let mut candidates: Vec<(usize, ProductionSelection)> = Vec::new();
        for (type_name, &target) in &self.debug_tools.army_template {
            let alive = counts.get(type_name.as_str()).copied().unwrap_or(0);
            if alive >= target {
                continue;
            }
            let Some(obj) = rules.object(type_name) else {
                continue;
            };
            let (slot, cat) = match obj.category {
                ObjectCategory::Infantry => (0, ProductionCategory::Infantry),
                ObjectCategory::Vehicle if obj.naval => (2, ProductionCategory::Ship),
                ObjectCategory::Vehicle => (1, ProductionCategory::Vehicle),
                ObjectCategory::Aircraft => (3, ProductionCategory::Aircraft),
                ObjectCategory::Building => continue,
            };
            let factory = self.production.factories().view(owner, cat);
            let idle = factory.is_none_or(|f| f.object.is_none() && f.queue.is_empty());
            if idle && let Some(sel) = ProductionSelection::for_type(rules, obj) {
                candidates.push((slot, sel));
            }
        }
        let mut used_cats: [bool; 4] = [false; 4];
        for (slot, sel) in candidates {
            if used_cats[slot] {
                continue;
            }
            let mut effects = crate::sim::world::FrameEffects::empty();
            if crate::sim::production::enqueue_selected(self, rules, owner, sel, &mut effects, false)
                .is_ok()
            {
                used_cats[slot] = true;
            }
        }
    }

    /// Dynamic Battlefield Director: supply crate drops, elite coalition reinforcement waves,
    /// and escalating endless-defense enemy assault waves.
    fn apply_battlefield_director(
        &mut self,
        owner: InternedId,
        flags: CheatFlags,
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        use crate::rules::object_type::ObjectCategory;
        use crate::sim::combat::TargetKind;
        use crate::sim::command::MegaMissionTarget;
        use crate::sim::mission::MissionType;

        // 1. Supply Drop Boons (every 300 frames / 20s).
        if flags.director_crate_drops && frame > 0 && frame % 300 == 0 {
            if (frame / 300) % 2 == 0 {
                crate::sim::credit_income::add_credits(&mut self.houses, owner, 5_000);
                let (entities, interner) =
                    entities_mut_and_interner(&mut self.substrate.entities, &self.interner);
                for e in entities.values_mut() {
                    if e.owner() == owner
                        && e.lifecycle.object_alive()
                        && !e.death.is_dying()
                        && e.category() != EntityCategory::Structure
                        && let Some(obj) = interner.object_type(e.type_ref(), rules)
                    {
                        let heal = (obj.strength / 3).max(20);
                        let next = e.health.current().saturating_add(heal).min(obj.strength);
                        e.health.set(next);
                    }
                }
            } else {
                use crate::sim::combat::veterancy::VeterancyRank;
                use crate::sim::superweapon::invulnerability::{InvulnKind, apply_invulnerability};

                let mut to_promote = Vec::new();
                for e in self.substrate.entities.values_mut() {
                    if e.owner() == owner
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                        && matches!(e.category(), EntityCategory::Unit | EntityCategory::Infantry)
                    {
                        if to_promote.len() < 4 && e.veterancy.rank_kind() != VeterancyRank::Elite {
                            to_promote.push(e.stable_id());
                        }
                        if e.category() == EntityCategory::Unit {
                            apply_invulnerability(e, frame, 90, InvulnKind::IronCurtain);
                        }
                    }
                }
                for id in to_promote {
                    let _ = self.award_experience(id, 2000, rules);
                }
            }
        }

        // Helper: pick a playable combat tank/infantry type from rules.
        let pick_combat_unit = |country_opt: Option<&str>, prefer_vehicle: bool| -> Option<String> {
            let cat = if prefer_vehicle {
                ObjectCategory::Vehicle
            } else {
                ObjectCategory::Infantry
            };
            let country_bit = country_opt.map(|c| rules.country_owner_mask(c));
            for id in rules.type_array_ids(cat) {
                let Some(obj) = rules.object_in_category(cat, id) else {
                    continue;
                };
                if obj.strength < 120
                    || obj.cost < 450
                    || obj.cost > 2200
                    || obj.tech_level < 1
                    || obj.tech_level > 10
                    || (prefer_vehicle && (obj.naval || obj.harvester))
                    || rules
                        .general
                        .base_unit_types
                        .iter()
                        .any(|b| b.eq_ignore_ascii_case(&obj.id))
                {
                    continue;
                }
                if let Some(bit) = country_bit
                    && !crate::sim::ai_buildable::owner_allows(obj, bit, rules)
                {
                    continue;
                }
                return Some(obj.id.clone());
            }
            None
        };

        // 2. Elite Coalition Reinforcement Waves (every 675 frames / 45s).
        if flags.director_ally_waves && frame > 0 && frame % 675 == 0 {
            let drop_cell = self
                .debug_tools
                .helper_ai_beacon
                .map(|(_, bx, by)| (bx, by))
                .or_else(|| self.trainer_base_anchor(owner));
            let country = self
                .houses
                .get(&owner)
                .and_then(|h| h.country())
                .map(|cid| self.interner.resolve(cid).to_owned());
            if let (Some(cell), Some(unit_id)) = (
                drop_cell,
                pick_combat_unit(country.as_deref(), true)
                    .or_else(|| pick_combat_unit(None, true)),
            ) {
                let _ = self.spawn_skirmish_units(owner, &unit_id, 3, Some(cell), rules);
            }
        }

        // 3. Endless Escalating Enemy Tide Waves (every 600 frames / 40s).
        if flags.director_enemy_waves && frame > 0 && frame % 600 == 0 {
            self.debug_tools.director_wave_num =
                self.debug_tools.director_wave_num.saturating_add(1);
            let wave = self.debug_tools.director_wave_num;
            let enemy_owner = self.houses.order().iter().copied().find(|&hid| {
                hid != owner
                    && !self.house_alliances.is_allied(&self.interner, owner, hid)
                    && !self.house_is_passive_or_parent(hid, rules)
                    && self
                        .houses
                        .get(&hid)
                        .is_some_and(|h| !h.is_defeated())
            });
            if let (Some(enemy_id), Some(player_base)) =
                (enemy_owner, self.trainer_base_anchor(owner))
            {
                let map_w = self.session.map_width().max(20);
                let map_h = self.session.map_height().max(20);
                let edge_cell = match wave % 4 {
                    0 => (8, (map_h / 2).max(8)),
                    1 => (map_w.saturating_sub(8), (map_h / 2).max(8)),
                    2 => ((map_w / 2).max(8), 8),
                    _ => ((map_w / 2).max(8), map_h.saturating_sub(8)),
                };
                let enemy_country = self
                    .houses
                    .get(&enemy_id)
                    .and_then(|h| h.country())
                    .map(|cid| self.interner.resolve(cid).to_owned());
                if let Some(unit_id) = pick_combat_unit(enemy_country.as_deref(), true)
                    .or_else(|| pick_combat_unit(None, true))
                {
                    let wave_size: u16 = (2 + wave.min(10)).min(12) as u16;
                    let _ = self.spawn_skirmish_units(
                        enemy_id,
                        &unit_id,
                        wave_size,
                        Some(edge_cell),
                        rules,
                    );
                    // Order newly spawned wave raiders straight toward player's base!
                    let raiders: Vec<u64> = self
                        .substrate
                        .entities
                        .values()
                        .filter(|e| {
                            e.owner() == enemy_id
                                && e.lifecycle.object_alive()
                                && !e.lifecycle.in_limbo()
                                && (i32::from(e.position.rx()) - i32::from(edge_cell.0)).abs() <= 8
                                && (i32::from(e.position.ry()) - i32::from(edge_cell.1)).abs() <= 8
                        })
                        .map(|e| e.stable_id())
                        .collect();
                    for rid in raiders {
                        let _ = self.apply_megamission_command(
                            rid,
                            MissionType::AttackMove,
                            None,
                            Some(TargetKind::Cell(player_base.0, player_base.1)),
                            MegaMissionTarget::Null,
                            rules,
                            &mut crate::sim::world::FrameEffects::empty(),
                        );
                    }
                }
            }
        }
    }

    /// Chrono-warp freshly exited player ground unit clear of the factory door so
    /// high-speed / 0-cooldown builds never jam War Factories or Barracks.
    pub(crate) fn trainer_chrono_exit_unit(
        &mut self,
        owner: InternedId,
        producer_building: u64,
        unit_id: u64,
        rules: &crate::rules::ruleset::RuleSet,
        overlay_registry: Option<&crate::rules::overlay_types::OverlayTypeRegistry>,
        effects: &mut crate::sim::world::FrameEffects<'_>,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        if !debug_flags_for(&self.session, &self.debug_tools, &self.houses, owner)
            .chrono_factory_exit
        {
            return;
        }
        let Some((is_inf, ux, uy)) = self.substrate.entities.get(unit_id).and_then(|e| {
            let is_inf = match e.category() {
                EntityCategory::Infantry => true,
                EntityCategory::Unit => false,
                _ => return None,
            };
            (e.lifecycle.object_alive() && !e.lifecycle.in_limbo()).then_some((
                is_inf,
                e.position.rx(),
                e.position.ry(),
            ))
        }) else {
            return;
        };
        let (fx, fy) = self
            .substrate
            .entities
            .get(producer_building)
            .map_or((ux, uy), |b| (b.position.rx(), b.position.ry()));
        let max_x = self.session.map_width().saturating_sub(3).max(2);
        let max_y = self.session.map_height().saturating_sub(3).max(2);
        let spread = (unit_id % 7) as i16 - 3;
        let dest_x = (fx as i16 + 4 + spread).clamp(2, max_x as i16);
        let dest_y = (fy as i16 + 5).clamp(2, max_y as i16);
        let _ = overlay_registry;
        let _ = effects;
        let _ = is_inf;
        let _ = self.trainer_relocate_ground_units_to_cell(
            &[unit_id],
            (dest_x as u16, dest_y as u16),
            rules,
        );
    }

    /// Bulldoze clearable ruins, Ares rubble, passive civilian ruins, terrain props
    /// (trees/rocks), and non-ore non-bridge overlays under a building footprint
    /// when `build_on_ruins` is active for `owner`.
    pub(crate) fn trainer_clear_ruins_under_footprint(
        &mut self,
        owner: InternedId,
        ty: &crate::rules::object_type::ObjectType,
        origin: (i16, i16),
        rules: &crate::rules::ruleset::RuleSet,
        overlay_registry: Option<&crate::rules::overlay_types::OverlayTypeRegistry>,
        effects: &mut crate::sim::world::FrameEffects<'_>,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        use crate::sim::movement::locomotor::MovementLayer;
        use crate::sim::occupancy::CellObjectMember;

        let is_dynamic_ai = trainer_is_hyper_ai_house(&self.debug_tools, owner);
        if !trainer_build_on_ruins_for(&self.session, &self.debug_tools, &self.houses, owner)
            && !is_dynamic_ai
        {
            return;
        }
        let mut terrain_ids: Vec<u64> = Vec::new();
        let mut rubble_buildings: Vec<u64> = Vec::new();
        let mut clear_overlays: Vec<(u16, u16)> = Vec::new();

        // For dynamic Helper/Warlord AI, also sweep a 2-cell clearance apron around the
        // placed building's bounding box so civilian buildings, trees, rubble, and ore around
        // factory exits are cleared automatically for smooth unit egress!
        let mut sweep_cells: Vec<(i16, i16)> = Vec::new();
        let mut min_dx = i16::MAX;
        let mut max_dx = i16::MIN;
        let mut min_dy = i16::MAX;
        let mut max_dy = i16::MIN;
        for (dx, dy) in ty.foundation.cell_offsets() {
            min_dx = min_dx.min(dx);
            max_dx = max_dx.max(dx);
            min_dy = min_dy.min(dy);
            max_dy = max_dy.max(dy);
            sweep_cells.push((origin.0.wrapping_add(dx), origin.1.wrapping_add(dy)));
        }
        if is_dynamic_ai && min_dx <= max_dx && min_dy <= max_dy {
            for dy in (min_dy - 2)..=(max_dy + 2) {
                for dx in (min_dx - 2)..=(max_dx + 2) {
                    if dx >= min_dx && dx <= max_dx && dy >= min_dy && dy <= max_dy {
                        continue;
                    }
                    sweep_cells.push((origin.0.wrapping_add(dx), origin.1.wrapping_add(dy)));
                }
            }
        }

        for (cx, cy) in sweep_cells {
            if cx < 0 || cy < 0 {
                continue;
            }
            let (rx, ry) = (cx as u16, cy as u16);
            if rx >= self.session.map_width() || ry >= self.session.map_height() {
                continue;
            }
            for member in crate::sim::world::cell_objects(
                &self.substrate.occupancy,
                &self.terrain_objects,
                (rx, ry),
                MovementLayer::Ground,
            ) {
                match member {
                    CellObjectMember::Terrain(tid) => {
                        if !terrain_ids.contains(&tid) {
                            terrain_ids.push(tid);
                        }
                    }
                    CellObjectMember::Entity(eid) => {
                        let protect_tech_oil = self.substrate.entities.get(eid).is_some_and(|e| {
                            let obj = self.interner.object_type(e.type_ref(), rules);
                            if obj.is_some_and(|o| o.bridge_repair_hut) {
                                return true;
                            }
                            if !self.debug_tools.flags.protect_ore_and_tech_oil {
                                return false;
                            }
                            let name = self.interner.resolve(e.type_ref());
                            name.eq_ignore_ascii_case("CAOILD")
                                || name.eq_ignore_ascii_case("CAHOSP")
                                || obj.is_some_and(|o| o.produce_cash_amount > 0 || o.hospital)
                        });
                        if !protect_tech_oil
                            && !self.debug_tools.protected_entity_ids.contains(&eid)
                            && !rubble_buildings.contains(&eid)
                            && is_clearable_ruin_entity_guarded(
                                &self.substrate.entities,
                                &self.interner,
                                &self.houses,
                                Some(&self.trigger_runtime),
                                Some(&self.debug_tools.protected_entity_ids),
                                rules,
                                eid,
                            )
                        {
                            rubble_buildings.push(eid);
                        }
                    }
                }
            }
            if let Some(overlays) = self.map.overlay_grid.as_ref()
                && let Some(overlay_id) = overlays.cell(rx, ry).overlay_id
            {
                let protect_ore = (!is_dynamic_ai || self.debug_tools.flags.protect_ore_and_tech_oil)
                    && overlay_registry.is_some_and(|reg| {
                        reg.tiberium_type_for_overlay(&rules.tiberium_types, overlay_id)
                            .ok()
                            .flatten()
                            .is_some()
                    });
                let is_bridge = crate::sim::build_site::cell_is_protected_bridge_infrastructure(
                    self.map.resolved_terrain.as_ref(),
                    self.map.overlay_grid.as_ref(),
                    &self.substrate.occupancy,
                    &self.substrate.entities,
                    &self.interner,
                    rules,
                    rx,
                    ry,
                );
                if !protect_ore && !is_bridge {
                    clear_overlays.push((rx, ry));
                }
            }
        }

        for tid in terrain_ids {
            let ctx = crate::sim::world::UninitContext::new(rules).with_effects(effects);
            let _ = self.retire_non_entity_object(tid, ctx);
        }
        for eid in rubble_buildings {
            let cat = self.substrate.entities.get(eid).map(|e| e.category());
            if cat == Some(EntityCategory::Structure) {
                let ctx = crate::sim::world::UninitContext::new(rules).with_effects(effects);
                let _ = self.techno_limbo_with_context(eid, ctx);
            } else if cat == Some(EntityCategory::Unit) {
                // Silently remove pure decorative passive civilian cars without triggering
                // death explosions or chain damage.
                let ctx = crate::sim::world::UninitContext::new(rules).with_effects(effects);
                let _ = self.techno_limbo_with_context(eid, ctx);
                let ctx2 = crate::sim::world::UninitContext::new(rules).with_effects(effects);
                self.uninit_with_context(eid, ctx2);
            }
        }
        // Expand any touched `0xEF` (`RUBBLE_OVERLAY_INDEX`) cells to the entire connected
        // destroyed-building rubble footprint (capped at 36 cells) so partial overlaps cleanly
        // bulldoze the whole blackened ruin sprite without dangling artifacts.
        if let Some(overlays) = self.map.overlay_grid.as_ref() {
            let map_w = self.session.map_width();
            let map_h = self.session.map_height();
            let mut queue: std::collections::VecDeque<(u16, u16)> = clear_overlays
                .iter()
                .copied()
                .filter(|&(rx, ry)| {
                    overlays.cell(rx, ry).overlay_id
                        == Some(crate::sim::overlay_grid::RUBBLE_OVERLAY_INDEX)
                })
                .collect();
            let mut seen: std::collections::BTreeSet<(u16, u16)> =
                clear_overlays.iter().copied().collect();
            let mut expanded = 0usize;
            while let Some((cx, cy)) = queue.pop_front() {
                if expanded >= 36 {
                    break;
                }
                for (dx, dy) in [(-1_i32, 0_i32), (1, 0), (0, -1), (0, 1)] {
                    let nx = i32::from(cx) + dx;
                    let ny = i32::from(cy) + dy;
                    if nx < 0 || ny < 0 || nx >= i32::from(map_w) || ny >= i32::from(map_h) {
                        continue;
                    }
                    let ncell = (nx as u16, ny as u16);
                    if seen.contains(&ncell) {
                        continue;
                    }
                    if overlays.cell(ncell.0, ncell.1).overlay_id
                        == Some(crate::sim::overlay_grid::RUBBLE_OVERLAY_INDEX)
                    {
                        seen.insert(ncell);
                        clear_overlays.push(ncell);
                        queue.push_back(ncell);
                        expanded += 1;
                        if expanded >= 36 {
                            break;
                        }
                    }
                }
            }
        }
        if !clear_overlays.is_empty() {
            let reg = overlay_registry.unwrap_or_else(|| rules.overlay_registry());
            let nav_installed = self.map.zone_grid.is_some();
            for (rx, ry) in clear_overlays {
                if let (Some(overlays), Some(terrain)) = (
                    self.map.overlay_grid.as_mut(),
                    self.map.resolved_terrain.as_mut(),
                ) {
                    let _ = overlays.clear_building_placement_fields(terrain, rx, ry);
                    let _ = overlays.clear_overlay(rx, ry);
                    let _ = overlays.recalculate_runtime_cell(terrain, reg, (rx, ry));
                } else if let Some(overlays) = self.map.overlay_grid.as_mut() {
                    let _ = overlays.clear_overlay(rx, ry);
                }
                self.dirty_cells.mark_tactical((rx, ry));
                self.dirty_cells.mark_radar([(rx, ry)]);
                if nav_installed {
                    crate::sim::world::publish_cell_and_assign_orphaned_zone(
                        self.playfield_bounds(),
                        &self.substrate.entities,
                        &self.interner,
                        &mut self.map.zone_grid,
                        &mut self.map.path_grid,
                        &mut self.map.structure_navigation_cells,
                        self.map.resolved_terrain.as_ref(),
                        self.map.bridge_state.as_ref(),
                        self.map.overlay_grid.as_ref(),
                        rules,
                        (rx, ry),
                        None,
                    );
                }
            }
        }
    }

    /// Periodic budgeted auto-bulldozer for dynamic Helper/Warlord AI bases:
    /// clears blocking civilian/neutral clutter buildings (protecting capturable tech structures,
    /// bridge repair huts, and garrisoned buildings), trees/rocks, rubble, and nearby ore around
    /// each dynamic AI's base center so dense urban maps open up cleanly!
    fn bulldoze_dynamic_ai_base_clutter(
        &mut self,
        helpers: &[InternedId],
        warlords: &[InternedId],
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        use crate::sim::movement::locomotor::MovementLayer;
        use crate::sim::occupancy::CellObjectMember;

        let map_w = i32::from(self.session.map_width());
        let map_h = i32::from(self.session.map_height());
        if map_w == 0 || map_h == 0 {
            return;
        }
        // Collect base anchors (ConYard / base plan center) of living dynamic AIs.
        let mut anchors: Vec<(i32, i32)> = Vec::new();
        for &ai_id in helpers.iter().chain(warlords.iter()) {
            let Some(h) = self.houses.get(&ai_id) else {
                continue;
            };
            let c = match h.base_plan_center() {
                (0, 0) => h.base_origin(),
                c => c,
            };
            if c != (0, 0) {
                anchors.push((i32::from(c.0), i32::from(c.1)));
            }
        }
        if anchors.is_empty() {
            return;
        }

        // Strict per-pulse global budgets so even 100+ AIs stay smooth at 60fps.
        const MAX_STRUCTURES: usize = 24;
        const MAX_TREES: usize = 48;
        const MAX_OVERLAYS: usize = 64;
        const CLUTTER_RADIUS: i32 = 14;
        const ORE_RADIUS: i32 = 10;

        let mut terrain_ids: Vec<u64> = Vec::new();
        let mut clutter_buildings: Vec<u64> = Vec::new();
        let mut clear_overlays: Vec<(u16, u16)> = Vec::new();

        // Rotate starting anchor by frame so all AIs share the per-pulse budget fairly.
        let start = (self.session.binary_frame() as usize / 60) % anchors.len();
        for offset in 0..anchors.len() {
            if clutter_buildings.len() >= MAX_STRUCTURES
                && terrain_ids.len() >= MAX_TREES
                && clear_overlays.len() >= MAX_OVERLAYS
            {
                break;
            }
            let (ax, ay) = anchors[(start + offset) % anchors.len()];
            let x0 = (ax - CLUTTER_RADIUS).max(0);
            let x1 = (ax + CLUTTER_RADIUS).min(map_w - 1);
            let y0 = (ay - CLUTTER_RADIUS).max(0);
            let y1 = (ay + CLUTTER_RADIUS).min(map_h - 1);

            for cy in y0..=y1 {
                for cx in x0..=x1 {
                    let rx = cx as u16;
                    let ry = cy as u16;
                    let dist = (cx - ax).abs().max((cy - ay).abs());

                    if clutter_buildings.len() < MAX_STRUCTURES || terrain_ids.len() < MAX_TREES {
                        for member in crate::sim::world::cell_objects(
                            &self.substrate.occupancy,
                            &self.terrain_objects,
                            (rx, ry),
                            MovementLayer::Ground,
                        ) {
                            match member {
                                CellObjectMember::Terrain(tid) => {
                                    if terrain_ids.len() < MAX_TREES && !terrain_ids.contains(&tid)
                                    {
                                        terrain_ids.push(tid);
                                    }
                                }
                                CellObjectMember::Entity(eid) => {
                                    if clutter_buildings.len() < MAX_STRUCTURES
                                        && !self.debug_tools.protected_entity_ids.contains(&eid)
                                        && !clutter_buildings.contains(&eid)
                                        && is_clearable_ruin_entity_guarded(
                                            &self.substrate.entities,
                                            &self.interner,
                                            &self.houses,
                                            Some(&self.trigger_runtime),
                                            Some(&self.debug_tools.protected_entity_ids),
                                            rules,
                                            eid,
                                        )
                                    {
                                        clutter_buildings.push(eid);
                                    }
                                }
                            }
                        }
                    }

                    if dist <= ORE_RADIUS
                        && clear_overlays.len() < MAX_OVERLAYS
                        && let Some(oid) = self
                            .map
                            .overlay_grid
                            .as_ref()
                            .and_then(|g| g.cell(rx, ry).overlay_id)
                    {
                        let protect_ore = self.debug_tools.flags.protect_ore_and_tech_oil
                            && rules
                                .overlay_registry()
                                .flags(oid)
                                .is_some_and(|f| f.tiberium);
                        let is_bridge = self.map.resolved_terrain.as_ref().is_some_and(|t| {
                            let q = crate::map::resolved_terrain::NativeCellQuery::canonical(t);
                            let c = q.lookup((rx as i16, ry as i16));
                            q.flags(c) & (0x100 | 0x400) != 0
                        });
                        if !protect_ore && !is_bridge && !clear_overlays.contains(&(rx, ry)) {
                            clear_overlays.push((rx, ry));
                        }
                    }
                }
            }
        }

        if !terrain_ids.is_empty() {
            let mut effects = crate::sim::world::FrameEffects::empty();
            for tid in terrain_ids {
                let ctx = crate::sim::world::UninitContext::new(rules).with_effects(&mut effects);
                let _ = self.retire_non_entity_object(tid, ctx);
            }
        }

        if !clutter_buildings.is_empty() {
            let mut effects = crate::sim::world::FrameEffects::empty();
            for eid in clutter_buildings {
                let cat = self.substrate.entities.get(eid).map(|e| e.category());
                if cat == Some(EntityCategory::Structure) {
                    let ctx =
                        crate::sim::world::UninitContext::new(rules).with_effects(&mut effects);
                    let _ = self.techno_limbo_with_context(eid, ctx);
                } else if cat == Some(EntityCategory::Unit) {
                    let ctx =
                        crate::sim::world::UninitContext::new(rules).with_effects(&mut effects);
                    let _ = self.techno_limbo_with_context(eid, ctx);
                    let ctx2 =
                        crate::sim::world::UninitContext::new(rules).with_effects(&mut effects);
                    self.uninit_with_context(eid, ctx2);
                }
            }
        }

        if !clear_overlays.is_empty() {
            let reg = rules.overlay_registry();
            let nav_installed = self.map.zone_grid.is_some();
            for (rx, ry) in clear_overlays {
                if let (Some(overlays), Some(terrain)) = (
                    self.map.overlay_grid.as_mut(),
                    self.map.resolved_terrain.as_mut(),
                ) {
                    let _ = overlays.clear_building_placement_fields(terrain, rx, ry);
                    let _ = overlays.clear_overlay(rx, ry);
                    let _ = overlays.recalculate_runtime_cell(terrain, reg, (rx, ry));
                } else if let Some(overlays) = self.map.overlay_grid.as_mut() {
                    let _ = overlays.clear_overlay(rx, ry);
                }
                self.dirty_cells.mark_tactical((rx, ry));
                self.dirty_cells.mark_radar([(rx, ry)]);
                if nav_installed {
                    crate::sim::world::publish_cell_and_assign_orphaned_zone(
                        self.playfield_bounds(),
                        &self.substrate.entities,
                        &self.interner,
                        &mut self.map.zone_grid,
                        &mut self.map.path_grid,
                        &mut self.map.structure_navigation_cells,
                        self.map.resolved_terrain.as_ref(),
                        self.map.bridge_state.as_ref(),
                        self.map.overlay_grid.as_ref(),
                        rules,
                        (rx, ry),
                        None,
                    );
                }
            }
        }
    }
}

/// Optimize a freshly generated `BasePlan` for dynamic Helper/Warlord AI:
/// 1. Keep Node 0 (ConYard) first and put core economy/power/factory/tech buildings
///    ahead of defenses (capping `-1` defense nodes at 10 instead of 40).
/// 2. Inject multiple offensive Superweapons (4× `NAMISL` Nuke Silos for Soviet,
///    4× `GAWEAT` Weather Controllers for Allied, 4× `YAPPET` Dominators for Side 2, plus dynamic side superweapons, plus 1× secondary SW) right after core
///    tech so every dynamic AI actively constructs & fires multi-nuke barrages!
/// Whether `country_name` / `side_index` has at least one standalone early-tier
/// (`tech_level <= 3`) power plant with `Power > 0` under the active map rules.
/// Campaign maps that zero out normal power plants (`Power=0` / `Power=-5`) return `false`.
pub(crate) fn dynamic_ai_has_positive_early_power_plant(
    rules: &crate::rules::ruleset::RuleSet,
    country_name: &str,
    side_index: i32,
) -> bool {
    let owner_mask = rules.country_owner_mask(country_name);
    let is_positive_early_plant = |idx: i32| -> bool {
        rules.building_type_at(idx).is_some_and(|ty| {
            ty.power > 0
                && ty.tech_level >= 0
                && ty.tech_level <= 3
                && ty.building_upgrade().host().is_none()
                && crate::sim::ai_buildable::owner_allows(ty, owner_mask, rules)
        })
    };
    if rules.ares_form() {
        let candidates = rules.ares_power_plants(country_name, side_index);
        if !candidates.is_empty() {
            return candidates.iter().copied().any(is_positive_early_plant);
        }
    }
    let plants = &rules.general.building_types;
    let side_general: Option<&str> = match side_index {
        0 => plants.gdi_power_plant.as_deref(),
        1 => plants.nod_regular_power.as_deref(),
        2 if !rules.ra2() => plants.third_power_plant.as_deref(),
        _ => None,
    };
    if let Some(name) = side_general
        && let Some(idx) = rules.building_type_index(name)
        && is_positive_early_plant(idx)
    {
        return true;
    }
    rules
        .build_power_types
        .iter()
        .filter_map(|name| rules.building_type_index(name))
        .any(|idx| {
            is_positive_early_plant(idx)
                && rules
                    .building_type_at(idx)
                    .is_some_and(|ty| ty.planned_for_side(side_index))
        })
}

/// Optimize a dynamic AI house's `BasePlan` so it climbs smoothly from T1 -> T2 -> T3
/// (limiting early refineries to <= 2 before Barracks/WarFactory/Radar/BattleLab and deferring
/// base-defense turrets until core tech is up) in BOTH Conservative and BugRush modes!
#[allow(clippy::too_many_arguments)]
pub(crate) fn optimize_dynamic_base_plan_tech_climb(
    plan: &mut crate::sim::base_plan::BasePlanState,
    rules: &crate::rules::ruleset::RuleSet,
    type_tech_levels: &crate::sim::world::TypeTechLevels,
    house_tech_level: i32,
    country_name: &str,
    side_index: i32,
    allow_superweapons: bool,
    aggressive_sw_spam: bool,
    style: crate::sim::ai_doctrine::AiTacticalStyle,
    campaign_quant_econ: bool,
) {
    let nodes = plan.nodes();
    if nodes.is_empty() {
        return;
    }
    let first = nodes[0].type_or_control;

    // Zero-hardcoding superweapon ranker (`(TechLevel, Cost, RechargeTime)` descending)
    // and reverse `Prerequisite=` + `PowersUpBuilding=` tech-plugin DAG climber.
    let country_masks = crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country_name);
    let ranked_sw = crate::sim::ai_buildable::rank_faction_superweapon_buildings(
        rules,
        |ty| type_tech_levels.get(ty),
        house_tech_level,
        country_masks,
        side_index,
        allow_superweapons,
    );
    let primary_sw = ranked_sw.first().copied();
    let secondary_sw = ranked_sw.get(1).copied();
    // `BuildLimit=` cap per SW type (0 / negative = unlimited, like the native counter).
    let sw_copies = |idx: i32, wanted: usize| -> usize {
        rules
            .building_type_at(idx)
            .map_or(0, |ty| if ty.build_limit > 0 { wanted.min(ty.build_limit as usize) } else { wanted })
    };
    let prioritize_naval =
        style == crate::sim::ai_doctrine::AiTacticalStyle::NavalAirAmphibious;
    let inferred_tech_chain = crate::sim::ai_buildable::infer_reverse_prerequisite_tech_chain(
        rules,
        |ty| type_tech_levels.get(ty),
        house_tech_level,
        country_masks,
        side_index,
        allow_superweapons,
        prioritize_naval,
    );
    let max_plan_defenses = if style == crate::sim::ai_doctrine::AiTacticalStyle::BunkerCrawlArmorPush {
        16
    } else {
        10
    };

    // Split early refineries (>2) and (unless NavalAirAmphibious) naval shipyards out of the
    // front land-tech queue so AI NEVER builds 4 refineries back-to-back or stalls on a Naval
    // Yard before Radar + Battle Lab!
    let mut core_buildings: Vec<i32> = Vec::with_capacity(nodes.len());
    let mut deferred_naval: Vec<i32> = Vec::new();
    let mut deferred_refineries: Vec<i32> = Vec::new();
    let mut deferred_terminal_sw: Vec<i32> = Vec::new();
    let mut defenses: Vec<i32> = Vec::new();
    let mut early_refinery_count: usize = usize::from(
        rules
            .building_type_at(first)
            .is_some_and(|ty| crate::sim::commander_bridge::is_refinery(rules, ty)),
    );

    for node in &nodes[1..] {
        let idx = node.type_or_control;
        if idx == -1 {
            if defenses.len() < max_plan_defenses {
                defenses.push(-1);
            }
        } else if Some(idx) == primary_sw || Some(idx) == secondary_sw {
            // Defer terminal superweapons until AFTER all inferred tech gates & host/plugins!
            if !aggressive_sw_spam && allow_superweapons {
                deferred_terminal_sw.push(idx);
            }
        } else if let Some(ty) = rules.building_type_at(idx) {
            if ty.naval && !prioritize_naval {
                deferred_naval.push(idx);
            } else if crate::sim::commander_bridge::is_refinery(rules, ty) {
                early_refinery_count += 1;
                if early_refinery_count <= 1 {
                    core_buildings.push(idx);
                } else if !campaign_quant_econ {
                    deferred_refineries.push(idx);
                }
            } else {
                core_buildings.push(idx);
            }
        } else {
            core_buildings.push(idx);
        }
    }

    // Inject any missing tech buildings / `PowersUpBuilding=` hosts & plugins discovered
    // by the reverse prerequisite DAG climber in strict topological order (parents/hosts
    // before children/plugins), and repair any inverted plugin-before-host ordering.
    let mut prev_anchor: usize = 0;
    for &tech_idx in &inferred_tech_chain {
        let is_extra_campaign_refinery = campaign_quant_econ
            && early_refinery_count >= 1
            && rules
                .building_type_at(tech_idx)
                .is_some_and(|ty| crate::sim::commander_bridge::is_refinery(rules, ty))
            && !core_buildings.contains(&tech_idx);
        if tech_idx == first
            || is_extra_campaign_refinery
            || deferred_naval.contains(&tech_idx)
            || (deferred_refineries.contains(&tech_idx) && !core_buildings.contains(&tech_idx))
        {
            continue;
        }
        if rules
            .building_type_at(tech_idx)
            .is_some_and(|ty| crate::sim::commander_bridge::is_refinery(rules, ty))
            && !core_buildings.contains(&tech_idx)
        {
            early_refinery_count += 1;
        }
        if let Some(existing_pos) = core_buildings.iter().position(|&x| x == tech_idx) {
            if existing_pos < prev_anchor {
                // Keep topological dependency order when a plugin or child was authored
                // ahead of its `PowersUpBuilding=` host or prerequisite parent.
                let item = core_buildings.remove(existing_pos);
                let insert_at = prev_anchor.min(core_buildings.len());
                core_buildings.insert(insert_at, item);
                prev_anchor = insert_at + 1;
            } else {
                prev_anchor = existing_pos + 1;
            }
        } else {
            let insert_at = prev_anchor.max(core_buildings.len().min(6)).min(core_buildings.len());
            core_buildings.insert(insert_at, tech_idx);
            prev_anchor = insert_at + 1;
        }
    }

    let mut ordered: Vec<i32> = Vec::with_capacity(
        1 + core_buildings.len() + deferred_naval.len() + deferred_refineries.len() + defenses.len() + 8,
    );
    ordered.push(first);
    // Never split before the tech gates: every Radar / `[AI] BuildTech=` / inferred tech
    // prerequisite building and every `PowersUpBuilding=` T3 plug-in must precede superweapons.
    let is_tech_gate = |idx: i32| -> bool {
        inferred_tech_chain.contains(&idx)
            || rules.building_type_at(idx).is_some_and(|ty| {
                ty.radar
                    || rules.is_build_tech(&ty.id)
                    || rules
                        .build_radar_types
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&ty.id))
                    || rules
                        .build_tech_types
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&ty.id))
                    || ty.building_upgrade().host().is_some()
            })
    };
    let last_gate = core_buildings
        .iter()
        .rposition(|&idx| is_tech_gate(idx))
        .map_or(0, |pos| pos + 1);
    let core_split = core_buildings.len().min(9).max(last_gate);
    ordered.extend_from_slice(&core_buildings[..core_split]);

    if aggressive_sw_spam {
        // Bug-level spam: up to 4 primary superweapons, but NEVER beyond `BuildLimit=`.
        let primary_total = primary_sw.map_or(0, |idx| sw_copies(idx, 4));
        let first_wave = primary_total.min(2);
        if allow_superweapons && let Some(sw_idx) = primary_sw {
            for _ in 0..first_wave {
                ordered.push(sw_idx);
            }
        }
        let mid_def = defenses.len().min(4);
        ordered.extend_from_slice(&defenses[..mid_def]);
        let mid_bldg = (core_split + 4).min(core_buildings.len());
        ordered.extend_from_slice(&core_buildings[core_split..mid_bldg]);
        if allow_superweapons {
            if let Some(sw_idx) = primary_sw {
                for _ in first_wave..primary_total {
                    ordered.push(sw_idx);
                }
            }
            if let Some(sec_idx) = secondary_sw
                && sw_copies(sec_idx, 1) > 0
                && !ordered.contains(&sec_idx)
            {
                ordered.push(sec_idx);
            }
        }
        ordered.extend_from_slice(&deferred_refineries);
        ordered.extend_from_slice(&core_buildings[mid_bldg..]);
        ordered.extend_from_slice(&deferred_naval);
        ordered.extend_from_slice(&defenses[mid_def..]);
    } else {
        // Conservative mode: finish core land tech buildings (Power/Ref1-2/Rax/WF/Radar/Lab/Plugins),
        // ensure the faction's primary superweapon is scheduled once after T3 if omitted by `[AI]`,
        // then interleave defenses, extra refineries, and optional naval yards!
        let mid_def = defenses.len().min(3);
        ordered.extend_from_slice(&defenses[..mid_def]);
        ordered.extend_from_slice(&core_buildings[core_split..]);
        if allow_superweapons {
            for &sw_idx in &deferred_terminal_sw {
                let cap = sw_copies(sw_idx, usize::MAX);
                if cap > 0 && ordered.iter().filter(|&&x| x == sw_idx).count() < cap {
                    ordered.push(sw_idx);
                }
            }
            if let Some(sw_idx) = primary_sw
                && sw_copies(sw_idx, 1) > 0
                && !ordered.contains(&sw_idx)
            {
                ordered.push(sw_idx);
            }
        }
        ordered.extend_from_slice(&deferred_refineries);
        ordered.extend_from_slice(&deferred_naval);
        ordered.extend_from_slice(&defenses[mid_def..]);
    }
    plan.rebuild(ordered);
}

#[allow(dead_code)]
fn optimize_dynamic_base_plan(
    plan: &mut crate::sim::base_plan::BasePlanState,
    rules: &crate::rules::ruleset::RuleSet,
    country_name: &str,
    side_index: i32,
    allow_superweapons: bool,
) {
    let default_tech = crate::sim::world::TypeTechLevels::default();
    optimize_dynamic_base_plan_tech_climb(
        plan,
        rules,
        &default_tech,
        10,
        country_name,
        side_index,
        allow_superweapons,
        true,
        crate::sim::ai_doctrine::AiTacticalStyle::InfantryArmorCombined,
        false,
    );
}

/// Scope each Classic Refit's offensive proc to its matching faction/slot unit family
/// using generic `ObjectType` / weapon / warhead / stock category attributes (zero non-vanilla hardcoded IDs).
fn refit_matches_attacker(
    kind: crate::sim::armory::ClassicRefitKind,
    cat: crate::map::entities::EntityCategory,
    type_name: &str,
    rules: &crate::rules::ruleset::RuleSet,
) -> bool {
    use crate::map::entities::EntityCategory;
    use crate::sim::armory::ClassicRefitKind;
    let obj_opt = rules.object(type_name);
    let has_rad_or_artillery = obj_opt.is_some_and(|obj| {
        obj.spawns.is_some()
            || obj.cost >= 1400
            || [obj.primary(), obj.weapon_at(1)]
                .into_iter()
                .flatten()
                .any(|wp_id| {
                    rules.weapon(wp_id).is_some_and(|wp| {
                        wp.rad_level > 0
                            || wp.range_leptons >= 1920
                            || rules
                                .weapon_warhead(wp)
                                .is_some_and(|wh| wh.radiation || wh.nuke_maker)
                    })
                })
    });
    let has_electric_or_emp = obj_opt.is_some_and(|obj| {
        [obj.primary(), obj.weapon_at(1)]
            .into_iter()
            .flatten()
            .any(|wp_id| {
                rules.weapon(wp_id).is_some_and(|wp| {
                    wp.is_electric_bolt
                        || rules.weapon_warhead(wp).is_some_and(|wh| wh.electric_assault)
                })
            })
    });
    let has_laser_or_beam = obj_opt.is_some_and(|obj| {
        [obj.primary(), obj.weapon_at(1)]
            .into_iter()
            .flatten()
            .any(|wp_id| {
                rules
                    .weapon(wp_id)
                    .is_some_and(|wp| wp.is_laser || wp.is_rad_beam || wp.is_mag_beam)
            })
    });
    let has_temporal_or_cryo = obj_opt.is_some_and(|obj| {
        [obj.primary(), obj.weapon_at(1)]
            .into_iter()
            .flatten()
            .any(|wp_id| {
                rules
                    .weapon(wp_id)
                    .and_then(|wp| rules.weapon_warhead(wp))
                    .is_some_and(|wh| wh.temporal)
            })
    });
    match kind {
        ClassicRefitKind::AlliedCryoRefit => {
            cat == EntityCategory::Infantry || cat == EntityCategory::Aircraft || has_temporal_or_cryo
        }
        ClassicRefitKind::AlliedOpticalLaserRefit => {
            cat == EntityCategory::Unit || has_laser_or_beam
        }
        ClassicRefitKind::AlliedRefractiveArmorRefit => {
            matches!(cat, EntityCategory::Unit | EntityCategory::Infantry)
        }
        ClassicRefitKind::SovietNuclearWeaponsRefit => {
            cat == EntityCategory::Aircraft
                || (cat == EntityCategory::Unit && has_rad_or_artillery)
                || (cat == EntityCategory::Infantry
                    && obj_opt.is_some_and(|o| {
                        [o.primary(), o.weapon_at(1)]
                            .into_iter()
                            .flatten()
                            .any(|w| rules.weapon(w).is_some_and(|wp| wp.rad_level > 0))
                    }))
        }
        ClassicRefitKind::SovietBuiltinIronRefit => cat == EntityCategory::Unit,
        ClassicRefitKind::SovietTeslaEmpRefit => {
            cat == EntityCategory::Unit
                || has_electric_or_emp
                || (cat == EntityCategory::Structure
                    && obj_opt.is_some_and(|o| o.is_base_defense && has_electric_or_emp))
        }
        ClassicRefitKind::Side3SlowBeamRefit => cat == EntityCategory::Unit,
        ClassicRefitKind::Side3BioContagionRefit => {
            cat == EntityCategory::Infantry
                || obj_opt.is_some_and(|o| {
                    [o.primary(), o.weapon_at(1)]
                        .into_iter()
                        .flatten()
                        .any(|w| {
                            rules
                                .weapon(w)
                                .and_then(|wp| rules.weapon_warhead(wp))
                                .is_some_and(|wh| wh.mind_control || wh.psychedelic)
                        })
                })
        }
        ClassicRefitKind::Side3EnergySplashRefit => {
            matches!(cat, EntityCategory::Unit | EntityCategory::Aircraft)
                || (cat == EntityCategory::Structure
                    && obj_opt.is_some_and(|o| o.is_base_defense))
        }
        ClassicRefitKind::FourthSideFullAntiMindRefit => true,
        ClassicRefitKind::Side4EmpPulseRefit => cat == EntityCategory::Unit,
        ClassicRefitKind::Side4HeavyDefenseRefit => {
            cat == EntityCategory::Structure
                || cat == EntityCategory::Unit
                || cat == EntityCategory::Aircraft
        }
    }
}

/// Apply `AiProdSpeed` to a dynamically spawned AI house while neutralizing campaign map
/// `BuildTimeBuildingsMult > 1.0` country handicaps (e.g. `1.5`) at `Normal1x` so standard
/// dynamic AIs open at crisp skirmish build speed without altering unit build timings.
pub(crate) fn apply_dynamic_ai_build_time_factor(
    house: &mut crate::sim::house_state::HouseState,
    prod_speed: crate::sim::ai_doctrine::AiProdSpeed,
    rules: &crate::rules::ruleset::RuleSet,
    country_name: &str,
) {
    if prod_speed == crate::sim::ai_doctrine::AiProdSpeed::Normal1x {
        let bldg_mult = f32::from_bits(rules.country_build_time_buildings_mult(country_name).bits());
        if bldg_mult.is_finite() && bldg_mult > 1.01 {
            // Clamp to `<= 2.0` so `Normal1x` never exceeds `Fast2x` speed even on extreme maps.
            let clamped = f64::from(bldg_mult.clamp(1.0, 2.0));
            let counter_factor = (f64::from(1_i32 << 16) / clamped).round() as i64;
            house.set_module_build_time_scoped(Some(counter_factor.max(1)), 1);
            return;
        }
    }
    house.set_module_build_time(prod_speed.build_time_factor());
}

/// Whether `owner` is a dynamically spawned Trainer AI house (`AllyAI_#`, `Warlord_#`, or `EnemyAI_#`).
/// Used so dynamic AI houses can still draw global `ai*.ini` / `aimd.ini` team triggers
/// even inside campaign missions that set `IgnoreGlobalAITriggers=yes`.
pub fn trainer_is_dynamic_ai_house(debug_tools: &DebugTools, owner: InternedId) -> bool {
    debug_tools.context == DebugSessionContext::Offline
        && (debug_tools.helper_ai_houses.contains(&owner)
            || debug_tools.warlord_ai_houses.contains(&owner)
            || debug_tools.enemy_reinforcement_ai_houses.contains(&owner))
}

/// Whether `owner` is an offline dynamically summoned Campaign AI house using
/// deterministic zero-mining quantitative economy (at most 1 PROC prerequisite
/// refinery, 0 harvesters/slaves, exact elapsed-frame quantitative income).
/// Strictly false for Skirmish AIs, native campaign houses, human players, and lockstep/replays.
pub fn trainer_uses_campaign_quantitative_economy(
    debug_tools: &DebugTools,
    session: &crate::sim::scenario_session::ScenarioSession,
    owner: InternedId,
) -> bool {
    session.uses_campaign_world() && trainer_is_dynamic_ai_house(debug_tools, owner)
}

/// Whether `a` and `b` are known offline dynamic-AI allies (helper AIs + human owner,
/// or two enemy reinforcement AIs), preventing allied aircraft from tripping enemy-air AA boost.
pub(crate) fn trainer_houses_are_dynamic_allies(
    debug_tools: &DebugTools,
    a: InternedId,
    b: InternedId,
) -> bool {
    if a == b || debug_tools.context != DebugSessionContext::Offline {
        return a == b;
    }
    let a_allied_group =
        debug_tools.owner == Some(a) || debug_tools.helper_ai_houses.contains(&a);
    let b_allied_group =
        debug_tools.owner == Some(b) || debug_tools.helper_ai_houses.contains(&b);
    if a_allied_group && b_allied_group {
        return true;
    }
    debug_tools.enemy_reinforcement_ai_houses.contains(&a)
        && debug_tools.enemy_reinforcement_ai_houses.contains(&b)
}

/// Total count of registered dynamic offline AI houses (Helper + Warlord + Enemy Reinforcement).
pub fn trainer_dynamic_ai_house_count(debug_tools: &DebugTools) -> usize {
    debug_tools
        .helper_ai_houses
        .len()
        .saturating_add(debug_tools.warlord_ai_houses.len())
        .saturating_add(debug_tools.enemy_reinforcement_ai_houses.len())
}

/// Whether `owner` is a dynamically spawned Allied Helper AI house (`AllyAI_#`).
pub fn trainer_is_helper_ai_house(debug_tools: &DebugTools, owner: InternedId) -> bool {
    debug_tools.context == DebugSessionContext::Offline
        && debug_tools.helper_ai_houses.contains(&owner)
}

/// Whether `entity_id` is currently locked into an active surgical `AirStrike`
/// decapitation squad (offline trainer only). Air-to-air interception and
/// `AirSuperiority` CAP must never hijack such a unit.
pub fn trainer_is_air_strike_squad_member(debug_tools: &DebugTools, entity_id: u64) -> bool {
    debug_tools.context == DebugSessionContext::Offline
        && debug_tools
            .air_strike_squads
            .values()
            .any(|(_, _, members)| members.contains(&entity_id))
}

/// Whether Helper AI superweapon construction/firing is disabled (`sw_ally_rate == 0`).
pub fn trainer_helper_ai_sw_disabled(debug_tools: &DebugTools, owner: InternedId) -> bool {
    debug_tools.context == DebugSessionContext::Offline
        && debug_tools.flags.sw_ally_rate == 0
        && debug_tools.helper_ai_houses.contains(&owner)
}

/// Unified AI superweapon kill-switch (mirrors `superweapon::sw_cooldown_rate_for(..) == Disabled`):
/// `true` when `owner` is a non-human AI house whose faction rate is `0=禁用`
/// (`sw_ally_rate` for Helper AIs / houses allied with the local player, `sw_enemy_rate` for
/// everyone else). Never true for the local human player, nor outside an admitted Offline session.
/// Gate BOTH superweapon building construction (`super_weapon` & `super_weapon2`) AND firing.
pub fn trainer_ai_sw_disabled(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
) -> bool {
    if debug_tools.context != DebugSessionContext::Offline
        || session.execution_topology().is_lockstep()
    {
        return false;
    }
    let flags = debug_tools.flags;
    if flags.sw_ally_rate != 0 && flags.sw_enemy_rate != 0 {
        return false;
    }
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    if house.is_controlled_by_human(session.rule_policy()) {
        return false;
    }
    let player = debug_tools.owner.or_else(|| debug_local_owner(session, houses));
    if player == Some(owner) {
        return false;
    }
    let is_ally = debug_tools.helper_ai_houses.contains(&owner)
        || debug_tools.player_allied_houses.contains(&owner);
    if is_ally {
        flags.sw_ally_rate == 0
    } else {
        flags.sw_enemy_rate == 0
    }
}

/// Armory 2.0 refit movement-speed percentage for `entity_id` at `frame` (`100` = unmodified):
/// `AlliedCryoRefit` stacks 1/2 = `80`/`60`, deep-freeze stack 3 = `25`;
/// `Side3SlowBeamRefit` = `60`. Multiplicative, floored at `10`.
/// Movement code multiplies the foot's final speed by `pct / 100`.
pub fn trainer_refit_speed_pct(debug_tools: &DebugTools, entity_id: u64, frame: u32) -> u32 {
    if debug_tools.context != DebugSessionContext::Offline {
        return 100;
    }
    let mut pct: u32 = 100;
    if let Some(&(stacks, until)) = debug_tools.refit_cryo_stacks.get(&entity_id)
        && frame < until
    {
        pct = pct * match stacks {
            0 => 100,
            1 => 80,
            2 => 60,
            _ => 25,
        } / 100;
    }
    if debug_tools
        .refit_magnetron_until
        .get(&entity_id)
        .is_some_and(|&until| frame < until)
    {
        pct = pct * 60 / 100;
    }
    // Enemy Mutator 2.0 Avenger (`复仇战士`): +10% movement speed per stack (up to 5 stacks),
    // applied dynamically here so `foot_speed.crate_multiplier` stays untouched.
    if debug_tools.commander_profile.enemy_mutations.avenger
        && let Some(&stacks) = debug_tools.enemy_avenger_stacks.get(&entity_id)
        && stacks > 0
    {
        let avenger_pct = 100 + u32::from(stacks.min(5)) * 10;
        pct = pct * avenger_pct / 100;
    }
    pct.max(10)
}

/// `Side4HeavyDefenseRefit` zero blind spot: `true` when an entity is a structure
/// owned by the local player while `Side4HeavyDefenseRefit` is equipped.
pub fn trainer_heavy_defense_ignores_min_range(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
    category: crate::map::entities::EntityCategory,
) -> bool {
    trainer_available(session, debug_tools, houses)
        && debug_tools.offline_sandbox_active()
        && category == crate::map::entities::EntityCategory::Structure
        && debug_tools
            .owner
            .or_else(|| debug_local_owner(session, houses))
            == Some(owner)
        && debug_tools
            .commander_profile
            .armory
            .has_refit(crate::sim::armory::ClassicRefitKind::Side4HeavyDefenseRefit)
}

/// `Side4HeavyDefenseRefit` manual repair override: allows the wrench (`ToggleRepair`) to repair
/// player-owned structures even when rules set `Repairable=no`.
pub fn trainer_heavy_defense_admits_repair(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    entities: &EntityStore,
    _interner: &crate::sim::intern::StringInterner,
    entity_id: u64,
) -> bool {
    let Some(entity) = entities.get(entity_id) else {
        return false;
    };
    if entity.category() != crate::map::entities::EntityCategory::Structure
        || entity.health.current() <= 0
    {
        return false;
    }
    trainer_heavy_defense_ignores_min_range(
        session,
        debug_tools,
        houses,
        entity.owner(),
        entity.category(),
    )
}

/// `FourthSideFullAntiMindRefit`: `true` when units owned by `target_owner` (the local player)
/// are immune to berserk/confusion warheads. Check at warhead application.
pub fn trainer_blocks_berserk(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    target_owner: InternedId,
) -> bool {
    trainer_available(session, debug_tools, houses)
        && debug_tools
            .owner
            .or_else(|| debug_local_owner(session, houses))
            == Some(target_owner)
        && debug_tools
            .commander_profile
            .armory
            .has_refit(crate::sim::armory::ClassicRefitKind::FourthSideFullAntiMindRefit)
}

/// Whether `ignore_build_limit` applies to `owner`.
pub fn trainer_ignore_build_limit(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
) -> bool {
    trainer_available(session, debug_tools, houses)
        && debug_tools.owner == Some(owner)
        && debug_tools.flags.ignore_build_limit
}

/// Whether `owner` is a dynamically spawned Enemy Reinforcement AI house (`EnemyAI_#`).
pub fn trainer_is_enemy_reinforcement_ai_house(debug_tools: &DebugTools, owner: InternedId) -> bool {
    debug_tools.enemy_reinforcement_ai_houses.contains(&owner)
}

/// Overcap Veterancy rank (`3..=5`) recorded for `entity_id`, or `0` if stock (`0..=2`).
pub fn trainer_overcap_rank_for(debug_tools: &DebugTools, entity_id: u64) -> u8 {
    debug_tools
        .overcap_ranks
        .get(&entity_id)
        .copied()
        .map_or(0, |r| r.clamp(3, 5))
}

/// Whether firing should skip ammo consumption for `owner` (`air_no_reload` or `infinite_ammo`).
pub fn trainer_no_ammo_consume(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
) -> bool {
    let flags = debug_flags_for(session, debug_tools, houses, owner);
    flags.air_no_reload || flags.infinite_ammo
}

/// Scale weapon ROF cooldown frames by Overcap Veterancy (`Lv.3=85%, Lv.4=70%, Lv.5=50%`)
/// and player `rof_scale_tenths` (`10=1.0x .. 1=0.1x`), clamped to minimum 1 frame.
pub fn trainer_scale_rof(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
    entity_id: u64,
    mut rof: i32,
) -> i32 {
    if rof <= 0 || !trainer_available(session, debug_tools, houses) {
        return rof;
    }
    let scale_i64 = |val: i32, num: i64, den: i64| -> i32 {
        (i64::from(val) * num / den).clamp(1, i64::from(i32::MAX)) as i32
    };
    let overcap = trainer_overcap_rank_for(debug_tools, entity_id);
    if overcap >= 3 {
        let pct = match overcap {
            3 => 85,
            4 => 70,
            _ => 50,
        };
        rof = scale_i64(rof, pct, 100);
    }
    if debug_tools.owner == Some(owner) {
        let tenths = debug_tools.flags.effective_rof_scale_tenths();
        if tenths < 10 {
            rof = scale_i64(rof, i64::from(tenths), 10);
        }
    }
    // Side 3 Slow Beam Refit debuff: -30% ROF (cooldown * 143 / 100) while active.
    let frame = session.binary_frame();
    if debug_tools
        .refit_magnetron_until
        .get(&entity_id)
        .is_some_and(|&until| frame < until)
    {
        rof = scale_i64(rof, 143, 100).max(rof.saturating_add(1));
    }
    // Enemy Mutator 2.0 Avenger (`复仇战士`): +12% ROF per stack (up to 5 stacks), gated on toggle.
    if debug_tools.commander_profile.enemy_mutations.avenger
        && let Some(&stacks) = debug_tools.enemy_avenger_stacks.get(&entity_id)
        && stacks > 0
    {
        let pct = (100 - i64::from(stacks.min(5)) * 12).max(40);
        rof = scale_i64(rof, pct, 100);
    }
    rof
}

/// Whether `owner` runs in **Brutal Blitz (凶残暴铺)** hyper-expansion mode
/// (11x sprint, 4x hyper-build, 72-cell cross-cliff site finder, auto-bulldoze clutter,
/// 16-20 War Factories, unlimited superweapons).
/// When `flags.helper_ai_normal_mode` is true, Helper AIs switch to **Normal Co-op (正常协战)**
/// (fair vanilla 1x build speed, normal tech/factory caps, normal site rules & economy).
/// Whether `owner` runs in **Bug-Level Hyper-Expansion (`AiBuildMode::BugRush`)**
/// (72-cell cross-cliff site finder, auto-bulldoze clutter, ultra-dense multi-factory).
/// Strictly decoupled from `AiProdSpeed`! When `AiBuildMode::Conservative` is selected,
/// cliff-jumping and clutter bulldozing are disabled cleanly.
pub fn trainer_is_hyper_ai_house(debug_tools: &DebugTools, owner: InternedId) -> bool {
    debug_tools.ai_doctrine.build_mode.allows_cliff_jump()
        && trainer_is_dynamic_ai_house(debug_tools, owner)
}

/// Target side (`0..=3`) of the player's active Tech Preset, if any.
pub fn trainer_commander_preset_side(debug_tools: &DebugTools, player_side: i32) -> Option<u8> {
    debug_tools
        .commander_profile
        .tech
        .preset
        .target_side(player_side)
}

/// Evaluate whether `obj` is admitted for the offline human player via Tech Loadout,
/// Commander Armory branches, or custom attached units.
pub fn trainer_player_tech_grant(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &crate::rules::ruleset::RuleSet,
    owner: InternedId,
    obj: &crate::rules::object_type::ObjectType,
) -> crate::sim::armory::TechGrantKind {
    if !trainer_available(session, debug_tools, houses) || debug_tools.owner != Some(owner) {
        return crate::sim::armory::TechGrantKind::None;
    }
    let Some(house) = houses.get(&owner) else {
        return crate::sim::armory::TechGrantKind::None;
    };
    crate::sim::armory::evaluate_player_tech_grant(
        obj,
        house,
        rules,
        &debug_tools.commander_profile.tech,
        &debug_tools.commander_profile.armory,
    )
}

/// Whether campaign `.map` tech locks (`TechLevel=-1/11`, `BuildLimit=0`, etc.) should be
/// bypassed using the pre-map `BaseTechManifest` snapshot for `owner`.
/// Always enabled for dynamically spawned sandbox AIs so campaign map locks never freeze them
/// after building 1 power plant, while keeping the human player's sidebar vanilla unless opted in.
pub fn trainer_bypass_map_tech_lock(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
) -> bool {
    trainer_available(session, debug_tools, houses)
        && (trainer_is_dynamic_ai_house(debug_tools, owner)
            || (debug_tools.owner == Some(owner)
                && debug_tools.commander_profile.tech.bypass_map_tech_lock))
}

/// Whether the player explicitly opted to ignore building prerequisites for loadout/preset units.
pub fn trainer_ignore_prerequisites(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
) -> bool {
    trainer_available(session, debug_tools, houses)
        && debug_tools.owner == Some(owner)
        && debug_tools.commander_profile.tech.ignore_prerequisites
}

/// Whether `house_id` is passive directly (`MultiplayPassive=yes`) or via a
/// `ParentCountry=` ancestor on its country, `house_type_id`, or house name.
pub(crate) fn house_is_effective_passive(
    houses: &Houses,
    interner: &crate::sim::intern::StringInterner,
    rules: &crate::rules::ruleset::RuleSet,
    house_id: InternedId,
) -> bool {
    houses.get(&house_id).is_some_and(|h| {
        h.multiplay_passive()
            || h.country()
                .is_some_and(|c| rules.country_or_parent_multiplay_passive(interner.resolve(c)))
            || rules.country_or_parent_multiplay_passive(interner.resolve(h.house_type_id()))
            || rules.country_or_parent_multiplay_passive(interner.resolve(h.name()))
    })
}

/// Whether `owner` is a non-passive enemy AI house under Enemy Superweapon Mutation.
pub fn trainer_enemy_sw_mutation_for(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    interner: &crate::sim::intern::StringInterner,
    rules: &crate::rules::ruleset::RuleSet,
    owner: InternedId,
) -> bool {
    trainer_available(session, debug_tools, houses)
        && debug_tools.commander_profile.enemy_mutations.enemy_sw_mutation
        && debug_tools.owner != Some(owner)
        && !debug_tools.helper_ai_houses.contains(&owner)
        && !debug_tools.player_allied_houses.contains(&owner)
        && houses.get(&owner).is_some_and(|h| !h.is_human())
        && !house_is_effective_passive(houses, interner, rules, owner)
}

/// Effective `BuildLimit` for `obj`, restoring pre-map `BaseTechManifest` limits when a
/// campaign `.map` forced `BuildLimit=0` to lock a unit.
pub fn trainer_effective_build_limit(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &crate::rules::ruleset::RuleSet,
    owner: InternedId,
    obj: &crate::rules::object_type::ObjectType,
) -> i32 {
    let raw = obj.build_limit;
    if raw == 0
        && (trainer_bypass_map_tech_lock(session, debug_tools, houses, owner)
            || trainer_player_tech_grant(session, debug_tools, houses, rules, owner, obj)
                != crate::sim::armory::TechGrantKind::None)
    {
        if let Some(base) = rules.base_tech_manifest().get(&obj.id)
            && base.build_limit != 0
        {
            return base.build_limit;
        }
        return i32::MAX;
    }
    raw
}

impl Simulation {
    pub fn trainer_commander_profile(&self) -> &crate::sim::armory::CommanderProfile {
        &self.debug_tools.commander_profile
    }

    pub fn trainer_enemy_summon_portal_count(&self) -> usize {
        self.debug_tools.enemy_summon_portals.len()
    }

    pub fn has_pending_toasts(&self) -> bool {
        !self.debug_tools.pending_toasts.is_empty()
    }

    pub fn trainer_take_pending_toasts(&mut self) -> Vec<String> {
        std::mem::take(&mut self.debug_tools.pending_toasts)
    }

    /// Mutate the persistent Commander Profile (Tech Loadout / Armory / Enemy Mutations),
    /// save to `commander_armory.json`, and immediately refresh the player's sidebar tech tree!
    pub fn trainer_update_commander_profile<F, R>(&mut self, f: F) -> Result<R, DebugToolsError>
    where
        F: FnOnce(&mut crate::sim::armory::CommanderProfile) -> R,
    {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        self.note_revision();
        self.activate_sandbox(owner);
        let out = f(&mut self.debug_tools.commander_profile);
        // D3: when Avenger mutator is turned off, immediately clear lingering stacks!
        if !self.debug_tools.commander_profile.enemy_mutations.avenger {
            self.debug_tools.enemy_avenger_stacks.clear();
        }
        self.houses.request_house_tech_tree_recheck(owner);
        Ok(out)
    }

    /// Credit a player superweapon launch toward Commander Armory achievements.
    pub fn trainer_note_superweapon_fired(&mut self) {
        if !trainer_available(&self.session, &self.debug_tools, &self.houses) {
            return;
        }
        let active_muts = self
            .debug_tools
            .commander_profile
            .enemy_mutations
            .active_count();
        let armory = &mut self.debug_tools.commander_profile.armory;
        armory.stats.total_superweapons_fired =
            armory.stats.total_superweapons_fired.saturating_add(1);
        let newly = armory.evaluate_achievements_with_mutations(active_muts);
        if !newly.is_empty() {
            for title in newly {
                self.debug_tools
                    .pending_toasts
                    .push(format!("★ 军械库成就解锁: {title}"));
            }
        }
    }

    /// Cycle an Armory 2.0 Unit Slot through `[Default, available blueprints in rules...]`,
    /// updating in-memory profile and immediately refreshing the player sidebar tech tree.
    pub fn trainer_cycle_armory_slot(
        &mut self,
        slot_key: &str,
        rules: &crate::rules::ruleset::RuleSet,
    ) -> Result<Option<&'static crate::sim::armory::ArmoryBlueprintDef>, String> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)
            .map_err(|e| e.to_string())?;
        self.note_revision();
        self.activate_sandbox(owner);
        let res = self
            .debug_tools
            .commander_profile
            .armory
            .cycle_slot_blueprint(slot_key, rules)
            .map_err(str::to_owned)?;
        self.houses.request_house_tech_tree_recheck(owner);
        Ok(res)
    }

    /// Explicitly select a blueprint ID (or `None` for stock default) in an Armory 2.0 Unit Slot.
    pub fn trainer_select_armory_slot(
        &mut self,
        slot_key: &str,
        blueprint_id: Option<&str>,
    ) -> Result<Option<&'static crate::sim::armory::ArmoryBlueprintDef>, String> {
        let owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)
            .map_err(|e| e.to_string())?;
        self.note_revision();
        self.activate_sandbox(owner);
        let res = self
            .debug_tools
            .commander_profile
            .armory
            .select_blueprint(slot_key, blueprint_id)
            .map_err(str::to_owned)?;
        self.houses.request_house_tech_tree_recheck(owner);
        Ok(res)
    }

    /// Periodic 1-second tick for:
    /// - Step 2: T3 Superweapon Fallback (`bypass_map_sw_fallback`)
    /// - Step 3: Commander Armory live achievements (T3, production, victory) & Nano-Repair perk
    /// - Step 4: Enemy AI Mutations (Regen, Hyper-Expand, Physical Summon Portals & Rift Waves, Epic Waves)
    fn tick_armory_and_enemy_mutations(
        &mut self,
        owner: InternedId,
        flags: CheatFlags,
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        use crate::rules::object_type::ObjectCategory;
        use crate::sim::armory::{
            discover_faction_portal_elite_pool, discover_faction_summon_portals,
            discover_faction_tower_rush_turrets, house_owns_t3_tech,
            side_fallback_superweapons_for_rules,
        };
        use crate::sim::combat::TargetKind;
        use crate::sim::command::MegaMissionTarget;
        use crate::sim::mission::MissionType;
        use crate::sim::world::FrameEffects;
        use crate::sim::world::PlacementEvidence;

        if flags.invincible {
            self.debug_tools.armory_used_godmode = true;
        }

        let (player_side, player_has_t3) = self
            .houses
            .get(&owner)
            .map(|h| {
                let t3 = house_owns_t3_tech(&self.substrate.entities, &self.interner, rules, h);
                (h.side_index(), t3)
            })
            .unwrap_or((0, false));
        let mut cur_veh: i32 = 0;
        let mut cur_inf: i32 = 0;
        for e in self.substrate.entities.values() {
            if e.owner() == owner && e.lifecycle.object_alive() && !e.death.is_dying() {
                match e.category() {
                    EntityCategory::Unit => cur_veh += 1,
                    EntityCategory::Infantry => cur_inf += 1,
                    _ => {}
                }
            }
        }

        // --- Step 2: T3 Map-Lock Fallback Superweapons (A6: start on normal charge!) ---
        if self.debug_tools.commander_profile.tech.bypass_map_sw_fallback && player_has_t3 {
            let sw_list = side_fallback_superweapons_for_rules(player_side, rules);
            for sw_id in &sw_list {
                if !self.trainer_has_granted_superweapon(sw_id) {
                    let _ = self.trainer_grant_superweapon_charging(sw_id, false, rules);
                }
            }
        }

        // --- Step 3: Commander Armory Achievements & Nano-Repair Perk ---
        let mut armory_dirty = false;
        if player_has_t3 && !self.debug_tools.armory_t3_credited {
            self.debug_tools.armory_t3_credited = true;
            self.debug_tools
                .commander_profile
                .armory
                .stats
                .t3_reached_matches += 1;
            armory_dirty = true;
        }
        if cur_veh > self.debug_tools.armory_last_prod_vehicles {
            let delta = (cur_veh - self.debug_tools.armory_last_prod_vehicles) as u64;
            self.debug_tools
                .commander_profile
                .armory
                .stats
                .total_vehicles_built += delta;
            armory_dirty = true;
        }
        self.debug_tools.armory_last_prod_vehicles = cur_veh;
        if cur_inf > self.debug_tools.armory_last_prod_infantry {
            let delta = (cur_inf - self.debug_tools.armory_last_prod_infantry) as u64;
            self.debug_tools
                .commander_profile
                .armory
                .stats
                .total_infantry_built += delta;
            armory_dirty = true;
        }
        self.debug_tools.armory_last_prod_infantry = cur_inf;

        // Check match victory (at least 1 hostile AI existed and all hostile non-passive AIs defeated).
        if !self.debug_tools.armory_victory_credited && frame > 150 {
            let mut any_enemy = false;
            let mut any_enemy_alive = false;
            for &hid in self.houses.order() {
                if hid == owner
                    || self.house_alliances.is_allied(&self.interner, owner, hid)
                    || self.house_is_passive_or_parent(hid, rules)
                {
                    continue;
                }
                if let Some(h) = self.houses.get(&hid)
                    && !h.multiplay_passive()
                    && !h.is_human()
                {
                    any_enemy = true;
                    if !h.is_defeated() {
                        any_enemy_alive = true;
                    }
                }
            }
            if any_enemy && !any_enemy_alive {
                self.debug_tools.armory_victory_credited = true;
                let stats = &mut self.debug_tools.commander_profile.armory.stats;
                stats.matches_won += 1;
                if !self.debug_tools.armory_used_godmode {
                    stats.matches_won_no_godmode += 1;
                }
                armory_dirty = true;
            }
        }

        if armory_dirty {
            let active_muts = self
                .debug_tools
                .commander_profile
                .enemy_mutations
                .active_count();
            let newly = self
                .debug_tools
                .commander_profile
                .armory
                .evaluate_achievements_with_mutations(active_muts);
            if !newly.is_empty() {
                for title in newly {
                    self.debug_tools
                        .pending_toasts
                        .push(format!("★ 军械库成就解锁: {title}"));
                }
            }
        }

        // Perk: Nano-Repair + Armory 2.0 Allied Refractive Armor regen + Side 4 Heavy Defense repair
        // + Side 4 Anti-Mind Control berserk cleanse + Enemy Mutation: Enemy Regen
        let player_nano = self.debug_tools.commander_profile.armory.perk_nano_repair;
        let player_refractive = self
            .debug_tools
            .commander_profile
            .armory
            .has_refit(crate::sim::armory::ClassicRefitKind::AlliedRefractiveArmorRefit);
        let player_ion_cutter = self
            .debug_tools
            .commander_profile
            .armory
            .has_refit(crate::sim::armory::ClassicRefitKind::Side4HeavyDefenseRefit);
        let player_side4_antimind = self
            .debug_tools
            .commander_profile
            .armory
            .has_refit(crate::sim::armory::ClassicRefitKind::FourthSideFullAntiMindRefit);
        let emut = self.debug_tools.commander_profile.enemy_mutations;
        if player_side4_antimind {
            for e in self.substrate.entities.values_mut() {
                if e.owner() == owner && e.lifecycle.object_alive() && e.berserk.is_active() {
                    e.berserk = Default::default();
                }
            }
        }
        if (player_nano || player_refractive || player_ion_cutter || emut.enemy_regen)
            && frame % 45 == 0
        {
            let mut healed_player_bldg = false;
            let helper_houses = self.debug_tools.helper_ai_houses.clone();
            let (entities, interner) =
                entities_mut_and_interner(&mut self.substrate.entities, &self.interner);
            for e in entities.values_mut() {
                if !e.lifecycle.object_alive()
                    || e.lifecycle.in_limbo()
                    || e.death.is_dying()
                    || e.health.current() <= 0
                {
                    continue;
                }
                let e_owner = e.owner();
                let is_player = e_owner == owner;
                let is_enemy_ai = !is_player
                    && !helper_houses.contains(&e_owner)
                    && self.houses.get(&e_owner).is_some_and(|h| !h.is_human())
                    && !house_is_effective_passive(&self.houses, interner, rules, e_owner);
                let is_ion_fortress = is_player
                    && player_ion_cutter
                    && e.category() == crate::map::entities::EntityCategory::Structure;
                if ((player_nano || player_refractive) && is_player)
                    || is_ion_fortress
                    || (emut.enemy_regen && is_enemy_ai)
                {
                    if let Some(obj) = interner.object_type(e.type_ref(), rules)
                        && e.health.current() < obj.strength
                    {
                        let pct = if is_ion_fortress { 25 } else { 50 };
                        let step = (obj.strength / pct).max(3);
                        let next = e.health.current().saturating_add(step).min(obj.strength);
                        e.health.set(next);
                        if is_player && e.category() == EntityCategory::Structure {
                            healed_player_bldg = true;
                        }
                    }
                }
            }
            if healed_player_bldg {
                Self::invalidate_house_power(&self.houses, &mut self.power_states, owner, true);
            }
        }

        // D3: periodic GC every 300 frames so non-kill removals never leak IDs in refit/avenger/overcap maps.
        if frame > 0 && frame % 300 == 0 {
            let ents = &self.substrate.entities;
            let live_ok = |id: &u64| {
                ents.get(*id)
                    .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying())
            };
            self.debug_tools
                .refit_cryo_stacks
                .retain(|id, &mut (_, until)| until > frame && live_ok(id));
            self.debug_tools
                .refit_laser_shred
                .retain(|id, &mut (_, until)| until > frame && live_ok(id));
            self.debug_tools
                .refit_magnetron_until
                .retain(|id, &mut until| until > frame && live_ok(id));
            self.debug_tools
                .refit_proc_cd
                .retain(|&(id, _), &mut until| until > frame && (id == 0 || live_ok(&id)));
            if emut.avenger {
                self.debug_tools
                    .enemy_avenger_stacks
                    .retain(|id, _| live_ok(id));
            } else {
                self.debug_tools.enemy_avenger_stacks.clear();
            }
            self.debug_tools.overcap_ranks.retain(|id, _| live_ok(id));
            self.debug_tools.overcap_xp.retain(|id, _| live_ok(id));
            self.debug_tools
                .enemy_tower_rush_turrets
                .retain(|id| live_ok(id));
        }

        // Collect living non-passive hostile AI houses for Enemy Mutations.
        if emut.active_count() == 0 {
            return;
        }
        let enemy_houses: Vec<InternedId> = self
            .houses
            .order()
            .iter()
            .copied()
            .filter(|&hid| {
                hid != owner
                    && !self.debug_tools.helper_ai_houses.contains(&hid)
                    && !self.house_alliances.is_allied(&self.interner, owner, hid)
                    && !self.house_is_passive_or_parent(hid, rules)
                    && self.houses.get(&hid).is_some_and(|h| {
                        !h.is_defeated() && !h.is_human() && !h.multiplay_passive()
                    })
            })
            .collect();
        if enemy_houses.is_empty() {
            return;
        }

        // --- Step 4A: Enemy Hyper-Expand Mutation (upgrade sluggish campaign AIs into bosses!) ---
        if emut.enemy_hyper_expand && frame > 0 && frame % 150 == 0 {
            for &eh in &enemy_houses {
                if !self.debug_tools.warlord_ai_houses.contains(&eh) {
                    self.debug_tools.warlord_ai_houses.push(eh);
                }
                if crate::sim::credit_income::available_money(&self.houses, eh) < 25_000 {
                    crate::sim::credit_income::add_credits(&mut self.houses, eh, 15_000);
                }
            }
        }

        // --- Step 4B: Enemy Building Production Mutation: Physical Summon Portals! ---
        if emut.enemy_summon_portals {
            // Prune destroyed portals first!
            self.debug_tools.enemy_summon_portals.retain(|&(pid, _)| {
                self.substrate.entities.get(pid).is_some_and(|e| {
                    e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying()
                })
            });

            // Construct a new physical Summon Portal every 45s (and at frame 90 for fast feedback).
            let should_build_portal = (frame == 90 || (frame > 0 && frame % 675 == 0))
                && self.debug_tools.enemy_summon_portals.len() < 8;
            if should_build_portal {
                let player_anchor = self.trainer_base_anchor(owner);
                let map_w = self
                    .map
                    .resolved_terrain
                    .as_ref()
                    .map_or(i32::from(self.session.map_width()), |t| i32::from(t.width()))
                    .max(32);
                let map_h = self
                    .map
                    .resolved_terrain
                    .as_ref()
                    .map_or(i32::from(self.session.map_height()), |t| i32::from(t.height()))
                    .max(32);
                for &eh in &enemy_houses {
                    if self.debug_tools.enemy_summon_portals.len() >= 8 {
                        break;
                    }
                    let (eh_side, eh_country) = self
                        .houses
                        .get(&eh)
                        .map(|h| {
                            (
                                h.side_index(),
                                h.country().map(|cid| self.interner.resolve(cid).to_owned()),
                            )
                        })
                        .unwrap_or((0, None));
                    let portal_candidates =
                        discover_faction_summon_portals(rules, eh_side, eh_country.as_deref());
                    let Some(portal_bldg_id) = portal_candidates
                        .first()
                        .map(String::as_str)
                    else {
                        continue;
                    };
                    let Some(portal_obj) =
                        rules.object_in_category(ObjectCategory::Building, portal_bldg_id)
                    else {
                        continue;
                    };
                    let owned_portals = self
                        .debug_tools
                        .enemy_summon_portals
                        .iter()
                        .filter(|&&(_, h)| h == eh)
                        .count();
                    if owned_portals >= 2 {
                        continue;
                    }
                    let Some((ex, ey)) = self.trainer_base_anchor(eh) else {
                        continue;
                    };
                        // Bias placement slightly toward player base so the Summon Portal feels like a forward staging platform!
                        let (bias_x, bias_y) = if let Some((px, py)) = player_anchor {
                            let dx = (i32::from(px) - i32::from(ex)).signum() * 5;
                            let dy = (i32::from(py) - i32::from(ey)).signum() * 5;
                            (
                                (i32::from(ex) + dx).clamp(4, map_w - 5),
                                (i32::from(ey) + dy).clamp(4, map_h - 5),
                            )
                        } else {
                            (i32::from(ex), i32::from(ey))
                        };
                        let mut placed_site = None;
                        'search: for ring in 3..=16_i32 {
                            for step in 0..12_i32 {
                                let angle = (step as f32) * std::f32::consts::TAU / 12.0;
                                let cx = (bias_x + (libm::cosf(angle) * ring as f32) as i32)
                                    .clamp(4, map_w - 5);
                                let cy = (bias_y + (libm::sinf(angle) * ring as f32) as i32)
                                    .clamp(4, map_h - 5);
                                let site = (cx as i16, cy as i16);
                                if crate::sim::build_site::can_place_building_at(
                                    self.playfield_bounds(),
                                    self.object_placement_scope_depth(),
                                    &self.substrate.occupancy,
                                    &self.substrate.raw_cell_occupation,
                                    &self.substrate.entities,
                                    &self.interner,
                                    &self.terrain_objects,
                                    &self.session,
                                    &self.debug_tools,
                                    &self.houses,
                                    self.map.resolved_terrain.as_ref(),
                                    self.map.overlay_grid.as_ref(),
                                    rules,
                                    None,
                                    portal_obj,
                                    site,
                                    Some(eh),
                                    None,
                                    None,
                                ) {
                                    placed_site = Some((cx as u16, cy as u16));
                                    break 'search;
                                }
                            }
                        }
                        if let Some((rx, ry)) = placed_site {
                            let z = self
                                .map
                                .resolved_terrain
                                .as_ref()
                                .and_then(|t| t.cell_level(rx, ry))
                                .unwrap_or(0);
                            let mut effects = FrameEffects::empty();
                            if let Some(pid) = self.construct_object_limbo_at_height(
                                portal_bldg_id,
                                eh,
                                rx,
                                ry,
                                0,
                                z,
                                rules,
                                &mut effects,
                            ) && self
                                .reveal_constructed_object_at_height(
                                    pid,
                                    rx,
                                    ry,
                                    0,
                                    z,
                                    PlacementEvidence::EvaluateMark,
                                    rules,
                                    &mut effects,
                                )
                                .is_some()
                            {
                                self.debug_tools.enemy_summon_portals.push((pid, eh));
                                let eh_name = self.interner.resolve(eh).to_owned();
                                log::info!(
                                    "EnemyMutation: {eh_name} constructed Summon Portal {portal_bldg_id} (id={pid}) at ({rx},{ry})"
                                );
                                self.debug_tools.pending_toasts.push(format!(
                                    "⚠ 敌军突变: {eh_name} 建成了【召唤平台】({portal_bldg_id})！摧毁前将持续刷兵！"
                                ));
                                break; // Build at most 1 portal per cadence tick for smooth pacing.
                            }
                        }
                }
            }

            // Every 30s (450 frames), each LIVING enemy Summon Portal warps in a faction-appropriate elite wave!
            if frame > 0 && frame % 450 == 0 && !self.debug_tools.enemy_summon_portals.is_empty() {
                let target_cell = self.trainer_base_anchor(owner);
                let portals = self.debug_tools.enemy_summon_portals.clone();
                for (idx, (pid, eh)) in portals.into_iter().enumerate() {
                    let Some(portal_cell) = self
                        .substrate
                        .entities
                        .get(pid)
                        .filter(|e| e.lifecycle.object_alive() && !e.death.is_dying())
                        .map(|e| (e.position.rx(), e.position.ry()))
                    else {
                        continue;
                    };
                    let (eh_side, eh_country) = self
                        .houses
                        .get(&eh)
                        .map(|h| {
                            (
                                h.side_index(),
                                h.country().map(|cid| self.interner.resolve(cid).to_owned()),
                            )
                        })
                        .unwrap_or((0, None));
                    let pool =
                        discover_faction_portal_elite_pool(rules, eh_side, eh_country.as_deref());
                    if pool.is_empty() {
                        continue;
                    }
                    let unit_id = &pool[((frame as usize / 450) + idx) % pool.len()];
                    if self
                        .spawn_skirmish_units(eh, unit_id, 3, Some(portal_cell), rules)
                        .is_ok()
                        && let Some((tx, ty)) = target_cell
                    {
                        let raiders: Vec<u64> = self
                            .substrate
                            .entities
                            .values()
                            .filter(|e| {
                                e.owner() == eh
                                    && e.lifecycle.object_alive()
                                    && !e.lifecycle.in_limbo()
                                    && e.category() != EntityCategory::Structure
                                    && (i32::from(e.position.rx()) - i32::from(portal_cell.0))
                                        .abs()
                                        <= 8
                                    && (i32::from(e.position.ry()) - i32::from(portal_cell.1))
                                        .abs()
                                        <= 8
                            })
                            .map(|e| e.stable_id())
                            .collect();
                        for rid in raiders {
                            let _ = self.apply_megamission_command(
                                rid,
                                MissionType::AttackMove,
                                None,
                                Some(TargetKind::Cell(tx, ty)),
                                MegaMissionTarget::Null,
                                rules,
                                &mut FrameEffects::empty(),
                            );
                        }
                    }
                }
            }
        }

        // --- Step 4C: Enemy Epic / Cross-Faction Unit Mutation (every 50s / 750 frames) ---
        if emut.enemy_epic_units && frame > 0 && frame % 750 == 0 {
            let target_cell = self.trainer_base_anchor(owner);
            if let Some(&eh) = enemy_houses.get((frame as usize / 750) % enemy_houses.len())
                && let Some(anchor) = self.trainer_base_anchor(eh)
            {
                let (eh_side, eh_country) = self
                    .houses
                    .get(&eh)
                    .map(|h| {
                        (
                            h.side_index(),
                            h.country().map(|cid| self.interner.resolve(cid).to_owned()),
                        )
                    })
                    .unwrap_or((0, None));
                let pool: Vec<String> =
                    discover_faction_portal_elite_pool(rules, eh_side, eh_country.as_deref())
                        .into_iter()
                        .filter(|id| {
                            rules.object_in_category(ObjectCategory::Vehicle, id).is_some()
                                || rules
                                    .object_in_category(ObjectCategory::Infantry, id)
                                    .is_some()
                        })
                        .collect();
                if !pool.is_empty() {
                    let unit_id = &pool[(frame as usize / 750) % pool.len()];
                    if self
                        .spawn_skirmish_units(eh, unit_id, 2, Some(anchor), rules)
                        .is_ok()
                        && let Some((tx, ty)) = target_cell
                    {
                        let raiders: Vec<u64> = self
                            .substrate
                            .entities
                            .values()
                            .filter(|e| {
                                e.owner() == eh
                                    && e.lifecycle.object_alive()
                                    && !e.lifecycle.in_limbo()
                                    && e.category() != EntityCategory::Structure
                                    && (i32::from(e.position.rx()) - i32::from(anchor.0)).abs() <= 8
                                    && (i32::from(e.position.ry()) - i32::from(anchor.1)).abs() <= 8
                            })
                            .map(|e| e.stable_id())
                            .collect();
                        for rid in raiders {
                            let _ = self.apply_megamission_command(
                                rid,
                                MissionType::AttackMove,
                                None,
                                Some(TargetKind::Cell(tx, ty)),
                                MegaMissionTarget::Null,
                                rules,
                                &mut FrameEffects::empty(),
                            );
                        }
                    }
                }
            }
        }

        // --- Step 4D: Enemy Mutator 2.0: Tower Rush (`前线空投炮塔`) ---
        // Faction-appropriate base defense turrets, global cap of 12 living turrets.
        if emut.tower_rush && (frame == 180 || (frame > 0 && frame % 675 == 0)) {
            self.debug_tools.enemy_tower_rush_turrets.retain(|&tid| {
                self.substrate.entities.get(tid).is_some_and(|e| {
                    e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying()
                })
            });
            let remaining_cap = 12usize.saturating_sub(self.debug_tools.enemy_tower_rush_turrets.len());
            if remaining_cap > 0
                && let Some((px, py)) = self.trainer_base_anchor(owner)
                && let Some(&eh) = enemy_houses.get((frame as usize / 675) % enemy_houses.len())
            {
                let (eh_side, eh_country) = self
                    .houses
                    .get(&eh)
                    .map(|h| {
                        (
                            h.side_index(),
                            h.country().map(|cid| self.interner.resolve(cid).to_owned()),
                        )
                    })
                    .unwrap_or((0, None));
                let turret_candidates =
                    discover_faction_tower_rush_turrets(rules, eh_side, eh_country.as_deref());
                if let Some(turret_id) = turret_candidates.first().map(String::as_str)
                {
                    let map_w = self
                        .map
                        .resolved_terrain
                        .as_ref()
                        .map_or(i32::from(self.session.map_width()), |t| i32::from(t.width()))
                        .max(32);
                    let map_h = self
                        .map
                        .resolved_terrain
                        .as_ref()
                        .map_or(i32::from(self.session.map_height()), |t| i32::from(t.height()))
                        .max(32);
                    let (ex, ey) = self.trainer_base_anchor(eh).unwrap_or((px, py));
                    let dx = (i32::from(ex) - i32::from(px)).signum();
                    let dy = (i32::from(ey) - i32::from(py)).signum();
                    let (dx, dy) = if dx == 0 && dy == 0 { (1, 0) } else { (dx, dy) };
                    let drop_x = (i32::from(px) + dx * 12).clamp(4, map_w - 5) as u16;
                    let drop_y = (i32::from(py) + dy * 12).clamp(4, map_h - 5) as u16;
                    let before_ids: std::collections::HashSet<u64> = self
                        .substrate
                        .entities
                        .values()
                        .filter(|e| e.owner() == eh && e.category() == EntityCategory::Structure)
                        .map(|e| e.stable_id())
                        .collect();
                    let want = (remaining_cap.min(2)) as u16;
                    if let Ok(crate::sim::skirmish_cheats::CheatEffect::Spawned { placed, .. }) =
                        self.spawn_skirmish_units(eh, turret_id, want, Some((drop_x, drop_y)), rules)
                        && placed > 0
                    {
                        for e in self.substrate.entities.values() {
                            if e.owner() == eh
                                && e.category() == EntityCategory::Structure
                                && e.lifecycle.object_alive()
                                && !before_ids.contains(&e.stable_id())
                            {
                                self.debug_tools.enemy_tower_rush_turrets.push(e.stable_id());
                            }
                        }
                        self.debug_tools
                            .pending_toasts
                            .push("⚠ 词条突变: 敌方前线空投了防御炮塔群!".to_string());
                    }
                }
            }
        }
    }
}

/// Whether `owner` has `build_on_ruins` enabled (applies to the player and
/// all living non-passive AI houses in an offline match).
pub(crate) fn trainer_build_on_ruins_for(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
) -> bool {
    trainer_available(session, debug_tools, houses)
        && debug_tools.flags.build_on_ruins
        && houses.get(&owner).is_some_and(|h| !h.multiplay_passive())
}

/// Whether a live entity is a clearable ruin / rubble / pure decorative passive civilian
/// vehicle when `build_on_ruins` is enabled.
///
/// For `EntityCategory::Unit`, requires ALL strict campaign-safety conditions:
/// - owned by a `MultiplayPassive=yes` Neutral/Civilian house,
/// - not in `protected_ids` and has no map trigger tag (`!triggers.has_object_tag(id)`),
/// - unarmed (`weapon_list` all `None`), `!explodes`, empty passenger list,
/// - not a harvester / resource gatherer / deployable vehicle / `driver_killed` hijackable hull,
/// - non-buildable decorative props (`tech_level < 0 || insignificant || cost == 0`).
pub(crate) fn is_clearable_ruin_entity_guarded(
    entities: &EntityStore,
    interner: &crate::sim::intern::StringInterner,
    houses: &Houses,
    triggers: Option<&crate::sim::trigger_runtime::TriggerRuntime>,
    protected_ids: Option<&std::collections::BTreeSet<u64>>,
    rules: &crate::rules::ruleset::RuleSet,
    id: u64,
) -> bool {
    let Some(e) = entities.get(id) else {
        return false;
    };
    if protected_ids.is_some_and(|set| set.contains(&id)) {
        return false;
    }
    let obj = interner.object_type(e.type_ref(), rules);
    if e.category() == crate::map::entities::EntityCategory::Unit {
        // Fail closed for vehicles unless both trigger-tag and protected-ID safety
        // contexts are supplied by the caller.
        let (Some(tr), Some(_prot)) = (triggers, protected_ids) else {
            return false;
        };
        if !e.lifecycle.object_alive()
            || e.lifecycle.in_limbo()
            || e.death.is_dying()
            || e.driver_killed()
            || !e.passenger_role().occupants().is_empty()
            || tr.has_object_tag(id)
        {
            return false;
        }
        let is_passive_neutral = houses
            .get(&e.owner())
            .is_some_and(|h| h.multiplay_passive());
        if !is_passive_neutral {
            return false;
        }
        let Some(o) = obj else {
            return false;
        };
        let unarmed = o.weapon_list.iter().all(Option::is_none);
        // Strictly exclude buildable vehicles (even if `Insignificant=yes` or `Cost=0`):
        // a decorative vehicle must be unbuildable (`TechLevel < 0` or empty `Owner=`).
        let non_buildable = o.tech_level < 0 || o.owner_mask(rules) == 0;
        let decorative = non_buildable && (o.tech_level < 0 || o.insignificant || o.cost == 0);
        return unarmed
            && !o.explodes
            && !o.harvester
            && !o.resource_gatherer
            && o.deploys_into.is_none()
            && decorative;
    }
    if e.category() != crate::map::entities::EntityCategory::Structure {
        return false;
    }
    // Always protect valuable capturable Tech Buildings (Oil Derricks `CAOILD` / `ProduceCashAmount>0`,
    // Tech Hospitals `CAHOSP` / `Hospital=yes`, Tech Airports, Outposts), Bridge Repair Huts (`CABHUT`),
    // and any garrisoned building!
    if obj.is_some_and(|o| {
        let up = o.id.to_ascii_uppercase();
        o.capturable
            || o.bridge_repair_hut
            || o.hospital
            || o.produce_cash_amount > 0
            || o.infantry_gain_self_heal > 0
            || o.units_gain_self_heal > 0
            || up == "CAOILD"
            || up == "CAHOSP"
    }) || !e.passenger_role().occupants().is_empty()
    {
        return false;
    }
    let is_ares_rubble = obj.is_some_and(|o| o.building_type_ext().rubble_intact.applies());
    let owner_name = interner.resolve(e.owner());
    let is_passive_civilian = houses
        .get(&e.owner())
        .is_some_and(|h| h.multiplay_passive())
        || matches!(
            owner_name,
            "Neutral" | "Civilian" | "Special" | "Passive" | "NEUTRAL" | "CIVILIAN"
        );
    is_ares_rubble || is_passive_civilian
}

/// Convenience wrapper for placement sites that do not hold `TriggerRuntime` / `DebugTools`.
/// Note: for `EntityCategory::Unit`, callers that have `TriggerRuntime` & `protected_entity_ids`
/// should prefer [`is_clearable_ruin_entity_guarded`].
pub(crate) fn is_clearable_ruin_entity(
    entities: &EntityStore,
    interner: &crate::sim::intern::StringInterner,
    houses: &Houses,
    rules: &crate::rules::ruleset::RuleSet,
    id: u64,
) -> bool {
    is_clearable_ruin_entity_guarded(entities, interner, houses, None, None, rules, id)
}

fn resolve_helper_buildable_country(
    rules: &crate::rules::ruleset::RuleSet,
    preferred_country: Option<&str>,
    preferred_side: i32,
    difficulty: crate::sim::house_state::HouseDifficulty,
    profile: crate::rules::vera_ai::AiProfile,
    super_weapons: bool,
) -> (String, i32) {
    resolve_helper_buildable_country_with_rng(
        rules,
        preferred_country,
        preferred_side,
        difficulty,
        profile,
        super_weapons,
        None,
    )
}

/// Dynamically collect all valid, playable, non-passive subfactions belonging to `preferred_side`
/// from the loaded `RuleSet` and randomly pick one (unless an explicit `preferred_country` is given).
fn resolve_helper_buildable_country_with_rng(
    rules: &crate::rules::ruleset::RuleSet,
    preferred_country: Option<&str>,
    preferred_side: i32,
    difficulty: crate::sim::house_state::HouseDifficulty,
    profile: crate::rules::vera_ai::AiProfile,
    super_weapons: bool,
    mut rng: Option<&mut crate::sim::rng::SimRng>,
) -> (String, i32) {
    use crate::sim::base_plan_generation::preflight_recalc;

    let country_side = |name: &str, fallback: i32| -> i32 {
        rules
            .country_side_index_raw(name)
            .filter(|&s| s >= 0)
            .unwrap_or(fallback)
    };

    if let Some(raw_hint) = preferred_country.filter(|s| !s.is_empty()) {
        for name in raw_hint.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if rules.country_index(name).is_none() {
                continue;
            }
            let side = country_side(name, preferred_side);
            if !rules.country_or_parent_multiplay_passive(name)
                && country_has_deployable_mcv(rules, name)
                && preflight_recalc(rules, name, side, difficulty, profile, super_weapons).is_ok()
            {
                return (name.to_owned(), side);
            }
        }
    }
    // Dynamically collect ALL playable multiplayer subfactions belonging to `preferred_side`.
    // Strict filter: explicit side match (no fallback inheritance), multiplayer-playable,
    // not passive, visible in the country list, selectable by the AI randomizer, and owning a
    // `BaseUnit=` that really unfolds into a `ConstructionYard=yes` building (excludes
    // non-ConYard story/neutral/special houses and countries whose MCV cannot deploy).
    let mut side_pool: Vec<(String, i32)> = Vec::new();
    for (name, _) in rules.cooperative_country_candidates() {
        if !helper_country_is_playable(rules, name)
            || rules.country_side_index_raw(name) != Some(preferred_side)
        {
            continue;
        }
        if preflight_recalc(rules, name, preferred_side, difficulty, profile, super_weapons)
            .is_ok()
        {
            side_pool.push((name.to_owned(), preferred_side));
        }
    }
    if !side_pool.is_empty() {
        let pick_idx = if let Some(r) = rng.as_deref_mut()
            && side_pool.len() > 1
        {
            r.next_range_i32_inclusive(0, (side_pool.len() - 1) as i32) as usize
        } else {
            0
        };
        return side_pool.swap_remove(pick_idx);
    }
    // Relaxed preferred-side fallback for minimal/custom rulesets that omit
    // `Multiplay=yes` or `ListIndex=` on their countries.
    let mut relaxed_side_pool: Vec<(String, i32)> = Vec::new();
    for (name, _) in rules.cooperative_country_candidates() {
        if rules.country_or_parent_multiplay_passive(name)
            || rules.country_side_index_raw(name) != Some(preferred_side)
            || !country_has_deployable_mcv(rules, name)
        {
            continue;
        }
        if preflight_recalc(rules, name, preferred_side, difficulty, profile, super_weapons)
            .is_ok()
        {
            relaxed_side_pool.push((name.to_owned(), preferred_side));
        }
    }
    if !relaxed_side_pool.is_empty() {
        let pick_idx = if let Some(r) = rng.as_deref_mut()
            && relaxed_side_pool.len() > 1
        {
            r.next_range_i32_inclusive(0, (relaxed_side_pool.len() - 1) as i32) as usize
        } else {
            0
        };
        return relaxed_side_pool.swap_remove(pick_idx);
    }
    // Fallback: any strictly playable country that passes preflight_recalc.
    let mut any_pool: Vec<(String, i32)> = Vec::new();
    for (name, _) in rules.cooperative_country_candidates() {
        if !helper_country_is_playable(rules, name) {
            continue;
        }
        let Some(side) = rules.country_side_index_raw(name).filter(|&s| s >= 0) else {
            continue;
        };
        if preflight_recalc(rules, name, side, difficulty, profile, super_weapons).is_ok() {
            any_pool.push((name.to_owned(), side));
        }
    }
    if !any_pool.is_empty() {
        let pick_idx = if let Some(r) = rng.as_deref_mut()
            && any_pool.len() > 1
        {
            r.next_range_i32_inclusive(0, (any_pool.len() - 1) as i32) as usize
        } else {
            0
        };
        return any_pool.swap_remove(pick_idx);
    }
    (
        preferred_country
            .filter(|s| !s.is_empty())
            .unwrap_or("Americans")
            .to_owned(),
        preferred_side,
    )
}

/// Whether `name` is a strictly playable subfaction for dynamic AI spawning:
/// multiplayer-playable, not passive, listed (`ListIndex >= 0`), AI-randomizable
/// (`AIRandomSelectionWeight > 0`), and owning a deployable `BaseUnit=` MCV.
fn helper_country_is_playable(rules: &crate::rules::ruleset::RuleSet, name: &str) -> bool {
    rules.country_multiplay(name)
        && !rules.country_or_parent_multiplay_passive(name)
        && rules.country_list_index(name) >= 0
        && rules.country_ai_random_weight(name) > 0
        && country_has_deployable_mcv(rules, name)
}

/// The first owner-compatible `BaseUnit=` of `country_name` whose `DeploysInto=`
/// resolves to a `ConstructionYard=yes` building.
fn deployable_mcv_for_country<'a>(
    rules: &'a crate::rules::ruleset::RuleSet,
    country_name: &str,
) -> Option<&'a crate::rules::object_type::ObjectType> {
    let owner_mask = rules.country_owner_mask(country_name);
    rules.general.base_unit_types.iter().find_map(|type_id| {
        let candidate = rules
            .object_in_category(crate::rules::object_type::ObjectCategory::Vehicle, type_id)?;
        if !crate::sim::ai_buildable::owner_allows(candidate, owner_mask, rules) {
            return None;
        }
        let yard = rules.object_in_category(
            crate::rules::object_type::ObjectCategory::Building,
            candidate.deploys_into.as_deref()?,
        )?;
        yard.construction_yard.then_some(candidate)
    })
}

fn country_has_deployable_mcv(rules: &crate::rules::ruleset::RuleSet, country_name: &str) -> bool {
    deployable_mcv_for_country(rules, country_name).is_some()
}

fn resolve_helper_mcv_type(
    rules: &crate::rules::ruleset::RuleSet,
    country_name: &str,
    _side_index: i32,
) -> String {
    if let Some(obj) = deployable_mcv_for_country(rules, country_name) {
        return obj.id.clone();
    }
    if let Some(obj) = crate::sim::ai_buildable::first_owner_compatible(
        rules,
        &rules.general.base_unit_types,
        crate::rules::object_type::ObjectCategory::Vehicle,
        rules.country_owner_mask(country_name),
    ) {
        return obj.id.clone();
    }
    if let Some(first) = rules.general.base_unit_types.first() {
        return first.clone();
    }
    "AMCV".to_owned()
}

impl Simulation {

    fn trainer_base_anchor(&self, owner: InternedId) -> Option<(u16, u16)> {
        if let Some((x, y)) = self.houses.get(&owner).and_then(|h| h.base_center()) {
            return Some((x as u16, y as u16));
        }
        self.substrate
            .entities
            .values()
            .find(|e| {
                e.owner() == owner
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && e.category() == crate::map::entities::EntityCategory::Structure
            })
            .map(|e| (e.position.rx(), e.position.ry()))
    }

    fn apply_periodic_mutators(
        &mut self,
        owner: InternedId,
        flags: CheatFlags,
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        use crate::sim::combat::veterancy::VeterancyRank;
        use crate::sim::superweapon::invulnerability::{InvulnKind, apply_invulnerability};

        let scope = flags.mutator_scope;
        // 1) Perma Iron Curtain / Perma Force Shield / Stealth Army (every 15 frames).
        if (flags.mut_perma_iron_curtain || flags.mut_perma_force_shield || flags.mut_stealth_army)
            && frame % 15 == 0
        {
            let houses = &self.houses;
            let alliances = &self.house_alliances;
            let interner = &self.interner;
            for entity in self.substrate.entities.values_mut() {
                if !entity.lifecycle.object_alive()
                    || entity.lifecycle.in_limbo()
                    || entity.death.is_dying()
                {
                    continue;
                }
                if !mutator_matches_owner(
                    scope,
                    owner,
                    entity.owner(),
                    houses,
                    alliances,
                    interner,
                    Some(rules),
                ) {
                    continue;
                }
                if flags.mut_perma_iron_curtain {
                    apply_invulnerability(entity, frame, 45, InvulnKind::IronCurtain);
                } else if flags.mut_perma_force_shield {
                    apply_invulnerability(entity, frame, 45, InvulnKind::ForceShield);
                }
                if flags.mut_stealth_army && entity.category() != EntityCategory::Structure {
                    entity.stealth_ability.grant();
                }
            }
        }

        // 2) Nuclear Surge (every 20 frames): high-risk overload — tiny radiation tick above 35% HP,
        //    paired with constant combat-readiness XP surge.
        if flags.mut_nuclear_surge && frame % 20 == 0 {
            let mut xp_targets = Vec::new();
            let houses = &self.houses;
            let alliances = &self.house_alliances;
            let interner = &self.interner;
            for entity in self.substrate.entities.values_mut() {
                if !entity.lifecycle.object_alive()
                    || entity.lifecycle.in_limbo()
                    || entity.death.is_dying()
                    || entity.category() == EntityCategory::Structure
                {
                    continue;
                }
                if !mutator_matches_owner(
                    scope,
                    owner,
                    entity.owner(),
                    houses,
                    alliances,
                    interner,
                    Some(rules),
                ) {
                    continue;
                }
                if let Some(obj) = interner.object_type(entity.type_ref(), rules) {
                    let cur = entity.health.current();
                    let min_floor = (obj.strength * 35 / 100).max(1);
                    if cur > min_floor {
                        let burn = (obj.strength / 80).max(1);
                        entity.health.set((cur - burn).max(min_floor));
                    }
                    if entity.veterancy.rank_kind() != VeterancyRank::Elite {
                        xp_targets.push(entity.stable_id());
                    }
                }
            }
            for id in xp_targets {
                let _ = self.award_experience(id, 35, rules);
            }
        }

        // 3) Heroic Aura (every 10 frames): Elite units heal nearby allied entities within 5 cells.
        // Uses an 8x8 spatial hash keyed by (owner, bx, by) so 200-AI battles stay strictly O(N).
        if flags.mut_heroic_aura && frame % 10 == 0 {
            let mut elite_buckets: std::collections::HashMap<(InternedId, i32, i32), Vec<(i32, i32)>> =
                std::collections::HashMap::new();
            for e in self.substrate.entities.values() {
                if e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && e.veterancy.rank_kind() == VeterancyRank::Elite
                    && mutator_matches_owner(
                        scope,
                        owner,
                        e.owner(),
                        &self.houses,
                        &self.house_alliances,
                        &self.interner,
                        Some(rules),
                    )
                {
                    let ax = i32::from(e.position.rx());
                    let ay = i32::from(e.position.ry());
                    elite_buckets
                        .entry((e.owner(), ax >> 3, ay >> 3))
                        .or_default()
                        .push((ax, ay));
                }
            }
            if !elite_buckets.is_empty() {
                let (entities, interner) =
                    entities_mut_and_interner(&mut self.substrate.entities, &self.interner);
                for entity in entities.values_mut() {
                    if !entity.lifecycle.object_alive()
                        || entity.lifecycle.in_limbo()
                        || entity.death.is_dying()
                        || entity.health.current() <= 0
                    {
                        continue;
                    }
                    let Some(obj) = interner.object_type(entity.type_ref(), rules) else {
                        continue;
                    };
                    if entity.health.current() >= obj.strength {
                        continue;
                    }
                    let ex = i32::from(entity.position.rx());
                    let ey = i32::from(entity.position.ry());
                    let bx = ex >> 3;
                    let by = ey >> 3;
                    let e_owner = entity.owner();
                    let mut near_elite = false;
                    'outer: for ny in (by - 1)..=(by + 1) {
                        for nx in (bx - 1)..=(bx + 1) {
                            if let Some(list) = elite_buckets.get(&(e_owner, nx, ny)) {
                                for &(ax, ay) in list {
                                    let dx = ex - ax;
                                    let dy = ey - ay;
                                    if dx * dx + dy * dy <= 25 {
                                        near_elite = true;
                                        break 'outer;
                                    }
                                }
                            }
                        }
                    }
                    if near_elite {
                        let heal = (obj.strength / 25).max(8);
                        entity
                            .health
                            .set(entity.health.current().saturating_add(heal).min(obj.strength));
                    }
                }
            }
        }
    }

    fn apply_auto_repeat_production(
        &mut self,
        owner: InternedId,
        flags: CheatFlags,
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::sim::production::{ProductionCategory, ProductionSelection};

        const MOBILE_CATS: [(u8, ProductionCategory); 4] = [
            (0, ProductionCategory::Infantry),
            (1, ProductionCategory::Vehicle),
            (2, ProductionCategory::Ship),
            (3, ProductionCategory::Aircraft),
        ];

        let mut to_enqueue: Vec<ProductionSelection> = Vec::new();
        for &(slot, cat) in &MOBILE_CATS {
            let factory = self.production.factories().view(owner, cat);
            if let Some(ref factory) = factory
                && let Some(active) = factory.object
            {
                self.debug_tools.last_auto_prod.insert(slot, active.type_id);
                continue;
            }
            if frame % 8 != 0 {
                continue;
            }
            let queue_empty = factory.is_none_or(|f| f.object.is_none() && f.queue.is_empty());
            if !queue_empty {
                continue;
            }
            let Some(&remembered) = self.debug_tools.last_auto_prod.get(&slot) else {
                continue;
            };
            let Some(obj) = self
                .interner
                .object_type_in_category(remembered, cat.object_category(), rules)
            else {
                continue;
            };
            let cost = crate::sim::world::cost_of(&self.interner, &self.houses, owner, obj, rules);
            let can_afford = flags.infinite_money
                || self
                    .houses
                    .get(&owner)
                    .is_some_and(|h| h.economy().available_money() >= cost.max(1));
            if !can_afford {
                continue;
            }
            if let Some(sel) = ProductionSelection::for_type(rules, obj) {
                to_enqueue.push(sel);
            }
        }
        for sel in to_enqueue {
            let _ = crate::sim::production::enqueue_selected(
                self,
                rules,
                owner,
                sel,
                &mut crate::sim::world::FrameEffects::empty(),
                false,
            );
        }
    }

    fn apply_micro_pilot(
        &mut self,
        owner: InternedId,
        flags: CheatFlags,
        frame: u32,
        rules: &crate::rules::ruleset::RuleSet,
    ) {
        use crate::map::entities::EntityCategory;
        use crate::map::terrain::TacticalCellLookup;
        use crate::sim::command::MegaMissionTarget;
        use crate::sim::combat::TargetKind;
        use crate::sim::mission::MissionType;

        if !flags.micro_auto_retreat && !flags.micro_harvester_rescue && !flags.micro_auto_engage {
            return;
        }
        let Some(base_cell) = self.trainer_base_anchor(owner) else {
            return;
        };

        // Gather repair/refinery anchors and bucket enemies into an 8x8 spatial grid
        // so auto-engage stays O(1) per unit even with 200 AIs and 10,000+ units!
        let mut repair_anchors: Vec<(u16, u16)> = Vec::new();
        let mut enemy_buckets: std::collections::HashMap<(i32, i32), Vec<(u64, i32, i32)>> =
            std::collections::HashMap::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            if e.owner() == owner {
                if e.category() == EntityCategory::Structure
                    && let Some(obj) = self.interner.object_type(e.type_ref(), rules)
                    && (obj.unit_repair || obj.refinery)
                {
                    repair_anchors.push((e.position.rx(), e.position.ry()));
                }
            } else if flags.micro_auto_engage
                && !self.house_alliances.is_allied(&self.interner, owner, e.owner())
                && self
                    .houses
                    .get(&e.owner())
                    .is_some_and(|h| !h.multiplay_passive())
            {
                let ex = i32::from(e.position.rx());
                let ey = i32::from(e.position.ry());
                enemy_buckets
                    .entry((ex >> 3, ey >> 3))
                    .or_default()
                    .push((e.stable_id(), ex, ey));
            }
        }
        if repair_anchors.is_empty() {
            repair_anchors.push(base_cell);
        }

        let mut move_orders: Vec<(u64, u16, u16)> = Vec::new();
        let mut attack_orders: Vec<(u64, u64)> = Vec::new();
        for e in self.substrate.entities.values() {
            if e.owner() != owner
                || !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.seldom.selection.is_selected()
                || !matches!(e.category(), EntityCategory::Unit | EntityCategory::Infantry)
            {
                continue;
            }
            let id = e.stable_id();
            if self
                .debug_tools
                .micro_retreat_cd
                .get(&id)
                .is_some_and(|&until| frame < until)
            {
                continue;
            }
            let Some(obj) = self.interner.object_type(e.type_ref(), rules) else {
                continue;
            };
            let max_hp = obj.strength.max(1);
            let hp = e.health.current();
            let is_harv = e.is_harvester(self.substrate.miners.get(id));
            let ux = i32::from(e.position.rx());
            let uy = i32::from(e.position.ry());

            if is_harv && flags.micro_harvester_rescue && hp * 100 < max_hp * 55 {
                let nearest = nearest_anchor(&repair_anchors, ux, uy);
                let dx = ux - i32::from(nearest.0);
                let dy = uy - i32::from(nearest.1);
                if dx * dx + dy * dy > 16 {
                    move_orders.push((id, nearest.0, nearest.1));
                }
                continue;
            }
            if !is_harv && flags.micro_auto_retreat && hp * 100 < max_hp * 30 {
                let nearest = nearest_anchor(&repair_anchors, ux, uy);
                let dx = ux - i32::from(nearest.0);
                let dy = uy - i32::from(nearest.1);
                if dx * dx + dy * dy > 16 {
                    move_orders.push((id, nearest.0, nearest.1));
                }
                continue;
            }
            if !is_harv
                && flags.micro_auto_engage
                && hp * 100 >= max_hp * 45
                && matches!(
                    e.mission.current().known(),
                    Some(MissionType::Guard | MissionType::AreaGuard)
                )
            {
                let bx = ux >> 3;
                let by = uy >> 3;
                let mut best: Option<(u64, i32)> = None;
                for ny in (by - 1)..=(by + 1) {
                    for nx in (bx - 1)..=(bx + 1) {
                        if let Some(bucket) = enemy_buckets.get(&(nx, ny)) {
                            for &(eid, ex, ey) in bucket {
                                let dx = ux - ex;
                                let dy = uy - ey;
                                let d2 = dx * dx + dy * dy;
                                if d2 <= 64 && best.is_none_or(|(_, bd)| d2 < bd) {
                                    best = Some((eid, d2));
                                }
                            }
                        }
                    }
                }
                if let Some((enemy_id, _)) = best {
                    attack_orders.push((id, enemy_id));
                }
            }
        }

        // Prune expired cooldown entries occasionally.
        if frame % 120 == 0 {
            self.debug_tools.micro_retreat_cd.retain(|_, &mut until| until > frame);
            self.debug_tools.anti_mc_cd.retain(|_, &mut until| until > frame);
            self.debug_tools.last_stand_cd.retain(|_, &mut until| until > frame);
        }

        for (id, rx, ry) in move_orders {
            self.debug_tools.micro_retreat_cd.insert(id, frame.saturating_add(150));
            let _ = self.apply_megamission_command(
                id,
                MissionType::Move,
                None,
                Some(TargetKind::Cell(rx, ry)),
                MegaMissionTarget::Null,
                rules,
                &mut crate::sim::world::FrameEffects::empty(),
            );
        }
        for (id, enemy_id) in attack_orders {
            self.debug_tools.micro_retreat_cd.insert(id, frame.saturating_add(45));
            let _ = self.apply_megamission_command(
                id,
                MissionType::Attack,
                Some(TargetKind::Entity(enemy_id)),
                None,
                MegaMissionTarget::Null,
                rules,
                &mut crate::sim::world::FrameEffects::empty(),
            );
        }
    }

    /// Iron Wall Anti-MindControl hook with exact 15s CD punishment:
    /// - Active Iron Curtain / Force Shield blocks Mind Control.
    /// - Off-CD (15s = 225 frames) MC hit triggers real native 6s (90 frames) Iron Curtain
    ///   (safe for infantry!) and blocks MC.
    /// - On-CD AND without active Iron Curtain: returns `false` so normal MC succeeds as punishment!
    pub(crate) fn trainer_intercept_mind_control(
        &mut self,
        target_id: u64,
        capturer_owner: InternedId,
    ) -> bool {
        self.trainer_intercept_mind_control_by(target_id, capturer_owner, None)
    }

    /// [`Self::trainer_intercept_mind_control`] with the real mind-control caster entity
    /// (`controller_id`, from `capture_manager.rs`) so `FourthSideFullAntiMindRefit` backlash
    /// (120 dmg + 2s EMP) hits exactly the caster. `None` falls back to the nearest enemy
    /// object of `capturer_owner` within 14 cells.
    pub(crate) fn trainer_intercept_mind_control_by(
        &mut self,
        target_id: u64,
        capturer_owner: InternedId,
        controller_id: Option<u64>,
    ) -> bool {
        use crate::sim::superweapon::invulnerability::{
            InvulnKind, apply_invulnerability, is_invulnerable,
        };
        if !trainer_available(&self.session, &self.debug_tools, &self.houses) {
            return false;
        }
        if self.debug_tools.protected_entity_ids.contains(&target_id) {
            return true;
        }
        let flags = self.debug_tools.flags;
        let Some(local_owner) = self
            .debug_tools
            .owner
            .or_else(|| debug_local_owner(&self.session, &self.houses))
        else {
            return false;
        };
        let Some(target_owner) = self.substrate.entities.get(target_id).map(|e| e.owner()) else {
            return false;
        };
        if target_owner == capturer_owner {
            return false;
        }
        let side4_full_antimind = target_owner == local_owner
            && self
                .debug_tools
                .commander_profile
                .armory
                .has_refit(crate::sim::armory::ClassicRefitKind::FourthSideFullAntiMindRefit);
        if side4_full_antimind {
            // Full Unnerf Restore: unconditional immunity to mind control + backlash damage & 2s EMP stun to caster!
            if let Some((tx, ty)) = self
                .substrate
                .entities
                .get(target_id)
                .map(|e| (i32::from(e.position.rx()), i32::from(e.position.ry())))
            {
                let explicit = controller_id.filter(|&cid| {
                    self.substrate.entities.get(cid).is_some_and(|c| {
                        c.owner() == capturer_owner
                            && c.lifecycle.object_alive()
                            && !c.death.is_dying()
                    })
                });
                let caster_id = explicit.or_else(|| self
                    .substrate
                    .entities
                    .values()
                    .filter(|e| {
                        e.owner() == capturer_owner
                            && e.lifecycle.object_alive()
                            && !e.lifecycle.in_limbo()
                            && !e.death.is_dying()
                    })
                    .min_by_key(|e| {
                        let dx = i32::from(e.position.rx()) - tx;
                        let dy = i32::from(e.position.ry()) - ty;
                        dx * dx + dy * dy
                    })
                    .filter(|e| {
                        let dx = i32::from(e.position.rx()) - tx;
                        let dy = i32::from(e.position.ry()) - ty;
                        dx * dx + dy * dy <= 196 // within 14 cells
                    })
                    .map(|e| e.stable_id()));
                if let Some(cid) = caster_id
                    && let Some(caster) = self.substrate.entities.get_mut(cid)
                {
                    let invuln = crate::sim::superweapon::invulnerability::is_invulnerable(
                        caster.invulnerability.as_ref(),
                        self.session.binary_frame(),
                    );
                    if !invuln {
                        let next = caster.health.current() - 120;
                        caster.health.set(next.max(1));
                    }
                    caster.apply_trainer_emp(30);
                }
            }
            return true;
        }
        let perk_anti_mc = target_owner == local_owner
            && self
                .debug_tools
                .commander_profile
                .armory
                .perk_anti_mind;
        if !perk_anti_mc
            && (!flags.mut_anti_mind_control
                || !mutator_matches_owner(
                    flags.mutator_scope,
                    local_owner,
                    target_owner,
                    &self.houses,
                    &self.house_alliances,
                    &self.interner,
                    None,
                ))
        {
            return false;
        }
        let frame = self.session.binary_frame();
        if self
            .substrate
            .entities
            .get(target_id)
            .is_some_and(|e| is_invulnerable(e.invulnerability.as_ref(), frame))
        {
            return true;
        }
        let on_cd = self
            .debug_tools
            .anti_mc_cd
            .get(&target_id)
            .is_some_and(|&cd_until| frame < cd_until);
        if on_cd {
            // Punishment window: outside Iron Curtain and still on 15s cooldown -> allow MC!
            return false;
        }
        if let Some(target) = self.substrate.entities.get_mut(target_id) {
            let dur_frames = flags.effective_mut_iron_duration_frames();
            apply_invulnerability(target, frame, dur_frames, InvulnKind::IronCurtain);
            self.debug_tools
                .anti_mc_cd
                .insert(target_id, frame.saturating_add(225));
            return true;
        }
        false
    }
}

fn nearest_anchor(anchors: &[(u16, u16)], ux: i32, uy: i32) -> (u16, u16) {
    anchors
        .iter()
        .copied()
        .min_by_key(|&(ax, ay)| {
            let dx = ux - i32::from(ax);
            let dy = uy - i32::from(ay);
            dx * dx + dy * dy
        })
        .unwrap_or((ux.max(0) as u16, uy.max(0) as u16))
}

fn mutator_matches_owner(
    scope: u8,
    local_owner: InternedId,
    target_owner: InternedId,
    houses: &Houses,
    alliances: &crate::sim::house_diplomacy::HouseAlliances,
    interner: &crate::sim::intern::StringInterner,
    rules: Option<&crate::rules::ruleset::RuleSet>,
) -> bool {
    let is_passive = match rules {
        Some(rules) => {
            houses.get(&target_owner).is_none()
                || house_is_effective_passive(houses, interner, rules, target_owner)
        }
        None => houses
            .get(&target_owner)
            .is_none_or(|h| h.multiplay_passive()),
    };
    if is_passive {
        return false;
    }
    match scope {
        0 => target_owner == local_owner,
        1 => true,
        2 => target_owner != local_owner && !alliances.is_allied(interner, local_owner, target_owner),
        _ => target_owner == local_owner,
    }
}

/// Post-damage combat mutators (Death Iron Curtain, Last Stand, Vampiric, Rapid Vet, Thorns).
pub(crate) fn on_debug_combat_after_damage(
    world: &mut Simulation,
    target_id: u64,
    attacker_id: u64,
    source_house: Option<InternedId>,
    actual_damage: Option<i32>,
    entered_death: bool,
    rules: &crate::rules::ruleset::RuleSet,
) {
    use crate::map::entities::EntityCategory;
    use crate::sim::combat::RAD_NO_ATTACKER;
    use crate::sim::superweapon::invulnerability::{InvulnKind, apply_invulnerability};

    if !trainer_available(&world.session, &world.debug_tools, &world.houses) {
        return;
    }
    let flags = world.debug_tools.flags;
    let enemy_death_iron = world
        .debug_tools
        .commander_profile
        .enemy_mutations
        .enemy_death_iron;
    let Some(local_owner) = world
        .debug_tools
        .owner
        .or_else(|| debug_local_owner(&world.session, &world.houses))
    else {
        return;
    };
    let frame = world.session.binary_frame();
    let scope = flags.mutator_scope;

    let target_info = world.substrate.entities.get(target_id).map(|e| {
        (
            e.owner(),
            e.position.rx(),
            e.position.ry(),
            e.health.current(),
            e.type_ref(),
            e.lifecycle.object_alive(),
            e.death.is_dying(),
        )
    });

    // Commander Armory live kill & hero-hunter achievement tracking.
    if entered_death
        && let Some((t_owner, _, _, _, t_type, _, _)) = target_info
        && t_owner != local_owner
        && !world
            .house_alliances
            .is_allied(&world.interner, local_owner, t_owner)
        && source_house == Some(local_owner)
    {
        let is_hero = world
            .interner
            .object_type(t_type, rules)
            .is_some_and(|o| o.build_limit == 1 && o.strength >= 250);
        let active_muts = world
            .debug_tools
            .commander_profile
            .enemy_mutations
            .active_count();
        let armory = &mut world.debug_tools.commander_profile.armory;
        armory.stats.total_kills = armory.stats.total_kills.saturating_add(1);
        if is_hero {
            armory.stats.hero_kills = armory.stats.hero_kills.saturating_add(1);
        }
        let newly = armory.evaluate_achievements_with_mutations(active_muts);
        if !newly.is_empty() {
            for title in newly {
                world
                    .debug_tools
                    .pending_toasts
                    .push(format!("★ 军械库成就解锁: {title}"));
            }
        }
    }

    let any_refit = !world.debug_tools.commander_profile.armory.slot_blueprints.is_empty();
    if !(flags.mut_death_iron_curtain
        || flags.mut_last_stand
        || flags.mut_vampiric
        || flags.mut_rapid_vet
        || flags.mut_thorns
        || enemy_death_iron
        || any_refit)
    {
        return;
    }

    // 1) Death Iron Curtain: dying unit grants configurable Iron Curtain to friendlies in radius
    // (applies to player/scope mutator OR dedicated Enemy AI Mutation `enemy_death_iron`).
    if entered_death
        && let Some((t_owner, tx, ty, _, _, _, _)) = target_info
    {
        let is_enemy_ai = t_owner != local_owner
            && !world
                .house_alliances
                .is_allied(&world.interner, local_owner, t_owner)
            && world.houses.get(&t_owner).is_some_and(|h| !h.is_human())
            && !house_is_effective_passive(&world.houses, &world.interner, rules, t_owner);
        let trigger_mut = flags.mut_death_iron_curtain
            && mutator_matches_owner(
                scope,
                local_owner,
                t_owner,
                &world.houses,
                &world.house_alliances,
                &world.interner,
                Some(rules),
            );
        if trigger_mut || (enemy_death_iron && is_enemy_ai) {
            let txi = i32::from(tx);
            let tyi = i32::from(ty);
            let radius = i32::from(flags.effective_mut_iron_radius());
            let radius_sq = radius * radius;
            let dur_frames = flags.effective_mut_iron_duration_frames();
            let scan_r = radius + 1;
            let min_x = (txi - scan_r).max(0) as u16;
            let max_x = (txi + scan_r).min(i32::from(u16::MAX)) as u16;
            let min_y = (tyi - scan_r).max(0) as u16;
            let max_y = (tyi + scan_r).min(i32::from(u16::MAX)) as u16;
            let mut iron_targets: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
            for cy in min_y..=max_y {
                for cx in min_x..=max_x {
                    let Some(cell_occ) = world.substrate.occupancy.get(cx, cy) else {
                        continue;
                    };
                    for layer in [
                        crate::sim::sim_geo::MovementLayer::Ground,
                        crate::sim::sim_geo::MovementLayer::Bridge,
                    ] {
                        for occ in cell_occ.iter_layer(layer) {
                            let eid = occ.entity_id;
                            if eid == target_id {
                                continue;
                            }
                            if let Some(e) = world.substrate.entities.get(eid)
                                && e.owner() == t_owner
                                && e.lifecycle.object_alive()
                                && !e.lifecycle.in_limbo()
                                && !e.death.is_dying()
                            {
                                let dx = i32::from(e.position.rx()) - txi;
                                let dy = i32::from(e.position.ry()) - tyi;
                                if dx * dx + dy * dy <= radius_sq {
                                    iron_targets.insert(eid);
                                }
                            }
                        }
                    }
                }
            }
            let air_ids = world
                .substrate
                .entities
                .owned_ids(t_owner, EntityCategory::Aircraft);
            let inf_ids = world
                .substrate
                .entities
                .owned_ids(t_owner, EntityCategory::Infantry);
            let veh_ids = world
                .substrate
                .entities
                .owned_ids(t_owner, EntityCategory::Unit);
            for &eid in air_ids {
                if eid == target_id {
                    continue;
                }
                if let Some(e) = world.substrate.entities.get(eid)
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                {
                    let dx = i32::from(e.position.rx()) - txi;
                    let dy = i32::from(e.position.ry()) - tyi;
                    if dx * dx + dy * dy <= radius_sq {
                        iron_targets.insert(eid);
                    }
                }
            }
            for &eid in inf_ids.iter().chain(veh_ids.iter()) {
                if eid == target_id {
                    continue;
                }
                if let Some(e) = world.substrate.entities.get(eid)
                    && !e.lifecycle.cell_marked()
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                {
                    let dx = i32::from(e.position.rx()) - txi;
                    let dy = i32::from(e.position.ry()) - tyi;
                    if dx * dx + dy * dy <= radius_sq {
                        iron_targets.insert(eid);
                    }
                }
            }
            for eid in iron_targets {
                if let Some(e) = world.substrate.entities.get_mut(eid) {
                    apply_invulnerability(e, frame, dur_frames, InvulnKind::IronCurtain);
                }
            }
        }
    }

    // 2) Last Stand: surviving hit below 30% HP -> instant full heal + 4s (60f) Iron Curtain (15s CD).
    if flags.mut_last_stand
        && !entered_death
        && let Some((t_owner, _, _, cur_hp, type_ref, alive, dying)) = target_info
        && alive
        && !dying
        && cur_hp > 0
        && mutator_matches_owner(
            scope,
            local_owner,
            t_owner,
            &world.houses,
            &world.house_alliances,
            &world.interner,
            Some(rules),
        )
        && let Some(obj) = world.interner.object_type(type_ref, rules)
        && cur_hp * 100 < obj.strength.max(1) * 30
    {
        let on_cd = world
            .debug_tools
            .last_stand_cd
            .get(&target_id)
            .is_some_and(|&until| frame < until);
        if !on_cd && let Some(target) = world.substrate.entities.get_mut(target_id) {
            target.health.set(obj.strength);
            apply_invulnerability(target, frame, 60, InvulnKind::IronCurtain);
            world
                .debug_tools
                .last_stand_cd
                .insert(target_id, frame.saturating_add(225));
        }
    }

    let Some(damage) = actual_damage.filter(|&d| d > 0) else {
        return;
    };
    if attacker_id == RAD_NO_ATTACKER || attacker_id == target_id {
        return;
    }

    let attacker_owner = source_house
        .or_else(|| world.substrate.entities.get(attacker_id).map(|e| e.owner()));

    // 3) Vampiric (30% life steal on attacker).
    if flags.mut_vampiric
        && let Some(a_owner) = attacker_owner
        && mutator_matches_owner(
            scope,
            local_owner,
            a_owner,
            &world.houses,
            &world.house_alliances,
            &world.interner,
            Some(rules),
        )
        && let Some(attacker) = world.substrate.entities.get_mut(attacker_id)
        && attacker.lifecycle.object_alive()
        && !attacker.death.is_dying()
        && attacker.health.current() > 0
        && let Some(obj) = world.interner.object_type(attacker.type_ref(), rules)
    {
        let heal = (damage * 30 / 100).max(1);
        let next = attacker.health.current().saturating_add(heal).min(obj.strength);
        attacker.health.set(next);
    }

    // 4) Rapid Veterancy: bonus XP on hit for mobile attackers.
    if flags.mut_rapid_vet
        && let Some(a_owner) = attacker_owner
        && mutator_matches_owner(
            scope,
            local_owner,
            a_owner,
            &world.houses,
            &world.house_alliances,
            &world.interner,
            Some(rules),
        )
        && world.substrate.entities.get(attacker_id).is_some_and(|a| {
            a.lifecycle.object_alive()
                && !a.death.is_dying()
                && a.category() != EntityCategory::Structure
        })
    {
        let xp = (damage.saturating_mul(4)).clamp(40, 2000);
        let _ = world.award_experience(attacker_id, xp, rules);
    }

    // 5) Thorns (25% reflection to attacker, reentrancy-guarded).
    if flags.mut_thorns
        && !world.debug_tools.thorns_active
        && let Some((t_owner, _, _, _, _, _, _)) = target_info
        && mutator_matches_owner(
            scope,
            local_owner,
            t_owner,
            &world.houses,
            &world.house_alliances,
            &world.interner,
            Some(rules),
        )
        && let Some(a_owner) = attacker_owner
        && a_owner != t_owner
        && !world.house_alliances.is_allied(&world.interner, t_owner, a_owner)
    {
        let reflect = (damage * 25 / 100).max(1);
        world.debug_tools.thorns_active = true;
        if let Some(attacker) = world.substrate.entities.get_mut(attacker_id)
            && attacker.lifecycle.object_alive()
            && !attacker.death.is_dying()
            && attacker.health.current() > 1
        {
            let next = (attacker.health.current() - reflect).max(1);
            attacker.health.set(next);
        }
        world.debug_tools.thorns_active = false;
    }
    // 6) Armory 2.0 Classic Refit Blueprint combat procs (offline only, unit-family scoped).
    if !world.debug_tools.thorns_active
        && !world
            .debug_tools
            .commander_profile
            .armory
            .slot_blueprints
            .is_empty()
    {
        use crate::sim::armory::ClassicRefitKind;
        use crate::sim::superweapon::invulnerability::is_invulnerable;
        let has_refit = |k: ClassicRefitKind| {
            world.debug_tools.commander_profile.armory.has_refit(k)
        };

        // Soviet Built-in Iron Curtain Refit: player vehicles <45% HP auto-trigger 6s (90f) real Iron Curtain (20s CD).
        if has_refit(ClassicRefitKind::SovietBuiltinIronRefit)
            && !entered_death
            && let Some((t_owner, _, _, cur_hp, type_ref, alive, dying)) = target_info
            && t_owner == local_owner
            && alive
            && !dying
            && cur_hp > 0
            && world
                .substrate
                .entities
                .get(target_id)
                .is_some_and(|e| e.category() == EntityCategory::Unit)
            && let Some(obj) = world.interner.object_type(type_ref, rules)
            && cur_hp * 100 < obj.strength.max(1) * 45
        {
            let cd_key = (target_id, ClassicRefitKind::SovietBuiltinIronRefit);
            let on_cd = world
                .debug_tools
                .refit_proc_cd
                .get(&cd_key)
                .is_some_and(|&until| frame < until);
            if !on_cd && let Some(target) = world.substrate.entities.get_mut(target_id) {
                apply_invulnerability(target, frame, 90, InvulnKind::IronCurtain);
                world
                    .debug_tools
                    .refit_proc_cd
                    .insert(cd_key, frame.saturating_add(300));
            }
        }

        // Player-offensive Classic Refits (require player attacker hitting hostile target;
        // guarded by `!thorns_active` so deferred splash hits never recursively re-enter).
        if !world.debug_tools.thorns_active
            && attacker_owner == Some(local_owner)
            && let Some((t_owner, tx, ty, cur_hp, t_type, alive, dying)) = target_info
            && t_owner != local_owner
            && !world
                .house_alliances
                .is_allied(&world.interner, local_owner, t_owner)
            && let Some((atk_cat, atk_name)) = world.substrate.entities.get(attacker_id).map(|a| {
                (
                    a.category(),
                    world.interner.resolve(a.type_ref()).to_owned(),
                )
            })
        {
            let target_cat = world
                .substrate
                .entities
                .get(target_id)
                .map(|e| e.category());
            let target_invuln = world
                .substrate
                .entities
                .get(target_id)
                .is_some_and(|e| is_invulnerable(e.invulnerability.as_ref(), frame));

            // Helper: apply lethal splash damage safely to hostile non-allied non-passive non-invulnerable targets.
            let mut deferred_direct_hits: Vec<(u64, i32)> = Vec::new();
            let collect_hostile_in_radius = |world: &Simulation, rad_sq: i32, max_targets: usize| -> Vec<u64> {
                let txi = i32::from(tx);
                let tyi = i32::from(ty);
                let mut scan_r = 1_i32;
                while scan_r * scan_r < rad_sq {
                    scan_r += 1;
                }
                scan_r += 1;
                let min_x = (txi - scan_r).max(0) as u16;
                let max_x = (txi + scan_r).min(i32::from(u16::MAX)) as u16;
                let min_y = (tyi - scan_r).max(0) as u16;
                let max_y = (tyi + scan_r).min(i32::from(u16::MAX)) as u16;
                let mut candidates: std::collections::BTreeSet<u64> =
                    std::collections::BTreeSet::new();
                let admits_hostile = |e: &crate::sim::game_entity::GameEntity| -> bool {
                    let eo = e.owner();
                    if e.stable_id() == target_id
                        || world.debug_tools.protected_entity_ids.contains(&e.stable_id())
                        || eo == local_owner
                        || world.house_alliances.is_allied(&world.interner, local_owner, eo)
                        || house_is_effective_passive(&world.houses, &world.interner, rules, eo)
                        || !e.lifecycle.object_alive()
                        || e.lifecycle.in_limbo()
                        || e.death.is_dying()
                        || e.health.current() <= 0
                        || is_invulnerable(e.invulnerability.as_ref(), frame)
                    {
                        return false;
                    }
                    let dx = i32::from(e.position.rx()) - txi;
                    let dy = i32::from(e.position.ry()) - tyi;
                    dx * dx + dy * dy <= rad_sq
                };
                for cy in min_y..=max_y {
                    for cx in min_x..=max_x {
                        let Some(cell_occ) = world.substrate.occupancy.get(cx, cy) else {
                            continue;
                        };
                        for layer in [
                            crate::sim::sim_geo::MovementLayer::Ground,
                            crate::sim::sim_geo::MovementLayer::Bridge,
                        ] {
                            for occ in cell_occ.iter_layer(layer) {
                                let eid = occ.entity_id;
                                if let Some(e) = world.substrate.entities.get(eid)
                                    && admits_hostile(e)
                                {
                                    candidates.insert(eid);
                                }
                            }
                        }
                    }
                }
                for &hid in world.houses.order() {
                    if hid == local_owner
                        || world.house_alliances.is_allied(&world.interner, local_owner, hid)
                        || house_is_effective_passive(&world.houses, &world.interner, rules, hid)
                    {
                        continue;
                    }
                    for &eid in world
                        .substrate
                        .entities
                        .owned_ids(hid, EntityCategory::Aircraft)
                    {
                        if let Some(e) = world.substrate.entities.get(eid)
                            && admits_hostile(e)
                        {
                            candidates.insert(eid);
                        }
                    }
                    let inf_ids = world
                        .substrate
                        .entities
                        .owned_ids(hid, EntityCategory::Infantry);
                    let veh_ids = world
                        .substrate
                        .entities
                        .owned_ids(hid, EntityCategory::Unit);
                    for &eid in inf_ids.iter().chain(veh_ids.iter()) {
                        if let Some(e) = world.substrate.entities.get(eid)
                            && !e.lifecycle.cell_marked()
                            && admits_hostile(e)
                        {
                            candidates.insert(eid);
                        }
                    }
                }
                candidates.into_iter().take(max_targets).collect()
            };

            // Side 3 Bio-Execute (<20% REAL max HP execute on hostile non-structures).
            if has_refit(ClassicRefitKind::Side3BioContagionRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::Side3BioContagionRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
                && !entered_death
                && alive
                && !dying
                && !target_invuln
                && cur_hp > 0
                && target_cat.is_some_and(|c| c != EntityCategory::Structure)
                && let Some(t_obj) = world.interner.object_type(t_type, rules)
                && cur_hp.saturating_mul(5) < t_obj.strength.max(1)
            {
                deferred_direct_hits.push((target_id, 999_999));
            }

            // Allied Cryo Refit: stack slow (-20%/stack in foot_speed) -> 3 stacks triggers 3s (45f) deep freeze +30% vuln.
            if has_refit(ClassicRefitKind::AlliedCryoRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::AlliedCryoRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
                && alive
                && !dying
            {
                let entry = world
                    .debug_tools
                    .refit_cryo_stacks
                    .entry(target_id)
                    .or_insert((0, 0));
                let stacks = if frame < entry.1 {
                    (entry.0 + 1).min(3)
                } else {
                    1
                };
                *entry = (stacks, frame.saturating_add(90));
                if stacks >= 3
                    && let Some(target) = world.substrate.entities.get_mut(target_id)
                {
                    target.apply_trainer_emp(45);
                }
            }

            // Allied US Optical Laser Refit: stacking armor shred (+8%/stack up to 6 stacks = +48% dmg taken).
            if has_refit(ClassicRefitKind::AlliedOpticalLaserRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::AlliedOpticalLaserRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
                && alive
                && !dying
            {
                let entry = world
                    .debug_tools
                    .refit_laser_shred
                    .entry(target_id)
                    .or_insert((0, 0));
                let stacks = if frame < entry.1 {
                    (entry.0 + 1).min(6)
                } else {
                    1
                };
                *entry = (stacks, frame.saturating_add(90));
            }

            // Side 3 Slow Beam Refit: 0.60x speed + -30% ROF for 5s (75f).
            if has_refit(ClassicRefitKind::Side3SlowBeamRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::Side3SlowBeamRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
                && alive
                && !dying
            {
                world
                    .debug_tools
                    .refit_magnetron_until
                    .insert(target_id, frame.saturating_add(75));
            }

            // Soviet Tesla EMP Refit: arc bounce (up to 2 nearby enemies) + 1.5s (22f) EMP stun (30f CD).
            if has_refit(ClassicRefitKind::SovietTeslaEmpRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::SovietTeslaEmpRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
            {
                let cd_key = (target_id, ClassicRefitKind::SovietTeslaEmpRefit);
                let on_cd = world
                    .debug_tools
                    .refit_proc_cd
                    .get(&cd_key)
                    .is_some_and(|&until| frame < until);
                if !on_cd {
                    world
                        .debug_tools
                        .refit_proc_cd
                        .insert(cd_key, frame.saturating_add(30));
                    if let Some(target) = world.substrate.entities.get_mut(target_id) {
                        target.apply_trainer_emp(22);
                    }
                    let splash = (damage / 2).max(1);
                    let bounced_ids = collect_hostile_in_radius(world, 12, 2);
                    for bid in bounced_ids {
                        if let Some(e) = world.substrate.entities.get_mut(bid) {
                            e.apply_trainer_emp(22);
                        }
                        deferred_direct_hits.push((bid, splash));
                    }
                }
            }

            // Side 4 EMP Pulse Refit: 2s (30f) real EMP stun on hit (60f per-target CD).
            if has_refit(ClassicRefitKind::Side4EmpPulseRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::Side4EmpPulseRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
                && alive
                && !dying
            {
                let cd_key = (target_id, ClassicRefitKind::Side4EmpPulseRefit);
                let on_cd = world
                    .debug_tools
                    .refit_proc_cd
                    .get(&cd_key)
                    .is_some_and(|&until| frame < until);
                if !on_cd && let Some(target) = world.substrate.entities.get_mut(target_id) {
                    target.apply_trainer_emp(30);
                    world
                        .debug_tools
                        .refit_proc_cd
                        .insert(cd_key, frame.saturating_add(60));
                }
            }

            // Independent area-splash refits (NO mutual-exclusion `else if`! Each keyed by `(attacker_id, kind)`).
            // 1) Soviet Nuclear Weapons Refit: 45% area splash + REAL residual radiation via `world.radiation` & `lighting_sources`!
            if has_refit(ClassicRefitKind::SovietNuclearWeaponsRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::SovietNuclearWeaponsRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
            {
                let cd_key = (attacker_id, ClassicRefitKind::SovietNuclearWeaponsRefit);
                let on_cd = world
                    .debug_tools
                    .refit_proc_cd
                    .get(&cd_key)
                    .is_some_and(|&until| frame < until);
                if !on_cd {
                    world
                        .debug_tools
                        .refit_proc_cd
                        .insert(cd_key, frame.saturating_add(15));
                    let splash = (damage.saturating_mul(45) / 100).max(1);
                    for sid in collect_hostile_in_radius(world, 7, 16) {
                        deferred_direct_hits.push((sid, splash));
                    }
                    let mut light_deltas = Vec::new();
                    world.radiation.apply_detonation(
                        crate::sim::radiation::RadDetonation {
                            rx: tx,
                            ry: ty,
                            rad_level: 250,
                            spread: 2,
                            rad_type: None,
                            firing_house: Some(local_owner),
                            invoker: Some(attacker_id),
                        },
                        frame,
                        &world.session.theater(),
                        rules,
                        world.map.resolved_terrain.as_ref(),
                        &mut light_deltas,
                    );
                    world.lighting_sources.apply_radiation_deltas(light_deltas);
                }
            }

            // 2) Side 3 Energy Splash Refit: 50% 2.5-cell area splash.
            if has_refit(ClassicRefitKind::Side3EnergySplashRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::Side3EnergySplashRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
            {
                let cd_key = (attacker_id, ClassicRefitKind::Side3EnergySplashRefit);
                let on_cd = world
                    .debug_tools
                    .refit_proc_cd
                    .get(&cd_key)
                    .is_some_and(|&until| frame < until);
                if !on_cd {
                    world
                        .debug_tools
                        .refit_proc_cd
                        .insert(cd_key, frame.saturating_add(15));
                    let splash = (damage.saturating_mul(50) / 100).max(1);
                    for sid in collect_hostile_in_radius(world, 7, 16) {
                        deferred_direct_hits.push((sid, splash));
                    }
                }
            }

            // 3) Side 4 Heavy Defense Refit: 45% 2.5-cell plasma splash.
            if has_refit(ClassicRefitKind::Side4HeavyDefenseRefit)
                && refit_matches_attacker(
                    ClassicRefitKind::Side4HeavyDefenseRefit,
                    atk_cat,
                    &atk_name,
                    rules,
                )
            {
                let cd_key = (attacker_id, ClassicRefitKind::Side4HeavyDefenseRefit);
                let on_cd = world
                    .debug_tools
                    .refit_proc_cd
                    .get(&cd_key)
                    .is_some_and(|&until| frame < until);
                if !on_cd {
                    world
                        .debug_tools
                        .refit_proc_cd
                        .insert(cd_key, frame.saturating_add(15));
                    let splash = (damage.saturating_mul(45) / 100).max(1);
                    for sid in collect_hostile_in_radius(world, 7, 16) {
                        deferred_direct_hits.push((sid, splash));
                    }
                }
            }

            // Deliver all lethal splash / execute hits through the native damage receiver
            // (reentrancy-guarded via `thorns_active`) so kills trigger proper explosions & cleanup!
            if !deferred_direct_hits.is_empty() {
                let wh_name = if rules.warhead("SA").is_some() {
                    "SA"
                } else {
                    "HE"
                };
                let wh = world.interner.intern(wh_name);
                let mut effects = crate::sim::world::FrameEffects::empty();
                world.debug_tools.thorns_active = true;
                for (sid, dmg_amt) in deferred_direct_hits {
                    if world
                        .substrate
                        .entities
                        .get(sid)
                        .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying())
                    {
                        let ev = crate::sim::combat::EntityDamageEvent::direct_receiver(
                            sid,
                            dmg_amt,
                            0,
                            attacker_id,
                            Some(local_owner),
                            wh,
                            crate::sim::combat::ReceiverCallFlags {
                                ignore_defenses: dmg_amt >= 900_000,
                                arg6: false,
                            },
                        );
                        world.commit_direct_damage_receiver(rules, None, ev, &mut effects);
                    }
                }
                world.debug_tools.thorns_active = false;
            }
        }
    }
}

pub(crate) fn debug_flags_for(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
) -> CheatFlags {
    if trainer_available(session, debug_tools, houses) && debug_tools.owner == Some(owner) {
        debug_tools.flags
    } else {
        CheatFlags::default()
    }
}

/// Whether `sw_id` names a user-launchable superweapon in `rules` (excludes
/// internal second-stage `PostClick` entries like Chrono Warp, `NoEffect`
/// placeholders, and Ares-only kinds when Ares extensions are inactive).
pub fn trainer_superweapon_launchable<'a>(
    rules: &'a crate::rules::ruleset::RuleSet,
    sw_id: &str,
) -> Option<&'a crate::rules::superweapon_type::SuperWeaponType> {
    use crate::rules::superweapon_type::SuperWeaponKind;
    let sw = rules.super_weapon(sw_id)?;
    if sw.post_click || sw.kind == SuperWeaponKind::NoEffect {
        return None;
    }
    if !rules.ares_form() && sw.kind.is_extension() && sw.kind != SuperWeaponKind::IonCannon {
        return None;
    }
    Some(sw)
}

/// Whether the offline trainer actively granted `sw_type_id` to `owner` (used to
/// allow building-less Nuclear Missile drops and cross-faction Ares launches
/// without altering normal gameplay or triggers).
pub(crate) fn trainer_allows_superweapon(
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
    sw_type_id: InternedId,
) -> bool {
    trainer_available(session, debug_tools, houses)
        && debug_tools.owner == Some(owner)
        && debug_tools
            .granted_supers
            .iter()
            .any(|grant| grant.type_id == sw_type_id)
}

/// Filter at the shared entity receiver boundary. Bypass applies only to
/// positive damage; heals remain intact. Real invulnerability is untouched.
pub(crate) fn debug_damage_event(
    entities: &EntityStore,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    interner: &crate::sim::intern::StringInterner,
    rules: &crate::rules::ruleset::RuleSet,
    mut event: crate::sim::combat::EntityDamageEvent,
) -> Option<crate::sim::combat::EntityDamageEvent> {
    if event.damage < 0 {
        if trainer_available(session, debug_tools, houses)
            && let Some(local_owner) = debug_tools.owner
        {
            let mult = debug_tools.flags.heal_rate_multiplier() as i32;
            if mult > 1 {
                let target_is_local = entities
                    .get(event.target_id)
                    .is_some_and(|t| t.owner() == local_owner);
                let source_is_local = event
                    .source_house
                    .or_else(|| entities.get(event.attacker_id).map(|e| e.owner()))
                    == Some(local_owner);
                if target_is_local || source_is_local {
                    event.damage = event.damage.saturating_mul(mult);
                }
            }
        }
        return Some(event);
    }
    if event.damage == 0 {
        return Some(event);
    }
    if trainer_available(session, debug_tools, houses)
        && debug_tools.protected_entity_ids.contains(&event.target_id)
    {
        return None;
    }
    if entities.get(event.target_id).is_some_and(|target| {
        debug_flags_for(session, debug_tools, houses, target.owner()).invincible
    }) {
        return None;
    }
    let source = event
        .source_house
        .or_else(|| entities.get(event.attacker_id).map(|e| e.owner()));
    if let Some(source) = source {
        let src_flags = debug_flags_for(session, debug_tools, houses, source);
        let friendly_fire = entities
            .get(event.target_id)
            .is_some_and(|target| target.owner() == source);
        if src_flags.one_hit_kill && !friendly_fire {
            event.damage = 999_999;
        } else {
            event.damage = event
                .damage
                .saturating_mul(i32::from(src_flags.damage_scale.max(1)));
        }
    }
    // Overcap Veterancy Lv.3-5 firepower & damage reduction + Commander Armory / Enemy AI Mutation modifiers (offline only).
    if trainer_available(session, debug_tools, houses)
        && let Some(local_owner) = debug_tools
            .owner
            .or_else(|| debug_local_owner(session, houses))
    {
        if event.damage < 900_000 {
            let atk_overcap = trainer_overcap_rank_for(debug_tools, event.attacker_id);
            match atk_overcap {
                3 => {
                    event.damage = (event.damage.saturating_mul(125) / 100).max(event.damage + 1);
                }
                4 => {
                    event.damage = (event.damage.saturating_mul(155) / 100).max(event.damage + 1);
                }
                5 => {
                    event.damage = event.damage.saturating_mul(2);
                }
                _ => {}
            }
        }
        let tgt_overcap = trainer_overcap_rank_for(debug_tools, event.target_id);
        match tgt_overcap {
            3 => {
                event.damage = (event.damage.saturating_mul(85) / 100).max(1);
            }
            4 => {
                event.damage = (event.damage.saturating_mul(70) / 100).max(1);
            }
            5 => {
                event.damage = (event.damage.saturating_mul(55) / 100).max(1);
            }
            _ => {}
        }
        let armory = &debug_tools.commander_profile.armory;
        let emut = debug_tools.commander_profile.enemy_mutations;
        let frame = session.binary_frame();
        if let Some(src) = source {
            if src == local_owner && armory.perk_ap_shells && event.damage < 900_000 {
                event.damage = (event.damage.saturating_mul(5) / 4).max(event.damage + 1);
            } else if emut.enemy_damage_boost
                && src != local_owner
                && event.damage < 900_000
                && !debug_tools.helper_ai_houses.contains(&src)
                && houses.get(&src).is_some_and(|h| !h.is_human())
                && !house_is_effective_passive(houses, interner, rules, src)
            {
                event.damage = (event.damage.saturating_mul(3) / 2)
                    .max(event.damage.saturating_add(1));
            }
        }
        // Enemy Mutator 2.0 Avenger (`复仇战士`): +20% damage dealt / -10% damage taken per stack (gated on toggle!).
        if emut.avenger {
            if event.damage < 900_000
                && let Some(&atk_stacks) = debug_tools.enemy_avenger_stacks.get(&event.attacker_id)
                && atk_stacks > 0
            {
                let pct = 100 + i32::from(atk_stacks.min(5)) * 20;
                event.damage = (event.damage.saturating_mul(pct) / 100).max(event.damage + 1);
            }
            if event.damage < 900_000
                && let Some(&tgt_stacks) = debug_tools.enemy_avenger_stacks.get(&event.target_id)
                && tgt_stacks > 0
            {
                let pct = (100 - i32::from(tgt_stacks.min(5)) * 10).max(50);
                event.damage = (event.damage.saturating_mul(pct) / 100).max(1);
            }
        }
        // Armory 2.0: Allied Cryo deep-freeze vulnerability (+30%) & Optical Laser armor shred (+8%/stack up to +48%).
        if event.damage < 900_000 {
            if let Some(&(stacks, until)) = debug_tools.refit_cryo_stacks.get(&event.target_id)
                && stacks >= 3
                && frame < until
            {
                event.damage = (event.damage.saturating_mul(130) / 100).max(event.damage + 1);
            }
            if let Some(&(stacks, until)) = debug_tools.refit_laser_shred.get(&event.target_id)
                && stacks > 0
                && frame < until
            {
                let pct = 100 + i32::from(stacks.min(6)) * 8;
                event.damage = (event.damage.saturating_mul(pct) / 100).max(event.damage + 1);
            }
        }
        if let Some(target_ent) = entities.get(event.target_id) {
            let target_owner = target_ent.owner();
            if target_owner == local_owner {
                if armory.perk_composite_armor {
                    event.damage = (event.damage.saturating_mul(4) / 5).max(1);
                }
                // Armory 2.0: Allied Refractive Armor Refit (-25% damage taken on mobile units).
                if target_ent.category() != crate::map::entities::EntityCategory::Structure
                    && armory
                        .has_refit(crate::sim::armory::ClassicRefitKind::AlliedRefractiveArmorRefit)
                {
                    event.damage = (event.damage.saturating_mul(75) / 100).max(1);
                }
            } else if emut.enemy_armor_boost
                && target_owner != local_owner
                && !debug_tools.helper_ai_houses.contains(&target_owner)
                && houses.get(&target_owner).is_some_and(|h| !h.is_human())
                && !house_is_effective_passive(houses, interner, rules, target_owner)
            {
                event.damage = (event.damage.saturating_mul(2) / 3).max(1);
            }
        }
    }
    Some(event)
}

#[cfg(feature = "debug-tools")]
impl Simulation {
    pub fn debug_event_logging(&self) -> bool {
        debug_event_logging(&self.debug_tools)
    }
}

#[cfg(feature = "debug-tools")]
pub fn debug_event_logging(debug_tools: &DebugTools) -> bool {
    debug_tools.event_logging
}

#[cfg(feature = "debug-tools")]
impl Simulation {
    pub fn set_debug_event_logging(&mut self, enabled: bool) {
        set_debug_event_logging(
            &mut self.substrate,
            &self.session,
            &mut self.debug_tools,
            &self.houses,
            enabled,
        )
    }
}

#[cfg(feature = "debug-tools")]
pub fn set_debug_event_logging(
    substrate: &mut ObjectSubstrate,
    session: &ScenarioSession,
    debug_tools: &mut DebugTools,
    houses: &Houses,
    enabled: bool,
) {
    debug_tools.event_logging = enabled && trainer_available(session, &*debug_tools, houses);
    Simulation::refresh_debug_event_selection(&mut *debug_tools, &mut *substrate);
}

#[cfg(feature = "debug-tools")]
impl Simulation {
    fn refresh_debug_event_selection(
        debug_tools: &mut DebugToolsState,
        substrate: &mut ObjectSubstrate,
    ) {
        if !debug_tools.event_logging && debug_tools.logged_entities.is_empty() {
            return;
        }
        let selected: Vec<_> = if debug_tools.event_logging {
            substrate
                .entities
                .values()
                .filter(|e| e.seldom.selection.is_selected())
                .take(crate::sim::debug_event_log::DEBUG_EVENT_ENTITY_LIMIT)
                .map(|e| e.stable_id())
                .collect()
        } else {
            Vec::new()
        };
        if selected == debug_tools.logged_entities {
            return;
        }
        let old = std::mem::replace(&mut debug_tools.logged_entities, selected.clone());
        for id in old {
            if !selected.contains(&id)
                && let Some(entity) = substrate.entities.get_mut(id)
            {
                entity.set_debug_logging(false);
            }
        }
        for id in selected {
            if let Some(entity) = substrate.entities.get_mut(id) {
                entity.set_debug_logging(true);
            }
        }
    }
}

#[cfg(all(test, tests_sim_c_g))]
mod tests {
    use super::*;
    use crate::sim::game_entity::GameEntity;
    use crate::sim::house_state::HouseState;

    fn simulation() -> (Simulation, InternedId) {
        let mut sim = Simulation::new();
        let owner = sim.interner.intern("Allies");
        sim.houses
            .register(HouseState::new(owner, 0, None, true, 500, 10));
        sim.session.set_current_house_for_test(Some(owner));
        (sim, owner)
    }

    fn offline() -> (Simulation, InternedId) {
        let (mut sim, owner) = simulation();
        sim.set_debug_session_context(DebugSessionContext::Offline);
        (sim, owner)
    }

    #[test]
    fn disabled_controls_and_inspection_leave_saved_state_and_hash_unchanged() {
        let (mut sim, owner) = offline();
        let ty = sim.interner.intern("E1");
        let mut entity = GameEntity::new_at_frame_zero_for_test(
            1,
            1,
            1,
            0,
            0,
            owner,
            crate::sim::combat::Health::new(100),
            ty,
            crate::map::entities::EntityCategory::Infantry,
            0,
            1,
            false,
        );
        entity.seldom.selection.set_selected_for_test(true);
        sim.substrate.entities.insert(entity);
        let hash = sim.state_hash();
        let before = crate::util::save_codec::serialize(&sim).unwrap();
        sim.set_cheat_flags(CheatFlags::default()).unwrap();
        #[cfg(feature = "debug-tools")]
        set_debug_event_logging(
            &mut sim.substrate,
            &sim.session,
            &mut sim.debug_tools,
            &sim.houses,
            true,
        );
        sim.apply_debug_tools(crate::rules::ruleset::RuleSet::empty_for_test());
        #[cfg(feature = "debug-tools")]
        assert!(sim.entities().get(1).unwrap().debug_log().is_some());
        assert_eq!(sim.state_hash(), hash);
        assert_eq!(crate::util::save_codec::serialize(&sim).unwrap(), before);
        let restored: Simulation = crate::util::save_codec::deserialize(&before).unwrap();
        assert!(!trainer_available(
            &restored.session,
            &restored.debug_tools,
            &restored.houses
        ));
        #[cfg(feature = "debug-tools")]
        assert!(!debug_event_logging(&restored.debug_tools));
        assert!(!trainer_modified(&restored.debug_tools));
        #[cfg(feature = "debug-tools")]
        assert!(restored.entities().get(1).unwrap().debug_log().is_none());
    }

    #[test]
    fn replay_batch_revokes_trainer_before_any_queued_work() {
        let (mut sim, owner) = offline();
        sim.set_cheat_flags(CheatFlags {
            infinite_money: true,
            money_target: 5000,
            ..Default::default()
        })
        .unwrap();
        let _ = sim.take_due_replay_commands([]);
        assert!(!trainer_available(
            &sim.session,
            &sim.debug_tools,
            &sim.houses
        ));
        sim.apply_debug_tools(crate::rules::ruleset::RuleSet::empty_for_test());
        assert_eq!(sim.houses[&owner].economy().credits(), 500);
    }

    #[test]
    fn invincibility_and_damage_scale_apply_at_receiver_without_timer_writes() {
        use crate::sim::combat::{EntityDamageEvent, Health, ReceiverCallFlags};
        use crate::sim::superweapon::invulnerability::{InvulnKind, apply_invulnerability};
        let rules=crate::rules::ruleset::RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str("[InfantryTypes]\n0=E1\n[E1]\nStrength=100\nArmor=none\n[Warheads]\n0=SA\n[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n")).unwrap();
        let (mut sim, owner) = offline();
        let other = sim.interner.intern("Enemy");
        sim.houses
            .register(HouseState::new(other, 1, None, false, 0, 10));
        let ty = sim.interner.intern("E1");
        let warhead = sim.interner.intern("SA");
        for (id, house) in [(1, owner), (2, other)] {
            sim.substrate
                .entities
                .insert(GameEntity::new_at_frame_zero_for_test(
                    id,
                    1,
                    1,
                    0,
                    0,
                    house,
                    Health::new(100),
                    ty,
                    crate::map::entities::EntityCategory::Infantry,
                    0,
                    1,
                    false,
                ));
        }
        let hit = |target, attacker, source, damage| {
            EntityDamageEvent::direct_receiver(
                target,
                damage,
                0,
                attacker,
                Some(source),
                warhead,
                ReceiverCallFlags {
                    ignore_defenses: false,
                    arg6: false,
                },
            )
        };
        sim.set_cheat_flags(CheatFlags {
            invincible: true,
            damage_scale: 3,
            ..Default::default()
        })
        .unwrap();
        sim.commit_direct_damage_receiver(
            &rules,
            None,
            hit(1, 2, other, 10),
            &mut crate::sim::world::FrameEffects::default(),
        );
        assert_eq!(sim.entities().get(1).unwrap().health.current(), 100);
        assert!(sim.entities().get(1).unwrap().invulnerability.is_none());
        sim.commit_direct_damage_receiver(
            &rules,
            None,
            hit(2, 1, owner, 10),
            &mut crate::sim::world::FrameEffects::default(),
        );
        assert_eq!(sim.entities().get(2).unwrap().health.current(), 70);
        let entity = sim.substrate.entities.get_mut(1).unwrap();
        apply_invulnerability(entity, 0, 300, InvulnKind::IronCurtain);
        let original = crate::util::save_codec::serialize(&entity.invulnerability).unwrap();
        sim.apply_debug_tools(&rules);
        sim.set_cheat_flags(CheatFlags::default()).unwrap();
        assert_eq!(
            crate::util::save_codec::serialize(&sim.entities().get(1).unwrap().invulnerability)
                .unwrap(),
            original
        );
    }
    #[test]
    fn replay_context_cannot_be_reopened_by_offline_refresh() {
        let (mut sim, _) = offline();
        sim.set_debug_session_context(DebugSessionContext::Replay);
        sim.clear_debug_tools();
        sim.set_debug_session_context(DebugSessionContext::Offline);
        #[cfg(feature = "debug-tools")]
        set_debug_event_logging(
            &mut sim.substrate,
            &sim.session,
            &mut sim.debug_tools,
            &sim.houses,
            true,
        );
        assert!(!trainer_available(
            &sim.session,
            &sim.debug_tools,
            &sim.houses
        ));
        #[cfg(feature = "debug-tools")]
        assert!(!debug_event_logging(&sim.debug_tools));
        assert_eq!(
            sim.request_trainer_action(TrainerAction::HealAll),
            Err(DebugToolsError::Unavailable)
        );
    }

    #[test]
    fn heal_and_veterancy_actions_are_owned_and_consumed_once() {
        let rules =
            crate::rules::ruleset::RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(
                "[InfantryTypes]\n0=E1\n[E1]\nStrength=100\n",
            ))
            .unwrap();
        let (mut sim, owner) = offline();
        let enemy = sim.interner.intern("Enemy");
        let ty = sim.interner.intern("E1");
        for (id, house) in [(1, owner), (2, enemy)] {
            sim.substrate
                .entities
                .insert(GameEntity::new_at_frame_zero_for_test(
                    id,
                    1,
                    1,
                    0,
                    0,
                    house,
                    crate::sim::combat::Health::new(10),
                    ty,
                    crate::map::entities::EntityCategory::Infantry,
                    0,
                    1,
                    false,
                ));
        }
        sim.request_trainer_action(TrainerAction::HealAll).unwrap();
        sim.request_trainer_action(TrainerAction::VeteranAll)
            .unwrap();
        sim.apply_debug_tools(&rules);
        assert_eq!(sim.entities().get(1).unwrap().health.current(), 100);
        assert_eq!(sim.entities().get(1).unwrap().veterancy.rank(), 200);
        assert_eq!(sim.entities().get(2).unwrap().health.current(), 10);
        assert_eq!(sim.entities().get(2).unwrap().veterancy.rank(), 0);
        sim.substrate.entities.get_mut(1).unwrap().health.set(50);
        sim.apply_debug_tools(&rules);
        assert_eq!(
            sim.entities().get(1).unwrap().health.current(),
            50,
            "action was consumed once"
        );
    }

    #[test]
    fn superweapon_action_charges_only_granted_unheld_local_instances() {
        let rules=crate::rules::ruleset::RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str("[SuperWeaponTypes]\n0=TestSpecial\n[TestSpecial]\nType=ChronoSphere\nRechargeTime=5\n")).unwrap();
        let (mut sim, owner) = offline();
        let ty = sim.interner.intern("TestSpecial");
        let mut instance = crate::sim::superweapon::SuperWeaponInstance::new(ty, owner, 0);
        instance.set_is_active_for_test(true);
        sim.super_weapons
            .map_mut_for_test()
            .entry(owner)
            .or_default()
            .insert(ty, instance);
        sim.request_trainer_action(TrainerAction::SuperweaponsReady)
            .unwrap();
        sim.apply_debug_tools(&rules);
        assert!(sim.super_weapons[&owner][&ty].is_ready());
        let instance = sim
            .super_weapons
            .map_mut_for_test()
            .get_mut(&owner)
            .unwrap()
            .get_mut(&ty)
            .unwrap();
        instance.set_is_ready_for_test(false);
        instance.set_is_suspended_for_test(true);
        sim.request_trainer_action(TrainerAction::SuperweaponsReady)
            .unwrap();
        sim.apply_debug_tools(&rules);
        assert!(!sim.super_weapons[&owner][&ty].is_ready());
    }
    #[test]
    fn healing_a_structure_requests_power_and_radar_refresh_once() {
        let rules =
            crate::rules::ruleset::RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(
                "[BuildingTypes]\n0=GAPOWR\n[GAPOWR]\nStrength=100\nPower=200\n",
            ))
            .unwrap();
        let (mut sim, owner) = offline();
        let ty = sim.interner.intern("GAPOWR");
        let entity = GameEntity::new_at_frame_zero_for_test(
            1,
            1,
            1,
            0,
            0,
            owner,
            crate::sim::combat::Health::new(50),
            ty,
            crate::map::entities::EntityCategory::Structure,
            0,
            1,
            false,
        );
        sim.substrate.entities.insert(entity);
        sim.power_states.map_mut_for_test().insert(
            owner,
            crate::sim::power_system::PowerState::settled_for_test(),
        );
        sim.request_trainer_action(TrainerAction::HealAll).unwrap();
        sim.apply_debug_tools(&rules);
        assert_eq!(sim.entities().get(1).unwrap().health.current(), 100);
        assert!(sim.power_states[&owner].power_recheck_for_test());
        assert!(sim.power_states[&owner].radar_recheck_for_test());
        sim.power_states.map_mut_for_test().insert(
            owner,
            crate::sim::power_system::PowerState::settled_for_test(),
        );
        sim.apply_debug_tools(&rules);
        assert!(!sim.power_states[&owner].power_recheck_for_test());
    }

    #[test]
    fn clearing_tech_flags_requests_existing_house_strip_recheck_once() {
        for flags in [
            CheatFlags {
                tech_all: true,
                ..Default::default()
            },
            CheatFlags {
                tech_boost: true,
                ..Default::default()
            },
        ] {
            let (mut sim, owner) = offline();
            sim.set_cheat_flags(flags).unwrap();
            sim.houses.get_mut(&owner).unwrap().take_tech_recheck();
            assert!(!sim.houses[&owner].tech_recheck_pending());
            sim.set_debug_session_context(DebugSessionContext::Network);
            assert!(sim.houses.get_mut(&owner).unwrap().take_tech_recheck());
            sim.clear_debug_tools();
            assert!(!sim.houses[&owner].tech_recheck_pending());
        }
    }

    #[test]
    fn promote_selected_promotes_only_selected_friendly_non_structures() {
        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        let (mut sim, owner) = offline();
        let enemy = sim.interner.intern("Enemy");
        let inf = sim.interner.intern("E1");
        let bld = sim.interner.intern("GAPOWR");
        assert!(!sim.trainer_can_promote_selected());
        for (id, house, ty, cat, selected) in [
            (1, owner, inf, crate::map::entities::EntityCategory::Infantry, true),
            (2, owner, inf, crate::map::entities::EntityCategory::Infantry, false),
            (3, enemy, inf, crate::map::entities::EntityCategory::Infantry, true),
            (4, owner, bld, crate::map::entities::EntityCategory::Structure, true),
        ] {
            let mut entity = GameEntity::new_at_frame_zero_for_test(
                id,
                1,
                1,
                0,
                0,
                house,
                crate::sim::combat::Health::new(100),
                ty,
                cat,
                0,
                1,
                false,
            );
            if selected {
                entity.seldom.selection.set_selected_for_test(true);
            }
            sim.substrate.entities.insert(entity);
        }
        assert!(sim.trainer_can_promote_selected());
        // E3: PromoteSelected steps +1 cleanly (0 -> 100 Veteran -> 200 Elite).
        sim.request_trainer_action(TrainerAction::PromoteSelected)
            .unwrap();
        sim.apply_debug_tools(rules);
        assert_eq!(sim.entities().get(1).unwrap().veterancy.rank(), 100);
        assert!(sim.trainer_can_promote_selected());
        sim.request_trainer_action(TrainerAction::PromoteSelected)
            .unwrap();
        sim.apply_debug_tools(rules);
        // A selected elite unit, enemy and building cannot be promoted further without overcap.
        assert!(!sim.trainer_can_promote_selected());
        assert_eq!(sim.entities().get(1).unwrap().veterancy.rank(), 200);
        assert_eq!(sim.entities().get(2).unwrap().veterancy.rank(), 0);
        assert_eq!(sim.entities().get(3).unwrap().veterancy.rank(), 0);
        assert_eq!(sim.entities().get(4).unwrap().veterancy.rank(), 0);
    }

    #[test]
    fn trainer_credit_helpers_clamp_and_require_offline_context() {
        let (mut sim, owner) = offline();
        assert_eq!(sim.trainer_add_credits(10_000), Ok(10_500));
        assert_eq!(sim.houses[&owner].economy().credits(), 10_500);
        assert_eq!(sim.trainer_set_credits(2_500), Ok(2_500));
        assert_eq!(sim.houses[&owner].economy().credits(), 2_500);
        assert_eq!(sim.trainer_set_credits(i32::MAX), Ok(MAX_MONEY_TARGET));
        assert_eq!(sim.trainer_add_credits(50_000), Ok(MAX_MONEY_TARGET));

        sim.set_debug_session_context(DebugSessionContext::Network);
        assert_eq!(sim.debug_session_context(), DebugSessionContext::Network);
        assert_eq!(
            sim.trainer_add_credits(1_000),
            Err(DebugToolsError::Unavailable)
        );
        assert_eq!(
            sim.trainer_set_credits(1_000),
            Err(DebugToolsError::Unavailable)
        );
    }

    #[test]
    fn observer_house_is_rejected_even_in_offline_context() {
        let (mut sim, owner) = offline();
        sim.session.install_multiplayer_house_identity(
            crate::skirmish_modes::MpModeClass::Battle,
            vec![owner],
        );
        assert!(!sim.trainer_available());
        assert_eq!(
            sim.set_cheat_flags(CheatFlags {
                reveal_map: true,
                ..Default::default()
            }),
            Err(DebugToolsError::NoLocalHouse)
        );
        assert_eq!(
            sim.trainer_add_credits(1_000),
            Err(DebugToolsError::NoLocalHouse)
        );
        assert_eq!(
            sim.trainer_set_credits(1_000),
            Err(DebugToolsError::NoLocalHouse)
        );
        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        assert_eq!(
            sim.trainer_spawn_units("E1", 1, None, None, rules),
            Err("VERA:CheatUnavailable")
        );
    }

    #[test]
    fn lockstep_topology_is_rejected_even_in_offline_context() {
        let (mut sim, _owner) = offline();
        sim.session
            .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::Lan);
        assert!(!sim.trainer_available());
        assert_eq!(
            trainer_unavailable_reason(&sim.session, &sim.debug_tools, &sim.houses),
            Some("Trainer is disabled in network sessions")
        );
        assert_eq!(
            sim.set_cheat_flags(CheatFlags {
                instant_build: true,
                ..Default::default()
            }),
            Err(DebugToolsError::Unavailable)
        );
    }

    #[test]
    fn trainer_add_credits_negative_from_i32_min_does_not_overflow() {
        let (mut sim, owner) = offline();
        let current = sim.houses[&owner].economy().credits();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .economy_mut()
            .add_credits(i32::MIN.wrapping_sub(current));
        assert_eq!(sim.houses[&owner].economy().credits(), i32::MIN);
        assert_eq!(sim.trainer_add_credits(-100), Ok(i32::MIN));
        assert_eq!(sim.trainer_add_credits(100), Ok(i32::MIN + 100));
    }

    #[test]
    fn trainer_spawn_units_validates_target_house_and_accepts_up_to_2000() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[VehicleTypes]\n0=MTNK\n\
                 [MTNK]\nStrength=300\nSpeed=5\nSpeedType=Track\nMovementZone=Normal\n\
                 Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
                 [Clear]\nTrack=100%\n",
            ),
        )
        .unwrap();
        assert!(crate::sim::skirmish_cheats::skirmish_spawn_type(&rules, "MTNK", 2_000).is_ok());
        assert_eq!(
            crate::sim::skirmish_cheats::skirmish_spawn_type(&rules, "MTNK", 2_001).err(),
            Some("VERA:CheatUsage")
        );

        let (mut sim, owner) = offline();
        let enemy = sim.interner.intern("Soviet");
        let obs = sim.interner.intern("Observer");
        sim.houses
            .register(HouseState::new(enemy, 1, None, false, 500, 10));
        sim.houses
            .register(HouseState::new(obs, 2, None, false, 0, 10));
        sim.session.install_multiplayer_house_identity(
            crate::skirmish_modes::MpModeClass::Battle,
            vec![obs],
        );

        // Unknown, observer, and defeated target houses are rejected without
        // marking the simulation trainer-modified.
        assert_eq!(
            sim.can_trainer_spawn_units("MTNK", 10, None, Some("DoesNotExist"), &rules),
            Err("VERA:CheatUnavailable")
        );
        assert_eq!(
            sim.trainer_spawn_units("MTNK", 10, None, Some("DoesNotExist"), &rules),
            Err("VERA:CheatUnavailable")
        );
        assert_eq!(
            sim.trainer_spawn_units("MTNK", 10, None, Some("Observer"), &rules),
            Err("VERA:CheatUnavailable")
        );
        // Valid living enemy house passes recipient validation (only fails on empty map bounds)
        // and STILL leaves `trainer_modified()` false because nothing executed.
        assert_eq!(
            sim.can_trainer_spawn_units("MTNK", 2_000, None, Some("Soviet"), &rules),
            Err("VERA:CheatNoBase")
        );
        assert_eq!(
            sim.trainer_spawn_units("MTNK", 2_000, None, Some("Soviet"), &rules),
            Err("VERA:CheatNoBase")
        );
        assert_eq!(
            sim.trainer_spawn_units("MTNK", 10, Some((5, 5)), Some("Soviet"), &rules),
            Err("VERA:CheatPointAtMap")
        );
        sim.houses.get_mut(&enemy).unwrap().mark_defeated();
        assert_eq!(
            sim.trainer_spawn_units("MTNK", 10, None, Some("Soviet"), &rules),
            Err("VERA:CheatUnavailable")
        );
        assert!(!sim.trainer_modified());
        // Offline session stays 100% inert (no bound owner) until a sandbox action succeeds!
        assert_eq!(sim.debug_tools.owner, None);
        let _ = owner;
    }

    #[test]
    fn trainer_spawn_units_assigns_non_local_house_and_places_over_1000_units() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[VehicleTypes]\n0=MTNK\n\
                 [MTNK]\nStrength=300\nSpeed=5\nSpeedType=Track\nMovementZone=Normal\n\
                 Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
                 [Clear]\nTrack=100%\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let enemy = sim.interner.intern("Soviet");
        sim.houses
            .register(HouseState::new(enemy, 1, None, false, 500, 10));
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(128, 128);
        sim.install_resolved_terrain_for_new_map(terrain);
        sim.set_playfield_bounds_for_test(Some(
            crate::map::playfield::PlayfieldBounds::from_normalized_local_size(64, 2, 2, 60, 60),
        ));

        let effect = sim
            .trainer_spawn_units("MTNK", 1_100, Some((64, 64)), Some("Soviet"), &rules)
            .expect("should spawn 1,100 vehicles for target house");
        assert_eq!(
            effect,
            crate::sim::skirmish_cheats::CheatEffect::Spawned {
                placed: 1_100,
                requested: 1_100,
                type_id: "MTNK".to_owned(),
            }
        );
        assert!(sim.trainer_modified());
        assert_eq!(sim.debug_tools.owner, Some(owner));
        let enemy_units = sim
            .entities()
            .values()
            .filter(|e| e.owner() == enemy && e.is_live_on_map())
            .count();
        let local_units = sim
            .entities()
            .values()
            .filter(|e| e.owner() == owner && e.is_live_on_map())
            .count();
        assert_eq!(enemy_units, 1_100);
        assert_eq!(local_units, 0);
    }

    fn superweapon_test_rules() -> crate::rules::ruleset::RuleSet {
        crate::rules::ruleset::RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(
            "\
[SuperWeaponTypes]
0=NukeSpecial
1=IronCurtainSpecial
2=LightningStormSpecial
3=ChronoSphereSpecial
4=ChronoWarpSpecial
5=DummySpecial
[BuildingTypes]
0=GAIRON
[Warheads]
0=NUKE
[Projectiles]
0=NukeDown
[NukeSpecial]
Name=Nuclear Missile
Type=MultiMissile
Action=Nuke
RechargeTime=5
IsPowered=yes
DisableableFromShell=yes
[IronCurtainSpecial]
Name=Iron Curtain
Type=IronCurtain
Action=IronCurtain
RechargeTime=5
IsPowered=yes
DisableableFromShell=yes
[LightningStormSpecial]
Name=Lightning Storm
Type=LightningStorm
Action=LightningStorm
RechargeTime=5
IsPowered=yes
DisableableFromShell=yes
[ChronoSphereSpecial]
Name=Chronosphere
Type=ChronoSphere
Action=ChronoSphere
PreClick=yes
RechargeTime=5
IsPowered=yes
DisableableFromShell=yes
[ChronoWarpSpecial]
Name=Chrono Warp
Type=ChronoWarp
Action=ChronoWarp
PostClick=yes
PreDependent=ChronoSphere
RechargeTime=1
IsPowered=no
[DummySpecial]
Name=Dummy
Type=NoEffect
Action=None
RechargeTime=1
[GAIRON]
Name=Iron Curtain Device
Strength=1000
SuperWeapon=IronCurtainSpecial
Primary=NukePayload
[NukePayload]
Damage=600
Projectile=NukeDown
Warhead=NUKE
Speed=100
[NukeDown]
Vertical=yes
[NUKE]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
",
        ))
        .unwrap()
    }

    #[test]
    fn trainer_grant_revoke_and_clear_superweapons_work_offline_and_reject_online() {
        let rules = superweapon_test_rules();
        let (mut sim, owner) = offline();

        // PostClick and NoEffect entries are not launchable via the trainer.
        assert!(trainer_superweapon_launchable(&rules, "NukeSpecial").is_some());
        assert!(trainer_superweapon_launchable(&rules, "ChronoSphereSpecial").is_some());
        assert!(trainer_superweapon_launchable(&rules, "ChronoWarpSpecial").is_none());
        assert!(trainer_superweapon_launchable(&rules, "DummySpecial").is_none());
        assert!(trainer_superweapon_launchable(&rules, "NoSuchSuper").is_none());
        assert_eq!(
            sim.trainer_grant_superweapon("ChronoWarpSpecial", false, &rules),
            Err(DebugToolsError::Unavailable)
        );
        assert_eq!(
            sim.trainer_grant_superweapon("DummySpecial", false, &rules),
            Err(DebugToolsError::Unavailable)
        );

        // Grant Nuke permanently: active, ready, tracked, and silent (does not
        // emit SuperWeaponStatusChanged which would drop an armed cursor).
        let _ = sim.take_sound_events_for_test();
        let nuke_id = sim
            .trainer_grant_superweapon("NukeSpecial", false, &rules)
            .expect("grant NukeSpecial");
        assert!(sim.trainer_modified());
        assert!(sim.trainer_has_granted_superweapon("NukeSpecial"));
        let nuke = sim.super_weapons.get(&owner).unwrap().get(&nuke_id).unwrap();
        assert!(nuke.is_active());
        assert!(nuke.is_ready());
        assert!(!nuke.is_one_time());
        assert!(!nuke.is_suspended());
        assert!(
            sim.take_sound_events_for_test().is_empty(),
            "grant must not emit SuperWeaponStatusChanged"
        );

        // Revoking a building-less grant deactivates it immediately and emits
        // SuperWeaponStatusChanged so any armed cursor clears.
        assert_eq!(
            sim.trainer_revoke_superweapon("NukeSpecial", &rules),
            Ok(true)
        );
        assert!(!sim.trainer_has_granted_superweapon("NukeSpecial"));
        let nuke = sim.super_weapons.get(&owner).unwrap().get(&nuke_id).unwrap();
        assert!(!nuke.is_active());
        assert!(sim.take_sound_events_for_test().iter().any(|ev| matches!(
            ev,
            crate::sim::world::SimSoundEvent::SuperWeaponStatusChanged {
                owner: ev_owner,
                sw_type,
            } if *ev_owner == owner && *sw_type == nuke_id
        )));

        // Grant All grants all four launchable entries (Nuke, IronCurtain, LightningStorm, ChronoSphere).
        assert_eq!(sim.trainer_grant_all_superweapons(&rules), Ok(4));
        assert_eq!(sim.debug_tools.granted_supers.len(), 4);

        // A superweapon backed by a real owned building stays active when cleared.
        let gairon_type = sim.interner.intern("GAIRON");
        let mut bld = GameEntity::new_at_frame_zero_for_test(
            1,
            10,
            10,
            0,
            0,
            owner,
            crate::sim::combat::Health::new(1000),
            gairon_type,
            crate::map::entities::EntityCategory::Structure,
            0,
            1,
            false,
        );
        bld.lifecycle.set_in_limbo_for_test(false);
        sim.substrate.entities.insert(bld);
        crate::sim::world::append_house_base_building_for_test(&sim.substrate, &mut sim.houses, 1);
        assert_eq!(sim.trainer_clear_granted_superweapons(&rules), Ok(4));
        assert!(!sim.has_any_trainer_granted_superweapon());
        let iron_id = sim.interner.intern("IronCurtainSpecial");
        assert!(
            sim.super_weapons
                .get(&owner)
                .unwrap()
                .get(&iron_id)
                .unwrap()
                .is_active(),
            "building-backed Iron Curtain must remain active after clearing trainer grants"
        );
        assert!(
            !sim.super_weapons
                .get(&owner)
                .unwrap()
                .get(&nuke_id)
                .unwrap()
                .is_active(),
            "building-less Nuke must deactivate after clearing trainer grants"
        );

        // Online/Network and Replay sessions reject superweapon grants.
        sim.set_debug_session_context(DebugSessionContext::Network);
        assert_eq!(
            sim.trainer_grant_superweapon("NukeSpecial", true, &rules),
            Err(DebugToolsError::Unavailable)
        );
        assert_eq!(
            sim.trainer_grant_all_superweapons(&rules),
            Err(DebugToolsError::Unavailable)
        );
        sim.set_debug_session_context(DebugSessionContext::Replay);
        assert_eq!(
            sim.trainer_grant_superweapon("NukeSpecial", false, &rules),
            Err(DebugToolsError::Unavailable)
        );
    }

    #[test]
    fn instant_superweapons_recharges_active_superweapons_on_next_apply() {
        let rules = superweapon_test_rules();
        let (mut sim, owner) = offline();

        let iron_id = sim
            .trainer_grant_superweapon("IronCurtainSpecial", false, &rules)
            .unwrap();
        let iron_sw = rules.super_weapon("IronCurtainSpecial").unwrap();
        sim.set_cheat_flags(CheatFlags {
            instant_superweapons: true,
            ..Default::default()
        })
        .unwrap();

        // Fire Iron Curtain through the real launch path so finish_click_fire
        // discharges it, then apply_debug_tools recharges it immediately.
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(64, 64);
        sim.install_resolved_terrain_for_new_map(terrain);
        let mut effects = crate::sim::world::FrameEffects::empty();
        assert!(sim.fire_super_weapon_selected(
            &rules,
            owner,
            iron_id,
            None,
            (16, 16),
            None,
            &mut effects,
            crate::sim::superweapon::SuperWeaponTargetSource::Manual,
            None,
        ));
        let inst = sim.super_weapons.get(&owner).unwrap().get(&iron_id).unwrap();
        assert!(!inst.is_ready());
        assert!(inst.needs_debug_instant_charge(iron_sw, 0));

        sim.apply_debug_tools(&rules);
        let inst = sim.super_weapons.get(&owner).unwrap().get(&iron_id).unwrap();
        assert!(inst.is_ready());
        assert!(!inst.needs_debug_instant_charge(iron_sw, 0));

        // One-time granted superweapon that has deactivated is pruned from granted_supers.
        let nuke_id = sim
            .trainer_grant_superweapon("NukeSpecial", true, &rules)
            .unwrap();
        sim.super_weapons
            .instance_mut(&owner, &nuke_id)
            .unwrap()
            .deactivate();
        assert!(
            !sim.has_any_trainer_granted_superweapon()
                || !sim.trainer_has_granted_superweapon("NukeSpecial")
        );
        sim.apply_debug_tools(&rules);
        assert!(
            !sim.debug_tools
                .granted_supers
                .iter()
                .any(|g| g.type_id == nuke_id)
        );
    }

    #[test]
    fn campaign_trigger_and_building_superweapons_survive_grant_clear_and_fire() {
        let rules = superweapon_test_rules();
        let (mut sim, owner) = offline();

        // 1. Campaign trigger grants Nuke permanently (can_lose=false, no building).
        let nuke_id = sim.interner.intern("NukeSpecial");
        sim.super_weapons.ensure_house_instance(owner, nuke_id, 0);
        assert!(crate::sim::superweapon::trigger_grant_super(
            &sim.interner,
            &sim.session,
            &mut sim.substrate,
            &mut sim.houses,
            &mut sim.super_weapons,
            &rules,
            owner,
            nuke_id,
            false,
        ));
        assert!(!sim.trainer_has_granted_superweapon("NukeSpecial"));

        // Clicking FIRE (one_time=true) on an already-active unheld scripted/building SW
        // tops it up without registering it in granted_supers or altering ownership flags.
        sim.trainer_grant_superweapon("NukeSpecial", true, &rules)
            .unwrap();
        assert!(!sim.trainer_has_granted_superweapon("NukeSpecial"));

        // Grant All upgrades everything, then Clear restores the scripted Nuke intact
        // while deactivating building-less trainer-only ChronoSphere.
        assert_eq!(sim.trainer_grant_all_superweapons(&rules), Ok(4));
        assert_eq!(sim.trainer_clear_granted_superweapons(&rules), Ok(4));
        let nuke = sim.super_weapons.get(&owner).unwrap().get(&nuke_id).unwrap();
        assert!(
            nuke.is_active() && !nuke.can_lose() && !nuke.is_one_time(),
            "campaign trigger-granted Nuke must stay active with can_lose=false after Clear"
        );
        let chrono_id = sim.interner.intern("ChronoSphereSpecial");
        assert!(
            !sim.super_weapons
                .get(&owner)
                .unwrap()
                .get(&chrono_id)
                .unwrap()
                .is_active(),
            "trainer-only ChronoSphere must deactivate after Clear"
        );
    }

    #[test]
    fn revoking_chronosphere_notifies_paired_chronowarp_and_clears_paired_check() {
        let rules = superweapon_test_rules();
        let (mut sim, owner) = offline();
        let warp_id = sim.interner.intern("ChronoWarpSpecial");
        let sphere_id = sim
            .trainer_grant_superweapon("ChronoSphereSpecial", false, &rules)
            .unwrap();
        assert!(sim.trainer_has_granted_or_paired_superweapon(&rules, "ChronoSphereSpecial"));
        assert!(sim.trainer_has_granted_or_paired_superweapon(&rules, "ChronoWarpSpecial"));

        let _ = sim.take_sound_events_for_test();
        assert_eq!(
            sim.trainer_revoke_superweapon("ChronoSphereSpecial", &rules),
            Ok(true)
        );
        let events = sim.take_sound_events_for_test();
        assert!(events.iter().any(|ev| matches!(
            ev,
            crate::sim::world::SimSoundEvent::SuperWeaponStatusChanged {
                owner: ev_owner,
                sw_type,
            } if *ev_owner == owner && *sw_type == sphere_id
        )));
        assert!(events.iter().any(|ev| matches!(
            ev,
            crate::sim::world::SimSoundEvent::SuperWeaponStatusChanged {
                owner: ev_owner,
                sw_type,
            } if *ev_owner == owner && *sw_type == warp_id
        )));
        assert!(!sim.trainer_has_granted_or_paired_superweapon(&rules, "ChronoWarpSpecial"));
    }

    #[test]
    fn use_charge_drain_instant_recharge_and_active_drain_are_preserved() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[SuperWeaponTypes]\n0=DrainSpecial\n\
                 [DrainSpecial]\nName=Drain Power\nType=IronCurtain\nAction=IronCurtain\n\
                 RechargeTime=5\nUseChargeDrain=yes\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let drain_id = sim
            .trainer_grant_superweapon("DrainSpecial", false, &rules)
            .unwrap();
        let drain_sw = rules.super_weapon("DrainSpecial").unwrap();
        assert_eq!(
            sim.super_weapons
                .get(&owner)
                .unwrap()
                .get(&drain_id)
                .unwrap()
                .charge_drain_state(),
            1
        );

        // Simulate early-cancel recharge (state 1, not ready) -> needs_debug_instant_charge is true,
        // and debug_charge_full immediately settles it to remaining = 0 so it does not re-trigger.
        let inst = sim.super_weapons.instance_mut(&owner, &drain_id).unwrap();
        inst.set_charge_percentage(30, drain_sw, 0);
        assert!(inst.needs_debug_instant_charge(drain_sw, 0));
        inst.debug_charge_full(drain_sw, 0);
        assert!(!inst.needs_debug_instant_charge(drain_sw, 0));

        // Simulate active drain (state 2) -> Charge action, debug_ready_now, and instant recharge
        // must all preserve the active drain state and remaining duration.
        let inst = sim.super_weapons.instance_mut(&owner, &drain_id).unwrap();
        inst.set_charge_percentage(40, drain_sw, 0);
        inst.set_charge_drain_state_for_test(2);
        let duration_before = inst.charge_duration();
        assert!(!inst.needs_debug_instant_charge(drain_sw, 0));
        inst.debug_ready_now(drain_sw, 0);
        assert_eq!(inst.charge_drain_state(), 2);
        sim.request_trainer_action(TrainerAction::SuperweaponsReady)
            .unwrap();
        sim.apply_debug_tools(&rules);
        let inst = sim.super_weapons.get(&owner).unwrap().get(&drain_id).unwrap();
        assert_eq!(inst.charge_drain_state(), 2);
        assert_eq!(inst.charge_duration(), duration_before);

        // Revoking an actively draining trainer grant deactivates it and resets drain state to -1.
        assert_eq!(
            sim.trainer_revoke_superweapon("DrainSpecial", &rules),
            Ok(true)
        );
        let inst = sim.super_weapons.get(&owner).unwrap().get(&drain_id).unwrap();
        assert!(!inst.is_active());
        assert_eq!(inst.charge_drain_state(), -1);
    }

    #[test]
    fn trainer_granted_nuke_launches_without_silo() {
        let rules = superweapon_test_rules();
        let (mut sim, owner) = offline();
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(64, 64);
        sim.install_resolved_terrain_for_new_map(terrain);

        // 1. Non-offline/non-trainer permanent Nuke without a Nuke Silo cannot launch.
        sim.set_debug_session_context(DebugSessionContext::Disabled);
        let nuke_id = sim.interner.intern("NukeSpecial");
        let nuke_sw = rules.super_weapon("NukeSpecial").unwrap();
        let inst = sim.super_weapons.ensure_house_instance(owner, nuke_id, 0);
        inst.set_trainer_permanent();
        // Activate through normal grant flags without registering in debug_tools.granted_supers.
        sim.super_weapons
            .instance_mut(&owner, &nuke_id)
            .unwrap()
            .restore_trainer_grant_flags(true, false);
        crate::sim::superweapon::grant_super_for_trainer(
            &sim.interner,
            &sim.session,
            &mut sim.substrate,
            &mut sim.houses,
            &mut sim.super_weapons,
            &rules,
            owner,
            nuke_id,
            false,
        );
        assert!(!sim.trainer_has_granted_superweapon("NukeSpecial"));
        let mut effects = crate::sim::world::FrameEffects::empty();
        let _ = sim.fire_super_weapon_selected(
            &rules,
            owner,
            nuke_id,
            None,
            (16, 16),
            None,
            &mut effects,
            crate::sim::superweapon::SuperWeaponTargetSource::Manual,
            None,
        );
        assert!(
            sim.projectiles.is_empty(),
            "non-trainer permanent Nuke without a silo must not drop a payload"
        );

        // 2. Trainer-granted permanent Nuke without a silo falls back to direct payload drop.
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.trainer_grant_superweapon("NukeSpecial", false, &rules)
            .unwrap();
        assert!(sim.trainer_has_granted_superweapon("NukeSpecial"));
        assert!(
            sim.fire_super_weapon_selected(
                &rules,
                owner,
                nuke_id,
                None,
                (16, 16),
                None,
                &mut effects,
                crate::sim::superweapon::SuperWeaponTargetSource::Manual,
                None,
            ),
            "trainer-granted permanent Nuke should drop payload directly without a silo"
        );
        assert!(
            !sim.projectiles.is_empty(),
            "direct Nuke payload projectile should be in flight"
        );
        let _ = nuke_sw;
    }

    fn with_computer() -> (Simulation, InternedId, InternedId) {
        let (mut sim, owner) = offline();
        let computer = sim.interner.intern("Computer1");
        sim.houses
            .register(HouseState::new(computer, 1, None, false, 0, 10));
        (sim, owner, computer)
    }

    #[test]
    fn trainer_ai_difficulty_switches_a_computer_house_live() {
        use crate::sim::house_state::HouseDifficulty;
        let (mut sim, _owner, computer) = with_computer();
        let mut rules = crate::rules::ruleset::RuleSet::empty_for_test().clone();
        // Distinct rows prove the live switch rewrites the house's retained row
        // values, not only the enum its AI tables index.
        rules.general.difficulty_rows[0].repair_delay = 0.10;
        rules.general.difficulty_rows[1].repair_delay = 0.20;
        rules.general.difficulty_rows[2].repair_delay = 0.40;
        assert_eq!(sim.houses[&computer].difficulty(), HouseDifficulty::Normal);
        let before = sim.state_hash();
        let timer = |sim: &Simulation| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            sim.houses[&computer]
                .team_creation()
                .hash_state(&mut hasher);
            std::hash::Hasher::finish(&hasher)
        };
        let timer_before = timer(&sim);
        let previous = sim
            .trainer_set_ai_difficulty("computer1", HouseDifficulty::Easy, &rules)
            .unwrap();
        assert_eq!(previous, HouseDifficulty::Normal);
        assert_eq!(sim.houses[&computer].difficulty(), HouseDifficulty::Easy);
        assert_eq!(sim.houses[&computer].repair_delay(), 0.40);
        assert_eq!(
            timer(&sim),
            timer_before,
            "the live switch keeps the team deadline"
        );
        assert_ne!(sim.state_hash(), before);
        assert!(trainer_modified(&sim.debug_tools));
        // Repeating the same selection is a no-op, not a second write.
        let repeated = sim
            .trainer_set_ai_difficulty("Computer1", HouseDifficulty::Easy, &rules)
            .unwrap();
        assert_eq!(repeated, HouseDifficulty::Easy);
    }

    #[test]
    fn trainer_ai_difficulty_noop_does_not_mark_the_trainer_modified() {
        use crate::sim::house_state::HouseDifficulty;
        let (mut sim, _owner, computer) = with_computer();
        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        assert_eq!(sim.houses[&computer].difficulty(), HouseDifficulty::Normal);
        let previous = sim
            .trainer_set_ai_difficulty("Computer1", HouseDifficulty::Normal, rules)
            .unwrap();
        assert_eq!(previous, HouseDifficulty::Normal);
        assert!(!trainer_modified(&sim.debug_tools));
    }

    #[test]
    fn trainer_ai_difficulty_refuses_humans_and_unknown_houses() {
        use crate::sim::house_state::HouseDifficulty;
        let (mut sim, _owner, _computer) = with_computer();
        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        assert_eq!(
            sim.trainer_set_ai_difficulty("Allies", HouseDifficulty::Easy, rules),
            Err(DebugToolsError::NotAiHouse)
        );
        assert_eq!(
            sim.trainer_set_ai_difficulty("Nobody", HouseDifficulty::Easy, rules),
            Err(DebugToolsError::UnknownHouse)
        );
    }

    #[test]
    fn trainer_ai_difficulty_refuses_passive_and_defeated_houses() {
        use crate::sim::house_state::HouseDifficulty;
        let (mut sim, _owner, computer) = with_computer();
        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        sim.houses
            .get_mut(&computer)
            .unwrap()
            .set_multiplay_passive_for_test(true);
        assert_eq!(
            sim.trainer_set_ai_difficulty("Computer1", HouseDifficulty::Easy, rules),
            Err(DebugToolsError::NotAiHouse),
            "a passive house is not an AI the trainer may retune"
        );
        sim.houses
            .get_mut(&computer)
            .unwrap()
            .set_multiplay_passive_for_test(false);
        sim.houses
            .get_mut(&computer)
            .unwrap()
            .set_is_defeated_for_test(true);
        assert_eq!(
            sim.trainer_ai_difficulty("Computer1"),
            Err(DebugToolsError::NotAiHouse)
        );
        assert_eq!(
            sim.trainer_set_ai_difficulty("Computer1", HouseDifficulty::Easy, rules),
            Err(DebugToolsError::NotAiHouse)
        );
    }

    #[test]
    fn trainer_ai_difficulty_needs_an_admitted_offline_session() {
        use crate::sim::house_state::HouseDifficulty;
        let (mut sim, _owner) = simulation();
        let computer = sim.interner.intern("Computer1");
        sim.houses
            .register(HouseState::new(computer, 1, None, false, 0, 10));
        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        assert_eq!(
            sim.trainer_set_ai_difficulty("Computer1", HouseDifficulty::Easy, rules),
            Err(DebugToolsError::Unavailable)
        );
    }

    #[test]
    fn infinite_ore_counts_as_a_trainer_write() {
        let mut flags = CheatFlags::default();
        assert!(!flags.active());
        flags.infinite_ore = true;
        assert!(flags.active());
    }

    #[test]
    fn ai_income_scales_only_computer_deposits() {
        let (mut sim, owner, computer) = with_computer();
        sim.set_cheat_flags(CheatFlags {
            ai_income_pct: Some(150),
            ..Default::default()
        })
        .unwrap();
        let scale = |sim: &Simulation, who| {
            scaled_ai_deposit_bales(10, who, &sim.debug_tools, &sim.session, &sim.houses)
        };
        assert_eq!(scale(&sim, computer), 15);
        assert_eq!(scale(&sim, owner), 10);
        // A passive house is not a computer the trainer may retune.
        let passive = sim.interner.intern("Computer2");
        sim.houses
            .register(HouseState::new(passive, 1, None, false, 0, 10));
        sim.houses
            .get_mut(&passive)
            .unwrap()
            .set_multiplay_passive_for_test(true);
        assert_eq!(scale(&sim, passive), 10);
        // The percent clamps into the trainer range before it scales.
        sim.set_cheat_flags(CheatFlags {
            ai_income_pct: Some(9_999),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(scale(&sim, computer), 40);
        // Small loads round half up and still pay at least one bale.
        let scaled = |sim: &Simulation, bales| {
            scaled_ai_deposit_bales(bales, computer, &sim.debug_tools, &sim.session, &sim.houses)
        };
        sim.set_cheat_flags(CheatFlags {
            ai_income_pct: Some(25),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(scaled(&sim, 1), 1);
        assert_eq!(scaled(&sim, 3), 1);
        assert_eq!(scaled(&sim, 10), 3);
        assert_eq!(scaled(&sim, 40), 10);
        // Zero and 100 both mean retail, and an unset percent keeps the payment.
        for percent in [Some(0), Some(100), None] {
            sim.set_cheat_flags(CheatFlags {
                ai_income_pct: percent,
                ..Default::default()
            })
            .unwrap();
            assert_eq!(sim.cheat_flags().ai_income_pct, None);
            assert_eq!(scale(&sim, computer), 10);
        }
    }

    #[test]
    fn helper_ai_normal_mode_disables_hyper_expansion_while_keeping_dynamic_ai() {
        use crate::sim::ai_doctrine::{AiBuildMode, AiProdSpeed};

        let (mut sim, _owner) = offline();
        let helper = sim.interner.intern("AllyAI_1");
        let warlord = sim.interner.intern("Warlord_1");
        let enemy_reinf = sim.interner.intern("EnemyAI_1");
        sim.debug_tools.helper_ai_houses.push(helper);
        sim.debug_tools.warlord_ai_houses.push(warlord);
        sim.debug_tools.enemy_reinforcement_ai_houses.push(enemy_reinf);

        // Default is Conservative: all 3 are dynamic AIs, none use hyper/cliff-jump/bulldoze.
        assert_eq!(sim.debug_tools.ai_doctrine.build_mode, AiBuildMode::Conservative);
        assert!(trainer_is_dynamic_ai_house(&sim.debug_tools, helper));
        assert!(trainer_is_dynamic_ai_house(&sim.debug_tools, warlord));
        assert!(trainer_is_dynamic_ai_house(&sim.debug_tools, enemy_reinf));
        assert!(!trainer_is_hyper_ai_house(&sim.debug_tools, helper));
        assert!(!trainer_is_hyper_ai_house(&sim.debug_tools, warlord));

        // Switching to BugRush enables hyper-expansion independently of AiProdSpeed.
        sim.debug_tools.ai_doctrine.build_mode = AiBuildMode::BugRush;
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
        assert!(trainer_is_hyper_ai_house(&sim.debug_tools, helper));
        assert!(trainer_is_hyper_ai_house(&sim.debug_tools, warlord));
        assert!(trainer_is_hyper_ai_house(&sim.debug_tools, enemy_reinf));
        assert_eq!(sim.debug_tools.ai_doctrine.prod_speed.build_time_factor(), None);

        // Switching back to Conservative with Burst1000 keeps cliff-jump/bulldoze OFF while prod speed is 11x.
        sim.debug_tools.ai_doctrine.build_mode = AiBuildMode::Conservative;
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
        assert!(!trainer_is_hyper_ai_house(&sim.debug_tools, helper));
        assert_eq!(
            sim.debug_tools.ai_doctrine.prod_speed.build_time_factor(),
            Some((1_i64 << 16) / 11)
        );
    }

    #[test]
    fn overcap_veterancy_promotion_and_stat_bonuses_work_lv0_to_lv5() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[InfantryTypes]\n0=E1\n[E1]\nStrength=200\nCost=200\nTrainable=yes\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let enemy = sim.interner.intern("Enemy");
        let ty = sim.interner.intern("E1");
        let mut unit = GameEntity::new_at_frame_zero_for_test(
            10,
            2,
            2,
            0,
            0,
            owner,
            crate::sim::combat::Health::new(200),
            ty,
            crate::map::entities::EntityCategory::Infantry,
            0,
            1,
            false,
        );
        unit.seldom.selection.set_selected_for_test(true);
        sim.substrate.entities.insert(unit);
        sim.substrate.entities.insert(GameEntity::new_at_frame_zero_for_test(
            20,
            3,
            3,
            0,
            0,
            enemy,
            crate::sim::combat::Health::new(200),
            ty,
            crate::map::entities::EntityCategory::Infantry,
            0,
            1,
            false,
        ));
        sim.set_cheat_flags(CheatFlags {
            overcap_vet_enabled: true,
            ..Default::default()
        })
        .unwrap();

        // Step 0 -> 1 -> 2 -> 3 -> 4 -> 5 via PromoteSelected
        for expected in 1..=5_u8 {
            assert!(sim.trainer_can_promote_selected());
            sim.request_trainer_action(TrainerAction::PromoteSelected)
                .unwrap();
            sim.apply_debug_tools(&rules);
            assert_eq!(sim.trainer_overcap_rank(10), expected);
        }
        assert!(!sim.trainer_can_promote_selected());

        // Lv.5 战神: +100% firepower, -45% damage taken, +30% speed, 50% ROF cooldown, 4x self-heal
        let e = sim.entities().get(10).unwrap();
        assert_eq!(e.veterancy.overcap_level(), 5);
        assert!((e.effect_speed_multiplier() - 1.3).abs() < 1e-6);
        assert_eq!(e.veterancy.overcap_self_heal_multiplier(), 4);
        assert_eq!(
            trainer_scale_rof(&sim.session, &sim.debug_tools, &sim.houses, owner, 10, 40),
            20
        );
        let warhead = sim.interner.intern("SA");
        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        let outgoing = debug_damage_event(
            &sim.substrate.entities,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &sim.interner,
            &rules,
            crate::sim::combat::EntityDamageEvent::direct_receiver(
                20,
                100,
                0,
                10,
                Some(owner),
                warhead,
                crate::sim::combat::ReceiverCallFlags {
                    ignore_defenses: false,
                    arg6: false,
                },
            ),
        )
        .unwrap();
        assert_eq!(outgoing.damage, 200);
        let incoming = debug_damage_event(
            &sim.substrate.entities,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &sim.interner,
            &rules,
            crate::sim::combat::EntityDamageEvent::direct_receiver(
                10,
                100,
                0,
                20,
                Some(enemy),
                warhead,
                crate::sim::combat::ReceiverCallFlags {
                    ignore_defenses: false,
                    arg6: false,
                },
            ),
        )
        .unwrap();
        assert_eq!(incoming.damage, 55);
    }

    #[test]
    fn rof_scale_tenths_and_heal_rate_mult_apply_correctly() {
        let (mut sim, owner) = offline();
        let enemy = sim.interner.intern("Enemy");
        let ty = sim.interner.intern("E1");
        sim.substrate.entities.insert(GameEntity::new_at_frame_zero_for_test(
            1,
            1,
            1,
            0,
            0,
            owner,
            crate::sim::combat::Health::new(50),
            ty,
            crate::map::entities::EntityCategory::Unit,
            0,
            1,
            false,
        ));
        sim.set_cheat_flags(CheatFlags {
            rof_scale_tenths: 1, // 0.1x = 10x fire rate
            heal_rate_mult: 4,   // 10x heal rate
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            trainer_scale_rof(&sim.session, &sim.debug_tools, &sim.houses, owner, 1, 50),
            5
        );
        assert_eq!(
            trainer_scale_rof(&sim.session, &sim.debug_tools, &sim.houses, owner, 1, 3),
            1 // minimum 1 frame
        );
        // Enemy ROF is unaffected.
        assert_eq!(
            trainer_scale_rof(&sim.session, &sim.debug_tools, &sim.houses, enemy, 99, 50),
            50
        );
        // House heal multiplier synced and negative-damage repair weapon scaled 10x.
        assert_eq!(sim.houses[&owner].trainer_heal_rate_multiplier(), 10);
        let warhead = sim.interner.intern("HEAL");
        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        let heal_ev = debug_damage_event(
            &sim.substrate.entities,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &sim.interner,
            &rules,
            crate::sim::combat::EntityDamageEvent::direct_receiver(
                1,
                -10,
                0,
                1,
                Some(owner),
                warhead,
                crate::sim::combat::ReceiverCallFlags {
                    ignore_defenses: false,
                    arg6: false,
                },
            ),
        )
        .unwrap();
        assert_eq!(heal_ev.damage, -100);
    }

    #[test]
    fn native_crate_buffs_apply_fixed_non_stacking_tiers_and_emit_sound() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [AudioVisual]\nCrateFireSound=CrateFire\nCrateArmourSound=CrateArmour\nCrateSpeedSound=CrateSpeed\n\
                 [VehicleTypes]\n0=MTNK\n[MTNK]\nStrength=300\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let ty = sim.interner.intern("MTNK");
        let mut tank = GameEntity::new_at_frame_zero_for_test(
            5,
            2,
            2,
            0,
            0,
            owner,
            crate::sim::combat::Health::new(300),
            ty,
            crate::map::entities::EntityCategory::Unit,
            0,
            1,
            false,
        );
        tank.seldom.selection.set_selected_for_test(true);
        sim.substrate.entities.insert(tank);

        sim.request_trainer_action(TrainerAction::CrateTripleSelected)
            .unwrap();
        sim.apply_debug_tools(&rules);

        let (fp_bits, armor_bits, speed_bits) = {
            let e = sim.entities().get(5).unwrap();
            (
                e.seldom.crate_multipliers.crate_firepower(),
                e.seldom.crate_multipliers.crate_armor(),
                e.speed_multiplier(),
            )
        };
        let fp = f64::from_bits(fp_bits.bits());
        let armor = f64::from_bits(armor_bits.bits());
        let speed = f64::from_bits(speed_bits.bits());
        assert!((fp - 1.35).abs() < 1e-6);
        assert!((armor - (1.0 / 0.65)).abs() < 1e-6);
        assert!((speed - 1.25).abs() < 1e-6);
        assert!(!sim.sound_events.is_empty());

        // Applying again must NOT stack beyond the fixed tier.
        sim.sound_events.clear_for_test();
        sim.request_trainer_action(TrainerAction::CrateTripleSelected)
            .unwrap();
        sim.apply_debug_tools(&rules);
        let e2 = sim.entities().get(5).unwrap();
        assert_eq!(e2.seldom.crate_multipliers.crate_firepower(), fp_bits);
        assert_eq!(e2.seldom.crate_multipliers.crate_armor(), armor_bits);
        assert_eq!(e2.speed_multiplier(), speed_bits);
        assert!(sim.sound_events.is_empty());
    }

    #[test]
    fn commander_profile_default_cheats_round_trip_and_build_speed_scope() {
        let mut profile = crate::sim::armory::CommanderProfile::default();
        assert_eq!(profile.default_cheats, CheatFlags::default());
        assert_eq!(profile.default_cheats.game_speed_mode, 1);
        assert_eq!(profile.default_cheats.rof_scale_tenths, 10);
        assert_eq!(profile.default_cheats.sw_player_rate, 1);
        assert_eq!(profile.default_cheats.sw_ally_rate, 2);
        assert_eq!(profile.default_cheats.sw_enemy_rate, 2);
        assert_eq!(profile.default_cheats.sw_formation_spacing, 6);
        assert!(profile.default_cheats.protect_ore_and_tech_oil);
        assert!(profile.default_cheats.global_hotkeys_enabled);
        assert!(!profile.default_cheats.clean_recording_mode);

        profile.default_cheats.ignore_build_limit = true;
        profile.default_cheats.build_speed_mode = 2; // 5x
        profile.default_cheats.build_speed_scope = 1; // Buildings only
        profile.default_cheats.overcap_vet_enabled = true;
        profile.default_cheats.initial_vet_level = 4;
        profile.default_cheats.clean_recording_mode = true;

        let json = serde_json::to_string(&profile).unwrap();
        let decoded: crate::sim::armory::CommanderProfile = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, profile);

        // Verify scoped build speed factor applies only to Buildings when scope == 1.
        let (mut sim, owner) = offline();
        sim.set_cheat_flags(decoded.default_cheats).unwrap();
        let house = &sim.houses[&owner];
        assert_eq!(house.module_build_time_factor_for(true), (1_i64 << 16) / 5);
        assert_eq!(house.module_build_time_factor_for(false), 1_i64 << 16);
    }

    #[test]
    fn dismiss_all_helper_ais_removes_entities_and_marks_defeated() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[InfantryTypes]\n0=E1\n[E1]\nStrength=100\n",
            ),
        )
        .unwrap();
        let (mut sim, _owner) = offline();
        let helper = sim.interner.intern("AllyAI_1");
        sim.houses.register(crate::sim::house_state::HouseState::new(
            helper, 0, None, false, 5000, 10,
        ));
        sim.debug_tools.helper_ai_houses.push(helper);
        let ty = sim.interner.intern("E1");
        sim.substrate.entities.insert(GameEntity::new_at_frame_zero_for_test(
            77,
            2,
            2,
            0,
            0,
            helper,
            crate::sim::combat::Health::new(100),
            ty,
            crate::map::entities::EntityCategory::Infantry,
            0,
            1,
            false,
        ));
        assert_eq!(sim.trainer_helper_ai_count(), 1);
        assert_eq!(sim.trainer_dismiss_all_helper_ais(&rules), Ok(1));
        assert_eq!(sim.trainer_helper_ai_count(), 0);
        assert!(sim.houses[&helper].is_defeated());
        assert!(sim.entities().get(77).is_none());
    }

    #[test]
    fn armory_2_0_slots_provide_24_pure_classic_refits_with_zero_fictional_ids() {
        use crate::sim::armory::{
            ARMORY_SLOTS, ArmoryBlueprintKind, ClassicRefitKind, CommanderArmory,
            available_blueprints_for_slot,
        };

        assert_eq!(ARMORY_SLOTS.len(), 24);

        let stock_rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n[VehicleTypes]\n0=HTNK\n[HTNK]\nStrength=400\n",
            ),
        )
        .unwrap();
        for slot in ARMORY_SLOTS {
            let avail = available_blueprints_for_slot(slot.key, &stock_rules);
            assert_eq!(avail.len(), 1, "slot {} should expose 1 ClassicRefit", slot.key);
            assert!(matches!(avail[0].kind, ArmoryBlueprintKind::ClassicRefit(_)));
        }

        let mut armory = CommanderArmory::default();
        armory.sandbox_unlock_all = true;
        armory
            .select_blueprint("soviet_mbt", Some("refit_soviet_iron"))
            .unwrap();
        assert!(armory.has_refit(ClassicRefitKind::SovietBuiltinIronRefit));
    }

    #[test]
    fn armory_2_0_classic_refits_and_mutators_2_0_combat_effects_work() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [InfantryTypes]\n0=E1\n1=YURI\n\
                 [BuildingTypes]\n0=UNTRAIN_DEF\n\
                 [E1]\nStrength=200\nCost=200\nTrainable=yes\n\
                 [YURI]\nStrength=200\nCost=1200\nTrainable=yes\n\
                 [UNTRAIN_DEF]\nStrength=1000\nCost=2000\nTrainable=no\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let enemy = sim.interner.intern("Enemy");
        sim.houses
            .register(HouseState::new(enemy, 1, None, false, 0, 10));
        let e1 = sim.interner.intern("E1");
        let yuri = sim.interner.intern("YURI");
        let untrain_def = sim.interner.intern("UNTRAIN_DEF");

        for mut e in [
            GameEntity::new_at_frame_zero_for_test(
                1, 2, 2, 0, 0, owner, crate::sim::combat::Health::new(200), e1,
                crate::map::entities::EntityCategory::Infantry, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                2, 3, 2, 0, 0, enemy, crate::sim::combat::Health::new(200), yuri,
                crate::map::entities::EntityCategory::Infantry, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                3, 4, 2, 0, 0, enemy, crate::sim::combat::Health::new(200), e1,
                crate::map::entities::EntityCategory::Infantry, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                4, 1, 1, 0, 0, owner, crate::sim::combat::Health::new(1000), untrain_def,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
        ] {
            e.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(e);
        }

        // 1) Side 4 Anti-Mind Control: unconditionally blocks MC + backlashes caster (120 dmg + 30f EMP)!
        sim.debug_tools.commander_profile.armory.sandbox_unlock_all = true;
        sim.trainer_select_armory_slot("side4_infantry", Some("refit_side4_antimind"))
            .unwrap();
        assert!(sim.trainer_intercept_mind_control(1, enemy));
        assert_eq!(sim.entities().get(2).unwrap().health.current(), 80);
        assert!(sim.entities().get(2).unwrap().emp_remaining() >= 30);

        // 2) Allied Refractive Armor (-25% damage taken)
        sim.trainer_select_armory_slot("allied_specops", Some("refit_allied_refractive"))
            .unwrap();
        let wh = sim.interner.intern("SA");
        let dmg = debug_damage_event(
            &sim.substrate.entities,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &sim.interner,
            &rules,
            crate::sim::combat::EntityDamageEvent::direct_receiver(
                1, 100, 0, 2, Some(enemy), wh,
                crate::sim::combat::ReceiverCallFlags { ignore_defenses: false, arg6: false },
            ),
        )
        .unwrap();
        assert_eq!(dmg.damage, 75);

        // 3) Enemy Mutator 2.0 Avenger (`复仇战士`) + opt-in untrainable_gain_xp
        sim.set_cheat_flags(CheatFlags {
            untrainable_gain_xp: true,
            ..CheatFlags::default()
        })
        .unwrap();
        sim.debug_tools.commander_profile.enemy_mutations.avenger = true;
        sim.debug_tools.commander_profile.enemy_mutations.transmutation = true;
        sim.debug_tools.commander_profile.enemy_mutations.tower_rush = true;
        assert_eq!(sim.debug_tools.commander_profile.enemy_mutations.active_count(), 3);
        assert_eq!(sim.debug_tools.commander_profile.enemy_mutations.rp_multiplier_tenths(), 20);

        sim.trainer_record_overcap_kill_xp(
            2,
            crate::sim::combat::KillSource::Techno(Some(4)),
            1200,
            &rules,
        );
        assert!(f32::from_bits(sim.entities().get(4).unwrap().veterancy.raw().bits()) > 0.0);
        assert_eq!(sim.debug_tools.enemy_avenger_stacks.get(&3), Some(&1));
        assert!(
            trainer_scale_rof(&sim.session, &sim.debug_tools, &sim.houses, enemy, 3, 50) < 50
        );
    }

    #[test]
    fn ai_doctrine_seam_beacons_prod_speed_and_dismiss_all_dynamic_ais() {
        use crate::sim::ai_doctrine::{AiBeaconKind, AiBuildMode, AiProdSpeed};

        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n[InfantryTypes]\n0=E1\n[E1]\nStrength=100\n",
            ),
        )
        .unwrap();
        let (mut sim, _owner) = offline();

        // Add 9 beacons -> capped at 8 (oldest evicted cleanly)
        for i in 0..9_i32 {
            let b = sim
                .trainer_add_tactical_beacon(AiBeaconKind::GroundAttack, (10 + i, 20 + i))
                .unwrap();
            assert_eq!(b.id, (i + 1) as u32);
        }
        assert_eq!(sim.trainer_ai_doctrine().beacons.len(), 8);
        assert_eq!(sim.trainer_ai_doctrine().beacons[0].id, 2);
        assert_eq!(sim.trainer_remove_tactical_beacon(2), Ok(true));
        assert_eq!(sim.trainer_ai_doctrine().beacons.len(), 7);
        sim.trainer_clear_tactical_beacons().unwrap();
        assert!(sim.trainer_ai_doctrine().beacons.is_empty());

        // Dynamic AIs across all 3 allegiances receive synced prod_speed & clean dismiss-all
        let h1 = sim.interner.intern("AllyAI_1");
        let e1 = sim.interner.intern("EnemyAI_1");
        let w1 = sim.interner.intern("Warlord_1");
        for hid in [h1, e1, w1] {
            sim.houses
                .register(HouseState::new(hid, 0, None, false, 5000, 10));
        }
        sim.debug_tools.helper_ai_houses.push(h1);
        sim.debug_tools.enemy_reinforcement_ai_houses.push(e1);
        sim.debug_tools.warlord_ai_houses.push(w1);

        sim.trainer_update_ai_doctrine(|d| {
            d.build_mode = AiBuildMode::Conservative;
            d.prod_speed = AiProdSpeed::Ultra4x;
        })
        .unwrap();
        for hid in [h1, e1, w1] {
            assert_eq!(sim.houses[&hid].module_build_time_factor(), (1_i64 << 16) / 4);
        }

        assert_eq!(sim.trainer_dismiss_all_dynamic_ais(&rules), Ok(3));
        for hid in [h1, e1, w1] {
            assert!(sim.houses[&hid].is_defeated());
        }
        assert!(sim.debug_tools.helper_ai_houses.is_empty());
        assert!(sim.debug_tools.enemy_reinforcement_ai_houses.is_empty());
        assert!(sim.debug_tools.warlord_ai_houses.is_empty());
    }

    #[test]
    fn dynamic_ai_spawn_skips_existing_saved_house_supers_without_panicking() {
        use crate::sim::ai_doctrine::AiSpawnAllegiance;

        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [Sides]\nGDI=Americans\nFourthSide=SubFactionD\n\
                 [Countries]\n0=Americans\n1=SubFactionD\n\
                 [Americans]\nSide=GDI\n\
                 [SubFactionD]\nSide=FourthSide\n\
                 [VehicleTypes]\n0=AMCV\n\
                 [AMCV]\nStrength=1000\nCost=3000\nOwner=Americans,SubFactionD\n",
            ),
        )
        .unwrap();
        let (mut sim, _owner) = offline();

        // Simulate a loaded save where AllyAI_1 already exists in houses & super_weapons
        // while transient debug_tools.helper_ai_counter reset to 0.
        let existing = sim.interner.intern("AllyAI_1");
        sim.houses
            .register(HouseState::new(existing, 3, None, false, 5000, 10));
        crate::sim::superweapon::construct_house_supers(
            &mut sim.interner,
            &mut sim.native_unique_ids,
            &mut sim.super_weapons,
            0,
            &rules,
            existing,
            false,
        );
        sim.debug_tools.helper_ai_counter = 0;

        let (house_key, _label) = sim
            .trainer_spawn_dynamic_ai_at_cell(
                Some((10, 10)),
                AiSpawnAllegiance::AllyHelper,
                3,
                Some("side4_bunker_armor"),
                &rules,
            )
            .expect("must skip existing AllyAI_1 instead of panicking in construct_house_supers");
        assert_eq!(house_key, "AllyAI_2");
    }

    #[test]
    fn dynamic_ai_outer_fan_rally_and_congested_or_burst_outer_belt_exit() {
        use crate::sim::ai_doctrine::AiProdSpeed;
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [BuildingTypes]\n0=GAWEAP\n1=GAPILE\n2=NACNST\n\
                 [VehicleTypes]\n0=MTNK\n\
                 [InfantryTypes]\n0=E1\n\
                 [GAWEAP]\nStrength=1000\nCost=2000\nFactory=UnitType\n\
                 [GAPILE]\nStrength=600\nCost=500\nFactory=InfantryType\n\
                 [NACNST]\nStrength=1000\nCost=2500\n\
                 [MTNK]\nStrength=300\nCost=700\nSpeedType=Track\nMovementZone=Normal\n\
                 [E1]\nStrength=125\nCost=200\nSpeedType=Foot\nMovementZone=Infantry\n\
                 [Clear]\nTrack=100%\nFoot=100%\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(128, 128);
        sim.install_resolved_terrain_for_new_map(terrain);
        sim.set_playfield_bounds_for_test(Some(
            crate::map::playfield::PlayfieldBounds::from_normalized_local_size(64, 2, 2, 60, 60),
        ));
        let helper = sim.interner.intern("HelperAI_1");
        let enemy = sim.interner.intern("EnemyHouse");
        sim.houses
            .register(HouseState::new(helper, 1, None, false, 0, 10));
        sim.houses
            .register(HouseState::new(enemy, 2, None, false, 0, 10));
        sim.debug_tools.helper_ai_houses.push(helper);

        let wf = sim.interner.intern("GAWEAP");
        let rax = sim.interner.intern("GAPILE");
        let e_yard = sim.interner.intern("NACNST");
        let mtnk = sim.interner.intern("MTNK");
        let e1 = sim.interner.intern("E1");

        // Helper AI base at (50, 64), enemy base due East at (90, 64).
        for mut b in [
            GameEntity::new_at_frame_zero_for_test(
                10, 48, 64, 0, 0, helper, crate::sim::combat::Health::new(1000), wf,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                11, 52, 64, 0, 0, helper, crate::sim::combat::Health::new(1000), wf,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                12, 50, 66, 0, 0, helper, crate::sim::combat::Health::new(600), rax,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                13, 90, 64, 0, 0, enemy, crate::sim::combat::Health::new(1000), e_yard,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
        ] {
            b.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(b);
        }

        // 1) Fan-shaped outer rally points facing enemy (12..=18 cells out, distinct cells).
        sim.assign_dynamic_ai_outer_rally_points(owner, &rules);
        let r10 = sim.entities().get(10).unwrap().rally_cell().expect("WF1 rally");
        let r11 = sim.entities().get(11).unwrap().rally_cell().expect("WF2 rally");
        let r12 = sim.entities().get(12).unwrap().rally_cell().expect("Rax rally");
        assert_ne!(r10, r11, "factories must fan out to distinct outer rally cells");
        assert_ne!(r11, r12, "barracks must fan out to a distinct outer rally cell");
        for (rx, ry) in [r10, r11, r12] {
            assert!(rx > 54, "outer rally ({rx},{ry}) should face enemy East of base");
            let d2 = (i32::from(rx) - 50).pow(2) + (i32::from(ry) - 65).pow(2);
            assert!(
                (11 * 11..=20 * 20).contains(&d2),
                "outer rally ({rx},{ry}) must sit 12-18 cells from base center"
            );
        }

        // 2) Normal1x + uncongested doorway => None (normal doorway exit).
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
        let held_tank = GameEntity::new_at_frame_zero_for_test(
            20, 48, 64, 0, 0, helper, crate::sim::combat::Health::new(300), mtnk,
            crate::map::entities::EntityCategory::Unit, 0, 1, false,
        );
        let held_inf = GameEntity::new_at_frame_zero_for_test(
            21, 50, 66, 0, 0, helper, crate::sim::combat::Health::new(125), e1,
            crate::map::entities::EntityCategory::Infantry, 0, 1, false,
        );
        sim.substrate.entities.insert(held_tank);
        sim.substrate.entities.insert(held_inf);
        assert!(sim.trainer_outer_belt_exit_cell(helper, 10, 20, &rules).is_none());

        // 3) Even under Burst1000 or congested doorways, outer-belt thin-air spawn stays disabled
        //    so units always exit normally through real factory doorways toward their outer rally.
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
        assert!(
            sim.trainer_outer_belt_exit_cell(helper, 10, 20, &rules).is_none(),
            "burst vehicles must exit through real War Factory doorway, not thin air"
        );
        assert!(
            sim.trainer_outer_belt_exit_cell(helper, 12, 21, &rules).is_none(),
            "burst infantry must exit through real Barracks doorway, not thin air"
        );

        // 4) Back to Normal1x, pack 4 allied vehicles within 3 cells of WF1 => still normal doorway exit.
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
        for (i, (ux, uy)) in [(48, 65), (49, 64), (49, 65), (47, 64)].into_iter().enumerate() {
            let mut jam = GameEntity::new_at_frame_zero_for_test(
                30 + i as u64, ux, uy, 0, 0, helper, crate::sim::combat::Health::new(300), mtnk,
                crate::map::entities::EntityCategory::Unit, 0, 1, false,
            );
            jam.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(jam);
        }
        assert!(
            sim.trainer_outer_belt_exit_cell(helper, 10, 20, &rules).is_none(),
            "congested doorways must still exit normally instead of spawning in open fields"
        );
    }

    #[test]
    fn dynamic_ai_15s_deadlock_chrono_evacuation_and_multi_beacon_sharding() {
        use crate::sim::ai_doctrine::AiBeaconKind;
        use crate::sim::mission::MissionType;
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [BuildingTypes]\n0=GAWEAP\n1=NACNST\n\
                 [VehicleTypes]\n0=MTNK\n\
                 [InfantryTypes]\n0=E1\n\
                 [GAWEAP]\nStrength=1000\nCost=2000\nFactory=UnitType\n\
                 [NACNST]\nStrength=1000\nCost=2500\n\
                 [MTNK]\nStrength=300\nCost=700\nSpeed=6\nSpeedType=Track\nMovementZone=Normal\n\
                 Primary=Vulcan\n\
                 Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
                 [E1]\nStrength=125\nCost=200\nSpeed=4\nSpeedType=Foot\nMovementZone=Infantry\n\
                 Primary=Vulcan\n\
                 Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
                 [Vulcan]\nDamage=25\nROF=30\nRange=5\nProjectile=Invisible\nWarhead=SA\n\
                 [Invisible]\nInviso=yes\n\
                 [SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
                 [Clear]\nTrack=100%\nFoot=100%\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(128, 128);
        sim.install_resolved_terrain_for_new_map(terrain);
        sim.set_playfield_bounds_for_test(Some(
            crate::map::playfield::PlayfieldBounds::from_normalized_local_size(64, 2, 2, 60, 60),
        ));
        let helper = sim.interner.intern("HelperAI_1");
        let enemy = sim.interner.intern("EnemyHouse");
        sim.houses
            .register(HouseState::new(helper, 1, None, false, 0, 10));
        sim.houses
            .register(HouseState::new(enemy, 2, None, false, 0, 10));
        sim.debug_tools.helper_ai_houses.push(helper);

        let wf = sim.interner.intern("GAWEAP");
        let e_yard = sim.interner.intern("NACNST");

        // Place base structure at (50, 64), enemy at (90, 64), and 4 real spawned boxed-in combat units.
        for mut b in [
            GameEntity::new_at_frame_zero_for_test(
                10, 50, 64, 0, 0, helper, crate::sim::combat::Health::new(1000), wf,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                11, 90, 64, 0, 0, enemy, crate::sim::combat::Health::new(1000), e_yard,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
        ] {
            b.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(b);
        }
        let u0 = sim.spawn_object("MTNK", "HelperAI_1", 50, 65, 0, &rules).unwrap();
        let u1 = sim.spawn_object("E1", "HelperAI_1", 51, 65, 0, &rules).unwrap();
        let u2 = sim.spawn_object("MTNK", "HelperAI_1", 51, 64, 0, &rules).unwrap();
        let u3 = sim.spawn_object("E1", "HelperAI_1", 49, 65, 0, &rules).unwrap();

        // Place 2 distinct GroundAttack beacons for multi-beacon sharding!
        sim.trainer_add_tactical_beacon(AiBeaconKind::GroundAttack, (80, 54))
            .unwrap();
        sim.trainer_add_tactical_beacon(AiBeaconKind::GroundAttack, (80, 74))
            .unwrap();

        // 1) Sweep at frame 0 (records linger) and frame 150 (10s < 15s) -> 0 evacuations.
        assert_eq!(sim.evacuate_dynamic_ai_base_deadlocks(owner, 0, &rules), 0);
        assert_eq!(sim.evacuate_dynamic_ai_base_deadlocks(owner, 150, &rules), 0);

        // 2) Sweep at frame 225 (15s) -> evacuates all 4 boxed-in vehicles & infantry to open outer ring!
        let evacuated = sim.evacuate_dynamic_ai_base_deadlocks(owner, 225, &rules);
        assert_eq!(evacuated, 4, "both vehicles AND infantry must be chrono-evacuated");
        let mut hit_beacon_0 = false;
        let mut hit_beacon_1 = false;
        for uid in [u0, u1, u2, u3] {
            let u = sim.entities().get(uid).unwrap();
            // C2: synchronous silent ground relocation moves position IMMEDIATELY on the same frame
            // with ZERO Teleport/Chrono piggyback freeze or telefrag!
            assert!(
                u.locomotor
                    .as_ref()
                    .and_then(|l| l.teleport_runtime())
                    .is_none(),
                "evacuated unit {uid} must NOT use chrono_warp_to_cell freeze"
            );
            let (wx, wy) = (u.position.rx(), u.position.ry());
            let d2 = (i32::from(wx) - 50).pow(2) + (i32::from(wy) - 64).pow(2);
            assert!(
                d2 >= 11 * 11,
                "evacuated unit {uid} must be relocated outside base core immediately, got ({wx},{wy})"
            );
            assert!(
                matches!(
                    u.mission.queued().known().or_else(|| u.mission.current().known()),
                    Some(MissionType::AttackMove | MissionType::Move)
                ),
                "evacuated unit {uid} must immediately receive AttackMove/Move"
            );
            let target_cell = u
                .seldom
                .mega_mission
                .destination()
                .and_then(|t| match t {
                    crate::sim::combat::TargetKind::Cell(rx, ry) => Some((rx, ry)),
                    _ => None,
                })
                .or_else(|| match u.navigation.nav_com() {
                    Some(crate::sim::components::NavTargetRef::Cell { rx, ry }) => Some((rx, ry)),
                    _ => None,
                });
            match target_cell {
                Some((80, 54)) => {
                    hit_beacon_0 = true;
                }
                Some((80, 74)) => {
                    hit_beacon_1 = true;
                }
                other => panic!("expected sharded GroundAttack beacon destination, got {other:?}"),
            }
        }
        assert!(
            hit_beacon_0 && hit_beacon_1,
            "units must shard deterministically across BOTH GroundAttack beacons"
        );
    }

    #[test]
    fn tech_lock_bypass_blocks_tl11_recon_and_ailock_while_restoring_map_locked_units() {
        use crate::rules::base_tech_manifest::BaseTechManifest;
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;
        use crate::sim::armory::TechPreset;
        use crate::sim::production::{CanBuild, can_build};

        let base_ini_str = "
[Sides]
GDI=AlliedSubA,AlliedSubB,AlliedSubC
Nod=SovietSubA

[Countries]
0=AlliedSubA

[AlliedSubA]
Side=GDI

[BuildingTypes]
0=GAWEAP
1=GATECH
2=AILOCK

[VehicleTypes]
0=SREF
1=LOCKED_T3

[AircraftTypes]
0=RECON

[GAWEAP]
Name=Allied War Factory
Factory=UnitType
Owner=AlliedSubA
TechLevel=3
Cost=2000

[GATECH]
Name=Battle Lab
Owner=AlliedSubA
TechLevel=7
Cost=2000

[AILOCK]
Name=AI Lock
TechLevel=-1

[SREF]
Name=Prism Tank
Owner=AlliedSubA
Prerequisite=GAWEAP,GATECH
TechLevel=8
Cost=1200

[LOCKED_T3]
Name=Locked T3 Unit (AI)
Owner=AlliedSubA
Prerequisite=GAWEAP,GATECH,AILOCK
TechLevel=9
Cost=2000

[RECON]
Name=Recon Probe
Owner=AlliedSubA
TechLevel=11
Cost=500
";
        let base_ini = IniFile::from_str(base_ini_str);
        let manifest = BaseTechManifest::from_base_ini(&base_ini);
        assert!(manifest.get("LOCKED_T3").unwrap().has_ai_lock);
        assert_eq!(manifest.get("RECON").unwrap().tech_level, 11);
        assert_eq!(manifest.get("SREF").unwrap().tech_level, 8);

        // Simulate a campaign map that locks SREF (TechLevel=-1) and caps house TechLevel=3.
        let map_ini_str = format!("{base_ini_str}\n[SREF]\nTechLevel=-1\n");
        let mut rules = RuleSet::from_ini(&IniFile::from_str(&map_ini_str)).unwrap();
        rules.set_base_tech_manifest(manifest);

        let (mut sim, _old_owner) = offline();
        let owner = sim.interner.intern("Player");
        let country = sim.interner.intern("AlliedSubA");
        let h = HouseState::new(owner, 0, Some(country), true, 10000, 3);
        sim.houses.register(h);
        sim.debug_tools.owner = Some(owner);
        sim.debug_tools.commander_profile.tech.bypass_map_tech_lock = true;
        sim.debug_tools.commander_profile.tech.preset = TechPreset::Vanilla;

        sim.spawn_object("GAWEAP", "Player", 10, 10, 0, &rules).unwrap();
        sim.spawn_object("GATECH", "Player", 14, 10, 0, &rules).unwrap();

        let ask = |sim: &Simulation, id: &str| {
            let obj = rules.object(id).unwrap();
            can_build(
                &sim.substrate.entities,
                &sim.interner,
                &sim.type_tech_levels,
                &sim.production,
                &sim.session,
                &sim.debug_tools,
                &sim.houses,
                &sim.trigger_runtime,
                &sim.ext_modules,
                &rules,
                owner,
                obj,
                false,
                true,
            )
        };

        // 1) RECON (base TL=11, empty prereq) MUST be rejected even with bypass_map_tech_lock=true!
        assert_eq!(
            ask(&sim, "RECON"),
            CanBuild::No,
            "base TL=11 Recon Probe must NEVER appear"
        );
        // 2) LOCKED_T3 (AILOCK) MUST be rejected!
        assert_eq!(
            ask(&sim, "LOCKED_T3"),
            CanBuild::No,
            "AILOCK AI-only unit must NEVER appear"
        );
        // 3) SREF (base TL=8, map-locked to -1 on a TL=3 campaign) MUST be cleanly restored!
        assert_eq!(
            ask(&sim, "SREF"),
            CanBuild::Yes,
            "map-locked base TL 1..10 unit must be restored"
        );

        // 4) Even with CurrentSideFull + ignore_prerequisites + tech_all, RECON & LOCKED_T3 stay blocked!
        sim.debug_tools.commander_profile.tech.preset = TechPreset::CurrentSideFull;
        sim.debug_tools.commander_profile.tech.ignore_prerequisites = true;
        assert_eq!(
            ask(&sim, "RECON"),
            CanBuild::No,
            "RECON must stay blocked under CurrentSideFull"
        );
        assert_eq!(
            ask(&sim, "LOCKED_T3"),
            CanBuild::No,
            "LOCKED_T3 must stay blocked under ignore_prerequisites"
        );

        sim.debug_tools.flags.tech_all = true;
        assert_eq!(
            ask(&sim, "RECON"),
            CanBuild::No,
            "RECON must stay blocked under tech_all"
        );
        assert_eq!(
            ask(&sim, "LOCKED_T3"),
            CanBuild::No,
            "LOCKED_T3 must stay blocked under tech_all"
        );
    }

    #[test]
    fn offline_admission_stays_inert_until_explicit_sandbox_toggle_is_enabled() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]
BaseUnit=AMCV
                 [InfantryTypes]
0=E1
                 [BuildingTypes]
0=UNTRAIN_DEF
1=GATECH
                 [E1]
Strength=200
Cost=200
Trainable=yes
                 [UNTRAIN_DEF]
Strength=1000
Cost=2000
Trainable=no
                 [GATECH]
Strength=600
Cost=2000
TechLevel=8
",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        // Offline admission alone must NOT bind owner or activate sandbox on frame 0!
        assert_eq!(sim.debug_tools.owner, None);
        assert!(!sim.offline_sandbox_active());
        assert!(!sim.cheat_flags().active());

        let enemy = sim.interner.intern("Enemy");
        sim.houses
            .register(HouseState::new(enemy, 1, None, false, 0, 10));
        let untrain_def = sim.interner.intern("UNTRAIN_DEF");
        let e1 = sim.interner.intern("E1");
        for mut e in [
            GameEntity::new_at_frame_zero_for_test(
                1, 10, 10, 0, 0, owner, crate::sim::combat::Health::new(1000), untrain_def,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                2, 12, 10, 0, 0, enemy, crate::sim::combat::Health::new(200), e1,
                crate::map::entities::EntityCategory::Infantry, 0, 1, false,
            ),
        ] {
            e.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(e);
        }
        let owner_name = sim.interner.resolve(owner).to_string();
        let _ = sim.spawn_object("GATECH", &owner_name, 14, 10, 0, &rules).unwrap();

        // With default CheatFlags, Trainable=no structure gains 0 XP and match stays unmodified!
        sim.trainer_record_overcap_kill_xp(
            2,
            crate::sim::combat::KillSource::Techno(Some(1)),
            200,
            &rules,
        );
        assert_eq!(f32::from_bits(sim.entities().get(1).unwrap().veterancy.raw().bits()), 0.0);

        // Once user explicitly enables `untrainable_gain_xp`, sandbox activates and awards XP.
        sim.set_cheat_flags(CheatFlags {
            untrainable_gain_xp: true,
            ..CheatFlags::default()
        })
        .unwrap();
        assert!(sim.offline_sandbox_active());
        sim.trainer_record_overcap_kill_xp(
            2,
            crate::sim::combat::KillSource::Techno(Some(1)),
            200,
            &rules,
        );
        assert!(f32::from_bits(sim.entities().get(1).unwrap().veterancy.raw().bits()) > 0.0);
    }

    #[test]
    fn b3_nuclear_radiation_genetic_20pct_execute_decision_b_scope_and_ion_repair() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [Warheads]\n0=SA\n\
                 [Radiation]\nRadDurationMultiple=1\nRadApplicationDelay=16\nRadLevelMax=500\nRadLevelDelay=90\nRadLightDelay=90\nRadLevelFactor=0.2\nRadLightFactor=0.1\nRadTintFactor=1.0\nRadColor=0,255,0\nRadSiteWarhead=SA\n\
                 [SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
                 [InfantryTypes]\n0=E1\n1=INIT\n\
                 [VehicleTypes]\n0=APOC\n1=HTNK\n\
                 [BuildingTypes]\n0=HVY_EMPL\n\
                 [E1]\nStrength=200\nCost=200\n\
                 [INIT]\nStrength=200\nCost=200\n\
                 [APOC]\nStrength=800\nCost=1750\n\
                 [HTNK]\nStrength=1000\nCost=900\n\
                 [HVY_EMPL]\nStrength=1200\nCost=2000\nRepairable=no\nClickRepairable=no\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(64, 64);
        sim.install_resolved_terrain_for_new_map(terrain);
        let enemy = sim.interner.intern("Enemy");
        sim.houses
            .register(HouseState::new(enemy, 1, None, false, 0, 10));

        let e1 = sim.interner.intern("E1");
        let apoc = sim.interner.intern("APOC");
        let htnk = sim.interner.intern("HTNK");
        let hvy_empl = sim.interner.intern("HVY_EMPL");

        for mut e in [
            GameEntity::new_at_frame_zero_for_test(
                1, 20, 20, 0, 0, owner, crate::sim::combat::Health::new(200), e1,
                crate::map::entities::EntityCategory::Infantry, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                2, 21, 20, 0, 0, owner, crate::sim::combat::Health::new(800), apoc,
                crate::map::entities::EntityCategory::Unit, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                3, 25, 25, 0, 0, enemy, crate::sim::combat::Health::new(150), htnk,
                crate::map::entities::EntityCategory::Unit, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                4, 15, 15, 0, 0, owner, crate::sim::combat::Health::new(800), hvy_empl,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
        ] {
            e.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(e);
        }

        sim.debug_tools.commander_profile.armory.sandbox_unlock_all = true;
        sim.trainer_select_armory_slot("soviet_air", Some("refit_soviet_nuclear"))
            .unwrap();
        sim.trainer_select_armory_slot("side4_specops", Some("refit_side4_ion_cutter"))
            .unwrap();

        // Basic rifleman E1 does NOT trigger Soviet Nuclear radiation,
        // while Soviet heavy armor APOC DOES deposit real residual radiation via `world.radiation`!
        on_debug_combat_after_damage(&mut sim, 3, 1, Some(owner), Some(50), false, &rules);
        assert!(
            sim.radiation.site_at((25, 25)).is_none(),
            "E1 rifle must NOT proc SovietNuclearWeaponsRefit"
        );
        on_debug_combat_after_damage(&mut sim, 3, 2, Some(owner), Some(100), false, &rules);
        assert!(
            sim.radiation.site_at((25, 25)).is_some(),
            "SovietNuclearWeaponsRefit must deposit real residual radiation at target cell"
        );

        // Side4HeavyDefenseRefit: allows manual wrench repair on HVY_EMPL even when Repairable=no!
        assert!(trainer_heavy_defense_admits_repair(
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &sim.substrate.entities,
            &sim.interner,
            4,
        ));

        // Side3BioContagionRefit: executes enemy HTNK (strength 1000) at 150 HP (<20% = 200 HP)
        // when hit by Infantry (E1/INIT), NOT at hardcoded <=80 HP!
        sim.trainer_select_armory_slot("side3_infantry", Some("refit_side3_genetic"))
            .unwrap();
        on_debug_combat_after_damage(&mut sim, 3, 1, Some(owner), Some(10), false, &rules);
        assert!(
            sim.entities()
                .get(3)
                .is_none_or(|e| e.health.current() <= 0 || e.death.is_dying() || !e.lifecycle.object_alive()),
            "Side3BioContagionRefit must execute hostile non-structure below 20% real max HP (150/1000)"
        );
    }

    #[test]
    fn d1_d2_d3_deferred_transmutation_tower_rush_cap_and_avenger_toggle_clear() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [InfantryTypes]\n0=E1\n\
                 [VehicleTypes]\n0=HTNK\n1=APOC\n2=ZEP\n\
                 [BuildingTypes]\n0=DEF_TURR\n\
                 [E1]\nStrength=200\nCost=200\nSpeed=4\nSpeedType=Foot\nMovementZone=Infantry\n\
                 [HTNK]\nStrength=400\nCost=900\nSpeed=6\nSpeedType=Track\nMovementZone=Normal\n\
                 [APOC]\nStrength=800\nCost=1750\nSpeed=4\nSpeedType=Track\nMovementZone=Normal\n\
                 [ZEP]\nStrength=2000\nCost=2000\nSpeed=5\nSpeedType=Track\nMovementZone=Fly\nJumpJet=yes\n\
                 [DEF_TURR]\nStrength=600\nCost=600\n\
                 [Clear]\nTrack=100%\nFoot=100%\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(128, 128);
        sim.install_resolved_terrain_for_new_map(terrain);
        sim.set_playfield_bounds_for_test(Some(
            crate::map::playfield::PlayfieldBounds::from_normalized_local_size(64, 2, 2, 60, 60),
        ));
        let enemy = sim.interner.intern("Enemy");
        sim.houses
            .register(HouseState::new(enemy, 1, None, false, 0, 10));

        let e1 = sim.interner.intern("E1");
        let htnk = sim.interner.intern("HTNK");
        let zep = sim.interner.intern("ZEP");
        for mut e in [
            GameEntity::new_at_frame_zero_for_test(
                1, 60, 60, 0, 0, owner, crate::sim::combat::Health::new(200), e1,
                crate::map::entities::EntityCategory::Infantry, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                2, 62, 60, 0, 0, enemy, crate::sim::combat::Health::new(400), htnk,
                crate::map::entities::EntityCategory::Unit, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                3, 64, 60, 0, 0, enemy, crate::sim::combat::Health::new(2000), zep,
                crate::map::entities::EntityCategory::Unit, 0, 1, false,
            ),
        ] {
            e.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(e);
        }

        // Kill callback queues transmutation WITHOUT removing killer synchronously!
        sim.trainer_update_commander_profile(|p| {
            p.enemy_mutations.transmutation = true;
            p.enemy_mutations.avenger = true;
        })
        .unwrap();
        sim.debug_tools.enemy_avenger_stacks.insert(2, 3);
        sim.trainer_record_overcap_kill_xp(
            1,
            crate::sim::combat::KillSource::Techno(Some(2)),
            200,
            &rules,
        );
        assert!(
            sim.entities().get(2).is_some(),
            "killer must NOT be removed synchronously inside kill callback"
        );
        assert_eq!(sim.debug_tools.pending_transmutations.len(), 1);

        // Next tick safely spawns evolved unit first, then removes old unit!
        let evolved = sim.run_deferred_transmutations(owner, &rules);
        assert_eq!(evolved, 1);
        assert!(sim.entities().get(2).is_none());
        assert!(
            sim.entities()
                .values()
                .any(|e| e.owner() == enemy && sim.interner.resolve(e.type_ref()) == "APOC"),
            "Soviet HTNK should evolve along Soviet chain to APOC"
        );

        // Flying JumpJet ZEP must NOT be transmuted!
        sim.debug_tools.pending_transmutations.push((3, enemy));
        assert_eq!(sim.run_deferred_transmutations(owner, &rules), 0);
        assert!(sim.entities().get(3).is_some());

        // D3: turning off Avenger mutator immediately clears stacks and stops ROF/damage bonus!
        sim.debug_tools.enemy_avenger_stacks.insert(3, 5);
        sim.trainer_update_commander_profile(|p| {
            p.enemy_mutations.avenger = false;
        })
        .unwrap();
        assert!(sim.debug_tools.enemy_avenger_stacks.is_empty());
        assert_eq!(
            trainer_scale_rof(&sim.session, &sim.debug_tools, &sim.houses, enemy, 3, 100),
            100
        );
    }

    #[test]
    fn c2_flying_units_excluded_from_outer_belt_and_deadlock_evacuation() {
        use crate::sim::ai_doctrine::AiProdSpeed;
        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [BuildingTypes]\n0=GAWEAP\n1=NACNST\n\
                 [VehicleTypes]\n0=ZEP\n\
                 [GAWEAP]\nStrength=1000\nCost=2000\nFactory=UnitType\n\
                 [NACNST]\nStrength=1000\nCost=2500\n\
                 [ZEP]\nStrength=2000\nCost=2000\nSpeed=5\nSpeedType=Track\nMovementZone=Fly\nJumpJet=yes\n\
                 [Clear]\nTrack=100%\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(128, 128);
        sim.install_resolved_terrain_for_new_map(terrain);
        sim.set_playfield_bounds_for_test(Some(
            crate::map::playfield::PlayfieldBounds::from_normalized_local_size(64, 2, 2, 60, 60),
        ));
        let helper = sim.interner.intern("HelperAI_1");
        sim.houses
            .register(HouseState::new(helper, 1, None, false, 0, 10));
        sim.debug_tools.helper_ai_houses.push(helper);
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;

        let wf = sim.interner.intern("GAWEAP");
        let zep = sim.interner.intern("ZEP");
        for mut e in [
            GameEntity::new_at_frame_zero_for_test(
                10, 50, 64, 0, 0, helper, crate::sim::combat::Health::new(1000), wf,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                20, 50, 65, 0, 0, helper, crate::sim::combat::Health::new(2000), zep,
                crate::map::entities::EntityCategory::Unit, 0, 1, false,
            ),
        ] {
            e.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(e);
        }
        assert!(
            sim.trainer_outer_belt_exit_cell(helper, 10, 20, &rules)
                .is_none(),
            "C2: JumpJet/Fly Unit (ZEP) must be excluded from outer-belt ground exit"
        );
        assert_eq!(sim.evacuate_dynamic_ai_base_deadlocks(owner, 0, &rules), 0);
        assert_eq!(sim.evacuate_dynamic_ai_base_deadlocks(owner, 400, &rules), 0);
    }

    #[test]
    fn e3_initial_overcap_initializes_xp_floor_and_ai_sw_disabled_covers_enemy_and_ally() {
        let (mut sim, owner) = offline();
        let ally = sim.interner.intern("AllyHouse");
        let enemy = sim.interner.intern("EnemyHouse");
        sim.houses
            .register(HouseState::new(ally, 1, None, false, 0, 10));
        sim.houses
            .register(HouseState::new(enemy, 2, None, false, 0, 10));
        sim.debug_tools.helper_ai_houses.push(ally);

        // E3: pre-promoting to Lv.3 initializes overcap_xp floor >= 1.0!
        let e1 = sim.interner.intern("E1");
        let mut u = GameEntity::new_at_frame_zero_for_test(
            1, 10, 10, 0, 0, owner, crate::sim::combat::Health::new(200), e1,
            crate::map::entities::EntityCategory::Infantry, 0, 1, false,
        );
        u.lifecycle.set_in_limbo_for_test(false);
        sim.substrate.entities.insert(u);
        sim.debug_tools.flags.initial_vet_level = 3;
        sim.trainer_apply_initial_vet_level(1);
        assert_eq!(sim.trainer_overcap_rank(1), 3);
        assert!(sim.debug_tools.overcap_xp.get(&1).copied().unwrap_or(0.0) >= 1.0);

        // E1: unified trainer_ai_sw_disabled disables Enemy AI when sw_enemy_rate==0,
        // disables Ally AI when sw_ally_rate==0, and NEVER disables local human player!
        let mut flags = CheatFlags::default();
        flags.sw_enemy_rate = 0;
        flags.sw_ally_rate = 2;
        sim.set_cheat_flags(flags).unwrap();
        assert!(sim.trainer_ai_sw_disabled(enemy));
        assert!(!sim.trainer_ai_sw_disabled(ally));
        assert!(!sim.trainer_ai_sw_disabled(owner));

        flags.sw_ally_rate = 0;
        flags.sw_enemy_rate = 2;
        sim.set_cheat_flags(flags).unwrap();
        assert!(sim.trainer_ai_sw_disabled(ally));
        assert!(!sim.trainer_ai_sw_disabled(enemy));
        assert!(!sim.trainer_ai_sw_disabled(owner));
    }

    #[test]
    fn outer_belt_large_base_radius_and_empty_beacon_multi_target_sharding() {
        // 1) Sprawling BugRush base with base_half = 24 MUST NOT collapse inside building box:
        //    r_start >= 27 and r_end >= 36!
        let (r_start, r_end) = outer_belt_radius_bounds(24, 12, 18, 128);
        assert!(r_start >= 27, "expected r_start >= 27, got {r_start}");
        assert!(r_end >= 36, "expected r_end >= 36, got {r_end}");

        let rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::from_str(
                "[General]\nBaseUnit=AMCV\n\
                 [Warheads]\n0=AP\n\
                 [BuildingTypes]\n0=GAWEAP\n1=NACNST\n\
                 [VehicleTypes]\n0=HTNK\n\
                 [GAWEAP]\nStrength=1000\nCost=2000\nFactory=UnitType\n\
                 [NACNST]\nStrength=1000\nCost=2500\n\
                 [HTNK]\nStrength=400\nCost=900\nSpeed=6\nSpeedType=Track\nMovementZone=Normal\nPrimary=120mm\n\
                 [120mm]\nDamage=50\nROF=50\nRange=5\nProjectile=Cannon\nWarhead=AP\n\
                 [Cannon]\n\
                 [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
                 [Clear]\nTrack=100%\n",
            ),
        )
        .unwrap();
        let (mut sim, owner) = offline();
        let terrain = crate::map::resolved_terrain::test_retail_clear_grid(128, 128);
        sim.install_resolved_terrain_for_new_map(terrain);
        sim.set_playfield_bounds_for_test(Some(
            crate::map::playfield::PlayfieldBounds::from_normalized_local_size(128, 2, 2, 124, 124),
        ));
        let helper = sim.interner.intern("HelperAI_1");
        let enemy = sim.interner.intern("Enemy");
        sim.houses
            .register(HouseState::new(helper, 1, None, false, 0, 10));
        sim.houses
            .register(HouseState::new(enemy, 2, None, false, 0, 10));
        sim.debug_tools.helper_ai_houses.push(helper);
        sim.debug_tools.ai_doctrine.beacons.clear();
        sim.debug_tools.helper_ai_beacon = None;

        let wf = sim.interner.intern("GAWEAP");
        let cy = sim.interner.intern("NACNST");
        let htnk = sim.interner.intern("HTNK");

        // Sprawling helper base spanning x=36..=84 (base_half = 24), y=56..=72.
        for mut e in [
            GameEntity::new_at_frame_zero_for_test(
                10, 36, 64, 0, 0, helper, crate::sim::combat::Health::new(1000), wf,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                11, 84, 64, 0, 0, helper, crate::sim::combat::Health::new(1000), wf,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            // Two distinct enemy structures far apart so empty-beacon sharding splits attackers!
            GameEntity::new_at_frame_zero_for_test(
                100, 110, 30, 0, 0, enemy, crate::sim::combat::Health::new(1000), cy,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            GameEntity::new_at_frame_zero_for_test(
                101, 110, 95, 0, 0, enemy, crate::sim::combat::Health::new(1000), cy,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
            // Player anchor structure.
            GameEntity::new_at_frame_zero_for_test(
                12, 60, 64, 0, 0, owner, crate::sim::combat::Health::new(1000), cy,
                crate::map::entities::EntityCategory::Structure, 0, 1, false,
            ),
        ] {
            e.lifecycle.set_in_limbo_for_test(false);
            sim.substrate.entities.insert(e);
        }

        let belt = sim
            .trainer_find_open_outer_belt_cell(
                helper,
                0,
                12,
                18,
                crate::rules::locomotor_type::SpeedType::Track,
                crate::rules::locomotor_type::MovementZone::Normal,
                &rules,
                &[],
            )
            .expect("sprawling base_half=24 base must still find an open outer-belt cell");
        assert!(
            belt.0 < 36 || belt.0 > 84 || belt.1 < 64 || belt.1 > 64,
            "outer belt cell {:?} must sit strictly outside sprawling base box",
            belt
        );

        // 2) Multi-target sharding with NO tactical beacons + pushing base-lingering Move unit!
        for id in [20u64, 21, 22, 23, 24] {
            let mut u = GameEntity::new_at_frame_zero_for_test(
                id, 60, 64, 0, 0, helper, crate::sim::combat::Health::new(400), htnk,
                crate::map::entities::EntityCategory::Unit, 0, 1, false,
            );
            u.lifecycle.set_in_limbo_for_test(false);
            if id == 23 {
                u.mission.assign_transition(
                    crate::sim::mission::MissionId::from_known(crate::sim::mission::MissionType::Move),
                    0,
                );
                sim.debug_tools.dynamic_ai_base_linger.insert(id, 0);
            } else {
                u.mission.assign_transition(
                    crate::sim::mission::MissionId::from_known(crate::sim::mission::MissionType::Guard),
                    0,
                );
            }
            sim.substrate.entities.insert(u);
        }

        sim.debug_tools.flags.helper_ai_stance = 0; // Free-Fight
        let flags = sim.debug_tools.flags;
        sim.apply_helper_ai_stance(owner, flags, 120, &rules);

        let u20 = sim.entities().get(20).unwrap();
        let u21 = sim.entities().get(21).unwrap();
        let t20 = u20
            .seldom
            .mega_mission
            .destination()
            .or_else(|| u20.attack_target.target());
        let t21 = u21
            .seldom
            .mega_mission
            .destination()
            .or_else(|| u21.attack_target.target());
        assert!(
            matches!(t20, Some(crate::sim::combat::TargetKind::Cell(110, 30 | 95) | crate::sim::combat::TargetKind::Entity(100 | 101)))
                && matches!(t21, Some(crate::sim::combat::TargetKind::Cell(110, 30 | 95) | crate::sim::combat::TargetKind::Entity(100 | 101)))
                && t20 != t21,
            "empty-beacon free-fight must shard attacking units across distinct hostile targets (got {:?} vs {:?})",
            t20,
            t21
        );
        let u23 = sim.entities().get(23).unwrap();
        assert!(
            u23.seldom.mega_mission.is_attack_move()
                || matches!(
                    u23.mission.queued().known().or_else(|| u23.mission.current().known()),
                    Some(crate::sim::mission::MissionType::AttackMove)
                ),
            "base-lingering unit stuck in Move must be pushed out via AttackMove"
        );
    }

    #[test]
    fn zero_power_map_override_prevents_infinite_power_plant_splice_loop() {
        // Mirrors campaign maps that override GACNST/GAPOWR/POWR_UPG
        // to Power=0 while keeping another faction's plant (S4POWR) positive and GAREFN at -40.
        let ini = "\
[Sides]
GDI=SideACountry
Nod=Russians
ThirdSide=YuriCountry
FourthSide=FourthSideCountry
[Countries]
0=SideACountry
1=Russians
2=YuriCountry
3=FourthCountry
[SideACountry]
Side=GDI
SmartAI=yes
AI.PowerPlants=GAPOWR,POWR_UPG
[Russians]
Side=Nod
SmartAI=yes
AI.PowerPlants=NAPOWR,NANRCT
[YuriCountry]
Side=ThirdSide
SmartAI=yes
AI.PowerPlants=YAPOWR
[FourthCountry]
Side=FourthSide
SmartAI=yes
AI.PowerPlants=S4POWR
[General]
VeraAI=yes
BaseUnit=AMCV
HarvesterUnit=CMIN
GDIPowerPlant=GAPOWR
NodRegularPower=NAPOWR
ThirdPowerPlant=YAPOWR
BuildSpeed=.1
AIExtraRefineries=1,1,1
[AI]
BuildConst=GACNST
BuildPower=GAPOWR,NAPOWR,YAPOWR,S4POWR
BuildRefinery=GAREFN
BuildBarracks=GAPILE
BuildWeapons=GAWEAP
BuildRadar=GAAIRC
BuildTech=GATECH
BuildDefense=GAPILL
AlliedBaseDefenses=GAPILL
AlliedBaseDefenseCounts=1,1,1
[VehicleTypes]
0=AMCV
1=CMIN
2=MTNK
[InfantryTypes]
0=E1
1=ADOG
[AircraftTypes]
[BuildingTypes]
0=GACNST
1=GAPOWR
2=POWR_UPG
3=GAPILE
4=GAREFN
5=GAWEAP
6=GAAIRC
7=GATECH
8=GAPILL
9=S4POWR
[AMCV]
Strength=1000
Speed=6
DeploysInto=GACNST
Owner=SideACountry
TechLevel=10
Cost=3000
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
[CMIN]
Strength=1000
Speed=6
Harvester=yes
Owner=SideACountry
TechLevel=2
Cost=1400
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
[MTNK]
Strength=400
Speed=6
Owner=SideACountry
TechLevel=3
Cost=700
Prerequisite=GAWEAP
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
[E1]
Strength=125
Speed=4
Owner=SideACountry
TechLevel=1
Cost=200
Prerequisite=GAPILE
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}
[ADOG]
Strength=100
Speed=8
DetectDisguise=yes
Owner=SideACountry
TechLevel=1
Cost=200
Prerequisite=GAPILE
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}
[GACNST]
ConstructionYard=yes
Factory=BuildingType
Strength=1000
TechLevel=10
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Cost=3000
Power=0
[GAPOWR]
Strength=750
TechLevel=1
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Prerequisite=GACNST
Cost=800
Power=0
Adjacent=3
[POWR_UPG]
Strength=750
TechLevel=1
Owner=SideACountry
PowersUpBuilding=GAPOWR
Cost=500
Power=0
[S4POWR]
Strength=750
TechLevel=1
Owner=SideACountry,FourthCountry
AIBasePlanningSide=3
Prerequisite=S4CNST
Cost=800
Power=200
[GAPILE]
Strength=900
TechLevel=1
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Prerequisite=GACNST
Factory=InfantryType
Cost=500
Power=-10
Adjacent=2
[GAREFN]
Strength=1000
TechLevel=2
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Refinery=yes
FreeUnit=CMIN
Prerequisite=GACNST
Cost=2000
Power=-40
Adjacent=2
[GAWEAP]
Strength=1200
TechLevel=3
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
WeaponsFactory=yes
Factory=UnitType
Prerequisite=GAREFN,GAPOWR,GACNST
Cost=2000
Power=-100
Adjacent=2
[GAAIRC]
Strength=600
TechLevel=4
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Prerequisite=GAREFN,GACNST
Cost=1000
Power=-50
Adjacent=2
[GATECH]
Strength=600
TechLevel=7
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Prerequisite=GAWEAP,GAAIRC
Cost=2000
Power=-100
Adjacent=2
[GAPILL]
Strength=400
TechLevel=2
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
IsBaseDefense=yes
Prerequisite=GAPILE
Cost=500
Power=0
Adjacent=2
";
        let art = "\
[GACNST]\nFoundation=4x4\n
[GAPOWR]\nFoundation=2x2\n
[GAPILE]\nFoundation=3x2\n
[GAREFN]\nFoundation=4x3\n
[GAWEAP]\nFoundation=5x3\n
[GAAIRC]\nFoundation=3x2\n
[GATECH]\nFoundation=3x2\n
[GAPILL]\nFoundation=1x1\n
";
        let mut rules = crate::rules::ruleset::RuleSet::from_ini_with_fixed_art_for_test(
            &crate::sim::arena_fixture::clear_ground_ini(ini),
            &crate::rules::ini_parser::IniFile::from_str(art),
        )
        .unwrap();
        rules.set_ares_form_for_test(true);

        // Must recognize SideACountry has no positive early power plant despite S4POWR listing SideACountry in Owner=.
        assert!(
            !dynamic_ai_has_positive_early_power_plant(&rules, "SideACountry", 0),
            "SideACountry AI.PowerPlants=[GAPOWR(0), POWR_UPG(0)] has no positive early plant"
        );
        assert!(
            dynamic_ai_has_positive_early_power_plant(&rules, "FourthCountry", 3),
            "FourthCountry AI.PowerPlants=[S4POWR(200)] has a positive early plant"
        );

        let mut sim = crate::sim::arena_fixture::rival_arena(&rules, 123);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let owner = sim.houses.order()[0];
        sim.session.set_current_house_for_test(Some(owner));
        sim.houses.get_mut(&owner).unwrap().set_is_human_for_test(true);
        sim.session.set_game_mode(crate::sim::scenario_session::ScenarioGameMode::Campaign);
        sim.debug_tools.owner = Some(owner);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let _ = sim.spawn_object("GACNST", "Russians", 50, 50, 0, &rules);
        sim.debug_tools.ai_doctrine.build_mode = crate::sim::ai_doctrine::AiBuildMode::Conservative;
        sim.debug_tools.ai_doctrine.prod_speed = crate::sim::ai_doctrine::AiProdSpeed::Burst1000;

        let (hk, _) = sim
            .trainer_spawn_dynamic_ai_at_cell(
                Some((20, 20)),
                crate::sim::ai_doctrine::AiSpawnAllegiance::AllyHelper,
                0,
                Some("allied_balanced"),
                &rules,
            )
            .unwrap();
        let ally = sim.interner.intern(&hk);
        let garefn_idx = rules.building_type_index("GAREFN").unwrap();
        let initial_plan_len = sim.houses.get(&ally).unwrap().base_plan().nodes().len();

        for f in 0..320 {
            if f > 0 && f % 30 == 0 {
                sim.bring_base_building_forward(ally, garefn_idx);
            }
            sim.advance_tick(&[], Some(&rules), None, None, 33);
        }

        let mut gapowr_count = 0usize;
        let mut garefn_count = 0usize;
        let mut gapile_count = 0usize;
        for e in sim.substrate.entities.values() {
            if e.owner() == ally && e.lifecycle.object_alive() && !e.lifecycle.in_limbo() {
                match sim.interner.resolve(e.type_ref()) {
                    "GAPOWR" => gapowr_count += 1,
                    "GAREFN" => garefn_count += 1,
                    "GAPILE" => gapile_count += 1,
                    _ => {}
                }
            }
        }
        let final_plan_len = sim.houses.get(&ally).unwrap().base_plan().nodes().len();
        let power = sim.power_states.get(&ally).expect("ally power state");
        assert!(
            power.total_output() >= 10_000 && !power.is_low_power(),
            "zero-power campaign map dynamic AI must receive baseline aux power, got ({}, {})",
            power.total_output(),
            power.total_drain()
        );
        assert!(
            gapowr_count <= 2,
            "must never loop-build 0-power GAPOWR (built {gapowr_count})"
        );
        assert!(
            final_plan_len <= initial_plan_len + 2,
            "base plan must not bloat with spliced 0-power plants ({initial_plan_len} -> {final_plan_len})"
        );
        assert!(
            garefn_count >= 1 && gapile_count >= 1,
            "dynamic AI must progress to GAREFN ({garefn_count}) and GAPILE ({gapile_count})"
        );
    }

    #[test]
    fn switching_ai_prod_speed_immediately_refreshes_in_progress_factory_rate() {
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;
        use crate::sim::ai_doctrine::AiProdSpeed;
        use crate::sim::house_state::HouseState;
        use crate::sim::production::{ProductionCategory, ProductionSelection};

        let ini = "\
[General]
BuildSpeed=1.0
[Countries]
0=Americans
[Sides]
GDI=Americans
[Americans]
Side=GDI
[BuildingTypes]
0=GACNST
1=GAPOWR
[GACNST]
ConstructionYard=yes
Factory=BuildingType
Owner=Americans
Cost=2500
Strength=1000
TechLevel=1
Foundation=4x4
[GAPOWR]
Owner=Americans
Prerequisite=GACNST
Cost=2000
Strength=750
Power=200
TechLevel=1
Foundation=2x2
";
        let rules = RuleSet::from_ini(&IniFile::from_str(ini)).expect("rules");
        let mut sim = Simulation::with_seed(9);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let player = sim.interner.intern("Americans");
        let ally = sim.interner.intern("AllyAI_1");
        sim.houses
            .register(HouseState::new(player, 0, Some(player), true, 10_000, 10));
        sim.houses
            .register(HouseState::new(ally, 0, Some(player), false, 10_000, 10));
        sim.session.set_current_house_for_test(Some(player));
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.debug_tools.helper_ai_houses.push(ally);

        let _yard = sim
            .spawn_object("GACNST", "AllyAI_1", 10, 10, 0, &rules)
            .expect("yard");
        let sel = ProductionSelection::for_type(&rules, rules.object("GAPOWR").unwrap())
            .expect("selection");
        let mut effects = crate::sim::world::FrameEffects::empty();
        assert!(
            crate::sim::production::enqueue_selected(
                &mut sim,
                &rules,
                ally,
                sel,
                &mut effects,
                false
            )
            .is_ok()
        );
        let rate_normal = sim
            .production
            .factories()
            .view(ally, ProductionCategory::Building)
            .expect("building factory")
            .step_rate_frames();
        assert!(rate_normal > 1, "expected 1x build rate > 1, got {rate_normal}");

        sim.trainer_update_ai_doctrine(|d| {
            d.prod_speed = AiProdSpeed::Ultra4x;
        })
        .expect("update doctrine");
        sim.apply_debug_tools(&rules);

        let rate_4x = sim
            .production
            .factories()
            .view(ally, ProductionCategory::Building)
            .expect("building factory")
            .step_rate_frames();
        assert!(
            rate_4x < rate_normal,
            "switching AiProdSpeed to Ultra4x must immediately reduce step_rate_frames ({rate_normal} -> {rate_4x})"
        );
    }

    #[test]
    fn dynamic_ai_enables_vera_commander_with_vera_ai_false_and_bypasses_campaign_tech_locks() {
        use crate::rules::base_tech_manifest::BaseTechManifest;
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;
        use crate::sim::ai_doctrine::{AiProdSpeed, AiSpawnAllegiance};

        let base_ini = "\
[Sides]
GDI=SideACountry
Nod=Russians
[Countries]
0=SideACountry
1=Russians
[SideACountry]
Side=GDI
Multiplay=yes
ListIndex=0
AIRandomSelectionWeight=1
[Russians]
Side=Nod
Multiplay=yes
ListIndex=1
AIRandomSelectionWeight=1
[General]
VeraAI=no
BaseUnit=AMCV
HarvesterUnit=CMIN
GDIPowerPlant=GAPOWR
BuildSpeed=.1
AIExtraRefineries=1,1,1
[AI]
BuildConst=GACNST
BuildPower=GAPOWR
BuildRefinery=GAREFN
BuildBarracks=GAPILE
BuildWeapons=GAWEAP
BuildRadar=GAAIRC
BuildTech=GATECH
BuildDefense=GAPILL
AlliedBaseDefenses=GAPILL
AlliedBaseDefenseCounts=1,1,1
[VehicleTypes]
0=AMCV
1=CMIN
2=MTNK
3=LOCKED_T3
[InfantryTypes]
0=E1
[BuildingTypes]
0=GACNST
1=GAPOWR
2=GAPILE
3=GAREFN
4=GAWEAP
5=GAAIRC
6=GATECH
7=GAPILL
8=AILOCK
[AMCV]
Strength=1000
Speed=6
DeploysInto=GACNST
Owner=SideACountry,Russians
TechLevel=10
Cost=3000
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
[CMIN]
Strength=1000
Speed=6
Harvester=yes
Owner=SideACountry
TechLevel=2
Cost=1400
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
[MTNK]
Strength=400
Speed=6
Owner=SideACountry
TechLevel=3
Cost=700
Prerequisite=GAWEAP
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
[LOCKED_T3]
Strength=800
Speed=6
Owner=SideACountry
TechLevel=9
Cost=2000
Prerequisite=GAWEAP,GATECH,AILOCK
[E1]
Strength=125
Speed=4
Owner=SideACountry
TechLevel=1
Cost=200
Prerequisite=GAPILE
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}
[GACNST]
ConstructionYard=yes
Factory=BuildingType
Strength=1000
TechLevel=10
Owner=SideACountry,Russians
AIBasePlanningSide=0
AIBuildThis=yes
Cost=3000
[GAPOWR]
Strength=750
TechLevel=1
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Prerequisite=GACNST
Cost=800
Power=200
[GAPILE]
Strength=900
TechLevel=1
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Prerequisite=GACNST
Factory=InfantryType
Cost=500
Power=-20
[GAREFN]
Strength=1000
TechLevel=2
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Refinery=yes
FreeUnit=CMIN
Prerequisite=GACNST
Cost=2000
Power=-50
[GAWEAP]
Strength=1200
TechLevel=3
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
WeaponsFactory=yes
Factory=UnitType
Prerequisite=GAREFN,GAPOWR,GACNST
Cost=2000
Power=-100
[GAAIRC]
Strength=600
TechLevel=4
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Radar=yes
Prerequisite=GAREFN,GACNST
Cost=1000
Power=-50
[GATECH]
Strength=600
TechLevel=7
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
Prerequisite=GAWEAP,GAAIRC
Cost=2000
Power=-100
[GAPILL]
Strength=400
TechLevel=2
Owner=SideACountry
AIBasePlanningSide=0
AIBuildThis=yes
IsBaseDefense=yes
Prerequisite=GAPILE
Cost=500
[AILOCK]
Strength=100
TechLevel=-1
";
        let manifest = BaseTechManifest::from_base_ini(&IniFile::from_str(base_ini));
        // Campaign map overrides GAREFN, GAWEAP, GATECH, MTNK, and AILOCK-gated LOCKED_T3 to TechLevel=-1!
        let map_ini = format!(
            "{base_ini}\n[GAREFN]\nTechLevel=-1\n[GAWEAP]\nTechLevel=-1\n[GATECH]\nTechLevel=-1\n[MTNK]\nTechLevel=-1\n[LOCKED_T3]\nTechLevel=-1\n"
        );
        let art = "\
[GACNST]\nFoundation=4x4\n
[GAPOWR]\nFoundation=2x2\n
[GAPILE]\nFoundation=3x2\n
[GAREFN]\nFoundation=4x3\n
[GAWEAP]\nFoundation=5x3\n
[GAAIRC]\nFoundation=3x2\n
[GATECH]\nFoundation=3x2\n
[GAPILL]\nFoundation=1x1\n
";
        let mut rules = RuleSet::from_ini_with_fixed_art_for_test(
            &crate::sim::arena_fixture::clear_ground_ini(&map_ini),
            &IniFile::from_str(art),
        )
        .unwrap();
        rules.set_base_tech_manifest(manifest);
        assert!(!rules.general.vera_ai, "external mod rules have VeraAI=no");

        let mut sim = crate::sim::arena_fixture::rival_arena_with_size(&rules, 42, 64);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let owner = sim.houses.order()[0];
        sim.session.set_current_house_for_test(Some(owner));
        sim.houses.get_mut(&owner).unwrap().set_is_human_for_test(true);
        sim.houses.get_mut(&owner).unwrap().set_tech_level_for_test(2);
        sim.session
            .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::Campaign);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);

        let (hk, _) = sim
            .trainer_spawn_dynamic_ai_at_cell(
                Some((20, 20)),
                AiSpawnAllegiance::AllyHelper,
                0,
                Some("allied_balanced"),
                &rules,
            )
            .expect("spawn dynamic helper AI");
        let ally = sim.interner.intern(&hk);
        let ally_house = sim.houses.get(&ally).unwrap();
        assert!(
            ally_house.plays_commander(),
            "dynamic AI must seat vera_commander even when [General] VeraAI=no"
        );
        assert!(
            sim.debug_tools
                .ai_doctrine
                .doctrine_for_house(&sim.houses, ally)
                .is_some(),
            "dynamic AI must be assigned an AiDoctrinePreset"
        );
        let planned_ids: Vec<&str> = ally_house
            .base_plan()
            .nodes()
            .iter()
            .filter(|n| n.type_or_control >= 0)
            .filter_map(|n| rules.building_type_at(n.type_or_control).map(|b| b.id.as_str()))
            .collect();
        assert!(
            planned_ids.contains(&"GAREFN")
                && planned_ids.contains(&"GAWEAP")
                && planned_ids.contains(&"GATECH"),
            "campaign TechLevel=-1 map locks must not freeze dynamic AI BasePlan after GAPOWR; got {planned_ids:?}"
        );

        // Spawn prereqs for dynamic AI and verify player_can_build (used by vera_commander & ai_unit_choice)
        // restores GATECH & MTNK for dynamic AI while blocking AILOCK-gated LOCKED_T3 and leaving the human
        // player's vanilla campaign sidebar locks untouched!
        let _ally_yard = sim.spawn_object("GACNST", &hk, 18, 20, 0, &rules);
        sim.spawn_object("GAPOWR", &hk, 25, 20, 0, &rules).unwrap();
        sim.spawn_object("GAREFN", &hk, 28, 20, 0, &rules).unwrap();
        sim.spawn_object("GAWEAP", &hk, 33, 20, 0, &rules).unwrap();
        sim.spawn_object("GAAIRC", &hk, 39, 20, 0, &rules).unwrap();
        // Also give human player the same buildings to verify human sidebar keeps campaign locks.
        let human_key = sim.interner.resolve(owner).to_string();
        sim.spawn_object("GACNST", &human_key, 18, 40, 0, &rules).unwrap();
        sim.spawn_object("GAPOWR", &human_key, 25, 40, 0, &rules).unwrap();
        sim.spawn_object("GAREFN", &human_key, 28, 40, 0, &rules).unwrap();
        sim.spawn_object("GAWEAP", &human_key, 33, 40, 0, &rules).unwrap();
        sim.spawn_object("GAAIRC", &human_key, 39, 40, 0, &rules).unwrap();
        let ask_for = |sim: &Simulation, who: InternedId, id: &str| {
            crate::sim::commander_bridge::player_can_build(
                &sim.substrate.entities,
                &sim.interner,
                sim.trainer_effective_type_tech_levels(who),
                &sim.production,
                &sim.session,
                &sim.debug_tools,
                &sim.houses,
                &sim.trigger_runtime,
                &sim.ext_modules,
                &rules,
                who,
                rules.object(id).unwrap(),
            )
        };
        assert!(ask_for(&sim, ally, "GATECH"), "dynamic AI must unlock map-locked GATECH");
        assert!(ask_for(&sim, ally, "MTNK"), "dynamic AI must unlock map-locked MTNK");
        assert!(!ask_for(&sim, ally, "LOCKED_T3"), "dynamic AI must NOT unlock AILOCK-gated LOCKED_T3");
        assert!(
            !ask_for(&sim, owner, "GATECH") && !ask_for(&sim, owner, "MTNK"),
            "human player keeps vanilla campaign locks while bypass_map_tech_lock is false"
        );

        // Verify Normal1x campaign quantitative economy funds dynamic AI deterministically
        // without mining (anchoring at frame 80, then settling 150 elapsed frames = 10s)!
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
        let cur_bal = sim.houses[&ally].economy().credits();
        sim.houses
            .get_mut(&ally)
            .unwrap()
            .economy_mut()
            .add_credits(-cur_bal + 500);
        assert_eq!(sim.houses[&ally].economy().credits(), 500);
        let flags = sim.debug_tools.flags;
        let is_hyper = sim.debug_tools.ai_doctrine.build_mode.allows_clutter_bulldoze();
        let (expected_rate, _) = AiProdSpeed::Normal1x.campaign_quantitative_income(is_hyper);
        sim.apply_helper_ai_stance(owner, flags, 80, &rules);
        sim.apply_helper_ai_stance(owner, flags, 230, &rules);
        assert_eq!(
            sim.houses[&ally].economy().credits(),
            500 + expected_rate * 10,
            "Normal1x campaign quantitative economy must pay exact 10s flow, got {}",
            sim.houses[&ally].economy().credits()
        );
    }

    #[test]
    fn point_teleport_relocates_tanya_and_squad_synchronously_preserving_c4_and_attack() {
        use crate::rules::art_data::ArtRegistry;
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;
        use crate::sim::command::{Command, CommandEnvelope};
        use crate::sim::mission::MissionType;

        let ini = "\
[Countries]
0=Americans
1=Russians
[Sides]
GDI=Americans
Nod=Russians
[Americans]
Side=GDI
[Russians]
Side=Nod
[General]
BaseUnit=AMCV
[Attack]
Rate=.016
[Hunt]
Rate=.016
[Sabotage]
Rate=.016
[CombatDamage]
C4Warhead=SA
C4Delay=.03
[Warheads]
0=SA
[SA]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
InfDeath=1
[Colt45]
Damage=125
ROF=10
Range=6
Warhead=SA
[Sapper]
Damage=2500
ROF=100
Range=1.5
Warhead=SA
[InfantryTypes]
0=TANY
[VehicleTypes]
0=MTNK
[BuildingTypes]
0=NACNST
[TANY]
Strength=200
Cost=1500
Speed=6
C4=yes
Primary=Colt45
Secondary=Sapper
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}
[MTNK]
Strength=400
Cost=700
Speed=6
Primary=Colt45
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
[NACNST]
Strength=1000
Cost=2500
Armor=wood
";
        let art_ini = IniFile::from_str("[NACNST]\nFoundation=2x2\n");
        let mut rules = RuleSet::from_ini_with_fixed_art_for_test(
            &crate::sim::arena_fixture::clear_ground_ini(ini),
            &art_ini,
        )
        .unwrap();
        rules.install_art_data(ArtRegistry::from_ini(&art_ini));
        let mut sim = crate::sim::arena_fixture::rival_arena_with_size(&rules, 77, 64);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let owner = sim.interner.get("Americans").unwrap();
        sim.session.set_current_house_for_test(Some(owner));
        sim.houses.get_mut(&owner).unwrap().set_is_human_for_test(true);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_input_delay_ticks(0);
        sim.session.set_binary_frame_for_test(1);

        let tanya = sim.spawn_object_at_height("TANY", "Americans", 12, 12, 0, 0, &rules).unwrap();
        let t1 = sim.spawn_object_at_height("MTNK", "Americans", 13, 12, 0, 0, &rules).unwrap();
        let t2 = sim.spawn_object_at_height("MTNK", "Americans", 14, 12, 0, 0, &rules).unwrap();
        let far_bldg = sim.spawn_object_at_height("NACNST", "Russians", 45, 45, 0, 0, &rules).unwrap();
        let near_bldg = sim.spawn_object_at_height("NACNST", "Russians", 33, 30, 0, 0, &rules).unwrap();

        // Put Tanya mid-walk on a PlantC4 (Sabotage) mission first, then select Tanya + 2 tanks and point-teleport!
        let tick = sim.session.tick() + 1;
        sim.queue_command(CommandEnvelope::new(
            owner,
            tick,
            Command::PlantC4 {
                attacker_id: tanya,
                target_building_id: far_bldg,
            },
        ));
        for _ in 0..6 {
            let grid = crate::sim::world::path_grid_snapshot(&sim.map.path_grid)
                .map(|g| (*g).clone())
                .unwrap();
            let cmds = sim.take_due_commands();
            sim.advance_tick(&cmds, Some(&rules), Some(&grid), None, 33);
        }
        for id in [tanya, t1, t2] {
            sim.substrate
                .entities
                .get_mut(id)
                .unwrap()
                .seldom
                .selection
                .set_selected_for_test(true);
        }
        assert_eq!(sim.trainer_teleport_selected_to((30, 30), &rules), Ok(3));

        let mut landed_cells = std::collections::BTreeSet::new();
        for id in [tanya, t1, t2] {
            let e = sim.entities().get(id).unwrap();
            assert!(
                e.locomotor
                    .as_ref()
                    .and_then(|l| l.teleport_runtime())
                    .is_none(),
                "unit {id} must NOT have a Teleport piggyback locomotor after point-teleport"
            );
            assert!(
                e.navigation.nav_com().is_none(),
                "unit {id} NavCom must be None after point-teleport so non-MobileFire heroes can shoot"
            );
            assert!(e.attack_target.target().is_none());
            assert_eq!(e.mission.effective().known(), Some(MissionType::Guard));
            landed_cells.insert((e.position.rx(), e.position.ry()));
        }
        assert_eq!(
            landed_cells.len(),
            3,
            "multi-unit point-teleport must spread units onto distinct passable cells: {landed_cells:?}"
        );

        // Immediately order teleported Tanya to C4 `near_bldg` at (33, 30): she must enter & plant C4!
        let tick2 = sim.session.tick() + 1;
        sim.queue_command(CommandEnvelope::new(
            owner,
            tick2,
            Command::PlantC4 {
                attacker_id: tanya,
                target_building_id: near_bldg,
            },
        ));
        let mut planted = false;
        for _ in 0..90 {
            let grid = crate::sim::world::path_grid_snapshot(&sim.map.path_grid)
                .map(|g| (*g).clone())
                .unwrap();
            let cmds = sim.take_due_commands();
            sim.advance_tick(&cmds, Some(&rules), Some(&grid), None, 33);
            if sim
                .entities()
                .get(near_bldg)
                .is_none_or(|b| b.building.pending_c4_detonation.pending().is_some() || !b.lifecycle.object_alive())
            {
                planted = true;
                break;
            }
        }
        assert!(
            planted,
            "Tanya must cleanly walk into building and plant C4 right after point-teleport"
        );
    }

    #[test]
    fn sandbox_qol_protect_objective_instant_win_dismiss_victory_and_custom_squad_work() {
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;
        use crate::sim::combat::{EntityDamageEvent, ReceiverCallFlags};
        use crate::sim::house_state::HouseOutcomeKind;
        use crate::sim::production::ProductionCategory;
        use crate::sim::scenario_session::ScenarioGameMode;

        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[General]\nBaseUnit=AMCV\n\
             [Countries]\n0=Americans\n1=Russians\n\
             [Sides]\nGDI=Americans\nNod=Russians\n\
             [Americans]\nSide=GDI\n\
             [Russians]\nSide=Nod\n\
             [Warheads]\n0=HE\n\
             [HE]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [Projectiles]\n0=Cannon\n0_arc=ArcShell\n\
             [Cannon]\nAG=yes\n\
             [ArcShell]\nAG=yes\nArcing=yes\n\
             [120mm]\nDamage=60\nROF=40\nRange=5.5\nProjectile=Cannon\nWarhead=HE\n\
             [SiegeHowitzer]\nDamage=150\nROF=70\nRange=11\nProjectile=ArcShell\nWarhead=HE\n\
             [BuildingTypes]\n0=GARADR\n1=GAWEAP\n2=NACNST\n\
             [VehicleTypes]\n0=MTNK\n1=ARTY\n\
             [InfantryTypes]\n0=E1\n\
             [GARADR]\nStrength=1000\nCost=1000\nTechLevel=4\nOwner=Americans,Russians\nFoundation=2x2\n\
             [GAWEAP]\nStrength=1200\nCost=2000\nTechLevel=3\nFactory=UnitType\nWeaponsFactory=yes\nOwner=Americans\nFoundation=3x3\n\
             [NACNST]\nStrength=1000\nCost=2500\nTechLevel=1\nOwner=Russians\nFoundation=2x2\n\
             [MTNK]\nStrength=400\nCost=700\nTechLevel=3\nOwner=Americans\nPrimary=120mm\n\
             [ARTY]\nStrength=250\nCost=1200\nTechLevel=6\nOwner=Americans\nPrimary=SiegeHowitzer\n\
             [E1]\nStrength=125\nCost=200\nTechLevel=1\nOwner=Russians\nPrimary=120mm\n",
        ))
        .unwrap();

        let mut sim = Simulation::with_seed(55);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let player = sim.interner.intern("Americans");
        let helper = sim.interner.intern("AllyAI_1");
        let dyn_enemy = sim.interner.intern("EnemyAI_1");
        sim.houses
            .register(HouseState::new(player, 0, Some(player), true, 10_000, 10));
        sim.houses
            .register(HouseState::new(helper, 0, Some(player), false, 20_000, 10));
        sim.houses
            .register(HouseState::new(dyn_enemy, 1, Some(dyn_enemy), false, 10_000, 10));
        sim.session.set_current_house_for_test(Some(player));
        sim.session.set_game_mode(ScenarioGameMode::Skirmish);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let mut effects = crate::sim::world::FrameEffects::empty();
        sim.make_ally(player, helper, &rules, None, &mut effects, false);
        sim.make_ally(helper, player, &rules, None, &mut effects, false);
        sim.debug_tools.helper_ai_houses.push(helper);
        sim.debug_tools.enemy_reinforcement_ai_houses.push(dyn_enemy);

        // 1) Protected mission objective building (e.g. Radar Sphere at (20, 6), 2x2 footprint):
        // toggle via interior footprint cell (21, 7), verify invulnerability & Helper AI exclusion!
        let radar_sphere = sim
            .spawn_object("GARADR", "EnemyAI_1", 20, 6, 0, &rules)
            .unwrap();
        let enemy_yard = sim
            .spawn_object("NACNST", "EnemyAI_1", 35, 20, 0, &rules)
            .unwrap();
        let enemy_inf = sim
            .spawn_object("E1", "EnemyAI_1", 16, 20, 0, &rules)
            .unwrap();
        let _helper_wf = sim
            .spawn_object("GAWEAP", "AllyAI_1", 10, 10, 0, &rules)
            .unwrap();
        let siege = sim
            .spawn_object("ARTY", "AllyAI_1", 12, 20, 0, &rules)
            .unwrap();

        let toggled = sim
            .trainer_toggle_protect_at_cell((21, 7), &rules)
            .unwrap();
        assert_eq!(toggled, Some((radar_sphere, "GARADR".to_string(), true)));
        assert_eq!(sim.trainer_protected_entity_count(), 1);
        assert!(sim.trainer_is_entity_protected(radar_sphere));

        let wh = sim.interner.intern("HE");
        sim.commit_direct_damage_receiver(
            &rules,
            None,
            EntityDamageEvent::direct_receiver(
                radar_sphere,
                999_999,
                0,
                siege,
                Some(helper),
                wh,
                ReceiverCallFlags {
                    ignore_defenses: true,
                    arg6: false,
                },
            ),
            &mut effects,
        );
        assert_eq!(
            sim.entities().get(radar_sphere).unwrap().health.current(),
            1000,
            "protected objective must take 0 damage even with ignore_defenses=true"
        );
        let strike = sim.trainer_add_air_strike_beacon((20, 6), &rules).unwrap();
        assert!(
            !strike.found_target,
            "air-strike beacon must NEVER lock onto a protected objective"
        );

        // 2) Helper AI All-Out Attack: skips protected `radar_sphere` AND siege `ARTY` locks
        // directly onto `enemy_yard` (building at x=35) rather than chasing closer `enemy_inf` (at x=16)!
        assert_eq!(sim.trainer_helper_all_out_attack(&rules), Ok(1));
        assert_eq!(
            sim.entities().get(siege).unwrap().attack_target.target(),
            Some(crate::sim::combat::TargetKind::Entity(enemy_yard)),
            "siege artillery must lock onto unprotected enemy building instead of protected radar or closer infantry (inf={enemy_inf})"
        );

        // 3) Custom AI Squad Lineup: select player's ARTY and record as Helper AI squad -> idle WF builds ARTY!
        let player_arty = sim
            .spawn_object("ARTY", "Americans", 8, 8, 0, &rules)
            .unwrap();
        sim.substrate
            .entities
            .get_mut(player_arty)
            .unwrap()
            .seldom
            .selection
            .set_selected_for_test(true);
        assert_eq!(sim.trainer_record_selected_as_ai_squad(&rules), Ok(1));
        assert_eq!(sim.trainer_custom_ai_squad().get("ARTY"), Some(&1));
        assert_eq!(sim.trainer_custom_ai_squad_summary(), "ARTY×1");
        let flags = sim.debug_tools.flags;
        sim.apply_helper_ai_stance(player, flags, 20, &rules);
        let built_obj = sim
            .production
            .factories()
            .view(helper, ProductionCategory::Vehicle)
            .and_then(|f| f.object)
            .map(|o| sim.interner.resolve(o.type_id).to_string());
        assert_eq!(
            built_obj.as_deref(),
            Some("ARTY"),
            "Helper AI idle War Factory must enqueue player's recorded custom AI squad unit"
        );
        assert_eq!(sim.trainer_clear_custom_ai_squad(), Ok(1));
        assert!(sim.trainer_custom_ai_squad().is_empty());

        // 4) Dismissing dynamic AIs when EnemyAI_1 was the sole hostile house triggers Skirmish win!
        assert!(!sim.houses[&player].has_won());
        assert_eq!(sim.trainer_dismiss_all_dynamic_ais(&rules), Ok(2));
        assert!(
            sim.houses[&player].has_won(),
            "dismissing the last hostile dynamic AI in Skirmish must flag local player victory"
        );

        // 5) Campaign Instant Win (`trainer_instant_win_match`) drains `AllowWin` tag blockers and wins!
        let (mut csim, cowner) = offline();
        csim.session.set_game_mode(ScenarioGameMode::Campaign);
        csim.houses
            .get_mut(&cowner)
            .unwrap()
            .register_allow_win_tag_type();
        csim.houses
            .get_mut(&cowner)
            .unwrap()
            .register_allow_win_tag_type();
        assert_eq!(csim.trainer_instant_win_match(&rules), Ok(true));
        assert!(csim.houses[&cowner].has_won());
        let campaign_policy = ScenarioGameMode::Campaign.stock_rule_policy(None);
        assert_eq!(
            csim.houses[&cowner].pending_outcome(200, campaign_policy),
            Some(HouseOutcomeKind::Victory),
            "trainer_instant_win_match must drain AllowWin tags so Campaign victory resolves cleanly"
        );
    }

    #[test]
    fn wave1_c1_1_sav_roundtrip_restores_dynamic_ai_activation_unlocked_tl_and_sw_revocation() {
        use crate::rules::base_tech_manifest::BaseTechManifest;
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;
        use crate::sim::ai_doctrine::AiSpawnAllegiance;
        use crate::sim::snapshot::GameSnapshot;

        let base_ini = "\
[General]\nBaseUnit=AMCV\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Countries]\n0=Americans\n1=Russians\n\
[Americans]\nSide=GDI\nBuildTimeBuildingsMult=1.5\n\
[Russians]\nSide=Nod\n\
[SuperWeaponTypes]\n0=NukeSpecial\n1=ChronoSphereSpecial\n\
[NukeSpecial]\nType=MultiMissile\nRechargeTime=5\nIsPowered=no\n\
[ChronoSphereSpecial]\nType=ChronoSphere\nRechargeTime=5\nIsPowered=no\nPreClick=yes\n\
[VehicleTypes]\n0=AMCV\n1=MTNK\n\
[AMCV]\nStrength=1000\nCost=3000\nSpeed=6\nDeploysInto=GACNST\nOwner=Americans,Russians\nTechLevel=10\n\
[MTNK]\nStrength=400\nCost=700\nSpeed=6\nPrerequisite=GAWEAP\nOwner=Americans\nTechLevel=3\n\
[BuildingTypes]\n0=GACNST\n1=GAWEAP\n\
[GACNST]\nStrength=1000\nCost=3000\nConstructionYard=yes\nFactory=BuildingType\nOwner=Americans,Russians\nTechLevel=1\n\
[GAWEAP]\nStrength=1000\nCost=2000\nFactory=UnitType\nWeaponsFactory=yes\nOwner=Americans\nTechLevel=3\n";
        let manifest = BaseTechManifest::from_base_ini(&IniFile::from_str(base_ini));
        let map_ini = format!("{base_ini}\n[MTNK]\nTechLevel=-1\n");
        let art = IniFile::from_str("[GACNST]\nFoundation=2x2\n[GAWEAP]\nFoundation=2x2\n");
        let mut rules = RuleSet::from_ini_with_fixed_art_for_test(
            &crate::sim::arena_fixture::clear_ground_ini(&map_ini),
            &art,
        )
        .unwrap();
        rules.set_base_tech_manifest(manifest);

        let mut sim = crate::sim::arena_fixture::rival_arena_with_size(&rules, 99, 48);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let owner = sim.interner.get("Americans").unwrap();
        sim.session.set_current_house_for_test(Some(owner));
        sim.houses.get_mut(&owner).unwrap().set_is_human_for_test(true);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.spawn_object("GACNST", "Americans", 8, 8, 0, &rules).unwrap();
        sim.spawn_object("GACNST", "Russians", 36, 36, 0, &rules).unwrap();

        // Keep CheatFlags completely default, deploy AllyAI_1, grant 1 campaign trigger permanent
        // SW (NukeSpecial) and 1 trainer permanent SW (ChronoSphereSpecial), then save & reload!
        let (ally_key, _) = sim
            .trainer_spawn_dynamic_ai_at_cell(
                Some((18, 18)),
                AiSpawnAllegiance::AllyHelper,
                0,
                Some("allied_balanced"),
                &rules,
            )
            .unwrap();
        let ally = sim.interner.intern(&ally_key);
        sim.spawn_object("GAWEAP", &ally_key, 22, 18, 0, &rules).unwrap();

        let nuke_id = sim.interner.intern("NukeSpecial");
        sim.super_weapons.ensure_house_instance(owner, nuke_id, 0);
        assert!(crate::sim::superweapon::trigger_grant_super(
            &sim.interner,
            &sim.session,
            &mut sim.substrate,
            &sim.houses,
            &mut sim.super_weapons,
            &rules,
            owner,
            nuke_id,
            false,
        ));
        let chrono_id = sim
            .trainer_grant_superweapon("ChronoSphereSpecial", false, &rules)
            .unwrap();
        assert_eq!(sim.cheat_flags(), CheatFlags::default());

        let bytes = GameSnapshot::save(&sim, 0, 0, "sandbox-offline-restore", 0);
        let terrain_template = sim.map.resolved_terrain.clone().unwrap();
        let speed_cfg = crate::sim::pathfinding::terrain_speed::TerrainSpeedConfig::default();
        let overlay_reg = crate::rules::overlay_types::OverlayTypeRegistry::empty();

        let loaded = GameSnapshot::load(&bytes).unwrap();
        let mut restored = loaded.restore_references_for_test().unwrap();
        restored.rebuild_caches_after_load(terrain_template, speed_cfg, &rules);
        let _ = &overlay_reg;
        restored.set_debug_session_context(DebugSessionContext::Offline);

        // Immediately after Offline admission (still CheatFlags::default()), sandbox must be active
        // and bound to `owner` so dynamic AI brain & SW revocation remain live!
        assert!(restored.offline_sandbox_active());
        assert_eq!(restored.debug_tools.owner, Some(owner));
        assert_eq!(restored.cheat_flags(), CheatFlags::default());
        assert!(restored.trainer_has_granted_superweapon("ChronoSphereSpecial"));
        assert!(!restored.trainer_has_granted_superweapon("NukeSpecial"));

        // First apply_debug_tools tick lazily rebuilds dynamic_ai_unlocked_tl and campaign build-time factor!
        restored.apply_debug_tools(&rules);
        assert!(restored.debug_tools.dynamic_ai_unlocked_tl.0.is_some());
        assert!(
            restored.houses[&ally].module_build_time_factor_for(true) < (1_i64 << 16),
            "Americans BuildTimeBuildingsMult=1.5 handicap must be neutralized after load"
        );
        let mtnk_obj = rules.object("MTNK").unwrap();
        assert!(
            crate::sim::commander_bridge::player_can_build(
                &restored.substrate.entities,
                &restored.interner,
                restored.trainer_effective_type_tech_levels(ally),
                &restored.production,
                &restored.session,
                &restored.debug_tools,
                &restored.houses,
                &restored.trigger_runtime,
                &restored.ext_modules,
                &rules,
                ally,
                mtnk_obj,
            ),
            "restored AllyAI_1 must retain unlocked base MTNK tech after .sav load"
        );

        // Revoking trainer grants after load deactivates building-less ChronoSphereSpecial
        // while preserving campaign trigger-granted NukeSpecial!
        assert_eq!(restored.trainer_clear_granted_superweapons(&rules), Ok(1));
        assert!(
            !restored
                .super_weapons
                .get(&owner)
                .unwrap()
                .get(&chrono_id)
                .unwrap()
                .is_active(),
            "trainer-granted permanent ChronoSphereSpecial must revoke cleanly after .sav load"
        );
        let restored_nuke = restored
            .super_weapons
            .get(&owner)
            .unwrap()
            .get(&nuke_id)
            .unwrap();
        assert!(
            restored_nuke.is_active() && !restored_nuke.can_lose(),
            "campaign trigger-granted permanent NukeSpecial must stay active"
        );
    }

    #[test]
    fn wave1_c1_5_non_ares_infantry_exit_spawns_cloning_vat_duplicate() {
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;

        let _ares = crate::rules::ares_switch::read_ares_way(false);
        let ini = crate::sim::arena_fixture::clear_ground_ini(
            "[General]\nBaseUnit=AMCV\n\
             [Sides]\nNod=Russians\n\
             [Countries]\n0=Russians\n\
             [Russians]\nSide=Nod\n\
             [BuildingTypes]\n0=NAHAND\n1=NACLON\n\
             [InfantryTypes]\n0=E2\n\
             [NAHAND]\nStrength=800\nCost=500\nFactory=InfantryType\nOwner=Russians\n\
             [NACLON]\nStrength=800\nCost=2500\nCloning=yes\nOwner=Russians\n\
             [E2]\nStrength=125\nCost=100\nSpeed=4\nOwner=Russians\nSpeedType=Foot\nMovementZone=Infantry\n\
             Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n",
        );
        let art = IniFile::from_str("[NAHAND]\nFoundation=2x2\n[NACLON]\nFoundation=2x2\n");
        let rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art).unwrap();
        assert!(!rules.ares_form());

        let mut sim = crate::sim::arena_fixture::rival_arena_with_size(&rules, 31, 48);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let owner = sim.interner.get("Russians").unwrap();
        sim.debug_tools.helper_ai_houses.push(owner);

        let rax = sim.spawn_object("NAHAND", "Russians", 12, 12, 0, &rules).unwrap();
        let _vat = sim.spawn_object("NACLON", "Russians", 22, 12, 0, &rules).unwrap();
        let e2_obj = rules.object("E2").unwrap();
        let mut effects = crate::sim::world::FrameEffects::empty();
        let produced = sim
            .construct_resolved_object_limbo_at_height(
                e2_obj, owner, 0, 0, 0, 0, &rules, &mut effects,
            )
            .unwrap();
        let exit = crate::sim::production::exit_produced_object(
            &mut sim,
            &rules,
            rax,
            produced,
            (0, 0),
            None,
            &mut effects,
        );
        assert_eq!(exit, crate::sim::ai_base_building::BuildingExit::Placed);
        let live_e2 = sim
            .entities()
            .values()
            .filter(|e| {
                e.owner() == owner
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && sim.interner.resolve(e.type_ref()) == "E2"
            })
            .count();
        assert_eq!(live_e2, 2, "non-Ares barracks + Cloning Vat must place 2 live infantry");
    }
}
