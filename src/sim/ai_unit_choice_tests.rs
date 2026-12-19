// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Replay of the chooser and harvester rows of `tools/ai_team_oracle.json`
//! against the computer's unit choices.
//!
//! Each row carries what the native run's stubs answered (CanBuild, Cost_Of
//! and the money, IsRecruitable, the draws); the Rust chooser must ask in
//! the same order and reach the same choice. The teams it tallies are those
//! the original asked for their needs (`Get_Needed_Types`); which teams
//! qualify (`TeamScriptState::wants_members`) rests on instruction reading.

use super::*;
use crate::sim::ai_team_oracle_fixture::{Draws, dword, events, flag, index, native_draws, rows};
use crate::sim::house_state::HouseState;
use serde_json::Value;

// Ares 100216A0 (hooks 0x4FEA60, 0x4FEEE0, 0x4FF210) draws
// `RandomRanged(0, 99)` first (`ares_the_choice_draws_a_percent`).
#[test]
fn the_choosers_match_the_original() {
    for (number, row) in rows("choosers").iter().enumerate() {
        let context = format!("{} chooser row {number}", row["kind"]);
        let teams = row["teams"].as_array().unwrap();
        let types = row["types"].as_array().unwrap();
        let tallied: Vec<(i32, Vec<usize>)> = events(row, "needed")
            .into_iter()
            .map(|asked| {
                let team = &teams[index(&asked[1])];
                // A needed type of another class (`["other", n]`) is not
                // this chooser's.
                let needed = team["needed"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_u64)
                    .map(|class_index| class_index as usize)
                    .collect();
                (dword(&team["created"]), needed)
            })
            .collect();
        let objects = row["objects"].as_array().unwrap();
        let mut asked_recruitable = Vec::new();
        let mut asked_can_build = Vec::new();
        let candidates = tally(
            types.len(),
            tallied,
            objects
                .iter()
                .enumerate()
                .map(|(slot, object)| (index(&object[0]), &[][..], slot)),
            |slot| {
                asked_recruitable.push(slot);
                flag(&objects[slot][1])
            },
            dword(&row["money"]),
            |class_index| {
                asked_can_build.push(class_index);
                match dword(&types[class_index][0]) {
                    0 => CanBuild::No,
                    1 => CanBuild::Yes,
                    -1 => CanBuild::AtLimit,
                    other => panic!("CanBuild answers {other}"),
                }
            },
            |class_index| dword(&types[class_index][1]),
        );
        let native_can_build: Vec<usize> = events(row, "can_build")
            .into_iter()
            .map(|asked| index(&asked[1]))
            .collect();
        let native_recruitable: Vec<usize> = events(row, "recruitable")
            .into_iter()
            .map(|asked| index(&asked[1]))
            .collect();
        assert_eq!(
            asked_recruitable, native_recruitable,
            "{context}: IsRecruitable"
        );
        assert_eq!(asked_can_build, native_can_build, "{context}: CanBuild");
        let fill = dword(&row["fill"][index(&row["difficulty"])]);
        let mut draws = Draws::new(row);
        let choice = pick(&candidates, fill, false, |low, high| draws.draw(low, high));
        assert_eq!(draws.asked(), native_draws(row), "{context}: draws");
        assert_eq!(choice.unwrap_or(-1), dword(&row["choice"]), "{context}");
    }
}

/// The executed gate (`0x004FEE59..0x004FEE89`) at the boundary draws of
/// each `FillEarliestTeamProbability`, the stock 100 among them: the earliest
/// team's type exactly when the native compare falls through.
#[test]
fn the_fill_earliest_gate_takes_the_native_draws() {
    let corpus = crate::test_fixture::json("tools/unit_draw_oracle.json");
    // The earliest team needs type 4; type 7 has the greater need.
    let candidates = [
        Candidate {
            index: 4,
            need: 1,
            earliest: 10,
        },
        Candidate {
            index: 7,
            need: 2,
            earliest: 20,
        },
    ];
    for row in corpus["fill_earliest"].as_array().unwrap() {
        let fill = dword(&row["fill_percent"]);
        let roll = dword(&row["draw"]);
        let mut draws = [roll, 0].into_iter();
        let choice = pick(&candidates, fill, false, |_, _| draws.next().unwrap());
        let earliest = row["earliest"].as_bool().unwrap();
        assert_eq!(
            choice,
            Some(if earliest { 4 } else { 7 }),
            "{fill}%, draw {roll:#x}"
        );
    }
}

#[test]
fn the_harvester_branch_matches_the_original() {
    let mut sim = Simulation::new();
    let name = sim.interner.intern("H0");
    for (number, row) in rows("harvester").iter().enumerate() {
        let mut house = HouseState::new(name, 0, None, flag(&row["human"]), 0, dword(&row["tech"]));
        house.set_player_control_for_test(flag(&row["control"]));
        // The fixture's harvester is vehicle 7; its refinery undeploys into
        // vehicle 9.
        let facts = HarvesterFacts {
            harvester: (flag(&row["harvester"]) && flag(&row["owned"]))
                .then(|| (7, dword(&row["harvester_tech"]))),
            refinery: flag(&row["refinery"]).then(|| flag(&row["undeploys"]).then_some(9)),
            gatherers: dword(&row["gatherers"]),
            destinations: dword(&row["destinations"]),
            harvesters_per_refinery: dword(&row["per_refinery"]),
            slave_miners: dword(&row["slave_miners"]),
            current_iq: dword(&row["iq"]),
            iq_harvester: dword(&row["iq_harvester"]),
            no_ore: flag(&row["no_ore"]),
            human: house.is_controlled_by_human(
                crate::sim::scenario_session::ScenarioGameMode::from_game_mode(dword(
                    &row["game_mode"],
                ))
                .stock_rule_policy(None),
            ),
            tech_level: house.tech_level(),
        };
        for ares in [false, true] {
            // Ares 10023410 compares the TechLevels signed.
            if ares
                && let Some((_, harvester_tech)) = facts.harvester
                && ((harvester_tech as u32) <= (facts.tech_level as u32))
                    != (harvester_tech <= facts.tech_level)
            {
                continue;
            }
            let decision = harvester_decision(&facts, ares);
            assert_eq!(
                decision.unwrap_or(-1),
                dword(&row["choice"]),
                "harvester row {number}, ares {ares}"
            );
            // Past the branch, the team pass (no candidates here) draws once.
            assert_eq!(
                native_draws(row).len(),
                usize::from(decision.is_none()),
                "harvester row {number}: draws"
            );
        }
    }
}

/// Ares 100216A0: the first draw is `RandomRanged(0, 99)`, below
/// `FillEarliestTeamProbability` the earliest team's type (4), else a second
/// draw among the most needed (7); and 10023410 admits a harvester with a
/// negative TechLevel, which gamemd's unsigned compare refuses.
#[test]
fn ares_the_choice_draws_a_percent() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let candidates = [
        Candidate {
            index: 4,
            need: 1,
            earliest: 10,
        },
        Candidate {
            index: 7,
            need: 2,
            earliest: 20,
        },
    ];
    for (roll, choice) in [(49, 4), (50, 7)] {
        let mut asked = Vec::new();
        let mut draws = [roll, 0].into_iter();
        let picked = pick(&candidates, 50, true, |low, high| {
            asked.push((low, high));
            draws.next().unwrap()
        });
        assert_eq!(picked, Some(choice), "draw {roll}");
        assert_eq!(asked[0], (0, 99));
    }
    let facts = HarvesterFacts {
        harvester: Some((7, -1)),
        refinery: Some(None),
        gatherers: 0,
        destinations: 1,
        harvesters_per_refinery: 2,
        slave_miners: 0,
        current_iq: 5,
        iq_harvester: 0,
        no_ore: false,
        human: false,
        tech_level: 10,
    };
    assert_eq!(harvester_decision(&facts, true), Some(7));
}

