// Modified for IronSandbox (2026-12-18) — GPLv3-only
//! Player + AI Marshal Dual-Use Mass Strategic Airdrop Division (`战役级大规模空降部队`):
//! - `Simulation::trainer_launch_strategic_airdrop(plane_count, use_custom_squad, target_cell, rules)`
//!   for the `Ctrl+Alt+C` sandbox console (`8` or `10` cargo planes, camera-center or map-click),
//! - Periodic `AiPresetExt::strategic_airdrop` (`AiStrategicAirdropRule`) for AI Air Marshals.
//!
//! Spawns `8` or `10` faction cargo planes from the nearest map edge in a double-column V-wedge
//! transverse echelon formation (lateral lane spacing + staggered longitudinal entry depth and
//! `5`-frame / `0.33s` inter-plane drop stagger) at real airborne flight altitude (100% AA
//! interceptable), carrying a `3 : 1` Infantry : Light-Vehicle assault division (`6` infantry +
//! `2` T1/T2 light vehicles per plane -> `60` infantry + `20` light vehicles for 10 planes),
//! paradropping onto scattered `4..=8`-cell validated dry ground cells (strictly avoiding water,
//! cliffs, rocks, bridges, and building footprints), and exiting cleanly off the far map edge.
//!
//! Strictly offline-gated (`DebugSessionContext::Offline` and non-lockstep), deterministic
//! (`BTreeMap`/`BTreeSet` + integer math only), and driven purely by generic `RuleSet` attributes.

use std::collections::{BTreeMap, BTreeSet};

use crate::map::cell_index::NativeCellIdentity;
use crate::map::entities::EntityCategory;
use crate::map::resolved_terrain::NativeCellQuery;
use crate::map::terrain::TacticalCellLookup;
use crate::rules::locomotor_type::SpeedType;
use crate::rules::object_type::{ObjectCategory, ObjectType};
use crate::rules::ruleset::RuleSet;
use crate::rules::terrain_rules::LandType;
use crate::sim::ai_doctrine::{AiProdSpeed, active_profile_tuning_for_rules};
use crate::sim::combat::TargetKind;
use crate::sim::command::MegaMissionTarget;
use crate::sim::components::{DriveCoord, NavTargetRef};
use crate::sim::intern::InternedId;
use crate::sim::mission::{MissionId, MissionType};
use crate::sim::movement::locomotor::MovementLayer;
use crate::sim::passenger::{DepartureFailure, DepartureRoute, add_cargo_members, depart_cargo_head};
use crate::sim::world::{FrameEffects, Simulation, UninitContext};

use super::{DebugSessionContext, DebugToolsError, trainer_write_owner};

