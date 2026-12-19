use super::super::model::AirRole;
use super::*;
use crate::map::entities::EntityCategory;
use crate::rules::object_type::ObjectCategory;

#[cfg(test)]
thread_local! {
    static TEST_COMMANDER_PRESETS: std::cell::RefCell<
        std::collections::BTreeMap<
            InternedId,
            &'static crate::sim::ai_doctrine::AiDoctrinePreset,
        >,
    > = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

#[cfg(test)]
pub(in crate::sim::vera_commander) struct TestCommanderPresetGuard(InternedId);

#[cfg(test)]
impl std::ops::Drop for TestCommanderPresetGuard {
    fn drop(&mut self) {
        TEST_COMMANDER_PRESETS.with(|map| {
            map.borrow_mut().remove(&self.0);
        });
    }
}

#[cfg(test)]
pub(in crate::sim::vera_commander) fn set_test_commander_preset_for_house(
    owner: InternedId,
    preset: &'static crate::sim::ai_doctrine::AiDoctrinePreset,
) -> TestCommanderPresetGuard {
    TEST_COMMANDER_PRESETS.with(|map| {
        map.borrow_mut().insert(owner, preset);
    });
    TestCommanderPresetGuard(owner)
}

/// Resolve the active offline [`crate::sim::ai_doctrine::AiDoctrinePreset`] for `owner`, if any.
pub(in crate::sim::vera_commander) fn active_doctrine_preset<'a>(
    sim: &Simulation,
    rules: &'a RuleSet,
    owner: InternedId,
) -> Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset> {
    if sim.debug_session_context() != crate::sim::cheats::DebugSessionContext::Offline {
        return None;
    }
    #[cfg(test)]
    if let Some(preset) = TEST_COMMANDER_PRESETS.with(|map| map.borrow().get(&owner).copied()) {
        return Some(preset);
    }
    let doctrine = sim.debug_tools().ai_doctrine();
    let idx = crate::sim::ai_doctrine::AiDoctrineState::house_index_of(sim.houses(), owner)?;
    let id = doctrine.house_doctrines.get(&idx)?;
    crate::sim::ai_doctrine::find_doctrine_preset_for_rules(id, rules)
        .or_else(|| crate::sim::ai_doctrine::find_doctrine_preset(id))
        .or_else(|| doctrine.doctrine_for_house(sim.houses(), owner))
}

/// Whether `type_id` belongs to specialized hit-and-run or multi-sector gunship micro
/// (`preset.ext.is_special_micro_aircraft`) for `owner` and must never be commandeered
/// by `vera_commander` strike/hover passes.
pub(in crate::sim::vera_commander) fn is_special_micro_aircraft_for_house(
    sim: &Simulation,
    rules: &RuleSet,
    owner: InternedId,
    type_id: InternedId,
) -> bool {
    active_doctrine_preset(sim, rules, owner).is_some_and(|preset| {
        preset
            .ext
            .is_special_micro_aircraft(sim.interner().resolve(type_id))
    })
}

/// Forward-most live owned building matching `anchor_types` (closest to `objective`),
/// nudged 3 cells toward `objective` as an escort rally anchor.
pub(in crate::sim::vera_commander) fn frontline_defense_anchor_for_types(
    sim: &Simulation,
    view: &View,
    anchor_types: &[&str],
    objective: Option<(u16, u16)>,
) -> Option<(u16, u16)> {
    if anchor_types.is_empty() {
        return None;
    }
    view.own
        .iter()
        .filter(|b| b.kind.building() && b.mission != Some(MissionType::Selling))
        .filter(|b| {
            let name = sim.interner().resolve(b.type_id);
            anchor_types.iter().any(|t| t.eq_ignore_ascii_case(name))
        })
        .min_by_key(|b| {
            let to_obj = objective.map_or(0, |goal| distance_sq(b.cell, goal));
            let from_base = distance_sq(b.cell, view.base_center);
            (to_obj, std::cmp::Reverse(from_base), b.id)
        })
        .map(|b| match objective {
            Some(goal) => toward(b.cell, goal, 3),
            None => b.cell,
        })
}

/// Forward-most live owned building matching `preset.ext.frontline_defense_anchor_types`
/// (closest to `objective`), nudged 3 cells toward `objective` as an escort rally anchor.
pub(in crate::sim::vera_commander::army) fn frontline_defense_anchor_cell(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    objective: Option<(u16, u16)>,
) -> Option<(u16, u16)> {
    let preset = active_doctrine_preset(sim, rules, view.owner)?;
    frontline_defense_anchor_for_types(
        sim,
        view,
        preset.ext.frontline_defense_anchor_types,
        objective,
    )
}

/// Whether `type_id` is a high-value core enemy structure (`ConstructionYard`,
/// `TechLab`, `SuperWeapon`, or `Factory`) prioritized by heavy core bombers.
pub(super) fn is_core_structure(
    sim: &Simulation,
    rules: &RuleSet,
    type_id: InternedId,
    profile: &Profile,
) -> bool {
    let Some(ty) = sim.interner().object_type(type_id, rules) else {
        return false;
    };
    if ty.category != ObjectCategory::Building || ty.wall {
        return false;
    }
    let is_tech_lab = rules
        .build_tech_types
        .iter()
        .any(|n| n.eq_ignore_ascii_case(&ty.id))
        || (!ty.is_base_defense
            && !profile.refinery
            && !profile.capturable_tech
            && ty.factory_type().is_none()
            && ty.power <= 0
            && ty.tech_level >= 7
            && ty.cost >= 1200);
    ty.construction_yard
        || ty.super_weapon.is_some()
        || ty.super_weapon2.is_some()
        || ty.factory_type().is_some()
        || is_tech_lab
}

/// Clamp `(x, y)` inside the playable interior so retreating fliers never hug map borders.
fn clamp_safe_cell(cell: (i32, i32), map_size: (u16, u16)) -> (u16, u16) {
    let clamp_axis = |v: i32, dim: u16| -> u16 {
        if dim > 4 {
            v.clamp(1, i32::from(dim - 3).max(1)) as u16
        } else {
            v.clamp(0, i32::from(dim.saturating_sub(1))) as u16
        }
    };
    (
        clamp_axis(cell.0, map_size.0),
        clamp_axis(cell.1, map_size.1),
    )
}

/// Pick a safe friendly rear cell (or live Service Depot for vehicles) for `< 35%` HP
/// hover/jumpjet preservation retreat.
fn pick_hover_retreat_cell(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    is_vehicle: bool,
) -> (u16, u16) {
    let safe_from_enemies = |cell: (u16, u16)| {
        !view.seen.iter().any(|e| {
            (e.kind.fights() || e.kind == Kind::Defense) && distance_sq(e.cell, cell) <= 10 * 10
        })
    };
    if is_vehicle
        && let Some(depot) = view
            .own
            .iter()
            .filter(|b| b.kind.building() && b.mission != Some(MissionType::Selling))
            .filter(|b| {
                sim.interner()
                    .object_type(b.type_id, rules)
                    .is_some_and(|ty| ty.unit_repair && !ty.naval)
            })
            .filter(|b| safe_from_enemies(b.cell))
            .min_by_key(|b| (distance_sq(b.cell, view.base_center), b.id))
    {
        return depot.cell;
    }
    if safe_from_enemies(view.base_center) {
        return view.base_center;
    }
    if let Some(threat) = view
        .seen
        .iter()
        .filter(|e| e.kind.fights() || e.kind == Kind::Defense)
        .min_by_key(|e| (distance_sq(e.cell, view.base_center), e.id))
    {
        let dx = i32::from(view.base_center.0) - i32::from(threat.cell.0);
        let dy = i32::from(view.base_center.1) - i32::from(threat.cell.1);
        if dx == 0 && dy == 0 {
            // Threat is directly on `base_center`: pick the clamped diagonal escape cell
            // farthest from `threat.cell` so corner bases never clamp back onto the threat.
            let dirs = [(-10, -10), (10, 10), (-10, 10), (10, -10)];
            return dirs
                .into_iter()
                .map(|(ox, oy)| {
                    clamp_safe_cell(
                        (
                            i32::from(view.base_center.0) + ox,
                            i32::from(view.base_center.1) + oy,
                        ),
                        view.map_size,
                    )
                })
                .max_by_key(|&c| (distance_sq(c, threat.cell), std::cmp::Reverse(c)))
                .unwrap_or(view.base_center);
        }
        let len = isqrt(dx * dx + dy * dy).max(1);
        let rx = i32::from(view.base_center.0) + dx * 10 / len;
        let ry = i32::from(view.base_center.1) + dy * 10 / len;
        return clamp_safe_cell((rx, ry), view.map_size);
    }
    view.base_center
}

