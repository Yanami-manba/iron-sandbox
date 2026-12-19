//! Commander-driven tactical superweapons for Brutal VERA AI (`MultiTactics=yes`).
//!
//! Retail `AI_TryFireSW` skips Iron Curtain and Chronosphere because original
//! AI fired them through team scripts, which Brutal VERA AI disables. This
//! module uses the exact player `Command::LaunchSuperWeapon` path for:
//! - **Iron Curtain**: shields advancing armored spearheads (never hitting any
//!   3x3 box containing friendly infantry) or saves a threatened key building.
//! - **Chronosphere**: sinks visible clusters of enemy heavy armor into deep
//!   water, or warps a friendly armored strike group behind enemy lines onto a
//!   passable 3x3 landing zone (never hitting friendly infantry).

use super::tactics::friendly_infantry_in_3x3;
use super::*;
use crate::map::entities::EntityCategory;
use crate::rules::superweapon_type::SuperWeaponKind;

/// Minimum vehicle cluster worth before launching Chronosphere.
const MIN_CLUSTER_VALUE: i64 = 2400;
/// Minimum friendly vehicle cluster worth before launching Iron Curtain (covers 2 MBTs at $700+ or 1 heavy/epic vehicle).
const MIN_IC_CLUSTER_VALUE: i64 = 1400;
/// Minimum friendly vehicles in a Chronosphere backdoor drop.
const MIN_CHRONO_DROP_UNITS: usize = 3;
/// Minimum friendly vehicles in an Iron Curtain armored push (unless a single heavy/epic unit worth >= 1750 is under fire).
const MIN_IC_PUSH_UNITS: usize = 2;
/// Minimum squared distance (8 cells) between Chronosphere source and backdoor landing so it never warps in-place.
const MIN_CHRONO_LANDING_DIST_SQ: i32 = 8 * 8;
/// Minimum squared distance (6 cells) between enemy armor cluster and deep-water sink cell.
const MIN_CHRONO_WATER_DIST_SQ: i32 = 6 * 6;

/// Runs Iron Curtain and Chronosphere tactics.
///
/// Returns unit IDs newly warped into `state.raiders` on this think (excluded
/// from `main` immediately; `transports::air_drops` leads `state.raiders` on
/// subsequent thinks).
#[allow(
    clippy::too_many_arguments,
    reason = "commander superweapon pass inputs, kept explicit"
)]
pub(super) fn manage_superweapons(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    main: &[&Own],
    enemy_buildings: &[(u64, (u16, u16), InternedId)],
    log: &mut Vec<String>,
) -> Vec<u64> {
    if !tuning.multi_tactics
        || tuning.turtle
        || !crate::sim::vera_commander::superweapons_allowed(sim, view.owner)
        || module_claims(
            sim.houses(),
            sim.ext_modules(),
            view.owner,
            vera20k_wasm_ext_abi::DOMAIN_SUPER_WEAPONS,
        )
    {
        return Vec::new();
    }

    let disable_chrono = active_doctrine_preset(sim, rules, view.owner)
        .is_some_and(|preset| preset.ext.disable_default_offensive_chrono);
    manage_superweapons_inner(
        sim,
        rules,
        view,
        memory,
        profiles,
        tuning,
        state,
        orders,
        main,
        enemy_buildings,
        disable_chrono,
        log,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "commander superweapon pass inputs, kept explicit"
)]
pub(in crate::sim::vera_commander) fn manage_superweapons_inner(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    main: &[&Own],
    enemy_buildings: &[(u64, (u16, u16), InternedId)],
    disable_default_offensive_chrono: bool,
    log: &mut Vec<String>,
) -> Vec<u64> {
    let ic_center = try_iron_curtain(sim, rules, view, profiles, state, orders, main, log);
    if disable_default_offensive_chrono {
        return Vec::new();
    }
    let filtered_main: Vec<&Own>;
    let chrono_main: &[&Own] = if let Some((ic_x, ic_y)) = ic_center {
        let (ic_x, ic_y) = (i32::from(ic_x), i32::from(ic_y));
        filtered_main = main
            .iter()
            .copied()
            .filter(|u| {
                (i32::from(u.cell.0) - ic_x).abs() > 1 || (i32::from(u.cell.1) - ic_y).abs() > 1
            })
            .collect();
        &filtered_main
    } else {
        main
    };
    try_chronosphere(
        sim,
        rules,
        view,
        memory,
        profiles,
        tuning,
        state,
        orders,
        chrono_main,
        ic_center,
        enemy_buildings,
        log,
    )
}