/// Default infantry passengers per strategic cargo plane (`3 : 1` ratio -> `6` inf + `2` veh).
const STRATEGIC_INFANTRY_PER_PLANE: usize = 6;
/// Default light-vehicle passengers per strategic cargo plane (`3 : 1` ratio -> `6` inf + `2` veh).
const STRATEGIC_VEHICLES_PER_PLANE: usize = 2;
/// Stagger delay in frames (`5` frames = `0.33s` at 15 FPS, inside `0.25~0.5s`) between planes.
const STRATEGIC_ECHELON_STAGGER_FRAMES: u32 = 5;
/// Frames between consecutive parachute releases from one plane while overflying its drop corridor.
const STRATEGIC_PLANE_DROP_CADENCE_FRAMES: u32 = 2;
/// Transverse lateral lane offsets (in cells) forming a symmetric 2-column V-wedge echelon.
const ECHELON_LATERAL_OFFSETS: [i32; 16] = [
    -2, 2, -5, 5, -8, 8, -4, 4, -7, 7, -10, 10, -3, 3, -6, 6,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ApproachEdge {
    North,
    South,
    West,
    East,
}

impl ApproachEdge {
    /// Unit flight step `(dir_x, dir_y)`, lateral axis `(lat_x, lat_y)`, and native 256-step facing.
    const fn kinematics(self) -> ((i32, i32), (i32, i32), u8) {
        match self {
            // Entering from North edge (low Y), flying South (+Y); lateral axis is +X.
            Self::North => ((0, 1), (1, 0), 128),
            // Entering from South edge (high Y), flying North (-Y); lateral axis is +X.
            Self::South => ((0, -1), (1, 0), 0),
            // Entering from West edge (low X), flying East (+X); lateral axis is +Y.
            Self::West => ((1, 0), (0, 1), 64),
            // Entering from East edge (high X), flying West (-X); lateral axis is +Y.
            Self::East => ((-1, 0), (0, 1), 192),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ActiveStrategicPlane {
    pub(super) owner: InternedId,
    pub(super) is_ai_marshal: bool,
    pub(super) approach_edge: ApproachEdge,
    pub(super) dz_center: (u16, u16),
    pub(super) drop_anchor: (u16, u16),
    pub(super) exit_cell: (u16, u16),
    pub(super) spawned_frame: u32,
    pub(super) earliest_drop_frame: u32,
    pub(super) last_drop_frame: Option<u32>,
    pub(super) empty_since_frame: Option<u32>,
    pub(super) redirected_to_exit: bool,
    pub(super) drop_seq: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct StrategicAirdropRuntimeState {
    pub(super) active_planes: BTreeMap<u64, ActiveStrategicPlane>,
    /// AI-owned paradropped troopers/vehicles awaiting parachute touchdown before receiving
    /// frontline assault orders (`unit_id -> (orig_owner, objective_cell)`).
    pub(super) pending_ai_touchdown_orders: BTreeMap<u64, (InternedId, (u16, u16))>,
    /// Last strategic airdrop launch frame per dynamic AI house.
    pub(super) ai_house_last_launch: BTreeMap<InternedId, u32>,
    /// Monotonic counter rotating drop scatter offsets across waves.
    pub(super) wave_counter: u32,
}

const fn max_u32(a: u32, b: u32) -> u32 {
    if a > b { a } else { b }
}

/// Tier-scaled periodic interval for AI Marshal `AiStrategicAirdropRule`.
pub(crate) const fn strategic_airdrop_effective_interval(
    base_interval_frames: u32,
    speed: AiProdSpeed,
) -> u32 {
    let base = if base_interval_frames == 0 {
        2400
    } else {
        base_interval_frames
    };
    match speed {
        AiProdSpeed::Normal1x => base,
        AiProdSpeed::Fast2x => {
            let scaled = (base as u64 * 3) / 4;
            max_u32(
                if scaled > u32::MAX as u64 {
                    u32::MAX
                } else {
                    scaled as u32
                },
                180,
            )
        }
        AiProdSpeed::Ultra4x => max_u32(base / 2, 150),
        AiProdSpeed::Burst1000 => max_u32(base / 4, 120),
    }
}

impl Simulation {
    /// Launch a player-commanded Mass Strategic Airdrop Division (`8` or `10` cargo planes in
    /// double-column V-wedge transverse echelon formation, carrying `3 : 1` Infantry : Light
    /// Vehicles or the player's recorded `custom_ai_squad`) onto `target_cell`.
    ///
    /// Strictly offline-gated: returns [`DebugToolsError::Disabled`] in lockstep multiplayer
    /// or replay sessions.
    pub fn trainer_launch_strategic_airdrop(
        &mut self,
        plane_count: u8,
        use_custom_squad: bool,
        target_cell: (u16, u16),
        rules: &RuleSet,
    ) -> Result<usize, DebugToolsError> {
        let local_owner = trainer_write_owner(&self.session, &self.debug_tools, &self.houses)?;
        if self.session.execution_topology().is_lockstep() {
            return Err(DebugToolsError::Unavailable);
        }
        self.note_revision();
        self.activate_sandbox(local_owner);

        let clamped_planes = if plane_count == 0 {
            10
        } else {
            plane_count.clamp(1, 16)
        };
        let launched = self.launch_strategic_airdrop_division(
            local_owner,
            clamped_planes,
            use_custom_squad,
            &[],
            false,
            target_cell,
            rules,
        );
        Ok(launched)
    }

    /// Whether `entity_id` is an active strategic cargo plane or an AI paradropped unit still
    /// descending by parachute.
    pub(super) fn is_strategic_airdrop_controlled_unit(&self, entity_id: u64) -> bool {
        self.debug_tools
            .strategic_airdrop
            .active_planes
            .contains_key(&entity_id)
            || self
                .debug_tools
                .strategic_airdrop
                .pending_ai_touchdown_orders
                .contains_key(&entity_id)
    }

    /// Per-tick guidance for active player & AI strategic airdrop waves + periodic AI Marshal
    /// `preset.ext.strategic_airdrop` scheduling.
    pub(super) fn tick_strategic_airdrop_runtime(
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
        self.prune_dead_strategic_airdrop_state();
        self.guide_active_strategic_airdrop_planes(frame, rules);
        self.dispatch_landed_ai_paratroopers(rules);
        if !dynamic_houses.is_empty() {
            self.tick_ai_marshal_strategic_airdrops(dynamic_houses, frame, rules);
        }
    }

    fn prune_dead_strategic_airdrop_state(&mut self) {
        let ents = &self.substrate.entities;
        let houses = &self.houses;
        let helpers = &self.debug_tools.helper_ai_houses;
        let warlords = &self.debug_tools.warlord_ai_houses;
        let enemies = &self.debug_tools.enemy_reinforcement_ai_houses;
        self.debug_tools
            .strategic_airdrop
            .active_planes
            .retain(|&id, _| {
                ents.get(id).is_some_and(|e| {
                    e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying()
                })
            });
        self.debug_tools
            .strategic_airdrop
            .pending_ai_touchdown_orders
            .retain(|&id, &mut (orig_owner, _)| {
                ents.get(id).is_some_and(|e| {
                    let owner = e.owner();
                    let owner_dyn = helpers.contains(&owner)
                        || warlords.contains(&owner)
                        || enemies.contains(&owner);
                    owner == orig_owner
                        && e.lifecycle.object_alive()
                        && !e.lifecycle.in_limbo()
                        && !e.death.is_dying()
                        && owner_dyn
                        && houses.get(&owner).is_some_and(|h| !h.is_defeated())
                })
            });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn launch_strategic_airdrop_division(
        &mut self,
        owner: InternedId,
        plane_count: u8,
        use_custom_squad: bool,
        extra_vehicles: &[&str],
        is_ai_marshal: bool,
        requested_target: (u16, u16),
        rules: &RuleSet,
    ) -> usize {
        let Some(plane_type) = self.resolve_strategic_cargo_plane_type(owner, rules) else {
            return 0;
        };
        let Some(plane_obj) = rules.object_in_category(ObjectCategory::Aircraft, &plane_type)
        else {
            return 0;
        };
        let flight_height = (if plane_obj.flight_level > 0 {
            plane_obj.flight_level
        } else {
            rules.general.flight_level
        })
        .max(1040);

        let Some(dz_center) =
            self.resolve_nearest_valid_strategic_drop_center(requested_target, rules)
        else {
            return 0;
        };

        let n_planes = usize::from(plane_count.clamp(1, 16));
        let manifests = self.build_strategic_airdrop_manifests(
            owner,
            n_planes,
            use_custom_squad,
            extra_vehicles,
            rules,
        );
        if manifests.iter().all(Vec::is_empty) {
            return 0;
        }

        let (min_rx, min_ry, max_rx, max_ry) = self.strategic_airdrop_playfield_cell_box();
        let approach_edge =
            Self::nearest_approach_edge(dz_center, (min_rx, min_ry, max_rx, max_ry));
        let ((dir_x, dir_y), (lat_x, lat_y), facing) = approach_edge.kinematics();

        let drop_anchors = self.select_scattered_echelon_drop_anchors(
            dz_center,
            n_planes,
            (dir_x, dir_y),
            (lat_x, lat_y),
            rules,
        );

        let now = self.session.binary_frame();
        self.debug_tools.strategic_airdrop.wave_counter = self
            .debug_tools
            .strategic_airdrop
            .wave_counter
            .wrapping_add(1);

        let mut used_entry_cells: BTreeSet<(u16, u16)> = BTreeSet::new();
        let mut launched = 0usize;

        for slot in 0..n_planes {
            let manifest = &manifests[slot];
            if manifest.is_empty() {
                continue;
            }
            let drop_anchor = drop_anchors[slot];
            let lateral = ECHELON_LATERAL_OFFSETS[slot % ECHELON_LATERAL_OFFSETS.len()];
            // Double-column V-wedge echelon: rank `0..8` steps slightly deeper from the map edge
            // so all 8-10 planes sit on distinct non-overlapping cells in a geometric V-wedge!
            let rank = (slot / 2) as i32;
            let wing_step = (slot % 2) as i32;
            let depth_from_edge = (rank * 2 + wing_step).min(12);

            // Ray-march backward along `(-dir_x, -dir_y)` and forward along `(+dir_x, +dir_y)`
            // from `(ideal_lane_x, ideal_lane_y)` inside the active isometric map diamond so
            // `entry_cell` and `exit_cell` are 100% real allocated cells (never `DummyCell`)!
            let lane_origin_x = (i32::from(dz_center.0) + lateral * lat_x)
                .clamp(i32::from(min_rx), i32::from(max_rx));
            let lane_origin_y = (i32::from(dz_center.1) + lateral * lat_y)
                .clamp(i32::from(min_ry), i32::from(max_ry));
            let (edge_start_x, edge_start_y) = self.march_to_diamond_boundary(
                (lane_origin_x, lane_origin_y),
                (-dir_x, -dir_y),
                (min_rx, min_ry, max_rx, max_ry),
            );
            let (raw_exit_x, raw_exit_y) = self.march_to_diamond_boundary(
                (i32::from(drop_anchor.0), i32::from(drop_anchor.1)),
                (dir_x, dir_y),
                (min_rx, min_ry, max_rx, max_ry),
            );
            let raw_entry_x = edge_start_x + dir_x * depth_from_edge;
            let raw_entry_y = edge_start_y + dir_y * depth_from_edge;

            let entry_cell = self.find_unique_entry_air_cell(
                raw_entry_x,
                raw_entry_y,
                (min_rx, min_ry, max_rx, max_ry),
                &used_entry_cells,
            );
            used_entry_cells.insert(entry_cell);

            let exit_cell = (
                raw_exit_x.clamp(i32::from(min_rx), i32::from(max_rx)) as u16,
                raw_exit_y.clamp(i32::from(min_ry), i32::from(max_ry)) as u16,
            );

            let base_z = self
                .map
                .resolved_terrain
                .as_ref()
                .and_then(|t| t.cell_level(entry_cell.0, entry_cell.1))
                .unwrap_or(0);

            let Some(plane_id) = self.spawn_object_at_height(
                &plane_type,
                owner,
                entry_cell.0,
                entry_cell.1,
                facing,
                base_z,
                rules,
            ) else {
                continue;
            };

            let mut effects = FrameEffects::empty();
            self.set_object_height(plane_id, flight_height, rules, &mut effects);
            if let Some(plane_ent) = self.substrate.entities.get_mut(plane_id) {
                plane_ent.seldom.mission_only.mark();
                plane_ent.body_facing.set(u16::from(facing), now);
            }
            // Prevent generic dynamic-AI transport_payloads from overwriting this cargo plane.
            self.debug_tools
                .general_ai
                .payload_initialized_transports
                .insert(plane_id);
            self.detach_dynamic_ai_member(plane_id);

            let boarded = self.board_strategic_plane_manifest(plane_id, owner, manifest, rules);
            if boarded == 0 {
                let ctx = UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(plane_id, ctx);
                let started = self.session.started();
                self.process_pending_delete_with(rules, &mut effects, 1, started);
                continue;
            }

            // Fly `ParadropApproach` aimed straight along the flight corridor to `exit_cell`
            // (collinear through `drop_anchor`) so `FlyLocomotionClass` never pauses at `drop_anchor`!
            let _ = self.assign_target_represented(
                plane_id,
                Some(TargetKind::Cell(exit_cell.0, exit_cell.1)),
                rules,
                &mut effects,
            );
            self.assign_aircraft_destination(
                plane_id,
                Some(NavTargetRef::cell(exit_cell.0, exit_cell.1)),
                rules,
                &mut effects,
            );
            if let Some(plane_ent) = self.substrate.entities.get_mut(plane_id) {
                crate::sim::mission::authority::queue_entity_mission_deferred(
                    plane_ent,
                    MissionId::from_known(MissionType::ParadropApproach),
                );
                crate::sim::mission::authority::commence_entity_mission(plane_ent, now);
            }

            let earliest_drop_frame =
                now.saturating_add((slot as u32) * STRATEGIC_ECHELON_STAGGER_FRAMES);
            self.debug_tools.strategic_airdrop.active_planes.insert(
                plane_id,
                ActiveStrategicPlane {
                    owner,
                    is_ai_marshal,
                    approach_edge,
                    dz_center,
                    drop_anchor,
                    exit_cell,
                    spawned_frame: now,
                    earliest_drop_frame,
                    last_drop_frame: None,
                    empty_since_frame: None,
                    redirected_to_exit: false,
                    drop_seq: slot * 11,
                },
            );
            launched += 1;
        }

        launched
    }

    fn resolve_strategic_cargo_plane_type(
        &self,
        owner: InternedId,
        rules: &RuleSet,
    ) -> Option<String> {
        let side = self
            .houses
            .get(&owner)
            .map_or(0, |h| h.side_index())
            .clamp(0, 3) as usize;
        let tuning = active_profile_tuning_for_rules(rules);
        let tuned_plane = tuning.side_paradrop_planes[side].trim();
        if !tuned_plane.is_empty()
            && let Some(obj) = rules.object_in_category(ObjectCategory::Aircraft, tuned_plane)
        {
            return Some(obj.id.clone());
        }

        let house_pd = self.house_paradrop_plane(rules, owner);
        if let Some(obj) = rules.object_in_category(ObjectCategory::Aircraft, house_pd) {
            return Some(obj.id.clone());
        }

        // Scan AircraftTypes purely by generic rule attributes (preferring
        // non-airport-bound passenger transports, then any passenger-capable
        // aircraft, then any non-airport-bound aircraft, then any AircraftType).
        let mut cargo_non_airport: Option<String> = None;
        let mut cargo_any: Option<String> = None;
        let mut unarmed_fallback: Option<String> = None;
        let mut any_aircraft: Option<String> = None;
        for aid in &rules.aircraft_ids {
            let Some(obj) = rules.object_in_category(ObjectCategory::Aircraft, aid) else {
                continue;
            };
            if any_aircraft.is_none() {
                any_aircraft = Some(obj.id.clone());
            }
            if obj.passengers > 0 {
                if !obj.airport_bound && obj.dock.is_empty() && cargo_non_airport.is_none() {
                    cargo_non_airport = Some(obj.id.clone());
                } else if cargo_any.is_none() {
                    cargo_any = Some(obj.id.clone());
                }
            } else if unarmed_fallback.is_none() && !obj.airport_bound && obj.dock.is_empty() {
                unarmed_fallback = Some(obj.id.clone());
            }
        }
        cargo_non_airport
            .or(cargo_any)
            .or(unarmed_fallback)
            .or(any_aircraft)
    }

    fn build_strategic_airdrop_manifests(
        &mut self,
        owner: InternedId,
        n_planes: usize,
        use_custom_squad: bool,
        extra_vehicles: &[&str],
        rules: &RuleSet,
    ) -> Vec<Vec<(ObjectCategory, String)>> {
        if use_custom_squad && !self.debug_tools.custom_ai_squad.is_empty() {
            let custom_manifests = self.build_custom_squad_airdrop_manifests(n_planes, rules);
            if custom_manifests.iter().any(|m| !m.is_empty()) {
                return custom_manifests;
            }
        }

        let side = self
            .houses
            .get(&owner)
            .map_or(0, |h| h.side_index())
            .clamp(0, 3) as usize;
        let tuning = active_profile_tuning_for_rules(rules);

        let mut inf_pool: Vec<String> = tuning.side_light_airdrop_infantry[side]
            .iter()
            .filter_map(|id| {
                rules
                    .object_in_category(ObjectCategory::Infantry, id.trim())
                    .map(|o| o.id.clone())
            })
            .collect();
        if inf_pool.is_empty() {
            inf_pool = self.discover_fallback_airdrop_infantry(owner, side as i32, rules);
        }

        let mut veh_pool: Vec<String> = tuning.side_light_airdrop_vehicles[side]
            .iter()
            .filter_map(|id| {
                rules
                    .object_in_category(ObjectCategory::Vehicle, id.trim())
                    .filter(|o| !o.naval && !crate::sim::ai_doctrine::is_flying_unit(o))
                    .map(|o| o.id.clone())
            })
            .collect();
        if veh_pool.is_empty() {
            veh_pool = self.discover_fallback_airdrop_light_vehicles(owner, side as i32, rules);
        }

        let valid_extras: Vec<String> = extra_vehicles
            .iter()
            .filter_map(|id| {
                rules
                    .object_in_category(ObjectCategory::Vehicle, id.trim())
                    .filter(|o| !o.naval && !crate::sim::ai_doctrine::is_flying_unit(o))
                    .map(|o| o.id.clone())
            })
            .collect();
        if veh_pool.is_empty() && !valid_extras.is_empty() {
            veh_pool.clone_from(&valid_extras);
        }

        let rng_seed = if n_planes > 0 {
            self.scenario_rng.next_range_i32_inclusive(0, 997).max(0) as usize
        } else {
            0
        };

        let mut manifests = Vec::with_capacity(n_planes);
        for plane_idx in 0..n_planes {
            let mut plane_list: Vec<(ObjectCategory, String)> = Vec::with_capacity(
                STRATEGIC_INFANTRY_PER_PLANE + STRATEGIC_VEHICLES_PER_PLANE,
            );
            if !inf_pool.is_empty() {
                for k in 0..STRATEGIC_INFANTRY_PER_PLANE {
                    let pick = (rng_seed + plane_idx * 3 + k) % inf_pool.len();
                    plane_list.push((ObjectCategory::Infantry, inf_pool[pick].clone()));
                }
            }
            if !veh_pool.is_empty() {
                for k in 0..STRATEGIC_VEHICLES_PER_PLANE {
                    let veh_id = if !valid_extras.is_empty() && k + 1 == STRATEGIC_VEHICLES_PER_PLANE
                    {
                        valid_extras[(rng_seed + plane_idx) % valid_extras.len()].clone()
                    } else {
                        let pick = (rng_seed + plane_idx * 2 + k) % veh_pool.len();
                        veh_pool[pick].clone()
                    };
                    plane_list.push((ObjectCategory::Vehicle, veh_id));
                }
            } else if !inf_pool.is_empty() {
                // Pure-infantry minimal test ruleset with zero VehicleTypes defined:
                // keep plane payload non-empty using infantry fallback.
                for k in 0..STRATEGIC_VEHICLES_PER_PLANE {
                    let pick = (rng_seed + plane_idx + k) % inf_pool.len();
                    plane_list.push((ObjectCategory::Infantry, inf_pool[pick].clone()));
                }
            }
            manifests.push(plane_list);
        }
        manifests
    }

    fn build_custom_squad_airdrop_manifests(
        &self,
        n_planes: usize,
        rules: &RuleSet,
    ) -> Vec<Vec<(ObjectCategory, String)>> {
        let mut inf_weighted: Vec<String> = Vec::new();
        let mut veh_weighted: Vec<String> = Vec::new();
        for (id, &weight) in &self.debug_tools.custom_ai_squad {
            let copies = usize::from(weight.clamp(1, 12));
            if let Some(obj) = rules.object_in_category(ObjectCategory::Infantry, id) {
                for _ in 0..copies {
                    inf_weighted.push(obj.id.clone());
                }
            } else if let Some(obj) = rules.object_in_category(ObjectCategory::Vehicle, id)
                && !obj.naval
                && !crate::sim::ai_doctrine::is_flying_unit(obj)
            {
                for _ in 0..copies {
                    veh_weighted.push(obj.id.clone());
                }
            }
        }
        if inf_weighted.is_empty() && veh_weighted.is_empty() {
            return vec![Vec::new(); n_planes];
        }

        let mut manifests = Vec::with_capacity(n_planes);
        for plane_idx in 0..n_planes {
            let mut list = Vec::new();
            match (!inf_weighted.is_empty(), !veh_weighted.is_empty()) {
                (true, true) => {
                    for k in 0..STRATEGIC_INFANTRY_PER_PLANE {
                        let idx = (plane_idx * STRATEGIC_INFANTRY_PER_PLANE + k)
                            % inf_weighted.len();
                        list.push((ObjectCategory::Infantry, inf_weighted[idx].clone()));
                    }
                    for k in 0..STRATEGIC_VEHICLES_PER_PLANE {
                        let idx = (plane_idx * STRATEGIC_VEHICLES_PER_PLANE + k)
                            % veh_weighted.len();
                        list.push((ObjectCategory::Vehicle, veh_weighted[idx].clone()));
                    }
                }
                (true, false) => {
                    let per_plane = STRATEGIC_INFANTRY_PER_PLANE + STRATEGIC_VEHICLES_PER_PLANE;
                    for k in 0..per_plane {
                        let idx = (plane_idx * per_plane + k) % inf_weighted.len();
                        list.push((ObjectCategory::Infantry, inf_weighted[idx].clone()));
                    }
                }
                (false, true) => {
                    let per_plane = STRATEGIC_VEHICLES_PER_PLANE * 2;
                    for k in 0..per_plane {
                        let idx = (plane_idx * per_plane + k) % veh_weighted.len();
                        list.push((ObjectCategory::Vehicle, veh_weighted[idx].clone()));
                    }
                }
                (false, false) => {}
            }
            manifests.push(list);
        }
        manifests
    }

    fn discover_fallback_airdrop_infantry(
        &self,
        owner: InternedId,
        side: i32,
        rules: &RuleSet,
    ) -> Vec<String> {
        let country_name = self
            .houses
            .get(&owner)
            .and_then(|h| h.country())
            .map(|c| self.interner.resolve(c).to_owned());
        let mut side_matches = Vec::new();
        let mut any_combat = Vec::new();
        let mut any_inf = Vec::new();
        for id in &rules.infantry_ids {
            let Some(obj) = rules.object_in_category(ObjectCategory::Infantry, id) else {
                continue;
            };
            if obj.civilian {
                continue;
            }
            if any_inf.len() < 6 {
                any_inf.push(obj.id.clone());
            }
            if obj.engineer || obj.vehicle_thief || obj.infiltrate || obj.agent {
                continue;
            }
            let has_wpn = obj.weapon_at(0).is_some() || obj.weapon_at(1).is_some();
            if !has_wpn {
                continue;
            }
            if any_combat.len() < 8 {
                any_combat.push(obj.id.clone());
            }
            if (1..=7).contains(&obj.tech_level)
                && Self::object_matches_house_or_side(obj, country_name.as_deref(), side, rules)
            {
                side_matches.push(obj.id.clone());
            }
        }
        if !side_matches.is_empty() {
            side_matches
        } else if !any_combat.is_empty() {
            any_combat
        } else {
            any_inf
        }
    }

    fn discover_fallback_airdrop_light_vehicles(
        &self,
        owner: InternedId,
        side: i32,
        rules: &RuleSet,
    ) -> Vec<String> {
        let country_name = self
            .houses
            .get(&owner)
            .and_then(|h| h.country())
            .map(|c| self.interner.resolve(c).to_owned());
        let mut side_light = Vec::new();
        let mut any_light = Vec::new();
        let mut any_ground_veh = Vec::new();
        for id in &rules.vehicle_ids {
            let Some(obj) = rules.object_in_category(ObjectCategory::Vehicle, id) else {
                continue;
            };
            if obj.civilian
                || obj.naval
                || obj.harvester
                || obj.resource_gatherer
                || crate::sim::ai_doctrine::is_flying_unit(obj)
                || rules
                    .general
                    .base_unit_types
                    .iter()
                    .any(|bu| obj.id.eq_ignore_ascii_case(bu))
            {
                continue;
            }
            if any_ground_veh.len() < 6 {
                any_ground_veh.push(obj.id.clone());
            }
            let has_wpn =
                obj.weapon_at(0).is_some() || obj.weapon_at(1).is_some() || obj.gunner;
            if !has_wpn {
                continue;
            }
            let is_light_t1_t2 =
                (1..=7).contains(&obj.tech_level) && obj.size <= 3.0 && obj.cost <= 1400;
            if is_light_t1_t2 {
                any_light.push(obj.id.clone());
                if Self::object_matches_house_or_side(obj, country_name.as_deref(), side, rules) {
                    side_light.push(obj.id.clone());
                }
            }
        }
        if !side_light.is_empty() {
            side_light
        } else if !any_light.is_empty() {
            any_light
        } else {
            any_ground_veh
        }
    }

    fn object_matches_house_or_side(
        obj: &ObjectType,
        country_name: Option<&str>,
        side: i32,
        rules: &RuleSet,
    ) -> bool {
        if obj.owner.is_empty() {
            return true;
        }
        if let Some(cname) = country_name
            && obj.owner.iter().any(|o| o.eq_ignore_ascii_case(cname))
        {
            return true;
        }
        obj.owner
            .iter()
            .any(|owner_country| rules.country_side_index_raw(owner_country) == Some(side))
    }

    fn board_strategic_plane_manifest(
        &mut self,
        plane_id: u64,
        owner: InternedId,
        manifest: &[(ObjectCategory, String)],
        rules: &RuleSet,
    ) -> usize {
        let mut boarded = 0usize;
        let mut effects = FrameEffects::empty();
        for (cat, type_id) in manifest {
            let Some(pax_obj) = rules.object_in_category(*cat, type_id) else {
                continue;
            };
            let Some(pax_id) = self.construct_resolved_object_limbo_at_height(
                pax_obj,
                owner,
                0,
                0,
                0,
                0,
                rules,
                &mut effects,
            ) else {
                continue;
            };
            if !self.substrate.entities.contains(plane_id) {
                let ctx = UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(pax_id, ctx);
                break;
            }
            crate::sim::auto_death::register_auto_death(
                &mut self.auto_death_objects,
                &self.substrate.entities,
                &self.interner,
                rules,
                pax_id,
            );
            let _ = self.techno_limbo_with_context(
                pax_id,
                UninitContext::new(rules).with_effects(&mut effects),
            );
            if *cat == ObjectCategory::Vehicle {
                let _ = self.apply_marshal_gunner_loadout_if_needed(pax_id, owner, rules);
            }
            if add_cargo_members(
                &mut self.substrate.entities,
                plane_id,
                &[(pax_id, pax_obj.size.max(1.0))],
            ) {
                boarded += 1;
            } else {
                let ctx = UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(pax_id, ctx);
            }
        }
        self.apply_call_follow_ups(rules, &mut effects);
        boarded
    }

    /// Strict dry-ground cell check for strategic paradrops: rejects off-map margins, water,
    /// cliffs (`level` jump `>= 2`), rocks, impassable tiles for `Foot` or `Track`, structural
    /// bridges, blocking overlays, terrain trees, and building footprints.
    pub(super) fn is_valid_strategic_paradrop_ground_cell(
        &self,
        rx: u16,
        ry: u16,
        rules: &RuleSet,
    ) -> bool {
        self.is_valid_strategic_paradrop_ground_cell_inner(rx, ry, rules, None)
    }

    fn is_valid_strategic_paradrop_ground_cell_inner(
        &self,
        rx: u16,
        ry: u16,
        rules: &RuleSet,
        precomputed_boxes: Option<&[(i32, i32, i32, i32)]>,
    ) -> bool {
        let (min_rx, min_ry, max_rx, max_ry) = self.strategic_airdrop_playfield_cell_box();
        if rx < min_rx || ry < min_ry || rx > max_rx || ry > max_ry {
            return false;
        }
        if let Some(bounds) = self.playfield_bounds() {
            let wx = i32::from(rx) * 256 + 128;
            let wy = i32::from(ry) * 256 + 128;
            if !crate::sim::cell_rect::cell_is_in_playfield_leptons(
                (wx, wy, 0),
                Some(bounds),
                self.map.resolved_terrain.as_ref(),
            ) {
                return false;
            }
        }

        if let Some(ref terrain) = self.map.resolved_terrain {
            let query = NativeCellQuery::canonical(terrain);
            if query.lookup((rx as i16, ry as i16)) == NativeCellIdentity::Dummy {
                return false;
            }
            let Some(cell) = terrain.cell(rx, ry) else {
                return false;
            };
            if cell.land_type == LandType::Water.as_index()
                || cell.land_type == LandType::Rock.as_index()
                || cell.bridge_facts.has_structural_bridge()
            {
                return false;
            }
            let costs = terrain.land_speed_costs(i32::from(cell.land_type));
            if costs
                .cost_for_speed_type(SpeedType::Foot)
                .is_some_and(|c| c.is_zero())
                || costs
                    .cost_for_speed_type(SpeedType::Track)
                    .is_some_and(|c| c.is_zero())
            {
                return false;
            }
            // Reject steep cliff edges (`|neighbor.level - cell.level| >= 2`).
            let base_lvl = i32::from(cell.level);
            for (nx, ny) in [
                (rx.saturating_sub(1), ry),
                (rx.saturating_add(1), ry),
                (rx, ry.saturating_sub(1)),
                (rx, ry.saturating_add(1)),
            ] {
                if let Some(ncell) = terrain.cell(nx, ny)
                    && (i32::from(ncell.level) - base_lvl).abs() >= 2
                {
                    return false;
                }
            }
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

        if self
            .substrate
            .occupancy
            .first_building_on_layer(rx, ry, MovementLayer::Ground)
            .is_some()
        {
            return false;
        }

        if self.terrain_objects.cell_index().contains_key(&(rx, ry)) {
            return false;
        }
        let cx = i32::from(rx);
        let cy = i32::from(ry);
        if let Some(boxes) = precomputed_boxes {
            return !boxes
                .iter()
                .any(|&(bx0, by0, bx1, by1)| cx >= bx0 && cx <= bx1 && cy >= by0 && cy <= by1);
        }
        for &hid in self.houses.order() {
            for &eid in self
                .substrate
                .entities
                .owned_ids(hid, EntityCategory::Structure)
            {
                let Some(e) = self.substrate.entities.get(eid) else {
                    continue;
                };
                if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                    continue;
                }
                let (fw, fh) = self
                    .interner
                    .object_type(e.type_ref(), rules)
                    .map_or((1, 1), |o| o.foundation.dimensions());
                let bx0 = i32::from(e.position.rx());
                let by0 = i32::from(e.position.ry());
                let bx1 = bx0 + i32::from(fw) - 1;
                let by1 = by0 + i32::from(fh) - 1;
                if cx >= bx0 && cx <= bx1 && cy >= by0 && cy <= by1 {
                    return false;
                }
            }
        }
        true
    }

    fn collect_live_building_boxes(&self, rules: &RuleSet) -> Vec<(i32, i32, i32, i32)> {
        let mut boxes = Vec::new();
        for &hid in self.houses.order() {
            for &eid in self
                .substrate
                .entities
                .owned_ids(hid, EntityCategory::Structure)
            {
                let Some(e) = self.substrate.entities.get(eid) else {
                    continue;
                };
                if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                    continue;
                }
                let (fw, fh) = self
                    .interner
                    .object_type(e.type_ref(), rules)
                    .map_or((1, 1), |o| o.foundation.dimensions());
                let bx0 = i32::from(e.position.rx());
                let by0 = i32::from(e.position.ry());
                boxes.push((bx0, by0, bx0 + i32::from(fw) - 1, by0 + i32::from(fh) - 1));
            }
        }
        boxes
    }

    fn resolve_nearest_valid_strategic_drop_center(
        &self,
        requested: (u16, u16),
        rules: &RuleSet,
    ) -> Option<(u16, u16)> {
        let boxes = self.collect_live_building_boxes(rules);
        if self.is_valid_strategic_paradrop_ground_cell_inner(
            requested.0,
            requested.1,
            rules,
            Some(&boxes),
        ) {
            return Some(requested);
        }
        let cx = i32::from(requested.0);
        let cy = i32::from(requested.1);
        // Wide radius search (`1..=64`) so any off-diamond corner click recenters cleanly into the
        // nearest allocated in-diamond dry ground cell!
        for r in 1..=64_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    if let (Ok(ux), Ok(uy)) = (u16::try_from(cx + dx), u16::try_from(cy + dy))
                        && self.is_valid_strategic_paradrop_ground_cell_inner(
                            ux,
                            uy,
                            rules,
                            Some(&boxes),
                        )
                    {
                        return Some((ux, uy));
                    }
                }
            }
        }
        None
    }

    pub(super) fn strategic_airdrop_playfield_cell_box(&self) -> (u16, u16, u16, u16) {
        let (w, h) = self
            .map
            .resolved_terrain
            .as_ref()
            .map(|t| (t.width(), t.height()))
            .unwrap_or_else(|| {
                (
                    self.session.map_width().max(32),
                    self.session.map_height().max(32),
                )
            });
        let min_x = 2_u16.min(w.saturating_sub(2));
        let min_y = 2_u16.min(h.saturating_sub(2));
        let max_x = w.saturating_sub(3).max(min_x);
        let max_y = h.saturating_sub(3).max(min_y);
        (min_x, min_y, max_x, max_y)
    }

    fn nearest_approach_edge(
        target: (u16, u16),
        bounds: (u16, u16, u16, u16),
    ) -> ApproachEdge {
        let (min_rx, min_ry, max_rx, max_ry) = bounds;
        let tx = i32::from(target.0);
        let ty = i32::from(target.1);
        let d_north = (ty - i32::from(min_ry)).max(0);
        let d_south = (i32::from(max_ry) - ty).max(0);
        let d_west = (tx - i32::from(min_rx)).max(0);
        let d_east = (i32::from(max_rx) - tx).max(0);
        let mut best = (d_north, ApproachEdge::North);
        for cand in [
            (d_south, ApproachEdge::South),
            (d_west, ApproachEdge::West),
            (d_east, ApproachEdge::East),
        ] {
            if cand.0 < best.0 {
                best = cand;
            }
        }
        best.1
    }

    /// Pick `n_planes` scattered dry ground drop anchor cells in the `4..=8` cell ring around
    /// `dz_center` aligned with each plane's lateral echelon wing lane.
    fn select_scattered_echelon_drop_anchors(
        &self,
        dz_center: (u16, u16),
        n_planes: usize,
        (dir_x, dir_y): (i32, i32),
        (lat_x, lat_y): (i32, i32),
        rules: &RuleSet,
    ) -> Vec<(u16, u16)> {
        let cx = i32::from(dz_center.0);
        let cy = i32::from(dz_center.1);
        let building_boxes = self.collect_live_building_boxes(rules);
        let mut chosen: Vec<(u16, u16)> = Vec::with_capacity(n_planes);
        // Longitudinal V-wedge offsets inside the `4..=8`-cell scatter zone.
        let long_ring: [i32; 10] = [-4, -4, -1, -1, 2, 2, -6, 6, 4, -5];

        for slot in 0..n_planes {
            let lat = ECHELON_LATERAL_OFFSETS[slot % ECHELON_LATERAL_OFFSETS.len()].clamp(-7, 7);
            let lon = long_ring[slot % long_ring.len()];
            let ideal_x = cx + lat * lat_x + lon * dir_x;
            let ideal_y = cy + lat * lat_y + lon * dir_y;

            let mut picked: Option<(u16, u16)> = None;
            if let (Ok(ux), Ok(uy)) = (u16::try_from(ideal_x), u16::try_from(ideal_y)) {
                let d_cheb = (ideal_x - cx).abs().max((ideal_y - cy).abs());
                if (4..=8).contains(&d_cheb)
                    && !chosen.contains(&(ux, uy))
                    && self.is_valid_strategic_paradrop_ground_cell_inner(
                        ux,
                        uy,
                        rules,
                        Some(&building_boxes),
                    )
                {
                    picked = Some((ux, uy));
                }
            }
            if picked.is_none() {
                // Search `4..=8` cell scatter annulus around `dz_center` closest to `(ideal_x, ideal_y)`.
                let mut best_ring: Option<(i32, (u16, u16))> = None;
                for r in 4..=8_i32 {
                    for dy in -r..=r {
                        for dx in -r..=r {
                            if dx.abs().max(dy.abs()) != r {
                                continue;
                            }
                            let tx = cx + dx;
                            let ty = cy + dy;
                            let (Ok(ux), Ok(uy)) = (u16::try_from(tx), u16::try_from(ty)) else {
                                continue;
                            };
                            if chosen.contains(&(ux, uy))
                                || !self.is_valid_strategic_paradrop_ground_cell_inner(
                                    ux,
                                    uy,
                                    rules,
                                    Some(&building_boxes),
                                )
                            {
                                continue;
                            }
                            let dist_ideal =
                                (tx - ideal_x) * (tx - ideal_x) + (ty - ideal_y) * (ty - ideal_y);
                            if best_ring.is_none_or(|(bd, _)| dist_ideal < bd) {
                                best_ring = Some((dist_ideal, (ux, uy)));
                            }
                        }
                    }
                }
                picked = best_ring.map(|(_, c)| c);
            }
            if picked.is_none() {
                // Cramped-island fallback (`1..=10` cells).
                'fallback: for r in 1..=10_i32 {
                    for dy in -r..=r {
                        for dx in -r..=r {
                            if dx.abs().max(dy.abs()) != r {
                                continue;
                            }
                            if let (Ok(ux), Ok(uy)) =
                                (u16::try_from(cx + dx), u16::try_from(cy + dy))
                                && !chosen.contains(&(ux, uy))
                                && self.is_valid_strategic_paradrop_ground_cell_inner(
                                    ux,
                                    uy,
                                    rules,
                                    Some(&building_boxes),
                                )
                            {
                                picked = Some((ux, uy));
                                break 'fallback;
                            }
                        }
                    }
                }
            }
            chosen.push(picked.unwrap_or(dz_center));
        }
        chosen
    }

    fn is_allocated_in_diamond_cell(&self, rx: u16, ry: u16) -> bool {
        if let Some(ref terrain) = self.map.resolved_terrain
            && NativeCellQuery::canonical(terrain).lookup((rx as i16, ry as i16))
                == NativeCellIdentity::Dummy
        {
            return false;
        }
        true
    }

    fn march_to_diamond_boundary(
        &self,
        origin: (i32, i32),
        (step_x, step_y): (i32, i32),
        (min_rx, min_ry, max_rx, max_ry): (u16, u16, u16, u16),
    ) -> (i32, i32) {
        let mut last_valid = (
            origin.0.clamp(i32::from(min_rx), i32::from(max_rx)),
            origin.1.clamp(i32::from(min_ry), i32::from(max_ry)),
        );
        let mut cur = last_valid;
        let max_steps = usize::from(max_rx.saturating_sub(min_rx))
            .saturating_add(usize::from(max_ry.saturating_sub(min_ry)))
            .saturating_add(2);
        for _ in 0..max_steps {
            let nx = cur.0 + step_x;
            let ny = cur.1 + step_y;
            if nx < i32::from(min_rx)
                || ny < i32::from(min_ry)
                || nx > i32::from(max_rx)
                || ny > i32::from(max_ry)
            {
                break;
            }
            cur = (nx, ny);
            if self.is_allocated_in_diamond_cell(nx as u16, ny as u16) {
                last_valid = (nx, ny);
            } else if self.is_allocated_in_diamond_cell(last_valid.0 as u16, last_valid.1 as u16) {
                break;
            }
        }
        last_valid
    }

    fn find_unique_entry_air_cell(
        &self,
        raw_x: i32,
        raw_y: i32,
        (min_rx, min_ry, max_rx, max_ry): (u16, u16, u16, u16),
        used: &BTreeSet<(u16, u16)>,
    ) -> (u16, u16) {
        let base_x = raw_x.clamp(i32::from(min_rx), i32::from(max_rx));
        let base_y = raw_y.clamp(i32::from(min_ry), i32::from(max_ry));
        let mut allocated_fallback: Option<(u16, u16)> = None;
        for r in 0..=24_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let cx = (base_x + dx).clamp(i32::from(min_rx), i32::from(max_rx)) as u16;
                    let cy = (base_y + dy).clamp(i32::from(min_ry), i32::from(max_ry)) as u16;
                    if !self.is_allocated_in_diamond_cell(cx, cy) {
                        continue;
                    }
                    if allocated_fallback.is_none() && !used.contains(&(cx, cy)) {
                        allocated_fallback = Some((cx, cy));
                    }
                    if !used.contains(&(cx, cy))
                        && self
                            .substrate
                            .occupancy
                            .is_empty_on_layer(cx, cy, MovementLayer::Air)
                    {
                        return (cx, cy);
                    }
                }
            }
        }
        allocated_fallback.unwrap_or((base_x as u16, base_y as u16))
    }

    fn guide_active_strategic_airdrop_planes(&mut self, frame: u32, rules: &RuleSet) {
        if self.debug_tools.strategic_airdrop.active_planes.is_empty() {
            return;
        }
        let plane_ids: Vec<u64> = self
            .debug_tools
            .strategic_airdrop
            .active_planes
            .keys()
            .copied()
            .collect();
        let bounds = self.strategic_airdrop_playfield_cell_box();
        let mut to_recycle: Vec<u64> = Vec::new();

        for pid in plane_ids {
            let Some(state) = self
                .debug_tools
                .strategic_airdrop
                .active_planes
                .get(&pid)
                .cloned()
            else {
                continue;
            };
            let Some((pos, pax_cnt, world_z)) = self.substrate.entities.get(pid).and_then(|e| {
                if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                    return None;
                }
                let wz = crate::sim::movement::ground_pose::object_world_z_leptons(
                    e,
                    self.map.resolved_terrain.as_ref(),
                );
                Some((
                    (e.position.rx(), e.position.ry()),
                    e.passenger_role().passenger_count(),
                    wz.max(768),
                ))
            }) else {
                continue;
            };

            if pax_cnt > 0 {
                let ((dir_x, dir_y), _, _) = state.approach_edge.kinematics();
                let dx = i32::from(pos.0) - i32::from(state.drop_anchor.0);
                let dy = i32::from(pos.1) - i32::from(state.drop_anchor.1);
                let cheb = dx.abs().max(dy.abs());
                let along_flight = dx * dir_x + dy * dir_y;
                let timed_fallback = frame.saturating_sub(state.spawned_frame) >= 150;
                // Respect per-plane inter-plane stagger (`earliest_drop_frame`) while still
                // opening bay doors if the plane has already passed far beyond its anchor
                // (`along_flight >= 4` on edge targets) or hit `timed_fallback`.
                let physically_over_dz = cheb <= 4 || (along_flight >= 0 && cheb <= 8);
                let in_drop_window = (frame >= state.earliest_drop_frame
                    && (physically_over_dz || along_flight >= -1))
                    || (along_flight >= 4 && cheb <= 8)
                    || timed_fallback;

                if in_drop_window {
                    if !state.redirected_to_exit {
                        let mut effects = FrameEffects::empty();
                        let _ = self.assign_target_represented(
                            pid,
                            Some(TargetKind::Cell(state.exit_cell.0, state.exit_cell.1)),
                            rules,
                            &mut effects,
                        );
                        self.assign_aircraft_destination(
                            pid,
                            Some(NavTargetRef::cell(state.exit_cell.0, state.exit_cell.1)),
                            rules,
                            &mut effects,
                        );
                        if let Some(plane_ent) = self.substrate.entities.get_mut(pid) {
                            crate::sim::mission::authority::queue_entity_mission_deferred(
                                plane_ent,
                                MissionId::from_known(MissionType::ParadropApproach),
                            );
                        }
                        if let Some(st) = self
                            .debug_tools
                            .strategic_airdrop
                            .active_planes
                            .get_mut(&pid)
                        {
                            st.redirected_to_exit = true;
                        }
                    }

                    let cadence_due = state.last_drop_frame.is_none_or(|last| {
                        frame.saturating_sub(last) >= STRATEGIC_PLANE_DROP_CADENCE_FRAMES
                    });
                    if cadence_due {
                        let batch = if timed_fallback { pax_cnt.min(4) } else { 2 };
                        let mut seq = state.drop_seq;
                        let mut dropped_any = false;
                        for _ in 0..batch {
                            if let Some(dropped_id) = self.paradrop_one_strategic_passenger(
                                pid,
                                state.owner,
                                state.dz_center,
                                state.drop_anchor,
                                pos,
                                world_z,
                                seq,
                                rules,
                            ) {
                                dropped_any = true;
                                seq = seq.wrapping_add(1);
                                if state.is_ai_marshal || self.trainer_is_dynamic_ai_house(state.owner)
                                {
                                    self.debug_tools
                                        .strategic_airdrop
                                        .pending_ai_touchdown_orders
                                        .insert(dropped_id, (state.owner, state.dz_center));
                                }
                            } else {
                                break;
                            }
                        }
                        if !dropped_any && frame.saturating_sub(state.spawned_frame) >= 360 {
                            // Hard deadlock breaker: if no passable landing cell exists anywhere
                            // near the drop zone after 24s, clear undroppable limbo cargo so the
                            // plane exits/recycles and never permanently blocks future AI waves.
                            let _ = self.evict_and_despawn_transport_cargo(pid, rules);
                        }
                        if let Some(st) = self
                            .debug_tools
                            .strategic_airdrop
                            .active_planes
                            .get_mut(&pid)
                        {
                            st.last_drop_frame = Some(frame);
                            st.drop_seq = seq;
                        }
                    }
                } else {
                    // Keep approach flight aimed at `drop_anchor`.
                    let idle = self.substrate.entities.get(pid).is_some_and(|e| {
                        matches!(
                            e.mission.queued().known().or_else(|| e.mission.current().known()),
                            Some(MissionType::Guard | MissionType::AreaGuard | MissionType::Sleep)
                        )
                    });
                    if idle {
                        let mut effects = FrameEffects::empty();
                        self.assign_aircraft_destination(
                            pid,
                            Some(NavTargetRef::cell(state.drop_anchor.0, state.drop_anchor.1)),
                            rules,
                            &mut effects,
                        );
                        let _ = self.apply_megamission_command(
                            pid,
                            MissionType::Move,
                            None,
                            Some(TargetKind::Cell(state.drop_anchor.0, state.drop_anchor.1)),
                            MegaMissionTarget::Null,
                            rules,
                            &mut effects,
                        );
                    }
                }
            } else {
                let empty_since = state.empty_since_frame.unwrap_or(frame);
                if state.empty_since_frame.is_none() {
                    let mut effects = FrameEffects::empty();
                    let _ = self.assign_target_represented(
                        pid,
                        Some(TargetKind::Cell(state.exit_cell.0, state.exit_cell.1)),
                        rules,
                        &mut effects,
                    );
                    self.assign_aircraft_destination(
                        pid,
                        Some(NavTargetRef::cell(state.exit_cell.0, state.exit_cell.1)),
                        rules,
                        &mut effects,
                    );
                    if let Some(plane_ent) = self.substrate.entities.get_mut(pid) {
                        plane_ent.seldom.mission_only.mark();
                        crate::sim::mission::authority::queue_entity_mission_deferred(
                            plane_ent,
                            MissionId::from_known(MissionType::ParadropApproach),
                        );
                    }
                }
                if let Some(st) = self
                    .debug_tools
                    .strategic_airdrop
                    .active_planes
                    .get_mut(&pid)
                {
                    st.empty_since_frame = Some(empty_since);
                }
                let exit_cheb = (i32::from(pos.0) - i32::from(state.exit_cell.0))
                    .abs()
                    .max((i32::from(pos.1) - i32::from(state.exit_cell.1)).abs());
                let near_any_edge = pos.0 <= bounds.0.saturating_add(1)
                    || pos.1 <= bounds.1.saturating_add(1)
                    || pos.0.saturating_add(1) >= bounds.2
                    || pos.1.saturating_add(1) >= bounds.3
                    || !self.is_allocated_in_diamond_cell(pos.0, pos.1);
                if exit_cheb <= 4
                    || (near_any_edge && frame.saturating_sub(empty_since) >= 10)
                    || frame.saturating_sub(empty_since) >= 90
                {
                    to_recycle.push(pid);
                } else {
                    let needs_exit_move = self.substrate.entities.get(pid).is_some_and(|e| {
                        !matches!(
                            e.mission.queued().known().or_else(|| e.mission.current().known()),
                            Some(MissionType::Move | MissionType::Retreat)
                        )
                    });
                    if needs_exit_move {
                        let mut effects = FrameEffects::empty();
                        self.assign_aircraft_destination(
                            pid,
                            Some(NavTargetRef::cell(state.exit_cell.0, state.exit_cell.1)),
                            rules,
                            &mut effects,
                        );
                        let _ = self.apply_megamission_command(
                            pid,
                            MissionType::Move,
                            None,
                            Some(TargetKind::Cell(state.exit_cell.0, state.exit_cell.1)),
                            MegaMissionTarget::Null,
                            rules,
                            &mut effects,
                        );
                    }
                }
            }
        }

        if !to_recycle.is_empty() {
            let mut effects = FrameEffects::empty();
            for pid in to_recycle {
                self.debug_tools
                    .strategic_airdrop
                    .active_planes
                    .remove(&pid);
                self.detach_dynamic_ai_member(pid);
                let ctx = UninitContext::new(rules).with_effects(&mut effects);
                self.uninit_with_context(pid, ctx);
            }
            let started = self.session.started();
            self.process_pending_delete_with(rules, &mut effects, 1, started);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paradrop_one_strategic_passenger(
        &mut self,
        plane_id: u64,
        owner: InternedId,
        dz_center: (u16, u16),
        drop_anchor: (u16, u16),
        plane_cell: (u16, u16),
        plane_world_z: i32,
        seq: usize,
        rules: &RuleSet,
    ) -> Option<u64> {
        let candidates = self.collect_candidate_paradrop_cells(
            dz_center,
            drop_anchor,
            plane_cell,
            seq,
            rules,
        );
        if candidates.is_empty() {
            return None;
        }

        let mut effects = FrameEffects::empty();
        let mut dropped_id: Option<u64> = None;
        let res = depart_cargo_head(
            self,
            rules,
            plane_id,
            DepartureRoute::Paradrop,
            |sim, pax_id, eff| {
                let pax_cat = sim
                    .substrate
                    .entities
                    .get(pax_id)
                    .map(|e| e.category())
                    .ok_or(DepartureFailure::MissingPassenger)?;

                for &(lx, ly) in &candidates {
                    if pax_cat == EntityCategory::Unit
                        && !sim.substrate.occupancy.is_empty_on_layer(
                            lx,
                            ly,
                            MovementLayer::Ground,
                        )
                    {
                        continue;
                    }
                    let (landing, spot) = if pax_cat == EntityCategory::Infantry {
                        let base_pt = DriveCoord::cell(lx, ly, plane_world_z);
                        let Some(spot) = Simulation::place_infantry_in_ground_cell(
                            &sim.interner,
                            &mut sim.scenario_rng,
                            &sim.substrate,
                            &sim.map.resolved_terrain,
                            rules,
                            base_pt,
                        ) else {
                            continue;
                        };
                        let spot_xy = crate::sim::movement::walk_head::selected_head(
                            base_pt,
                            spot,
                            plane_world_z,
                            false,
                        );
                        (
                            DriveCoord {
                                x: spot_xy.x,
                                y: spot_xy.y,
                                z: plane_world_z,
                            },
                            spot,
                        )
                    } else {
                        (
                            DriveCoord {
                                x: i32::from(lx) * 256 + 128,
                                y: i32::from(ly) * 256 + 128,
                                z: plane_world_z,
                            },
                            0,
                        )
                    };

                    if crate::sim::aircraft::drop_payload::spawn_parachuted(
                        sim, rules, pax_id, landing, spot, eff,
                    )
                    .is_ok()
                    {
                        if let Some(p) = sim.substrate.entities.get_mut(pax_id) {
                            p.passenger_role_mut().clear_transporter();
                        }
                        if pax_cat == EntityCategory::Unit {
                            let _ =
                                sim.apply_marshal_gunner_loadout_if_needed(pax_id, owner, rules);
                        }
                        dropped_id = Some(pax_id);
                        return Ok(());
                    }
                }
                Err(DepartureFailure::Placement)
            },
            &mut effects,
        );
        self.apply_call_follow_ups(rules, &mut effects);
        if res.is_ok() { dropped_id } else { None }
    }

    fn collect_candidate_paradrop_cells(
        &self,
        dz_center: (u16, u16),
        drop_anchor: (u16, u16),
        plane_cell: (u16, u16),
        seq: usize,
        rules: &RuleSet,
    ) -> Vec<(u16, u16)> {
        let mut out: Vec<(u16, u16)> = Vec::with_capacity(24);
        let cx = i32::from(dz_center.0);
        let cy = i32::from(dz_center.1);

        let building_boxes = self.collect_live_building_boxes(rules);
        let is_open_dry = |ux: u16, uy: u16| {
            self.substrate
                .occupancy
                .is_empty_on_layer(ux, uy, MovementLayer::Ground)
                && self.is_valid_strategic_paradrop_ground_cell_inner(
                    ux,
                    uy,
                    rules,
                    Some(&building_boxes),
                )
        };

        // 1. Primary scatter around `drop_anchor` (and current `plane_cell` when inside `4..=8`
        //    cells of `dz_center`), keeping drops inside the `4..=8`-cell combat scatter ring!
        let local_offsets: [(i32, i32); 9] = [
            (0, 0),
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, 1),
            (1, -1),
            (-1, -1),
        ];
        for base in [plane_cell, drop_anchor] {
            let bx = i32::from(base.0);
            let by = i32::from(base.1);
            for k in 0..local_offsets.len() {
                let (ox, oy) = local_offsets[(seq % local_offsets.len() + k) % local_offsets.len()];
                let tx = bx + ox;
                let ty = by + oy;
                let d_center = (tx - cx).abs().max((ty - cy).abs());
                if !(4..=8).contains(&d_center) {
                    continue;
                }
                if let (Ok(ux), Ok(uy)) = (u16::try_from(tx), u16::try_from(ty))
                    && !out.contains(&(ux, uy))
                    && is_open_dry(ux, uy)
                {
                    out.push((ux, uy));
                }
            }
        }

        // 2. Wider `4..=8`-cell annulus sweep around `dz_center` so all 80 paratroopers/vehicles
        //    find clean unoccupied dry ground cells even when several cells are occupied.
        for r in 4..=8_i32 {
            let mut ring: Vec<(u16, u16)> = Vec::new();
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    if let (Ok(ux), Ok(uy)) = (u16::try_from(cx + dx), u16::try_from(cy + dy))
                        && is_open_dry(ux, uy)
                    {
                        ring.push((ux, uy));
                    }
                }
            }
            if !ring.is_empty() {
                let start = seq % ring.len();
                for k in 0..ring.len() {
                    let c = ring[(start + k) % ring.len()];
                    if !out.contains(&c) {
                        out.push(c);
                    }
                    if out.len() >= 28 {
                        return out;
                    }
                }
            }
        }

        // 3. Cramped-map fallback (`0..=16` cells around `dz_center`).
        for r in 0..=16_i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    if let (Ok(ux), Ok(uy)) = (u16::try_from(cx + dx), u16::try_from(cy + dy))
                        && !out.contains(&(ux, uy))
                        && is_open_dry(ux, uy)
                    {
                        out.push((ux, uy));
                        if out.len() >= 28 {
                            return out;
                        }
                    }
                }
            }
        }
        out
    }

    fn dispatch_landed_ai_paratroopers(&mut self, rules: &RuleSet) {
        if self
            .debug_tools
            .strategic_airdrop
            .pending_ai_touchdown_orders
            .is_empty()
        {
            return;
        }
        let mut landed: Vec<(u64, InternedId, (u16, u16))> = Vec::new();
        let mut stale: Vec<u64> = Vec::new();
        for (&uid, &(orig_owner, dz)) in &self
            .debug_tools
            .strategic_airdrop
            .pending_ai_touchdown_orders
        {
            match self.substrate.entities.get(uid) {
                None => stale.push(uid),
                Some(e)
                    if !e.lifecycle.object_alive()
                        || e.death.is_dying()
                        || e.owner() != orig_owner =>
                {
                    stale.push(uid);
                }
                Some(e) if !e.lifecycle.in_limbo() && !e.is_falling_down() => {
                    landed.push((uid, orig_owner, dz));
                }
                Some(_) => {}
            }
        }
        for uid in stale {
            self.debug_tools
                .strategic_airdrop
                .pending_ai_touchdown_orders
                .remove(&uid);
        }
        let mut hostiles_by_owner = BTreeMap::new();
        for (uid, orig_owner, dz) in landed {
            self.debug_tools
                .strategic_airdrop
                .pending_ai_touchdown_orders
                .remove(&uid);
            let Some(owner) = self
                .substrate
                .entities
                .get(uid)
                .filter(|e| e.lifecycle.object_alive() && !e.death.is_dying() && e.owner() == orig_owner)
                .map(|e| e.owner())
            else {
                continue;
            };
            let aim = self.general_ai_objective_cell(owner, rules).unwrap_or(dz);
            self.enlist_forward_assault_unit(uid, owner, aim);
            let hostiles = hostiles_by_owner
                .entry(owner)
                .or_insert_with(|| self.collect_hostile_snapshots_for_house(owner, rules));
            self.order_unit_engage_near_cell_with_hostiles(uid, aim, hostiles, rules);
        }
    }

    fn count_ai_house_mobile_combat_units(&self, house: InternedId, rules: &RuleSet) -> usize {
        [
            EntityCategory::Unit,
            EntityCategory::Infantry,
            EntityCategory::Aircraft,
        ]
        .into_iter()
        .flat_map(|cat| self.substrate.entities.owned_ids(house, cat))
        .filter_map(|&id| self.substrate.entities.get(id))
        .filter(|e| {
            e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && !e.death.is_dying()
                && !e.is_harvester(self.substrate.miners.get(e.stable_id()))
        })
        .filter(|e| {
            self.interner.object_type(e.type_ref(), rules).is_some_and(|obj| {
                !obj.harvester
                    && !obj.resource_gatherer
                    && !obj.spawned
                    && !obj.missile_spawn
                    && !crate::sim::ai_unit_choice::is_spawner_child_type(rules, &obj.id)
                    && !obj.hunter_seeker
                    && obj.selectable
                    && !rules
                        .general
                        .base_unit_types
                        .iter()
                        .any(|bu| obj.id.eq_ignore_ascii_case(bu))
            })
        })
        .count()
    }

    fn tick_ai_marshal_strategic_airdrops(
        &mut self,
        dynamic_houses: &[InternedId],
        frame: u32,
        rules: &RuleSet,
    ) {
        let prod_speed = self.debug_tools.ai_doctrine.prod_speed;

        for &ai_house in dynamic_houses {
            let Some(preset) = self.dynamic_ai_house_preset(ai_house, rules) else {
                continue;
            };
            let Some(rule) = preset.ext.strategic_airdrop else {
                continue;
            };
            let planes = if rule.plane_count == 0 {
                10
            } else {
                rule.plane_count
            };
            let wave_units = usize::from(planes.clamp(1, 16))
                .saturating_mul(STRATEGIC_INFANTRY_PER_PLANE + STRATEGIC_VEHICLES_PER_PLANE);
            if let Some(house_cap) = self
                .debug_tools
                .ai_doctrine
                .effective_unit_cap_for_house(&self.houses, ai_house)
            {
                let house_runaway_cap = house_cap.saturating_mul(2);
                let house_live = self.count_ai_house_mobile_combat_units(ai_house, rules);
                if house_live >= house_runaway_cap
                    || (house_live > 0 && house_live.saturating_add(wave_units) > house_runaway_cap)
                {
                    continue;
                }
            }
            let has_live_base = self.substrate.entities.values().any(|e| {
                e.owner() == ai_house
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && e.category() == EntityCategory::Structure
            });
            if !has_live_base {
                continue;
            }
            let wave_already_airborne = self
                .debug_tools
                .strategic_airdrop
                .active_planes
                .values()
                .any(|p| p.owner == ai_house && p.is_ai_marshal);
            if wave_already_airborne {
                continue;
            }

            let interval =
                strategic_airdrop_effective_interval(rule.base_interval_frames, prod_speed);
            let due = match self
                .debug_tools
                .strategic_airdrop
                .ai_house_last_launch
                .get(&ai_house)
            {
                None => frame >= interval,
                Some(&last) => frame.saturating_sub(last) >= interval,
            };
            if !due {
                continue;
            }

            let Some(enemy_aim) = self.general_ai_objective_cell(ai_house, rules) else {
                continue;
            };
            let drop_target = self.pick_ai_marshal_airdrop_target(ai_house, enemy_aim, rules);
            let launched = self.launch_strategic_airdrop_division(
                ai_house,
                planes,
                false,
                rule.extra_vehicles,
                true,
                drop_target,
                rules,
            );
            if launched > 0 {
                self.debug_tools
                    .strategic_airdrop
                    .ai_house_last_launch
                    .insert(ai_house, frame);
            }
        }
    }

    fn pick_ai_marshal_airdrop_target(
        &self,
        ai_house: InternedId,
        enemy_aim: (u16, u16),
        rules: &RuleSet,
    ) -> (u16, u16) {
        let base_anchor = self.trainer_base_anchor(ai_house).unwrap_or(enemy_aim);
        let step_x = (i32::from(base_anchor.0) - i32::from(enemy_aim.0)).signum();
        let step_y = (i32::from(base_anchor.1) - i32::from(enemy_aim.1)).signum();
        let cand_x = i32::from(enemy_aim.0) + step_x * 6;
        let cand_y = i32::from(enemy_aim.1) + step_y * 6;
        if let (Ok(ux), Ok(uy)) = (u16::try_from(cand_x), u16::try_from(cand_y))
            && let Some(valid) = self.resolve_nearest_valid_strategic_drop_center((ux, uy), rules)
        {
            return valid;
        }
        self.resolve_nearest_valid_strategic_drop_center(enemy_aim, rules)
            .unwrap_or(enemy_aim)
    }
}