/// A state saved before the NPSE naval slot existed keeps its land channel and
/// loads the naval one as "no choice".
#[test]
fn a_saved_state_without_the_naval_slot_loads_as_none() {
    let choices: HouseAiUnitChoices =
        serde_json::from_str(r#"{"unit":0,"infantry":-1,"aircraft":-1}"#).unwrap();
    assert_eq!(choices.get(UnitChoiceKind::Unit), 0);
    assert_eq!(choices.get(UnitChoiceKind::NavalUnit), -1);
    let round_trip: HouseAiUnitChoices =
        serde_json::from_str(&serde_json::to_string(&choices).unwrap()).unwrap();
    assert_eq!(round_trip, choices);
    let mut restarted = choices;
    restarted.set(UnitChoiceKind::NavalUnit, 1);
    restarted.clear_all();
    assert_eq!(restarted.get(UnitChoiceKind::Unit), -1);
    assert_eq!(
        restarted.get(UnitChoiceKind::NavalUnit),
        1,
        "native restart preserves an unconsumed naval choice"
    );
}

/// NPSE 2.0 House Update C33AB0 asks both channels without a shipyard
/// gate; both calls share the harvester return at C339D0..C33A34. The
/// fixture's `DisableParallelAIQueues=no` is the NPatch key that turns the
/// per-game switch on.
#[test]
fn naval_choice_runs_the_shared_harvester_branch_without_a_shipyard() {
    use crate::rules::ini_parser::IniFile;

    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[General]\nDisableParallelAIQueues=no\nHarvesterUnit=SHIP\n\
         AISlaveMinerNumber=1,1,1\n\
         [IQ]\nHarvester=0\n[Countries]\n0=AI\n[AI]\nSide=GDI\n\
         [VehicleTypes]\n0=SHIP\n[SHIP]\nOwner=AI\nNaval=yes\nTechLevel=1\n",
    ))
    .unwrap();
    assert!(
        rules.npatch(),
        "the fixture's NPatch key turns the switch on"
    );
    let mut sim = Simulation::with_seed(39);
    let owner = sim.interner.intern("AI");
    sim.houses
        .register(HouseState::new(owner, 0, Some(owner), false, 1_000, 10));
    crate::sim::ai_base_building::update_production_choices(
        sim.playfield_bounds(),
        sim.playfield_size_height(),
        sim.object_placement_scope_depth(),
        &sim.substrate,
        &sim.interner,
        &sim.type_tech_levels,
        &sim.production,
        &sim.terrain_objects,
        &sim.session,
        &sim.debug_tools,
        &mut sim.scenario_rng,
        &*sim.team_script_vm,
        &mut sim.houses,
        sim.map.zone_grid.as_ref(),
        sim.map.path_grid.as_deref(),
        sim.map.resolved_terrain.as_ref(),
        sim.map.overlay_grid.as_ref(),
        &sim.power_states,
        &sim.trigger_runtime,
        &sim.ext_modules,
        &rules,
        owner,
        None,
    );
    let choices = sim.houses[&owner].ai_unit_choices();
    assert_eq!(choices.get(UnitChoiceKind::Unit), -1);
    assert_eq!(choices.get(UnitChoiceKind::NavalUnit), 0);
}

/// Original RA2 rules (`-ra2`) for country `Comp`: harvester HARV, `[AI]
/// BuildRefinery=REF,REF2` and a scalar `HarvestersPerRefinery=3`.
fn ra2_harvester_rules() -> RuleSet {
    use crate::rules::ini_parser::IniFile;

    let ini = IniFile::from_str(
        "[General]\nHarvesterUnit=HARV\nHarvestersPerRefinery=3\n\
         [IQ]\nHarvester=0\n[Countries]\n0=Comp\n[Comp]\nSide=GDI\n\
         [AI]\nBuildRefinery=REF,REF2\n\
         [VehicleTypes]\n0=MCV\n1=HARV\n[HARV]\nOwner=Comp\nTechLevel=1\n\
         [BuildingTypes]\n0=REF\n1=REF2\n[REF]\nOwner=Comp\n[REF2]\nOwner=Comp\n",
    );
    crate::util::ra2_launch::set_override(true);
    let rules = RuleSet::from_ini(&ini);
    crate::util::ra2_launch::clear_override();
    rules.unwrap()
}

/// The Unit choice house `Comp`'s chooser block makes at `frame` with
/// `harvesters` HARV and one REF2 on the map.
fn chooser_block_unit_choice(rules: &RuleSet, frame: u32, harvesters: i32) -> i32 {
    let mut sim = Simulation::with_seed(5);
    let owner = sim.interner.intern("Comp");
    let harvester = sim.interner.intern("HARV");
    let refinery = sim.interner.intern("REF2");
    sim.session.set_binary_frame_for_test(frame);
    let house = sim
        .houses
        .register(HouseState::new(owner, 0, Some(owner), false, 1_000, 10));
    let tracking = house.tracking_mut_for_test();
    tracking.set_active_for_test(EntityCategory::Unit, harvester, harvesters);
    tracking.set_active_for_test(EntityCategory::Structure, refinery, 1);
    crate::sim::ai_base_building::update_production_choices(
        sim.playfield_bounds(),
        sim.playfield_size_height(),
        sim.object_placement_scope_depth(),
        &sim.substrate,
        &sim.interner,
        &sim.type_tech_levels,
        &sim.production,
        &sim.terrain_objects,
        &sim.session,
        &sim.debug_tools,
        &mut sim.scenario_rng,
        &*sim.team_script_vm,
        &mut sim.houses,
        sim.map.zone_grid.as_ref(),
        sim.map.path_grid.as_deref(),
        sim.map.resolved_terrain.as_ref(),
        sim.map.overlay_grid.as_ref(),
        &sim.power_states,
        &sim.trigger_runtime,
        &sim.ext_modules,
        rules,
        owner,
        None,
    );
    sim.houses[&owner]
        .ai_unit_choices()
        .get(UnitChoiceKind::Unit)
}

/// Original RA2's harvester branch (game.exe `0x004E9C90`): one
/// `HarvestersPerRefinery=` for every difficulty (the house plays Normal)
/// against its on-map HARV and its first two BuildRefinery= buildings.
#[test]
fn ra2_keeps_harvesters_per_refinery_on_the_map() {
    let rules = ra2_harvester_rules();
    assert_eq!(rules.ra2_harvesters_per_refinery, 3);
    assert_eq!(chooser_block_unit_choice(&rules, 0, 2), 1, "2 < 3 * 1");
    assert_eq!(chooser_block_unit_choice(&rules, 0, 3), -1, "3 = 3 * 1");
}

/// Original RA2's chooser block runs every frame (`HouseClass::AI @
/// 0x004E4110`, `0x004E4C23..0x004E4DE9`); gamemd's every eighth.
#[test]
fn ra2_chooses_production_on_every_frame() {
    let mut rules = ra2_harvester_rules();
    assert_eq!(chooser_block_unit_choice(&rules, 1, 2), 1);
    rules.set_ra2_for_test(false);
    assert_eq!(chooser_block_unit_choice(&rules, 1, 2), -1);
}