/// Finds a ready, launchable superweapon of `kind` owned by `view.owner`.
fn find_ready_super<'a>(
    sim: &Simulation,
    rules: &'a RuleSet,
    owner: InternedId,
    kind: SuperWeaponKind,
) -> Option<(
    InternedId,
    &'a crate::rules::superweapon_type::SuperWeaponType,
)> {
    use crate::rules::superweapon_targeting::HouseMask;
    let house_supers = sim.super_weapons().get(&owner)?;
    let ares = rules.ares_form();
    let available_credits = crate::sim::credit_income::available_money(sim.houses(), owner);
    for name in &rules.super_weapon_order {
        let Some(sw) = rules.super_weapon(name) else {
            continue;
        };
        let kind_matches = sw.kind == kind
            || (kind == SuperWeaponKind::IronCurtain && sw.kind == SuperWeaponKind::Protect);
        if !kind_matches || sw.use_charge_drain {
            continue;
        }
        if ares
            && sw.money_amount < 0
            && available_credits < sw.money_amount.saturating_neg().saturating_add(2_000)
        {
            continue;
        }
        if kind == SuperWeaponKind::IronCurtain
            && ares
            && let Some(meta) = rules.super_weapon_metadata(&sw.id)
            && (!meta.targeting().affects_house().intersects(HouseMask::OWNER)
                || meta.launch().protect_duration().is_some_and(|d| d <= 0))
        {
            continue;
        }
        let Some(sw_type_id) = sim.interner().get(name) else {
            continue;
        };
        if house_supers
            .get(&sw_type_id)
            .is_some_and(|inst| inst.is_active() && inst.is_ready() && !inst.is_suspended())
        {
            return Some((sw_type_id, sw));
        }
    }
    None
}

/// Resolves the paired ChronoWarp superweapon type ID for a ChronoSphere.
fn find_chrono_warp(
    sim: &Simulation,
    rules: &RuleSet,
    sphere: &crate::rules::superweapon_type::SuperWeaponType,
) -> Option<InternedId> {
    if rules.ares_form() {
        let name = crate::sim::superweapon::ares_chrono_warp_for(rules, sphere)?;
        return sim.interner().get(name);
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
        if matches_pre && let Some(id) = sim.interner().get(name) {
            return Some(id);
        }
    }
    None
}

/// Precompute all cells containing own/allied infantry or organic units so 3x3
/// Iron Curtain / Chronosphere safety checks run in 9 lookups instead of scanning
/// the entire unit roster per candidate cell.
fn friendly_infantry_cell_set(
    view: &View,
    profiles: &Profiles,
) -> std::collections::BTreeSet<(u16, u16)> {
    let mut cells = std::collections::BTreeSet::new();
    for unit in &view.own {
        if unit.category == EntityCategory::Infantry
            || matches!(unit.kind, Kind::Infantry | Kind::Engineer)
            || (!unit.kind.building()
                && profiles.get(unit.type_id).is_some_and(|p| p.organic))
        {
            cells.insert(unit.cell);
        }
    }
    for ally in &view.allies {
        if ally.category == EntityCategory::Infantry
            || (ally.category != EntityCategory::Structure
                && profiles.get(ally.type_id).is_some_and(|p| p.organic))
        {
            cells.insert(ally.cell);
        }
    }
    cells
}

fn cell_set_hits_3x3(set: &std::collections::BTreeSet<(u16, u16)>, center: (u16, u16)) -> bool {
    if set.is_empty() {
        return false;
    }
    let cx = i32::from(center.0);
    let cy = i32::from(center.1);
    for dy in -1..=1 {
        let ny = cy + dy;
        if ny < 0 || ny > i32::from(u16::MAX) {
            continue;
        }
        for dx in -1..=1 {
            let nx = cx + dx;
            if nx < 0 || nx > i32::from(u16::MAX) {
                continue;
            }
            if set.contains(&(nx as u16, ny as u16)) {
                return true;
            }
        }
    }
    false
}

