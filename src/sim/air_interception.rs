// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Air-to-Air Fighter Interception and `AirSuperiority` Tactical Beacon Patrol.
//!
//! Enables:
//! - Native AA-capable aircraft & JumpJet gunships (`Projectile.AA=yes`) to actively
//!   detect and scramble against enemy airborne threats (Kirovs, bombers, gunships,
//!   helicopters, fighters) when `AiDoctrineState::allow_ai_fighter_aa` is enabled.
//! - Fixed-wing fighters/interceptors (`Fighter=yes`, e.g. Harrier, Black Eagle)
//!   to intercept and engage airborne enemies with dogfight AA strikes when
//!   `AiDoctrineState::fighter_aa_boost` is enabled.
//! - Multi-beacon Combat Air Patrol (CAP) around up to 8 active
//!   [`AiBeaconKind::AirSuperiority`] beacons, deterministically distributing
//!   interceptors across all active air-superiority zones.
//!
//! Pure deterministic simulation logic — zero render/UI/audio dependencies.
//! Completely inert when the offline trainer is inactive or both fighter-AA flags
//! are disabled, preserving 100% vanilla parity.

use crate::map::entities::EntityCategory;
use crate::rules::locomotor_type::SpeedType;
use crate::rules::object_type::{ObjectCategory, ObjectType};
use crate::rules::ruleset::RuleSet;
use crate::sim::ai_doctrine::{AiBeaconKind, AiDoctrineState, AiSpawnAllegiance, AiTacticalBeacon};
use crate::sim::combat::{EntityDamageEvent, ReceiverCallFlags, TargetKind, combat_weapon};
use crate::sim::components::NavTargetRef;
use crate::sim::intern::InternedId;
use crate::sim::mission::MissionType;
use crate::sim::movement::air_movement;
use crate::sim::world::sim_house_ownership::owner_is_human;
use crate::sim::world::{FrameEffects, ObjectAiCtx, Simulation};

/// Default radius (cells) around an interceptor for scrambling to enemy aircraft.
pub const DEFAULT_INTERCEPT_RADIUS_CELLS: i32 = 34;

/// Radius (cells) around an active [`AiBeaconKind::AirSuperiority`] beacon that
/// interceptors actively contest.
pub const BEACON_INTERCEPT_RADIUS_CELLS: i32 = 28;

/// CAP orbit offsets (cells) around an `AirSuperiority` beacon.
const CAP_ORBIT_OFFSETS: [(i32, i32); 8] = [
    (4, 0),
    (3, 3),
    (0, 4),
    (-3, 3),
    (-4, 0),
    (-3, -3),
    (0, -4),
    (3, -3),
];

/// Classification of an aircraft or airborne unit's air-to-air interception capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterceptorCapability {
    /// Cannot perform air-to-air interception (unarmed, transport, spy plane, loaner, etc.).
    None,
    /// Has a native `Projectile.AA=yes` primary or secondary weapon.
    NativeAa,
    /// Armed fixed-wing fighter (`Fighter=yes`) whose stock projectile lacks `AA=yes`;
    /// unlocked for air-to-air dogfighting when `AiDoctrineState::fighter_aa_boost` is on.
    BoostedFighter,
}

/// Minimum effective dogfight damage (after the target armor's `Verses=`) a
/// boosted fighter's own weapon must deal per strike; below it the strike uses
/// the universal AA fallback ([`DOGFIGHT_FALLBACK_DAMAGE`] through the 100%
/// verses `C4Warhead=`).
pub const DOGFIGHT_MIN_EFFECTIVE_DAMAGE: f64 = 85.0;

/// Raw damage of the universal dogfight AA fallback strike.
pub const DOGFIGHT_FALLBACK_DAMAGE: i32 = 85;

/// Resolve effective weapon damage per shot/volley and active warhead after following
/// `Projectile.AirburstWeapon` and `Cluster` submunitions.
pub fn resolve_effective_weapon_blow<'a>(
    rules: &'a RuleSet,
    weapon: &'a crate::rules::weapon_type::WeaponType,
) -> (i32, Option<&'a crate::rules::warhead_type::WarheadType>) {
    let proj = rules.weapon_projectile(weapon);
    let cluster = proj.map_or(1, |p| p.cluster.max(1));
    let airburst_child = proj
        .and_then(|p| p.airburst_weapon.as_deref())
        .and_then(|name| rules.weapon(name))
        .filter(|w| !w.never_use);
    let parent_wh = rules.weapon_warhead(weapon);
    let parent_blow = if airburst_child.is_none() {
        weapon.damage.max(0).saturating_mul(cluster)
    } else {
        weapon.damage.max(0)
    };
    if let Some(child) = airburst_child {
        let child_wh = rules.weapon_warhead(child);
        let child_blow = child
            .damage
            .max(0)
            .saturating_mul(child.burst.max(1))
            .saturating_mul(cluster);
        if child_blow > parent_blow {
            return (child_blow, child_wh.or(parent_wh));
        }
    }
    (parent_blow, parent_wh)
}

/// Whether `hp` is below the `< 35%` preservation retreat threshold for airborne
/// hover and JumpJet units.
pub const fn is_hover_below_preservation_hp(hp: i32, max_hp: i32) -> bool {
    let denom = if max_hp > 1 { max_hp as i64 } else { 1 };
    (hp as i64) * 100 < denom * 35
}

/// Whether a weapon is a non-lethal/reconnaissance support weapon (camera, zero-damage
/// non-EMP dummy, pure `0%`-structure debuff escort weapon, cryo support beam, temporal,
/// mind control, psychedelic, or parasite) that must not count as an air-to-air dogfight weapon.
fn is_non_dogfight_support_weapon(
    rules: &RuleSet,
    weapon: &crate::rules::weapon_type::WeaponType,
) -> bool {
    if weapon.camera || weapon.never_use {
        return true;
    }
    let (eff_damage, eff_wh) = resolve_effective_weapon_blow(rules, weapon);
    let wh = eff_wh.or_else(|| rules.weapon_warhead(weapon));
    if wh.is_some_and(|wh| wh.temporal || wh.mind_control || wh.psychedelic || wh.parasite) {
        return true;
    }
    let has_emp = wh
        .and_then(|w| w.ares_rules())
        .is_some_and(|ares| ares.duration() > 0);
    let has_debuff = has_emp
        || !weapon.attach_effect.attach_types.is_empty()
        || wh.is_some_and(|w| {
            w.paralyzes > 0
                || !w.attach_effect.info.attach_types.is_empty()
                || w.ares_rules().is_some_and(|a| {
                    a.attach_effect().duration() != 0
                        || a.combat().disable_weapons_duration() > 0
                })
        });
    if eff_damage <= 0 && !has_emp {
        return true;
    }
    // Pure debuff support escort weapon (`damage <= 5` after AirburstWeapon check,
    // `max_verses <= 0.10`, `0%` structure verses, and attaches debuff/EMP), or
    // `damage <= 1` cryo/freeze laser beam: escort-only, never solo dogfight.
    if has_debuff && eff_damage <= 5 {
        let parent_wh = rules.weapon_warhead(weapon);
        let check_wh = parent_wh.or(wh);
        if let Some(w) = check_wh {
            let verse_at = |armor: usize| {
                f64::from_bits(
                    w.interaction(crate::rules::armor::ArmorId::from_index(armor))
                        .multiplier()
                        .bits(),
                )
            };
            let max_v = (0..11).map(verse_at).fold(0.0_f64, f64::max);
            let struct_zero = (6..=8).all(|armor| verse_at(armor) <= 0.001);
            if (max_v <= 0.10 && struct_zero) || (eff_damage <= 1 && weapon.is_laser && max_v <= 0.10)
            {
                return true;
            }
        }
    }
    false
}

/// Classify whether `obj` is eligible for air-to-air interception.
pub fn classify_interceptor(
    obj: &ObjectType,
    rules: &RuleSet,
    is_mission_only: bool,
    is_airstrike: bool,
) -> InterceptorCapability {
    if is_mission_only
        || is_airstrike
        || obj.missile_spawn
        || obj.carryall
        || crate::sim::ai_doctrine::is_tuned_non_combat_aircraft(rules, &obj.id)
    {
        return InterceptorCapability::None;
    }
    let primary = obj.primary().and_then(|id| rules.weapon(id));
    let secondary = obj.weapon_at(1).and_then(|id| rules.weapon(id));
    if primary.is_none() && secondary.is_none() {
        return InterceptorCapability::None;
    }
    if primary.is_none_or(|w| is_non_dogfight_support_weapon(rules, w))
        && secondary.is_none_or(|w| is_non_dogfight_support_weapon(rules, w))
    {
        return InterceptorCapability::None;
    }

    let is_air_capable_platform = obj.category == ObjectCategory::Aircraft
        || obj.jumpjet
        || obj.considered_aircraft;
    if !is_air_capable_platform {
        return InterceptorCapability::None;
    }

    let weapon_has_real_aa = |w: &crate::rules::weapon_type::WeaponType| {
        !is_non_dogfight_support_weapon(rules, w)
            && rules.weapon_projectile(w).is_some_and(|p| p.aa)
    };
    let has_native_aa = primary.is_some_and(weapon_has_real_aa)
        || secondary.is_some_and(weapon_has_real_aa);

    if has_native_aa {
        return InterceptorCapability::NativeAa;
    }

    if obj.category == ObjectCategory::Aircraft && obj.fighter {
        return InterceptorCapability::BoostedFighter;
    }

    InterceptorCapability::None
}

/// Whether `cap` is permitted to intercept enemy aircraft under the active [`AiDoctrineState`].
pub const fn can_intercept_under_state(
    cap: InterceptorCapability,
    is_human: bool,
    state: &AiDoctrineState,
) -> bool {
    match cap {
        InterceptorCapability::None => false,
        InterceptorCapability::NativeAa => {
            if is_human {
                state.fighter_aa_boost
            } else {
                state.allow_ai_fighter_aa || state.fighter_aa_boost
            }
        }
        InterceptorCapability::BoostedFighter => state.fighter_aa_boost,
    }
}

/// Whether an enemy entity type at `fly_height` counts as an airborne target
/// (Kirovs, heavy bombers, gunships, helicopters, fighters, jumpjets in flight).
pub fn is_airborne_enemy_type(obj: &ObjectType, fly_height: i32) -> bool {
    if obj.missile_spawn {
        return false;
    }
    match obj.category {
        ObjectCategory::Aircraft => fly_height > 0,
        ObjectCategory::Vehicle | ObjectCategory::Infantry => {
            (obj.jumpjet || obj.considered_aircraft) && fly_height > 0
        }
        ObjectCategory::Building => false,
    }
}

/// Lightweight snapshot of a hostile airborne entity for pure threat scoring & tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AirThreatCandidate {
    pub id: u64,
    pub type_id: String,
    pub cell: (i32, i32),
    pub cost: i32,
    pub strength: i32,
    pub build_limit: i32,
    pub weapon_dps: i32,
    pub is_aircraft_category: bool,
}

/// Approximate raw weapon DPS (effective_blow * burst * 60 / ROF, following
/// `Projectile.AirburstWeapon` and `Cluster`) across primary and secondary slots
/// for pure attribute-based airborne threat ranking.
pub fn estimate_object_weapon_dps(obj: &ObjectType, rules: &RuleSet) -> i32 {
    [obj.primary(), obj.weapon_at(1)]
        .into_iter()
        .flatten()
        .filter_map(|id| rules.weapon(id))
        .filter(|w| !w.never_use)
        .map(|w| {
            let (blow, _) = resolve_effective_weapon_blow(rules, w);
            if blow <= 0 {
                return 0;
            }
            let burst = w.burst.max(1);
            let rof = w.rof.max(1);
            (blow.saturating_mul(burst).saturating_mul(60)) / rof
        })
        .max()
        .unwrap_or(0)
}

