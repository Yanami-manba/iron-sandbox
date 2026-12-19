// Modified for IronSandbox (2026-12-18) — GPLv3-only
//! Marshal / Side-2 / Side-3 General AI Runtime Systems (`src/sim/cheats_marshal_events.rs`):
//! - Per-house `PowerState::set_offline_preset_ext` synchronization (`defense_power_drain_pct`),
//! - Building `InfantryAbsorb=yes` & `CanBeOccupied=yes` `transport_payloads` (`Power + N * ExtraPower`),
//! - `AiTransportPayload::replace_initial_payload` stock passenger eviction before `overcapacity` boarding,
//! - `AiGunnerLoadout` (`gunner_loadouts`) deterministic `scenario_rng` multi-turret weapon selection,
//! - `AiPeriodicSpawn` extensions:
//!   * `ferry_transport_type` (`2x` size-capacity overloaded amphibious/subterranean ferry runs),
//!   * `spawn_at_frontline_defense` (forward defense node building/unit deployment),
//!   * `drop_pod_frontline` (periodic frontline drop insertion + assault),
//! - `AiUnmannedHijackEvent` (`unmanned_hijack_events`: `driver_killed` hull + paradropped hijacker capture),
//! - `seizer_hit_and_run_units` (`capture_manager` 1-victim instant attack abort & RTB / airfield dock),
//! - `AiMultiGunshipSpawn` (`multi_gunship_spawns`: wave spawn up to `max_alive` & 4-sector `>= 14`-cell dispersion).
//!
//! Strictly offline-gated (`DebugSessionContext::Offline` and non-lockstep), deterministic
//! (`BTreeMap`/`BTreeSet` + integer math only), and driven purely by generic `RuleSet` attributes.

use std::collections::{BTreeMap, BTreeSet};

use crate::map::entities::EntityCategory;
use crate::map::terrain::TacticalCellLookup;
use crate::rules::locomotor_type::SpeedType;
use crate::rules::object_type::{
    BuildCategory, FactoryType, ObjectCategory, ObjectType, WEAPON_SLOT_COUNT,
};
use crate::rules::ruleset::RuleSet;
use crate::sim::ai_doctrine::{
    AiMultiGunshipSpawn, AiPeriodicSpawn, AiProdSpeed, AiTransportPayload, AiUnmannedHijackEvent,
};
use crate::sim::aircraft::{aircraft_find_docking_bay, enter_idle_mode_for};
use crate::sim::combat::TargetKind;
use crate::sim::command::MegaMissionTarget;
use crate::sim::components::{AnimClassSpawnDescriptor, DriveCoord, NavTargetRef};
use crate::sim::house_state::HouseState;
use crate::sim::house_threat::refresh_spatial_threat;
use crate::sim::intern::InternedId;
use crate::sim::mission::{MissionId, MissionType};
use crate::sim::movement::locomotor::MovementLayer;
use crate::sim::passenger::{
    DepartureFailure, DepartureRoute, add_cargo_members, depart_cargo_head, exit_cell_position,
     release_unloading_passenger, remove_cargo_passenger,
};
use crate::sim::world::{FrameEffects, PlacementEvidence, Simulation, UninitContext};

use super::DebugSessionContext;

/// Maximum concurrent active ferries per `(ai_house, rule_idx)`.
const MAX_ACTIVE_FERRIES_PER_RULE: usize = 2;
/// Maximum distinct orbital sectors for `multi_gunship_spawns`.
const MAX_GUNSHIP_SECTORS: usize = 4;

#[derive(Clone, Debug)]
pub(super) struct ActiveFerryRun {
    pub(super) ai_house: InternedId,
    pub(super) rule_idx: usize,
    pub(super) anchor_cell: (u16, u16),
    pub(super) drop_cell: (u16, u16),
    pub(super) target_cell: (u16, u16),
    pub(super) spawned_frame: u32,
    pub(super) unloaded_frame: Option<u32>,
}

#[derive(Clone, Debug)]
pub(super) struct ActiveUnmannedHijackPair {
    pub(super) ai_house: InternedId,
    pub(super) neutral_owner: InternedId,
    pub(super) vehicle_id: u64,
    pub(super) hijacker_id: u64,
    pub(super) spawned_frame: u32,
}

#[derive(Clone, Debug, Default)]
pub(super) struct MarshalEventsRuntimeState {
    pub(super) gunner_initialized_units: BTreeSet<u64>,
    pub(super) active_ferries: BTreeMap<u64, ActiveFerryRun>,
    pub(super) hijack_last_spawn: BTreeMap<(InternedId, usize), u32>,
    pub(super) active_hijacks: Vec<ActiveUnmannedHijackPair>,
    pub(super) marshal_spawned_gunships: BTreeMap<u64, InternedId>,
    pub(super) gunship_last_spawn: BTreeMap<(InternedId, usize), u32>,
    pub(super) last_periodic_scan_frame: Option<u32>,
    pub(super) last_seizer_scan_frame: Option<u32>,
}

const fn max_u32(a: u32, b: u32) -> u32 {
    if a > b { a } else { b }
}

const fn marshal_event_effective_interval(base_interval_frames: u32, speed: AiProdSpeed) -> u32 {
    let base = if base_interval_frames == 0 {
        900
    } else {
        base_interval_frames
    };
    match speed {
        AiProdSpeed::Normal1x => base,
        AiProdSpeed::Fast2x => max_u32(((base as u64) * 3 / 4) as u32, 60),
        AiProdSpeed::Ultra4x => max_u32(base / 2, 60),
        AiProdSpeed::Burst1000 => max_u32(base / 4, 60),
    }
}

impl Simulation {
    /// Clear `offline_preset_ext` on every house's `PowerState` (called on `clear_debug_tools`
    /// and when dynamic AI houses are dismissed).
    pub(super) fn clear_all_offline_power_presets(&mut self) {
        for (_, power) in self.power_states.iter_mut() {
            power.set_offline_preset_ext(None);
        }
    }

    /// Synchronize `PowerState::set_offline_preset_ext` across all houses so dynamic AI houses
    /// with `defense_power_drain_pct != 100` (e.g. `20` = `-80%` defense power drain) receive
    /// their preset scaling automatically while non-dynamic or dismissed houses stay at `None`.
    pub(super) fn sync_dynamic_ai_offline_power_presets(
        &mut self,
        dynamic_houses: &[InternedId],
        rules: &RuleSet,
    ) {
        if dynamic_houses.is_empty() {
            for (_, power) in self.power_states.iter_mut() {
                power.set_offline_preset_ext(None);
            }
            return;
        }
        let mut desired: BTreeMap<InternedId, &'static crate::sim::ai_doctrine::AiPresetExt> =
            BTreeMap::new();
        for &ai_house in dynamic_houses {
            if let Some(preset) = self.dynamic_ai_house_preset(ai_house, rules) {
                desired.insert(ai_house, preset.ext);
            }
        }
        for (&hid, power) in self.power_states.iter_mut() {
            if let Some(&ext) = desired.get(&hid) {
                power.set_offline_preset_ext(Some(ext));
            } else {
                power.set_offline_preset_ext(None);
            }
        }
        for (ai_house, ext) in desired {
            if self.power_states.get(&ai_house).is_none() {
                self.power_states
                    .house_mut(ai_house)
                    .set_offline_preset_ext(Some(ext));
            }
        }
    }

    pub(super) fn sync_dynamic_ai_offline_power_presets_resolved(
        &mut self,
        dynamic_presets: &[(InternedId, Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset>)],
    ) {
        if dynamic_presets.is_empty() {
            for (_, power) in self.power_states.iter_mut() {
                power.set_offline_preset_ext(None);
            }
            return;
        }
        for (&hid, power) in self.power_states.iter_mut() {
            let ext = dynamic_presets
                .iter()
                .rev()
                .find(|(h, _)| *h == hid)
                .and_then(|(_, p)| p.map(|pr| pr.ext));
            power.set_offline_preset_ext(ext);
        }
        for &(ai_house, preset_opt) in dynamic_presets {
            if let Some(preset) = preset_opt
                && self.power_states.get(&ai_house).is_none()
            {
                self.power_states
                    .house_mut(ai_house)
                    .set_offline_preset_ext(Some(preset.ext));
            }
        }
    }

    pub(super) fn is_marshal_event_tracked_unit(&self, entity_id: u64) -> bool {
        self.debug_tools
            .marshal_events
            .active_ferries
            .contains_key(&entity_id)
            || self
                .debug_tools
                .marshal_events
                .active_hijacks
                .iter()
                .any(|p| p.vehicle_id == entity_id || p.hijacker_id == entity_id)
    }

    /// Whether `entity_id` is controlled by one of the Marshal / Side-2 / Side-3 micro or event
    /// state machines (`active_ferries`, `active_hijacks`, `seizer_hit_and_run_units`, or
    /// `multi_gunship_spawns`).
    pub(super) fn is_marshal_event_special_controlled_unit(
        &self,
        entity_id: u64,
        rules: &RuleSet,
    ) -> bool {
        if self.is_marshal_event_tracked_unit(entity_id) {
            return true;
        }
        let Some(e) = self.substrate.entities.get(entity_id) else {
            return false;
        };
        let Some(preset) = self.dynamic_ai_house_preset(e.owner(), rules) else {
            return false;
        };
        let type_name = self.interner.resolve(e.type_ref());
        preset.ext.is_special_micro_aircraft(type_name)
    }

    /// Clean up pending neutral hijack hulls and per-house marshal/airdrop timestamps when
    /// `ai_id` is dismissed via sandbox console controls.
    pub(super) fn cleanup_marshal_events_for_dismissed_house(
        &mut self,
        ai_id: InternedId,
        rules: &RuleSet,
        effects: &mut FrameEffects<'_>,
    ) {
        self.debug_tools
            .strategic_airdrop
            .ai_house_last_launch
            .remove(&ai_id);
        self.debug_tools
            .marshal_events
            .hijack_last_spawn
            .retain(|&(hid, _), _| hid != ai_id);
        self.debug_tools
            .marshal_events
            .gunship_last_spawn
            .retain(|&(hid, _), _| hid != ai_id);
        self.debug_tools
            .marshal_events
            .marshal_spawned_gunships
            .retain(|_, owner| *owner != ai_id);
        self.cleanup_script_leases_for_house(ai_id);
        let mut hulls_to_despawn = Vec::new();
        self.debug_tools.marshal_events.active_hijacks.retain(|pair| {
            if pair.ai_house != ai_id {
                return true;
            }
            // Only despawn the hull if it is still owned by `ai_id` or its recorded unmanned neutral house.
            let should_despawn = self.substrate.entities.get(pair.vehicle_id).is_some_and(|e| {
                e.owner() == ai_id || e.owner() == pair.neutral_owner
            });
            if should_despawn {
                hulls_to_despawn.push(pair.vehicle_id);
            }
            false
        });
        for vid in hulls_to_despawn {
            let ctx = UninitContext::new(rules).with_effects(effects);
            self.uninit_with_context(vid, ctx);
        }
    }

    /// Pre-resolved variant of [`Self::tick_marshal_events_runtime`] that skips inactive
    /// marshal subsystems in O(D) without re-running per-house preset lookups every tick.
    pub(super) fn tick_marshal_events_runtime_resolved(
        &mut self,
        dynamic_houses: &[InternedId],
        dynamic_presets: &[(InternedId, Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset>)],
        frame: u32,
        rules: &RuleSet,
    ) {
        if self.debug_tools.context != DebugSessionContext::Offline
            || self.session.execution_topology().is_lockstep()
        {
            return;
        }
        self.prune_dead_marshal_events_state();
        self.guide_active_ferry_runs(frame, rules);
        self.guide_active_unmanned_hijacks(frame, rules);

        if dynamic_houses.is_empty() {
            return;
        }

        if self
            .debug_tools
            .marshal_events
            .last_periodic_scan_frame
            .is_none_or(|prev| frame < prev || frame.saturating_sub(prev) >= 15)
        {
            self.debug_tools.marshal_events.last_periodic_scan_frame = Some(frame);
            if dynamic_presets.iter().any(|(_, p)| {
                p.is_some_and(|pr| !pr.ext.transport_payloads.is_empty())
            }) {
                self.tick_building_transport_payloads(dynamic_houses, rules);
            }
            if dynamic_presets.iter().any(|(_, p)| {
                p.is_some_and(|pr| !pr.ext.gunner_loadouts.is_empty())
            }) {
                self.tick_marshal_gunner_loadouts(dynamic_houses, rules);
            }
        }
        if dynamic_presets.iter().any(|(_, p)| {
            p.is_some_and(|pr| !pr.ext.unmanned_hijack_events.is_empty())
        }) {
            self.tick_unmanned_hijack_events(dynamic_houses, frame, rules);
        }
        if dynamic_presets.iter().any(|(_, p)| {
            p.is_some_and(|pr| !pr.ext.multi_gunship_spawns.is_empty())
        }) {
            self.tick_multi_gunship_spawns_and_sectors(dynamic_houses, frame, rules);
        }
        let has_seizer = dynamic_presets.iter().any(|(_, p)| {
            p.is_some_and(|pr| !pr.ext.seizer_hit_and_run_units.is_empty())
        });
        let scan_seizer_targets = self
            .debug_tools
            .marshal_events
            .last_seizer_scan_frame
            .is_none_or(|prev| frame < prev || frame.saturating_sub(prev) >= 6);
        if scan_seizer_targets {
            self.debug_tools.marshal_events.last_seizer_scan_frame = Some(frame);
        }
        if has_seizer {
            self.tick_seizer_hit_and_run_micro(dynamic_houses, scan_seizer_targets, rules);
        }
    }

    /// Per-tick entry point for all Marshal / Side-2 / Side-3 runtime systems.
    pub(super) fn tick_marshal_events_runtime(
        &mut self,
        dynamic_houses: &[InternedId],
        frame: u32,
        rules: &RuleSet,
    ) {
        if self.debug_tools.context != DebugSessionContext::Offline
            || self.session.execution_topology().is_lockstep()
        {
            return;
        }
        self.prune_dead_marshal_events_state();
        self.guide_active_ferry_runs(frame, rules);
        self.guide_active_unmanned_hijacks(frame, rules);

        if dynamic_houses.is_empty() {
            return;
        }

        if self
            .debug_tools
            .marshal_events
            .last_periodic_scan_frame
            .is_none_or(|prev| frame < prev || frame.saturating_sub(prev) >= 15)
        {
            self.debug_tools.marshal_events.last_periodic_scan_frame = Some(frame);
            self.tick_building_transport_payloads(dynamic_houses, rules);
            self.tick_marshal_gunner_loadouts(dynamic_houses, rules);
        }
        self.tick_unmanned_hijack_events(dynamic_houses, frame, rules);
        self.tick_multi_gunship_spawns_and_sectors(dynamic_houses, frame, rules);
        let scan_seizer_targets = self
            .debug_tools
            .marshal_events
            .last_seizer_scan_frame
            .is_none_or(|prev| frame < prev || frame.saturating_sub(prev) >= 6);
        if scan_seizer_targets {
            self.debug_tools.marshal_events.last_seizer_scan_frame = Some(frame);
        }
        self.tick_seizer_hit_and_run_micro(dynamic_houses, scan_seizer_targets, rules);
    }

    fn prune_dead_marshal_events_state(&mut self) {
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
        let me = &mut self.debug_tools.marshal_events;
        me.gunner_initialized_units.retain(|&id| alive(id));
        me.active_ferries.retain(|&id, _| alive_on_map(id));
        me.active_hijacks
            .retain(|pair| alive_on_map(pair.vehicle_id));
    }

    // =========================================================================
    // Feature A & B: Building `InfantryAbsorb=yes` Payloads & `replace_initial_payload`
    // =========================================================================

    /// Evict and despawn any pre-existing cargo passengers (e.g. stock `InitialPayload`) sitting
    /// inside `transport_id` before boarding a preset's `replace_initial_payload = true` riders.
    pub(super) fn evict_and_despawn_transport_cargo(
        &mut self,
        transport_id: u64,
        rules: &RuleSet,
    ) -> usize {
        let existing: Vec<u64> = self
            .substrate
            .entities
            .get(transport_id)
            .and_then(|e| e.passenger_role().cargo())
            .map(|c| c.passengers().to_vec())
            .unwrap_or_default();
        if existing.is_empty() {
            return 0;
        }
        let mut effects = FrameEffects::empty();
        for pax_id in &existing {
            remove_cargo_passenger(
                &mut self.substrate,
                &self.interner,
                &self.session,
                &mut self.scenario_rng,
                &self.fog,
                &self.house_alliances,
                &mut self.sound_events,
                &mut self.houses,
                self.map.resolved_terrain.as_ref(),
                &mut self.power_states,
                &self.super_weapons,
                transport_id,
                Some(*pax_id),
                rules,
                &mut effects,
            );
            let ctx = UninitContext::new(rules).with_effects(&mut effects);
            self.uninit_with_context(*pax_id, ctx);
        }
        let started = self.session.started();
        self.process_pending_delete_with(rules, &mut effects, 1, started);
        self.apply_call_follow_ups(rules, &mut effects);
        existing.len()
    }