#[allow(
    clippy::too_many_arguments,
    reason = "superweapon evaluation inputs, kept explicit"
)]
fn try_iron_curtain(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    profiles: &Profiles,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    main: &[&Own],
    log: &mut Vec<String>,
) -> Option<(u16, u16)> {
    let Some((sw_type_id, ic_sw)) =
        find_ready_super(sim, rules, view.owner, SuperWeaponKind::IronCurtain)
    else {
        return None;
    };
    let (ic_affects_units, ic_affects_buildings) = if rules.ares_form()
        && let Some(meta) = rules.super_weapon_metadata(&ic_sw.id)
    {
        let mask = meta.targeting().affects_target();
        (
            mask.intersects(crate::rules::superweapon_targeting::TargetMask::UNIT),
            mask.intersects(crate::rules::superweapon_targeting::TargetMask::BUILDING),
        )
    } else {
        (true, true)
    };

    // Priority 1: Shield an advancing or actively engaged armored spearhead closing on enemy fire.
    if ic_affects_units {
        let candidates: Vec<&Own> = main
            .iter()
            .copied()
            .filter(|u| u.kind == Kind::Vehicle && !u.invulnerable && !u.docked)
            .filter(|u| {
                let advancing_spearhead = state.mode == Mode::Advance
                    && (state.wave.contains(&u.id) || state.relief.contains(&u.id))
                    && distance_sq(u.cell, state.target_cell) <= 20 * 20;
                let under_combat_fire = view.seen.iter().any(|e| {
                    (e.kind == Kind::Defense || e.kind.fights())
                        && distance_sq(e.cell, u.cell) <= 12 * 12
                });
                advancing_spearhead || under_combat_fire
            })
            .collect();

        let (map_w, map_h) = view.map_size;
        let inf_cells = friendly_infantry_cell_set(view, profiles);
        let mut enemy_non_inf_cells = std::collections::BTreeSet::new();
        let mut enemy_buildings: Vec<((u16, u16), InternedId)> = Vec::new();
        for e in &view.seen {
            if e.kind.building() {
                enemy_buildings.push((e.cell, e.type_id));
            } else if e.kind != Kind::Infantry {
                enemy_non_inf_cells.insert(e.cell);
            }
        }
        let mut cand_stats: std::collections::BTreeMap<(u16, u16), (i64, usize)> =
            std::collections::BTreeMap::new();
        for &unit in &candidates {
            let cost = i64::from(profiles.get(unit.type_id).map_or(0, |p| p.cost));
            let entry = cand_stats.entry(unit.cell).or_insert((0, 0));
            entry.0 += cost;
            entry.1 += 1;
        }
        let mut best: Option<(i64, usize, (u16, u16))> = None;
        for &anchor in &candidates {
            let offsets: &[(i32, i32)] = if cell_set_hits_3x3(&inf_cells, anchor.cell) {
                &[
                    (-1, 0),
                    (1, 0),
                    (0, -1),
                    (0, 1),
                    (-1, -1),
                    (1, -1),
                    (-1, 1),
                    (1, 1),
                ]
            } else {
                &[(0, 0)]
            };
            for &(dx, dy) in offsets {
                let cx = i32::from(anchor.cell.0) + dx;
                let cy = i32::from(anchor.cell.1) + dy;
                if cx < 1
                    || cy < 1
                    || cx > i32::from(u16::MAX)
                    || cy > i32::from(u16::MAX)
                    || (map_w > 0 && cx >= i32::from(map_w))
                    || (map_h > 0 && cy >= i32::from(map_h))
                {
                    continue;
                }
                let center = (cx as u16, cy as u16);
                if cell_set_hits_3x3(&inf_cells, center) {
                    continue;
                }
                // Never grant 45s invulnerability to an adjacent enemy tank or building.
                let enemy_shielded = cell_set_hits_3x3(&enemy_non_inf_cells, center)
                    || enemy_buildings.iter().any(|&(bcell, btype)| {
                        building_overlaps_3x3(sim, rules, bcell, btype, center)
                    });
                if enemy_shielded {
                    continue;
                }
                let mut value: i64 = 0;
                let mut count: usize = 0;
                for oy in -1..=1 {
                    let ny = cy + oy;
                    if ny < 0 || ny > i32::from(u16::MAX) {
                        continue;
                    }
                    for ox in -1..=1 {
                        let nx = cx + ox;
                        if nx < 0 || nx > i32::from(u16::MAX) {
                            continue;
                        }
                        if let Some(&(v, c)) = cand_stats.get(&(nx as u16, ny as u16)) {
                            value += v;
                            count += c;
                        }
                    }
                }
                let qualifies = (count >= MIN_IC_PUSH_UNITS && value >= MIN_IC_CLUSTER_VALUE)
                    || (count >= 1 && value >= 1_750);
                if qualifies
                    && best.is_none_or(|(v, c, cell)| {
                        (value, count, std::cmp::Reverse(center)) > (v, c, std::cmp::Reverse(cell))
                    })
                {
                    best = Some((value, count, center));
                }
            }
        }
        if let Some((value, count, cell)) = best {
            orders.launch_super_weapon(sw_type_id, cell);
            log.push(format!(
                "superweapon: Iron Curtain on {} combat vehicles worth {} at {:?}",
                count, value, cell
            ));
            return Some(cell);
        }
    }

    if !ic_affects_buildings {
        return None;
    }

    // Priority 2: Save a critical friendly building under heavy attack.
    let best_building = view
        .own
        .iter()
        .filter(|b| b.kind.building() && !b.invulnerable)
        .filter(|b| !friendly_infantry_in_3x3(view, profiles, b.cell))
        .filter(|b| {
            let cx = i32::from(b.cell.0);
            let cy = i32::from(b.cell.1);
            !view.seen.iter().any(|e| {
                if e.kind.building() {
                    building_overlaps_3x3(sim, rules, e.cell, e.type_id, b.cell)
                } else {
                    e.kind != Kind::Infantry
                        && (i32::from(e.cell.0) - cx).abs() <= 1
                        && (i32::from(e.cell.1) - cy).abs() <= 1
                }
            })
        })
        .filter_map(|b| {
            let profile = profiles.get(b.type_id)?;
            if i64::from(b.hp) * 100 >= i64::from(profile.hp.max(1)) * 55 {
                return None;
            }
            let ty = sim.interner().object_type(b.type_id, rules)?;
            let critical = ty.construction_yard
                || ty.super_weapon.is_some()
                || ty.factory_type().is_some()
                || profile.refinery
                || rules
                    .build_tech_types
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(&ty.id));
            if !critical {
                return None;
            }
            let threatened = view
                .seen
                .iter()
                .any(|e| e.kind.fights() && distance_sq(e.cell, b.cell) <= 12 * 12);
            threatened.then_some((building_worth(sim, rules, b.type_id), b.id, b.cell, b.type_id))
        })
        .max_by_key(|&(worth, id, _, _)| (worth, std::cmp::Reverse(id)));

    if let Some((_, _, cell, type_id)) = best_building {
        orders.launch_super_weapon(sw_type_id, cell);
        log.push(format!(
            "superweapon: Iron Curtain saves {} at {:?}",
            sim.interner().resolve(type_id),
            cell
        ));
        return Some(cell);
    }
    None
}