#[cfg(all(test, tests_sim_c_g))]
mod tests {
    use super::*;
    use crate::map::entities::EntityCategory;
    use crate::rules::ruleset::RuleSet;
    use crate::rules::terrain_rules::LandType;
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiGunnerLoadout, AiPresetExt, AiProdSpeed, AiRoleWeights,
        AiStrategicAirdropRule, AiTacticalStyle, AiTechTempo,
    };
    use crate::sim::arena_fixture::{clear_ground_ini, flood, rival_arena_with_size};
    use crate::sim::house_state::HouseState;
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
            style: AiTacticalStyle::MassAirAndFlyingArmor,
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

    const STRATEGIC_AIRDROP_EXTRA_INI: &str = "\
[General]
FlightLevel=1200
ParachuteMaxFallRate=-3
BaseUnit=MCV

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

[APWH]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%

[Projectiles]
0=InvisoProj
1=AAProj

[InvisoProj]
Inviso=yes
AA=no
AG=yes

[AAProj]
Inviso=yes
AA=yes
AG=no

[Weapons]
0=RifleWpn
1=LightCannon
2=GunnerBeamA
3=GunnerBeamB
4=SamLauncher

[RifleWpn]
Damage=20
ROF=25
Range=5
Projectile=InvisoProj
Speed=100
Warhead=APWH

