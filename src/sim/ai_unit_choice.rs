// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! The computer's Unit, Infantry and Aircraft choices: the type each of its
//! war factories, barracks and airfields makes next.
//!
//! Native owner: `HouseClass`. `+0x5650` (Unit), `+0x5654` (Infantry) and
//! `+0x5658` (Aircraft) hold a type's index in its class array, -1 for none
//! (constructor `0x004F5BC6..0x004F5BD2`). The choosers (`AI_Choose_Unit @
//! 0x004FEA60`; `0x004FEEE0` for infantry and `0x004FF210` for aircraft)
//! fill a choice that is -1; the house's
//! chooser dispatch calls them (`sim::ai_base_building`). A factory building
//! makes the choice (`Suggest_New_Object @ 0x004FBD80`,
//! `production::factory_ai`), whose exit clears it again
//! (`BuildingClass::Exit_Object`, `0x00443CCA`, `0x00444119`, `0x00444131`),
//! as does its abandon (`FactoryClass::AbandonProduction`,
//! `production::factory_lifecycle`).
//!
//! A chooser asks what the house's teams still need. Every team of the house
//! still taking members (a `Reinforce=` team until full, any other until it
//! reaches strength) adds its TaskForce less its members
//! (`TeamClass::Get_Needed_Types @ 0x006EF4D0`); each of the house's
//! objects of the class free to join (`FootClass::IsRecruitable @
//! 0x004DA230`) covers one need of its type. Among the types still needed
//! that `CanBuild` admits and the house can pay for, it draws once, always:
//! below `[General] FillEarliestTeamProbability=` percent it takes the type
//! of the earliest team, otherwise it draws again among the most needed
//! types. The Unit chooser first keeps the house's harvesters up (see
//! [`choose`]).
//!
//! Evidence: instruction reading of the three bodies and their helpers;
//! `tools/ai_team_oracle.py` executes the choosers with CanBuild, Cost_Of,
//! Available_Money, IsRecruitable and the draws hooked (the
//! `ai_unit_choice_tests` goldens).
//!
//! A team's `+0x79` (full) comes from `TeamClass::Recalc @ 0x006EA3E0` and
//! team creation, its `+0x77` (forced) from reinforcement creation
//! (`0x0065DD64`), all in the team scripts (`vera20k-sim-teams`).
//!
//! RESIDUAL: native tallies need in stack arrays of 100 entries: a class with
//! more than 100 types, or more than 100 candidate types, writes past them.
//! VERA sizes them by the class. Retail classes hold fewer than 100 types.

use serde::{Deserialize, Serialize};

use crate::map::entities::EntityCategory;
use crate::rules::object_type::ObjectCategory;
use crate::rules::ruleset::RuleSet;
use crate::sim::entity_store::EntityStore;
use crate::sim::ext_modules::ExtModules;
use crate::sim::game_entity::GameEntity;
use crate::sim::houses::Houses;
use crate::sim::intern::InternedId;
use crate::sim::intern::StringInterner;
use crate::sim::production::ProductionState;
use crate::sim::production::{CanBuild, can_build};
use crate::sim::rng::SimRng;
use crate::sim::scenario_session::ScenarioSession;
use crate::sim::teams::TeamMemberTypeIdentity;
use crate::sim::teams::TeamRoster;
use crate::sim::trigger_runtime::TriggerRuntime;
#[cfg(test)]
use crate::sim::world::Simulation;
use crate::sim::world::TypeTechLevels;
use crate::sim::world::cost_of;
use crate::sim::world::gated::DebugTools;
use crate::util::native_random::unit_draw_threshold;
use crate::util::native_x87::{NativeF64Bits, X87Chop53};

/// `0.01` (`[0x007E3808]`).
const PERCENT_SCALE: NativeF64Bits = NativeF64Bits::from_bits(0x3F84_7AE1_47AE_147B);

/// One of the house's mobile production choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitChoiceKind {
    Unit,
    NavalUnit,
    Infantry,
    Aircraft,
}

impl UnitChoiceKind {
    /// The class array the choice indexes.
    pub const fn category(self) -> ObjectCategory {
        match self {
            Self::Unit | Self::NavalUnit => ObjectCategory::Vehicle,
            Self::Infantry => ObjectCategory::Infantry,
            Self::Aircraft => ObjectCategory::Aircraft,
        }
    }

    /// The choice a produced object of `category` fills; none for a building.
    /// `npatch` splits vehicles into land and naval choices
    /// ([`RuleSet::npatch`](crate::rules::ruleset::RuleSet::npatch)).
    pub(crate) const fn of(category: ObjectCategory, naval: bool, npatch: bool) -> Option<Self> {
        match category {
            ObjectCategory::Vehicle if npatch && naval => Some(Self::NavalUnit),
            ObjectCategory::Vehicle => Some(Self::Unit),
            ObjectCategory::Infantry => Some(Self::Infantry),
            ObjectCategory::Aircraft => Some(Self::Aircraft),
            ObjectCategory::Building => None,
        }
    }
}

/// Whether `owner` uses an independent [`UnitChoiceKind::NavalUnit`] slot alongside
/// [`UnitChoiceKind::Unit`]. Stock NPatch rules enable this for every house; dynamically
/// spawned sandbox AIs also enable it under Ares/YR rules so War Factories and Shipyards
/// pick and produce land vehicles and ships in parallel without starving each other.
pub(crate) fn split_naval_unit_choice(
    rules: &RuleSet,
    debug_tools: &DebugTools,
    owner: InternedId,
) -> bool {
    rules.npatch() || crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner)
}

/// `HouseClass+0x5650`, `+0x5654` and `+0x5658`: a type index in its class
/// array, -1 for none.
///
/// NPSE adds a second vehicle slot at `House+0x16130` (initialised to -1 at
/// `0xC31275`) for naval yards, so a shipyard and a war factory stop sharing
/// one choice: `Suggest_New_Object`'s hook (`0x4FBDAF -> 0xC2F130`) reads the
/// producer's `Naval=` (`Type+0xCCE`) and takes `+0x16130` for a naval
/// producer, `+0x5650` otherwise. An ordinary build keeps the vanilla single
/// slot and never reads the naval choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HouseAiUnitChoices {
    unit: i32,
    infantry: i32,
    aircraft: i32,
    /// `House+0x16130` (NPSE): the naval yard's vehicle choice, -1 for none.
    #[serde(default = "no_choice")]
    naval_unit: i32,
}

/// The constructor's `-1` for a choice slot, also the value a saved state
/// without the NPSE field loads as.
fn no_choice() -> i32 {
    -1
}

impl Default for HouseAiUnitChoices {
    fn default() -> Self {
        Self {
            unit: -1,
            infantry: -1,
            aircraft: -1,
            naval_unit: -1,
        }
    }
}

impl HouseAiUnitChoices {
    pub const fn get(&self, kind: UnitChoiceKind) -> i32 {
        match kind {
            UnitChoiceKind::Unit => self.unit,
            UnitChoiceKind::NavalUnit => self.naval_unit,
            UnitChoiceKind::Infantry => self.infantry,
            UnitChoiceKind::Aircraft => self.aircraft,
        }
    }

    fn slot_mut(&mut self, kind: UnitChoiceKind) -> &mut i32 {
        match kind {
            UnitChoiceKind::Unit => &mut self.unit,
            UnitChoiceKind::NavalUnit => &mut self.naval_unit,
            UnitChoiceKind::Infantry => &mut self.infantry,
            UnitChoiceKind::Aircraft => &mut self.aircraft,
        }
    }

    /// `AI_Manage_Build_Queue` 4FE09A..4FE0B5 clears the original three
    /// choices. NPSE 2.0 preserves an unconsumed naval choice here; held
    /// objects clear their own channel through AbandonProduction first.
    pub(crate) fn clear_all(&mut self) {
        self.unit = -1;
        self.infantry = -1;
        self.aircraft = -1;
    }

    /// An exit or abandon of `kind`'s object.
    pub(crate) fn clear(&mut self, kind: UnitChoiceKind) {
        *self.slot_mut(kind) = -1;
    }

    /// `AI_Manage_Build_Queue`'s harvester choice (`0x004FE113`).
    pub(crate) fn set(&mut self, kind: UnitChoiceKind, index: i32) {
        *self.slot_mut(kind) = index;
    }
}

/// The chooser of `kind` for house `owner`, when its choice is -1.
///
/// The Unit chooser (`0x004FEA7D..0x004FEBD7`) first looks for the first
/// `[General] HarvesterUnit=` type the house's country owns. With one, it
/// takes that harvester, and nothing else, while the house's IQ reaches
/// `[IQ] Harvester=`, no harvester of it has found no ore (`+0x242`), no
/// human controls it, it has fewer `ResourceGatherer=` objects (`+0x158`)
/// than `HarvestersPerRefinery=` times its `ResourceDestination=` objects
/// (`+0x15C`) — `AISlaveMinerNumber=` when no `[AI] BuildRefinery=` type is
/// buildable for it — and the harvester's TechLevel is within the house's
/// (unsigned). Without one, it takes the unit the first buildable refinery
/// undeploys into while it has fewer gatherers than `AISlaveMinerNumber=`.
/// Otherwise it asks the teams. Original RA2 counts differently
/// ([`ra2_harvester_decision`]).
pub(crate) fn choose(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    teams: &dyn TeamRoster,
    houses: &mut Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    kind: UnitChoiceKind,
) {
    let type_tech_levels = debug_tools.dynamic_ai_type_tech_levels(type_tech_levels, owner);
    let Some(house) = houses.get(&owner) else {
        return;
    };
    let player_rules = house.commander_uses_player_rules(session.rule_policy());
    let current = house.ai_unit_choices().get(kind);
    let available = |object: &crate::rules::object_type::ObjectType| {
        crate::sim::production::player_factory_for_new_order(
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
            object,
        )
        .is_some()
    };
    let last_stand = house.commander_last_stand();
    if current != -1
        && ((!player_rules && !last_stand)
            || rules.type_array_at(kind.category(), current).is_some_and(|ty| {
                production.factories().view(owner, crate::sim::production::category_for_object(ty))
                    .is_some_and(|factory| factory.object.is_some())
                    || (!last_stand && available(ty))
            }))
    {
        return;
    }
    let fill_earliest_percent =
        house.difficulty_value(&rules.general.fill_earliest_team_probability);
    let commander = house.plays_commander();
    let is_dynamic_ai = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let campaign_quant_econ =
        crate::sim::cheats::trainer_uses_campaign_quantitative_economy(debug_tools, session, owner);
    let split_naval = split_naval_unit_choice(rules, debug_tools, owner);
    let choice = match (!last_stand
        && !campaign_quant_econ
        && matches!(kind, UnitChoiceKind::Unit | UnitChoiceKind::NavalUnit))
        .then(|| harvester_choice(interner, type_tech_levels, session, &*houses, rules, owner))
        .flatten()
        .filter(|&index| {
            !player_rules
                || rules
                    .type_array_at(ObjectCategory::Vehicle, index)
                    .is_some_and(|ty| {
                        (!split_naval || ty.naval == (kind == UnitChoiceKind::NavalUnit))
                            && available(ty)
                    })
        })
        .filter(|&index| {
            (!commander
                || !smart_macro_defers_harvester(
                    entities, interner, production, &*houses, rules, owner, index,
                ))
                && (!(is_dynamic_ai || commander)
                    || !throttles_ai_harvester_preemption(
                        entities, interner, &*houses, rules, owner, index,
                    ))
                && (!is_dynamic_ai
                    || !crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(
                        debug_tools, &*houses, rules, owner,
                    )
                        .is_some_and(|p| {
                            p.ext.strict_queues && !queue_for_kind(p, kind).is_empty()
                        })
                    || houses
                        .get(&owner)
                        .is_some_and(|h| h.tracking().resource_gatherers() <= 0))
        }) {
        // NPSE 2.0 C339D0..C33A34 returns from the harvester branch even
        // for the other channel's type: no team fallback or chooser RNG.
        Some(index) => (!split_naval
            || rules
                .type_array_at(ObjectCategory::Vehicle, index)
                .is_some_and(|ty| ty.naval == (kind == UnitChoiceKind::NavalUnit)))
        .then_some(index),
        // VERA improvement: VERA AI's commander chooses instead of the
        // teams (`sim::vera_commander`). For dynamically spawned IronSandbox AI houses,
        // preserve the commander's utility orders (MCV rebuild, engineers, harvesters)
        // while routing combat production through the active AI Doctrine preset +
        // live-army diversity damper + soft cap.
        None if commander => {
            let preset_opt = if is_dynamic_ai {
                crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(
                    debug_tools, &*houses, rules, owner,
                )
            } else {
                debug_tools
                    .ai_doctrine()
                    .doctrine_for_house_for_rules(&*houses, owner, rules)
            };
            let cmd_pick = commander_choice(
                entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                &mut *rng,
                &*houses,
                triggers,
                ext_modules,
                rules,
                owner,
                kind,
                None,
            );
            if is_dynamic_ai
                && let Some(preset) = preset_opt
            {
                let category = kind.category();
                let strict_non_empty_queue =
                    preset.ext.strict_queues && !queue_for_kind(preset, kind).is_empty();
                let is_utility_pick = cmd_pick.is_some_and(|idx| {
                    rules.type_array_at(category, idx).is_some_and(|obj| {
                        if campaign_quant_econ && is_mining_unit(rules, obj) {
                            return false;
                        }
                        if obj.harvester || obj.resource_gatherer {
                            if strict_non_empty_queue {
                                return houses
                                    .get(&owner)
                                    .is_some_and(|h| h.tracking().resource_gatherers() <= 0);
                            }
                            return !throttles_ai_harvester_preemption(
                                entities, interner, &*houses, rules, owner, idx,
                            );
                        }
                        let is_mcv_utility = if campaign_quant_econ {
                            is_con_yard_mcv(rules, obj)
                        } else {
                            is_mcv_or_miner(rules, obj)
                        };
                        if strict_non_empty_queue {
                            return is_mcv_utility
                                && !crate::sim::ai_base_building::house_has_live_building_yard(
                                    entities, interner, &*houses, rules, owner,
                                );
                        }
                        is_mcv_utility || obj.engineer
                    })
                });
                let filter_aux_fallback_inner =
                    |candidate_idx: Option<i32>, allow_strict_bypass: bool| -> Option<i32> {
                        if strict_non_empty_queue && !allow_strict_bypass {
                            return None;
                        }
                    let idx = candidate_idx?;
                    let Some(obj) = rules.type_array_at(category, idx) else {
                        return None;
                    };
                    if strict_non_empty_queue
                        && allow_strict_bypass
                        && is_rejected_by_strict_pre_tech_fallback(preset, obj, type_tech_levels.get(obj))
                    {
                        return None;
                    }
                    if preset.ext.is_pre_t3_only_unit(&obj.id)
                        && houses.get(&owner).is_some_and(|h| {
                            crate::sim::ai_base_defense::dynamic_ai_house_owns_active_t3_tech_lab(
                                entities, interner, rules, h,
                            )
                        })
                    {
                        return None;
                    }
                    let tier_idx = crate::sim::ai_base_defense::dynamic_ai_tier_idx(debug_tools);
                    if let Some(max_alive) = preset.ext.effective_unit_cap(&obj.id, tier_idx)
                        && crate::sim::ai_base_defense::dynamic_ai_live_and_queued_count(
                            interner,
                            production,
                            &*houses,
                            rules,
                            owner,
                            Some(preset),
                            obj,
                        ) >= i32::from(max_alive)
                    {
                        return None;
                    }
                    if campaign_quant_econ && is_mining_unit(rules, obj) {
                        return None;
                    }
                    if obj.harvester || obj.resource_gatherer {
                        return (!throttles_ai_harvester_preemption(
                            entities, interner, &*houses, rules, owner, idx,
                        ))
                        .then_some(idx);
                    }
                    if !is_mcv_or_miner(rules, obj)
                        && !obj.engineer
                        && is_excluded_non_combat_unit_choice_for_preset(
                            obj,
                            type_tech_levels.get(obj),
                            rules,
                            Some(preset),
                        )
                    {
                        return None;
                    }
                    if kind != UnitChoiceKind::Unit {
                        return Some(idx);
                    }
                    if is_mcv_or_miner(rules, obj)
                        || !crate::sim::ai_doctrine::is_auxiliary_support_vehicle(obj, rules)
                    {
                        return Some(idx);
                    }
                    let mut aux_cnt: u32 = 0;
                    let mut mbt_cnt: u32 = 0;
                    for &eid in entities.owned_ids(owner, EntityCategory::from(category)) {
                        let Some(e) = entities.get(eid) else {
                            continue;
                        };
                        if e.lifecycle.object_alive()
                            && !e.lifecycle.in_limbo()
                            && !e.death.is_dying()
                            && let Some(e_idx) = interner.type_array_index(e.type_ref(), category, rules)
                            && let Some(o) = rules.type_array_at(category, e_idx)
                            && !o.naval
                            && !o.harvester
                            && !o.resource_gatherer
                            && !is_mcv_or_miner(rules, o)
                        {
                            if crate::sim::ai_doctrine::is_auxiliary_support_vehicle(o, rules) {
                                aux_cnt = aux_cnt.saturating_add(1);
                            } else {
                                mbt_cnt = mbt_cnt.saturating_add(1);
                            }
                        }
                    }
                    let aux_cap = if mbt_cnt < 2 { 0 } else { (mbt_cnt / 6 + 1).min(3) };
                    (aux_cnt < aux_cap).then_some(idx)
                };
                let filter_aux_fallback =
                    |candidate_idx: Option<i32>| filter_aux_fallback_inner(candidate_idx, false);
                if is_utility_pick {
                    cmd_pick
                } else {
                    let (live_combat, live_naval, pacing_cap, production_capped) =
                        dynamic_ai_combat_budget_state(
                            entities,
                            interner,
                            debug_tools,
                            &*houses,
                            rules,
                            owner,
                        );
                    // Preserve a minimum naval replacement reserve (< 12 live ships)
                    // when the optional per-house unit cap is enabled, so stranded island
                    // land/air units never freeze shipyards after a naval battle.
                    let naval_reserve_open =
                        kind == UnitChoiceKind::NavalUnit && live_naval < 12;
                    if production_capped && !naval_reserve_open {
                        None
                    } else {
                        let style1_flying_only = style1_locks_barracks_to_flying_with_fallback(
                            entities,
                            interner,
                            type_tech_levels,
                            production,
                            session,
                            debug_tools,
                            &*houses,
                            triggers,
                            ext_modules,
                            rules,
                            owner,
                            kind,
                            preset,
                            last_stand,
                        );
                        let reserve = houses
                            .get(&owner)
                            .and_then(|h| h.vera_commander())
                            .map_or(0, |c| c.plan().reserve);
                        let money = crate::sim::credit_income::available_money(&*houses, owner);
                        let has_explicit_queue = !queue_for_kind(preset, kind).is_empty();
                        if reserve > 0 && money <= reserve && !has_explicit_queue {
                            if style1_flying_only || strict_non_empty_queue {
                                None
                            } else {
                                filter_aux_fallback(cmd_pick)
                            }
                        } else {
                            let picked = dynamic_ai_doctrine_choice(
                                &[],
                                entities,
                                interner,
                                type_tech_levels,
                                production,
                                session,
                                debug_tools,
                                &mut *rng,
                                &*houses,
                                triggers,
                                ext_modules,
                                rules,
                                owner,
                                kind,
                                preset,
                                live_combat,
                                pacing_cap,
                                last_stand,
                            );
                            if style1_flying_only {
                                picked
                            } else if strict_non_empty_queue {
                                picked.or_else(|| {
                                    if strict_queue_allows_pre_tech_fallback(
                                        entities,
                                        interner,
                                        type_tech_levels,
                                        production,
                                        session,
                                        debug_tools,
                                        &*houses,
                                        triggers,
                                        ext_modules,
                                        rules,
                                        owner,
                                        kind,
                                        preset,
                                        live_combat,
                                        pacing_cap,
                                    ) {
                                        filter_aux_fallback_inner(cmd_pick, true)
                                    } else {
                                        None
                                    }
                                })
                            } else {
                                picked.or_else(|| filter_aux_fallback(cmd_pick))
                            }
                        }
                    }
                }
            } else {
                cmd_pick.filter(|&idx| {
                    rules.type_array_at(kind.category(), idx).is_some_and(|obj| {
                        !obj.spawned
                            && !obj.missile_spawn
                            && !is_spawner_child_type(rules, &obj.id)
                            && !(obj.passengers > 0
                                && obj.weapon_list.iter().all(Option::is_none))
                    })
                })
            }
        }
        None => {
            let is_dynamic_ai =
                crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
            let preset_opt = if is_dynamic_ai {
                crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(
                    debug_tools, &*houses, rules, owner,
                )
            } else {
                debug_tools
                    .ai_doctrine()
                    .doctrine_for_house_for_rules(&*houses, owner, rules)
            };
            if is_dynamic_ai
                && let Some(preset) = preset_opt
            {
                let (live_combat, live_naval, pacing_cap, production_capped) =
                    dynamic_ai_combat_budget_state(
                        entities,
                        interner,
                        debug_tools,
                        &*houses,
                        rules,
                        owner,
                    );
                let naval_reserve_open =
                    kind == UnitChoiceKind::NavalUnit && live_naval < 12;
                if production_capped && !naval_reserve_open {
                    None
                } else {
                    let candidates = candidates(
                        entities,
                        interner,
                        type_tech_levels,
                        production,
                        session,
                        debug_tools,
                        teams,
                        &*houses,
                        triggers,
                        ext_modules,
                        rules,
                        owner,
                        kind,
                    );
                    dynamic_ai_doctrine_choice(
                        &candidates,
                        entities,
                        interner,
                        type_tech_levels,
                        production,
                        session,
                        debug_tools,
                        &mut *rng,
                        &*houses,
                        triggers,
                        ext_modules,
                        rules,
                        owner,
                        kind,
                        preset,
                        live_combat,
                        pacing_cap,
                        last_stand,
                    )
                }
            } else {
                let candidates = candidates(
                    entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    teams,
                    &*houses,
                    triggers,
                    ext_modules,
                    rules,
                    owner,
                    kind,
                );
                if !candidates.is_empty()
                    && let Some(preset) = preset_opt
                    && let Some(picked) = doctrine_choice_from_candidates(
                        &candidates,
                        debug_tools,
                        &mut *rng,
                        &*houses,
                        rules,
                        owner,
                        kind,
                        preset,
                    )
                {
                    Some(picked)
                } else {
                    pick(
                        &candidates,
                        fill_earliest_percent,
                        rules.ares_form(),
                        |low, high| rng.next_range_i32_inclusive(low, high),
                    )
                }
            }
        }
    };
    let choice = choice.filter(|&idx| {
        !campaign_quant_econ
            || rules
                .type_array_at(kind.category(), idx)
                .is_none_or(|obj| !is_mining_unit(rules, obj))
    });
    if (choice.is_some() || current != -1)
        && let Some(house) = houses.get_mut(&owner)
    {
        house.ai_unit_choices_mut().set(kind, choice.unwrap_or(-1));
    }
}

