//! Offline, rule-driven forward deployment of defensive structures.

use super::{
    AiDoctrinePreset, AiPresetExt, AiProdSpeed, AnimClassSpawnDescriptor, BTreeMap, BTreeSet,
    DebugSessionContext, EntityCategory, FrameEffects, GameEntity, InternedId, LandType,
    ObjectCategory, ObjectType, PlacementEvidence, RuleSet, Simulation, UninitContext,
};
use crate::map::cell_index::NativeCellIdentity;
use crate::rules::object_type::BuildCategory;
use crate::sim::ai_doctrine::AiChronoDefensePush;
use crate::sim::anim_class::AnimWorldCoord;
use crate::sim::build_site::{can_place_building_at, cell_is_protected_bridge_infrastructure};
use crate::sim::entity_store::EntityStore;

type Cell = (u16, u16);

#[derive(Clone, Default, Debug)]
pub(super) struct ChronoDefensePushRuntimeState {
    last_spawn_frame: BTreeMap<InternedId, u32>,
    spawned_turrets: BTreeMap<InternedId, Vec<u64>>,
    spawn_seq: BTreeMap<InternedId, u64>,
}

fn live_structure(e: &GameEntity) -> bool {
    e.category() == EntityCategory::Structure
        && e.lifecycle.object_alive()
        && !e.lifecycle.in_limbo()
        && !e.death.is_dying()
}

/// A live on-map structure still owned by `house`.
/// Structures that change owner (e.g., engineer capture) or enter limbo are intentionally
/// dropped from `spawned_turrets` on prune/tick so they no longer count against `max_alive`
/// or act as this house's frontline rally beacon.
fn live_turret(ents: &EntityStore, house: InternedId, id: u64) -> Option<&GameEntity> {
    ents.get(id)
        .filter(|e| e.owner() == house && live_structure(e))
}

impl ChronoDefensePushRuntimeState {
    pub(super) fn prune(
        &mut self,
        live_houses: &BTreeSet<InternedId>,
        ents: &EntityStore,
        _frame: u32,
    ) {
        self.last_spawn_frame.retain(|h, _| live_houses.contains(h));
        self.spawn_seq.retain(|h, _| live_houses.contains(h));
        self.spawned_turrets.retain(|&h, ids| {
            if !live_houses.contains(&h) {
                return false;
            }
            ids.retain(|&id| live_turret(ents, h, id).is_some());
            !ids.is_empty()
        });
    }
}

pub(super) fn has_frontline_anchor_behavior(ext: &AiPresetExt) -> bool {
    !ext.frontline_defense_anchor_types.is_empty()
        || ext
            .chrono_defense_push
            .is_some_and(|c| c.act_as_rally_beacon)
}

const fn chrono_push_effective_interval(base_interval_frames: u32, speed: AiProdSpeed) -> u32 {
    let scaled = match speed {
        AiProdSpeed::Normal1x => base_interval_frames,
        AiProdSpeed::Fast2x => (base_interval_frames as u64 * 3 / 4) as u32,
        AiProdSpeed::Ultra4x => base_interval_frames / 2,
        AiProdSpeed::Burst1000 => base_interval_frames / 4,
    };
    if scaled < 60 { 60 } else { scaled }
}

/// Build deterministic ordered candidate defenses for `seq`, starting at the weighted
/// selection and wrapping across the remaining valid building entries (deduplicated by ID)
/// so an unplaceable larger footprint cannot stall smaller defenses forever.
fn defense_candidates_for_sequence<'a>(
    rules: &'a RuleSet,
    cfg: AiChronoDefensePush,
    seq: u64,
) -> Vec<&'a ObjectType> {
    let entries: Vec<(&'a ObjectType, u64)> = cfg
        .defense_pool
        .iter()
        .filter_map(|&(id, weight)| {
            if weight == 0 {
                return None;
            }
            let obj = rules.object(id)?;
            (obj.category == ObjectCategory::Building).then_some((obj, u64::from(weight)))
        })
        .collect();
    let total_weight: u64 = entries.iter().map(|&(_, w)| w).sum();
    let Some(mut slot) = seq.checked_rem(total_weight) else {
        return Vec::new();
    };
    let mut start_idx = 0;
    for (idx, &(_, weight)) in entries.iter().enumerate() {
        if slot < weight {
            start_idx = idx;
            break;
        }
        slot -= weight;
    }
    let mut out = Vec::with_capacity(entries.len());
    for offset in 0..entries.len() {
        let obj = entries[(start_idx + offset) % entries.len()].0;
        if !out.iter().any(|prev: &&ObjectType| prev.id.eq_ignore_ascii_case(&obj.id)) {
            out.push(obj);
        }
    }
    out
}

