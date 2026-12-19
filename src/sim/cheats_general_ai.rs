// Modified for IronSandbox (2026-12-18) — GPLv3-only
//! Specialized offline General AI runtime systems driven generically by [`AiPresetExt`]:
//! - Per-house `bypass_campaign_tech_cap` `TypeTechLevels` promotion (`TL=11..=12` -> `10`),
//! - `transport_payloads` with `overcapacity = true` (`OpenTopped=yes` multi-rider firing),
//! - `airdrop_reinforcements` with tier-scaled interval and live transport cap (`2 / 4 / 6 / 8`),
//! - `building_periodic_spawns` (pure periodic garrison/reinforcements + land & naval `3x3`
//!   two-stage `ChronoSphere -> ChronoWarp` ambushes with narrow-map fallback),
//! - 7 specialized micro scripts (`abductor_auto_release_units`, `deploy_shield_hunters`,
//!   `high_threat_only_units`, `building_hunter_units`, `decapitation_units`,
//!   `kamikaze_rush_units`, `frontline_defense_anchor_types`),
//! - `AiProdSpeed::Burst1000` (`11x`) 20-unit forced wave push anti-deadlock.
//!
//! Strictly offline-gated (`DebugSessionContext::Offline` and non-lockstep), deterministic
//! (`BTreeMap`/`BTreeSet` + integer math only), and driven purely by generic `RuleSet` attributes.

use std::collections::{BTreeMap, BTreeSet};

use crate::map::entities::EntityCategory;
use crate::map::terrain::TacticalCellLookup;
use crate::rules::locomotor_type::{MovementZone, SpeedType};
use crate::rules::object_type::{FactoryType, ObjectCategory, ObjectType};
use crate::rules::ruleset::RuleSet;
use crate::rules::superweapon_type::{SuperWeaponKind, SuperWeaponType};
use crate::rules::terrain_rules::LandType;
use crate::sim::ai_doctrine::{
    AiAirdropReinforcement, AiDeployShieldHunter, AiDoctrinePreset, AiDoctrineState,
    AiPeriodicSpawn, AiPresetExt, AiProdSpeed, AiTransportPayload, find_doctrine_preset,
    find_doctrine_preset_for_rules,
};
use crate::sim::combat::TargetKind;
use crate::sim::command::MegaMissionTarget;
use crate::sim::components::AnimClassSpawnDescriptor;
use crate::sim::game_entity::GameEntity;
use crate::sim::intern::InternedId;
use crate::sim::mission::{MissionId, MissionType};
use crate::sim::movement::PerCellReason;
use crate::sim::movement::locomotor::MovementLayer;
use crate::sim::passenger::{
    DepartureFailure, DepartureRoute, PassengerCargo, depart_cargo_head, exit_cell_position,
    release_unloading_passenger,
};
use crate::sim::superweapon::invulnerability::is_invulnerable;
use crate::sim::world::{
    FrameEffects, PlacementEvidence, Simulation, TypeTechLevels, UninitContext,
};

use super::DebugSessionContext;

#[path = "cheats_chrono_defense_push.rs"]
pub(super) mod cheats_chrono_defense_push;
#[path = "cheats_general_ai_index.rs"]
mod cheats_general_ai_index;
use cheats_chrono_defense_push::{ChronoDefensePushRuntimeState, has_frontline_anchor_behavior};
use cheats_general_ai_index::{
    FAST_MICRO_CACHE_REFRESH_FRAMES, GeneralAiIndexRequest, GeneralAiTickIndex,
    dynamic_burst1000_scan_interval, dynamic_micro_full_scan_interval,
};

/// `3x3` staging offsets around a Chronosphere ambush center cell `(sx, sy)`.
const STAGING_OFFSETS_3X3: [(i32, i32); 9] = [
    (0, 0),
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

/// Minimum squared cell distance (`10` cells) between `3x3` Chrono staging and destination.
const MIN_CHRONO_STAGE_DEST_DIST_SQ: i32 = 10 * 10;
/// Deploy mode toggle cooldown (`20` frames) for `deploy_shield_hunters` entry.
const SHIELD_HUNTER_DEPLOY_COOLDOWN_FRAMES: u32 = 20;
/// Recent-damage window (`90` frames) gating `deploy_shield_hunters` activation.
const SHIELD_HUNTER_HURT_WINDOW_FRAMES: u32 = 90;
/// Maximum dwell time (`45` frames) in `shield_type` so self-drain forms revert promptly.
const SHIELD_HUNTER_MAX_SHIELD_FRAMES: u32 = 45;
/// Frame stride between full hostile-scan micro passes per house.
const MICRO_FULL_SCAN_INTERVAL_FRAMES: u32 = 10;
/// Frame stride between transport payload board scans.
const PAYLOAD_SCAN_INTERVAL_FRAMES: u32 = 15;
/// Close-in detonation distance in leptons (`1.5` cells = `384` leptons) for `kamikaze_rush_units`.
const KAMIKAZE_DETONATE_RANGE_LEPTONS: i64 = 384;
/// Forced wave push threshold for `AiProdSpeed::Burst1000` (`11x`).
const BURST1000_FORCED_WAVE_THRESHOLD: usize = 20;

#[derive(Clone, Debug)]
pub(super) struct ActiveAirdropFlight {
    pub(super) ai_house: InternedId,
    pub(super) rule_idx: usize,
    pub(super) anchor_cell: (u16, u16),
    pub(super) drop_cell: (u16, u16),
    pub(super) target_cell: (u16, u16),
    pub(super) spawned_frame: u32,
    pub(super) arrived_drop_frame: Option<u32>,
    pub(super) unloaded_frame: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PeriodicSpawnRuntime {
    pub(super) last_spawn_frame: Option<u32>,
    pub(super) last_warp_frame: Option<u32>,
    pub(super) staging_center: Option<(u16, u16)>,
    pub(super) tracked_units: Vec<u64>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ShieldHunterState {
    pub(super) owner: InternedId,
    pub(super) last_hp: i32,
    pub(super) hurt_until_frame: u32,
    pub(super) shield_entered_frame: Option<u32>,
    pub(super) rearm_ready_frame: u32,
}

#[derive(Clone, Default)]
pub(super) struct GeneralAiRuntimeState {
    chrono_defense_push: ChronoDefensePushRuntimeState,
    pub(super) house_unlocked_tl: BTreeMap<InternedId, TypeTechLevels>,
    pub(super) payload_initialized_transports: BTreeSet<u64>,
    pub(super) chrono_staged_units: BTreeSet<u64>,
    pub(super) chrono_post_warp_attack: BTreeMap<u64, (InternedId, (u16, u16))>,
    pub(super) shield_hunter_deploy_cd: BTreeMap<u64, u32>,
    pub(super) shield_hunter_state: BTreeMap<u64, ShieldHunterState>,
    pub(super) last_payload_scan_frame: Option<u32>,
    pub(super) last_micro_scan_frame: BTreeMap<InternedId, u32>,
    pub(super) airdrop_last_spawn: BTreeMap<(InternedId, usize), u32>,
    pub(super) active_airdrops: BTreeMap<u64, ActiveAirdropFlight>,
    pub(super) airdrop_passenger_ids: BTreeMap<u64, Vec<u64>>,
    pub(super) periodic_spawns: BTreeMap<(InternedId, usize), PeriodicSpawnRuntime>,
    pub(super) forward_assault_units: BTreeMap<u64, (InternedId, (u16, u16))>,
    pub(super) last_forward_assault_frame: Option<u32>,
    pub(super) last_burst1000_scan_frame: Option<u32>,
    pub(super) cached_house_unit_counts: BTreeMap<InternedId, usize>,
    pub(super) tracked_fast_micro_units: BTreeMap<InternedId, Vec<(u64, InternedId, EntityCategory)>>,
    pub(super) last_fast_micro_refresh_frame: Option<u32>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) test_house_presets: BTreeMap<InternedId, &'static AiDoctrinePreset>,
}

impl std::fmt::Debug for GeneralAiRuntimeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeneralAiRuntimeState")
            .field("house_unlocked_tl_len", &self.house_unlocked_tl.len())
            .field(
                "payload_initialized_transports",
                &self.payload_initialized_transports.len(),
            )
            .field("chrono_staged_units", &self.chrono_staged_units.len())
            .field("active_airdrops", &self.active_airdrops.len())
            .field("periodic_spawns", &self.periodic_spawns.len())
            .finish()
    }
}

#[derive(Clone, Copy)]
pub(super) struct HostileSnapshot {
    pub(super) id: u64,
    pub(super) owner: InternedId,
    pub(super) rx: i32,
    pub(super) ry: i32,
    pub(super) x_lep: i32,
    pub(super) y_lep: i32,
    pub(super) category: EntityCategory,
    pub(super) is_airborne: bool,
    pub(super) is_naval: bool,
    pub(super) cost: i32,
    pub(super) strength: i32,
    pub(super) tech_level: i32,
    pub(super) build_limit: i32,
    pub(super) is_conyard: bool,
    pub(super) is_tech_lab: bool,
    pub(super) is_superweapon: bool,
    pub(super) is_factory: bool,
    pub(super) is_base_defense: bool,
    pub(super) is_invulnerable: bool,
    pub(super) armor_id: crate::rules::armor::ArmorId,
    pub(super) temporal_immune: bool,
}

const fn max_u32(a: u32, b: u32) -> u32 {
    if a > b { a } else { b }
}

/// Tier-scaled `(interval_frames, live_transport_cap)` for `airdrop_reinforcements`.
pub(crate) const fn airdrop_tier_schedule(
    base_interval_frames: u32,
    speed: AiProdSpeed,
) -> (u32, usize) {
    let base = if base_interval_frames == 0 {
        1800
    } else {
        base_interval_frames
    };
    match speed {
        AiProdSpeed::Normal1x => (base, 2),
        AiProdSpeed::Fast2x => (max_u32(base / 2, 1), 4),
        AiProdSpeed::Ultra4x => (max_u32(base / 4, 1), 6),
        AiProdSpeed::Burst1000 => (max_u32(base / 10, 1), 8),
    }
}

/// Tier-scaled periodic spawn interval for `building_periodic_spawns`.
const fn periodic_spawn_effective_interval(
    base_interval_frames: u32,
    maintain_count: bool,
    speed: AiProdSpeed,
) -> u32 {
    let base = if base_interval_frames == 0 {
        600
    } else {
        base_interval_frames
    };
    if maintain_count {
        match speed {
            AiProdSpeed::Normal1x => base,
            AiProdSpeed::Fast2x => max_u32(((base as u64) * 3 / 4) as u32, 30),
            AiProdSpeed::Ultra4x => max_u32(base / 2, 30),
            AiProdSpeed::Burst1000 => max_u32(base / 4, 30),
        }
    } else {
        match speed {
            AiProdSpeed::Normal1x => base,
            AiProdSpeed::Fast2x => max_u32(base / 2, 45),
            AiProdSpeed::Ultra4x => max_u32(base / 4, 30),
            AiProdSpeed::Burst1000 => max_u32(base / 8, 30),
        }
    }
}

fn entity_world_xy_leptons(e: &GameEntity) -> (i32, i32) {
    let c = crate::sim::movement::ground_pose::position_world_coord(&e.position);
    (c.x, c.y)
}

fn pending_or_current_mission(e: &GameEntity) -> Option<MissionType> {
    e.mission
        .queued()
        .known()
        .or_else(|| e.mission.current().known())
}

impl Simulation {
    /// Whether `entity_id` is currently parked in an offline `3x3` Chrono-staging ambush grid
    /// awaiting a two-stage `ChronoSphere -> ChronoWarp` launch.
    pub fn is_chrono_staged_unit(&self, entity_id: u64) -> bool {
        self.debug_tools.context == DebugSessionContext::Offline
            && !self.session.execution_topology().is_lockstep()
            && self
                .debug_tools
                .general_ai
                .chrono_staged_units
                .contains(&entity_id)
    }

    /// Resolve the bound [`AiDoctrinePreset`] for a dynamic AI house `ai_house`, keeping
    /// multiple dynamic AI houses on the same map 100% independent.
    pub fn dynamic_ai_house_preset(
        &self,
        ai_house: InternedId,
        rules: &RuleSet,
    ) -> Option<&'static AiDoctrinePreset> {
        if !self.trainer_is_dynamic_ai_house(ai_house) {
            return None;
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(&preset) = self
            .debug_tools
            .general_ai
            .test_house_presets
            .get(&ai_house)
        {
            return Some(preset);
        }
        let idx = AiDoctrineState::house_index_of(&self.houses, ai_house)?;
        let id = self.debug_tools.ai_doctrine.house_doctrines.get(&idx)?;
        find_doctrine_preset_for_rules(id, rules).or_else(|| find_doctrine_preset(id))
    }