#[allow(
    clippy::too_many_arguments,
    reason = "superweapon evaluation inputs, kept explicit"
)]
fn try_chronosphere(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    main: &[&Own],
    ic_center: Option<(u16, u16)>,
    enemy_buildings: &[(u64, (u16, u16), InternedId)],
    log: &mut Vec<String>,
) -> Vec<u64> {
    if let Some(stale) = sim.paid_super_weapon_selection(view.owner) {
        orders.cancel_paid_super_weapon(stale);
        return Vec::new();
    }
    let Some((sphere_id, sphere_sw)) =
        find_ready_super(sim, rules, view.owner, SuperWeaponKind::ChronoSphere)
    else {
        return Vec::new();
    };
    let Some(warp_id) = find_chrono_warp(sim, rules, sphere_sw) else {
        return Vec::new();
    };
    let Some(warp_sw) = rules.super_weapon(sim.interner().resolve(warp_id)) else {
        return Vec::new();
    };

    let paid_dest = rules.ares_form().then(|| {
        crate::sim::superweapon::paid_two_stage_destination(
            sim.interner(),
            rules,
            sphere_id,
            sphere_sw,
        )
    }).flatten();
    let is_paid_pair = rules.ares_form()
        && (paid_dest.is_some() || sphere_sw.money_amount != 0 || warp_sw.money_amount != 0);
    let paid_selection = if is_paid_pair {
        if paid_dest != Some(warp_id) {
            return Vec::new();
        }
        let available_credits =
            crate::sim::credit_income::available_money(sim.houses(), view.owner);
        let worst_cost = sphere_sw.money_amount.min(warp_sw.money_amount);
        if worst_cost < 0
            && available_credits < worst_cost.saturating_neg().saturating_add(2_000)
        {
            return Vec::new();
        }
        let Some(ticket) = sim
            .next_paid_super_weapon_selection(rules, view.owner, sphere_id)
            .filter(|sel| sel.destination == warp_id)
        else {
            return Vec::new();
        };
        Some(ticket)
    } else {
        None
    };

    let emit_chrono_pair = |orders: &mut Orders<'_>, src: (u16, u16), dst: (u16, u16)| -> bool {
        if let Some(selection) = paid_selection {
            if !crate::sim::superweapon::can_ai_fire_paid_two_stage_pair(
                sim,
                rules,
                view.owner,
                sphere_id,
                sphere_sw,
                warp_id,
                warp_sw,
                src,
                dst,
            ) {
                return false;
            }
            orders.launch_paid_two_stage_super_weapon(selection, src, dst);
            true
        } else {
            if rules.ares_form()
                && !crate::sim::superweapon::can_ai_fire_ares_two_stage_cells(
                    sim,
                    rules,
                    view.owner,
                    sphere_sw,
                    warp_sw,
                    src,
                    dst,
                )
            {
                return false;
            }
            orders.launch_super_weapon(sphere_id, src);
            orders.launch_super_weapon(warp_id, dst);
            true
        }
    };

    let chrono_affects_enemies = !rules.ares_form()
        || rules
            .super_weapon_metadata(&sphere_sw.id)
            .is_none_or(|meta| {
                meta.targeting()
                    .affects_house()
                    .intersects(crate::rules::superweapon_targeting::HouseMask::ENEMIES)
            });

    // Priority 1: Chrono-sink a dense cluster of enemy land armor into deep water
    // (only when `SW.AffectsHouse` includes enemies; team-only Chronospheres skip straight to backdoor drops).
    if chrono_affects_enemies
        && let Some((src, value, count)) = find_enemy_armor_cluster(view, profiles, ic_center)
        && let Some(water) = find_explored_water_3x3(sim, view, memory, src)
        && distance_sq(src, water) >= MIN_CHRONO_WATER_DIST_SQ
        && emit_chrono_pair(orders, src, water)
    {
        log.push(format!(
            "superweapon: Chronosphere sinks {} enemy vehicles worth {} from {:?} into water {:?}",
            count, value, src, water
        ));
        return Vec::new();
    }

    // Priority 2: Chrono-drop a friendly vehicle cluster onto an enemy backdoor
    // (strictly enforcing `distance_sq(src, landing) >= 8 * 8` so Chronosphere NEVER warps in-place).
    let Some((src, squad_ids, value)) =
        find_friendly_chrono_cluster(view, profiles, main, ic_center)
    else {
        return Vec::new();
    };
    let Some((target_id, target_cell, landing)) = find_chrono_landing(
        sim,
        rules,
        view,
        memory,
        profiles,
        tuning,
        state,
        enemy_buildings,
        src,
        value,
    ) else {
        return Vec::new();
    };
    if distance_sq(src, landing) < MIN_CHRONO_LANDING_DIST_SQ {
        return Vec::new();
    }
    if !emit_chrono_pair(orders, src, landing) {
        return Vec::new();
    }

    state.wave.retain(|id| !squad_ids.contains(id));
    for &id in &squad_ids {
        state.raiders.insert(id, target_id);
    }
    log.push(format!(
        "superweapon: Chronosphere drops {} vehicles worth {} from {:?} to {:?} onto {} at {:?}",
        squad_ids.len(),
        value,
        src,
        landing,
        memory
            .objects
            .get(&target_id)
            .map_or("?", |o| sim.interner().resolve(o.type_id)),
        target_cell
    ));
    squad_ids
}

