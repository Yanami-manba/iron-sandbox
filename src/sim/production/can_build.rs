// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! What a house may build: `HouseClass::CanBuild @ 0x004F7870`,
//! `ObjectTypeClass::FindFactory @ 0x005F7900` (vtable `+0x94` of every
//! TechnoType class) and `HouseClass::CheckBuildLimit @ 0x0050B370`.
//!
//! The computer's unit choosers (`sim::ai_unit_choice`) ask CanBuild with
//! neither flag; FindFactory asks it with both, which skips to the build
//! limit. The chooser dispatch (`sim::ai_base_building`) and the AI trigger
//! factory check (`vera20k-sim-teams`) ask FindFactory. The player's
//! sidebar, its PRODUCE event and the per-frame production check ask all
//! three (`production_tech`).
//!
//! Evidence: instruction reading of all three bodies;
//! `tools/can_build_oracle.py` runs the original CanBuild and
//! CheckBuildLimit (replayed by `can_build_tests`), and
//! `tools/ai_team_oracle.py` runs the choosers with CanBuild's answers
//! hooked.
//!
//! RESIDUALS:
//! - Not a difference: `RequiredHouses=` also admits the countries in the
//!   house's masks (`+0x2C4..+0x2D0`, `0x004F7A07..0x004F7A51`), but only the
//!   House constructor writes them (zero; operand census of each offset,
//!   2026-10-12), so it admits the house's own country only, as VERA does.

use crate::map::entities::EntityCategory;
use crate::rules::object_type::{FactoryType, ObjectCategory, ObjectType, TechnoTypeCategory};
use crate::rules::prerequisite::{Prerequisite, PrerequisiteGroup};
use crate::rules::rule_policy::DoubleOwnedPolicy;
use crate::rules::ruleset::RuleSet;
use crate::sim::cell_rect::PlayfieldBounds;
use crate::sim::cheats::debug_flags_for;
use crate::sim::entity_store::EntityStore;
use crate::sim::ext_modules::ExtModules;
use crate::sim::ext_modules::ext_module_forbids;
use crate::sim::ext_modules::module_refuses_production;
use crate::sim::ext_modules::{ext_module_ignores_prerequisites, module_grants_production};
use crate::sim::house_state::{HouseDifficulty, HouseState};
use crate::sim::house_tracking::HouseTracking;
use crate::sim::houses::Houses;
use crate::sim::intern::InternedId;
use crate::sim::intern::StringInterner;
use crate::sim::mission::{MissionId, MissionType};
use crate::sim::production::ProductionState;
use crate::sim::scenario_session::ScenarioSession;
use crate::sim::trigger_runtime::TriggerRuntime;
use crate::sim::world::FrameChannel;
use crate::sim::world::TypeTechLevels;
use crate::sim::world::determine_house_edge;
use crate::sim::world::entity_object_type;
use crate::sim::world::gated::DebugTools;
use crate::sim::world::house_is_human_player;
use crate::sim::world::{SimSoundEvent, Simulation};

#[cfg(all(test, tests_sim_production))]
#[path = "thief_capture_tests.rs"]
mod thief_capture_tests;

/// `HouseClass::CanBuild`'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanBuild {
    /// 0.
    No,
    /// 1.
    Yes,
    /// -1: the house is at the type's build limit.
    AtLimit,
}

pub(crate) fn dynamic_ai_preset(
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
) -> Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset> {
    crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(debug_tools, houses, rules, owner)
}

pub(crate) fn dynamic_ai_whitelisted_cap_bypass(
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    rules: &RuleSet,
    obj: &ObjectType,
) -> bool {
    crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(preset, rules, obj)
}

pub(crate) fn dynamic_ai_live_and_queued_count(
    interner: &StringInterner,
    production: &ProductionState,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    obj: &ObjectType,
) -> i32 {
    crate::sim::ai_base_defense::dynamic_ai_live_and_queued_count(
        interner, production, houses, rules, owner, preset, obj,
    )
}

fn cross_subfaction_factory_owners_qualifies(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    target: &ObjectType,
) -> bool {
    if crate::sim::factory_owners::qualifies(entities, interner, rules, house, target) {
        return true;
    }
    let allowed = target.factory_owners();
    let forbidden = target.forbidden_factory_owners();
    let country_name = interner.resolve(house.house_type_id());
    let matches_country = |cid: &str| -> bool {
        !cid.is_empty()
            && crate::sim::factory_owners::parent_or_self_country(rules, cid).is_some_and(|cidx| {
                (allowed.is_empty() || allowed.contains(&cidx)) && !forbidden.contains(&cidx)
            })
    };
    let any_side_country_accepted = matches_country(country_name)
        || rules.cooperative_country_candidates().any(|(cid, _)| {
            rules.country_side_index_raw(cid) == Some(house.side_index())
                && !rules.country_or_parent_multiplay_passive(cid)
                && matches_country(cid)
        });
    if !any_side_country_accepted {
        return false;
    }
    house.base_projection().buildings().iter().any(|&id| {
        entities.get(id).is_some_and(|building| {
            interner
                .object_type(building.type_ref(), rules)
                .is_some_and(|ty| {
                    ty.factory_has_all_plans()
                        || ty.factory_type() == Some(FactoryType::for_category(target.category))
                })
        })
    })
}

fn owns_prerequisites_or_whitelisted_fallback(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    obj: &ObjectType,
    dyn_preset: Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset>,
) -> bool {
    if owns_prerequisites(entities, interner, rules, house, obj) {
        return true;
    }
    if obj.category == ObjectCategory::Building
        || !dynamic_ai_whitelisted_cap_bypass(dyn_preset, rules, obj)
    {
        return false;
    }
    let Some(preset) = dyn_preset else {
        return false;
    };
    let cross_subfaction = preset.ext.cross_subfaction;
    let country_name = interner.resolve(house.house_type_id());
    let country_masks = crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country_name);
    let side_index = house.side_index();

    let is_side_buildable_bldg = |b_idx: i32| -> bool {
        let Some(b) = rules.building_type_at(b_idx) else {
            return false;
        };
        if b.wall || b.build_limit == 0 || preset.ext.forbids_building(&b.id) {
            return false;
        }
        if rules
            .base_tech_manifest()
            .get(&b.id)
            .is_some_and(|e| e.has_ai_lock)
        {
            return false;
        }
        if b.construction_yard {
            return b.planned_for_side(side_index)
                && if cross_subfaction {
                    crate::sim::ai_buildable::side_cross_subfaction_admits(
                        b,
                        country_name,
                        side_index,
                        rules,
                    )
                } else {
                    crate::sim::ai_buildable::owner_allows(b, country_masks.owner_bit(), rules)
                };
        }
        let b_base_tl = rules
            .base_tech_manifest()
            .get(&b.id)
            .map_or(b.tech_level, |e| e.tech_level);
        if b_base_tl < 0 {
            return false;
        }
        if crate::sim::ai_buildable::building_requires_foreign_con_yard(
            rules,
            b,
            country_name,
            country_masks,
            side_index,
            cross_subfaction,
        ) {
            return false;
        }
        if cross_subfaction {
            crate::sim::ai_buildable::candidate_allowed_cross_subfaction(
                b,
                country_name,
                side_index,
                true,
                rules,
            )
        } else {
            crate::sim::ai_buildable::candidate_allowed(b, country_masks, side_index, true, rules)
        }
    };

    let eff_owner_mask = if cross_subfaction {
        crate::sim::ai_buildable::side_owner_mask(rules, country_name, side_index)
    } else {
        country_masks.owner_bit()
    };

    let entry_satisfiable_by_own_tree = |entry: Prerequisite| -> bool {
        if rules.ares_form()
            && let Some(group) = rules.ares_prerequisite_group(entry)
        {
            return group.members().iter().any(|m| match *m {
                Prerequisite::Building(idx) => is_side_buildable_bldg(idx),
                Prerequisite::Group(_) | Prerequisite::GenericGroup(_) => false,
            }) || group.alternates().iter().any(|alt| {
                rules
                    .object_in_category(alt.category(), alt.id())
                    .is_some_and(|o| {
                        crate::sim::ai_buildable::owner_allows(o, eff_owner_mask, rules)
                    })
            });
        }
        match entry {
            Prerequisite::Building(idx) => is_side_buildable_bldg(idx),
            Prerequisite::Group(grp) => rules.prerequisite_list(grp).iter().any(|m| match *m {
                Prerequisite::Building(idx) => is_side_buildable_bldg(idx),
                Prerequisite::Group(_) | Prerequisite::GenericGroup(_) => false,
            }),
            Prerequisite::GenericGroup(_) => false,
        }
    };

    let any_list_satisfiable_by_own_tree = if rules.ares_form() {
        let mut lists = obj.ares_prerequisite_lists().peekable();
        if lists.peek().is_none() {
            true
        } else {
            lists.any(|list| list.iter().copied().all(entry_satisfiable_by_own_tree))
        }
    } else {
        obj.prerequisite
            .iter()
            .copied()
            .all(entry_satisfiable_by_own_tree)
    };
    if any_list_satisfiable_by_own_tree {
        return false;
    }

    // `obj` depends on an off-side / stolen-tech / unbuildable prerequisite building:
    // admit once the AI owns a live matching-category primary factory (+ T2/T3 tech tier).
    let wanted_ft = FactoryType::for_category(obj.category);
    let wanted_naval = obj.category == ObjectCategory::Vehicle && obj.naval;
    let owns_matching_factory = house.base_projection().buildings().iter().any(|&id| {
        entities.get(id).is_some_and(|b| {
            !b.lifecycle.in_limbo()
                && b.lifecycle.object_alive()
                && !b.death.is_dying()
                && entity_object_type(interner, b, rules).is_some_and(|bt| {
                    bt.factory_type() == Some(wanted_ft) && bt.naval == wanted_naval
                })
        })
    });
    if !owns_matching_factory {
        return false;
    }
    let base_tl = rules
        .base_tech_manifest()
        .get(&obj.id)
        .map_or(obj.tech_level, |e| e.tech_level);
    let owns_build_tech = house.base_projection().buildings().iter().any(|&id| {
        entities.get(id).is_some_and(|b| {
            !b.lifecycle.in_limbo()
                && entity_object_type(interner, b, rules)
                    .is_some_and(|bt| rules.is_build_tech(&bt.id))
        })
    });
    if base_tl >= 8 {
        owns_build_tech || crate::sim::armory::house_owns_t3_tech(entities, interner, rules, house)
    } else if base_tl >= 5 {
        owns_build_tech || crate::sim::armory::house_owns_t2_tech(entities, interner, rules, house)
    } else {
        true
    }
}

/// Brutal VERA leaves civilians out of its production roster, including
/// when scenario rules or a Secret Lab unlock one for ordinary production.
pub(super) fn brutal_vera_bans_civilian(
    houses: &Houses,
    owner: InternedId,
    obj: &ObjectType,
) -> bool {
    obj.category != ObjectCategory::Building
        && (obj.civilian || obj.techno_category == TechnoTypeCategory::Civilian)
        && houses.get(&owner).is_some_and(|house| {
            !house.is_human()
                && house.ai_profile() != crate::rules::vera_ai::AiProfile::Original
                && house.difficulty() == HouseDifficulty::Hard
        })
}