    fn tick_building_transport_payloads(
        &mut self,
        dynamic_houses: &[InternedId],
        rules: &RuleSet,
    ) {
        let mut active_houses: BTreeMap<InternedId, &'static crate::sim::ai_doctrine::AiPresetExt> =
            BTreeMap::new();
        for &ai_house in dynamic_houses {
            if let Some(preset) = self.dynamic_ai_house_preset(ai_house, rules)
                && !preset.ext.transport_payloads.is_empty()
            {
                active_houses.insert(ai_house, preset.ext);
            }
        }
        if active_houses.is_empty() {
            return;
        }
        let mut per_house: BTreeMap<InternedId, Vec<(u64, &'static AiTransportPayload)>> =
            BTreeMap::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.category() != EntityCategory::Structure
            {
                continue;
            }
            let Some(&ext) = active_houses.get(&e.owner()) else {
                continue;
            };
            let id = e.stable_id();
            if self
                .debug_tools
                .general_ai
                .payload_initialized_transports
                .contains(&id)
            {
                continue;
            }
            let type_name = self.interner.resolve(e.type_ref());
            if let Some(cfg) = ext.payload_for(type_name) {
                per_house.entry(e.owner()).or_default().push((id, cfg));
            }
        }
        for &ai_house in dynamic_houses {
            if let Some(list) = per_house.remove(&ai_house) {
                for (bldg_id, cfg) in list {
                    self.board_building_absorber_or_garrison_payload(bldg_id, ai_house, cfg, rules);
                }
            }
        }
    }