/// Manages airborne hover & JumpJet units:
/// 1) `< 35%` HP immediate combat disengagement & retreat to repair depot / `base_center`
///    until repaired or self-healed above `60%` HP (`HOVER_RETREAT` hysteresis).
/// 2) Healthy (`>= 35%` HP) Hover / JumpJet / Cryo SEAD vanguard tearing down enemy
///    `hits_air()` AA defenses and mobile AA vehicles along the attack vector / covering
///    bomber targets.
/// 3) Healthy non-airport-bound Heavy Airship Bombers focusing enemy core structures &
///    capital units instead of cheap infantry fodder.
#[allow(
    clippy::too_many_arguments,
    reason = "hover preservation and SEAD vanguard inputs, kept explicit"
)]
pub(in crate::sim::vera_commander) fn manage_hover_air_ops<'a>(
    sim: &Simulation,
    rules: &RuleSet,
    view: &'a View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    fliers: &mut Vec<&'a Own>,
    walkers_count: usize,
    strike_count: usize,
    enemy_home: Option<(u16, u16)>,
    log: &mut Vec<String>,
) {
    if fliers.is_empty() {
        return;
    }
    fliers.retain(|unit| !is_special_micro_aircraft_for_house(sim, rules, view.owner, unit.type_id));
    if fliers.is_empty() {
        return;
    }
    let frame = view.frame;
    let vehicle_retreat = pick_hover_retreat_cell(sim, rules, view, true);
    let foot_retreat = pick_hover_retreat_cell(sim, rules, view, false);

    // 1. `< 35%` HP Hover / JumpJet Retreat & Preservation (holds until > 60% HP).
    let mut healthy_fliers: Vec<&'a Own> = Vec::with_capacity(fliers.len());
    let mut retreating_ids: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    for &unit in fliers.iter() {
        let Some(profile) = profiles.get(unit.type_id) else {
            healthy_fliers.push(unit);
            continue;
        };
        if !profile.hover_airborne || unit.docked {
            healthy_fliers.push(unit);
            continue;
        }
        let max_hp = i64::from(profile.hp.max(1));
        let cur_hp = i64::from(unit.hp.max(0));
        let was_retreating = state
            .orders
            .get(&unit.id)
            .is_some_and(|last| last.kind == HOVER_RETREAT);
        let needs_retreat =
            cur_hp * 100 < max_hp * 35 || (was_retreating && cur_hp * 100 <= max_hp * 60);
        if !needs_retreat {
            if was_retreating {
                state.orders.remove(&unit.id);
            }
            healthy_fliers.push(unit);
            continue;
        }
        retreating_ids.insert(unit.id);
        let safe_cell = if unit.category == EntityCategory::Unit {
            vehicle_retreat
        } else {
            foot_retreat
        };
        if unit.deployed && profile.simple_deployer {
            if !unit.deploy_transitioning {
                orders.toggle_simple_deploy(state, unit);
            }
            state.orders.insert(
                unit.id,
                LastOrder {
                    kind: HOVER_RETREAT,
                    target: cell_key(safe_cell),
                    frame,
                },
            );
            orders.hold(unit.id);
            continue;
        }
        let fighting_or_far = !was_retreating
            || distance_sq(unit.cell, safe_cell) > 4
            || matches!(
                unit.mission,
                Some(MissionType::Attack | MissionType::Hunt)
            );
        if fighting_or_far {
            orders.retreat_hover_to(state, unit, safe_cell);
        }
        orders.hold(unit.id);
        if !was_retreating {
            log.push(format!(
                "hover retreat: {} {} ({}/{} HP) pulls back to {:?}",
                sim.interner().resolve(unit.type_id),
                unit.id,
                unit.hp,
                profile.hp,
                safe_cell
            ));
        }
    }
    if !retreating_ids.is_empty() {
        state.wave.retain(|id| !retreating_ids.contains(id));
        state.relief.retain(|id| !retreating_ids.contains(id));
    }
    *fliers = healthy_fliers;
    if tuning.turtle || fliers.is_empty() {
        return;
    }

    // 2. SEAD Vanguard: healthy hover gunships, jumpjets, and cryo/support hovercraft
    //    prioritize enemy `hits_air()` AA defenses & mobile AA vehicles.
    let mut lethal_sead: Vec<&'a Own> = Vec::new();
    let mut cryo_sead: Vec<&'a Own> = Vec::new();
    let mut heavy_airships: Vec<&'a Own> = Vec::new();
    for &unit in fliers.iter() {
        if unit.docked || orders.held(unit.id) || unit.deployed || unit.deploy_transitioning {
            continue;
        }
        let Some(profile) = profiles.get(unit.type_id) else {
            continue;
        };
        if profile.drains_buildings {
            continue;
        }
        match profile.air_role {
            AirRole::HoverGunshipSead => lethal_sead.push(unit),
            AirRole::HoverSupportSead => cryo_sead.push(unit),
            AirRole::HeavyCoreBomber if !profile.airport_bound => heavy_airships.push(unit),
            _ => {}
        }
    }

    let vec_from = view.base_center;
    let vec_to = if state.mode == Mode::Advance && state.target_cell != (0, 0) {
        state.target_cell
    } else {
        enemy_home.unwrap_or(view.base_center)
    };
    let strike_cell = state.strike_target.and_then(|id| {
        view.contact(id)
            .map(|s| s.cell)
            .or_else(|| memory.objects.get(&id).map(|m| m.cell))
    });
    let sead_active = walkers_count == 0
        || strike_count > 0
        || !heavy_airships.is_empty()
        || state.mode == Mode::Advance
        || lethal_sead.len() >= 2;

    let mut committed_ids: BTreeSet<u64> = BTreeSet::new();
    let mut engaged_aa_targets: Vec<&Seen> = Vec::new();

    if !lethal_sead.is_empty() {
        let sead_center = centroid(&lethal_sead).unwrap_or(view.base_center);
        let mut aa_candidates: Vec<(i64, &Seen, &Profile)> = view
            .seen
            .iter()
            .filter(|e| !e.invulnerable)
            .filter_map(|e| {
                let ep = profiles.get(e.type_id)?;
                if !ep.hits_air() || ep.flies {
                    return None;
                }
                let near_home_or_sead = distance_sq(e.cell, view.base_center) <= 28 * 28
                    || distance_sq(e.cell, sead_center) <= 20 * 20;
                if !sead_active && !near_home_or_sead {
                    return None;
                }
                if !lethal_sead
                    .iter()
                    .any(|u| profiles.get(u.type_id).is_some_and(|p| p.rate_vs(ep) > 0))
                {
                    return None;
                }
                let aa_dps = i64::from(ep.vs_air.iter().copied().max().unwrap_or(0).max(50));
                let mut worth = i64::from(ep.cost.max(200)) + aa_dps / 2;
                if vec_from != vec_to && distance_to_way_sq(e.cell, vec_from, vec_to) <= 14 * 14 {
                    worth = worth.saturating_mul(3);
                }
                if strike_cell.is_some_and(|sc| distance_sq(e.cell, sc) <= 12 * 12) {
                    worth = worth.saturating_mul(3);
                }
                if view.seen.iter().any(|s| {
                    s.kind.building()
                        && distance_sq(s.cell, e.cell) <= 10 * 10
                        && profiles
                            .get(s.type_id)
                            .is_some_and(|sp| is_core_structure(sim, rules, s.type_id, sp))
                }) {
                    worth = worth.saturating_mul(2);
                }
                if e.kind == Kind::Defense {
                    worth = worth * 3 / 2;
                }
                let dist = i64::from(isqrt(distance_sq(e.cell, sead_center)));
                let score = (worth * 100 / (25 + dist)).max(1);
                Some((score, e, ep))
            })
            .collect();
        aa_candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));

        if !aa_candidates.is_empty() {
            let mut pool = lethal_sead.clone();
            let mut by_target: BTreeMap<u64, (&Seen, Vec<&Own>)> = BTreeMap::new();
            let per_aa_cap = if aa_candidates.len() >= 3 {
                3
            } else if aa_candidates.len() == 2 {
                4
            } else {
                pool.len().max(1)
            };
            for &(_, aa_enemy, aa_profile) in &aa_candidates {
                if pool.is_empty() {
                    break;
                }
                let threshold = (i64::from(aa_enemy.hp.max(1)) * 120 + 99) / 100;
                let mut dealt = 0i64;
                let mut count = 0usize;
                while dealt < threshold && count < per_aa_cap {
                    let pick = pool
                        .iter()
                        .enumerate()
                        .filter(|(_, u)| {
                            profiles
                                .get(u.type_id)
                                .is_some_and(|p| p.rate_vs(aa_profile) > 0)
                        })
                        .min_by_key(|(_, u)| (distance_sq(u.cell, aa_enemy.cell), u.id))
                        .map(|(idx, _)| idx);
                    let Some(idx) = pick else {
                        break;
                    };
                    let unit = pool.remove(idx);
                    let burst_est = profiles
                        .get(unit.type_id)
                        .map_or(100, |p| (p.rate_vs(aa_profile) * 150 / 1000).max(60));
                    dealt += burst_est;
                    count += 1;
                    by_target
                        .entry(aa_enemy.id)
                        .or_insert_with(|| (aa_enemy, Vec::new()))
                        .1
                        .push(unit);
                }
            }
            // Assign any remaining SEAD gunships onto the top reachable AA target so the whole
            // SEAD vanguard pushes together to tear open the AA corridor.
            for unit in pool {
                if let Some(&(_, aa_enemy, _)) = aa_candidates.iter().find(|&&(_, _, ep)| {
                    profiles.get(unit.type_id).is_some_and(|p| p.rate_vs(ep) > 0)
                }) {
                    by_target
                        .entry(aa_enemy.id)
                        .or_insert_with(|| (aa_enemy, Vec::new()))
                        .1
                        .push(unit);
                }
            }
            for &( _, aa_enemy, _) in &aa_candidates {
                if let Some((target, squad)) = by_target.remove(&aa_enemy.id)
                    && !squad.is_empty()
                {
                    orders.attack(state, &squad, target);
                    for &u in &squad {
                        orders.hold(u.id);
                        committed_ids.insert(u.id);
                    }
                    engaged_aa_targets.push(target);
                }
            }
            if !engaged_aa_targets.is_empty()
                && frame % 150 < super::effective_think_window(sim, tuning)
            {
                log.push(format!(
                    "SEAD vanguard: {} hover/jumpjet units tear down {} enemy AA targets",
                    committed_ids.len(),
                    engaged_aa_targets.len()
                ));
            }
        }
    }

    // Cryo / 0-damage support hovercraft: escort active SEAD / friendly attackers by freezing
    // enemy AA or heavy combat targets; never solo-charge alone.
    if !cryo_sead.is_empty() {
        let mut friendly_buckets: std::collections::BTreeMap<(u16, u16), Vec<(u16, u16)>> =
            std::collections::BTreeMap::new();
        for u in &view.own {
            if !u.in_team
                && u.kind.fights()
                && !profiles.get(u.type_id).is_some_and(|p| {
                    matches!(p.air_role, AirRole::DebuffSupportJet | AirRole::HoverSupportSead)
                })
            {
                friendly_buckets
                    .entry((u.cell.0 / 8, u.cell.1 / 8))
                    .or_default()
                    .push(u.cell);
            }
        }
        let near_friendly_combat = |cell: (u16, u16)| -> bool {
            let bx = i32::from(cell.0 / 8);
            let by = i32::from(cell.1 / 8);
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let (Ok(ux), Ok(uy)) = (u16::try_from(bx + dx), u16::try_from(by + dy)) else {
                        continue;
                    };
                    if let Some(bucket) = friendly_buckets.get(&(ux, uy))
                        && bucket.iter().any(|&fc| distance_sq(cell, fc) <= 16 * 16)
                    {
                        return true;
                    }
                }
            }
            false
        };
        let has_escort = !engaged_aa_targets.is_empty()
            || state.mode == Mode::Advance
            || (strike_count > 0 && strike_cell.is_some())
            || (!friendly_buckets.is_empty()
                && view.seen.iter().any(|e| {
                    (e.kind.fights() || e.kind == Kind::Defense) && near_friendly_combat(e.cell)
                }));

        if has_escort {
            for &cryo in &cryo_sead {
                let Some(cp) = profiles.get(cryo.type_id) else {
                    continue;
                };
                // Priority 1: enemy AA target currently engaged by SEAD vanguard (or any visible AA).
                // Priority 2: high-value enemy combat unit/defense near friendly attackers.
                let best_freeze = engaged_aa_targets
                    .iter()
                    .copied()
                    .filter(|e| {
                        !e.invulnerable
                            && profiles
                                .get(e.type_id)
                                .is_some_and(|ep| !ep.flies && cp.debuff_affects(ep.armor))
                    })
                    .min_by_key(|e| (distance_sq(e.cell, cryo.cell), e.id))
                    .or_else(|| {
                        view.seen
                            .iter()
                            .filter(|e| !e.invulnerable && (e.kind.fights() || e.kind == Kind::Defense))
                            .filter(|e| {
                                profiles
                                    .get(e.type_id)
                                    .is_some_and(|ep| !ep.flies && cp.debuff_affects(ep.armor))
                            })
                            .filter(|e| {
                                strike_cell.is_some_and(|sc| distance_sq(e.cell, sc) <= 14 * 14)
                                    || near_friendly_combat(e.cell)
                            })
                            .max_by_key(|e| {
                                let ep = profiles.get(e.type_id);
                                let aa_bonus = if ep.is_some_and(Profile::hits_air) {
                                    3_000
                                } else {
                                    0
                                };
                                let cost = i64::from(ep.map_or(100, |p| p.cost));
                                (aa_bonus + cost, std::cmp::Reverse(distance_sq(e.cell, cryo.cell)), std::cmp::Reverse(e.id))
                            })
                    });
                if let Some(target) = best_freeze {
                    orders.attack(state, &[cryo], target);
                    orders.hold(cryo.id);
                    committed_ids.insert(cryo.id);
                }
            }
        }
        // Uncommitted cryo support hovercraft hold safely with friendly vanguard / rally.
        let escort_spot = centroid(&lethal_sead)
            .map(|c| toward(c, view.base_center, 3))
            .unwrap_or(state.rally);
        for &cryo in &cryo_sead {
            if !committed_ids.contains(&cryo.id) {
                if distance_sq(cryo.cell, escort_spot) > 9 {
                    orders.move_to(state, &[cryo], escort_spot);
                }
                orders.hold(cryo.id);
                committed_ids.insert(cryo.id);
            }
        }
    }

    // 3. Non-airport-bound Heavy Airship Bombers: focus core structures & heavy capital units.
    if !heavy_airships.is_empty() && (walkers_count == 0 || state.mode == Mode::Advance) {
        let airship_center = centroid(&heavy_airships).unwrap_or(view.base_center);
        let mut core_targets: Vec<(i64, &Seen, &Profile)> = view
            .seen
            .iter()
            .filter(|e| !e.invulnerable)
            .filter_map(|e| {
                let ep = profiles.get(e.type_id)?;
                if ep.flies || matches!(ep.kind, Kind::Other) {
                    return None;
                }
                if !heavy_airships
                    .iter()
                    .any(|u| profiles.get(u.type_id).is_some_and(|p| p.rate_vs(ep) > 0))
                {
                    return None;
                }
                let base_worth = if ep.kind.building() {
                    building_worth(sim, rules, e.type_id).max(200)
                } else {
                    i64::from(ep.cost.max(100))
                };
                let core = is_core_structure(sim, rules, e.type_id, ep);
                let capital = !ep.kind.building() && ep.cost >= 1600;
                if !core && !capital && distance_sq(e.cell, airship_center) > 16 * 16 {
                    return None;
                }
                let mult_worth = if core {
                    base_worth.saturating_mul(4)
                } else if capital {
                    base_worth.saturating_mul(7) / 2
                } else if ep.kind == Kind::Infantry && ep.cost < 800 {
                    (base_worth / 8).max(1)
                } else {
                    base_worth
                };
                let dist = i64::from(isqrt(distance_sq(e.cell, airship_center)));
                Some(((mult_worth * 100 / (30 + dist)).max(1), e, ep))
            })
            .collect();
        core_targets.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
        if !core_targets.is_empty() {
            for (idx, &airship) in heavy_airships.iter().enumerate() {
                let Some(ap) = profiles.get(airship.type_id) else {
                    continue;
                };
                let compat_count = core_targets
                    .iter()
                    .filter(|&&(_, _, ep)| ap.rate_vs(ep) > 0)
                    .count();
                if compat_count == 0 {
                    continue;
                }
                let Some(&(_, target, _)) = core_targets
                    .iter()
                    .filter(|&&(_, _, ep)| ap.rate_vs(ep) > 0)
                    .nth(idx % compat_count)
                else {
                    continue;
                };
                orders.attack(state, &[airship], target);
                orders.hold(airship.id);
                committed_ids.insert(airship.id);
            }
        }
    }

    if !committed_ids.is_empty() {
        fliers.retain(|u| !committed_ids.contains(&u.id));
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the think's inputs, kept explicit"
)]
pub(in crate::sim::vera_commander) fn strike_air(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    strike: &[&Own],
    intruders: &[&Seen],
    log: &mut Vec<String>,
) {
    if strike.is_empty() {
        return;
    }
    let eligible_strike: Vec<&Own> = strike
        .iter()
        .copied()
        .filter(|unit| !is_special_micro_aircraft_for_house(sim, rules, view.owner, unit.type_id))
        .collect();
    if eligible_strike.is_empty() {
        return;
    }
    let ready: Vec<&Own> = eligible_strike
        .iter()
        .copied()
        .filter(|unit| {
            unit.ammo_full
                && (!unit.airborne
                    || matches!(unit.mission, Some(crate::rules::mission_data::MissionType::Enter)))
        })
        .collect();
    if ready.is_empty() {
        return;
    }

    let (support_ready, mut lethal_ready): (Vec<&Own>, Vec<&Own>) =
        ready.into_iter().partition(|unit| {
            profiles
                .get(unit.type_id)
                .is_some_and(|p| p.air_role == AirRole::DebuffSupportJet)
        });
    let lethal_total = eligible_strike
        .iter()
        .filter(|unit| {
            !profiles
                .get(unit.type_id)
                .is_some_and(|p| p.air_role == AirRole::DebuffSupportJet)
        })
        .count();
    let lethal_min_wait = lethal_ready.len() < 6
        && if tuning.group_forces {
            lethal_ready.len() * 3 < lethal_total * 2
        } else {
            lethal_ready.len() * 2 < lethal_total
        };
    // Grounded planes may wait for a coordinated wave (`lethal_min_wait`), but already-airborne
    // full-ammo planes returning from a dead target (`MissionType::Enter`) must ALWAYS pivot
    // immediately in mid-air rather than U-turning back to base and crowding airpads.
    if lethal_min_wait {
        lethal_ready.retain(|unit| unit.airborne);
    }

    // Remembered anti-air cover informs target scoring via a smooth continuous risk
    // discount (`score * 100 / (100 + risk * 2)`), never paralyzing parked air wings.
    const COVER_RADIUS: u16 = 10;
    let mut anti_air_by_cell = BTreeMap::<(u16, u16), Vec<_>>::new();
    for other in memory.objects.values() {
        if let Some(profile) = profiles.get(other.type_id)
            && profile.hits_air()
        {
            anti_air_by_cell
                .entry(other.cell)
                .or_default()
                .push((other, profile));
        }
    }
    let aa_risk_at = |target_cell: (u16, u16), air_force: &Force| -> i64 {
        let mut cover = Force::default();
        let (x, y) = target_cell;
        let (top, bottom) = (
            y.saturating_sub(COVER_RADIUS),
            y.saturating_add(COVER_RADIUS),
        );
        for column in x.saturating_sub(COVER_RADIUS)..=x.saturating_add(COVER_RADIUS) {
            for (&cell, defenders) in anti_air_by_cell.range((column, top)..=(column, bottom)) {
                if distance_sq(cell, target_cell) <= i32::from(COVER_RADIUS).pow(2) {
                    for &(other, profile) in defenders {
                        cover.add(other.type_id, profile, other.hp);
                    }
                }
            }
        }
        let anti_air = cover.anti_air_vs(air_force, profiles);
        (anti_air * STRIKE_EXPOSURE_FRAMES / 1000 * 100 / air_force.hp.max(1)).clamp(0, 500)
    };

    let ground_beacons = sim.helper_ai_ground_beacons(view.owner);
    let mut allocated_damage: BTreeMap<u64, i64> = BTreeMap::new();
    let mut target_order: Vec<&Seen> = Vec::new();
    let mut assignments: BTreeMap<u64, Vec<&Own>> = BTreeMap::new();
    let mut launched_lethal_count: usize = 0;
    let mut launched_grounded_lethal_count: usize = 0;
    let playfield_bounds = sim.playfield_bounds();
    let resolved_terrain = sim.resolved_terrain();
    const RING16_MILLE: [(i32, i32); 16] = [
        (1000, 0),
        (924, 383),
        (707, 707),
        (383, 924),
        (0, 1000),
        (-383, 924),
        (-707, 707),
        (-924, 383),
        (-1000, 0),
        (-924, -383),
        (-707, -707),
        (-383, -924),
        (0, -1000),
        (383, -924),
        (707, -707),
        (924, -383),
    ];
    let unit_can_shoot_target_cell = |target_cell: (u16, u16), unit: &Own| -> bool {
        let Some(bounds) = playfield_bounds else {
            return true;
        };
        if !crate::sim::cell_rect::cell_is_in_playfield_height_aware(
            (i32::from(target_cell.0), i32::from(target_cell.1)),
            Some(bounds),
            resolved_terrain,
        ) {
            return false;
        }
        let Some(obj) = sim.interner().object_type(unit.type_id, rules) else {
            return true;
        };
        let Some(weapon) = obj.primary().and_then(|name| rules.weapon(name)) else {
            return false;
        };
        if rules
            .weapon_projectile(weapon)
            .is_some_and(|projectile| projectile.rot <= 1 && !projectile.inviso)
        {
            return true;
        }
        let raw_range = weapon.range_leptons;
        let eff_range = if raw_range == -512 {
            32 * 256
        } else if raw_range <= 0 {
            return false;
        } else {
            raw_range.min(256 * 256)
        };
        let cx = i32::from(target_cell.0) * 256 + 128;
        let cy = i32::from(target_cell.1) * 256 + 128;
        let mut radius = eff_range.saturating_sub(256);
        while radius > 256 {
            for &(dx, dy) in &RING16_MILLE {
                let wx = cx + (radius * dx) / 1000;
                let wy = cy + (radius * dy) / 1000;
                if crate::sim::cell_rect::cell_is_in_playfield_height_aware(
                    (wx.div_euclid(256), wy.div_euclid(256)),
                    Some(bounds),
                    resolved_terrain,
                ) {
                    return true;
                }
            }
            radius -= 256;
        }
        if eff_range <= 512 {
            let r = (eff_range / 2).max(1);
            for &(dx, dy) in &RING16_MILLE {
                let wx = cx + (r * dx) / 1000;
                let wy = cy + (r * dy) / 1000;
                if crate::sim::cell_rect::cell_is_in_playfield_height_aware(
                    (wx.div_euclid(256), wy.div_euclid(256)),
                    Some(bounds),
                    resolved_terrain,
                ) {
                    return true;
                }
            }
        }
        false
    };

    if !lethal_ready.is_empty() {
        let target_has_fire_slot = |target_cell: (u16, u16), wing: &[&Own]| -> bool {
            wing.iter()
                .any(|unit| unit_can_shoot_target_cell(target_cell, unit))
        };
        let lethal_force = force_of(&lethal_ready, profiles);
        let mut anti_building_bombers: Vec<&Own> = Vec::new();
        let mut heavy_bombers: Vec<&Own> = Vec::new();
        let mut strike_fighters: Vec<&Own> = Vec::new();
        for &unit in &lethal_ready {
            if let Some(p) = profiles.get(unit.type_id) {
                if p.is_anti_building_specialist() {
                    anti_building_bombers.push(unit);
                } else if p.air_role == AirRole::HeavyCoreBomber {
                    heavy_bombers.push(unit);
                } else {
                    strike_fighters.push(unit);
                }
            }
        }

        for (sub_wing, is_heavy_bomber, is_anti_building) in [
            (anti_building_bombers.as_slice(), true, true),
            (heavy_bombers.as_slice(), true, false),
            (strike_fighters.as_slice(), false, false),
        ] {
            if sub_wing.is_empty() {
                continue;
            }
            let any_building_target = is_anti_building
                && view.seen.iter().any(|object| {
                    !object.invulnerable
                        && target_has_fire_slot(object.cell, sub_wing)
                        && profiles
                            .get(object.type_id)
                            .is_some_and(|p| p.kind.building())
                        && sub_wing.iter().any(|u| {
                            profiles.get(u.type_id).is_some_and(|up| {
                                profiles
                                    .get(object.type_id)
                                    .is_some_and(|tp| up.sortie_vs(tp) > 0)
                            })
                        })
                });
            let mut aa_risk_cache: BTreeMap<(u16, u16), i64> = BTreeMap::new();
            let mut candidates: Vec<(i64, &Seen, &Profile)> = Vec::new();
            for object in &view.seen {
                if object.invulnerable || !target_has_fire_slot(object.cell, sub_wing) {
                    continue;
                }
                let id = object.id;
                let Some(profile) = profiles.get(object.type_id) else {
                    continue;
                };
                if matches!(profile.kind, Kind::Other) {
                    continue;
                }
                // Anti-building specialist bombers (warheads dealing >=2x more damage to
                // structures than to armored vehicles) strictly strike buildings whenever any
                // enemy building is visible. When zero enemy buildings are visible, refuse all
                // cheap/regular mobile units and any target with >4x armor penalty vs building
                // damage (only allowing high-value capital units with Cost >= 1600 and >=25%
                // of peak building sortie damage).
                if is_anti_building && !profile.kind.building() {
                    if any_building_target || profile.cost < 1600 {
                        continue;
                    }
                    let viable_capital = sub_wing.iter().any(|u| {
                        profiles.get(u.type_id).is_some_and(|up| {
                            let dmg = up.sortie_vs(profile);
                            let peak_bldg = up.max_building_sortie();
                            dmg > 0 && dmg.saturating_mul(4) >= peak_bldg
                        })
                    });
                    if !viable_capital {
                        continue;
                    }
                }
                let threshold = (i64::from(object.hp.max(1)) * 115 + 99) / 100;
                let prev_alloc = allocated_damage.get(&id).copied().unwrap_or(0);
                if prev_alloc >= threshold {
                    continue;
                }
                let wing_sortie: i64 = sub_wing
                    .iter()
                    .filter_map(|unit| Some(profiles.get(unit.type_id)?.sortie_vs(profile)))
                    .sum();
                if wing_sortie <= 0 {
                    continue;
                }
                let raider = intruders.iter().any(|enemy| enemy.id == id);
                let mut worth = match profile.kind {
                    Kind::Harvester => i64::from(profile.cost) * 3,
                    Kind::Defense | Kind::Building => building_worth(sim, rules, object.type_id) / 2,
                    _ => i64::from(profile.cost),
                } * if raider { 4 } else { 1 };

                if is_heavy_bomber {
                    if is_core_structure(sim, rules, object.type_id, profile) {
                        worth = worth.saturating_mul(if is_anti_building { 8 } else { 4 });
                    } else if is_anti_building && profile.kind.building() {
                        worth = worth.saturating_mul(4);
                    } else if !profile.kind.building() && profile.cost >= 1600 && !is_anti_building {
                        worth = worth.saturating_mul(7) / 2;
                    } else if profile.kind == Kind::Infantry && profile.cost < 800 && !raider {
                        worth = (worth / 8).max(1);
                    }
                }

                let rem_hp = (i64::from(object.hp.max(1)) - prev_alloc).max(1);
                let taken = (worth * (wing_sortie * 100 / rem_hp).min(100) / 100).max(1);
                let taken = if wing_sortie >= rem_hp {
                    taken * 3 / 2
                } else {
                    taken
                };
                let risk = *aa_risk_cache
                    .entry(object.cell)
                    .or_insert_with(|| aa_risk_at(object.cell, &lethal_force));
                let distance = i64::from(isqrt(distance_sq(object.cell, view.base_center)));
                let mut score =
                    (taken * 100 / (100 + risk * 2) * 100 / (60 + distance)).max(1);
                if tuning.multi_tactics
                    && state.mode == Mode::Advance
                    && (profile.kind == Kind::Defense || profile.power > 0)
                    && distance_sq(object.cell, state.target_cell) <= 16 * 16
                {
                    score = score * 3 / 2;
                }
                if ground_beacons
                    .iter()
                    .any(|&b| distance_sq(object.cell, b) <= 20 * 20)
                {
                    score = score.saturating_mul(3);
                }
                candidates.push((score, object, profile));
            }

            candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
            if candidates.is_empty() {
                continue;
            }

            // Prioritize full-ammo airborne aircraft currently returning (`MissionType::Enter`)
            // ahead of grounded planes so they pivot onto new targets immediately instead of
            // wasting fuel flying back to the pad when target count is low.
            let mut remaining: Vec<&Own> = sub_wing.to_vec();
            remaining.sort_by_key(|u| {
                let airborne_returning =
                    u.airborne && u.ammo_full && u.mission == Some(MissionType::Enter);
                (!airborne_returning, !u.airborne, u.id)
            });
            let per_target_cap = if candidates.len() >= 4 {
                4
            } else if candidates.len() >= 2 {
                6
            } else {
                remaining.len().max(1)
            };

            // Pass 1: greedily allocate aircraft per ranked target until allocated
            // `sortie_vs` reaches ~115% of `target.hp` (respecting `per_target_cap`).
            for &(_, target, target_profile) in &candidates {
                if remaining.is_empty() {
                    break;
                }
                let threshold = (i64::from(target.hp.max(1)) * 115 + 99) / 100;
                let mut alloc = allocated_damage.get(&target.id).copied().unwrap_or(0);
                let mut count_here = 0usize;
                while alloc < threshold && count_here < per_target_cap {
                    let pick = remaining.iter().position(|u| {
                        profiles.get(u.type_id).is_some_and(|p| {
                            let dmg = p.sortie_vs(target_profile);
                            dmg > 0
                                && (!is_anti_building
                                    || target_profile.kind.building()
                                    || dmg.saturating_mul(4) >= p.max_building_sortie())
                        }) && unit_can_shoot_target_cell(target.cell, u)
                    });
                    let Some(idx) = pick else {
                        break;
                    };
                    let plane = remaining.remove(idx);
                    let dmg = profiles
                        .get(plane.type_id)
                        .map_or(0, |p| p.sortie_vs(target_profile));
                    alloc += dmg;
                    count_here += 1;
                    if !assignments.contains_key(&target.id) {
                        target_order.push(target);
                    }
                    assignments.entry(target.id).or_default().push(plane);
                    launched_lethal_count += 1;
                    if !plane.airborne {
                        launched_grounded_lethal_count += 1;
                    }
                }
                allocated_damage.insert(target.id, alloc);
            }

            // Pass 2: if fewer targets exist than aircraft and a high-HP target hit
            // `per_target_cap` before reaching 115% HP, lift `per_target_cap` up to 115% HP
            // (never overkilling weak targets already at >= 115% HP).
            if !remaining.is_empty() {
                for &(_, target, target_profile) in &candidates {
                    if remaining.is_empty() {
                        break;
                    }
                    let threshold = (i64::from(target.hp.max(1)) * 115 + 99) / 100;
                    let mut alloc = allocated_damage.get(&target.id).copied().unwrap_or(0);
                    while alloc < threshold {
                        let pick = remaining.iter().position(|u| {
                            profiles.get(u.type_id).is_some_and(|p| {
                                let dmg = p.sortie_vs(target_profile);
                                dmg > 0
                                    && (!is_anti_building
                                        || target_profile.kind.building()
                                        || dmg.saturating_mul(4) >= p.max_building_sortie())
                            }) && unit_can_shoot_target_cell(target.cell, u)
                        });
                        let Some(idx) = pick else {
                            break;
                        };
                        let plane = remaining.remove(idx);
                        let dmg = profiles
                            .get(plane.type_id)
                            .map_or(0, |p| p.sortie_vs(target_profile));
                        alloc += dmg;
                        if !assignments.contains_key(&target.id) {
                            target_order.push(target);
                        }
                        assignments.entry(target.id).or_default().push(plane);
                        launched_lethal_count += 1;
                        if !plane.airborne {
                            launched_grounded_lethal_count += 1;
                        }
                    }
                    allocated_damage.insert(target.id, alloc);
                }
            }
        }

        if let Some(primary) = target_order.first() {
            if state.strike_target != Some(primary.id) {
                log.push(format!(
                    "air strike: {} aircraft split across {} targets (lead {} at {:?})",
                    launched_lethal_count,
                    target_order.len(),
                    sim.interner().resolve(primary.type_id),
                    primary.cell
                ));
            }
            state.strike_target = Some(primary.id);
            for target in &target_order {
                if let Some(wing) = assignments.get(&target.id)
                    && !wing.is_empty()
                {
                    orders.attack(state, wing, target);
                }
            }
        }
    }

    // Debuff Support Escort Jets: NEVER launch solo and NEVER target 0%-verses buildings;
    // escort only alongside >= 2 lethal strike planes or an advancing friendly battle group,
    // aiming strictly at enemy mobile combat unit clusters.
    if !support_ready.is_empty() {
        let airborne_lethal = strike
            .iter()
            .filter(|u| {
                u.airborne
                    && u.mission == Some(MissionType::Attack)
                    && !profiles
                        .get(u.type_id)
                        .is_some_and(|p| p.air_role == AirRole::DebuffSupportJet)
            })
            .count();
        let active_lethal_wave =
            launched_lethal_count >= 2 || (launched_grounded_lethal_count + airborne_lethal) >= 2;

        let advancing_combat_cells: Vec<(u16, u16)> = if state.mode == Mode::Advance {
            view.own
                .iter()
                .filter(|u| {
                    !u.in_team
                        && u.kind.fights()
                        && !profiles.get(u.type_id).is_some_and(|p| {
                            matches!(
                                p.air_role,
                                AirRole::DebuffSupportJet | AirRole::HoverSupportSead
                            ) || p.airport_bound
                        })
                })
                .map(|u| u.cell)
                .collect()
        } else {
            Vec::new()
        };
        let has_advancing_group = advancing_combat_cells.len() >= 2;

        if active_lethal_wave || has_advancing_group {
            let support_force = force_of(&support_ready, profiles);
            let mobile_enemies: Vec<(&Seen, &Profile)> = view
                .seen
                .iter()
                .filter(|e| !e.invulnerable && !e.kind.building() && e.kind.fights())
                .filter_map(|e| {
                    let ep = profiles.get(e.type_id)?;
                    (!ep.flies).then_some((e, ep))
                })
                .collect();

            if !mobile_enemies.is_empty() {
                let struck_cells: Vec<(u16, u16)> =
                    target_order.iter().map(|t| t.cell).collect();
                let mut covered_clusters: Vec<(u16, u16)> = Vec::new();
                let mut escort_launched = 0usize;
                // Bucket mobile enemies into a 4x4 spatial grid and memoize `aa_risk_at`
                // for `support_force` so debuff cluster scoring is O(J * E_m * k) instead
                // of O(J * E_m^2) (~5M inner ops in massive battles).
                const MOBILE_SHIFT: u32 = 2;
                let mut mobile_buckets: BTreeMap<(u16, u16), Vec<(&Seen, &Profile)>> =
                    BTreeMap::new();
                for &(e, ep) in &mobile_enemies {
                    mobile_buckets
                        .entry((e.cell.0 >> MOBILE_SHIFT, e.cell.1 >> MOBILE_SHIFT))
                        .or_default()
                        .push((e, ep));
                }
                let mut support_aa_cache: BTreeMap<(u16, u16), i64> = BTreeMap::new();

                for &jet in &support_ready {
                    let Some(jp) = profiles.get(jet.type_id) else {
                        continue;
                    };
                    let mut best_cluster: Option<(i64, std::cmp::Reverse<u64>, &Seen)> = None;
                    for &(e, ep) in &mobile_enemies {
                        if !jp.debuff_affects(ep.armor) || !unit_can_shoot_target_cell(e.cell, jet)
                        {
                            continue;
                        }
                        if covered_clusters
                            .iter()
                            .any(|&c| distance_sq(c, e.cell) <= 5 * 5)
                        {
                            continue;
                        }
                        let min_bx = e.cell.0.saturating_sub(4) >> MOBILE_SHIFT;
                        let max_bx = e.cell.0.saturating_add(4) >> MOBILE_SHIFT;
                        let min_by = e.cell.1.saturating_sub(4) >> MOBILE_SHIFT;
                        let max_by = e.cell.1.saturating_add(4) >> MOBILE_SHIFT;
                        let mut cluster_val: i64 = 0;
                        for bx in min_bx..=max_bx {
                            for by in min_by..=max_by {
                                let Some(bucket) = mobile_buckets.get(&(bx, by)) else {
                                    continue;
                                };
                                for &(o, op) in bucket {
                                    if jp.debuff_affects(op.armor)
                                        && distance_sq(o.cell, e.cell) <= 4 * 4
                                    {
                                        cluster_val +=
                                            i64::from(op.cost.max(100)) + i64::from(o.hp.max(50));
                                    }
                                }
                            }
                        }
                        let near_strike = struck_cells
                            .iter()
                            .any(|&sc| distance_sq(sc, e.cell) <= 10 * 10);
                        let near_advance = advancing_combat_cells
                            .iter()
                            .any(|&ac| distance_sq(ac, e.cell) <= 14 * 14);
                        let synergy = if near_strike || near_advance { 2 } else { 1 };
                        let risk = *support_aa_cache
                            .entry(e.cell)
                            .or_insert_with(|| aa_risk_at(e.cell, &support_force));
                        let dist = i64::from(isqrt(distance_sq(e.cell, view.base_center)));
                        let score = (cluster_val.max(1) * synergy * 100 / (100 + risk * 2) * 100
                            / (50 + dist))
                            .max(1);
                        let key = (score, std::cmp::Reverse(e.id));
                        if best_cluster.is_none_or(|(bs, bid, _)| key > (bs, bid)) {
                            best_cluster = Some((score, std::cmp::Reverse(e.id), e));
                        }
                    }

                    if let Some((_, _, target)) = best_cluster {
                        covered_clusters.push(target.cell);
                        orders.attack(state, &[jet], target);
                        escort_launched += 1;
                    }
                }
                if escort_launched > 0 {
                    log.push(format!(
                        "support escort: {} debuff jets blanket enemy mobile combat clusters",
                        escort_launched
                    ));
                }
            }
        }
    }
}