/// `HouseClass::CanBuild @ 0x004F7870` for house `owner` and type `obj`.
///
/// A type VERA's room bans ([`crate::sim::game_options::RoomBans`]) or a
/// Wasm module's `ProductionAllowed` answer disallows, or a module's
/// `AllowType` forbids, is refused first, whatever the flags. With
/// `skip_tech` (the first flag),
/// only the build limit is asked ([`build_limit`]). Otherwise, in order (`0x004F7889..0x004F7BE5`):
/// - `TechnoType+0xC98` refuses; only the constructor writes it, with 0
///   (`0x007113CC`);
/// - a `PrerequisiteOverride=` BuildingType the house has on the map
///   (`+0x5550`) skips to the build limit;
/// - a matching owned Secret Lab grant skips to the build limit;
/// - `TechLevel=-1` refuses;
/// - `RequiresStolenThirdTech=`, `RequiresStolenSovietTech=` or
///   `RequiresStolenAlliedTech=` (`+0xD9B`, `+0xD9C`, `+0xD9D`) refuses
///   unless the house stole that tech;
/// - `RequiredHouses=` (`+0xDA0`) without the house's bit refuses;
/// - `ForbiddenHouses=` (`+0xDA4`) with it refuses;
/// - with super weapons off (`0xA8B263`), a BuildingType whose
///   `SuperWeapon=` is `DisableableFromShell=` refuses unless `[General]
///   BuildTech=` lists it;
/// - a TechLevel above the house's (`+0x1D4`, signed) refuses;
/// - a house no human controls is answered Yes: neither its prerequisites
///   nor its build limit are asked;
/// - a human house needs every `Prerequisite=` entry on the map
///   ([`prerequisite_on_map`], `0x004F7BF1..0x004F7F52`), then the build
///   limit.
///
/// Nothing here reads `Owner=`: [`find_factory`] matches it against the
/// factory building's, so a captured factory of another side builds that
/// side's types.
///
/// When Ares plays, installed CanBuild10021B00 replaces that stock outer route:
/// ordinary qualification includes FactoryOwners100221A0, and a prerequisite
/// override or lab grant still needs the shared factory search10020D40. Offline
/// factories answer AtLimit; online candidates continue to the common limit
/// owner, whose Ares signed-capacity branch has executed component controls in
/// `tools/rules_oracle/ares_factory_owners.json`. This does not claim the whole
/// Ares qualification prefix, every additional prerequisite policy or hijacking.
pub fn can_build(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
    skip_tech: bool,
    count_in_production: bool,
) -> CanBuild {
    if brutal_vera_bans_civilian(houses, owner, obj) {
        return CanBuild::No;
    }
    if crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner)
        && crate::sim::commander_bridge::is_spawner_child_object(rules, obj)
    {
        return CanBuild::No;
    }
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    if let Some(p) = dyn_preset {
        let tier_idx = crate::sim::ai_base_defense::dynamic_ai_tier_idx(debug_tools);
        if (obj.category == ObjectCategory::Building && p.ext.forbids_building(&obj.id))
            || p.ext.effective_unit_cap(&obj.id, tier_idx) == Some(0)
        {
            return CanBuild::No;
        }
        if obj.category != ObjectCategory::Building
            && p.ext.is_pre_t3_only_unit(&obj.id)
            && houses.get(&owner).is_some_and(|house| {
                crate::sim::ai_base_defense::dynamic_ai_house_owns_active_t3_tech_lab(
                    entities, interner, rules, house,
                )
            })
        {
            return CanBuild::No;
        }
    }
    let trainer = debug_flags_for(session, debug_tools, houses, owner);
    if trainer.tech_all {
        if let Some(house) = houses.get(&owner)
            && house.uses_player_rules(session.rule_policy())
        {
            if !owns_upgrade_host_on_map(interner, rules, house, obj) {
                return CanBuild::No;
            }
            if !rules.base_tech_manifest().is_empty() {
                let base = rules.base_tech_manifest().get(&obj.id);
                let is_curated =
                    crate::sim::armory::curated_side_super_unit_side_for_rules(&obj.id, rules)
                        .is_some();
                if obj.civilian
                    || base.is_some_and(|e| {
                        e.has_ai_lock
                            || (!is_curated && (!e.has_explicit_owner || e.owner_sides_mask == 0))
                    })
                    || (!is_curated
                        && base.is_some_and(|e| e.tech_level < 1 || e.tech_level > 10))
                {
                    return CanBuild::No;
                }
            }
        }
        return build_limit(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
            count_in_production,
        );
    }
    // VERA's room bans (`RoomBans`, no gamemd option) refuse a banned type
    // to every house, ahead of the build-limit-only FindFactory route the
    // computer's teams take.
    if session.game_options().bans.bans_type(obj) {
        return CanBuild::No;
    }
    // VERA extension, Wasm module `ProductionAllowed` (RFC 0001 appendix
    // 4.5, `sim::ext_modules::decide`): a type a module disallowed to this
    // house at the latest once-per-frame step is refused here, at
    // CanBuild's entry, whatever the flags, as a room ban is. Without a
    // refusal kept this is one branch.
    // A Wasm module's `AllowType` forbid (RFC 0001 appendix 5.3, VERA-only)
    // refuses the type to this house the same way, on every route.
    if module_refuses_production(houses, triggers, rules, owner, obj)
        || ext_module_forbids(houses, ext_modules, rules, owner, obj)
    {
        return CanBuild::No;
    }
    // VERA extension, RFC 0001 0.3.0: a module's `IgnorePrerequisites` on
    // this house, or a `ProductionAllowed` answer of 2 for this type, skips
    // the technology, country and prerequisite gates below as the trainer's
    // Tech All does, after the bans and refusals above, keeping the limits.
    if skip_tech
        || ext_module_ignores_prerequisites(houses, ext_modules, owner)
        || module_grants_production(houses, triggers, rules, owner, obj)
    {
        return build_limit(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
            count_in_production,
        );
    }
    let Some(house) = houses.get(&owner) else {
        return CanBuild::No;
    };
    let player_rules = house.uses_player_rules(session.rule_policy());
    let ares = rules.ares_form();
    let tech_grant = crate::sim::cheats::trainer_player_tech_grant(
        session,
        debug_tools,
        houses,
        rules,
        owner,
        obj,
    );
    let ignore_prereqs = crate::sim::cheats::trainer_ignore_prerequisites(
        session,
        debug_tools,
        houses,
        owner,
    );

    // Custom Attached Units, Commander Armory Branches, and Curated Faction Super-Units
    // unlock naturally by T1/T2/T3 tier + matching factory (without flooding the sidebar!).
    if let crate::sim::armory::TechGrantKind::TierBoundSpecial { required_tier } = tech_grant {
        if player_rules && !owns_upgrade_host_on_map(interner, rules, house, obj) {
            return CanBuild::No;
        }
        let base_entry = rules.base_tech_manifest().get(&obj.id);
        let is_curated =
            crate::sim::armory::curated_side_super_unit_side_for_rules(&obj.id, rules).is_some();
        if player_rules
            && (base_entry.is_some_and(|e| e.has_ai_lock)
                || (!is_curated
                    && base_entry.is_some_and(|e| e.tech_level < 1 || e.tech_level > 10)))
        {
            return CanBuild::No;
        }
        if ares {
            let prerequisites = obj.techno_combat().prerequisites();
            if !prerequisites.admits_theater(session.theater())
                || prerequisites
                    .negatives()
                    .iter()
                    .any(|&entry| prerequisite_on_map(entities, interner, rules, house, entry))
            {
                return CanBuild::No;
            }
        }
        let tier_ok = ignore_prereqs
            || required_tier <= 1
            || (required_tier == 2
                && crate::sim::armory::house_owns_t2_tech(entities, interner, rules, house))
            || (required_tier >= 3
                && crate::sim::armory::house_owns_t3_tech(entities, interner, rules, house));
        if !tier_ok {
            return CanBuild::No;
        }
        if ares {
            match query_factory(
                entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                houses,
                triggers,
                ext_modules,
                rules,
                owner,
                obj,
                true,
                true,
                false,
                true,
            ) {
                FactorySearch::Missing | FactorySearch::BuildLimitRefused => return CanBuild::No,
                FactorySearch::Offline => return CanBuild::AtLimit,
                FactorySearch::Online(_) | FactorySearch::Primary(_) => {}
            }
        }
        return build_limit(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
            count_in_production,
        );
    }

    let status = requirements_met(
        entities,
        interner,
        type_tech_levels,
        session,
        debug_tools,
        houses,
        rules,
        owner,
        house,
        obj,
    );
    // ONLY `RequirementStatus::Overridden` skips `status < Complete`; `ignore_prereqs`
    // must NEVER bypass `TechLevel=-1/11`, `AILOCK`, or Forbidden status checks!
    if !ares && status == RequirementStatus::Overridden {
        return build_limit(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
            count_in_production,
        );
    }
    // Ares qualification4 skips ordinary requirements/prerequisites, but its
    // outer CanBuild10021BA1 still asks the real factory and build-limit owners.
    // Ares PrereqValidate10021B00 refuses every answer below Complete, its
    // Unbuildable included.
    if status < RequirementStatus::Complete {
        return CanBuild::No;
    }
    if !rules.ares_form() && !player_rules {
        return CanBuild::Yes;
    }
    if status != RequirementStatus::Overridden && player_rules {
        let cross_side_preset = tech_grant == crate::sim::armory::TechGrantKind::PresetNormalTree
            && crate::sim::cheats::trainer_commander_preset_side(debug_tools, house.side_index())
                .is_some_and(|s| i32::from(s) != house.side_index());
        // Even when prerequisites are skipped, a `PowersUpBuilding=` upgrade still requires
        // its host building on the map.
        if (ignore_prereqs || cross_side_preset)
            && !owns_upgrade_host_on_map(interner, rules, house, obj)
        {
            return CanBuild::No;
        }
        if !ignore_prereqs {
            if cross_side_preset {
                let base_tl = rules
                    .base_tech_manifest()
                    .get(&obj.id)
                    .map_or(obj.tech_level, |e| e.tech_level);
                let tier_ok = base_tl < 5
                    || (base_tl < 8
                        && crate::sim::armory::house_owns_t2_tech(entities, interner, rules, house))
                    || crate::sim::armory::house_owns_t3_tech(entities, interner, rules, house);
                if !tier_ok {
                    return CanBuild::No;
                }
            } else if !owns_prerequisites_or_whitelisted_fallback(
                entities, interner, rules, house, obj, dyn_preset,
            ) {
                return CanBuild::No;
            }
        }
    }
    if ares {
        match query_factory(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            obj,
            true,
            true,
            false,
            true,
        ) {
            FactorySearch::Missing | FactorySearch::BuildLimitRefused => return CanBuild::No,
            FactorySearch::Offline => return CanBuild::AtLimit,
            FactorySearch::Online(_) | FactorySearch::Primary(_) => {}
        }
    }
    build_limit(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        rules,
        owner,
        obj,
        count_in_production,
    )
}

/// The eligible online producer for a new player order. A type at its
/// build limit can remain on the sidebar, but cannot start another item.
///
/// VERA (IronSandbox): a computer house's CanBuild asks no build limit
/// (stock) or may skip it (Ares `AllowBypassBuildLimit=`), so for a house
/// without player rules the sandbox check also requires room under the limit
/// ([`ai_order_within_build_limit`]); a player's answer is unchanged.
pub(crate) fn player_factory_for_new_order(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> Option<u64> {
    if can_build(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        owner,
        obj,
        false,
        false,
    ) != CanBuild::Yes
    {
        return None;
    }
    let is_dynamic_ai = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    let uses_player_rules = houses[&owner].uses_player_rules(session.rule_policy());
    if !uses_player_rules
        && type_tech_levels.get(obj) < 0
        && !dynamic_ai_whitelisted_cap_bypass(dyn_preset, rules, obj)
        && !buildable_by_player(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            obj,
        )
    {
        return None;
    }
    if obj.category == ObjectCategory::Aircraft
        && obj.airport_bound
        && ai_airport_docks_full(
            interner,
            production,
            houses,
            rules,
            owner,
            primary_factory_category(obj),
        )
    {
        return None;
    }
    if is_dynamic_ai && is_mcv_type(rules, obj)
        && !ai_mcv_order_allowed(entities, interner, production, debug_tools, rules, owner)
    {
        return None;
    }
    if !uses_player_rules
        && !ai_order_within_build_limit(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
        )
    {
        return None;
    }
    find_factory(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        owner,
        obj,
        false,
        true,
        true,
    )
}

/// VERA, for a Wasm module's house order (RFC 0001 6g): whether `owner`'s
/// player could choose `obj`, as [`can_build`]'s human arm asks it. A house
/// no human controls is answered Yes there without its prerequisites, so a
/// module's order adds the human arm's requirements and prerequisites
/// (`0x004F7BF1..0x004F7F52`) to CanBuild's own answer.
pub fn buildable_by_player(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> bool {
    if can_build(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        owner,
        obj,
        false,
        true,
    ) == CanBuild::No
    {
        return false;
    }
    // RFC 0001 0.3.0: past CanBuild, a module's `IgnorePrerequisites` or
    // `ProductionAllowed` grant also lifts the player's prerequisites.
    if ext_module_ignores_prerequisites(houses, ext_modules, owner)
        || module_grants_production(houses, triggers, rules, owner, obj)
    {
        return true;
    }
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    // The human arm refuses `TechLevel=-1` (`requirements_met`'s player
    // branch). Ares' computer arm (`100220FE`) does not. In single-player, a
    // campaign map's `TechLevel=-1` lock or an Ares AI-only type never reaches
    // a player-grade order unless granted by an override (`PrerequisiteOverride=`,
    // secret lab grant, or reverse engineering).
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    let whitelisted_cap_bypass = dynamic_ai_whitelisted_cap_bypass(dyn_preset, rules, obj);
    let computer_tech_locked = !whitelisted_cap_bypass
        && !house.uses_player_rules(session.rule_policy())
        && type_tech_levels.get(obj) < 0;
    match requirements_met(
        entities,
        interner,
        type_tech_levels,
        session,
        debug_tools,
        houses,
        rules,
        owner,
        house,
        obj,
    ) {
        RequirementStatus::Overridden => true,
        RequirementStatus::Complete => {
            !computer_tech_locked
                && owns_upgrade_host_on_map(interner, rules, house, obj)
                && owns_prerequisites_or_whitelisted_fallback(
                    entities, interner, rules, house, obj, dyn_preset,
                )
        }
        _ => false,
    }
}

/// VERA (IronSandbox): whether a computer order for one more `obj` stays
/// within its `BuildLimit=`, as VERA's own computer choosers ask it before
/// they order (`sim::ai_unit_choice`, `sim::commander_bridge`, and the
/// dynamic-AI start in `production::factory_ai`).
///
/// [`can_build`] answers a stock computer house Yes before its build limit
/// (`0x004F7BE5`), Ares lets `[GlobalControls] AllowBypassBuildLimit=` skip
/// it, and its held-object exception admits a type a factory already holds.
/// Each lets two factories, or one factory twice, start the same
/// `BuildLimit=1` hero or superweapon. This asks none of them: the house's
/// tracked objects (each active build already holds its limbo object from
/// StartProduction) and its orders still waiting in a queue must leave room
/// for one more. An `AirportBound=` aircraft also needs a free dock, counting
/// what every factory of the house holds.
/// Whether `obj` is a Mobile Construction Vehicle (deploying into a
/// `ConstructionYard=yes` building or listed in `[General] BaseUnit=`).
fn is_mcv_type(rules: &RuleSet, obj: &ObjectType) -> bool {
    obj.category == ObjectCategory::Vehicle
        && (obj
            .deploys_into
            .as_deref()
            .and_then(|name| rules.object_in_category(ObjectCategory::Building, name))
            .is_some_and(|b| b.construction_yard)
            || rules
                .general
                .base_unit_types
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&obj.id)))
}

/// VERA (IronSandbox): throttle MCV orders for dynamic / VERA AI houses.
/// - Concurrency cap = 1 across every factory holder (`Building` / `House` /
///   `PlayerBuilding`) so multiple War Factories never start parallel MCVs.
/// - For dynamically spawned AI houses (`trainer_is_dynamic_ai_house`), also
///   cap live undeployed MCVs at `< 1` and live `ConstructionYard` structures
///   at `< 2` (preserving yard-loss rebuilds and 1 expansion while preventing
///   multi-MCV / 12-ConYard spam).
fn ai_mcv_order_allowed(
    entities: &EntityStore,
    interner: &StringInterner,
    production: &ProductionState,
    debug_tools: &DebugTools,
    rules: &RuleSet,
    owner: InternedId,
) -> bool {
    ai_mcv_order_allowed_for(
        entities,
        interner,
        production,
        rules,
        owner,
        crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner),
    )
}