#[test]
fn smart_macro_defers_harvester_behavior_and_isolation() {
    use crate::rules::vera_ai::AiProfile;
    use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size};
    use crate::sim::house_state::HouseDifficulty;

    let rules = RuleSet::from_ini(&clear_ground_ini(
        "[General]\nHarvesterUnit=HARV\nHarvestersPerRefinery=2,2,2\n\
         [IQ]\nHarvester=0\n\
         [AI]\nBuildRefinery=NAREFN\n\
         [Countries]\n0=Russians\n1=Americans\n\
         [Russians]\nSide=Nod\n[Americans]\nSide=GDI\n\
         [Warheads]\n0=AP\n[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [120mm]\nDamage=90\nROF=60\nRange=5\nWarhead=AP\nProjectile=SHELL\n[SHELL]\nAG=yes\n\
         [VehicleTypes]\n0=HTNK\n1=HARV\n\
         [HTNK]\nStrength=400\nCost=900\nSpeed=6\nOwner=Russians\nTechLevel=1\nPrimary=120mm\n\
         [HARV]\nStrength=600\nCost=1400\nSpeed=4\nOwner=Russians\nTechLevel=1\nHarvester=yes\nResourceGatherer=yes\n\
         [BuildingTypes]\n0=NAREFN\n1=NAWEAP\n\
         [NAREFN]\nStrength=900\nCost=2000\nOwner=Russians\nTechLevel=1\nRefinery=yes\n\
         [NAWEAP]\nStrength=1000\nCost=2000\nOwner=Russians\nTechLevel=1\nFactory=UnitType\n",
    ))
    .unwrap();

    let mut sim = rival_arena_with_size(&rules, 71, 48);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let owner = sim.interner.get("Russians").unwrap();
    let ref_idx = rules.object("NAREFN").unwrap().base_plan_type_index;
    let harv_idx = rules
        .type_array_index(ObjectCategory::Vehicle, "HARV")
        .unwrap();

    {
        let house = sim.houses.get_mut(&owner).unwrap();
        house.set_country_for_test(Some(owner));
        house.set_difficulty_for_test(HouseDifficulty::Hard);
        house.play_ai_profile(AiProfile::Vera, &rules, 0, 0);
        house.economy_mut().add_credits(2_000);
        house.ai_production_mut().set_for_test(0, ref_idx, true);
    }
    sim.spawn_object("NAREFN", "Russians", 8, 8, 0, &rules)
        .unwrap();

    let defers = |sim: &Simulation| {
        smart_macro_defers_harvester(
            &sim.substrate.entities,
            &sim.interner,
            &sim.production,
            &sim.houses,
            &rules,
            owner,
            harv_idx,
        )
    };

    // 0 gatherers: never defer (emergency economy recovery), even with refinery chosen.
    assert!(
        !defers(&sim),
        "must never defer harvester when the house has zero gatherers"
    );

    // 1 gatherer + chosen refinery (cost 2000) + harvester (1400): defers at 2000, allows at 3400.
    sim.spawn_object("HARV", "Russians", 12, 8, 0, &rules)
        .unwrap();
    assert!(
        defers(&sim),
        "1 gatherer with chosen refinery and 2000 credits must defer harvester"
    );
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .economy_mut()
        .add_credits(1_400);
    assert!(
        !defers(&sim),
        "1 gatherer with credits covering both chosen refinery and harvester must not defer"
    );

    // 1 gatherer + commander.wanted_building() == refinery (not yet chosen): still defers,
    // UNLESS the refinery's BasePlanNode already reached FAILED_SITES retries.
    {
        let house = sim.houses.get_mut(&owner).unwrap();
        house.economy_mut().spend_money(1_400);
        house.ai_production_mut().clear_building_choice();
        house
            .vera_commander_mut()
            .unwrap()
            .set_wanted_building_for_test(Some(ref_idx));
    }
    assert!(
        defers(&sim),
        "1 gatherer with wanted_building refinery must defer to prevent refinery/harvester deadlock"
    );
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![crate::sim::base_plan::BasePlanNode {
            type_or_control: ref_idx,
            packed_cell: 0,
            filled: false,
            retry_count: crate::sim::commander_state::FAILED_SITES,
        }]);
    assert!(
        !defers(&sim),
        "1 gatherer must NOT defer when wanted_building refinery has exhausted FAILED_SITES"
    );
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(Vec::new());

    // 2 gatherers: wanted_building alone does NOT defer once combat_vehicles >= gatherers,
    // but combat_vehicles < gatherers DOES defer when cash < 2 * harvester_cost (2800).
    sim.spawn_object("HARV", "Russians", 14, 8, 0, &rules)
        .unwrap();
    assert!(
        defers(&sim),
        "2 gatherers with 0 combat vehicles and 2000 credits (< 2800) must defer extra harvester"
    );
    sim.spawn_object("HTNK", "Russians", 16, 8, 0, &rules)
        .unwrap();
    sim.spawn_object("HTNK", "Russians", 18, 8, 0, &rules)
        .unwrap();
    assert!(
        !defers(&sim),
        "2 gatherers with 2 combat vehicles must not be deferred solely by wanted_building refinery"
    );

    // 2 gatherers + Plan::reserve = 1500: defers at 2000 (< 1500 + 1400), allows at 2900.
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .vera_commander_mut()
        .unwrap()
        .plan_mut_for_test()
        .reserve = 1_500;
    assert!(
        defers(&sim),
        "2 gatherers must respect commander Plan::reserve"
    );
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .economy_mut()
        .add_credits(900);
    assert!(
        !defers(&sim),
        "2 gatherers with credits >= reserve + harvester_cost must not defer"
    );

    // Strict isolation: Original AI never defers, and Normal VERA AI (`plays_commander == false`)
    // skips the commander filter in `choose`.
    {
        let house = sim.houses.get_mut(&owner).unwrap();
        house.economy_mut().spend_money(1_500);
        house.ai_production_mut().set_for_test(0, ref_idx, true);
        house.play_ai_profile(AiProfile::Original, &rules, 0, 0);
    }
    assert!(
        !defers(&sim),
        "Original AI must never be deferred by smart_macro_defers_harvester"
    );
    {
        let house = sim.houses.get_mut(&owner).unwrap();
        house.set_difficulty_for_test(HouseDifficulty::Normal);
        house.play_ai_profile(AiProfile::Vera, &rules, 0, 0);
        assert!(
            !house.plays_commander(),
            "VERA Normal difficulty does not run the commander"
        );
    }
}

#[test]
fn a_considered_type_covers_the_need_it_is_listed_as() {
    let candidates = tally(
        2,
        [(0, vec![1])],
        [(0, &[1][..], ())],
        |_| true,
        100,
        |_| CanBuild::Yes,
        |_| 0,
    );
    assert!(
        candidates.is_empty(),
        "an existing type considered as the needed type satisfies it"
    );
}

#[test]
fn the_exact_type_wins_before_the_considered_list() {
    let candidates = tally(
        3,
        [(0, vec![0, 1])],
        [(0, &[1][..], ())],
        |_| true,
        100,
        |_| CanBuild::Yes,
        |_| 0,
    );
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.index)
            .collect::<Vec<_>>(),
        [1],
        "the object covers its own type before the listed one"
    );
}

#[test]
fn the_considered_list_is_tried_in_ini_order() {
    let candidates = tally(
        3,
        [(0, vec![1, 2])],
        [(0, &[2, 1][..], ())],
        |_| true,
        100,
        |_| CanBuild::Yes,
        |_| 0,
    );
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.index)
            .collect::<Vec<_>>(),
        [1],
        "the first listed type with need left is covered; the later one stays"
    );
}

#[test]
fn doctrine_unit_choice_picks_top_scored_shortlist_deterministically() {
    // Score 300 wins outright over scores below 85% (255).
    let clear_winner = [(0, 120), (1, 300), (2, 200)];
    assert_eq!(pick_best_doctrine_unit_index(&clear_winner, |_, _| 0), Some(1));

    // Within 85% band (300 and 270), draw selects among top shortlist cleanly.
    let close_pair = [(0, 100), (4, 300), (7, 270), (9, 240)];
    assert_eq!(pick_best_doctrine_unit_index(&close_pair, |_, _| 0), Some(4));
    assert_eq!(pick_best_doctrine_unit_index(&close_pair, |_, _| 1), Some(7));
    assert_eq!(pick_best_doctrine_unit_index(&[], |_, _| 0), None);
}

#[test]
fn doctrine_choice_stops_producing_when_teams_need_nothing() {
    use crate::rules::ini_parser::IniFile;

    let ini = IniFile::from_str(
        "[General]\n\
         [Countries]\n0=Americans\n\
         [VehicleTypes]\n0=MTNK\n1=SREF\n\
         [MTNK]\nOwner=Americans\nCost=700\nTechLevel=1\n\
         [SREF]\nOwner=Americans\nCost=1200\nTechLevel=1\n",
    );
    let rules = RuleSet::from_ini(&ini).unwrap();
    let mut interner = StringInterner::default();
    let owner = interner.intern("AllyAI_1");
    let country = interner.intern("Americans");
    let mut houses = Houses::default();
    houses.register(HouseState::new(owner, 0, Some(country), false, 50_000, 10));
    let debug_tools = DebugTools::default();
    let preset = crate::sim::ai_doctrine::find_doctrine_preset("allied_mirage_prism")
        .expect("preset exists");
    let mut rng = SimRng::new(1);

    // Empty team candidates => must return None (production brake engaged).
    assert_eq!(
        doctrine_choice_from_candidates(
            &[],
            &debug_tools,
            &mut rng,
            &houses,
            &rules,
            owner,
            UnitChoiceKind::Unit,
            preset,
        ),
        None
    );

    // Non-empty team candidates => steers selection toward the preset's preferred unit (`SREF`).
    let needed = [
        Candidate {
            index: 0,
            need: 1,
            earliest: 10,
        },
        Candidate {
            index: 1,
            need: 1,
            earliest: 10,
        },
    ];
    assert_eq!(
        doctrine_choice_from_candidates(
            &needed,
            &debug_tools,
            &mut rng,
            &houses,
            &rules,
            owner,
            UnitChoiceKind::Unit,
            preset,
        ),
        Some(1)
    );
}