/// Cells behind the middle of the army that terror drones keep, and how far
/// past a known defense's reach.
const DRONE_BEHIND: i32 = 6;
const DRONE_CLEAR: i32 = 3;

/// Terror drones that hunt nothing keep behind the middle of the army,
/// towards home, out of reach of the enemy defenses it knows that hurt them
/// (`HoldDrones=`): sent in with the army they die to the defenses and catch
/// nothing. They hunt the vehicles that come in reach ([`hunt_with_drones`]).
pub(super) fn hold_drones(
    memory: &Memory,
    profiles: &Profiles,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    drones: &[&Own],
    main: &[&Own],
) {
    let Some(own) = drones.first().and_then(|drone| profiles.get(drone.type_id)) else {
        return;
    };
    let mut front: Vec<&Own> = main
        .iter()
        .copied()
        .filter(|unit| unit.kind != Kind::Air)
        .collect();
    if state.mode == Mode::Advance && front.iter().any(|unit| state.wave.contains(&unit.id)) {
        front.retain(|unit| state.wave.contains(&unit.id));
    }
    let middle = centroid(&front).unwrap_or(state.rally);
    let covered = |cell: (u16, u16)| {
        memory
            .objects
            .values()
            .filter(|object| object.building)
            .any(|object| {
                profiles.get(object.type_id).is_some_and(|defense| {
                    let reach = defense.ground_range + DRONE_CLEAR;
                    defense.kind == Kind::Defense
                        && defense.rate_vs(own) > 0
                        && distance_sq(object.cell, cell) <= reach * reach
                })
            })
    };
    let far = isqrt(distance_sq(middle, state.rally));
    let mut spot = state.rally;
    let mut back = DRONE_BEHIND;
    while back < far {
        let cell = toward(middle, state.rally, back);
        if !covered(cell) {
            spot = cell;
            break;
        }
        back += DRONE_BEHIND;
    }
    let away: Vec<&Own> = drones
        .iter()
        .copied()
        .filter(|drone| distance_sq(drone.cell, spot) > 9)
        .collect();
    orders.move_to(state, &away, spot);
}