/// After an actual order refusal, try the next payable type in the plan.
pub(crate) fn advance_refused_choice(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    houses: &mut Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    kind: UnitChoiceKind,
) {
    let type_tech_levels = debug_tools.dynamic_ai_type_tech_levels(type_tech_levels, owner);
    let refused = houses[&owner].ai_unit_choices().get(kind);
    let is_dynamic_ai = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let campaign_quant_econ =
        crate::sim::cheats::trainer_uses_campaign_quantitative_economy(debug_tools, session, owner);
    let preset_opt = if is_dynamic_ai {
        crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(
            debug_tools, &*houses, rules, owner,
        )
    } else {
        debug_tools
            .ai_doctrine()
            .doctrine_for_house_for_rules(&*houses, owner, rules)
    };
    let last_stand = houses.get(&owner).is_some_and(|h| h.commander_last_stand());
    if is_dynamic_ai
        && let Some(preset) = preset_opt
    {
        let (_live_combat, live_naval, _pacing_cap, production_capped) =
            dynamic_ai_combat_budget_state(
                entities,
                interner,
                debug_tools,
                &*houses,
                rules,
                owner,
            );
        let naval_reserve_open =
            kind == UnitChoiceKind::NavalUnit && live_naval < 12;
        if production_capped && !naval_reserve_open {
            if let Some(house) = houses.get_mut(&owner) {
                house.ai_unit_choices_mut().set(kind, -1);
            }
            return;
        }
        if !queue_for_kind(preset, kind).is_empty() {
            let queued_next = pick_exact_ratio_unit_from_queue(
                entities,
                interner,
                type_tech_levels,
                production,
                session,
                debug_tools,
                &*houses,
                triggers,
                ext_modules,
                rules,
                owner,
                kind,
                preset,
                Some(refused),
            );
            if queued_next.is_some() || preset.ext.strict_queues {
                if let Some(house) = houses.get_mut(&owner) {
                    house.ai_unit_choices_mut().set(kind, queued_next.unwrap_or(-1));
                }
                return;
            }
        }
        let style1_flying_only = style1_locks_barracks_to_flying_with_fallback(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            &*houses,
            triggers,
            ext_modules,
            rules,
            owner,
            kind,
            preset,
            last_stand,
        );
        let mut next = commander_choice(
            entities,
            interner,
            type_tech_levels,
            production,
            session,
            debug_tools,
            rng,
            houses,
            triggers,
            ext_modules,
            rules,
            owner,
            kind,
            Some(refused),
        );
        let tier_idx = crate::sim::ai_base_defense::dynamic_ai_tier_idx(debug_tools);
        let owns_t3_lab = houses.get(&owner).is_some_and(|h| {
            crate::sim::ai_base_defense::dynamic_ai_house_owns_active_t3_tech_lab(
                entities, interner, rules, h,
            )
        });
        let mut refusal_combat_vehicles = 0u32;
        let mut refusal_support_vehicles = 0u32;
        let mut refusal_dog_count = 0u32;
        if matches!(kind, UnitChoiceKind::Unit | UnitChoiceKind::Infantry) {
            let scan_cat = if kind == UnitChoiceKind::Infantry {
                EntityCategory::Infantry
            } else {
                EntityCategory::Unit
            };
            for &eid in entities.owned_ids(owner, scan_cat) {
                let Some(e) = entities.get(eid) else {
                    continue;
                };
                if e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && !e.death.is_dying()
                    && let Some(o) = interner.object_type(e.type_ref(), rules)
                {
                    if kind == UnitChoiceKind::Infantry
                        && o.detect_disguise
                        && o.cost <= 300
                    {
                        refusal_dog_count = refusal_dog_count.saturating_add(1);
                    } else if kind == UnitChoiceKind::Unit
                        && !o.naval
                        && !o.harvester
                        && !o.resource_gatherer
                        && !is_mcv_or_miner(rules, o)
                    {
                        if crate::sim::ai_doctrine::is_auxiliary_support_vehicle(o, rules) {
                            refusal_support_vehicles = refusal_support_vehicles.saturating_add(1);
                        } else {
                            refusal_combat_vehicles = refusal_combat_vehicles.saturating_add(1);
                        }
                    }
                }
            }
        }
        let refusal_support_cap: u32 = if refusal_combat_vehicles < 2 {
            0
        } else {
            (refusal_combat_vehicles / 6 + 1).min(3)
        };
        if next.is_some_and(|idx| {
            rules.type_array_at(kind.category(), idx).is_none_or(|obj| {
                (campaign_quant_econ && is_mining_unit(rules, obj))
                    || (owns_t3_lab && preset.ext.is_pre_t3_only_unit(&obj.id))
                    || preset
                        .ext
                        .effective_unit_cap(&obj.id, tier_idx)
                        .is_some_and(|max_alive| {
                            crate::sim::ai_base_defense::dynamic_ai_live_and_queued_count(
                                interner,
                                production,
                                &*houses,
                                rules,
                                owner,
                                Some(preset),
                                obj,
                            ) >= i32::from(max_alive)
                        })
                    || (!obj.harvester
                        && !obj.resource_gatherer
                        && !is_mcv_or_miner(rules, obj)
                        && !obj.engineer
                        && is_excluded_non_combat_unit_choice_for_preset(
                            obj,
                            type_tech_levels.get(obj),
                            rules,
                            Some(preset),
                        ))
                    || (kind == UnitChoiceKind::Infantry
                        && !preset.ext.explicitly_queues_unit(&obj.id)
                        && obj.detect_disguise
                        && obj.cost <= 300
                        && refusal_dog_count >= 2)
                    || (kind == UnitChoiceKind::Unit
                        && !obj.naval
                        && !obj.harvester
                        && !obj.resource_gatherer
                        && !is_mcv_or_miner(rules, obj)
                        && !preset.ext.explicitly_queues_unit(&obj.id)
                        && refusal_support_vehicles >= refusal_support_cap
                        && crate::sim::ai_doctrine::is_auxiliary_support_vehicle(obj, rules))
                    || (style1_flying_only
                        && !obj.engineer
                        && !crate::sim::ai_doctrine::is_flying_unit(obj))
            })
        }) {
            next = None;
        }
        if let Some(house) = houses.get_mut(&owner) {
            house.ai_unit_choices_mut().set(kind, next.unwrap_or(-1));
        }
        return;
    }
    let next = commander_choice(
        entities,
        interner,
        type_tech_levels,
        production,
        session,
        debug_tools,
        rng,
        houses,
        triggers,
        ext_modules,
        rules,
        owner,
        kind,
        Some(refused),
    )
    .filter(|&idx| {
        !campaign_quant_econ
            || rules
                .type_array_at(kind.category(), idx)
                .is_none_or(|obj| !is_mining_unit(rules, obj))
    });
    if let Some(house) = houses.get_mut(&owner) {
        house.ai_unit_choices_mut().set(kind, next.unwrap_or(-1));
    }
}

/// Pick a doctrine-weighted unit index from `(type_index, score)` pairs.
/// Draws deterministically among the top 3 candidates within 85% of the highest
/// score so armies strongly obey the preset while keeping tactical variety.
pub(crate) fn pick_best_doctrine_unit_index(
    scored: &[(i32, u32)],
    mut draw: impl FnMut(i32, i32) -> i32,
) -> Option<i32> {
    if scored.is_empty() {
        return None;
    }
    let mut ranked: Vec<(i32, u32)> = scored.to_vec();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top_score = ranked[0].1;
    let floor = top_score.saturating_mul(85) / 100;
    let shortlist: Vec<i32> = ranked
        .into_iter()
        .take(3)
        .filter(|&(_, s)| s >= floor)
        .map(|(idx, _)| idx)
        .collect();
    if shortlist.len() <= 1 {
        return shortlist.first().copied();
    }
    let slot = draw(0, shortlist.len() as i32 - 1);
    shortlist.get(usize::try_from(slot).ok()?).copied()
}

/// Doctrine-weighted selection strictly bounded to team-needed [`Candidate`]s.
///
/// Restores the vanilla RA2/YR production brake: when no active team needs a
/// unit of `kind` (`candidates.is_empty()`), this returns `None` so factories
/// pause cleanly instead of spamming units nonstop and clogging base exits.
/// When multiple team-needed candidates compete, the house's assigned
/// [`crate::sim::ai_doctrine::AiDoctrinePreset`] steers which needed unit gets
/// built first.
#[allow(
    clippy::too_many_arguments,
    reason = "matches the chooser's explicit simulation inputs"
)]
fn doctrine_choice_from_candidates(
    candidates: &[Candidate],
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    kind: UnitChoiceKind,
    preset: &crate::sim::ai_doctrine::AiDoctrinePreset,
) -> Option<i32> {
    if candidates.is_empty() {
        return None;
    }
    let doctrine_state = debug_tools.ai_doctrine();
    let profile = doctrine_state.script_for_house(houses, owner);
    let category = kind.category();

    let air_beacon_active = doctrine_state
        .beacons_of_kind(crate::sim::ai_doctrine::AiBeaconKind::AirSuperiority)
        .next()
        .is_some();

    let mut scored: Vec<(i32, u32)> = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let Some(obj) = rules.type_array_at(category, candidate.index) else {
            continue;
        };
        if obj.spawned
            || obj.missile_spawn
            || is_spawner_child_type(rules, &obj.id)
            || (obj.passengers > 0 && obj.weapon_list.iter().all(Option::is_none))
        {
            continue;
        }
        let mut score =
            crate::sim::ai_doctrine::score_unit_for_doctrine(preset, profile, obj, rules);
        let need_bonus = u32::try_from(candidate.need.clamp(1, 8)).unwrap_or(1) * 15;
        score = score.saturating_add(need_bonus);
        if air_beacon_active {
            let is_aa_or_fighter = obj.fighter
                || obj
                    .primary()
                    .and_then(|w| rules.weapon(w))
                    .and_then(|w| rules.weapon_projectile(w))
                    .is_some_and(|p| p.aa)
                || obj
                    .weapon_at(1)
                    .and_then(|w| rules.weapon(w))
                    .and_then(|w| rules.weapon_projectile(w))
                    .is_some_and(|p| p.aa);
            if is_aa_or_fighter {
                score = score.saturating_add(80);
            }
        }
        scored.push((candidate.index, score));
    }

    pick_best_doctrine_unit_index(&scored, |low, high| {
        rng.next_range_i32_inclusive(low, high)
    })
}