/// Score an airborne enemy threat for interceptor target prioritization purely by
/// rule attributes (`cost`, `strength`, `build_limit`, `weapon_dps`, and category),
/// with zero hardcoded unit IDs.
///
/// Prioritizes heavy strategic airships / epic capital bombers first, followed by
/// heavy gunships, strike aircraft, and light jumpjets, with a strong priority bonus
/// for threats intruding inside any active [`AiBeaconKind::AirSuperiority`] zone.
pub fn score_air_threat(
    candidate: &AirThreatCandidate,
    interceptor_cell: (i32, i32),
    air_beacons: &[AiTacticalBeacon],
) -> i32 {
    let limited_capital =
        candidate.build_limit > 0 && candidate.build_limit <= 2 && candidate.cost >= 1500;
    let base_priority = if candidate.cost >= 1800 || candidate.strength >= 800 || limited_capital {
        520
    } else if candidate.cost >= 1200 || candidate.strength >= 450 {
        280
    } else if candidate.is_aircraft_category {
        170
    } else {
        90
    };
    let dps_bonus = (candidate.weapon_dps.max(0) / 6).min(120);

    let dx = (candidate.cell.0 - interceptor_cell.0).abs();
    let dy = (candidate.cell.1 - interceptor_cell.1).abs();
    let dist = dx.max(dy);

    let in_air_beacon_zone = air_beacons.iter().any(|b| {
        b.kind == AiBeaconKind::AirSuperiority
            && (candidate.cell.0 - b.cell.0)
                .abs()
                .max((candidate.cell.1 - b.cell.1).abs())
                <= BEACON_INTERCEPT_RADIUS_CELLS
    });
    let beacon_bonus = if in_air_beacon_zone { 320 } else { 0 };

    base_priority + dps_bonus + beacon_bonus - dist * 6
}

/// Clamp a cell into the playable interior `[1..=map_w-2] x [1..=map_h-2]` so
/// orbit/target/chase destinations never fall off the map edge. `map_size` of
/// `None` (mapless fixtures) only applies the lower bound.
pub fn clamp_cell_to_map(cell: (i32, i32), map_size: Option<(u16, u16)>) -> (u16, u16) {
    let (max_x, max_y) = map_size.map_or((i32::from(u16::MAX), i32::from(u16::MAX)), |(w, h)| {
        (
            i32::from(w.saturating_sub(2).max(1)),
            i32::from(h.saturating_sub(2).max(1)),
        )
    });
    (
        cell.0.clamp(1, max_x.max(1)) as u16,
        cell.1.clamp(1, max_y.max(1)) as u16,
    )
}

/// The live map size `(width, height)` in cells, if a map is loaded.
fn map_size(sim: &Simulation) -> Option<(u16, u16)> {
    sim.map
        .resolved_terrain
        .as_ref()
        .map(|terrain| (terrain.width(), terrain.height()))
}

/// Clamped live cell of `target_id`, used as an aircraft destination. Fly
/// orders refuse an object destination that is itself high in the air
/// (`Simulation::assign_aircraft_destination`), which would glue the
/// interceptor to its pad, so interceptors always chase the target's cell.
fn target_chase_cell(sim: &Simulation, target_id: u64) -> Option<NavTargetRef> {
    let target = sim.substrate.entities.get(target_id)?;
    let (x, y) = clamp_cell_to_map(
        (i32::from(target.position.rx()), i32::from(target.position.ry())),
        map_size(sim),
    );
    Some(NavTargetRef::cell(x, y))
}

/// Dogfight strike damage profile: `(raw_damage, use_universal_aa_warhead)`.
///
/// A boosted fighter whose own weapon is an airburst/low-direct-damage weapon
/// (`weapon_damage <= 5`, e.g. scripted dummy-damage `Damage=1`) or deals less than
/// [`DOGFIGHT_MIN_EFFECTIVE_DAMAGE`] against the target's armor (e.g. anti-armor
/// missiles against light jumpjet infantry armor) fires the
/// universal AA fallback instead: [`DOGFIGHT_FALLBACK_DAMAGE`] through the
/// 100%-verses `C4Warhead=`.
pub fn dogfight_damage_profile(weapon_damage: i32, verses_vs_target: f64) -> (i32, bool) {
    let effective = f64::from(weapon_damage.max(0)) * verses_vs_target.max(0.0);
    if weapon_damage <= 5 || effective < DOGFIGHT_MIN_EFFECTIVE_DAMAGE {
        (DOGFIGHT_FALLBACK_DAMAGE.max(weapon_damage), true)
    } else {
        (weapon_damage, false)
    }
}

/// Deterministic CAP orbit waypoint around `beacon_cell` so patrolling fighters
/// circle the contested airspace cleanly instead of stalling on one cell.
pub const fn orbit_cell_around(beacon_cell: (i32, i32), frame: u32, entity_id: u64) -> (i32, i32) {
    let phase = (((frame / 45) as usize).wrapping_add(entity_id as usize)) % CAP_ORBIT_OFFSETS.len();
    let (ox, oy) = CAP_ORBIT_OFFSETS[phase];
    (beacon_cell.0 + ox, beacon_cell.1 + oy)
}

/// Decision produced by [`evaluate_interception_order`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterceptOrder {
    /// Leave the aircraft/unit on its normal vanilla mission.
    None,
    /// Scramble and engage the highest-priority airborne enemy target.
    AttackAirTarget { target_id: u64 },
    /// Fly Combat Air Patrol (CAP) around an active `AirSuperiority` beacon.
    PatrolBeacon { beacon_id: u32, cell: (i32, i32) },
}

/// Pure interception & `AirSuperiority` patrol decision function.
pub fn evaluate_interception_order(
    entity_id: u64,
    interceptor_cell: (i32, i32),
    ammo: i32,
    type_ammo: i32,
    cap: InterceptorCapability,
    is_human: bool,
    allow_beacon_patrol: bool,
    frame: u32,
    state: &AiDoctrineState,
    threats: &[AirThreatCandidate],
) -> InterceptOrder {
    let air_beacons: Vec<AiTacticalBeacon> = if allow_beacon_patrol {
        state
            .beacons_of_kind(AiBeaconKind::AirSuperiority)
            .copied()
            .collect()
    } else {
        Vec::new()
    };
    let native_beacon_active =
        cap == InterceptorCapability::NativeAa && !is_human && !air_beacons.is_empty();
    if !can_intercept_under_state(cap, is_human, state) && !native_beacon_active {
        return InterceptOrder::None;
    }
    // Out-of-ammo aircraft must return to airfield to rearm first.
    if type_ammo > 0 && ammo == 0 {
        return InterceptOrder::None;
    }

    let mut best_target: Option<(i32, u64)> = None;
    for threat in threats {
        let dist_self = (threat.cell.0 - interceptor_cell.0)
            .abs()
            .max((threat.cell.1 - interceptor_cell.1).abs());
        let near_beacon = air_beacons.iter().any(|b| {
            (threat.cell.0 - b.cell.0)
                .abs()
                .max((threat.cell.1 - b.cell.1).abs())
                <= BEACON_INTERCEPT_RADIUS_CELLS
        });
        if dist_self > DEFAULT_INTERCEPT_RADIUS_CELLS && !near_beacon {
            continue;
        }
        let score = score_air_threat(threat, interceptor_cell, &air_beacons);
        if best_target.is_none_or(|(best_score, _)| score > best_score) {
            best_target = Some((score, threat.id));
        }
    }

    if let Some((_, target_id)) = best_target {
        return InterceptOrder::AttackAirTarget { target_id };
    }

    if allow_beacon_patrol
        && (can_intercept_under_state(cap, is_human, state) || native_beacon_active)
        && let Some(beacon) = state.pick_beacon_for_seed(AiBeaconKind::AirSuperiority, entity_id)
    {
        let orbit = orbit_cell_around(beacon.cell, frame, entity_id);
        return InterceptOrder::PatrolBeacon {
            beacon_id: beacon.id,
            cell: orbit,
        };
    }

    InterceptOrder::None
}