/// Terror drones go after enemy vehicles in sight that carry no parasite
/// yet, one drone to a victim: miners first, then the dearest, near before
/// far, where the fire around the victim and the defenses along the way
/// would not kill the drone before it latches on. A drone keeps its victim
/// while that holds. Returns the drones sent.
#[allow(
    clippy::too_many_arguments,
    reason = "the think's inputs, kept explicit"
)]
pub(super) fn hunt_with_drones(
    sim: &Simulation,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    dangers: Option<&Dangers>,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    drones: &[&Own],
    log: &mut Vec<String>,
) -> Vec<u64> {
    if drones.is_empty() {
        state.prey.clear();
        return Vec::new();
    }
    let victims: Vec<&Seen> = view
        .seen
        .iter()
        .filter(|enemy| {
            matches!(
                enemy.kind,
                Kind::Vehicle | Kind::Harvester | Kind::Mcv | Kind::Transport
            )
        })
        .filter(|enemy| {
            sim.entities().get(enemy.id).is_some_and(|entity| {
                entity.category() == crate::map::entities::EntityCategory::Unit
                    && !entity.parasite.is_infested()
            })
        })
        .filter(|enemy| profiles.get(enemy.type_id).is_some_and(|p| !p.naval))
        .collect();
    // Pre-index remembered enemies into an 8x8 spatial grid and pre-compute
    // `around: Force` once per victim instead of rescanning all `memory.objects`
    // inside the `(drone, victim)` nested loop (`O(D * V * M)` -> `O(M + V * k)`).
    const BUCKET_SHIFT: u32 = 3;
    let mut mem_buckets: BTreeMap<(u16, u16), Vec<&super::super::view::Remembered>> =
        BTreeMap::new();
    let mut mem_buildings: Vec<&super::super::view::Remembered> = Vec::new();
    if tuning.group_forces || dangers.is_none() {
        for enemy in memory.objects.values() {
            if tuning.group_forces
                && (!enemy.lost
                    || enemy.building
                    || view.frame.saturating_sub(enemy.seen) <= 900)
            {
                mem_buckets
                    .entry((enemy.cell.0 >> BUCKET_SHIFT, enemy.cell.1 >> BUCKET_SHIFT))
                    .or_default()
                    .push(enemy);
            }
            if dangers.is_none() && enemy.building {
                mem_buildings.push(enemy);
            }
        }
    }
    let victim_around: Vec<Force> = if tuning.group_forces {
        victims
            .iter()
            .map(|victim| {
                let mut around = Force::default();
                let min_bx = victim.cell.0.saturating_sub(10) >> BUCKET_SHIFT;
                let max_bx = victim.cell.0.saturating_add(10) >> BUCKET_SHIFT;
                let min_by = victim.cell.1.saturating_sub(10) >> BUCKET_SHIFT;
                let max_by = victim.cell.1.saturating_add(10) >> BUCKET_SHIFT;
                for bx in min_bx..=max_bx {
                    for by in min_by..=max_by {
                        let Some(bucket) = mem_buckets.get(&(bx, by)) else {
                            continue;
                        };
                        for &enemy in bucket {
                            if distance_sq(enemy.cell, victim.cell) <= 100 {
                                around.add_loaded(profiles, enemy.type_id, enemy.hp, &enemy.cargo);
                            }
                        }
                    }
                }
                around
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut seen_buckets: BTreeMap<(u16, u16), Vec<&Seen>> = BTreeMap::new();
    if !tuning.group_forces {
        for enemy in &view.seen {
            seen_buckets
                .entry((enemy.cell.0 >> BUCKET_SHIFT, enemy.cell.1 >> BUCKET_SHIFT))
                .or_default()
                .push(enemy);
        }
    }
    // Every drone and victim it may go after, best first.
    let mut pairs: Vec<(i64, u64, u64)> = Vec::new();
    for drone in drones {
        let Some(own) = profiles.get(drone.type_id) else {
            continue;
        };
        let keeps = state.prey.get(&drone.id).copied().or_else(|| {
            state
                .orders
                .get(&drone.id)
                .filter(|order| order.kind == ATTACK)
                .map(|order| order.target)
        });
        let mut self_force = Force::default();
        if tuning.group_forces {
            self_force.add(drone.type_id, own, drone.hp);
        }
        for (vidx, victim) in victims.iter().enumerate() {
            let distance = isqrt(distance_sq(drone.cell, victim.cell));
            let max_range = if tuning.group_forces
                && state.mode == Mode::Gather
                && victim.kind != Kind::Harvester
            {
                28
            } else {
                DRONE_HUNT_CELLS
            };
            if distance > max_range {
                continue;
            }
            let Some(their) = profiles.get(victim.type_id) else {
                continue;
            };
            if own.rate_vs(their) <= 0 {
                continue;
            }
            // The fire it meets: what stands around the victim, the victim
            // too, and the defenses it passes.
            let mut fire: i64 = if tuning.group_forces {
                victim_around[vidx].rate_vs(&self_force, profiles)
            } else {
                let min_bx = victim.cell.0.saturating_sub(6) >> BUCKET_SHIFT;
                let max_bx = victim.cell.0.saturating_add(6) >> BUCKET_SHIFT;
                let min_by = victim.cell.1.saturating_sub(6) >> BUCKET_SHIFT;
                let max_by = victim.cell.1.saturating_add(6) >> BUCKET_SHIFT;
                let mut sum = 0i64;
                for bx in min_bx..=max_bx {
                    for by in min_by..=max_by {
                        let Some(bucket) = seen_buckets.get(&(bx, by)) else {
                            continue;
                        };
                        for &enemy in bucket {
                            if distance_sq(enemy.cell, victim.cell) <= 36
                                && let Some(p) = profiles.get(enemy.type_id)
                            {
                                sum += p.rate_vs(own);
                            }
                        }
                    }
                }
                sum
            };
            // Without ways around them, the defenses by the straight way;
            // with them, its way weighs them below.
            if dangers.is_none() {
                fire += mem_buildings
                    .iter()
                    .filter(|object| {
                        distance_to_way_sq(object.cell, drone.cell, victim.cell)
                            <= DRONE_WAY_CELLS * DRONE_WAY_CELLS
                    })
                    .filter_map(|object| Some(profiles.get(object.type_id)?.rate_vs(own)))
                    .sum::<i64>();
            }
            if fire * DRONE_EXPOSURE_FRAMES / 1000 >= i64::from(drone.hp.max(1)) {
                continue;
            }
            let worth = i64::from(their.cost)
                * match their.kind {
                    Kind::Harvester => 3,
                    Kind::Mcv => 2,
                    _ => 1,
                };
            let mut score = worth * 100 / (30 + i64::from(distance));
            // The victim it already goes after comes first.
            if keeps == Some(victim.id) {
                score = score.saturating_mul(4);
            }
            pairs.push((score, drone.id, victim.id));
        }
    }
    pairs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    // One drone to a victim, best pair first; with ways around the known
    // fire, a drone takes a victim only by a way it lives through.
    let mut sent: Vec<(u64, u64)> = Vec::new();
    let mut ways: BTreeMap<u64, Way> = BTreeMap::new();
    let mut fire_at: BTreeMap<InternedId, Vec<i64>> = BTreeMap::new();
    let mut searched = 0;
    for (_, drone, victim) in pairs {
        if sent.iter().any(|&(d, v)| d == drone || v == victim) {
            continue;
        }
        if let Some(dangers) = dangers
            && let Some(unit) = drones.iter().find(|unit| unit.id == drone)
            && let Some(own) = profiles.get(unit.type_id)
            && let Some(prey) = victims.iter().find(|enemy| enemy.id == victim)
        {
            if searched >= DRONE_WAYS {
                continue;
            }
            searched += 1;
            let fire = fire_at
                .entry(unit.type_id)
                .or_insert_with(|| dangers.fire_at(profiles, own));
            let reach = reach_of(sim, profiles, unit);
            match route::find(
                sim,
                dangers,
                fire,
                i64::from(unit.hp),
                reach,
                unit.cell,
                prey.cell,
                &[],
            ) {
                Some(way) if way.lost < 1000 => {
                    ways.insert(drone, way);
                }
                _ => continue,
            }
        }
        sent.push((drone, victim));
    }
    let fresh = sent
        .iter()
        .filter(|&&(drone, victim)| state.prey.get(&drone) != Some(&victim))
        .count();
    state.prey = sent.iter().copied().collect();
    if fresh > 0 {
        let miners = sent
            .iter()
            .filter(|&&(_, victim)| {
                victims
                    .iter()
                    .any(|enemy| enemy.id == victim && enemy.kind == Kind::Harvester)
            })
            .count();
        log.push(format!(
            "drones: {} hunt enemy vehicles ({} after miners), {} newly sent",
            sent.len(),
            miners,
            fresh
        ));
    }
    for &(drone, victim) in &sent {
        let Some(unit) = drones.iter().find(|unit| unit.id == drone) else {
            continue;
        };
        // Far from its victim, it goes by the turns of its way; near, it
        // jumps.
        let turn = ways.get(&drone).and_then(|way| {
            let end = *way.turns.last()?;
            (distance_sq(unit.cell, end) > DRONE_JUMP_CELLS * DRONE_JUMP_CELLS)
                .then(|| way.next_from(unit.cell, ROUTE_NEAR))
                .flatten()
                .filter(|&turn| turn != end)
        });
        match turn {
            Some(turn) => orders.move_to(state, &[*unit], turn),
            None => {
                if let Some(prey) = view.contact(victim) {
                    orders.attack(state, &[*unit], prey);
                }
            }
        }
    }
    sent.into_iter().map(|(drone, _)| drone).collect()
}

/// Pick a point in the fleet's own water where a ship can reach the
/// objective. A square search includes corners outside the true radius.
/// Prefer the shortest move and then the most separation from shore.
fn firing_water(
    from: (u16, u16),
    target: (u16, u16),
    range: i32,
    reachable: impl Fn((u16, u16)) -> bool,
) -> Option<(u16, u16)> {
    let r = range.clamp(1, 24) as u16;
    let (x, y) = target;
    let mut best = None;
    for row in y.saturating_sub(r)..=y.saturating_add(r) {
        for col in x.saturating_sub(r)..=x.saturating_add(r) {
            let at = (col, row);
            let d = distance_sq(at, target);
            if d <= i32::from(r).pow(2) && reachable(at) {
                let key = (distance_sq(from, at), std::cmp::Reverse(d), at);
                if best.is_none_or(|old| key < old) {
                    best = Some(key);
                }
            }
        }
    }
    best.map(|(_, _, cell)| cell)
}

/// Spread a ship onto a deterministic water firing slot around `anchor` (spaced 2–6 cells apart
/// along connected water) so fleets form a real coastal battle line instead of stacking 20+ ships
/// onto a single cell. If `target` is outside this ship's own `ship_range` from `anchor`, re-anchor
/// closer inside `ship_range` so short-range escorts move in to fight alongside long-range ships.
fn spread_naval_slot(
    ship_id: u64,
    fleet_order: usize,
    used_slots: &mut std::collections::BTreeMap<(u16, u16), u32>,
    anchor: (u16, u16),
    target: Option<(u16, u16)>,
    ship_range: Option<i32>,
    sea: Option<Reach>,
    water_map: Option<&ZoneMap>,
) -> (u16, u16) {
    let (Some(sea), Some(map)) = (sea, water_map) else {
        return anchor;
    };
    let in_sea = |at: (u16, u16)| map.zone_at(at.0, at.1, MovementLayer::Ground) == sea.component();
    let base = match (target, ship_range) {
        (Some(tgt), Some(r)) if r > 0 && distance_sq(anchor, tgt) > r.clamp(1, 24).pow(2) => {
            firing_water(anchor, tgt, r, in_sea).unwrap_or(anchor)
        }
        _ => anchor,
    };
    const SLOTS: [(i32, i32); 25] = [
        (0, 0),
        (2, 0),
        (-2, 0),
        (0, 2),
        (0, -2),
        (3, 2),
        (-3, 2),
        (3, -2),
        (-3, -2),
        (4, 0),
        (-4, 0),
        (0, 4),
        (0, -4),
        (4, 3),
        (-4, 3),
        (4, -3),
        (-4, -3),
        (6, 0),
        (-6, 0),
        (0, 6),
        (0, -6),
        (5, 4),
        (-5, 4),
        (5, -4),
        (-5, -4),
    ];
    let start = ((ship_id % (SLOTS.len() as u64)) as usize + fleet_order) % SLOTS.len();
    let max_r_sq = ship_range.filter(|&r| r > 0).map(|r| r.clamp(1, 24).pow(2));
    let mut best: Option<((u16, u16), u32)> = None;
    for step in 0..SLOTS.len() {
        let (dx, dy) = SLOTS[(start + step) % SLOTS.len()];
        let cx = i32::from(base.0) + dx;
        let cy = i32::from(base.1) + dy;
        let (Ok(ux), Ok(uy)) = (u16::try_from(cx), u16::try_from(cy)) else {
            continue;
        };
        let cand = (ux, uy);
        if !in_sea(cand) {
            continue;
        }
        if let (Some(tgt), Some(r_sq)) = (target, max_r_sq)
            && distance_sq(cand, tgt) > r_sq
        {
            continue;
        }
        let occ = used_slots.get(&cand).copied().unwrap_or(0);
        if occ == 0 {
            used_slots.insert(cand, 1);
            return cand;
        }
        if best.is_none_or(|(_, best_occ)| occ < best_occ) {
            best = Some((cand, occ));
        }
    }
    let chosen = best.map_or(base, |(cell, _)| cell);
    *used_slots.entry(chosen).or_insert(0) += 1;
    chosen
}

#[allow(
    clippy::too_many_arguments,
    reason = "the think's inputs, kept explicit"
)]
pub(super) fn lead_navy(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    naval: &[&Own],
    buildings: &[(u64, (u16, u16), InternedId)],
    unexplored: &[(u16, u16)],
    log: &mut Vec<String>,
) {
    if naval.is_empty() {
        return;
    }
    // Anchor reachability on the largest connected water component rather than
    // blindly trusting `naval.first()` (a single ship trapped in a small pond or
    // cove must not blind the main ocean fleet).
    let mut by_component: std::collections::BTreeMap<Option<u32>, Vec<&Own>> =
        std::collections::BTreeMap::new();
    for &ship in naval {
        let comp = reach_at(sim, MovementZone::Water, ship.cell).map(|r| r.component());
        by_component.entry(comp).or_default().push(ship);
    }
    let Some((_, main_fleet)) = by_component
        .into_iter()
        .max_by_key(|(comp, group)| {
            (
                comp.is_some(),
                group.len(),
                group.first().map_or(0, |u| u.id),
            )
        })
    else {
        return;
    };
    let naval = main_fleet.as_slice();
    let force = force_of(naval, profiles);
    let Some(from) = naval.first().map(|unit| unit.cell) else {
        return;
    };
    let ground_beacons = sim.helper_ai_ground_beacons(view.owner);
    // Targets the ships reach: enemy buildings and ships near water.
    let mut best: Option<(i64, u64, (u16, u16), (u16, u16))> = None;
    let mut best_fallback: Option<(i64, u64, (u16, u16), (u16, u16))> = None;
    let water_map = sim
        .zone_grid()
        .and_then(|grid| grid.map_for(MovementZone::Water));
    let fleet = reach_at(sim, MovementZone::Water, from);
    for &(id, cell, type_id) in buildings {
        let position = if tuning.next_gen {
            let (Some(target), Some(sea), Some(map)) = (profiles.get(type_id), fleet, water_map)
            else {
                continue;
            };
            let range = naval
                .iter()
                .filter_map(|u| profiles.get(u.type_id))
                .filter(|p| p.rate_vs(target) > 0)
                .map(|p| p.ground_range)
                .max();
            // Only a live contact can be attacked at range. If sight has
            // lapsed, approach the shore to reacquire the remembered site.
            let origin = if view.contact(id).is_some() {
                from
            } else {
                cell
            };
            range.and_then(|r| {
                firing_water(origin, cell, r, |(x, y)| {
                    map.zone_at(x, y, MovementLayer::Ground) == sea.component()
                })
            })
        } else {
            reachable_near(sim, MovementZone::Water, from, cell, 6)
        };
        let Some(water) = position else { continue };
        let defense = enemy_near(memory, profiles, water, tuning.guard_radius, true);
        let odds = ratio(&force, &defense, profiles);
        let worth = building_worth(sim, rules, type_id);
        let distance = i64::from(isqrt(distance_sq(cell, from)));
        let weight = if tuning.next_gen && state.naval_target == Some(id) {
            if view.contact(id).is_some() { 165 } else { 125 }
        } else {
            100
        };
        let beacon_boost = if ground_beacons
            .iter()
            .any(|&b| distance_sq(cell, b) <= 24 * 24)
        {
            4
        } else {
            1
        };
        let score = worth * weight * beacon_boost / (40 + distance);
        if odds >= i64::from(tuning.attack_percent) {
            if best.is_none_or(|(s, b, _, _)| score > s || score == s && id < b) {
                best = Some((score, id, water, cell));
            }
        } else if odds >= 45
            && (naval.len() >= 10 || force.value >= i64::from(tuning.full_attack_value))
            && best_fallback.is_none_or(|(s, b, _, _)| score > s || score == s && id < b)
        {
            best_fallback = Some((score, id, water, cell));
        }
    }
    let best = best.or(best_fallback);
    match best {
        Some((_, id, water, target_cell))
            if force.value >= i64::from(tuning.min_attack_value) / 2 =>
        {
            if state.naval_target != Some(id) {
                log.push(format!(
                    "navy {} ({} ships) attacks {} from {:?}",
                    force.value,
                    naval.len(),
                    memory
                        .objects
                        .get(&id)
                        .map_or("?", |object| sim.interner().resolve(object.type_id)),
                    water
                ));
            }
            state.naval_target = Some(id);
            let center = centroid(naval).unwrap_or(from);
            if distance_sq(center, water) <= 12 * 12
                && let Some(contact) = view.contact(id)
            {
                let (sieging, others): (Vec<&Own>, Vec<&Own>) =
                    naval.iter().copied().partition(|unit| {
                        profiles.get(unit.type_id).is_some_and(|p| {
                            if !tuning.next_gen {
                                return p.rate_vs_buildings() > 0;
                            }
                            let radius = p.ground_range.clamp(1, 24);
                            profiles
                                .get(contact.type_id)
                                .is_some_and(|target| p.rate_vs(target) > 0)
                                && distance_sq(unit.cell, contact.cell) <= radius * radius
                        })
                    });
                orders.attack(state, &sieging, contact);
                let mut used_slots = std::collections::BTreeMap::new();
                for (order_idx, &ship) in others.iter().enumerate() {
                    let ship_range = profiles
                        .get(ship.type_id)
                        .map(|p| p.ground_range)
                        .filter(|&r| r > 0);
                    let slot = spread_naval_slot(
                        ship.id,
                        order_idx,
                        &mut used_slots,
                        water,
                        Some(contact.cell),
                        ship_range,
                        fleet,
                        water_map,
                    );
                    orders.attack_move(state, &[ship], slot);
                }
            } else {
                let mut used_slots = std::collections::BTreeMap::new();
                for (order_idx, &ship) in naval.iter().enumerate() {
                    let ship_range = profiles
                        .get(ship.type_id)
                        .map(|p| p.ground_range)
                        .filter(|&r| r > 0);
                    let slot = spread_naval_slot(
                        ship.id,
                        order_idx,
                        &mut used_slots,
                        water,
                        Some(target_cell),
                        ship_range,
                        fleet,
                        water_map,
                    );
                    orders.attack_move(state, &[ship], slot);
                }
            }
        }
        None if !ground_beacons.is_empty()
            && let Some(water) = ground_beacons
                .iter()
                .filter_map(|&b| reachable_near(sim, MovementZone::Water, from, b, 18))
                .min_by_key(|&water| (distance_sq(water, from), water)) =>
        {
            state.naval_target = None;
            let mut used_slots = std::collections::BTreeMap::new();
            for (order_idx, &ship) in naval.iter().enumerate() {
                let slot = spread_naval_slot(
                    ship.id,
                    order_idx,
                    &mut used_slots,
                    water,
                    None,
                    None,
                    fleet,
                    water_map,
                );
                orders.attack_move(state, &[ship], slot);
            }
        }
        None if buildings.is_empty()
            && let Some(water) = unexplored
                .iter()
                .filter_map(|&cell| reachable_near(sim, MovementZone::Water, from, cell, 14))
                .min_by_key(|&water| (distance_sq(water, from), water)) =>
        {
            // No enemy building known: the ships look for the enemy at the
            // start places not yet seen.
            if state.naval_target.is_some() || view.frame % 900 < 30 {
                log.push(format!(
                    "navy ({} ships) looks for the enemy at {:?}",
                    naval.len(),
                    water
                ));
            }
            state.naval_target = None;
            orders.attack_move(state, naval, water);
        }
        None if tuning.search_map
            && buildings.is_empty()
            && unexplored.is_empty()
            && let Some(water) = unexplored_blocks(sim, view, memory, from)
                .into_iter()
                .take(40)
                .find_map(|cell| reachable_near(sim, MovementZone::Water, from, cell, 6)) =>
        {
            // Every start place seen and no enemy building known: the ships
            // search the water for the enemy.
            if state.naval_target.is_some() || view.frame % 900 < 30 {
                log.push(format!(
                    "navy ({} ships) searches the water for the enemy towards {:?}",
                    naval.len(),
                    water
                ));
            }
            state.naval_target = None;
            orders.attack_move(state, naval, water);
        }
        _ => {
            state.naval_target = None;
            // Guard the water near the base.
            let home = reachable_near(sim, MovementZone::Water, from, view.base_center, 14)
                .unwrap_or(from);
            let away: Vec<&Own> = naval
                .iter()
                .copied()
                .filter(|unit| distance_sq(unit.cell, home) > 64)
                .collect();
            orders.attack_move(state, &away, home);
        }
    }
}

#[cfg(all(test, tests_sim_commander))]
mod shore_tests {
    use super::*;

    #[test]
    fn next_gen_fleet_uses_its_actual_reach_and_stays_in_connected_water() {
        let coast = |(x, _)| x <= 10;
        assert_eq!(firing_water((2, 20), (20, 20), 6, coast), None);
        assert_eq!(firing_water((2, 20), (20, 20), 12, coast), Some((8, 20)));
        assert_eq!(
            firing_water((2, 20), (20, 20), 10, |at| at == (10, 10)),
            None
        );
        assert_eq!(firing_water((9, 20), (20, 20), 12, coast), Some((9, 20)));
    }
}