fn is_sinkable_enemy_vehicle(profile: &Profile) -> bool {
    matches!(profile.kind, Kind::Vehicle | Kind::Harvester | Kind::Mcv)
        && !profile.flies
        && !profile.naval
        && !matches!(
            profile.zone,
            MovementZone::Amphibious
                | MovementZone::AmphibiousCrusher
                | MovementZone::AmphibiousDestroyer
                | MovementZone::Water
                | MovementZone::WaterBeach
        )
}

fn find_enemy_armor_cluster(
    view: &View,
    profiles: &Profiles,
    ic_center: Option<(u16, u16)>,
) -> Option<((u16, u16), i64, usize)> {
    let targets: Vec<&Seen> = view
        .seen
        .iter()
        .filter(|e| !e.invulnerable && profiles.get(e.type_id).is_some_and(is_sinkable_enemy_vehicle))
        .collect();
    let mut friendly_unit_cells = std::collections::BTreeSet::new();
    for u in &view.own {
        if !u.kind.building() {
            friendly_unit_cells.insert(u.cell);
        }
    }
    for a in &view.allies {
        if a.category != EntityCategory::Structure {
            friendly_unit_cells.insert(a.cell);
        }
    }
    let mut target_stats: std::collections::BTreeMap<(u16, u16), (i64, usize)> =
        std::collections::BTreeMap::new();
    for &e in &targets {
        let cost = i64::from(profiles.get(e.type_id).map_or(0, |p| p.cost));
        let entry = target_stats.entry(e.cell).or_insert((0, 0));
        entry.0 += cost;
        entry.1 += 1;
    }
    let mut best: Option<(i64, usize, (u16, u16))> = None;
    for &anchor in &targets {
        let (cx, cy) = (i32::from(anchor.cell.0), i32::from(anchor.cell.1));
        if ic_center.is_some_and(|(ix, iy)| {
            (cx - i32::from(ix)).abs() <= 2 && (cy - i32::from(iy)).abs() <= 2
        }) {
            continue;
        }
        // Never warp our own or allied units into water.
        if cell_set_hits_3x3(&friendly_unit_cells, anchor.cell) {
            continue;
        }
        let mut value: i64 = 0;
        let mut count: usize = 0;
        for oy in -1..=1 {
            let ny = cy + oy;
            if ny < 0 || ny > i32::from(u16::MAX) {
                continue;
            }
            for ox in -1..=1 {
                let nx = cx + ox;
                if nx < 0 || nx > i32::from(u16::MAX) {
                    continue;
                }
                if let Some(&(v, c)) = target_stats.get(&(nx as u16, ny as u16)) {
                    value += v;
                    count += c;
                }
            }
        }
        if value >= MIN_CLUSTER_VALUE
            && best.is_none_or(|(v, c, cell)| {
                (value, count, std::cmp::Reverse(anchor.cell)) > (v, c, std::cmp::Reverse(cell))
            })
        {
            best = Some((value, count, anchor.cell));
        }
    }
    best.map(|(v, c, cell)| (cell, v, c))
}