    /// Populate a dynamic AI structure's `InfantryAbsorb=yes` bio-reactor / battle bunker or
    /// `CanBeOccupied=yes` garrison hold following `src/sim/ares_transports.rs:171-235`.
    pub(super) fn board_building_absorber_or_garrison_payload(
        &mut self,
        bldg_id: u64,
        ai_house: InternedId,
        cfg: &AiTransportPayload,
        rules: &RuleSet,
    ) -> usize {
        self.debug_tools
            .general_ai
            .payload_initialized_transports
            .insert(bldg_id);
        if cfg.replace_initial_payload {
            let _ = self.evict_and_despawn_transport_cargo(bldg_id, rules);
        }

        let Some((occupiable, infantry_absorb, extra_power, max_occupants, max_passengers)) =
            self.substrate.entities.get(bldg_id).and_then(|b| {
                if !b.lifecycle.object_alive() || b.death.is_dying() {
                    return None;
                }
                let obj = self.interner.object_type(b.type_ref(), rules)?;
                Some((
                    obj.can_be_occupied,
                    obj.infantry_absorb,
                    obj.extra_power.output() > 0,
                    obj.max_number_occupants as i32,
                    obj.passengers.max(0),
                ))
            })
        else {
            return 0;
        };

        let mut boarded = 0usize;
        let mut effects = FrameEffects::empty();
        for &(pax_type_id, want_count) in cfg.passengers {
            let Some(pax_obj) = rules.object_in_category(ObjectCategory::Infantry, pax_type_id)
            else {
                continue;
            };
            for _ in 0..want_count {
                if !cfg.overcapacity {
                    if occupiable {
                        let cur_occ = self
                            .substrate
                            .entities
                            .get(bldg_id)
                            .map_or(0, |b| b.passenger_role().occupants().count());
                        if cur_occ >= max_occupants {
                            break;
                        }
                    } else {
                        let cur_pax = self
                            .substrate
                            .entities
                            .get(bldg_id)
                            .map_or(0, |b| b.passenger_role().passenger_count() as i32);
                        if cur_pax >= max_passengers {
                            break;
                        }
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
                if occupiable {
                    self.substrate.attach_garrison_occupant(bldg_id, pax_id);
                    refresh_spatial_threat(
                        &mut self.substrate,
                        &self.interner,
                        &self.house_alliances,
                        &mut self.houses,
                        self.map.resolved_terrain.as_ref(),
                        bldg_id,
                        rules,
                        None,
                    );
                    boarded += 1;
                } else {
                    if infantry_absorb {
                        self.substrate.set_infantry_absorber_entry(pax_id, true);
                        Simulation::account_infantry_absorber_entry(
                            &mut self.substrate,
                            &mut self.houses,
                            pax_id,
                        );
                        if extra_power {
                            Simulation::invalidate_house_power(
                                &self.houses,
                                &mut self.power_states,
                                ai_house,
                                false,
                            );
                        }
                    } else {
                        let _ = crate::sim::radio::transmit_object_message(
                            &mut self.substrate,
                            &self.interner,
                            &self.house_alliances,
                            &self.houses,
                            &self.ares_tunnels,
                            &self.terrain_objects,
                            self.map.resolved_terrain.as_ref(),
                            self.session.binary_frame(),
                            &mut self.lifecycle_test_events,
                            pax_id,
                            bldg_id,
                            crate::sim::radio::RadioMessage::Hello,
                            crate::sim::radio::RadioPayload::default(),
                            rules,
                        );
                    }
                    let _ = self.techno_limbo_with_context(
                        pax_id,
                        UninitContext::new(rules).with_effects(&mut effects),
                    );
                    let _ = add_cargo_members(
                        &mut self.substrate.entities,
                        bldg_id,
                        &[(pax_id, pax_obj.size)],
                    );
                    if let Some(passenger) = self.substrate.entities.get_mut(pax_id) {
                        passenger.navigation.stop_moving();
                    }
                    boarded += 1;
                }
            }
        }
        self.apply_call_follow_ups(rules, &mut effects);
        if boarded > 0 && infantry_absorb && extra_power {
            Simulation::invalidate_house_power(
                &self.houses,
                &mut self.power_states,
                ai_house,
                false,
            );
        }
        boarded
    }

    // =========================================================================
    // Feature C: `gunner_loadouts` Deterministic Turret / Weapon Slot Selection
    // =========================================================================

    fn tick_marshal_gunner_loadouts(
        &mut self,
        dynamic_houses: &[InternedId],
        rules: &RuleSet,
    ) {
        let mut active_houses: BTreeMap<InternedId, &'static crate::sim::ai_doctrine::AiPresetExt> =
            BTreeMap::new();
        for &ai_house in dynamic_houses {
            if let Some(preset) = self.dynamic_ai_house_preset(ai_house, rules)
                && !preset.ext.gunner_loadouts.is_empty()
            {
                active_houses.insert(ai_house, preset.ext);
            }
        }
        if active_houses.is_empty() {
            return;
        }
        let mut per_house: BTreeMap<InternedId, Vec<u64>> = BTreeMap::new();
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.category() != EntityCategory::Unit
            {
                continue;
            }
            let Some(&ext) = active_houses.get(&e.owner()) else {
                continue;
            };
            let id = e.stable_id();
            if self
                .debug_tools
                .marshal_events
                .gunner_initialized_units
                .contains(&id)
            {
                continue;
            }
            let type_name = self.interner.resolve(e.type_ref());
            if ext.find_gunner_loadout(type_name).is_some() {
                per_house.entry(e.owner()).or_default().push(id);
            }
        }
        for &ai_house in dynamic_houses {
            if let Some(list) = per_house.remove(&ai_house) {
                for uid in list {
                    let _ = self.apply_marshal_gunner_loadout_if_needed(uid, ai_house, rules);
                }
            }
        }
    }

    /// Deterministically pick a weapon slot from `preset.ext.find_gunner_loadout(type_id)` via
    /// `self.scenario_rng` and apply it via [`GameEntity::set_gunner_weapon`].
    pub(super) fn apply_marshal_gunner_loadout_if_needed(
        &mut self,
        unit_id: u64,
        ai_house: InternedId,
        rules: &RuleSet,
    ) -> Option<i32> {
        if self
            .debug_tools
            .marshal_events
            .gunner_initialized_units
            .contains(&unit_id)
        {
            return None;
        }
        let preset = self.dynamic_ai_house_preset(ai_house, rules)?;
        let type_ref = self.substrate.entities.get(unit_id)?.type_ref();
        let obj = self.interner.object_type(type_ref, rules)?;
        let loadout = preset.ext.find_gunner_loadout(&obj.id)?;
        self.debug_tools
            .marshal_events
            .gunner_initialized_units
            .insert(unit_id);
        if loadout.weapon_slots.is_empty() {
            return None;
        }

        let extended_ares_slots = rules.ares() || obj.weapon_count > WEAPON_SLOT_COUNT as i32;
        let max_limit = if extended_ares_slots {
            obj.weapon_count.max(1)
        } else {
            (WEAPON_SLOT_COUNT as i32).min(obj.weapon_count.max(WEAPON_SLOT_COUNT as i32))
        };
        let valid_slots: Vec<i32> = loadout
            .weapon_slots
            .iter()
            .map(|&s| i32::from(s))
            .filter(|&s| (0..max_limit).contains(&s))
            .collect();
        if valid_slots.is_empty() {
            return None;
        }

        let pick_idx = if valid_slots.len() == 1 {
            0
        } else {
            self.scenario_rng
                .next_range_i32_inclusive(0, (valid_slots.len() as i32) - 1)
                .max(0) as usize
        };
        let chosen = valid_slots[pick_idx.min(valid_slots.len() - 1)];
        if let Some(ent) = self.substrate.entities.get_mut(unit_id) {
            ent.set_gunner_weapon(chosen, obj, extended_ares_slots);
        }
        Some(chosen)
    }

    // =========================================================================
    // Feature D: `building_periodic_spawns` Extensions
    //            (`ferry_transport_type`, `spawn_at_frontline_defense`, `drop_pod_frontline`)
    // =========================================================================

    pub(super) fn find_marshal_periodic_spawn_anchor(
        &self,
        ai_house: InternedId,
        rule: &AiPeriodicSpawn,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let base_anchor = self.find_live_periodic_spawn_anchor(ai_house, rule, rules)?;
        if rule.spawn_at_frontline_defense {
            return Some(
                self.find_forward_most_defense_node(ai_house, rules)
                    .unwrap_or(base_anchor),
            );
        }
        Some(base_anchor)
    }

    fn find_forward_most_defense_node(
        &self,
        ai_house: InternedId,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        if let Some(explicit_anchor) = self.dynamic_ai_forward_defense_anchor(ai_house, rules) {
            return Some(explicit_anchor);
        }
        let preset = self.dynamic_ai_house_preset(ai_house, rules);
        let aim = self
            .general_ai_objective_cell(ai_house, rules)
            .unwrap_or((self.session.map_width() / 2, self.session.map_height() / 2));
        let ax = i32::from(aim.0);
        let ay = i32::from(aim.1);

        let mut best_def: Option<(i32, u64, (u16, u16))> = None;
        let mut fallback_struct: Option<(u64, (u16, u16))> = None;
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
            let pos = (e.position.rx(), e.position.ry());
            if fallback_struct.is_none_or(|(fid, _)| e.stable_id() < fid) {
                fallback_struct = Some((e.stable_id(), pos));
            }
            let is_def = obj.is_base_defense
                || obj.build_cat == Some(BuildCategory::Combat)
                || preset.is_some_and(|p| p.ext.is_in_defense_queue(&obj.id));
            if !is_def {
                continue;
            }
            let d2 = (i32::from(pos.0) - ax) * (i32::from(pos.0) - ax)
                + (i32::from(pos.1) - ay) * (i32::from(pos.1) - ay);
            let id = e.stable_id();
            if best_def.is_none_or(|(bd2, bid, _)| (d2, id) < (bd2, bid)) {
                best_def = Some((d2, id, pos));
            }
        }
        best_def
            .map(|(_, _, c)| c)
            .or_else(|| fallback_struct.map(|(_, c)| c))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn tick_marshal_periodic_spawn_extension(
        &mut self,
        ai_house: InternedId,
        rule_idx: usize,
        rule: &AiPeriodicSpawn,
        anchor_cell: (u16, u16),
        prod_speed: AiProdSpeed,
        frame: u32,
        rules: &RuleSet,
    ) {
        let eff_interval = marshal_event_effective_interval(rule.interval_frames, prod_speed);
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

        if let Some(cap) = self
            .debug_tools
            .ai_doctrine
            .effective_unit_cap_for_house(&self.houses, ai_house)
        {
            let house_cap = cap.saturating_add(40);
            let house_combat = self.count_dynamic_ai_mobile_combat_units(&[ai_house], rules);
            if house_combat >= house_cap {
                return;
            }
        }

        if !rule.ferry_transport_type.trim().is_empty() {
            self.launch_overloaded_ferry_run(
                ai_house,
                rule_idx,
                rule,
                anchor_cell,
                frame,
                rules,
            );
        } else if rule.spawn_at_frontline_defense {
            self.execute_frontline_defense_periodic_spawn(
                ai_house,
                rule_idx,
                rule,
                anchor_cell,
                frame,
                rules,
            );
        } else if rule.drop_pod_frontline {
            self.execute_drop_pod_frontline_spawn(
                ai_house,
                rule_idx,
                rule,
                anchor_cell,
                frame,
                rules,
            );
        }
    }

    fn launch_overloaded_ferry_run(
        &mut self,
        ai_house: InternedId,
        rule_idx: usize,
        rule: &AiPeriodicSpawn,
        anchor_cell: (u16, u16),
        frame: u32,
        rules: &RuleSet,
    ) {
        let live_for_rule = self
            .debug_tools
            .marshal_events
            .active_ferries
            .values()
            .filter(|f| f.ai_house == ai_house && f.rule_idx == rule_idx)
            .count();
        if live_for_rule >= MAX_ACTIVE_FERRIES_PER_RULE {
            return;
        }

        let ferry_type = rule.ferry_transport_type.trim();
        let Some(ferry_obj) = rules.object(ferry_type) else {
            return;
        };
        let max_overloaded_size = if ferry_obj.passengers > 0 {
            f64::from(ferry_obj.passengers) * 2.0
        } else {
            24.0
        };
        let open_topped = ferry_obj.open_topped;
        let ferry_speed = ferry_obj.speed_type;
        let ferry_naval = ferry_obj.naval;

        // Validate beachhead/frontline destination BEFORE constructing the ferry and
        // its payload so unreachable maps never churn spawn/despawn every cadence tick.
        let target_cell = self
            .general_ai_objective_cell(ai_house, rules)
            .unwrap_or((self.session.map_width() / 2, self.session.map_height() / 2));
        let Some(drop_cell) = self.pick_ferry_beachhead_or_frontline_cell(
            anchor_cell,
            target_cell,
            ferry_naval,
            ferry_speed,
            rules,
        ) else {
            self.debug_tools
                .general_ai
                .periodic_spawns
                .entry((ai_house, rule_idx))
                .or_default()
                .last_spawn_frame = Some(frame);
            return;
        };

        let Some(ferry_id) =
            self.spawn_ferry_near_anchor(ai_house, ferry_type, anchor_cell, rules)
        else {
            return;
        };
        self.debug_tools
            .general_ai
            .payload_initialized_transports
            .insert(ferry_id);
        let _ = self.evict_and_despawn_transport_cargo(ferry_id, rules);

        let ferry_loc = self
            .substrate
            .entities
            .get(ferry_id)
            .map(|e| crate::sim::movement::ground_pose::position_world_coord(&e.position))
            .unwrap_or_else(|| DriveCoord::cell(anchor_cell.0, anchor_cell.1, 0));

        let mut loaded_size = 0.0_f64;
        let mut boarded = 0_usize;
        let mut effects = FrameEffects::empty();

        for &(unit_id_str, count) in rule.composition {
            let Some(pax_obj) = rules.object(unit_id_str) else {
                continue;
            };
            if !matches!(
                pax_obj.category,
                ObjectCategory::Infantry | ObjectCategory::Vehicle
            ) {
                continue;
            }
            let unit_size_f64 = pax_obj.size.max(1.0);
            for _ in 0..count {
                if loaded_size + unit_size_f64 > max_overloaded_size {
                    break;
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
                    ferry_loc,
                    rules,
                    &self.interner,
                );
                if pax_obj.category == ObjectCategory::Vehicle {
                    let _ = self.apply_marshal_gunner_loadout_if_needed(pax_id, ai_house, rules);
                }
                let ok = self.ares_abduct_into_hold(
                    pax_id,
                    ferry_id,
                    unit_size_f64,
                    open_topped,
                    false,
                    UninitContext::new(rules).with_effects(&mut effects),
                );
                if ok {
                    loaded_size += unit_size_f64;
                    boarded += 1;
                } else {
                    let ctx = UninitContext::new(rules).with_effects(&mut effects);
                    self.uninit_with_context(pax_id, ctx);
                }
            }
        }
        self.apply_call_follow_ups(rules, &mut effects);

        if boarded == 0 {
            let ctx = UninitContext::new(rules).with_effects(&mut effects);
            self.uninit_with_context(ferry_id, ctx);
            let started = self.session.started();
            self.process_pending_delete_with(rules, &mut effects, 1, started);
            self.debug_tools
                .general_ai
                .periodic_spawns
                .entry((ai_house, rule_idx))
                .or_default()
                .last_spawn_frame = Some(frame);
            return;
        }

        self.detach_dynamic_ai_member(ferry_id);
        let _ = self.apply_megamission_command(
            ferry_id,
            MissionType::Move,
            None,
            Some(TargetKind::Cell(drop_cell.0, drop_cell.1)),
            MegaMissionTarget::Null,
            rules,
            &mut effects,
        );

        self.debug_tools
            .general_ai
            .periodic_spawns
            .entry((ai_house, rule_idx))
            .or_default()
            .last_spawn_frame = Some(frame);
        self.debug_tools.marshal_events.active_ferries.insert(
            ferry_id,
            ActiveFerryRun {
                ai_house,
                rule_idx,
                anchor_cell,
                drop_cell,
                target_cell,
                spawned_frame: frame,
                unloaded_frame: None,
            },
        );
    }

    fn spawn_ferry_near_anchor(
        &mut self,
        ai_house: InternedId,
        ferry_type: &str,
        anchor_cell: (u16, u16),
        rules: &RuleSet,
    ) -> Option<u64> {
        let obj = rules.object(ferry_type)?;
        let prefers_water = obj.naval
            || matches!(
                obj.speed_type,
                SpeedType::Float | SpeedType::Hover | SpeedType::Amphibious
            );
        if prefers_water {
            let ax = i32::from(anchor_cell.0);
            let ay = i32::from(anchor_cell.1);
            for r in 1..=9_i32 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs().max(dy.abs()) != r {
                            continue;
                        }
                        if let (Ok(ux), Ok(uy)) = (u16::try_from(ax + dx), u16::try_from(ay + dy))
                            && self.cell_is_pure_water_passable(ux, uy)
                            && self
                                .substrate
                                .occupancy
                                .is_empty_on_layer(ux, uy, MovementLayer::Ground)
                        {
                            let z = self
                                .map
                                .resolved_terrain
                                .as_ref()
                                .and_then(|t| t.cell_level(ux, uy))
                                .unwrap_or(0);
                            if let Some(fid) =
                                self.spawn_object_at_height(ferry_type, ai_house, ux, uy, 0, z, rules)
                            {
                                return Some(fid);
                            }
                        }
                    }
                }
            }
        }
        self.spawn_single_unit_near(ai_house, ferry_type, anchor_cell, rules)
    }

    fn pick_ferry_beachhead_or_frontline_cell(
        &self,
        anchor_cell: (u16, u16),
        target_cell: (u16, u16),
        ferry_naval: bool,
        ferry_speed: SpeedType,
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let ax = i32::from(anchor_cell.0);
        let ay = i32::from(anchor_cell.1);
        let tx = i32::from(target_cell.0);
        let ty = i32::from(target_cell.1);
        let pure_float = ferry_naval && ferry_speed == SpeedType::Float;

        if pure_float {
            // Pure-water ferry: pick the closest water cell to `target_cell` that sits adjacent
            // (`<= 2` cells) to passable dry ground so vehicles can disembark onto the beach!
            let mut best: Option<(i32, (u16, u16))> = None;
            for r in 1..=20_i32 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs().max(dy.abs()) != r {
                            continue;
                        }
                        let (Ok(ux), Ok(uy)) = (u16::try_from(tx + dx), u16::try_from(ty + dy))
                        else {
                            continue;
                        };
                        if !self.cell_is_pure_water_passable(ux, uy) {
                            continue;
                        }
                        let mut near_land = false;
                        for ly in -2..=2_i32 {
                            for lx in -2..=2_i32 {
                                if let (Ok(gx), Ok(gy)) = (
                                    u16::try_from(i32::from(ux) + lx),
                                    u16::try_from(i32::from(uy) + ly),
                                ) && self.cell_is_ground_vehicle_passable(gx, gy, rules)
                                {
                                    near_land = true;
                                }
                            }
                        }
                        if near_land {
                            let d_anchor = (i32::from(ux) - ax) * (i32::from(ux) - ax)
                                + (i32::from(uy) - ay) * (i32::from(uy) - ay);
                            let score = r * 1000 + d_anchor;
                            if best.is_none_or(|(bs, _)| score < bs) {
                                best = Some((score, (ux, uy)));
                            }
                        }
                    }
                }
                if let Some((_, c)) = best {
                    return Some(c);
                }
            }
            // Never fall back to dry ground for a pure-water (`Float`) ferry!
            return None;
        }

        // Amphibious / Hover / Subterranean / Ground ferry: pick an open dry ground cell `3..=8`
        // cells from `target_cell` on the approach vector from `anchor_cell`.
        let step_x = (ax - tx).signum();
        let step_y = (ay - ty).signum();
        let ideal_x = tx + step_x * 4;
        let ideal_y = ty + step_y * 4;
        let mut best_ground: Option<(i32, (u16, u16))> = None;
        for r in 3..=8_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let cx = tx + dx;
                    let cy = ty + dy;
                    let (Ok(ux), Ok(uy)) = (u16::try_from(cx), u16::try_from(cy)) else {
                        continue;
                    };
                    if self.is_valid_strategic_paradrop_ground_cell(ux, uy, rules)
                        && self
                            .substrate
                            .occupancy
                            .is_empty_on_layer(ux, uy, MovementLayer::Ground)
                    {
                        let d2 = (cx - ideal_x) * (cx - ideal_x) + (cy - ideal_y) * (cy - ideal_y);
                        if best_ground.is_none_or(|(bd, _)| d2 < bd) {
                            best_ground = Some((d2, (ux, uy)));
                        }
                    }
                }
            }
            if let Some((_, c)) = best_ground {
                return Some(c);
            }
        }
        None
    }

    fn guide_active_ferry_runs(&mut self, frame: u32, rules: &RuleSet) {
        if self.debug_tools.marshal_events.active_ferries.is_empty() {
            return;
        }
        let ids: Vec<u64> = self
            .debug_tools
            .marshal_events
            .active_ferries
            .keys()
            .copied()
            .collect();
        let mut to_recycle: Vec<u64> = Vec::new();
        let mut to_release_combat: Vec<(u64, (u16, u16))> = Vec::new();

        let mut to_abandon: Vec<u64> = Vec::new();
        for fid in ids {
            let Some(run) = self
                .debug_tools
                .marshal_events
                .active_ferries
                .get(&fid)
                .cloned()
            else {
                continue;
            };
            let Some((pos, pax_cnt, low_hp, has_weapon, mission_opt)) =
                self.substrate.entities.get(fid).and_then(|e| {
                    if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying()
                    {
                        return None;
                    }
                    if e.owner() != run.ai_house {
                        to_abandon.push(fid);
                        return None;
                    }
                    let obj = self.interner.object_type(e.type_ref(), rules)?;
                    let (ca, cg) = super::unit_weapon_aa_ag(&self.interner, e, rules);
                    let hurt = e.health.current().max(0) * 100 < obj.strength.max(1) * 45;
                    Some((
                        (e.position.rx(), e.position.ry()),
                        e.passenger_role().passenger_count(),
                        hurt,
                        ca || cg,
                        e.mission.queued().known().or_else(|| e.mission.current().known()),
                    ))
                })
            else {
                continue;
            };

            if pax_cnt > 0 {
                let elapsed = frame.saturating_sub(run.spawned_frame);
                let cheb_drop = (i32::from(pos.0) - i32::from(run.drop_cell.0))
                    .abs()
                    .max((i32::from(pos.1) - i32::from(run.drop_cell.1)).abs());
                let cheb_target = (i32::from(pos.0) - i32::from(run.target_cell.0))
                    .abs()
                    .max((i32::from(pos.1) - i32::from(run.target_cell.1)).abs());
                let timed_near = elapsed >= 160 && cheb_drop <= 8;
                let emergency_beach = low_hp && cheb_target <= 12;
                let hard_timeout = elapsed >= 600;

                if cheb_drop <= 3 || cheb_target <= 5 || timed_near || emergency_beach || hard_timeout {
                    let unloaded =
                        self.eject_ferry_cargo_onto_beachhead(fid, run.ai_house, 6, rules);
                    if !unloaded.is_empty() {
                        let preset = self.dynamic_ai_house_preset(run.ai_house, rules);
                        for uid in unloaded {
                            let _ = self.apply_marshal_gunner_loadout_if_needed(
                                uid,
                                run.ai_house,
                                rules,
                            );
                            if let Some(p) = preset
                                && let Some(tname) = self
                                    .substrate
                                    .entities
                                    .get(uid)
                                    .map(|u| self.interner.resolve(u.type_ref()).to_owned())
                                && let Some(cfg) = p.ext.payload_for(&tname)
                            {
                                if cfg.replace_initial_payload {
                                    let _ = self.evict_and_despawn_transport_cargo(uid, rules);
                                }
                                self.board_transport_payload(
                                    uid,
                                    run.ai_house,
                                    cfg.passengers,
                                    cfg.overcapacity,
                                    rules,
                                );
                            }
                            self.order_unit_engage_near_cell(uid, run.target_cell, rules);
                        }
                    } else if hard_timeout {
                        // Bounded recovery: recycle permanently stranded unarmed ferry (or
                        // release armed ferry into combat) so ferries/cargo never accumulate.
                        if has_weapon {
                            to_release_combat.push((fid, run.target_cell));
                        } else {
                            to_recycle.push(fid);
                        }
                    }
                } else if !matches!(mission_opt, Some(MissionType::Move)) {
                    let mut effects = FrameEffects::empty();
                    let _ = self.apply_megamission_command(
                        fid,
                        MissionType::Move,
                        None,
                        Some(TargetKind::Cell(run.drop_cell.0, run.drop_cell.1)),
                        MegaMissionTarget::Null,
                        rules,
                        &mut effects,
                    );
                }
            } else {
                let empty_since = run.unloaded_frame.unwrap_or(frame);
                if let Some(f) = self.debug_tools.marshal_events.active_ferries.get_mut(&fid) {
                    f.unloaded_frame = Some(empty_since);
                }
                if has_weapon {
                    to_release_combat.push((fid, run.target_cell));
                } else {
                    let home_cheb = (i32::from(pos.0) - i32::from(run.anchor_cell.0))
                        .abs()
                        .max((i32::from(pos.1) - i32::from(run.anchor_cell.1)).abs());
                    if home_cheb <= 4 || frame.saturating_sub(empty_since) >= 180 {
                        to_recycle.push(fid);
                    } else if mission_opt != Some(MissionType::Move) {
                        let mut effects = FrameEffects::empty();
                        let _ = self.apply_megamission_command(
                            fid,
                            MissionType::Move,
                            None,
                            Some(TargetKind::Cell(run.anchor_cell.0, run.anchor_cell.1)),
                            MegaMissionTarget::Null,
                            rules,
                            &mut effects,
                        );
                    }
                }
            }
        }

        for fid in to_abandon {
            self.debug_tools.marshal_events.active_ferries.remove(&fid);
        }
        for (fid, target_cell) in to_release_combat {
            self.debug_tools.marshal_events.active_ferries.remove(&fid);
            self.order_unit_engage_near_cell(fid, target_cell, rules);
        }
        if !to_recycle.is_empty() {
            let mut effects = FrameEffects::empty();
            for fid in to_recycle {
                self.debug_tools.marshal_events.active_ferries.remove(&fid);
                self.detach_dynamic_ai_member(fid);
                let ctx = UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(fid, ctx);
            }
            let started = self.session.started();
            self.process_pending_delete_with(rules, &mut effects, 1, started);
        }
    }

    /// Eject all cargo units (both `Vehicle` and `Infantry`) from `ferry_id` onto passable dry
    /// ground cells within `1..=max_radius` cells around `ferry_id` (allowing overloaded beachhead
    /// ferries carrying `8` heavy tanks to disembark every vehicle onto open coastal ground).
    fn eject_ferry_cargo_onto_beachhead(
        &mut self,
        ferry_id: u64,
        ai_house: InternedId,
        max_radius: i32,
        rules: &RuleSet,
    ) -> Vec<u64> {
        let Some((cx, cy, fallback_z)) = self.substrate.entities.get(ferry_id).map(|e| {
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
            .get(ferry_id)
            .map_or(0, |e| e.passenger_role().passenger_count());
        let mut released: Vec<u64> = Vec::new();
        let mut effects = FrameEffects::empty();

        for _ in 0..count {
            let mut placed_id: Option<u64> = None;
            let res = depart_cargo_head(
                self,
                rules,
                ferry_id,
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
                    'scan: for r in 1..=max_radius.max(4) {
                        for dy in -r..=r {
                            for dx in -r..=r {
                                if dx.abs().max(dy.abs()) != r {
                                    continue;
                                }
                                let (Ok(ux), Ok(uy)) =
                                    (u16::try_from(cx + dx), u16::try_from(cy + dy))
                                else {
                                    continue;
                                };
                                let ok_tile = if pax_naval {
                                    sim.cell_is_pure_water_passable(ux, uy)
                                } else {
                                    sim.cell_is_ground_vehicle_passable(ux, uy, rules)
                                };
                                if !ok_tile {
                                    continue;
                                }
                                if pax_cat == EntityCategory::Infantry {
                                    if let Some((spot, _)) =
                                        crate::sim::movement::bump_crush::pick_infantry_sublocation(
                                            sim.map.resolved_terrain.as_ref(),
                                            &sim.substrate.raw_cell_occupation,
                                            &sim.substrate.occupancy,
                                            &sim.substrate.entities,
                                            rules,
                                            &sim.interner,
                                            &mut sim.scenario_rng,
                                            DriveCoord::cell(ux, uy, 0),
                                        )
                                    {
                                        chosen = Some(((ux, uy), Some(spot)));
                                        break 'scan;
                                    }
                                    if sim.substrate.occupancy.is_empty_on_layer(
                                        ux,
                                        uy,
                                        MovementLayer::Ground,
                                    ) {
                                        chosen = Some(((ux, uy), None));
                                        break 'scan;
                                    }
                                } else if sim.substrate.occupancy.is_empty_on_layer(
                                    ux,
                                    uy,
                                    MovementLayer::Ground,
                                ) {
                                    chosen = Some(((ux, uy), None));
                                    break 'scan;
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
                        ferry_id,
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

    fn execute_frontline_defense_periodic_spawn(
        &mut self,
        ai_house: InternedId,
        rule_idx: usize,
        rule: &AiPeriodicSpawn,
        fallback_anchor: (u16, u16),
        frame: u32,
        rules: &RuleSet,
    ) {
        let forward_node = self
            .find_forward_most_defense_node(ai_house, rules)
            .unwrap_or(fallback_anchor);
        let key = (ai_house, rule_idx);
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

        let enemy_aim = self
            .general_ai_objective_cell(ai_house, rules)
            .unwrap_or(forward_node);
        let preset = self.dynamic_ai_house_preset(ai_house, rules);

        for &(type_id, count) in rule.composition {
            let Some(obj) = rules.object(type_id) else {
                continue;
            };
            let want = usize::from(count);
            // Enforce a sensible ceiling even if `maintain_count == false` when spawning structures
            // so forward deployed defense nodes never multiply without bound.
            let cap = if rule.maintain_count {
                want
            } else if obj.category == ObjectCategory::Building {
                (want * 3).max(4)
            } else {
                usize::MAX
            };
            let have = live_by_type
                .get(&type_id.to_ascii_uppercase())
                .copied()
                .unwrap_or(0);
            let to_spawn = if rule.maintain_count {
                cap.saturating_sub(have)
            } else {
                want.min(cap.saturating_sub(have))
            };

            for _ in 0..to_spawn {
                let spawned_opt = if obj.category == ObjectCategory::Building {
                    self.spawn_deployed_defense_structure_near(
                        ai_house,
                        type_id,
                        forward_node,
                        enemy_aim,
                        rules,
                    )
                } else {
                    self.spawn_single_unit_near(ai_house, type_id, forward_node, rules)
                };
                if let Some(uid) = spawned_opt {
                    if obj.category != ObjectCategory::Building {
                        let _ =
                            self.apply_marshal_gunner_loadout_if_needed(uid, ai_house, rules);
                        if let Some(p) = preset
                            && let Some(cfg) = p.ext.payload_for(type_id)
                        {
                            if cfg.replace_initial_payload {
                                let _ = self.evict_and_despawn_transport_cargo(uid, rules);
                            }
                            self.board_transport_payload(
                                uid,
                                ai_house,
                                cfg.passengers,
                                cfg.overcapacity,
                                rules,
                            );
                        }
                        self.order_unit_engage_near_cell(uid, enemy_aim, rules);
                    }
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
    }

    fn spawn_deployed_defense_structure_near(
        &mut self,
        ai_house: InternedId,
        bldg_type: &str,
        forward_node: (u16, u16),
        enemy_aim: (u16, u16),
        rules: &RuleSet,
    ) -> Option<u64> {
        let obj = rules.object_in_category(ObjectCategory::Building, bldg_type)?;
        let (fw, fh) = obj.foundation.dimensions();
        let fx = i32::from(forward_node.0);
        let fy = i32::from(forward_node.1);
        let step_x = (i32::from(enemy_aim.0) - fx).signum();
        let step_y = (i32::from(enemy_aim.1) - fy).signum();

        let mut best: Option<(i32, (u16, u16))> = None;
        for r in 2..=8_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let bx = fx + dx;
                    let by = fy + dy;
                    let (Ok(ux), Ok(uy)) = (u16::try_from(bx), u16::try_from(by)) else {
                        continue;
                    };
                    if !self.is_clean_defense_foundation_site((ux, uy), (fw, fh), rules) {
                        continue;
                    }
                    // Prefer placements pushed slightly toward `enemy_aim`.
                    let forward_dot = dx * step_x + dy * step_y;
                    let score = r * 16 - forward_dot * 6;
                    if best.is_none_or(|(bs, _)| score < bs) {
                        best = Some((score, (ux, uy)));
                    }
                }
            }
            if let Some((_, site)) = best {
                let z = self
                    .map
                    .resolved_terrain
                    .as_ref()
                    .and_then(|t| t.cell_level(site.0, site.1))
                    .unwrap_or(0);
                if let Some(bid) =
                    self.spawn_object_at_height(bldg_type, ai_house, site.0, site.1, 0, z, rules)
                {
                    return Some(bid);
                }
                best = None;
            }
        }
        None
    }

    fn is_clean_defense_foundation_site(
        &self,
        top_left: (u16, u16),
        (fw, fh): (u16, u16),
        rules: &RuleSet,
    ) -> bool {
        let x0 = i32::from(top_left.0);
        let y0 = i32::from(top_left.1);
        let x1 = x0 + i32::from(fw.max(1)) - 1;
        let y1 = y0 + i32::from(fh.max(1)) - 1;

        for cy in y0..=y1 {
            for cx in x0..=x1 {
                let (Ok(ux), Ok(uy)) = (u16::try_from(cx), u16::try_from(cy)) else {
                    return false;
                };
                if !self.is_valid_strategic_paradrop_ground_cell(ux, uy, rules)
                    || !self
                        .substrate
                        .occupancy
                        .is_empty_on_layer(ux, uy, MovementLayer::Ground)
                {
                    return false;
                }
            }
        }

        // Keep at least a 1-cell buffer from existing structures so turrets don't jam factory exits.
        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.category() != EntityCategory::Structure
            {
                continue;
            }
            let (ew, eh) = self
                .interner
                .object_type(e.type_ref(), rules)
                .map_or((1, 1), |o| o.foundation.dimensions());
            let ex0 = i32::from(e.position.rx()) - 1;
            let ey0 = i32::from(e.position.ry()) - 1;
            let ex1 = i32::from(e.position.rx()) + i32::from(ew) - 1 + 1;
            let ey1 = i32::from(e.position.ry()) + i32::from(eh) - 1 + 1;
            if x0 <= ex1 && x1 >= ex0 && y0 <= ey1 && y1 >= ey0 {
                return false;
            }
        }
        true
    }

    fn execute_drop_pod_frontline_spawn(
        &mut self,
        ai_house: InternedId,
        rule_idx: usize,
        rule: &AiPeriodicSpawn,
        anchor_cell: (u16, u16),
        frame: u32,
        rules: &RuleSet,
    ) {
        let enemy_aim = self
            .general_ai_objective_cell(ai_house, rules)
            .unwrap_or(anchor_cell);
        let step_x = (i32::from(anchor_cell.0) - i32::from(enemy_aim.0)).signum();
        let step_y = (i32::from(anchor_cell.1) - i32::from(enemy_aim.1)).signum();
        let raw_drop = (
            (i32::from(enemy_aim.0) + step_x * 6).max(2) as u16,
            (i32::from(enemy_aim.1) + step_y * 6).max(2) as u16,
        );

        // Find validated dry ground around the frontline perimeter (`4..=9` cells from enemy).
        let mut drop_center = raw_drop;
        'find_dz: for r in 0..=14_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    if let (Ok(ux), Ok(uy)) = (
                        u16::try_from(i32::from(raw_drop.0) + dx),
                        u16::try_from(i32::from(raw_drop.1) + dy),
                    ) && self.is_valid_strategic_paradrop_ground_cell(ux, uy, rules)
                    {
                        drop_center = (ux, uy);
                        break 'find_dz;
                    }
                }
            }
        }

        let preset = self.dynamic_ai_house_preset(ai_house, rules);
        let mut spawned: Vec<u64> = Vec::new();
        for &(type_id, count) in rule.composition {
            for _ in 0..count {
                if let Some(uid) =
                    self.spawn_single_unit_near(ai_house, type_id, drop_center, rules)
                {
                    let ucell = self
                        .substrate
                        .entities
                        .get(uid)
                        .map_or(drop_center, |e| (e.position.rx(), e.position.ry()));
                    self.spawn_drop_pod_arrival_anim(ucell, rules);
                    let _ = self.apply_marshal_gunner_loadout_if_needed(uid, ai_house, rules);
                    if let Some(p) = preset
                        && let Some(cfg) = p.ext.payload_for(type_id)
                    {
                        if cfg.replace_initial_payload {
                            let _ = self.evict_and_despawn_transport_cargo(uid, rules);
                        }
                        self.board_transport_payload(
                            uid,
                            ai_house,
                            cfg.passengers,
                            cfg.overcapacity,
                            rules,
                        );
                    }
                    self.order_unit_engage_near_cell(uid, enemy_aim, rules);
                    spawned.push(uid);
                }
            }
        }

        if !spawned.is_empty() {
            let entry = self
                .debug_tools
                .general_ai
                .periodic_spawns
                .entry((ai_house, rule_idx))
                .or_default();
            entry.last_spawn_frame = Some(frame);
            entry.tracked_units = spawned;
        }
    }

    fn spawn_drop_pod_arrival_anim(&mut self, cell: (u16, u16), rules: &RuleSet) {
        for cand in [
            rules.general.chrono_blast_dest_anim.as_str(),
            rules.general.warp_in.name.as_str(),
            "RING1",
        ] {
            if cand.is_empty() || rules.art().anim_runtime_config(cand).is_none() {
                continue;
            }
            let z = self
                .map
                .resolved_terrain
                .as_ref()
                .and_then(|t| t.cell_level(cell.0, cell.1))
                .unwrap_or(0);
            let anim_id = self.interner.intern(cand);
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
            break;
        }
    }

    // =========================================================================
    // Feature E: `unmanned_hijack_events` (`driver_killed` Hull + Paradrop Hijacker)
    // =========================================================================

    fn tick_unmanned_hijack_events(
        &mut self,
        dynamic_houses: &[InternedId],
        frame: u32,
        rules: &RuleSet,
    ) {
        let prod_speed = self.debug_tools.ai_doctrine.prod_speed;

        for &ai_house in dynamic_houses {
            if let Some(cap) = self
                .debug_tools
                .ai_doctrine
                .effective_unit_cap_for_house(&self.houses, ai_house)
            {
                let house_cap = cap.saturating_add(36);
                let house_combat = self.count_dynamic_ai_mobile_combat_units(&[ai_house], rules);
                if house_combat >= house_cap {
                    continue;
                }
            }
            let Some(preset) = self.dynamic_ai_house_preset(ai_house, rules) else {
                continue;
            };
            let events = preset.ext.unmanned_hijack_events;
            if events.is_empty() {
                continue;
            }
            for (rule_idx, rule) in events.iter().enumerate() {
                let Some(anchor_cell) =
                    self.find_live_anchor_matching_list(ai_house, rule.anchor_buildings, rules)
                else {
                    continue;
                };
                let interval = marshal_event_effective_interval(rule.interval_frames, prod_speed);
                let key = (ai_house, rule_idx);
                let due = match self.debug_tools.marshal_events.hijack_last_spawn.get(&key) {
                    None => frame >= interval,
                    Some(&last) => frame.saturating_sub(last) >= interval,
                };
                if !due {
                    continue;
                }
                let spawned =
                    self.spawn_unmanned_hijack_event_wave(ai_house, rule, anchor_cell, frame, rules);
                if spawned > 0 {
                    self.debug_tools
                        .marshal_events
                        .hijack_last_spawn
                        .insert(key, frame);
                } else {
                }
            }
        }
    }

    fn find_live_anchor_matching_list(
        &self,
        ai_house: InternedId,
        anchors: &[&str],
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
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
            if anchors.is_empty() || anchors.iter().any(|a| a.eq_ignore_ascii_case(&obj.id)) {
                return Some((e.position.rx(), e.position.ry()));
            }
        }
        None
    }

    fn ensure_unmanned_neutral_house(&mut self, ai_house: InternedId) -> InternedId {
        for name in ["Special", "Neutral"] {
            let id = self.interner.intern(name);
            if self.houses.contains_key(&id)
                && id != ai_house
                && !self.house_alliances.is_allied(&self.interner, ai_house, id)
            {
                return id;
            }
        }
        let special = self.interner.intern("Special");
        if !self.houses.contains_key(&special) {
            self.houses
                .register(HouseState::new(special, 0, Some(special), false, 0, 1));
        }
        special
    }

    fn spawn_unmanned_hijack_event_wave(
        &mut self,
        ai_house: InternedId,
        rule: &AiUnmannedHijackEvent,
        anchor_cell: (u16, u16),
        frame: u32,
        rules: &RuleSet,
    ) -> usize {
        let Some(hijacker_obj) =
            rules.object_in_category(ObjectCategory::Infantry, rule.hijacker_type.trim())
        else {
            return 0;
        };
        let candidates: Vec<String> = rule
            .candidate_vehicles
            .iter()
            .filter_map(|id| {
                rules
                    .object_in_category(ObjectCategory::Vehicle, id.trim())
                    .filter(|o| !o.naval)
                    .map(|o| o.id.clone())
            })
            .collect();
        if candidates.is_empty() {
            return 0;
        }

        let neutral_owner = self.ensure_unmanned_neutral_house(ai_house);
        let mut spawned = 0usize;

        for _ in 0..rule.count.max(1) {
            let pick = if candidates.len() == 1 {
                0
            } else {
                self.scenario_rng
                    .next_range_i32_inclusive(0, (candidates.len() as i32) - 1)
                    .max(0) as usize
            };
            let veh_type = &candidates[pick.min(candidates.len() - 1)];
            let Some(veh_id) =
                self.spawn_single_unit_near(neutral_owner, veh_type, anchor_cell, rules)
            else {
                continue;
            };

            // Place the hull into genuine `driver_killed` (`MissionType::Harmless`) unmanned state.
            let mut effects = FrameEffects::empty();
            let _ = self.ares_replace_driver(
                veh_id,
                None,
                neutral_owner,
                false,
                rules,
                Some(rules.overlay_registry()),
                &mut effects,
            );
            let veh_cell = if let Some(veh) = self.substrate.entities.get_mut(veh_id) {
                veh.seldom.ares.vehicle_driver.set_killed_from_owner(true);
                crate::sim::mission::authority::queue_entity_mission_deferred(
                    veh,
                    MissionId::from_known(MissionType::Harmless),
                );
                crate::sim::mission::authority::commence_entity_mission(veh, frame);
                (veh.position.rx(), veh.position.ry())
            } else {
                continue;
            };
            let _ = self.assign_target_represented(veh_id, None, rules, &mut effects);

            // Paradrop a friendly `hijacker_type` adjacent to `veh_cell` (falling back to adjacent
            // ground spawn only if low ceiling / tight cell refuses parachute reveal).
            let Some(hijacker_id) =
                self.spawn_paradropped_hijacker_beside(ai_house, &hijacker_obj.id, veh_cell, rules)
            else {
                let ctx = UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(veh_id, ctx);
                continue;
            };

            self.detach_dynamic_ai_member(hijacker_id);
            let _ = self.assign_destination_represented(
                hijacker_id,
                Some(NavTargetRef::object(veh_id)),
                rules,
                &mut effects,
            );
            let _ = self.mission_queue_exact(
                hijacker_id,
                MissionId::from_known(MissionType::Capture),
                1,
                frame,
                &crate::sim::mission::authority::LiveReadyInputProvider { rules },
            );
            self.apply_call_follow_ups(rules, &mut effects);

            self.debug_tools.marshal_events.active_hijacks.push(
                ActiveUnmannedHijackPair {
                    ai_house,
                    neutral_owner,
                    vehicle_id: veh_id,
                    hijacker_id,
                    spawned_frame: frame,
                },
            );
            spawned += 1;
        }
        spawned
    }

    fn spawn_paradropped_hijacker_beside(
        &mut self,
        ai_house: InternedId,
        hijacker_type: &str,
        veh_cell: (u16, u16),
        rules: &RuleSet,
    ) -> Option<u64> {
        let obj = rules.object_in_category(ObjectCategory::Infantry, hijacker_type)?;
        let mut effects = FrameEffects::empty();
        if let Some(hid) = self.construct_resolved_object_limbo_at_height(
            obj,
            ai_house,
            0,
            0,
            0,
            0,
            rules,
            &mut effects,
        ) {
            let vx = i32::from(veh_cell.0);
            let vy = i32::from(veh_cell.1);
            for r in 1..=3_i32 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs().max(dy.abs()) != r {
                            continue;
                        }
                        let (Ok(ux), Ok(uy)) = (u16::try_from(vx + dx), u16::try_from(vy + dy))
                        else {
                            continue;
                        };
                        if !self.is_valid_strategic_paradrop_ground_cell(ux, uy, rules) {
                            continue;
                        }
                        let drop_z = 520_i32;
                        let base_pt = DriveCoord::cell(ux, uy, drop_z);
                        let Some(spot) = Simulation::place_infantry_in_ground_cell(
                            &self.interner,
                            &mut self.scenario_rng,
                            &self.substrate,
                            &self.map.resolved_terrain,
                            rules,
                            base_pt,
                        ) else {
                            continue;
                        };
                        let spot_xy = crate::sim::movement::walk_head::selected_head(
                            base_pt,
                            spot,
                            drop_z,
                            false,
                        );
                        let landing = DriveCoord {
                            x: spot_xy.x,
                            y: spot_xy.y,
                            z: drop_z,
                        };
                        if crate::sim::aircraft::drop_payload::spawn_parachuted(
                            self,
                            rules,
                            hid,
                            landing,
                            spot,
                            &mut effects,
                        )
                        .is_ok()
                        {
                            self.apply_call_follow_ups(rules, &mut effects);
                            return Some(hid);
                        }
                    }
                }
            }
            let ctx = UninitContext::new(rules).with_effects(&mut effects);
            self.uninit_with_context(hid, ctx);
        }
        self.spawn_single_unit_near(ai_house, hijacker_type, veh_cell, rules)
    }

    fn guide_active_unmanned_hijacks(&mut self, frame: u32, rules: &RuleSet) {
        if self.debug_tools.marshal_events.active_hijacks.is_empty() {
            return;
        }
        let pairs = std::mem::take(&mut self.debug_tools.marshal_events.active_hijacks);
        let mut keep: Vec<ActiveUnmannedHijackPair> = Vec::new();
        let mut captured_to_engage: Vec<(u64, InternedId)> = Vec::new();

        for pair in pairs {
            let Some((veh_owner, veh_cell, veh_unmanned)) = self
                .substrate
                .entities
                .get(pair.vehicle_id)
                .filter(|e| {
                    e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying()
                })
                .map(|e| {
                    (
                        e.owner(),
                        (e.position.rx(), e.position.ry()),
                        e.seldom.ares.vehicle_driver.killed(),
                    )
                })
            else {
                continue;
            };

            // Case 1: Native Ares capture already transferred ownership to `ai_house`!
            if veh_owner == pair.ai_house {
                if let Some(veh) = self.substrate.entities.get_mut(pair.vehicle_id) {
                    veh.seldom.ares.vehicle_driver.restore_driver();
                }
                captured_to_engage.push((pair.vehicle_id, pair.ai_house));
                continue;
            }
            // Case 1b: A third party already captured or re-crewed the hull — abandon pair immediately
            // so this AI never forcibly steals or despawns another house's captured vehicle!
            if veh_owner != pair.neutral_owner || !veh_unmanned {
                continue;
            }

            let Some((hij_cell, hij_parachuting)) = self
                .substrate
                .entities
                .get(pair.hijacker_id)
                .filter(|e| {
                    e.owner() == pair.ai_house
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                })
                .map(|e| {
                    (
                        (e.position.rx(), e.position.ry()),
                        e.is_falling_down(),
                    )
                })
            else {
                // Hijacker died before reaching the unmanned hull: clean up stale hull after 240f.
                if frame.saturating_sub(pair.spawned_frame) < 240 {
                    keep.push(pair);
                } else {
                    let mut effects = FrameEffects::empty();
                    let ctx = UninitContext::new(rules).with_effects(&mut effects);
                    self.uninit_with_context(pair.vehicle_id, ctx);
                }
                continue;
            };

            if hij_parachuting {
                keep.push(pair);
                continue;
            }

            let cheb = (i32::from(hij_cell.0) - i32::from(veh_cell.0))
                .abs()
                .max((i32::from(hij_cell.1) - i32::from(veh_cell.1)).abs());
            if cheb <= 1 || frame.saturating_sub(pair.spawned_frame) >= 180 {
                let mut effects = FrameEffects::empty();
                let mut consumed_hijacker = false;
                if let Ok(outcome) = self.ares_capture_vehicle(
                    pair.hijacker_id,
                    pair.vehicle_id,
                    rules,
                    Some(rules.overlay_registry()),
                    &mut effects,
                ) && outcome.consumed
                {
                    consumed_hijacker = true;
                    let ctx = UninitContext::new(rules).with_effects(&mut effects);
                    self.uninit_with_context(pair.hijacker_id, ctx);
                }

                let now_owned = self
                    .substrate
                    .entities
                    .get(pair.vehicle_id)
                    .is_some_and(|v| v.owner() == pair.ai_house);
                if !now_owned {
                    if let Some(veh) = self.substrate.entities.get_mut(pair.vehicle_id) {
                        veh.seldom.ares.vehicle_driver.restore_driver();
                    }
                    self.change_owner_with_rules(
                        pair.vehicle_id,
                        pair.ai_house,
                        rules,
                        Some(rules.overlay_registry()),
                        &mut effects,
                    );
                    if !consumed_hijacker
                        && self.substrate.entities.contains(pair.hijacker_id)
                    {
                        let ctx = UninitContext::new(rules).with_effects(&mut effects);
                        self.uninit_with_context(pair.hijacker_id, ctx);
                    }
                } else if let Some(veh) = self.substrate.entities.get_mut(pair.vehicle_id) {
                    veh.seldom.ares.vehicle_driver.restore_driver();
                }

                let started = self.session.started();
                self.process_pending_delete_with(rules, &mut effects, 1, started);
                self.apply_call_follow_ups(rules, &mut effects);
                captured_to_engage.push((pair.vehicle_id, pair.ai_house));
            } else {
                // Keep guiding landed hijacker toward the unmanned hull.
                let mut effects = FrameEffects::empty();
                let _ = self.apply_megamission_command(
                    pair.hijacker_id,
                    MissionType::Move,
                    None,
                    Some(TargetKind::Cell(veh_cell.0, veh_cell.1)),
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
                keep.push(pair);
            }
        }

        self.debug_tools.marshal_events.active_hijacks = keep;
        for (veh_id, ai_house) in captured_to_engage {
            let _ = self.apply_marshal_gunner_loadout_if_needed(veh_id, ai_house, rules);
            let aim = self
                .general_ai_objective_cell(ai_house, rules)
                .unwrap_or((self.session.map_width() / 2, self.session.map_height() / 2));
            self.order_unit_engage_near_cell(veh_id, aim, rules);
        }
    }

    // =========================================================================
    // Feature F: `seizer_hit_and_run_units` (1-Victim Instant Abort & RTB)
    // =========================================================================

    fn tick_seizer_hit_and_run_micro(
        &mut self,
        dynamic_houses: &[InternedId],
        allow_target_scan: bool,
        rules: &RuleSet,
    ) {
        let mut seizer_houses: BTreeMap<InternedId, &'static crate::sim::ai_doctrine::AiPresetExt> =
            BTreeMap::new();
        for &ai_house in dynamic_houses {
            if let Some(preset) = self.dynamic_ai_house_preset(ai_house, rules)
                && !preset.ext.seizer_hit_and_run_units.is_empty()
            {
                seizer_houses.insert(ai_house, preset.ext);
            }
        }
        if seizer_houses.is_empty() {
            return;
        }

        // Single O(N) pass: collect active mind-control controllers (eliminating per-seizer
        // O(N) scans), per-house seizer IDs, and shared mind-controllable target candidates
        // when `allow_target_scan` is due.
        let mut fallback_mind_controllers: BTreeSet<u64> = BTreeSet::new();
        let mut seizers_by_house: BTreeMap<InternedId, Vec<u64>> = BTreeMap::new();
        let mut mind_candidates: Vec<(u64, InternedId, i32, i32, i64)> = Vec::new();
        let mut valid_target_owner_cache: BTreeMap<InternedId, bool> = BTreeMap::new();
        let mut seizer_type_match_cache: BTreeMap<(usize, InternedId), bool> = BTreeMap::new();
        let binary_frame = self.session.binary_frame();

        for e in self.substrate.entities.values() {
            if !e.lifecycle.object_alive() || e.death.is_dying() {
                continue;
            }
            if let Some(ctrl_id) = e.seldom.mind_control.controller() {
                fallback_mind_controllers.insert(ctrl_id);
            }
            if e.lifecycle.in_limbo() {
                continue;
            }
            let eo = e.owner();
            if let Some(&ext) = seizer_houses.get(&eo) {
                let type_ref = e.type_ref();
                let ext_key = ext as *const crate::sim::ai_doctrine::AiPresetExt as usize;
                let is_seizer = *seizer_type_match_cache
                    .entry((ext_key, type_ref))
                    .or_insert_with(|| {
                        ext.is_seizer_hit_and_run_unit(self.interner.resolve(type_ref))
                    });
                if is_seizer {
                    seizers_by_house.entry(eo).or_default().push(e.stable_id());
                }
            }
            if allow_target_scan
                && !e.passenger_role().is_inside_transport()
                && !e.cloak().is_some_and(|c| c.is_fully_cloaked())
                && matches!(e.category(), EntityCategory::Unit | EntityCategory::Aircraft)
            {
                let owner_valid = *valid_target_owner_cache.entry(eo).or_insert_with(|| {
                    let eo_name = self.interner.resolve(eo);
                    !matches!(eo_name, "Neutral" | "Civilian" | "Passive" | "Special")
                        && self.houses.get(&eo).is_some_and(|h| !h.is_defeated())
                        && !self.house_is_passive_or_parent(eo, rules)
                });
                if !owner_valid {
                    continue;
                }
                let Some(tobj) = self.interner.object_type(e.type_ref(), rules) else {
                    continue;
                };
                if tobj.immune_to_psionics
                    || e.seldom.mind_control.is_mind_controlled()
                    || crate::sim::superweapon::invulnerability::is_invulnerable(
                        e.invulnerability.as_ref(),
                        binary_frame,
                    )
                {
                    continue;
                }
                let airship_bonus =
                    if tobj.balloon_hover || e.category() == EntityCategory::Aircraft {
                        600
                    } else {
                        0
                    };
                let base_score = i64::from(tobj.cost) * 3 + i64::from(tobj.strength) + airship_bonus;
                mind_candidates.push((
                    e.stable_id(),
                    eo,
                    i32::from(e.position.rx()),
                    i32::from(e.position.ry()),
                    base_score,
                ));
            }
        }

        let target_slice = allow_target_scan.then_some(mind_candidates.as_slice());
        for &ai_house in dynamic_houses {
            let Some(seizer_ids) = seizers_by_house.remove(&ai_house) else {
                continue;
            };
            for uid in seizer_ids {
                let fallback_controls = fallback_mind_controllers.contains(&uid);
                self.micro_single_seizer_aircraft(
                    uid,
                    ai_house,
                    fallback_controls,
                    target_slice,
                    rules,
                );
            }
        }
    }

    #[cfg(test)]
    fn unit_controls_live_mind_victim(&self, controller_id: u64) -> bool {
        let fallback = self.substrate.entities.values().any(|e| {
            e.lifecycle.object_alive()
                && !e.death.is_dying()
                && e.seldom.mind_control.controller() == Some(controller_id)
        });
        self.unit_controls_live_mind_victim_fast(controller_id, fallback)
    }

    fn unit_controls_live_mind_victim_fast(
        &self,
        controller_id: u64,
        fallback_controls: bool,
    ) -> bool {
        if let Some(mgr) = self.substrate.capture_manager(controller_id)
            && mgr.victims().any(|vid| {
                self.substrate
                    .entities
                    .get(vid)
                    .is_some_and(|v| v.lifecycle.object_alive() && !v.death.is_dying())
            })
        {
            return true;
        }
        fallback_controls
    }

    fn micro_single_seizer_aircraft(
        &mut self,
        uid: u64,
        ai_house: InternedId,
        fallback_controls: bool,
        mind_candidates: Option<&[(u64, InternedId, i32, i32, i64)]>,
        rules: &RuleSet,
    ) {
        let Some((ux, uy, low_hp, out_of_ammo, is_airborne, cur_mission, cur_target, has_dock_cfg)) =
            self.substrate.entities.get(uid).and_then(|e| {
                let obj = self.interner.object_type(e.type_ref(), rules)?;
                let hurt = e.health.current().max(0) * 100 < obj.strength.max(1) * 35;
                let no_ammo = obj.ammo > 0 && e.ammo().is_some_and(|a| a.current() <= 0);
                let fh = crate::sim::movement::air_movement::current_fly_height(
                    e,
                    self.map.resolved_terrain.as_ref(),
                );
                let airborne = fh > 32 || e.category() == EntityCategory::Aircraft && fh > 0;
                Some((
                    e.position.rx(),
                    e.position.ry(),
                    hurt,
                    no_ammo,
                    airborne,
                    e.mission.queued().known().or_else(|| e.mission.current().known()),
                    e.attack_target.target(),
                    !obj.dock.is_empty(),
                ))
            })
        else {
            return;
        };

        self.detach_dynamic_ai_member(uid);
        let controls_victim = self.unit_controls_live_mind_victim_fast(uid, fallback_controls);

        // 1. THE INSTANT `uid` controls >= 1 live mind-controlled victim (or is hurt / out of ammo),
        //    abort attack immediately (`target = None`) and RTB / dock at friendly airfield!
        if controls_victim || low_hp || out_of_ammo {
            let mut effects = FrameEffects::empty();
            if cur_target.is_some() {
                let _ = self.assign_target_represented(uid, None, rules, &mut effects);
            }
            if !is_airborne {
                if cur_mission == Some(MissionType::Attack) {
                    let _ = self.apply_megamission_command(
                        uid,
                        MissionType::Guard,
                        None,
                        None,
                        MegaMissionTarget::Null,
                        rules,
                        &mut effects,
                    );
                }
                return;
            }
            if cur_mission == Some(MissionType::Enter) {
                return;
            }

            if has_dock_cfg {
                let free_dock = aircraft_find_docking_bay(
                    self.playfield_bounds(),
                    self.playfield_size_height(),
                    &mut self.substrate,
                    &self.interner,
                    &self.production,
                    &self.terrain_objects,
                    &self.session,
                    &self.house_alliances,
                    &mut self.lifecycle_test_events,
                    &self.houses,
                    self.map.zone_grid.as_ref(),
                    self.map.resolved_terrain.as_ref(),
                    &self.ares_tunnels,
                    uid,
                    rules,
                );
                if free_dock.is_some() {
                    let _ = enter_idle_mode_for(self, uid, rules, &mut effects);
                    self.apply_call_follow_ups(rules, &mut effects);
                    return;
                }
            }

            let home_cell = self
                .find_nearest_friendly_airfield_or_base_cell(ai_house, (ux, uy), rules)
                .unwrap_or((ux, uy));
            let _ = self.apply_megamission_command(
                uid,
                MissionType::Move,
                None,
                Some(TargetKind::Cell(home_cell.0, home_cell.1)),
                MegaMissionTarget::Null,
                rules,
                &mut effects,
            );
            return;
        }

        // 2. Controlling 0 victims and combat-ready: hunt highest-value mind-controllable enemy
        //    vehicle or airborne BalloonHover / aircraft (throttled across frames).
        let Some(candidates) = mind_candidates else {
            return;
        };
        let mut best_target: Option<(i64, u64)> = None;
        let uxi = i32::from(ux);
        let uyi = i32::from(uy);
        for &(cid, eo, crx, cry, base_score) in candidates {
            if eo == ai_house || self.house_alliances.is_allied(&self.interner, ai_house, eo) {
                continue;
            }
            let dx = i64::from(crx - uxi);
            let dy = i64::from(cry - uyi);
            let score = base_score - (dx * dx + dy * dy) * 18;
            if best_target.is_none_or(|(bs, _)| score > bs) {
                best_target = Some((score, cid));
            }
        }

        if let Some((_, target_id)) = best_target
            && (cur_mission != Some(MissionType::Attack)
                || cur_target != Some(TargetKind::Entity(target_id)))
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

    fn find_nearest_friendly_airfield_or_base_cell(
        &self,
        ai_house: InternedId,
        from: (u16, u16),
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let fx = i32::from(from.0);
        let fy = i32::from(from.1);
        let mut best_air: Option<(i32, (u16, u16))> = None;
        let mut best_any: Option<(i32, (u16, u16))> = None;
        for e in self.substrate.entities.values() {
            if e.owner() != ai_house
                || !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.death.is_dying()
                || e.category() != EntityCategory::Structure
            {
                continue;
            }
            let pos = (e.position.rx(), e.position.ry());
            let d2 = (i32::from(pos.0) - fx) * (i32::from(pos.0) - fx)
                + (i32::from(pos.1) - fy) * (i32::from(pos.1) - fy);
            if best_any.is_none_or(|(bd, _)| d2 < bd) {
                best_any = Some((d2, pos));
            }
            if let Some(obj) = self.interner.object_type(e.type_ref(), rules)
                && (obj.helipad
                    || obj.number_of_docks > 0
                    || obj.factory_type() == Some(FactoryType::AircraftType))
                && best_air.is_none_or(|(bd, _)| d2 < bd)
            {
                best_air = Some((d2, pos));
            }
        }
        best_air
            .map(|(_, c)| c)
            .or_else(|| best_any.map(|(_, c)| c))
            .or_else(|| self.trainer_base_anchor(ai_house))
    }

    // =========================================================================
    // Feature G: `multi_gunship_spawns` (Wave Spawning & 4-Sector Dispersion)
    // =========================================================================

    fn tick_multi_gunship_spawns_and_sectors(
        &mut self,
        dynamic_houses: &[InternedId],
        frame: u32,
        rules: &RuleSet,
    ) {
        self.debug_tools
            .marshal_events
            .marshal_spawned_gunships
            .retain(|&gid, owner| {
                self.substrate.entities.get(gid).is_some_and(|e| {
                    e.owner() == *owner && e.lifecycle.object_alive() && !e.death.is_dying()
                })
            });
        let prod_speed = self.debug_tools.ai_doctrine.prod_speed;
        for &ai_house in dynamic_houses {
            let Some(preset) = self.dynamic_ai_house_preset(ai_house, rules) else {
                continue;
            };
            let rules_slice = preset.ext.multi_gunship_spawns;
            if rules_slice.is_empty() {
                continue;
            }
            for (rule_idx, rule) in rules_slice.iter().enumerate() {
                self.process_single_multi_gunship_rule(
                    ai_house,
                    rule_idx,
                    rule,
                    prod_speed,
                    frame,
                    rules,
                );
            }
        }
    }

    fn process_single_multi_gunship_rule(
        &mut self,
        ai_house: InternedId,
        rule_idx: usize,
        rule: &AiMultiGunshipSpawn,
        prod_speed: AiProdSpeed,
        frame: u32,
        rules: &RuleSet,
    ) {
        let gunship_id_trimmed = rule.gunship_type.trim();
        let Some(gunship_obj) = rules.object(gunship_id_trimmed) else {
            return;
        };
        let is_aircraft_cat = gunship_obj.category == ObjectCategory::Aircraft;
        let is_flying = is_aircraft_cat || crate::sim::ai_doctrine::is_flying_unit(gunship_obj);
        let flight_h = (if gunship_obj.flight_level > 0 {
            gunship_obj.flight_level
        } else {
            rules.general.flight_level
        })
        .max(960);

        // Collect all live owned buildings matching `rule.anchor_buildings`.
        let anchor_cells: Vec<(u16, u16)> = self
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == ai_house
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && e.category() == EntityCategory::Structure
                    && (rule.anchor_buildings.is_empty()
                        || rule.anchor_buildings.iter().any(|a| {
                            a.eq_ignore_ascii_case(self.interner.resolve(e.type_ref()))
                        }))
            })
            .map(|e| (e.position.rx(), e.position.ry()))
            .collect();

        let mut live_gunships: Vec<u64> = self
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == ai_house
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    // Landable=no also marks our own spawns mission-only on unlimbo.
                    && (!e.is_mission_only()
                        || self.debug_tools.marshal_events.marshal_spawned_gunships.get(&e.stable_id())
                            == Some(&ai_house))
                    && self
                        .interner
                        .resolve(e.type_ref())
                        .eq_ignore_ascii_case(gunship_id_trimmed)
            })
            .map(|e| e.stable_id())
            .collect();
        live_gunships.sort_unstable();

        // 1. Periodic Wave Spawn while `live_gunships.len() < rule.max_alive` and `>= 1` anchor stands.
        let max_alive = usize::from(rule.max_alive);
        if anchor_cells.is_empty() {
        } else if live_gunships.len() < max_alive {
            let interval = marshal_event_effective_interval(rule.interval_frames, prod_speed);
            let key = (ai_house, rule_idx);
            let due = match self.debug_tools.marshal_events.gunship_last_spawn.get(&key) {
                None => frame >= interval,
                Some(&last) => frame.saturating_sub(last) >= interval,
            };
            if due {
                let to_spawn =
                    usize::from(rule.wave_count.max(1)).min(max_alive - live_gunships.len());
                let mut spawned_count = 0usize;
                for idx in 0..to_spawn {
                    let anchor = anchor_cells[idx % anchor_cells.len()];
                    if let Some(gid) =
                        self.spawn_single_unit_near(ai_house, gunship_id_trimmed, anchor, rules)
                    {
                        if is_flying {
                            let mut effects = FrameEffects::empty();
                            self.set_object_height(gid, flight_h, rules, &mut effects);
                        }
                        self.detach_dynamic_ai_member(gid);
                        self.debug_tools
                            .marshal_events
                            .marshal_spawned_gunships
                            .insert(gid, ai_house);
                        live_gunships.push(gid);
                        spawned_count += 1;
                    }
                }
                if spawned_count > 0 {
                    live_gunships.sort_unstable();
                    self.debug_tools
                        .marshal_events
                        .gunship_last_spawn
                        .insert(key, frame);
                }
            }
        }

        if live_gunships.is_empty() {
            return;
        }

        // 2. Continuously disperse live gunships across up to 4 distinct enemy target sectors
        //    pairwise separated by `>= min_sector_spacing_cells` (`14` cells).
        let sectors = self.select_dispersed_gunship_sectors(
            ai_house,
            i32::from(rule.min_sector_spacing_cells.max(6)),
            rules,
        );
        if sectors.is_empty() {
            return;
        }

        // Aircraft that cannot acquire targets on their own need an explicit hostile sector.
        let real_sectors: Vec<(u64, (u16, u16))> = sectors
            .iter()
            .filter_map(|&(tid, cell)| tid.map(|id| (id, cell)))
            .collect();

        for (idx, &gid) in live_gunships.iter().enumerate() {
            let Some(gunship) = self.substrate.entities.get(gid) else {
                continue;
            };
            // Departing aircraft still occupy a slot until they leave the map.
            let queued = gunship.mission.queued().known();
            let effective = gunship.mission.effective().known();
            if (gunship_obj.ammo > 0 && gunship.ammo().is_some_and(|ammo| ammo.current() <= 0))
                || effective == Some(MissionType::Retreat)
                || queued == Some(MissionType::Retreat)
            {
                continue;
            }
            let veterancy = gunship.veterancy.rank();
            let cur_mission = queued.or(effective);
            let cur_target = gunship.attack_target.target();
            let cur_nav_cell = gunship.navigation.nav_com().and_then(|n| match n {
                NavTargetRef::Cell { rx, ry } => Some((rx, ry)),
                _ => None,
            });
            self.detach_dynamic_ai_member(gid);
            let (target_ent_opt, sector_cell) = match sectors[idx % sectors.len()] {
                (None, _) if !real_sectors.is_empty()
                    && (!gunship_obj.can_passive_acquire || gunship_obj.sight == 0) =>
                {
                    let (tid, cell) = real_sectors[idx % real_sectors.len()];
                    (Some(tid), cell)
                }
                sector => sector,
            };
            let mut effects = FrameEffects::empty();
            if let Some(tid) = target_ent_opt {
                let desired_target =
                    self.gunship_attack_target(gunship_obj, veterancy, tid, sector_cell, rules);
                if cur_mission != Some(MissionType::Attack) || cur_target != Some(desired_target) {
                    let _ = self.apply_megamission_command(
                        gid,
                        MissionType::Attack,
                        Some(desired_target),
                        None,
                        MegaMissionTarget::Null,
                        rules,
                        &mut effects,
                    );
                }
            } else if (cur_mission != Some(MissionType::AttackMove)
                && cur_mission != Some(MissionType::Move))
                || cur_nav_cell != Some(sector_cell)
            {
                let _ = self.apply_megamission_command(
                    gid,
                    MissionType::AttackMove,
                    None,
                    Some(TargetKind::Cell(sector_cell.0, sector_cell.1)),
                    MegaMissionTarget::Null,
                    rules,
                    &mut effects,
                );
            }
        }
    }

    fn gunship_attack_target(
        &self,
        gunship: &ObjectType,
        veterancy: u16,
        tid: u64,
        sector_cell: (u16, u16),
        rules: &RuleSet,
    ) -> TargetKind {
        use crate::sim::combat::combat_weapon::{primary_for_tier, weapon_for_index};

        let warhead = primary_for_tier(gunship, veterancy)
            .and_then(|name| rules.weapon(name))
            .and_then(|weapon| rules.weapon_warhead(weapon));
        let target = self
            .substrate
            .entities
            .get(tid)
            .and_then(|e| rules.object(self.interner.resolve(e.type_ref())));
        // A carrier can deliver fragments even when its own warhead rejects the armor.
        if let (Some(wh), Some(target)) = (warhead, target)
            && !wh.interaction(target.armor_id()).can_fire()
        {
            let secondary_can_fire = weapon_for_index(gunship, veterancy, 1)
                .and_then(|record| record.weapon_id)
                .and_then(|name| rules.weapon(name))
                .filter(|weapon| {
                    weapon.projectile.is_none()
                        || rules.weapon_projectile(weapon).is_some_and(|p| p.ag)
                })
                .and_then(|weapon| rules.weapon_warhead(weapon))
                .is_some_and(|wh| wh.interaction(target.armor_id()).can_fire());
            if !secondary_can_fire {
                return TargetKind::Cell(sector_cell.0, sector_cell.1);
            }
        }
        TargetKind::Entity(tid)
    }

    /// Select up to `4` distinct enemy sectors `(Option<target_entity_id>, sector_cell)` pairwise
    /// separated by `>= min_spacing_cells` (`dx^2 + dy^2 >= min_spacing_cells^2`).
    fn select_dispersed_gunship_sectors(
        &self,
        ai_house: InternedId,
        min_spacing_cells: i32,
        rules: &RuleSet,
    ) -> Vec<(Option<u64>, (u16, u16))> {
        let hostiles = self.collect_hostile_snapshots_for_house(ai_house, rules);
        let mut candidates: Vec<(i64, u64, i32, i32)> = hostiles
            .iter()
            .filter(|h| !h.is_airborne)
            .map(|h| {
                let struct_bonus = if h.is_conyard || h.is_tech_lab || h.is_superweapon {
                    2_500_i64
                } else if h.is_factory || h.category == EntityCategory::Structure {
                    1_200_i64
                } else {
                    0_i64
                };
                let score = struct_bonus + i64::from(h.cost) * 2 + i64::from(h.strength);
                (score, h.id, h.rx, h.ry)
            })
            .collect();
        // Sort highest score first (tie-breaking deterministically by entity ID).
        candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        let min_dist_sq = min_spacing_cells * min_spacing_cells;
        let mut chosen: Vec<(Option<u64>, i32, i32)> = Vec::with_capacity(MAX_GUNSHIP_SECTORS);

        for &(_, tid, rx, ry) in &candidates {
            let far_from_all = chosen.iter().all(|&(_, cx, cy)| {
                let dx = rx - cx;
                let dy = ry - cy;
                dx * dx + dy * dy >= min_dist_sq
            });
            if far_from_all {
                chosen.push((Some(tid), rx, ry));
                if chosen.len() >= MAX_GUNSHIP_SECTORS {
                    break;
                }
            }
        }

        // If fewer than 4 widely separated hostile clusters exist on a compact map, synthesize
        // remaining orbital flank sectors at `±min_spacing_cells` around the primary enemy center
        // so gunships still fan out across 4 wide orbital vectors instead of stacking on 1 point!
        if !chosen.is_empty() && chosen.len() < MAX_GUNSHIP_SECTORS {
            let (_, base_x, base_y) = chosen[0];
            let (min_rx, min_ry, max_rx, max_ry) = self.strategic_airdrop_playfield_cell_box();
            let flank_offsets = [
                (min_spacing_cells, 0),
                (-min_spacing_cells, 0),
                (0, min_spacing_cells),
                (0, -min_spacing_cells),
                (min_spacing_cells, min_spacing_cells),
                (-min_spacing_cells, -min_spacing_cells),
                (min_spacing_cells, -min_spacing_cells),
                (-min_spacing_cells, min_spacing_cells),
            ];
            for (ox, oy) in flank_offsets {
                if chosen.len() >= MAX_GUNSHIP_SECTORS {
                    break;
                }
                let fx = (base_x + ox).clamp(i32::from(min_rx), i32::from(max_rx));
                let fy = (base_y + oy).clamp(i32::from(min_ry), i32::from(max_ry));
                let far_from_all = chosen.iter().all(|&(_, cx, cy)| {
                    let dx = fx - cx;
                    let dy = fy - cy;
                    dx * dx + dy * dy >= min_dist_sq
                });
                if far_from_all {
                    chosen.push((None, fx, fy));
                }
            }
        }

        chosen
            .into_iter()
            .map(|(tid, rx, ry)| (tid, (rx.max(0) as u16, ry.max(0) as u16)))
            .collect()
    }
}