[LightCannon]
Damage=65
ROF=45
Range=6
Projectile=InvisoProj
Speed=100
Warhead=APWH

[GunnerBeamA]
Damage=95
ROF=40
Range=7
Projectile=InvisoProj
Speed=100
Warhead=APWH

[GunnerBeamB]
Damage=120
ROF=50
Range=8
Projectile=InvisoProj
Speed=100
Warhead=APWH

[SamLauncher]
Damage=80
ROF=20
Range=14
Projectile=AAProj
Speed=100
Warhead=APWH

[BuildingTypes]
0=TEST_CONYARD
1=TEST_AIRBASE
2=TEST_BLOCK_BLDG

[TEST_CONYARD]
Strength=1000
Armor=concrete
TechLevel=1
Cost=2500
Sight=6
ConstructionYard=yes
Factory=BuildingType
Foundation=2x2
Owner=Americans,Russians

[TEST_AIRBASE]
Strength=900
Armor=steel
TechLevel=3
Cost=1000
Sight=6
Factory=AircraftType
Helipad=yes
NumberOfDocks=4
Foundation=2x2
Owner=Americans,Russians

[TEST_BLOCK_BLDG]
Strength=800
Armor=concrete
TechLevel=2
Cost=600
Foundation=3x3
Owner=Americans,Russians