#[test]
fn exact_ratio_deficit_scheduler_hits_3_2_3_2_and_prioritizes_unique_hero_and_enforces_unit_caps() {
    use crate::rules::ini_parser::IniFile;
    use crate::sim::ai_doctrine::{
        AiDeployShieldHunter, AiDoctrinePreset, AiPresetExt, AiRatioItem, AiRoleWeights,
        AiTacticalStyle, AiTechTempo, AiUnitCap,
    };
    use crate::sim::cheats::DebugSessionContext;

    static EXT_RATIO: AiPresetExt = AiPresetExt {
        strict_queues: true,
        infantry_queue: &[
            AiRatioItem {
                type_id: "CUSTOM_INF_A",
                weight: 9,
            },
            AiRatioItem {
                type_id: "CUSTOM_HERO_INF",
                weight: 3,
            },
        ],
        vehicle_queue: &[
            AiRatioItem {
                type_id: "CUSTOM_TANK_A",
                weight: 3,
            },
            AiRatioItem {
                type_id: "CUSTOM_TANK_B",
                weight: 2,
            },
            AiRatioItem {
                type_id: "CUSTOM_TANK_C",
                weight: 3,
            },
            AiRatioItem {
                type_id: "CUSTOM_TANK_D",
                weight: 2,
            },
        ],
        aircraft_queue: &[
            AiRatioItem {
                type_id: "CUSTOM_ZERO_DPS_HELI",
                weight: 10,
            },
            AiRatioItem {
                type_id: "CUSTOM_JET_A",
                weight: 2,
            },
        ],
        naval_queue: &[AiRatioItem {
            type_id: "CUSTOM_SHIP_ATK",
            weight: 4,
        }],
        unit_caps: &[
            AiUnitCap {
                type_id: "CUSTOM_ZERO_DPS_HELI",
                max_alive: 2,
            },
            AiUnitCap {
                type_id: "CUSTOM_SHIP_ATK",
                max_alive: 3,
            },
        ],
        deploy_shield_hunters: &[AiDeployShieldHunter {
            attack_type: "CUSTOM_SHIP_ATK",
            shield_type: "CUSTOM_SHIP_SHD",
            engage_range_leptons: 2048,
            shield_hp_pct: 50,
        }],
        ..AiPresetExt::EMPTY
    };
    static PRESET_RATIO: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_synth_ratio",
        name_zh: "测试精确配比",
        side_index: 0,
        country_hint: "Americans",
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 40, 20, 20, 20, 20, 10),
        attack_threshold: 6,
        ext: &EXT_RATIO,
    };

    let ini = IniFile::from_str(
        "[Sides]\nGDI=Americans\n\
         [Countries]\n0=Americans\n[Americans]\nSide=GDI\n\
         [Weapons]\n0=MainCannon\n1=FreezeBeam\n\
         [Warheads]\n0=AP\n1=FreezeWH\n\
         [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [FreezeWH]\nVerses=0%,0%,0%,0%,0%,0%,0%,0%,0%,0%,0%\n\
         [MainCannon]\nDamage=50\nROF=40\nRange=6\nWarhead=AP\n\
         [FreezeBeam]\nDamage=0\nROF=30\nRange=5\nWarhead=FreezeWH\n\
         [BuildingTypes]\n0=CUSTOM_BARR\n1=CUSTOM_WF\n2=CUSTOM_AIR\n3=CUSTOM_SYARD\n\
         [CUSTOM_BARR]\nOwner=Americans\nFactory=InfantryType\nTechLevel=1\nStrength=600\nFoundation=2x2\n\
         [CUSTOM_WF]\nOwner=Americans\nFactory=UnitType\nTechLevel=1\nStrength=900\nFoundation=2x2\n\
         [CUSTOM_AIR]\nOwner=Americans\nFactory=AircraftType\nHelipad=yes\nNumberOfDocks=8\nTechLevel=1\nStrength=800\nFoundation=2x2\n\
         [CUSTOM_SYARD]\nOwner=Americans\nFactory=UnitType\nNaval=yes\nTechLevel=1\nStrength=900\nFoundation=2x2\n\
         [InfantryTypes]\n0=CUSTOM_INF_A\n1=CUSTOM_HERO_INF\n\
         [CUSTOM_INF_A]\nOwner=Americans\nPrerequisite=CUSTOM_BARR\nPrimary=MainCannon\nCost=200\nTechLevel=1\nStrength=120\nSpeed=4\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_HERO_INF]\nOwner=Americans\nPrerequisite=CUSTOM_BARR\nPrimary=MainCannon\nCost=1500\nTechLevel=7\nBuildLimit=1\nStrength=350\nSpeed=5\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
         [VehicleTypes]\n0=CUSTOM_TANK_A\n1=CUSTOM_TANK_B\n2=CUSTOM_TANK_C\n3=CUSTOM_TANK_D\n4=CUSTOM_SHIP_ATK\n5=CUSTOM_SHIP_SHD\n\
         [CUSTOM_TANK_A]\nOwner=Americans\nPrerequisite=CUSTOM_WF\nPrimary=MainCannon\nCost=800\nTechLevel=2\nStrength=400\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_TANK_B]\nOwner=Americans\nPrerequisite=CUSTOM_WF\nPrimary=MainCannon\nCost=900\nTechLevel=3\nStrength=350\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_TANK_C]\nOwner=Americans\nPrerequisite=CUSTOM_WF\nPrimary=MainCannon\nCost=1200\nTechLevel=5\nStrength=500\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_TANK_D]\nOwner=Americans\nPrerequisite=CUSTOM_WF\nPrimary=MainCannon\nCost=1100\nTechLevel=6\nStrength=320\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_SHIP_ATK]\nOwner=Americans\nPrerequisite=CUSTOM_SYARD\nPrimary=MainCannon\nCanPassiveAquire=no\nNaval=yes\nCost=1000\nTechLevel=3\nStrength=500\nSpeed=6\nLocomotor={2BEA74E1-7CCA-11d3-BEAA-00104B62A16C}\n\
         [CUSTOM_SHIP_SHD]\nOwner=Americans\nNaval=yes\nCost=1000\nTechLevel=-1\nStrength=500\nSpeed=6\nLocomotor={2BEA74E1-7CCA-11d3-BEAA-00104B62A16C}\n\
         [AircraftTypes]\n0=CUSTOM_ZERO_DPS_HELI\n1=CUSTOM_JET_A\n\
         [CUSTOM_ZERO_DPS_HELI]\nOwner=Americans\nPrerequisite=CUSTOM_AIR\nPrimary=FreezeBeam\nCost=1100\nTechLevel=4\nStrength=250\nSpeed=10\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_JET_A]\nOwner=Americans\nPrerequisite=CUSTOM_AIR\nPrimary=MainCannon\nCost=1200\nTechLevel=4\nStrength=260\nSpeed=12\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
         [Clear]\nBuildable=yes\n",
    );
    let rules = RuleSet::from_ini(&ini).unwrap();
    let mut sim = Simulation::new();
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);

    let owner = sim.interner.intern("AllyAI_1");
    let country = sim.interner.intern("Americans");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 90_000, 10));
    sim.debug_tools.helper_ai_houses.push(owner);
    let _guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
        owner,
        &PRESET_RATIO,
    );

    sim.spawn_object("CUSTOM_BARR", "AllyAI_1", 10, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_WF", "AllyAI_1", 14, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_AIR", "AllyAI_1", 18, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_SYARD", "AllyAI_1", 22, 10, 0, &rules)
        .unwrap();
    sim.houses.get_mut(&owner).unwrap().add_airport_docks(8);

    // 1. Hero (`BuildLimit=1`) at count 0 is prioritized ahead of weight-9 infantry!
    let hero_idx = rules
        .type_array_index(ObjectCategory::Infantry, "CUSTOM_HERO_INF")
        .unwrap();
    let inf_a_idx = rules
        .type_array_index(ObjectCategory::Infantry, "CUSTOM_INF_A")
        .unwrap();
    let first_inf = dynamic_ai_doctrine_choice(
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
        &PRESET_RATIO,
        0,
        48,
        false,
    );
    assert_eq!(first_inf, Some(hero_idx), "BuildLimit=1 hero at count 0 must be picked first");
    sim.spawn_object("CUSTOM_HERO_INF", "AllyAI_1", 10, 14, 0, &rules)
        .unwrap();
    let second_inf = dynamic_ai_doctrine_choice(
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
        &PRESET_RATIO,
        1,
        48,
        false,
    );
    assert_eq!(second_inf, Some(inf_a_idx), "once hero is at BuildLimit=1, regular squad trains");

    // 2. 10 vehicle picks mathematically hit exact 3:2:3:2 counts!
    let mut counts = [0usize; 4];
    for step in 0..10 {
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
            UnitChoiceKind::Unit,
            &PRESET_RATIO,
            step,
            48,
            false,
        )
        .expect("buildable vehicle in queue");
        counts[picked as usize] += 1;
        let ty_id = rules.type_array_at(ObjectCategory::Vehicle, picked).unwrap().id.clone();
        sim.spawn_object(&ty_id, "AllyAI_1", 12 + (step as u16), 16, 0, &rules)
            .unwrap();
    }
    assert_eq!(counts, [3, 2, 3, 2], "deficit scheduler must yield exact 3:2:3:2 ratio");

    // 3. 0-damage whitelisted aircraft bypasses low-DPS filter AND stops strictly at `max_alive = 2`.
    let heli_obj = rules.object("CUSTOM_ZERO_DPS_HELI").unwrap();
    assert!(
        is_excluded_non_combat_unit_choice(heli_obj, 4, &rules),
        "0-DPS helicopter is excluded when not whitelisted"
    );
    assert!(
        !is_excluded_non_combat_unit_choice_for_preset(heli_obj, 4, &rules, Some(&PRESET_RATIO)),
        "0-DPS helicopter in aircraft_queue must NEVER be excluded"
    );
    let heli_idx = rules
        .type_array_index(ObjectCategory::Aircraft, "CUSTOM_ZERO_DPS_HELI")
        .unwrap();
    let jet_idx = rules
        .type_array_index(ObjectCategory::Aircraft, "CUSTOM_JET_A")
        .unwrap();
    // Exact deficit sequence for 10:2 with `max_alive=2` on `CUSTOM_ZERO_DPS_HELI`:
    // - Pick 0 at (0,0): 0/10 == 0/2 -> HELI (tie-break by queue order) => (1,0)
    // - Pick 1 at (1,0): 0/2 = 0.0 < 1/10 = 0.1 -> JET_A => (1,1)
    // - Pick 2 at (1,1): 1/10 = 0.1 < 1/2 = 0.5 -> HELI => (2,1) (hits max_alive=2!)
    // - Pick 3 at (2,1): 2/10 = 0.2 < 1/2 = 0.5 would pick HELI, but max_alive=2 switches to JET_A!
    let expected_air = [heli_idx, jet_idx, heli_idx, jet_idx];
    for (i, &exp_idx) in expected_air.iter().enumerate() {
        let pick_air = dynamic_ai_doctrine_choice(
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
            &PRESET_RATIO,
            10 + i,
            48,
            false,
        );
        assert_eq!(
            pick_air,
            Some(exp_idx),
            "air pick {i}: expected {exp_idx}, got {pick_air:?}"
        );
        let air_id = rules
            .type_array_at(ObjectCategory::Aircraft, exp_idx)
            .unwrap()
            .id
            .clone();
        sim.spawn_object(&air_id, "AllyAI_1", 18 + (i as u16), 14, 0, &rules)
            .unwrap();
    }

    // 4. `deploy_shield_hunters` partner form (`CUSTOM_SHIP_SHD`) counts toward `CUSTOM_SHIP_ATK` cap (3)!
    sim.spawn_object("CUSTOM_SHIP_ATK", "AllyAI_1", 24, 14, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_SHIP_SHD", "AllyAI_1", 25, 14, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_SHIP_SHD", "AllyAI_1", 26, 14, 0, &rules)
        .unwrap();
    let ship_capped = dynamic_ai_doctrine_choice(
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
        &PRESET_RATIO,
        15,
        48,
        false,
    );
    assert_eq!(
        ship_capped, None,
        "1 attack form + 2 shield forms must satisfy max_alive=3 for deploy_shield_hunters pair"
    );
}