#[cfg(all(test, tests_sim_c_g))]
mod tests {
    use super::*;
    use crate::rules::ruleset::RuleSet;
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiGunnerLoadout, AiMultiGunshipSpawn, AiPeriodicSpawn, AiPresetExt,
        AiProdSpeed, AiRoleWeights, AiTacticalStyle, AiTechTempo, AiTransportPayload,
        AiUnmannedHijackEvent,
    };
    use crate::sim::arena_fixture::{clear_ground_ini, flood, rival_arena_with_size};
    use crate::sim::scenario_session::ScenarioGameMode;
    use crate::sim::world::path_grid_snapshot;

    const DEFAULT_TEST_WEIGHTS: AiRoleWeights = AiRoleWeights {
        infantry: 20,
        light_armor: 25,
        heavy_armor: 35,
        artillery: 15,
        anti_air: 15,
        fighter: 10,
        bomber: 10,
        superweapon: 20,
    };

    const fn make_test_preset(
        id: &'static str,
        side_index: i32,
        ext: &'static AiPresetExt,
    ) -> AiDoctrinePreset {
        AiDoctrinePreset {
            id,
            name_zh: id,
            side_index,
            country_hint: "",
            style: AiTacticalStyle::InfantryArmorCombined,
            tempo: AiTechTempo::T3HighTech,
            preferred_units: &[],
            weights: DEFAULT_TEST_WEIGHTS,
            attack_threshold: 6,
            ext,
        }
    }

    fn advance_sim_ticks(sim: &mut Simulation, rules: &RuleSet, ticks: usize) {
        for _ in 0..ticks {
            let grid = path_grid_snapshot(&sim.map.path_grid).map(|g| (*g).clone());
            let cmds = sim.take_due_commands();
            sim.advance_tick(&cmds, Some(rules), grid.as_ref(), None, 33);
        }
    }

    const MARSHAL_TEST_INI: &str = "\
[General]
FlightLevel=1100
ParachuteMaxFallRate=-3
BaseUnit=MCV