[InfantryTypes]
0=TEST_DROP_INF_A
1=TEST_DROP_INF_B
2=TEST_CUSTOM_INF

[TEST_DROP_INF_A]
Strength=120
Armor=none
TechLevel=1
Cost=150
Speed=4
SpeedType=Foot
Primary=RifleWpn
Owner=Americans
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}

[TEST_DROP_INF_B]
Strength=140
Armor=flak
TechLevel=2
Cost=250
Speed=4
SpeedType=Foot
Primary=RifleWpn
Owner=Americans
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}

[TEST_CUSTOM_INF]
Strength=180
Armor=plate
TechLevel=5
Cost=500
Speed=5
SpeedType=Foot
Primary=RifleWpn
Owner=Americans
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}

[VehicleTypes]
0=MCV
1=TEST_LIGHT_VEH_A
2=TEST_GUNNER_VEH
3=TEST_AA_TRUCK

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

[TEST_LIGHT_VEH_A]
Strength=320
Armor=light
TechLevel=3
Cost=700
Speed=8
SpeedType=Track
Size=3
Primary=LightCannon
Owner=Americans
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}

[TEST_GUNNER_VEH]
Strength=360
Armor=medium
TechLevel=4
Cost=850
Speed=8
SpeedType=Wheel
Size=3
Gunner=yes
HasTurret=yes
TurretCount=3
WeaponCount=3
Weapon1=LightCannon
TurretIndex1=0
Weapon2=GunnerBeamA
TurretIndex2=1
Weapon3=GunnerBeamB
TurretIndex3=2
Owner=Americans
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}