fn ai_mcv_order_allowed_for(
    entities: &EntityStore,
    interner: &StringInterner,
    production: &ProductionState,
    rules: &RuleSet,
    owner: InternedId,
    is_dynamic_ai: bool,
) -> bool {
    let mcv_in_production = production
        .factories()
        .holders_insertion_ordered()
        .any(|(_, factory)| {
            factory.owner() == owner
                && factory.object().is_some_and(|held| {
                    interner
                        .object_type(held.type_id, rules)
                        .is_some_and(|ty| is_mcv_type(rules, ty))
                })
        });
    if mcv_in_production {
        return false;
    }
    if is_dynamic_ai {
        let live_mcvs = entities
            .owned_ids(owner, EntityCategory::Unit)
            .iter()
            .filter_map(|&id| entities.get(id))
            .filter(|e| {
                e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && interner
                        .object_type(e.type_ref(), rules)
                        .is_some_and(|ty| is_mcv_type(rules, ty))
            })
            .count();
        if live_mcvs >= 1 {
            return false;
        }
        let live_yards = entities
            .owned_ids(owner, EntityCategory::Structure)
            .iter()
            .filter_map(|&id| entities.get(id))
            .filter(|e| {
                e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && interner
                        .object_type(e.type_ref(), rules)
                        .is_some_and(|ty| ty.construction_yard)
            })
            .count();
        if live_yards >= 2 {
            return false;
        }
    }
    true
}

pub(crate) fn ai_order_within_build_limit(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> bool {
    let strip = primary_factory_category(obj);
    if crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner)
        && crate::sim::commander_bridge::is_spawner_child_object(rules, obj)
    {
        return false;
    }
    if obj.category == ObjectCategory::Aircraft
        && obj.airport_bound
        && ai_airport_docks_full(interner, production, houses, rules, owner, strip)
    {
        return false;
    }
    if is_mcv_type(rules, obj)
        && !ai_mcv_order_allowed(entities, interner, production, debug_tools, rules, owner)
    {
        return false;
    }
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    if obj.category == ObjectCategory::Building
        && dyn_preset.is_some_and(|p| p.ext.forbids_building(&obj.id))
    {
        return false;
    }
    if obj.category != ObjectCategory::Building
        && dyn_preset.is_some_and(|p| p.ext.is_pre_t3_only_unit(&obj.id))
        && houses.get(&owner).is_some_and(|house| {
            crate::sim::ai_base_defense::dynamic_ai_house_owns_active_t3_tech_lab(
                entities, interner, rules, house,
            )
        })
    {
        return false;
    }
    if let Some(max_alive) =
        crate::sim::ai_base_defense::dynamic_ai_effective_building_or_unit_cap(
            debug_tools, dyn_preset, obj,
        )
        && dynamic_ai_live_and_queued_count(
            interner, production, houses, rules, owner, dyn_preset, obj,
        ) >= i32::from(max_alive)
    {
        return false;
    }
    if crate::sim::cheats::trainer_ignore_build_limit(session, debug_tools, houses, owner)
        || dyn_preset.is_some_and(|p| p.ext.bypasses_build_limit(&obj.id))
    {
        return true;
    }
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    let limit = crate::sim::ai_base_defense::apply_dynamic_ai_superweapon_build_limit(
        crate::sim::cheats::trainer_effective_build_limit(
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
        ),
        interner,
        session,
        debug_tools,
        houses,
        rules,
        type_tech_levels,
        owner,
        obj,
    );
    let type_id = interner.get(&obj.id);
    let waiting = type_id.map_or(0, |id| waiting_orders(production, owner, strip, id));
    if rules.ares_form() {
        return ares_build_limit_remaining_with_limit(
            entities, interner, houses, rules, owner, obj, limit,
        )
        .saturating_sub(waiting)
            > 0;
    }
    if limit < 1 {
        let produced = rules
            .type_array_index(obj.category, &obj.id)
            .map_or(0, |index| house.produced_count(obj.category, index));
        return produced.saturating_add(waiting) < limit.wrapping_abs();
    }
    let owned = type_id.map_or(0, |id| {
        house
            .tracking()
            .owned_count(EntityCategory::from(obj.category), id)
    });
    owned
        .saturating_add(captured_vehicle_thief_count(entities, rules, owner, obj))
        .saturating_add(waiting)
        < limit
}

/// `owner`'s orders of `type_id` that hold no object yet: what
/// [`ProductionState::count_total`] counts for the strip, less each held
/// object it counts, which the house's tracking already holds.
fn waiting_orders(
    production: &ProductionState,
    owner: InternedId,
    strip: super::ProductionCategory,
    type_id: InternedId,
) -> i32 {
    use super::factory::FactoryHolder;
    let held = production
        .factories()
        .holders_insertion_ordered()
        .filter(|(holder, factory)| {
            factory.owner() == owner
                && matches!(
                    holder,
                    FactoryHolder::House(_, category) | FactoryHolder::PlayerBuilding(_, category)
                        if *category == strip
                )
                && factory
                    .object()
                    .is_some_and(|object| object.type_id == type_id && object.entity_id.is_some())
        })
        .count() as i32;
    production
        .count_total(owner, strip, type_id)
        .saturating_sub(held)
        .max(0)
}

/// [`airport_docks_full`] for a computer house whose airfields each hold
/// their own factory: the `[General] PadAircraft=` aircraft on the map, in
/// the house's queues, and held by any of its factories reach its docks.
fn ai_airport_docks_full(
    interner: &StringInterner,
    production: &ProductionState,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    strip: super::ProductionCategory,
) -> bool {
    use super::factory::FactoryHolder;
    let tracking = houses.get(&owner).map(HouseState::tracking);
    let pads: Vec<InternedId> = rules
        .general
        .pad_aircraft_types
        .iter()
        .filter_map(|name| rules.object_in_category(ObjectCategory::Aircraft, name))
        .filter_map(|pad| interner.get(&pad.id))
        .collect();
    let on_map_and_queued = pads
        .iter()
        .map(|&pad| {
            tracking
                .map_or(0, |tracking| tracking.active_count(EntityCategory::Aircraft, pad))
                .saturating_add(production.count_total(owner, strip, pad))
        })
        .fold(0, i32::saturating_add);
    let held_by_buildings = production
        .factories()
        .holders_insertion_ordered()
        .filter(|(holder, factory)| {
            matches!(holder, FactoryHolder::Building(_))
                && factory.owner() == owner
                && factory
                    .object()
                    .is_some_and(|object| pads.contains(&object.type_id))
        })
        .count() as i32;
    on_map_and_queued.saturating_add(held_by_buildings) >= tracking.map_or(0, HouseTracking::airport_docks)
}

/// `HouseClass::CanBuild`'s qualification ahead of the prerequisites
/// (`0x004F7889..0x004F7BE5`, in the order [`can_build`] lists), which when
/// Ares plays is `HouseExt::ExtData::RequirementsMet @ 10021FF0`: the status
/// Ares's CanBuild (`10021B00`) and UpdateSecretLab's boon pick
/// (`sim::secret_lab`) ask. The variants keep Ares's order, which
/// PrereqValidate compares (`< Complete` refuses).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RequirementStatus {
    /// 0: `Prerequisite.RequiredTheaters` without the scenario's theater
    /// (Ares only). `TechnoType+0xC98`, its other source, only the
    /// constructor writes (0, `0x007113CC`).
    Unbuildable,
    /// 1: an owned `Prerequisite.Negative` entry (Ares), `RequiredHouses=`,
    /// `ForbiddenHouses=` or the disabled shell.
    Forbidden,
    /// 2: `Prerequisite.StolenTechs` (Ares), `TechLevel=-1`, stolen tech,
    /// FactoryOwners or the tech level.
    Incomplete,
    /// 3.
    Complete,
    /// 4: reverse engineered, an on-map `PrerequisiteOverride=` or a lab
    /// grant; the prerequisites are skipped.
    Overridden,
}

/// [`RequirementStatus`] of `obj` for `house` (owned by `owner`).
pub(crate) fn requirements_met(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    house: &HouseState,
    obj: &ObjectType,
) -> RequirementStatus {
    let trainer = debug_flags_for(session, debug_tools, houses, owner);
    let player_rules = house.uses_player_rules(session.rule_policy());
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    if obj.category == ObjectCategory::Building
        && dyn_preset.is_some_and(|p| p.ext.forbids_building(&obj.id))
    {
        return RequirementStatus::Forbidden;
    }
    let whitelisted_cap_bypass = dynamic_ai_whitelisted_cap_bypass(dyn_preset, rules, obj);
    let cross_subfaction = dyn_preset.is_some_and(|p| p.ext.cross_subfaction);
    let override_on_map = obj.prerequisite_override.iter().any(|&entry| {
        if rules.ares_form() {
            // Ares3.0 qualification10021FF0 calls
            // HouseOwnsAny100081E0 at100220C0, before its human/AI split.
            prerequisite_on_map(entities, interner, rules, house, entry)
        } else {
            // A negative stock-group code reads before the vanilla counter
            // array: the residual in `crate::rules::prerequisite`.
            match entry {
                Prerequisite::Building(index) => {
                    buildings_on_map(interner, rules, house, index) > 0
                }
                Prerequisite::Group(_) | Prerequisite::GenericGroup(_) => false,
            }
        }
    });
    // House4F78E4..4F7925 scans House+110 and calls459840. This
    // shortcut precedes all ordinary tech/country/prerequisite gates, for
    // humans and AI alike, and still asks the common build-limit owner.
    // Ares 3.0 RequirementsMet (10021FF0) opens with its own gates, in order:
    // the theater mask (Unbuildable), HouseOwnsAny100081E0 of the
    // Prerequisite.Negative list (Forbidden), the house's ReverseEngineered
    // list (`sim::reverse_engineering`, Overridden) and the HouseExt
    // StolenTech bits (+0x40) Prerequisite.StolenTechs needs (Incomplete).
    let ares = rules.ares_form();
    if ares {
        let prerequisites = obj.techno_combat().prerequisites();
        if !prerequisites.admits_theater(session.theater()) {
            return RequirementStatus::Unbuildable;
        }
        if prerequisites
            .negatives()
            .iter()
            .any(|&entry| prerequisite_on_map(entities, interner, rules, house, entry))
        {
            return RequirementStatus::Forbidden;
        }
        if house.has_ares_reverse_engineered(obj.category, &obj.id) {
            return RequirementStatus::Overridden;
        }
        if !whitelisted_cap_bypass
            && !house.has_ares_stolen_techs(prerequisites.required_stolen_techs())
        {
            return RequirementStatus::Incomplete;
        }
    }
    if override_on_map
        || crate::sim::secret_lab::house_grants(entities, interner, rules, house, obj)
    {
        return RequirementStatus::Overridden;
    }
    // `0x004F7976..0x004F79E2`: each `RequiresStolen*Tech=` needs the
    // house's stolen-tech byte, which a spy's BuildTech infiltration sets.
    let tech_grant = crate::sim::cheats::trainer_player_tech_grant(
        session,
        debug_tools,
        houses,
        rules,
        owner,
        obj,
    );
    let bypass_map_lock =
        crate::sim::cheats::trainer_bypass_map_tech_lock(session, debug_tools, houses, owner);
    let ignore_prereqs =
        crate::sim::cheats::trainer_ignore_prerequisites(session, debug_tools, houses, owner);
    let enemy_sw_mut = crate::sim::cheats::trainer_enemy_sw_mutation_for(
        session,
        debug_tools,
        houses,
        interner,
        rules,
        owner,
    );
    let base_entry = rules.base_tech_manifest().get(&obj.id);
    if player_rules
        && (bypass_map_lock
            || ignore_prereqs
            || tech_grant != crate::sim::armory::TechGrantKind::None)
        && base_entry.is_some_and(|e| e.has_ai_lock)
        && !matches!(
            tech_grant,
            crate::sim::armory::TechGrantKind::TierBoundSpecial { .. }
        )
    {
        return RequirementStatus::Forbidden;
    }
    let mut type_tech_level = type_tech_levels.get(obj);
    if whitelisted_cap_bypass && (type_tech_level < 0 || type_tech_level > 10) {
        let pre_map_tl = base_entry.map_or(obj.tech_level, |e| e.tech_level);
        type_tech_level = pre_map_tl.clamp(1, 12);
    } else if (bypass_map_lock
        || tech_grant != crate::sim::armory::TechGrantKind::None
        || (enemy_sw_mut && base_entry.is_some_and(|e| e.has_superweapon)))
        && (type_tech_level < 0 || type_tech_level > 10)
        && let Some(base) = base_entry
        && !base.has_ai_lock
        && (1..=10).contains(&base.tech_level)
    {
        type_tech_level = base.tech_level;
    }
    // Installed qualification100220FE calls10020AD0, the same session-
    //aware human predicate; only its human arm rejects TechLevel=-1.
    if (type_tech_level == -1 && (!rules.ares_form() || player_rules))
        || (!whitelisted_cap_bypass
            && tech_grant == crate::sim::armory::TechGrantKind::None
            && !house.has_stolen_tech_for(obj))
    {
        return RequirementStatus::Incomplete;
    }
    if tech_grant == crate::sim::armory::TechGrantKind::None && !whitelisted_cap_bypass {
        let country_name = interner.resolve(house.house_type_id());
        if cross_subfaction && !obj.owner.is_empty() {
            if !crate::sim::ai_buildable::side_cross_subfaction_admits(
                obj,
                country_name,
                house.side_index(),
                rules,
            ) {
                return RequirementStatus::Forbidden;
            }
            if ares
                && !cross_subfaction_factory_owners_qualifies(
                    entities, interner, rules, house, obj,
                )
            {
                return RequirementStatus::Incomplete;
            }
        } else {
            let house_bit = crate::sim::ai_buildable::house_country_bit(rules, country_name);
            let required = obj.required_houses_mask(rules);
            if required != u32::MAX && required & house_bit == 0 {
                return RequirementStatus::Forbidden;
            }
            // CanBuild4F7A7D treats raw-1 as its skip sentinel, even when a
            // nonempty authored list actually resolved to all32 Country bits.
            let forbidden = obj.forbidden_houses_mask(rules);
            if forbidden != u32::MAX && forbidden & house_bit != 0 {
                return RequirementStatus::Forbidden;
            }
            if ares
                && !crate::sim::factory_owners::qualifies(entities, interner, rules, house, obj)
            {
                return RequirementStatus::Incomplete;
            }
        }
    }
    let whitelisted_sw_anchor = dyn_preset.is_some_and(|p| p.ext.is_whitelisted_type(&obj.id));
    // Ares disabled-shell predicate10021A00..10021A6A bypasses this
    // skirmish-shell restriction in mode0, before inspecting the Type.
    if (!rules.ares_form() || session.rule_policy().uses_room_options())
        && !session.game_options().super_weapons
        && !bypass_map_lock
        && !enemy_sw_mut
        && !whitelisted_sw_anchor
        && obj.category == ObjectCategory::Building
        && let Some(super_weapon) = obj.super_weapon.as_deref()
        && !rules.is_build_tech(&obj.id)
        && rules
            .super_weapon(super_weapon)
            .is_some_and(|super_weapon| super_weapon.disableable_from_shell)
    {
        return RequirementStatus::Forbidden;
    }
    if obj.category == ObjectCategory::Building
        && (obj.super_weapon.is_some() || obj.super_weapon2.is_some())
        && !dyn_preset.is_some_and(|p| {
            p.ext
                .building_periodic_spawns
                .iter()
                .any(|s| s.anchor_buildings.iter().any(|a| a.eq_ignore_ascii_case(&obj.id)))
        })
        && crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, houses, owner)
    {
        return RequirementStatus::Forbidden;
    }
    // Playable tech levels are strictly `<= 10`. Values `11`/`12` in base
    // rules mark unbuildable internal actors (Recon Probe, cargo planes, animals,
    // dummy addons, "Do Not Use" structures). `bypass_map_lock` / `tech_boost` /
    // `PresetNormalTree` lift a campaign-restricted `house.tech_level()` up to 10
    // (while lines above restore any map-locked unit whose *base* TechLevel was 1..=10),
    // NEVER admitting base `TechLevel >= 11` internal junk into the player sidebar!
    let effective_house_tl = if whitelisted_cap_bypass {
        house.tech_level().max(12)
    } else if trainer.tech_boost
        || bypass_map_lock
        || tech_grant != crate::sim::armory::TechGrantKind::None
    {
        house.tech_level().max(10)
    } else {
        house.tech_level()
    };
    if type_tech_level > effective_house_tl {
        return RequirementStatus::Incomplete;
    }
    RequirementStatus::Complete
}

