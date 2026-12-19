//! Multi-tactic army coordination for Brutal VERA AI (`MultiTactics=yes`).
//!
//! Coordinates:
//! - Two-prong flanking wings synchronized with large main advances (3-6 fast
//!   units hitting an outer secondary target >= 18 cells from the main front).
//! - Siege Chopper (`IsSimpleDeployer=`, `DeployFire=`) standoff deployment
//!   over passable land and undeployment when advancing/retreating.
//! - Floating Disc (`DrainWeapon=`) power-plant blackout and refinery drain
//!   sorties away from heavy anti-air cover.
//! - Allied Spy disguise (`MakeupKit`) + building infiltration (`CaptureBuilding`)
//!   with detector avoidance, and C4 commando building sabotage (`PlantC4`).

use std::collections::BTreeMap;

use super::*;
use crate::map::entities::EntityCategory;

/// Minimum attacking-wave size and value before splitting a second prong.
const FLANK_MAIN_MIN_UNITS: usize = 8;
const FLANK_MAIN_MIN_VALUE: i64 = 10_000;
/// Fast flank wing bounds: cohesive squad (never 1-by-1 trickling).
const FLANK_WING_MIN_UNITS: usize = 3;
const FLANK_WING_MAX_UNITS: usize = 6;
/// Minimum separation between the primary and secondary front, in cells.
const FLANK_MIN_SEPARATION: i32 = 18;
/// Maximum duration of a flank wing before survivors rejoin the main force.
const FLANK_MAX_FRAMES: u32 = 2400;
/// Cooldown after a flank wing finishes before splitting another.
const FLANK_COOLDOWN_FRAMES: u32 = 1800;
/// Maximum retained fail/cooldown entries in `ArmyState::hunt_fails`.
const HUNT_FAILS_MOST: usize = 8;
/// Frames a deployed Siege Chopper waits without a ground target before packing up.
const SIEGE_IDLE_UNDEPLOY_FRAMES: u32 = 90;
/// Radius around a Spy/target checked for enemy disguise detectors (dogs/sensors).
const DETECTOR_AVOID_CELLS: i32 = 9;
const DETECTOR_TARGET_CELLS: i32 = 6;
/// Radius checked for anti-air cover around a Floating Disc drain target.
const DRAIN_COVER_RADIUS: u16 = 10;

/// Picks a wide lateral bend waypoint swinging away from the main front when
/// the flank wing is still far from its secondary target.
#[allow(
    clippy::too_many_arguments,
    reason = "stateless lateral bend inputs, kept explicit"
)]
fn flank_lateral_via(
    sim: &Simulation,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    members: &[&Own],
    from: (u16, u16),
    target_cell: (u16, u16),
    main_target: (u16, u16),
) -> Option<(u16, u16)> {
    let len = isqrt(distance_sq(from, target_cell));
    if len < 18 {
        return None;
    }
    let mid = toward(from, target_cell, len / 2);
    let bend = (len / 3).clamp(10, 28);
    let reach = members
        .iter()
        .find(|u| u.kind == Kind::Vehicle)
        .and_then(|u| reach_of(sim, profiles, u));
    [-1i32, 1i32]
        .into_iter()
        .filter_map(|side| {
            let raw = sideways(mid, from, target_cell, side * bend);
            let wp = match reach {
                Some(r) => reach_cell(sim, r, raw, 5)?,
                None => raw,
            };
            let def = defenses_on_way(memory, profiles, from, wp, tuning.guard_radius).value
                + defenses_on_way(memory, profiles, wp, target_cell, tuning.guard_radius).value;
            let away_from_main = isqrt(distance_sq(wp, main_target));
            Some((def, std::cmp::Reverse(away_from_main), wp))
        })
        .min_by_key(|&(def, rev_away, wp)| (def, rev_away, wp))
        .map(|(_, _, wp)| wp)
}