/// Per-house live combat unit soft cap for dynamic AI houses so 3+ AIs at high
/// production speed never flood narrow campaign chokepoints into a pathfinding storm.
#[allow(dead_code)]
pub(crate) const fn dynamic_ai_combat_unit_soft_cap(
    speed: crate::sim::ai_doctrine::AiProdSpeed,
) -> usize {
    speed.per_house_combat_cap()
}

/// Whether `obj` is a mining unit: a harvester (`Harvester=yes`), a resource gatherer
/// (`ResourceGatherer=yes`), or a mobile refinery (`DeploysInto=` a non-ConYard refinery).
pub(crate) fn is_mining_unit(
    rules: &RuleSet,
    obj: &crate::rules::object_type::ObjectType,
) -> bool {
    obj.harvester
        || obj.resource_gatherer
        || obj
            .deploys_into
            .as_deref()
            .and_then(|name| rules.object_in_category(ObjectCategory::Building, name))
            .is_some_and(|b| {
                !b.construction_yard && crate::sim::commander_bridge::is_refinery(rules, b)
            })
}

/// Whether `obj` deploys into a Construction Yard (genuine MCV, excluding mobile refineries).
fn is_con_yard_mcv(rules: &RuleSet, obj: &crate::rules::object_type::ObjectType) -> bool {
    obj.deploys_into
        .as_deref()
        .and_then(|name| rules.object_in_category(ObjectCategory::Building, name))
        .is_some_and(|b| b.construction_yard)
}

/// Whether `obj` deploys into a Construction Yard or Refinery (MCV / Slave Miner)
/// rather than being an armed deployable combat vehicle (e.g. mobile factory / sensor vehicles).
fn is_mcv_or_miner(rules: &RuleSet, obj: &crate::rules::object_type::ObjectType) -> bool {
    obj.deploys_into
        .as_deref()
        .and_then(|name| rules.object_in_category(ObjectCategory::Building, name))
        .is_some_and(|b| b.construction_yard || crate::sim::commander_bridge::is_refinery(rules, b))
}

/// Whether `owner` currently owns at least one live, non-limbo land War Factory.
fn house_has_war_factory(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    owner: InternedId,
) -> bool {
    entities
        .owned_ids(owner, EntityCategory::Structure)
        .iter()
        .filter_map(|&id| entities.get(id))
        .any(|entity| {
            entity.lifecycle.object_alive()
                && !entity.lifecycle.in_limbo()
                && !entity.death.is_dying()
                && interner.object_type(entity.type_ref(), rules).is_some_and(|ty| {
                    ty.factory_type() == Some(crate::rules::object_type::FactoryType::UnitType)
                        && !ty.naval
                })
        })
}

/// Maximum modest ground combat/AA infantry screen trained by Style 1 ("全装甲·兵营只出飞行兵")
/// when the house currently has NO buildable flying infantry unlocked.
const STYLE1_FALLBACK_GROUND_INFANTRY_CAP: usize = 8;

/// Whether `obj` must be rejected during strict-queue pre-tech T1/T2 fallback so a
/// lightweight early defense screen never leaks high-cost / `BuildLimit=1` epic units
/// or periodic-spawn-only units.
fn is_rejected_by_strict_pre_tech_fallback(
    preset: &crate::sim::ai_doctrine::AiDoctrinePreset,
    obj: &crate::rules::object_type::ObjectType,
    live_tl: i32,
) -> bool {
    let is_periodic_spawn_only = preset
        .ext
        .building_periodic_spawns
        .iter()
        .flat_map(|s| s.composition.iter())
        .any(|(tid, _)| tid.eq_ignore_ascii_case(&obj.id))
        && !preset.ext.explicitly_queues_unit(&obj.id);
    live_tl > 6
        || obj.cost >= 1500
        || obj.build_limit.wrapping_abs() == 1
        || is_periodic_spawn_only
}

/// Whether `type_id` is referenced as a `Spawns=` child drone/rocket/hornet by any object in `rules`.
pub(crate) fn is_spawner_child_type(rules: &RuleSet, type_id: &str) -> bool {
    crate::sim::commander_bridge::is_spawner_child_type(rules, type_id)
}

/// Whether `obj` carries at least one `Projectile.AA=yes` weapon (or spawns AA children).
pub(crate) fn unit_has_aa_projectile(
    obj: &crate::rules::object_type::ObjectType,
    rules: &RuleSet,
) -> bool {
    if obj
        .weapon_list
        .iter()
        .flatten()
        .filter_map(|id| rules.weapon(id))
        .filter_map(|wp| rules.weapon_projectile(wp))
        .any(|p| p.aa)
    {
        return true;
    }
    obj.spawns
        .as_deref()
        .and_then(|cid| rules.object(cid))
        .is_some_and(|child| {
            child
                .weapon_list
                .iter()
                .flatten()
                .filter_map(|id| rules.weapon(id))
                .filter_map(|wp| rules.weapon_projectile(wp))
                .any(|p| p.aa)
        })
}

/// Whether `obj` is a `DrainWeapon=yes` harassment flier (e.g. `DISK`) that must be capped
/// in small numbers instead of flooding the War Factory.
fn is_drain_harassment_vehicle(
    obj: &crate::rules::object_type::ObjectType,
    rules: &RuleSet,
) -> bool {
    obj.category == ObjectCategory::Vehicle
        && obj
            .weapon_list
            .iter()
            .flatten()
            .filter_map(|id| rules.weapon(id))
            .any(|wp| wp.drain_weapon)
}

fn queue_for_kind(
    preset: &crate::sim::ai_doctrine::AiDoctrinePreset,
    kind: UnitChoiceKind,
) -> &'static [crate::sim::ai_doctrine::AiRatioItem] {
    match kind {
        UnitChoiceKind::Infantry => preset.ext.infantry_queue,
        UnitChoiceKind::Unit => preset.ext.vehicle_queue,
        UnitChoiceKind::Aircraft => preset.ext.aircraft_queue,
        UnitChoiceKind::NavalUnit => preset.ext.naval_queue,
    }
}

fn unit_admitted_by_preset_tech_and_owner(
    obj: &crate::rules::object_type::ObjectType,
    live_tl: i32,
    house: &crate::sim::house_state::HouseState,
    country_name: &str,
    country_bit: u32,
    rules: &RuleSet,
    preset: Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset>,
) -> bool {
    let cap_bypass =
        crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(preset, rules, obj);
    if cap_bypass {
        return true;
    }
    if live_tl < 0 || live_tl > house.tech_level() {
        return false;
    }
    if preset.is_some_and(|p| p.ext.cross_subfaction) {
        crate::sim::ai_buildable::side_cross_subfaction_admits(
            obj,
            country_name,
            house.side_index(),
            rules,
        )
    } else {
        crate::sim::ai_buildable::owner_allows(obj, country_bit, rules)
    }
}

