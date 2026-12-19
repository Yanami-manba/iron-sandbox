//! Shared native AI-list type identity predicates.
//!
//! Naval placement and BasePlan Recalc both call the same HouseClass helper;
//! this module keeps that predicate separate from generic production gates,
//! with the house country bit and the harvester lookup the computer's
//! choosers share.

use crate::rules::object_type::{ObjectCategory, ObjectType};
use crate::rules::ruleset::{CountryIdx, RuleSet};

#[inline]
pub fn country_bit(index: CountryIdx) -> u32 {
    1u32.wrapping_shl(u32::from(index.0 & 31))
}

/// Actual HouseType array index (`+B8`) for RequiredHouses/ForbiddenHouses,
/// e.g. CanBuild4F79F3/4F7A82. This is an identity, not a Trigger token or
/// the distinct ParentCountry lookup used by Owner gates.
#[inline]
pub fn house_country_bit(rules: &RuleSet, country_name: &str) -> u32 {
    rules
        .country_index(country_name)
        .map_or(1 << 31, country_bit)
}

/// Read-only inputs for FirstBuildable5051E0 and Recalc5054B0: Owner uses
/// Country+98, while Required/Forbidden use the actual Country+B8. This is
/// derived once per choice; the retained Rules registry owns both identities.
#[derive(Debug, Clone, Copy)]
pub struct CountryBuildMasks {
    owner: u32,
    actual: u32,
}

impl CountryBuildMasks {
    #[inline]
    pub fn for_country(rules: &RuleSet, country: &str) -> Self {
        Self {
            owner: rules.country_owner_mask(country),
            actual: house_country_bit(rules, country),
        }
    }

    #[inline]
    pub fn owner_bit(self) -> u32 {
        self.owner
    }

    #[inline]
    pub fn actual_bit(self) -> u32 {
        self.actual
    }
}

/// Combined `Owner=` mask across every non-passive country belonging to `side_index`
/// (always including `fallback_country` when registered).
pub fn side_owner_mask(rules: &RuleSet, fallback_country: &str, side_index: i32) -> u32 {
    let mut mask = if fallback_country.is_empty() {
        0
    } else {
        rules.country_owner_mask(fallback_country)
    };
    for (cid, _) in rules.cooperative_country_candidates() {
        if rules.country_side_index_raw(cid) == Some(side_index)
            && !rules.country_or_parent_multiplay_passive(cid)
        {
            mask |= rules.country_owner_mask(cid);
        }
    }
    mask
}

/// Whether `candidate` is admissible (`Owner=`, `RequiredHouses=`, `ForbiddenHouses=`)
/// for ANY non-passive subfaction country belonging to `side_index` (or `fallback_country`).
pub fn side_cross_subfaction_admits(
    candidate: &ObjectType,
    fallback_country: &str,
    side_index: i32,
    rules: &RuleSet,
) -> bool {
    let required = candidate.required_houses_mask(rules);
    let forbidden = candidate.forbidden_houses_mask(rules);
    let admits_country = |cid: &str| -> bool {
        if cid.is_empty() {
            return false;
        }
        let owner_bit = rules.country_owner_mask(cid);
        if !owner_allows(candidate, owner_bit, rules) {
            return false;
        }
        let actual_bit = house_country_bit(rules, cid);
        if required != u32::MAX && required & actual_bit == 0 {
            return false;
        }
        if forbidden != u32::MAX && forbidden & actual_bit != 0 {
            return false;
        }
        true
    };
    if admits_country(fallback_country) {
        return true;
    }
    rules.cooperative_country_candidates().any(|(cid, _)| {
        rules.country_side_index_raw(cid) == Some(side_index)
            && !rules.country_or_parent_multiplay_passive(cid)
            && admits_country(cid)
    })
}

/// Same shell/planning tail as [`candidate_allowed`], relaxed across all subfactions of `side_index`.
pub fn candidate_allowed_cross_subfaction(
    candidate: &ObjectType,
    fallback_country: &str,
    side_index: i32,
    super_weapons: bool,
    rules: &RuleSet,
) -> bool {
    if !side_cross_subfaction_admits(candidate, fallback_country, side_index, rules) {
        return false;
    }
    if !candidate.planned_for_side(side_index) {
        return false;
    }
    if super_weapons {
        return true;
    }
    let Some(primary) = candidate.super_weapon.as_deref() else {
        return true;
    };
    if !rules.ra2() && rules.is_build_tech(&candidate.id) {
        return true;
    }
    rules
        .super_weapon(primary)
        .is_some_and(|super_weapon| !super_weapon.disableable_from_shell)
}

/// Whether `ty` explicitly depends on a `ConstructionYard=yes` prerequisite belonging exclusively
/// to another side (preventing cross-side buildings with shared `Owner=` lists from leaking).
pub fn building_requires_foreign_con_yard(
    rules: &RuleSet,
    ty: &ObjectType,
    country_name: &str,
    country: CountryBuildMasks,
    side_index: i32,
    cross_subfaction: bool,
) -> bool {
    use crate::rules::prerequisite::Prerequisite;
    let is_own_yard = |idx: i32| -> bool {
        let Some(yard) = rules.building_type_at(idx) else {
            return false;
        };
        if !yard.construction_yard || !yard.planned_for_side(side_index) {
            return false;
        }
        if cross_subfaction {
            side_cross_subfaction_admits(yard, country_name, side_index, rules)
        } else {
            owner_allows(yard, country.owner_bit(), rules)
        }
    };
    let list_requires_foreign_yard = |list: &[Prerequisite]| -> bool {
        list.iter().any(|&entry| match entry {
            Prerequisite::Building(idx) => rules
                .building_type_at(idx)
                .is_some_and(|b| b.construction_yard && !is_own_yard(idx)),
            Prerequisite::Group(_) | Prerequisite::GenericGroup(_) => false,
        })
    };
    if rules.ares_form() {
        let mut lists = ty.ares_prerequisite_lists().peekable();
        if lists.peek().is_some() {
            return lists.all(list_requires_foreign_yard);
        }
    }
    list_requires_foreign_yard(&ty.prerequisite)
}

/// The first `[General] HarvesterUnit=` type (`Rules+0xB3C`) whose `Owner=`
/// (`OwnerFlags`, `TechnoType+0x6CC`) holds `country_bit`: the loops of
/// BasePlan Recalc, `AI_Choose_Unit @ 0x004FEA60` and the house's chooser
/// dispatch (`0x004F90F7..0x004F913F`).
#[inline]
pub fn first_owner_compatible_harvester(
    rules: &RuleSet,
    country_bit: u32,
) -> Option<&ObjectType> {
    first_owner_compatible(
        rules,
        &rules.harvester_unit_types,
        ObjectCategory::Vehicle,
        country_bit,
    )
}