/// Manages an active two-prong flanking wing, or splits one from `main` when a
/// large advance is underway and a softer secondary front exists.
///
/// Returns the IDs currently committed to the flank wing (excluded from `main`).
#[allow(
    clippy::too_many_arguments,
    reason = "commander tactical pass inputs, kept explicit"
)]
pub(super) fn manage_flank_wing(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    dangers: Option<&Dangers>,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    main: &[&Own],
    enemy_buildings: &[(u64, (u16, u16), InternedId)],
    log: &mut Vec<String>,
) -> Vec<u64> {
    let frame = view.frame;
    if !tuning.multi_tactics || tuning.turtle || state.mode == Mode::Gather {
        return Vec::new();
    }

    if let Some(mut wing) = state.hunt.take() {
        let members: Vec<&Own> = main
            .iter()
            .copied()
            .filter(|unit| wing.units.contains(&unit.id))
            .collect();
        let release_to_rally = |state: &mut ArmyState,
                                orders: &mut Orders<'_>,
                                members: &[&Own],
                                cell: (u16, u16),
                                record_fail: bool|
         -> Vec<u64> {
            if !members.is_empty() {
                orders.move_to(state, members, state.rally);
                for &u in members {
                    orders.hold(u.id);
                }
            }
            if record_fail {
                state.hunt_fails.push((cell, frame));
                let over = state.hunt_fails.len().saturating_sub(HUNT_FAILS_MOST);
                state.hunt_fails.drain(..over);
            }
            members.iter().map(|u| u.id).collect()
        };
        if members.len() < 2 {
            log.push("flank wing ended: too few units left, survivors regroup".to_owned());
            return release_to_rally(state, orders, &members, wing.cell, true);
        }
        let Some(center) = centroid(&members) else {
            state.hunt_fails.push((wing.cell, frame));
            let over = state.hunt_fails.len().saturating_sub(HUNT_FAILS_MOST);
            state.hunt_fails.drain(..over);
            return Vec::new();
        };
        if frame.saturating_sub(wing.frame) > FLANK_MAX_FRAMES {
            log.push(format!(
                "flank wing ended after {} frames: {} units return",
                FLANK_MAX_FRAMES,
                members.len()
            ));
            return release_to_rally(state, orders, &members, wing.cell, false);
        }
        if state.mode == Mode::Retreat && distance_sq(center, wing.cell) > 14 * 14 {
            log.push(format!(
                "flank wing recalled with retreating main army ({} units)",
                members.len()
            ));
            return release_to_rally(state, orders, &members, wing.cell, false);
        }

        // Check local enemy combat threat; pull back cleanly if outnumbered.
        let force = force_of(&members, profiles);
        let mut local = Force::default();
        for enemy in &view.seen {
            if distance_sq(enemy.cell, center) <= 14 * 14
                && (enemy.kind.fights() || enemy.kind == Kind::Defense || !enemy.cargo.is_empty())
                && !profiles.get(enemy.type_id).is_some_and(|p| p.airport_bound)
            {
                local.add_loaded(profiles, enemy.type_id, enemy.hp, &enemy.cargo);
            }
        }
        let odds = ratio(&force, &local, profiles);
        if !local.is_empty() && odds * i64::from(tuning.retreat_percent) < 10_000 {
            log.push(format!(
                "flank wing retreats: {} units worth {} vs local {} at {:?} (odds {}%)",
                members.len(),
                force.value,
                local.value,
                center,
                odds
            ));
            return release_to_rally(state, orders, &members, center, true);
        }

        // Update target if destroyed: roll onto a nearby enemy building or harvester, else return.
        if !memory.objects.contains_key(&wing.target) {
            let next_building = enemy_buildings
                .iter()
                .filter(|&&(id, cell, type_id)| {
                    !state.avoid.iter().any(|(a, _)| *a == id)
                        && !state.unreachable.contains(&id)
                        && distance_sq(cell, wing.cell) <= 14 * 14
                        && building_worth(sim, rules, type_id) > 0
                })
                .min_by_key(|&&(id, cell, _)| (distance_sq(cell, center), id))
                .map(|&(id, cell, _)| (id, cell));
            if let Some((next_id, next_cell)) = next_building {
                wing.target = next_id;
                wing.cell = next_cell;
            } else if let Some(harv) = view
                .seen
                .iter()
                .filter(|e| {
                    e.kind == Kind::Harvester && distance_sq(e.cell, wing.cell) <= 14 * 14
                })
                .min_by_key(|e| (distance_sq(e.cell, center), e.id))
            {
                orders.attack(state, &members, harv);
                wing.units = members.iter().map(|u| u.id).collect();
                let ids = wing.units.clone();
                state.hunt = Some(wing);
                return ids;
            } else {
                log.push(format!(
                    "flank wing cleared sector {:?}: {} units rejoin",
                    wing.cell,
                    members.len()
                ));
                return release_to_rally(state, orders, &members, wing.cell, false);
            }
        }

        if distance_sq(center, wing.cell) <= 12 * 12 {
            if let Some(contact) = view.contact(wing.target) {
                orders.attack(state, &members, contact);
            } else {
                orders.attack_move(state, &members, wing.cell);
            }
        } else {
            let via = flank_lateral_via(
                sim,
                memory,
                profiles,
                tuning,
                &members,
                center,
                wing.cell,
                state.target_cell,
            );
            let goal = via.unwrap_or(wing.cell);
            let step = dangers
                .and_then(|grid| army_way(sim, profiles, grid, &members, center, goal))
                .and_then(|way| way.next_from(center, tuning.leash))
                .unwrap_or(goal);
            orders.attack_move(state, &members, step);
        }
        wing.units = members.iter().map(|u| u.id).collect();
        let ids = wing.units.clone();
        state.hunt = Some(wing);
        return ids;
    }

    // Try launching a new synchronized flank wing during a large main advance.
    state
        .hunt_fails
        .retain(|&(_, at)| frame.saturating_sub(at) <= 3000);
    if state.mode != Mode::Advance
        || state.hunt_fails.iter().any(|&(_, at)| {
            at >= state.mode_frame && frame.saturating_sub(at) < FLANK_COOLDOWN_FRAMES
        })
        || enemy_buildings.len() < 2
    {
        return Vec::new();
    }
    let wave_set: std::collections::HashSet<u64> = state.wave.iter().copied().collect();
    let guard_set: std::collections::HashSet<u64> = state.guard.iter().copied().collect();
    let wave_units: Vec<&Own> = main
        .iter()
        .copied()
        .filter(|unit| wave_set.contains(&unit.id) && !guard_set.contains(&unit.id))
        .collect();
    if wave_units.len() < FLANK_MAIN_MIN_UNITS {
        return Vec::new();
    }
    let wave_force = force_of(&wave_units, profiles);
    let wave_value = wave_force.value;
    if wave_value < FLANK_MAIN_MIN_VALUE {
        return Vec::new();
    }
    let wave_center = centroid(&wave_units).unwrap_or(state.rally);
    let mut front_enemy = enemy_near(memory, profiles, state.target_cell, tuning.guard_radius, false);
    for enemy in &view.seen {
        if !enemy.kind.building()
            && enemy.kind.fights()
            && distance_sq(enemy.cell, wave_center) <= 16 * 16
            && distance_sq(enemy.cell, state.target_cell)
                > tuning.guard_radius * tuning.guard_radius
            && !profiles.get(enemy.type_id).is_some_and(|p| p.airport_bound)
        {
            front_enemy.add_loaded(profiles, enemy.type_id, enemy.hp, &enemy.cargo);
        }
    }

    // Fast undeployed vehicles or mobile non-airport fliers (speed >= 6) not
    // already committed at the primary front, excluding slow siege artillery.
    let mut fast: Vec<&Own> = wave_units
        .iter()
        .copied()
        .filter(|unit| {
            !unit.deployed
                && !unit.deploy_transitioning
                && distance_sq(unit.cell, state.target_cell) > 14 * 14
        })
        .filter(|unit| {
            profiles.get(unit.type_id).is_some_and(|p| {
                !p.airport_bound
                    && !p.parasite
                    && !(p.siege_range >= 8 && p.speed < 6)
                    && matches!(unit.kind, Kind::Vehicle | Kind::Air)
                    && p.speed >= 6
            })
        })
        .collect();
    if fast.len() < FLANK_WING_MIN_UNITS {
        return Vec::new();
    }
    fast.sort_by_key(|unit| {
        (
            std::cmp::Reverse(profiles.get(unit.type_id).map_or(0, |p| p.speed)),
            unit.id,
        )
    });

    let max_budget = (wave_value * 28 / 100)
        .min(wave_value - i64::from(tuning.min_attack_value))
        .max(0);
    let min_budget = wave_value * 20 / 100;
    if max_budget < min_budget.max(1500) {
        return Vec::new();
    }

    // Find the best soft outer secondary target >= 18 cells from primary target.
    let mut best_target: Option<(i64, u64, (u16, u16), Vec<&Own>)> = None;
    for &(id, cell, type_id) in enemy_buildings {
        if Some(id) == state.target
            || state.avoid.iter().any(|(a, _)| *a == id)
            || state.unreachable.contains(&id)
            || state
                .hunt_fails
                .iter()
                .any(|&(place, _)| distance_sq(place, cell) <= 20 * 20)
        {
            continue;
        }
        if distance_sq(cell, state.target_cell) < FLANK_MIN_SEPARATION * FLANK_MIN_SEPARATION {
            continue;
        }
        let Some(ty) = sim.interner().object_type(type_id, rules) else {
            continue;
        };
        let priority = if super::super::model::is_refinery(rules, ty) {
            300
        } else if ty.power > 0 {
            260
        } else if ty.construction_yard || ty.super_weapon.is_some() {
            280
        } else if ty.factory_type().is_some() {
            220
        } else if ty.is_base_defense || ty.wall {
            0
        } else {
            140
        };
        if priority == 0 {
            continue;
        }

        // Select 3..=6 fast units that reach this secondary target.
        let mut reach_cache = BTreeMap::new();
        let mut chosen: Vec<&Own> = Vec::new();
        let mut chosen_value: i64 = 0;
        for &unit in &fast {
            if chosen.len() >= FLANK_WING_MAX_UNITS {
                break;
            }
            if !unit_reaches_cached(sim, profiles, unit, cell, 5, &mut reach_cache) {
                continue;
            }
            let unit_val = force_of(&[unit], profiles).value;
            if !chosen.is_empty() && chosen_value + unit_val > max_budget {
                continue;
            }
            if chosen_value + unit_val > max_budget && chosen.len() >= FLANK_WING_MIN_UNITS {
                break;
            }
            chosen_value += unit_val;
            chosen.push(unit);
            if chosen.len() >= FLANK_WING_MIN_UNITS && chosen_value >= min_budget {
                // Keep up to 5 units if well within budget.
                if chosen.len() >= 5 {
                    break;
                }
            }
        }
        if chosen.len() < FLANK_WING_MIN_UNITS || chosen_value < 1500 {
            continue;
        }
        let rem_count = wave_units.len().saturating_sub(chosen.len());
        let rem_value = wave_value - chosen_value;
        if rem_count < 5 || rem_value < i64::from(tuning.min_attack_value) {
            continue;
        }
        if !front_enemy.is_empty() {
            let mut rem_force = wave_force.clone();
            for &unit in &chosen {
                let Some(profile) = profiles.get(unit.type_id) else {
                    continue;
                };
                if profile.gunner
                    && let Some(&gunner) = unit.cargo.first()
                    && let Some(armed) = profiles.part(Part::Gunner(unit.type_id, gunner))
                {
                    let hp = carried_hp(armed, profile, unit.hp);
                    if hp.clamp(0, armed.hp) > 0 {
                        rem_force.remove(Part::Gunner(unit.type_id, gunner), armed, hp);
                    }
                    continue;
                }
                if unit.hp.clamp(0, profile.hp) > 0 {
                    rem_force.remove(Part::Plain(unit.type_id), profile, unit.hp);
                }
                if profile.open_topped || profile.occupy_fire {
                    for &rider in &unit.cargo {
                        let part = Part::Rider(unit.type_id, rider);
                        if let Some(riding) = profiles.part(part) {
                            let hp = carried_hp(riding, profile, unit.hp);
                            if hp.clamp(0, riding.hp) > 0 {
                                rem_force.remove(part, riding, hp);
                            }
                        }
                    }
                }
            }
            if ratio(&rem_force, &front_enemy, profiles) * i64::from(tuning.retreat_percent)
                < 12_000
            {
                continue;
            }
        }
        let local_def = enemy_near(memory, profiles, cell, tuning.guard_radius, false);
        if local_def.value * 120 > chosen_value * 100 {
            continue;
        }
        let score = priority * 1000 / (500 + local_def.value);
        if best_target
            .as_ref()
            .is_none_or(|(top, top_id, _, _)| score > *top || (score == *top && id < *top_id))
        {
            best_target = Some((score, id, cell, chosen));
        }
    }

    let Some((_, target_id, target_cell, chosen)) = best_target else {
        return Vec::new();
    };
    let Some(from) = centroid(&chosen) else {
        return Vec::new();
    };
    // Pick a wide lateral waypoint swinging away from the main front.
    let via = flank_lateral_via(
        sim,
        memory,
        profiles,
        tuning,
        &chosen,
        from,
        target_cell,
        state.target_cell,
    );

    let goal = via.unwrap_or(target_cell);
    let step = dangers
        .and_then(|grid| army_way(sim, profiles, grid, &chosen, from, goal))
        .and_then(|way| way.next_from(from, tuning.leash))
        .unwrap_or(goal);
    orders.attack_move(state, &chosen, step);
    let ids: Vec<u64> = chosen.iter().map(|u| u.id).collect();
    state.wave.retain(|id| !ids.contains(id));
    log.push(format!(
        "flank wing: {} fast units worth {} split to hit {} at {:?} (via {:?}) while main pushes {:?}",
        chosen.len(),
        force_of(&chosen, profiles).value,
        memory
            .objects
            .get(&target_id)
            .map_or("?", |o| sim.interner().resolve(o.type_id)),
        target_cell,
        via,
        state.target_cell
    ));
    state.hunt = Some(Hunt {
        units: ids.clone(),
        target: target_id,
        cell: target_cell,
        frame,
    });
    ids
}