[Countries]
0=Americans
1=Russians
2=Special

[Sides]
GDI=Americans
Nod=Russians

[Americans]
Side=GDI

[Russians]
Side=Nod

[Special]
MultiplayPassive=yes

[Water]
Foot=0%
Track=0%
Wheel=0%
Float=100%
Hover=100%
Amphibious=100%
Buildable=no

[Warheads]
0=APWH
1=PsiWH

[APWH]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%

[PsiWH]
MindControl=yes
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%

[Projectiles]
0=InvisoProj
1=PsiProj

[InvisoProj]
Inviso=yes
AA=yes
AG=yes

[PsiProj]
Inviso=yes
AA=yes
AG=yes

[Weapons]
0=RifleWpn
1=GunSlot0
2=GunSlot1
3=GunSlot2
4=PsiBeam
5=GunshipCannon

[RifleWpn]
Damage=25
ROF=20
Range=5
Projectile=InvisoProj
Speed=100
Warhead=APWH

[GunSlot0]
Damage=30
ROF=30
Range=5
Projectile=InvisoProj
Speed=100
Warhead=APWH

[GunSlot1]
Damage=90
ROF=35
Range=7
Projectile=InvisoProj
Speed=100
Warhead=APWH

[GunSlot2]
Damage=120
ROF=40
Range=8
Projectile=InvisoProj
Speed=100
Warhead=APWH