#[test]
fn strict_queues_produces_zero_ground_units_before_tech_unlock_and_burst1000_skips_t1_fodder() {
    use crate::rules::ini_parser::IniFile;
    use crate::rules::vera_ai::AiProfile;
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiPresetExt, AiProdSpeed, AiRatioItem, AiRoleWeights, AiTacticalStyle,
        AiTechTempo,
    };
    use crate::sim::cheats::DebugSessionContext;
    use crate::sim::house_state::HouseDifficulty;

    static EXT_AIR_STRICT: AiPresetExt = AiPresetExt {
        strict_queues: true,
        infantry_queue: &[AiRatioItem {
            type_id: "CUSTOM_FLY_INF",
            weight: 10,
        }],
        vehicle_queue: &[AiRatioItem {
            type_id: "CUSTOM_FLY_VEH",
            weight: 10,
        }],
        ..AiPresetExt::EMPTY
    };
    static PRESET_AIR_STRICT: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_synth_air_strict",
        name_zh: "测试空军严格队列",
        side_index: 0,
        country_hint: "Americans",
        style: AiTacticalStyle::MassAirAndFlyingArmor,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(10, 10, 10, 10, 20, 50, 50, 10),
        attack_threshold: 6,
        ext: &EXT_AIR_STRICT,
    };

    let ini = IniFile::from_str(
        "[General]\nHarvesterUnit=CUSTOM_HARV\nHarvestersPerRefinery=2,2,2\n\
         [AI]\nBuildRefinery=CUSTOM_REFN\nBuildTech=CUSTOM_TECH\n\
         [Sides]\nGDI=Americans\n[Countries]\n0=Americans\n[Americans]\nSide=GDI\n\
         [Weapons]\n0=GunW\n[Warheads]\n0=AP\n\
         [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [GunW]\nDamage=40\nROF=35\nRange=6\nWarhead=AP\n\
         [BuildingTypes]\n0=CUSTOM_BARR\n1=CUSTOM_WF\n2=CUSTOM_REFN\n3=CUSTOM_TECH\n\
         [CUSTOM_BARR]\nOwner=Americans\nFactory=InfantryType\nTechLevel=1\nStrength=600\nFoundation=2x2\n\
         [CUSTOM_WF]\nOwner=Americans\nFactory=UnitType\nTechLevel=1\nStrength=900\nFoundation=2x2\n\
         [CUSTOM_REFN]\nOwner=Americans\nRefinery=yes\nResourceDestination=yes\nTechLevel=1\nStrength=800\nFoundation=2x2\n\
         [CUSTOM_TECH]\nOwner=Americans\nTechLevel=6\nStrength=800\nFoundation=2x2\n\
         [InfantryTypes]\n0=CUSTOM_GND_INF\n1=CUSTOM_FLY_INF\n\
         [CUSTOM_GND_INF]\nOwner=Americans\nPrerequisite=CUSTOM_BARR\nPrimary=GunW\nCost=100\nTechLevel=1\nStrength=100\nSpeed=4\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_FLY_INF]\nOwner=Americans\nPrerequisite=CUSTOM_BARR,CUSTOM_TECH\nPrimary=GunW\nJumpJet=yes\nLocomotor={92612C46-F71F-11d1-AC9F-006008055BB5}\nCost=600\nTechLevel=5\nStrength=130\nSpeed=8\n\
         [VehicleTypes]\n0=CUSTOM_HARV\n1=CUSTOM_FODDER_TANK\n2=CUSTOM_ELITE_MBT\n3=CUSTOM_FLY_VEH\n\
         [CUSTOM_HARV]\nOwner=Americans\nPrerequisite=CUSTOM_WF\nHarvester=yes\nResourceGatherer=yes\nCost=1000\nTechLevel=1\nStrength=600\nSpeed=5\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_FODDER_TANK]\nOwner=Americans\nPrerequisite=CUSTOM_WF\nPrimary=GunW\nCost=500\nTechLevel=2\nStrength=250\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_ELITE_MBT]\nOwner=Americans\nPrerequisite=CUSTOM_WF,CUSTOM_TECH\nPrimary=GunW\nCost=1600\nTechLevel=7\nStrength=650\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_FLY_VEH]\nOwner=Americans\nPrerequisite=CUSTOM_WF,CUSTOM_TECH\nPrimary=GunW\nConsideredAircraft=yes\nJumpJet=yes\nLocomotor={92612C46-F71F-11d1-AC9F-006008055BB5}\nCost=1800\nTechLevel=8\nStrength=500\nSpeed=10\n\
         [Clear]\nBuildable=yes\n",
    );
    let rules = RuleSet::from_ini(&ini).unwrap();
    let mut sim = Simulation::new();
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);

    let owner = sim.interner.intern("AllyAI_Air");
    let country = sim.interner.intern("Americans");
    let mut house = HouseState::new(owner, 0, Some(country), false, 30_000, 10);
    house.set_difficulty_for_test(HouseDifficulty::Hard);
    house.play_ai_profile(AiProfile::Vera, &rules, 0, 0);
    house.stamp_computer_iq(5);
    sim.houses.register(house);
    sim.debug_tools.helper_ai_houses.push(owner);
    let guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
        owner,
        &PRESET_AIR_STRICT,
    );

    sim.spawn_object("CUSTOM_BARR", "AllyAI_Air", 10, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_WF", "AllyAI_Air", 14, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_REFN", "AllyAI_Air", 18, 10, 0, &rules)
        .unwrap();

    let harv_idx = rules
        .type_array_index(ObjectCategory::Vehicle, "CUSTOM_HARV")
        .unwrap();

    // With 0 gatherers, essential harvester IS allowed even under `strict_queues = true`.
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
        UnitChoiceKind::Unit,
    );
    assert_eq!(sim.houses[&owner].ai_unit_choices().get(UnitChoiceKind::Unit), harv_idx);

    // Once 1 harvester lives (`gatherers == 1`) and `CUSTOM_TECH` is NOT built yet:
    // `strict_queues = true` MUST produce ZERO ground tanks and ZERO ground infantry!
    sim.spawn_object("CUSTOM_HARV", "AllyAI_Air", 18, 14, 0, &rules)
        .unwrap();
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .ai_unit_choices_mut()
        .set(UnitChoiceKind::Unit, -1);
    for kind in [UnitChoiceKind::Unit, UnitChoiceKind::Infantry] {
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
        assert_eq!(
            sim.houses[&owner].ai_unit_choices().get(kind),
            -1,
            "strict_queues must return None (-1) for {kind:?} before T3 tech unlocks"
        );
    }

    // Unlock `CUSTOM_TECH`: queued flying vehicle and flying infantry immediately unlock!
    sim.spawn_object("CUSTOM_TECH", "AllyAI_Air", 22, 10, 0, &rules)
        .unwrap();
    let fly_veh_idx = rules
        .type_array_index(ObjectCategory::Vehicle, "CUSTOM_FLY_VEH")
        .unwrap();
    let fly_inf_idx = rules
        .type_array_index(ObjectCategory::Infantry, "CUSTOM_FLY_INF")
        .unwrap();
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
        UnitChoiceKind::Unit,
    );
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
        UnitChoiceKind::Infantry,
    );
    assert_eq!(sim.houses[&owner].ai_unit_choices().get(UnitChoiceKind::Unit), fly_veh_idx);
    assert_eq!(sim.houses[&owner].ai_unit_choices().get(UnitChoiceKind::Infantry), fly_inf_idx);

    // Verify `AiProdSpeed::Burst1000` (`11x`) on an unqueued preset skips T1 fodder (`TL<=2 && Cost<=600`)!
    drop(guard);
    sim.debug_tools.ai_doctrine_mut().prod_speed = AiProdSpeed::Burst1000;
    let vanilla_preset = crate::sim::ai_doctrine::find_doctrine_preset("yr_allied_inf_armor").unwrap();
    let fodder_idx = rules
        .type_array_index(ObjectCategory::Vehicle, "CUSTOM_FODDER_TANK")
        .unwrap();
    for _ in 0..12 {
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
            UnitChoiceKind::Unit,
            vanilla_preset,
            0,
            110,
            false,
        );
        assert_ne!(
            picked,
            Some(fodder_idx),
            "Burst1000 (11x) must skip unqueued TechLevel<=2 Cost<=600 fodder when higher-tier units are buildable"
        );
    }
}