[TEST_AA_TRUCK]
Strength=300
Armor=light
TechLevel=2
Cost=600
Speed=6
SpeedType=Track
Size=3
Primary=SamLauncher
Owner=Russians
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}

[AircraftTypes]
0=PDPLANE

[PDPLANE]
Strength=450
Armor=light
TechLevel=-1
Cost=1000
Speed=16
PitchSpeed=1.1
FlightLevel=1200
Landable=no
AirportBound=no
Passengers=12
Selectable=no
Owner=Americans,Russians
Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}
";

    fn build_airdrop_test_world(size: u16) -> (Simulation, RuleSet) {
        let rules = RuleSet::from_ini(&clear_ground_ini(STRATEGIC_AIRDROP_EXTRA_INI))
            .expect("valid strategic airdrop test rules");
        let mut sim = rival_arena_with_size(&rules, 42, size);
        // Expand playfield bounds to cover the full `size x size` test arena (rival_arena_with_size
        // defaults to OPEN_PLAYFIELD sized for 32x32).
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

        let us = sim.interner.intern("Americans");
        let enemy = sim.interner.intern("Russians");
        let ai = sim.interner.intern("AllyAI_1");
        sim.houses
            .register(HouseState::new(ai, 0, Some(us), false, 50_000, 10));
        sim.session.set_current_house_for_test(Some(us));
        sim.houses.get_mut(&us).unwrap().set_is_human_for_test(true);
        let mut effects = FrameEffects::empty();
        sim.make_ally(us, ai, &rules, None, &mut effects, false);
        sim.make_ally(ai, us, &rules, None, &mut effects, false);
        sim.activate_sandbox(us);
        sim.debug_tools.helper_ai_houses.push(ai);

        // Keep every active house alive past ShortGame frame 15 (placed inside SizeDiamond).
        sim.spawn_object_at_height("TEST_CONYARD", us, 34, 34, 0, 0, &rules)
            .expect("player conyard");
        sim.spawn_object_at_height("TEST_CONYARD", enemy, size - 8, size - 8, 0, 0, &rules)
            .expect("enemy conyard");
        sim.spawn_object_at_height("TEST_AIRBASE", ai, 38, 34, 0, 0, &rules)
            .expect("ai airbase");

        (sim, rules)
    }

    #[test]
    fn ten_and_eight_plane_echelon_airdrop_delivers_exact_3_to_1_infantry_and_vehicles_and_recycles()
    {
        let (mut sim, rules) = build_airdrop_test_world(64);
        let us = sim.interner.intern("Americans");

        // Target (44, 52) inside SizeDiamond(64, 64) (`44 + 52 = 96 > 64`):
        // South border distance (`61 - 52 = 9`) is strictly nearer than East (`17`), West (`42`), and North (`50`).
        let launched = sim
            .trainer_launch_strategic_airdrop(10, false, (44, 52), &rules)
            .expect("10-plane strategic airdrop");
        assert_eq!(launched, 10, "must spawn all 10 cargo planes");

        let plane_ids: Vec<u64> = sim
            .debug_tools
            .strategic_airdrop
            .active_planes
            .keys()
            .copied()
            .collect();
        assert_eq!(plane_ids.len(), 10);

        let mut distinct_entry_cells = BTreeSet::new();
        let mut total_cargo_inf = 0usize;
        let mut total_cargo_veh = 0usize;
        let terrain_ref = sim.map.resolved_terrain.as_ref();

        for &pid in &plane_ids {
            let st = &sim.debug_tools.strategic_airdrop.active_planes[&pid];
            assert_eq!(
                st.approach_edge,
                ApproachEdge::South,
                "planes must enter from the nearest map edge (South)"
            );
            let plane = sim.substrate.entities.get(pid).expect("plane entity");
            assert!(
                plane.position.ry() >= 48,
                "plane must spawn near South edge in staggered depth, got ry={}",
                plane.position.ry()
            );
            distinct_entry_cells.insert((plane.position.rx(), plane.position.ry()));

            let fly_h = crate::sim::movement::air_movement::current_fly_height(plane, terrain_ref);
            assert!(
                fly_h >= 1000,
                "cargo plane must fly at real airborne altitude (>=1000 leptons), got {fly_h}"
            );
            let plane_obj = sim
                .interner
                .object_type(plane.type_ref(), &rules)
                .expect("plane type");
            assert!(
                crate::sim::air_interception::is_airborne_enemy_type(plane_obj, fly_h),
                "cargo plane must be classified airborne and AA-interceptable"
            );

            let pax_slice = plane
                .passenger_role()
                .cargo()
                .expect("plane cargo")
                .passengers();
            assert_eq!(pax_slice.len(), 8);
            for &pax_id in pax_slice {
                let pax = sim.substrate.entities.get(pax_id).expect("pax");
                match pax.category() {
                    EntityCategory::Infantry => total_cargo_inf += 1,
                    EntityCategory::Unit => total_cargo_veh += 1,
                    other => panic!("unexpected cargo category: {other:?}"),
                }
            }
        }
        assert_eq!(
            distinct_entry_cells.len(),
            10,
            "all 10 planes must occupy distinct double-column V-wedge echelon cells"
        );
        assert_eq!(total_cargo_inf, 60, "10 planes must carry 60 infantry");
        assert_eq!(total_cargo_veh, 20, "10 planes must carry 20 light vehicles");

        let mut saw_parachuting = false;
        for _ in 0..260 {
            advance_sim_ticks(&mut sim, &rules, 1);
            if !saw_parachuting {
                saw_parachuting = sim
                    .substrate
                    .entities
                    .values()
                    .any(|e| e.owner() == us && e.is_falling_down());
            }
        }
        assert!(
            saw_parachuting,
            "paradropped units must descend via real parachute fall"
        );

        let live_inf = sim
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == us
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && e.category() == EntityCategory::Infantry
            })
            .count();
        let live_veh = sim
            .substrate
            .entities
            .values()
            .filter(|e| {
                e.owner() == us
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && e.category() == EntityCategory::Unit
            })
            .count();
        assert_eq!(live_inf, 60, "all 60 paratroopers must land alive on dry ground");
        assert_eq!(live_veh, 20, "all 20 light vehicles must land alive on dry ground");
        assert!(
            sim.debug_tools.strategic_airdrop.active_planes.is_empty(),
            "empty strategic cargo planes must exit and recycle cleanly"
        );

        let launched_8 = sim
            .trainer_launch_strategic_airdrop(8, false, (32, 46), &rules)
            .expect("8-plane strategic airdrop");
        assert_eq!(launched_8, 8);
    }

    #[test]
    fn strategic_airdrop_strictly_avoids_water_cliffs_and_building_footprints_and_honors_custom_squad()
    {
        let (mut sim, rules) = build_airdrop_test_world(64);
        let us = sim.interner.intern("Americans");

        // Flood a lake around (42..=48, 42..=48) inside SizeDiamond(64, 64), raise a cliff ridge
        // (level=4) at y=41, and stamp a 3x3 building at (50, 44).
        flood(
            &mut sim,
            &rules,
            64,
            (42..=48_u16).flat_map(|y| (42..=48_u16).map(move |x| (x, y))),
        );
        if let Some(ref mut terrain) = sim.map.resolved_terrain {
            for x in 40..=52_u16 {
                if let Some(c) = terrain.cell_mut_for_test(x, 41) {
                    c.level = 4;
                }
            }
        }
        sim.spawn_object_at_height("TEST_BLOCK_BLDG", us, 50, 44, 0, 0, &rules)
            .expect("obstacle building");

        sim.debug_tools
            .custom_ai_squad
            .insert("TEST_CUSTOM_INF".to_owned(), 4);

        let launched = sim
            .trainer_launch_strategic_airdrop(8, true, (45, 45), &rules)
            .expect("water-recentered custom-squad airdrop");
        assert_eq!(launched, 8);

        advance_sim_ticks(&mut sim, &rules, 260);

        let mut custom_landed = 0usize;
        for e in sim.substrate.entities.values() {
            if e.owner() != us
                || !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.category() != EntityCategory::Infantry
            {
                continue;
            }
            assert_eq!(
                sim.interner.resolve(e.type_ref()),
                "TEST_CUSTOM_INF",
                "use_custom_squad=true must board the player's custom_ai_squad"
            );
            let (rx, ry) = (e.position.rx(), e.position.ry());
            assert!(
                !(42..=48).contains(&rx) || !(42..=48).contains(&ry),
                "paratrooper must NEVER drop into water cell ({rx}, {ry})"
            );
            assert!(
                !(50..=52).contains(&rx) || !(44..=46).contains(&ry),
                "paratrooper must NEVER drop inside 3x3 building footprint ({rx}, {ry})"
            );
            custom_landed += 1;
        }
        assert_eq!(custom_landed, 64, "8 custom-squad planes * 8 slots = 64 custom troopers");
    }

    #[test]
    fn ai_marshal_periodic_strategic_airdrop_launches_with_extra_gunner_vehicles_and_assaults() {
        static EXTRA_VEHS: [&str; 1] = ["TEST_GUNNER_VEH"];
        static GUNNER_SLOTS: [u8; 2] = [1, 2];
        static GUNNER_LOADOUTS: [AiGunnerLoadout; 1] = [AiGunnerLoadout {
            unit_type: "TEST_GUNNER_VEH",
            weapon_slots: &GUNNER_SLOTS,
        }];
        static MARSHAL_EXT: AiPresetExt = AiPresetExt {
            gunner_loadouts: &GUNNER_LOADOUTS,
            strategic_airdrop: Some(AiStrategicAirdropRule {
                plane_count: 8,
                base_interval_frames: 120,
                extra_vehicles: &EXTRA_VEHS,
            }),
            ..AiPresetExt::EMPTY
        };
        static MARSHAL_PRESET: AiDoctrinePreset =
            make_test_preset("test_air_marshal_strategic_drop", 0, &MARSHAL_EXT);

        let (mut sim, rules) = build_airdrop_test_world(64);
        let ai = sim.interner.intern("AllyAI_1");
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ai, &MARSHAL_PRESET);

        let mut saw_ai_planes = false;
        for _ in 0..320 {
            advance_sim_ticks(&mut sim, &rules, 1);
            if sim
                .debug_tools
                .strategic_airdrop
                .active_planes
                .values()
                .any(|p| p.owner == ai && p.is_ai_marshal)
            {
                saw_ai_planes = true;
            }
        }
        assert!(
            saw_ai_planes,
            "AI Marshal strategic_airdrop must periodically launch airborne cargo echelon"
        );

        let mut gunner_veh_count = 0usize;
        for e in sim.substrate.entities.values() {
            if e.owner() == ai
                && e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && sim.interner.resolve(e.type_ref()) == "TEST_GUNNER_VEH"
            {
                gunner_veh_count += 1;
                assert!(
                    matches!(e.current_weapon_number(), 1 | 2),
                    "paradropped extra_vehicles with gunner_loadouts must select whitelisted slot [1, 2], got {}",
                    e.current_weapon_number()
                );
            }
        }
        assert!(
            gunner_veh_count >= 8,
            "8-plane Marshal strategic airdrop must deliver extra_vehicles (got {gunner_veh_count})"
        );
    }

    #[test]
    fn phase3_airdrop_interval_no_overflow_and_utf8_aircraft_id_safe() {
        assert!(
            strategic_airdrop_effective_interval(u32::MAX, AiProdSpeed::Fast2x) >= 180,
            "Fast2x scaling must not overflow u32 on extreme base intervals"
        );
        let rules = RuleSet::from_ini(&clear_ground_ini(
            "[Countries]\n0=Americans\n\
             [Sides]\nGDI=Americans\n\
             [Americans]\nSide=GDI\n\
             [AircraftTypes]\n0=ABCDEFé\n\
             [ABCDEFé]\nStrength=200\nCost=100\nSpeed=12\nAirportBound=no\n",
        ))
        .unwrap();
        let mut sim = rival_arena_with_size(&rules, 9, 32);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let us = sim.interner.intern("Americans");
        let picked = sim.resolve_strategic_cargo_plane_type(us, &rules);
        assert_eq!(picked.as_deref(), Some("ABCDEFé"));
    }

    #[test]
    fn ai_marshal_strategic_airdrop_respects_per_house_runaway_combat_cap() {
        static MARSHAL_EXT: AiPresetExt = AiPresetExt {
            strategic_airdrop: Some(AiStrategicAirdropRule {
                plane_count: 8,
                base_interval_frames: 120,
                extra_vehicles: &[],
            }),
            ..AiPresetExt::EMPTY
        };
        static MARSHAL_PRESET: AiDoctrinePreset =
            make_test_preset("test_air_marshal_runaway_cap", 0, &MARSHAL_EXT);

        let (mut sim, rules) = build_airdrop_test_world(64);
        let us = sim.interner.intern("Americans");
        let ally1 = sim.interner.intern("AllyAI_1");
        let ally2 = sim.interner.intern("AllyAI_2");
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;

        let mut effects = FrameEffects::empty();
        for (index, house_name) in [
            "AllyAI_2",
            "AllyAI_3",
            "AllyAI_4",
            "AllyAI_5",
            "AllyAI_6",
        ]
        .into_iter()
        .enumerate()
        {
            let house = sim.interner.intern(house_name);
            sim.houses
                .register(HouseState::new(house, 0, Some(us), false, 50_000, 10));
            sim.make_ally(us, house, &rules, None, &mut effects, false);
            sim.make_ally(house, us, &rules, None, &mut effects, false);
            sim.debug_tools.helper_ai_houses.push(house);
            sim.spawn_object_at_height(
                "TEST_CONYARD",
                house,
                26 + (index as u16 * 3),
                40,
                0,
                0,
                &rules,
            )
            .expect("additional AI house conyard");
        }

        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ally1, &MARSHAL_PRESET);
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(ally2, &MARSHAL_PRESET);

        // Enable optional per-house anti-lag cap (`enforce_unit_cap = true`) and give AllyAI_1
        // a per-house cap of 46 (`house_runaway_cap = 92`). At 45 live units, launching an 8-plane
        // (64-unit) wave would push total to 109 > 92, so AllyAI_1 is gated while AllyAI_2 (0 units)
        // launches independently without any shared global cap starvation.
        sim.debug_tools.ai_doctrine.enforce_unit_cap = true;
        let ally1_idx =
            crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&sim.houses, ally1).unwrap();
        sim.debug_tools
            .ai_doctrine
            .house_unit_caps
            .insert(ally1_idx, 46);
        for idx in 0..45u16 {
            let x = 20 + (idx % 10);
            let y = 20 + (idx / 10);
            sim.spawn_object_at_height("TEST_GUNNER_VEH", ally1, x, y, 0, 0, &rules)
                .expect("AllyAI_1 combat unit");
        }

        assert_eq!(sim.count_ai_house_mobile_combat_units(ally1, &rules), 45);
        assert_eq!(sim.count_ai_house_mobile_combat_units(ally2, &rules), 0);

        let mut saw_ally1_planes = false;
        let mut saw_ally2_planes = false;
        for _ in 0..160 {
            advance_sim_ticks(&mut sim, &rules, 1);
            if sim
                .debug_tools
                .strategic_airdrop
                .active_planes
                .values()
                .any(|p| p.owner == ally1 && p.is_ai_marshal)
            {
                saw_ally1_planes = true;
            }
            if sim
                .debug_tools
                .strategic_airdrop
                .active_planes
                .values()
                .any(|p| p.owner == ally2 && p.is_ai_marshal)
            {
                saw_ally2_planes = true;
            }
        }

        assert!(
            !saw_ally1_planes
                && sim
                    .debug_tools
                    .strategic_airdrop
                    .ai_house_last_launch
                    .get(&ally1)
                    .is_none(),
            "AllyAI_1 must not launch when its wave would exceed the per-house runaway cap"
        );
        assert!(
            saw_ally2_planes,
            "AllyAI_2 must launch while it remains under the per-house combat cap"
        );
    }

    #[test]
    fn ai_marshal_airdrop_mobile_combat_counter_excludes_spawner_children_and_seekers() {
        let rules = RuleSet::from_ini(&clear_ground_ini(
            "[Countries]\n0=Americans\n\
             [Sides]\nGDI=Americans\n\
             [Americans]\nSide=GDI\n\
             [VehicleTypes]\n0=TEST_TANK\n1=TEST_CARRIER\n2=TEST_SPAWN_CHILD\n3=TEST_HUNTER\n4=TEST_UNSEL\n\
             [TEST_TANK]\nStrength=300\nCost=700\nOwner=Americans\n\
             [TEST_CARRIER]\nStrength=400\nCost=1500\nSpawns=TEST_SPAWN_CHILD\nSpawnsNumber=2\nOwner=Americans\n\
             [TEST_SPAWN_CHILD]\nStrength=80\nCost=100\nOwner=Americans\n\
             [TEST_HUNTER]\nStrength=80\nCost=100\nHunterSeeker=yes\nOwner=Americans\n\
             [TEST_UNSEL]\nStrength=80\nCost=100\nSelectable=no\nOwner=Americans\n",
        ))
        .unwrap();
        let mut sim = rival_arena_with_size(&rules, 11, 32);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let us = sim.interner.intern("Americans");
        let ai = sim.interner.intern("AllyAI_1");
        sim.houses
            .register(HouseState::new(ai, 0, Some(us), false, 50_000, 10));

        for (ty, row) in [
            ("TEST_SPAWN_CHILD", 10),
            ("TEST_HUNTER", 12),
            ("TEST_UNSEL", 14),
        ] {
            for x in 10..15 {
                sim.spawn_object_at_height(ty, ai, x, row, 0, 0, &rules)
                    .expect("excluded unit");
            }
        }
        assert_eq!(
            sim.count_ai_house_mobile_combat_units(ai, &rules),
            0,
            "selectable spawner children, HunterSeeker=yes, and Selectable=no units must count as 0"
        );

        for x in [10, 12] {
            sim.spawn_object_at_height("TEST_TANK", ai, x, 16, 0, 0, &rules)
                .expect("normal tank");
        }
        assert_eq!(sim.count_ai_house_mobile_combat_units(ai, &rules), 2);
    }
}