[PsiBeam]
Damage=3
ROF=25
Range=7
Projectile=PsiProj
Speed=100
Warhead=PsiWH

[GunshipCannon]
Damage=85
ROF=30
Range=9
Projectile=InvisoProj
Speed=100
Warhead=APWH

[BuildingTypes]
0=TEST_CONYARD
1=TEST_BIO_REACTOR
2=TEST_HEAVY_TOWER
3=TEST_DEPLOYED_SWEEPER
4=TEST_TECH_ANCHOR
5=TEST_SHIPYARD
6=TEST_AIRFIELD
7=TEST_GUNSHIP_BEACON

[TEST_CONYARD]
Strength=1000
Armor=concrete
TechLevel=1
Cost=2500
Power=200
ConstructionYard=yes
Factory=BuildingType
Foundation=2x2
Owner=Americans,Russians

[TEST_BIO_REACTOR]
Strength=700
Armor=steel
TechLevel=1
Cost=600
Power=100
ExtraPower=100
InfantryAbsorb=yes
Passengers=5
SizeLimit=1
Foundation=2x2
Owner=Americans,Russians

[TEST_HEAVY_TOWER]
Strength=800
Armor=concrete
TechLevel=5
Cost=1500
Power=-200
Powered=yes
IsBaseDefense=yes
BuildCat=Combat
Primary=GunSlot2
Foundation=2x2
Owner=Americans,Russians

[TEST_DEPLOYED_SWEEPER]
Strength=500
Armor=steel
TechLevel=4
Cost=800
Power=-50
IsBaseDefense=yes
BuildCat=Combat
Primary=GunSlot1
Foundation=1x1
Owner=Americans,Russians

[TEST_TECH_ANCHOR]
Strength=900
Armor=concrete
TechLevel=8
Cost=2000
Foundation=2x2
Owner=Americans,Russians

[TEST_SHIPYARD]
Strength=1000
Armor=steel
TechLevel=3
Cost=1000
Naval=yes
Factory=UnitType
Foundation=2x2
Owner=Americans,Russians

[TEST_AIRFIELD]
Strength=900
Armor=steel
TechLevel=3
Cost=1000
Factory=AircraftType
Helipad=yes
UnitReload=yes
NumberOfDocks=4
Foundation=2x2
Owner=Americans,Russians

[TEST_GUNSHIP_BEACON]
Strength=850
Armor=concrete
TechLevel=9
Cost=1800
Foundation=2x2
Owner=Americans,Russians

[InfantryTypes]
0=TEST_INIT_INF
1=TEST_ELITE_INF_A
2=TEST_ELITE_INF_B
3=TEST_HIJACKER

[TEST_INIT_INF]
Strength=100
Armor=none
TechLevel=1
Cost=100
Speed=4
SpeedType=Foot
Size=1
Primary=RifleWpn
Owner=Americans,Russians
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}

[TEST_ELITE_INF_A]
Strength=160
Armor=plate
TechLevel=5
Cost=450
Speed=5
SpeedType=Foot
Size=1
Primary=RifleWpn
Owner=Americans,Russians
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}

[TEST_ELITE_INF_B]
Strength=170
Armor=plate
TechLevel=6
Cost=500
Speed=5
SpeedType=Foot
Size=1
Primary=RifleWpn
Owner=Americans,Russians
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}

[TEST_HIJACKER]
Strength=120
Armor=none
TechLevel=4
Cost=600
Speed=6
SpeedType=Foot
Size=1
VehicleThief=yes
CanDrive=yes
Owner=Americans,Russians
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}

[VehicleTypes]
0=MCV
1=TEST_FORTRESS_TANK
2=TEST_GUNNER_CAR
3=TEST_HOVER_FERRY
4=TEST_STOLEN_HVY_TANK

[MCV]
Strength=600
Armor=heavy
TechLevel=1
Cost=2500
Speed=4
SpeedType=Track
Size=6
Owner=Americans,Russians
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}

[TEST_FORTRESS_TANK]
Strength=700
Armor=heavy
TechLevel=7
Cost=1800
Speed=5
SpeedType=Track
Size=3
Passengers=2
SizeLimit=1
OpenTopped=yes
Primary=GunSlot1
Owner=Americans,Russians
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}

[TEST_GUNNER_CAR]
Strength=380
Armor=medium
TechLevel=4
Cost=850
Speed=8
SpeedType=Track
Size=3
Gunner=yes
HasTurret=yes
TurretCount=3
WeaponCount=3
Weapon1=GunSlot0
TurretIndex1=0
Weapon2=GunSlot1
TurretIndex2=1
Weapon3=GunSlot2
TurretIndex3=2
Owner=Americans,Russians
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}

[TEST_HOVER_FERRY]
Strength=500
Armor=medium
TechLevel=3
Cost=900
Speed=10
SpeedType=Amphibious
MovementZone=Amphibious
Size=3
Passengers=12
SizeLimit=3
Owner=Americans,Russians
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}

[TEST_STOLEN_HVY_TANK]
Strength=650
Armor=heavy
TechLevel=8
Cost=1600
Speed=6
SpeedType=Track
Size=3
Primary=GunSlot2
Owner=Americans,Russians
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}

[AircraftTypes]
0=TEST_MIND_JET
1=TEST_HEAVY_GUNSHIP

[TEST_MIND_JET]
Strength=320
Armor=light
TechLevel=7
Cost=1400
Speed=14
FlightLevel=900
Ammo=3
Landable=yes
AirportBound=yes
Fighter=yes
Primary=PsiBeam
Dock=TEST_AIRFIELD
Owner=Americans,Russians
Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}