#[cfg(test)]
thread_local! {
    static TEST_INTERCEPTION_PRESETS: std::cell::RefCell<
        std::collections::BTreeMap<
            InternedId,
            &'static crate::sim::ai_doctrine::AiDoctrinePreset,
        >,
    > = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

#[cfg(test)]
struct TestInterceptionPresetGuard(InternedId);

#[cfg(test)]
impl Drop for TestInterceptionPresetGuard {
    fn drop(&mut self) {
        TEST_INTERCEPTION_PRESETS.with(|map| {
            map.borrow_mut().remove(&self.0);
        });
    }
}

#[cfg(test)]
fn set_test_interception_preset_for_house(
    owner: InternedId,
    preset: &'static crate::sim::ai_doctrine::AiDoctrinePreset,
) -> TestInterceptionPresetGuard {
    TEST_INTERCEPTION_PRESETS.with(|map| {
        map.borrow_mut().insert(owner, preset);
    });
    TestInterceptionPresetGuard(owner)
}

/// Whether `type_id` belongs to specialized hit-and-run or multi-sector gunship micro
/// (`preset.ext.is_special_micro_aircraft`) for `owner` and must never be scrambled
/// or commandeered by `air_interception`.
///
/// Takes narrow owners (`&AiDoctrineState`, `&Houses`) rather than `&Simulation` so
/// object-pass callers add zero world-taker entries.
fn is_owner_special_micro_aircraft(
    doctrine: &AiDoctrineState,
    houses: &crate::sim::houses::Houses,
    rules: &RuleSet,
    owner: InternedId,
    type_id: &str,
) -> bool {
    #[cfg(test)]
    if let Some(preset) = TEST_INTERCEPTION_PRESETS.with(|map| map.borrow().get(&owner).copied()) {
        return preset.ext.is_special_micro_aircraft(type_id);
    }
    let Some(idx) = AiDoctrineState::house_index_of(houses, owner) else {
        return false;
    };
    let Some(preset_id) = doctrine.house_doctrines.get(&idx) else {
        return false;
    };
    crate::sim::ai_doctrine::find_doctrine_preset_for_rules(preset_id, rules)
        .or_else(|| crate::sim::ai_doctrine::find_doctrine_preset(preset_id))
        .or_else(|| doctrine.doctrine_for_house(houses, owner))
        .is_some_and(|preset| preset.ext.is_special_micro_aircraft(type_id))
}

/// Whether `owner` should follow the player's `AirSuperiority` tactical beacons.
fn owner_follows_air_beacons(sim: &Simulation, owner: InternedId) -> bool {
    if owner_is_human(&sim.session, &sim.houses, owner) {
        return false;
    }
    let doctrine = sim.debug_tools.ai_doctrine();
    if let Some(idx) = AiDoctrineState::house_index_of(&sim.houses, owner)
        && let Some(allegiance) = doctrine.allegiance_for_house_idx(idx)
    {
        return allegiance == AiSpawnAllegiance::AllyHelper;
    }
    // Also honor legacy helper AI houses allied with the human player.
    crate::sim::cheats::trainer_is_dynamic_ai_house(&sim.debug_tools, owner)
        && sim
            .houses
            .in_order()
            .find(|h| h.is_controlled_by_human(sim.session.rule_policy()))
            .is_some_and(|human| {
                sim.house_alliances
                    .is_allied(&sim.interner, owner, human.name())
            })
}

/// Whether `id` is excluded from interception / CAP duty: EMP-disabled,
/// warping in, a scenario mission-only object, or locked into an `AirStrike`
/// squad (native airstrike link or the offline trainer's decapitation squad).
fn interceptor_duty_blocked(sim: &Simulation, id: u64) -> bool {
    let Some(entity) = sim.substrate.entities.get(id) else {
        return true;
    };
    sim.substrate.entities.is_under_emp(id)
        || entity.is_warping_in()
        || entity.is_mission_only()
        || is_air_strike_locked(sim, id)
}

/// Native `AirStrike` link or offline-trainer surgical `AirStrike` squad membership.
fn is_air_strike_locked(sim: &Simulation, id: u64) -> bool {
    sim.substrate
        .entities
        .get(id)
        .is_some_and(|e| e.seldom.airstrike.is_linked())
        || crate::sim::cheats::trainer_is_air_strike_squad_member(&sim.debug_tools, id)
}

/// Sight observers `(rx, ry, sight_cells)` of every live object `owner` fields.
/// A computer house keeps no client shroud map (only represented clients do),
/// so its knowledge of the battlefield is what its own objects can see.
fn owned_sight_observers(sim: &Simulation, owner: InternedId, rules: &RuleSet) -> Vec<(i32, i32, i32)> {
    let mut observers = Vec::new();
    for category in [
        EntityCategory::Unit,
        EntityCategory::Infantry,
        EntityCategory::Aircraft,
        EntityCategory::Structure,
    ] {
        for &oid in sim.substrate.entities.owned_ids(owner, category) {
            let Some(ent) = sim.substrate.entities.get(oid) else {
                continue;
            };
            if !ent.is_alive() || ent.in_limbo() || ent.death.is_dying() {
                continue;
            }
            let Some(obj) = sim.interner.object_type(ent.type_ref(), rules) else {
                continue;
            };
            if obj.sight <= 0 {
                continue;
            }
            observers.push((
                i32::from(ent.position.rx()),
                i32::from(ent.position.ry()),
                obj.sight,
            ));
        }
    }
    observers
}

/// Fog gate for interception threats: keep only threats whose cell `owner`
/// currently knows. A threat is known when the map-reveal trainer flag is on,
/// when `owner`'s (or an allied human's) shroud map shows objects on its cell
/// ([`crate::sim::vision::FogState::shows_objects_to`], the same check target
/// visibility uses), or when it is inside the sight radius of one of
/// `owner`'s own objects (computer houses have no shroud map).
fn retain_known_threats(
    sim: &Simulation,
    owner: InternedId,
    rules: &RuleSet,
    threats: &mut Vec<AirThreatCandidate>,
) {
    if threats.is_empty() || sim.debug_reveal_map() {
        return;
    }
    let terrain = sim.map.resolved_terrain.as_ref();
    let fog_of_war = sim.session.game_options().fog_of_war;
    let policy = sim.session.rule_policy();
    let mut viewers: Vec<InternedId> = vec![owner];
    for house in sim.houses.in_order() {
        let name = house.name();
        if name != owner
            && house.is_controlled_by_human(policy)
            && sim.house_alliances.is_allied(&sim.interner, owner, name)
        {
            viewers.push(name);
        }
    }
    let fog_shows = |cell: (i32, i32)| {
        let (Ok(rx), Ok(ry)) = (u16::try_from(cell.0), u16::try_from(cell.1)) else {
            return false;
        };
        viewers.iter().any(|&viewer| {
            sim.fog.shows_objects_to(
                viewer,
                rx,
                ry,
                sim.houses.requires_local_sight(viewer, fog_of_war),
                terrain,
            )
        })
    };
    let mut observers: Option<Vec<(i32, i32, i32)>> = None;
    threats.retain(|threat| {
        if fog_shows(threat.cell) {
            return true;
        }
        let observers = observers.get_or_insert_with(|| owned_sight_observers(sim, owner, rules));
        observers.iter().any(|&(ox, oy, sight)| {
            let dx = i64::from(threat.cell.0 - ox);
            let dy = i64::from(threat.cell.1 - oy);
            let r = i64::from(sight) + 1;
            dx * dx + dy * dy <= r * r
        })
    });
}

/// Collect hostile airborne entities visible/known to `owner` (fog gated by
/// [`retain_known_threats`]).
fn collect_air_threats(sim: &Simulation, owner: InternedId, rules: &RuleSet) -> Vec<AirThreatCandidate> {
    let terrain = sim.map.resolved_terrain.as_ref();
    let mut threats = Vec::new();
    for (tid, ent) in sim.substrate.entities.iter_sorted() {
        if !ent.is_alive() || ent.in_limbo() || ent.death.is_dying() {
            continue;
        }
        let t_owner = ent.owner();
        if t_owner == owner
            || sim
                .house_alliances
                .is_allied(&sim.interner, owner, t_owner)
        {
            continue;
        }
        if crate::sim::cheats::house_is_effective_passive(
            &sim.houses,
            &sim.interner,
            rules,
            t_owner,
        ) {
            continue;
        }
        if ent.cloak().is_some_and(|c| c.is_fully_cloaked()) {
            continue;
        }
        let Some(obj) = sim.interner.object_type(ent.type_ref(), rules) else {
            continue;
        };
        let fly_height = air_movement::current_fly_height(ent, terrain);
        if !is_airborne_enemy_type(obj, fly_height) {
            continue;
        }
        threats.push(AirThreatCandidate {
            id: tid,
            type_id: obj.id.clone(),
            cell: (i32::from(ent.position.rx()), i32::from(ent.position.ry())),
            cost: obj.cost,
            strength: obj.strength,
            build_limit: obj.build_limit,
            weapon_dps: estimate_object_weapon_dps(obj, rules),
            is_aircraft_category: ent.category() == EntityCategory::Aircraft,
        });
    }
    retain_known_threats(sim, owner, rules, &mut threats);
    threats
}

/// Select the first viable `Projectile.AA=yes` weapon slot (`0` or `1`) on `obj`
/// at `veterancy_rank` that has positive `Verses=` against `target_armor`.
fn select_native_aa_weapon<'a>(
    obj: &'a ObjectType,
    veterancy_rank: u16,
    target_armor: crate::rules::armor::ArmorId,
    rules: &'a RuleSet,
) -> Option<(i32, &'a crate::rules::weapon_type::WeaponType, f64)> {
    for slot in [0usize, 1usize] {
        let weapon_name = if combat_weapon::uses_elite_weapon(obj, veterancy_rank, slot) {
            obj.elite_weapon_at(slot)
        } else {
            obj.weapon_at(slot)
        };
        let Some(weapon) = weapon_name.and_then(|id| rules.weapon(id)) else {
            continue;
        };
        if is_non_dogfight_support_weapon(rules, weapon) {
            continue;
        }
        if !rules.weapon_projectile(weapon).is_some_and(|p| p.aa) {
            continue;
        }
        let verses = rules.weapon_warhead(weapon).map_or(1.0, |wh| {
            f64::from_bits(wh.interaction(target_armor).multiplier().bits())
        });
        if verses <= 0.0 {
            continue;
        }
        return Some((slot as i32, weapon, verses));
    }
    None
}

/// Hook called from [`crate::sim::aircraft::dispatch_mission`] on `Guard` / `Sticky` /
/// `AreaGuard` / `Patrol` / `Hunt` missions.
///
/// Returns `Some(delay_frames)` when an air-to-air interception or `AirSuperiority`
/// beacon patrol order was issued, or `None` to fall through to vanilla handling.
pub(crate) fn try_intercept_or_patrol(
    sim: &mut Simulation,
    id: u64,
    rules: &RuleSet,
    ctx: &mut ObjectAiCtx<'_>,
) -> Option<i32> {
    if sim.debug_session_context() != crate::sim::cheats::DebugSessionContext::Offline {
        return None;
    }
    let doctrine = sim.debug_tools.ai_doctrine();
    let has_air_beacon = doctrine
        .beacons_of_kind(AiBeaconKind::AirSuperiority)
        .next()
        .is_some();
    if !doctrine.allow_ai_fighter_aa && !doctrine.fighter_aa_boost && !has_air_beacon {
        return None;
    }

    let entity = sim.substrate.entities.get(id)?;
    if !entity.is_alive() || entity.in_limbo() || entity.death.is_dying() {
        return None;
    }
    if interceptor_duty_blocked(sim, id) {
        return None;
    }
    let owner = entity.owner();
    let is_human = owner_is_human(&sim.session, &sim.houses, owner);
    let obj = sim.interner.object_type(entity.type_ref(), rules)?;
    if !is_human
        && is_owner_special_micro_aircraft(doctrine, &sim.houses, rules, owner, &obj.id)
    {
        return None;
    }
    if !is_human
        && !obj.airport_bound
        && (obj.jumpjet || obj.speed_type == SpeedType::Hover)
        && is_hover_below_preservation_hp(entity.health.current(), obj.strength)
    {
        return None;
    }
    let cap = classify_interceptor(
        obj,
        rules,
        entity.is_mission_only(),
        is_air_strike_locked(sim, id),
    );
    let native_beacon_ok =
        cap == InterceptorCapability::NativeAa && !is_human && has_air_beacon && owner_follows_air_beacons(sim, owner);
    if !can_intercept_under_state(cap, is_human, doctrine) && !native_beacon_ok {
        return None;
    }

    let ammo = entity.ammo().map_or(-1, |a| a.current());
    let type_ammo = obj.ammo;
    // Wait on airfield while reloading below full ammo unless airborne with ammo.
    let airborne =
        air_movement::current_fly_height(entity, sim.map.resolved_terrain.as_ref()) > 0;
    if type_ammo > 0 && (ammo == 0 || (!airborne && ammo < type_ammo)) {
        return None;
    }

    let interceptor_cell = (i32::from(entity.position.rx()), i32::from(entity.position.ry()));
    let veterancy_rank = entity.veterancy.rank();
    let allow_beacon_patrol = owner_follows_air_beacons(sim, owner);
    let frame = sim.session.binary_frame();
    let mut threats = collect_air_threats(sim, owner, rules);
    if cap == InterceptorCapability::NativeAa {
        threats.retain(|threat| {
            sim.substrate
                .entities
                .get(threat.id)
                .and_then(|ent| sim.interner.object_type(ent.type_ref(), rules))
                .is_some_and(|target_obj| {
                    select_native_aa_weapon(obj, veterancy_rank, target_obj.armor_id(), rules)
                        .is_some()
                })
        });
    }
    let order = evaluate_interception_order(
        id,
        interceptor_cell,
        ammo,
        type_ammo,
        cap,
        is_human,
        allow_beacon_patrol,
        frame,
        sim.debug_tools.ai_doctrine(),
        &threats,
    );

    match order {
        InterceptOrder::None => None,
        InterceptOrder::AttackAirTarget { target_id } => {
            let chase = target_chase_cell(sim, target_id)?;
            let _ = sim.assign_target_represented(
                id,
                Some(TargetKind::Entity(target_id)),
                rules,
                &mut ctx.effects,
            );
            // A cell destination (never the airborne object itself) so the
            // interceptor actually takes off and chases.
            sim.assign_aircraft_destination(id, Some(chase), rules, &mut ctx.effects);
            crate::sim::mission::authority::queue_mission(
                &mut sim.substrate.entities,
                id,
                MissionType::Attack,
            );
            Some(1)
        }
        InterceptOrder::PatrolBeacon { cell, .. } => {
            let (clamped_x, clamped_y) = clamp_cell_to_map(cell, map_size(sim));
            let entity = sim.substrate.entities.get(id)?;
            // Avoid spamming destination if already patrolling right near the orbit cell.
            let dist = (interceptor_cell.0 - i32::from(clamped_x))
                .abs()
                .max((interceptor_cell.1 - i32::from(clamped_y)).abs());
            if dist <= 3 && entity.mission.current().known() == Some(MissionType::Patrol) {
                return None;
            }
            sim.assign_aircraft_destination(
                id,
                Some(NavTargetRef::cell(clamped_x, clamped_y)),
                rules,
                &mut ctx.effects,
            );
            crate::sim::mission::authority::queue_mission(
                &mut sim.substrate.entities,
                id,
                MissionType::Patrol,
            );
            Some(15)
        }
    }
}

