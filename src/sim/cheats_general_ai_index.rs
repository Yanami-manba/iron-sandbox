// Modified for IronSandbox (2026-12-19) — GPLv3-only
//! Single-pass per-tick shared entity index, deterministic large-army staggering,
//! and `forward_assault_units` autonomous frontline push for offline General AI.
//!
//! Strictly offline-gated (`DebugSessionContext::Offline` and non-lockstep),
//! deterministic (`BTreeMap`/`BTreeSet` + integer math only), and 100% generic.

use std::collections::{BTreeMap, BTreeSet};

use crate::map::entities::EntityCategory;
use crate::rules::armor::ArmorId;
use crate::rules::object_type::FactoryType;
use crate::rules::ruleset::RuleSet;
use crate::sim::ai_doctrine::{
    AiAirdropReinforcement, AiDoctrinePreset, AiPeriodicSpawn, AiPresetExt, AiProdSpeed,
    AiTransportPayload,
};
use crate::sim::combat::TargetKind;
use crate::sim::command::MegaMissionTarget;
use crate::sim::intern::InternedId;
use crate::sim::mission::MissionType;
use crate::sim::superweapon::invulnerability::is_invulnerable;
use crate::sim::world::{FrameEffects, Simulation};

use super::cheats_chrono_defense_push::has_frontline_anchor_behavior;
use super::{
    BURST1000_FORCED_WAVE_THRESHOLD, HostileSnapshot, MICRO_FULL_SCAN_INTERVAL_FRAMES,
    entity_world_xy_leptons, pending_or_current_mission,
};

/// Frame stride between idle-push sweeps for `forward_assault_units`.
pub(super) const FORWARD_ASSAULT_PUSH_INTERVAL_FRAMES: u32 = 30;
/// Frame stride between refreshes of the tracked fast-micro unit cache on large armies.
pub(super) const FAST_MICRO_CACHE_REFRESH_FRAMES: u32 = 10;

/// Lightweight structure record captured during the single-pass per-tick scan.
#[derive(Clone, Copy)]
pub(super) struct StructureSnapshot {
    pub(super) id: u64,
    pub(super) type_ref: InternedId,
    pub(super) rx: u16,
    pub(super) ry: u16,
}