[TEST_HEAVY_GUNSHIP]
Strength=650
Armor=medium
TechLevel=9
Cost=2200
Speed=10
FlightLevel=1000
Landable=no
AirportBound=no
Primary=GunshipCannon
Owner=Americans,Russians
Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}
";

    fn setup_marshal_world(size: u16) -> (Simulation, RuleSet, InternedId, InternedId, InternedId) {
        let rules = RuleSet::from_ini(&clear_ground_ini(MARSHAL_TEST_INI))
            .expect("valid marshal test rules");
        setup_marshal_world_with_rules(size, rules, (size - 8, size - 8))
    }

    fn setup_marshal_world_with_rules(
        size: u16,
        rules: RuleSet,
        enemy_pos: (u16, u16),
    ) -> (Simulation, RuleSet, InternedId, InternedId, InternedId) {
        let mut sim = rival_arena_with_size(&rules, 77, size);
        sim.set_playfield_bounds_for_test(Some(crate::sim::cell_rect::PlayfieldBounds {
            base: i32::from(size),
            off_fc: -256,
            off_100: -256,
            off_104: 512,
            off_108: 512,
        }));
        sim.set_playfield_size_height_for_test(Some(i32::from(size)));
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.session.set_game_mode(ScenarioGameMode::Skirmish);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);

        let human = sim.interner.intern("Americans");
        let enemy = sim.interner.intern("Russians");
        let ai = sim.interner.intern("AllyAI_1");
        let special = sim.interner.intern("Special");
        sim.houses
            .register(HouseState::new(ai, 0, Some(human), false, 50_000, 10));
        sim.houses
            .register(HouseState::new(special, 0, Some(special), false, 0, 1));
        sim.session.set_current_house_for_test(Some(human));
        sim.houses.get_mut(&human).unwrap().set_is_human_for_test(true);
        let mut effects = FrameEffects::empty();
        sim.make_ally(human, ai, &rules, None, &mut effects, false);
        sim.make_ally(ai, human, &rules, None, &mut effects, false);
        sim.activate_sandbox(human);
        sim.debug_tools.helper_ai_houses.push(ai);

        sim.spawn_object_at_height("TEST_CONYARD", human, 4, 4, 0, 0, &rules)
            .expect("human conyard");
        sim.spawn_object_at_height("TEST_CONYARD", enemy, enemy_pos.0, enemy_pos.1, 0, 0, &rules)
            .expect("enemy conyard");
        sim.spawn_object_at_height("TEST_CONYARD", ai, 10, 6, 0, 0, &rules)
            .expect("ai conyard");

        (sim, rules, human, ai, enemy)
    }

    #[test]
    fn offline_defense_power_drain_sync_and_bio_reactor_infantry_absorb_payload_produce_full_power()
    {
        static BIO_PAYLOAD: [AiTransportPayload; 1] = [AiTransportPayload {
            transport_type: "TEST_BIO_REACTOR",
            passengers: &[("TEST_INIT_INF", 5)],
            overcapacity: true,
            replace_initial_payload: false,
        }];
        static EXT: AiPresetExt = AiPresetExt {
            defense_power_drain_pct: 20,
            transport_payloads: &BIO_PAYLOAD,
            ..AiPresetExt::EMPTY
        };
        static PRESET: AiDoctrinePreset = make_test_preset("test_bastion_bio_power", 0, &EXT);

        let (mut sim, rules, _human, ai, _enemy) = setup_marshal_world(48);
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &PRESET);

        // Spawn 1 bio-reactor (base 100 + 5*100 = 600 output once 5 infantry absorbed)
        // and 2 heavy defense towers (raw -200 each -> scaled to -40 each at 20% = -80 total drain).
        let reactor_id = sim
            .spawn_object_at_height("TEST_BIO_REACTOR", ai, 14, 6, 0, 0, &rules)
            .expect("bio reactor");
        sim.spawn_object_at_height("TEST_HEAVY_TOWER", ai, 18, 6, 0, 0, &rules)
            .expect("tower 1");
        sim.spawn_object_at_height("TEST_HEAVY_TOWER", ai, 18, 10, 0, 0, &rules)
            .expect("tower 2");

        advance_sim_ticks(&mut sim, &rules, 4);

        let reactor = sim.substrate.entities.get(reactor_id).expect("reactor");
        assert_eq!(
            reactor.passenger_role().passenger_count(),
            5,
            "bio-reactor must absorb all 5 configured infantry passengers"
        );

        let power = sim.power_states.get(&ai).expect("ai power state");
        // ConYard (200) + BioReactor (100 base + 5 * 100 ExtraPower = 600) = 800 output!
        assert_eq!(
            power.total_output(),
            800,
            "InfantryAbsorb bio-reactor must immediately contribute full Power + 5 * ExtraPower"
        );
        // 2 * 200 raw defense drain scaled by 20% = 80 total drain!
        assert_eq!(
            power.total_drain(),
            80,
            "defense_power_drain_pct=20 must cut AI defense tower drain by -80% (400 -> 80)"
        );

        // Dismissing dynamic AIs clears `offline_preset_ext`.
        let _ = sim.trainer_dismiss_all_dynamic_ais(&rules);
        assert!(
            sim.power_states
                .get(&ai)
                .and_then(|p| p.offline_preset_ext())
                .is_none(),
            "dismissing dynamic AI must clear offline_preset_ext back to None"
        );
    }

    #[test]
    fn replace_initial_payload_evicts_stock_riders_and_gunner_loadout_picks_whitelisted_turret() {
        static PAYLOADS: [AiTransportPayload; 1] = [AiTransportPayload {
            transport_type: "TEST_FORTRESS_TANK",
            passengers: &[("TEST_ELITE_INF_A", 3), ("TEST_ELITE_INF_B", 3)],
            overcapacity: true,
            replace_initial_payload: true,
        }];
        static SLOTS: [u8; 2] = [1, 2];
        static GUNNERS: [AiGunnerLoadout; 1] = [AiGunnerLoadout {
            unit_type: "TEST_GUNNER_CAR",
            weapon_slots: &SLOTS,
        }];
        static EXT: AiPresetExt = AiPresetExt {
            transport_payloads: &PAYLOADS,
            gunner_loadouts: &GUNNERS,
            ..AiPresetExt::EMPTY
        };
        static PRESET: AiDoctrinePreset = make_test_preset("test_replace_and_gunner", 0, &EXT);

        let (mut sim, rules, _human, ai, _enemy) = setup_marshal_world(48);
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &PRESET);

        let tank_id = sim
            .spawn_object_at_height("TEST_FORTRESS_TANK", ai, 16, 12, 0, 0, &rules)
            .expect("fortress tank");
        // Pre-populate 2 stock initial passengers (`TEST_INIT_INF`) before the general-AI tick runs.
        sim.board_transport_payload(tank_id, ai, &[("TEST_INIT_INF", 2)], false, &rules);
        // Remove from `payload_initialized_transports` to simulate native InitialPayload at construction.
        sim.debug_tools
            .general_ai
            .payload_initialized_transports
            .remove(&tank_id);
        assert_eq!(
            sim.substrate
                .entities
                .get(tank_id)
                .unwrap()
                .passenger_role()
                .passenger_count(),
            2
        );

        let mut gunner_cars = Vec::new();
        for idx in 0..4_u16 {
            let cid = sim
                .spawn_object_at_height("TEST_GUNNER_CAR", ai, 14 + idx * 2, 16, 0, 0, &rules)
                .expect("gunner car");
            assert_eq!(
                sim.substrate.entities.get(cid).unwrap().current_weapon_number(),
                0
            );
            gunner_cars.push(cid);
        }

        advance_sim_ticks(&mut sim, &rules, 2);

        let tank = sim.substrate.entities.get(tank_id).expect("fortress tank");
        let riders = tank.passenger_role().cargo().expect("cargo").passengers();
        assert_eq!(
            riders.len(),
            6,
            "replace_initial_payload=true + overcapacity=true must evict 2 stock riders and board 3+3=6 elite riders"
        );
        for &rid in riders {
            let rtype = sim
                .interner
                .resolve(sim.substrate.entities.get(rid).unwrap().type_ref());
            assert_ne!(
                rtype, "TEST_INIT_INF",
                "stock initial passenger must be completely evicted and despawned"
            );
            assert!(matches!(rtype, "TEST_ELITE_INF_A" | "TEST_ELITE_INF_B"));
        }

        let car_obj = rules.object("TEST_GUNNER_CAR").unwrap();
        for cid in gunner_cars {
            let car = sim.substrate.entities.get(cid).unwrap();
            assert!(
                matches!(car.current_weapon_number(), 1 | 2),
                "gunner_loadouts must switch Gunner=yes vehicle out of slot 0 into [1, 2], got {}",
                car.current_weapon_number()
            );
            assert_eq!(
                car.current_turret_index(),
                car_obj
                    .gunner_turrets
                    .turret_for_weapon(car.current_weapon_number()),
                "turret index must sync with selected gunner weapon mode"
            );
        }
    }

    #[test]
    fn overloaded_amphibious_ferry_carries_2x_vehicles_across_water_and_unloads_onto_enemy_beachhead()
    {
        static FERRY_COMP: [(&str, u8); 2] = [("TEST_FORTRESS_TANK", 4), ("TEST_GUNNER_CAR", 4)];
        static PERIODIC: [AiPeriodicSpawn; 1] = [AiPeriodicSpawn {
            anchor_buildings: &["TEST_SHIPYARD"],
            composition: &FERRY_COMP,
            interval_frames: 60,
            maintain_count: false,
            ferry_transport_type: "TEST_HOVER_FERRY",
            ..AiPeriodicSpawn::EMPTY
        }];
        static TANK_PAYLOAD: [AiTransportPayload; 1] = [AiTransportPayload {
            transport_type: "TEST_FORTRESS_TANK",
            passengers: &[("TEST_ELITE_INF_A", 4)],
            overcapacity: true,
            replace_initial_payload: true,
        }];
        static SLOTS: [u8; 1] = [2];
        static GUNNERS: [AiGunnerLoadout; 1] = [AiGunnerLoadout {
            unit_type: "TEST_GUNNER_CAR",
            weapon_slots: &SLOTS,
        }];
        static EXT: AiPresetExt = AiPresetExt {
            transport_payloads: &TANK_PAYLOAD,
            gunner_loadouts: &GUNNERS,
            building_periodic_spawns: &PERIODIC,
            ..AiPresetExt::EMPTY
        };
        static PRESET: AiDoctrinePreset = make_test_preset("test_naval_hover_ferry", 0, &EXT);

        let (mut sim, rules, _human, ai, enemy) = setup_marshal_world(48);
        // Flood a water strait from y=28..=32 inside SizeDiamond(48, 48) (`x + y > 48`) and place
        // an enemy beachhead post at (30, 38) on the south shore so the amphibious ferry crosses
        // real water and unloads all 8 vehicles onto the dry beachhead!
        flood(
            &mut sim,
            &rules,
            48,
            (28..=32_u16).flat_map(|y| (18..=45_u16).map(move |x| (x, y))),
        );
        sim.spawn_object_at_height("TEST_SHIPYARD", ai, 28, 29, 0, 0, &rules)
            .expect("ai shipyard in water");
        sim.spawn_object_at_height("TEST_TECH_ANCHOR", enemy, 30, 38, 0, 0, &rules)
            .expect("enemy coastal beachhead post");
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &PRESET);

        let mut saw_overloaded_24_size_ferry = false;
        for _ in 0..260 {
            advance_sim_ticks(&mut sim, &rules, 1);
            for (&fid, run) in &sim.debug_tools.marshal_events.active_ferries {
                if run.ai_house == ai
                    && let Some(fe) = sim.substrate.entities.get(fid)
                    && let Some(cargo) = fe.passenger_role().cargo()
                    && cargo.count() == 8
                    && cargo.total_size() == 24
                {
                    saw_overloaded_24_size_ferry = true;
                }
            }
        }
        assert!(
            saw_overloaded_24_size_ferry,
            "12-slot hover ferry must overload to 2x size capacity (8 vehicles * Size 3 = 24)"
        );

        let landed_fortresses: Vec<u64> = sim
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == ai
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && sim.interner.resolve(e.type_ref()) == "TEST_FORTRESS_TANK"
            })
            .map(|e| e.stable_id())
            .collect();
        let landed_gunners: Vec<u64> = sim
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == ai
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && sim.interner.resolve(e.type_ref()) == "TEST_GUNNER_CAR"
            })
            .map(|e| e.stable_id())
            .collect();
        assert!(
            landed_fortresses.len() >= 4 && landed_gunners.len() >= 4,
            "overloaded hover ferry must disembark all 4 fortress tanks + 4 gunner cars onto enemy beachhead (got {} + {})",
            landed_fortresses.len(),
            landed_gunners.len()
        );
        assert!(
            landed_fortresses.iter().all(|&id| {
                sim.substrate
                    .entities
                    .get(id)
                    .unwrap()
                    .passenger_role()
                    .passenger_count()
                    == 4
            }),
            "unloaded fortress tanks must immediately populate their overcapacity OpenTopped riders"
        );
        assert!(
            landed_gunners
                .iter()
                .all(|&id| sim.substrate.entities.get(id).unwrap().current_weapon_number() == 2),
            "unloaded gunner cars must retain their whitelisted gunner weapon slot"
        );
    }

    #[test]
    fn spawn_at_frontline_defense_and_drop_pod_frontline_deploy_at_forward_perimeter() {
        static PERIODIC: [AiPeriodicSpawn; 2] = [
            AiPeriodicSpawn {
                anchor_buildings: &["TEST_TECH_ANCHOR"],
                composition: &[("TEST_DEPLOYED_SWEEPER", 2)],
                interval_frames: 60,
                maintain_count: true,
                spawn_at_frontline_defense: true,
                ..AiPeriodicSpawn::EMPTY
            },
            AiPeriodicSpawn {
                anchor_buildings: &["TEST_TECH_ANCHOR"],
                composition: &[("TEST_ELITE_INF_A", 3), ("TEST_ELITE_INF_B", 2)],
                interval_frames: 60,
                maintain_count: false,
                drop_pod_frontline: true,
                ..AiPeriodicSpawn::EMPTY
            },
        ];
        static EXT: AiPresetExt = AiPresetExt {
            building_periodic_spawns: &PERIODIC,
            ..AiPresetExt::EMPTY
        };
        static PRESET: AiDoctrinePreset = make_test_preset("test_frontline_def_and_pod", 0, &EXT);

        let (mut sim, rules, _human, ai, _enemy) = setup_marshal_world(56);
        // Rear tech building at (10, 10), forward heavy defense tower pushed up to (30, 30) near enemy (48, 48).
        sim.spawn_object_at_height("TEST_TECH_ANCHOR", ai, 10, 10, 0, 0, &rules)
            .expect("rear tech anchor");
        sim.spawn_object_at_height("TEST_HEAVY_TOWER", ai, 30, 30, 0, 0, &rules)
            .expect("forward defense node");

        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &PRESET);

        advance_sim_ticks(&mut sim, &rules, 70);

        let sweepers: Vec<(u16, u16)> = sim
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == ai
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && sim.interner.resolve(e.type_ref()) == "TEST_DEPLOYED_SWEEPER"
            })
            .map(|e| (e.position.rx(), e.position.ry()))
            .collect();
        assert_eq!(
            sweepers.len(),
            2,
            "spawn_at_frontline_defense with maintain_count=true must deploy exact 2 sweeper towers"
        );
        for (sx, sy) in sweepers {
            let cheb_fwd = (i32::from(sx) - 30).abs().max((i32::from(sy) - 30).abs());
            assert!(
                (2..=8).contains(&cheb_fwd),
                "deployed sweeper ({sx}, {sy}) must be placed around forward defense node (30, 30), not rear base (10, 10)"
            );
        }

        let pod_troops: Vec<(u16, u16)> = sim
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == ai
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && matches!(
                        sim.interner.resolve(e.type_ref()),
                        "TEST_ELITE_INF_A" | "TEST_ELITE_INF_B"
                    )
            })
            .map(|e| (e.position.rx(), e.position.ry()))
            .collect();
        assert!(
            pod_troops.len() >= 5,
            "drop_pod_frontline must insert all 5 synchro-elite infantry near enemy frontline"
        );
        for (px, py) in pod_troops {
            let cheb_enemy = (i32::from(px) - 48).abs().max((i32::from(py) - 48).abs());
            assert!(
                cheb_enemy <= 16,
                "drop-pod trooper ({px}, {py}) must insert near enemy frontline (48, 48)"
            );
        }
    }

    #[test]
    fn unmanned_hijack_event_spawns_driver_killed_hull_and_paradropped_hijacker_captures_it() {
        static CANDIDATES: [&str; 1] = ["TEST_STOLEN_HVY_TANK"];
        static HIJACK_EVENTS: [AiUnmannedHijackEvent; 1] = [AiUnmannedHijackEvent {
            anchor_buildings: &["TEST_TECH_ANCHOR"],
            hijacker_type: "TEST_HIJACKER",
            candidate_vehicles: &CANDIDATES,
            interval_frames: 60,
            count: 2,
        }];
        static EXT: AiPresetExt = AiPresetExt {
            unmanned_hijack_events: &HIJACK_EVENTS,
            ..AiPresetExt::EMPTY
        };
        static PRESET: AiDoctrinePreset = make_test_preset("test_unmanned_hijack", 0, &EXT);

        let (mut sim, rules, _human, ai, _enemy) = setup_marshal_world(48);
        sim.spawn_object_at_height("TEST_TECH_ANCHOR", ai, 14, 14, 0, 0, &rules)
            .expect("hijack anchor");
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &PRESET);

        let mut saw_unmanned_hull = false;
        for _ in 0..160 {
            advance_sim_ticks(&mut sim, &rules, 1);
            if sim.substrate.entities.values().any(|e| {
                sim.interner.resolve(e.type_ref()) == "TEST_STOLEN_HVY_TANK"
                    && e.owner() != ai
                    && e.driver_killed()
            }) {
                saw_unmanned_hull = true;
            }
        }
        assert!(
            saw_unmanned_hull,
            "unmanned_hijack_events must initially spawn candidate vehicle in genuine driver_killed neutral state"
        );

        let captured_tanks: Vec<u64> = sim
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == ai
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.driver_killed()
                    && sim.interner.resolve(e.type_ref()) == "TEST_STOLEN_HVY_TANK"
            })
            .map(|e| e.stable_id())
            .collect();
        assert!(
            captured_tanks.len() >= 2,
            "paradropped hijackers must capture unmanned hulls for the AI house and restore drivers (got {})",
            captured_tanks.len()
        );
    }

    #[test]
    fn hit_and_run_mind_jet_aborts_attack_and_rtbs_immediately_upon_capturing_single_victim() {
        static MIND_JETS: [&str; 1] = ["TEST_MIND_JET"];
        static EXT: AiPresetExt = AiPresetExt {
            seizer_hit_and_run_units: &MIND_JETS,
            ..AiPresetExt::EMPTY
        };
        static PRESET: AiDoctrinePreset = make_test_preset("test_mind_jet_rtb", 0, &EXT);

        let (mut sim, rules, _human, ai, enemy) = setup_marshal_world(48);
        sim.spawn_object_at_height("TEST_AIRFIELD", ai, 8, 10, 0, 0, &rules)
            .expect("ai airfield with 4 docks");
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &PRESET);

        let jet_id = sim
            .spawn_object_at_height("TEST_MIND_JET", ai, 20, 20, 0, 0, &rules)
            .expect("mind-control jet");
        let mut effects = FrameEffects::empty();
        sim.set_object_height(jet_id, 900, &rules, &mut effects);

        let enemy_tank_a = sim
            .spawn_object_at_height("TEST_STOLEN_HVY_TANK", enemy, 26, 26, 0, 0, &rules)
            .expect("enemy tank A");
        let enemy_tank_b = sim
            .spawn_object_at_height("TEST_STOLEN_HVY_TANK", enemy, 28, 26, 0, 0, &rules)
            .expect("enemy tank B");

        // 1. With 0 victims controlled, hit-and-run jet acquires a mind-controllable enemy tank.
        advance_sim_ticks(&mut sim, &rules, 2);
        let jet = sim.substrate.entities.get(jet_id).unwrap();
        assert!(
            matches!(
                jet.attack_target.target(),
                Some(TargetKind::Entity(id)) if id == enemy_tank_a || id == enemy_tank_b
            ),
            "with 0 victims, hit-and-run jet must hunt mind-controllable enemy vehicles"
        );

        // 2. Capture 1 victim while `Ammo` is still 2 (> 0): on the very next tick the jet must
        //    clear its attack target and immediately RTB (`Enter` / `Move` to airfield) instead
        //    of lingering to spend remaining ammo on `enemy_tank_b`!
        assert!(
            sim.capture_unit(jet_id, enemy_tank_a, &rules, None, &mut effects),
            "mind control capture_unit must bind enemy_tank_a to jet_id's capture_manager"
        );
        assert!(sim.unit_controls_live_mind_victim(jet_id));

        advance_sim_ticks(&mut sim, &rules, 2);
        let jet_after = sim.substrate.entities.get(jet_id).unwrap();
        assert_eq!(
            jet_after.attack_target.target(),
            None,
            "hit-and-run jet controlling >= 1 live victim must immediately clear its attack target"
        );
        let m = jet_after
            .mission
            .queued()
            .known()
            .or_else(|| jet_after.mission.current().known());
        assert!(
            matches!(m, Some(MissionType::Enter | MissionType::Move)),
            "hit-and-run jet controlling >= 1 live victim must immediately RTB / dock at airfield, got {m:?}"
        );
    }

    const AIRBURST_INI: &str = "