/// Tests a wide bent flanking route for the main army when `Routes=yes` is
/// active (`MultiTactics=yes`), reviving main-army flanking variety.
#[allow(
    clippy::too_many_arguments,
    reason = "route evaluation inputs, kept explicit"
)]
pub(super) fn maybe_flank_way(
    sim: &Simulation,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    dangers: &Dangers,
    lean: u32,
    group: &[&Own],
    center: (u16, u16),
    target: (u16, u16),
    direct: Way,
) -> Way {
    if !tuning.multi_tactics || lean_pick(lean, 5, 3) == 0 {
        return direct;
    }
    let Some(bend) = flank(sim, memory, profiles, tuning, lean, group, center, target) else {
        return direct;
    };
    let Some(leg1) = army_way(sim, profiles, dangers, group, center, bend) else {
        return direct;
    };
    let Some(leg2) = army_way(sim, profiles, dangers, group, bend, target) else {
        return direct;
    };
    let combined_loss = leg1.lost.saturating_add(leg2.lost);
    let direct_len = isqrt(distance_sq(center, target)).max(1);
    let bent_len = isqrt(distance_sq(center, bend)) + isqrt(distance_sq(bend, target));
    if combined_loss <= direct.lost.saturating_add(150) && bent_len * 100 <= direct_len * 145 {
        let mut turns = leg1.turns;
        if turns.last().copied() != Some(bend) {
            turns.push(bend);
        }
        for turn in leg2.turns {
            if turns.last().copied() != Some(turn) {
                turns.push(turn);
            }
        }
        let mut passes = leg1.passes;
        for threat in leg2.passes {
            if !passes.contains(&threat) {
                passes.push(threat);
            }
        }
        let mut path = leg1.path;
        for cell in leg2.path {
            if path.last().copied() != Some(cell) {
                path.push(cell);
            }
        }
        Way {
            turns,
            lost: combined_loss,
            passes,
            path,
        }
    } else {
        direct
    }
}

/// Deploys Siege Choppers (`IsSimpleDeployer=`, `DeployFire=`) into standoff
/// artillery mode over clear land when enemy buildings/defenses/vehicles are in
/// deployed range, and undeploys them on retreat or once targets clear.
pub(super) fn manage_siege_choppers(
    sim: &Simulation,
    view: &View,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    log: &mut Vec<String>,
) {
    if !tuning.multi_tactics
        || module_claims(
            sim.houses(),
            sim.ext_modules(),
            view.owner,
            vera20k_wasm_ext_abi::DOMAIN_ABILITIES,
        )
    {
        return;
    }
    let frame = view.frame;
    let choppers: Vec<(&Own, &Profile)> = view
        .army()
        .filter(|unit| !unit.docked)
        .filter_map(|unit| {
            let profile = profiles.get(unit.type_id)?;
            (profile.simple_deployer && profile.deployed_range > 0).then_some((unit, profile))
        })
        .collect();
    if choppers.is_empty() {
        return;
    }
    let seen_ground: Vec<&Seen> = view
        .seen
        .iter()
        .filter(|enemy| {
            matches!(
                enemy.kind,
                Kind::Defense | Kind::Building | Kind::Vehicle | Kind::Harvester
            ) && !profiles.get(enemy.type_id).is_some_and(|p| p.flies)
        })
        .collect();
    let seen_fighters: Vec<&Seen> = view.seen.iter().filter(|e| e.kind.fights()).collect();

    for (unit, profile) in choppers {
        if unit.deploy_transitioning {
            // Wait for landing/deploy or undeploy animation to finish; issuing
            // Attack or Move lifts the jumpjet and aborts the transition.
            orders.hold(unit.id);
            continue;
        }
        let range = profile.deployed_range;
        let targets = || {
            seen_ground
                .iter()
                .copied()
                .filter(|enemy| !tuning.next_gen || orders.needs_fire(enemy))
        };
        let has_target_in_range =
            targets().any(|enemy| distance_sq(enemy.cell, unit.cell) <= range * range);
        let enemy_underneath = seen_fighters
            .iter()
            .any(|enemy| distance_sq(enemy.cell, unit.cell) <= 3 * 3);

        if unit.deployed {
            if state.mode == Mode::Retreat {
                orders.toggle_simple_deploy(state, unit);
                continue;
            }
            if has_target_in_range {
                if state
                    .orders
                    .get(&unit.id)
                    .is_some_and(|last| last.kind == SIEGE_IDLE)
                {
                    state.orders.remove(&unit.id);
                }
                // Focus nearest defense or building in artillery range before
                // holding the chopper so advance() does not move it away.
                if let Some(target) = targets()
                    .filter(|e| {
                        matches!(e.kind, Kind::Defense | Kind::Building)
                            && distance_sq(e.cell, unit.cell) <= range * range
                    })
                    .min_by_key(|e| (e.kind != Kind::Defense, distance_sq(e.cell, unit.cell), e.id))
                {
                    orders.attack(state, &[unit], target);
                    if tuning.next_gen {
                        record_siege_damage(sim, profiles, orders, unit, profile, target);
                    }
                }
                orders.hold(unit.id);
            } else {
                let since = match state.orders.get(&unit.id) {
                    Some(last) if last.kind == SIEGE_IDLE => last.frame,
                    _ => {
                        state.orders.insert(
                            unit.id,
                            LastOrder {
                                kind: SIEGE_IDLE,
                                target: unit.id,
                                frame,
                            },
                        );
                        frame
                    }
                };
                if frame.saturating_sub(since) >= SIEGE_IDLE_UNDEPLOY_FRAMES {
                    orders.toggle_simple_deploy(state, unit);
                } else {
                    orders.hold(unit.id);
                }
            }
        } else if state.mode != Mode::Retreat
            && has_target_in_range
            && !enemy_underneath
            && reach_at(sim, MovementZone::Normal, unit.cell).is_some()
            && sim
                .occupancy()
                .get(unit.cell.0, unit.cell.1)
                .is_none_or(|occ| {
                    occ.iter_layer(MovementLayer::Ground)
                        .all(|o| o.entity_id == unit.id)
                })
        {
            if orders.toggle_simple_deploy(state, unit) {
                log.push(format!(
                    "siege deploy: {} {} sets up artillery at {:?}",
                    sim.interner().resolve(unit.type_id),
                    unit.id,
                    unit.cell
                ));
            }
        }
    }
}

fn record_siege_damage(
    sim: &Simulation,
    profiles: &Profiles,
    orders: &mut Orders<'_>,
    unit: &Own,
    profile: &Profile,
    enemy: &Seen,
) {
    if let Some(target) = profiles.get(enemy.type_id) {
        let d = distance_sq(unit.cell, enemy.cell);
        let damage = objective::damage_in_reach(sim, unit, profile, enemy, target, d);
        orders.assign_damage(enemy, damage);
    }
}