#[test]
fn cross_subfaction_and_bypass_campaign_tech_cap_admit_whitelisted_and_block_ailock_and_minus1() {
    use crate::rules::ini_parser::IniFile;
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiPresetExt, AiRatioItem, AiRoleWeights, AiTacticalStyle, AiTechTempo,
    };
    use crate::sim::cheats::DebugSessionContext;

    static EXT_CAP: AiPresetExt = AiPresetExt {
        bypass_campaign_tech_cap: true,
        cross_subfaction: true,
        vehicle_queue: &[
            AiRatioItem {
                type_id: "CUSTOM_SIBLING_TANK",
                weight: 3,
            },
            AiRatioItem {
                type_id: "CUSTOM_TL11_EMPTY_OWNER",
                weight: 3,
            },
            AiRatioItem {
                type_id: "CUSTOM_TRUE_MINUS1_DUMMY",
                weight: 3,
            },
            AiRatioItem {
                type_id: "CUSTOM_AILOCK_TANK",
                weight: 3,
            },
        ],
        aircraft_queue: &[AiRatioItem {
            type_id: "CUSTOM_STOLEN_JET",
            weight: 4,
        }],
        ..AiPresetExt::EMPTY
    };
    static PRESET_CAP: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_synth_cap_bypass",
        name_zh: "测试跨子阵营与战役解锁",
        side_index: 0,
        country_hint: "SubNationA",
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 40, 20, 20, 20, 20, 10),
        attack_threshold: 6,
        ext: &EXT_CAP,
    };

    let ini = IniFile::from_str(
        "[AI]\nBuildTech=SIDE0_TECH\n\
         [Sides]\nGDI=SubNationA,SubNationB\nNod=EnemySideNation\n\
         [Countries]\n0=SubNationA\n1=SubNationB\n2=EnemySideNation\n\
         [SubNationA]\nSide=GDI\n\
         [SubNationB]\nSide=GDI\n\
         [EnemySideNation]\nSide=Nod\n\
         [Weapons]\n0=GunW\n[Warheads]\n0=AP\n\
         [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [GunW]\nDamage=50\nROF=35\nRange=6\nWarhead=AP\n\
         [BuildingTypes]\n0=AILOCK\n1=SIDE0_WF\n2=SIDE0_AIR\n3=SIDE0_TECH\n4=ENEMY_LAB\n\
         [AILOCK]\nTechLevel=-1\nStrength=500\nFoundation=2x2\n\
         [SIDE0_WF]\nOwner=SubNationA,SubNationB\nFactory=UnitType\nTechLevel=1\nStrength=900\nFoundation=2x2\n\
         [SIDE0_AIR]\nOwner=SubNationA,SubNationB\nFactory=AircraftType\nHelipad=yes\nNumberOfDocks=4\nTechLevel=1\nStrength=800\nFoundation=2x2\n\
         [SIDE0_TECH]\nOwner=SubNationA,SubNationB\nTechLevel=8\nStrength=800\nFoundation=2x2\n\
         [ENEMY_LAB]\nOwner=EnemySideNation\nTechLevel=8\nStrength=800\nFoundation=2x2\n\
         [VehicleTypes]\n0=CUSTOM_SIBLING_TANK\n1=CUSTOM_TL11_EMPTY_OWNER\n2=CUSTOM_TRUE_MINUS1_DUMMY\n3=CUSTOM_AILOCK_TANK\n\
         [CUSTOM_SIBLING_TANK]\nOwner=SubNationA,SubNationB\nRequiredHouses=SubNationB\nPrerequisite=SIDE0_WF\nPrimary=GunW\nCost=900\nTechLevel=3\nStrength=400\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_TL11_EMPTY_OWNER]\nPrerequisite=SIDE0_WF\nPrimary=GunW\nCost=1100\nTechLevel=11\nStrength=450\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_TRUE_MINUS1_DUMMY]\nOwner=SubNationA\nPrerequisite=SIDE0_WF\nPrimary=GunW\nCost=500\nTechLevel=-1\nStrength=300\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_AILOCK_TANK]\nOwner=SubNationA\nPrerequisite=SIDE0_WF,AILOCK\nPrimary=GunW\nCost=900\nTechLevel=4\nStrength=400\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [AircraftTypes]\n0=CUSTOM_STOLEN_JET\n\
         [CUSTOM_STOLEN_JET]\nOwner=EnemySideNation\nRequiresStolenSovietTech=yes\nPrerequisite=ENEMY_LAB\nPrimary=GunW\nCost=1400\nTechLevel=9\nStrength=320\nSpeed=12\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
         [Clear]\nBuildable=yes\n",
    );
    let rules = {
        let _ares = crate::rules::ares_switch::read_ares_way(true);
        RuleSet::from_ini(&ini).unwrap()
    };
    let mut sim = Simulation::new();
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);

    let owner = sim.interner.intern("AllyAI_SubA");
    let country = sim.interner.intern("SubNationA");
    // Campaign-capped house tech level = 5 (`bypass_campaign_tech_cap` must lift whitelisted items!).
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 50_000, 5));
    sim.debug_tools.helper_ai_houses.push(owner);
    let _guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
        owner,
        &PRESET_CAP,
    );

    sim.spawn_object("SIDE0_WF", "AllyAI_SubA", 10, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("SIDE0_AIR", "AllyAI_SubA", 14, 10, 0, &rules)
        .unwrap();
    sim.houses.get_mut(&owner).unwrap().add_airport_docks(4);

    let can_order = |sim: &Simulation, id: &str| -> bool {
        let obj = rules.object(id).unwrap();
        crate::sim::production::buildable_by_player(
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
            obj,
        ) && crate::sim::production::player_factory_for_new_order(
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
            obj,
        )
        .is_some()
    };

    // Sibling subfaction unit (`RequiredHouses=SubNationB`) and `TechLevel=11` empty-`Owner=` unit are admitted!
    assert!(can_order(&sim, "CUSTOM_SIBLING_TANK"), "cross_subfaction must admit sibling RequiredHouses");
    assert!(can_order(&sim, "CUSTOM_TL11_EMPTY_OWNER"), "whitelisted TL=11 empty-Owner unit must be admitted");
    // True pre-map `TechLevel=-1` dummy and `AILOCK` unit remain strictly blocked!
    assert!(!can_order(&sim, "CUSTOM_TRUE_MINUS1_DUMMY"), "pre-map TechLevel=-1 dummy must remain blocked");
    assert!(!can_order(&sim, "CUSTOM_AILOCK_TANK"), "AILOCK unit must remain blocked");

    // Off-side stolen-tech `TechLevel=9` jet (`Prerequisite=ENEMY_LAB`) waits until `SIDE0_TECH` (T3) stands!
    assert!(
        !can_order(&sim, "CUSTOM_STOLEN_JET"),
        "off-side TL=9 stolen-tech jet must wait for own T3 tech lab"
    );
    sim.spawn_object("SIDE0_TECH", "AllyAI_SubA", 18, 10, 0, &rules)
        .unwrap();
    assert!(
        can_order(&sim, "CUSTOM_STOLEN_JET"),
        "off-side stolen-tech jet must unlock once own Airfield + T3 tech lab stand"
    );
}