/// Whether `house` has the `PowersUpBuilding=` host building on the map when `obj` is a
/// building upgrade plugin. Non-upgrade types always return `true`.
fn owns_upgrade_host_on_map(
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    obj: &ObjectType,
) -> bool {
    if obj.category != ObjectCategory::Building {
        return true;
    }
    let Some(host_name) = obj.building_upgrade().host() else {
        return true;
    };
    let host_id = rules
        .object_in_category(ObjectCategory::Building, host_name)
        .and_then(|host| interner.get(&host.id))
        .or_else(|| interner.get(host_name));
    host_id.is_some_and(|id| house.tracking().active_count(EntityCategory::Structure, id) > 0)
}

/// Whether `house` has every `Prerequisite=` entry of `obj` on the map
/// ([`prerequisite_on_map`]; an empty list is met): CanBuild's human arm, and
/// when Ares plays the power plant filter `0x10021CA0` of `sim::ai_base_building`.
/// That filter asks HouseOwnsAll `0x10008110` of each of the type's
/// prerequisite lists (TechnoTypeExt `+0x40`,
/// `ObjectType::ares_prerequisite_lists`) and is met by any one; the same
/// `PrerequisitesMet @ 10021CA0` is CanBuild's human arm under Ares
/// (PrereqValidate10021B00).
pub fn owns_prerequisites(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    obj: &ObjectType,
) -> bool {
    let on_map = |list: &[Prerequisite]| {
        list.iter()
            .all(|&entry| prerequisite_on_map(entities, interner, rules, house, entry))
    };
    if rules.ares_form() {
        obj.ares_prerequisite_lists().any(on_map)
    } else {
        on_map(obj.prerequisite.as_slice())
    }
}

/// Ares `TechnoTypeExt::ExtData::CanBeBuiltAt @ 1003D9A0`: an explicit
/// `BuiltAt=` list names `factory`'s type; an empty one admits any factory
/// type that is not `Factory.ExplicitOnly=`. No country aliases.
pub(crate) fn ares_can_be_built_at(
    rules: &RuleSet,
    product: &ObjectType,
    factory: &ObjectType,
) -> bool {
    if product.built_at().is_empty() {
        return !factory.factory_explicit_only();
    }
    rules
        .type_array_index(ObjectCategory::Building, &factory.id)
        .is_some_and(|index| product.built_at().contains(&index))
}

/// One `Prerequisite=` entry of CanBuild's human arm
/// (`0x004F7C01..0x004F7E5E`). A group is met by any member of its
/// `[General] Prerequisite*` list on the map (`HouseClass+0x5550` above
/// zero), never by an empty list; `PROC` also by an on-map
/// `PrerequisiteProcAlternate=` unit (`+0x5564`, `0x004F7DB0..0x004F7DCE`), a
/// Slave Miner in retail. An ordinary BuildingType is met while its on-map
/// count is not zero (`0x004F7E50..0x004F7E5E`). A BuildingType with nonempty
/// `PowersUpBuilding=` instead asks only the last eligible House building's
/// three installed types (`0x004F7DF8..0x004F7E4E`).
/// Ares3.0 HouseOwnsAll10008110 and HouseOwnsAny100081E0 use retained
/// generic definitions, then Specific100082B0 for each direct/member building
/// and CountOwnedNow100032F0 for runtime alternates. Saved executable controls:
/// `tools/rules_oracle/ares_prerequisites.json`.
fn prerequisite_on_map(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    entry: Prerequisite,
) -> bool {
    if rules.ares_form()
        && let Some(group) = rules.ares_prerequisite_group(entry)
    {
        // Ares3.0 HouseOwnsAll10008110/Any100081E0 call Specific100082B0
        // for each immediate building member; generic codes do not recurse.
        return group.members().iter().any(|member| match *member {
            Prerequisite::Building(index) => {
                specific_prerequisite_on_map(entities, interner, rules, house, index)
            }
            Prerequisite::Group(_) | Prerequisite::GenericGroup(_) => false,
        }) || group.alternates().iter().any(|alternate| {
            interner.get(alternate.id()).is_some_and(|id| {
                // CountOwnedNow100032F0 reads ctor-to-dtor tracking. Limbo
                // does not remove it;1000819F tests nonzero, not positive.
                house
                    .tracking()
                    .owned_count(EntityCategory::from(alternate.category()), id)
                    != 0
            })
        });
    }
    let group = match entry {
        Prerequisite::Building(index) => {
            return specific_prerequisite_on_map(entities, interner, rules, house, index);
        }
        Prerequisite::Group(group) => group,
        Prerequisite::GenericGroup(_) => return false,
    };
    rules
        .prerequisite_list(group)
        .iter()
        .any(|member| match *member {
            Prerequisite::Building(index) => buildings_on_map(interner, rules, house, index) > 0,
            // A group's code reads before the counter array: the residual in
            // `crate::rules::prerequisite`.
            Prerequisite::Group(_) | Prerequisite::GenericGroup(_) => false,
        })
        || (group == PrerequisiteGroup::Proc
            && rules
                .general
                .prerequisite_proc_alternate
                .as_deref()
                .and_then(|unit| rules.object_in_category(ObjectCategory::Vehicle, unit))
                .and_then(|unit| interner.get(&unit.id))
                .is_some_and(|unit| house.tracking().active_count(EntityCategory::Unit, unit) > 0))
}

/// One building reference in gamemd4F7DF8..4F7E5E, or Ares3.0
/// HouseOwnsSpecific100082B0. Generic members call this same owner.
fn specific_prerequisite_on_map(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    index: i32,
) -> bool {
    let Some(building_type) = rules.building_type_at(index) else {
        return false;
    };
    let count = buildings_on_map(interner, rules, house, index);
    if rules.ares_form() && count > 0 {
        // Ares HouseOwnsSpecific100082B0 accepts a positive direct/member
        // count before PowersUpBuilding, including a separately on-map upgrade.
        return true;
    }
    if building_type.building_upgrade().host().is_none() {
        return !rules.ares_form() && count != 0;
    }
    let Some(type_id) = interner.get(&building_type.id) else {
        return false;
    };
    if rules.ares_form() {
        // Ares HouseOwnsSpecific100082B0 resolves the declared host, requires
        // its active count>0, then scans every House+6C building of that type. It reads
        // all three installed slots and no HP/limbo/online/Selling/count gate.
        let Some(host) = building_type
            .building_upgrade()
            .host()
            .and_then(|name| rules.ares_find_building(name))
            .and_then(|index| rules.building_type_at(index))
            .and_then(|host| interner.get(&host.id))
        else {
            return false;
        };
        if house
            .tracking()
            .active_count(EntityCategory::Structure, host)
            <= 0
        {
            return false;
        }
        return matching_installed_upgrades(entities, house, host, type_id)
            .next()
            .is_some();
    }
    // Steam gamemd:4F7DF8..4F7E4E walks House+6C backwards, skips only limbo,
    // offline and either Selling selector, then checks all three
    // Building+5EC types. A miss stops; count/host type/HP are unread.
    let selling = MissionId::from_known(MissionType::Selling);
    house
        .base_projection()
        .buildings()
        .iter()
        .rev()
        .filter_map(|&id| entities.get(id))
        .find(|building| {
            !building.lifecycle.in_limbo()
                && building.building_online()
                && building.mission.current() != selling
                && building.mission.queued() != selling
        })
        .is_some_and(|building| {
            building
                .building_upgrades()
                .types()
                .contains(&Some(type_id))
        })
}

/// The house's on-map count of BuildingType `index` (`HouseClass+0x5550`).
fn buildings_on_map(
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    index: i32,
) -> i32 {
    rules
        .building_type_at(index)
        .and_then(|building| interner.get(&building.id))
        .map_or(0, |type_id| {
            house
                .tracking()
                .active_count(EntityCategory::Structure, type_id)
        })
}

/// The shared installed-slot traversal: Specific100082B0 owns its active-host
///gate; CountOwned10020AF0 does not. Neither checks count/limbo/power/Selling.
fn matching_installed_upgrades<'a>(
    entities: &'a EntityStore,
    house: &'a HouseState,
    host: InternedId,
    upgrade: InternedId,
) -> impl Iterator<Item = &'a Option<InternedId>> {
    house
        .base_projection()
        .buildings()
        .iter()
        .filter_map(|&id| entities.get(id))
        .filter(move |building| building.type_ref() == host)
        .flat_map(|building| building.building_upgrades().types().iter())
        .filter(move |&&entry| entry == Some(upgrade))
}

/// Installed Ares CountOwned10020AF0. Counter values remain authoritative in
///HouseTracking; conversion partners and installed slots are queried, not cached.
fn ares_owned_build_limit_count(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    obj: &ObjectType,
) -> i32 {
    let tracked = |category, id: &str| {
        interner
            .get(id)
            .map_or(0, |id| house.tracking().owned_count(category, id))
    };
    if obj.category == ObjectCategory::Building
        && let Some(host) = obj.building_upgrade().host()
    {
        let Some((host, upgrade)) = rules
            .ares_find_building(host)
            .and_then(|index| rules.building_type_at(index))
            .and_then(|host| interner.get(&host.id))
            .zip(interner.get(&obj.id))
        else {
            return 0;
        };
        return matching_installed_upgrades(entities, house, host, upgrade)
            .fold(0_i32, |count, _| count.wrapping_add(1));
    }
    // Ares CountOwned10020C23..10020C81 keeps the original Infantry
    // VehicleThief census. The existing Unit+338 owner supplies this count.
    let own = tracked(EntityCategory::from(obj.category), &obj.id).wrapping_add(
        captured_vehicle_thief_count(entities, rules, house.name(), obj),
    );
    let converted = match obj.category {
        ObjectCategory::Building => obj
            .undeploys_into
            .as_deref()
            .and_then(|id| rules.object_in_category(ObjectCategory::Vehicle, id)),
        ObjectCategory::Vehicle => obj
            .deploys_into
            .as_deref()
            .and_then(|id| rules.object_in_category(ObjectCategory::Building, id)),
        ObjectCategory::Infantry | ObjectCategory::Aircraft => None,
    };
    own.wrapping_add(converted.map_or(0, |converted| {
        tracked(EntityCategory::from(converted.category), &converted.id)
    }))
}