/// Deterministic exact-ratio deficit scheduler over `infantry_queue`, `vehicle_queue`,
/// `aircraft_queue`, or `naval_queue`:
/// - Filters to entries currently buildable (`buildable_by_player` + `player_factory_for_new_order`,
///   which already enforce `unit_caps`, `BuildLimit` / `bypass_build_limit_types`, `AirportBound`
///   docks, `cross_subfaction`, and `bypass_campaign_tech_cap`);
/// - Prioritizes any buildable `BuildLimit == 1` (or `unit_cap == 1`) hero/unique entry whose
///   live + queued count is `0`;
/// - Otherwise selects the buildable entry minimizing `live_plus_queued_count / item.weight`
///   via exact integer cross-multiplication (tie-breaking by queue order).
#[allow(clippy::too_many_arguments)]
fn pick_exact_ratio_unit_from_queue(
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
    kind: UnitChoiceKind,
    preset: &'static crate::sim::ai_doctrine::AiDoctrinePreset,
    excluded_idx: Option<i32>,
) -> Option<i32> {
    let queue = queue_for_kind(preset, kind);
    if queue.is_empty() {
        return None;
    }
    let category = kind.category();
    let campaign_quant_econ =
        crate::sim::cheats::trainer_uses_campaign_quantitative_economy(debug_tools, session, owner);
    let tier_idx = crate::sim::ai_base_defense::dynamic_ai_tier_idx(debug_tools);
    let owns_t3_lab = houses.get(&owner).is_some_and(|h| {
        crate::sim::ai_base_defense::dynamic_ai_house_owns_active_t3_tech_lab(
            entities, interner, rules, h,
        )
    });
    let mut best: Option<(bool, i32, u16, usize, i32)> = None;
    for (q_idx, item) in queue.iter().enumerate() {
        if item.weight == 0 || item.type_id.trim().is_empty() {
            continue;
        }
        let Some(idx) = rules.type_array_index(category, item.type_id) else {
            continue;
        };
        if excluded_idx == Some(idx) {
            continue;
        }
        let Some(obj) = rules.type_array_at(category, idx) else {
            continue;
        };
        if campaign_quant_econ && is_mining_unit(rules, obj) {
            continue;
        }
        if owns_t3_lab && preset.ext.is_pre_t3_only_unit(&obj.id) {
            continue;
        }
        if category == ObjectCategory::Vehicle && obj.naval != (kind == UnitChoiceKind::NavalUnit) {
            continue;
        }
        if !crate::sim::production::buildable_by_player(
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
        ) {
            continue;
        }
        if crate::sim::production::player_factory_for_new_order(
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
        .is_none()
        {
            continue;
        }
        let count = crate::sim::ai_base_defense::dynamic_ai_live_and_queued_count(
            interner,
            production,
            houses,
            rules,
            owner,
            Some(preset),
            obj,
        )
        .max(0);
        let unit_cap = preset.ext.effective_unit_cap(&obj.id, tier_idx);
        if let Some(max_alive) = unit_cap
            && count >= i32::from(max_alive)
        {
            continue;
        }
        let bypass_bl = preset.ext.bypasses_build_limit(&obj.id);
        let eff_bl = crate::sim::cheats::trainer_effective_build_limit(
            session,
            debug_tools,
            houses,
            rules,
            owner,
            obj,
        );
        let is_unique_zero = count == 0
            && (unit_cap == Some(1) || (!bypass_bl && eff_bl.wrapping_abs() == 1));
        let beats_current = match best {
            None => true,
            Some((best_unique, best_cnt, best_w, best_q_idx, _)) => {
                if is_unique_zero != best_unique {
                    is_unique_zero
                } else {
                    let lhs = (count as u128) * u128::from(best_w);
                    let rhs = (best_cnt as u128) * u128::from(item.weight);
                    lhs < rhs || (lhs == rhs && q_idx < best_q_idx)
                }
            }
        };
        if beats_current {
            best = Some((is_unique_zero, count, item.weight, q_idx, idx));
        }
    }
    best.map(|(_, _, _, _, idx)| idx)
}

/// Unified filter excluding non-combat transports (`Passengers > 0` with unarmed/0-DPS weapons
/// such as `LCRF`, `SAPC`, or unarmed air/hover transports), 0-DPS undeployed support trucks,
/// `Spawned=yes` / `Spawns=` child drones, `AILOCK`-gated types, `TechLevel > 10` or `< 0`,
/// `BuildLimit == 0`, dummy spawners/decoys (`Cost <= 1` or `Strength <= 10` or `!Selectable`),
/// and `[tuning].non_combat_aircraft` from combat AI production.
pub(crate) fn is_excluded_non_combat_unit_choice(
    obj: &crate::rules::object_type::ObjectType,
    live_tl: i32,
    rules: &RuleSet,
) -> bool {
    is_excluded_non_combat_unit_choice_for_preset(obj, live_tl, rules, None)
}

pub(crate) fn is_excluded_non_combat_unit_choice_for_preset(
    obj: &crate::rules::object_type::ObjectType,
    live_tl: i32,
    rules: &RuleSet,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
) -> bool {
    if preset.is_some_and(|p| p.ext.explicitly_queues_unit(&obj.id)) {
        return false;
    }
    if obj.spawned || obj.missile_spawn || is_spawner_child_type(rules, &obj.id) {
        return true;
    }
    let manifest_entry = rules.base_tech_manifest().get(&obj.id);
    if manifest_entry.is_some_and(|e| e.has_ai_lock || e.tech_level > 10) {
        return true;
    }
    if live_tl < 0 || live_tl > 10 || obj.tech_level > 10 {
        return true;
    }
    if obj.build_limit == 0 || obj.cost <= 1 || obj.strength <= 10 || !obj.selectable || obj.insignificant {
        return true;
    }
    if obj.category == ObjectCategory::Aircraft
        && crate::sim::ai_doctrine::is_tuned_non_combat_aircraft(rules, &obj.id)
    {
        return true;
    }
    let dps = crate::sim::ai_doctrine::vehicle_effective_combat_dps(obj, rules);
    // Unarmed / near-0-DPS `Passengers > 0` transports (e.g. `LCRF`, `SAPC`, unarmed air/ground APCs).
    if obj.passengers > 0 && dps < 2.5 {
        return true;
    }
    // 0-DPS non-harvester / non-MCV vehicles & aircraft (e.g. `MGG`, unarmed mobile sensors/support planes).
    if matches!(obj.category, ObjectCategory::Vehicle | ObjectCategory::Aircraft)
        && !obj.harvester
        && !obj.resource_gatherer
        && !is_mcv_or_miner(rules, obj)
        && dps <= 0.01
    {
        return true;
    }
    false
}

/// Style 1 ("全装甲·兵营只出飞行兵") restricts Barracks to flying infantry only while
/// not in `LastStand` and at least one land War Factory is standing.
fn style1_locks_barracks_to_flying(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    owner: InternedId,
    kind: UnitChoiceKind,
    preset: &crate::sim::ai_doctrine::AiDoctrinePreset,
    last_stand: bool,
) -> bool {
    !last_stand
        && kind == UnitChoiceKind::Infantry
        && preset.style == crate::sim::ai_doctrine::AiTacticalStyle::ArmorPlusFlyingInfantry
        && house_has_war_factory(entities, interner, rules, owner)
}

/// Extended Style 1 Barracks gate: when the house currently has NO buildable flying infantry,
/// allow Barracks to train basic ground combat/AA infantry up to a modest screen cap (`<= 8`)
/// instead of producing 0 infantry.
#[allow(clippy::too_many_arguments)]
fn style1_locks_barracks_to_flying_with_fallback(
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
    kind: UnitChoiceKind,
    preset: &crate::sim::ai_doctrine::AiDoctrinePreset,
    last_stand: bool,
) -> bool {
    if !style1_locks_barracks_to_flying(entities, interner, rules, owner, kind, preset, last_stand)
    {
        return false;
    }
    let Some(house) = houses.get(&owner) else {
        return true;
    };
    let country_name = interner.resolve(house.house_type_id());
    let country_bit = rules.country_owner_mask(country_name);
    let inf_count = rules.type_array_ids(ObjectCategory::Infantry).len();
    let mut has_buildable_flying_inf = false;
    let mut has_buildable_ground_inf = false;
    for raw_idx in 0..inf_count {
        let Some(obj) = rules.type_array_at(ObjectCategory::Infantry, raw_idx as i32) else {
            continue;
        };
        let live_tl = type_tech_levels.get(obj);
        let explicitly_queued = preset.ext.explicitly_queues_unit(&obj.id);
        let owner_ok = if preset.ext.cross_subfaction {
            crate::sim::ai_buildable::side_cross_subfaction_admits(
                obj,
                country_name,
                house.side_index(),
                rules,
            )
        } else {
            crate::sim::ai_buildable::owner_allows(obj, country_bit, rules)
        };
        if obj.engineer
            || obj.agent
            || obj.infiltrate
            || (!explicitly_queued && obj.detect_disguise && obj.cost <= 300)
            || is_excluded_non_combat_unit_choice_for_preset(obj, live_tl, rules, Some(preset))
            || (!explicitly_queued && (live_tl > house.tech_level() || !owner_ok))
            || (!explicitly_queued
                && obj.weapon_list.iter().all(Option::is_none)
                && obj.spawns.is_none())
        {
            continue;
        }
        if !crate::sim::production::buildable_by_player(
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
        ) || crate::sim::production::player_factory_for_new_order(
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
        .is_none()
        {
            continue;
        }
        if crate::sim::ai_doctrine::is_flying_unit(obj) {
            has_buildable_flying_inf = true;
            break;
        } else {
            has_buildable_ground_inf = true;
        }
    }
    if has_buildable_flying_inf || !has_buildable_ground_inf {
        return true;
    }
    let live_ground_inf = entities
        .owned_ids(owner, EntityCategory::Infantry)
        .iter()
        .filter_map(|&id| entities.get(id))
        .filter(|e| e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying())
        .filter(|e| {
            interner.object_type(e.type_ref(), rules).is_some_and(|o| {
                !o.engineer
                    && !o.agent
                    && !o.infiltrate
                    && !(o.detect_disguise && o.cost <= 300)
                    && !crate::sim::ai_doctrine::is_flying_unit(o)
            })
        })
        .count();
    live_ground_inf >= STYLE1_FALLBACK_GROUND_INFANTRY_CAP
}

/// Evaluate per-house live combat unit count (plus live naval ship count) and whether the
/// optional per-house anti-lag unit cap currently halts production for `owner`.
///
/// There is NO shared global cap across dynamic AI houses: by default (`enforce_unit_cap == false`),
/// dynamic AIs produce without artificial unit caps so summoning many AIs never starves any house.
/// When the player enables `enforce_unit_cap` (or sets an explicit per-house cap in
/// `house_unit_caps`), each house independently enforces only its own cap.
///
/// Returns `(house_live_combat, house_live_naval, pacing_reference_cap, production_capped)`.
fn dynamic_ai_combat_budget_state(
    entities: &EntityStore,
    interner: &StringInterner,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
) -> (usize, usize, usize, bool) {
    let doctrine = debug_tools.ai_doctrine();
    let pacing_cap = doctrine.prod_speed.per_house_combat_cap();
    let optional_cap = doctrine.effective_unit_cap_for_house(houses, owner);
    let mut house_live = 0usize;
    let mut house_naval = 0usize;
    for cat in [
        EntityCategory::Unit,
        EntityCategory::Infantry,
        EntityCategory::Aircraft,
    ] {
        for &eid in entities.owned_ids(owner, cat) {
            let Some(e) = entities.get(eid) else {
                continue;
            };
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            let Some(obj) = interner.object_type(e.type_ref(), rules) else {
                continue;
            };
            if obj.spawned
                || obj.missile_spawn
                || is_spawner_child_type(rules, &obj.id)
                || obj.harvester
                || obj.resource_gatherer
                || obj.hunter_seeker
                || !obj.selectable
                || is_mcv_or_miner(rules, obj)
            {
                continue;
            }
            house_live += 1;
            if cat == EntityCategory::Unit && obj.naval {
                house_naval += 1;
            }
        }
    }
    let production_capped = optional_cap.is_some_and(|cap| house_live >= cap);
    (house_live, house_naval, pacing_cap, production_capped)
}

/// Whether a `strict_queues = true` preset whose explicit queue currently returned `None`
/// may fall back to a small T1 defense garrison while climbing tech (never for Air Force
/// Generals, Aircraft channels, all-airborne queues, once any weighted queued unit is unlocked,
/// or once the early garrison cap is reached — preventing T1 spam from filling the per-house
/// unit cap and starving War Factory / Airfield / Shipyard channels).
#[allow(clippy::too_many_arguments)]
fn strict_queue_allows_pre_tech_fallback(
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
    kind: UnitChoiceKind,
    preset: &'static crate::sim::ai_doctrine::AiDoctrinePreset,
    live_combat: usize,
    effective_cap: usize,
) -> bool {
    if kind == UnitChoiceKind::Aircraft
        || preset.style == crate::sim::ai_doctrine::AiTacticalStyle::MassAirAndFlyingArmor
    {
        return false;
    }
    // Cap pre-tech T1 fallback to a small early defense garrison (<= 6 infantry / <= 4 vehicles,
    // and <= 25% of the per-house cap) so T1 cannon fodder never saturates `effective_cap`.
    let channel_cap = if kind == UnitChoiceKind::Infantry { 6 } else { 4 };
    if live_combat >= (effective_cap / 4).max(6) {
        return false;
    }
    let entity_cat = EntityCategory::from(kind.category());
    let live_in_channel = entities
        .owned_ids(owner, entity_cat)
        .iter()
        .filter_map(|&id| entities.get(id))
        .filter(|e| {
            e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
                && !e.death.is_dying()
                && interner.object_type(e.type_ref(), rules).is_some_and(|o| {
                    !o.harvester
                        && !o.resource_gatherer
                        && !o.spawned
                        && !o.missile_spawn
                        && o.deploys_into.is_none()
                        && (kind != UnitChoiceKind::NavalUnit || o.naval)
                        && (kind != UnitChoiceKind::Unit || !o.naval)
                })
        })
        .count();
    if live_in_channel >= channel_cap {
        return false;
    }
    let category = kind.category();
    let q_items = queue_for_kind(preset, kind);
    let mut resolved_any = false;
    let mut all_resolved_airborne = true;
    for item in q_items.iter().filter(|i| i.weight > 0) {
        if let Some(obj) = rules.object_in_category(category, item.type_id) {
            resolved_any = true;
            if obj.category != ObjectCategory::Aircraft
                && !crate::sim::ai_doctrine::is_flying_unit(obj)
            {
                all_resolved_airborne = false;
            }
            if crate::sim::production::buildable_by_player(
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
            ) {
                return false;
            }
        }
    }
    resolved_any && !all_resolved_airborne
}

/// Dynamic AI doctrine-driven unit chooser that combines team-needed candidates
/// with the house's real currently-buildable roster (T1 -> T2 -> T3), applies a
/// live-army diversity damper so AI never spams 100% of a single unit type,
/// and smoothly upgrades into T2/T3 units as soon as prerequisites are standing.
#[allow(
    clippy::too_many_arguments,
    reason = "matches the chooser's explicit simulation inputs"
)]
fn dynamic_ai_doctrine_choice(
    team_candidates: &[Candidate],
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    kind: UnitChoiceKind,
    preset: &'static crate::sim::ai_doctrine::AiDoctrinePreset,
    live_combat: usize,
    effective_cap: usize,
    last_stand: bool,
) -> Option<i32> {
    use crate::sim::ai_doctrine::{AiBeaconKind, AiScriptProfile, AiTechTempo};

    let type_tech_levels = debug_tools.dynamic_ai_type_tech_levels(type_tech_levels, owner);
    let house = houses.get(&owner)?;
    let mut strict_pre_tech_fallback = false;
    if !queue_for_kind(preset, kind).is_empty() {
        let queued_pick = pick_exact_ratio_unit_from_queue(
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
            kind,
            preset,
            None,
        );
        if queued_pick.is_some() {
            return queued_pick;
        }
        if preset.ext.strict_queues {
            if !strict_queue_allows_pre_tech_fallback(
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
                kind,
                preset,
                live_combat,
                effective_cap,
            ) {
                return None;
            }
            strict_pre_tech_fallback = true;
        }
    }
    let doctrine_state = debug_tools.ai_doctrine();
    let profile = doctrine_state.script_for_house(houses, owner);
    let category = kind.category();
    let entity_cat = EntityCategory::from(category);
    let style1_flying_only = style1_locks_barracks_to_flying_with_fallback(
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
        kind,
        preset,
        last_stand,
    );
    // On cross-water maps (`land_reach == Some(false)`), cap pure land-bound units at
    // half the per-house budget so stranded tanks/infantry never starve Naval/Air channels.
    let cap_stranded_land = matches!(kind, UnitChoiceKind::Unit | UnitChoiceKind::Infantry)
        && house
            .vera_commander()
            .is_some_and(|c| c.army.land_reach == Some(false))
        && live_combat >= (effective_cap / 2).max(8);

    // Count existing live units of each type owned by this house for diversity damping,
    // auxiliary/support vehicle capping, combined-arms AA ratio (`< 22%`), enemy air threat,
    // and ground-MBT vs flying-armor balance.
    let mut existing_counts: std::collections::HashMap<i32, u32> = std::collections::HashMap::new();
    let mut dog_count: u32 = 0;
    let mut support_vehicle_count: u32 = 0;
    let mut combat_vehicle_count: u32 = 0;
    let mut live_ground_armor_count: u32 = 0;
    let mut live_flying_vehicle_count: u32 = 0;
    let mut own_total_combat_units: usize = 0;
    let mut own_aa_combat_units: usize = 0;
    let mut own_airport_bound_aircraft: i32 = 0;
    let mut enemy_fields_air_or_jumpjet = false;
    let enemy_id_opt = house.enemy_house();
    'air_probe: for &eo in houses.order() {
        if eo == owner {
            continue;
        }
        if crate::sim::cheats::trainer_houses_are_dynamic_allies(debug_tools, owner, eo) {
            continue;
        }
        if crate::sim::cheats::house_is_effective_passive(houses, interner, rules, eo) {
            continue;
        }
        if enemy_id_opt != Some(eo)
            && !houses
                .get(&eo)
                .is_some_and(|eh| eh.side_index() >= 0 && !eh.is_defeated())
        {
            continue;
        }
        for cat in [
            EntityCategory::Aircraft,
            EntityCategory::Unit,
            EntityCategory::Infantry,
        ] {
            for &eid in entities.owned_ids(eo, cat) {
                let Some(e) = entities.get(eid) else {
                    continue;
                };
                if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                    continue;
                }
                if let Some(eobj) = interner.object_type(e.type_ref(), rules)
                    && (cat == EntityCategory::Aircraft
                        || crate::sim::ai_doctrine::is_flying_unit(eobj))
                    && !eobj.spawned
                    && !eobj.insignificant
                {
                    enemy_fields_air_or_jumpjet = true;
                    break 'air_probe;
                }
            }
        }
    }
    for cat in [
        EntityCategory::Infantry,
        EntityCategory::Unit,
        EntityCategory::Aircraft,
    ] {
        for &eid in entities.owned_ids(owner, cat) {
            let Some(e) = entities.get(eid) else {
                continue;
            };
            if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                continue;
            }
            if let Some(o) = interner.object_type(e.type_ref(), rules)
                && !o.harvester
                && !o.resource_gatherer
                && !is_mcv_or_miner(rules, o)
                && !o.spawned
            {
                own_total_combat_units += 1;
                if unit_has_aa_projectile(o, rules) {
                    own_aa_combat_units += 1;
                }
                if cat == EntityCategory::Aircraft && o.airport_bound {
                    own_airport_bound_aircraft = own_airport_bound_aircraft.saturating_add(1);
                }
            }
            if cat != entity_cat {
                continue;
            }
            if let Some(idx) = interner.type_array_index(e.type_ref(), category, rules) {
                *existing_counts.entry(idx).or_insert(0) += 1;
                if let Some(o) = rules.type_array_at(category, idx) {
                    if category == ObjectCategory::Infantry && o.detect_disguise && o.cost <= 300 {
                        dog_count = dog_count.saturating_add(1);
                    } else if category == ObjectCategory::Vehicle
                        && !o.naval
                        && !o.harvester
                        && !o.resource_gatherer
                        && !is_mcv_or_miner(rules, o)
                    {
                        if crate::sim::ai_doctrine::is_auxiliary_support_vehicle(o, rules) {
                            support_vehicle_count = support_vehicle_count.saturating_add(1);
                        } else {
                            combat_vehicle_count = combat_vehicle_count.saturating_add(1);
                            if crate::sim::ai_doctrine::is_flying_unit(o) {
                                live_flying_vehicle_count =
                                    live_flying_vehicle_count.saturating_add(1);
                            } else {
                                live_ground_armor_count = live_ground_armor_count.saturating_add(1);
                            }
                        }
                    }
                }
            }
        }
    }
    let needs_aa_boost = (own_total_combat_units >= 3
        && own_aa_combat_units * 100 < own_total_combat_units * 22)
        || (enemy_fields_air_or_jumpjet
            && (own_aa_combat_units == 0
                || own_aa_combat_units * 100 < own_total_combat_units.max(1) * 32));
    let airfields_full_or_absent = house.tracking().airport_docks() <= own_airport_bound_aircraft;
    let naval_allowed = house.ai_production().naval_allowed();
    // Proportional auxiliary/support vehicle cap: never build a 0/low-DPS support vehicle
    // before owning at least 2 real Main Battle/combat vehicles, and cap live support
    // vehicles at `<= 1..3` (~15% of ground combat vehicles).
    let support_vehicle_cap: u32 = if combat_vehicle_count < 2 {
        0
    } else {
        (combat_vehicle_count / 6 + 1).min(3)
    };

    // Map team-requested need bonus per type index.
    let mut team_need: std::collections::HashMap<i32, i32> = std::collections::HashMap::new();
    for c in team_candidates {
        *team_need.entry(c.index).or_insert(0) += c.need.clamp(1, 8);
    }

    let air_beacon_active = doctrine_state
        .beacons_of_kind(AiBeaconKind::AirSuperiority)
        .next()
        .is_some();

    // Gather all real buildable combat units of `kind` for this house (strictly respecting
    // subfaction `Owner=` via `country_owner_mask` for `ParentCountry=`, `RequiredHouses=`,
    // `ForbiddenHouses=`, `BuildLimit=`, runtime `type_tech_levels`, and live prerequisites).
    let country_name = interner.resolve(house.house_type_id());
    let country_bit = rules.country_owner_mask(country_name);
    let money = crate::sim::credit_income::available_money(houses, owner);
    let type_count = rules.type_array_ids(category).len();
    let tier_idx = crate::sim::ai_base_defense::dynamic_ai_tier_idx(debug_tools);
    let campaign_quant_econ =
        crate::sim::cheats::trainer_uses_campaign_quantitative_economy(debug_tools, session, owner);
    let owns_t3_lab = crate::sim::ai_base_defense::dynamic_ai_house_owns_active_t3_tech_lab(
        entities, interner, rules, house,
    );
    let mut buildable_indices: Vec<(i32, &crate::rules::object_type::ObjectType)> = Vec::new();
    let mut highest_buildable_tl: i32 = 0;

    for raw_idx in 0..type_count {
        let idx = raw_idx as i32;
        let Some(obj) = rules.type_array_at(category, idx) else {
            continue;
        };
        if campaign_quant_econ && is_mining_unit(rules, obj) {
            continue;
        }
        if owns_t3_lab && preset.ext.is_pre_t3_only_unit(&obj.id) {
            continue;
        }
        let live_tl = type_tech_levels.get(obj);
        if strict_pre_tech_fallback
            && is_rejected_by_strict_pre_tech_fallback(preset, obj, live_tl)
        {
            continue;
        }
        let explicitly_queued = preset.ext.explicitly_queues_unit(&obj.id);
        if is_excluded_non_combat_unit_choice_for_preset(obj, live_tl, rules, Some(preset)) {
            continue;
        }
        if !unit_admitted_by_preset_tech_and_owner(
            obj,
            live_tl,
            house,
            country_name,
            country_bit,
            rules,
            Some(preset),
        ) {
            continue;
        }
        if let Some(max_alive) = preset.ext.effective_unit_cap(&obj.id, tier_idx)
            && crate::sim::ai_base_defense::dynamic_ai_live_and_queued_count(
                interner,
                production,
                houses,
                rules,
                owner,
                Some(preset),
                obj,
            ) >= i32::from(max_alive)
        {
            continue;
        }
        // Skip non-combat utility types (harvesters, MCVs/mobile refineries, engineers, spies/agents).
        if campaign_quant_econ && is_mining_unit(rules, obj) {
            continue;
        }
        if !explicitly_queued
            && (obj.harvester
                || obj.resource_gatherer
                || is_mcv_or_miner(rules, obj)
                || obj.engineer
                || obj.agent
                || obj.infiltrate)
        {
            continue;
        }
        // Respect naval channel split.
        if category == ObjectCategory::Vehicle && obj.naval != (kind == UnitChoiceKind::NavalUnit) {
            continue;
        }
        // Must have at least one weapon (or spawn weapons like carriers/drones), unless explicitly queued.
        if !explicitly_queued && obj.weapon_list.iter().all(Option::is_none) && obj.spawns.is_none()
        {
            continue;
        }
        // Style 1 ("全装甲·兵营只出飞行兵"): Barracks strictly builds ONLY flying infantry
        // while a War Factory stands and we are not in LastStand (unless explicitly queued).
        if !explicitly_queued
            && style1_flying_only
            && !crate::sim::ai_doctrine::is_flying_unit(obj)
        {
            continue;
        }
        // Cross-water guardrail: avoid filling the entire cap with stranded land units.
        if !explicitly_queued
            && cap_stranded_land
            && !crate::sim::ai_doctrine::is_flying_unit(obj)
            && !crate::sim::ai_doctrine::is_amphibious_unit(obj)
        {
            continue;
        }
        // Hard cap scout dogs at <= 2 per house so barracks never flood dogs.
        if !explicitly_queued
            && category == ObjectCategory::Infantry
            && obj.detect_disguise
            && obj.cost <= 300
            && dog_count >= 2
        {
            continue;
        }
        // Must pass BOTH strict player-grade qualification (`Owner=`, `RequiredHouses=`,
        // `ForbiddenHouses=`, `AILock`, `owns_prerequisites`, `TechLevel >= 0`) AND live
        // factory + strict `BuildLimit=` + `AirportBound` dock check!
        if !crate::sim::production::buildable_by_player(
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
        ) {
            continue;
        }
        let can_order = crate::sim::production::player_factory_for_new_order(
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
        .is_some();
        if !can_order {
            continue;
        }
        let cost = cost_of(interner, houses, owner, obj, rules).max(0);
        if cost > money.saturating_add(1_500) {
            continue;
        }
        highest_buildable_tl = highest_buildable_tl.max(live_tl);
        buildable_indices.push((idx, obj));
    }

    // Main-Battle vs Support Vehicle split: when the house already holds its proportional
    // quota of 0/low-DPS auxiliary vehicles (or has fewer than 2 real combat vehicles),
    // strictly filter out auxiliary vehicles BEFORE Burst1000 T1-fodder pruning so a capped
    // higher-tier auxiliary vehicle can never cause Burst1000 to discard the only buildable tank!
    if category == ObjectCategory::Vehicle
        && kind == UnitChoiceKind::Unit
        && support_vehicle_count >= support_vehicle_cap
    {
        buildable_indices.retain(|(_, o)| {
            preset.ext.explicitly_queues_unit(&o.id)
                || !crate::sim::ai_doctrine::is_auxiliary_support_vehicle(o, rules)
        });
    }

    // `AiProdSpeed::Burst1000` (`11x Bug级`): skip cheap unqueued T1 cannon-fodder
    // (`TechLevel <= 2 && Cost <= 600`) whenever any higher-tier or explicitly queued unit is buildable!
    if doctrine_state.prod_speed == crate::sim::ai_doctrine::AiProdSpeed::Burst1000 {
        let is_t1_fodder = |o: &crate::rules::object_type::ObjectType| -> bool {
            !preset.ext.explicitly_queues_unit(&o.id)
                && type_tech_levels.get(o) <= 2
                && o.cost <= 600
        };
        if buildable_indices.iter().any(|(_, o)| !is_t1_fodder(o)) {
            buildable_indices.retain(|(_, o)| !is_t1_fodder(o));
        }
    }
    // Cap `DrainWeapon=yes` harassment fliers (`DISK`) at <= 3 live per house whenever
    // main-line combat vehicles are also buildable so AI never mono-spams Floating Discs.
    if category == ObjectCategory::Vehicle && kind == UnitChoiceKind::Unit {
        let has_non_drain_alt = buildable_indices
            .iter()
            .any(|(_, o)| !is_drain_harassment_vehicle(o, rules));
        if has_non_drain_alt {
            buildable_indices.retain(|(idx, o)| {
                preset.ext.explicitly_queues_unit(&o.id)
                    || !is_drain_harassment_vehicle(o, rules)
                    || existing_counts.get(idx).copied().unwrap_or(0) < 3
            });
        }
    }

    if buildable_indices.is_empty() {
        // Style 1 ("全装甲·兵营只出飞行兵"): if locked to flying infantry and none is buildable,
        // keep Barracks idle and save money for heavy armor.
        if style1_flying_only {
            return None;
        }
        // Fallback strictly to validated team candidates if direct roster scan found nothing.
        let mut safe_candidates: Vec<Candidate> = team_candidates
            .iter()
            .copied()
            .filter(|c| {
                rules.type_array_at(category, c.index).is_some_and(|obj| {
                    let live_tl = type_tech_levels.get(obj);
                    let explicitly_queued = preset.ext.explicitly_queues_unit(&obj.id);
                    if is_excluded_non_combat_unit_choice_for_preset(
                        obj,
                        live_tl,
                        rules,
                        Some(preset),
                    ) {
                        return false;
                    }
                    if owns_t3_lab && preset.ext.is_pre_t3_only_unit(&obj.id) {
                        return false;
                    }
                    if let Some(max_alive) = preset.ext.effective_unit_cap(&obj.id, tier_idx)
                        && crate::sim::ai_base_defense::dynamic_ai_live_and_queued_count(
                            interner,
                            production,
                            houses,
                            rules,
                            owner,
                            Some(preset),
                            obj,
                        ) >= i32::from(max_alive)
                    {
                        return false;
                    }
                    if category == ObjectCategory::Infantry
                        && !explicitly_queued
                        && obj.detect_disguise
                        && obj.cost <= 300
                        && dog_count >= 2
                    {
                        return false;
                    }
                    if category == ObjectCategory::Vehicle
                        && (obj.naval != (kind == UnitChoiceKind::NavalUnit)
                            || (kind == UnitChoiceKind::Unit
                                && !explicitly_queued
                                && support_vehicle_count >= support_vehicle_cap
                                && crate::sim::ai_doctrine::is_auxiliary_support_vehicle(obj, rules)))
                    {
                        return false;
                    }
                    unit_admitted_by_preset_tech_and_owner(
                        obj,
                        live_tl,
                        house,
                        country_name,
                        country_bit,
                        rules,
                        Some(preset),
                    ) && (explicitly_queued
                        || !cap_stranded_land
                        || crate::sim::ai_doctrine::is_flying_unit(obj)
                        || crate::sim::ai_doctrine::is_amphibious_unit(obj))
                        && crate::sim::production::buildable_by_player(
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
                        && crate::sim::production::player_factory_for_new_order(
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
                        .is_some()
                })
            })
            .collect();
        if doctrine_state.prod_speed == crate::sim::ai_doctrine::AiProdSpeed::Burst1000 {
            let is_fodder_cand = |c: &Candidate| -> bool {
                rules.type_array_at(category, c.index).is_some_and(|o| {
                    !preset.ext.explicitly_queues_unit(&o.id)
                        && type_tech_levels.get(o) <= 2
                        && o.cost <= 600
                })
            };
            if safe_candidates.iter().any(|c| !is_fodder_cand(c)) {
                safe_candidates.retain(|c| !is_fodder_cand(c));
            }
        }
        return doctrine_choice_from_candidates(
            &safe_candidates,
            debug_tools,
            rng,
            houses,
            rules,
            owner,
            kind,
            preset,
        );
    }

    let effective_tempo = match profile {
        AiScriptProfile::TechRush => AiTechTempo::T3HighTech,
        _ => preset.tempo,
    };

    let mut scored: Vec<(i32, u32)> = Vec::with_capacity(buildable_indices.len());
    for (idx, obj) in buildable_indices {
        let mut score =
            crate::sim::ai_doctrine::score_unit_for_doctrine(preset, profile, obj, rules);

        // Mild bonus for units requested by active forming teams (never overwhelming T2/T3).
        if let Some(&need) = team_need.get(&idx) {
            score = score.saturating_add((need.clamp(1, 6) as u32) * 10);
        }

        // Tech-tier upgrade boost: once this house unlocks T2/T3 (highest_buildable_tl >= 5),
        // actively prefer T2/T3 combat units over stale T1 spam unless tempo is T1Spam!
        // Higher tiers (`Fast2x` / `Ultra4x` / `Burst1000`) push even harder into heavy T2/T3
        // armies, and once live combat units pass 60% of the anti-lag cap, suppress cheap T1
        // fodder in favor of elite high-cost units (quality > laggy spam).
        let (t2_bonus, t3_bonus) = doctrine_state.prod_speed.t2_t3_score_bonus();
        if highest_buildable_tl >= 5 && effective_tempo != AiTechTempo::T1Spam {
            if obj.tech_level >= 7 {
                score = score.saturating_add(t3_bonus);
            } else if obj.tech_level >= 5 {
                score = score.saturating_add(t2_bonus);
            } else if obj.tech_level <= 2 && obj.cost <= 700 {
                score = score.saturating_sub(35);
            }
            if live_combat.saturating_mul(10) >= effective_cap.saturating_mul(6) {
                if obj.tech_level >= 7 || obj.cost >= 1_500 {
                    score = score.saturating_add(45);
                } else if obj.tech_level <= 3 && obj.cost <= 800 {
                    score = score.saturating_sub(65);
                }
            }
        }

        let is_aa = unit_has_aa_projectile(obj, rules);
        // Combined-arms AA guarantee: whenever the house's live AA ratio falls below 22%
        // (or enemies field aircraft/jumpjets while AA coverage is thin), strongly boost
        // `Projectile.AA=yes` units across Infantry, Vehicles, Ships, and Aircraft!
        if needs_aa_boost && is_aa {
            let aa_boost = if own_aa_combat_units == 0 { 185 } else { 145 };
            score = score.saturating_add(aa_boost);
        }

        // Air-superiority beacon boost ONLY for genuine AA-capable units / air-to-air fighters.
        if air_beacon_active && (is_aa || obj.fighter) {
            score = score.saturating_add(75);
        }

        // MassAirAndFlyingArmor / NavalAirAmphibious frontline & land-map smoothness:
        // when airfields are full/absent, on land maps (`!naval_allowed`), or when ground
        // armor falls behind flying vehicles, boost ground MBTs + AA so War Factories smoothly
        // field a sturdy combined-arms frontline instead of stalling or mono-spamming fliers.
        if kind == UnitChoiceKind::Unit
            && !obj.naval
            && !crate::sim::ai_doctrine::is_flying_unit(obj)
            && !crate::sim::ai_doctrine::is_auxiliary_support_vehicle(obj, rules)
        {
            match preset.style {
                crate::sim::ai_doctrine::AiTacticalStyle::MassAirAndFlyingArmor => {
                    if airfields_full_or_absent
                        || live_ground_armor_count < 4
                        || live_flying_vehicle_count > live_ground_armor_count.saturating_mul(2)
                    {
                        score = score.saturating_add(if is_aa { 200 } else { 155 });
                    }
                }
                crate::sim::ai_doctrine::AiTacticalStyle::NavalAirAmphibious => {
                    if !naval_allowed || airfields_full_or_absent || live_ground_armor_count < 4 {
                        score = score.saturating_add(if is_aa { 190 } else { 145 });
                    }
                }
                _ => {}
            }
        }

        // Live-army diversity damper: smoothly penalize unit types we already own many of,
        // with a steeper penalty on `DrainWeapon=yes` harassment fliers (`DISK`).
        let owned = existing_counts.get(&idx).copied().unwrap_or(0);
        let step_pen = if is_drain_harassment_vehicle(obj, rules) {
            48
        } else {
            22
        };
        let diversity_penalty = owned.saturating_mul(step_pen).min(210);
        score = score.saturating_sub(diversity_penalty).max(5);

        scored.push((idx, score));
    }

    pick_best_doctrine_unit_index(&scored, |low, high| {
        rng.next_range_i32_inclusive(low, high)
    })
}

/// Map [`UnitChoiceKind`] to its slot index in [`crate::sim::commander_state::Plan`].
#[inline]
const fn unit_choice_slot(kind: UnitChoiceKind) -> usize {
    match kind {
        UnitChoiceKind::Unit => 0,
        UnitChoiceKind::NavalUnit => 1,
        UnitChoiceKind::Infantry => 2,
        UnitChoiceKind::Aircraft => 3,
    }
}

/// VERA improvement: the first type of VERA AI's commander's plan for
/// `kind` the house can build and pay for (`sim::vera_commander`); none
/// leaves the factory waiting. Of the plan's choices about equally good,
/// one at random it can pay for, drawn from the match's RNG. Where war
/// factory and naval yard share the Unit choice (no NPatch), the plan says
/// whether a ship goes first.
#[allow(
    clippy::too_many_arguments,
    reason = "the chooser's inputs, kept explicit"
)]
fn commander_choice(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    kind: UnitChoiceKind,
    after_refusal: Option<i32>,
) -> Option<i32> {
    let plan = houses.get(&owner)?.vera_commander()?.plan();
    let split_naval = split_naval_unit_choice(rules, debug_tools, owner);
    let lists: [Option<UnitChoiceKind>; 2] = match kind {
        UnitChoiceKind::Unit if !split_naval && plan.naval_first => {
            [Some(UnitChoiceKind::NavalUnit), Some(UnitChoiceKind::Unit)]
        }
        UnitChoiceKind::Unit if !split_naval => {
            [Some(UnitChoiceKind::Unit), Some(UnitChoiceKind::NavalUnit)]
        }
        _ => [Some(kind), None],
    };
    // The factories leave the credits the base's next building needs, but
    // never for the construction yard a house without one rebuilds.
    let money = crate::sim::credit_income::available_money(houses, owner);
    let category = kind.category();
    let payable = |index: i32| {
        let reserve = if rules.type_array_at(category, index).is_some_and(|object| {
            object
                .deploys_into
                .as_deref()
                .and_then(|name| rules.object(name))
                .is_some_and(|building| building.construction_yard)
        }) {
            0
        } else {
            plan.reserve
        };
        rules.type_array_at(category, index).is_some_and(|object| {
            crate::sim::commander_bridge::player_can_build(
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
                object,
            ) && cost_of(interner, houses, owner, object, rules) <= money.saturating_sub(reserve)
        })
    };
    if let Some(refused) = after_refusal {
        // Cycling through the current plan lets several vetoes make progress.
        // A later order or a new plan can still choose the refused type.
        let ranked = lists
            .into_iter()
            .flatten()
            .flat_map(|k| plan.choices_for_slot(unit_choice_slot(k)).iter().copied());
        let next = ranked
            .clone()
            .position(|index| index == refused)
            .map_or(0, |i| i + 1);
        return ranked
            .clone()
            .skip(next)
            .chain(ranked.take(next))
            .find(|&index| index != refused && payable(index));
    }
    for list_kind in lists.into_iter().flatten() {
        let slot = unit_choice_slot(list_kind);
        let list = plan.choices_for_slot(slot);
        let (lead, near) = plan.spread_for_slot(slot);
        if let Some(&index) = list.iter().take(lead).find(|&&index| payable(index)) {
            return Some(index);
        }
        let close: Vec<i32> = list
            .iter()
            .skip(lead)
            .take(near)
            .copied()
            .filter(|&index| payable(index))
            .collect();
        match close.len() {
            0 => {}
            1 => return Some(close[0]),
            count => {
                let at = rng.next_range_i32_inclusive(0, count as i32 - 1);
                return close.get(at as usize).copied();
            }
        }
        if let Some(&index) = list.iter().skip(lead + near).find(|&&index| payable(index)) {
            return Some(index);
        }
    }
    None
}