fn target_tier(obj: &ObjectType) -> u8 {
    if obj.construction_yard {
        0
    } else if obj.super_weapon.is_some() || obj.super_weapon2.is_some() {
        1
    } else if obj.build_cat == Some(BuildCategory::Tech) {
        2
    } else if obj.factory_type().is_some() {
        3
    } else {
        4
    }
}

fn position(e: &GameEntity) -> Cell {
    (e.position.rx(), e.position.ry())
}

fn distance_squared(a: Cell, b: Cell) -> u64 {
    u64::from(a.0.abs_diff(b.0)).pow(2) + u64::from(a.1.abs_diff(b.1)).pow(2)
}

// Fixed-point Euclidean projection keeps diagonal pushes deterministic. Round only
// the final coordinates, then enforce the exact squared distance at placement.
fn frontier(origin: Cell, target: Cell, cfg: AiChronoDefensePush) -> (i32, i32) {
    const SCALE: i64 = 1024;
    let length = ((distance_squared(origin, target) as i64) * SCALE * SCALE).isqrt();
    let remaining = (length - i64::from(cfg.step_cells) * SCALE).clamp(
        i64::from(cfg.min_dist_to_target) * SCALE,
        i64::from(cfg.max_dist_to_target) * SCALE,
    );
    let project = |a: u16, b: u16| {
        let delta = i64::from(a) - i64::from(b);
        let offset = (delta * remaining + delta.signum() * (length / 2)) / length.max(1);
        i32::from(b) + offset as i32
    };
    (project(origin.0, target.0), project(origin.1, target.1))
}

impl Simulation {
    pub(super) fn newest_live_chrono_defense_beacon(&self, ai_house: InternedId) -> Option<Cell> {
        self.debug_tools
            .general_ai
            .chrono_defense_push
            .spawned_turrets
            .get(&ai_house)?
            .iter()
            .rev()
            .find_map(|&id| live_turret(&self.substrate.entities, ai_house, id).map(position))
    }

    fn chrono_push_axis(
        &self,
        house: InternedId,
        cfg: AiChronoDefensePush,
        rules: &RuleSet,
    ) -> Option<(Cell, Cell)> {
        let ents = &self.substrate.entities;
        let anchors: Vec<_> = ents
            .values()
            .filter(|e| {
                e.owner() == house
                    && live_structure(e)
                    && cfg
                        .anchor_buildings
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(self.interner.resolve(e.type_ref())))
            })
            .collect();
        if anchors.is_empty() {
            return None;
        }
        let turrets = self
            .debug_tools
            .general_ai
            .chrono_defense_push
            .spawned_turrets
            .get(&house);
        let origins = if let Some(ids) = turrets.filter(|ids| !ids.is_empty()) {
            ids.iter()
                .filter_map(|&id| live_turret(ents, house, id))
                .collect()
        } else {
            anchors
        };