#[test]
fn scaled_unit_caps_bypass_build_limit_zero_cap_blocks_shipyard_and_pre_t3_feint_stops_at_t3() {
    use crate::rules::ini_parser::IniFile;
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiPresetExt, AiProdSpeed, AiRatioItem, AiRoleWeights, AiScaledUnitCap,
        AiTacticalStyle, AiTechTempo, AiUnitCap,
    };
    use crate::sim::cheats::DebugSessionContext;

    static EXT_M3: AiPresetExt = AiPresetExt {
        strict_queues: true,
        infantry_queue: &[
            AiRatioItem {
                type_id: "CUSTOM_FEINT_INF",
                weight: 10,
            },
            AiRatioItem {
                type_id: "CUSTOM_T3_ELITE_INF",
                weight: 4,
            },
        ],
        vehicle_queue: &[
            AiRatioItem {
                type_id: "CUSTOM_SCALED_UNIT",
                weight: 8,
            },
            AiRatioItem {
                type_id: "CUSTOM_FILLER_VEH",
                weight: 1,
            },
        ],
        naval_queue: &[
            AiRatioItem {
                type_id: "CUSTOM_FERRY_HVR",
                weight: 10,
            },
            AiRatioItem {
                type_id: "CUSTOM_WARSHIP",
                weight: 4,
            },
        ],
        unit_caps: &[AiUnitCap {
            type_id: "CUSTOM_FERRY_HVR",
            max_alive: 0,
        }],
        scaled_unit_caps: &[AiScaledUnitCap {
            type_id: "CUSTOM_SCALED_UNIT",
            caps_by_tier: [1, 2, 3, 5],
        }],
        pre_t3_only_units: &["CUSTOM_FEINT_INF"],
        ..AiPresetExt::EMPTY
    };
    static PRESET_M3: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_synth_m3_caps_feint",
        name_zh: "测试分级上限与佯攻停产",
        side_index: 0,
        country_hint: "Americans",
        style: AiTacticalStyle::MassAirAndFlyingArmor,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 40, 20, 20, 30, 30, 10),
        attack_threshold: 6,
        ext: &EXT_M3,
    };

    let ini = IniFile::from_str(
        "[AI]\nBuildTech=CUSTOM_T3_LAB\nBuildPower=CUSTOM_NREACT\n\
         [Sides]\nGDI=Americans\n[Countries]\n0=Americans\n[Americans]\nSide=GDI\n\
         [Weapons]\n0=GunW\n[Warheads]\n0=AP\n\
         [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [GunW]\nDamage=55\nROF=35\nRange=6\nWarhead=AP\n\
         [BuildingTypes]\n0=CUSTOM_BARR\n1=CUSTOM_WF\n2=CUSTOM_SYARD\n3=CUSTOM_NREACT\n4=CUSTOM_T3_DEF\n5=CUSTOM_T3_LAB\n\
         [CUSTOM_BARR]\nOwner=Americans\nFactory=InfantryType\nTechLevel=1\nStrength=600\nFoundation=2x2\n\
         [CUSTOM_WF]\nOwner=Americans\nFactory=UnitType\nTechLevel=1\nStrength=900\nFoundation=2x2\n\
         [CUSTOM_SYARD]\nOwner=Americans\nFactory=UnitType\nNaval=yes\nTechLevel=1\nStrength=900\nFoundation=2x2\n\
         [CUSTOM_NREACT]\nOwner=Americans\nBuildCat=Power\nPower=1000\nTechLevel=8\nStrength=900\nFoundation=2x2\n\
         [CUSTOM_T3_DEF]\nOwner=Americans\nIsBaseDefense=yes\nPrimary=GunW\nTechLevel=8\nStrength=700\nFoundation=1x1\n\
         [CUSTOM_T3_LAB]\nOwner=Americans\nTechLevel=8\nStrength=900\nFoundation=2x2\n\
         [InfantryTypes]\n0=CUSTOM_FEINT_INF\n1=CUSTOM_T3_ELITE_INF\n\
         [CUSTOM_FEINT_INF]\nOwner=Americans\nPrerequisite=CUSTOM_BARR\nPrimary=GunW\nCost=300\nTechLevel=2\nStrength=150\nSpeed=5\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_T3_ELITE_INF]\nOwner=Americans\nPrerequisite=CUSTOM_BARR,CUSTOM_T3_LAB\nPrimary=GunW\nCost=900\nTechLevel=8\nStrength=260\nSpeed=5\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
         [VehicleTypes]\n0=CUSTOM_SCALED_UNIT\n1=CUSTOM_FILLER_VEH\n2=CUSTOM_FERRY_HVR\n3=CUSTOM_WARSHIP\n\
         [CUSTOM_SCALED_UNIT]\nOwner=Americans\nPrerequisite=CUSTOM_WF\nPrimary=GunW\nBuildLimit=1\nCost=2000\nTechLevel=5\nStrength=800\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_FILLER_VEH]\nOwner=Americans\nPrerequisite=CUSTOM_WF\nPrimary=GunW\nCost=800\nTechLevel=2\nStrength=350\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_FERRY_HVR]\nOwner=Americans\nPrerequisite=CUSTOM_SYARD\nNaval=yes\nPassengers=8\nCost=900\nTechLevel=2\nStrength=450\nSpeed=7\nLocomotor={2BEA74E1-7CCA-11d3-BEAA-00104B62A16C}\n\
         [CUSTOM_WARSHIP]\nOwner=Americans\nPrerequisite=CUSTOM_SYARD\nPrimary=GunW\nNaval=yes\nCost=1400\nTechLevel=4\nStrength=650\nSpeed=6\nLocomotor={2BEA74E1-7CCA-11d3-BEAA-00104B62A16C}\n\
         [Clear]\nBuildable=yes\n",
    );
    let rules = {
        let _ares = crate::rules::ares_switch::read_ares_way(true);
        RuleSet::from_ini(&ini).unwrap()
    };
    let mut sim = Simulation::new();
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);

    let owner = sim.interner.intern("AllyAI_M3");
    let country = sim.interner.intern("Americans");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 80_000, 10));
    sim.debug_tools.helper_ai_houses.push(owner);
    let _guard =
        crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(owner, &PRESET_M3);

    sim.spawn_object("CUSTOM_BARR", "AllyAI_M3", 10, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_WF", "AllyAI_M3", 14, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_SYARD", "AllyAI_M3", 18, 10, 0, &rules)
        .unwrap();
    // High-TL power plant (`BuildCat=Power, TechLevel=8`) and defense tower (`IsBaseDefense=yes, TechLevel=8`)
    // MUST NOT falsely trigger T3 tech-lab feint shutoff!
    sim.spawn_object("CUSTOM_NREACT", "AllyAI_M3", 22, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("CUSTOM_T3_DEF", "AllyAI_M3", 26, 10, 0, &rules)
        .unwrap();

    // 1. `max_alive = 0` (`CUSTOM_FERRY_HVR`) strictly blocks shipyard `can_build` & unit choice!
    let ferry_obj = rules.object("CUSTOM_FERRY_HVR").unwrap();
    assert_eq!(
        crate::sim::production::can_build(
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
            ferry_obj,
            false,
            false,
        ),
        CanBuild::No,
        "unit_caps max_alive=0 must hard-block shipyard production"
    );
    let warship_idx = rules
        .type_array_index(ObjectCategory::Vehicle, "CUSTOM_WARSHIP")
        .unwrap();
    assert_eq!(
        dynamic_ai_doctrine_choice(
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
            &PRESET_M3,
            0,
            48,
            false,
        ),
        Some(warship_idx),
        "shipyard must skip max_alive=0 ferry and pick CUSTOM_WARSHIP"
    );

    // 2. `pre_t3_only_units` (`CUSTOM_FEINT_INF`) trains before T3 lab stands, and stops once `CUSTOM_T3_LAB` stands!
    let feint_idx = rules
        .type_array_index(ObjectCategory::Infantry, "CUSTOM_FEINT_INF")
        .unwrap();
    let elite_inf_idx = rules
        .type_array_index(ObjectCategory::Infantry, "CUSTOM_T3_ELITE_INF")
        .unwrap();
    assert_eq!(
        dynamic_ai_doctrine_choice(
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
            &PRESET_M3,
            0,
            48,
            false,
        ),
        Some(feint_idx),
        "pre-T3 feint infantry must train while T3 tech lab is not yet built"
    );
    sim.spawn_object("CUSTOM_T3_LAB", "AllyAI_M3", 30, 10, 0, &rules)
        .unwrap();
    let feint_obj = rules.object("CUSTOM_FEINT_INF").unwrap();
    assert_eq!(
        crate::sim::production::can_build(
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
            feint_obj,
            false,
            false,
        ),
        CanBuild::No,
        "pre_t3_only_units must be blocked in can_build once active T3 tech lab stands"
    );
    assert_eq!(
        dynamic_ai_doctrine_choice(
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
            &PRESET_M3,
            1,
            48,
            false,
        ),
        Some(elite_inf_idx),
        "barracks must switch away from pre_t3_only_units once T3 tech lab stands"
    );

    // 3. `scaled_unit_caps` `[1, 2, 3, 5]` bypasses `BuildLimit=1` and enforces exact tier ceilings!
    let scaled_idx = rules
        .type_array_index(ObjectCategory::Vehicle, "CUSTOM_SCALED_UNIT")
        .unwrap();
    let filler_idx = rules
        .type_array_index(ObjectCategory::Vehicle, "CUSTOM_FILLER_VEH")
        .unwrap();
    // Seed 1 `CUSTOM_FILLER_VEH` (`1 / 1 = 1.0`) so `live_scaled / 8 < 1.0` across all `0..5`!
    sim.spawn_object("CUSTOM_FILLER_VEH", "AllyAI_M3", 8, 16, 0, &rules)
        .unwrap();
    let mut live_scaled = 0u16;
    for (speed, tier_cap) in [
        (AiProdSpeed::Normal1x, 1u16),
        (AiProdSpeed::Fast2x, 2u16),
        (AiProdSpeed::Ultra4x, 3u16),
        (AiProdSpeed::Burst1000, 5u16),
    ] {
        sim.debug_tools.ai_doctrine_mut().prod_speed = speed;
        while live_scaled < tier_cap {
            let pick = dynamic_ai_doctrine_choice(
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
                &PRESET_M3,
                usize::from(live_scaled),
                48,
                false,
            );
            assert_eq!(
                pick,
                Some(scaled_idx),
                "speed={speed:?} live={live_scaled}/{tier_cap}: scaled_unit_caps must bypass BuildLimit=1 up to tier cap"
            );
            sim.spawn_object(
                "CUSTOM_SCALED_UNIT",
                "AllyAI_M3",
                10 + live_scaled,
                16,
                0,
                &rules,
            )
            .unwrap();
            live_scaled += 1;
        }
        // At `live_scaled == tier_cap`, `CUSTOM_SCALED_UNIT` is capped for this tier -> switches to `CUSTOM_FILLER_VEH`!
        let capped_pick = dynamic_ai_doctrine_choice(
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
            &PRESET_M3,
            99,
            48,
            false,
        );
        assert_eq!(
            capped_pick,
            Some(filler_idx),
            "speed={speed:?}: once CUSTOM_SCALED_UNIT hits tier_cap={tier_cap}, scheduler must cap it"
        );
    }
}