/// The Unit chooser's harvester branch (see [`choose`]): the vehicle index
/// it takes, or `None` to ask the teams.
fn harvester_choice(
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    session: &ScenarioSession,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
) -> Option<i32> {
    let house = houses.get(&owner)?;
    let country_name = interner.resolve(house.house_type_id());
    let country_bit = rules.country_owner_mask(country_name);
    let unit_index = |id: &str| rules.type_array_index(ObjectCategory::Vehicle, id);
    if rules.ra2() {
        // A missing harvester reads through null natively (`0x004E9CF5`);
        // VERA asks the teams.
        let harvester =
            crate::sim::ai_buildable::first_owner_compatible_harvester(rules, country_bit)?;
        let active = |category, id: &str| {
            interner
                .get(id)
                .map_or(0, |id| house.tracking().active_count(category, id))
        };
        // `[AI] BuildRefinery=` items 0 and 1, read without the count
        // (residual: a shorter list adds 0 for each missing item).
        let refineries = rules
            .build_refinery_types
            .iter()
            .take(2)
            .fold(0_i32, |sum, id| {
                sum.wrapping_add(active(EntityCategory::Structure, id))
            });
        return ra2_harvester_decision(&Ra2HarvesterFacts {
            harvester: (unit_index(&harvester.id)?, type_tech_levels.get(harvester)),
            harvesters: active(EntityCategory::Unit, &harvester.id),
            refineries,
            harvesters_per_refinery: rules.ra2_harvesters_per_refinery,
            current_iq: house.current_iq(),
            iq_harvester: rules.general.iq_harvester,
            no_ore: house.harvester_no_ore(),
            human: house.is_controlled_by_human(session.rule_policy()),
            tech_level: house.tech_level(),
        });
    }
    let refinery = crate::sim::ai_buildable::first_buildable_from_array(
        rules,
        &rules.build_refinery_types,
        country_name,
        house.side_index(),
        session.game_options().super_weapons,
    );
    let harvester = crate::sim::ai_buildable::first_owner_compatible_harvester(rules, country_bit);
    harvester_decision(
        &HarvesterFacts {
            harvester: harvester.and_then(|harvester| {
                Some((unit_index(&harvester.id)?, type_tech_levels.get(harvester)))
            }),
            refinery: refinery
                .map(|refinery| refinery.undeploys_into.as_deref().and_then(unit_index)),
            gatherers: house.tracking().resource_gatherers(),
            destinations: house.tracking().resource_destinations(),
            harvesters_per_refinery: house.difficulty_value(&rules.general.harvesters_per_refinery),
            slave_miners: house.difficulty_value(&rules.ai_slave_miner_number),
            current_iq: house.current_iq(),
            iq_harvester: rules.general.iq_harvester,
            no_ore: house.harvester_no_ore(),
            human: house.is_controlled_by_human(session.rule_policy()),
            tech_level: house.tech_level(),
        },
        rules.ares_form(),
    )
}