/// Orders long-range ground siege units (`siege_range >= 8`, e.g. Prism Tank,
/// V3, Magnetron, deployed Siege Chopper) in `group` to focus enemy defenses or
/// power plants from standoff range during `Mode::Advance`.
///
/// Returns IDs of siege units given an explicit standoff target this think.
pub(super) fn focus_siege_standoff(
    sim: &Simulation,
    view: &View,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    group: &[&Own],
) -> Vec<u64> {
    if !tuning.multi_tactics {
        return Vec::new();
    }
    let siege_units: Vec<(&Own, &Profile)> = group
        .iter()
        .copied()
        .filter_map(|unit| {
            let profile = profiles.get(unit.type_id)?;
            (profile.siege_range >= 8
                && !unit.deploy_transitioning
                && !(profile.flies && !unit.deployed)
                && !(tuning.next_gen && orders.held(unit.id)))
            .then_some((unit, profile))
        })
        .collect();
    if siege_units.is_empty() {
        return Vec::new();
    }
    let seen_buildings: Vec<(&Seen, &Profile)> = view
        .seen
        .iter()
        .filter(|e| !e.invulnerable && e.kind.building())
        .filter_map(|e| Some((e, profiles.get(e.type_id)?)))
        .collect();
    if seen_buildings.is_empty() {
        return Vec::new();
    }
    let mut handled = Vec::new();
    for (unit, profile) in siege_units {
        let reach = profile.siege_range + 2;
        // Prefer defenses & garrisoned bunkers first, then power/primary objective buildings,
        // then any other enemy structure within standoff reach so long-range siege units never
        // fall through to `attack_move` and chase mobile infantry when enemy structures are in range.
        let target = seen_buildings
            .iter()
            .filter(|&&(e, their)| {
                (!tuning.next_gen || orders.needs_fire(e))
                    && distance_sq(e.cell, unit.cell) <= reach * reach
                    && profile.rate_vs(their) > 0
            })
            .min_by_key(|&&(e, their)| {
                let tier = if e.kind == Kind::Defense || !e.cargo.is_empty() {
                    0u8
                } else if Some(e.id) == state.target || their.power > 0 {
                    1u8
                } else {
                    2u8
                };
                (tier, distance_sq(e.cell, unit.cell), e.id)
            })
            .map(|&(e, _)| e);
        if let Some(target) = target {
            orders.attack(state, &[unit], target);
            if tuning.next_gen {
                record_siege_damage(sim, profiles, orders, unit, profile, target);
            }
            orders.hold(unit.id);
            handled.push(unit.id);
        }
    }
    handled
}

/// Sends up to 2 Floating Discs (`DrainWeapon=yes`) to drain enemy Power Plants
/// (blacking out enemy powered defenses during an attack) or Refineries when
/// local anti-air cover is safe.
///
/// Returns IDs committed to drain ops (excluded from `main`).
#[allow(
    clippy::too_many_arguments,
    reason = "commander tactical pass inputs, kept explicit"
)]
pub(super) fn manage_drain_fliers(
    sim: &Simulation,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    dangers: Option<&Dangers>,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    fliers: &[&Own],
    enemy_buildings: &[(u64, (u16, u16), InternedId)],
    raided: bool,
    log: &mut Vec<String>,
) -> Vec<u64> {
    if !tuning.multi_tactics || tuning.turtle || state.mode == Mode::Retreat || raided {
        return Vec::new();
    }
    let drainers: Vec<&Own> = fliers
        .iter()
        .copied()
        .filter(|unit| {
            profiles
                .get(unit.type_id)
                .is_some_and(|p| p.drains_buildings)
        })
        .collect();
    let min_drainers = if state.mode == Mode::Advance { 1 } else { 2 };
    if drainers.len() < min_drainers {
        return Vec::new();
    }

    let enemy_has_powered_defenses = enemy_buildings.iter().any(|&(_, _, type_id)| {
        profiles
            .get(type_id)
            .is_some_and(|p| p.kind == Kind::Defense && p.powered)
    });

    // Build AA index for safe drain checks (mirrors strikes::strike_air).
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

    let squad: Vec<&Own> = drainers.into_iter().take(2).collect();
    let squad_force = force_of(&squad, profiles);
    let mut best: Option<(i64, u64, (u16, u16), InternedId)> = None;
    for &(id, cell, type_id) in enemy_buildings {
        let Some(profile) = profiles.get(type_id) else {
            continue;
        };
        if !profile.drainable {
            continue;
        }
        let base_score = if profile.power > 0 {
            if state.mode == Mode::Advance || enemy_has_powered_defenses {
                400
            } else {
                220
            }
        } else if profile.refinery {
            280
        } else {
            continue;
        };
        let mut cover = Force::default();
        let (x, y) = cell;
        let (top, bottom) = (
            y.saturating_sub(DRAIN_COVER_RADIUS),
            y.saturating_add(DRAIN_COVER_RADIUS),
        );
        for column in x.saturating_sub(DRAIN_COVER_RADIUS)..=x.saturating_add(DRAIN_COVER_RADIUS) {
            for (&aa_cell, defenders) in anti_air_by_cell.range((column, top)..=(column, bottom)) {
                if distance_sq(aa_cell, cell) <= i32::from(DRAIN_COVER_RADIUS).pow(2) {
                    for &(other, p) in defenders {
                        cover.add(other.type_id, p, other.hp);
                    }
                }
            }
        }
        let anti_air = cover.anti_air_vs(&squad_force, profiles);
        let odds = ratio(&squad_force, &cover, profiles);
        if anti_air > 0 && odds * i64::from(tuning.air_percent) < 10_000 {
            continue;
        }
        let dist = i64::from(isqrt(distance_sq(cell, view.base_center)));
        let score = base_score * 100 / (40 + dist);
        if best.is_none_or(|(s, other_id, _, _)| score > s || (score == s && id < other_id)) {
            best = Some((score, id, cell, type_id));
        }
    }

    let Some((_, target_id, target_cell, target_type)) = best else {
        return Vec::new();
    };
    let contact = view.contact(target_id);
    for &disc in &squad {
        if let Some(contact) = contact
            && distance_sq(disc.cell, target_cell) <= 18 * 18
        {
            orders.attack(state, &[disc], contact);
        } else {
            let disc_force = force_of(&[disc], profiles);
            let step = dangers
                .and_then(|grid| {
                    let fire = grid.defense_fire_at(profiles, &disc_force);
                    route::find(sim, grid, &fire, disc_force.hp, None, disc.cell, target_cell, &[])
                })
                .and_then(|way| way.next_from(disc.cell, tuning.leash))
                .unwrap_or(target_cell);
            orders.move_to(state, &[disc], step);
        }
    }
    if view.frame % 600 < super::effective_think_window(sim, tuning) {
        log.push(format!(
            "drain op: {} {} heading to drain {} at {:?}",
            squad.len(),
            sim.interner().resolve(squad[0].type_id),
            sim.interner().resolve(target_type),
            target_cell
        ));
    }
    squad.iter().map(|u| u.id).collect()
}