        // Each prospective target chooses its own nearest origin before comparing targets.
        ents.values()
            .filter_map(|e| {
                let other = e.owner();
                if other == house
                    || !live_structure(e)
                    || self.house_alliances.is_allied(&self.interner, house, other)
                    || self.houses.get(&other).is_none_or(|h| h.is_defeated())
                    || self.house_is_passive_or_parent(other, rules)
                {
                    return None;
                }
                let tier = target_tier(self.interner.object_type(e.type_ref(), rules)?);
                let target = position(e);
                let (distance, _, origin) = origins
                    .iter()
                    .map(|o| {
                        let origin = position(o);
                        (distance_squared(origin, target), o.stable_id(), origin)
                    })
                    .min()?;
                Some(((tier, distance, e.stable_id()), (origin, target)))
            })
            .min_by_key(|(key, _)| *key)
            .map(|(_, axis)| axis)
    }

    fn chrono_push_site_clear(
        &self,
        house: InternedId,
        obj: &ObjectType,
        (x, y): Cell,
        rules: &RuleSet,
    ) -> bool {
        let Some(terrain) = self.map.resolved_terrain.as_ref() else {
            return false;
        };
        let Some(base) = terrain.cell(x, y) else {
            return false;
        };
        let overlays = self.map.overlay_grid.as_ref();
        // Dynamic AI's normal placement allows slopes and certain overrides. A
        // teleport must have clear, level, buildable land under the whole footprint.
        for (dx, dy) in obj.foundation.cell_offsets() {
            let (Some(rx), Some(ry)) = (x.checked_add_signed(dx), y.checked_add_signed(dy)) else {
                return false;
            };
            let Some(index) = terrain.index(rx, ry) else {
                return false;
            };
            let cell = &terrain.cells()[index];
            if cell.level != base.level
                || cell.slope_type != 0
                || cell.land_type == LandType::Water.as_index()
                || cell.land_type == LandType::Rock.as_index()
                || terrain.native_cell_is_water_set_tile(NativeCellIdentity::Real(index))
                || !rules
                    .terrain_rules
                    .semantics_for_land_type(cell.land_type)
                    .is_some_and(|s| s.buildable)
                || self
                    .substrate
                    .occupancy
                    .get(rx, ry)
                    .is_some_and(|c| !c.is_empty())
                || cell_is_protected_bridge_infrastructure(
                    Some(terrain),
                    overlays,
                    &self.substrate.occupancy,
                    &self.substrate.entities,
                    &self.interner,
                    rules,
                    rx,
                    ry,
                )
            {
                return false;
            }
        }
        can_place_building_at(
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
            Some(terrain),
            overlays,
            rules,
            Some(rules.overlay_registry()),
            obj,
            (x as i16, y as i16),
            Some(house),
            None,
            None,
        )
    }

    fn chrono_push_site(
        &self,
        house: InternedId,
        obj: &ObjectType,
        cfg: AiChronoDefensePush,
        (origin, target): (Cell, Cell),
        rules: &RuleSet,
    ) -> Option<Cell> {
        let terrain = self.map.resolved_terrain.as_ref()?;
        let (cx, cy) = frontier(origin, target, cfg);
        let min2 = u64::from(cfg.min_dist_to_target).pow(2);
        let max2 = u64::from(cfg.max_dist_to_target).pow(2);
        // Clip the square rings to the map and target's bounding box, including
        // when the ideal cell lies outside the playfield.
        let limit = i32::from(cfg.max_dist_to_target);
        let bounds = |center: u16, size: u16| {
            (
                (i32::from(center) - limit).max(0),
                (i32::from(center) + limit).min(i32::from(size) - 1),
            )
        };
        let (left, right) = bounds(target.0, terrain.width());
        let (top, bottom) = bounds(target.1, terrain.height());
        let end = (cx - left).max(right - cx).max(cy - top).max(bottom - cy);
        let valid = |&(x, y): &(i32, i32)| {
            let cell = (x as u16, y as u16);
            (min2..=max2).contains(&distance_squared(cell, target))
                && self.chrono_push_site_clear(house, obj, cell, rules)
        };
        for r in 0..=end {
            let rows = [cy - r, cy + r]
                .into_iter()
                .take(if r == 0 { 1 } else { 2 })
                .filter(|y| (top..=bottom).contains(y))
                .flat_map(|y| ((cx - r).max(left)..=(cx + r).min(right)).map(move |x| (x, y)));
            let sides = [cx - r, cx + r]
                .into_iter()
                .filter(|x| (left..=right).contains(x))
                .flat_map(|x| {
                    ((cy - r + 1).max(top)..=(cy + r - 1).min(bottom)).map(move |y| (x, y))
                });
            if let Some((x, y)) = rows.chain(sides).find(valid) {
                return Some((x as u16, y as u16));
            }
        }
        None
    }

    fn spawn_chrono_defense(
        &mut self,
        house: InternedId,
        obj: &ObjectType,
        (rx, ry): Cell,
        rules: &RuleSet,
    ) -> Option<u64> {
        let z = self.map.resolved_terrain.as_ref()?.cell(rx, ry)?.level;
        let mut effects = FrameEffects::empty();
        let pid = self.construct_object_limbo_at_height(
            &obj.id,
            house,
            rx,
            ry,
            0,
            z,
            rules,
            &mut effects,
        )?;
        if self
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
            .is_none()
        {
            self.uninit_with_context(pid, UninitContext::new(rules).with_effects(&mut effects));
            self.process_pending_delete_with(rules, &mut effects, 1, self.session.started());
            return None;
        }
        if let Some(name) = [
            rules.general.chrono_blast_dest_anim.as_str(),
            rules.general.warp_in.name.as_str(),
        ]
        .into_iter()
        .find(|name| !name.is_empty() && rules.art().anim_runtime_config(name).is_some())
        {
            let anim_id = self.interner.intern(name);
            let _ = self.spawn_anim_at_world(
                rules,
                AnimClassSpawnDescriptor::new(
                    anim_id,
                    rx,
                    ry,
                    Default::default(),
                    Default::default(),
                    z,
                ),
                AnimWorldCoord {
                    x: i32::from(rx) * 256 + 128,
                    y: i32::from(ry) * 256 + 128,
                    z: i32::from(z) * 104,
                },
            );
        }
        Some(pid)
    }

    pub(super) fn tick_chrono_defense_push(
        &mut self,
        dynamic_houses: &[InternedId],
        dynamic_presets: &[(InternedId, Option<&'static AiDoctrinePreset>)],
        frame: u32,
        rules: &RuleSet,
    ) {
        if self.debug_tools.context != DebugSessionContext::Offline {
            return;
        }
        for &(house, preset) in dynamic_presets {
            let Some(cfg) = preset.and_then(|p| p.ext.chrono_defense_push) else {
                continue;
            };
            if !dynamic_houses.contains(&house)
                || cfg.max_alive == 0
                || cfg.anchor_buildings.is_empty()
                || cfg.defense_pool.is_empty()
                || cfg.min_dist_to_target > cfg.max_dist_to_target
            {
                continue;
            }
            let state = &mut self.debug_tools.general_ai.chrono_defense_push;
            if let Some(ids) = state.spawned_turrets.get_mut(&house) {
                ids.retain(|&id| live_turret(&self.substrate.entities, house, id).is_some());
                if ids.len() >= usize::from(cfg.max_alive) {
                    continue;
                }
            }
            let interval = chrono_push_effective_interval(
                cfg.base_interval_frames,
                self.debug_tools.ai_doctrine.prod_speed,
            );
            let last = state.last_spawn_frame.get(&house).copied().unwrap_or(0);
            if frame.saturating_sub(last) < interval {
                continue;
            }
            let seq = state.spawn_seq.get(&house).copied().unwrap_or(0);
            let candidates = defense_candidates_for_sequence(rules, cfg, seq);
            if candidates.is_empty() {
                continue;
            }
            let Some(axis) = self.chrono_push_axis(house, cfg, rules) else {
                continue;
            };
            let Some((obj, site)) = candidates
                .into_iter()
                .find_map(|obj| self.chrono_push_site(house, obj, cfg, axis, rules).map(|s| (obj, s)))
            else {
                continue;
            };
            if let Some(id) = self.spawn_chrono_defense(house, obj, site, rules) {
                let state = &mut self.debug_tools.general_ai.chrono_defense_push;
                state.spawned_turrets.entry(house).or_default().push(id);
                state.last_spawn_frame.insert(house, frame);
                state.spawn_seq.insert(house, seq.wrapping_add(1));
            }
        }
    }
}

#[cfg(all(test, tests_sim_c_g))]
mod tests {
    use super::super::pending_or_current_mission;
    use super::*;
    use crate::rules::ini_parser::IniFile;
    use crate::sim::ai_doctrine::{AiRoleWeights, AiTacticalStyle, AiTechTempo};
    use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size};
    use crate::sim::house_state::HouseState;
    use crate::sim::mission::MissionType;
    use crate::sim::scenario_session::ScenarioGameMode;

    const PUSH: AiChronoDefensePush = AiChronoDefensePush {
        anchor_buildings: &["rELay"],
        defense_pool: &[
            ("Unknown", 9),
            ("Rover", 4),
            ("Post", 0),
            ("Tower", 2),
            ("Post", 1),
        ],
        base_interval_frames: 240,
        max_alive: 3,
        step_cells: 8,
        min_dist_to_target: 8,
        max_dist_to_target: 32,
        act_as_rally_beacon: true,
    };
    static BEACON: AiPresetExt = AiPresetExt {
        chrono_defense_push: Some(PUSH),
        defense_power_drain_pct: 25,
        ..AiPresetExt::EMPTY
    };
    static NO_BEACON: AiPresetExt = AiPresetExt {
        chrono_defense_push: Some(AiChronoDefensePush {
            act_as_rally_beacon: false,
            ..PUSH
        }),
        ..AiPresetExt::EMPTY
    };
    const fn preset(ext: &'static AiPresetExt) -> AiDoctrinePreset {
        AiDoctrinePreset {
            id: "push",
            name_zh: "Push",
            side_index: 0,
            country_hint: "",
            style: AiTacticalStyle::InfantryArmorCombined,
            tempo: AiTechTempo::T2Mid,
            preferred_units: &[],
            weights: AiRoleWeights::new(1, 1, 1, 1, 1, 1, 1, 1),
            attack_threshold: 6,
            ext,
        }
    }
    static ACTIVE: AiDoctrinePreset = preset(&BEACON);
    static SILENT: AiDoctrinePreset = preset(&NO_BEACON);
    static DISABLED: AiDoctrinePreset = preset(&AiPresetExt::EMPTY);

    struct Arena {
        sim: Simulation,
        rules: RuleSet,
        ai: InternedId,
    }
    impl Arena {
        fn new() -> Self {
            let ini = clear_ground_ini(
                "\
[General]\nChronoBlastDest=FLASH\n[Animations]\n0=FLASH\n[Countries]\n0=Blue\n1=Red\n2=Observer\n3=ObserverChild\n4=Neutral\n\
[Sides]\nWest=Blue\nEast=Red,Observer,ObserverChild,Neutral\n\
[Blue]\nSide=West\n[Red]\nSide=East\n\
[Neutral]\nSide=East\nMultiplayPassive=yes\n\
[Observer]\nSide=East\nMultiplayPassive=yes\n\
[ObserverChild]\nSide=East\nParentCountry=Observer\n\
[BuildingTypes]\n0=Relay\n1=Tower\n2=Post\n3=Yard\n4=Launcher\n5=Lab\n6=Plant\n7=Depot\n8=Wide\n\
[VehicleTypes]\n0=Rover\n[SuperWeaponTypes]\n0=Pulse\n[Pulse]\nType=IronCurtain\n\
[Relay]\nStrength=800\n[Tower]\nStrength=400\nIsBaseDefense=yes\nPower=-100\n[Post]\nStrength=500\n\
[Yard]\nStrength=800\nConstructionYard=yes\n[Launcher]\nStrength=800\nSuperWeapon=Pulse\n\
[Lab]\nStrength=600\nBuildCat=Tech\n[Plant]\nStrength=600\nFactory=UnitType\nBuildCat=Infrastructure\n\
[Depot]\nStrength=400\nBuildCat=Resource\n[Wide]\nStrength=700\n\
[Rover]\nStrength=300\nCost=500\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n",
            );
            let art = IniFile::from_str(
                "[FLASH]\nStart=0\nEnd=8\nRate=1\n[Wide]\nFoundation=2x2\n[Tower]\nFoundation=1x1\n[Post]\nFoundation=1x1\n",
            );
            let mut rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art).unwrap();
            rules.install_art_data(crate::rules::art_data::ArtRegistry::from_ini(&art));
            rules.bind_anim_frame_count_for_test("FLASH", 8);
            let mut sim = rival_arena_with_size(&rules, 81, 64);
            sim.map
                .resolved_terrain
                .as_mut()
                .unwrap()
                .set_projectile_water_set_base(500);
            sim.set_debug_session_context(DebugSessionContext::Offline);
            sim.session.set_game_mode(ScenarioGameMode::Skirmish);
            sim.intern_rule_type_ids(&rules);
            sim.resolve_type_handles(&rules);
            for name in [
                "Blue",
                "Red",
                "Neutral",
                "Observer",
                "ObserverChild",
                "Bystander",
                "Friendly",
            ] {
                let id = sim.interner.intern(name);
                let mut house = HouseState::new(id, 0, None, false, 5000, 10);
                house.set_multiplay_passive_for_test(name == "Bystander");
                sim.houses.register(house);
            }
            let ai = sim.interner.intern("Blue");
            let human = sim.interner.intern("Americans");
            sim.session.set_current_house_for_test(Some(human));
            sim.debug_tools.owner = Some(human);
            sim.debug_tools.modified = true;
            sim.debug_tools.helper_ai_houses.push(ai);
            sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
            sim.debug_tools
                .general_ai
                .test_house_presets
                .insert(ai, &ACTIVE);
            Self { sim, rules, ai }
        }

        fn spawn(&mut self, id: &str, owner: &str, x: u16, y: u16) -> u64 {
            self.sim
                .spawn_object(id, owner, x, y, 0, &self.rules)
                .unwrap()
        }
        fn remove(&mut self, id: u64) {
            self.sim.uninit_with_context(
                id,
                UninitContext::new(&self.rules).with_effects(&mut FrameEffects::empty()),
            );
        }
        fn ready() -> Self {
            let mut a = Self::new();
            a.spawn("Relay", "Blue", 8, 32);
            a.spawn("Yard", "Red", 48, 32);
            a
        }
        fn tick(&mut self, frame: u32) {
            let preset = self.sim.dynamic_ai_house_preset(self.ai, &self.rules);
            self.sim
                .tick_chrono_defense_push(&[self.ai], &[(self.ai, preset)], frame, &self.rules);
        }
        fn turrets(&self) -> &[u64] {
            self.sim
                .debug_tools
                .general_ai
                .chrono_defense_push
                .spawned_turrets
                .get(&self.ai)
                .map_or(&[], Vec::as_slice)
        }
        fn beacon(&self) -> Option<Cell> {
            self.sim
                .dynamic_ai_forward_defense_anchor(self.ai, &self.rules)
        }
        fn axis(&self) -> Option<(Cell, Cell)> {
            self.sim.chrono_push_axis(self.ai, PUSH, &self.rules)
        }
    }

    #[test]
    fn requires_active_dynamic_preset_and_offline_context() {
        let mut a = Arena::ready();
        a.sim
            .tick_chrono_defense_push(&[], &[(a.ai, Some(&ACTIVE))], 240, &a.rules);
        a.sim
            .tick_chrono_defense_push(&[a.ai], &[(a.ai, Some(&DISABLED))], 240, &a.rules);
        a.sim
            .tick_chrono_defense_push(&[a.ai], &[(a.ai, None)], 240, &a.rules);
        assert!(a.turrets().is_empty());
        for context in [
            DebugSessionContext::Network,
            DebugSessionContext::Replay,
            DebugSessionContext::Disabled,
        ] {
            // Entering replay locks the session, so each mode needs its own arena.
            let mut a = Arena::ready();
            a.sim.set_debug_session_context(context);
            assert_eq!(a.sim.debug_tools.context, context);
            a.sim
                .tick_chrono_defense_push(&[a.ai], &[(a.ai, Some(&ACTIVE))], 240, &a.rules);
            assert!(a.turrets().is_empty());
            assert_eq!(
                a.sim
                    .entities()
                    .values()
                    .filter(|e| live_structure(e))
                    .count(),
                2
            );
        }
        a.tick(240);
        assert_eq!(a.turrets().len(), 1);
    }

    #[test]
    fn requires_a_live_owned_anchor_even_with_a_previous_turret() {
        let mut a = Arena::new();
        a.spawn("Yard", "Red", 48, 32);
        a.spawn("Relay", "Red", 12, 20);
        a.tick(240);
        assert!(a.turrets().is_empty());
        let relay = a.spawn("Relay", "Blue", 8, 32);
        a.tick(241);
        assert_eq!(a.turrets().len(), 1);
        a.remove(relay);
        a.tick(481);
        assert_eq!(a.turrets().len(), 1);
    }

    #[test]
    fn prioritizes_targets_and_ignores_allies_neutrals_and_passive_parents() {
        let mut a = Arena::new();
        a.spawn("Relay", "Blue", 8, 32);
        a.spawn("Relay", "Blue", 8, 8);
        let friendly = a.sim.interner.intern("Friendly");
        let mut alliances = a.sim.house_alliances.as_map().clone();
        alliances
            .entry("BLUE".to_string())
            .or_default()
            .insert("FRIENDLY".to_string());
        alliances
            .entry("FRIENDLY".to_string())
            .or_default()
            .insert("BLUE".to_string());
        a.sim.install_house_alliances(
            crate::sim::house_diplomacy::HouseAllianceAdmission::Admitted(alliances),
            &a.rules,
        );
        assert!(a.sim.house_alliances.is_allied(&a.sim.interner, a.ai, friendly));
        for (i, owner) in [
            "Friendly",
            "Neutral",
            "Observer",
            "ObserverChild",
            "Bystander",
            "Blue",
        ]
        .into_iter()
        .enumerate()
        {
            a.spawn("Yard", owner, 10 + i as u16 * 3, 24);
        }
        assert_eq!(a.axis(), None);
        for (i, id) in ["Depot", "Plant", "Lab", "Launcher", "Yard"]
            .into_iter()
            .enumerate()
        {
            let x = 16 + 8 * i as u16;
            a.spawn(id, "Red", x, 32);
            assert_eq!(a.axis(), Some(((8, 32), (x, 32))), "{id}");
        }
        a.spawn("Yard", "Red", 24, 8);
        a.spawn("Yard", "Red", 24, 34);
        assert_eq!(a.axis(), Some(((8, 8), (24, 8))));
    }

    #[test]
    fn weighted_push_advances_caps_and_recovers_after_loss() {
        let mut a = Arena::ready();
        for (idx, expected) in ["Tower", "Tower", "Post"].into_iter().enumerate() {
            a.tick((idx as u32 + 1) * 240);
            let e = a.sim.entities().get(a.turrets()[idx]).unwrap();
            assert_eq!(a.sim.interner.resolve(e.type_ref()), expected);
            assert_eq!(position(e), (16 + idx as u16 * 8, 32));
            assert!((8 * 8..=32 * 32).contains(&distance_squared(position(e), (48, 32))));
        }
        a.tick(960);
        assert_eq!(a.turrets().len(), 3);
        a.remove(a.turrets()[0]);
        a.tick(961);
        assert_eq!(a.turrets().len(), 3);
        assert_eq!(a.beacon(), Some((40, 32)));
        let state = &mut a.sim.debug_tools.general_ai.chrono_defense_push;
        assert_eq!(state.spawn_seq[&a.ai], 4);
        state.prune(&BTreeSet::new(), &a.sim.substrate.entities, 962);
        assert!(
            state.spawned_turrets.is_empty()
                && state.spawn_seq.is_empty()
                && state.last_spawn_frame.is_empty()
        );
    }

    #[test]
    fn first_and_subsequent_spawns_wait_for_scaled_interval() {
        for (speed, interval) in [
            (AiProdSpeed::Normal1x, 240),
            (AiProdSpeed::Fast2x, 180),
            (AiProdSpeed::Ultra4x, 120),
            (AiProdSpeed::Burst1000, 60),
        ] {
            assert_eq!(chrono_push_effective_interval(1, speed), 60);
            let mut a = Arena::ready();
            a.sim.debug_tools.ai_doctrine.prod_speed = speed;
            a.tick(interval - 1);
            assert!(a.turrets().is_empty());
            a.tick(interval);
            a.tick(2 * interval - 1);
            assert_eq!(a.turrets().len(), 1);
            a.tick(2 * interval);
            assert_eq!(a.turrets().len(), 2);
            // Frame rewind / wrap below last_spawn_frame must NOT bypass cooldown.
            a.tick(1);
            assert_eq!(a.turrets().len(), 2);
            a.tick(3 * interval);
            assert_eq!(a.turrets().len(), 3);
        }
        assert_eq!(
            chrono_push_effective_interval(u32::MAX, AiProdSpeed::Fast2x),
            3_221_225_471
        );
    }

    #[test]
    fn refuses_water_cliff_bridge_and_occupied_cells() {
        use crate::sim::overlay_grid::OverlayGrid;

        let mut a = Arena::ready();
        let terrain = a.sim.map.resolved_terrain.as_mut().unwrap();
        terrain.cell_mut_for_test(16, 32).unwrap().land_type = LandType::Water.as_index();
        terrain.cell_mut_for_test(17, 31).unwrap().slope_type = 1;
        terrain.cell_mut_for_test(17, 33).unwrap().land_type = LandType::Rock.as_index();
        let mut overlays = OverlayGrid::new(64, 64);
        overlays.place_overlay(17, 32, 24, 0); // BRIDGE1
        a.sim.map.overlay_grid = Some(overlays);
        a.spawn("Post", "Blue", 18, 30);
        a.spawn("Rover", "Blue", 18, 34);
        let tower = a.rules.object("Tower").unwrap();
        let blocked_cells = [(16, 32), (17, 31), (17, 33), (17, 32), (18, 30), (18, 34)];
        for cell in blocked_cells {
            assert!(
                !a.sim.chrono_push_site_clear(a.ai, tower, cell, &a.rules),
                "{cell:?}"
            );
        }
        assert!(a.sim.chrono_push_site_clear(a.ai, tower, (18, 31), &a.rules));
        a.tick(240);
        assert_eq!(a.turrets().len(), 1);
        let placed = a.beacon().expect("fallback turret beacon");
        assert!(!blocked_cells.contains(&placed), "placed on blocked cell {placed:?}");
        let window =
            u64::from(PUSH.min_dist_to_target).pow(2)..=u64::from(PUSH.max_dist_to_target).pow(2);
        assert!(window.contains(&distance_squared(placed, (48, 32))));

        let mut blocked = Arena::ready();
        let terrain = blocked.sim.map.resolved_terrain.as_mut().unwrap();
        for y in 0..terrain.height() {
            for x in 0..terrain.width() {
                if window.contains(&distance_squared((x, y), (48, 32))) {
                    terrain.cell_mut_for_test(x, y).unwrap().land_type = LandType::Water.as_index();
                }
            }
        }
        blocked.tick(240);
        assert!(blocked.turrets().is_empty());
    }

    #[test]
    fn rally_beacon_tracks_newest_live_turret_drives_escort_and_respects_opt_out() {
        use crate::sim::components::NavTargetRef;

        let mut a = Arena::ready();
        assert!(has_frontline_anchor_behavior(ACTIVE.ext));
        assert_eq!(a.beacon(), None);
        a.tick(240);
        assert_eq!(a.beacon(), Some((16, 32)));
        a.tick(480);
        let beacon = (24, 32);
        assert_eq!(a.beacon(), Some(beacon));
        let rover = a.spawn("Rover", "Blue", 6, 32);
        let human = a.sim.debug_tools.owner.unwrap();
        a.sim.tick_general_ai_runtime(human, 481, &a.rules);
        let unit = a.sim.entities().get(rover).unwrap();
        assert!(matches!(
            pending_or_current_mission(unit),
            Some(MissionType::Move | MissionType::AttackMove)
        ));
        let Some(NavTargetRef::Cell { rx, ry }) = unit.navigation.nav_com() else {
            panic!("escort must have a staging cell");
        };
        assert!(distance_squared((rx, ry), beacon) < distance_squared(position(unit), beacon));
        a.remove(a.turrets()[1]);
        assert_eq!(a.beacon(), Some((16, 32)));

        let mut silent = Arena::ready();
        silent
            .sim
            .debug_tools
            .general_ai
            .test_house_presets
            .insert(silent.ai, &SILENT);
        assert!(!has_frontline_anchor_behavior(SILENT.ext));
        silent.tick(240);
        assert_eq!(silent.turrets().len(), 1);
        assert_eq!(silent.beacon(), None);
    }

    #[test]
    fn spawns_chrono_flash_anim_and_applies_defense_power_drain_multiplier() {
        let mut a = Arena::ready();
        let human = a.sim.debug_tools.owner.unwrap();
        a.sim.tick_general_ai_runtime(human, 240, &a.rules);
        assert_eq!(a.turrets().len(), 1);
        let (x, y) = position(a.sim.entities().get(a.turrets()[0]).unwrap());
        let flash = a
            .sim
            .anims()
            .find(|(_, anim)| a.sim.interner.resolve(anim.type_id()) == "FLASH")
            .expect("ChronoBlastDest flash")
            .1;
        assert_eq!(flash.world_coord().x, i32::from(x) * 256 + 128);
        assert_eq!(flash.world_coord().y, i32::from(y) * 256 + 128);
        crate::sim::power_system::tick_power_states(
            &mut a.sim.power_states,
            &mut a.sim.substrate.entities,
            &a.rules,
            &a.sim.interner,
            240,
        );
        assert_eq!(a.sim.power_states.get(&a.ai).unwrap().total_drain(), 25);
    }

    #[test]
    fn falls_back_to_smaller_pool_defense_when_selected_footprint_cannot_fit() {
        const WIDE_FIRST: AiChronoDefensePush = AiChronoDefensePush {
            defense_pool: &[("Wide", 1), ("Tower", 1)],
            ..PUSH
        };
        static WIDE_EXT: AiPresetExt = AiPresetExt {
            chrono_defense_push: Some(WIDE_FIRST),
            ..AiPresetExt::EMPTY
        };
        static WIDE_PRESET: AiDoctrinePreset = preset(&WIDE_EXT);

        let mut a = Arena::ready();
        a.sim
            .debug_tools
            .general_ai
            .test_house_presets
            .insert(a.ai, &WIDE_PRESET);
        let window =
            u64::from(PUSH.min_dist_to_target).pow(2)..=u64::from(PUSH.max_dist_to_target).pow(2);
        let island = (16, 32);
        let terrain = a.sim.map.resolved_terrain.as_mut().unwrap();
        for y in 0..terrain.height() {
            for x in 0..terrain.width() {
                if (x, y) != island && window.contains(&distance_squared((x, y), (48, 32))) {
                    terrain.cell_mut_for_test(x, y).unwrap().land_type = LandType::Water.as_index();
                }
            }
        }
        let wide = a.rules.object("Wide").unwrap();
        let tower = a.rules.object("Tower").unwrap();
        assert!(!a.sim.chrono_push_site_clear(a.ai, wide, island, &a.rules));
        assert!(a.sim.chrono_push_site_clear(a.ai, tower, island, &a.rules));

        a.tick(240);
        assert_eq!(a.turrets().len(), 1);
        let placed = a.sim.entities().get(a.turrets()[0]).unwrap();
        assert_eq!(a.sim.interner.resolve(placed.type_ref()), "Tower");
        assert_eq!(position(placed), island);
    }
}