/// VERA improvement (`SmartMacro=yes` only): avoids early harvester/refinery
/// cash deadlocks and protects combat vehicle production when the house
/// already has active gatherers.
///
/// Never defers when the house has zero gatherers (emergency economy recovery).
/// With `>= 1` gatherer:
/// - Defers while a refinery is actively building or chosen as the next
///   building (which already provides a free harvester and needs the cash)
///   unless credits cover both the refinery and the harvester.
/// - With `>= 2` gatherers: respects the commander's non-defense building
///   reserve (`Plan::reserve`), and prioritizes basic combat vehicle presence
///   (`combat_vehicles < gatherers`) before queuing extra harvesters unless
///   credits exceed twice the harvester's cost.
fn smart_macro_defers_harvester(
    entities: &EntityStore,
    interner: &StringInterner,
    production: &ProductionState,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    harvester_index: i32,
) -> bool {
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    if !house
        .ai_rules(rules)
        .vera_brain_tuning()
        .is_some_and(|brain| brain.smart_macro)
    {
        return false;
    }
    let gatherers = house.tracking().resource_gatherers();
    if gatherers <= 0 {
        return false;
    }
    let Some(harvester_ty) = rules.type_array_at(ObjectCategory::Vehicle, harvester_index) else {
        return false;
    };
    let harvester_cost = cost_of(interner, houses, owner, harvester_ty, rules).max(0);
    let money = crate::sim::credit_income::available_money(houses, owner);
    let reserve = house
        .vera_commander()
        .map_or(0, |commander| commander.plan().reserve.max(0));

    // Check if a refinery is actively under construction (giving its remaining
    // balance owed) or chosen as the next building.
    let mut refinery_owed = 0i32;
    let mut refinery_pending = false;
    for (_, factory) in production.factories().holders_insertion_ordered() {
        if factory.owner() == owner
            && factory.category() == crate::sim::production::ProductionCategory::Building
            && factory
                .object()
                .and_then(|object| interner.object_type(object.type_id, rules))
                .is_some_and(|ty| crate::sim::commander_bridge::is_refinery(rules, ty))
        {
            refinery_pending = true;
            refinery_owed = refinery_owed.max(factory.balance().max(0));
        }
    }
    if !refinery_pending
        && let Some(chosen) = rules.building_type_at(house.ai_production().building_choice())
        && crate::sim::commander_bridge::is_refinery(rules, chosen)
    {
        refinery_pending = true;
        refinery_owed = cost_of(interner, houses, owner, chosen, rules).max(0);
    }
    if !refinery_pending
        && gatherers == 1
        && let Some(idx) = house
            .vera_commander()
            .and_then(|commander| commander.wanted_building())
        && !house.base_plan().nodes().iter().any(|node| {
            node.type_or_control == idx
                && node.retry_count >= crate::sim::commander_state::FAILED_SITES
        })
        && let Some(wanted) = rules.building_type_at(idx)
        && crate::sim::commander_bridge::is_refinery(rules, wanted)
    {
        refinery_pending = true;
        refinery_owed = cost_of(interner, houses, owner, wanted, rules).max(0);
    }
    if refinery_pending {
        let needed = refinery_owed.max(reserve).saturating_add(harvester_cost);
        if money < needed {
            return true;
        }
    }

    if gatherers >= 2 {
        if reserve > 0 && money < reserve.saturating_add(harvester_cost) {
            return true;
        }
        if money < harvester_cost.saturating_mul(2) {
            let combat_vehicles = entities
                .owned_ids(owner, EntityCategory::Unit)
                .iter()
                .filter_map(|&id| entities.get(id))
                .filter(|entity| {
                    entity.is_alive()
                        && !entity.in_limbo()
                        && interner
                            .object_type(entity.type_ref(), rules)
                            .is_some_and(|obj| {
                                !obj.harvester
                                    && !obj.resource_gatherer
                                    && !obj.naval
                                    && obj.deploys_into.is_none()
                                    && obj.weapon_list.iter().any(Option::is_some)
                            })
                })
                .count() as i32;
            if combat_vehicles < gatherers {
                return true;
            }
        }
    }
    false
}

/// Dynamic & Commander AI harvester preemption throttle (active even when `!plays_commander()`
/// or `[VeraAI] SmartMacro` is absent):
/// - Never defers when `gatherers <= 0` (emergency economy recovery).
/// - Caps harvesters sensibly at `(refineries.clamp(1, 3) * 2).min(5)`.
/// - Defers harvesters when cash is low while `>= 1` gatherer lives.
/// - Never preempts War Factory tank production when `gatherers >= 2` and
///   `combat_vehicles < gatherers * 2` (regardless of high stipend credits!).
pub(crate) fn throttles_ai_harvester_preemption(
    entities: &EntityStore,
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    harvester_index: i32,
) -> bool {
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    let gatherers = house.tracking().resource_gatherers();
    if gatherers <= 0 {
        return false;
    }
    let destinations = house.tracking().resource_destinations().max(1);
    let sensible_cap = (destinations.clamp(1, 3) * 2).min(5);
    if gatherers >= sensible_cap {
        return true;
    }
    let Some(harvester_ty) = rules.type_array_at(ObjectCategory::Vehicle, harvester_index) else {
        return false;
    };
    let harvester_cost = cost_of(interner, houses, owner, harvester_ty, rules).max(1);
    let money = crate::sim::credit_income::available_money(houses, owner);
    // Defer extra harvesters when cash is low while at least 1 gatherer already lives.
    if money < harvester_cost.saturating_add(600) {
        return true;
    }
    if gatherers >= 2 {
        let combat_vehicles = entities
            .owned_ids(owner, EntityCategory::Unit)
            .iter()
            .filter_map(|&id| entities.get(id))
            .filter(|entity| {
                entity.lifecycle.object_alive()
                    && !entity.lifecycle.in_limbo()
                    && !entity.death.is_dying()
                    && interner
                        .object_type(entity.type_ref(), rules)
                        .is_some_and(|obj| {
                            !obj.harvester
                                && !obj.resource_gatherer
                                && !obj.naval
                                && !is_mcv_or_miner(rules, obj)
                                && !crate::sim::ai_doctrine::is_auxiliary_support_vehicle(
                                    obj, rules,
                                )
                        })
            })
            .count() as i32;
        if combat_vehicles < gatherers.saturating_mul(2) {
            return true;
        }
    }
    false
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HarvesterFacts {
    /// The first `[General] HarvesterUnit=` type the house's country owns:
    /// its vehicle index (`+0xDF8`) and TechLevel (`+0x634`).
    harvester: Option<(i32, i32)>,
    /// The first `[AI] BuildRefinery=` type buildable for the house
    /// (`HouseClass::FirstBuildableFromArray @ 0x005051E0`): the vehicle
    /// index of its `UndeploysInto=` (`+0x408`), if any.
    refinery: Option<Option<i32>>,
    /// `+0x158`, its `ResourceGatherer=` objects.
    gatherers: i32,
    /// `+0x15C`, its `ResourceDestination=` objects.
    destinations: i32,
    /// `[General] HarvestersPerRefinery=` of its difficulty.
    harvesters_per_refinery: i32,
    /// `[General] AISlaveMinerNumber=` of its difficulty.
    slave_miners: i32,
    /// `+0x24C`.
    current_iq: i32,
    /// `[IQ] Harvester=` (`Rules+0x1458`).
    iq_harvester: i32,
    /// `+0x242`.
    no_ore: bool,
    /// A human controls the house.
    human: bool,
    /// `+0x1D4`.
    tech_level: i32,
}

/// The harvester branch (`0x004FEA7D..0x004FEBD7`) on `facts`. With a
/// harvester: the limit is `HarvestersPerRefinery * destinations`
/// (wrapping `IMUL`), or `AISlaveMinerNumber` when no refinery is
/// buildable; the harvester is taken while the IQ reaches `[IQ]
/// Harvester=`, no harvester found no ore, no human controls the house, its
/// gatherers are below the limit and the harvester's TechLevel is within the
/// house's (unsigned). Without one: the refinery's `UndeploysInto=` while
/// the gatherers are below `AISlaveMinerNumber`. `ares`: the game's Rules
/// were read the Ares way (`RuleSet::ares_form`).
fn harvester_decision(facts: &HarvesterFacts, ares: bool) -> Option<i32> {
    let Some((harvester, harvester_tech)) = facts.harvester else {
        return (facts.gatherers < facts.slave_miners)
            .then_some(facts.refinery)
            .flatten()
            .flatten();
    };
    let limit = if facts.refinery.is_some() {
        facts
            .harvesters_per_refinery
            .wrapping_mul(facts.destinations)
    } else {
        facts.slave_miners
    };
    let admitted = facts.current_iq >= facts.iq_harvester
        && !facts.no_ore
        && !facts.human
        && facts.gatherers < limit
        && tech_admits(harvester_tech, facts.tech_level, ares);
    admitted.then_some(harvester)
}

/// What original RA2's harvester branch reads (game.exe `0x004E9C90`,
/// `0x004E9CAD..0x004E9E75`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ra2HarvesterFacts {
    /// The first `[General] HarvesterUnit=` type the house's country owns:
    /// its vehicle index (`+0xB90`) and TechLevel (`+0x55C`).
    harvester: (i32, i32),
    /// The house's on-map harvesters of that type (`+0x5470`).
    harvesters: i32,
    /// Its on-map buildings of the first two `[AI] BuildRefinery=` types
    /// (`+0x5460`), summed.
    refineries: i32,
    /// `[General] HarvestersPerRefinery=` (`Rules+0x1414`).
    harvesters_per_refinery: i32,
    /// `+0x194`.
    current_iq: i32,
    /// `[IQ] Harvester=` (`Rules+0x10C0`).
    iq_harvester: i32,
    /// `+0x189`.
    no_ore: bool,
    /// A human controls the house (`+0x134`, `+0x135` in a campaign).
    human: bool,
    /// `+0x11C`.
    tech_level: i32,
}

/// Original RA2's harvester branch (game.exe `0x004E9C90`,
/// `0x004E9CAD..0x004E9E75`): the harvester while the IQ reaches `[IQ]
/// Harvester=`, no harvester found no ore, no human controls the house, it
/// has fewer of that harvester on the map than `HarvestersPerRefinery=`
/// times its refineries (signed `IMUL`, wrapping) and the harvester's
/// TechLevel is within the house's (unsigned). No buildable-refinery test
/// and no `AISlaveMinerNumber=` limit, unlike gamemd's
/// ([`harvester_decision`]).
fn ra2_harvester_decision(facts: &Ra2HarvesterFacts) -> Option<i32> {
    let (harvester, harvester_tech) = facts.harvester;
    let admitted = facts.current_iq >= facts.iq_harvester
        && !facts.no_ore
        && !facts.human
        && facts.harvesters < facts.harvesters_per_refinery.wrapping_mul(facts.refineries)
        && (harvester_tech as u32) <= (facts.tech_level as u32);
    admitted.then_some(harvester)
}

/// The harvester's TechLevel against the house's: unsigned in gamemd's
/// harvester branch (`0x004FEA7D..0x004FEBD7`), signed in Ares 3.0
/// HouseClass_AI_UnitProduction 10023410 (hook `0x004FEA60`).
fn tech_admits(harvester_tech: i32, house_tech: i32, ares: bool) -> bool {
    if ares {
        harvester_tech <= house_tech
    } else {
        (harvester_tech as u32) <= (house_tech as u32)
    }
}

/// A type the house's teams need and the house may buy now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Candidate {
    /// The type's index in its class array.
    index: i32,
    /// Its outstanding need.
    need: i32,
    /// The creation frame (`TeamClass+0x50`) of the earliest team needing it.
    earliest: i32,
}

/// The house's candidates of `kind`'s class ([`tally`] over its teams and
/// objects).
fn candidates(
    entity_store: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    team_script_vm: &dyn TeamRoster,
    houses: &Houses,
    triggers: &TriggerRuntime,
    ext_modules: &ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    kind: UnitChoiceKind,
) -> Vec<Candidate> {
    let category = kind.category();
    let type_count = rules.type_array_ids(category).len();
    let type_index = |id: InternedId| {
        interner
            .type_array_index(id, category, rules)
            // NPSE 2.0 C33B30 filters needed vehicle types before their
            // recruitment, CanBuild, cost and random-choice consumers.
            .filter(|&index| {
                !rules.npatch()
                    || category != ObjectCategory::Vehicle
                    || rules
                        .type_array_at(category, index)
                        .is_some_and(|ty| ty.naval == (kind == UnitChoiceKind::NavalUnit))
            })
            .and_then(|index| usize::try_from(index).ok())
            .filter(|&index| index < type_count)
    };
    let teams: Vec<(i32, Vec<usize>)> = team_script_vm
        .needs_of_house(owner, entity_store)
        .into_iter()
        .map(|(created_frame, needed)| {
            let needed = needed
                .into_iter()
                .filter(|member_type| member_type.category == category)
                .filter_map(|member_type| type_index(member_type.id))
                .collect();
            (created_frame, needed)
        })
        .collect();
    // With no need tallied, the tally asks IsRecruitable of no object and
    // CanBuild and Cost_Of of no type, and keeps no candidate whatever the
    // objects are, so VERA skips their walk. The pick still draws.
    if teams.iter().all(|(_, needed)| needed.is_empty()) {
        return Vec::new();
    }
    let class = EntityCategory::from(category);
    // One list per class index, in INI order. Building it here keeps the
    // per-object walk allocation-free on a frame that may visit thousands of
    // objects.
    let considered_by_index: Vec<Option<Vec<usize>>> = {
        let type_ids = rules.type_array_ids(category);
        (0..type_count)
            .map(|index| {
                let actual = TeamMemberTypeIdentity {
                    category,
                    id: interner.get(type_ids.get(index)?)?,
                };
                let mut considered = Vec::new();
                for target in team_script_vm.definitions().considered_as(actual) {
                    let Some(alt) = type_index(target.id) else {
                        continue;
                    };
                    if alt != index && !considered.contains(&alt) {
                        considered.push(alt);
                    }
                }
                (!considered.is_empty()).then_some(considered)
            })
            .collect()
    };
    // IsRecruitable refuses other houses' objects, so only `owner`'s are
    // tallied, in the same order.
    let entities = entity_store;
    let objects = entities
        .owned_ids(owner, class)
        .iter()
        .filter_map(|&id| entities.get(id))
        .filter_map(|entity| {
            let index = type_index(entity.type_ref())?;
            let considered = considered_by_index
                .get(index)
                .and_then(Option::as_deref)
                .unwrap_or(&[]);
            Some((index, considered, entity))
        });
    let money = crate::sim::credit_income::available_money(houses, owner);
    let class_type = |index: usize| rules.type_array_at(category, index as i32);
    tally(
        type_count,
        teams,
        objects,
        |entity| is_recruitable(team_script_vm, rules, entity, owner),
        money,
        |index| {
            class_type(index).map_or(CanBuild::No, |obj| {
                can_build(
                    entity_store,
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
                )
            })
        },
        |index| {
            class_type(index).map_or(i32::MAX, |obj| cost_of(interner, houses, owner, obj, rules))
        },
    )
}