#[test]
fn strict_queues_pre_tech_fallback_caps_early_infantry_garrison_so_higher_channels_never_starve() {
    use crate::rules::ini_parser::IniFile;
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiPresetExt, AiRatioItem, AiRoleWeights, AiTacticalStyle, AiTechTempo,
    };
    use crate::sim::cheats::DebugSessionContext;

    static EXT_NAVY_STRICT: AiPresetExt = AiPresetExt {
        strict_queues: true,
        infantry_queue: &[AiRatioItem {
            type_id: "CUSTOM_T2_INF",
            weight: 10,
        }],
        ..AiPresetExt::EMPTY
    };
    static PRESET_NAVY_STRICT: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_strict_fallback_cap",
        name_zh: "测试严格队列兜底上限",
        side_index: 0,
        country_hint: "Americans",
        style: AiTacticalStyle::NavalAirAmphibious,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 30, 30, 30, 20, 20, 10),
        attack_threshold: 6,
        ext: &EXT_NAVY_STRICT,
    };

    let ini = IniFile::from_str(
        "[Sides]\nGDI=Americans\n[Countries]\n0=Americans\n[Americans]\nSide=GDI\n\
         [Weapons]\n0=GunW\n[Warheads]\n0=AP\n\
         [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [GunW]\nDamage=30\nROF=35\nRange=5\nWarhead=AP\n\
         [BuildingTypes]\n0=CUSTOM_BARR\n1=CUSTOM_RADAR\n\
         [CUSTOM_BARR]\nOwner=Americans\nFactory=InfantryType\nTechLevel=1\nStrength=600\nFoundation=2x2\n\
         [CUSTOM_RADAR]\nOwner=Americans\nRadar=yes\nTechLevel=4\nStrength=800\nFoundation=2x2\n\
         [InfantryTypes]\n0=CUSTOM_T1_INF\n1=CUSTOM_T2_INF\n\
         [CUSTOM_T1_INF]\nOwner=Americans\nPrerequisite=CUSTOM_BARR\nPrimary=GunW\nCost=200\nTechLevel=1\nStrength=120\nSpeed=4\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
         [CUSTOM_T2_INF]\nOwner=Americans\nPrerequisite=CUSTOM_BARR,CUSTOM_RADAR\nPrimary=GunW\nCost=600\nTechLevel=5\nStrength=220\nSpeed=5\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
         [Clear]\nBuildable=yes\n",
    );
    let rules = RuleSet::from_ini(&ini).unwrap();
    let mut sim = Simulation::new();
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);

    let owner = sim.interner.intern("AllyAI_NavyCap");
    let country = sim.interner.intern("Americans");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 30_000, 10));
    sim.debug_tools.helper_ai_houses.push(owner);
    let _guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
        owner,
        &PRESET_NAVY_STRICT,
    );
    sim.spawn_object("CUSTOM_BARR", "AllyAI_NavyCap", 10, 10, 0, &rules)
        .unwrap();

    let t1_idx = rules
        .type_array_index(ObjectCategory::Infantry, "CUSTOM_T1_INF")
        .unwrap();
    // Pre-tech fallback allows up to 6 early T1 defenders...
    for i in 0..6u16 {
        let pick = dynamic_ai_doctrine_choice(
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
            &PRESET_NAVY_STRICT,
            usize::from(i),
            48,
            false,
        );
        assert_eq!(
            pick,
            Some(t1_idx),
            "early defender #{i} should train before hitting pre-tech garrison cap"
        );
        sim.spawn_object("CUSTOM_T1_INF", "AllyAI_NavyCap", 10 + i, 14, 0, &rules)
            .unwrap();
    }
    // ...and STOPS at 6 so it never fills the 48-unit cap and starves War Factory / Airfield / Shipyard!
    let capped = dynamic_ai_doctrine_choice(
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
        &PRESET_NAVY_STRICT,
        6,
        48,
        false,
    );
    assert_eq!(
        capped, None,
        "strict_queues pre-tech fallback must stop at 6 live infantry instead of spamming 48 T1 fodder"
    );
}