/// Leads owned Allied Spies (`Agent=`, `Infiltrate=`, `CanDisguise=`):
/// 1. Disguise as any visible enemy infantry (`MakeupKit` has infinite range).
/// 2. Route around visible disguise detectors (`DetectDisguise=`: dogs/sensors).
/// 3. Infiltrate highest-value reachable `Spyable=` enemy building.
#[allow(
    clippy::too_many_arguments,
    reason = "commander tactical pass inputs, kept explicit"
)]
pub(super) fn manage_spies(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    enemy_buildings: &[(u64, (u16, u16), InternedId)],
    log: &mut Vec<String>,
) {
    if !tuning.multi_tactics
        || tuning.turtle
        || module_claims(
            sim.houses(),
            sim.ext_modules(),
            view.owner,
            vera20k_wasm_ext_abi::DOMAIN_ABILITIES,
        )
    {
        return;
    }
    let spies: Vec<&Own> = view
        .own
        .iter()
        .filter(|unit| {
            !unit.in_team
                && !unit.docked
                && profiles.get(unit.type_id).is_some_and(|p| p.spy)
        })
        .collect();
    let frame = view.frame;
    if spies.is_empty() {
        return;
    }
    let detectors: Vec<(u16, u16)> = view
        .seen
        .iter()
        .filter(|enemy| {
            profiles
                .get(enemy.type_id)
                .is_some_and(|p| p.detect_disguise)
        })
        .map(|enemy| enemy.cell)
        .collect();
    let enemy_has_powered_defenses = enemy_buildings.iter().any(|&(_, _, type_id)| {
        profiles
            .get(type_id)
            .is_some_and(|p| p.kind == Kind::Defense && p.powered)
    });

    for spy in spies {
        // Step 1: Must wear an enemy uniform before walking into enemy turrets.
        if !spy.disguised_as_enemy {
            if let Some(enemy_inf) = view
                .seen
                .iter()
                .filter(|enemy| {
                    enemy.kind == Kind::Infantry
                        && !profiles
                            .get(enemy.type_id)
                            .is_some_and(|p| p.detect_disguise || p.spy)
                })
                .min_by_key(|enemy| (distance_sq(enemy.cell, spy.cell), enemy.id))
            {
                orders.attack(state, &[spy], enemy_inf);
                log.push(format!(
                    "spy {}: disguising as {} ({})",
                    spy.id,
                    sim.interner().resolve(enemy_inf.type_id),
                    enemy_inf.id
                ));
            } else if distance_sq(spy.cell, state.rally) > 6 * 6 {
                orders.move_to(state, &[spy], state.rally);
            }
            continue;
        }

        // Step 2: Pick best reachable, unguarded spyable enemy building.
        let mut best: Option<(i64, u64, (u16, u16), InternedId)> = None;
        for &(id, cell, type_id) in enemy_buildings {
            let Some(profile) = profiles.get(type_id) else {
                continue;
            };
            if !profile.spyable || !unit_reaches(sim, profiles, spy, cell, 4) {
                continue;
            }
            if detectors
                .iter()
                .any(|&dog| distance_sq(dog, cell) <= DETECTOR_TARGET_CELLS * DETECTOR_TARGET_CELLS)
            {
                continue;
            }
            let Some(ty) = sim.interner().object_type(type_id, rules) else {
                continue;
            };
            let priority = if profile.power > 0
                && (state.mode == Mode::Advance || enemy_has_powered_defenses)
            {
                500
            } else if rules
                .build_tech_types
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&ty.id))
            {
                440
            } else if rules
                .build_weapons_types
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&ty.id))
            {
                400
            } else if profile.refinery {
                360
            } else if ty.factory_type().is_some() {
                320
            } else if profile.power > 0 {
                280
            } else {
                180
            };
            let dist = i64::from(isqrt(distance_sq(cell, spy.cell)));
            let score = priority * 100 / (30 + dist);
            if best.is_none_or(|(s, other_id, _, _)| score > s || (score == s && id < other_id)) {
                best = Some((score, id, cell, type_id));
            }
        }
        let Some((_, target_id, target_cell, target_type)) = best else {
            if distance_sq(spy.cell, state.rally) > 6 * 6 {
                orders.move_to(state, &[spy], state.rally);
            }
            continue;
        };

        // Step 3: Route around visible detectors (dogs / psychic sensors) en route.
        if let Some(&dog) = detectors.iter().find(|&&dog| {
            distance_sq(dog, spy.cell) <= DETECTOR_AVOID_CELLS * DETECTOR_AVOID_CELLS
                || distance_to_way_sq(dog, spy.cell, target_cell)
                    <= DETECTOR_AVOID_CELLS * DETECTOR_AVOID_CELLS
        }) {
            let dodge = sideways(spy.cell, dog, target_cell, 10);
            let alt_dodge = sideways(spy.cell, target_cell, dog, 10);
            let safe = reach_of(sim, profiles, spy)
                .and_then(|r| {
                    reach_cell(sim, r, dodge, 4).or_else(|| reach_cell(sim, r, alt_dodge, 4))
                })
                .unwrap_or(state.rally);
            if safe != spy.cell {
                orders.move_to(state, &[spy], safe);
            }
            continue;
        }

        orders.capture(state, spy, target_id);
        if frame % 600 < super::effective_think_window(sim, tuning) {
            let _ = memory;
            log.push(format!(
                "spy {}: infiltrating {} at {:?}",
                spy.id,
                sim.interner().resolve(target_type),
                target_cell
            ));
        }
    }
}

/// Orders `C4=yes` commandos (Tanya, Navy SEAL) to plant C4 on adjacent
/// high-value `CanC4=yes` enemy buildings during an attack or flank.
pub(super) fn manage_c4(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    units: &[&Own],
    log: &mut Vec<String>,
) {
    if !tuning.multi_tactics
        || tuning.turtle
        || state.mode != Mode::Advance
        || module_claims(
            sim.houses(),
            sim.ext_modules(),
            view.owner,
            vera20k_wasm_ext_abi::DOMAIN_ABILITIES,
        )
    {
        return;
    }
    let commandos: Vec<(&Own, &Profile)> = units
        .iter()
        .copied()
        .filter(|unit| !unit.docked)
        .filter_map(|unit| {
            let profile = profiles.get(unit.type_id)?;
            profile.c4.then_some((unit, profile))
        })
        .collect();
    if commandos.is_empty() {
        return;
    }
    let seen_c4_buildings: Vec<&Seen> = view
        .seen
        .iter()
        .filter(|e| e.kind.building() && profiles.get(e.type_id).is_some_and(|p| p.can_c4))
        .collect();
    if seen_c4_buildings.is_empty() {
        return;
    }
    let seen_fighters: Vec<&Seen> = view.seen.iter().filter(|e| e.kind.fights()).collect();
    for (unit, profile) in commandos {
        let immediate_threat = seen_fighters.iter().any(|enemy| {
            distance_sq(enemy.cell, unit.cell) <= 4 * 4
                && profiles
                    .get(enemy.type_id)
                    .is_some_and(|their| their.rate_vs(profile) > 0)
        });
        if immediate_threat {
            continue;
        }
        let target = seen_c4_buildings
            .iter()
            .copied()
            .filter(|enemy| {
                distance_sq(enemy.cell, unit.cell) <= 9 * 9
                    && unit_reaches(sim, profiles, unit, enemy.cell, 4)
            })
            .max_by_key(|enemy| {
                (
                    building_worth(sim, rules, enemy.type_id)
                        * 100
                        / (10 + i64::from(isqrt(distance_sq(enemy.cell, unit.cell)))),
                    std::cmp::Reverse(enemy.id),
                )
            });
        if let Some(target) = target
            && orders.plant_c4(state, unit, target.id)
        {
            log.push(format!(
                "c4 op: {} {} plants charge on {} at {:?}",
                sim.interner().resolve(unit.type_id),
                unit.id,
                sim.interner().resolve(target.type_id),
                target.cell
            ));
        }
    }
}

/// Checks whether a candidate 3x3 cell box contains any own or allied infantry
/// or organic non-building unit that Iron Curtain or Chronosphere would kill.
pub(super) fn friendly_infantry_in_3x3(
    view: &View,
    profiles: &Profiles,
    center: (u16, u16),
) -> bool {
    let cx = i32::from(center.0);
    let cy = i32::from(center.1);
    let own_hit = view.own.iter().any(|unit| {
        (unit.category == EntityCategory::Infantry
            || matches!(unit.kind, Kind::Infantry | Kind::Engineer)
            || (!unit.kind.building()
                && profiles.get(unit.type_id).is_some_and(|p| p.organic)))
            && (i32::from(unit.cell.0) - cx).abs() <= 1
            && (i32::from(unit.cell.1) - cy).abs() <= 1
    });
    if own_hit {
        return true;
    }
    view.allies.iter().any(|ally| {
        (ally.category == EntityCategory::Infantry
            || (ally.category != EntityCategory::Structure
                && profiles.get(ally.type_id).is_some_and(|p| p.organic)))
            && (i32::from(ally.cell.0) - cx).abs() <= 1
            && (i32::from(ally.cell.1) - cy).abs() <= 1
    })
}

/// Frames infantry sent into a carrier has to get in.
pub(super) const BOARD_FRAMES: u32 = 900;
/// How far from a carrier, in cells, stands the infantry it takes in: at
/// home, and out with an attack, where the two must be near each other.
const BOARD_CELLS: i32 = 30;
const BOARD_NEAR: i32 = 6;
/// The least a passenger adds to the army's edge over the enemy, in
/// thousandths of that edge.
const BOARD_GAIN: i128 = 1;
/// Frames a carrier waits at home, once, for the infantry it fires with,
/// before it goes out without; and how near the rally point it waits, in
/// cells.
pub(in crate::sim::vera_commander) const CREW_WAIT_FRAMES: u32 = 1800;
/// Frames an engineer sent on its way to a building keeps to that job
/// since its last turn, before infantry boarding may take it.
const ENGINEER_TRIP_FRAMES: u32 = 900;
const CREW_RALLY_CELLS: i32 = 6;