fn is_pure_water_3x3(sim: &Simulation, memory: &Memory, center: (u16, u16)) -> bool {
    let Some(grid) = sim.zone_grid() else {
        return false;
    };
    let (Some(water_map), Some(land_map)) = (
        grid.map_for(MovementZone::Water),
        grid.map_for(MovementZone::Normal),
    ) else {
        return false;
    };
    let terrain = sim.resolved_terrain();
    let (cx, cy) = (i32::from(center.0), i32::from(center.1));
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (x, y) = (cx + dx, cy + dy);
            if x < 1 || y < 1 || x > i32::from(u16::MAX) || y > i32::from(u16::MAX) {
                return false;
            }
            let (ux, uy) = (x as u16, y as u16);
            if !memory.is_explored((ux, uy)) {
                return false;
            }
            if water_map.zone_at(ux, uy, MovementLayer::Ground) == ZONE_INVALID
                || land_map.zone_at(ux, uy, MovementLayer::Ground) != ZONE_INVALID
            {
                return false;
            }
            if terrain
                .and_then(|t| t.cell(ux, uy))
                .is_some_and(|c| c.bridge_facts.has_structural_bridge())
            {
                return false;
            }
        }
    }
    true
}

fn find_explored_water_3x3(
    sim: &Simulation,
    view: &View,
    memory: &Memory,
    src: (u16, u16),
) -> Option<(u16, u16)> {
    let (w, h) = view.map_size;
    if w < 4 || h < 4 {
        return None;
    }
    // Coarse deterministic lattice scan (step 4 cells) keeps cost negligible.
    let mut y = 2u16;
    while y.saturating_add(2) < h {
        let mut x = 2u16;
        while x.saturating_add(2) < w {
            let cell = (x, y);
            if distance_sq(src, cell) >= MIN_CHRONO_WATER_DIST_SQ
                && is_pure_water_3x3(sim, memory, cell)
            {
                return Some(cell);
            }
            let Some(next_x) = x.checked_add(4) else {
                break;
            };
            x = next_x;
        }
        let Some(next_y) = y.checked_add(4) else {
            break;
        };
        y = next_y;
    }
    None
}

fn find_friendly_chrono_cluster(
    view: &View,
    profiles: &Profiles,
    main: &[&Own],
    ic_center: Option<(u16, u16)>,
) -> Option<((u16, u16), Vec<u64>, i64)> {
    let vehicles: Vec<&Own> = main
        .iter()
        .copied()
        .filter(|u| {
            u.kind == Kind::Vehicle
                && !u.docked
                && !u.deployed
                && !u.deploy_transitioning
                && !u.invulnerable
        })
        .collect();
    let (map_w, map_h) = view.map_size;
    let inf_cells = friendly_infantry_cell_set(view, profiles);
    let vehicle_ids: std::collections::BTreeSet<u64> = vehicles.iter().map(|v| v.id).collect();
    let mut bystander_cells = std::collections::BTreeSet::new();
    for a in &view.allies {
        if a.category != EntityCategory::Structure {
            bystander_cells.insert(a.cell);
        }
    }
    for u in &view.own {
        if !u.kind.building() && !vehicle_ids.contains(&u.id) {
            bystander_cells.insert(u.cell);
        }
    }
    for e in &view.seen {
        if !e.kind.building() {
            bystander_cells.insert(e.cell);
        }
    }
    let mut vehicles_by_cell: std::collections::BTreeMap<(u16, u16), Vec<(u64, i64)>> =
        std::collections::BTreeMap::new();
    for &u in &vehicles {
        let cost = i64::from(profiles.get(u.type_id).map_or(0, |p| p.cost));
        vehicles_by_cell.entry(u.cell).or_default().push((u.id, cost));
    }
    let mut best: Option<(i64, usize, (u16, u16), Vec<u64>)> = None;
    for &anchor in &vehicles {
        let offsets: &[(i32, i32)] = if cell_set_hits_3x3(&inf_cells, anchor.cell) {
            &[
                (-1, 0),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ]
        } else {
            &[(0, 0)]
        };
        for &(dx, dy) in offsets {
            let cx = i32::from(anchor.cell.0) + dx;
            let cy = i32::from(anchor.cell.1) + dy;
            if cx < 1
                || cy < 1
                || cx > i32::from(u16::MAX)
                || cy > i32::from(u16::MAX)
                || (map_w > 0 && cx >= i32::from(map_w))
                || (map_h > 0 && cy >= i32::from(map_h))
            {
                continue;
            }
            let center = (cx as u16, cy as u16);
            if ic_center.is_some_and(|(ix, iy)| {
                (cx - i32::from(ix)).abs() <= 2 && (cy - i32::from(iy)).abs() <= 2
            }) {
                continue;
            }
            // CRITICAL: Chronosphere kills infantry and organic units in the 3x3 box!
            if cell_set_hits_3x3(&inf_cells, center) {
                continue;
            }
            // Never warp allied units, non-combat/excluded own units (Harvester,
            // MCV, Transport, scout, etc.), or enemy vehicles along with our squad.
            if cell_set_hits_3x3(&bystander_cells, center) {
                continue;
            }
            let mut ids = Vec::new();
            let mut value: i64 = 0;
            for oy in -1..=1 {
                let ny = cy + oy;
                if ny < 0 || ny > i32::from(u16::MAX) {
                    continue;
                }
                for ox in -1..=1 {
                    let nx = cx + ox;
                    if nx < 0 || nx > i32::from(u16::MAX) {
                        continue;
                    }
                    if let Some(list) = vehicles_by_cell.get(&(nx as u16, ny as u16)) {
                        for &(uid, cost) in list {
                            ids.push(uid);
                            value += cost;
                        }
                    }
                }
            }
            ids.sort_unstable();
            if ids.len() >= MIN_CHRONO_DROP_UNITS
                && value >= MIN_CLUSTER_VALUE
                && best.as_ref().is_none_or(|&(v, c, cell, _)| {
                    (value, ids.len(), std::cmp::Reverse(center))
                        > (v, c, std::cmp::Reverse(cell))
                })
            {
                best = Some((value, ids.len(), center, ids));
            }
        }
    }
    best.map(|(v, _, cell, ids)| (cell, ids, v))
}