/// Hook called from [`crate::sim::aircraft::dispatch_mission`] on `MissionType::Attack`
/// for [`InterceptorCapability::NativeAa`] and [`InterceptorCapability::BoostedFighter`]
/// aircraft targeting an airborne enemy.
///
/// Vanilla `AircraftClass::Assign_Destination` clears `NavCom` whenever an aircraft
/// targets an airborne (`is_high_flying`) object, causing vanilla `Mission_Attack`
/// to abort straight to state 10 (`Enter_Idle_Mode` / RTB) without firing a shot.
/// This handler steers both native `Projectile.AA=yes` interceptors (firing their
/// real AA weapon projectile via `FireVisit::Direct`) and boosted `Fighter=yes`
/// aircraft (when `AiDoctrineState::fighter_aa_boost` is enabled) into range of
/// airborne targets so they reliably engage and rearm.
pub(crate) fn try_execute_boosted_aa_strike(
    sim: &mut Simulation,
    id: u64,
    rules: &RuleSet,
    ctx: &mut ObjectAiCtx<'_>,
) -> Option<i32> {
    if sim.debug_session_context() != crate::sim::cheats::DebugSessionContext::Offline {
        return None;
    }
    let entity = sim.substrate.entities.get(id)?;
    if !entity.is_alive() || entity.in_limbo() || entity.death.is_dying() {
        return None;
    }
    // EMP-disabled / warping-in shooters and AirStrike squad members never
    // dogfight; vanilla handles (or suppresses) them.
    if interceptor_duty_blocked(sim, id) {
        return None;
    }
    let obj = sim.interner.object_type(entity.type_ref(), rules)?;
    let shooter_owner = entity.owner();
    if !owner_is_human(&sim.session, &sim.houses, shooter_owner)
        && is_owner_special_micro_aircraft(
            sim.debug_tools.ai_doctrine(),
            &sim.houses,
            rules,
            shooter_owner,
            &obj.id,
        )
    {
        return None;
    }
    let cap = classify_interceptor(
        obj,
        rules,
        entity.is_mission_only(),
        is_air_strike_locked(sim, id),
    );
    let is_human = owner_is_human(&sim.session, &sim.houses, shooter_owner);
    if !can_intercept_under_state(cap, is_human, sim.debug_tools.ai_doctrine()) {
        return None;
    }
    let Some(TargetKind::Entity(target_id)) = entity.attack_target.target() else {
        return None;
    };
    let target = sim.substrate.entities.get(target_id)?;
    if !target.is_alive() || target.in_limbo() || target.death.is_dying() {
        return None;
    }
    // Only hostile targets: friendly/allied targets fall back to vanilla.
    let target_owner = target.owner();
    if target_owner == shooter_owner
        || sim
            .house_alliances
            .is_allied(&sim.interner, shooter_owner, target_owner)
    {
        return None;
    }
    // A fully cloaked target cannot be dogfought: drop it.
    if target.cloak().is_some_and(|c| c.is_fully_cloaked()) {
        let _ = sim.assign_target_represented(id, None, rules, &mut ctx.effects);
        return Some(1);
    }
    let target_obj = sim.interner.object_type(target.type_ref(), rules)?;
    let target_height =
        air_movement::current_fly_height(target, sim.map.resolved_terrain.as_ref());
    if !is_airborne_enemy_type(target_obj, target_height) {
        // Ground target -> run untouched vanilla bombing/strafing attack state machine!
        return None;
    }

    let target_armor = target_obj.armor_id();
    let owner = entity.owner();
    let veterancy_rank = entity.veterancy.rank();
    let ammo = entity.ammo().map_or(-1, |a| a.current());
    if obj.ammo > 0 && ammo == 0 {
        let _ = sim.assign_target_represented(id, None, rules, &mut ctx.effects);
        crate::sim::aircraft::enter_idle_mode_for(sim, id, rules, &mut ctx.effects);
        return Some(1);
    }

    let native_aa_selection = if cap == InterceptorCapability::NativeAa {
        let Some(sel) = select_native_aa_weapon(obj, veterancy_rank, target_armor, rules) else {
            let _ = sim.assign_target_represented(id, None, rules, &mut ctx.effects);
            crate::sim::aircraft::enter_idle_mode_for(sim, id, rules, &mut ctx.effects);
            return Some(1);
        };
        Some(sel)
    } else {
        None
    };

    let weapon = if let Some((_, w, _)) = native_aa_selection {
        w
    } else {
        let primary = combat_weapon::primary_for_tier(obj, veterancy_rank)
            .and_then(|name| rules.weapon(name))
            .or_else(|| obj.primary().and_then(|name| rules.weapon(name)))
            .filter(|w| !is_non_dogfight_support_weapon(rules, w));
        let secondary = obj
            .weapon_at(1)
            .and_then(|name| rules.weapon(name))
            .filter(|w| !is_non_dogfight_support_weapon(rules, w));
        primary.or(secondary)?
    };

    // Never fire while still grounded / taking off from the pad: steer toward
    // the target's cell so the fighter lifts off first.
    let airborne =
        air_movement::current_fly_height(entity, sim.map.resolved_terrain.as_ref()) > 0;
    if !airborne {
        let chase = target_chase_cell(sim, target_id)?;
        sim.assign_aircraft_destination(id, Some(chase), rules, &mut ctx.effects);
        return Some(4);
    }

    let effective_range = if native_aa_selection.is_some() {
        weapon.range_leptons.max(5 * 256)
    } else {
        weapon.range_leptons.max(7 * 256)
    };
    let dist_leptons = crate::sim::combat::object_distance_to(
        id,
        &TargetKind::Entity(target_id),
        &sim.substrate.entities,
        &sim.terrain_objects,
        &sim.projectiles,
        sim.map.resolved_terrain.as_ref(),
    )
    .unwrap_or(i32::MAX);

    if dist_leptons > effective_range {
        // Chase the airborne target's live cell dynamically.
        let chase = target_chase_cell(sim, target_id)?;
        sim.assign_aircraft_destination(id, Some(chase), rules, &mut ctx.effects);
        return Some(4);
    }

    // Honor the weapon rearm countdown (`+0x2EC`): stay on the target's cell
    // without firing until the ROF timer expires.
    let fire_frame = sim.session.binary_frame() as i32;
    let rearm_remaining = sim
        .substrate
        .entities
        .get(id)
        .map_or(0, |e| e.seldom.rearm_timer.remaining(fire_frame));
    if rearm_remaining > 0 {
        if let Some(chase) = target_chase_cell(sim, target_id) {
            sim.assign_aircraft_destination(id, Some(chase), rules, &mut ctx.effects);
        }
        return Some(rearm_remaining.max(1));
    }

    if let Some((weapon_index, native_weapon, _)) = native_aa_selection {
        let rof_delay = crate::sim::cheats::trainer_scale_rof(
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            owner,
            id,
            native_weapon.rof,
        )
        .max(1);
        sim.commit_fire_visit(
            crate::sim::combat::world_fire::FireVisit::Direct {
                id,
                target: TargetKind::Entity(target_id),
                weapon_index,
            },
            rules,
            ctx.overlay_registry,
            &mut ctx.effects,
        );
        let flags = sim.cheat_flags();
        let is_human = owner_is_human(&sim.session, &sim.houses, owner);
        let keep_ammo = flags.infinite_ammo || (is_human && flags.air_no_reload);
        if !keep_ammo
            && obj.ammo > 0
            && let Some(ent) = sim.substrate.entities.get_mut(id)
            && let Some(a) = ent.ammo_mut()
            && a.current() > 0
        {
            a.add(-1);
        }
        let dry = sim
            .substrate
            .entities
            .get(id)
            .and_then(|e| e.ammo())
            .is_some_and(|a| obj.ammo > 0 && a.current() == 0);
        if dry {
            let _ = sim.assign_target_represented(id, None, rules, &mut ctx.effects);
            crate::sim::aircraft::enter_idle_mode_for(sim, id, rules, &mut ctx.effects);
            return Some(1);
        }
        return Some(rof_delay);
    }

    // Within intercept firing envelope: deliver dogfight AA strike!
    let (eff_blow, eff_warhead) = resolve_effective_weapon_blow(rules, weapon);
    let own_warhead = eff_warhead.or_else(|| rules.weapon_warhead(weapon));
    let verses_vs_target = own_warhead.map_or(1.0, |wh| {
        f64::from_bits(wh.interaction(target_armor).multiplier().bits())
    });
    let (raw_damage, use_fallback) =
        dogfight_damage_profile(eff_blow.max(weapon.damage), verses_vs_target);
    let fallback_name = [rules.bridge_warheads.c4_name.as_str(), "Super", "SUPER"]
        .into_iter()
        .find(|name| rules.warhead(name).is_some());
    let warhead_name = if use_fallback
        && let Some(fb) = fallback_name
    {
        fb
    } else {
        own_warhead
            .map(|wh| wh.id.as_str())
            .or(weapon.warhead.as_deref())
            .or(fallback_name)
            .unwrap_or(rules.bridge_warheads.c4_name.as_str())
    };
    let warhead_ref = sim.interner.intern(warhead_name);
    let rof_delay = crate::sim::cheats::trainer_scale_rof(
        &sim.session,
        &sim.debug_tools,
        &sim.houses,
        owner,
        id,
        weapon.rof,
    )
    .max(1);
    let report_sound = weapon.report.first().cloned();
    let impact_anim = own_warhead.and_then(|wh| wh.anim_list.first().cloned());

    // Audible + visible feedback: the weapon's own `Report=` at the fighter and
    // its warhead's first `AnimList=` explosion at the target.
    if let Some(report) = report_sound.as_deref()
        && let Some(shooter) = sim.substrate.entities.get(id)
    {
        let event = crate::sim::world::SimSoundEvent::voc_at_location(
            rules.sound_name(report),
            shooter,
            sim.map.resolved_terrain.as_ref(),
        );
        sim.sound_events.emit(event);
    }
    if let Some(anim) = impact_anim.as_deref()
        && let Some(target) = sim.substrate.entities.get(target_id)
    {
        let at = crate::sim::movement::ground_pose::object_get_coords(
            target,
            sim.map.resolved_terrain.as_ref(),
        );
        let anim_type = sim.interner.intern(anim);
        let _ = sim.spawn_owned_anim(
            rules,
            anim_type,
            crate::sim::anim_class::AnimWorldCoord {
                x: at.x,
                y: at.y,
                z: at.z,
            },
            owner,
            None,
            Some(id),
        );
    }

    let event = EntityDamageEvent::direct_receiver(
        target_id,
        raw_damage,
        0,
        id,
        Some(owner),
        warhead_ref,
        ReceiverCallFlags {
            ignore_defenses: false,
            arg6: false,
        },
    );
    sim.commit_direct_damage_receiver(rules, ctx.overlay_registry, event, &mut ctx.effects);

    // Start the rearm countdown exactly as FireAt does after GetROF.
    if let Some(ent) = sim.substrate.entities.get_mut(id) {
        ent.rearm_after_fire(fire_frame, rof_delay);
    }

    // Consume 1 ammo unless unlimited/no-reload applies.
    let flags = sim.cheat_flags();
    let is_human = owner_is_human(&sim.session, &sim.houses, owner);
    let keep_ammo = flags.infinite_ammo || (is_human && flags.air_no_reload);
    if !keep_ammo
        && obj.ammo > 0
        && let Some(ent) = sim.substrate.entities.get_mut(id)
        && let Some(a) = ent.ammo_mut()
        && a.current() > 0
    {
        a.add(-1);
    }

    // Re-check ammo/target after firing; return to airfield if dry.
    let dry = sim
        .substrate
        .entities
        .get(id)
        .and_then(|e| e.ammo())
        .is_some_and(|a| obj.ammo > 0 && a.current() == 0);
    if dry {
        let _ = sim.assign_target_represented(id, None, rules, &mut ctx.effects);
        crate::sim::aircraft::enter_idle_mode_for(sim, id, rules, &mut ctx.effects);
        return Some(1);
    }

    Some(rof_delay)
}