/// Credits of vehicles one repairer looks after, and the most repairers the
/// army keeps.
const REPAIR_VALUE: i64 = 5000;
const REPAIRERS_MOST: i64 = 3;
/// A vehicle below this percent of its health gets mended; how far a
/// repairer goes to one, in cells; and how far from a known enemy unit that
/// vehicle must stand.
const REPAIR_BELOW: i64 = 85;
const REPAIR_CELLS: i32 = 16;
const REPAIR_SAFE: i32 = 6;
/// Cells a repairer keeps behind the middle of the vehicles it follows.
const REPAIR_BEHIND: i32 = 3;

/// The seats left in `carrier` for passengers that fire from it: its
/// gunner's while it has none, else what an `OpenTopped=` one holds less
/// its passengers and the infantry on its way in.
fn seats_left(profile: &Profile, carrier: &Own, state: &ArmyState) -> i32 {
    let coming = state
        .boarding
        .values()
        .filter(|&&(to, _)| to == carrier.id)
        .count() as i32;
    if profile.gunner {
        i32::from(carrier.passengers == 0 && coming == 0)
    } else if profile.open_topped {
        (profile.passengers - carrier.passengers as i32 - coming).max(0)
    } else {
        0
    }
}

/// The seats free in the army's carriers at home, by carrier type: each
/// `Gunner=` carrier with its gunner's seat empty, and each seat to fire
/// from in `OpenTopped=` ones; the carriers kept for repairers left out.
pub(crate) fn free_seats(
    view: &View,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &ArmyState,
) -> (Vec<InternedId>, Vec<InternedId>) {
    let mut kept = repair_need(view, profiles, tuning, state).map_or(0, |need| need.more);
    let out_ids: HashSet<u64> = if state.mode == Mode::Advance {
        state.wave.iter().chain(state.relief.iter()).copied().collect()
    } else {
        HashSet::new()
    };
    let mut gunners = Vec::new();
    let mut riders = Vec::new();
    for unit in view.army().filter(|unit| !out_ids.contains(&unit.id)) {
        let Some(profile) = profiles.get(unit.type_id) else {
            continue;
        };
        let left = seats_left(profile, unit, state);
        if profile.gunner && left > 0 {
            if kept > 0
                && profiles
                    .repair_kit()
                    .is_some_and(|(carrier, _, _)| carrier == unit.type_id)
            {
                kept -= 1;
                continue;
            }
            gunners.push(unit.type_id);
        } else if profile.open_topped {
            riders.extend(std::iter::repeat_n(unit.type_id, left.max(0) as usize));
        }
    }
    (gunners, riders)
}

/// The repairers the army wants (`FillCarriers=`): `Gunner=` carriers with
/// the gunner that makes them mend vehicles (an IFV with an engineer), one
/// for each `REPAIR_VALUE` credits of vehicles they mend, at most
/// `REPAIRERS_MOST`.
pub(crate) struct RepairNeed {
    pub carrier: InternedId,
    /// How many more than it has and has on the way.
    pub more: i64,
}

pub(crate) fn repair_need(
    view: &View,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &ArmyState,
) -> Option<RepairNeed> {
    if !tuning.fill_carriers {
        return None;
    }
    let (carrier, _, kit) = profiles.repair_kit()?;
    let mut value: i64 = 0;
    let mut have: i64 = 0;
    for unit in view.army() {
        let Some(profile) = fighting_profile(profiles, unit) else {
            continue;
        };
        if profile.repairs() {
            have += 1;
        } else if unit.kind == Kind::Vehicle && kit.repair[profile.armor] > 0 {
            value += i64::from(profile.cost);
        }
    }
    have += state
        .boarding
        .iter()
        .filter(|&(id, &(to, _))| {
            let type_of = |id: u64| {
                view.own
                    .iter()
                    .find(|unit| unit.id == id)
                    .map(|unit| unit.type_id)
            };
            type_of(*id).is_some_and(|gunner| profiles.repairs_in(carrier, gunner))
                && type_of(to) == Some(carrier)
        })
        .count() as i64;
    let wanted = (value / REPAIR_VALUE).min(REPAIRERS_MOST);
    Some(RepairNeed {
        carrier,
        more: (wanted - have).max(0),
    })
}

/// `army` with `unit` aboard `carrier`, as its gunner or firing out of it;
/// false where it does neither.
fn board(army: &mut Force, profiles: &Profiles, unit: &Own, carrier: &Own) -> bool {
    let (Some(walking), Some(carrying)) =
        (profiles.get(unit.type_id), profiles.get(carrier.type_id))
    else {
        return false;
    };
    if walking.size > carrying.size_limit.max(1) {
        return false;
    }
    if carrying.gunner {
        let gunner = Part::Gunner(carrier.type_id, unit.type_id);
        let Some(armed) = profiles.part(gunner) else {
            return false;
        };
        army.remove(Part::Plain(unit.type_id), walking, unit.hp);
        army.remove(Part::Plain(carrier.type_id), carrying, carrier.hp);
        army.add_part(gunner, armed, carried_hp(armed, carrying, carrier.hp), 100);
        true
    } else if carrying.open_topped {
        let rider = Part::Rider(carrier.type_id, unit.type_id);
        let Some(riding) = profiles.part(rider) else {
            return false;
        };
        army.remove(Part::Plain(unit.type_id), walking, unit.hp);
        army.add_part(rider, riding, carried_hp(riding, carrying, carrier.hp), 100);
        true
    } else {
        false
    }
}