/// Flags describing which slices [`Simulation::build_general_ai_tick_index`] should populate.
#[derive(Default)]
pub(super) struct GeneralAiIndexRequest {
    pub(super) collect_structures: bool,
    pub(super) collect_combat_counts: bool,
    pub(super) payload_houses: BTreeMap<InternedId, &'static AiPresetExt>,
    pub(super) micro_houses: BTreeMap<InternedId, (&'static AiPresetExt, bool)>,
    pub(super) collect_combatants: bool,
    pub(super) collect_fast_micro_cache: bool,
    pub(super) burst1000_base_anchors: BTreeMap<InternedId, Option<(i32, i32)>>,
}

impl GeneralAiIndexRequest {
    pub(super) fn needs_scan(&self) -> bool {
        self.collect_structures
            || self.collect_combat_counts
            || !self.payload_houses.is_empty()
            || !self.micro_houses.is_empty()
            || self.collect_combatants
            || self.collect_fast_micro_cache
            || !self.burst1000_base_anchors.is_empty()
    }
}

/// Shared single-pass entity index reused across all due General AI subsystems within a tick.
#[derive(Default)]
pub(super) struct GeneralAiTickIndex {
    pub(super) house_mobile_units: BTreeMap<InternedId, usize>,
    pub(super) house_combat_counts: BTreeMap<InternedId, usize>,
    pub(super) house_structures: BTreeMap<InternedId, Vec<StructureSnapshot>>,
    pub(super) payload_transports: BTreeMap<InternedId, Vec<(u64, &'static AiTransportPayload)>>,
    pub(super) micro_owned: BTreeMap<InternedId, Vec<(u64, InternedId, EntityCategory)>>,
    pub(super) fast_micro_units: BTreeMap<InternedId, Vec<(u64, InternedId, EntityCategory)>>,
    pub(super) all_combatants: Vec<HostileSnapshot>,
    pub(super) burst1000_candidates: BTreeMap<InternedId, Vec<(u64, i32, i32, bool)>>,
}

/// Deterministic per-house micro full-scan interval scaled by house army size.
/// Small/normal armies (`<= 200` units) preserve the exact baseline `10`-frame cadence.
pub(super) fn dynamic_micro_full_scan_interval(house_units: usize) -> u32 {
    if house_units > 500 {
        35
    } else if house_units > 200 {
        20
    } else {
        MICRO_FULL_SCAN_INTERVAL_FRAMES
    }
}

/// Deterministic `Burst1000` forced-wave scan interval scaled by largest dynamic house army size.
/// Small/normal armies (`<= 200` units) preserve the exact every-frame cadence.
pub(super) fn dynamic_burst1000_scan_interval(max_house_units: usize) -> u32 {
    if max_house_units > 500 {
        24
    } else if max_house_units > 200 {
        12
    } else {
        1
    }
}

impl Simulation {
    /// Register a landed/unloaded/teleported forward-drop unit so `vera_commander` never
    /// pulls it back toward `state.rally` and `tick_forward_assault_units` keeps pushing it
    /// into local enemy targets (or active player attack beacons).
    pub(in crate::sim::cheats) fn enlist_forward_assault_unit(
        &mut self,
        uid: u64,
        owner: InternedId,
        fallback_cell: (u16, u16),
    ) {
        if self.substrate.entities.get(uid).is_some_and(|e| {
            e.owner() == owner
                && e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && !e.death.is_dying()
        }) {
            self.debug_tools
                .general_ai
                .forward_assault_units
                .insert(uid, (owner, fallback_cell));
        }
    }