fn building_overlaps_3x3(
    sim: &Simulation,
    rules: &RuleSet,
    origin: (u16, u16),
    type_id: InternedId,
    center: (u16, u16),
) -> bool {
    let (fw, fh) = sim
        .interner()
        .object_type(type_id, rules)
        .map_or((3i32, 3i32), |ty| {
            let (w, h) = ty.foundation.dimensions();
            (i32::from(w.max(1)), i32::from(h.max(1)))
        });
    let (bx, by) = (i32::from(origin.0), i32::from(origin.1));
    let (cx, cy) = (i32::from(center.0), i32::from(center.1));
    bx <= cx + 1 && bx + fw - 1 >= cx - 1 && by <= cy + 1 && by + fh - 1 >= cy - 1
}

/// Pre-rasterized occupied cell bitmap built once per `find_chrono_landing` call
/// so `is_clear_land_3x3` runs in O(9) instead of scanning all known objects/units
/// on every candidate cell.
struct ChronoOccupiedGrid {
    width: usize,
    height: usize,
    blocked: Vec<bool>,
}

impl ChronoOccupiedGrid {
    fn mark_cell(&mut self, x: i32, y: i32) {
        if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
            self.blocked[y as usize * self.width + x as usize] = true;
        }
    }

    fn mark_building(&mut self, sim: &Simulation, rules: &RuleSet, origin: (u16, u16), type_id: InternedId) {
        let (fw, fh) = sim
            .interner()
            .object_type(type_id, rules)
            .map_or((2, 2), |t| {
                let (w, h) = t.foundation.dimensions();
                (i32::from(w.max(1)), i32::from(h.max(1)))
            });
        let (bx, by) = (i32::from(origin.0), i32::from(origin.1));
        for dy in 0..fh {
            for dx in 0..fw {
                self.mark_cell(bx + dx, by + dy);
            }
        }
    }

    fn build(sim: &Simulation, rules: &RuleSet, view: &View, memory: &Memory) -> Self {
        let width = usize::from(view.map_size.0).max(1);
        let height = usize::from(view.map_size.1).max(1);
        let mut grid = Self {
            width,
            height,
            blocked: vec![false; width.saturating_mul(height)],
        };
        for o in memory.objects.values() {
            if o.building {
                grid.mark_building(sim, rules, o.cell, o.type_id);
            }
        }
        for u in &view.own {
            if u.kind.building() {
                grid.mark_building(sim, rules, u.cell, u.type_id);
            } else {
                grid.mark_cell(i32::from(u.cell.0), i32::from(u.cell.1));
            }
        }
        for a in &view.allies {
            if a.category == EntityCategory::Structure {
                grid.mark_building(sim, rules, a.cell, a.type_id);
            } else {
                grid.mark_cell(i32::from(a.cell.0), i32::from(a.cell.1));
            }
        }
        for e in &view.seen {
            if e.kind.building() {
                grid.mark_building(sim, rules, e.cell, e.type_id);
            } else {
                grid.mark_cell(i32::from(e.cell.0), i32::from(e.cell.1));
            }
        }
        grid
    }

    #[inline]
    fn is_blocked(&self, ux: u16, uy: u16) -> bool {
        let (x, y) = (usize::from(ux), usize::from(uy));
        x < self.width && y < self.height && self.blocked[y * self.width + x]
    }
}

fn is_clear_land_3x3(
    sim: &Simulation,
    view: &View,
    memory: &Memory,
    occupied: &ChronoOccupiedGrid,
    center: (u16, u16),
) -> bool {
    let Some(land_map) = sim
        .zone_grid()
        .and_then(|g| g.map_for(MovementZone::Normal))
    else {
        return false;
    };
    let (w, h) = view.map_size;
    let (cx, cy) = (i32::from(center.0), i32::from(center.1));
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (x, y) = (cx + dx, cy + dy);
            if x < 1 || y < 1 || x > i32::from(u16::MAX) || y > i32::from(u16::MAX) {
                return false;
            }
            let (ux, uy) = (x as u16, y as u16);
            if (w > 0 && ux >= w) || (h > 0 && uy >= h) {
                return false;
            }
            if !memory.is_explored((ux, uy)) {
                return false;
            }
            if land_map.zone_at(ux, uy, MovementLayer::Ground) == ZONE_INVALID {
                return false;
            }
            if occupied.is_blocked(ux, uy) {
                return false;
            }
        }
    }
    true
}