/// Infantry boards the carriers it fires from (`FillCarriers=`).
#[allow(
    clippy::too_many_arguments,
    reason = "the think's inputs, kept explicit"
)]
pub(super) fn fill_carriers(
    sim: &Simulation,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    free: &[&Own],
    army_force: &Force,
    barracks: bool,
    log: &mut Vec<String>,
) -> Vec<u64> {
    let frame = view.frame;
    if !tuning.fill_carriers {
        state.boarding.clear();
        state.failed_boarding.clear();
        state.crew_wait.clear();
        return Vec::new();
    }
    let is_dynamic_ai = sim.trainer_is_dynamic_ai_house(view.owner);
    let board_timeout = if is_dynamic_ai { 240 } else { BOARD_FRAMES };
    const FAILED_BOARD_COOLDOWN_FRAMES: u32 = 1800;
    state
        .failed_boarding
        .retain(|_, &mut failed_at| frame.saturating_sub(failed_at) < FAILED_BOARD_COOLDOWN_FRAMES);
    let engineers: Vec<&Own> = view
        .own
        .iter()
        .filter(|unit| unit.kind == Kind::Engineer && !unit.in_team && !unit.docked)
        .filter(|unit| {
            state.boarding.contains_key(&unit.id)
                || (!state.hut_trips.contains_key(&unit.id)
                    && state.orders.get(&unit.id).is_none_or(|last| {
                        !(last.kind == CAPTURE
                            && frame.saturating_sub(last.frame) < ENGINEER_TRIP_FRAMES)
                    }))
        })
        .collect();
    let pool: Vec<&Own> = free
        .iter()
        .copied()
        .chain(engineers.iter().copied())
        .collect();
    let pool_by_id: HashMap<u64, &Own> = pool.iter().copied().map(|u| (u.id, u)).collect();
    let find = |id: u64| pool_by_id.get(&id).copied();
    let out_attack_ids: HashSet<u64> = if state.mode == Mode::Advance {
        state.wave.iter().chain(state.relief.iter()).copied().collect()
    } else {
        HashSet::new()
    };
    let reach_for = |carrier: &Own, unit: &Own| -> i32 {
        if !out_attack_ids.contains(&carrier.id) && !out_attack_ids.contains(&unit.id) {
            BOARD_CELLS
        } else {
            BOARD_NEAR
        }
    };
    let boarding = std::mem::take(&mut state.boarding);
    let mut kept_boarding = std::collections::BTreeMap::new();
    for (id, (to, since)) in boarding {
        let timed_out = frame.saturating_sub(since) >= board_timeout;
        if timed_out {
            if find(id).is_some() && find(to).is_some() {
                state.failed_boarding.insert((id, to), frame);
            }
            continue;
        }
        if !orders.held(id)
            && find(id).zip(find(to)).is_some_and(|(unit, carrier)| {
                let reach = 2 * reach_for(carrier, unit);
                distance_sq(unit.cell, carrier.cell) <= reach * reach
            })
        {
            kept_boarding.insert(id, (to, since));
        }
    }
    state.boarding = kept_boarding;

    let mut kept_set: HashSet<u64> = HashSet::new();
    if let Some(need) = repair_need(view, profiles, tuning, state)
        && need.more > 0
    {
        let mut empty: Vec<&Own> = free
            .iter()
            .copied()
            .filter(|unit| unit.type_id == need.carrier && !unit.docked)
            .filter(|unit| {
                profiles
                    .get(unit.type_id)
                    .is_some_and(|p| seats_left(p, unit, state) > 0)
            })
            .collect();
        empty.sort_by_key(|unit| (distance_sq(unit.cell, view.base_center), unit.id));
        let mut idle: Vec<&Own> = engineers
            .iter()
            .copied()
            .filter(|unit| {
                profiles.repairs_in(need.carrier, unit.type_id)
                    && !state.boarding.contains_key(&unit.id)
            })
            .collect();
        for carrier in empty
            .into_iter()
            .take(usize::try_from(need.more).unwrap_or(0))
        {
            let mut reach_cache = BTreeMap::new();
            let nearest = idle
                .iter()
                .enumerate()
                .filter(|(_, unit)| {
                    !state.failed_boarding.contains_key(&(unit.id, carrier.id)) && {
                        let reach = reach_for(carrier, unit);
                        distance_sq(unit.cell, carrier.cell) <= reach * reach
                            && unit_reaches_cached(
                                sim,
                                profiles,
                                unit,
                                carrier.cell,
                                2,
                                &mut reach_cache,
                            )
                    }
                })
                .min_by_key(|(_, unit)| (distance_sq(unit.cell, carrier.cell), unit.id))
                .map(|(index, _)| index);
            if let Some(index) = nearest {
                let engineer = idle.remove(index);
                state.boarding.insert(engineer.id, (carrier.id, frame));
                log.push(format!(
                    "{} {} boards {} {} at {:?} to mend vehicles",
                    sim.interner().resolve(engineer.type_id),
                    engineer.id,
                    sim.interner().resolve(carrier.type_id),
                    carrier.id,
                    carrier.cell
                ));
            } else {
                kept_set.insert(carrier.id);
            }
        }
    }

    let carriers: Vec<(&Own, &Profile)> = free
        .iter()
        .copied()
        .filter(|unit| !unit.docked && !kept_set.contains(&unit.id))
        .filter_map(|unit| Some((unit, profiles.get(unit.type_id)?)))
        .filter(|&(unit, profile)| seats_left(profile, unit, state) > 0)
        .collect();
    if !carriers.is_empty() {
        let enemy = super::super::production::planning_enemy(memory, profiles, tuning, sim).whole;
        let mut crew: Vec<&Own> = free
            .iter()
            .copied()
            .filter(|unit| {
                unit.kind == Kind::Infantry
                    && !unit.deployed
                    && !unit.docked
                    && !orders.held(unit.id)
                    && !state.boarding.contains_key(&unit.id)
            })
            .collect();
        let mut army = army_force.clone();
        for (&id, &(to, _)) in &state.boarding {
            if let (Some(unit), Some(carrier)) = (find(id), find(to)) {
                board(&mut army, profiles, unit, carrier);
            }
        }
        let mut current = edge(&army, &enemy, profiles);
        // Memoize marginal edge gain by `(carrier.type_id, carrier.hp, carrier_has_cargo, unit.type_id, unit.hp)`
        // while `army` is unchanged, so dozens of identical open-top transports
        // never repeat identical `army.clone() + edge()` evaluations.
        const MAX_BOARDINGS_PER_THINK: usize = 16;
        let mut boardings_assigned: usize = 0;
        let mut gain_cache: BTreeMap<(InternedId, i32, bool, InternedId, i32), Option<i128>> =
            BTreeMap::new();
        'carrier_loop: for &(carrier, profile) in &carriers {
            let mut left = seats_left(profile, carrier, state);
            let mut reach_cache = BTreeMap::new();
            while left > 0 && !enemy.is_empty() {
                if boardings_assigned >= MAX_BOARDINGS_PER_THINK {
                    break 'carrier_loop;
                }
                let mut near: Vec<(usize, &Own)> = crew
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|(_, unit)| {
                        !state.failed_boarding.contains_key(&(unit.id, carrier.id)) && {
                            let reach = reach_for(carrier, unit);
                            distance_sq(unit.cell, carrier.cell) <= reach * reach
                        }
                    })
                    .collect();
                near.sort_by_key(|(_, unit)| (distance_sq(unit.cell, carrier.cell), unit.id));
                let mut tried: Vec<(InternedId, i32)> = Vec::new();
                let mut best: Option<(i128, usize)> = None;
                let carrier_has_cargo = !carrier.cargo.is_empty();
                for (index, unit) in near {
                    if !unit_reaches_cached(
                        sim,
                        profiles,
                        unit,
                        carrier.cell,
                        2,
                        &mut reach_cache,
                    ) {
                        continue;
                    }
                    let tried_key = (unit.type_id, unit.hp);
                    if tried.contains(&tried_key) {
                        continue;
                    }
                    tried.push(tried_key);
                    let cache_key = (
                        carrier.type_id,
                        carrier.hp,
                        carrier_has_cargo,
                        unit.type_id,
                        unit.hp,
                    );
                    let gain_opt = *gain_cache.entry(cache_key).or_insert_with(|| {
                        let mut with = army.clone();
                        if !board(&mut with, profiles, unit, carrier) {
                            return None;
                        }
                        let gain = edge(&with, &enemy, profiles) - current;
                        (gain * 1000 > current.max(1) * BOARD_GAIN).then_some(gain)
                    });
                    let Some(gain) = gain_opt else {
                        continue;
                    };
                    if best.is_some_and(|(top, _)| gain <= top) {
                        continue;
                    }
                    best = Some((gain, index));
                }
                let Some((_, index)) = best else {
                    break;
                };
                let unit = crew.remove(index);
                let before = current;
                let _ = board(&mut army, profiles, unit, carrier);
                current = edge(&army, &enemy, profiles);
                gain_cache.clear();
                state.boarding.insert(unit.id, (carrier.id, frame));
                boardings_assigned += 1;
                log.push(format!(
                    "{} {} boards {} {} at {:?}: edge {} -> {} against {}",
                    sim.interner().resolve(unit.type_id),
                    unit.id,
                    sim.interner().resolve(carrier.type_id),
                    carrier.id,
                    carrier.cell,
                    before / 1000,
                    current / 1000,
                    super::super::mix(sim, &enemy, 4)
                ));
                left -= 1;
            }
        }
    }
    let mut crewing = Vec::new();
    let mut crewing_set: HashSet<u64> = HashSet::new();
    let boarding: Vec<(u64, u64, u32)> = state
        .boarding
        .iter()
        .map(|(&id, &(to, since))| (id, to, since))
        .collect();
    for (id, to, since) in boarding {
        if let (Some(unit), Some(carrier)) = (find(id), find(to)) {
            if since == frame || unit.mission != Some(MissionType::Enter) {
                orders.enter(state, &[unit], to);
            }
            if since == frame && !orders.held(to) {
                orders.move_to(state, &[carrier], carrier.cell);
                orders.hold(to);
            }
            if crewing_set.insert(id) {
                crewing.push(id);
            }
            if !out_attack_ids.contains(&carrier.id) && crewing_set.insert(to) {
                crewing.push(to);
            }
        }
    }
    let own_ids: HashSet<u64> = view.own.iter().map(|unit| unit.id).collect();
    state.crew_wait.retain(|id, _| own_ids.contains(id));
    if barracks && !is_dynamic_ai {
        for &carrier in free {
            if carrier.docked
                || crewing_set.contains(&carrier.id)
                || out_attack_ids.contains(&carrier.id)
            {
                continue;
            }
            let Some(profile) = profiles.get(carrier.type_id) else {
                continue;
            };
            if seats_left(profile, carrier, state) <= 0 {
                continue;
            }
            let since = *state.crew_wait.entry(carrier.id).or_insert_with(|| {
                log.push(format!(
                    "{} {} waits at {:?} for its crew",
                    sim.interner().resolve(carrier.type_id),
                    carrier.id,
                    state.rally
                ));
                frame
            });
            if frame.saturating_sub(since) >= CREW_WAIT_FRAMES {
                continue;
            }
            if distance_sq(carrier.cell, state.rally) > CREW_RALLY_CELLS * CREW_RALLY_CELLS {
                orders.move_to(state, &[carrier], state.rally);
            }
            crewing.push(carrier.id);
        }
    }
    crewing
}