/// `HouseClass::FirstOwnableFromArray @ 0x00505310`: the first type of one
/// `RulesClass` type vector whose `Owner=` (`OwnerFlags`, `TechnoType+0x6CC`,
/// `0x00505330..0x0050534E`) holds the house's country bit
/// (`1 << HouseTypeClass::FindIndexByName`, `0x00505316`). The crate pickup
/// asks it for `BaseUnit=` (`Rules+0xB20`) and `HarvesterUnit=`
/// (`Rules+0xB3C`), the multiplayer base-unit spawn for `BaseUnit=`
/// (`0x005D7059`); null when no entry is ownable. The AI's harvester and
/// base-unit checks inline the same loop (e.g. `0x004F6540`, `0x004FEA60`).
#[inline]
pub fn first_owner_compatible<'a>(
    rules: &'a RuleSet,
    type_ids: &[String],
    category: ObjectCategory,
    country_bit: u32,
) -> Option<&'a ObjectType> {
    type_ids.iter().find_map(|type_id| {
        let candidate = rules.object_in_category(category, type_id)?;
        owner_allows(candidate, country_bit, rules).then_some(candidate)
    })
}

#[inline]
pub fn owner_allows(candidate: &ObjectType, country_bit: u32, rules: &RuleSet) -> bool {
    !candidate.owner.is_empty() && candidate.owner_mask(rules) & country_bit != 0
}

/// Exact identity/shell tail of `HouseClass__FirstBuildableFromArray`.
///
/// gamemd-derived: `HouseClass__FirstBuildableFromArray @ 0x005051E0`.
/// `TechnoTypeClass` construction at `0x00711193` initializes Owner to zero;
/// reader block `0x007149E1..0x007149F5` preserves that missing-key default.
/// sim-bench also asks it which of a side's types a country may own.
#[inline]
pub fn candidate_allowed(
    candidate: &ObjectType,
    country: CountryBuildMasks,
    side_index: i32,
    super_weapons: bool,
    rules: &RuleSet,
) -> bool {
    if !owner_allows(candidate, country.owner, rules) {
        return false;
    }
    let required = candidate.required_houses_mask(rules);
    if required != u32::MAX && required & country.actual == 0 {
        return false;
    }
    // FirstBuildable505259 skips ForbiddenHouses==-1, including a
    // nonempty authored list whose parsed OR-mask is all bits set.
    let forbidden = candidate.forbidden_houses_mask(rules);
    if forbidden != u32::MAX && forbidden & country.actual != 0 {
        return false;
    }
    if !candidate.planned_for_side(side_index) {
        return false;
    }
    if super_weapons {
        return true;
    }
    let Some(primary) = candidate.super_weapon.as_deref() else {
        return true;
    };
    // game.exe's FirstBuildableFromArray (`0x004EF698..0x004EF6C1`) has no
    // `[AI] BuildTech=` exception.
    if !rules.ra2() && rules.is_build_tech(&candidate.id) {
        return true;
    }
    rules
        .super_weapon(primary)
        .is_some_and(|super_weapon| !super_weapon.disableable_from_shell)
}

/// Resolve the first passing BuildingType pointer from one authored AI list.
/// Ares 3.0 HouseClass_FirstBuildableFromArray 100238E0 (hook `0x005051E0`)
/// replaces the body with HouseExt::FindBuildable: CanExpectToBuild with
/// the parent country's Owner bit and the shell-disabled test, the same
/// [`candidate_allowed`] gates.
#[inline]
pub fn first_buildable_from_array<'a>(
    rules: &'a RuleSet,
    type_ids: &[String],
    country_name: &str,
    side_index: i32,
    super_weapons: bool,
) -> Option<&'a ObjectType> {
    first_buildable_from_array_for_side(
        rules,
        type_ids,
        country_name,
        side_index,
        super_weapons,
        false,
    )
}

#[inline]
pub fn first_buildable_from_array_for_side<'a>(
    rules: &'a RuleSet,
    type_ids: &[String],
    country_name: &str,
    side_index: i32,
    super_weapons: bool,
    cross_subfaction: bool,
) -> Option<&'a ObjectType> {
    if !cross_subfaction {
        // VERA-only: native scans a country outside [Countries] with bit 31/30
        // and almost always finds nothing.
        rules.country_index(country_name)?;
    }
    let country = CountryBuildMasks::for_country(rules, country_name);
    type_ids.iter().find_map(|type_id| {
        let candidate = rules.object_in_category(ObjectCategory::Building, type_id)?;
        if building_requires_foreign_con_yard(
            rules,
            candidate,
            country_name,
            country,
            side_index,
            cross_subfaction,
        ) {
            return None;
        }
        let allowed = if cross_subfaction {
            candidate_allowed_cross_subfaction(
                candidate,
                country_name,
                side_index,
                super_weapons,
                rules,
            )
        } else {
            candidate_allowed(candidate, country, side_index, super_weapons, rules)
        };
        allowed.then_some(candidate)
    })
}

/// Whether `sw_name` resolves to a directly launchable superweapon (excluding
/// `NoEffect`, `PostClick=` warp targets, and Ares-only extension types when
/// Ares is inactive).
#[inline]
pub fn is_launchable_superweapon_name(rules: &RuleSet, sw_name: &str) -> bool {
    use crate::rules::superweapon_type::SuperWeaponKind;
    rules.super_weapon(sw_name).is_some_and(|sw| {
        sw.kind != SuperWeaponKind::NoEffect
            && !sw.post_click
            && (rules.ares_form() || !sw.kind.is_extension())
    })
}