/// Scramble idle/guarding AA-capable JumpJet gunships & mobile AA units of `owner`
/// to intercept enemy aircraft or patrol active [`AiBeaconKind::AirSuperiority`] beacons.
///
/// Returns the number of units issued an interception or CAP patrol order.
pub fn tick_unit_aa_interception(
    sim: &mut Simulation,
    owner: InternedId,
    rules: &RuleSet,
    effects: &mut FrameEffects<'_>,
) -> usize {
    if sim.debug_session_context() != crate::sim::cheats::DebugSessionContext::Offline {
        return 0;
    }
    let doctrine = sim.debug_tools.ai_doctrine().clone();
    let has_air_beacon = doctrine
        .beacons_of_kind(AiBeaconKind::AirSuperiority)
        .next()
        .is_some();
    if !doctrine.allow_ai_fighter_aa && !doctrine.fighter_aa_boost && !has_air_beacon {
        return 0;
    }
    let is_human = owner_is_human(&sim.session, &sim.houses, owner);
    if is_human {
        return 0;
    }

    let allow_beacon_patrol = owner_follows_air_beacons(sim, owner);
    let threats = collect_air_threats(sim, owner, rules);
    if threats.is_empty() && (!allow_beacon_patrol || doctrine.beacons_of_kind(AiBeaconKind::AirSuperiority).next().is_none()) {
        return 0;
    }

    let frame = sim.session.binary_frame();
    let bounds = map_size(sim);
    // Vehicles (JumpJet gunships, mobile AA) AND infantry (Rocketeers `JUMPJET`,
    // `GGI`, `FLAKT`, aerial jumpjets) both intercept and patrol.
    let mut unit_ids: Vec<u64> = sim
        .substrate
        .entities
        .owned_ids(owner, EntityCategory::Unit)
        .to_vec();
    unit_ids.extend_from_slice(
        sim.substrate
            .entities
            .owned_ids(owner, EntityCategory::Infantry),
    );

    let mut issued = 0usize;
    for uid in unit_ids {
        let Some(ent) = sim.substrate.entities.get(uid) else {
            continue;
        };
        if !ent.is_alive() || ent.in_limbo() || ent.death.is_dying() {
            continue;
        }
        // Only task idle/guarding/area-guarding units without an existing live target.
        let mission = ent.mission.current().known();
        if !matches!(
            mission,
            Some(MissionType::Guard | MissionType::AreaGuard | MissionType::Patrol)
        ) {
            continue;
        }
        if ent.attack_target.target().is_some() {
            continue;
        }
        // EMP-disabled, warping-in, mission-only and AirStrike-squad units
        // never get pulled onto interception / CAP duty.
        if interceptor_duty_blocked(sim, uid)
            || sim.is_general_ai_special_controlled_unit(uid, rules)
        {
            continue;
        }
        let Some(obj) = sim.interner.object_type(ent.type_ref(), rules) else {
            continue;
        };
        if is_owner_special_micro_aircraft(&doctrine, &sim.houses, rules, owner, &obj.id) {
            continue;
        }
        if !obj.airport_bound
            && (obj.jumpjet || obj.speed_type == SpeedType::Hover)
            && is_hover_below_preservation_hp(ent.health.current(), obj.strength)
        {
            continue;
        }
        let air_strike_locked = is_air_strike_locked(sim, uid);
        let cap = classify_interceptor(obj, rules, ent.is_mission_only(), air_strike_locked);
        // Also allow dedicated ground mobile AA units (e.g. Flak Track, Gatling
        // Tank, Flak Trooper) to respond to AirSuperiority beacons. Only a
        // primary AA weapon qualifies (secondary-only AA such as the IFV's
        // swap weapon does not), and economy / deployer / support units stay
        // on their vanilla duty.
        let has_ground_aa = cap == InterceptorCapability::None
            && allow_beacon_patrol
            && !obj.harvester
            && !obj.resource_gatherer
            && obj.deploys_into.is_none()
            && !ent.is_mission_only()
            && !air_strike_locked
            && obj
                .primary()
                .and_then(|w| rules.weapon(w))
                .is_some_and(|w| {
                    !is_non_dogfight_support_weapon(rules, w)
                        && rules
                            .weapon_projectile(w)
                            .is_some_and(|p| p.aa || p.aa_only)
                });

        let effective_cap = if has_ground_aa {
            InterceptorCapability::NativeAa
        } else {
            cap
        };

        let unit_cell = (i32::from(ent.position.rx()), i32::from(ent.position.ry()));
        let ammo = ent.ammo().map_or(-1, |a| a.current());
        let order = evaluate_interception_order(
            uid,
            unit_cell,
            ammo,
            obj.ammo,
            effective_cap,
            false,
            allow_beacon_patrol,
            frame,
            &doctrine,
            &threats,
        );

        match order {
            InterceptOrder::None => {}
            InterceptOrder::AttackAirTarget { target_id } => {
                let _ = sim.assign_target_represented(
                    uid,
                    Some(TargetKind::Entity(target_id)),
                    rules,
                    effects,
                );
                crate::sim::mission::authority::queue_mission(
                    &mut sim.substrate.entities,
                    uid,
                    MissionType::Attack,
                );
                issued += 1;
            }
            InterceptOrder::PatrolBeacon { cell, .. } => {
                let (cx, cy) = clamp_cell_to_map(cell, bounds);
                let dist = (unit_cell.0 - i32::from(cx))
                    .abs()
                    .max((unit_cell.1 - i32::from(cy)).abs());
                if dist > 6 {
                    sim.team_member_set_destination(
                        uid,
                        Some(crate::sim::teams::TeamTarget::Cell {
                            x: cx as i16,
                            y: cy as i16,
                        }),
                        rules,
                    );
                    sim.team_member_queue_mission(uid, MissionType::AttackMove, rules);
                    sim.apply_call_follow_ups(rules, effects);
                    issued += 1;
                }
            }
        }
    }
    issued
}

#[cfg(all(test, tests_sim_a_b))]
mod tests {
    use super::*;

    fn threat(id: u64, type_id: &str, cell: (i32, i32), cost: i32, strength: i32) -> AirThreatCandidate {
        AirThreatCandidate {
            id,
            type_id: type_id.to_string(),
            cell,
            cost,
            strength,
            build_limit: 0,
            weapon_dps: 0,
            is_aircraft_category: true,
        }
    }

    #[test]
    fn kirov_and_air_beacon_intruders_win_priority_scoring() {
        let mut state = AiDoctrineState::default();
        let beacon = state
            .add_beacon(AiBeaconKind::AirSuperiority, (50, 50))
            .unwrap();
        let fighter = threat(1, "ORCA", (12, 12), 1200, 150);
        let kirov = threat(2, "ZEP", (20, 20), 2000, 2000);
        let intruder = threat(3, "BEAG", (52, 49), 1200, 180);

        let s_fighter = score_air_threat(&fighter, (10, 10), &[beacon]);
        let s_kirov = score_air_threat(&kirov, (10, 10), &[beacon]);
        let s_intruder = score_air_threat(&intruder, (10, 10), &[beacon]);

        assert!(s_kirov > s_fighter, "Kirov ({s_kirov}) must outrank Harrier ({s_fighter})");
        assert!(
            s_intruder > s_fighter,
            "AirSuperiority beacon intruder ({s_intruder}) must outrank distant fighter"
        );
    }

    #[test]
    fn boosted_fighter_scrambles_only_when_fighter_aa_boost_enabled() {
        let mut state = AiDoctrineState::default();
        state.allow_ai_fighter_aa = true;
        state.fighter_aa_boost = false;
        let threats = vec![threat(10, "ZEP", (25, 25), 2000, 2000)];

        // BoostedFighter stays inactive when fighter_aa_boost is OFF.
        let off = evaluate_interception_order(
            1,
            (20, 20),
            2,
            2,
            InterceptorCapability::BoostedFighter,
            false,
            true,
            100,
            &state,
            &threats,
        );
        assert_eq!(off, InterceptOrder::None);

        // NativeAa scrambles when allow_ai_fighter_aa is ON!
        let native = evaluate_interception_order(
            1,
            (20, 20),
            2,
            2,
            InterceptorCapability::NativeAa,
            false,
            true,
            100,
            &state,
            &threats,
        );
        assert_eq!(native, InterceptOrder::AttackAirTarget { target_id: 10 });

        // Enabling fighter_aa_boost unlocks BoostedFighter scrambling!
        state.fighter_aa_boost = true;
        let on = evaluate_interception_order(
            1,
            (20, 20),
            2,
            2,
            InterceptorCapability::BoostedFighter,
            false,
            true,
            100,
            &state,
            &threats,
        );
        assert_eq!(on, InterceptOrder::AttackAirTarget { target_id: 10 });

        // Out of ammo refuses scramble so aircraft returns to airfield.
        let dry = evaluate_interception_order(
            1,
            (20, 20),
            0,
            2,
            InterceptorCapability::BoostedFighter,
            false,
            true,
            100,
            &state,
            &threats,
        );
        assert_eq!(dry, InterceptOrder::None);
    }

    #[test]
    fn fighters_distribute_patrol_across_multiple_air_superiority_beacons() {
        let mut state = AiDoctrineState::default();
        state.fighter_aa_boost = true;
        let b1 = state
            .add_beacon(AiBeaconKind::AirSuperiority, (30, 30))
            .unwrap();
        let b2 = state
            .add_beacon(AiBeaconKind::AirSuperiority, (80, 80))
            .unwrap();
        // Ground beacon must NOT attract CAP fighters.
        let _g1 = state
            .add_beacon(AiBeaconKind::GroundAttack, (10, 10))
            .unwrap();

        let o1 = evaluate_interception_order(
            0,
            (10, 10),
            2,
            2,
            InterceptorCapability::BoostedFighter,
            false,
            true,
            90,
            &state,
            &[],
        );
        let o2 = evaluate_interception_order(
            1,
            (10, 10),
            2,
            2,
            InterceptorCapability::BoostedFighter,
            false,
            true,
            90,
            &state,
            &[],
        );
        match (o1, o2) {
            (
                InterceptOrder::PatrolBeacon { beacon_id: id1, .. },
                InterceptOrder::PatrolBeacon { beacon_id: id2, .. },
            ) => {
                assert_eq!(id1, b1.id);
                assert_eq!(id2, b2.id);
            }
            other => panic!("expected PatrolBeacon orders, got {other:?}"),
        }
    }