    /// Build and cache the effective unlocked [`TypeTechLevels`] for `ai_house`:
    /// restores standard `1..=10` non-`AILOCK` non-civilian types, and when `preset` enables
    /// `ext.bypass_campaign_tech_cap`, also promotes whitelisted `base_tl != -1 && !has_ai_lock`
    /// types (such as `TL=11..=12` or campaign-locked types) to buildable `TL=10` solely for
    /// `ai_house` without mutating the human player's `self.type_tech_levels`.
    pub(super) fn prepare_dynamic_ai_unlocked_tech_levels_for_house(
        &mut self,
        ai_house: Option<InternedId>,
        preset: Option<&'static AiDoctrinePreset>,
        rules: &RuleSet,
    ) -> TypeTechLevels {
        let base_unlocked = self.prepare_dynamic_ai_unlocked_tech_levels(rules);
        let Some(preset) = preset.filter(|p| p.ext.bypass_campaign_tech_cap) else {
            if let Some(hid) = ai_house {
                self.debug_tools.general_ai.house_unlocked_tl.remove(&hid);
            }
            return base_unlocked;
        };

        let saved_world_tl = self.type_tech_levels.clone();
        self.type_tech_levels = base_unlocked;
        let mut to_promote: Vec<(String, i32)> = Vec::new();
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
                if obj.civilian || !preset.ext.is_whitelisted_type(&obj.id) {
                    continue;
                }
                let base_entry = rules.base_tech_manifest().get(&obj.id);
                if base_entry.is_some_and(|e| e.has_ai_lock) {
                    continue;
                }
                let base_tl = base_entry.map_or(obj.tech_level, |e| e.tech_level);
                if base_tl == -1 {
                    continue;
                }
                let target_tl = if (1..=10).contains(&base_tl) {
                    base_tl
                } else {
                    10
                };
                let cur = self.object_tech_level(obj);
                if !(1..=10).contains(&cur) {
                    to_promote.push((obj.id.clone(), target_tl));
                }
            }
        }
        for (id, tl) in to_promote {
            let _ = self.set_object_type_tech_level(&id, tl, rules);
        }
        let house_unlocked = self.type_tech_levels.clone();
        self.type_tech_levels = saved_world_tl;
        if let Some(hid) = ai_house {
            self.debug_tools
                .general_ai
                .house_unlocked_tl
                .insert(hid, house_unlocked.clone());
        }
        house_unlocked
    }

    /// Whether `entity_id` is currently under specialized General AI micro / staging / airdrop
    /// control and must not be overridden by generic `apply_helper_ai_stance` or `vera_commander`
    /// army orders. Strictly offline single-player only.
    pub fn is_general_ai_special_controlled_unit(
        &self,
        entity_id: u64,
        rules: &RuleSet,
    ) -> bool {
        if self.debug_tools.context != DebugSessionContext::Offline
            || self.session.execution_topology().is_lockstep()
        {
            return false;
        }
        if self.is_chrono_staged_unit(entity_id)
            || self.is_strategic_airdrop_controlled_unit(entity_id)
            || self.is_marshal_event_tracked_unit(entity_id)
            || self
                .debug_tools
                .general_ai
                .chrono_post_warp_attack
                .contains_key(&entity_id)
            || self
                .debug_tools
                .general_ai
                .active_airdrops
                .contains_key(&entity_id)
            || self
                .debug_tools
                .general_ai
                .forward_assault_units
                .contains_key(&entity_id)
        {
            return true;
        }
        let Some(e) = self.substrate.entities.get(entity_id) else {
            return false;
        };
        let preset = self.dynamic_ai_house_preset(e.owner(), rules);
        self.is_general_ai_special_controlled_entity_with_preset(e, preset)
    }

    /// Fast-path version of [`Self::is_general_ai_special_controlled_unit`] when the caller
    /// has pre-resolved the owner's `Option<&'static AiDoctrinePreset>` once per house.
    pub fn is_general_ai_special_controlled_unit_with_preset(
        &self,
        entity_id: u64,
        preset: Option<&'static AiDoctrinePreset>,
    ) -> bool {
        if self.debug_tools.context != DebugSessionContext::Offline
            || self.session.execution_topology().is_lockstep()
        {
            return false;
        }
        if self.is_chrono_staged_unit(entity_id)
            || self.is_strategic_airdrop_controlled_unit(entity_id)
            || self.is_marshal_event_tracked_unit(entity_id)
            || self
                .debug_tools
                .general_ai
                .chrono_post_warp_attack
                .contains_key(&entity_id)
            || self
                .debug_tools
                .general_ai
                .active_airdrops
                .contains_key(&entity_id)
            || self
                .debug_tools
                .general_ai
                .forward_assault_units
                .contains_key(&entity_id)
        {
            return true;
        }
        let Some(e) = self.substrate.entities.get(entity_id) else {
            return false;
        };
        self.is_general_ai_special_controlled_entity_with_preset(e, preset)
    }

    /// Fast-path version of [`Self::is_general_ai_special_controlled_unit`] when the caller
    /// already holds `&GameEntity` and has pre-resolved the owner's `Option<&'static AiDoctrinePreset>`
    /// once per house (eliminating O(E) repeated `find_doctrine_preset_for_rules` scans).
    pub(super) fn is_general_ai_special_controlled_with_preset(
        &self,
        e: &crate::sim::game_entity::GameEntity,
        preset: Option<&'static AiDoctrinePreset>,
    ) -> bool {
        if self.debug_tools.context != DebugSessionContext::Offline
            || self.session.execution_topology().is_lockstep()
        {
            return false;
        }
        let entity_id = e.stable_id();
        if self.is_chrono_staged_unit(entity_id)
            || self.is_strategic_airdrop_controlled_unit(entity_id)
            || self.is_marshal_event_tracked_unit(entity_id)
            || self
                .debug_tools
                .general_ai
                .chrono_post_warp_attack
                .contains_key(&entity_id)
            || self
                .debug_tools
                .general_ai
                .active_airdrops
                .contains_key(&entity_id)
            || self
                .debug_tools
                .general_ai
                .forward_assault_units
                .contains_key(&entity_id)
        {
            return true;
        }
        self.is_general_ai_special_controlled_entity_with_preset(e, preset)
    }

    fn is_general_ai_special_controlled_entity_with_preset(
        &self,
        e: &crate::sim::game_entity::GameEntity,
        preset: Option<&'static AiDoctrinePreset>,
    ) -> bool {
        let Some(preset) = preset else {
            return false;
        };
        let ext = preset.ext;
        if ext.is_empty() {
            return false;
        }
        let type_name = self.interner.resolve(e.type_ref());
        if ext.is_special_micro_aircraft(type_name) {
            return true;
        }
        let eq = |list: &[&str]| list.iter().any(|s| s.eq_ignore_ascii_case(type_name));
        (eq(ext.abductor_auto_release_units) && e.passenger_role().passenger_count() > 0)
            || ext.deploy_shield_hunters.iter().any(|h| {
                h.attack_type.eq_ignore_ascii_case(type_name)
                    || h.shield_type.eq_ignore_ascii_case(type_name)
            })
            || eq(ext.high_threat_only_units)
            || eq(ext.building_hunter_units)
            || eq(ext.decapitation_units)
            || eq(ext.kamikaze_rush_units)
    }

    /// Prefer the newest active chrono beacon, then the forward-most matching building.
    pub(crate) fn dynamic_ai_forward_defense_anchor(
        &self,
        ai_house: InternedId,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let preset = self.dynamic_ai_house_preset(ai_house, rules)?;
        if preset.ext.chrono_defense_push.is_some_and(|c| c.act_as_rally_beacon)
            && let Some(cell) = self.newest_live_chrono_defense_beacon(ai_house)
        {
            return Some(cell);
        }
        let anchors = preset.ext.frontline_defense_anchor_types;
        if anchors.is_empty() {
            return None;
        }
        let aim = self.general_ai_objective_cell(ai_house, rules)?;
        let ax = i32::from(aim.0);
        let ay = i32::from(aim.1);
        let mut best: Option<(i64, u64, (u16, u16))> = None;
        for e in self.substrate.entities.values() {
            if e.owner() != ai_house
                || !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.category() != EntityCategory::Structure
            {
                continue;
            }
            let type_name = self.interner.resolve(e.type_ref());
            if !anchors.iter().any(|a| a.eq_ignore_ascii_case(type_name)) {
                continue;
            }
            let bx = i64::from(e.position.rx());
            let by = i64::from(e.position.ry());
            let dx = bx - i64::from(ax);
            let dy = by - i64::from(ay);
            let d2 = dx * dx + dy * dy;
            let id = e.stable_id();
            if best.is_none_or(|(bd2, bid, _)| (d2, id) < (bd2, bid)) {
                best = Some((d2, id, (e.position.rx(), e.position.ry())));
            }
        }
        best.map(|(_, _, cell)| cell)
    }

    pub(super) fn general_ai_objective_cell(
        &self,
        ai_house: InternedId,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        if self.debug_tools.helper_ai_houses.contains(&ai_house) {
            if let Some(b) = self
                .debug_tools
                .ai_doctrine
                .beacons
                .iter()
                .find(|b| b.kind == crate::sim::ai_doctrine::AiBeaconKind::GroundAttack)
            {
                return Some((b.cell.0.max(0) as u16, b.cell.1.max(0) as u16));
            }
            if let Some((1, bx, by)) = self.debug_tools.helper_ai_beacon {
                return Some((bx, by));
            }
        }
        self.trainer_nearest_hostile_cell(ai_house, rules)
    }

    /// Main per-tick runtime entry point for all offline dynamic AI [`AiPresetExt`] behaviors
    /// and `AiProdSpeed::Burst1000` (`11x`) 20-unit forced wave pushes.
    pub(super) fn tick_general_ai_runtime(
        &mut self,
        _local_owner: InternedId,
        frame: u32,
        rules: &RuleSet,
    ) {
        if self.debug_tools.context != DebugSessionContext::Offline
            || self.session.execution_topology().is_lockstep()
        {
            return;
        }
        let dynamic_houses: Vec<InternedId> = self
            .debug_tools
            .helper_ai_houses
            .iter()
            .chain(self.debug_tools.warlord_ai_houses.iter())
            .chain(self.debug_tools.enemy_reinforcement_ai_houses.iter())
            .copied()
            .filter(|id| self.houses.get(id).is_some_and(|h| !h.is_defeated()))
            .collect();
        // Resolve each live dynamic house's preset ONCE per tick so every subsystem reuses it
        // instead of repeating O(H) `find_doctrine_preset_for_rules` scans 6+ times per frame.
        let dynamic_presets: Vec<(InternedId, Option<&'static AiDoctrinePreset>)> = dynamic_houses
            .iter()
            .map(|&ai_house| (ai_house, self.dynamic_ai_house_preset(ai_house, rules)))
            .collect();
        self.sync_dynamic_ai_offline_power_presets_resolved(&dynamic_presets);
        self.tick_strategic_airdrop_runtime(&dynamic_houses, frame, rules);
        if dynamic_houses.is_empty() {
            self.tick_marshal_events_runtime(&dynamic_houses, frame, rules);
            self.prune_dead_general_ai_state(&BTreeSet::new(), frame);
            return;
        }
        let live_house_set: BTreeSet<InternedId> = dynamic_houses.iter().copied().collect();
        self.prune_dead_general_ai_state(&live_house_set, frame);

        if self.debug_tools.dynamic_ai_unlocked_tl.0.is_none() {
            let _ = self.prepare_dynamic_ai_unlocked_tech_levels(rules);
        }
        // Ensure per-house `bypass_campaign_tech_cap` `TypeTechLevels` is populated for every
        // dynamic AI house whose preset enables it (including test-configured houses).
        for &(ai_house, preset_opt) in &dynamic_presets {
            if !self
                .debug_tools
                .general_ai
                .house_unlocked_tl
                .contains_key(&ai_house)
                && let Some(preset) = preset_opt
                && preset.ext.bypass_campaign_tech_cap
            {
                let _ = self.prepare_dynamic_ai_unlocked_tech_levels_for_house(
                    Some(ai_house),
                    Some(preset),
                    rules,
                );
            }
        }

        self.tick_chrono_post_warp_arrivals(rules);
        self.tick_chrono_defense_push(&dynamic_houses, &dynamic_presets, frame, rules);
        self.tick_marshal_events_runtime_resolved(&dynamic_houses, &dynamic_presets, frame, rules);
        self.guide_active_airdrop_flights(frame, rules);

        // Determine which subsystems are actually due this frame BEFORE doing any full entity scan,
        // then populate every due slice in ONE shared O(N) pass (`GeneralAiTickIndex`).
        let prod_speed = self.debug_tools.ai_doctrine.prod_speed;
        let mut req = GeneralAiIndexRequest::default();

        let payload_due = self
            .debug_tools
            .general_ai
            .last_payload_scan_frame
            .is_none_or(|prev| {
                frame < prev || frame.saturating_sub(prev) >= PAYLOAD_SCAN_INTERVAL_FRAMES
            });
        if payload_due {
            self.debug_tools.general_ai.last_payload_scan_frame = Some(frame);
            for &(ai_house, preset_opt) in &dynamic_presets {
                if let Some(preset) = preset_opt
                    && !preset.ext.transport_payloads.is_empty()
                {
                    req.payload_houses.insert(ai_house, preset.ext);
                }
            }
        }

        let mut periodic_due_houses: Vec<(InternedId, &'static AiDoctrinePreset)> = Vec::new();
        for &(ai_house, preset_opt) in &dynamic_presets {
            if let Some(preset) = preset_opt
                && !preset.ext.building_periodic_spawns.is_empty()
                && self.house_needs_periodic_spawn_tick(
                    ai_house,
                    preset.ext.building_periodic_spawns,
                    prod_speed,
                    frame,
                )
            {
                req.collect_structures = true;
                periodic_due_houses.push((ai_house, preset));
            }
        }

        let mut airdrop_due_houses: Vec<(InternedId, &'static AiDoctrinePreset)> = Vec::new();
        for &(ai_house, preset_opt) in &dynamic_presets {
            if let Some(preset) = preset_opt
                && !preset.ext.airdrop_reinforcements.is_empty()
                && self.house_needs_airdrop_spawn_tick(
                    ai_house,
                    preset.ext.airdrop_reinforcements,
                    prod_speed,
                    frame,
                )
            {
                req.collect_structures = true;
                if self
                    .debug_tools
                    .ai_doctrine
                    .effective_unit_cap_for_house(&self.houses, ai_house)
                    .is_some()
                {
                    req.collect_combat_counts = true;
                }
                airdrop_due_houses.push((ai_house, preset));
            }
        }

        let max_cached_units = dynamic_houses
            .iter()
            .filter_map(|h| self.debug_tools.general_ai.cached_house_unit_counts.get(h))
            .copied()
            .max()
            .unwrap_or(0);
        let large_world_cache =
            max_cached_units > 200 || self.substrate.entities.len() > 400;

        let mut micro_active_houses: BTreeMap<InternedId, (&'static AiDoctrinePreset, bool)> =
            BTreeMap::new();
        let mut any_fast_micro_preset = false;
        for (house_idx, &(ai_house, preset_opt)) in dynamic_presets.iter().enumerate() {
            let Some(preset) = preset_opt else {
                continue;
            };
            let ext = preset.ext;
            let has_fast =
                !ext.deploy_shield_hunters.is_empty() || !ext.abductor_auto_release_units.is_empty();
            if has_fast {
                any_fast_micro_preset = true;
            }
            if !has_fast
                && ext.high_threat_only_units.is_empty()
                && ext.building_hunter_units.is_empty()
                && ext.decapitation_units.is_empty()
                && ext.kamikaze_rush_units.is_empty()
                && !has_frontline_anchor_behavior(ext)
            {
                continue;
            }
            let cached_units = self
                .debug_tools
                .general_ai
                .cached_house_unit_counts
                .get(&ai_house)
                .copied()
                .unwrap_or(0);
            let stride = dynamic_micro_full_scan_interval(cached_units);
            let full_scan = self
                .debug_tools
                .general_ai
                .last_micro_scan_frame
                .get(&ai_house)
                .copied()
                .is_none_or(|prev| {
                    if frame < prev {
                        return true;
                    }
                    let elapsed = frame.saturating_sub(prev);
                    if cached_units > 200 {
                        // Deterministic per-house stagger prevents simultaneous multi-house spikes.
                        let stagger = (house_idx as u32 * 5) % stride.max(1);
                        elapsed >= stride + stagger || elapsed >= stride.saturating_add(12)
                    } else {
                        elapsed >= stride
                    }
                });
            if !full_scan && !has_fast {
                continue;
            }
            if full_scan {
                self.debug_tools
                    .general_ai
                    .last_micro_scan_frame
                    .insert(ai_house, frame);
                req.collect_combatants = true;
                if has_frontline_anchor_behavior(ext) {
                    req.collect_structures = true;
                }
                req.micro_houses.insert(ai_house, (ext, true));
            } else if !large_world_cache {
                req.micro_houses.insert(ai_house, (ext, false));
            }
            micro_active_houses.insert(ai_house, (preset, full_scan));
        }

        if any_fast_micro_preset && large_world_cache {
            let need_refresh = self
                .debug_tools
                .general_ai
                .last_fast_micro_refresh_frame
                .is_none_or(|prev| {
                    frame < prev || frame.saturating_sub(prev) >= FAST_MICRO_CACHE_REFRESH_FRAMES
                });
            if need_refresh {
                req.collect_fast_micro_cache = true;
                self.debug_tools.general_ai.last_fast_micro_refresh_frame = Some(frame);
            }
        }

        let burst_due = prod_speed == AiProdSpeed::Burst1000
            && self
                .debug_tools
                .general_ai
                .last_burst1000_scan_frame
                .is_none_or(|prev| {
                    frame < prev
                        || frame.saturating_sub(prev)
                            >= dynamic_burst1000_scan_interval(max_cached_units)
                });
        if burst_due {
            self.debug_tools.general_ai.last_burst1000_scan_frame = Some(frame);
            for &ai_house in &dynamic_houses {
                let anchor = self
                    .houses
                    .get(&ai_house)
                    .and_then(|h| h.base_center())
                    .map(|(x, y)| (i32::from(x as u16), i32::from(y as u16)));
                if anchor.is_none() {
                    req.collect_structures = true;
                }
                req.burst1000_base_anchors.insert(ai_house, anchor);
            }
        }

        let index = self.build_general_ai_tick_index(&dynamic_presets, &req, frame, rules);
        if req.needs_scan() {
            for &ai_house in &dynamic_houses {
                let cnt = index.house_mobile_units.get(&ai_house).copied().unwrap_or(0);
                self.debug_tools
                    .general_ai
                    .cached_house_unit_counts
                    .insert(ai_house, cnt);
            }
            if req.collect_fast_micro_cache {
                self.debug_tools.general_ai.tracked_fast_micro_units =
                    index.fast_micro_units.clone();
            }
        }

        if !req.payload_houses.is_empty() {
            self.tick_transport_payloads_from_index(&dynamic_houses, &index, rules);
        }
        if !periodic_due_houses.is_empty() {
            self.tick_building_periodic_spawns_from_index(
                &periodic_due_houses,
                &index,
                frame,
                rules,
            );
        }
        if !airdrop_due_houses.is_empty() {
            self.tick_airdrop_reinforcements_from_index(&airdrop_due_houses, &index, frame, rules);
        }
        if !micro_active_houses.is_empty() {
            self.tick_specialized_micro_scripts_from_index(
                &dynamic_houses,
                &micro_active_houses,
                large_world_cache,
                &index,
                frame,
                rules,
            );
        }
        if burst_due {
            self.tick_burst1000_from_index(
                &dynamic_houses,
                &req.burst1000_base_anchors,
                &index,
                rules,
            );
        }
        self.tick_forward_assault_units(
            frame,
            req.collect_combatants.then_some(index.all_combatants.as_slice()),
            rules,
        );
    }

    fn prune_dead_general_ai_state(
        &mut self,
        live_houses: &BTreeSet<InternedId>,
        frame: u32,
    ) {
        let ents = &self.substrate.entities;
        let alive = |id: u64| {
            ents.get(id)
                .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying())
        };
        let alive_on_map = |id: u64| {
            ents.get(id).is_some_and(|e| {
                e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying()
            })
        };
        let ga = &mut self.debug_tools.general_ai;
        ga.chrono_defense_push.prune(live_houses, ents, frame);
        ga.house_unlocked_tl.retain(|h, _| live_houses.contains(h));
        ga.last_micro_scan_frame.retain(|h, _| live_houses.contains(h));
        ga.payload_initialized_transports.retain(|&id| alive(id));
        ga.chrono_staged_units.retain(|&id| {
            ents.get(id).is_some_and(|e| {
                e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && live_houses.contains(&e.owner())
            })
        });
        ga.chrono_post_warp_attack.retain(|&id, (orig_owner, _)| {
            live_houses.contains(orig_owner)
                && ents.get(id).is_some_and(|e| {
                    e.lifecycle.object_alive()
                        && !e.death.is_dying()
                        && e.owner() == *orig_owner
                })
        });
        ga.shield_hunter_deploy_cd
            .retain(|&id, &mut until| frame < until && alive_on_map(id));
        ga.shield_hunter_state.retain(|&id, _| {
            ents.get(id).is_some_and(|e| {
                e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && live_houses.contains(&e.owner())
            })
        });
        ga.airdrop_last_spawn
            .retain(|(h, _), _| live_houses.contains(h));
        ga.active_airdrops.retain(|&id, fl| {
            live_houses.contains(&fl.ai_house)
                && ents.get(id).is_some_and(|e| {
                    e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                        && e.owner() == fl.ai_house
                })
        });
        let live_airdrop_ids = &ga.active_airdrops;
        ga.airdrop_passenger_ids
            .retain(|tid, _| live_airdrop_ids.contains_key(tid));
        ga.periodic_spawns.retain(|(h, _), st| {
            if !live_houses.contains(h) {
                return false;
            }
            st.tracked_units.retain(|&id| alive_on_map(id));
            true
        });
        ga.forward_assault_units.retain(|&id, (orig_owner, _)| {
            live_houses.contains(orig_owner)
                && ents.get(id).is_some_and(|e| {
                    e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                        && e.owner() == *orig_owner
                })
        });
        ga.cached_house_unit_counts
            .retain(|h, _| live_houses.contains(h));
        ga.tracked_fast_micro_units.retain(|h, list| {
            if !live_houses.contains(h) {
                return false;
            }
            list.retain(|&(id, _, _)| alive_on_map(id));
            true
        });
    }

    /// Re-issue frontline attack orders to warped units as soon as `Teleport` finishes state 7
    /// (which clears `NavCom` on arrival).
    fn tick_chrono_post_warp_arrivals(&mut self, rules: &RuleSet) {
        if self.debug_tools.general_ai.chrono_post_warp_attack.is_empty() {
            return;
        }
        let mut arrived: Vec<(u64, InternedId, (u16, u16))> = Vec::new();
        for (&uid, &(orig_owner, dest)) in &self.debug_tools.general_ai.chrono_post_warp_attack {
            let ready = self.substrate.entities.get(uid).is_some_and(|e| {
                e.owner() == orig_owner
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && !e.is_warped_out()
                    && !e.is_warping_in()
                    && !e.chrono_warp_latch()
            });
            if ready {
                arrived.push((uid, orig_owner, dest));
            }
        }
        if arrived.is_empty() {
            return;
        }
        let mut hostiles_by_house: BTreeMap<InternedId, Vec<HostileSnapshot>> = BTreeMap::new();
        for (uid, orig_owner, fallback_cell) in arrived {
            self.debug_tools
                .general_ai
                .chrono_post_warp_attack
                .remove(&uid);
            self.enlist_forward_assault_unit(uid, orig_owner, fallback_cell);
            let hostiles = hostiles_by_house
                .entry(orig_owner)
                .or_insert_with(|| self.collect_hostile_snapshots_for_house(orig_owner, rules));
            self.order_unit_engage_near_cell_with_hostiles(uid, fallback_cell, hostiles, rules);
        }
    }

    pub(super) fn order_unit_engage_near_cell(
        &mut self,
        uid: u64,
        fallback_cell: (u16, u16),
        rules: &RuleSet,
    ) {
        let Some(owner) = self.substrate.entities.get(uid).map(|e| e.owner()) else {
            return;
        };
        let hostiles = self.collect_hostile_snapshots_for_house(owner, rules);
        self.order_unit_engage_near_cell_with_hostiles(uid, fallback_cell, &hostiles, rules);
    }

    // =========================================================================
    // Feature 2: `transport_payloads` with `overcapacity = true`
    // =========================================================================

    fn tick_transport_payloads_from_index(
        &mut self,
        dynamic_houses: &[InternedId],
        index: &GeneralAiTickIndex,
        rules: &RuleSet,
    ) {
        for &ai_house in dynamic_houses {
            if let Some(list) = index.payload_transports.get(&ai_house) {
                for &(tid, cfg) in list {
                    if cfg.replace_initial_payload {
                        let _ = self.evict_and_despawn_transport_cargo(tid, rules);
                    }
                    self.board_transport_payload(
                        tid,
                        ai_house,
                        cfg.passengers,
                        cfg.overcapacity,
                        rules,
                    );
                }
            }
        }
    }

    pub(super) fn board_transport_payload(
        &mut self,
        transport_id: u64,
        ai_house: InternedId,
        passengers: &[(&str, u8)],
        overcapacity: bool,
        rules: &RuleSet,
    ) -> usize {
        self.debug_tools
            .general_ai
            .payload_initialized_transports
            .insert(transport_id);
        let Some((open_topped, cap_i32, size_limit, location)) =
            self.substrate.entities.get(transport_id).and_then(|t| {
                if !t.lifecycle.object_alive() || t.death.is_dying() {
                    return None;
                }
                let obj = self.interner.object_type(t.type_ref(), rules)?;
                Some((
                    obj.open_topped,
                    obj.passengers.max(0),
                    obj.size_limit,
                    crate::sim::movement::ground_pose::position_world_coord(&t.position),
                ))
            })
        else {
            return 0;
        };

        let mut boarded_count = 0usize;
        let mut effects = FrameEffects::empty();
        for &(pax_type_id, want_count) in passengers {
            let Some(pax_obj) = rules.object(pax_type_id) else {
                continue;
            };
            if !matches!(
                pax_obj.category,
                ObjectCategory::Infantry | ObjectCategory::Vehicle
            ) {
                continue;
            }
            for _ in 0..want_count {
                if !overcapacity {
                    let (cur_cnt, cur_total) = self
                        .substrate
                        .entities
                        .get(transport_id)
                        .map(|t| {
                            (
                                t.passenger_role().passenger_count() as i32,
                                t.passenger_role()
                                    .cargo()
                                    .map_or(0, PassengerCargo::total_size),
                            )
                        })
                        .unwrap_or((cap_i32, cap_i32));
                    if cur_cnt >= cap_i32
                        || !PassengerCargo::size_fits_transport(
                            cur_total,
                            pax_obj.size,
                            cap_i32,
                            size_limit,
                        )
                    {
                        break;
                    }
                }
                let Some(pax_id) = self.construct_resolved_object_limbo_at_height(
                    pax_obj,
                    ai_house,
                    0,
                    0,
                    0,
                    0,
                    rules,
                    &mut effects,
                ) else {
                    continue;
                };
                crate::sim::auto_death::register_auto_death(
                    &mut self.auto_death_objects,
                    &self.substrate.entities,
                    &self.interner,
                    rules,
                    pax_id,
                );
                crate::sim::movement::ground_pose::foot_set_location(
                    &mut self.substrate.entities,
                    pax_id,
                    location,
                    rules,
                    &self.interner,
                );
                let ok = self.ares_abduct_into_hold(
                    pax_id,
                    transport_id,
                    pax_obj.size,
                    open_topped,
                    false,
                    UninitContext::new(rules).with_effects(&mut effects),
                );
                if ok {
                    boarded_count += 1;
                } else {
                    let ctx = UninitContext::new(rules).with_effects(&mut effects);
                    self.uninit_with_context(pax_id, ctx);
                }
            }
        }
        self.apply_call_follow_ups(rules, &mut effects);
        boarded_count
    }

    // =========================================================================
    // Feature 3: `airdrop_reinforcements` (Tier-Scaled Frequency & Live Cap)
    // =========================================================================

    fn tick_airdrop_reinforcements_from_index(
        &mut self,
        due_houses: &[(InternedId, &'static AiDoctrinePreset)],
        index: &GeneralAiTickIndex,
        frame: u32,
        rules: &RuleSet,
    ) {
        let prod_speed = self.debug_tools.ai_doctrine.prod_speed;

        for &(ai_house, preset) in due_houses {
            let rules_slice = preset.ext.airdrop_reinforcements;
            if rules_slice.is_empty() {
                continue;
            }
            let optional_house_cap = self
                .debug_tools
                .ai_doctrine
                .effective_unit_cap_for_house(&self.houses, ai_house)
                .map(|c| c.saturating_add(32));
            let mut house_combat = optional_house_cap
                .map(|_| index.house_combat_counts.get(&ai_house).copied().unwrap_or(0))
                .unwrap_or(0);
            for (rule_idx, rule) in rules_slice.iter().enumerate() {
                if optional_house_cap.is_some_and(|cap| house_combat >= cap) {
                    break;
                }
                let (interval, live_cap) =
                    airdrop_tier_schedule(rule.base_interval_frames, prod_speed);
                let due = self
                    .debug_tools
                    .general_ai
                    .airdrop_last_spawn
                    .get(&(ai_house, rule_idx))
                    .is_none_or(|&last| frame.saturating_sub(last) >= interval);
                if !due {
                    continue;
                }
                let live_for_rule = self
                    .debug_tools
                    .general_ai
                    .active_airdrops
                    .values()
                    .filter(|fl| fl.ai_house == ai_house && fl.rule_idx == rule_idx)
                    .count();
                if live_for_rule >= live_cap {
                    continue;
                }
                let Some(anchor_cell) =
                    self.find_live_airdrop_anchor_from_index(index, ai_house, rule, rules)
                else {
                    continue;
                };
                if self
                    .launch_single_airdrop_flight(
                        ai_house,
                        rule_idx,
                        rule,
                        anchor_cell,
                        live_for_rule,
                        frame,
                        rules,
                    )
                    .is_some()
                {
                    let added_passengers: usize = rule
                        .passengers
                        .iter()
                        .map(|&(_, count)| usize::from(count))
                        .sum();
                    house_combat = house_combat.saturating_add(1 + added_passengers);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_single_airdrop_flight(
        &mut self,
        ai_house: InternedId,
        rule_idx: usize,
        rule: &AiAirdropReinforcement,
        anchor_cell: (u16, u16),
        slot_seed: usize,
        frame: u32,
        rules: &RuleSet,
    ) -> Option<u64> {
        let _ = rules.object(rule.transport_type)?;
        let enemy_aim = self
            .general_ai_objective_cell(ai_house, rules)
            .unwrap_or_else(|| {
                (
                    (self.session.map_width() / 2).max(4),
                    (self.session.map_height() / 2).max(4),
                )
            });
        let drop_cell =
            self.pick_airdrop_landing_cell(anchor_cell, enemy_aim, slot_seed, rules);
        let tid = self.spawn_single_unit_near(ai_house, rule.transport_type, anchor_cell, rules)?;
        let boarded = self.board_transport_payload(tid, ai_house, rule.passengers, true, rules);
        if boarded == 0 && !rule.passengers.is_empty() {
            let mut effects = FrameEffects::empty();
            let ctx = UninitContext::new(rules).with_effects(&mut effects);
            self.uninit_with_context(tid, ctx);
            let started = self.session.started();
            self.process_pending_delete_with(rules, &mut effects, 1, started);
            return None;
        }
        self.detach_dynamic_ai_member(tid);
        let mut effects = FrameEffects::empty();
        let _ = self.apply_megamission_command(
            tid,
            MissionType::Move,
            None,
            Some(TargetKind::Cell(drop_cell.0, drop_cell.1)),
            MegaMissionTarget::Null,
            rules,
            &mut effects,
        );
        self.debug_tools
            .general_ai
            .airdrop_last_spawn
            .insert((ai_house, rule_idx), frame);
        self.debug_tools.general_ai.active_airdrops.insert(
            tid,
            ActiveAirdropFlight {
                ai_house,
                rule_idx,
                anchor_cell,
                drop_cell,
                target_cell: enemy_aim,
                spawned_frame: frame,
                arrived_drop_frame: None,
                unloaded_frame: None,
            },
        );
        let pax_ids: Vec<u64> = self
            .substrate
            .entities
            .get(tid)
            .and_then(|e| e.passenger_role().cargo())
            .map(|c| c.passengers().to_vec())
            .unwrap_or_default();
        if !pax_ids.is_empty() {
            self.debug_tools
                .general_ai
                .airdrop_passenger_ids
                .insert(tid, pax_ids);
        }
        Some(tid)
    }

    fn pick_airdrop_landing_cell(
        &self,
        anchor_cell: (u16, u16),
        enemy_aim: (u16, u16),
        slot_seed: usize,
        rules: &RuleSet,
    ) -> (u16, u16) {
        let ax = i32::from(anchor_cell.0);
        let ay = i32::from(anchor_cell.1);
        let ex = i32::from(enemy_aim.0);
        let ey = i32::from(enemy_aim.1);
        let step_x = (ax - ex).signum();
        let step_y = (ay - ey).signum();
        let base_x = ex + step_x * 5;
        let base_y = ey + step_y * 5;
        let reserved: Vec<(u16, u16)> = self
            .debug_tools
            .general_ai
            .active_airdrops
            .values()
            .map(|fl| fl.drop_cell)
            .collect();
        let is_open_land = |rx: u16, ry: u16, res: &[(u16, u16)]| {
            self.trainer_cell_open_for_ground_unit(rx, ry, SpeedType::Foot, MovementZone::Infantry, rules, res)
        };
        // Prefer inland cells (>= 2 passable orthogonal neighbors) to avoid seawall/cliff rims.
        let is_inland = |rx: u16, ry: u16| {
            [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)].into_iter().filter(|&(dx, dy)| {
                u16::try_from(i32::from(rx) + dx).ok().zip(u16::try_from(i32::from(ry) + dy).ok())
                    .is_some_and(|(nx, ny)| self.cell_is_ground_vehicle_passable(nx, ny, rules))
            }).count() >= 2
        };
        let ring_offsets: [(i32, i32); 9] = [
            (0, 0), (2, 0), (-2, 0), (0, 2), (0, -2), (2, 2), (-2, 2), (2, -2), (-2, -2),
        ];
        for r_idx in 0..ring_offsets.len() {
            let (ox, oy) = ring_offsets[(slot_seed + r_idx) % ring_offsets.len()];
            if let (Ok(rx), Ok(ry)) = (u16::try_from(base_x + ox), u16::try_from(base_y + oy))
                && is_open_land(rx, ry, &reserved) && is_inland(rx, ry)
            {
                return (rx, ry);
            }
        }
        let mut fallback_edge: Option<(u16, u16)> = None;
        for r in 2..=24_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r { continue; }
                    if let (Ok(rx), Ok(ry)) = (u16::try_from(ex + dx), u16::try_from(ey + dy))
                        && is_open_land(rx, ry, &reserved)
                    {
                        if is_inland(rx, ry) { return (rx, ry); }
                        fallback_edge.get_or_insert((rx, ry));
                    }
                }
            }
        }
        if let Some(cell) = fallback_edge { return cell; }
        for r in 1..=8_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r { continue; }
                    if let (Ok(rx), Ok(ry)) = (u16::try_from(ax + dx), u16::try_from(ay + dy))
                        && is_open_land(rx, ry, &[])
                    {
                        return (rx, ry);
                    }
                }
            }
        }
        anchor_cell
    }

    fn guide_active_airdrop_flights(&mut self, frame: u32, rules: &RuleSet) {
        if self.debug_tools.general_ai.active_airdrops.is_empty() {
            return;
        }
        let ids: Vec<u64> = self
            .debug_tools
            .general_ai
            .active_airdrops
            .keys()
            .copied()
            .collect();
        let mut to_recycle: Vec<u64> = Vec::new();
        let mut to_release_combat: Vec<(u64, InternedId, (u16, u16))> = Vec::new();

        for tid in ids {
            let Some(flight) = self.debug_tools.general_ai.active_airdrops.get(&tid).cloned()
            else {
                continue;
            };
            let Some((pos, pax_cnt, cat, mission_opt, has_nav, has_weapon)) =
                self.substrate.entities.get(tid).and_then(|e| {
                    if !e.lifecycle.object_alive()
                        || e.lifecycle.in_limbo()
                        || e.death.is_dying()
                        || e.owner() != flight.ai_house
                    {
                        return None;
                    }
                    let (ca, cg) = super::unit_weapon_aa_ag(&self.interner, e, rules);
                    Some((
                        (e.position.rx(), e.position.ry()),
                        e.passenger_role().passenger_count(),
                        e.category(),
                        pending_or_current_mission(e),
                        e.navigation.nav_com().is_some(),
                        ca || cg,
                    ))
                })
            else {
                continue;
            };

            if pax_cnt > 0 {
                let cheb = (i32::from(pos.0) - i32::from(flight.drop_cell.0))
                    .abs()
                    .max((i32::from(pos.1) - i32::from(flight.drop_cell.1)).abs());
                let elapsed = frame.saturating_sub(flight.spawned_frame);
                let over_land = self.cell_is_ground_vehicle_passable(pos.0, pos.1, rules);
                let arrived = (cheb <= 1) || (cheb <= 2 && over_land);
                let stalled_near = elapsed >= 150 && cheb <= 8;
                let hard_timeout = elapsed >= 360;
                if arrived || stalled_near || hard_timeout {
                    let first_arr = flight.arrived_drop_frame.unwrap_or(frame);
                    if let Some(fl) = self.debug_tools.general_ai.active_airdrops.get_mut(&tid) {
                        fl.arrived_drop_frame = Some(first_arr);
                    }
                    if cat == EntityCategory::Aircraft
                        || !over_land
                        || hard_timeout
                        || frame.saturating_sub(first_arr) >= 15
                    {
                        let ejected = self.eject_all_cargo_passengers_near(
                            tid,
                            flight.ai_house,
                            (cheb <= 8).then_some(flight.drop_cell),
                            rules,
                        );
                        if !ejected.is_empty() {
                            let hostiles = self
                                .collect_hostile_snapshots_for_house(flight.ai_house, rules);
                            for pid in ejected {
                                self.enlist_forward_assault_unit(
                                    pid,
                                    flight.ai_house,
                                    flight.target_cell,
                                );
                                self.order_unit_engage_near_cell_with_hostiles(
                                    pid,
                                    flight.target_cell,
                                    &hostiles,
                                    rules,
                                );
                            }
                        }
                        let remaining = self
                            .substrate
                            .entities
                            .get(tid)
                            .map_or(0, |e| e.passenger_role().passenger_count());
                        if remaining > 0 && elapsed >= 450 {
                            to_recycle.push(tid);
                        }
                    } else if mission_opt != Some(MissionType::Unload) {
                        let mut effects = FrameEffects::empty();
                        let _ = self.apply_megamission_command(
                            tid,
                            MissionType::Unload,
                            None,
                            None,
                            MegaMissionTarget::Null,
                            rules,
                            &mut effects,
                        );
                    }
                } else if matches!(
                    mission_opt,
                    Some(MissionType::Guard | MissionType::AreaGuard | MissionType::Sleep)
                ) || (mission_opt == Some(MissionType::Move) && !has_nav)
                {
                    let mut effects = FrameEffects::empty();
                    let _ = self.apply_megamission_command(
                        tid,
                        MissionType::Move,
                        None,
                        Some(TargetKind::Cell(flight.drop_cell.0, flight.drop_cell.1)),
                        MegaMissionTarget::Null,
                        rules,
                        &mut effects,
                    );
                }
            } else {
                // Cargo hold is now empty! Order any freshly unloaded passengers nearby into combat,
                // then either send armed gunship-transports into battle or return unarmed transports
                // to `anchor_cell` and recycle them cleanly once back over the airbase.
                let first_empty = flight.unloaded_frame.is_none();
                let empty_since = flight.unloaded_frame.unwrap_or(frame);
                if let Some(fl) = self.debug_tools.general_ai.active_airdrops.get_mut(&tid) {
                    fl.unloaded_frame = Some(empty_since);
                }
                if first_empty
                    && let Some(pax_ids) = self
                        .debug_tools
                        .general_ai
                        .airdrop_passenger_ids
                        .remove(&tid)
                {
                    let live_pax: Vec<u64> = pax_ids
                        .into_iter()
                        .filter(|&pid| {
                            !self
                                .debug_tools
                                .general_ai
                                .forward_assault_units
                                .contains_key(&pid)
                                && self.substrate.entities.get(pid).is_some_and(|e| {
                                    e.owner() == flight.ai_house
                                        && e.lifecycle.object_alive()
                                        && !e.lifecycle.in_limbo()
                                        && !e.death.is_dying()
                                })
                        })
                        .collect();
                    if !live_pax.is_empty() {
                        let hostiles =
                            self.collect_hostile_snapshots_for_house(flight.ai_house, rules);
                        for pid in live_pax {
                            self.enlist_forward_assault_unit(
                                pid,
                                flight.ai_house,
                                flight.target_cell,
                            );
                            self.order_unit_engage_near_cell_with_hostiles(
                                pid,
                                flight.target_cell,
                                &hostiles,
                                rules,
                            );
                        }
                    }
                }
                if has_weapon {
                    to_release_combat.push((tid, flight.ai_house, flight.target_cell));
                } else {
                    let home_cheb = (i32::from(pos.0) - i32::from(flight.anchor_cell.0))
                        .abs()
                        .max((i32::from(pos.1) - i32::from(flight.anchor_cell.1)).abs());
                    if home_cheb <= 3 || frame.saturating_sub(empty_since) >= 210 {
                        to_recycle.push(tid);
                    } else if mission_opt != Some(MissionType::Move) {
                        let mut effects = FrameEffects::empty();
                        let _ = self.apply_megamission_command(
                            tid,
                            MissionType::Move,
                            None,
                            Some(TargetKind::Cell(
                                flight.anchor_cell.0,
                                flight.anchor_cell.1,
                            )),
                            MegaMissionTarget::Null,
                            rules,
                            &mut effects,
                        );
                    }
                }
            }
        }

        for (tid, ai_house, target_cell) in to_release_combat {
            self.debug_tools.general_ai.active_airdrops.remove(&tid);
            self.debug_tools.general_ai.airdrop_passenger_ids.remove(&tid);
            self.enlist_forward_assault_unit(tid, ai_house, target_cell);
            self.order_unit_engage_near_cell(tid, target_cell, rules);
        }
        if !to_recycle.is_empty() {
            let mut effects = FrameEffects::empty();
            for tid in to_recycle {
                self.debug_tools.general_ai.active_airdrops.remove(&tid);
                self.debug_tools.general_ai.airdrop_passenger_ids.remove(&tid);
                self.detach_dynamic_ai_member(tid);
                let ctx = UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(tid, ctx);
            }
            let started = self.session.started();
            self.process_pending_delete_with(rules, &mut effects, 1, started);
        }
    }

    // =========================================================================
    // Feature 4: `building_periodic_spawns` (Pure Periodic + 3x3 Chrono Ambush)
    // =========================================================================

    fn tick_building_periodic_spawns_from_index(
        &mut self,
        due_houses: &[(InternedId, &'static AiDoctrinePreset)],
        index: &GeneralAiTickIndex,
        frame: u32,
        rules: &RuleSet,
    ) {
        let prod_speed = self.debug_tools.ai_doctrine.prod_speed;
        for &(ai_house, preset) in due_houses {
            let spawns = preset.ext.building_periodic_spawns;
            if spawns.is_empty() {
                continue;
            }
            for (rule_idx, rule) in spawns.iter().enumerate() {
                if rule.composition.is_empty() {
                    continue;
                }
                let is_ext = !rule.ferry_transport_type.trim().is_empty()
                    || rule.spawn_at_frontline_defense
                    || rule.drop_pod_frontline;
                if !is_ext && !rule.chrono_strike {
                    let eff_interval = periodic_spawn_effective_interval(
                        rule.interval_frames,
                        rule.maintain_count,
                        prod_speed,
                    );
                    let last_opt = self
                        .debug_tools
                        .general_ai
                        .periodic_spawns
                        .get(&(ai_house, rule_idx))
                        .and_then(|s| s.last_spawn_frame);
                    let due = match last_opt {
                        None => rule.maintain_count || frame >= eff_interval,
                        Some(last) => frame.saturating_sub(last) >= eff_interval,
                    };
                    if !due {
                        continue;
                    }
                }
                let anchor_opt = if rule.spawn_at_frontline_defense {
                    self.find_marshal_periodic_spawn_anchor(ai_house, rule, rules)
                } else {
                    self.find_live_periodic_spawn_anchor_from_index(index, ai_house, rule, rules)
                };
                let Some(anchor_cell) = anchor_opt else {
                    if rule.chrono_strike {
                        self.release_chrono_staged_rule(ai_house, rule_idx);
                    }
                    continue;
                };
                if is_ext {
                    self.tick_marshal_periodic_spawn_extension(
                        ai_house,
                        rule_idx,
                        rule,
                        anchor_cell,
                        prod_speed,
                        frame,
                        rules,
                    );
                } else if rule.chrono_strike {
                    self.tick_chrono_staging_periodic_rule(
                        ai_house,
                        rule_idx,
                        rule,
                        anchor_cell,
                        prod_speed,
                        frame,
                        rules,
                    );
                } else {
                    self.tick_pure_periodic_spawn_rule(
                        ai_house,
                        rule_idx,
                        rule,
                        anchor_cell,
                        prod_speed,
                        frame,
                        rules,
                    );
                }
            }
        }
    }

    pub(super) fn find_live_periodic_spawn_anchor(
        &self,
        ai_house: InternedId,
        rule: &AiPeriodicSpawn,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let mut fallback: Option<(u16, u16)> = None;
        for e in self.substrate.entities.values() {
            if e.owner() != ai_house
                || !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.category() != EntityCategory::Structure
            {
                continue;
            }
            let Some(obj) = self.interner.object_type(e.type_ref(), rules) else {
                continue;
            };
            let matches = rule.anchor_buildings.is_empty()
                || rule
                    .anchor_buildings
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&obj.id));
            if !matches {
                continue;
            }
            let pos = (e.position.rx(), e.position.ry());
            if !rule.is_naval_staging || obj.naval {
                return Some(pos);
            }
            if fallback.is_none() {
                fallback = Some(pos);
            }
        }
        fallback
    }

    #[allow(clippy::too_many_arguments)]
    fn tick_pure_periodic_spawn_rule(
        &mut self,
        ai_house: InternedId,
        rule_idx: usize,
        rule: &AiPeriodicSpawn,
        anchor_cell: (u16, u16),
        prod_speed: AiProdSpeed,
        frame: u32,
        rules: &RuleSet,
    ) {
        let eff_interval =
            periodic_spawn_effective_interval(rule.interval_frames, rule.maintain_count, prod_speed);
        let key = (ai_house, rule_idx);
        let last_opt = self
            .debug_tools
            .general_ai
            .periodic_spawns
            .get(&key)
            .and_then(|s| s.last_spawn_frame);

        let due = match last_opt {
            None => rule.maintain_count || frame >= eff_interval,
            Some(last) => frame.saturating_sub(last) >= eff_interval,
        };
        if !due {
            return;
        }

        let mut remaining_budget = if let Some(cap) = self
            .debug_tools
            .ai_doctrine
            .effective_unit_cap_for_house(&self.houses, ai_house)
        {
            let house_cap = cap.saturating_add(32);
            let house_combat = self.count_dynamic_ai_mobile_combat_units(&[ai_house], rules);
            if house_combat >= house_cap {
                return;
            }
            house_cap.saturating_sub(house_combat)
        } else {
            usize::MAX
        };

        let preset = self.dynamic_ai_house_preset(ai_house, rules);
        if rule.maintain_count {
            let tracked = self
                .debug_tools
                .general_ai
                .periodic_spawns
                .get(&key)
                .map(|s| s.tracked_units.clone())
                .unwrap_or_default();
            let mut live_by_type: BTreeMap<String, usize> = BTreeMap::new();
            let mut valid_tracked: Vec<u64> = Vec::new();
            for uid in tracked {
                if let Some(e) = self.substrate.entities.get(uid)
                    && e.owner() == ai_house
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                {
                    let tname = self.interner.resolve(e.type_ref()).to_ascii_uppercase();
                    *live_by_type.entry(tname).or_insert(0) += 1;
                    valid_tracked.push(uid);
                }
            }
            for &(type_id, count) in rule.composition {
                let want = usize::from(count);
                let have = live_by_type
                    .get(&type_id.to_ascii_uppercase())
                    .copied()
                    .unwrap_or(0);
                let missing = want.saturating_sub(have);
                for _ in 0..missing {
                    if remaining_budget == 0 {
                        break;
                    }
                    if let Some(uid) =
                        self.spawn_single_unit_near(ai_house, type_id, anchor_cell, rules)
                    {
                        remaining_budget = remaining_budget.saturating_sub(1);
                        if let Some(p) = preset
                            && let Some(cfg) = p.ext.payload_for(type_id)
                        {
                            self.board_transport_payload(
                                uid,
                                ai_house,
                                cfg.passengers,
                                cfg.overcapacity,
                                rules,
                            );
                        }
                        let mut effects = FrameEffects::empty();
                        let _ = self.apply_megamission_command(
                            uid,
                            MissionType::AreaGuard,
                            None,
                            None,
                            MegaMissionTarget::Null,
                            rules,
                            &mut effects,
                        );
                        valid_tracked.push(uid);
                    }
                }
            }
            let entry = self
                .debug_tools
                .general_ai
                .periodic_spawns
                .entry(key)
                .or_default();
            entry.last_spawn_frame = Some(frame);
            entry.tracked_units = valid_tracked;
        } else {
            let mut spawned_ids: Vec<u64> = Vec::new();
            for &(type_id, count) in rule.composition {
                for _ in 0..count {
                    if remaining_budget == 0 {
                        break;
                    }
                    if let Some(uid) =
                        self.spawn_single_unit_near(ai_house, type_id, anchor_cell, rules)
                    {
                        remaining_budget = remaining_budget.saturating_sub(1);
                        if let Some(p) = preset
                            && let Some(cfg) = p.ext.payload_for(type_id)
                        {
                            self.board_transport_payload(
                                uid,
                                ai_house,
                                cfg.passengers,
                                cfg.overcapacity,
                                rules,
                            );
                        }
                        spawned_ids.push(uid);
                    }
                }
            }
            let entry = self
                .debug_tools
                .general_ai
                .periodic_spawns
                .entry(key)
                .or_default();
            entry.last_spawn_frame = Some(frame);
            for uid in spawned_ids {
                self.trainer_issue_frontline_push_order(uid, rules);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tick_chrono_staging_periodic_rule(
        &mut self,
        ai_house: InternedId,
        rule_idx: usize,
        rule: &AiPeriodicSpawn,
        anchor_cell: (u16, u16),
        prod_speed: AiProdSpeed,
        frame: u32,
        rules: &RuleSet,
    ) {
        // Require the house to actually own an active ChronoSphere superweapon (or live provider
        // building) before staging Chrono-ambush units.
        let Some((sphere_id, sphere_name, warp_id, sphere_ready)) =
            self.find_house_chronosphere_and_warp(ai_house, rules)
        else {
            self.release_chrono_staged_rule(ai_house, rule_idx);
            return;
        };

        let key = (ai_house, rule_idx);
        let (mut staging_center, prev_tracked, last_spawn, last_warp) = self
            .debug_tools
            .general_ai
            .periodic_spawns
            .get(&key)
            .map(|st| {
                (
                    st.staging_center,
                    st.tracked_units.clone(),
                    st.last_spawn_frame,
                    st.last_warp_frame,
                )
            })
            .unwrap_or((None, Vec::new(), None, None));

        // Retain only living staged units still owned by `ai_house` and parked in
        // `chrono_staged_units`. Units transferred to another house are released immediately.
        let mut tracked: Vec<u64> = Vec::with_capacity(prev_tracked.len());
        for uid in prev_tracked {
            let keep = self.is_chrono_staged_unit(uid)
                && self.substrate.entities.get(uid).is_some_and(|e| {
                    e.owner() == ai_house
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                });
            if keep {
                tracked.push(uid);
            } else {
                self.debug_tools.general_ai.chrono_staged_units.remove(&uid);
                self.debug_tools.script_leases.leases.remove(&uid);
            }
        }

        let allowed_set: BTreeSet<u64> = tracked.iter().copied().collect();

        // Validate or pick `3x3` staging box around `(sx, sy)` near `anchor_cell`.
        if let Some(sc) = staging_center
            && !self.is_valid_staging_box_3x3(
                ai_house,
                sc,
                rule.is_naval_staging,
                &allowed_set,
                rules,
            )
        {
            staging_center = None;
        }
        if staging_center.is_none() {
            staging_center = self.find_staging_box_3x3_near_anchor(
                ai_house,
                anchor_cell,
                rule.is_naval_staging,
                &allowed_set,
                rules,
            );
        }
        let Some(sc) = staging_center else {
            return;
        };

        // Pure-water map gate for naval Chrono staging: silently skip on pure-land maps or maps
        // lacking a `3x3` pure-water destination near enemy naval/coastal presence `>= 10` cells away.
        // Throttle destination probing when no staging squad is ready yet so hopeless maps do not
        // re-probe every single frame.
        if rule.is_naval_staging
            && (tracked.is_empty() && frame % 30 != 0
                || self
                    .find_chrono_destination_3x3(ai_house, sc, true, rules)
                    .is_none())
        {
            return;
        }

        // Wait >= 70 frames after a ChronoWarp launch so 60-frame shimmering `BeingWarpedOut`
        // units have vacated `(sx, sy)` before replenishing the next 9-unit ambush grid.
        let warp_cleared = last_warp.is_none_or(|lw| frame.saturating_sub(lw) >= 70);
        let eff_interval =
            periodic_spawn_effective_interval(rule.interval_frames, true, prod_speed);
        let replenish_due = warp_cleared
            && match last_spawn {
                None => true,
                Some(last) => frame.saturating_sub(last) >= eff_interval,
            };

        if replenish_due {
            let preset = self.dynamic_ai_house_preset(ai_house, rules);
            let mut occupied_slots: BTreeSet<(u16, u16)> = BTreeSet::new();
            let mut live_by_type: BTreeMap<String, usize> = BTreeMap::new();
            for &uid in &tracked {
                if let Some(e) = self.substrate.entities.get(uid) {
                    occupied_slots.insert((e.position.rx(), e.position.ry()));
                    let tname = self.interner.resolve(e.type_ref()).to_ascii_uppercase();
                    *live_by_type.entry(tname).or_insert(0) += 1;
                }
            }

            let mut free_slots: Vec<(u16, u16)> = Vec::new();
            for &(dx, dy) in &STAGING_OFFSETS_3X3 {
                let cx = i32::from(sc.0) + dx;
                let cy = i32::from(sc.1) + dy;
                if let (Ok(ux), Ok(uy)) = (u16::try_from(cx), u16::try_from(cy))
                    && !occupied_slots.contains(&(ux, uy))
                {
                    free_slots.push((ux, uy));
                }
            }

            let mut slot_cursor = 0usize;
            for &(type_id, count) in rule.composition {
                if tracked.len() >= 9 || slot_cursor >= free_slots.len() {
                    break;
                }
                let want = usize::from(count);
                let have = live_by_type
                    .get(&type_id.to_ascii_uppercase())
                    .copied()
                    .unwrap_or(0);
                let missing = want.saturating_sub(have);
                for _ in 0..missing {
                    if tracked.len() >= 9 || slot_cursor >= free_slots.len() {
                        break;
                    }
                    let slot_cell = free_slots[slot_cursor];
                    slot_cursor += 1;
                    if let Some(uid) =
                        self.spawn_unit_exact_or_near(ai_house, type_id, slot_cell, rules)
                    {
                        if let Some(p) = preset
                            && let Some(cfg) = p.ext.payload_for(type_id)
                        {
                            self.board_transport_payload(
                                uid,
                                ai_house,
                                cfg.passengers,
                                cfg.overcapacity,
                                rules,
                            );
                        }
                        self.detach_dynamic_ai_member(uid);
                        self.park_unit_on_guard(uid, frame, rules);
                        self.debug_tools.general_ai.chrono_staged_units.insert(uid);
                        tracked.push(uid);
                    }
                }
            }
            let entry = self
                .debug_tools
                .general_ai
                .periodic_spawns
                .entry(key)
                .or_default();
            entry.staging_center = Some(sc);
            entry.last_spawn_frame = Some(frame);
            entry.tracked_units = tracked.clone();
        } else {
            let entry = self
                .debug_tools
                .general_ai
                .periodic_spawns
                .entry(key)
                .or_default();
            entry.staging_center = Some(sc);
            entry.tracked_units = tracked.clone();
        }

        // Keep staged units parked cleanly inside their `3x3` staging box on `Guard`.
        for &uid in &tracked {
            if let Some(e) = self.substrate.entities.get(uid) {
                let dx = (i32::from(e.position.rx()) - i32::from(sc.0)).abs();
                let dy = (i32::from(e.position.ry()) - i32::from(sc.1)).abs();
                if dx > 1 || dy > 1 {
                    let mut effects = FrameEffects::empty();
                    let _ = self.apply_megamission_command(
                        uid,
                        MissionType::Move,
                        None,
                        Some(TargetKind::Cell(sc.0, sc.1)),
                        MegaMissionTarget::Null,
                        rules,
                        &mut effects,
                    );
                } else if pending_or_current_mission(e) != Some(MissionType::Guard) {
                    self.park_unit_on_guard(uid, frame, rules);
                }
                self.record_script_control_lease(ai_house, uid, "chrono_staged", MissionType::Guard, 45);
            }
        }

        // Launch check: ready ChronoSphere + paired ChronoWarp + `>= 3` staged units inside `3x3` box
        // + zero exposed friendly infantry inside the `3x3` source box.
        if !sphere_ready || self.trainer_ai_sw_disabled(ai_house) {
            return;
        }
        let staged_in_box: Vec<u64> = tracked
            .iter()
            .copied()
            .filter(|&uid| {
                self.substrate.entities.get(uid).is_some_and(|e| {
                    (i32::from(e.position.rx()) - i32::from(sc.0)).abs() <= 1
                        && (i32::from(e.position.ry()) - i32::from(sc.1)).abs() <= 1
                })
            })
            .collect();
        if staged_in_box.len() < 3 || self.has_exposed_friendly_infantry_in_3x3(ai_house, sc) {
            return;
        }

        let strict_dest =
            self.find_chrono_destination_3x3(ai_house, sc, rule.is_naval_staging, rules);
        let fallback_dest = strict_dest.or_else(|| {
            if rule.is_naval_staging {
                None
            } else {
                self.find_narrow_map_chrono_fallback_cell(ai_house, sc, rules)
            }
        });
        let Some(dest_cell) = fallback_dest else {
            return;
        };

        let mut effects = FrameEffects::empty();
        let mut launched_two_stage = false;
        let mut s_ok = false;
        if strict_dest.is_some() {
            s_ok = self.fire_super_weapon(
                rules,
                ai_house,
                sphere_id,
                sc,
                Some(rules.overlay_registry()),
                &mut effects,
                false,
            );
            if s_ok
                && rules.ares_form()
                && let Some(idx) = rules.super_weapon_index(&sphere_name)
                && let Some(house) = self.houses.get_mut(&ai_house)
            {
                house.remember_ares_last_super(idx as i32);
            }
            let paid_ticket = s_ok
                .then(|| self.paid_super_weapon_selection(ai_house))
                .flatten();
            let w_ok = s_ok
                && if let Some(ticket) = paid_ticket {
                    self.fire_super_weapon_selected(
                        rules,
                        ai_house,
                        warp_id,
                        None,
                        dest_cell,
                        Some(rules.overlay_registry()),
                        &mut effects,
                        crate::sim::superweapon::SuperWeaponTargetSource::Automatic,
                        Some(ticket),
                    )
                } else {
                    self.fire_super_weapon(
                        rules,
                        ai_house,
                        warp_id,
                        dest_cell,
                        Some(rules.overlay_registry()),
                        &mut effects,
                        false,
                    )
                };
            let latched_ids: Vec<u64> = if w_ok {
                staged_in_box
                    .iter()
                    .copied()
                    .filter(|&uid| {
                        self.substrate.entities.get(uid).is_some_and(|e| {
                            e.is_warped_out() || e.is_warping_in() || e.chrono_warp_latch()
                        })
                    })
                    .collect()
            } else {
                Vec::new()
            };
            launched_two_stage = !latched_ids.is_empty();
            if launched_two_stage {
                let enemy_aim = self
                    .general_ai_objective_cell(ai_house, rules)
                    .unwrap_or(dest_cell);
                for &uid in &latched_ids {
                    self.debug_tools
                        .general_ai
                        .chrono_staged_units
                        .remove(&uid);
                    self.debug_tools.script_leases.leases.remove(&uid);
                    self.debug_tools
                        .general_ai
                        .chrono_post_warp_attack
                        .insert(uid, (ai_house, enemy_aim));
                }
                if let Some(entry) = self.debug_tools.general_ai.periodic_spawns.get_mut(&key) {
                    entry
                        .tracked_units
                        .retain(|uid| !latched_ids.contains(uid));
                    entry.last_warp_frame = Some(frame);
                    entry.last_spawn_frame = Some(frame);
                }
                return;
            }
        }

        if !launched_two_stage {
            // Narrow-map / declined fallback: retire any lingering two-stage
            // paid selection & ChronoPlacement swirl anim, consume the
            // ChronoSphere charge cleanly, spawn Chrono blast animations, and
            // relocate the staged squad around `dest_cell`.
            if s_ok {
                if let Some(ticket) = self.paid_super_weapon_selection(ai_house) {
                    let _ = Self::cancel_paid_super_weapon_selection(
                        &mut self.substrate,
                        &mut self.sound_events,
                        &mut self.super_weapons,
                        rules,
                        ai_house,
                        ticket,
                    );
                }
                Self::release_super_anim(
                    &mut self.substrate,
                    &mut self.super_weapons,
                    ai_house,
                    sphere_id,
                );
            }
            crate::sim::superweapon::reset_super(
                &self.interner,
                &self.session,
                &mut self.substrate,
                &mut self.sound_events,
                &mut self.super_weapons,
                rules,
                ai_house,
                &sphere_name,
            );
            self.spawn_chrono_fallback_anims(sc, dest_cell, rules);
            if rule.is_naval_staging {
                self.relocate_naval_units_to_water_around(&staged_in_box, dest_cell, rules);
            } else {
                let _ =
                    self.trainer_relocate_ground_units_to_cell(&staged_in_box, dest_cell, rules);
            }
        }

        // Immediately unstage all fallback-warped units and issue frontline attack orders!
        let enemy_aim = self
            .general_ai_objective_cell(ai_house, rules)
            .unwrap_or(dest_cell);
        for &uid in &staged_in_box {
            self.debug_tools
                .general_ai
                .chrono_staged_units
                .remove(&uid);
            self.debug_tools.script_leases.leases.remove(&uid);
            self.order_unit_engage_near_cell(uid, enemy_aim, rules);
        }
        if let Some(entry) = self.debug_tools.general_ai.periodic_spawns.get_mut(&key) {
            entry
                .tracked_units
                .retain(|uid| !staged_in_box.contains(uid));
            entry.last_warp_frame = Some(frame);
            entry.last_spawn_frame = Some(frame);
        }
    }

    fn release_chrono_staged_rule(&mut self, ai_house: InternedId, rule_idx: usize) {
        let key = (ai_house, rule_idx);
        let Some(entry) = self.debug_tools.general_ai.periodic_spawns.get_mut(&key) else {
            return;
        };
        let released = std::mem::take(&mut entry.tracked_units);
        entry.staging_center = None;
        for uid in released {
            self.debug_tools.general_ai.chrono_staged_units.remove(&uid);
            self.debug_tools.script_leases.leases.remove(&uid);
        }
    }

    fn park_unit_on_guard(&mut self, uid: u64, frame: u32, rules: &RuleSet) {
        let mut effects = FrameEffects::empty();
        let _ = self.assign_target_represented(uid, None, rules, &mut effects);
        let _ = self.assign_destination_represented(uid, None, rules, &mut effects);
        if let Some(e) = self.substrate.entities.get_mut(uid) {
            e.mission
                .assign_transition(MissionId::from_known(MissionType::Guard), frame);
        }
    }

    fn find_house_chronosphere_and_warp(
        &self,
        ai_house: InternedId,
        rules: &RuleSet,
    ) -> Option<(InternedId, String, InternedId, bool)> {
        let house_supers = self.super_weapons.get(&ai_house)?;
        let mut found_sphere: Option<(InternedId, &SuperWeaponType, bool)> = None;
        for name in &rules.super_weapon_order {
            let Some(sw) = rules.super_weapon(name) else {
                continue;
            };
            if sw.kind != SuperWeaponKind::ChronoSphere || sw.use_charge_drain {
                continue;
            }
            let Some(sw_id) = self.interner.get(name) else {
                continue;
            };
            if let Some(inst) = house_supers.get(&sw_id)
                && inst.is_active()
            {
                let ready = inst.is_ready() && !inst.is_suspended();
                found_sphere = Some((sw_id, sw, ready));
                if ready {
                    break;
                }
            }
        }
        let (sphere_id, sphere_sw, ready) = found_sphere?;
        let warp_id = self.resolve_paired_chrono_warp_id(sphere_sw, rules)?;
        Some((sphere_id, sphere_sw.id.clone(), warp_id, ready))
    }

    fn resolve_paired_chrono_warp_id(
        &self,
        sphere: &SuperWeaponType,
        rules: &RuleSet,
    ) -> Option<InternedId> {
        if rules.ares_form()
            && let Some(name) = crate::sim::superweapon::ares_chrono_warp_for(rules, sphere)
            && let Some(id) = self.interner.get(name)
        {
            return Some(id);
        }
        for name in &rules.super_weapon_order {
            let Some(sw) = rules.super_weapon(name) else {
                continue;
            };
            if sw.kind != SuperWeaponKind::ChronoWarp {
                continue;
            }
            let matches_pre = crate::sim::superweapon::pre_dependent(rules, sw)
                .is_none_or(|(_, pre)| pre.id.eq_ignore_ascii_case(&sphere.id));
            if matches_pre && let Some(id) = self.interner.get(name) {
                return Some(id);
            }
        }
        None
    }

    fn has_exposed_friendly_infantry_in_3x3(
        &self,
        ai_house: InternedId,
        center: (u16, u16),
    ) -> bool {
        let cx = i32::from(center.0);
        let cy = i32::from(center.1);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (Ok(ux), Ok(uy)) = (u16::try_from(cx + dx), u16::try_from(cy + dy)) else {
                    continue;
                };
                let Some(occ) = self.substrate.occupancy.get(ux, uy) else {
                    continue;
                };
                for entry in occ.iter() {
                    if entry.layer == MovementLayer::Air {
                        continue;
                    }
                    let Some(e) = self.substrate.entities.get(entry.entity_id) else {
                        continue;
                    };
                    if !e.lifecycle.object_alive()
                        || e.lifecycle.in_limbo()
                        || e.death.is_dying()
                        || e.category() != EntityCategory::Infantry
                    {
                        continue;
                    }
                    if e.owner() == ai_house
                        || self
                            .house_alliances
                            .is_allied(&self.interner, ai_house, e.owner())
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(super) fn cell_is_pure_water_passable(&self, ux: u16, uy: u16) -> bool {
        let Some(terrain) = self.map.resolved_terrain.as_ref() else {
            return false;
        };
        if ux < 1
            || uy < 1
            || ux >= terrain.width().saturating_sub(1)
            || uy >= terrain.height().saturating_sub(1)
        {
            return false;
        }
        let Some(cell) = terrain.cell(ux, uy) else {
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
        if cell.land_type != LandType::Water.as_index()
            || cell.bridge_facts.has_structural_bridge()
        {
            return false;
        }
        if terrain
            .land_speed_costs(i32::from(LandType::Water.as_index()))
            .cost_for_speed_type(SpeedType::Float)
            .is_some_and(|c| c.is_zero())
        {
            return false;
        }
        if let Some(zg) = self.map.zone_grid.as_ref()
            && let (Some(wm), Some(lm)) =
                (zg.map_for(MovementZone::Water), zg.map_for(MovementZone::Normal))
            && (wm.zone_at(ux, uy, MovementLayer::Ground) == 0
                || lm.zone_at(ux, uy, MovementLayer::Ground) != 0)
        {
            return false;
        }
        !self.terrain_objects.cell_index().contains_key(&(ux, uy))
    }

    pub(super) fn cell_is_ground_vehicle_passable(&self, ux: u16, uy: u16, rules: &RuleSet) -> bool {
        let (map_w, map_h) = self
            .map
            .resolved_terrain
            .as_ref()
            .map(|t| (t.width(), t.height()))
            .unwrap_or((self.session.map_width(), self.session.map_height()));
        if ux < 1
            || uy < 1
            || ux >= map_w.saturating_sub(1)
            || uy >= map_h.saturating_sub(1)
        {
            return false;
        }
        if self.terrain_objects.cell_index().contains_key(&(ux, uy)) {
            return false;
        }
        if let Some(terrain) = self.map.resolved_terrain.as_ref() {
            let Some(cell) = terrain.cell(ux, uy) else {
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
            if cell.land_type == LandType::Water.as_index()
                || cell.land_type == LandType::Rock.as_index()
                || cell.bridge_facts.has_structural_bridge()
            {
                return false;
            }
            if terrain
                .land_speed_costs(i32::from(cell.land_type))
                .cost_for_speed_type(SpeedType::Track)
                .is_some_and(|c| c.is_zero())
            {
                return false;
            }
            if self
                .map
                .overlay_grid
                .as_ref()
                .and_then(|grid| grid.cell(ux, uy).overlay_id)
                .is_some_and(|id| {
                    rules
                        .overlay_registry()
                        .flags(id)
                        .is_none_or(|flags| !flags.tiberium)
                })
            {
                return false;
            }
        }
        true
    }

    fn is_valid_staging_box_3x3(
        &self,
        ai_house: InternedId,
        center: (u16, u16),
        is_naval: bool,
        allowed_units: &BTreeSet<u64>,
        rules: &RuleSet,
    ) -> bool {
        let cx = i32::from(center.0);
        let cy = i32::from(center.1);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (Ok(ux), Ok(uy)) = (u16::try_from(cx + dx), u16::try_from(cy + dy)) else {
                    return false;
                };
                let ok_tile = if is_naval {
                    self.cell_is_pure_water_passable(ux, uy)
                } else {
                    self.cell_is_ground_vehicle_passable(ux, uy, rules)
                };
                if !ok_tile {
                    return false;
                }
                // O(1) cell-occupancy check across the 9 cells of the 3x3 box:
                // rejects exposed friendly/allied infantry, structure foundations,
                // and any non-allowed ground/naval entity without scanning all entities.
                if let Some(occ) = self.substrate.occupancy.get(ux, uy) {
                    for entry in occ.iter() {
                        if entry.layer == MovementLayer::Air {
                            continue;
                        }
                        let Some(e) = self.substrate.entities.get(entry.entity_id) else {
                            continue;
                        };
                        if !e.lifecycle.object_alive()
                            || e.lifecycle.in_limbo()
                            || e.death.is_dying()
                        {
                            continue;
                        }
                        if e.category() == EntityCategory::Infantry
                            && (e.owner() == ai_house
                                || self
                                    .house_alliances
                                    .is_allied(&self.interner, ai_house, e.owner()))
                        {
                            return false;
                        }
                        if allowed_units.contains(&e.stable_id()) {
                            continue;
                        }
                        if e.category() != EntityCategory::Aircraft {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn find_staging_box_3x3_near_anchor(
        &self,
        ai_house: InternedId,
        anchor_cell: (u16, u16),
        is_naval: bool,
        allowed_units: &BTreeSet<u64>,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let ax = i32::from(anchor_cell.0);
        let ay = i32::from(anchor_cell.1);
        for r in 3..=24_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let (Ok(ux), Ok(uy)) = (u16::try_from(ax + dx), u16::try_from(ay + dy))
                    else {
                        continue;
                    };
                    if self.is_valid_staging_box_3x3(
                        ai_house,
                        (ux, uy),
                        is_naval,
                        allowed_units,
                        rules,
                    ) {
                        return Some((ux, uy));
                    }
                }
            }
        }
        None
    }

    fn find_chrono_destination_3x3(
        &self,
        ai_house: InternedId,
        staging_center: (u16, u16),
        is_naval: bool,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let hostiles = self.collect_hostile_snapshots_for_house(ai_house, rules);
        let mut candidate_aims: Vec<(u16, u16)> = Vec::new();
        if is_naval {
            // Prioritize enemy naval vessels and coastal structures.
            let mut naval_targets: Vec<(u8, i64, (u16, u16))> = hostiles
                .iter()
                .filter(|h| !h.is_airborne)
                .map(|h| {
                    let tier = if h.is_naval {
                        0
                    } else if h.category == EntityCategory::Structure {
                        1
                    } else {
                        2
                    };
                    let dx = i64::from(h.rx) - i64::from(staging_center.0);
                    let dy = i64::from(h.ry) - i64::from(staging_center.1);
                    (tier, dx * dx + dy * dy, (h.rx.max(0) as u16, h.ry.max(0) as u16))
                })
                .collect();
            naval_targets.sort_by_key(|&(tier, d2, c)| (tier, d2, c));
            for (_, _, c) in naval_targets.into_iter().take(6) {
                candidate_aims.push(c);
            }
        } else {
            if let Some(obj) = self.general_ai_objective_cell(ai_house, rules) {
                candidate_aims.push(obj);
            }
            for h in hostiles
                .iter()
                .filter(|h| h.category == EntityCategory::Structure)
                .take(5)
            {
                candidate_aims.push((h.rx.max(0) as u16, h.ry.max(0) as u16));
            }
        }
        if candidate_aims.is_empty() {
            return None;
        }

        let empty_allowed = BTreeSet::new();
        let sx = i32::from(staging_center.0);
        let sy = i32::from(staging_center.1);
        for aim in candidate_aims {
            let ex = i32::from(aim.0);
            let ey = i32::from(aim.1);
            for r in 3..=16_i32 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs().max(dy.abs()) != r {
                            continue;
                        }
                        let tx = ex + dx;
                        let ty = ey + dy;
                        let dsx = i64::from(tx) - i64::from(sx);
                        let dsy = i64::from(ty) - i64::from(sy);
                        if dsx * dsx + dsy * dsy < i64::from(MIN_CHRONO_STAGE_DEST_DIST_SQ) {
                            continue;
                        }
                        let (Ok(ux), Ok(uy)) = (u16::try_from(tx), u16::try_from(ty)) else {
                            continue;
                        };
                        if self.is_valid_staging_box_3x3(
                            ai_house,
                            (ux, uy),
                            is_naval,
                            &empty_allowed,
                            rules,
                        ) {
                            return Some((ux, uy));
                        }
                    }
                }
            }
        }
        None
    }

    fn find_narrow_map_chrono_fallback_cell(
        &self,
        ai_house: InternedId,
        staging_center: (u16, u16),
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let aim = self.general_ai_objective_cell(ai_house, rules)?;
        let sx = i32::from(staging_center.0);
        let sy = i32::from(staging_center.1);
        let ex = i32::from(aim.0);
        let ey = i32::from(aim.1);
        for min_dist_sq in [MIN_CHRONO_STAGE_DEST_DIST_SQ, 6 * 6] {
            for r in 1..=14_i32 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs().max(dy.abs()) != r {
                            continue;
                        }
                        let tx = ex + dx;
                        let ty = ey + dy;
                        let dsx = i64::from(tx) - i64::from(sx);
                        let dsy = i64::from(ty) - i64::from(sy);
                        if dsx * dsx + dsy * dsy < i64::from(min_dist_sq) {
                            continue;
                        }
                        let (Ok(ux), Ok(uy)) = (u16::try_from(tx), u16::try_from(ty)) else {
                            continue;
                        };
                        if self.cell_is_ground_vehicle_passable(ux, uy, rules)
                            && self
                                .substrate
                                .occupancy
                                .is_empty_on_layer(ux, uy, MovementLayer::Ground)
                        {
                            return Some((ux, uy));
                        }
                    }
                }
            }
        }
        None
    }

    fn spawn_chrono_fallback_anims(
        &mut self,
        src: (u16, u16),
        dest: (u16, u16),
        rules: &RuleSet,
    ) {
        for (anim_name, cell) in [
            (rules.general.chrono_blast_anim.as_str(), src),
            (rules.general.chrono_blast_dest_anim.as_str(), dest),
        ] {
            if anim_name.is_empty() || rules.art().anim_runtime_config(anim_name).is_none() {
                continue;
            }
            let z = self
                .map
                .resolved_terrain
                .as_ref()
                .and_then(|t| t.cell_level(cell.0, cell.1))
                .unwrap_or(0);
            let anim_id = self.interner.intern(anim_name);
            let _ = self.spawn_anim_at_world(
                rules,
                AnimClassSpawnDescriptor::new(
                    anim_id,
                    cell.0,
                    cell.1,
                    Default::default(),
                    Default::default(),
                    z,
                ),
                crate::sim::anim_class::AnimWorldCoord {
                    x: i32::from(cell.0) * 256 + 128,
                    y: i32::from(cell.1) * 256 + 128,
                    z: i32::from(z) * 104,
                },
            );
        }
    }

    fn relocate_naval_units_to_water_around(
        &mut self,
        unit_ids: &[u64],
        center: (u16, u16),
        rules: &RuleSet,
    ) -> usize {
        let mut reserved: BTreeSet<(u16, u16)> = BTreeSet::new();
        let mut moved = 0usize;
        for &id in unit_ids {
            let alive = self.substrate.entities.get(id).is_some_and(|e| {
                e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying()
            });
            if !alive {
                continue;
            }
            let mut chosen: Option<(u16, u16)> = None;
            'ring: for r in 0..=8_i32 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs().max(dy.abs()) != r {
                            continue;
                        }
                        let (Ok(ux), Ok(uy)) = (
                            u16::try_from(i32::from(center.0) + dx),
                            u16::try_from(i32::from(center.1) + dy),
                        ) else {
                            continue;
                        };
                        if !reserved.contains(&(ux, uy))
                            && self.cell_is_pure_water_passable(ux, uy)
                            && self
                                .substrate
                                .occupancy
                                .is_empty_on_layer(ux, uy, MovementLayer::Ground)
                        {
                            chosen = Some((ux, uy));
                            break 'ring;
                        }
                    }
                }
            }
            let Some(dest) = chosen else {
                continue;
            };
            reserved.insert(dest);
            let coord = crate::sim::movement::target_cell_coord(
                dest.0,
                dest.1,
                self.map
                    .resolved_terrain
                    .as_ref()
                    .map(crate::map::resolved_terrain::NativeCellQuery::canonical)
                    .as_ref(),
            );
            let mut effects = FrameEffects::empty();
            let _ = self.foot_mark_remove(id, rules, None);
            self.foot_set_location_marked(id, coord, rules, None);
            self.set_object_height(id, 0, rules, &mut effects);
            let _ = self.foot_mark_put(id, rules, None);
            let _ = self.per_cell_process(id, PerCellReason::Arrival, rules, None, &mut effects);
            moved += 1;
        }
        moved
    }

    // =========================================================================
    // Feature 5: 7 Specialized Micro Scripts (`preset.ext`)
    // =========================================================================

    #[allow(clippy::too_many_arguments)]
    fn tick_specialized_micro_scripts_from_index(
        &mut self,
        dynamic_houses: &[InternedId],
        active_houses: &BTreeMap<InternedId, (&'static AiDoctrinePreset, bool)>,
        large_world_cache: bool,
        index: &GeneralAiTickIndex,
        frame: u32,
        rules: &RuleSet,
    ) {
        let mut combatants_dirty = false;
        for &ai_house in dynamic_houses {
            let Some(&(preset, full_scan)) = active_houses.get(&ai_house) else {
                continue;
            };
            let ext = preset.ext;
            let owned_units: Vec<(u64, InternedId, EntityCategory)> = if full_scan || !large_world_cache
            {
                index
                    .micro_owned
                    .get(&ai_house)
                    .cloned()
                    .unwrap_or_default()
            } else {
                // On large-world non-scan frames, use cached fast-micro IDs (re-reading live
                // `type_ref` so deploy transformations between `attack_type` and `shield_type`
                // are reflected immediately with O(k) lookups instead of an O(N) entity scan).
                self.debug_tools
                    .general_ai
                    .tracked_fast_micro_units
                    .get(&ai_house)
                    .map(|list| {
                        list.iter()
                            .filter_map(|&(uid, _, cat)| {
                                let e = self.substrate.entities.get(uid)?;
                                if e.owner() == ai_house
                                    && e.lifecycle.object_alive()
                                    && !e.lifecycle.in_limbo()
                                    && !e.death.is_dying()
                                    && !e.is_warped_out()
                                    && !e.is_warping_in()
                                    && !e.passenger_role().is_inside_transport()
                                    && !self.is_chrono_staged_unit(uid)
                                {
                                    Some((uid, e.type_ref(), cat))
                                } else {
                                    None
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            };
            if owned_units.is_empty() {
                continue;
            }
            let hostiles = if full_scan {
                if combatants_dirty {
                    self.collect_hostile_snapshots_for_house(ai_house, rules)
                } else {
                    self.filter_hostiles_from_combatants(ai_house, &index.all_combatants)
                }
            } else {
                Vec::new()
            };
            // Precompute 3x3 neighbor counts per occupied 4x4 cell bucket ONCE per house
            // (eliminates 9 * U * T redundant BTreeMap lookups inside micro_kamikaze_rush_unit!).
            let kamikaze_buckets = if full_scan && !ext.kamikaze_rush_units.is_empty() {
                let mut raw_buckets: BTreeMap<(i32, i32), i64> = BTreeMap::new();
                for h in &hostiles {
                    if !h.is_airborne {
                        *raw_buckets
                            .entry((h.rx.div_euclid(4), h.ry.div_euclid(4)))
                            .or_default() += 1;
                    }
                }
                let mut neighbor_sums: BTreeMap<(i32, i32), i64> = BTreeMap::new();
                for &(bx, by) in raw_buckets.keys() {
                    let mut sum = -1_i64;
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            sum += raw_buckets.get(&(bx + dx, by + dy)).copied().unwrap_or(0);
                        }
                    }
                    neighbor_sums.insert((bx, by), sum.max(0));
                }
                neighbor_sums
            } else {
                BTreeMap::new()
            };

            for &(uid, type_ref, cat) in &owned_units {
                let type_matches = |list: &[&str], interner: &crate::sim::intern::StringInterner| {
                    let type_name = interner.resolve(type_ref);
                    list.iter().any(|s| s.eq_ignore_ascii_case(type_name))
                };

                // 5.1: `abductor_auto_release_units`
                if type_matches(ext.abductor_auto_release_units, &self.interner) {
                    let pax_cnt = self
                        .substrate
                        .entities
                        .get(uid)
                        .map_or(0, |e| e.passenger_role().passenger_count());
                    if pax_cnt > 0 {
                        let released =
                            self.eject_all_cargo_passengers_around(uid, ai_house, rules);
                        if !released.is_empty() {
                            combatants_dirty = true;
                        }
                        let fallback_aim = self
                            .general_ai_objective_cell(ai_house, rules)
                            .unwrap_or((16, 16));
                        for pid in released {
                            self.order_unit_engage_near_cell(pid, fallback_aim, rules);
                        }
                    }
                }

                // 5.2: `deploy_shield_hunters` (hurt/ammo/quick-exit every tick; targeting on `full_scan`)
                let hunter_match = {
                    let type_name = self.interner.resolve(type_ref);
                    ext.deploy_shield_hunters
                        .iter()
                        .find(|h| {
                            h.attack_type.eq_ignore_ascii_case(type_name)
                                || h.shield_type.eq_ignore_ascii_case(type_name)
                        })
                        .map(|h| (h, h.attack_type.eq_ignore_ascii_case(type_name)))
                };
                if let Some((hunter_rule, is_attack_mode)) = hunter_match {
                    self.micro_deploy_shield_hunter(
                        uid,
                        is_attack_mode,
                        hunter_rule,
                        full_scan.then_some(hostiles.as_slice()),
                        frame,
                        rules,
                    );
                    if let Some(m) = self
                        .substrate
                        .entities
                        .get(uid)
                        .and_then(pending_or_current_mission)
                    {
                        self.record_script_control_lease(
                            ai_house,
                            uid,
                            "deploy_shield_hunter",
                            m,
                            45,
                        );
                    }
                    continue;
                }

                if !full_scan {
                    continue;
                }

                // 5.6: `kamikaze_rush_units`
                if type_matches(ext.kamikaze_rush_units, &self.interner) {
                    self.micro_kamikaze_rush_unit(uid, &hostiles, &kamikaze_buckets, rules);
                    if let Some(m) = self
                        .substrate
                        .entities
                        .get(uid)
                        .and_then(pending_or_current_mission)
                    {
                        self.record_script_control_lease(ai_house, uid, "kamikaze_rush", m, 45);
                    }
                    continue;
                }

                // 5.5: `decapitation_units`
                if type_matches(ext.decapitation_units, &self.interner) {
                    self.micro_decapitation_unit(uid, &hostiles, rules);
                    if let Some(m) = self
                        .substrate
                        .entities
                        .get(uid)
                        .and_then(pending_or_current_mission)
                    {
                        self.record_script_control_lease(
                            ai_house,
                            uid,
                            "decapitation_hunter",
                            m,
                            45,
                        );
                    }
                    continue;
                }

                // 5.3: `high_threat_only_units`
                if type_matches(ext.high_threat_only_units, &self.interner) {
                    self.micro_high_threat_only_unit(uid, &hostiles, frame, rules);
                    if let Some(m) = self
                        .substrate
                        .entities
                        .get(uid)
                        .and_then(pending_or_current_mission)
                    {
                        self.record_script_control_lease(
                            ai_house,
                            uid,
                            "high_threat_hunter",
                            m,
                            45,
                        );
                    }
                    continue;
                }

                // 5.4: `building_hunter_units`
                if type_matches(ext.building_hunter_units, &self.interner) {
                    self.micro_building_hunter_unit(uid, &hostiles, rules);
                    if let Some(m) = self
                        .substrate
                        .entities
                        .get(uid)
                        .and_then(pending_or_current_mission)
                    {
                        self.record_script_control_lease(ai_house, uid, "building_hunter", m, 45);
                    }
                    continue;
                }

                let _ = cat;
            }

            // 5.7: `frontline_defense_anchor_types`
            if full_scan
                && has_frontline_anchor_behavior(ext)
                && let Some(forward_anchor) =
                    self.dynamic_ai_forward_defense_anchor_from_index(index, ai_house, preset, rules)
            {
                self.micro_frontline_defense_anchor_escort(
                    ai_house,
                    preset,
                    forward_anchor,
                    &owned_units,
                    &hostiles,
                    rules,
                );
            }
        }
    }

    fn issue_shield_hunter_deploy(&mut self, uid: u64, rules: &RuleSet, effects: &mut FrameEffects<'_>) {
        if !crate::sim::deploy::issue_order(self, uid, rules, effects) {
            let _ = self.assign_target_represented(uid, None, rules, effects);
            let _ = self.assign_destination_represented(uid, None, rules, effects);
            let _ = self.apply_megamission_command(
                uid, MissionType::Unload, None, None, MegaMissionTarget::Null, rules, effects,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn micro_deploy_shield_hunter(
        &mut self,
        uid: u64,
        is_attack_mode: bool,
        rule: &AiDeployShieldHunter,
        hostiles: Option<&[HostileSnapshot]>,
        frame: u32,
        rules: &RuleSet,
    ) {
        let Some((owner, ux, uy, x_lep, y_lep, cur_hp, cur_mission, cur_target, cur_ammo, reload_rem, rearm_rem)) =
            self.substrate.entities.get(uid).map(|e| {
                let (xl, yl) = entity_world_xy_leptons(e);
                (
                    e.owner(), e.position.rx(), e.position.ry(), xl, yl,
                    e.health.current().max(0), pending_or_current_mission(e), e.attack_target.target(),
                    e.ammo().map(|a| a.current()),
                    e.ammo_reload_timer().remaining(frame as i32).max(0) as u32,
                    e.seldom.rearm_timer.remaining(frame as i32).max(0) as u32,
                )
            })
        else { return };

        let attack_obj = rules.object(rule.attack_type);
        let finite_ammo = attack_obj.is_some_and(|o| o.ammo > 0);
        let mut effects = FrameEffects::empty();

        self.detach_dynamic_ai_member(uid);
        if cur_mission == Some(MissionType::Unload) { return; }

        if !is_attack_mode {
            // In `shield_type`: ignore self-drain HP loss and revert as soon as ammo/rearm
            // recovers or the bounded dwell window expires (never gated on target or HP).
            let st = self.debug_tools.general_ai.shield_hunter_state.entry(uid).or_insert(ShieldHunterState {
                owner,
                last_hp: cur_hp,
                hurt_until_frame: 0,
                shield_entered_frame: Some(frame),
                rearm_ready_frame: frame.saturating_add(SHIELD_HUNTER_MAX_SHIELD_FRAMES),
            });
            if st.owner != owner {
                *st = ShieldHunterState {
                    owner, last_hp: cur_hp, hurt_until_frame: 0,
                    shield_entered_frame: Some(frame),
                    rearm_ready_frame: frame.saturating_add(SHIELD_HUNTER_MAX_SHIELD_FRAMES),
                };
                self.debug_tools.general_ai.shield_hunter_deploy_cd.remove(&uid);
            }
            let entered = *st.shield_entered_frame.get_or_insert(frame);
            let recovered = if finite_ammo {
                cur_ammo.is_some_and(|a| a > 0) || (cur_ammo.is_none() && frame >= st.rearm_ready_frame)
            } else {
                frame >= st.rearm_ready_frame
            };
            if recovered || frame.saturating_sub(entered) >= SHIELD_HUNTER_MAX_SHIELD_FRAMES {
                self.issue_shield_hunter_deploy(uid, rules, &mut effects);
            }
            return;
        }

        // In `attack_type`: detect fresh incoming damage (ignoring prior shield self-drain).
        let recent_hit = {
            let st = self.debug_tools.general_ai.shield_hunter_state.entry(uid).or_insert(ShieldHunterState {
                owner, last_hp: cur_hp, hurt_until_frame: 0, shield_entered_frame: None, rearm_ready_frame: 0,
            });
            let owner_changed = st.owner != owner;
            if owner_changed || st.shield_entered_frame.is_some() {
                st.owner = owner;
                st.shield_entered_frame = None;
                st.hurt_until_frame = 0;
                st.last_hp = cur_hp;
            } else {
                if cur_hp < st.last_hp {
                    st.hurt_until_frame = frame.saturating_add(SHIELD_HUNTER_HURT_WINDOW_FRAMES);
                }
                st.last_hp = cur_hp;
            }
            if owner_changed {
                self.debug_tools.general_ai.shield_hunter_deploy_cd.remove(&uid);
            }
            st.hurt_until_frame > 0 && frame <= st.hurt_until_frame
        };
        let out_of_ammo = if finite_ammo { cur_ammo.is_some_and(|a| a <= 0) } else { rearm_rem > 0 };
        let cd_ready = self.debug_tools.general_ai.shield_hunter_deploy_cd.get(&uid).is_none_or(|&u| frame >= u);

        if recent_hit && out_of_ammo && cd_ready {
            self.debug_tools.general_ai.shield_hunter_deploy_cd
                .insert(uid, frame.saturating_add(SHIELD_HUNTER_DEPLOY_COOLDOWN_FRAMES));
            if let Some(st) = self.debug_tools.general_ai.shield_hunter_state.get_mut(&uid) {
                st.hurt_until_frame = 0;
                st.shield_entered_frame = Some(frame);
                let wait = if finite_ammo { reload_rem } else { rearm_rem }.clamp(1, SHIELD_HUNTER_MAX_SHIELD_FRAMES);
                st.rearm_ready_frame = frame.saturating_add(wait);
            }
            self.issue_shield_hunter_deploy(uid, rules, &mut effects);
            return;
        }

        let Some(hostiles) = hostiles else {
            return;
        };
        let attack_wp = attack_obj
            .and_then(ObjectType::primary)
            .and_then(|w| rules.weapon(w));
        let attack_wh = attack_wp.and_then(|wp| rules.weapon_warhead(wp));
        let attack_proj = attack_wp.and_then(|wp| rules.weapon_projectile(wp));
        let can_aa = attack_proj.is_some_and(|p| p.aa || p.aa_only);
        let can_ag = attack_proj.is_none_or(|p| p.ag && !p.aa_only);
        let engage_r = i64::from(rule.engage_range_leptons.max(256));
        let engage_r_sq = engage_r * engage_r;

        let mut best_in_engage: Option<(i64, u64)> = None;
        let mut best_in_region: Option<(i64, u64, (u16, u16))> = None;

        for h in hostiles {
            if (h.is_airborne && !can_aa) || (!h.is_airborne && !can_ag) || h.is_invulnerable {
                continue;
            }
            if let Some(wh) = attack_wh {
                let mult = f64::from_bits(wh.interaction(h.armor_id).multiplier().bits());
                if mult <= 0.05 {
                    continue;
                }
                if wh.temporal && h.temporal_immune {
                    continue;
                }
            }
            let dxl = i64::from(h.x_lep) - i64::from(x_lep);
            let dyl = i64::from(h.y_lep) - i64::from(y_lep);
            let raw_val = i64::from(h.cost.max(100)) * 2 + i64::from(h.strength.max(50));
            if dxl * dxl + dyl * dyl <= engage_r_sq
                && best_in_engage.is_none_or(|(bv, _)| raw_val > bv)
            {
                best_in_engage = Some((raw_val, h.id));
            }
            let dxc = i64::from(h.rx - i32::from(ux));
            let dyc = i64::from(h.ry - i32::from(uy));
            let region_score = raw_val * 1024 / (1024 + (dxc * dxc + dyc * dyc) * 16);
            if best_in_region.is_none_or(|(bs, _, _)| region_score > bs) {
                best_in_region = Some((
                    region_score,
                    h.id,
                    (h.rx.max(0) as u16, h.ry.max(0) as u16),
                ));
            }
        }

        if let Some((_, target_id)) = best_in_engage {
            if cur_mission != Some(MissionType::Attack)
                || cur_target != Some(TargetKind::Entity(target_id))
            {
                let _ = self.apply_megamission_command(
                    uid,
                    MissionType::Attack,
                    Some(TargetKind::Entity(target_id)),
                    None,
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
            }
        } else if let Some((_, _, tcell)) = best_in_region {
            let move_cell = self
                .trainer_naval_water_cell_near(uid, (ux, uy), tcell, 10)
                .unwrap_or(tcell);
            let _ = self.apply_megamission_command(
                uid,
                MissionType::Move,
                None,
                Some(TargetKind::Cell(move_cell.0, move_cell.1)),
                MegaMissionTarget::Null,
                rules,
                &mut effects,
            );
        }
    }

    fn micro_high_threat_only_unit(
        &mut self,
        uid: u64,
        hostiles: &[HostileSnapshot],
        frame: u32,
        rules: &RuleSet,
    ) {
        let Some((ux, uy, cur_mission, cur_target, wp_temporal)) =
            self.substrate.entities.get(uid).and_then(|e| {
                let obj = self.interner.object_type(e.type_ref(), rules)?;
                let temporal = obj
                    .primary()
                    .and_then(|w| rules.weapon(w))
                    .and_then(|wp| rules.weapon_warhead(wp))
                    .is_some_and(|wh| wh.temporal);
                Some((
                    i32::from(e.position.rx()),
                    i32::from(e.position.ry()),
                    pending_or_current_mission(e),
                    e.attack_target.target(),
                    temporal,
                ))
            })
        else {
            return;
        };

        let _ = frame;
        let mut best_high: Option<(i64, u64)> = None;
        for h in hostiles {
            if h.is_airborne || h.is_invulnerable {
                continue;
            }
            if wp_temporal && (h.category == EntityCategory::Structure || h.temporal_immune) {
                continue;
            }
            let dx = i64::from(h.rx) - i64::from(ux);
            let dy = i64::from(h.ry) - i64::from(uy);
            let d2 = dx * dx + dy * dy;
            if d2 > 28 * 28 {
                continue;
            }
            let value = i64::from(h.cost) * 2 + i64::from(h.strength) - d2 * 2;
            let is_high_threat = (h.category == EntityCategory::Unit && h.cost >= 1000)
                || (h.category != EntityCategory::Structure
                    && (h.cost >= 1000 || (h.build_limit == 1 && h.strength >= 200)));
            if is_high_threat && best_high.is_none_or(|(bv, _)| value > bv) {
                best_high = Some((value, h.id));
            }
        }

        if let Some((_, target_id)) = best_high {
            self.detach_dynamic_ai_member(uid);
            if cur_mission != Some(MissionType::Attack)
                || cur_target != Some(TargetKind::Entity(target_id))
            {
                let mut effects = FrameEffects::empty();
                let _ = self.apply_megamission_command(
                    uid,
                    MissionType::Attack,
                    Some(TargetKind::Entity(target_id)),
                    None,
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
            }
        }
    }

    fn micro_building_hunter_unit(
        &mut self,
        uid: u64,
        hostiles: &[HostileSnapshot],
        rules: &RuleSet,
    ) {
        let Some((ux, uy, cur_mission, cur_target)) =
            self.substrate.entities.get(uid).map(|e| {
                (
                    i32::from(e.position.rx()),
                    i32::from(e.position.ry()),
                    pending_or_current_mission(e),
                    e.attack_target.target(),
                )
            })
        else {
            return;
        };

        let mut best_struct: Option<(i64, u64)> = None;
        for h in hostiles {
            if h.category != EntityCategory::Structure {
                continue;
            }
            let dx = h.rx - ux;
            let dy = h.ry - uy;
            let d2 = dx * dx + dy * dy;
            let bonus = if h.is_base_defense { 1_200 } else { 400 };
            let score = bonus + i64::from(h.cost) - i64::from(d2) * 16;
            if best_struct.is_none_or(|(bs, _)| score > bs) {
                best_struct = Some((score, h.id));
            }
        }

        if let Some((_, target_id)) = best_struct {
            self.detach_dynamic_ai_member(uid);
            if cur_mission != Some(MissionType::Attack)
                || cur_target != Some(TargetKind::Entity(target_id))
            {
                let mut effects = FrameEffects::empty();
                let _ = self.apply_megamission_command(
                    uid,
                    MissionType::Attack,
                    Some(TargetKind::Entity(target_id)),
                    None,
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
            }
        }
    }

    fn micro_decapitation_unit(
        &mut self,
        uid: u64,
        hostiles: &[HostileSnapshot],
        rules: &RuleSet,
    ) {
        let Some((ux, uy, x_lep, y_lep, is_naval, wp_range_lep, cur_mission, cur_target)) =
            self.substrate.entities.get(uid).and_then(|e| {
                let obj = self.interner.object_type(e.type_ref(), rules)?;
                let range_lep = obj
                    .primary()
                    .and_then(|w| rules.weapon(w))
                    .map_or(256 * 12, |wp| wp.range_leptons.max(256 * 6));
                let (xl, yl) = entity_world_xy_leptons(e);
                Some((
                    e.position.rx(),
                    e.position.ry(),
                    xl,
                    yl,
                    obj.naval,
                    range_lep,
                    pending_or_current_mission(e),
                    e.attack_target.target(),
                ))
            })
        else {
            return;
        };

        let wp_r_sq = i64::from(wp_range_lep) * i64::from(wp_range_lep);
        let mut best: Option<((u8, bool, i64), u64, (u16, u16))> = None;
        for h in hostiles {
            if h.category != EntityCategory::Structure {
                continue;
            }
            let tier: u8 = if h.is_conyard {
                5
            } else if h.is_tech_lab {
                4
            } else if h.is_superweapon {
                3
            } else if h.is_factory {
                2
            } else {
                1
            };
            let dxl = i64::from(h.x_lep) - i64::from(x_lep);
            let dyl = i64::from(h.y_lep) - i64::from(y_lep);
            let in_wp_range = dxl * dxl + dyl * dyl <= wp_r_sq;
            let dxc = i64::from(h.rx - i32::from(ux));
            let dyc = i64::from(h.ry - i32::from(uy));
            let prox = -(dxc * dxc + dyc * dyc);
            let key = (tier, in_wp_range, prox);
            if best.is_none_or(|(bk, _, _)| key > bk) {
                best = Some((
                    key,
                    h.id,
                    (h.rx.max(0) as u16, h.ry.max(0) as u16),
                ));
            }
        }

        let Some(((_, in_range, _), target_id, tcell)) = best else {
            return;
        };
        self.detach_dynamic_ai_member(uid);
        let mut effects = FrameEffects::empty();
        if in_range || !is_naval {
            if cur_mission != Some(MissionType::Attack)
                || cur_target != Some(TargetKind::Entity(target_id))
            {
                let _ = self.apply_megamission_command(
                    uid,
                    MissionType::Attack,
                    Some(TargetKind::Entity(target_id)),
                    None,
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
            }
        } else if let Some(water_approach) =
            self.trainer_naval_water_cell_near(uid, (ux, uy), tcell, (wp_range_lep / 256).max(10))
        {
            let _ = self.apply_megamission_command(
                uid,
                MissionType::Move,
                None,
                Some(TargetKind::Cell(water_approach.0, water_approach.1)),
                MegaMissionTarget::Null,
                rules,
                &mut effects,
            );
        } else {
            let _ = self.apply_megamission_command(
                uid,
                MissionType::Attack,
                Some(TargetKind::Entity(target_id)),
                None,
                MegaMissionTarget::Null,
                rules,
                &mut effects,
            );
        }
    }

    fn micro_kamikaze_rush_unit(
        &mut self,
        uid: u64,
        hostiles: &[HostileSnapshot],
        buckets: &BTreeMap<(i32, i32), i64>,
        rules: &RuleSet,
    ) {
        let Some((ux, uy, x_lep, y_lep, is_naval, fires_on_deploy)) =
            self.substrate.entities.get(uid).and_then(|e| {
                let obj = self.interner.object_type(e.type_ref(), rules)?;
                let (xl, yl) = entity_world_xy_leptons(e);
                Some((
                    e.position.rx(),
                    e.position.ry(),
                    xl,
                    yl,
                    obj.naval,
                    crate::sim::deploy::unit_fires_on_deploy(&self.interner, e, rules),
                ))
            })
        else {
            return;
        };

        self.detach_dynamic_ai_member(uid);
        self.debug_tools.dynamic_ai_base_linger.remove(&uid);

        let mut best: Option<(i64, u64, i32, i32, (u16, u16))> = None;
        for h in hostiles {
            if h.is_airborne {
                continue;
            }
            if is_naval && !h.is_naval && h.category != EntityCategory::Structure {
                continue;
            }
            let bx = h.rx.div_euclid(4);
            let by = h.ry.div_euclid(4);
            let neighbors = buckets.get(&(bx, by)).copied().unwrap_or(0);
            let capital_bonus = if h.is_naval && (h.cost >= 1000 || h.strength >= 500) {
                1_500
            } else {
                0
            };
            let dx = i64::from(h.rx - i32::from(ux));
            let dy = i64::from(h.ry - i32::from(uy));
            let score = i64::from(h.cost) * 2
                + i64::from(h.strength)
                + capital_bonus
                + neighbors * 600
                - (dx * dx + dy * dy) * 32;
            if best.is_none_or(|(bs, _, _, _, _)| score > bs) {
                best = Some((
                    score,
                    h.id,
                    h.x_lep,
                    h.y_lep,
                    (h.rx.max(0) as u16, h.ry.max(0) as u16),
                ));
            }
        }

        let Some((_, target_id, tx_lep, ty_lep, tcell)) = best else {
            return;
        };
        let dxl = i64::from(tx_lep) - i64::from(x_lep);
        let dyl = i64::from(ty_lep) - i64::from(y_lep);
        let close_in = dxl * dxl + dyl * dyl
            <= KAMIKAZE_DETONATE_RANGE_LEPTONS * KAMIKAZE_DETONATE_RANGE_LEPTONS;

        let mut effects = FrameEffects::empty();
        if close_in {
            if fires_on_deploy {
                let already_unloading = self
                    .substrate
                    .entities
                    .get(uid)
                    .is_some_and(|e| pending_or_current_mission(e) == Some(MissionType::Unload));
                if !already_unloading
                    && !crate::sim::deploy::issue_order(self, uid, rules, &mut effects)
                {
                    let _ = self.apply_megamission_command(
                        uid,
                        MissionType::Unload,
                        None,
                        None,
                        MegaMissionTarget::Null,
                        rules,
                        &mut effects,
                    );
                }
            } else {
                let _ = self.apply_megamission_command(
                    uid,
                    MissionType::Attack,
                    Some(TargetKind::Entity(target_id)),
                    None,
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
            }
        } else {
            let rush_cell = if is_naval {
                self.trainer_naval_water_cell_near(uid, (ux, uy), tcell, 4)
                    .unwrap_or(tcell)
            } else {
                tcell
            };
            let _ = self.apply_megamission_command(
                uid,
                MissionType::Move,
                None,
                Some(TargetKind::Cell(rush_cell.0, rush_cell.1)),
                MegaMissionTarget::Null,
                rules,
                &mut effects,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn micro_frontline_defense_anchor_escort(
        &mut self,
        ai_house: InternedId,
        preset: &'static AiDoctrinePreset,
        forward_anchor: (u16, u16),
        owned_units: &[(u64, InternedId, EntityCategory)],
        hostiles: &[HostileSnapshot],
        rules: &RuleSet,
    ) {
        let ax = i32::from(forward_anchor.0);
        let ay = i32::from(forward_anchor.1);
        let enemy_aim = self
            .general_ai_objective_cell(ai_house, rules)
            .unwrap_or(forward_anchor);
        let step_x = (i32::from(enemy_aim.0) - ax).signum();
        let step_y = (i32::from(enemy_aim.1) - ay).signum();
        let stage_base_x = ax + step_x * 3;
        let stage_base_y = ay + step_y * 3;

        // Check if any hostile ground/naval enemy is within 12 cells of `forward_anchor`.
        let mut threat_near_anchor: Option<(i32, (u16, u16))> = None;
        for h in hostiles {
            if h.is_airborne {
                continue;
            }
            let d2 = (h.rx - ax) * (h.rx - ax) + (h.ry - ay) * (h.ry - ay);
            if d2 <= 12 * 12 && threat_near_anchor.is_none_or(|(b, _)| d2 < b) {
                threat_near_anchor = Some((d2, (h.rx.max(0) as u16, h.ry.max(0) as u16)));
            }
        }

        for &(uid, _, cat) in owned_units {
            if cat != EntityCategory::Unit
                || self.is_general_ai_special_controlled_unit_with_preset(uid, Some(preset))
            {
                continue;
            }
            let Some((ux, uy, mission_opt, is_ground_combat)) =
                self.substrate.entities.get(uid).and_then(|e| {
                    if e.is_harvester(self.substrate.miners.get(uid)) {
                        return None;
                    }
                    let obj = self.interner.object_type(e.type_ref(), rules)?;
                    let combat = !obj.naval
                        && !obj.harvester
                        && !crate::sim::ai_doctrine::is_flying_unit(obj)
                        && !rules
                            .general
                            .base_unit_types
                            .iter()
                            .any(|bu| obj.id.eq_ignore_ascii_case(bu));
                    Some((
                        i32::from(e.position.rx()),
                        i32::from(e.position.ry()),
                        pending_or_current_mission(e),
                        combat,
                    ))
                })
            else {
                continue;
            };
            if !is_ground_combat
                || !matches!(mission_opt, Some(MissionType::Guard | MissionType::AreaGuard))
            {
                continue;
            }

            let mut effects = FrameEffects::empty();
            if let Some((_, threat_cell)) = threat_near_anchor {
                self.detach_dynamic_ai_member(uid);
                let _ = self.apply_megamission_command(
                    uid,
                    MissionType::AttackMove,
                    None,
                    Some(TargetKind::Cell(threat_cell.0, threat_cell.1)),
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
            } else {
                let d2 = (ux - stage_base_x) * (ux - stage_base_x)
                    + (uy - stage_base_y) * (uy - stage_base_y);
                if d2 > 7 * 7 {
                    let spread_idx = (uid as usize) % STAGING_OFFSETS_3X3.len();
                    let (ox, oy) = STAGING_OFFSETS_3X3[spread_idx];
                    let map_w = i32::from(self.session.map_width()).max(8);
                    let map_h = i32::from(self.session.map_height()).max(8);
                    let tx = (stage_base_x + ox * 2).clamp(2, map_w - 3) as u16;
                    let ty = (stage_base_y + oy * 2).clamp(2, map_h - 3) as u16;
                    self.detach_dynamic_ai_member(uid);
                    let _ = self.apply_megamission_command(
                        uid,
                        MissionType::AttackMove,
                        None,
                        Some(TargetKind::Cell(tx, ty)),
                        MegaMissionTarget::Null,
                        rules,
                        &mut effects,
                    );
                }
            }
        }
    }

    // =========================================================================
    // Feature 1C: `Burst1000` (`11x`) >= 20 Assembled Units Forced Wave Push
    // =========================================================================

    pub(crate) fn tick_burst1000_twenty_unit_wave_push(
        &mut self,
        dynamic_houses: &[InternedId],
        rules: &RuleSet,
    ) {
        if dynamic_houses.is_empty()
            || self.debug_tools.ai_doctrine.prod_speed != AiProdSpeed::Burst1000
        {
            return;
        }
        let default_mid = (
            i32::from(self.session.map_width() / 2),
            i32::from(self.session.map_height() / 2),
        );
        let mut base_anchors: BTreeMap<InternedId, (i32, i32)> = BTreeMap::new();
        let mut need_struct_anchor: BTreeSet<InternedId> = BTreeSet::new();
        for &ai_house in dynamic_houses {
            if let Some((x, y)) = self.houses.get(&ai_house).and_then(|h| h.base_center()) {
                base_anchors.insert(ai_house, (i32::from(x as u16), i32::from(y as u16)));
            } else {
                need_struct_anchor.insert(ai_house);
            }
        }
        if !need_struct_anchor.is_empty() {
            for e in self.substrate.entities.values() {
                if need_struct_anchor.is_empty() {
                    break;
                }
                let eo = e.owner();
                if need_struct_anchor.contains(&eo)
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && e.category() == EntityCategory::Structure
                {
                    base_anchors.insert(eo, (i32::from(e.position.rx()), i32::from(e.position.ry())));
                    need_struct_anchor.remove(&eo);
                }
            }
            for ai_house in need_struct_anchor {
                base_anchors.insert(ai_house, default_mid);
            }
        }

        // Single O(N) scan across all entities, grouping waiting units per dynamic house.
        let mut assembled_by_house: BTreeMap<InternedId, Vec<u64>> = BTreeMap::new();
        for e in self.substrate.entities.values() {
            let eo = e.owner();
            let Some(&(bx, by)) = base_anchors.get(&eo) else {
                continue;
            };
            let uid = e.stable_id();
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.is_warped_out()
                || e.is_warping_in()
                || e.passenger_role().is_inside_transport()
                || !matches!(e.category(), EntityCategory::Unit | EntityCategory::Infantry)
                || e.is_harvester(self.substrate.miners.get(uid))
                || self.is_chrono_staged_unit(uid)
                || self.debug_tools.general_ai.active_airdrops.contains_key(&uid)
                || self.debug_tools.marshal_events.active_ferries.contains_key(&uid)
                || self.debug_tools.strategic_airdrop.active_planes.contains_key(&uid)
                || self.debug_tools.script_leases.leases.contains_key(&uid)
                || self.debug_tools.general_ai.shield_hunter_state.contains_key(&uid)
                || self.debug_tools.general_ai.forward_assault_units.contains_key(&uid)
            {
                continue;
            }
            let Some(obj) = self.interner.object_type(e.type_ref(), rules) else {
                continue;
            };
            if obj.harvester
                || obj.resource_gatherer
                || rules
                    .general
                    .base_unit_types
                    .iter()
                    .any(|bu| obj.id.eq_ignore_ascii_case(bu))
            {
                continue;
            }
            let (can_aa, can_ag) = super::unit_weapon_aa_ag(&self.interner, e, rules);
            if !can_aa && !can_ag && obj.spawns.is_none() {
                continue;
            }
            let mission_opt = pending_or_current_mission(e);
            let ux = i32::from(e.position.rx());
            let uy = i32::from(e.position.ry());
            let near_base = (ux - bx) * (ux - bx) + (uy - by) * (uy - by) <= 26 * 26;
            let waiting = matches!(
                mission_opt,
                Some(MissionType::Guard | MissionType::AreaGuard)
            ) || (near_base
                && matches!(
                    mission_opt,
                    None | Some(MissionType::Sleep | MissionType::Stop)
                ));
            if waiting {
                assembled_by_house.entry(eo).or_default().push(uid);
            }
        }

        for &ai_house in dynamic_houses {
            if let Some(assembled) = assembled_by_house.remove(&ai_house)
                && assembled.len() >= BURST1000_FORCED_WAVE_THRESHOLD
            {
                let push_target =
                    self.trainer_resolve_frontline_push_target_for_house(ai_house, rules);
                for uid in assembled {
                    self.detach_dynamic_ai_member(uid);
                    self.debug_tools.dynamic_ai_base_linger.remove(&uid);
                    self.trainer_issue_frontline_push_order_with_target(uid, &push_target, rules);
                }
            }
        }
    }

    // =========================================================================
    // Shared Spawning, Cargo Ejection, & Snapshot Helpers
    // =========================================================================

    pub(super) fn count_dynamic_ai_mobile_combat_units(
        &self,
        dynamic_houses: &[InternedId],
        rules: &RuleSet,
    ) -> usize {
        let set: BTreeSet<InternedId> = dynamic_houses.iter().copied().collect();
        let mut count = 0usize;
        for e in self.substrate.entities.values() {
            if !set.contains(&e.owner())
                || !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || !matches!(
                    e.category(),
                    EntityCategory::Unit | EntityCategory::Infantry | EntityCategory::Aircraft
                )
                || e.is_harvester(self.substrate.miners.get(e.stable_id()))
            {
                continue;
            }
            if let Some(obj) = self.interner.object_type(e.type_ref(), rules)
                && !obj.harvester
                && !rules
                    .general
                    .base_unit_types
                    .iter()
                    .any(|bu| obj.id.eq_ignore_ascii_case(bu))
            {
                count += 1;
            }
        }
        count
    }

    pub(super) fn spawn_single_unit_near(
        &mut self,
        ai_house: InternedId,
        type_id: &str,
        near_cell: (u16, u16),
        rules: &RuleSet,
    ) -> Option<u64> {
        let cat = rules.object(type_id).map(|o| EntityCategory::from(o.category));
        let before: BTreeSet<u64> = if let Some(c) = cat {
            self.substrate
                .entities
                .owned_ids(ai_house, c)
                .iter()
                .copied()
                .collect()
        } else {
            BTreeSet::new()
        };
        if self
            .spawn_skirmish_units(ai_house, type_id, 1, Some(near_cell), rules)
            .is_ok()
            && let Some(c) = cat
            && let Some(&uid) = self.substrate.entities.owned_ids(ai_house, c).iter().find(|&&id| {
                !before.contains(&id)
                    && self.substrate.entities.get(id).is_some_and(|e| {
                        e.lifecycle.object_alive() && !e.lifecycle.in_limbo()
                    })
            })
        {
            return Some(uid);
        }
        self.spawn_unit_exact_or_near(ai_house, type_id, near_cell, rules)
    }

    fn spawn_unit_exact_or_near(
        &mut self,
        ai_house: InternedId,
        type_id: &str,
        desired_cell: (u16, u16),
        rules: &RuleSet,
    ) -> Option<u64> {
        let obj = rules.object(type_id)?;
        let (map_w, map_h) = self
            .map
            .resolved_terrain
            .as_ref()
            .map(|t| (t.width(), t.height()))
            .unwrap_or((self.session.map_width().max(32), self.session.map_height().max(32)));
        for r in 0..=8_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let (Ok(ux), Ok(uy)) = (
                        u16::try_from(i32::from(desired_cell.0) + dx),
                        u16::try_from(i32::from(desired_cell.1) + dy),
                    ) else {
                        continue;
                    };
                    if ux < 1
                        || uy < 1
                        || ux >= map_w.saturating_sub(1)
                        || uy >= map_h.saturating_sub(1)
                    {
                        continue;
                    }
                    if obj.naval {
                        if !self.cell_is_pure_water_passable(ux, uy) {
                            continue;
                        }
                    } else if obj.category != ObjectCategory::Aircraft
                        && !crate::sim::ai_doctrine::is_flying_unit(obj)
                        && !self.cell_is_ground_vehicle_passable(ux, uy, rules)
                    {
                        continue;
                    }
                    if !self
                        .substrate
                        .occupancy
                        .is_empty_on_layer(ux, uy, MovementLayer::Ground)
                    {
                        continue;
                    }
                    let z = self
                        .map
                        .resolved_terrain
                        .as_ref()
                        .and_then(|t| t.cell_level(ux, uy))
                        .unwrap_or(0);
                    if let Some(uid) =
                        self.spawn_object_at_height(type_id, ai_house, ux, uy, 0, z, rules)
                    {
                        return Some(uid);
                    }
                }
            }
        }
        None
    }

    /// Eject all cargo passengers from `carrier_id` onto passable cells around `carrier_id`,
    /// ensuring every released passenger belongs to `ai_house` (as `Abductor.ChangeOwner=yes`).
    pub(super) fn eject_all_cargo_passengers_around(
        &mut self,
        carrier_id: u64,
        ai_house: InternedId,
        rules: &RuleSet,
    ) -> Vec<u64> {
        self.eject_all_cargo_passengers_near(carrier_id, ai_house, None, rules)
    }

    pub(super) fn eject_all_cargo_passengers_near(
        &mut self,
        carrier_id: u64,
        ai_house: InternedId,
        preferred_center: Option<(u16, u16)>,
        rules: &RuleSet,
    ) -> Vec<u64> {
        let Some((cx, cy, fallback_z)) = self.substrate.entities.get(carrier_id).map(|e| {
            (
                i32::from(e.position.rx()),
                i32::from(e.position.ry()),
                e.position.z(),
            )
        }) else {
            return Vec::new();
        };
        let count = self
            .substrate
            .entities
            .get(carrier_id)
            .map_or(0, |e| e.passenger_role().passenger_count());
        let mut released: Vec<u64> = Vec::new();
        let mut effects = FrameEffects::empty();
        let mut centers: Vec<(i32, i32)> = Vec::with_capacity(2);
        if let Some((px, py)) = preferred_center {
            centers.push((i32::from(px), i32::from(py)));
        }
        if centers.first().copied() != Some((cx, cy)) {
            centers.push((cx, cy));
        }

        for _ in 0..count {
            let mut placed_id: Option<u64> = None;
            let res = depart_cargo_head(
                self,
                rules,
                carrier_id,
                DepartureRoute::Vehicle,
                |sim, pax_id, eff| {
                    let Some((pax_cat, pax_owner, pax_naval)) =
                        sim.substrate.entities.get(pax_id).and_then(|p| {
                            let o = sim.interner.object_type(p.type_ref(), rules)?;
                            Some((p.category(), p.owner(), o.naval))
                        })
                    else {
                        return Err(DepartureFailure::MissingPassenger);
                    };
                    let mut chosen = None;
                    'scan: for &(scx, scy) in &centers {
                        for r in 0..=8_i32 {
                            for dy in -r..=r {
                                for dx in -r..=r {
                                    if dx.abs().max(dy.abs()) != r { continue; }
                                    let (Ok(ux), Ok(uy)) = (u16::try_from(scx + dx), u16::try_from(scy + dy)) else { continue; };
                                    let ok_tile = if pax_naval {
                                        sim.cell_is_pure_water_passable(ux, uy)
                                    } else if pax_cat == EntityCategory::Infantry {
                                        sim.cell_is_ground_vehicle_passable(ux, uy, rules)
                                            || sim.trainer_cell_open_for_ground_unit(ux, uy, SpeedType::Foot, MovementZone::Infantry, rules, &[])
                                    } else {
                                        sim.cell_is_ground_vehicle_passable(ux, uy, rules)
                                    };
                                    if !ok_tile { continue; }
                                    if pax_cat == EntityCategory::Infantry {
                                        if let Some((spot, _)) = crate::sim::movement::bump_crush::pick_infantry_sublocation(
                                            sim.map.resolved_terrain.as_ref(), &sim.substrate.raw_cell_occupation,
                                            &sim.substrate.occupancy, &sim.substrate.entities, rules, &sim.interner,
                                            &mut sim.scenario_rng, crate::sim::components::DriveCoord::cell(ux, uy, 0),
                                        ) {
                                            chosen = Some(((ux, uy), Some(spot)));
                                            break 'scan;
                                        }
                                        if sim.substrate.occupancy.is_empty_on_layer(ux, uy, MovementLayer::Ground) {
                                            chosen = Some(((ux, uy), None));
                                            break 'scan;
                                        }
                                    } else if sim.substrate.occupancy.is_empty_on_layer(ux, uy, MovementLayer::Ground) {
                                        chosen = Some(((ux, uy), None));
                                        break 'scan;
                                    }
                                }
                            }
                        }
                    }
                    let Some((exit_cell, inf_spot)) = chosen else {
                        return Err(DepartureFailure::Placement);
                    };
                    if let Some(spot) = inf_spot {
                        if let Some(p) = sim.substrate.entities.get_mut(pax_id) {
                            p.seldom.sub_cell.hold(spot);
                            if let Some(loco) = p.locomotor.as_mut() {
                                loco.store_ground_layer(false);
                            }
                        }
                    } else if pax_cat != EntityCategory::Infantry
                        && let Some(p) = sim.substrate.entities.get_mut(pax_id)
                    {
                        p.seldom.sub_cell.release();
                        if let Some(loco) = p.locomotor.as_mut() {
                            loco.store_ground_layer(false);
                        }
                    }

                    let z = sim
                        .map
                        .resolved_terrain
                        .as_ref()
                        .and_then(|t| t.cell_level(exit_cell.0, exit_cell.1))
                        .unwrap_or(fallback_z);
                    let pos = exit_cell_position(
                        &sim.substrate.entities,
                        pax_id,
                        exit_cell.0,
                        exit_cell.1,
                        z,
                    );
                    let req = release_unloading_passenger(
                        &mut sim.substrate.entities,
                        carrier_id,
                        pax_id,
                        pos,
                        PlacementEvidence::MarkSucceeded,
                    );
                    let out = sim.try_reveal_entity_with_context(
                        pax_id,
                        req,
                        UninitContext::new(rules).with_effects(eff),
                    );
                    DepartureFailure::from_ground_reveal(out)?;
                    if pax_owner != ai_house {
                        sim.change_owner_with_rules(pax_id, ai_house, rules, None, eff);
                    }
                    if let Some(p) = sim.substrate.entities.get_mut(pax_id) {
                        p.passenger_role_mut().clear_transporter();
                    }
                    placed_id = Some(pax_id);
                    Ok(())
                },
                &mut effects,
            );
            if res.is_ok()
                && let Some(pid) = placed_id
            {
                released.push(pid);
            } else {
                break;
            }
        }
        self.apply_call_follow_ups(rules, &mut effects);
        released
    }

    pub(super) fn collect_hostile_snapshots_for_house(
        &self,
        ai_house: InternedId,
        rules: &RuleSet,
    ) -> Vec<HostileSnapshot> {
        let is_helper = self.debug_tools.helper_ai_houses.contains(&ai_house);
        let terrain_ref = self.map.resolved_terrain.as_ref();
        let frame = self.session.binary_frame();
        let mut out = Vec::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || (is_helper
                    && self
                        .debug_tools
                        .protected_entity_ids
                        .contains(&e.stable_id()))
                || e.cloak().is_some_and(|c| c.is_fully_cloaked())
            {
                continue;
            }
            let eo = e.owner();
            if eo == ai_house || self.house_alliances.is_allied(&self.interner, ai_house, eo) {
                continue;
            }
            let eo_name = self.interner.resolve(eo);
            if matches!(eo_name, "Neutral" | "Civilian" | "Passive" | "Special")
                || !self.houses.contains_key(&eo)
                || self
                    .houses
                    .get(&eo)
                    .is_some_and(|h| h.is_defeated())
                || self.house_is_passive_or_parent(eo, rules)
            {
                continue;
            }
            let Some(obj) = self.interner.object_type(e.type_ref(), rules) else {
                continue;
            };
            if obj.bridge_repair_hut
                || obj.immune
                || !obj.legal_target
                || obj.wall
                || obj.invisible_in_game
                || obj.insignificant
            {
                continue;
            }
            let fh = crate::sim::movement::air_movement::current_fly_height(e, terrain_ref);
            let is_airborne = crate::sim::air_interception::is_airborne_enemy_type(obj, fh);
            let (xl, yl) = entity_world_xy_leptons(e);
            let is_struct = e.category() == EntityCategory::Structure;
            let is_tech_lab = is_struct
                && (rules
                    .build_tech_types
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(&obj.id))
                    || (!obj.is_base_defense
                        && obj.factory_type().is_none()
                        && obj.super_weapon.is_none()
                        && obj.super_weapon2.is_none()
                        && obj.tech_level >= 8
                        && obj.cost >= 1200));
            out.push(HostileSnapshot {
                id: e.stable_id(),
                owner: eo,
                rx: i32::from(e.position.rx()),
                ry: i32::from(e.position.ry()),
                x_lep: xl,
                y_lep: yl,
                category: e.category(),
                is_airborne,
                is_naval: obj.naval,
                cost: obj.cost,
                strength: obj.strength,
                tech_level: obj.tech_level,
                build_limit: obj.build_limit,
                is_conyard: is_struct && obj.construction_yard,
                is_tech_lab,
                is_superweapon: is_struct
                    && (obj.super_weapon.is_some() || obj.super_weapon2.is_some()),
                is_factory: is_struct && obj.factory_type().is_some(),
                is_base_defense: is_struct && obj.is_base_defense,
                is_invulnerable: is_invulnerable(e.invulnerability.as_ref(), frame),
                armor_id: obj.armor_id(),
                temporal_immune: obj.immune
                    || !obj.warpable
                    || e.module_immune(
                        crate::sim::ext_modules::modifiers::Immunity::Chrono,
                        !obj.warpable,
                    ),
            });
        }
        out
    }

    /// Pick an open passable factory rally cell `2..=6` cells forward of `fwd` (`frontline_defense_anchor_types`)
    /// so freshly produced armor stages right alongside the AI's forward-most pushing defense tower.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn find_rally_cell_near_forward_anchor(
        &self,
        ai_house: InternedId,
        fwd: (u16, u16),
        slot_idx: usize,
        speed_type: SpeedType,
        movement_zone: MovementZone,
        rules: &RuleSet,
        reserved: &[(u16, u16)],
    ) -> Option<(u16, u16)> {
        let aim = self.general_ai_objective_cell(ai_house, rules).unwrap_or(fwd);
        let fx = i32::from(fwd.0);
        let fy = i32::from(fwd.1);
        let step_x = (i32::from(aim.0) - fx).signum();
        let step_y = (i32::from(aim.1) - fy).signum();
        let center_x = fx + step_x * 3;
        let center_y = fy + step_y * 3;
        for r in 0..=4_i32 {
            let mut ring: Vec<(i32, i32)> = Vec::new();
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) == r {
                        ring.push((center_x + dx, center_y + dy));
                    }
                }
            }
            if ring.is_empty() {
                continue;
            }
            for k in 0..ring.len() {
                let (cx, cy) = ring[(slot_idx + k) % ring.len()];
                let cheb_from_fwd = (cx - fx).abs().max((cy - fy).abs());
                if !(2..=6).contains(&cheb_from_fwd) {
                    continue;
                }
                if (step_x != 0 || step_y != 0)
                    && (cx - fx) * step_x + (cy - fy) * step_y <= 0
                {
                    continue;
                }
                if let (Ok(rx), Ok(ry)) = (u16::try_from(cx), u16::try_from(cy))
                    && self.trainer_cell_open_for_ground_unit(
                        rx,
                        ry,
                        speed_type,
                        movement_zone,
                        rules,
                        reserved,
                    )
                {
                    return Some((rx, ry));
                }
            }
        }
        None
    }
}

#[cfg(all(test, tests_sim_c_g))]
#[path = "cheats_general_ai_tests.rs"]
mod tests;