#[allow(
    clippy::too_many_arguments,
    reason = "landing site selection inputs, kept explicit"
)]
fn find_chrono_landing(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &ArmyState,
    enemy_buildings: &[(u64, (u16, u16), InternedId)],
    src: (u16, u16),
    squad_value: i64,
) -> Option<(u64, (u16, u16), (u16, u16))> {
    let occupied = ChronoOccupiedGrid::build(sim, rules, view, memory);
    let mut best: Option<(i64, u64, (u16, u16), (u16, u16))> = None;
    for &(id, cell, type_id) in enemy_buildings {
        let Some(ty) = sim.interner().object_type(type_id, rules) else {
            continue;
        };
        let priority = if ty.construction_yard || ty.super_weapon.is_some() {
            400
        } else if rules
            .build_tech_types
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&ty.id))
        {
            360
        } else if ty.power > 0 {
            320
        } else if super::super::model::is_refinery(rules, ty) || ty.factory_type().is_some() {
            300
        } else {
            continue;
        };
        let local_def = enemy_near(memory, profiles, cell, tuning.guard_radius, true);
        let max_def = if state.mode == Mode::Advance {
            squad_value * 110 / 100
        } else {
            squad_value * 75 / 100
        };
        if local_def.value > max_def {
            continue;
        }
        // Look for a clear, explored 3x3 land patch 4..=7 cells away.
        let mut landing = None;
        'ring: for r in 4..=7i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs() != r && dy.abs() != r {
                        continue;
                    }
                    let (x, y) = (i32::from(cell.0) + dx, i32::from(cell.1) + dy);
                    if x < 2 || y < 2 || x > i32::from(u16::MAX) || y > i32::from(u16::MAX) {
                        continue;
                    }
                    let cand = (x as u16, y as u16);
                    if distance_sq(src, cand) >= MIN_CHRONO_LANDING_DIST_SQ
                        && is_clear_land_3x3(sim, view, memory, &occupied, cand)
                    {
                        landing = Some(cand);
                        break 'ring;
                    }
                }
            }
        }
        let Some(landing) = landing else {
            continue;
        };
        let score = priority * 1000 / (500 + local_def.value);
        if best.is_none_or(|(s, other_id, _, _)| score > s || (score == s && id < other_id)) {
            best = Some((score, id, cell, landing));
        }
    }
    best.map(|(_, id, cell, landing)| (id, cell, landing))
}

#[cfg(all(test, tests_sim_commander))]
pub(super) fn find_enemy_armor_cluster_for_test(
    view: &View,
    profiles: &Profiles,
) -> Option<((u16, u16), i64, usize)> {
    find_enemy_armor_cluster(view, profiles, None)
}

#[cfg(all(test, tests_sim_commander))]
pub(super) fn find_friendly_chrono_cluster_for_test(
    view: &View,
    profiles: &Profiles,
    main: &[&Own],
) -> Option<((u16, u16), Vec<u64>, i64)> {
    find_friendly_chrono_cluster(view, profiles, main, None)
}

#[cfg(all(test, tests_sim_commander))]
pub(super) fn is_clear_land_3x3_for_test(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    center: (u16, u16),
) -> bool {
    let occupied = ChronoOccupiedGrid::build(sim, rules, view, memory);
    is_clear_land_3x3(sim, view, memory, &occupied, center)
}

#[cfg(all(test, tests_sim_commander))]
pub(super) fn is_pure_water_3x3_for_test(
    sim: &Simulation,
    memory: &Memory,
    center: (u16, u16),
) -> bool {
    is_pure_water_3x3(sim, memory, center)
}

#[cfg(all(test, tests_sim_commander))]
#[allow(clippy::too_many_arguments, reason = "test wrapper mirroring try_iron_curtain")]
pub(super) fn try_iron_curtain_for_test(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    profiles: &Profiles,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    main: &[&Own],
) -> Option<(u16, u16)> {
    try_iron_curtain(sim, rules, view, profiles, state, orders, main, &mut Vec::new())
}

#[cfg(all(test, tests_sim_commander))]
#[allow(clippy::too_many_arguments, reason = "test wrapper mirroring try_chronosphere")]
pub(super) fn try_chronosphere_for_test(
    sim: &Simulation,
    rules: &RuleSet,
    view: &View,
    memory: &Memory,
    profiles: &Profiles,
    tuning: &BrainTuning,
    state: &mut ArmyState,
    orders: &mut Orders<'_>,
    main: &[&Own],
    enemy_buildings: &[(u64, (u16, u16), InternedId)],
) -> Vec<u64> {
    try_chronosphere(
        sim,
        rules,
        view,
        memory,
        profiles,
        tuning,
        state,
        orders,
        main,
        None,
        enemy_buildings,
        &mut Vec::new(),
    )
}