/// Ares `HouseExt::BuildLimitRemaining` (inlined in CanBuild at
/// `10021BEB..10021C46` and in HouseClass_CanInstantiateTeam `100240D0`):
/// signed wrapping capacity left under `BuildLimit=`. A negative limit
/// counts what the house produced, zero or more what it owns now.
pub fn ares_build_limit_remaining(
    entities: &EntityStore,
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> i32 {
    ares_build_limit_remaining_with_limit(
        entities,
        interner,
        houses,
        rules,
        owner,
        obj,
        obj.build_limit,
    )
}

fn ares_build_limit_remaining_with_limit(
    entities: &EntityStore,
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
    limit: i32,
) -> i32 {
    if limit < 0 {
        let produced = rules
            .type_array_index(obj.category, &obj.id)
            .zip(houses.get(&owner))
            .map_or(0, |(index, house)| {
                house.produced_count(obj.category, index)
            });
        limit.wrapping_add(produced).wrapping_neg()
    } else {
        let owned = houses.get(&owner).map_or(0, |house| {
            ares_owned_build_limit_count(entities, interner, rules, house, obj)
        });
        limit.wrapping_sub(owned)
    }
}

/// CanBuild's build limit (`0x004F7F9E..0x004F8357`): a type at or over
/// its positive `BuildLimit=` by the house's tracked count
/// (`HouseTracking::owned_count`) is at its limit, unless
/// `count_in_production` and one of the house's factories holds one
/// (`FactoryClass::Get_Object @ 0x004CA160`), which is Yes. For infantry the
/// factory scan runs only when the count equals the limit exactly.
fn build_limit(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
    count_in_production: bool,
) -> CanBuild {
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    if let Some(max_alive) =
        crate::sim::ai_base_defense::dynamic_ai_effective_building_or_unit_cap(
            debug_tools, dyn_preset, obj,
        )
    {
        if max_alive == 0 {
            return CanBuild::No;
        }
        let count = dynamic_ai_live_and_queued_count(
            interner, production, houses, rules, owner, dyn_preset, obj,
        );
        let held_here = count_in_production
            && interner.get(&obj.id).is_some_and(|tid| {
                production
                    .factories()
                    .holders_insertion_ordered()
                    .any(|(_, factory)| {
                        factory.owner() == owner
                            && factory.object().is_some_and(|o| {
                                o.type_id == tid && o.entity_id.is_some()
                            })
                    })
            });
        if count >= i32::from(max_alive) && !held_here {
            return CanBuild::AtLimit;
        }
    }
    if crate::sim::cheats::trainer_ignore_build_limit(session, debug_tools, houses, owner)
        || dyn_preset.is_some_and(|p| p.ext.bypasses_build_limit(&obj.id))
    {
        return CanBuild::Yes;
    }
    let limit = crate::sim::ai_base_defense::apply_dynamic_ai_superweapon_build_limit(
        crate::sim::cheats::trainer_effective_build_limit(
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
        ),
        interner,
        session,
        debug_tools,
        houses,
        rules,
        type_tech_levels,
        owner,
        obj,
    );
    let ares = rules.ares_form();
    if ares
        && dyn_preset.is_none()
        && houses.get(&owner).is_some_and(|house| {
            !house.uses_player_rules(session.rule_policy())
                && rules.ares_ai_bypasses_build_limit(house.difficulty().table_index())
        })
    {
        //10021BD2..10021BE9 consult the retained RulesExt difficulty slot,
        //including limit-only calls. Humans never receive this bypass.
        return CanBuild::Yes;
    }
    let type_id = interner.get(&obj.id);
    let held_in_factory = || {
        type_id.is_some_and(|type_id| {
            production
                .factories()
                .holders_insertion_ordered()
                .any(|(_, factory)| {
                    factory.owner() == owner
                        && factory.object().is_some_and(|object| {
                            object.type_id == type_id && object.entity_id.is_some()
                        })
                })
        })
    };
    if ares {
        // Installed CanBuild10021BEB..10021C46 uses signed wrapping
        // remaining capacity for every class. Its held-object exception also
        // admits Infantry above the limit, unlike the original
        // gamemd-specific class branch below.
        let remaining = ares_build_limit_remaining_with_limit(
            entities, interner, houses, rules, owner, obj, limit,
        );
        if limit > 0 && remaining <= 0 {
            return if count_in_production && held_in_factory() {
                CanBuild::Yes
            } else {
                CanBuild::AtLimit
            };
        }
        if remaining > 0 {
            CanBuild::Yes
        } else {
            CanBuild::No
        }
    } else {
        let owned = type_id
            .zip(houses.get(&owner))
            .map_or(0, |(type_id, house)| {
                house
                    .tracking()
                    .owned_count(EntityCategory::from(obj.category), type_id)
            })
            .wrapping_add(captured_vehicle_thief_count(entities, rules, owner, obj));
        let produced = || {
            rules
                .type_array_index(obj.category, &obj.id)
                .zip(houses.get(&owner))
                .map_or(0, |(index, house)| {
                    house.produced_count(obj.category, index)
                })
        };
        //4F7FD6/4F80A1/4F81D0/4F829B use the retained produced counter;
        //CDQ/XOR/SUB keeps INT_MIN's magnitude negative. The owner/corpus is
        //tools/can_build_produced_history, shared with Record4FB6B0.
        if limit < 1 {
            if produced() >= limit.wrapping_abs() {
                return CanBuild::No;
            }
            if obj.category != ObjectCategory::Infantry {
                return CanBuild::Yes;
            }
        }
        if type_id.is_none() || limit < 1 || owned < limit {
            return CanBuild::Yes;
        }
        if !count_in_production || (obj.category == ObjectCategory::Infantry && owned != limit) {
            return CanBuild::AtLimit;
        }
        if held_in_factory() {
            CanBuild::Yes
        } else {
            CanBuild::AtLimit
        }
    }
}

/// CheckBuildLimit for house `owner` and type `obj`: gamemd's own body
/// ([`stock_check_build_limit`]), or the Ares hook that replaces the whole of
/// it when Ares plays ([`ares_check_build_limit`]).
pub(crate) fn check_build_limit(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> bool {
    if rules.ares_form() {
        ares_check_build_limit(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            obj,
        )
    } else {
        stock_check_build_limit(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
        )
    }
}

/// `HouseClass::CheckBuildLimit @ 0x0050B370`: whether `owner` is at its
/// limit for one more `obj`, counting what its factory for the type's strip
/// holds (`FactoryRegistry::count_total`; both structure strips count the
/// Buildings factory, `0x0050B3B9`).
///
/// An `AirportBound=` aircraft is limited by the house's AirportDocks
/// ([`HouseTracking::airport_docks`]) alone: the `[General] PadAircraft=`
/// aircraft on the map (`+0x558C`) and in that factory must stay below it
/// (`0x0050B570..0x0050B5EB`); its `BuildLimit=` is not read. Any other
/// type with a `BuildLimit=` below 1 is at its limit once the limit's
/// magnitude is reached by what the house produced and what the factory
/// holds; with a positive one, once the
/// tracked count (`owned_count`) and the factory's reach it. An infantry
/// `VehicleThief=` adds the units that hold one (`0x0050B4C4..0x0050B506`).
fn stock_check_build_limit(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> bool {
    let strip = primary_factory_category(obj);
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    if let Some(max_alive) =
        crate::sim::ai_base_defense::dynamic_ai_effective_building_or_unit_cap(
            debug_tools, dyn_preset, obj,
        )
        && dynamic_ai_live_and_queued_count(
            interner, production, houses, rules, owner, dyn_preset, obj,
        ) >= i32::from(max_alive)
    {
        return true;
    }
    if obj.category == ObjectCategory::Aircraft && obj.airport_bound {
        return airport_docks_full(interner, production, houses, rules, owner, strip);
    }
    if crate::sim::cheats::trainer_ignore_build_limit(session, debug_tools, houses, owner)
        || dyn_preset.is_some_and(|p| p.ext.bypasses_build_limit(&obj.id))
    {
        return false;
    }
    let limit = crate::sim::ai_base_defense::apply_dynamic_ai_superweapon_build_limit(
        crate::sim::cheats::trainer_effective_build_limit(
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
        ),
        interner,
        session,
        debug_tools,
        houses,
        rules,
        type_tech_levels,
        owner,
        obj,
    );
    let type_id = interner.get(&obj.id);
    let queued = type_id.map_or(0, |type_id| production.count_total(owner, strip, type_id));
    if limit < 1 {
        // 50B405/48B/537/60B use the same retained produced item as
        // CanBuild, add Factory CountTotal with ADD32, then compare signed.
        let produced = rules
            .type_array_index(obj.category, &obj.id)
            .zip(houses.get(&owner))
            .map_or(0, |(index, house)| {
                house.produced_count(obj.category, index)
            });
        return produced.wrapping_add(queued) >= limit.wrapping_abs();
    }
    let owned = type_id
        .zip(houses.get(&owner))
        .map_or(0, |(type_id, house)| {
            house
                .tracking()
                .owned_count(EntityCategory::from(obj.category), type_id)
        });
    owned
        .wrapping_add(captured_vehicle_thief_count(entities, rules, owner, obj))
        .wrapping_add(queued)
        >= limit
}

/// When Ares plays, hook `0x0050B370` (HouseClass_ShouldDisableCameo, Ares.dll
/// `10024F80`) replaces the whole of CheckBuildLimit and returns at
/// `0x0050B669`, for every caller. It counts what the house's primary factory
/// for the type holds (GetPrimaryFactory `0x00500510` with BuildCat DontCare,
/// the Buildings factory for every structure). An `AirportBound=` aircraft is
/// still at its limit once the `[General] PadAircraft=` aircraft present and
/// queued reach the AirportDocks, but otherwise goes on to its `BuildLimit=`.
/// Under a positive limit the object that factory holds counts once less, as
/// the house's counters hold it too. The type is at its limit when
/// [`ares_build_limit_remaining`] less that count is not positive, and
/// otherwise unless the shared search `10020D40`, with Ares CanBuild's
/// arguments, finds a usable factory.
fn ares_check_build_limit(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> bool {
    let strip = primary_factory_category(obj);
    if obj.category == ObjectCategory::Aircraft
        && obj.airport_bound
        && airport_docks_full(interner, production, houses, rules, owner, strip)
    {
        return true;
    }
    let limit = crate::sim::ai_base_defense::apply_dynamic_ai_superweapon_build_limit(
        crate::sim::cheats::trainer_effective_build_limit(
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
        ),
        interner,
        session,
        debug_tools,
        houses,
        rules,
        type_tech_levels,
        owner,
        obj,
    );
    let factories = production.factories();
    let queued = interner.get(&obj.id).map_or(0, |type_id| {
        let total = production.count_total(owner, strip, type_id);
        let held = limit > 0
            && factories
                .view(owner, strip)
                .and_then(|factory| factory.object)
                .is_some_and(|object| object.type_id == type_id);
        if held { total.wrapping_sub(1) } else { total }
    });
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    if let Some(max_alive) =
        crate::sim::ai_base_defense::dynamic_ai_effective_building_or_unit_cap(
            debug_tools, dyn_preset, obj,
        )
        && dynamic_ai_live_and_queued_count(
            interner, production, houses, rules, owner, dyn_preset, obj,
        ) >= i32::from(max_alive)
    {
        return true;
    }
    let ignore_limit =
        crate::sim::cheats::trainer_ignore_build_limit(session, debug_tools, houses, owner)
            || dyn_preset.is_some_and(|p| p.ext.bypasses_build_limit(&obj.id));
    let over_limit = !ignore_limit
        && ares_build_limit_remaining_with_limit(
            entities, interner, houses, rules, owner, obj, limit,
        )
        .wrapping_sub(queued)
            <= 0;
    over_limit
        || !matches!(
            query_factory(
                entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                houses,
                triggers,
                ext_modules,
                rules,
                owner,
                obj,
                true,
                true,
                false,
                true
            ),
            FactorySearch::Online(_) | FactorySearch::Primary(_)
        )
}

/// The House factory that GetPrimaryFactory `0x00500510` answers for `obj`'s
/// kind with BuildCat DontCare: the Buildings factory for every structure.
/// CheckBuildLimit counts it (`0x0050B3B9`; Ares' hook asks the same one),
/// and StripClass::Draw's count badge asks it what it holds (BuildCat 0 at
/// `0x006A9C52`, call at `0x006A9C67`).
pub fn primary_factory_category(obj: &ObjectType) -> super::ProductionCategory {
    match obj.category {
        ObjectCategory::Building => super::ProductionCategory::Building,
        _ => super::production_tech::production_category_for_object(obj),
    }
}

/// CheckBuildLimit's `AirportBound=` arm (`0x0050B570..0x0050B5EB`, kept by
/// Ares `10024F80`): the `[General] PadAircraft=` aircraft on the map
/// (`+0x558C`) and in the house's factory for `strip` have reached its
/// AirportDocks ([`HouseTracking::airport_docks`]).
fn airport_docks_full(
    interner: &StringInterner,
    production: &ProductionState,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    strip: super::ProductionCategory,
) -> bool {
    let tracking = houses.get(&owner).map(HouseState::tracking);
    let pads = rules
        .general
        .pad_aircraft_types
        .iter()
        .filter_map(|name| rules.object_in_category(ObjectCategory::Aircraft, name))
        .map(|pad| {
            let type_id = interner.get(&pad.id);
            let on_map = type_id.zip(tracking).map_or(0, |(type_id, tracking)| {
                tracking.active_count(EntityCategory::Aircraft, type_id)
            });
            let in_factory =
                type_id.map_or(0, |type_id| production.count_total(owner, strip, type_id));
            on_map.wrapping_add(in_factory)
        })
        .fold(0, i32::wrapping_add);
    pads >= tracking.map_or(0, HouseTracking::airport_docks)
}

/// The shared Unit census in House::CanBuild4F80E6..4F8128 and
/// CheckBuildLimit50B4C4..50B506 (retail gamemd.exe). Both include limbo
/// and pending destruction; only owner and retained InfantryType index are
/// tested. The entity store owns membership; no second counter is needed.
fn captured_vehicle_thief_count(
    entities: &EntityStore,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> i32 {
    if obj.category == ObjectCategory::Infantry && obj.vehicle_thief {
        rules
            .type_array_index(ObjectCategory::Infantry, &obj.id)
            .map_or(0, |index| {
                entities
                    .values()
                    .filter(|entity| {
                        entity.category() == EntityCategory::Unit
                            && entity.owner() == owner
                            && entity.seldom.capture_infantry_type_index.get() == index
                    })
                    .fold(0i32, |count, _| count.wrapping_add(1))
            })
    } else {
        0
    }
}

impl Simulation {
    /// [`object_find_factory`] for the client, which holds the world.
    pub fn object_find_factory(
        &self,
        rules: &RuleSet,
        object_id: u64,
        skip_busy_airfield: bool,
        require_online: bool,
    ) -> Option<u64> {
        object_find_factory(
            &self.substrate.entities,
            &self.interner,
            &self.type_tech_levels,
            &self.production,
            &self.session,
            &self.debug_tools,
            &self.houses,
            &self.trigger_runtime,
            &self.ext_modules,
            rules,
            object_id,
            skip_busy_airfield,
            require_online,
        )
    }

    pub(crate) fn ready_product_factory(&self, rules: &RuleSet, held: u64) -> Option<Option<u64>> {
        ready_product_factory(
            &self.substrate.entities,
            &self.interner,
            &self.type_tech_levels,
            &self.production,
            &self.session,
            &self.debug_tools,
            &self.houses,
            &self.trigger_runtime,
            &self.ext_modules,
            rules,
            held,
        )
    }

    /// [`find_factory`] for the client, which holds the world.
    pub fn find_factory(
        &self,
        rules: &RuleSet,
        owner: InternedId,
        obj: &ObjectType,
        skip_busy_airfield: bool,
        require_online: bool,
        require_can_build: bool,
    ) -> Option<u64> {
        find_factory(
            &self.substrate.entities,
            &self.interner,
            &self.type_tech_levels,
            &self.production,
            &self.session,
            &self.debug_tools,
            &self.houses,
            &self.trigger_runtime,
            &self.ext_modules,
            rules,
            owner,
            obj,
            skip_busy_airfield,
            require_online,
            require_can_build,
        )
    }
}

/// ObjectClass::FindFactory5F5C20 resolves this object's actual type and owner,
/// then calls TypeFindFactory5F7900 without the CanBuild gate. Both the ready
/// cameo6AB31A and the PLACE receiver4FB1DA use (0,0); mobile delivery uses
/// (0,1), with an aircraft-only (1,1) retry. Source: cameo_order.md's retained
/// ready-building histories and the existing factory output oracle.
pub(crate) fn object_find_factory(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    object_id: u64,
    skip_busy_airfield: bool,
    require_online: bool,
) -> Option<u64> {
    let object = entities.get(object_id)?;
    let object_type = entity_object_type(interner, object, rules)?;
    find_factory(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        object.owner(),
        object_type,
        skip_busy_airfield,
        require_online,
        false,
    )
}

/// What `HouseExt::FindFactory` (Ares.dll `10020D40`) finds for an object's
/// type among its owner's factories ([`ares_object_factory`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AresObjectFactory {
    /// No factory fits (state 1).
    Missing,
    /// Only factories without power or deactivated fit (state 2).
    Unpowered,
    /// A factory that fits, the primary first (states 3 and 4).
    Found(u64),
}

/// Ares' sidebar cameo click asks `HouseExt::FindFactory(owner, type, false,
/// true, false, true)` (`10020D40`) for the ready product `object_id` itself
/// (SidebarClass_ProcessCameoClick_Power, Ares.dll `10025170`, hook
/// `0x006AB312`, in place of the stock `FindFactory(0, 0)`): any fitting
/// factory without power or deactivated only counts as
/// [`AresObjectFactory::Unpowered`], and the first powered one or the
/// primary answers.
pub fn ares_object_factory(sim: &Simulation, rules: &RuleSet, object_id: u64) -> AresObjectFactory {
    ares_factory_for_product(
        &sim.substrate.entities,
        &sim.interner,
        &sim.type_tech_levels,
        &sim.production,
        &sim.session,
        &sim.debug_tools,
        &sim.houses,
        &sim.trigger_runtime,
        &sim.ext_modules,
        rules,
        object_id,
    )
}

/// The factory a ready cameo's click places `held` from: the product's
/// `ObjectClass::FindFactory(0, 0)` (`0x005F5C20`, called at `0x006AB31A`),
/// or with Ares `HouseExt::FindFactory(owner, type, 0, 1, 0, 1)`
/// (SidebarClass_ProcessCameoClick_Power, Ares.dll `10025170`, hook
/// `0x006AB312`). None where Ares ends the click because only factories
/// without power fit (`0x006AB95A`): no abandon and no EVA follow.
pub fn ready_cameo_factory(sim: &Simulation, rules: &RuleSet, held: u64) -> Option<Option<u64>> {
    sim.ready_product_factory(rules, held)
}

fn ares_factory_for_product(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    object_id: u64,
) -> AresObjectFactory {
    let Some(object) = entities.get(object_id) else {
        return AresObjectFactory::Missing;
    };
    let Some(object_type) = entity_object_type(interner, object, rules) else {
        return AresObjectFactory::Missing;
    };
    match query_factory(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        object.owner(),
        object_type,
        false,
        true,
        false,
        true,
    ) {
        FactorySearch::Online(id) | FactorySearch::Primary(id) => AresObjectFactory::Found(id),
        FactorySearch::Offline => AresObjectFactory::Unpowered,
        FactorySearch::Missing | FactorySearch::BuildLimitRefused => AresObjectFactory::Missing,
    }
}

fn ready_product_factory(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    held: u64,
) -> Option<Option<u64>> {
    if !rules.ares_form() {
        return Some(object_find_factory(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            triggers,
            ext_modules,
            rules,
            held,
            false,
            false,
        ));
    }
    match ares_factory_for_product(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        held,
    ) {
        AresObjectFactory::Unpowered => None,
        AresObjectFactory::Missing => Some(None),
        AresObjectFactory::Found(id) => Some(Some(id)),
    }
}

/// Original ObjectType5F7900, scanned in House+6C insertion order. A first
/// eligible primary wins; without one, return the last eligible building.
/// Human PLACE4FB1DA retains this transient identity through its radio/release
/// path. Existing null-test callers consume this same result.
pub fn find_factory(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
    skip_busy_airfield: bool,
    require_online: bool,
    require_can_build: bool,
) -> Option<u64> {
    query_factory(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        owner,
        obj,
        skip_busy_airfield,
        require_online,
        require_can_build,
        false,
    )
    .available_factory()
}

/// The shared factory search preserves the distinction needed by Ares
/// CanBuild10021BB5: status0/1 refuses,2 is unavailable,3/4 is available.
/// Existing object/production consumers take only its available pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FactorySearch {
    Missing,
    BuildLimitRefused,
    Offline,
    Online(u64),
    Primary(u64),
}

impl FactorySearch {
    fn available_factory(self) -> Option<u64> {
        match self {
            Self::Online(id) | Self::Primary(id) => Some(id),
            _ => None,
        }
    }
}

/// One building of a house that a FindFactory scan may pick for some type.
#[derive(Clone, Copy)]
struct FactoryCandidate<'a> {
    id: u64,
    building: &'a crate::sim::game_entity::GameEntity,
    building_type: &'a ObjectType,
    factory_type: FactoryType,
}

/// `house`'s buildings that pass the tests of the 5F7900 scan which do not
/// read the wanted type, in House+6C order: out of limbo, a factory of some
/// kind, and neither Selling selector.
fn factory_candidates<'a>(
    entities: &'a EntityStore,
    interner: &'a StringInterner,
    rules: &'a RuleSet,
    house: &'a HouseState,
) -> impl Iterator<Item = FactoryCandidate<'a>> + 'a {
    let selling = MissionId::from_known(MissionType::Selling);
    house
        .base_projection()
        .buildings()
        .iter()
        .filter_map(move |&id| {
            let building = entities.get(id)?;
            let building_type = entity_object_type(interner, building, rules)?;
            let factory_type = building_type.factory_type()?;
            (!building.lifecycle.in_limbo()
                && building.mission.effective() != selling
                && building.mission.queued() != selling)
                .then_some(FactoryCandidate {
                    id,
                    building,
                    building_type,
                    factory_type,
                })
        })
}

/// VERA-only: one house's [`factory_candidates`], kept for a caller that asks
/// FindFactory of many types in a row ([`find_factory_among`]) while the
/// world stands, so each question walks the factories and not every building
/// of the house. It borrows the world, which therefore cannot change under it.
pub(crate) struct FactoryRoster<'a>(Vec<FactoryCandidate<'a>>);