/// Whether `ty` is a true terminal strategic or tactical superweapon building
/// rather than a tech center, radar, factory, economy building, or
/// `PowersUpBuilding=` subfaction add-on that happens to attach minor Ares
/// support powers (`DisableableFromShell=no`) on `SuperWeapon=` / `SuperWeapon2=`.
///
/// 100% attribute-driven (zero hardcoded building or mod IDs):
/// - Excludes walls, gates, ConYards, base defenses, refineries, power plants,
///   factories/airfields/shipyards, radars, `[AI] BuildTech=` / `BuildRadar=`
///   structures, `FactoryPlant=` / cash-producing economy structures,
///   `PowersUpBuilding=` upgrades and upgradeable host structures (`Upgrades > 0`),
///   and any building belonging to `[General] Prerequisite*` or Ares
///   `[GenericPrerequisites]` tech groups.
/// - Admits any remaining building with a launchable `DisableableFromShell=yes`
///   superweapon, OR (for mods where all superweapons set `DisableableFromShell=no`)
///   a high-tier (`live_tl >= 10`, or `live_tl >= 9` major strategic kind)
///   expensive (`Cost >= 2500`), long-cooldown (`RechargeTime >= 2 min`)
///   non-recon/non-paradrop superweapon building that no sub-T10 unit or tech
///   building requires as a prerequisite.
pub fn is_terminal_superweapon_building(
    rules: &RuleSet,
    ty: &ObjectType,
    live_tl: i32,
) -> bool {
    use crate::rules::prerequisite::{Prerequisite, PrerequisiteGroup};
    use crate::rules::superweapon_type::SuperWeaponKind;

    if ty.category != ObjectCategory::Building
        || ty.wall
        || ty.gate
        || ty.construction_yard
        || ty.is_base_defense
        || ty.refinery
        || ty.resource_destination
        || ty.power > 0
        || ty.factory_type().is_some()
        || ty.radar
        || ty.factory_plant
        || ty.produce_cash_amount > 0
        || ty.building_upgrade().host().is_some()
        || ty.building_upgrade().slots() > 0
    {
        return false;
    }
    if rules.is_build_tech(&ty.id)
        || rules
            .build_radar_types
            .iter()
            .chain(rules.build_tech_types.iter())
            .chain(rules.build_power_types.iter())
            .chain(rules.build_refinery_types.iter())
            .chain(rules.build_barracks_types.iter())
            .chain(rules.build_weapons_types.iter())
            .chain(rules.shipyard_types.iter())
            .any(|id| id.eq_ignore_ascii_case(&ty.id))
    {
        return false;
    }

    let mut has_launchable = false;
    let mut has_shell_disableable = false;
    let mut has_major_kind = false;
    let mut has_non_recon_strategic = false;
    let mut max_recharge = 0_i32;

    for sw_name in [&ty.super_weapon, &ty.super_weapon2].into_iter().flatten() {
        if !is_launchable_superweapon_name(rules, sw_name) {
            continue;
        }
        let Some(sw) = rules.super_weapon(sw_name) else {
            continue;
        };
        has_launchable = true;
        max_recharge = max_recharge.max(sw.recharge_time_frames);
        if sw.disableable_from_shell {
            has_shell_disableable = true;
        }
        let is_minor_support_kind = matches!(
            sw.kind,
            SuperWeaponKind::SpyPlane
                | SuperWeaponKind::PsychicReveal
                | SuperWeaponKind::SonarPulse
                | SuperWeaponKind::ParaDrop
                | SuperWeaponKind::AmerParaDrop
        );
        if !is_minor_support_kind {
            has_non_recon_strategic = true;
        }
        if matches!(
            sw.kind,
            SuperWeaponKind::MultiMissile
                | SuperWeaponKind::IronCurtain
                | SuperWeaponKind::LightningStorm
                | SuperWeaponKind::ChronoSphere
                | SuperWeaponKind::PsychicDominator
                | SuperWeaponKind::GeneticConverter
                | SuperWeaponKind::ForceShield
                | SuperWeaponKind::Protect
                | SuperWeaponKind::IonCannon
        ) {
            has_major_kind = true;
        }
    }
    if !has_launchable {
        return false;
    }

    let Some(b_idx) = rules.building_type_index(&ty.id) else {
        return has_shell_disableable;
    };

    // Never classify a member of `[General] Prerequisite*` or `[GenericPrerequisites]`
    // (such as custom radar, tech-lab, or upgrade-plug prerequisite groups) as a
    // terminal superweapon building.
    for grp in PrerequisiteGroup::ALL {
        if rules
            .prerequisite_list(grp)
            .contains(&Prerequisite::Building(b_idx))
        {
            return false;
        }
        if let Some(ag) = rules.ares_prerequisite_group(Prerequisite::Group(grp))
            && ag.members().contains(&Prerequisite::Building(b_idx))
        {
            return false;
        }
    }
    for custom_slot in 6_u32..64_u32 {
        let Some(ag) = rules.ares_prerequisite_group(Prerequisite::GenericGroup(custom_slot))
        else {
            break;
        };
        if ag.members().contains(&Prerequisite::Building(b_idx)) {
            return false;
        }
    }

    if has_shell_disableable {
        return true;
    }

    // `DisableableFromShell=no`: require high tech level, superweapon-tier cost & cooldown,
    // non-recon/non-paradrop strategic effect, and verify no sub-T10 buildable unit/building
    // depends on this building as a tech prerequisite.
    let tier_admits =
        (live_tl >= 10 && ty.cost >= 2_500) || (live_tl >= 9 && ty.cost >= 2_500 && has_major_kind);
    if !tier_admits || !has_non_recon_strategic || max_recharge < 1_800 {
        return false;
    }

    let target_prereq = Prerequisite::Building(b_idx);
    for cat in [
        ObjectCategory::Building,
        ObjectCategory::Infantry,
        ObjectCategory::Vehicle,
        ObjectCategory::Aircraft,
    ] {
        let len = rules.type_array_ids(cat).len();
        for raw in 0..len {
            let Some(other) = rules.type_array_at(cat, raw as i32) else {
                continue;
            };
            if other.id.eq_ignore_ascii_case(&ty.id) || other.tech_level < 1 || other.tech_level >= 10
            {
                continue;
            }
            let depends = if rules.ares_form() {
                other
                    .ares_prerequisite_lists()
                    .any(|list| list.contains(&target_prereq))
            } else {
                other.prerequisite.contains(&target_prereq)
            };
            if depends {
                return false;
            }
        }
    }
    true
}