    /// Build a single-pass shared entity index for all due offline General AI subsystems.
    pub(super) fn build_general_ai_tick_index(
        &self,
        dynamic_presets: &[(InternedId, Option<&'static AiDoctrinePreset>)],
        req: &GeneralAiIndexRequest,
        frame: u32,
        rules: &RuleSet,
    ) -> GeneralAiTickIndex {
        let mut idx = GeneralAiTickIndex::default();
        if !req.needs_scan() {
            return idx;
        }
        let dynamic_set: BTreeMap<InternedId, Option<&'static AiPresetExt>> = dynamic_presets
            .iter()
            .map(|&(h, p)| (h, p.map(|pr| pr.ext)))
            .collect();
        let collect_burst = !req.burst1000_base_anchors.is_empty();
        let need_payloads = !req.payload_houses.is_empty();
        let need_micro = !req.micro_houses.is_empty();
        let terrain_ref = self.map.resolved_terrain.as_ref();

        let mut valid_combatant_owner_cache: BTreeMap<InternedId, bool> = BTreeMap::new();
        let mut fast_micro_match_cache: BTreeMap<(usize, InternedId), bool> = BTreeMap::new();
        let mut full_micro_match_cache: BTreeMap<(usize, InternedId), bool> = BTreeMap::new();
        let mut spawner_child_cache: BTreeMap<InternedId, bool> = BTreeMap::new();
        let mut base_unit_cache: BTreeMap<InternedId, bool> = BTreeMap::new();
        let mut burst_armed_cache: BTreeMap<InternedId, bool> = BTreeMap::new();
        let mut combatant_meta_cache: BTreeMap<
            InternedId,
            (bool, bool, bool, bool, bool, bool, bool, ArmorId, bool),
        > = BTreeMap::new();

        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            let uid = e.stable_id();
            let eo = e.owner();
            let cat = e.category();
            let type_ref = e.type_ref();

            if let Some(&ext_opt) = dynamic_set.get(&eo) {
                if cat == EntityCategory::Structure {
                    if req.collect_structures || collect_burst {
                        idx.house_structures
                            .entry(eo)
                            .or_default()
                            .push(StructureSnapshot {
                                id: uid,
                                type_ref,
                                rx: e.position.rx(),
                                ry: e.position.ry(),
                            });
                    }
                } else if matches!(
                    cat,
                    EntityCategory::Unit | EntityCategory::Infantry | EntityCategory::Aircraft
                ) {
                    *idx.house_mobile_units.entry(eo).or_default() += 1;

                    if req.collect_combat_counts
                        && !e.is_harvester(self.substrate.miners.get(uid))
                        && let Some(obj) = self.interner.object_type(type_ref, rules)
                        && !obj.harvester
                    {
                        let is_base_unit = *base_unit_cache.entry(type_ref).or_insert_with(|| {
                            rules
                                .general
                                .base_unit_types
                                .iter()
                                .any(|bu| obj.id.eq_ignore_ascii_case(bu))
                        });
                        if !is_base_unit {
                            *idx.house_combat_counts.entry(eo).or_default() += 1;
                        }
                    }

                    if need_payloads
                        && matches!(cat, EntityCategory::Unit | EntityCategory::Aircraft)
                        && let Some(&ext) = req.payload_houses.get(&eo)
                        && !self
                            .debug_tools
                            .general_ai
                            .payload_initialized_transports
                            .contains(&uid)
                        && !self.debug_tools.general_ai.active_airdrops.contains_key(&uid)
                    {
                        let type_name = self.interner.resolve(type_ref);
                        if let Some(cfg) = ext.payload_for(type_name) {
                            idx.payload_transports.entry(eo).or_default().push((uid, cfg));
                        }
                    }

                    let mobile_unstaged = !e.is_warped_out()
                        && !e.is_warping_in()
                        && !e.passenger_role().is_inside_transport()
                        && !self.is_chrono_staged_unit(uid);

                    if mobile_unstaged && (need_micro || req.collect_fast_micro_cache) {
                        let is_child = *spawner_child_cache.entry(type_ref).or_insert_with(|| {
                            self.interner.object_type(type_ref, rules).is_some_and(|o| {
                                crate::sim::commander_bridge::is_spawner_child_object(rules, o)
                            })
                        });
                        if !is_child {
                            if req.collect_fast_micro_cache
                                && let Some(ext) = ext_opt
                                && (!ext.abductor_auto_release_units.is_empty()
                                    || !ext.deploy_shield_hunters.is_empty())
                            {
                                let ext_key = ext as *const AiPresetExt as usize;
                                let fast_match = *fast_micro_match_cache
                                    .entry((ext_key, type_ref))
                                    .or_insert_with(|| {
                                        let type_name = self.interner.resolve(type_ref);
                                        ext.abductor_auto_release_units
                                            .iter()
                                            .any(|s| s.eq_ignore_ascii_case(type_name))
                                            || ext.deploy_shield_hunters.iter().any(|h| {
                                                h.attack_type.eq_ignore_ascii_case(type_name)
                                                    || h.shield_type
                                                        .eq_ignore_ascii_case(type_name)
                                            })
                                    });
                                if fast_match {
                                    idx.fast_micro_units
                                        .entry(eo)
                                        .or_default()
                                        .push((uid, type_ref, cat));
                                }
                            }

                            if need_micro && let Some(&(ext, full_scan)) = req.micro_houses.get(&eo)
                            {
                                let ext_key = ext as *const AiPresetExt as usize;
                                let include = if full_scan {
                                    if has_frontline_anchor_behavior(ext) {
                                        true
                                    } else {
                                        *full_micro_match_cache
                                            .entry((ext_key, type_ref))
                                            .or_insert_with(|| {
                                                let type_name = self.interner.resolve(type_ref);
                                                let eq = |list: &[&str]| {
                                                    list.iter()
                                                        .any(|s| s.eq_ignore_ascii_case(type_name))
                                                };
                                                eq(ext.abductor_auto_release_units)
                                                    || ext.deploy_shield_hunters.iter().any(|h| {
                                                        h.attack_type
                                                            .eq_ignore_ascii_case(type_name)
                                                            || h.shield_type
                                                                .eq_ignore_ascii_case(type_name)
                                                    })
                                                    || eq(ext.kamikaze_rush_units)
                                                    || eq(ext.decapitation_units)
                                                    || eq(ext.high_threat_only_units)
                                                    || eq(ext.building_hunter_units)
                                            })
                                    }
                                } else {
                                    *fast_micro_match_cache
                                        .entry((ext_key, type_ref))
                                        .or_insert_with(|| {
                                            let type_name = self.interner.resolve(type_ref);
                                            ext.abductor_auto_release_units
                                                .iter()
                                                .any(|s| s.eq_ignore_ascii_case(type_name))
                                                || ext.deploy_shield_hunters.iter().any(|h| {
                                                    h.attack_type.eq_ignore_ascii_case(type_name)
                                                        || h.shield_type
                                                            .eq_ignore_ascii_case(type_name)
                                                })
                                        })
                                };
                                if include {
                                    idx.micro_owned
                                        .entry(eo)
                                        .or_default()
                                        .push((uid, type_ref, cat));
                                }
                            }
                        }
                    }

                    if collect_burst
                        && mobile_unstaged
                        && matches!(cat, EntityCategory::Unit | EntityCategory::Infantry)
                        && req.burst1000_base_anchors.contains_key(&eo)
                        && !e.is_harvester(self.substrate.miners.get(uid))
                        && !self.debug_tools.general_ai.active_airdrops.contains_key(&uid)
                        && !self
                            .debug_tools
                            .marshal_events
                            .active_ferries
                            .contains_key(&uid)
                        && !self
                            .debug_tools
                            .strategic_airdrop
                            .active_planes
                            .contains_key(&uid)
                        && !self
                            .debug_tools
                            .script_leases
                            .leases
                            .contains_key(&uid)
                        && !self
                            .debug_tools
                            .general_ai
                            .shield_hunter_state
                            .contains_key(&uid)
                        && !self
                            .debug_tools
                            .general_ai
                            .forward_assault_units
                            .contains_key(&uid)
                    {
                        let mission_opt = pending_or_current_mission(e);
                        let guard_wait =
                            matches!(mission_opt, Some(MissionType::Guard | MissionType::AreaGuard));
                        let idle_wait = matches!(
                            mission_opt,
                            None | Some(MissionType::Sleep | MissionType::Stop)
                        );
                        if guard_wait || idle_wait {
                            let eligible =
                                *burst_armed_cache.entry(type_ref).or_insert_with(|| {
                                    let Some(obj) = self.interner.object_type(type_ref, rules)
                                    else {
                                        return false;
                                    };
                                    if obj.harvester
                                        || obj.resource_gatherer
                                        || rules
                                            .general
                                            .base_unit_types
                                            .iter()
                                            .any(|bu| obj.id.eq_ignore_ascii_case(bu))
                                    {
                                        return false;
                                    }
                                    let (can_aa, can_ag) =
                                        super::super::unit_weapon_aa_ag(&self.interner, e, rules);
                                    can_aa || can_ag || obj.spawns.is_some()
                                });
                            if eligible {
                                idx.burst1000_candidates.entry(eo).or_default().push((
                                    uid,
                                    i32::from(e.position.rx()),
                                    i32::from(e.position.ry()),
                                    guard_wait,
                                ));
                            }
                        }
                    }
                }
            }

            if req.collect_combatants && !e.cloak().is_some_and(|c| c.is_fully_cloaked()) {
                let owner_valid = *valid_combatant_owner_cache.entry(eo).or_insert_with(|| {
                    let eo_name = self.interner.resolve(eo);
                    !matches!(eo_name, "Neutral" | "Civilian" | "Passive" | "Special")
                        && self.houses.get(&eo).is_some_and(|h| !h.is_defeated())
                        && !self.house_is_passive_or_parent(eo, rules)
                });
                if owner_valid
                    && let Some(obj) = self.interner.object_type(type_ref, rules)
                    && !(obj.bridge_repair_hut
                        || obj.immune
                        || !obj.legal_target
                        || obj.wall
                        || obj.invisible_in_game
                        || obj.insignificant)
                {
                    let fh =
                        crate::sim::movement::air_movement::current_fly_height(e, terrain_ref);
                    let is_airborne =
                        crate::sim::air_interception::is_airborne_enemy_type(obj, fh);
                    let (xl, yl) = entity_world_xy_leptons(e);
                    let is_struct = cat == EntityCategory::Structure;
                    let (
                        is_naval,
                        is_conyard,
                        is_tech_lab,
                        is_superweapon,
                        is_factory,
                        is_base_defense,
                        type_temporal_immune,
                        armor_id,
                        warpable,
                    ) = *combatant_meta_cache.entry(type_ref).or_insert_with(|| {
                        let tech_lab = is_struct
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
                        (
                            obj.naval,
                            is_struct && obj.construction_yard,
                            tech_lab,
                            is_struct
                                && (obj.super_weapon.is_some() || obj.super_weapon2.is_some()),
                            is_struct && obj.factory_type().is_some(),
                            is_struct && obj.is_base_defense,
                            obj.immune || !obj.warpable,
                            obj.armor_id(),
                            obj.warpable,
                        )
                    });
                    let temporal_immune = type_temporal_immune
                        || e.module_immune(
                            crate::sim::ext_modules::modifiers::Immunity::Chrono,
                            !warpable,
                        );
                    idx.all_combatants.push(HostileSnapshot {
                        id: uid,
                        owner: eo,
                        rx: i32::from(e.position.rx()),
                        ry: i32::from(e.position.ry()),
                        x_lep: xl,
                        y_lep: yl,
                        category: cat,
                        is_airborne,
                        is_naval,
                        cost: obj.cost,
                        strength: obj.strength,
                        tech_level: obj.tech_level,
                        build_limit: obj.build_limit,
                        is_conyard,
                        is_tech_lab,
                        is_superweapon,
                        is_factory,
                        is_base_defense,
                        is_invulnerable: is_invulnerable(e.invulnerability.as_ref(), frame),
                        armor_id,
                        temporal_immune,
                    });
                }
            }
        }
        idx
    }

    /// Resolve a live airdrop anchor from the shared per-tick structure slice (O(S) instead of O(N)).
    pub(super) fn find_live_airdrop_anchor_from_index(
        &self,
        index: &GeneralAiTickIndex,
        ai_house: InternedId,
        rule: &AiAirdropReinforcement,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let structs = index.house_structures.get(&ai_house)?;
        for s in structs {
            let Some(obj) = self.interner.object_type(s.type_ref, rules) else {
                continue;
            };
            let matches = if rule.anchor_buildings.is_empty() {
                obj.factory_type() == Some(FactoryType::AircraftType)
            } else {
                rule.anchor_buildings
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&obj.id))
            };
            if matches {
                return Some((s.rx, s.ry));
            }
        }
        None
    }