impl<'a> FactoryRoster<'a> {
    /// `None` for an owner without a House: its every search is empty.
    pub(crate) fn of(
        entities: &'a EntityStore,
        interner: &'a StringInterner,
        houses: &'a Houses,
        rules: &'a RuleSet,
        owner: InternedId,
    ) -> Option<Self> {
        let house = houses.get(&owner)?;
        Some(Self(
            factory_candidates(entities, interner, rules, house).collect(),
        ))
    }
}

/// [`find_factory`] for `owner`, asked of the `roster` built for that house.
pub(crate) fn find_factory_among(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    roster: &FactoryRoster<'_>,
    obj: &ObjectType,
    skip_busy_airfield: bool,
    require_online: bool,
    require_can_build: bool,
) -> Option<u64> {
    scan_factories(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        owner,
        roster.0.iter().copied(),
        obj,
        skip_busy_airfield,
        require_online,
        require_can_build,
        false,
        None,
    )
    .available_factory()
}

/// One scan owner for stock5F7900 and the installed Ares10020D40 replacement.
/// Ares CanBuild asks stop_first=true; the object-type hook asks false and
/// retains the last eligible nonprimary, exactly as the stock route does.
fn query_factory(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
    skip_busy_airfield: bool,
    require_online: bool,
    require_can_build: bool,
    stop_first: bool,
) -> FactorySearch {
    let Some(house) = houses.get(&owner) else {
        return FactorySearch::Missing;
    };
    scan_factories(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        houses,
        triggers,
        ext_modules,
        rules,
        owner,
        factory_candidates(entities, interner, rules, house),
        obj,
        skip_busy_airfield,
        require_online,
        require_can_build,
        stop_first,
        None,
    )
}

/// The 5F7900 scan over `owner`'s `candidates`, in their order.
fn scan_factories<'a>(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    candidates: impl Iterator<Item = FactoryCandidate<'a>>,
    obj: &ObjectType,
    skip_busy_airfield: bool,
    require_online: bool,
    require_can_build: bool,
    stop_first: bool,
    mut every: Option<&mut Vec<u64>>,
) -> FactorySearch {
    //10020D43..10020D7A asks the limit-only CanBuild once, before scanning.
    // The first flag bypasses qualification and this factory query, so this
    // does not recurse through either admission gate.
    let ares = rules.ares_form();
    if ares
        && require_can_build
        && can_build(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            obj,
            true,
            true,
        ) != CanBuild::Yes
    {
        return FactorySearch::BuildLimitRefused;
    }
    let factory_type = FactoryType::for_category(obj.category);
    let double_owned = session.rule_policy().double_owned();
    let ownable = get_ownable(obj, rules, double_owned);
    let naval_unit = obj.category == ObjectCategory::Vehicle && obj.naval;
    let dyn_preset = dynamic_ai_preset(debug_tools, houses, rules, owner);
    let whitelisted_cap_bypass = dynamic_ai_whitelisted_cap_bypass(dyn_preset, rules, obj);
    let cross_subfaction_admits_obj = dyn_preset.is_some_and(|p| p.ext.cross_subfaction)
        && !obj.owner.is_empty()
        && houses.get(&owner).is_some_and(|house| {
            let country_name = interner.resolve(house.house_type_id());
            crate::sim::ai_buildable::side_cross_subfaction_admits(
                obj,
                country_name,
                house.side_index(),
                rules,
            )
        });
    let has_player_tech_grant = crate::sim::cheats::trainer_player_tech_grant(
        session,
        debug_tools,
        houses,
        rules,
        owner,
        obj,
    ) != crate::sim::armory::TechGrantKind::None;
    let relax_factory_owner =
        has_player_tech_grant || whitelisted_cap_bypass || cross_subfaction_admits_obj;
    let relax_offside_built_at = has_player_tech_grant
        || (whitelisted_cap_bypass
            && !obj.built_at().is_empty()
            && houses.get(&owner).is_some_and(|house| {
                let country_name = interner.resolve(house.house_type_id());
                let masks =
                    crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country_name);
                let side_idx = house.side_index();
                let cross = dyn_preset.is_some_and(|p| p.ext.cross_subfaction);
                !obj.built_at().iter().any(|&b_idx| {
                    rules.building_type_at(b_idx).is_some_and(|bt| {
                        if cross {
                            crate::sim::ai_buildable::side_cross_subfaction_admits(
                                bt,
                                country_name,
                                side_idx,
                                rules,
                            )
                        } else {
                            crate::sim::ai_buildable::owner_allows(bt, masks.owner_bit(), rules)
                        }
                    })
                })
            }));
    let mut candidate = FactorySearch::Missing;
    for FactoryCandidate {
        id,
        building,
        building_type,
        factory_type: building_factory_type,
    } in candidates
    {
        if building_factory_type == factory_type
            && (rules.ares_form() || !require_online || building.building_online())
            && (rules.ares_form()
                || !require_can_build
                || can_build(
                    entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    houses,
                    triggers,
                    ext_modules,
                    rules,
                    building.owner(),
                    obj,
                    true,
                    true,
                ) == CanBuild::Yes)
            && (relax_factory_owner || ownable & get_ownable(building_type, rules, double_owned) != 0)
            && if !skip_busy_airfield
                && obj.category == ObjectCategory::Aircraft
                && !building.seldom.radio_contacts.is_empty()
            {
                // 0x005F79C7..0x005F79FB: unless arg1 skips it, an
                // AircraftType (`What_Am_I` 3) needs a free contact slot in a
                // factory In_Radio_Contact (0x0065AE30, 0x0065ADC0).
                // Dock-only auxiliary extension runways (`Helipad=yes`,
                // `NumberOfDocks>0`, no `Factory=AircraftType`) credit docks to
                // `HouseTracking::airport_docks()` and accept aircraft overflow
                // during `exit_aircraft`, so keep an aircraft factory unblocked
                // while any owned online auxiliary helipad has an open pad.
                building.seldom.radio_contacts.first_free().is_some()
                    || has_free_auxiliary_helipad_dock(entities, interner, houses, rules, owner, obj)
            } else {
                // 0x005F7A09..0x005F7A49: a naval UnitType needs a naval
                // factory, anything else a non-naval one.
                building_type.naval == naval_unit
            }
        {
            if ares {
                //10020E65 ->1003D9A0.
                let built_at_ok = ares_can_be_built_at(rules, obj, building_type)
                    || (relax_offside_built_at && !building_type.factory_explicit_only());
                if !built_at_ok {
                    continue;
                }
                //10020E73..10020E92 preserves offline availability separately
                // from an earlier online candidate; it cannot downgrade one.
                if require_online
                    && (!building.building_online() || building.deactivated.is_offline())
                {
                    if !matches!(
                        candidate,
                        FactorySearch::Online(_) | FactorySearch::Primary(_)
                    ) {
                        candidate = FactorySearch::Offline;
                    }
                    continue;
                }
            }
            // VERA (`available_factories`): every factory the scan admits.
            if let Some(every) = every.as_deref_mut() {
                every.push(id);
                continue;
            }
            let primary = production.is_primary_factory(id);
            candidate = if primary {
                FactorySearch::Primary(id)
            } else {
                FactorySearch::Online(id)
            };
            if primary || (rules.ares_form() && stop_first) {
                break;
            }
        }
    }
    candidate
}

/// True when `owner` owns an online, non-selling dock-only auxiliary helipad
/// (`Helipad=yes`, `NumberOfDocks>0`, no `Factory=`) that still has an open
/// docking slot. Used so `scan_factories` does not reject the main airfield
/// while extension runways have free pads for aircraft delivery.
fn has_free_auxiliary_helipad_dock(
    entities: &EntityStore,
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
) -> bool {
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    house
        .base_projection()
        .buildings()
        .iter()
        .any(|&id| {
            let Some(building) = entities.get(id) else {
                return false;
            };
            if building.category() != EntityCategory::Structure
                || building.owner() != owner
                || building.lifecycle.in_limbo()
                || !building.lifecycle.object_alive()
                || building.mission.current().known() == Some(MissionType::Selling)
                || !building.building_online()
                || building.deactivated.is_offline()
            {
                return false;
            }
            let Some(ty) = entity_object_type(interner, building, rules) else {
                return false;
            };
            let dock_ok = obj.dock.is_empty()
                || obj.dock.iter().any(|d| d.eq_ignore_ascii_case(&ty.id));
            ty.helipad
                && ty.factory_type().is_none()
                && ty.number_of_docks > 0
                && dock_ok
                && building.seldom.radio_contacts.first_free().is_some()
        })
}