/// Zero-hardcoding superweapon ranker: discovers all true terminal strategic
/// and tactical superweapon buildings buildable by `(country, side_index)`
/// within `0..=house_tech_level` and sorts them descending by
/// `(live_tech_level, cost, max_recharge_frames, Reverse(building_index))`.
///
/// `first()` yields the faction's Primary strategic superweapon (e.g. Weather
/// Controller / Nuclear Silo / Psychic Dominator) and `get(1)` yields its
/// Secondary tactical superweapon (e.g. Chronosphere / Iron Curtain / Genetic
/// Mutator) purely from ruleset attributes without any hardcoded building IDs,
/// while excluding tech centers, radars, airfields, and `PowersUpBuilding=`
/// plugs carrying minor support powers.
pub fn rank_faction_superweapon_buildings(
    rules: &RuleSet,
    get_live_tl: impl Fn(&ObjectType) -> i32,
    house_tech_level: i32,
    country: CountryBuildMasks,
    side_index: i32,
    allow_superweapons: bool,
) -> Vec<i32> {
    rank_faction_superweapon_buildings_for_side(
        rules,
        get_live_tl,
        house_tech_level,
        "",
        country,
        side_index,
        allow_superweapons,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn rank_faction_superweapon_buildings_for_side(
    rules: &RuleSet,
    get_live_tl: impl Fn(&ObjectType) -> i32,
    house_tech_level: i32,
    country_name: &str,
    country: CountryBuildMasks,
    side_index: i32,
    allow_superweapons: bool,
    cross_subfaction: bool,
) -> Vec<i32> {
    let count = rules.type_array_ids(ObjectCategory::Building).len();
    let mut ranked: Vec<(i32, i32, i32, i32)> = Vec::new();
    for raw_idx in 0..count {
        let idx = raw_idx as i32;
        let Some(ty) = rules.building_type_at(idx) else {
            continue;
        };
        if ty.wall || ty.construction_yard || ty.build_limit == 0 {
            continue;
        }
        if rules
            .base_tech_manifest()
            .get(&ty.id)
            .is_some_and(|e| e.has_ai_lock)
        {
            continue;
        }
        let live_tl = get_live_tl(ty);
        if live_tl < 0 || live_tl > house_tech_level {
            continue;
        }
        if building_requires_foreign_con_yard(
            rules,
            ty,
            country_name,
            country,
            side_index,
            cross_subfaction,
        ) {
            continue;
        }
        let allowed = if cross_subfaction {
            candidate_allowed_cross_subfaction(
                ty,
                country_name,
                side_index,
                allow_superweapons,
                rules,
            )
        } else {
            candidate_allowed(ty, country, side_index, allow_superweapons, rules)
        };
        if !allowed {
            continue;
        }
        if !is_terminal_superweapon_building(rules, ty, live_tl) {
            continue;
        }
        let mut max_recharge = 0_i32;
        for sw_name in [&ty.super_weapon, &ty.super_weapon2].into_iter().flatten() {
            if is_launchable_superweapon_name(rules, sw_name)
                && let Some(sw) = rules.super_weapon(sw_name)
            {
                max_recharge = max_recharge.max(sw.recharge_time_frames);
            }
        }
        ranked.push((live_tl, ty.cost, max_recharge, idx));
    }
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    ranked.into_iter().map(|(_, _, _, idx)| idx).collect()
}

/// Zero-hardcoding reverse `Prerequisite=` + `PowersUpBuilding=` + Ares
/// `BuiltAt=` DAG climber.
///
/// Starting from all buildable combat units, ranked superweapon buildings, and
/// eligible non-turret `PowersUpBuilding=` tech upgrade plugins for
/// `(country, side_index)`, walks backwards across prerequisite groups, Ares
/// `GenericPrerequisites` / multi-lists (properly treating the faction's own
/// `ConstructionYard=yes` prerequisite as already satisfied while rejecting
/// foreign ConYard or foreign-subfaction prerequisites), explicit `BuiltAt=`
/// factories, and `PowersUpBuilding=` host structures, returning a
/// topologically sorted list of required tech/factory/plugin `BuildingType`
/// array indices (parents and `PowersUpBuilding=` hosts strictly before
/// children and plugins; pure end-goal superweapons excluded).
pub fn infer_reverse_prerequisite_tech_chain(
    rules: &RuleSet,
    get_live_tl: impl Fn(&ObjectType) -> i32,
    house_tech_level: i32,
    country: CountryBuildMasks,
    side_index: i32,
    allow_superweapons: bool,
    include_naval: bool,
) -> Vec<i32> {
    infer_reverse_prerequisite_tech_chain_with_targets(
        rules,
        get_live_tl,
        house_tech_level,
        "",
        country,
        side_index,
        allow_superweapons,
        include_naval,
        false,
        |_| false,
        &[],
        &[],
        false,
    )
}

/// Extended reverse `Prerequisite=` + `PowersUpBuilding=` + `BuiltAt=` DAG climber
/// supporting `cross_subfaction` macro-side building admission, explicit whitelisted
/// unit/defense queue targets, and explicit periodic-spawn / airdrop anchor buildings.
#[allow(clippy::too_many_arguments)]
pub fn infer_reverse_prerequisite_tech_chain_with_targets(
    rules: &RuleSet,
    get_live_tl: impl Fn(&ObjectType) -> i32,
    house_tech_level: i32,
    country_name: &str,
    country: CountryBuildMasks,
    side_index: i32,
    allow_superweapons: bool,
    include_naval: bool,
    cross_subfaction: bool,
    forbidden_building: impl Fn(&str) -> bool,
    explicit_targets: &[&str],
    explicit_anchor_buildings: &[&str],
    seed_only_explicit: bool,
) -> Vec<i32> {
    use std::collections::{BTreeMap, BTreeSet, VecDeque};
    use crate::rules::prerequisite::Prerequisite;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum PrereqStep {
        Building(i32),
        SatisfiedWithoutNode,
        Unsatisfiable,
    }

    let eff_owner_mask = if cross_subfaction {
        side_owner_mask(rules, country_name, side_index)
    } else {
        country.owner_bit()
    };

    let is_own_con_yard = |idx: i32| -> bool {
        let Some(ty) = rules.building_type_at(idx) else {
            return false;
        };
        ty.construction_yard
            && ty.planned_for_side(side_index)
            && if cross_subfaction {
                side_cross_subfaction_admits(ty, country_name, side_index, rules)
            } else {
                owner_allows(ty, country.owner_bit(), rules)
            }
    };

    let is_eligible_prereq_building = |idx: i32| -> bool {
        let Some(ty) = rules.building_type_at(idx) else {
            return false;
        };
        if ty.wall || ty.construction_yard || ty.build_limit == 0 || forbidden_building(&ty.id) {
            return false;
        }
        if ty.naval && !include_naval {
            return false;
        }
        if rules
            .base_tech_manifest()
            .get(&ty.id)
            .is_some_and(|e| e.has_ai_lock)
        {
            return false;
        }
        if building_requires_foreign_con_yard(
            rules,
            ty,
            country_name,
            country,
            side_index,
            cross_subfaction,
        ) {
            return false;
        }
        let live_tl = get_live_tl(ty);
        let eff_sw = allow_superweapons
            || !explicit_targets.is_empty()
            || explicit_anchor_buildings
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&ty.id));
        let allowed = if cross_subfaction {
            candidate_allowed_cross_subfaction(
                ty,
                country_name,
                side_index,
                eff_sw,
                rules,
            )
        } else {
            candidate_allowed(ty, country, side_index, eff_sw, rules)
        };
        live_tl >= 0 && live_tl <= house_tech_level && allowed
    };
    let is_eligible_building = |idx: i32| -> bool {
        is_eligible_prereq_building(idx)
            && rules
                .building_type_at(idx)
                .is_some_and(|ty| !ty.is_base_defense)
    };

    let building_sort_key = |idx: i32| -> (bool, bool, i32, i32, i32) {
        let Some(ty) = rules.building_type_at(idx) else {
            return (true, true, i32::MAX, i32::MAX, idx);
        };
        (
            ty.building_upgrade().host().is_some(),
            ty.naval,
            get_live_tl(ty),
            ty.cost,
            idx,
        )
    };

    fn resolve_prereq_entry_rec(
        rules: &RuleSet,
        entry: Prerequisite,
        depth: u8,
        eff_owner_mask: u32,
        is_own_con_yard: &impl Fn(i32) -> bool,
        is_eligible_prereq_building: &impl Fn(i32) -> bool,
        building_sort_key: &impl Fn(i32) -> (bool, bool, i32, i32, i32),
    ) -> PrereqStep {
        if depth > 5 {
            return PrereqStep::Unsatisfiable;
        }
        if let Some(group) = rules.ares_prerequisite_group(entry) {
            if !group.members().is_empty() || !group.alternates().is_empty() {
                let mut best_bldg: Option<i32> = None;
                let mut any_satisfied = false;
                for &m in group.members() {
                    match resolve_prereq_entry_rec(
                        rules,
                        m,
                        depth + 1,
                        eff_owner_mask,
                        is_own_con_yard,
                        is_eligible_prereq_building,
                        building_sort_key,
                    ) {
                        PrereqStep::Building(idx) => {
                            if best_bldg
                                .is_none_or(|cur| building_sort_key(idx) < building_sort_key(cur))
                            {
                                best_bldg = Some(idx);
                            }
                        }
                        PrereqStep::SatisfiedWithoutNode => {
                            any_satisfied = true;
                        }
                        PrereqStep::Unsatisfiable => {}
                    }
                }
                if let Some(best) = best_bldg {
                    return PrereqStep::Building(best);
                }
                if any_satisfied
                    || group.alternates().iter().any(|alt| {
                        rules
                            .object_in_category(alt.category(), alt.id())
                            .is_some_and(|o| owner_allows(o, eff_owner_mask, rules))
                    })
                {
                    return PrereqStep::SatisfiedWithoutNode;
                }
                return PrereqStep::Unsatisfiable;
            }
        }
        match entry {
            Prerequisite::Building(idx) => {
                if is_eligible_prereq_building(idx) {
                    PrereqStep::Building(idx)
                } else if is_own_con_yard(idx) {
                    PrereqStep::SatisfiedWithoutNode
                } else {
                    PrereqStep::Unsatisfiable
                }
            }
            Prerequisite::Group(group) => {
                let list = rules.prerequisite_list(group);
                if list.is_empty() {
                    return PrereqStep::SatisfiedWithoutNode;
                }
                let mut best_bldg: Option<i32> = None;
                let mut any_satisfied = false;
                for &m in list {
                    match resolve_prereq_entry_rec(
                        rules,
                        m,
                        depth + 1,
                        eff_owner_mask,
                        is_own_con_yard,
                        is_eligible_prereq_building,
                        building_sort_key,
                    ) {
                        PrereqStep::Building(idx) => {
                            if best_bldg
                                .is_none_or(|cur| building_sort_key(idx) < building_sort_key(cur))
                            {
                                best_bldg = Some(idx);
                            }
                        }
                        PrereqStep::SatisfiedWithoutNode => {
                            any_satisfied = true;
                        }
                        PrereqStep::Unsatisfiable => {}
                    }
                }
                if let Some(best) = best_bldg {
                    PrereqStep::Building(best)
                } else if any_satisfied {
                    PrereqStep::SatisfiedWithoutNode
                } else {
                    PrereqStep::Unsatisfiable
                }
            }
            Prerequisite::GenericGroup(_) => PrereqStep::Unsatisfiable,
        }
    }

    let resolve_prereq_entry = |entry: Prerequisite| -> PrereqStep {
        resolve_prereq_entry_rec(
            rules,
            entry,
            0,
            eff_owner_mask,
            &is_own_con_yard,
            &is_eligible_prereq_building,
            &building_sort_key,
        )
    };

    let resolve_object_prereqs = |obj: &ObjectType| -> Option<Vec<i32>> {
        let mut deps = Vec::new();
        if rules.ares_form() {
            let mut lists = obj.ares_prerequisite_lists().peekable();
            if lists.peek().is_some() {
                let mut chosen: Option<Vec<i32>> = None;
                for list in lists {
                    let mut resolved = Vec::with_capacity(list.len());
                    let mut ok = true;
                    for &entry in list {
                        match resolve_prereq_entry(entry) {
                            PrereqStep::Building(b_idx) => {
                                if !resolved.contains(&b_idx) {
                                    resolved.push(b_idx);
                                }
                            }
                            PrereqStep::SatisfiedWithoutNode => {}
                            PrereqStep::Unsatisfiable => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        chosen = Some(resolved);
                        break;
                    }
                }
                deps.extend(chosen?);
            }
            if !obj.built_at().is_empty() {
                let factory_idx = obj
                    .built_at()
                    .iter()
                    .copied()
                    .filter(|&idx| is_eligible_building(idx))
                    .min_by_key(|&idx| building_sort_key(idx))?;
                if !deps.contains(&factory_idx) {
                    deps.push(factory_idx);
                }
            }
        } else {
            for &entry in &obj.prerequisite {
                match resolve_prereq_entry(entry) {
                    PrereqStep::Building(b_idx) => {
                        if !deps.contains(&b_idx) {
                            deps.push(b_idx);
                        }
                    }
                    PrereqStep::SatisfiedWithoutNode => {}
                    PrereqStep::Unsatisfiable => return None,
                }
            }
        }
        if obj.category == ObjectCategory::Building
            && let Some(host_name) = obj.building_upgrade().host()
        {
            let host_idx = rules.building_type_index(host_name)?;
            if !is_eligible_building(host_idx) {
                return None;
            }
            if !deps.contains(&host_idx) {
                deps.push(host_idx);
            }
        }
        Some(deps)
    };

    let mut nodes: BTreeSet<i32> = BTreeSet::new();
    let mut edges: BTreeMap<i32, BTreeSet<i32>> = BTreeMap::new();
    let mut referenced_as_dep: BTreeSet<i32> = BTreeSet::new();
    let mut queue: VecDeque<i32> = VecDeque::new();

    let has_explicit_seeds = !explicit_targets.is_empty() || !explicit_anchor_buildings.is_empty();
    let skip_default_seeds = seed_only_explicit && has_explicit_seeds;

    // 1a. Seed explicit whitelisted units, defenses, and expansion runways.
    for &target_id in explicit_targets {
        let Some(obj) = rules.object(target_id) else {
            continue;
        };
        if obj.naval && !include_naval {
            continue;
        }
        if rules
            .base_tech_manifest()
            .get(&obj.id)
            .is_some_and(|e| e.has_ai_lock)
        {
            continue;
        }
        if obj.category == ObjectCategory::Building && forbidden_building(&obj.id) {
            continue;
        }
        if let Some(obj_deps) = resolve_object_prereqs(obj) {
            for dep in obj_deps {
                referenced_as_dep.insert(dep);
                if nodes.insert(dep) {
                    queue.push_back(dep);
                }
            }
        }
    }

    // 1b. Seed explicit periodic-spawn, gunship, hijack, and airdrop anchor buildings directly into the tech chain!
    for &anchor_id in explicit_anchor_buildings {
        let Some(b_idx) = rules.building_type_index(anchor_id) else {
            continue;
        };
        if !is_eligible_prereq_building(b_idx) {
            continue;
        }
        referenced_as_dep.insert(b_idx);
        if nodes.insert(b_idx) {
            queue.push_back(b_idx);
        }
    }

    // 1c. Unless `seed_only_explicit` is active, seed from all ownable combat units
    // whose prerequisites resolve for this faction (or macro-side when `cross_subfaction`).
    if !skip_default_seeds {
        for cat in [
            ObjectCategory::Infantry,
            ObjectCategory::Vehicle,
            ObjectCategory::Aircraft,
        ] {
            let len = rules.type_array_ids(cat).len();
            for raw_idx in 0..len {
                let Some(obj) = rules.type_array_at(cat, raw_idx as i32) else {
                    continue;
                };
                if obj.spawned || (obj.naval && !include_naval) {
                    continue;
                }
                if rules
                    .base_tech_manifest()
                    .get(&obj.id)
                    .is_some_and(|e| e.has_ai_lock)
                {
                    continue;
                }
                let live_tl = get_live_tl(obj);
                if live_tl < 1 || live_tl > house_tech_level {
                    continue;
                }
                if cross_subfaction {
                    if !side_cross_subfaction_admits(obj, country_name, side_index, rules) {
                        continue;
                    }
                } else {
                    if !owner_allows(obj, country.owner_bit(), rules) {
                        continue;
                    }
                    let required = obj.required_houses_mask(rules);
                    if required != u32::MAX && required & country.actual == 0 {
                        continue;
                    }
                    let forbidden = obj.forbidden_houses_mask(rules);
                    if forbidden != u32::MAX && forbidden & country.actual != 0 {
                        continue;
                    }
                }
                if let Some(obj_deps) = resolve_object_prereqs(obj) {
                    for dep in obj_deps {
                        referenced_as_dep.insert(dep);
                        if nodes.insert(dep) {
                            queue.push_back(dep);
                        }
                    }
                }
            }
        }
    }

    // 2. Seed from ranked faction superweapon buildings (walking their prerequisites,
    // without keeping pure terminal superweapon buildings themselves unless referenced/anchored).
    let ranked_sw = rank_faction_superweapon_buildings_for_side(
        rules,
        &get_live_tl,
        house_tech_level,
        country_name,
        country,
        side_index,
        allow_superweapons,
        cross_subfaction,
    );
    let pure_sw_set: BTreeSet<i32> = ranked_sw.iter().copied().collect();
    if !skip_default_seeds {
        for &sw_idx in &ranked_sw {
            if let Some(sw_ty) = rules.building_type_at(sw_idx)
                && let Some(sw_deps) = resolve_object_prereqs(sw_ty)
            {
                for dep in sw_deps {
                    referenced_as_dep.insert(dep);
                    if nodes.insert(dep) {
                        queue.push_back(dep);
                    }
                }
            }
        }
    }

    // 3. Unless `seed_only_explicit` is active, seed eligible non-offensive `PowersUpBuilding=`
    // tech plugins whose host AND prerequisites are eligible for this faction/side.
    if !skip_default_seeds {
        let bldg_len = rules.type_array_ids(ObjectCategory::Building).len();
        for raw_idx in 0..bldg_len {
            let idx = raw_idx as i32;
            if !is_eligible_building(idx) {
                continue;
            }
            let Some(ty) = rules.building_type_at(idx) else {
                continue;
            };
            let Some(host_name) = ty.building_upgrade().host() else {
                continue;
            };
            let has_offensive_weapon = ty.spawns.is_some()
                || [ty.primary(), ty.weapon_at(1)]
                    .into_iter()
                    .flatten()
                    .any(|id| rules.weapon(id).is_some_and(|w| w.damage > 0 && !w.never_use));
            if has_offensive_weapon {
                continue;
            }
            let Some(host_idx) = rules.building_type_index(host_name) else {
                continue;
            };
            if !is_eligible_building(host_idx) || resolve_object_prereqs(ty).is_none() {
                continue;
            }
            if nodes.insert(idx) {
                queue.push_back(idx);
            }
        }
    }

    // 4. Backward BFS across building prerequisites and `PowersUpBuilding=` hosts.
    while let Some(cur_idx) = queue.pop_front() {
        let Some(cur_ty) = rules.building_type_at(cur_idx) else {
            continue;
        };
        if let Some(cur_deps) = resolve_object_prereqs(cur_ty) {
            for dep in cur_deps {
                if dep == cur_idx {
                    continue;
                }
                referenced_as_dep.insert(dep);
                edges.entry(dep).or_default().insert(cur_idx);
                if nodes.insert(dep) {
                    queue.push_back(dep);
                }
            }
        }
    }

    // Exclude terminal superweapon buildings unless another unit/tech explicitly depends on them.
    let kept_nodes: BTreeSet<i32> = nodes
        .into_iter()
        .filter(|idx| !pure_sw_set.contains(idx) || referenced_as_dep.contains(idx))
        .collect();

    let mut indegree: BTreeMap<i32, usize> = kept_nodes.iter().map(|&idx| (idx, 0)).collect();
    for (&u, children) in &edges {
        if !kept_nodes.contains(&u) {
            continue;
        }
        for &v in children {
            if let Some(deg) = indegree.get_mut(&v) {
                *deg += 1;
            }
        }
    }

    let mut result = Vec::with_capacity(kept_nodes.len());
    let mut visited = BTreeSet::new();
    while result.len() < kept_nodes.len() {
        let next = kept_nodes
            .iter()
            .copied()
            .filter(|idx| !visited.contains(idx) && indegree.get(idx).copied().unwrap_or(0) == 0)
            .min_by_key(|&idx| building_sort_key(idx))
            .or_else(|| {
                // Cycle breaker fallback: deterministic lowest sort key.
                kept_nodes
                    .iter()
                    .copied()
                    .filter(|idx| !visited.contains(idx))
                    .min_by_key(|&idx| building_sort_key(idx))
            });
        let Some(chosen) = next else {
            break;
        };
        visited.insert(chosen);
        result.push(chosen);
        if let Some(children) = edges.get(&chosen) {
            for &v in children {
                if let Some(deg) = indegree.get_mut(&v) {
                    *deg = deg.saturating_sub(1);
                }
            }
        }
    }
    result
}

#[cfg(all(test, tests_sim_base))]
mod rule_graph_tests {
    use super::*;
    use crate::rules::ini_parser::IniFile;

    #[test]
    fn superweapon_ranker_orders_by_tech_level_cost_and_recharge_without_hardcoded_ids() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[Countries]\n0=CustomNation\n\
             [CustomNation]\nSide=FourthSide\n\
             [Sides]\nGDI=CustomNation\nNod=CustomNation\nThirdSide=CustomNation\nFourthSide=CustomNation\n\
             [SuperWeaponTypes]\n0=MinorShieldSW\n1=GrandTempestSW\n2=TieBreakerSlowSW\n\
             [MinorShieldSW]\nType=ForceShield\nRechargeTime=5\n\
             [GrandTempestSW]\nType=LightningStorm\nRechargeTime=10\n\
             [TieBreakerSlowSW]\nType=MultiMissile\nRechargeTime=12\n\
             [BuildingTypes]\n0=CUSTOM_SHIELD_HUB\n1=CUSTOM_APEX_CORE\n2=CUSTOM_DEEP_SILO\n\
             [CUSTOM_SHIELD_HUB]\nOwner=CustomNation\nTechLevel=9\nCost=2500\nSuperWeapon=MinorShieldSW\n\
             [CUSTOM_APEX_CORE]\nOwner=CustomNation\nTechLevel=10\nCost=5000\nSuperWeapon=GrandTempestSW\n\
             [CUSTOM_DEEP_SILO]\nOwner=CustomNation\nTechLevel=10\nCost=5000\nSuperWeapon=TieBreakerSlowSW\n",
        ))
        .unwrap();

        let masks = CountryBuildMasks::for_country(&rules, "CustomNation");
        let ranked =
            rank_faction_superweapon_buildings(&rules, |ty| ty.tech_level, 10, masks, 3, true);
        let ids: Vec<&str> = ranked
            .iter()
            .filter_map(|&idx| rules.building_type_at(idx).map(|t| t.id.as_str()))
            .collect();
        assert_eq!(
            ids,
            vec!["CUSTOM_DEEP_SILO", "CUSTOM_APEX_CORE", "CUSTOM_SHIELD_HUB"],
            "expected descending (TechLevel, Cost, RechargeTime) order without hardcoded SW names"
        );
    }

    #[test]
    fn reverse_prerequisite_climber_discovers_host_before_powers_up_plugin_and_tech_chain() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[Countries]\n0=CustomSubA\n\
             [CustomSubA]\nSide=FourthSide\n\
             [Sides]\nGDI=CustomSubA\nNod=CustomSubA\nThirdSide=CustomSubA\nFourthSide=CustomSubA\n\
             [SuperWeaponTypes]\n0=CustomStormSW\n\
             [CustomStormSW]\nType=LightningStorm\nRechargeTime=10\n\
             [BuildingTypes]\n0=ADDON_PLUG\n1=TECH_HOST\n2=CUSTOM_RADAR\n3=CUSTOM_WF\n4=CUSTOM_PWR\n5=CUSTOM_SW\n\
             [CUSTOM_PWR]\nOwner=CustomSubA\nTechLevel=1\nCost=600\nPower=200\n\
             [CUSTOM_WF]\nOwner=CustomSubA\nTechLevel=2\nCost=2000\nFactory=UnitType\nPrerequisite=CUSTOM_PWR\n\
             [CUSTOM_RADAR]\nOwner=CustomSubA\nTechLevel=4\nCost=1200\nRadar=yes\nPrerequisite=CUSTOM_PWR\n\
             [TECH_HOST]\nOwner=CustomSubA\nTechLevel=6\nCost=1800\nUpgrades=1\nPrerequisite=CUSTOM_WF,CUSTOM_RADAR\n\
             [ADDON_PLUG]\nOwner=CustomSubA\nTechLevel=8\nCost=1000\nPowersUpBuilding=TECH_HOST\nPrerequisite=TECH_HOST\n\
             [CUSTOM_SW]\nOwner=CustomSubA\nTechLevel=10\nCost=5000\nSuperWeapon=CustomStormSW\nPrerequisite=ADDON_PLUG\n\
             [VehicleTypes]\n0=HEAVY_TANK_T3\n\
             [HEAVY_TANK_T3]\nOwner=CustomSubA\nTechLevel=9\nCost=2200\nPrerequisite=CUSTOM_WF,ADDON_PLUG\n",
        ))
        .unwrap();

        let masks = CountryBuildMasks::for_country(&rules, "CustomSubA");
        let chain = infer_reverse_prerequisite_tech_chain(
            &rules,
            |ty| ty.tech_level,
            10,
            masks,
            3,
            true,
            false,
        );
        let ids: Vec<&str> = chain
            .iter()
            .filter_map(|&idx| rules.building_type_at(idx).map(|t| t.id.as_str()))
            .collect();
        let pos = |name: &str| ids.iter().position(|&id| id == name).expect(name);
        assert!(pos("CUSTOM_PWR") < pos("CUSTOM_WF"));
        assert!(pos("CUSTOM_PWR") < pos("CUSTOM_RADAR"));
        assert!(pos("CUSTOM_WF") < pos("TECH_HOST"));
        assert!(pos("CUSTOM_RADAR") < pos("TECH_HOST"));
        assert!(
            pos("TECH_HOST") < pos("ADDON_PLUG"),
            "PowersUpBuilding host must strictly precede plugin even when plugin has lower array index: {ids:?}"
        );
        assert!(
            !ids.contains(&"CUSTOM_SW"),
            "terminal superweapon building should stay out of prerequisite tech chain: {ids:?}"
        );
    }

    #[test]
    fn support_power_tech_labs_and_plugs_are_not_superweapons_and_generic_prereqs_climb() {
        // Reproduces Ares multi-faction tech trees where tech labs, radars, and
        // `PowersUpBuilding=` subfaction plugs attach minor support powers (`DisableableFromShell=no`),
        // buildings list their ConYard (`ConstructionYard=yes, TechLevel=-1`) first in `Prerequisite=`,
        // and T3 units depend on custom `[GenericPrerequisites]` groups.
        let ini = IniFile::from_str(
            "[Countries]\n0=SubFactionA\n1=SubFactionB\n\
             [SubFactionA]\nSide=ThirdSide\n\
             [SubFactionB]\nSide=ThirdSide\n\
             [Sides]\nGDI=SubFactionA\nNod=SubFactionA\nThirdSide=SubFactionA,SubFactionB\n\
             [AI]\nBuildConst=SIDE3_CNST\nBuildPower=SIDE3_POWR\nBuildBarracks=SIDE3_BARR\n\
             BuildRefinery=SIDE3_REFN\nBuildWeapons=SIDE3_WEAP\nBuildRadar=SIDE3_RADR\nBuildTech=SIDE3_TECH\n\
             [GenericPrerequisites]\n\
             CUSTOM_PLUG_GRP=PLUG_ALPHA,PLUG_BETA\n\
             CUSTOM_RADAR_GRP=SIDE3_RADR\n\
             CUSTOM_TECH_GRP=SIDE3_TECH\n\
             [SuperWeaponTypes]\n0=MinorSupportA\n1=PlugBuffSW\n2=TrueDominatorSW\n\
             [MinorSupportA]\nType=SonarPulse\nRechargeTime=3\nDisableableFromShell=no\n\
             [PlugBuffSW]\nType=PsychicReveal\nRechargeTime=4\nDisableableFromShell=no\n\
             [TrueDominatorSW]\nType=PsychicDominator\nRechargeTime=10\nDisableableFromShell=no\n\
             [BuildingTypes]\n0=SIDE3_CNST\n1=SIDE3_POWR\n2=SIDE3_BARR\n3=SIDE3_REFN\n4=SIDE3_WEAP\n\
             5=SIDE3_RADR\n6=SIDE3_TECH\n7=PLUG_ALPHA\n8=PLUG_BETA\n9=SIDE3_DOMINATOR\n\
             [SIDE3_CNST]\nOwner=SubFactionA,SubFactionB\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=-1\nCost=3000\n\
             [SIDE3_POWR]\nOwner=SubFactionA,SubFactionB\nTechLevel=1\nCost=600\nPower=200\nPrerequisite=SIDE3_CNST\n\
             [SIDE3_BARR]\nOwner=SubFactionA,SubFactionB\nTechLevel=1\nCost=500\nFactory=InfantryType\nPrerequisite=SIDE3_CNST,SIDE3_POWR\n\
             [SIDE3_REFN]\nOwner=SubFactionA,SubFactionB\nTechLevel=2\nCost=2000\nRefinery=yes\nPrerequisite=SIDE3_CNST,SIDE3_POWR\n\
             [SIDE3_WEAP]\nOwner=SubFactionA,SubFactionB\nTechLevel=3\nCost=2000\nFactory=UnitType\nPrerequisite=SIDE3_CNST,SIDE3_REFN\n\
             [SIDE3_RADR]\nOwner=SubFactionA,SubFactionB\nTechLevel=4\nCost=1200\nRadar=yes\nSuperWeapon=MinorSupportA\nPrerequisite=SIDE3_CNST,SIDE3_REFN\n\
             [SIDE3_TECH]\nOwner=SubFactionA,SubFactionB\nTechLevel=6\nCost=2000\nUpgrades=1\nSuperWeapon=MinorSupportA\nPrerequisite=SIDE3_CNST,SIDE3_WEAP,CUSTOM_RADAR_GRP\n\
             [PLUG_ALPHA]\nOwner=SubFactionA,SubFactionB\nRequiredHouses=SubFactionA\nTechLevel=8\nCost=1000\nPowersUpBuilding=SIDE3_TECH\nSuperWeapon=PlugBuffSW\nPrerequisite=SIDE3_CNST,CUSTOM_TECH_GRP\n\
             [PLUG_BETA]\nOwner=SubFactionA,SubFactionB\nRequiredHouses=SubFactionB\nTechLevel=8\nCost=1000\nPowersUpBuilding=SIDE3_TECH\nSuperWeapon=PlugBuffSW\nPrerequisite=SIDE3_CNST,CUSTOM_TECH_GRP\n\
             [SIDE3_DOMINATOR]\nOwner=SubFactionA,SubFactionB\nTechLevel=10\nCost=5000\nSuperWeapon=TrueDominatorSW\nPrerequisite=SIDE3_CNST,CUSTOM_PLUG_GRP\n\
             [VehicleTypes]\n0=HEAVY_T3_UNIT\n\
             [HEAVY_T3_UNIT]\nOwner=SubFactionA\nTechLevel=9\nCost=2000\nPrerequisite=SIDE3_WEAP,CUSTOM_PLUG_GRP\n",
        );
        let rules = {
            let _ares = crate::rules::ares_switch::read_ares_way(true);
            RuleSet::from_ini(&ini).unwrap()
        };
        assert!(rules.ares_form());

        let tech = rules.object("SIDE3_TECH").unwrap();
        let plug_a = rules.object("PLUG_ALPHA").unwrap();
        let dom = rules.object("SIDE3_DOMINATOR").unwrap();
        assert!(
            !is_terminal_superweapon_building(&rules, tech, tech.tech_level),
            "Tech lab with minor support power must NEVER be classified as a superweapon"
        );
        assert!(
            !is_terminal_superweapon_building(&rules, plug_a, plug_a.tech_level),
            "PowersUpBuilding subfaction plug with support power must NEVER be classified as a superweapon"
        );
        assert!(
            is_terminal_superweapon_building(&rules, dom, dom.tech_level),
            "True T10 strategic superweapon must be recognized even when DisableableFromShell=no"
        );

        let masks = CountryBuildMasks::for_country(&rules, "SubFactionA");
        // Even with `super_weapons = false` (`sw_disabled`), tech chain climbs cleanly through ConYard + GenericPrerequisites + Plug!
        let chain = infer_reverse_prerequisite_tech_chain(
            &rules,
            |ty| ty.tech_level,
            10,
            masks,
            2,
            false,
            false,
        );
        let ids: Vec<&str> = chain
            .iter()
            .filter_map(|&idx| rules.building_type_at(idx).map(|t| t.id.as_str()))
            .collect();
        let pos = |name: &str| {
            ids.iter()
                .position(|&id| id == name)
                .unwrap_or_else(|| panic!("missing {name} in {ids:?}"))
        };
        assert!(pos("SIDE3_RADR") < pos("SIDE3_TECH"), "chain={ids:?}");
        assert!(pos("SIDE3_TECH") < pos("PLUG_ALPHA"), "chain={ids:?}");
        assert!(
            !ids.contains(&"PLUG_BETA"),
            "foreign subfaction plug must not enter SubFactionA chain: {ids:?}"
        );
        assert!(
            !ids.contains(&"SIDE3_DOMINATOR"),
            "terminal superweapon must not enter prerequisite chain: {ids:?}"
        );

        let ranked_sw =
            rank_faction_superweapon_buildings(&rules, |ty| ty.tech_level, 10, masks, 2, true);
        let sw_ids: Vec<&str> = ranked_sw
            .iter()
            .filter_map(|&idx| rules.building_type_at(idx).map(|t| t.id.as_str()))
            .collect();
        assert_eq!(sw_ids, vec!["SIDE3_DOMINATOR"]);
    }
}