/// The tally and the candidate pass (`0x004FEBDC..0x004FEE3D`) over a class
/// of `type_count` types: each team, as its creation frame and the class
/// indexes of the types it still needs (`Get_Needed_Types`, in order), adds
/// to their need and lowers their earliest frame; each object, as its class
/// index, of a type still needed covers one need of it when `recruitable`
/// (`IsRecruitable`, asked only then: `0x004FED39..0x004FED4B`); then each
/// type in
/// index order with need left is asked `can_build` (`HouseClass::CanBuild`
/// with neither flag) and, unless it answers No, `cost_of` (`Cost_Of`): at
/// most `money` (`Available_Money`, signed), it is a candidate.
/// Phobos `TeamMember.ConsideredAs=` gives each object its own index first
/// and then the listed indexes; the first still needed is the one it covers.
fn tally<'a, T>(
    type_count: usize,
    teams: impl IntoIterator<Item = (i32, Vec<usize>)>,
    objects: impl IntoIterator<Item = (usize, &'a [usize], T)>,
    mut recruitable: impl FnMut(T) -> bool,
    money: i32,
    mut can_build: impl FnMut(usize) -> CanBuild,
    mut cost_of: impl FnMut(usize) -> i32,
) -> Vec<Candidate> {
    let mut need = vec![0i32; type_count];
    let mut earliest = vec![i32::MAX; type_count];
    for (created, needed) in teams {
        for index in needed {
            need[index] = need[index].wrapping_add(1);
            earliest[index] = earliest[index].min(created);
        }
    }
    for (index, considered, object) in objects {
        // Phobos `TeamMember.ConsideredAs=`: the object's own type is tried
        // first; only when it has no need left are the listed types tried in
        // INI order, and the first still-needed one is covered.
        let target = if need[index] > 0 {
            Some(index)
        } else {
            considered.iter().copied().find(|&alt| need[alt] > 0)
        };
        if let Some(target) = target
            && recruitable(object)
        {
            need[target] -= 1;
        }
    }
    (0..type_count)
        .filter(|&index| {
            need[index] > 0 && can_build(index) != CanBuild::No && cost_of(index) <= money
        })
        .map(|index| Candidate {
            index: index as i32,
            need: need[index],
            earliest: earliest[index],
        })
        .collect()
}

/// `FootClass::IsRecruitable @ 0x004DA230` for house `owner`: owned by it
/// (`+0x21C`), out of limbo (`+0x81`), in no team
/// (`+0x5D4`), on a mission (`Get_Mission`) MissionControl lets recruit
/// (`0x005B36E0`: none, -1, is recruitable), and its first scenario
/// recruit byte (`+0x421`) set.
/// Native has no Health gate: retained Infantry corpses still cover needs.
/// `is_active` only excludes VERA's records awaiting native-equivalent removal.
fn is_recruitable(
    teams: &dyn TeamRoster,
    rules: &RuleSet,
    entity: &GameEntity,
    owner: InternedId,
) -> bool {
    entity.owner() == owner
        && entity.is_active()
        && !entity.lifecycle.in_limbo()
        && teams.team_of(entity.stable_id()).is_none()
        && crate::sim::mission::control::mission_recruitable(rules, entity.mission.effective())
        && entity.seldom.base_defense_response.recruitable_a()
}

/// The choice among `candidates` (`0x004FED6E..0x004FEECB`), with `draw` as
/// `RandomRanged` on the Scenario RNG.
///
/// A candidate whose need exceeds every earlier one's restarts the list; a
/// later one of lower need still joins it. The earliest team's type is the
/// first candidate of the lowest creation frame. The first draw,
/// `RandomRanged(0, 0x7FFFFFFE)`, always happens; when it passes the unit gate
/// against the chopped `fill% * 0.01` (`0x004FEE63..0x004FEE89`: FCOMPP,
/// `TEST AH,0x41`), the earliest team's type is taken (none without
/// candidates) with no second draw; otherwise a non-empty list takes
/// `list[RandomRanged(0, len - 1)]`. `ares`: the game's Rules were read the
/// Ares way (`RuleSet::ares_form`), which replaces the first draw (below).
fn pick(
    candidates: &[Candidate],
    fill_earliest_percent: i32,
    ares: bool,
    mut draw: impl FnMut(i32, i32) -> i32,
) -> Option<i32> {
    type X = X87Chop53;
    let mut most_needed: Vec<i32> = Vec::new();
    let mut best_need = -1;
    let mut earliest: Option<Candidate> = None;
    for &candidate in candidates {
        if best_need == -1 || best_need < candidate.need {
            best_need = candidate.need;
            most_needed.clear();
        }
        most_needed.push(candidate.index);
        if earliest.is_none_or(|first| candidate.earliest < first.earliest) {
            earliest = Some(candidate);
        }
    }
    // Ares 3.0 HouseExt::GetTypeToProduce 100216A0 (the "100 unit bug"
    // replacement behind hooks 0x004FEA60 10023410, 0x004FEEE0 100233B0 and
    // 0x004FF210 10023350) draws `RandomRanged(0, 99)` and takes the
    // earliest team's type below `FillEarliestTeamProbability`.
    let earliest_wins = if ares {
        draw(0, 99) < fill_earliest_percent
    } else {
        let roll = draw(0, 0x7FFF_FFFE) as u32;
        let fill = X::store_f64(X::mul(
            X::load_i32(fill_earliest_percent),
            X::load_f64(PERCENT_SCALE).expect("0.01 is finite"),
        ))
        .expect("a percent of 0.01 is a finite double");
        roll < unit_draw_threshold(f64::from_bits(fill.bits()))
    };
    if earliest_wins {
        return earliest.map(|candidate| candidate.index);
    }
    if most_needed.is_empty() {
        return None;
    }
    let slot = draw(0, most_needed.len() as i32 - 1);
    most_needed.get(usize::try_from(slot).ok()?).copied()
}

#[cfg(all(test, tests_sim_a_b))]
#[path = "ai_unit_choice_tests.rs"]
mod tests;

#[cfg(all(test, tests_sim_a_b))]
mod audit_regression_tests {
    use super::*;
    use crate::rules::ini_parser::IniFile;
    use crate::sim::ai_doctrine::find_doctrine_preset;
    use crate::sim::house_state::HouseState;

    #[test]
    fn is_mcv_or_miner_distinguishes_base_deployers_from_armed_combat_deployers() {
        let ini = IniFile::from_str(
            "\
[Sides]
Nod=USSR
[Countries]
0=USSR
[AI]
BuildRefinery=NAREFN
[BuildingTypes]
0=NACNST
1=NAREFN
2=NACMBBLDG
[VehicleTypes]
0=SMCV
1=SMIN
2=CMBDEPLOY
[NACNST]
Strength=1000
ConstructionYard=yes
[NAREFN]
Strength=1000
Refinery=yes
[NACMBBLDG]
Strength=1000
[SMCV]
Strength=800
DeploysInto=NACNST
[SMIN]
Strength=800
DeploysInto=NAREFN
[CMBDEPLOY]
Strength=900
DeploysInto=NACMBBLDG
",
        );
        let rules = RuleSet::from_ini(&ini).unwrap();
        assert!(is_mcv_or_miner(&rules, rules.object("SMCV").unwrap()));
        assert!(is_mcv_or_miner(&rules, rules.object("SMIN").unwrap()));
        assert!(
            !is_mcv_or_miner(&rules, rules.object("CMBDEPLOY").unwrap()),
            "armed combat deployer (non-yard/non-refinery building) must not be treated as utility MCV/miner"
        );
    }

    #[test]
    fn style1_relaxes_barracks_lock_without_war_factory_or_in_last_stand() {
        let ini = IniFile::from_str(
            "\
[Sides]
GDI=UnitedStates
[Countries]
0=UnitedStates
[UnitedStates]
Side=GDI
[General]
BaseUnit=AMCV
[BuildingTypes]
0=GAWEAP
1=GAPILE
[GAWEAP]
Strength=1000
Owner=UnitedStates
Factory=UnitType
TechLevel=1
[GAPILE]
Strength=800
Owner=UnitedStates
Factory=InfantryType
TechLevel=1
",
        );
        let rules = RuleSet::from_ini(&ini).unwrap();
        let mut sim = Simulation::new();
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let owner = sim.interner.intern("AllyAI");
        let us = sim.interner.intern("UnitedStates");
        sim.houses
            .register(HouseState::new(owner, 0, Some(us), false, 10000, 10));
        let preset = find_doctrine_preset("allied_armor_flyinf").unwrap();

        // Without a War Factory, Style 1 allows Barracks to train ground infantry.
        sim.spawn_object("GAPILE", "AllyAI", 10, 10, 0, &rules)
            .unwrap();
        assert!(!style1_locks_barracks_to_flying(
            &sim.substrate.entities,
            &sim.interner,
            &rules,
            owner,
            UnitChoiceKind::Infantry,
            preset,
            false,
        ));

        // With a War Factory standing and not in LastStand, Style 1 locks Barracks to flying infantry.
        sim.spawn_object("GAWEAP", "AllyAI", 14, 10, 0, &rules)
            .unwrap();
        assert!(style1_locks_barracks_to_flying(
            &sim.substrate.entities,
            &sim.interner,
            &rules,
            owner,
            UnitChoiceKind::Infantry,
            preset,
            false,
        ));
        // In LastStand, Style 1 relaxes even with a War Factory.
        assert!(!style1_locks_barracks_to_flying(
            &sim.substrate.entities,
            &sim.interner,
            &rules,
            owner,
            UnitChoiceKind::Infantry,
            preset,
            true,
        ));
    }

    #[test]
    fn dynamic_ai_doctrine_choice_skips_spawned_child_units() {
        let ini = IniFile::from_str(
            "\
[Sides]
GDI=UnitedStates
[Countries]
0=UnitedStates
[UnitedStates]
Side=GDI
[General]
BaseUnit=AMCV
[Weapons]
0=DroneGun
[Warheads]
0=SA
[SA]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[DroneGun]
Damage=25
ROF=30
Range=5
Warhead=SA
[BuildingTypes]
0=GAAIRC
[AircraftTypes]
0=CHILD_DRONE
1=REAL_JET
[GAAIRC]
Strength=800
Owner=UnitedStates
Factory=AircraftType
Helipad=yes
TechLevel=1
NumberOfDocks=4
[CHILD_DRONE]
Strength=100
Owner=UnitedStates
Prerequisite=GAAIRC
Primary=DroneGun
Cost=50
TechLevel=1
Spawned=yes
[REAL_JET]
Strength=200
Owner=UnitedStates
Prerequisite=GAAIRC
Primary=DroneGun
Cost=1000
TechLevel=5
",
        );
        let rules = RuleSet::from_ini(&ini).unwrap();
        let mut sim = Simulation::new();
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let owner = sim.interner.intern("AllyAI");
        let us = sim.interner.intern("UnitedStates");
        sim.houses
            .register(HouseState::new(owner, 0, Some(us), false, 10000, 10));
        sim.spawn_object("GAAIRC", "AllyAI", 10, 10, 0, &rules)
            .unwrap();
        sim.houses.get_mut(&owner).unwrap().add_airport_docks(4);
        let preset = find_doctrine_preset("allied_mass_air").unwrap();
        let real_idx = rules
            .type_array_index(ObjectCategory::Aircraft, "REAL_JET")
            .unwrap();
        let picked = dynamic_ai_doctrine_choice(
            &[],
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            UnitChoiceKind::Aircraft,
            preset,
            0,
            48,
            false,
        );
        assert_eq!(
            picked,
            Some(real_idx),
            "Spawned=yes child unit must never be directly chosen"
        );
    }

    #[test]
    fn dynamic_ai_splits_naval_and_land_vehicle_channels_without_npatch() {
        let ini = IniFile::from_str(
            "\
[Sides]
GDI=UnitedStates
[Countries]
0=UnitedStates
[UnitedStates]
Side=GDI
[General]
BaseUnit=AMCV
[Weapons]
0=MainGun
[Warheads]
0=AP
[AP]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[MainGun]
Damage=40
ROF=40
Range=6
Warhead=AP
[BuildingTypes]
0=GAWEAP
1=GAYARD
[VehicleTypes]
0=MTNK
1=DEST
[GAWEAP]
Strength=1000
Owner=UnitedStates
Factory=UnitType
TechLevel=1
[GAYARD]
Strength=1000
Owner=UnitedStates
Factory=UnitType
Naval=yes
TechLevel=1
[MTNK]
Strength=300
Owner=UnitedStates
Prerequisite=GAWEAP
Primary=MainGun
Cost=700
TechLevel=2
[DEST]
Strength=500
Owner=UnitedStates
Prerequisite=GAYARD
Primary=MainGun
Naval=yes
Cost=1000
TechLevel=3
",
        );
        let rules = RuleSet::from_ini(&ini).unwrap();
        assert!(!rules.npatch(), "test verifies non-NPatch (Ares/YR) mode");
        let mut sim = Simulation::new();
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let owner = sim.interner.intern("AllyAI_1");
        let us = sim.interner.intern("UnitedStates");
        sim.houses
            .register(HouseState::new(owner, 0, Some(us), false, 10000, 10));
        sim.set_debug_session_context(crate::sim::cheats::DebugSessionContext::Offline);
        sim.debug_tools.helper_ai_houses.push(owner);
        sim.spawn_object("GAWEAP", "AllyAI_1", 10, 10, 0, &rules)
            .unwrap();
        sim.spawn_object("GAYARD", "AllyAI_1", 14, 10, 0, &rules)
            .unwrap();
        assert!(split_naval_unit_choice(&rules, &sim.debug_tools, owner));
        let preset = find_doctrine_preset("allied_naval_air").unwrap();
        let tank_idx = rules.type_array_index(ObjectCategory::Vehicle, "MTNK").unwrap();
        let ship_idx = rules.type_array_index(ObjectCategory::Vehicle, "DEST").unwrap();

        let land_pick = dynamic_ai_doctrine_choice(
            &[],
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            UnitChoiceKind::Unit,
            preset,
            0,
            48,
            false,
        );
        let naval_pick = dynamic_ai_doctrine_choice(
            &[],
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            UnitChoiceKind::NavalUnit,
            preset,
            0,
            48,
            false,
        );
        assert_eq!(land_pick, Some(tank_idx));
        assert_eq!(naval_pick, Some(ship_idx));

        let house = sim.houses.get_mut(&owner).unwrap();
        house.ai_unit_choices_mut().set(UnitChoiceKind::Unit, tank_idx);
        house.ai_unit_choices_mut().set(UnitChoiceKind::NavalUnit, ship_idx);
        let unit_rtti = 40;
        let land_suggested = crate::sim::ai_base_building::suggest_new_object_with_split(
            &sim.houses,
            &rules,
            owner,
            unit_rtti,
            false,
            true,
        )
        .map(|o| o.id.as_str());
        let naval_suggested = crate::sim::ai_base_building::suggest_new_object_with_split(
            &sim.houses,
            &rules,
            owner,
            unit_rtti,
            true,
            true,
        )
        .map(|o| o.id.as_str());
        assert_eq!(land_suggested, Some("MTNK"));
        assert_eq!(naval_suggested, Some("DEST"));
    }