/// VERA-only (`PerFactoryQueues=yes`): every factory of `owner` that the
/// 5F7900 scan (Ares 10020D40 when Ares plays) admits for `obj` under these
/// terms, in house building order, where the scan answers only one. Same
/// admission as [`find_factory`]: Factory type, ownable bits, Naval, a free
/// dock unless `skip_busy_airfield`, Ares `BuiltAt=`, and with
/// `require_online` no offline (EMP, TogglePower, PoweredBy) factory.
pub(crate) fn available_factories(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    obj: &ObjectType,
    skip_busy_airfield: bool,
    require_online: bool,
    require_can_build: bool,
) -> Vec<u64> {
    let mut every = Vec::new();
    if let Some(house) = houses.get(&owner) {
        scan_factories(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            factory_candidates(entities, interner, rules, house),
            obj,
            skip_busy_airfield,
            require_online,
            require_can_build,
            false,
            Some(&mut every),
        );
    }
    every
}

/// Building448070/448160's primary peer group: the same raw nonzero
/// BuildingType+EB8 Factory value (`0x004480D5`, `0x004481CB`) and the same
/// Naval byte (`0x004480DD..0x00448102`, `0x004481D3..0x004481F2`). Raw
/// Unit1 and UnitType40 are distinct groups although FindFactory accepts
/// neither as the other's exact Type.
fn same_primary_group(a: &ObjectType, b: &ObjectType) -> bool {
    a.factory_rtti() == b.factory_rtti() && a.naval == b.naval
}

/// Building448070, called from admitted Unlimbo4411B1 and ChangeOwner448C69:
/// a raw Factory of 0 returns at once (`0x0044807C..0x00448088`); otherwise
/// preserve an existing non-limbo primary of the same group, or make this
/// building primary. This is the lifecycle producer, not the fallback
/// choice returned by FindFactory. Exact `Factory=BuildingType` (raw 7) then
/// has its House determine the edge, whether or not it took the flag
/// (`0x0044812D..0x0044813D`, [`Simulation::determine_house_edge`]).
///
/// RESIDUAL: 448070 has no limbo gate; this port returns early for a
/// building in limbo, which ChangeOwner can pass (trigger Action36,
/// `trigger_change_all_house_objects`, has no limbo filter). Natively it can
/// take the flag, which Unlimbo clears again (`0x0044119C`), and a
/// `Factory=BuildingType` one runs DetermineEdge. No stock path is known to
/// leave a `Factory=BuildingType` building in limbo for Action36 to reach.
pub(crate) fn initialize_factory_primary(
    playfield_bounds: Option<PlayfieldBounds>,
    entities: &EntityStore,
    interner: &StringInterner,
    production: &mut ProductionState,
    houses: &mut Houses,
    rules: &RuleSet,
    id: u64,
) {
    let Some(building) = entities.get(id) else {
        return;
    };
    if building.category() != EntityCategory::Structure || building.lifecycle.in_limbo() {
        return;
    }
    let Some(ty) = entity_object_type(interner, building, rules) else {
        return;
    };
    if !ty.has_factory() {
        return;
    }
    let owner = building.owner();
    //4480B8..448114 walks House+6C, rather than choosing one retained ID.
    // A limbo primary does not prevent this admitted building becoming primary.
    let keep = houses.get(&owner).is_some_and(|house| {
        house
            .base_projection()
            .buildings()
            .iter()
            .any(|&candidate_id| {
                entities.get(candidate_id).is_some_and(|candidate| {
                    !candidate.lifecycle.in_limbo()
                        && production.is_primary_factory(candidate_id)
                        && entity_object_type(interner, candidate, rules)
                            .is_some_and(|candidate_type| same_primary_group(candidate_type, ty))
                })
            })
    });
    if !keep {
        production.mark_primary_factory(id);
    }
    if ty.factory_type() == Some(FactoryType::BuildingType) {
        determine_house_edge(
            playfield_bounds,
            entities,
            interner,
            &*production,
            houses,
            owner,
            id,
            rules,
        );
    }
}

/// Building WhatAction447210's ordinary factory self arm4472EC..447348.
/// Techno7000B9..7000E8 owns the separate lone-selected/current-player gate.
/// A current primary or InvisibleInGame factory answers Action0, not Action4.
/// Source: original gamemd.exe.
pub fn can_select_factory_primary(
    entities: &EntityStore,
    interner: &StringInterner,
    production: &ProductionState,
    rules: &RuleSet,
    id: u64,
) -> bool {
    entities.get(id).is_some_and(|building| {
        building.category() == EntityCategory::Structure
            && !production.is_primary_factory(id)
            && entity_object_type(interner, building, rules)
                .is_some_and(|ty| !ty.invisible_in_game && ty.has_factory())
    })
}

/// Building448160's manual primary toggle, reached by Event17 at4C71B9.
/// Setting clears matching non-limbo House peers and announces only for the
/// current player's House; a real queued duplicate clears the target instead.
/// The receiver owns its live-Building gate. There is no owner, limbo, online,
/// Selling or health admission in this native body. Returns control admission;
/// the resulting native+3D3 value is the existing owner's per-ID query.
/// Source: original gamemd.exe;
/// consumed controls: tools/spatial_oracle/building_manual_primary.json.
pub(crate) fn toggle_factory_primary(
    playfield_bounds: Option<PlayfieldBounds>,
    entities: &EntityStore,
    interner: &StringInterner,
    production: &mut ProductionState,
    session: &ScenarioSession,
    sounds: &mut FrameChannel<SimSoundEvent>,
    houses: &mut Houses,
    rules: &RuleSet,
    id: u64,
) -> bool {
    // 0x00448170..0x00448178: a raw Factory of 0 changes nothing.
    let Some((owner, ty)) = entities.get(id).and_then(|building| {
        if building.category() != EntityCategory::Structure {
            return None;
        }
        let ty = entity_object_type(interner, building, rules)?;
        ty.has_factory().then_some((building.owner(), ty))
    }) else {
        return false;
    };
    if production.is_primary_factory(id) {
        production.clear_primary_factory(id);
    } else {
        let Some(house) = houses.get(&owner) else {
            return false;
        };
        let peers: Vec<_> = house
            .base_projection()
            .buildings()
            .iter()
            .copied()
            .filter(|&peer| {
                entities.get(peer).is_some_and(|candidate| {
                    !candidate.lifecycle.in_limbo()
                        && entity_object_type(interner, candidate, rules)
                            .is_some_and(|peer_type| same_primary_group(peer_type, ty))
                })
            })
            .collect();
        for peer in peers {
            production.clear_primary_factory(peer);
        }
        production.mark_primary_factory(id);
        if house_is_human_player(session, &*houses, owner) {
            sounds.emit(SimSoundEvent::HouseEva {
                owner,
                event: "EVA_PrimaryBuildingSelected",
            });
        }
        if ty.factory_type() == Some(FactoryType::BuildingType) {
            //44822B..448241 is setting-only: old-primary clear jumps448246.
            // The ordinary GAWEAP(raw40) chain does not enter this branch.
            determine_house_edge(
                playfield_bounds,
                entities,
                interner,
                &*production,
                houses,
                owner,
                id,
                rules,
            );
        }
    }
    //44824C Mark(CHANGE) redraws and propagates palette/cloak presentation,
    // without the PlaceUp/PlaceDown occupancy arms (43FB0C[2]=43F9A6).
    // Healthy GAWEAP's inputs stay unchanged; existing live-frame owners
    // rebuild its rendering/label, without a separate dirty/primary mirror.
    // Wider cloak/flash/attached-Anim refresh remains outside this chain.
    true
}

/// `TechnoTypeClass::Get_Ownable @ 0x00711EC0` (vtable `+0x70` of every
/// TechnoType class): every house for a `DoubleOwned=` type outside a
/// campaign, else the `Owner=` houses (`+0x6CC`).
fn get_ownable(obj: &ObjectType, rules: &RuleSet, policy: DoubleOwnedPolicy) -> u32 {
    if obj.double_owned && policy == DoubleOwnedPolicy::AllCountries {
        return 0x7FFF_FFFF;
    }
    obj.owner_mask(rules)
}

#[cfg(all(test, tests_sim_production))]
#[path = "can_build_tests.rs"]
mod tests;

#[cfg(all(test, tests_sim_production))]
#[path = "can_build_produced_history_tests.rs"]
mod produced_history_tests;

#[cfg(all(test, tests_sim_production))]
#[path = "can_build_factory_owners_tests.rs"]
mod factory_owners_tests;

#[cfg(all(test, tests_sim_production))]
mod trainer_remediation_tests {
    use super::*;
    use crate::rules::base_tech_manifest::BaseTechManifest;
    use crate::rules::ini_parser::IniFile;
    use crate::sim::cheats::{CheatFlags, DebugSessionContext};

    fn offline_sim_with_player(
        side: i32,
        country_name: &str,
        tech_level: i32,
    ) -> (Simulation, InternedId) {
        let mut sim = Simulation::new();
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let owner = sim.interner.intern("Player");
        let country = sim.interner.intern(country_name);
        sim.houses
            .register(HouseState::new(owner, side, Some(country), true, 10000, tech_level));
        sim.session.set_current_house_for_test(Some(owner));
        // Bind `debug_tools.owner` to the local human house via public API.
        sim.set_cheat_flags(CheatFlags::default()).unwrap();
        (sim, owner)
    }

    fn ask_can_build(sim: &Simulation, rules: &RuleSet, owner: InternedId, id: &str) -> CanBuild {
        let obj = rules.object(id).unwrap();
        can_build(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            rules,
            owner,
            obj,
            false,
            true,
        )
    }

    fn ask_check_build_limit(
        sim: &Simulation,
        rules: &RuleSet,
        owner: InternedId,
        id: &str,
    ) -> bool {
        let obj = rules.object(id).unwrap();
        check_build_limit(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            rules,
            owner,
            obj,
        )
    }

    #[test]
    fn a2_ignore_prerequisites_never_bypasses_tl_or_ailock_in_stock_or_ares() {
        let base_ini_str = "\
[Sides]
GDI=Americans
Nod=Russians
[Countries]
0=Americans
1=Russians
[General]
BaseUnit=AMCV
[BuildingTypes]
0=GAWEAP
1=GAPILE
[VehicleTypes]
0=MTNK
1=RECON
2=LOCKED_T3
3=UNB
[GAWEAP]
Strength=1000
Owner=Americans
Factory=UnitType
TechLevel=1
[GAPILE]
Strength=800
Owner=Americans
Factory=InfantryType
TechLevel=1
[MTNK]
Strength=300
Owner=Americans
Prerequisite=GAWEAP,GAPILE
TechLevel=2
[RECON]
Strength=100
Owner=Americans
TechLevel=11
[LOCKED_T3]
Strength=600
Owner=Americans
Prerequisite=AILOCK
TechLevel=9
[UNB]
Strength=200
Owner=Americans
TechLevel=-1
";
        let ini = IniFile::from_str(base_ini_str);
        let manifest = BaseTechManifest::from_base_ini(&ini);

        for ares in [false, true] {
            let mut rules = RuleSet::from_ini(&ini).unwrap();
            rules.set_ares_form_for_test(ares);
            rules.set_base_tech_manifest(manifest.clone());

            let (mut sim, owner) = offline_sim_with_player(0, "Americans", 10);
            sim.trainer_update_commander_profile(|p| {
                p.tech.ignore_prerequisites = true;
            })
            .unwrap();
            sim.spawn_object("GAWEAP", "Player", 10, 10, 0, &rules).unwrap();

            // Valid TL=2 unit skips missing GAPILE prereq when ignore_prerequisites=true.
            assert_eq!(
                ask_can_build(&sim, &rules, owner, "MTNK"),
                CanBuild::Yes,
                "ares={ares}"
            );
            // TL=11, TL=-1, and AILOCK stay refused even with ignore_prerequisites=true!
            assert_eq!(
                ask_can_build(&sim, &rules, owner, "RECON"),
                CanBuild::No,
                "ares={ares}"
            );
            assert_eq!(
                ask_can_build(&sim, &rules, owner, "UNB"),
                CanBuild::No,
                "ares={ares}"
            );
            assert_eq!(
                ask_can_build(&sim, &rules, owner, "LOCKED_T3"),
                CanBuild::No,
                "ares={ares}"
            );
        }
    }

    #[test]
    fn a2_powers_up_building_requires_host_even_when_prereqs_skipped_or_tech_all() {
        let ini_str = "\
[Sides]
ThirdSide=ThirdCountry
[Countries]
0=ThirdCountry
[General]
BaseUnit=AMCV
[BuildingTypes]
0=TEST_YARD
1=TECH_HOST
2=TECH_PLUG
[TEST_YARD]
Strength=1000
Owner=ThirdCountry
Factory=BuildingType
TechLevel=1
[TECH_HOST]
Strength=800
Owner=ThirdCountry
TechLevel=5
Upgrades=1
[TECH_PLUG]
Strength=400
Owner=ThirdCountry
Prerequisite=TEST_YARD,TECH_HOST
PowersUpBuilding=TECH_HOST
TechLevel=8
";
        let ini = IniFile::from_str(ini_str);
        let mut rules = RuleSet::from_ini(&ini).unwrap();
        rules.set_base_tech_manifest(BaseTechManifest::from_base_ini(&ini));

        let (mut sim, owner) = offline_sim_with_player(2, "ThirdCountry", 10);
        sim.spawn_object("TEST_YARD", "Player", 10, 10, 0, &rules).unwrap();

        // The missing host blocks the upgrade even with prerequisite or tech overrides.
        sim.trainer_update_commander_profile(|p| {
            p.tech.ignore_prerequisites = true;
        })
        .unwrap();
        assert_eq!(ask_can_build(&sim, &rules, owner, "TECH_PLUG"), CanBuild::No);
        sim.set_cheat_flags(CheatFlags {
            tech_all: true,
            ..CheatFlags::default()
        })
        .unwrap();
        assert_eq!(ask_can_build(&sim, &rules, owner, "TECH_PLUG"), CanBuild::No);

        // Once the host stands, the upgrade is buildable.
        sim.spawn_object("TECH_HOST", "Player", 16, 10, 0, &rules).unwrap();
        assert_eq!(ask_can_build(&sim, &rules, owner, "TECH_PLUG"), CanBuild::Yes);
        sim.set_cheat_flags(CheatFlags::default()).unwrap();
        assert_eq!(ask_can_build(&sim, &rules, owner, "TECH_PLUG"), CanBuild::Yes);
    }