[TEST_CONYARD]
Strength=30000
[TEST_HEAVY_GUNSHIP]
CanPassiveAquire=no
CanRetaliate=no
FlightLevel=1500
Sight=0
Selectable=no
Landable=no
Speed=20
Spawned=yes
ROT=1
Ammo=8
Fighter=yes
ConsideredAircraft=yes
Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}
MovementZone=Fly
Primary=TEST_CARRIER
[TEST_CARRIER]
Damage=1
ROF=30
Range=12
MinimumRange=8
Speed=100
OmniFire=yes
ProjectileRange=20
Projectile=TEST_SHELL
Warhead=TEST_INERT
[TEST_SHELL]
AA=no
AG=yes
Ranged=no
Proximity=no
ROT=1
Acceleration=60
Dropping=yes
Airburst=yes
AirburstWeapon=TEST_FRAGMENT
Cluster=2
RetargetAccuracy=0
Splits=yes
CourseLockDuration=1
[TEST_FRAGMENT]
Damage=150
ROF=50
Range=20
Burst=1
Speed=100
Projectile=TEST_SHARD
Warhead=TEST_BLAST
[TEST_SHARD]
Arm=2
Proximity=no
Ranged=yes
AA=no
AG=yes
ROT=15
Acceleration=10
CourseLockDuration=1
[Warheads]
2=TEST_INERT
3=TEST_BLAST
[TEST_INERT]
Verses=0%,0%,0%,0%,0%,0%,0%,0%,0%,0%,0%
[TEST_BLAST]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
CellSpread=2.2
";

    const SINGLE_GUNSHIP_RULE: AiMultiGunshipSpawn = AiMultiGunshipSpawn {
        anchor_buildings: &["TEST_GUNSHIP_BEACON"],
        gunship_type: "TEST_HEAVY_GUNSHIP",
        wave_count: 1,
        max_alive: 1,
        min_sector_spacing_cells: 14,
        interval_frames: 60,
    };

    static SINGLE_GUNSHIP: AiDoctrinePreset = make_test_preset(
        "test_single_gunship",
        0,
        &AiPresetExt {
            multi_gunship_spawns: &[SINGLE_GUNSHIP_RULE],
            ..AiPresetExt::EMPTY
        },
    );

    fn airburst_gunship_world() -> (Simulation, RuleSet, InternedId, InternedId) {
        let mut ini = clear_ground_ini(MARSHAL_TEST_INI);
        ini.merge(&crate::rules::ini_parser::IniFile::from_str(AIRBURST_INI));
        let rules = RuleSet::from_ini(&ini).unwrap();
        // Place the sole enemy structure at the center of a 64x64 diamond playfield on a 128x128
        // grid so a wide ROT=1 strafe orbit stays inside bounds until ammo runs dry, then visibly
        // enters Retreat and exits across the real map edge.
        let (mut sim, rules, _, ai, enemy) = setup_marshal_world_with_rules(128, rules, (64, 64));
        sim.set_playfield_bounds_for_test(Some(
            crate::sim::cell_rect::PlayfieldBounds::from_raw_local_size(64, 64, [2, 4, 60, 54]),
        ));
        sim.set_playfield_size_height_for_test(Some(64));
        sim.spawn_object_at_height("TEST_GUNSHIP_BEACON", ai, 52, 56, 0, 0, &rules)
            .expect("gunship beacon");
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &SINGLE_GUNSHIP);
        (sim, rules, ai, enemy)
    }

    #[test]
    fn multi_gunship_blind_airburst_wave_attacks_the_only_hostile_sector() {
        static PAIR: AiDoctrinePreset = make_test_preset(
            "test_gunship_pair",
            0,
            &AiPresetExt {
                multi_gunship_spawns: &[AiMultiGunshipSpawn {
                    wave_count: 2,
                    max_alive: 2,
                    ..SINGLE_GUNSHIP_RULE
                }],
                ..AiPresetExt::EMPTY
            },
        );
        let (mut sim, rules, ai, enemy) = airburst_gunship_world();
        sim.debug_tools.general_ai.test_house_presets.insert(ai, &PAIR);
        let target = sim
            .substrate
            .entities
            .values()
            .find(|e| e.owner() == enemy)
            .unwrap();
        let cell = TargetKind::Cell(target.position.rx(), target.position.ry());
        advance_sim_ticks(&mut sim, &rules, 62);
        let spawned = &sim.debug_tools.marshal_events.marshal_spawned_gunships;
        assert_eq!(spawned.len(), 2);
        for &gid in spawned.keys() {
            let gunship = sim.substrate.entities.get(gid).unwrap();
            assert_eq!(
                gunship
                    .mission
                    .queued()
                    .known()
                    .or_else(|| gunship.mission.effective().known()),
                Some(MissionType::Attack)
            );
            assert_eq!(gunship.attack_target.target(), Some(cell));
        }
    }

    #[test]
    fn multi_gunship_airburst_damages_structure_and_retires_when_empty() {
        let (mut sim, rules, ai, enemy) = airburst_gunship_world();
        let target = sim
            .substrate
            .entities
            .values()
            .find(|e| e.owner() == enemy)
            .unwrap();
        let tid = target.stable_id();
        let initial_hp = target.health.current();
        let target_cell = TargetKind::Cell(target.position.rx(), target.position.ry());
        advance_sim_ticks(&mut sim, &rules, 62);
        let gunship = sim
            .substrate
            .entities
            .values()
            .find(|e| e.owner() == ai && sim.interner.resolve(e.type_ref()) == "TEST_HEAVY_GUNSHIP")
            .expect("marshal gunship");
        let gid = gunship.stable_id();
        assert!(gunship.is_mission_only());
        assert_eq!(gunship.attack_target.target(), Some(target_cell));
        assert_eq!(gunship.ammo().unwrap().current(), 8);

        let mut carriers = BTreeSet::new();
        let mut fragments = false;
        let mut retreating = false;
        for _ in 0..4500 {
            advance_sim_ticks(&mut sim, &rules, 1);
            let Some(gunship) = sim.substrate.entities.get(gid) else {
                break;
            };
            let mission = gunship.mission.effective().known();
            let queued = gunship.mission.queued().known();
            let in_retreat = queued == Some(MissionType::Retreat)
                || mission == Some(MissionType::Retreat);
            if retreating {
                assert!(in_retreat, "depleted gunship abandoned Retreat");
            }
            if in_retreat {
                assert_eq!(gunship.ammo().unwrap().current(), 0);
                assert_ne!(queued, Some(MissionType::Attack));
                retreating = true;
            }
            for (&shot_id, shot) in sim.projectiles.iter() {
                let Some(id) = shot.payload().projectile_type() else {
                    continue;
                };
                match sim.interner.resolve(id) {
                    "TEST_SHELL" => {
                        carriers.insert(shot_id);
                    }
                    "TEST_SHARD" => fragments = true,
                    _ => {}
                }
            }
        }
        assert!(
            carriers.len() >= 8,
            "observed {} carrier shells",
            carriers.len()
        );
        assert!(fragments, "carrier did not release shards");
        assert!(sim.substrate.entities.get(tid).unwrap().health.current() < initial_hp);
        assert!(retreating, "empty gunship never entered Retreat");
        assert!(
            sim.substrate.entities.get(gid).is_none(),
            "gunship never left the map"
        );
    }

    #[test]
    fn multi_gunship_preserves_superweapon_cell_attack_and_spawn_slot() {
        use crate::sim::superweapon::paradrop::{Payload, send_planes};

        let (mut sim, rules, ai, _) = airburst_gunship_world();
        let cell = (56, 60);
        assert!(send_planes(
            &mut sim,
            &rules,
            ai,
            "TEST_HEAVY_GUNSHIP",
            MissionType::Attack,
            cell,
            Payload::None,
            &mut FrameEffects::empty(),
        ));
        let loan = sim
            .substrate
            .entities
            .values()
            .find(|e| e.owner() == ai && sim.interner.resolve(e.type_ref()) == "TEST_HEAVY_GUNSHIP")
            .expect("superweapon gunship");
        let gid = loan.stable_id();
        let target = Some(TargetKind::Cell(cell.0, cell.1));
        assert!(loan.is_mission_only());
        // Native CreateAir65EA5C replaces the initial queued Attack with Hunt on unlimbo
        // while keeping the designated Cell target intact.
        let queued = loan.mission.queued();
        let effective = loan.mission.effective();
        assert_eq!(effective.known(), Some(MissionType::Hunt));
        assert_eq!(loan.attack_target.target(), target);

        sim.tick_multi_gunship_spawns_and_sectors(&[ai], 60, &rules);
        let loan = sim.substrate.entities.get(gid).unwrap();
        assert_eq!(loan.mission.queued(), queued);
        assert_eq!(loan.mission.effective(), effective);
        assert_eq!(loan.attack_target.target(), target);
        let spawned = &sim.debug_tools.marshal_events.marshal_spawned_gunships;
        assert_eq!(spawned.len(), 1, "loan consumed the marshal spawn slot");
        assert!(!spawned.contains_key(&gid));
    }

    #[test]
    fn multi_gunship_spawns_respect_max_alive_and_disperse_across_four_distinct_14_cell_sectors() {
        static GUNSHIP_RULES: [AiMultiGunshipSpawn; 1] = [AiMultiGunshipSpawn {
            anchor_buildings: &["TEST_GUNSHIP_BEACON"],
            gunship_type: "TEST_HEAVY_GUNSHIP",
            wave_count: 4,
            max_alive: 8,
            min_sector_spacing_cells: 14,
            interval_frames: 60,
        }];
        static EXT: AiPresetExt = AiPresetExt {
            multi_gunship_spawns: &GUNSHIP_RULES,
            ..AiPresetExt::EMPTY
        };
        static PRESET: AiDoctrinePreset = make_test_preset("test_gunship_4_sectors", 0, &EXT);

        let (mut sim, rules, _human, ai, enemy) = setup_marshal_world(64);
        sim.spawn_object_at_height("TEST_GUNSHIP_BEACON", ai, 10, 12, 0, 0, &rules)
            .expect("beacon 1");
        sim.spawn_object_at_height("TEST_GUNSHIP_BEACON", ai, 14, 12, 0, 0, &rules)
            .expect("beacon 2");

        // Place 4 spread enemy sector structures pairwise separated by >= 18 cells (> 14 cells):
        // (12, 48), (34, 48), (54, 30), and the enemy ConYard at (56, 56).
        sim.spawn_object_at_height("TEST_TECH_ANCHOR", enemy, 12, 48, 0, 0, &rules)
            .expect("sector A");
        sim.spawn_object_at_height("TEST_TECH_ANCHOR", enemy, 34, 48, 0, 0, &rules)
            .expect("sector B");
        sim.spawn_object_at_height("TEST_TECH_ANCHOR", enemy, 54, 30, 0, 0, &rules)
            .expect("sector C");

        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &PRESET);

        // Wave 1 at frame 60 -> 4 gunships; Wave 2 at frame 120 -> 8 gunships; Wave 3 at frame 180 -> still capped at 8!
        advance_sim_ticks(&mut sim, &rules, 195);

        let gunships: Vec<u64> = sim
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == ai
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && sim.interner.resolve(e.type_ref()) == "TEST_HEAVY_GUNSHIP"
            })
            .map(|e| e.stable_id())
            .collect();
        assert_eq!(
            gunships.len(),
            8,
            "multi_gunship_spawns must spawn waves of 4 up to max_alive = 8 and never exceed 8"
        );

        let mut distinct_targets: BTreeSet<u64> = BTreeSet::new();
        for &gid in &gunships {
            let g = sim.substrate.entities.get(gid).unwrap();
            if let Some(TargetKind::Entity(tid)) = g.attack_target.target() {
                distinct_targets.insert(tid);
            }
        }
        assert_eq!(
            distinct_targets.len(),
            4,
            "8 gunships must disperse across all 4 distinct >=14-cell separated enemy sectors instead of stacking on 1 target"
        );

        let target_coords: Vec<(i32, i32)> = distinct_targets
            .iter()
            .map(|&tid| {
                let t = sim.substrate.entities.get(tid).unwrap();
                (i32::from(t.position.rx()), i32::from(t.position.ry()))
            })
            .collect();
        for i in 0..target_coords.len() {
            for j in (i + 1)..target_coords.len() {
                let dx = target_coords[i].0 - target_coords[j].0;
                let dy = target_coords[i].1 - target_coords[j].1;
                assert!(
                    dx * dx + dy * dy >= 14 * 14,
                    "sector targets {:?} and {:?} must be separated by >= 14 cells",
                    target_coords[i],
                    target_coords[j]
                );
            }
        }
    }
}