    /// Resolve a live periodic-spawn anchor from the shared per-tick structure slice.
    pub(super) fn find_live_periodic_spawn_anchor_from_index(
        &self,
        index: &GeneralAiTickIndex,
        ai_house: InternedId,
        rule: &AiPeriodicSpawn,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let structs = index.house_structures.get(&ai_house)?;
        let mut fallback: Option<(u16, u16)> = None;
        for s in structs {
            let Some(obj) = self.interner.object_type(s.type_ref, rules) else {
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
            let pos = (s.rx, s.ry);
            if !rule.is_naval_staging || obj.naval {
                return Some(pos);
            }
            if fallback.is_none() {
                fallback = Some(pos);
            }
        }
        fallback
    }

    /// Resolve a frontline defense anchor from the shared per-tick structure slice.
    pub(super) fn dynamic_ai_forward_defense_anchor_from_index(
        &self,
        index: &GeneralAiTickIndex,
        ai_house: InternedId,
        preset: &'static AiDoctrinePreset,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        if preset
            .ext
            .chrono_defense_push
            .is_some_and(|c| c.act_as_rally_beacon)
            && let Some(cell) = self.newest_live_chrono_defense_beacon(ai_house)
        {
            return Some(cell);
        }
        let anchors = preset.ext.frontline_defense_anchor_types;
        if anchors.is_empty() {
            return None;
        }
        let aim = self.general_ai_objective_cell(ai_house, rules)?;
        let ax = i64::from(aim.0);
        let ay = i64::from(aim.1);
        let structs = index.house_structures.get(&ai_house)?;
        let mut best: Option<(i64, u64, (u16, u16))> = None;
        for s in structs {
            let type_name = self.interner.resolve(s.type_ref);
            if !anchors.iter().any(|a| a.eq_ignore_ascii_case(type_name)) {
                continue;
            }
            let dx = i64::from(s.rx) - ax;
            let dy = i64::from(s.ry) - ay;
            let d2 = dx * dx + dy * dy;
            if best.is_none_or(|(bd2, bid, _)| (d2, s.id) < (bd2, bid)) {
                best = Some((d2, s.id, (s.rx, s.ry)));
            }
        }
        best.map(|(_, _, cell)| cell)
    }

    /// Filter pre-collected combatants to those hostile to `ai_house`.
    pub(super) fn filter_hostiles_from_combatants(
        &self,
        ai_house: InternedId,
        all_combatants: &[HostileSnapshot],
    ) -> Vec<HostileSnapshot> {
        let is_helper = self.debug_tools.helper_ai_houses.contains(&ai_house);
        let has_protected = is_helper && !self.debug_tools.protected_entity_ids.is_empty();
        let mut owner_hostile_cache: BTreeMap<InternedId, bool> = BTreeMap::new();
        all_combatants
            .iter()
            .copied()
            .filter(|h| {
                if h.owner == ai_house {
                    return false;
                }
                if has_protected && self.debug_tools.protected_entity_ids.contains(&h.id) {
                    return false;
                }
                *owner_hostile_cache.entry(h.owner).or_insert_with(|| {
                    !self
                        .house_alliances
                        .is_allied(&self.interner, ai_house, h.owner)
                })
            })
            .collect()
    }

    /// Execute `Burst1000` (`11x`) >= 20 assembled units forced wave push from the shared tick index.
    pub(super) fn tick_burst1000_from_index(
        &mut self,
        dynamic_houses: &[InternedId],
        base_anchors: &BTreeMap<InternedId, Option<(i32, i32)>>,
        index: &GeneralAiTickIndex,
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
        for &ai_house in dynamic_houses {
            let Some(candidates) = index.burst1000_candidates.get(&ai_house) else {
                continue;
            };
            if candidates.len() < BURST1000_FORCED_WAVE_THRESHOLD {
                continue;
            }
            let (bx, by) = base_anchors
                .get(&ai_house)
                .copied()
                .flatten()
                .or_else(|| {
                    index
                        .house_structures
                        .get(&ai_house)
                        .and_then(|v| v.first())
                        .map(|s| (i32::from(s.rx), i32::from(s.ry)))
                })
                .unwrap_or(default_mid);
            let mut assembled: Vec<u64> = Vec::new();
            for &(uid, ux, uy, _guard_wait) in candidates {
                let near_base = (ux - bx) * (ux - bx) + (uy - by) * (uy - by) <= 26 * 26;
                let still_eligible = !self.debug_tools.script_leases.leases.contains_key(&uid)
                    && !self
                        .debug_tools
                        .general_ai
                        .shield_hunter_state
                        .contains_key(&uid)
                    && !self
                        .debug_tools
                        .general_ai
                        .forward_assault_units
                        .contains_key(&uid)
                    && self.substrate.entities.get(uid).is_some_and(|e| {
                        let mission_opt = pending_or_current_mission(e);
                        let live_guard_wait = matches!(
                            mission_opt,
                            Some(MissionType::Guard | MissionType::AreaGuard)
                        );
                        let live_idle_wait = matches!(
                            mission_opt,
                            None | Some(MissionType::Sleep | MissionType::Stop)
                        );
                        e.owner() == ai_house
                            && e.lifecycle.object_alive()
                            && !e.lifecycle.in_limbo()
                            && !e.death.is_dying()
                            && (live_guard_wait || (live_idle_wait && near_base))
                            && !self.is_general_ai_special_controlled_unit(uid, rules)
                    });
                if still_eligible {
                    assembled.push(uid);
                }
            }
            if assembled.len() >= BURST1000_FORCED_WAVE_THRESHOLD {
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

    /// Engage a unit near `fallback_cell` using pre-collected hostile snapshots (zero extra entity scan).
    pub(in crate::sim::cheats) fn order_unit_engage_near_cell_with_hostiles(
        &mut self,
        uid: u64,
        fallback_cell: (u16, u16),
        hostiles: &[HostileSnapshot],
        rules: &RuleSet,
    ) {
        let Some((ux, uy, is_naval)) = self.substrate.entities.get(uid).and_then(|e| {
            let obj = self.interner.object_type(e.type_ref(), rules)?;
            Some((
                i32::from(e.position.rx()),
                i32::from(e.position.ry()),
                obj.naval,
            ))
        }) else {
            return;
        };
        self.detach_dynamic_ai_member(uid);
        let mut best_enemy: Option<(i64, u64)> = None;
        if let Some(e) = self.substrate.entities.get(uid) {
            let (can_aa, can_ag) = super::super::unit_weapon_aa_ag(&self.interner, e, rules);
            for h in hostiles {
                if (h.is_airborne && !can_aa) || (!h.is_airborne && !can_ag) {
                    continue;
                }
                let dx = i64::from(h.rx) - i64::from(ux);
                let dy = i64::from(h.ry) - i64::from(uy);
                let d2 = dx * dx + dy * dy;
                if d2 <= 14 * 14 && best_enemy.is_none_or(|(bd2, _)| d2 < bd2) {
                    best_enemy = Some((d2, h.id));
                }
            }
        }
        let mut effects = FrameEffects::empty();
        if let Some((_, enemy_id)) = best_enemy {
            let _ = self.apply_megamission_command(
                uid,
                MissionType::Attack,
                Some(TargetKind::Entity(enemy_id)),
                None,
                MegaMissionTarget::Null,
                rules,
                &mut effects,
            );
        } else {
            let dest = if is_naval {
                self.trainer_naval_water_cell_near(
                    uid,
                    (ux.max(0) as u16, uy.max(0) as u16),
                    fallback_cell,
                    16,
                )
                .unwrap_or(fallback_cell)
            } else {
                fallback_cell
            };
            let _ = self.apply_megamission_command(
                uid,
                MissionType::AttackMove,
                None,
                Some(TargetKind::Cell(dest.0, dest.1)),
                MegaMissionTarget::Null,
                rules,
                &mut effects,
            );
        }
    }

    /// Every `30` frames, push idle `forward_assault_units` (dropped/unloaded/chrono-teleported
    /// troops) forward toward nearby hostiles or the house's current objective cell (which obeys
    /// active player attack beacons) so they never turn back toward `state.rally`.
    pub(super) fn tick_forward_assault_units(
        &mut self,
        frame: u32,
        shared_combatants: Option<&[HostileSnapshot]>,
        rules: &RuleSet,
    ) {
        if self.debug_tools.general_ai.forward_assault_units.is_empty() {
            return;
        }
        let due = self
            .debug_tools
            .general_ai
            .last_forward_assault_frame
            .is_none_or(|prev| {
                frame < prev || frame.saturating_sub(prev) >= FORWARD_ASSAULT_PUSH_INTERVAL_FRAMES
            });
        if !due {
            return;
        }
        self.debug_tools.general_ai.last_forward_assault_frame = Some(frame);

        let mut idle_by_house: BTreeMap<InternedId, Vec<(u64, (u16, u16))>> = BTreeMap::new();
        for (&uid, &(owner, fallback_cell)) in &self.debug_tools.general_ai.forward_assault_units {
            let Some(e) = self.substrate.entities.get(uid) else {
                continue;
            };
            if e.owner() != owner
                || !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.is_warped_out()
                || e.is_warping_in()
                || e.is_falling_down()
                || e.passenger_role().is_inside_transport()
            {
                continue;
            }
            let mission_opt = pending_or_current_mission(e);
            let idle = matches!(
                mission_opt,
                None | Some(
                    MissionType::Guard
                        | MissionType::AreaGuard
                        | MissionType::Sleep
                        | MissionType::Stop
                        | MissionType::None
                )
            ) || (mission_opt == Some(MissionType::Move)
                && e.navigation.nav_com().is_none()
                && e.attack_target.target().is_none());
            if idle {
                idle_by_house
                    .entry(owner)
                    .or_default()
                    .push((uid, fallback_cell));
            }
        }
        if idle_by_house.is_empty() {
            return;
        }

        let owned_houses: Vec<InternedId> = idle_by_house.keys().copied().collect();
        let mut objectives: BTreeMap<InternedId, Option<(u16, u16)>> = BTreeMap::new();
        let mut hostiles_by_house: BTreeMap<InternedId, Vec<HostileSnapshot>> = BTreeMap::new();
        for &owner in &owned_houses {
            objectives.insert(owner, self.general_ai_objective_cell(owner, rules));
            let hostiles = match shared_combatants {
                Some(all) => self.filter_hostiles_from_combatants(owner, all),
                None => self.collect_hostile_snapshots_for_house(owner, rules),
            };
            hostiles_by_house.insert(owner, hostiles);
        }

        for (owner, units) in idle_by_house {
            let obj_opt = objectives.get(&owner).copied().flatten();
            let hostiles = hostiles_by_house
                .get(&owner)
                .map_or(&[][..], Vec::as_slice);
            for (uid, fallback_cell) in units {
                let aim = obj_opt.unwrap_or(fallback_cell);
                self.order_unit_engage_near_cell_with_hostiles(uid, aim, hostiles, rules);
            }
        }
    }

    /// Check whether a house has any periodic spawn rule due or actively staging this frame.
    pub(super) fn house_needs_periodic_spawn_tick(
        &self,
        ai_house: InternedId,
        spawns: &[AiPeriodicSpawn],
        prod_speed: AiProdSpeed,
        frame: u32,
    ) -> bool {
        for (rule_idx, rule) in spawns.iter().enumerate() {
            if rule.composition.is_empty() {
                continue;
            }
            if rule.chrono_strike {
                return true;
            }
            if !rule.ferry_transport_type.trim().is_empty()
                || rule.spawn_at_frontline_defense
                || rule.drop_pod_frontline
            {
                return true;
            }
            let eff_interval = super::periodic_spawn_effective_interval(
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
            if due {
                return true;
            }
        }
        false
    }

    /// Check whether a house has any airdrop reinforcement rule due & below its live flight cap.
    pub(super) fn house_needs_airdrop_spawn_tick(
        &self,
        ai_house: InternedId,
        rules_slice: &[AiAirdropReinforcement],
        prod_speed: AiProdSpeed,
        frame: u32,
    ) -> bool {
        for (rule_idx, rule) in rules_slice.iter().enumerate() {
            let (interval, live_cap) =
                super::airdrop_tier_schedule(rule.base_interval_frames, prod_speed);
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
            if live_for_rule < live_cap {
                return true;
            }
        }
        false
    }
}