    #[test]
    fn a2_tech_all_rejects_zero_owner_sides_mask_and_preserves_classic_refit_unit() {
        let ini_str = "\
[Sides]
GDI=Americans
Nod=Russians
Neutral=Neutral
[Countries]
0=Americans
1=Russians
2=Neutral
[General]
BaseUnit=AMCV
[BuildingTypes]
0=NAWEAP
[VehicleTypes]
0=SIDE3_INF
1=HTNK
[NAWEAP]
Strength=1000
Owner=Russians
Factory=UnitType
TechLevel=1
[SIDE3_INF]
Strength=500
Owner=Americans,Russians
RequiredHouses=Neutral
TechLevel=10
[HTNK]
Strength=400
Owner=Russians
TechLevel=2
";
        let ini = IniFile::from_str(ini_str);
        let mut rules = RuleSet::from_ini(&ini).unwrap();
        rules.set_base_tech_manifest(BaseTechManifest::from_base_ini(&ini));

        let (mut sim, owner) = offline_sim_with_player(1, "Russians", 10);
        sim.set_cheat_flags(CheatFlags {
            tech_all: true,
            ..CheatFlags::default()
        })
        .unwrap();
        sim.trainer_update_commander_profile(|p| {
            p.armory.sandbox_unlock_all = true;
        })
        .unwrap();
        sim.trainer_select_armory_slot("soviet_mbt", Some("refit_soviet_iron"))
            .unwrap();

        // SIDE3_INF has owner_sides_mask == 0 -> blocked even under tech_all.
        assert_eq!(ask_can_build(&sim, &rules, owner, "SIDE3_INF"), CanBuild::No);
        // Pure ClassicRefit enhances stock HTNK without hiding it from the sidebar.
        assert_eq!(ask_can_build(&sim, &rules, owner, "HTNK"), CanBuild::Yes);
    }

    #[test]
    fn a3_check_build_limit_uses_trainer_effective_build_limit_stock_and_ares() {
        let base_ini_str = "\
[Sides]
GDI=Americans
[Countries]
0=Americans
[General]
BaseUnit=AMCV
[BuildingTypes]
0=GAWEAP
[VehicleTypes]
0=MTNK
[GAWEAP]
Strength=1000
Owner=Americans
Factory=UnitType
TechLevel=1
[MTNK]
Strength=300
Owner=Americans
Prerequisite=GAWEAP
TechLevel=2
";
        let map_ini_str = base_ini_str.replace("TechLevel=2\n", "TechLevel=2\nBuildLimit=0\n");
        let base_manifest = BaseTechManifest::from_base_ini(&IniFile::from_str(base_ini_str));

        for ares in [false, true] {
            let mut rules = RuleSet::from_ini(&IniFile::from_str(&map_ini_str)).unwrap();
            rules.set_ares_form_for_test(ares);
            rules.set_base_tech_manifest(base_manifest.clone());

            let (mut sim, owner) = offline_sim_with_player(0, "Americans", 10);
            sim.spawn_object("GAWEAP", "Player", 10, 10, 0, &rules).unwrap();

            // With bypass_map_tech_lock=false, map BuildLimit=0 grays out cameo (at limit = true).
            sim.trainer_update_commander_profile(|p| {
                p.tech.bypass_map_tech_lock = false;
            })
            .unwrap();
            assert!(
                ask_check_build_limit(&sim, &rules, owner, "MTNK"),
                "ares={ares}"
            );

            // With bypass_map_tech_lock=true, effective build limit restores base unlimited -> clickable!
            sim.trainer_update_commander_profile(|p| {
                p.tech.bypass_map_tech_lock = true;
            })
            .unwrap();
            assert!(
                !ask_check_build_limit(&sim, &rules, owner, "MTNK"),
                "ares={ares}"
            );
        }
    }

    #[test]
    fn e1_ai_sw_disabled_blocks_both_super_weapon_and_super_weapon2_buildings() {
        let ini_str = "\
[Sides]
GDI=Americans
Nod=Russians
[Countries]
0=Americans
1=Russians
[General]
BaseUnit=AMCV
[SuperWeaponTypes]
0=NukeSpecial
1=IronCurtainSpecial
[NukeSpecial]
RechargeTime=5
[IronCurtainSpecial]
RechargeTime=5
[BuildingTypes]
0=NACNST
1=NAMISL
2=NADUAL
[NACNST]
Strength=1000
Owner=Americans,Russians
Factory=BuildingType
TechLevel=1
[NAMISL]
Strength=1000
Owner=Americans,Russians
SuperWeapon=NukeSpecial
TechLevel=8
[NADUAL]
Strength=1000
Owner=Americans,Russians
SuperWeapon2=IronCurtainSpecial
TechLevel=8
";
        let rules = RuleSet::from_ini(&IniFile::from_str(ini_str)).unwrap();
        let (mut sim, player) = offline_sim_with_player(0, "Americans", 10);
        let enemy = sim.interner.intern("EnemyAI");
        let ally = sim.interner.intern("AllyAI");
        let ussr = sim.interner.intern("Russians");
        let us = sim.interner.intern("Americans");
        sim.houses
            .register(HouseState::new(enemy, 1, Some(ussr), false, 10000, 10));
        sim.houses
            .register(HouseState::new(ally, 0, Some(us), false, 10000, 10));

        // Ally `AllyAI` with `Player` and refresh cached ally list via `apply_debug_tools`.
        let mut graph = sim.house_alliances.as_map().clone();
        graph
            .entry(crate::map::houses::normalize_house_name("Player"))
            .or_default()
            .insert(crate::map::houses::normalize_house_name("AllyAI"));
        graph
            .entry(crate::map::houses::normalize_house_name("AllyAI"))
            .or_default()
            .insert(crate::map::houses::normalize_house_name("Player"));
        sim.house_alliances = crate::sim::house_diplomacy::HouseAlliances::new(graph);
        sim.apply_debug_tools(&rules);

        // Enemy SW disabled (`0`) -> blocks both SuperWeapon and SuperWeapon2 for enemy, not ally or human.
        sim.set_cheat_flags(CheatFlags {
            sw_enemy_rate: 0,
            sw_ally_rate: 2,
            ..CheatFlags::default()
        })
        .unwrap();
        sim.apply_debug_tools(&rules);
        assert_eq!(ask_can_build(&sim, &rules, enemy, "NAMISL"), CanBuild::No);
        assert_eq!(ask_can_build(&sim, &rules, enemy, "NADUAL"), CanBuild::No);
        assert_eq!(ask_can_build(&sim, &rules, ally, "NAMISL"), CanBuild::Yes);
        assert_eq!(ask_can_build(&sim, &rules, player, "NAMISL"), CanBuild::Yes);
        assert_eq!(ask_can_build(&sim, &rules, player, "NADUAL"), CanBuild::Yes);

        // Ally SW disabled (`0`) -> blocks both for ally, still never blocks local human player.
        sim.set_cheat_flags(CheatFlags {
            sw_enemy_rate: 0,
            sw_ally_rate: 0,
            ..CheatFlags::default()
        })
        .unwrap();
        assert_eq!(ask_can_build(&sim, &rules, ally, "NAMISL"), CanBuild::No);
        assert_eq!(ask_can_build(&sim, &rules, ally, "NADUAL"), CanBuild::No);
        assert_eq!(ask_can_build(&sim, &rules, player, "NAMISL"), CanBuild::Yes);
    }

    #[test]
    fn campaign_ai_cannot_bypass_tech_level_neg1_or_build_limit_1_in_stock_or_ares() {
        let ini_str = "\
[GlobalControls]
AllowBypassBuildLimit=yes,yes,yes
[Sides]
GDI=Americans
[Countries]
0=Americans
[General]
BaseUnit=AMCV
[BuildingTypes]
0=GAPILE
[InfantryTypes]
0=TANY
1=LOCKED
[GAPILE]
Strength=800
Owner=Americans
Factory=InfantryType
TechLevel=1
[TANY]
Strength=200
Owner=Americans
Prerequisite=GAPILE
TechLevel=10
BuildLimit=1
[LOCKED]
Strength=200
Owner=Americans
Prerequisite=GAPILE
TechLevel=-1
";
        let ini = IniFile::from_str(ini_str);
        for ares in [false, true] {
            let mut rules = RuleSet::from_ini(&ini).unwrap();
            rules.set_ares_form_for_test(ares);

            // Campaign policy (`vera_commander_player_rules == false`) with an AI house:
            // enforced by default without requiring opt-in cheat flags.
            let mut sim = Simulation::new();
            sim.set_debug_session_context(DebugSessionContext::Offline);
            let ai = sim.interner.intern("CampaignAI");
            let us = sim.interner.intern("Americans");
            sim.houses
                .register(HouseState::new(ai, 0, Some(us), false, 10000, 10));
            sim.spawn_object("GAPILE", "CampaignAI", 10, 10, 0, &rules)
                .unwrap();

            let locked = rules.object("LOCKED").unwrap();
            assert!(
                !buildable_by_player(
                    &sim.substrate.entities,
                    &sim.interner,
                    &sim.type_tech_levels,
                    &sim.production,
                    &sim.session,
                    &sim.debug_tools,
                    &sim.houses,
                    &sim.trigger_runtime,
                    &sim.ext_modules,
                    &rules,
                    ai,
                    locked,
                ),
                "TechLevel=-1 must be refused for campaign AI (ares={ares})"
            );

            let tany = rules.object("TANY").unwrap();
            assert!(
                crate::sim::commander_bridge::player_can_build(
                    &sim.substrate.entities,
                    &sim.interner,
                    &sim.type_tech_levels,
                    &sim.production,
                    &sim.session,
                    &sim.debug_tools,
                    &sim.houses,
                    &sim.trigger_runtime,
                    &sim.ext_modules,
                    &rules,
                    ai,
                    tany,
                ),
                "first BuildLimit=1 hero is buildable (ares={ares})"
            );

            // Once 1 hero already exists on map, both player_can_build and
            // player_factory_for_new_order must refuse a second copy even under
            // non-Ares or Ares AllowBypassBuildLimit=yes,yes,yes!
            sim.spawn_object("TANY", "CampaignAI", 12, 12, 0, &rules)
                .unwrap();
            assert!(
                !crate::sim::commander_bridge::player_can_build(
                    &sim.substrate.entities,
                    &sim.interner,
                    &sim.type_tech_levels,
                    &sim.production,
                    &sim.session,
                    &sim.debug_tools,
                    &sim.houses,
                    &sim.trigger_runtime,
                    &sim.ext_modules,
                    &rules,
                    ai,
                    tany,
                ),
                "second BuildLimit=1 hero must be refused by player_can_build (ares={ares})"
            );
            assert!(
                player_factory_for_new_order(
                    &sim.substrate.entities,
                    &sim.interner,
                    &sim.type_tech_levels,
                    &sim.production,
                    &sim.session,
                    &sim.debug_tools,
                    &sim.houses,
                    &sim.trigger_runtime,
                    &sim.ext_modules,
                    &rules,
                    ai,
                    tany,
                )
                .is_none(),
                "second BuildLimit=1 hero must be refused by player_factory_for_new_order (ares={ares})"
            );
        }
    }

    #[test]
    fn ai_mcv_order_throttles_parallel_factories_and_caps_dynamic_ai_at_two_yards() {
        let ini_str = "\
[Sides]
GDI=Americans
[Countries]
0=Americans
[General]
BaseUnit=AMCV
[BuildingTypes]
0=GACNST
1=GAWEAP
[VehicleTypes]
0=AMCV
[GACNST]
Strength=1000
Owner=Americans
ConstructionYard=yes
TechLevel=-1
[GAWEAP]
Strength=1000
Owner=Americans
Factory=UnitType
TechLevel=1
[AMCV]
Strength=800
Owner=Americans
Prerequisite=GAWEAP
DeploysInto=GACNST
TechLevel=5
";
        let rules = RuleSet::from_ini(&IniFile::from_str(ini_str)).unwrap();
        let (mut sim, _player) = offline_sim_with_player(0, "Americans", 10);
        let ai = sim.interner.intern("AllyAI_1");
        let us = sim.interner.intern("Americans");
        sim.houses
            .register(HouseState::new(ai, 0, Some(us), false, 10000, 10));
        let wf1 = sim
            .spawn_object("GAWEAP", "AllyAI_1", 10, 10, 0, &rules)
            .unwrap();
        let amcv = rules.object("AMCV").unwrap();
        let amcv_id = sim.interner.intern("AMCV");
        assert!(is_mcv_type(&rules, amcv));

        // 0 yards, 0 MCVs, 0 in production -> allowed.
        assert!(ai_mcv_order_allowed_for(
            &sim.substrate.entities,
            &sim.interner,
            &sim.production,
            &rules,
            ai,
            true,
        ));

        // 1 MCV already in production at WF1 -> concurrent MCV order blocked (even non-dynamic)!
        sim.production.create_building_factory(
            wf1,
            ai,
            super::super::ProductionCategory::Vehicle,
            amcv_id,
            3000,
        );
        assert!(!ai_order_within_build_limit(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &rules,
            ai,
            amcv,
        ));
        sim.production.edit_factories().remove_building_factory(wf1);

        // 1 standing ConYard -> allowed (1 expansion permitted).
        sim.spawn_object("GACNST", "AllyAI_1", 16, 10, 0, &rules)
            .unwrap();
        assert!(ai_mcv_order_allowed_for(
            &sim.substrate.entities,
            &sim.interner,
            &sim.production,
            &rules,
            ai,
            true,
        ));

        // 2 standing ConYards -> dynamic AI blocked from building further MCVs!
        sim.spawn_object("GACNST", "AllyAI_1", 24, 10, 0, &rules)
            .unwrap();
        assert!(!ai_mcv_order_allowed_for(
            &sim.substrate.entities,
            &sim.interner,
            &sim.production,
            &rules,
            ai,
            true,
        ));
        // Non-dynamic VERA AI keeps its existing MCV expansion rules (only concurrency=1 applies).
        assert!(ai_mcv_order_allowed_for(
            &sim.substrate.entities,
            &sim.interner,
            &sim.production,
            &rules,
            ai,
            false,
        ));
    }
}