    #[test]
    fn classify_interceptor_distinguishes_native_aa_boosted_fighter_and_non_interceptors() {
        let ini = "\
[Countries]
0=Americans
[Warheads]
0=WH
[WH]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=AGPROJ
1=AAPROJ
[AGPROJ]
AG=yes
AA=no
[AAPROJ]
AG=yes
AA=yes
[WeaponTypes]
0=MAVERICK
1=AAMISSILE
[MAVERICK]
Damage=80
Range=6
ROF=20
Warhead=WH
Projectile=AGPROJ
[AAMISSILE]
Damage=70
Range=8
ROF=20
Warhead=WH
Projectile=AAPROJ
[AircraftTypes]
0=ORCA
1=AAJET
2=CARGO
[ORCA]
Fighter=yes
Strength=150
Primary=MAVERICK
Ammo=2
[AAJET]
Fighter=yes
Strength=180
Primary=AAMISSILE
Ammo=4
[CARGO]
Strength=200
[VehicleTypes]
0=JJVEH
1=MTNK
[JJVEH]
JumpJet=yes
Strength=220
Primary=AAMISSILE
[MTNK]
Strength=300
Primary=MAVERICK
";
        let rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(ini))
            .expect("rules");
        assert_eq!(
            classify_interceptor(rules.object("ORCA").unwrap(), &rules, false, false),
            InterceptorCapability::BoostedFighter
        );
        assert_eq!(
            classify_interceptor(rules.object("AAJET").unwrap(), &rules, false, false),
            InterceptorCapability::NativeAa
        );
        assert_eq!(
            classify_interceptor(rules.object("JJVEH").unwrap(), &rules, false, false),
            InterceptorCapability::NativeAa
        );
        assert_eq!(
            classify_interceptor(rules.object("CARGO").unwrap(), &rules, false, false),
            InterceptorCapability::None
        );
        assert_eq!(
            classify_interceptor(rules.object("MTNK").unwrap(), &rules, false, false),
            InterceptorCapability::None
        );
        // Loaner / airstrike aircraft are never hijacked for CAP.
        assert_eq!(
            classify_interceptor(rules.object("ORCA").unwrap(), &rules, true, false),
            InterceptorCapability::None
        );
        assert_eq!(
            classify_interceptor(rules.object("AAJET").unwrap(), &rules, false, true),
            InterceptorCapability::None
        );
    }

    #[test]
    fn classify_interceptor_excludes_support_temporal_and_mind_control_aircraft() {
        let ini = "\
[Countries]
0=Americans
[Warheads]
0=WH
1=TEMPWH
2=MCWH
[WH]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[TEMPWH]
Temporal=yes
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[MCWH]
MindControl=yes
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=AGPROJ
[AGPROJ]
AG=yes
AA=no
[WeaponTypes]
0=GUN
1=TEMPGUN
2=MCGUN
[GUN]
Damage=80
Range=6
ROF=20
Warhead=WH
Projectile=AGPROJ
[TEMPGUN]
Damage=50
Range=6
ROF=20
Warhead=TEMPWH
Projectile=AGPROJ
[MCGUN]
Damage=1
Range=6
ROF=20
Warhead=MCWH
Projectile=AGPROJ
[AircraftTypes]
0=SUPPJET
1=MINDJET
2=SPYP
3=TEMPJET
4=MCJET
[SUPPJET]
Fighter=yes
Strength=150
Primary=TEMPGUN
Ammo=2
[MINDJET]
Fighter=yes
Strength=150
Primary=MCGUN
Ammo=2
[CAMGUN]
Damage=0
Camera=yes
Projectile=P_NORMAL
Warhead=W_NORMAL
[SPYP]
Fighter=yes
Strength=150
Primary=CAMGUN
Ammo=2
[TEMPJET]
Fighter=yes
Strength=150
Primary=TEMPGUN
Ammo=2
[MCJET]
Fighter=yes
Strength=150
Primary=MCGUN
Ammo=2
";
        let rules = RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(ini))
            .expect("rules");
        for id in ["SUPPJET", "MINDJET", "SPYP", "TEMPJET", "MCJET"] {
            assert_eq!(
                classify_interceptor(rules.object(id).unwrap(), &rules, false, false),
                InterceptorCapability::None,
                "support/utility aircraft {id} must not be classified as dogfight interceptor"
            );
        }
    }

    #[test]
    fn dogfight_damage_profile_handles_dummy_damage_and_low_verses_targets() {
        // Dummy-damage fighter weapon (Damage=1, low verses) must fall back to real dogfight damage.
        assert_eq!(dogfight_damage_profile(1, 0.03), (DOGFIGHT_FALLBACK_DAMAGE, true));
        // StrikeJet vs light JumpJet armor (160 * 0.15 = 24 < 85) keeps native 160 dmg via C4/Super warhead.
        assert_eq!(dogfight_damage_profile(160, 0.15), (160, true));
        // Strong AA/fighter strike with high effective damage keeps native weapon + warhead.
        assert_eq!(dogfight_damage_profile(120, 1.0), (120, false));
    }

    #[test]
    fn clamp_cell_to_map_bounds_enforces_safe_interior() {
        assert_eq!(clamp_cell_to_map((0, -5), Some((64, 64))), (1, 1));
        assert_eq!(clamp_cell_to_map((100, 70), Some((64, 64))), (62, 62));
        assert_eq!(clamp_cell_to_map((30, 40), Some((64, 64))), (30, 40));
    }

    #[test]
    fn live_boosted_fighter_chases_cell_does_not_fire_grounded_and_damages_kirov_airborne() {
        use crate::rules::ini_parser::IniFile;
        use crate::sim::cheats::DebugSessionContext;
        use crate::sim::house_state::HouseState;
        use crate::sim::world::ObjectAiCtx;

        let ini = "\
[CombatDamage]
C4Warhead=SUPER
[Countries]
0=Americans
1=Russians
[Americans]
Side=GDI
[Russians]
Side=Nod
[Warheads]
0=LOWWH
1=SUPER
[LOWWH]
Verses=3%,3%,3%,3%,3%,3%,3%,3%,3%,3%,3%
[SUPER]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=AGPROJ
1=AAPROJ
[AGPROJ]
AG=yes
AA=no
[AAPROJ]
AG=yes
AA=yes
[WeaponTypes]
0=JETWPN
1=AAMISSILE
[JETWPN]
Damage=1
Range=8
ROF=20
Warhead=LOWWH
Projectile=AGPROJ
Report=JetFire
[AAMISSILE]
Damage=70
Range=8
ROF=20
Warhead=SUPER
Projectile=AAPROJ
[AircraftTypes]
0=JET1
1=ZEP
[JET1]
Fighter=yes
Landable=yes
Selectable=yes
Strength=180
Cost=1200
Sight=12
Speed=12
Primary=JETWPN
Ammo=2
Owner=Americans,Russians
Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}
MovementZone=Fly
[ZEP]
Strength=2000
Cost=2000
Sight=12
Speed=5
JumpJet=yes
Owner=Americans,Russians
Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}
MovementZone=Fly
[InfantryTypes]
0=JUMPJET
[JUMPJET]
Strength=125
Cost=600
Sight=8
Speed=8
JumpJet=yes
Primary=AAMISSILE
Owner=Americans,Russians
Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}
MovementZone=Fly
[Clear]
Buildable=yes
";
        let rules = RuleSet::from_ini(&IniFile::from_str(ini)).expect("rules");
        let mut sim = Simulation::with_seed(11);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.session.set_game_mode(crate::sim::scenario_session::ScenarioGameMode::Skirmish);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);

        let us = sim.interner.intern("Americans");
        let su = sim.interner.intern("Russians");
        sim.houses
            .register(HouseState::new(us, 0, Some(us), true, 10_000, 10));
        sim.houses
            .register(HouseState::new(su, 1, Some(su), false, 10_000, 10));
        sim.session.set_current_house_for_test(Some(us));

        sim.trainer_update_ai_doctrine(|d| {
            d.allow_ai_fighter_aa = true;
            d.fighter_aa_boost = true;
        })
        .unwrap();

        // Grounded JET1 (height 0) vs airborne ZEP (height 500).
        let jet1_id = sim.spawn_object("JET1", "Americans", 12, 12, 0, &rules).unwrap();
        let zep_id = sim.spawn_object("ZEP", "Russians", 16, 12, 0, &rules).unwrap();
        sim.substrate.entities.get_mut(zep_id).unwrap().position.put_z(500);

        {
            let mut ctx = ObjectAiCtx {
                effects: FrameEffects::empty(),
                overlay_registry: None,
            };
            let scrambled = try_intercept_or_patrol(&mut sim, jet1_id, &rules, &mut ctx);
            assert!(scrambled.is_some(), "boosted JET1 must scramble against airborne ZEP");
        }
        let jet1 = sim.substrate.entities.get(jet1_id).unwrap();
        assert_eq!(jet1.attack_target.target(), Some(TargetKind::Entity(zep_id)));
        assert_eq!(
            jet1.navigation.nav_com(),
            Some(NavTargetRef::cell(16, 12)),
            "destination must be a cell (not airborne object) so fly_orders lifts off"
        );

        // Grounded JET1 must NOT fire while height == 0.
        let zep_hp_before = sim.substrate.entities.get(zep_id).unwrap().health.current();
        {
            let mut ctx = ObjectAiCtx {
                effects: FrameEffects::empty(),
                overlay_registry: None,
            };
            let wait = try_execute_boosted_aa_strike(&mut sim, jet1_id, &rules, &mut ctx);
            assert_eq!(wait, Some(4));
        }
        assert_eq!(
            sim.substrate.entities.get(zep_id).unwrap().health.current(),
            zep_hp_before,
            "grounded fighter must not fire AA before lifting off"
        );

        // Once airborne in range, JET1 deals real fallback AA damage (>= 80), consumes ammo, emits sound.
        sim.substrate.entities.get_mut(jet1_id).unwrap().position.put_z(500);
        sim.sound_events.clear_for_test();
        {
            let mut ctx = ObjectAiCtx {
                effects: FrameEffects::empty(),
                overlay_registry: None,
            };
            let rof = try_execute_boosted_aa_strike(&mut sim, jet1_id, &rules, &mut ctx);
            assert_eq!(rof, Some(20));
        }
        let zep_hp_after = sim.substrate.entities.get(zep_id).unwrap().health.current();
        assert!(
            zep_hp_before - zep_hp_after >= 80,
            "JET1 dogfight fallback must deal >= 80 AA damage (before={zep_hp_before}, after={zep_hp_after})"
        );
        assert_eq!(
            sim.substrate.entities.get(jet1_id).unwrap().ammo().unwrap().current(),
            1,
            "boosted AA strike must consume 1 ammo"
        );
        assert!(
            !sim.sound_events.take_for_test().is_empty(),
            "boosted AA strike must emit weapon report sound"
        );

        // Infantry JumpJet (JUMPJET) owned by enemy AI must intercept human airborne ZEP via tick_unit_aa_interception.
        let us_zep = sim.spawn_object("ZEP", "Americans", 20, 20, 0, &rules).unwrap();
        sim.substrate.entities.get_mut(us_zep).unwrap().position.put_z(500);
        let su_jj = sim.spawn_object("JUMPJET", "Russians", 18, 20, 0, &rules).unwrap();
        let mut effects = FrameEffects::empty();
        let issued = tick_unit_aa_interception(&mut sim, su, &rules, &mut effects);
        assert!(issued >= 1, "infantry JUMPJET must be tasked by tick_unit_aa_interception");
        assert_eq!(
            sim.substrate.entities.get(su_jj).unwrap().attack_target.target(),
            Some(TargetKind::Entity(us_zep))
        );
    }

    #[test]
    fn native_aa_fighter_engages_airborne_target_under_default_doctrine_and_boosted_skips_cap_when_off() {
        use crate::rules::ini_parser::IniFile;
        use crate::sim::cheats::DebugSessionContext;
        use crate::sim::house_state::HouseState;
        use crate::sim::world::ObjectAiCtx;

        let mut state = AiDoctrineState::default();
        state.allow_ai_fighter_aa = true;
        state.fighter_aa_boost = false;
        let _beacon = state
            .add_beacon(AiBeaconKind::AirSuperiority, (30, 30))
            .unwrap();
        // BoostedFighter must NOT scramble even to PatrolBeacon when fighter_aa_boost is false.
        assert_eq!(
            evaluate_interception_order(
                1,
                (10, 10),
                2,
                2,
                InterceptorCapability::BoostedFighter,
                false,
                true,
                90,
                &state,
                &[],
            ),
            InterceptOrder::None
        );

        // Camera reconnaissance aircraft must never classify as an interceptor.
        let ini = "\
[CombatDamage]
C4Warhead=SUPER
[Countries]
0=Americans
1=Russians
[Warheads]
0=SUPER
[SUPER]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=AAPROJ
[AAPROJ]
AG=yes
AA=yes
Inviso=yes
[WeaponTypes]
0=AAMISSILE
1=RECONCAM
[AAMISSILE]
Damage=95
Range=8
ROF=18
Warhead=SUPER
Projectile=AAPROJ
[RECONCAM]
Damage=0
Range=6
ROF=30
Camera=yes
Warhead=SUPER
Projectile=AAPROJ
[AircraftTypes]
0=AA_INTERCEPTOR
1=RECON_PLANE
2=HEAVY_BLIMP
[AA_INTERCEPTOR]
Fighter=yes
Landable=yes
Selectable=yes
Strength=180
Cost=1200
Sight=12
Speed=14
Primary=AAMISSILE
Ammo=3
Owner=Americans,Russians
Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}
MovementZone=Fly
[RECON_PLANE]
Fighter=yes
Strength=150
Primary=RECONCAM
Ammo=1
[HEAVY_BLIMP]
Strength=2000
Cost=2000
Sight=12
Speed=5
JumpJet=yes
Owner=Americans,Russians
Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}
MovementZone=Fly
[Clear]
Buildable=yes
";
        let rules = RuleSet::from_ini(&IniFile::from_str(ini)).expect("rules");
        assert_eq!(
            classify_interceptor(rules.object("RECON_PLANE").unwrap(), &rules, false, false),
            InterceptorCapability::None
        );

        let mut sim = Simulation::with_seed(19);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.session
            .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::Skirmish);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);

        let us = sim.interner.intern("Americans");
        let su = sim.interner.intern("Russians");
        sim.houses
            .register(HouseState::new(us, 0, Some(us), true, 10_000, 10));
        sim.houses
            .register(HouseState::new(su, 1, Some(su), false, 10_000, 10));
        sim.session.set_current_house_for_test(Some(us));
        sim.trainer_update_ai_doctrine(|d| {
            d.allow_ai_fighter_aa = true;
            d.fighter_aa_boost = false;
        })
        .unwrap();

        let jet_id = sim
            .spawn_object("AA_INTERCEPTOR", "Russians", 14, 14, 0, &rules)
            .unwrap();
        let blimp_id = sim
            .spawn_object("HEAVY_BLIMP", "Americans", 18, 14, 0, &rules)
            .unwrap();
        sim.substrate
            .entities
            .get_mut(blimp_id)
            .unwrap()
            .position
            .put_z(500);

        {
            let mut ctx = ObjectAiCtx {
                effects: FrameEffects::empty(),
                overlay_registry: None,
            };
            assert!(
                try_intercept_or_patrol(&mut sim, jet_id, &rules, &mut ctx).is_some(),
                "AI NativeAa interceptor must scramble under default allow_ai_fighter_aa"
            );
        }

        // Lift interceptor airborne and execute Mission_Attack via dispatch_mission!
        sim.substrate
            .entities
            .get_mut(jet_id)
            .unwrap()
            .position
            .put_z(500);
        let hp_before = sim.substrate.entities.get(blimp_id).unwrap().health.current();
        {
            let mut ctx = ObjectAiCtx {
                effects: FrameEffects::empty(),
                overlay_registry: None,
            };
            let rof = try_execute_boosted_aa_strike(&mut sim, jet_id, &rules, &mut ctx);
            assert_eq!(
                rof,
                Some(18),
                "NativeAa aircraft must fire its real AA weapon instead of aborting on airborne target"
            );
        }
        // Detonate queued inviso projectile on the next combat step and verify real damage + ammo consumption!
        let _ = crate::sim::aircraft::tick_aircraft_missions(&mut sim, &rules);
        assert_eq!(
            sim.substrate.entities.get(jet_id).unwrap().ammo().unwrap().current(),
            2,
            "NativeAa airborne shot must consume 1 round of ammo"
        );
        assert!(
            sim.substrate.entities.get(blimp_id).unwrap().health.current() < hp_before
                || !sim.projectiles.is_empty(),
            "NativeAa airborne shot must fire real AA projectile at the airborne target"
        );
    }

    #[test]
    fn airburst_dps_debuff_support_exclusion_and_hover_preservation_hp_guard() {
        use crate::rules::ini_parser::IniFile;
        use crate::rules::native_processing::RulesLayerStack;
        use crate::sim::cheats::DebugSessionContext;
        use crate::sim::house_state::HouseState;

        let _ares = crate::rules::ares_switch::read_ares_way(true);
        let ini = "\
[Countries]
0=Americans
1=Russians
[Americans]
Side=GDI
[Russians]
Side=Nod
[Warheads]
0=SPLIT_CARRIER_WH
1=SPLIT_LETHAL_WH
2=DEBUFF_WH
3=AA_WH
[SPLIT_CARRIER_WH]
Verses=3%,3%,3%,3%,3%,3%,3%,3%,3%,3%,3%
[SPLIT_LETHAL_WH]
Verses=100%,100%,100%,80%,80%,80%,30%,25%,20%,100%,100%
[DEBUFF_WH]
Verses=3%,3%,3%,3%,3%,3%,0%,0%,0%,0%,0%
AttachEffect.Duration=300
AttachEffect.SpeedMultiplier=0.5
[AA_WH]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=SPLIT_PROJ
1=SUB_PROJ
2=AG_PROJ
3=AA_PROJ
[SPLIT_PROJ]
AG=yes
AA=no
Airburst=yes
AirburstWeapon=SPLIT_CHILD_WPN
Cluster=2
[SUB_PROJ]
AG=yes
AA=no
[AG_PROJ]
AG=yes
AA=no
[AA_PROJ]
AG=yes
AA=yes
[WeaponTypes]
0=SPLIT_PARENT_WPN
1=SPLIT_CHILD_WPN
2=DEBUFF_WPN
3=AA_GUN
[SPLIT_PARENT_WPN]
Damage=1
Burst=2
ROF=15
Range=8
Projectile=SPLIT_PROJ
Warhead=SPLIT_CARRIER_WH
[SPLIT_CHILD_WPN]
Damage=70
Burst=1
ROF=10
Range=8
Projectile=SUB_PROJ
Warhead=SPLIT_LETHAL_WH
[DEBUFF_WPN]
Damage=1
Burst=1
ROF=10
Range=8
Projectile=AG_PROJ
Warhead=DEBUFF_WH
[AA_GUN]
Damage=40
ROF=15
Range=8
Projectile=AA_PROJ
Warhead=AA_WH
[AircraftTypes]
0=SPLIT_JET
1=DEBUFF_JET
2=ZEP
[SPLIT_JET]
Fighter=yes
Strength=230
Cost=1350
Primary=SPLIT_PARENT_WPN
Ammo=2
[DEBUFF_JET]
Fighter=yes
Strength=300
Cost=1400
Primary=DEBUFF_WPN
Ammo=2
[ZEP]
Strength=2000
Cost=2000
Sight=12
Speed=5
JumpJet=yes
Owner=Americans,Russians
Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}
MovementZone=Fly
[InfantryTypes]
0=JUMPJET
[JUMPJET]
Strength=200
Cost=600
Sight=10
Speed=8
JumpJet=yes
Primary=AA_GUN
Owner=Americans,Russians
Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}
MovementZone=Fly
[Clear]
Buildable=yes
";
        let rules = RuleSet::from_processed_rules(
            &RulesLayerStack::new(IniFile::from_str(ini)).process().unwrap(),
        )
        .expect("processed rules");

        // 1. Airburst cluster jet resolves true submunition blow (70 * 2 = 140) and high DPS,
        //    remaining eligible as a BoostedFighter!
        let split_obj = rules.object("SPLIT_JET").unwrap();
        let (blow, _) =
            resolve_effective_weapon_blow(&rules, rules.weapon("SPLIT_PARENT_WPN").unwrap());
        assert_eq!(blow, 140, "Cluster=2 x AirburstWeapon(Damage=70) must resolve to 140 blow");
        assert!(
            estimate_object_weapon_dps(split_obj, &rules) >= 1000,
            "Airburst cluster jet DPS must reflect submunition damage"
        );
        assert_eq!(
            classify_interceptor(split_obj, &rules, false, false),
            InterceptorCapability::BoostedFighter
        );

        // 2. Debuff support escort jet (Damage=1, max_verses <= 0.10, 0% structure verses, AttachEffect)
        //    must NEVER classify as a solo dogfight interceptor!
        let debuff_obj = rules.object("DEBUFF_JET").unwrap();
        assert_eq!(
            classify_interceptor(debuff_obj, &rules, false, false),
            InterceptorCapability::None,
            "Debuff support escort jet must never scramble solo for air-to-air dogfighting"
        );

        // 3. Hurt (< 35% HP) AI JumpJet must NOT be scrambled into AA interception while retreating.
        assert!(is_hover_below_preservation_hp(69, 200));
        assert!(!is_hover_below_preservation_hp(70, 200));

        let mut sim = Simulation::with_seed(31);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.session
            .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::Skirmish);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);

        let us = sim.interner.intern("Americans");
        let su = sim.interner.intern("Russians");
        sim.houses
            .register(HouseState::new(us, 0, Some(us), true, 10_000, 10));
        sim.houses
            .register(HouseState::new(su, 1, Some(su), false, 10_000, 10));
        sim.session.set_current_house_for_test(Some(us));
        sim.trainer_update_ai_doctrine(|d| {
            d.allow_ai_fighter_aa = true;
        })
        .unwrap();

        let us_zep = sim.spawn_object("ZEP", "Americans", 20, 20, 0, &rules).unwrap();
        sim.substrate.entities.get_mut(us_zep).unwrap().position.put_z(500);
        let hurt_jj = sim.spawn_object("JUMPJET", "Russians", 18, 20, 0, &rules).unwrap();
        // Drop HP to 60/200 (30% < 35% threshold).
        sim.substrate.entities.get_mut(hurt_jj).unwrap().health.set_for_test(60);

        let mut effects = FrameEffects::empty();
        let issued_hurt = tick_unit_aa_interception(&mut sim, su, &rules, &mut effects);
        assert_eq!(
            issued_hurt, 0,
            "<35% HP retreating JumpJet must NOT be scrambled back into combat"
        );

        // Heal to 140/200 (70% >= 35%) -> scrambles cleanly!
        sim.substrate.entities.get_mut(hurt_jj).unwrap().health.set_for_test(140);
        let issued_healed = tick_unit_aa_interception(&mut sim, su, &rules, &mut effects);
        assert_eq!(issued_healed, 1, "healthy JumpJet must scramble normally");
    }

    #[test]
    fn special_micro_aircraft_excluded_from_aircraft_and_unit_aa_interception() {
        use crate::rules::ini_parser::IniFile;
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiMultiGunshipSpawn, AiPresetExt, AiRoleWeights, AiTacticalStyle,
            AiTechTempo,
        };
        use crate::sim::cheats::DebugSessionContext;
        use crate::sim::house_state::HouseState;

        static HUB_ANCHORS: [&str; 1] = ["ORBIT_HUB"];
        static MULTI_GUNSHIPS: [AiMultiGunshipSpawn; 1] = [AiMultiGunshipSpawn {
            anchor_buildings: &HUB_ANCHORS,
            gunship_type: "SPEC_ORBIT_GUNSHIP",
            wave_count: 4,
            max_alive: 8,
            min_sector_spacing_cells: 14,
            interval_frames: 900,
        }];
        static SEIZER_UNITS: [&str; 1] = ["SPEC_SEIZE_JET"];
        static SPECIAL_EXT: AiPresetExt = AiPresetExt {
            multi_gunship_spawns: &MULTI_GUNSHIPS,
            seizer_hit_and_run_units: &SEIZER_UNITS,
            ..AiPresetExt::EMPTY
        };
        static SPECIAL_PRESET: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_special_air_micro",
            name_zh: "特战航空微操测试",
            side_index: 1,
            country_hint: "Russians",
            style: AiTacticalStyle::MassAirAndFlyingArmor,
            tempo: AiTechTempo::T3HighTech,
            preferred_units: &[],
            weights: AiRoleWeights::new(20, 30, 80, 70, 20, 20, 40, 50),
            attack_threshold: 6,
            ext: &SPECIAL_EXT,
        };

        let ini = "\
[Countries]
0=Americans
1=Russians
[Americans]
Side=GDI
[Russians]
Side=Nod
[Warheads]
0=AP
[AP]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=AA_AG
[AA_AG]
AG=yes
AA=yes
[WeaponTypes]
0=AA_MISSILE
[AA_MISSILE]
Damage=90
ROF=20
Range=8
Projectile=AA_AG
Warhead=AP
[AircraftTypes]
0=SPEC_SEIZE_JET
1=STD_INTERCEPTOR
[SPEC_SEIZE_JET]
AirportBound=yes
Landable=yes
Fighter=yes
Strength=350
Cost=1600
Sight=10
Speed=14
Primary=AA_MISSILE
Ammo=3
Owner=Americans,Russians
Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}
MovementZone=Fly
[STD_INTERCEPTOR]
AirportBound=yes
Landable=yes
Fighter=yes
Strength=300
Cost=1200
Sight=10
Speed=14
Primary=AA_MISSILE
Ammo=4
Owner=Americans,Russians
Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}
MovementZone=Fly
[VehicleTypes]
0=SPEC_ORBIT_GUNSHIP
1=STD_GUNSHIP
2=ZEP
[SPEC_ORBIT_GUNSHIP]
Strength=900
Cost=2200
Sight=12
Speed=9
JumpJet=yes
ConsideredAircraft=yes
Primary=AA_MISSILE
Owner=Americans,Russians
Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}
MovementZone=Fly
[STD_GUNSHIP]
Strength=450
Cost=1400
Sight=10
Speed=10
JumpJet=yes
ConsideredAircraft=yes
Primary=AA_MISSILE
Owner=Americans,Russians
Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}
MovementZone=Fly
[ZEP]
Strength=2000
Cost=2000
Sight=12
Speed=5
JumpJet=yes
Owner=Americans,Russians
Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}
MovementZone=Fly
[Clear]
Buildable=yes
";
        let rules = RuleSet::from_ini(&IniFile::from_str(ini)).expect("rules");
        let mut sim = Simulation::with_seed(97);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.session
            .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::Skirmish);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);

        let us = sim.interner.intern("Americans");
        let su = sim.interner.intern("Russians");
        sim.houses
            .register(HouseState::new(us, 0, Some(us), true, 10_000, 10));
        sim.houses
            .register(HouseState::new(su, 1, Some(su), false, 10_000, 10));
        sim.session.set_current_house_for_test(Some(us));
        sim.trainer_update_ai_doctrine(|d| {
            d.allow_ai_fighter_aa = true;
            d.fighter_aa_boost = true;
        })
        .unwrap();
        let _preset_guard = set_test_interception_preset_for_house(su, &SPECIAL_PRESET);

        let us_zep = sim.spawn_object("ZEP", "Americans", 22, 22, 0, &rules).unwrap();
        sim.substrate
            .entities
            .get_mut(us_zep)
            .unwrap()
            .position
            .put_z(520);

        let spec_jet = sim
            .spawn_object("SPEC_SEIZE_JET", "Russians", 18, 22, 0, &rules)
            .unwrap();
        let std_jet = sim
            .spawn_object("STD_INTERCEPTOR", "Russians", 18, 23, 0, &rules)
            .unwrap();
        let spec_gunship = sim
            .spawn_object("SPEC_ORBIT_GUNSHIP", "Russians", 19, 22, 0, &rules)
            .unwrap();

        let mut effects = FrameEffects::empty();
        {
            let mut ctx = ObjectAiCtx {
                effects: FrameEffects::empty(),
                overlay_registry: None,
            };
            assert_eq!(
                try_intercept_or_patrol(&mut sim, spec_jet, &rules, &mut ctx),
                None,
                "seizer_hit_and_run_units aircraft must never be scrambled by air_interception"
            );
            assert_eq!(
                try_intercept_or_patrol(&mut sim, std_jet, &rules, &mut ctx),
                Some(1),
                "normal interceptor aircraft must still scramble normally"
            );
        }

        let issued_special_only = tick_unit_aa_interception(&mut sim, su, &rules, &mut effects);
        assert_eq!(
            issued_special_only, 0,
            "multi_gunship_spawns JumpJet gunship must never be scrambled out of its sector by tick_unit_aa_interception"
        );
        assert!(
            sim.substrate
                .entities
                .get(spec_gunship)
                .unwrap()
                .attack_target
                .target()
                .is_none(),
            "special orbit gunship must remain uncontested"
        );

        let _std_gunship = sim
            .spawn_object("STD_GUNSHIP", "Russians", 19, 23, 0, &rules)
            .unwrap();
        let issued_with_std = tick_unit_aa_interception(&mut sim, su, &rules, &mut effects);
        assert_eq!(
            issued_with_std, 1,
            "standard non-special JumpJet gunship must still scramble normally"
        );
    }

    #[test]
    fn phase3_r6_grounded_fighter_secondary_support_and_disabled_doctrine_guards() {
        let rules = RuleSet::from_ini(&crate::sim::arena_fixture::clear_ground_ini(
            "[Countries]\n0=Americans\n1=Russians\n\
             [Sides]\nGDI=Americans\nNod=Russians\n\
             [Americans]\nSide=GDI\n[Russians]\nSide=Nod\n\
             [Warheads]\n0=AP\n1=CAMWH\n\
             [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [CAMWH]\nVerses=0%,0%,0%,0%,0%,0%,0%,0%,0%,0%,0%\n\
             [Projectiles]\n0=GroundP\n1=AirP\n\
             [GroundP]\nInviso=yes\nAG=yes\nAA=no\n\
             [AirP]\nInviso=yes\nAG=no\nAA=yes\n\
             [CamWpn]\nDamage=0\nROF=20\nRange=6\nProjectile=GroundP\nWarhead=CAMWH\n\
             [AaGun]\nDamage=60\nROF=20\nRange=7\nProjectile=AirP\nWarhead=AP\n\
             [AircraftTypes]\n0=SEC_SUPPORT\n1=PARKED_JET\n2=NATIVE_AA\n3=SEC_AA\n\
             [SEC_SUPPORT]\nStrength=200\nCost=800\nFighter=yes\nSecondary=CamWpn\n\
             Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
             [SEC_AA]\nStrength=200\nCost=800\nFighter=yes\nSecondary=AaGun\n\
             Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
             [PARKED_JET]\nStrength=200\nCost=1200\nSelectable=yes\nLandable=yes\nSpeed=12\nSight=10\nFighter=yes\nConsideredAircraft=yes\nPrimary=AaGun\nOwner=Americans,Russians\nMovementZone=Fly\n\
             Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
             [NATIVE_AA]\nStrength=250\nCost=1200\nSelectable=yes\nLandable=yes\nSpeed=12\nSight=10\nFighter=yes\nPrimary=AaGun\nAmmo=2\nOwner=Americans,Russians\nMovementZone=Fly\n\
             Locomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n",
        ))
        .unwrap();

        // 1. Secondary-only support aircraft must NOT classify as interceptor,
        //    whereas an otherwise identical secondary-only real AA aircraft classifies as NativeAa.
        assert_eq!(
            classify_interceptor(rules.object("SEC_SUPPORT").unwrap(), &rules, false, false),
            InterceptorCapability::None
        );
        assert_eq!(
            classify_interceptor(rules.object("SEC_AA").unwrap(), &rules, false, false),
            InterceptorCapability::NativeAa
        );
        // 2. Grounded fighter (fly_height == 0) must NOT qualify as an airborne threat.
        assert!(!is_airborne_enemy_type(rules.object("PARKED_JET").unwrap(), 0));
        assert!(is_airborne_enemy_type(rules.object("PARKED_JET").unwrap(), 500));

        // 3. Disabled doctrine flags must prevent NativeAa custom strike execution (vanilla parity),
        //    whereas enabling allow_ai_fighter_aa admits the exact same encounter!
        let mut sim = crate::sim::arena_fixture::rival_arena_with_size(&rules, 61, 32);
        sim.session
            .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::Skirmish);
        sim.set_debug_session_context(crate::sim::cheats::DebugSessionContext::Offline);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.debug_tools.ai_doctrine_mut().fighter_aa_boost = false;
        sim.debug_tools.ai_doctrine_mut().allow_ai_fighter_aa = false;
        let aa_id = sim.spawn_object("NATIVE_AA", "Russians", 10, 10, 0, &rules).unwrap();
        let target_id = sim.spawn_object("PARKED_JET", "Americans", 12, 10, 0, &rules).unwrap();
        sim.substrate.entities.get_mut(aa_id).unwrap().position.put_z(500);
        sim.substrate.entities.get_mut(target_id).unwrap().position.put_z(500);
        assert_eq!(
            classify_interceptor(rules.object("NATIVE_AA").unwrap(), &rules, false, false),
            InterceptorCapability::NativeAa
        );
        let mut ctx = ObjectAiCtx {
            effects: FrameEffects::empty(),
            overlay_registry: None,
        };
        let _ = sim.assign_target_represented(aa_id, Some(TargetKind::Entity(target_id)), &rules, &mut ctx.effects);
        assert_eq!(
            sim.substrate.entities.get(aa_id).unwrap().attack_target.target(),
            Some(TargetKind::Entity(target_id))
        );
        let ammo_before = sim.substrate.entities.get(aa_id).unwrap().ammo().unwrap().current();
        assert_eq!(
            try_execute_boosted_aa_strike(&mut sim, aa_id, &rules, &mut ctx),
            None,
            "NativeAa must not run custom strike execution when both doctrine flags are disabled"
        );
        assert_eq!(
            sim.substrate.entities.get(aa_id).unwrap().ammo().unwrap().current(),
            ammo_before,
            "disabled doctrine strike must not consume ammo"
        );
        // Positive control: enabling allow_ai_fighter_aa executes the exact same encounter and consumes 1 ammo.
        sim.debug_tools.ai_doctrine_mut().allow_ai_fighter_aa = true;
        assert_eq!(
            try_execute_boosted_aa_strike(&mut sim, aa_id, &rules, &mut ctx),
            Some(20),
            "NativeAa must fire once allow_ai_fighter_aa is enabled"
        );
        assert_eq!(
            sim.substrate.entities.get(aa_id).unwrap().ammo().unwrap().current(),
            ammo_before - 1,
            "enabled NativeAa strike must consume 1 ammo"
        );
    }
}