/// Repairers (an IFV with an engineer: [`Profile::repairs`]) keep with the
/// vehicles instead of fighting.
#[allow(
    clippy::too_many_arguments,
    reason = "the think's inputs, kept explicit"
)]
pub(super) fn repair_vehicles(
    sim: &Simulation,
    view: &View,
    profiles: &Profiles,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    units: &[&Own],
    main: &[&Own],
    log: &mut Vec<String>,
) -> Vec<u64> {
    let repairers: Vec<(&Own, &Profile)> = units
        .iter()
        .copied()
        .filter_map(|unit| {
            Some((
                unit,
                fighting_profile(profiles, unit).filter(|p| p.repairs())?,
            ))
        })
        .collect();
    if repairers.is_empty() {
        return Vec::new();
    }
    let repairer_ids: HashSet<u64> = repairers.iter().map(|(r, _)| r.id).collect();
    let vehicles: Vec<&Own> = units
        .iter()
        .copied()
        .filter(|unit| unit.kind == Kind::Vehicle && !repairer_ids.contains(&unit.id))
        .collect();
    let mut front: Vec<&Own> = main
        .iter()
        .copied()
        .filter(|unit| unit.kind == Kind::Vehicle && !repairer_ids.contains(&unit.id))
        .collect();
    if state.mode == Mode::Advance {
        let wave_ids: HashSet<u64> = state.wave.iter().copied().collect();
        if front.iter().any(|unit| wave_ids.contains(&unit.id)) {
            front.retain(|unit| wave_ids.contains(&unit.id));
        }
    }
    let middle = centroid(&front).or_else(|| centroid(&vehicles));
    let behind = middle.map(|cell| toward(cell, state.rally, REPAIR_BEHIND));
    let safe = |cell: (u16, u16)| {
        !view.seen.iter().any(|enemy| {
            enemy.kind.fights() && distance_sq(enemy.cell, cell) <= REPAIR_SAFE * REPAIR_SAFE
        })
    };
    let mut mended: HashSet<u64> = HashSet::new();
    for (repairer, kit) in &repairers {
        let hurt = vehicles
            .iter()
            .copied()
            .filter(|unit| !mended.contains(&unit.id))
            .filter(|unit| distance_sq(unit.cell, repairer.cell) <= REPAIR_CELLS * REPAIR_CELLS)
            .filter_map(|unit| {
                let profile = profiles.get(unit.type_id)?;
                let missing = i64::from(profile.hp - unit.hp.clamp(0, profile.hp));
                (kit.repair[profile.armor] > 0
                    && i64::from(unit.hp) * 100 < i64::from(profile.hp) * REPAIR_BELOW
                    && safe(unit.cell))
                .then(|| {
                    (
                        missing * i64::from(profile.cost) / i64::from(profile.hp.max(1)),
                        unit,
                    )
                })
            })
            .max_by_key(|&(worth, unit)| {
                (
                    worth,
                    std::cmp::Reverse(distance_sq(unit.cell, repairer.cell)),
                    unit.id,
                )
            });
        if let Some((_, vehicle)) = hurt {
            mended.insert(vehicle.id);
            if state
                .orders
                .get(&repairer.id)
                .is_none_or(|last| last.target != vehicle.id)
            {
                log.push(format!(
                    "{} {} mends {} {} at {:?} ({} of {})",
                    sim.interner().resolve(repairer.type_id),
                    repairer.id,
                    sim.interner().resolve(vehicle.type_id),
                    vehicle.id,
                    vehicle.cell,
                    vehicle.hp,
                    profiles.get(vehicle.type_id).map_or(0, |p| p.hp)
                ));
            }
            orders.issue_attack(state, &[*repairer], vehicle.id);
        } else if let Some(spot) = behind
            && distance_sq(repairer.cell, spot) > 9
        {
            orders.move_to(state, &[*repairer], spot);
        }
    }
    repairers.iter().map(|(repairer, _)| repairer.id).collect()
}

/// Infantry that fights better deployed deploys where an enemy its deployed
/// weapon hurts more is in reach.
pub(super) fn deploy_infantry(
    sim: &Simulation,
    view: &View,
    profiles: &Profiles,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    log: &mut Vec<String>,
) {
    if state.mode == Mode::Retreat {
        return;
    }
    let mut deploying: BTreeMap<InternedId, usize> = BTreeMap::new();
    let mut place = None;
    let scout = state.scout;
    let drop_boarding: HashSet<u64> = state
        .drops
        .iter()
        .filter(|drop| matches!(drop.leg, Leg::Boarding | Leg::Ready))
        .flat_map(|drop| drop.passengers.iter().copied())
        .collect();
    let deployable: Vec<(&Own, &Profile)> = view
        .own
        .iter()
        .filter(|unit| {
            unit.kind == Kind::Infantry
                && !unit.in_team
                && !unit.docked
                && Some(unit.id) != scout
                && !state.boarding.contains_key(&unit.id)
                && !drop_boarding.contains(&unit.id)
        })
        .filter_map(|unit| {
            let profile = profiles.get(unit.type_id).filter(|p| p.deploys)?;
            Some((unit, profile))
        })
        .collect();
    if deployable.is_empty() {
        return;
    }
    let waiting: Vec<&Own> = if state.crew_wait.is_empty() {
        Vec::new()
    } else {
        view.own
            .iter()
            .filter(|unit| {
                state
                    .crew_wait
                    .get(&unit.id)
                    .is_some_and(|&since| view.frame.saturating_sub(since) < CREW_WAIT_FRAMES)
                    && profiles
                        .get(unit.type_id)
                        .is_some_and(|profile| seats_left(profile, unit, state) > 0)
            })
            .collect()
    };
    let mut seen_buckets: BTreeMap<(u16, u16), Vec<&Seen>> = BTreeMap::new();
    for enemy in &view.seen {
        if enemy.kind.fights() || enemy.kind == Kind::Defense || enemy.kind == Kind::Building {
            seen_buckets
                .entry((enemy.cell.0 / 8, enemy.cell.1 / 8))
                .or_default()
                .push(enemy);
        }
    }
    if seen_buckets.is_empty() {
        return;
    }
    for (unit, profile) in deployable {
        if !unit.deployed
            && waiting.iter().any(|carrier| {
                distance_sq(carrier.cell, unit.cell) <= BOARD_CELLS * BOARD_CELLS
                    && profiles
                        .part(Part::Gunner(carrier.type_id, unit.type_id))
                        .or_else(|| profiles.part(Part::Rider(carrier.type_id, unit.type_id)))
                        .is_some()
            })
        {
            continue;
        }
        let reach = profile.deployed_range + 1;
        let is_raider = state.raiders.contains_key(&unit.id);
        let bx = i32::from(unit.cell.0 / 8);
        let by = i32::from(unit.cell.1 / 8);
        let pad = (reach + 7) / 8;
        let mut in_reach = false;
        'bucket_scan: for dy in -pad..=pad {
            let ny = by + dy;
            if ny < 0 {
                continue;
            }
            for dx in -pad..=pad {
                let nx = bx + dx;
                if nx < 0 {
                    continue;
                }
                if let Some(bucket) = seen_buckets.get(&(nx as u16, ny as u16)) {
                    for &enemy in bucket {
                        let r = if enemy.kind == Kind::Building {
                            profile.deployed_range
                        } else {
                            reach
                        };
                        if (enemy.kind.fights()
                            || enemy.kind == Kind::Defense
                            || (is_raider && enemy.kind == Kind::Building))
                            && distance_sq(enemy.cell, unit.cell) <= r * r
                            && !deck_between(
                                sim,
                                (unit.cell, unit.on_bridge),
                                (enemy.cell, enemy.on_bridge),
                            )
                            && profiles
                                .get(enemy.type_id)
                                .is_some_and(|their| profile.deploy_gain(their) > 0)
                        {
                            in_reach = true;
                            break 'bucket_scan;
                        }
                    }
                }
            }
        }
        if !in_reach {
            continue;
        }
        orders.hold(unit.id);
        if !unit.deployed {
            orders.deploy(state, unit);
            *deploying.entry(unit.type_id).or_default() += 1;
            place.get_or_insert(unit.cell);
        }
    }
    if let Some(place) = place {
        let mix: Vec<String> = deploying
            .iter()
            .map(|(type_id, count)| format!("{}x{}", count, sim.interner().resolve(*type_id)))
            .collect();
        log.push(format!(
            "deploys {} near {:?}: enemies its deployed weapons hurt more are in reach",
            mix.join(","),
            place
        ));
    }
}