    #[test]
    fn harvester_throttle_protects_tank_production_and_filters_transports_drones_and_boosts_aa() {
        let ini = IniFile::from_str(
            "\
[Sides]
GDI=UnitedStates
[Countries]
0=UnitedStates
[UnitedStates]
Side=GDI
[General]
HarvesterUnit=CMIN
HarvestersPerRefinery=3,3,3
[AI]
BuildRefinery=GAREFN
[Warheads]
0=AP
[AP]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=AGP
1=AAP
[AGP]
AG=yes
AA=no
[AAP]
AG=yes
AA=yes
[Weapons]
0=TankGun
1=AAMissile
2=DummyZap
[TankGun]
Damage=75
ROF=45
Range=6
Warhead=AP
Projectile=AGP
[AAMissile]
Damage=40
ROF=35
Range=7
Warhead=AP
Projectile=AAP
[DummyZap]
Damage=50
ROF=30
Range=5
Warhead=AP
Projectile=AGP
[BuildingTypes]
0=GAREFN
1=GAWEAP
2=GAPILE
[GAREFN]
Strength=900
Cost=2000
Owner=UnitedStates
Refinery=yes
ResourceDestination=yes
TechLevel=1
[GAWEAP]
Strength=1000
Cost=2000
Owner=UnitedStates
Factory=UnitType
TechLevel=1
[GAPILE]
Strength=800
Cost=500
Owner=UnitedStates
Factory=InfantryType
TechLevel=1
[InfantryTypes]
0=E1
1=GGI
[E1]
Strength=125
Cost=100
Owner=UnitedStates
Prerequisite=GAPILE
Primary=TankGun
TechLevel=1
[GGI]
Strength=140
Cost=250
Owner=UnitedStates
Prerequisite=GAPILE
Primary=AAMissile
TechLevel=1
[VehicleTypes]
0=CMIN
1=UNARMED_TRANS
2=SPAWN_CARRIER
3=SPAWN_CHILD
4=LOCKED_BOSS
5=DECOY_DUMMY
6=MTNK
7=AA_IFV
[CMIN]
Strength=800
Cost=1400
Owner=UnitedStates
Harvester=yes
ResourceGatherer=yes
TechLevel=1
[UNARMED_TRANS]
Strength=400
Cost=900
Owner=UnitedStates
Prerequisite=GAWEAP
Passengers=6
JumpJet=yes
TechLevel=2
[SPAWN_CARRIER]
Strength=600
Cost=1500
Owner=UnitedStates
Prerequisite=GAWEAP
Spawns=SPAWN_CHILD
SpawnsNumber=2
TechLevel=5
[SPAWN_CHILD]
Strength=120
Cost=200
Owner=UnitedStates
Prerequisite=GAWEAP
Primary=DummyZap
TechLevel=1
[LOCKED_BOSS]
Strength=2000
Cost=3000
Owner=UnitedStates
Prerequisite=GAWEAP,AILOCK
Primary=TankGun
TechLevel=8
[DECOY_DUMMY]
Strength=5
Cost=1
Owner=UnitedStates
Prerequisite=GAWEAP
Primary=DummyZap
TechLevel=1
[MTNK]
Strength=420
Cost=800
Owner=UnitedStates
Prerequisite=GAWEAP
Primary=TankGun
TechLevel=2
[AA_IFV]
Strength=260
Cost=600
Owner=UnitedStates
Prerequisite=GAWEAP
Primary=AAMissile
TechLevel=2
",
        );
        let rules = RuleSet::from_ini(&ini).unwrap();
        let mut sim = Simulation::new();
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(crate::sim::cheats::DebugSessionContext::Offline);
        let owner = sim.interner.intern("AllyAI_1");
        let us = sim.interner.intern("UnitedStates");
        // High stipend credits (50,000) to verify harvester throttling still protects War Factory!
        sim.houses
            .register(HouseState::new(owner, 0, Some(us), false, 50_000, 10));
        sim.debug_tools.helper_ai_houses.push(owner);

        sim.spawn_object("GAREFN", "AllyAI_1", 8, 8, 0, &rules).unwrap();
        sim.spawn_object("GAREFN", "AllyAI_1", 12, 8, 0, &rules).unwrap();
        sim.spawn_object("GAWEAP", "AllyAI_1", 16, 8, 0, &rules).unwrap();
        sim.spawn_object("GAPILE", "AllyAI_1", 20, 8, 0, &rules).unwrap();

        let harv_idx = rules.type_array_index(ObjectCategory::Vehicle, "CMIN").unwrap();
        // 0 gatherers: never throttled!
        assert!(!throttles_ai_harvester_preemption(
            &sim.substrate.entities,
            &sim.interner,
            &sim.houses,
            &rules,
            owner,
            harv_idx
        ));
        // Spawn 2 harvesters and only 2 tanks (< gatherers * 2 = 4): must throttle extra harvesters!
        sim.spawn_object("CMIN", "AllyAI_1", 8, 12, 0, &rules).unwrap();
        sim.spawn_object("CMIN", "AllyAI_1", 10, 12, 0, &rules).unwrap();
        sim.spawn_object("MTNK", "AllyAI_1", 12, 12, 0, &rules).unwrap();
        sim.spawn_object("MTNK", "AllyAI_1", 14, 12, 0, &rules).unwrap();
        assert!(
            throttles_ai_harvester_preemption(
                &sim.substrate.entities,
                &sim.interner,
                &sim.houses,
                &rules,
                owner,
                harv_idx
            ),
            "2 gatherers with < 4 combat tanks must defer extra harvesters even with 50,000 credits"
        );

        // Verify transport (UNARMED_TRANS), Spawns= child (SPAWN_CHILD), AILOCK (LOCKED_BOSS), and
        // dummy (DECOY_DUMMY) are all excluded!
        for bad_id in ["UNARMED_TRANS", "SPAWN_CHILD", "LOCKED_BOSS", "DECOY_DUMMY"] {
            let obj = rules.object(bad_id).unwrap();
            assert!(
                is_excluded_non_combat_unit_choice(obj, sim.type_tech_levels.get(obj), &rules),
                "{bad_id} must be excluded from combat unit choices"
            );
        }

        // Style 1 fallback: with War Factory + Barracks and NO flying infantry in roster,
        // Style 1 trains a modest ground combat/AA infantry screen (<= 8) instead of 0 infantry!
        let style1 = find_doctrine_preset("allied_armor_flyinf").unwrap();
        assert!(
            !style1_locks_barracks_to_flying_with_fallback(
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
                owner,
                UnitChoiceKind::Infantry,
                style1,
                false,
            ),
            "Style 1 without buildable flying infantry must allow <= 8 ground infantry screen"
        );
        let inf_pick = dynamic_ai_doctrine_choice(
            &[],
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            UnitChoiceKind::Infantry,
            style1,
            2,
            48,
            false,
        );
        assert!(inf_pick.is_some(), "Barracks must pick ground infantry when < 8 screen");

        // Spawn 4 more non-AA tanks (total 6 combat units, 0 AA -> 0% < 22% AA ratio):
        // unit choice must boost AA_IFV above MTNK!
        for x in [16, 18, 20, 22] {
            sim.spawn_object("MTNK", "AllyAI_1", x, 12, 0, &rules).unwrap();
        }
        let aa_idx = rules.type_array_index(ObjectCategory::Vehicle, "AA_IFV").unwrap();
        let veh_pick = dynamic_ai_doctrine_choice(
            &[],
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            UnitChoiceKind::Unit,
            style1,
            6,
            48,
            false,
        );
        assert_eq!(
            veh_pick,
            Some(aa_idx),
            "With 6 non-AA tanks and 0% AA (< 22%), chooser must prioritize AA_IFV"
        );
    }


    fn combat_budget_sim(ini_text: &str, house_count: usize) -> (Simulation, RuleSet) {
        use crate::rules::vera_ai::AiProfile;
        use crate::sim::ai_doctrine::AiProdSpeed;
        use crate::sim::cheats::DebugSessionContext;
        use crate::sim::house_state::HouseDifficulty;

        let ini = IniFile::from_str(ini_text);
        let rules = RuleSet::from_ini(&ini).unwrap();
        let mut sim = Simulation::new();
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.debug_tools.ai_doctrine_mut().prod_speed = AiProdSpeed::Burst1000;
        let us = sim.interner.intern("UnitedStates");
        for index in 1..=house_count {
            let owner = sim.interner.intern(&format!("AllyAI_{index}"));
            let mut house = HouseState::new(owner, 0, Some(us), false, 50_000, 10);
            house.set_difficulty_for_test(HouseDifficulty::Hard);
            house.play_ai_profile(AiProfile::Vera, &rules, 0, 0);
            house.stamp_computer_iq(5);
            sim.houses.register(house);
            sim.debug_tools.helper_ai_houses.push(owner);
        }
        (sim, rules)
    }

    #[test]
    fn fair_share_floor_prevents_bloated_dynamic_ai_from_starving_sibling_factories() {
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiPresetExt, AiRoleWeights, AiTacticalStyle, AiTechTempo,
        };
        static GENERIC_COMBINED_PRESET: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_generic_combined_budget",
            name_zh: "Generic Combined",
            side_index: 0,
            country_hint: "UnitedStates",
            style: AiTacticalStyle::InfantryArmorCombined,
            tempo: AiTechTempo::T2Mid,
            preferred_units: &[],
            weights: AiRoleWeights::new(25, 25, 35, 15, 15, 20, 20, 10),
            attack_threshold: 6,
            ext: &AiPresetExt::EMPTY,
        };

        let (mut sim, rules) = combat_budget_sim(
            r#"
[Countries]
0=UnitedStates
[Sides]
GDI=UnitedStates
[UnitedStates]
Side=GDI
[Weapons]
0=TankGun
1=RifleGun
2=AirCannon
[TankGun]
Damage=60
ROF=40
Range=6
Projectile=Shell
Warhead=Impact
[RifleGun]
Damage=15
ROF=20
Range=4
Projectile=Shell
Warhead=Impact
[AirCannon]
Damage=80
ROF=30
Range=7
Projectile=Shell
Warhead=Impact
[Projectiles]
0=Shell
[Shell]
AG=yes
[Warheads]
0=Impact
[Impact]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[BuildingTypes]
0=GAWEAP
1=GAPILE
2=GAAIRC
3=GAYARD
[GAWEAP]
Factory=UnitType
Owner=UnitedStates
TechLevel=1
Strength=1000
[GAPILE]
Factory=InfantryType
Owner=UnitedStates
TechLevel=1
Strength=1000
[GAAIRC]
Factory=AircraftType
Helipad=yes
NumberOfDocks=4
Owner=UnitedStates
TechLevel=1
Strength=1000
[GAYARD]
Factory=UnitType
Naval=yes
Owner=UnitedStates
TechLevel=1
Strength=1000
[VehicleTypes]
0=MTNK
1=DEST
[MTNK]
Prerequisite=GAWEAP
Owner=UnitedStates
TechLevel=1
Cost=700
Strength=400
Primary=TankGun
[DEST]
Prerequisite=GAYARD
Naval=yes
Owner=UnitedStates
TechLevel=1
Cost=900
Strength=500
Primary=TankGun
[InfantryTypes]
0=E1
[E1]
Prerequisite=GAPILE
Owner=UnitedStates
TechLevel=1
Cost=100
Strength=100
Primary=RifleGun
[AircraftTypes]
0=ORCA
[ORCA]
Prerequisite=GAAIRC
AirportBound=yes
Dock=GAAIRC
Owner=UnitedStates
TechLevel=1
Cost=1000
Strength=250
Primary=AirCannon
"#,
            6,
        );
        let ally5 = sim.interner.intern("AllyAI_5");
        let ally6 = sim.interner.intern("AllyAI_6");
        let _guard5 = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
            ally5,
            &GENERIC_COMBINED_PRESET,
        );
        let _guard6 = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
            ally6,
            &GENERIC_COMBINED_PRESET,
        );
        for (owner, y) in [("AllyAI_5", 4), ("AllyAI_6", 10)] {
            for (factory, x) in [("GAWEAP", 4), ("GAPILE", 10), ("GAAIRC", 16)] {
                sim.spawn_object(factory, owner, x, y, 0, &rules).unwrap();
            }
        }
        sim.spawn_object("GAYARD", "AllyAI_5", 22, 4, 0, &rules)
            .unwrap();
        for (owner, unit, count, row) in [
            ("AllyAI_5", "DEST", 11, 16),
            ("AllyAI_5", "MTNK", 6, 18),
            ("AllyAI_6", "MTNK", 260, 20),
            ("AllyAI_4", "MTNK", 90, 34),
        ] {
            for i in 0..count {
                sim.spawn_object(unit, owner, 4 + i % 20, row + i / 20, 0, &rules)
                    .unwrap();
            }
        }

        // 1. Default (`enforce_unit_cap = false`): NO shared global cap and NO per-house cap —
        // even with 367 combined dynamic AI units (260 on AllyAI_6), BOTH AllyAI_5 and AllyAI_6
        // keep full unrestricted factory production.
        assert!(!sim.debug_tools.ai_doctrine().enforce_unit_cap);
        for (owner, expected) in [(ally5, (17, 11, 110, false)), (ally6, (260, 0, 110, false))] {
            assert_eq!(
                dynamic_ai_combat_budget_state(
                    &sim.substrate.entities,
                    &sim.interner,
                    &sim.debug_tools,
                    &sim.houses,
                    &rules,
                    owner,
                ),
                expected,
            );
        }

        let mut update_choice = |sim: &mut Simulation, owner, kind| {
            choose(
                &sim.substrate.entities,
                &sim.interner,
                &sim.type_tech_levels,
                &sim.production,
                &sim.session,
                &sim.debug_tools,
                &mut sim.scenario_rng,
                &*sim.team_script_vm,
                &mut sim.houses,
                &sim.trigger_runtime,
                &sim.ext_modules,
                &rules,
                owner,
                kind,
            );
            sim.houses[&owner].ai_unit_choices().get(kind)
        };
        for kind in [
            UnitChoiceKind::Unit,
            UnitChoiceKind::Infantry,
            UnitChoiceKind::Aircraft,
        ] {
            assert!(
                update_choice(&mut sim, ally5, kind) >= 0,
                "AllyAI_5 lost its {kind:?} choice in default unlimited mode"
            );
        }
        assert!(
            update_choice(&mut sim, ally6, UnitChoiceKind::Unit) >= 0,
            "AllyAI_6 must remain uncapped when enforce_unit_cap is off"
        );

        // 2. Optional anti-lag switch ON (`enforce_unit_cap = true`): each house independently
        // enforces its tier cap (110 at Burst1000) with ZERO shared global starvation.
        sim.debug_tools.ai_doctrine_mut().enforce_unit_cap = true;
        assert_eq!(
            dynamic_ai_combat_budget_state(
                &sim.substrate.entities,
                &sim.interner,
                &sim.debug_tools,
                &sim.houses,
                &rules,
                ally5,
            ),
            (17, 11, 110, false),
        );
        assert_eq!(
            dynamic_ai_combat_budget_state(
                &sim.substrate.entities,
                &sim.interner,
                &sim.debug_tools,
                &sim.houses,
                &rules,
                ally6,
            ),
            (260, 0, 110, true),
        );
        sim.houses
            .get_mut(&ally5)
            .unwrap()
            .ai_unit_choices_mut()
            .set(UnitChoiceKind::Unit, -1);
        sim.houses
            .get_mut(&ally6)
            .unwrap()
            .ai_unit_choices_mut()
            .set(UnitChoiceKind::Unit, -1);
        assert!(update_choice(&mut sim, ally5, UnitChoiceKind::Unit) >= 0);
        assert_eq!(update_choice(&mut sim, ally6, UnitChoiceKind::Unit), -1);

        // 3. Per-house cap override (`house_unit_caps`) applies independently per house.
        let ally5_idx =
            crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&sim.houses, ally5).unwrap();
        sim.debug_tools
            .ai_doctrine_mut()
            .house_unit_caps
            .insert(ally5_idx, 15);
        assert!(
            dynamic_ai_combat_budget_state(
                &sim.substrate.entities,
                &sim.interner,
                &sim.debug_tools,
                &sim.houses,
                &rules,
                ally5,
            )
            .3,
            "explicit per-house override cap=15 must cap AllyAI_5 at 17 live units"
        );
        sim.debug_tools
            .ai_doctrine_mut()
            .house_unit_caps
            .insert(ally5_idx, 0);
        assert!(
            !dynamic_ai_combat_budget_state(
                &sim.substrate.entities,
                &sim.interner,
                &sim.debug_tools,
                &sim.houses,
                &rules,
                ally5,
            )
            .3,
            "explicit per-house override cap=0 must uncap AllyAI_5 even when global switch is on"
        );
    }

    #[test]
    fn dynamic_ai_combat_budget_excludes_spawner_children_and_autonomous_seekers() {
        let (mut sim, rules) = combat_budget_sim(
            r#"
[Countries]
0=UnitedStates
[Sides]
GDI=UnitedStates
[UnitedStates]
Side=GDI
[Weapons]
0=TankGun
[TankGun]
Damage=60
ROF=40
Range=6
[VehicleTypes]
0=MTNK
1=CARRIER_HOST
2=CARRIER_CHILD
3=SPAWN_DRONE
4=SPAWN_MSL
5=AUTO_HUNTER
6=UNSEL_SEEKER
[MTNK]
Strength=100
Primary=TankGun
[CARRIER_HOST]
Strength=300
Spawns=CARRIER_CHILD
SpawnsNumber=2
[CARRIER_CHILD]
Strength=50
Primary=TankGun
[SPAWN_DRONE]
Strength=100
Primary=TankGun
Spawned=yes
[SPAWN_MSL]
Strength=100
Primary=TankGun
MissileSpawn=yes
[AUTO_HUNTER]
Strength=100
Primary=TankGun
HunterSeeker=yes
[UNSEL_SEEKER]
Strength=100
Primary=TankGun
Selectable=no
"#,
            2,
        );
        let ally1 = sim.interner.intern("AllyAI_1");
        for (unit, row) in [
            ("CARRIER_CHILD", 2),
            ("SPAWN_DRONE", 4),
            ("SPAWN_MSL", 6),
            ("AUTO_HUNTER", 8),
            ("UNSEL_SEEKER", 10),
        ] {
            for x in 4..14 {
                sim.spawn_object(unit, "AllyAI_1", x, row, 0, &rules)
                    .unwrap();
            }
        }
        let budget = |sim: &Simulation| {
            dynamic_ai_combat_budget_state(
                &sim.substrate.entities,
                &sim.interner,
                &sim.debug_tools,
                &sim.houses,
                &rules,
                ally1,
            )
        };
        let (house_live, _, _, global_capped) = budget(&sim);
        assert_eq!(house_live, 0);
        assert!(!global_capped);

        for x in [4, 6] {
            sim.spawn_object("MTNK", "AllyAI_1", x, 12, 0, &rules)
                .unwrap();
        }
        assert_eq!(budget(&sim).0, 2);
    }
}
