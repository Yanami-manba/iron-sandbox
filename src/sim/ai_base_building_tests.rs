// Modified for IronSandbox (2026-12-17) — GPLv3-only
use super::*;
use crate::rules::ini_parser::IniFile;
use crate::sim::house_state::HouseState;
use crate::sim::power_system::PowerState;
use crate::sim::world::install_session_admission;
use serde_json::Value;

fn oracle() -> &'static Value {
    crate::test_fixture::json("tools/ai_base_building_oracle.json")
}

fn int(value: &Value) -> i64 {
    value.as_i64().unwrap()
}

#[test]
fn suggest_new_object_matches_original_raw_factory_dispatch_table() {
    let corpus: Value = serde_json::from_str(crate::test_fixture::text(
        "tools/spatial_oracle/trigger_no_factories_events.json",
    ))
    .unwrap();
    let dispatch = &corpus["factory"]["suggest_dispatch"];
    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[BuildingTypes]\n0=B\n[VehicleTypes]\n0=U\n[InfantryTypes]\n0=I\n[AircraftTypes]\n0=A\n[B]\n[U]\n[I]\n[A]\n",
    )).unwrap();
    let mut sim = Simulation::with_seed(31);
    let owner = sim.interner.intern("AI");
    let mut house = HouseState::new(owner, 0, None, false, 1000, 10);
    house.ai_production_mut().set_for_test(0, 0, true);
    for kind in [
        UnitChoiceKind::Unit,
        UnitChoiceKind::Infantry,
        UnitChoiceKind::Aircraft,
    ] {
        house.ai_unit_choices_mut().set(kind, 0);
    }
    sim.houses.register(house);
    // Original jump targets load the existing four House choices. The saved
    // byte table establishes aliases; this is control-flow/data evidence,
    // not an execution of a complete native production queue.
    for row in corpus["factory"]["rtti_name_table"].as_array().unwrap() {
        let rtti = int(&row["value"]) as i32;
        let entry = dispatch["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|alias| int(&alias["rtti"]) == i64::from(rtti))
            .map_or(int(&dispatch["default_entry"]), |alias| {
                int(&alias["entry"])
            });
        let expected = match entry {
            0x4fbddc => Some("B"),
            0x4fbdaf => Some("U"),
            0x4fbdc6 => Some("I"),
            0x4fbd99 => Some("A"),
            0x4fbdf3 => None,
            _ => panic!("unreviewed native jump target {entry:x}"),
        };
        assert_eq!(
            suggest_new_object(&sim.houses, &rules, owner, rtti, false)
                .map(|object| object.id.as_str()),
            expected,
            "{row}"
        );
    }
}

/// The oracle's BuildingTypes, in its array order, then the economy's lists
/// and the walls' types (the oracle's 13 and 14).
fn rules(advanced_prerequisite: &str) -> RuleSet {
    let text = format!(
        "[General]\nWallTower=WALLTOWER\nGDIPowerPlant=GPOWER\nNodRegularPower=NPOWER\n\
         NodAdvancedPower=NAPOWER\nThirdPowerPlant=TPOWER\nAIAlternateProductionCreditCutoff=2000\n\
         AIPickWallDefensePercent=30,50,70\n\
         [AI]\nBuildConst=YARD\nBuildBarracks=BARRA,BARRB\nBuildWeapons=WEAPA,WEAPB\n\
         ConcreteWalls=WALL\n\
         [InfantryTypes]\n[VehicleTypes]\n[AircraftTypes]\n\
         [BuildingTypes]\n0=GPOWER\n1=NPOWER\n2=NAPOWER\n3=TPOWER\n4=YARD\n5=DRAINER\n\
         6=WALLTOWER\n7=DOCK\n8=PLAIN\n9=BARRA\n10=BARRB\n11=WEAPA\n12=WEAPB\n\
         13=WALL\n14=GUARDED\n\
         [GPOWER]\nPower=100\n[NPOWER]\nPower=100\n[NAPOWER]\nPower=200\n{advanced_prerequisite}\n\
         [TPOWER]\nPower=100\n[YARD]\nConstructionYard=yes\nPower=-50\n[DRAINER]\nPower=-50\n\
         [WALLTOWER]\n[DOCK]\nNaval=yes\n[PLAIN]\n[BARRA]\n[BARRB]\n[WEAPA]\n[WEAPB]\n\
         [WALL]\nWall=yes\n[GUARDED]\nStrength=500\nProtectWithWall=yes\n"
    );
    RuleSet::from_ini_with_fixed_art_for_test(
        &crate::sim::arena_fixture::clear_ground_ini(&text),
        &IniFile::from_str("[GUARDED]\nFoundation=2x2\n"),
    )
    .unwrap()
}

fn computer_house(game_mode_nonzero: bool) -> (Simulation, InternedId) {
    let mut sim = Simulation::new();
    sim.session.set_game_mode(
        crate::sim::scenario_session::ScenarioGameMode::from_legacy_nonzero(game_mode_nonzero),
    );
    let owner = sim.interner.intern("AIHouse");
    let country = sim.interner.intern("Americans");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 10_000, 10));
    (sim, owner)
}

#[test]
fn managed_ai_base_controls_reservation_and_production_together() {
    use crate::sim::scenario_session::ScenarioGameMode;

    let campaign = ScenarioGameMode::from_game_mode(0);
    let skirmish = ScenarioGameMode::from_game_mode(5);
    let campaign_rules = campaign.stock_rule_policy(None);
    let rules = rules("");
    let building = rules.object("PLAIN").unwrap();
    for (mode, policy, site_admitted, production_mode) in [
        (campaign, campaign_rules, true, 0),
        (skirmish, skirmish.stock_rule_policy(None), false, 2),
        (
            campaign,
            campaign_rules.with_uses_managed_ai_base(true),
            false,
            2,
        ),
        (campaign, campaign_rules.with_uses_ai_economy(true), true, 0),
    ] {
        let (mut sim, owner) = computer_house(false);
        crate::sim::world::install_session_admission(&mut sim.session, &mut sim.mapgen_rng, mode, None, policy);
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .economy_mut()
            .set_credits_for_test(0);

        assert_eq!(
            reserved_near(
                sim.playfield_bounds(),
                sim.object_placement_scope_depth(),
                &sim.substrate.occupancy,
                &sim.substrate.raw_cell_occupation,
                &sim.substrate.base_reservations,
                &sim.substrate.entities,
                &sim.interner,
                &sim.terrain_objects,
                &sim.session,
                &sim.debug_tools,
                &sim.houses,
                sim.map.resolved_terrain.as_ref(),
                sim.map.overlay_grid.as_ref(),
                &rules,
                owner,
                building,
                (20, 20)
            ),
            site_admitted,
        );
        economy_state_machine(
            &sim.interner,
            &sim.session,
            &mut sim.scenario_rng,
            &mut sim.houses,
            &sim.power_states,
            &rules,
            owner,
            true,
        );
        assert_eq!(sim.houses[&owner].ai_production().mode(), production_mode);
    }
}

#[test]
fn the_placement_retry_wait_matches_native() {
    let oracle = oracle();
    let mut general = rules("").general;
    for row in oracle["placement_delay"].as_array().unwrap() {
        general.placement_delay = f64::from_bits(row["minutes_bits"].as_u64().unwrap());
        assert_eq!(
            i64::from(general.placement_delay_frames()),
            int(&row["frames"]),
            "{row}"
        );
    }
}

const EXIT_RULES: &str = "[General]\nAIAlternateProductionCreditCutoff=2000\n\
    MaximumBuildingPlacementFailures=2\n\
    [InfantryTypes]\n[AircraftTypes]\n[VehicleTypes]\n0=TANK\n\
    [BuildingTypes]\n0=YARD\n1=PLAIN\n\
    [YARD]\nStrength=1000\nConstructionYard=yes\n\
    [PLAIN]\nStrength=1000\n\
    [TANK]\nStrength=300\nSpeed=5\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
    [Clear]\nBuildable=yes\n";

/// A skirmish computer house with a yard at (12, 12) and one plan node, PLAIN
/// at (16, 16) with its foundation reserved, inside the fixture's
/// `In_Bounds` diamond; the finished PLAIN waits in limbo. Returns the yard
/// and the product.
fn exit_fixture() -> (Simulation, RuleSet, InternedId, u64, u64) {
    let rules = RuleSet::from_ini_with_fixed_art_for_test(
        &IniFile::from_str(EXIT_RULES),
        &IniFile::from_str("[YARD]\nFoundation=2x2\n[PLAIN]\nFoundation=2x2\n"),
    )
    .unwrap();
    let mut sim = Simulation::new();
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    sim.session
        .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::from_legacy_nonzero(true));
    let owner = sim.interner.intern("AIHouse");
    let country = sim.interner.intern("Americans");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 10_000, 10));
    let yard = sim
        .spawn_object("YARD", "AIHouse", 12, 12, 0, &rules)
        .unwrap();
    let plain = rules.building_type_index("PLAIN").unwrap();
    let house = sim.houses.get_mut(&owner).unwrap();
    house.base_plan_mut().set_nodes_for_test(vec![BasePlanNode {
        type_or_control: plain,
        packed_cell: pack_base_plan_cell(16, 16),
        filled: false,
        retry_count: 0,
    }]);
    for (x, y) in [(16, 16), (17, 16), (16, 17), (17, 17)] {
        sim.substrate
            .base_reservations
            .reserve(sim.map.resolved_terrain.as_ref(), x, y, 0);
    }
    let product = sim
        .construct_object_limbo_at_height(
            "PLAIN",
            "AIHouse",
            0,
            0,
            0,
            0,
            &rules,
            &mut crate::sim::world::FrameEffects::default(),
        )
        .unwrap();
    (sim, rules, owner, yard, product)
}

fn node_state(sim: &Simulation, owner: InternedId) -> Vec<((i16, i16), i32)> {
    sim.houses[&owner]
        .base_plan()
        .nodes()
        .iter()
        .map(|node| (unpack_base_plan_cell(node.packed_cell), node.retry_count))
        .collect()
}

#[test]
fn a_unit_of_the_house_on_the_site_makes_the_yard_try_later() {
    let (mut sim, rules, owner, yard, product) = exit_fixture();
    let tank = sim
        .spawn_object("TANK", "AIHouse", 17, 17, 0, &rules)
        .unwrap();

    for count in 1..=2 {
        let exit = exit_building(
            &mut sim,
            &rules,
            yard,
            product,
            None,
            &mut crate::sim::world::FrameEffects::default(),
        );
        assert_eq!(exit, BuildingExit::TryLater);
        assert!(
            sim.substrate
                .entities
                .get(product)
                .unwrap()
                .lifecycle
                .in_limbo()
        );
        assert_eq!(node_state(&sim, owner), [((16, 16), count)]);
    }
    assert!(sim.substrate.entities.get(tank).is_some());
    let mut retained = sim.clone();
    install_session_admission(
        &mut retained.session,
        &mut retained.mapgen_rng,
        crate::sim::scenario_session::ScenarioGameMode::Skirmish,
        None,
        sim.session
            .rule_policy()
            .with_ai_base(crate::rules::rule_policy::AiBasePolicy::RetainAuthoredNodes),
    );
    assert_eq!(
        exit_building(
            &mut retained,
            &rules,
            yard,
            product,
            None,
            &mut crate::sim::world::FrameEffects::default(),
        ),
        BuildingExit::TryLater
    );
    assert_eq!(node_state(&retained, owner), [((16, 16), 3)]);

    // The third failure passes MaximumBuildingPlacementFailures=2: the node
    // goes.
    let exit = exit_building(
        &mut sim,
        &rules,
        yard,
        product,
        None,
        &mut crate::sim::world::FrameEffects::default(),
    );
    assert_eq!(exit, BuildingExit::TryLater);
    assert!(node_state(&sim, owner).is_empty());
}

#[test]
fn a_human_yard_places_nothing() {
    let (mut sim, rules, owner, yard, product) = exit_fixture();
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .set_is_human_for_test(true);

    let exit = exit_building(
        &mut sim,
        &rules,
        yard,
        product,
        None,
        &mut crate::sim::world::FrameEffects::default(),
    );

    assert_eq!(exit, BuildingExit::Failed);
    assert!(
        sim.substrate
            .entities
            .get(product)
            .unwrap()
            .lifecycle
            .in_limbo()
    );
    assert_eq!(node_state(&sim, owner), [((16, 16), 0)]);
}

#[test]
fn brutal_vera_relocates_a_reserved_building_site_outside_the_players_build_area() {
    let (mut sim, rules, owner, yard, product) = exit_fixture();
    let house = sim.houses.get_mut(&owner).unwrap();
    house.set_difficulty_for_test(crate::sim::house_state::HouseDifficulty::Hard);
    house.play_ai_profile(crate::rules::vera_ai::AiProfile::Vera, &rules, 0, 0);
    house.set_base_center((12, 12));
    house
        .base_plan_mut()
        .assign_site(0, pack_base_plan_cell(22, 22));
    for x in 22..24 {
        for y in 22..24 {
            sim.substrate
                .base_reservations
                .reserve(sim.map.resolved_terrain.as_ref(), x, y, 0);
        }
    }
    let before = sim.clone();
    let building = rules.object("PLAIN").unwrap();
    assert!(!before.player_build_area_admits(&rules, owner, building, (22, 22)));
    assert_eq!(
        exit_building(
            &mut sim,
            &rules,
            yard,
            product,
            None,
            &mut crate::sim::world::FrameEffects::default()
        ),
        BuildingExit::Placed
    );
    let pos = &sim.substrate.entities.get(product).unwrap().position;
    assert!(before.player_build_area_admits(
        &rules,
        owner,
        building,
        (pos.rx() as i16, pos.ry() as i16)
    ));
}

/// NPSE gives a naval producer its own vehicle choice: `0x4FBDAF -> 0xC2F130`
/// reads `House+0x16130` while the producing building is `Naval=`, and
/// `House+0x5650` otherwise. A stock game has no naval slot and keeps reading
/// the war factory's pick. `DisableParallelAIQueues=no` is the NPatch key that
/// turns the `npatch_switch` on for this fixture.
#[test]
fn a_naval_producer_reads_its_own_vehicle_choice() {
    // `FactoryType::for_production_rtti`: 1 and 40 are the unit factory RTTIs.
    let unit_type_rtti = 40;
    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[BuildingTypes]\n0=B\n[VehicleTypes]\n0=U\n1=SHIP\n[General]\n\
         DisableParallelAIQueues=no\n[U]\n[SHIP]\nNaval=yes\n",
    ))
    .unwrap();
    assert!(
        rules.npatch(),
        "the fixture's NPatch key turns the switch on"
    );
    let mut sim = Simulation::with_seed(37);
    let owner = sim.interner.intern("AI");
    let mut house = HouseState::new(owner, 0, None, false, 1000, 10);
    house.ai_unit_choices_mut().set(UnitChoiceKind::Unit, 0);
    house
        .ai_unit_choices_mut()
        .set(UnitChoiceKind::NavalUnit, 1);
    sim.houses.register(house);

    assert_eq!(
        suggest_new_object(&sim.houses, &rules, owner, unit_type_rtti, false)
            .map(|object| object.id.as_str()),
        Some("U"),
        "a land producer keeps the land channel"
    );
    let naval = suggest_new_object(&sim.houses, &rules, owner, unit_type_rtti, true)
        .map(|object| object.id.as_str());
    assert_eq!(
        naval,
        Some("SHIP"),
        "the NPatch game's naval producer reads its own channel"
    );
}

/// Ares hook body `0x1001DDC0`: when no candidate passes CanBuild and the
/// prerequisite filter (this house has no Construction Yard), the splice takes
/// the country's first listed plant (`0x1001DEA2..0x1001DEC6`) without a draw.
#[test]
fn ares_power_plants_fall_back_to_the_first_candidate_without_a_draw() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[Countries]\n0=Greece\n[Greece]\nAI.PowerPlants=NAAPWR,NAPOWR\n\
         [BuildingTypes]\n0=GAPOWR\n1=NAAPWR\n2=NAPOWR\n3=RADAR\n\
         [GAPOWR]\n[NAAPWR]\n[NAPOWR]\n[RADAR]\nPower=-50\n\
         [General]\nGDIPowerPlant=GAPOWR\n",
    ))
    .expect("country power plant rules");
    let mut sim = Simulation::new();
    let country = sim.interner.intern("Greece");
    let owner = sim.interner.intern("AI");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 10_000, 10));
    sim.power_states
        .map_mut_for_test()
        .insert(owner, PowerState::default());
    let before = sim.scenario_rng.logical_state();
    let radar = rules.object("RADAR").expect("consumer type");
    assert_eq!(
        super::power_plant_to_splice(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &sim.houses,
            &sim.power_states,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            radar
        ),
        rules.building_type_index("NAAPWR"),
    );
    assert_eq!(sim.scenario_rng.logical_state(), before, "no draw");
}

/// Rules with a yard and one war factory type, `extra` appended.
fn war_factory_rules(extra: &str) -> RuleSet {
    RuleSet::from_ini_with_fixed_art_for_test(
        &IniFile::from_str(&format!(
            "[AI]\nBuildConst=YARD\nBuildWeapons=WEAP\n\
             [Countries]\n0=Americans\n[Americans]\nSide=Allied\n\
             [InfantryTypes]\n[AircraftTypes]\n[VehicleTypes]\n\
             [BuildingTypes]\n0=YARD\n1=WEAP\n2=POWR\n3=BARR\n\
             [YARD]\nStrength=1000\nConstructionYard=yes\nOwner=Americans\n\
             [WEAP]\nStrength=1000\nFactory=UnitType\nOwner=Americans\nTechLevel=1\n{extra}\n\
             [POWR]\nStrength=1000\nOwner=Americans\n\
             [BARR]\nStrength=1000\nOwner=Americans\n\
             [Clear]\nBuildable=yes\n"
        )),
        &IniFile::from_str(
            "[YARD]\nFoundation=2x2\n[WEAP]\nFoundation=2x2\n\
             [POWR]\nFoundation=2x2\n[BARR]\nFoundation=2x2\n",
        ),
    )
    .unwrap()
}

/// The war factory nodes in the plan of a Hard skirmish computer house that
/// plays `profile` and holds `credits`, once it has chosen its next
/// building: before, it has a yard and its plan's one node, a war factory,
/// stands at (16, 16).
fn war_factories_planned(
    rules: &RuleSet,
    profile: crate::rules::vera_ai::AiProfile,
    credits: i32,
) -> usize {
    let mut sim = Simulation::new();
    crate::sim::arena_fixture::flat_ground(&mut sim, rules);
    sim.session
        .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::from_legacy_nonzero(true));
    let owner = sim.interner.intern("AIHouse");
    let country = sim.interner.intern("Americans");
    let mut house = HouseState::new(owner, 0, Some(country), false, credits, 10);
    house.set_difficulty_for_test(crate::sim::house_state::HouseDifficulty::Hard);
    house.play_ai_profile(profile, rules, 0, 0);
    sim.houses.register(house);
    sim.spawn_object("YARD", "AIHouse", 12, 12, 0, rules)
        .unwrap();
    sim.spawn_object("WEAP", "AIHouse", 16, 16, 0, rules)
        .unwrap();
    let weap = rules.building_type_index("WEAP").unwrap();
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![BasePlanNode {
            type_or_control: weap,
            packed_cell: pack_base_plan_cell(16, 16),
            filled: true,
            retry_count: 0,
        }]);
    choose_building(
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
        .base_plan()
        .nodes()
        .iter()
        .filter(|node| node.type_or_control == weap)
        .count()
}

/// VERA improvement: a VERA AI house that holds `ExtraFactoryCredits=` plans
/// a second war factory once its first stands; with a credit less, or as
/// Original AI, it plans none.
#[test]
fn a_vera_ai_house_with_money_to_spare_plans_another_war_factory() {
    use crate::rules::vera_ai::AiProfile;
    let rules = war_factory_rules("");
    let ai = rules.ai_rules(AiProfile::Vera);
    assert!(ai.vera_war_factory_counts().unwrap()[0] > 1);
    let credits = ai.vera_extra_factory_credits().unwrap()[0];
    assert_eq!(war_factories_planned(&rules, AiProfile::Vera, credits), 2);
    assert_eq!(
        war_factories_planned(&rules, AiProfile::Vera, credits - 1),
        1
    );
    assert_eq!(
        war_factories_planned(&rules, AiProfile::Original, credits),
        1
    );
}

/// VERA improvement: VERA AI plans its extra war factory after the war
/// factories its plan holds, even where a node before them is still open,
/// so one that finds no site is known as the extra one and moves to the end
/// of the plan instead of holding up the base.
#[test]
fn a_vera_ai_house_plans_its_extra_war_factory_after_the_ones_it_has() {
    use crate::rules::vera_ai::AiProfile;
    let rules = war_factory_rules("");
    let yard = rules.building_type_index("YARD").unwrap();
    let weap = rules.building_type_index("WEAP").unwrap();
    let credits = rules
        .ai_rules(AiProfile::Vera)
        .vera_extra_factory_credits()
        .unwrap()[0];
    let mut sim = Simulation::new();
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    sim.session
        .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::from_legacy_nonzero(true));
    let owner = sim.interner.intern("AIHouse");
    let country = sim.interner.intern("Americans");
    let mut house = HouseState::new(owner, 0, Some(country), false, credits, 10);
    house.set_difficulty_for_test(crate::sim::house_state::HouseDifficulty::Hard);
    house.play_ai_profile(AiProfile::Vera, &rules, 0, 0);
    sim.houses.register(house);
    sim.spawn_object("YARD", "AIHouse", 12, 12, 0, &rules)
        .unwrap();
    sim.spawn_object("WEAP", "AIHouse", 16, 16, 0, &rules)
        .unwrap();
    // The yard's node, a node not yet built, then the standing war factory.
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(
            [(yard, 12, true), (yard, 24, false), (weap, 16, true)]
                .into_iter()
                .map(|(type_or_control, at, filled)| BasePlanNode {
                    type_or_control,
                    packed_cell: pack_base_plan_cell(at, at),
                    filled,
                    retry_count: 0,
                })
                .collect(),
        );
    choose_building(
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
    let types: Vec<i32> = sim.houses[&owner]
        .base_plan()
        .nodes()
        .iter()
        .map(|node| node.type_or_control)
        .collect();
    assert_eq!(types, [yard, yard, weap, weap]);
}

/// A player's BuildLimit also limits Brutal VERA. NPatch's AI-only limit
/// belongs to the legacy computer production rules.
#[test]
fn brutal_vera_plans_an_extra_war_factory_under_the_players_build_limit() {
    use crate::rules::vera_ai::AiProfile;
    for (limit, expected) in [
        ("BuildLimit=1", 1),
        ("AIBuildLimit=1", 2),
        ("BuildLimit=1\nAIBuildLimit=2", 1),
    ] {
        let rules = war_factory_rules(limit);
        assert_eq!(rules.npatch(), limit.contains("AIBuildLimit"), "{limit}");
        let credits = rules
            .ai_rules(AiProfile::Vera)
            .vera_extra_factory_credits()
            .unwrap()[0];
        assert_eq!(
            war_factories_planned(&rules, AiProfile::Vera, credits),
            expected,
            "{limit}"
        );
    }
}

/// VERA improvement: a VERA AI house's extra war factory that found no site
/// forgets it and moves to the end of the plan, so the buildings after it
/// still go up; its first war factory, and Original AI's second, keep their
/// places, as the original keeps every node's.
#[test]
fn a_vera_ai_house_s_extra_war_factory_without_a_site_waits_at_the_end_of_its_plan() {
    use crate::rules::vera_ai::AiProfile;
    let rules = war_factory_rules("");
    let yard = rules.building_type_index("YARD").unwrap();
    let weap = rules.building_type_index("WEAP").unwrap();
    let plan = [(yard, 12), (weap, 16), (weap, 20), (yard, 24)];
    let cell = |at| pack_base_plan_cell(at, at);
    let after_failure = |profile: AiProfile, index: usize| {
        let mut sim = Simulation::new();
        let owner = sim.interner.intern("AIHouse");
        let country = sim.interner.intern("Americans");
        let mut house = HouseState::new(owner, 0, Some(country), false, 0, 10);
        house.set_difficulty_for_test(crate::sim::house_state::HouseDifficulty::Hard);
        house.play_ai_profile(profile, &rules, 0, 0);
        house.base_plan_mut().set_nodes_for_test(
            plan.iter()
                .map(|&(type_or_control, at)| BasePlanNode {
                    type_or_control,
                    packed_cell: cell(at),
                    filled: false,
                    retry_count: 0,
                })
                .collect(),
        );
        sim.houses.register(house);
        let at = plan[index].1 as i16;
        forget_failed_site(
            &mut sim.houses,
            &sim.debug_tools,
            &rules,
            owner,
            Some(index),
            (at, at),
        );
        sim.houses[&owner]
            .base_plan()
            .nodes()
            .iter()
            .map(|node| (node.type_or_control, node.packed_cell))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        after_failure(AiProfile::Vera, 2),
        [
            (yard, cell(12)),
            (weap, cell(16)),
            (yard, cell(24)),
            (weap, 0)
        ]
    );
    assert_eq!(
        after_failure(AiProfile::Vera, 1),
        [
            (yard, cell(12)),
            (weap, 0),
            (weap, cell(20)),
            (yard, cell(24))
        ]
    );
    assert_eq!(
        after_failure(AiProfile::Original, 2),
        [
            (yard, cell(12)),
            (weap, cell(16)),
            (weap, 0),
            (yard, cell(24))
        ]
    );
}

/// game.exe `AI_Choose_Building @ 0x004E9660` (`0x004E9985..0x004E9A95`):
/// original RA2 splices a power plant during a blackout and beside a drained
/// building, which gamemd's `0x004FE74D..0x004FE77C` refuse, and gives a
/// side 2 house the Nod plant, where gamemd gives `ThirdPowerPlant=`.
#[test]
fn ra2_splices_power_without_the_blackout_and_drain_gates() {
    let ini = "[BuildingTypes]\n0=GAPOWR\n1=NAPOWR\n2=YAPOWR\n3=RADAR\n\
               [GAPOWR]\n[NAPOWR]\n[YAPOWR]\n[RADAR]\nPower=-50\n\
               [General]\nGDIPowerPlant=GAPOWR\nNodRegularPower=NAPOWR\n\
               ThirdPowerPlant=YAPOWR\n";
    for ra2 in [false, true] {
        let mut rules = RuleSet::from_ini(&IniFile::from_str(ini)).expect("power plant rules");
        rules.set_ra2_for_test(ra2);
        let radar = rules.object("RADAR").expect("consumer type");
        for (side, gated, yr_plant, ra2_plant) in [
            (0, false, Some("GAPOWR"), Some("GAPOWR")),
            (0, true, None, Some("GAPOWR")),
            (2, false, Some("YAPOWR"), Some("NAPOWR")),
        ] {
            let mut sim = Simulation::new();
            let owner = sim.interner.intern("AI");
            sim.houses
                .register(HouseState::new(owner, side, None, false, 10_000, 10));
            let mut power = PowerState::default();
            if gated {
                power.set_has_drained_power_source_for_test(true);
                power.start_blackout(0, 100);
            }
            sim.power_states.map_mut_for_test().insert(owner, power);
            let plant = if ra2 { ra2_plant } else { yr_plant };
            assert_eq!(
                super::power_plant_to_splice(
                    &sim.substrate.entities,
                    &sim.interner,
                    &sim.type_tech_levels,
                    &sim.production,
                    &sim.session,
                    &sim.debug_tools,
                    &mut sim.scenario_rng,
                    &sim.houses,
                    &sim.power_states,
                    &sim.trigger_runtime,
                    &sim.ext_modules,
                    &rules,
                    owner,
                    radar
                ),
                plant.and_then(|plant| rules.building_type_index(plant)),
                "ra2 {ra2}, side {side}, gated {gated}"
            );
        }
    }
}

/// Phobos `[AI] AIForbidConYard=yes` (`BuildingClass_KickOutUnit_
/// CleanUpAIBuildingSpace @ 0x4451F8`): the yard's finished Construction Yard
/// fails without a site search, and the node is marked placed with no retries
/// so the next plan step runs (`BuildFailed @ 0x445696`).
#[test]
fn ai_forbid_con_yard_fails_the_build_and_marks_its_node() {
    let (mut sim, mut rules, owner, yard, _) = exit_fixture();
    rules.general.ai_forbid_con_yard = true;
    rules.set_phobos_for_test(true);
    let yard_type = rules.building_type_index("YARD").unwrap();
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![BasePlanNode {
            type_or_control: yard_type,
            packed_cell: pack_base_plan_cell(16, 16),
            filled: false,
            retry_count: 0,
        }]);
    let product = sim
        .construct_object_limbo_at_height(
            "YARD",
            "AIHouse",
            0,
            0,
            0,
            0,
            &rules,
            &mut crate::sim::world::FrameEffects::default(),
        )
        .unwrap();

    let exit = exit_building(
        &mut sim,
        &rules,
        yard,
        product,
        None,
        &mut crate::sim::world::FrameEffects::default(),
    );

    assert_eq!(exit, BuildingExit::Failed);
    let node = sim.houses[&owner].base_plan().nodes()[0];
    assert!(node.filled, "the gate marks the node placed");
    assert_eq!(node.retry_count, 0, "and clears its attempts");
    assert!(
        sim.substrate.entities.get(product).is_some(),
        "the product waits in limbo; only the placement is refused"
    );
}

const CLEAN_WALL_RULES: &str = "[General]\nAIAlternateProductionCreditCutoff=2000\n\
    MaximumBuildingPlacementFailures=2\n\
    [InfantryTypes]\n[AircraftTypes]\n[VehicleTypes]\n0=TANK\n\
    [BuildingTypes]\n0=YARD\n1=WALL\n2=GUARDED\n\
    [YARD]\nStrength=1000\nConstructionYard=yes\n\
    [WALL]\nStrength=300\nWall=yes\nGuardRange=4\n\
    [GUARDED]\nStrength=500\nProtectWithWall=yes\n\
    [TANK]\nStrength=300\nSpeed=5\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
    [Clear]\nBuildable=yes\n";

fn clean_wall_fixture() -> (
    Simulation,
    RuleSet,
    crate::rules::overlay_types::OverlayTypeRegistry,
    InternedId,
    u64,
    u64,
) {
    let rules = RuleSet::from_ini_with_fixed_art_for_test(
        &IniFile::from_str(CLEAN_WALL_RULES),
        &IniFile::from_str(
            "[YARD]\nFoundation=2x2\n[WALL]\nFoundation=1x1\nToOverlay=WALL\n[GUARDED]\nFoundation=1x1\n",
        ),
    )
    .unwrap();
    let registry = crate::rules::overlay_types::OverlayTypeRegistry::from_ini(
        &IniFile::from_str("[General]\n[OverlayTypes]\n0=WALL\n[WALL]\nWall=yes\nStrength=300\n"),
        None,
    );
    let mut sim = Simulation::new();
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    sim.session
        .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::from_legacy_nonzero(true));
    let owner = sim.interner.intern("AIHouse");
    let country = sim.interner.intern("Americans");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 10_000, 10));
    let yard = sim
        .spawn_object("YARD", "AIHouse", 12, 12, 0, &rules)
        .unwrap();
    let wall = rules.building_type_index("WALL").unwrap();
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![BasePlanNode {
            type_or_control: wall,
            packed_cell: pack_base_plan_cell(16, 16),
            filled: false,
            retry_count: 0,
        }]);
    sim.substrate
        .base_reservations
        .reserve(sim.map.resolved_terrain.as_ref(), 16, 16, 0);
    let product = sim
        .construct_object_limbo_at_height(
            "WALL",
            "AIHouse",
            0,
            0,
            0,
            0,
            &rules,
            &mut crate::sim::world::FrameEffects::default(),
        )
        .unwrap();
    (sim, rules, registry, owner, yard, product)
}

/// Phobos `AICleanWallNode` (`BuildingClass_KickOutUnit_CleanUpAIBuildingSpace
/// @ 0x4451F8`): the wall is admitted only while one of its eight neighbours
/// holds a `ProtectWithWall=` building.
#[test]
fn a_wall_needs_a_protect_with_wall_neighbour_to_be_admitted() {
    let (mut sim, mut rules, _registry, owner, yard, product) = clean_wall_fixture();
    rules.general.ai_clean_wall_node = true;
    rules.set_phobos_for_test(true);

    let exit = exit_building(
        &mut sim,
        &rules,
        yard,
        product,
        None,
        &mut crate::sim::world::FrameEffects::default(),
    );
    assert_eq!(
        exit,
        BuildingExit::Failed,
        "a wall without a ProtectWithWall neighbour is refused"
    );
    assert!(
        sim.houses[&owner].base_plan().nodes().is_empty(),
        "and its wall node is removed"
    );

    assert!(!wall_protected_by_neighbour(
        &sim.substrate.entities,
        &sim.interner,
        &sim.substrate.occupancy,
        &rules,
        (16, 16),
    ));

    sim.spawn_object("GUARDED", "AIHouse", 17, 16, 0, &rules)
        .unwrap();
    assert!(wall_protected_by_neighbour(
        &sim.substrate.entities,
        &sim.interner,
        &sim.substrate.occupancy,
        &rules,
        (16, 16),
    ));
}

/// Phobos `AINodeWallsOnly=yes` (`0x5887C1`, `0x5885D1`): a direction is
/// admitted only when its adjacent cell is a base node of the same wall type.
#[test]
fn a_wall_run_starts_only_from_a_base_node() {
    let (sim, rules, _registry, owner, _yard, _product) = clean_wall_fixture();
    let wall = rules.object("WALL").unwrap();

    assert!(crate::sim::production::wall_cell_is_base_node(
        &sim.houses,
        &rules,
        owner,
        wall,
        (16, 16)
    ));
    assert!(!crate::sim::production::wall_cell_is_base_node(
        &sim.houses,
        &rules,
        owner,
        wall,
        (20, 20)
    ));
}

/// Phobos `AINodeWallsOnly=yes`: `autofill_walls` extends a run into a
/// direction only when the adjacent cell is a matching base node; with the
/// key off both cardinal directions extend.
#[test]
fn ai_node_walls_only_extends_the_run_into_a_matching_node() {
    for (gate, west_wall) in [(true, false), (false, true)] {
        let (mut sim, mut rules, registry, owner, _yard, _product) = clean_wall_fixture();
        rules.general.ai_node_walls_only = gate;
        rules.set_phobos_for_test(true);
        let wall_type = rules.building_type_index("WALL").unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: wall_type,
                packed_cell: pack_base_plan_cell(17, 16),
                filled: false,
                retry_count: 0,
            }]);
        let wall = rules.object("WALL").unwrap();
        let wall_overlay = registry.id_for_name("WALL").expect("wall overlay");
        // `flat_ground` builds a 32x32 resolved terrain.
        sim.map.overlay_grid = Some(crate::sim::overlay_grid::OverlayGrid::new(32, 32));
        for x in [14, 18] {
            let cell = sim
                .map
                .overlay_grid
                .as_mut()
                .expect("overlay grid")
                .cell_mut_for_test(x, 16);
            cell.overlay_id = Some(wall_overlay);
            cell.wall_owner = Some(owner);
        }
        crate::sim::production::autofill_walls(
            &mut sim,
            &rules,
            &registry,
            wall,
            (16, 16),
            owner,
            &mut crate::sim::world::FrameEffects::default(),
        );
        let has_wall = |x, y| {
            sim.map.overlay_grid.as_ref().is_some_and(|grid| {
                let cell = grid.cell(x, y);
                cell.overlay_id == Some(wall_overlay) && cell.wall_owner == Some(owner)
            })
        };
        assert!(has_wall(17, 16), "gate={gate}: east run");
        assert_eq!(has_wall(15, 16), west_wall, "gate={gate}: west run");
    }
}

/// Phobos `BaseClass_GetBaseNodeIndex_CheckValidBaseNode @ 0x42EB8E`: the
/// open-node (`-1`) lookup rejects a placed Construction Yard node, so the plan
/// moves on instead of replanning the yard through `node_may_replan`.
#[test]
fn ai_forbid_con_yard_rejects_a_placed_yard_node_in_the_open_node_scan() {
    let mut rules = RuleSet::from_ini_with_fixed_art_for_test(
        &IniFile::from_str(
            "[General]\nAIAlternateProductionCreditCutoff=2000\n[AI]\nAIForbidConYard=yes\n\
             [InfantryTypes]\n[AircraftTypes]\n[VehicleTypes]\n\
             [BuildingTypes]\n0=YARD\n1=PLAIN\n\
             [YARD]\nConstructionYard=yes\nPower=10\n[PLAIN]\nPower=-5\n",
        ),
        &IniFile::from_str("[YARD]\nFoundation=2x2\n[PLAIN]\nFoundation=2x2\n"),
    )
    .unwrap();
    assert!(rules.phobos());
    let mut sim = Simulation::new();
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    let owner = sim.interner.intern("AIHouse");
    sim.houses
        .register(HouseState::new(owner, 0, None, false, 10_000, 10));
    let yard = rules.building_type_index("YARD").unwrap();
    let plain = rules.building_type_index("PLAIN").unwrap();
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![
            BasePlanNode {
                type_or_control: yard,
                packed_cell: pack_base_plan_cell(16, 16),
                filled: true,
                retry_count: 0,
            },
            BasePlanNode {
                type_or_control: plain,
                packed_cell: pack_base_plan_cell(20, 20),
                filled: false,
                retry_count: 0,
            },
        ]);

    let find = |sim: &Simulation, rules: &RuleSet| {
        let mut houses = sim.houses.clone();
        find_node(
            &sim.substrate,
            &sim.session,
            &mut houses,
            sim.map.overlay_grid.as_ref(),
            rules,
            owner,
            -1,
            None,
        )
    };
    assert_eq!(
        find(&sim, &rules),
        Some(0),
        "a campaign returns the open node at 0x0042EB7D, before the hook"
    );
    sim.session
        .set_game_mode(crate::sim::scenario_session::ScenarioGameMode::from_legacy_nonzero(true));
    assert_eq!(find(&sim, &rules), Some(1), "the yard node is skipped");
    rules.set_phobos_for_test(false);
    assert_eq!(
        find(&sim, &rules),
        Some(0),
        "without the Phobos switch the placed node is replanned as before"
    );
}

/// `NumConYards` (`ConYards.Count`) counts `BuildingClass` objects: a unit
/// whose type carries `ConstructionYard=yes` must not answer the
/// `AIAutoDeployMCV` / `AISetBaseCenter` gate.
#[test]
fn a_unit_with_the_yard_flag_is_not_a_construction_yard() {
    let rules = RuleSet::from_ini_with_fixed_art_for_test(
        &IniFile::from_str(
            "[BuildingTypes]\n0=YARD\n[VehicleTypes]\n0=YARDU\n\
             [InfantryTypes]\n[AircraftTypes]\n\
             [YARD]\nConstructionYard=yes\n[YARDU]\nConstructionYard=yes\n",
        ),
        &IniFile::from_str("[YARD]\nFoundation=2x2\n[YARDU]\n"),
    )
    .unwrap();
    let mut sim = Simulation::new();
    let owner = sim.interner.intern("AIHouse");
    sim.houses
        .register(HouseState::new(owner, 0, None, false, 10_000, 10));
    for (id, name, category) in [
        (
            1u64,
            "YARD",
            crate::map::entities::EntityCategory::Structure,
        ),
        (2, "YARDU", crate::map::entities::EntityCategory::Unit),
    ] {
        sim.substrate.entities.insert(
            crate::sim::game_entity::GameEntity::new_at_frame_zero_for_test(
                id,
                12,
                12,
                0,
                0,
                owner,
                crate::sim::combat::Health::new(500),
                sim.interner.intern(name),
                category,
                0,
                5,
                false,
            ),
        );
        sim.substrate
            .entities
            .get_mut(id)
            .unwrap()
            .lifecycle
            .set_in_limbo_for_test(false);
    }

    assert_eq!(
        con_yard_count(&sim.substrate.entities, &sim.interner, &rules, owner),
        1,
        "only the building counts"
    );
}

#[test]
fn next_gen_expands_its_perimeter_when_funded_or_under_pressure() {
    use crate::rules::vera_ai::AiProfile;
    let rules = war_factory_rules("IsBaseDefense=yes");
    let mut sim = Simulation::new();
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    let owner = sim.interner.intern("AIHouse");
    let country = sim.interner.intern("Americans");
    let mut house = HouseState::new(owner, 0, Some(country), false, 1200, 10);
    house.set_difficulty_for_test(crate::sim::house_state::HouseDifficulty::Hard);
    house.play_ai_profile(AiProfile::Adaptive, &rules, 0, 0);
    sim.houses.register(house);

    let mut nodes = Vec::new();
    for at in [8, 12, 16, 20] {
        sim.spawn_object("WEAP", "AIHouse", at, 12, 0, &rules).unwrap();
        nodes.push(BasePlanNode {
            type_or_control: rules.building_type_index("WEAP").unwrap(),
            packed_cell: pack_base_plan_cell(i32::from(at), 12),
            filled: true,
            retry_count: 0,
        });
    }
    nodes.push(BasePlanNode {
        type_or_control: -1,
        packed_cell: 0,
        filled: false,
        retry_count: 0,
    });
    nodes.push(BasePlanNode {
        type_or_control: rules.building_type_index("YARD").unwrap(),
        packed_cell: 0,
        filled: false,
        retry_count: 0,
    });
    sim.houses.get_mut(&owner).unwrap().base_plan_mut().set_nodes_for_test(nodes);
    let next = |sim: &mut Simulation| find_node(
        &sim.substrate, &sim.session, &mut sim.houses, None, &rules, owner, -1, None
    );
    assert_eq!(next(&mut sim), Some(5));
    let state = sim.vera_commander_mut(owner).unwrap();
    state.army.raid = 3200;
    state.army.raid_frame = 1;
    assert_eq!(next(&mut sim), Some(4));
    sim.vera_commander_mut(owner).unwrap().army.raid = 0;
    sim.houses.get_mut(&owner).unwrap().economy_mut().add_credits(3000);
    assert_eq!(next(&mut sim), Some(4));
}

/// VERA: a computer house with `[General] BuildingProductionQueue=` keeps one
/// more planned building while its current choice waits. Stock leaves the
/// tail empty.
#[test]
fn building_production_queue_queues_the_next_planned_computer_building() {
    // The plan holds WEAP, POWR and BARR after the filled yard. The tail takes
    // the first open node after WEAP (POWR), not the later BARR, so it follows
    // the plan's order rather than its tail.
    for queue in [false, true] {
        let rules = war_factory_rules(if queue {
            "[General]\nBuildingProductionQueue=yes\n"
        } else {
            ""
        });
        let mut sim = Simulation::new();
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        let owner = sim.interner.intern("AIHouse");
        let country = sim.interner.intern("Americans");
        let house = HouseState::new(owner, 0, Some(country), false, 1000, 10);
        sim.houses.register(house);
        sim.spawn_object("YARD", "AIHouse", 12, 12, 0, &rules).unwrap();
        let yard = rules.building_type_index("YARD").unwrap();
        let weap = rules.building_type_index("WEAP").unwrap();
        let power = rules.building_type_index("POWR").unwrap();
        let barr = rules.building_type_index("BARR").unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: yard,
                    packed_cell: pack_base_plan_cell(12, 12),
                    filled: true,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: weap,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: power,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: barr,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .ai_production_mut()
            .set_for_test(0, weap, true);
        choose_building(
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
        let expected = if queue { vec![power] } else { Vec::new() };
        assert_eq!(
            sim.houses[&owner].ai_production().queued_buildings(),
            expected,
            "queue switch {queue}"
        );
    }
}

/// VERA: the AI tail advances only when the current building leaves the
/// yard, and empties when the option is off.
#[test]
fn ai_building_queue_advances_in_order_or_clears_without_the_option() {
    let mut state = HouseAiProduction::default();
    state.building_choice = 7;
    assert!(state.push_queued_building(8));
    assert!(state.push_queued_building(9));
    assert!(!state.push_queued_building(8), "no duplicate");
    state.advance_building_choice(true);
    assert_eq!(state.building_choice(), 8);
    assert_eq!(state.queued_buildings(), &[9]);
    state.retain_queued_buildings(|type_index| type_index == 9);
    assert_eq!(state.queued_buildings(), &[9]);
    state.retain_queued_buildings(|_| false);
    assert!(state.queued_buildings().is_empty());
    state.advance_building_choice(false);
    assert_eq!(state.building_choice(), -1);
    assert!(state.queued_buildings().is_empty());

    let mut full = HouseAiProduction::default();
    for type_index in 0..4 {
        assert!(full.push_queued_building(type_index));
    }
    assert!(!full.push_queued_building(4), "the fourth slot is the cap");
    assert_eq!(full.queued_buildings().len(), 4);
}

/// A save can carry any `queued_buildings_len`; the fixed tail clamps it
/// instead of panicking.
#[test]
fn ai_building_queue_clamps_a_corrupt_save_length() {
    let mut state = HouseAiProduction::default();
    state.queued_buildings_len = 255;
    assert_eq!(state.queued_buildings().len(), 4);
    state.advance_building_choice(true);
    assert_eq!(state.queued_buildings().len(), 3);
}

#[test]
fn trainer_ai_sw_disabled_defers_sw_and_blocks_enemy_sw_mutation_injection() {
    use crate::sim::cheats::DebugSessionContext;

    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[AI]\nBuildConst=NACNST\n\
         [Countries]\n0=Americans\n1=Russians\n\
         [Americans]\nSide=GDI\n[Russians]\nSide=Nod\n\
         [SuperWeaponTypes]\n0=NukeSpecial\n\
         [NukeSpecial]\nType=MultiMissile\nRechargeTime=5\n\
         [BuildingTypes]\n0=NACNST\n1=NATESTTECH\n2=NAMISL\n3=NAPOWR\n\
         [NACNST]\nStrength=1000\nCost=2500\nOwner=Americans,Russians\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\n\
         [NATESTTECH]\nStrength=800\nCost=2000\nOwner=Americans,Russians\nTechLevel=8\nAIBasePlanningSide=1\n\
         [NAMISL]\nStrength=1000\nCost=5000\nOwner=Russians\nSuperWeapon=NukeSpecial\nTechLevel=10\n\
         [NAPOWR]\nStrength=750\nCost=600\nOwner=Americans,Russians\nTechLevel=1\n\
         [Clear]\nBuildable=yes\n",
    ))
    .unwrap();

    let mut sim = Simulation::with_seed(42);
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);

    let us = sim.interner.intern("Americans");
    let su = sim.interner.intern("Russians");
    sim.houses
        .register(HouseState::new(us, 0, Some(us), true, 10_000, 10));
    sim.houses
        .register(HouseState::new(su, 1, Some(su), false, 10_000, 10));
    sim.session.set_current_house_for_test(Some(us));

    let yard = sim.spawn_object("NACNST", "Russians", 12, 12, 0, &rules).unwrap();
    let _tech = sim.spawn_object("NATESTTECH", "Russians", 16, 12, 0, &rules).unwrap();
    assert!(yard != 0);

    let namisl = rules.building_type_index("NAMISL").unwrap();
    let napowr = rules.building_type_index("NAPOWR").unwrap();
    sim.houses
        .get_mut(&su)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![
            BasePlanNode {
                type_or_control: namisl,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
            BasePlanNode {
                type_or_control: napowr,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
        ]);

    // Enable enemy_sw_mutation while enemy SW rate is DISABLED (0):
    // 1) enemy_sw_mutation_injection must return None;
    // 2) choose_building must NOT pick NAMISL and must move it to the end of BasePlan.
    sim.trainer_update_commander_profile(|p| {
        p.enemy_mutations.enemy_sw_mutation = true;
    })
    .unwrap();
    sim.set_cheat_flags(crate::sim::cheats::CheatFlags {
        sw_enemy_rate: 0,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        enemy_sw_mutation_injection(
            &sim.substrate,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            sim.map.overlay_grid.as_ref(),
            &rules,
            su,
            None,
        ),
        None,
        "sw_enemy_rate==0 must suppress enemy_sw_mutation_injection"
    );

    choose_building(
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
        &mut sim.houses,
        sim.map.zone_grid.as_ref(),
        sim.map.path_grid.as_deref(),
        sim.map.resolved_terrain.as_ref(),
        sim.map.overlay_grid.as_ref(),
        &sim.power_states,
        &sim.trigger_runtime,
        &sim.ext_modules,
        &rules,
        su,
        None,
    );
    assert_eq!(
        sim.houses[&su].ai_production().building_choice,
        -1,
        "choose_building must not select a superweapon when sw_enemy_rate==0"
    );
    assert_eq!(
        sim.houses[&su].base_plan().nodes().last().unwrap().type_or_control,
        namisl,
        "disabled superweapon node must be deferred to the end of BasePlan"
    );

    // Re-enabling enemy SW rate (2 = 1x) with no NAMISL in BasePlan lets enemy_sw_mutation_injection inject NAMISL!
    sim.set_cheat_flags(crate::sim::cheats::CheatFlags {
        sw_enemy_rate: 2,
        ..Default::default()
    })
    .unwrap();
    sim.houses
        .get_mut(&su)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![BasePlanNode {
            type_or_control: napowr,
            packed_cell: 0,
            filled: false,
            retry_count: 0,
        }]);
    let injected = enemy_sw_mutation_injection(
        &sim.substrate,
        &sim.interner,
        &sim.type_tech_levels,
        &sim.session,
        &sim.debug_tools,
        &sim.houses,
        sim.map.overlay_grid.as_ref(),
        &rules,
        su,
        None,
    );
    assert_eq!(
        injected.map(|(_, idx)| idx),
        Some(namisl),
        "T3 mutated enemy with SW enabled must inject faction primary superweapon (NAMISL)"
    );
}

mod base_audit_fix_tests {
    use crate::sim::ai_base_building::*;
    use crate::rules::ini_parser::IniFile;
    use crate::sim::cheats::DebugSessionContext;
    use crate::sim::house_state::HouseState;
    use crate::sim::power_system::PowerState;

    /// Sandbox AI defers a T3 plug until its host stands, then installs it and fills the node.
    #[test]
    fn ai_defers_and_installs_powers_up_building_upgrade_onto_host() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[AI]\nBuildConst=TEST_YARD\n\
             [Countries]\n0=ThirdCountry\n[ThirdCountry]\nSide=ThirdSide\n\
             [Sides]\nGDI=ThirdCountry\nNod=ThirdCountry\nThirdSide=ThirdCountry\n\
             [BuildingTypes]\n0=TEST_YARD\n1=TECH_HOST\n2=TECH_PLUG\n3=TEST_POWER\n\
             [TEST_YARD]\nStrength=1000\nCost=2500\nOwner=ThirdCountry\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nFoundation=2x2\n\
             [TECH_HOST]\nStrength=800\nCost=1500\nOwner=ThirdCountry\nTechLevel=5\nUpgrades=1\nFoundation=2x2\n\
             [TECH_PLUG]\nStrength=400\nCost=1000\nOwner=ThirdCountry\nTechLevel=8\nPowersUpBuilding=TECH_HOST\nFoundation=1x1\n\
             [TEST_POWER]\nStrength=600\nCost=500\nOwner=ThirdCountry\nTechLevel=1\nPower=200\nFoundation=2x2\n\
             [Clear]\nBuildable=yes\n",
        ))
        .unwrap();

        let mut sim = Simulation::with_seed(7);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let owner = sim.interner.intern("ThirdAI");
        let country = sim.interner.intern("ThirdCountry");
        sim.houses
            .register(HouseState::new(owner, 2, Some(country), false, 10_000, 10));
        sim.power_states
            .map_mut_for_test()
            .insert(owner, PowerState::default());

        let yard = sim.spawn_object("TEST_YARD", "ThirdAI", 10, 10, 0, &rules).unwrap();
        let plug_idx = rules.building_type_index("TECH_PLUG").unwrap();
        let power_idx = rules.building_type_index("TEST_POWER").unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: plug_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: power_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);

        // Without a host, choose_building defers the plug to the end of the plan.
        choose_building(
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
        assert_eq!(sim.houses[&owner].ai_production().building_choice(), -1);
        assert_eq!(
            sim.houses[&owner].base_plan().nodes().last().unwrap().type_or_control,
            plug_idx
        );

        // Once the host stands, exit_building installs the plug and satisfies the node.
        let host = sim.spawn_object("TECH_HOST", "ThirdAI", 14, 10, 0, &rules).unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: plug_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            }]);
        let product = sim
            .construct_object_limbo_at_height(
                "TECH_PLUG",
                "ThirdAI",
                0,
                0,
                0,
                0,
                &rules,
                &mut FrameEffects::empty(),
            )
            .expect("held upgrade product");
        let mut effects = FrameEffects::empty();
        let exit = exit_building(&mut sim, &rules, yard, product, None, &mut effects);
        assert_eq!(exit, BuildingExit::Placed);
        assert_eq!(
            sim.substrate.entities.get(host).unwrap().building_upgrades().count(),
            1
        );
        let node = sim.houses[&owner].base_plan().nodes()[0];
        assert!(node.filled);
        assert!(node_satisfied(
            &sim.substrate,
            sim.map.overlay_grid.as_ref(),
            &rules,
            owner,
            &node,
            None
        ));
    }

    /// Soviet `NavalAirAmphibious` expands `NAYARD` (not Allied `GAYARD`),
    /// and `BunkerCrawlArmorPush` counts standing `is_base_defense` buildings rather than `-1`.
    #[test]
    fn dynamic_ai_crazy_expansion_picks_own_shipyard_and_interleaves_bunker_crawl() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[General]\nShipyard=GAYARD,NAYARD\nBaseUnit=AMCV,SMCV\nHarvesterUnit=HARV\n\
             AIExtraRefineries=0,0,0\nAISlaveMinerNumber=1,1,1\n\
             AlliedBaseDefenseCounts=0,0,0\nSovietBaseDefenseCounts=0,0,0\n\
             [AI]\nBuildConst=GACNST,NACNST\nBuildPower=GAPOWR,NAPOWR\nBuildRefinery=GAREFN,NAREFN\n\
             BuildWeapons=GAWEAP,NAWEAP\nBuildBarracks=GAPILE,NAHAND\nBuildRadar=NARADR\nBuildTech=NATECH\n\
             [Sides]\nGDI=Americans\nNod=Russians\n\
             [Countries]\n0=Americans\n1=Russians\n\
             [Americans]\nSide=GDI\nMultiplay=yes\n[Russians]\nSide=Nod\nMultiplay=yes\n\
             [VehicleTypes]\n0=AMCV\n1=SMCV\n2=HARV\n\
             [AMCV]\nStrength=1000\nOwner=Americans\nDeploysInto=GACNST\n\
             [SMCV]\nStrength=1000\nOwner=Russians\nDeploysInto=NACNST\n\
             [HARV]\nStrength=500\nOwner=Americans,Russians\n\
             [BuildingTypes]\n0=GACNST\n1=NACNST\n2=GAYARD\n3=NAYARD\n4=NAWEAP\n5=NAHAND\n6=NALASR\n7=GAPOWR\n8=NAPOWR\n9=GAREFN\n10=NAREFN\n11=NARADR\n12=NATECH\n\
             [GACNST]\nStrength=1000\nCost=2500\nOwner=Americans\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
             [NACNST]\nStrength=1000\nCost=2500\nOwner=Russians\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=yes\n\
             [GAPOWR]\nStrength=600\nCost=500\nOwner=Americans\nPower=200\nTechLevel=1\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
             [NAPOWR]\nStrength=600\nCost=500\nOwner=Russians\nPower=200\nTechLevel=1\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=yes\n\
             [GAREFN]\nStrength=800\nCost=2000\nOwner=Americans\nRefinery=yes\nTechLevel=2\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
             [NAREFN]\nStrength=800\nCost=2000\nOwner=Russians\nRefinery=yes\nTechLevel=2\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=yes\n\
             [NARADR]\nStrength=800\nCost=1000\nOwner=Russians\nTechLevel=5\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=no\n\
             [NATECH]\nStrength=800\nCost=2000\nOwner=Russians\nTechLevel=8\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=no\n\
             [GAYARD]\nStrength=800\nCost=1000\nOwner=Americans,Russians\nFactory=UnitType\nNaval=yes\nTechLevel=4\nPrerequisite=GACNST\nAIBasePlanningSide=0\nFoundation=2x2\n\
             [NAYARD]\nStrength=800\nCost=1000\nOwner=Americans,Russians\nFactory=UnitType\nNaval=yes\nTechLevel=4\nPrerequisite=NACNST\nAIBasePlanningSide=1\nFoundation=2x2\n\
             [NAWEAP]\nStrength=800\nCost=2000\nOwner=Americans,Russians\nFactory=UnitType\nTechLevel=3\nPrerequisite=NACNST\nAIBasePlanningSide=1\nFoundation=2x2\n\
             [NAHAND]\nStrength=600\nCost=500\nOwner=Americans,Russians\nFactory=InfantryType\nTechLevel=1\nPrerequisite=NACNST\nAIBasePlanningSide=1\nFoundation=2x2\n\
             [NALASR]\nStrength=500\nCost=500\nOwner=Russians\nIsBaseDefense=yes\nPrimary=LaserW\nTechLevel=2\nPrerequisite=NACNST\nAIBasePlanningSide=1\nFoundation=1x1\n\
             [Weapons]\n0=LaserW\n[LaserW]\nDamage=50\n\
             [Clear]\nBuildable=yes\n",
        ))
        .unwrap();

        let mut sim = Simulation::with_seed(9);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let us = sim.interner.intern("Americans");
        sim.houses
            .register(HouseState::new(us, 0, Some(us), true, 20_000, 10));
        sim.session.set_current_house_for_test(Some(us));

        let (house_key, _) = sim
            .trainer_spawn_dynamic_ai_at_cell(
                Some((10, 10)),
                crate::sim::ai_doctrine::AiSpawnAllegiance::AllyHelper,
                1,
                Some("soviet_naval_air_amphib"),
                &rules,
            )
            .expect("spawn soviet dynamic AI");
        let su = sim.interner.intern(&house_key);
        let house_idx =
            crate::sim::ai_doctrine::AiDoctrineState::house_index_of(&sim.houses, su).unwrap();
        let yard_cell = if sim.houses[&su].build_const_order().is_empty() {
            let _ = sim.spawn_object("NACNST", &house_key, 10, 10, 0, &rules).unwrap();
            (10u16, 10u16)
        } else {
            let yid = sim.houses[&su].build_const_order()[0];
            let y = sim.substrate.entities.get(yid).unwrap();
            (y.position.rx(), y.position.ry())
        };

        let nacnst_idx = rules.building_type_index("NACNST").unwrap();
        let nayard_idx = rules.building_type_index("NAYARD").unwrap();
        let naweap_idx = rules.building_type_index("NAWEAP").unwrap();
        let nalasr_idx = rules.building_type_index("NALASR").unwrap();
        sim.houses
            .get_mut(&su)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: nacnst_idx,
                packed_cell: pack_base_plan_cell(i32::from(yard_cell.0), i32::from(yard_cell.1)),
                filled: true,
                retry_count: 0,
            }]);

        // Soviet NavalAirAmphibious must pick NAYARD (not GAYARD!).
        let pick = dynamic_ai_crazy_expansion(
            &sim.substrate,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            sim.map.resolved_terrain.as_ref(),
            sim.map.overlay_grid.as_ref(),
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            su,
            None,
            false,
        );
        assert_eq!(pick.map(|(_, idx)| idx), Some(nayard_idx));

        // Switch to BunkerCrawlArmorPush with 3 standing NALASR turrets and 0 War Factories:
        // must interleave NAWEAP instead of endlessly injecting `-1` defenses!
        sim.debug_tools.ai_doctrine_mut().assign_house_doctrine(
            house_idx,
            "soviet_bunker_armor",
            crate::sim::ai_doctrine::AiSpawnAllegiance::AllyHelper,
        );
        let mut plan_nodes = vec![BasePlanNode {
            type_or_control: nacnst_idx,
            packed_cell: pack_base_plan_cell(i32::from(yard_cell.0), i32::from(yard_cell.1)),
            filled: true,
            retry_count: 0,
        }];
        for x in [14u16, 16, 18] {
            let _ = sim.spawn_object("NALASR", &house_key, x, 10, 0, &rules).unwrap();
            plan_nodes.push(BasePlanNode {
                type_or_control: nalasr_idx,
                packed_cell: pack_base_plan_cell(i32::from(x), 10),
                filled: true,
                retry_count: 0,
            });
        }
        sim.houses
            .get_mut(&su)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(plan_nodes);

        let pick2 = dynamic_ai_crazy_expansion(
            &sim.substrate,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            sim.map.resolved_terrain.as_ref(),
            sim.map.overlay_grid.as_ref(),
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            su,
            None,
            false,
        );
        assert_eq!(
            pick2.map(|(_, idx)| idx),
            Some(naweap_idx),
            "BunkerCrawlArmorPush with 3 standing defenses and 0 factories must build NAWEAP, not starve factories with -1"
        );
    }

    /// Dynamic AI must cap non-damaging support aura buildings (`Damage=0, NeverUse=yes`)
    /// at 2 per house, deferring a 3rd aura node instead of selecting it.
    #[test]
    fn dynamic_ai_caps_support_aura_buildings_at_two() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[General]\nBaseUnit=AMCV,SMCV\nHarvesterUnit=HARV\n\
             AIExtraRefineries=0,0,0\nAISlaveMinerNumber=1,1,1\n\
             AlliedBaseDefenseCounts=0,0,0\nSovietBaseDefenseCounts=0,0,0\n\
             [AI]\nBuildConst=GACNST,NACNST\nBuildPower=GAPOWR,NAPOWR\nBuildRefinery=GAREFN,NAREFN\n\
             BuildWeapons=GAWEAP,NAWEAP\nBuildBarracks=GAPILE,NAHAND\nBuildRadar=NARADR\nBuildTech=NATECH\n\
             [Sides]\nGDI=Americans\nNod=Russians\n\
             [Countries]\n0=Americans\n1=Russians\n\
             [Americans]\nSide=GDI\nMultiplay=yes\n[Russians]\nSide=Nod\nMultiplay=yes\n\
             [VehicleTypes]\n0=AMCV\n1=SMCV\n2=HARV\n\
             [AMCV]\nStrength=1000\nOwner=Americans\nDeploysInto=GACNST\n\
             [SMCV]\nStrength=1000\nOwner=Russians\nDeploysInto=NACNST\n\
             [HARV]\nStrength=500\nOwner=Americans,Russians\n\
             [Weapons]\n0=AuraW\n[AuraW]\nDamage=0\nNeverUse=yes\n\
             [BuildingTypes]\n0=GACNST\n1=NACNST\n2=GAPOWR\n3=NAPOWR\n4=GAREFN\n5=NAREFN\n6=GAWEAP\n7=NAWEAP\n8=GAPILE\n9=NAHAND\n10=NARADR\n11=NATECH\n12=AURA\n\
             [GACNST]\nStrength=1000\nCost=2500\nOwner=Americans\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
             [NACNST]\nStrength=1000\nCost=2500\nOwner=Russians\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=yes\n\
             [GAPOWR]\nStrength=600\nCost=500\nOwner=Americans\nPower=200\nTechLevel=1\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
             [NAPOWR]\nStrength=600\nCost=500\nOwner=Russians\nPower=200\nTechLevel=1\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=yes\n\
             [GAREFN]\nStrength=800\nCost=2000\nOwner=Americans\nRefinery=yes\nTechLevel=2\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
             [NAREFN]\nStrength=800\nCost=2000\nOwner=Russians\nRefinery=yes\nTechLevel=2\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=yes\n\
             [GAWEAP]\nStrength=800\nCost=2000\nOwner=Americans\nFactory=UnitType\nTechLevel=3\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
             [NAWEAP]\nStrength=800\nCost=2000\nOwner=Russians\nFactory=UnitType\nTechLevel=3\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=yes\n\
             [GAPILE]\nStrength=600\nCost=500\nOwner=Americans\nFactory=InfantryType\nTechLevel=1\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
             [NAHAND]\nStrength=600\nCost=500\nOwner=Russians\nFactory=InfantryType\nTechLevel=1\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=yes\n\
             [NARADR]\nStrength=800\nCost=1000\nOwner=Russians\nTechLevel=5\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=no\n\
             [NATECH]\nStrength=800\nCost=2000\nOwner=Russians\nTechLevel=8\nAIBasePlanningSide=1\nFoundation=2x2\nAIBuildThis=no\n\
             [AURA]\nStrength=500\nCost=1000\nOwner=Russians\nPrimary=AuraW\nIsBaseDefense=yes\nTechLevel=5\nPrerequisite=NACNST\nAIBasePlanningSide=1\nFoundation=1x1\n\
             [Clear]\nBuildable=yes\n",
        ))
        .unwrap();

        let mut sim = Simulation::with_seed(11);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let us = sim.interner.intern("Americans");
        sim.houses
            .register(HouseState::new(us, 0, Some(us), true, 20_000, 10));
        sim.session.set_current_house_for_test(Some(us));

        let (house_key, _) = sim
            .trainer_spawn_dynamic_ai_at_cell(
                Some((10, 10)),
                crate::sim::ai_doctrine::AiSpawnAllegiance::AllyHelper,
                1,
                Some("soviet_bunker_armor"),
                &rules,
            )
            .expect("spawn soviet dynamic AI");
        let su = sim.interner.intern(&house_key);
        if sim.houses[&su].build_const_order().is_empty() {
            let _ = sim.spawn_object("NACNST", &house_key, 10, 10, 0, &rules).unwrap();
        }
        // Spawn 2 living AURA buildings (reaching cap = 2).
        let _ = sim.spawn_object("AURA", &house_key, 14, 10, 0, &rules).unwrap();
        let _ = sim.spawn_object("AURA", &house_key, 16, 10, 0, &rules).unwrap();

        let aura_idx = rules.building_type_index("AURA").unwrap();
        let napowr_idx = rules.building_type_index("NAPOWR").unwrap();
        sim.houses
            .get_mut(&su)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: aura_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: napowr_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);

        choose_building(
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
            &mut sim.houses,
            sim.map.zone_grid.as_ref(),
            sim.map.path_grid.as_deref(),
            sim.map.resolved_terrain.as_ref(),
            sim.map.overlay_grid.as_ref(),
            &sim.power_states,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            su,
            None,
        );
        assert_eq!(sim.houses[&su].ai_production().building_choice(), -1);
        assert_eq!(
            sim.houses[&su].base_plan().nodes().last().unwrap().type_or_control,
            aura_idx,
            "3rd support aura node must be deferred once 2 aura buildings already exist"
        );
    }

    #[test]
    fn destroyed_or_dying_conyard_blocks_building_choice_and_cancels_house_building_queue() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[AI]\nBuildConst=TEST_YARD\nBuildPower=TEST_POWER\n\
             [Countries]\n0=Americans\n[Americans]\nSide=GDI\n\
             [Sides]\nGDI=Americans\n\
             [BuildingTypes]\n0=TEST_YARD\n1=TEST_POWER\n2=TEST_WEAP\n\
             [TEST_YARD]\nStrength=1000\nCost=2500\nOwner=Americans\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nFoundation=2x2\n\
             [TEST_POWER]\nStrength=600\nCost=500\nOwner=Americans\nTechLevel=1\nPower=200\nFoundation=2x2\n\
             [TEST_WEAP]\nStrength=1000\nCost=2000\nOwner=Americans\nTechLevel=1\nFactory=UnitType\nFoundation=2x2\n\
             [Clear]\nBuildable=yes\n",
        ))
        .unwrap();

        let mut sim = Simulation::with_seed(11);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let owner = sim.interner.intern("AllyAI_YardTest");
        let country = sim.interner.intern("Americans");
        sim.houses
            .register(HouseState::new(owner, 0, Some(country), false, 15_000, 10));
        sim.debug_tools.helper_ai_houses.push(owner);

        let yard = sim
            .spawn_object("TEST_YARD", "AllyAI_YardTest", 10, 10, 0, &rules)
            .unwrap();
        let weap = sim
            .spawn_object("TEST_WEAP", "AllyAI_YardTest", 14, 10, 0, &rules)
            .unwrap();
        let pwr_idx = rules.building_type_index("TEST_POWER").unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: pwr_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            }]);
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .ai_production_mut()
            .set_for_test(0, pwr_idx, true);

        // Enqueue a house-owned building production order while the yard is alive.
        let pwr_sel = crate::sim::production::ProductionSelection::for_type(
            &rules,
            rules.object("TEST_POWER").unwrap(),
        )
        .unwrap();
        let mut effects = FrameEffects::empty();
        assert!(
            crate::sim::production::enqueue_selected(&mut sim, &rules, owner, pwr_sel, &mut effects, false)
                .is_ok()
        );
        assert!(
            sim.production
                .factories()
                .view(owner, crate::sim::production::ProductionCategory::Building)
                .is_some_and(|v| v.object.is_some())
        );

        // Destroy the Construction Yard (set HP to 0 / dying even before pointer expiry!).
        sim.substrate
            .entities
            .get_mut(yard)
            .unwrap()
            .health
            .set_for_test(0);
        assert!(
            !house_has_live_building_yard(
                &sim.substrate.entities,
                &sim.interner,
                &sim.houses,
                &rules,
                owner,
            ),
            "yard with 0 HP must not count as a live building yard"
        );

        // 1. choose_building immediately clears stale building_choice instead of retaining it.
        choose_building(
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
        assert_eq!(sim.houses[&owner].ai_production().building_choice(), -1);

        // 2. Surviving War Factory tick cancels any pending house Building queue!
        crate::sim::production::factory_ai(&mut sim, &rules, weap, None, &mut effects);
        assert!(
            sim.production
                .factories()
                .view(owner, crate::sim::production::ProductionCategory::Building)
                .is_none_or(|v| v.object.is_none()),
            "yardless AI house must have its pending house Building queue cancelled"
        );

        // 3. Direct exit_building attempt fails cleanly when the yard is dead.
        let held = sim
            .construct_object_limbo_at_height(
                "TEST_POWER",
                "AllyAI_YardTest",
                0,
                0,
                0,
                0,
                &rules,
                &mut effects,
            )
            .unwrap();
        assert_eq!(
            exit_building(&mut sim, &rules, yard, held, None, &mut effects),
            BuildingExit::Failed
        );
    }

    #[test]
    fn sw_disabled_never_defers_support_power_tech_lab_or_powers_up_plug() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[AI]\nBuildConst=YARD\nBuildTech=TECH_LAB\n\
             [Countries]\n0=ThirdCountry\n[ThirdCountry]\nSide=ThirdSide\n\
             [Sides]\nGDI=ThirdCountry\nNod=ThirdCountry\nThirdSide=ThirdCountry\n\
             [SuperWeaponTypes]\n0=LabSupportSW\n1=ApexDoomSW\n\
             [LabSupportSW]\nType=PsychicReveal\nRechargeTime=3\nDisableableFromShell=no\n\
             [ApexDoomSW]\nType=PsychicDominator\nRechargeTime=10\nDisableableFromShell=no\n\
             [BuildingTypes]\n0=YARD\n1=TECH_LAB\n2=SUB_PLUG\n3=DOOM_SW\n\
             [YARD]\nStrength=1000\nCost=2500\nOwner=ThirdCountry\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nFoundation=2x2\n\
             [TECH_LAB]\nStrength=800\nCost=1500\nOwner=ThirdCountry\nTechLevel=5\nUpgrades=1\nSuperWeapon=LabSupportSW\nFoundation=2x2\n\
             [SUB_PLUG]\nStrength=400\nCost=1000\nOwner=ThirdCountry\nTechLevel=8\nPowersUpBuilding=TECH_LAB\nSuperWeapon=LabSupportSW\nFoundation=1x1\n\
             [DOOM_SW]\nStrength=1000\nCost=5000\nOwner=ThirdCountry\nTechLevel=10\nSuperWeapon=ApexDoomSW\nFoundation=2x2\n\
             [Clear]\nBuildable=yes\n",
        ))
        .unwrap();

        let mut sim = Simulation::with_seed(13);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        // Disable AI superweapons (`flags.sw_ally_rate = 0`, `flags.sw_enemy_rate = 0`).
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.session.game_options_mut_for_test().super_weapons = false;
        sim.debug_tools.flags.sw_ally_rate = 0;
        sim.debug_tools.flags.sw_enemy_rate = 0;

        let owner = sim.interner.intern("ThirdAI");
        let country = sim.interner.intern("ThirdCountry");
        sim.houses
            .register(HouseState::new(owner, 2, Some(country), false, 15_000, 10));
        let _yard = sim.spawn_object("YARD", "ThirdAI", 10, 10, 0, &rules).unwrap();

        let doom_idx = rules.building_type_index("DOOM_SW").unwrap();
        let lab_idx = rules.building_type_index("TECH_LAB").unwrap();
        let plug_idx = rules.building_type_index("SUB_PLUG").unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: doom_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: lab_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);

        // Call 1: DOOM_SW is deferred to the end because sw_disabled=true; Call 2 picks TECH_LAB!
        for _ in 0..2 {
            choose_building(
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
        }
        assert_eq!(
            sim.houses[&owner].ai_production().building_choice(),
            lab_idx,
            "TECH_LAB with minor support power must NOT be blocked when superweapons are disabled"
        );

        // Once TECH_LAB stands, SUB_PLUG must also be selectable with superweapons disabled!
        let _host = sim.spawn_object("TECH_LAB", "ThirdAI", 14, 10, 0, &rules).unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .ai_production_mut()
            .clear_building_choice();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: plug_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            }]);
        choose_building(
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
        assert_eq!(
            sim.houses[&owner].ai_production().building_choice(),
            plug_idx,
            "PowersUpBuilding plug with support power must NOT be blocked when superweapons are disabled"
        );
    }

    #[test]
    fn cross_subfaction_splices_sibling_plugs_and_periodic_anchors_and_blocks_forbidden_buildings() {
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiPeriodicSpawn, AiPresetExt, AiRatioItem, AiRoleWeights,
            AiTacticalStyle, AiTechTempo,
        };

        static EXT_MACRO: AiPresetExt = AiPresetExt {
            bypass_campaign_tech_cap: true,
            cross_subfaction: true,
            strict_queues: true,
            forbidden_buildings: &["CUSTOM_FORBIDDEN_BLDG"],
            vehicle_queue: &[AiRatioItem {
                type_id: "CUSTOM_HVY_TANK",
                weight: 4,
            }],
            building_periodic_spawns: &[AiPeriodicSpawn {
                anchor_buildings: &["CUSTOM_SW_ANCHOR"],
                composition: &[("CUSTOM_HVY_TANK", 2)],
                interval_frames: 600,
                maintain_count: true,
                chrono_strike: false,
                is_naval_staging: false,
                ..AiPeriodicSpawn::EMPTY
            }],
            ..AiPresetExt::EMPTY
        };
        static PRESET_MACRO: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_synth_macro_subfaction",
            name_zh: "测试跨子阵营基建",
            side_index: 0,
            country_hint: "SubNationA",
            style: AiTacticalStyle::InfantryArmorCombined,
            tempo: AiTechTempo::T3HighTech,
            preferred_units: &[],
            weights: AiRoleWeights::new(20, 20, 40, 20, 20, 20, 20, 10),
            attack_threshold: 6,
            ext: &EXT_MACRO,
        };

        let rules = {
            let _ares = crate::rules::ares_switch::read_ares_way(true);
            RuleSet::from_ini(&IniFile::from_str(
                "[AI]\nBuildConst=SIDE_YARD\nBuildPower=SIDE_PWR\nBuildRefinery=SIDE_REFN\nBuildWeapons=SIDE_WF\nBuildTech=SIDE_TECH_HOST\n\
                 [Countries]\n0=SubNationA\n1=SubNationB\n\
                 [SubNationA]\nSide=GDI\n[SubNationB]\nSide=GDI\n\
                 [Sides]\nGDI=SubNationA,SubNationB\n\
                 [SuperWeaponTypes]\n0=AnchorWarpSW\n\
                 [AnchorWarpSW]\nType=ChronoSphere\nRechargeTime=7\nDisableableFromShell=yes\n\
                 [BuildingTypes]\n0=SIDE_YARD\n1=SIDE_PWR\n2=SIDE_REFN\n3=SIDE_WF\n4=SIDE_TECH_HOST\n5=SIBLING_PLUG\n6=CUSTOM_SW_ANCHOR\n7=CUSTOM_FORBIDDEN_BLDG\n\
                 [SIDE_YARD]\nOwner=SubNationA,SubNationB\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=-1\nStrength=1000\nFoundation=2x2\n\
                 [SIDE_PWR]\nOwner=SubNationA,SubNationB\nPower=300\nTechLevel=1\nCost=600\nStrength=600\nFoundation=2x2\n\
                 [SIDE_REFN]\nOwner=SubNationA,SubNationB\nRefinery=yes\nResourceDestination=yes\nTechLevel=1\nCost=1500\nStrength=800\nPrerequisite=SIDE_PWR\nFoundation=2x2\n\
                 [SIDE_WF]\nOwner=SubNationA,SubNationB\nFactory=UnitType\nTechLevel=2\nCost=2000\nStrength=900\nPrerequisite=SIDE_REFN\nFoundation=2x2\n\
                 [SIDE_TECH_HOST]\nOwner=SubNationA,SubNationB\nUpgrades=1\nTechLevel=6\nCost=1800\nStrength=800\nPrerequisite=SIDE_WF\nFoundation=2x2\n\
                 [SIBLING_PLUG]\nOwner=SubNationA,SubNationB\nRequiredHouses=SubNationB\nFactoryOwners=SubNationB\nPowersUpBuilding=SIDE_TECH_HOST\nTechLevel=8\nCost=1000\nStrength=400\nPrerequisite=SIDE_TECH_HOST\nFoundation=1x1\n\
                 [CUSTOM_SW_ANCHOR]\nOwner=SubNationA,SubNationB\nSuperWeapon=AnchorWarpSW\nTechLevel=9\nCost=2500\nStrength=900\nPrerequisite=SIDE_TECH_HOST\nFoundation=2x2\n\
                 [CUSTOM_FORBIDDEN_BLDG]\nOwner=SubNationA,SubNationB\nTechLevel=2\nCost=800\nStrength=600\nFoundation=2x2\n\
                 [VehicleTypes]\n0=CUSTOM_HVY_TANK\n\
                 [CUSTOM_HVY_TANK]\nOwner=SubNationA,SubNationB\nRequiredHouses=SubNationB\nPrerequisite=SIDE_WF,SIBLING_PLUG\nCost=1800\nTechLevel=9\nStrength=600\n\
                 [Clear]\nBuildable=yes\n",
            ))
            .unwrap()
        };

        let mut sim = Simulation::with_seed(21);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);

        let owner = sim.interner.intern("AllyAI_Macro");
        let country = sim.interner.intern("SubNationA");
        sim.houses
            .register(HouseState::new(owner, 0, Some(country), false, 50_000, 10));
        sim.debug_tools.helper_ai_houses.push(owner);
        let _guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
            owner,
            &PRESET_MACRO,
        );
        sim.spawn_object("SIDE_YARD", "AllyAI_Macro", 10, 10, 0, &rules)
            .unwrap();
        sim.spawn_object("SIDE_PWR", "AllyAI_Macro", 14, 10, 0, &rules)
            .unwrap();
        sim.spawn_object("SIDE_REFN", "AllyAI_Macro", 18, 10, 0, &rules)
            .unwrap();

        let forbidden_idx = rules.building_type_index("CUSTOM_FORBIDDEN_BLDG").unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: forbidden_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            }]);

        // Forbidden building must be rejected by `can_build` AND purged from `BasePlan`, while
        // `SIDE_WF -> SIDE_TECH_HOST -> SIBLING_PLUG` and `CUSTOM_SW_ANCHOR` are spliced in order!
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
                rules.object("CUSTOM_FORBIDDEN_BLDG").unwrap(),
                false,
                false,
            ),
            crate::sim::production::CanBuild::No
        );

        choose_building(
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

        let planned_ids: Vec<&str> = sim.houses[&owner]
            .base_plan()
            .nodes()
            .iter()
            .filter_map(|n| rules.building_type_at(n.type_or_control).map(|t| t.id.as_str()))
            .collect();
        assert!(
            !planned_ids.contains(&"CUSTOM_FORBIDDEN_BLDG"),
            "forbidden_buildings must be purged from BasePlan: {planned_ids:?}"
        );
        let pos = |id: &str| {
            planned_ids
                .iter()
                .position(|&x| x == id)
                .unwrap_or_else(|| panic!("missing {id} in {planned_ids:?}"))
        };
        assert!(pos("SIDE_WF") < pos("SIDE_TECH_HOST"), "{planned_ids:?}");
        assert!(pos("SIDE_TECH_HOST") < pos("SIBLING_PLUG"), "{planned_ids:?}");
        assert!(pos("SIDE_TECH_HOST") < pos("CUSTOM_SW_ANCHOR"), "{planned_ids:?}");
    }

    #[test]
    fn factory_caps_runways_and_defense_after_production_work_across_all_4_prod_speeds() {
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiFactoryCaps, AiPresetExt, AiProdSpeed, AiRatioItem, AiRoleWeights,
            AiTacticalStyle, AiTechTempo,
        };

        static EXT_CAPS: AiPresetExt = AiPresetExt {
            defense_after_production: true,
            factory_caps: AiFactoryCaps {
                barracks: Some(1),
                war_factory: Some(2),
                airfield: Some(1),
                runway: Some(3),
                shipyard: Some(2),
                runway_types: &["CUSTOM_RUNWAY"],
            },
            bypass_build_limit_types: &["CUSTOM_DEF_B"],
            defense_queue: &[
                AiRatioItem {
                    type_id: "CUSTOM_DEF_A",
                    weight: 4,
                },
                AiRatioItem {
                    type_id: "CUSTOM_DEF_B",
                    weight: 4,
                },
            ],
            ..AiPresetExt::EMPTY
        };
        static PRESET_CAPS: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_synth_factory_caps",
            name_zh: "测试四档产能上限与后置防御",
            side_index: 0,
            country_hint: "Americans",
            style: AiTacticalStyle::InfantryArmorCombined,
            tempo: AiTechTempo::T2Mid,
            preferred_units: &[],
            weights: AiRoleWeights::new(20, 20, 40, 20, 20, 20, 20, 10),
            attack_threshold: 6,
            ext: &EXT_CAPS,
        };

        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[AI]\nBuildConst=CUSTOM_YARD\nBuildPower=CUSTOM_PWR\nBuildRefinery=CUSTOM_REFN\nBuildBarracks=CUSTOM_BARR\nBuildWeapons=CUSTOM_WF\nShipyard=CUSTOM_SYARD\n\
             [Countries]\n0=Americans\n[Americans]\nSide=GDI\n[Sides]\nGDI=Americans\n\
             [Weapons]\n0=DefGun\n[Warheads]\n0=AP\n\
             [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [DefGun]\nDamage=60\nROF=40\nRange=7\nWarhead=AP\n\
             [BuildingTypes]\n0=CUSTOM_YARD\n1=CUSTOM_PWR\n2=CUSTOM_REFN\n3=CUSTOM_BARR\n4=CUSTOM_WF\n5=CUSTOM_AIR_HQ\n6=CUSTOM_RUNWAY\n7=CUSTOM_SYARD\n8=CUSTOM_DEF_A\n9=CUSTOM_DEF_B\n\
             [CUSTOM_YARD]\nOwner=Americans\nConstructionYard=yes\nFactory=BuildingType\nBaseNormal=yes\nTechLevel=1\nStrength=1000\nFoundation=2x2\n\
             [CUSTOM_PWR]\nOwner=Americans\nPower=600\nBaseNormal=yes\nTechLevel=1\nCost=500\nStrength=600\nFoundation=2x2\n\
             [CUSTOM_REFN]\nOwner=Americans\nRefinery=yes\nResourceDestination=yes\nBaseNormal=yes\nTechLevel=1\nCost=1200\nStrength=800\nFoundation=2x2\n\
             [CUSTOM_BARR]\nOwner=Americans\nFactory=InfantryType\nBaseNormal=yes\nTechLevel=1\nCost=500\nStrength=600\nFoundation=2x2\n\
             [CUSTOM_WF]\nOwner=Americans\nFactory=UnitType\nBaseNormal=yes\nTechLevel=1\nCost=1500\nStrength=900\nFoundation=2x2\n\
             [CUSTOM_AIR_HQ]\nOwner=Americans\nFactory=AircraftType\nHelipad=yes\nNumberOfDocks=4\nBuildLimit=1\nBaseNormal=yes\nTechLevel=2\nCost=1200\nStrength=800\nFoundation=2x2\n\
             [CUSTOM_RUNWAY]\nOwner=Americans\nFactory=AircraftType\nHelipad=yes\nNumberOfDocks=4\nTechLevel=2\nCost=800\nStrength=600\nFoundation=2x2\n\
             [CUSTOM_SYARD]\nOwner=Americans\nFactory=UnitType\nNaval=yes\nWaterBound=yes\nTechLevel=2\nCost=1200\nStrength=900\nFoundation=2x2\n\
             [CUSTOM_DEF_A]\nOwner=Americans\nBuildCat=Combat\nBuildLimit=1\nPrimary=DefGun\nTechLevel=2\nCost=1000\nStrength=700\nFoundation=1x1\n\
             [CUSTOM_DEF_B]\nOwner=Americans\nBuildCat=Combat\nBuildLimit=1\nPrimary=DefGun\nTechLevel=2\nCost=1200\nStrength=750\nFoundation=1x1\n\
             [Clear]\nBuildable=yes\n",
        ))
        .unwrap();

        for speed in AiProdSpeed::ALL {
            let mut sim = Simulation::with_seed(31);
            crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
            sim.intern_rule_type_ids(&rules);
            sim.resolve_type_handles(&rules);
            sim.set_debug_session_context(DebugSessionContext::Offline);
            sim.debug_tools.ai_doctrine_mut().prod_speed = speed;

            let owner = sim.interner.intern("AllyAI_Caps");
            let country = sim.interner.intern("Americans");
            let mut house = HouseState::new(owner, 0, Some(country), false, 80_000, 10);
            house.set_base_center((12, 12));
            house.anchor_base_plan((12, 12));
            sim.houses.register(house);
            sim.debug_tools.helper_ai_houses.push(owner);
            let _guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
                owner,
                &PRESET_CAPS,
            );

            sim.spawn_object("CUSTOM_YARD", "AllyAI_Caps", 12, 12, 0, &rules)
                .unwrap();
            sim.spawn_object("CUSTOM_PWR", "AllyAI_Caps", 15, 12, 0, &rules)
                .unwrap();
            sim.spawn_object("CUSTOM_REFN", "AllyAI_Caps", 18, 12, 0, &rules)
                .unwrap();
            crate::sim::power_system::tick_power_states(
                &mut sim.power_states,
                &mut sim.substrate.entities,
                &rules,
                &sim.interner,
                sim.session.binary_frame(),
            );

            let def_a_idx = rules.building_type_index("CUSTOM_DEF_A").unwrap();
            let def_b_idx = rules.building_type_index("CUSTOM_DEF_B").unwrap();

            // Seed a `-1` defense node at the front: `defense_after_production` MUST defer it
            // while expanding `1 CUSTOM_BARR + 2 CUSTOM_WF + 1 CUSTOM_AIR_HQ + 3 CUSTOM_RUNWAY`!
            sim.houses
                .get_mut(&owner)
                .unwrap()
                .base_plan_mut()
                .set_nodes_for_test(vec![BasePlanNode {
                    type_or_control: -1,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                }]);

            let mut built_factories: Vec<String> = Vec::new();
            for step in 0..7 {
                choose_building(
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
                let chosen = sim.houses[&owner].ai_production().building_choice();
                assert!(
                    chosen >= 0 && chosen != def_a_idx && chosen != def_b_idx,
                    "speed={speed:?} step={step}: defense must be deferred until factory_caps finish, got {chosen}"
                );
                let b_id = rules.building_type_at(chosen).unwrap().id.clone();
                let sx = 12 + ((step as u16 % 4) * 3);
                let sy = 16 + ((step as u16 / 4) * 3);
                sim.spawn_object(&b_id, "AllyAI_Caps", sx, sy, 0, &rules)
                    .unwrap();
                // Mark the satisfied node placed in BasePlan and clear building_choice for next pick.
                if let Some(n_idx) = find_node(
                    &sim.substrate,
                    &sim.session,
                    &mut sim.houses,
                    sim.map.overlay_grid.as_ref(),
                    &rules,
                    owner,
                    chosen,
                    None,
                ) {
                    let h = sim.houses.get_mut(&owner).unwrap();
                    h.base_plan_mut().assign_site(
                        n_idx,
                        pack_base_plan_cell(i32::from(sx), i32::from(sy)),
                    );
                    h.base_plan_mut().mark_placed(n_idx);
                }
                sim.houses
                    .get_mut(&owner)
                    .unwrap()
                    .ai_production_mut()
                    .clear_building_choice();
                built_factories.push(b_id);
            }
            assert_eq!(
                built_factories.iter().filter(|s| s.as_str() == "CUSTOM_BARR").count(),
                1,
                "speed={speed:?}: expected 1 barracks"
            );
            assert_eq!(
                built_factories.iter().filter(|s| s.as_str() == "CUSTOM_WF").count(),
                2,
                "speed={speed:?}: expected 2 war factories"
            );
            assert_eq!(
                built_factories.iter().filter(|s| s.as_str() == "CUSTOM_AIR_HQ").count(),
                1,
                "speed={speed:?}: expected 1 non-runway airbase HQ"
            );
            assert_eq!(
                built_factories.iter().filter(|s| s.as_str() == "CUSTOM_RUNWAY").count(),
                3,
                "speed={speed:?}: expected 3 expansion runways"
            );

            // Now all `factory_caps` are standing (pure-land map ignores `shipyard: Some(2)`):
            // next `choose_building` smoothly transitions into `defense_queue` (`1:1`, honoring
            // `BuildLimit=1` on `CUSTOM_DEF_A` while bypassing `BuildLimit=1` on `CUSTOM_DEF_B`)!
            let mut built_defs: Vec<i32> = Vec::new();
            for d_step in 0..3 {
                sim.houses
                    .get_mut(&owner)
                    .unwrap()
                    .base_plan_mut()
                    .insert(
                        1,
                        BasePlanNode {
                            type_or_control: -1,
                            packed_cell: 0,
                            filled: false,
                            retry_count: 0,
                        },
                    );
                choose_building(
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
                let d_choice = sim.houses[&owner].ai_production().building_choice();
                assert!(
                    d_choice == def_a_idx || d_choice == def_b_idx,
                    "speed={speed:?} d_step={d_step}: expected defense transition, got {d_choice}"
                );
                let d_id = rules.building_type_at(d_choice).unwrap().id.clone();
                let dx = 10 + (d_step as u16 * 2);
                sim.spawn_object(&d_id, "AllyAI_Caps", dx, 10, 0, &rules)
                    .unwrap();
                if let Some(n_idx) = find_node(
                    &sim.substrate,
                    &sim.session,
                    &mut sim.houses,
                    sim.map.overlay_grid.as_ref(),
                    &rules,
                    owner,
                    d_choice,
                    None,
                ) {
                    let h = sim.houses.get_mut(&owner).unwrap();
                    h.base_plan_mut()
                        .assign_site(n_idx, pack_base_plan_cell(i32::from(dx), 10));
                    h.base_plan_mut().mark_placed(n_idx);
                }
                sim.houses
                    .get_mut(&owner)
                    .unwrap()
                    .ai_production_mut()
                    .clear_building_choice();
                built_defs.push(d_choice);
            }
            // Pick 1 = CUSTOM_DEF_A (BuildLimit=1 unique priority / queue order), Pick 2 = CUSTOM_DEF_B (1:1!),
            // Pick 3 = CUSTOM_DEF_B (since CUSTOM_DEF_A is capped at BuildLimit=1 while CUSTOM_DEF_B bypasses!).
            assert_eq!(
                built_defs,
                vec![def_a_idx, def_b_idx, def_b_idx],
                "speed={speed:?}: expected 1:1 pairing then BuildLimit=1 cap on CUSTOM_DEF_A + bypass on CUSTOM_DEF_B"
            );
        }
    }

    #[test]
    fn defense_build_time_pct_and_defense_crawl_chain_base_normal_no_towers_toward_enemy() {
        use crate::rules::vera_ai::AiProfile;
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiPresetExt, AiProdSpeed, AiRatioItem, AiRoleWeights,
            AiTacticalStyle, AiTechTempo,
        };
        use crate::sim::house_state::HouseDifficulty;
        use crate::sim::production::ProductionCategory;

        static EXT_CRAWL: AiPresetExt = AiPresetExt {
            defense_build_time_pct: 20,
            defense_crawl: true,
            strict_queues: true,
            defense_queue: &[AiRatioItem {
                type_id: "CUSTOM_CRAWL_TOWER",
                weight: 4,
            }],
            ..AiPresetExt::EMPTY
        };
        static PRESET_CRAWL: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_synth_defense_crawl",
            name_zh: "测试防御塔延伸与建造加速",
            side_index: 0,
            country_hint: "Americans",
            style: AiTacticalStyle::BunkerCrawlArmorPush,
            tempo: AiTechTempo::T2Mid,
            preferred_units: &[],
            weights: AiRoleWeights::new(20, 20, 40, 20, 20, 10, 10, 10),
            attack_threshold: 6,
            ext: &EXT_CRAWL,
        };

        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[General]\nBuildSpeed=0.8\n\
             [AI]\nBuildConst=CUSTOM_YARD\nBuildPower=CUSTOM_PWR\nAIBaseSpacing=1\n\
             [Countries]\n0=Americans\n1=EnemyNation\n\
             [Americans]\nSide=GDI\n[EnemyNation]\nSide=Nod\n\
             [Sides]\nGDI=Americans\nNod=EnemyNation\n\
             [Weapons]\n0=TowerCannon\n[Warheads]\n0=AP\n\
             [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [TowerCannon]\nDamage=80\nROF=40\nRange=8\nWarhead=AP\n\
             [BuildingTypes]\n0=CUSTOM_YARD\n1=CUSTOM_PWR\n2=CUSTOM_CRAWL_TOWER\n3=ENEMY_HQ\n\
             [CUSTOM_YARD]\nOwner=Americans\nConstructionYard=yes\nFactory=BuildingType\nBaseNormal=yes\nAdjacent=2\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\n\
             [CUSTOM_PWR]\nOwner=Americans\nPower=500\nBaseNormal=yes\nAdjacent=2\nTechLevel=1\nCost=1000\nStrength=600\nFoundation=2x2\n\
             [CUSTOM_CRAWL_TOWER]\nOwner=Americans\nIsBaseDefense=no\nBuildCat=Combat\nBaseNormal=no\nAdjacent=3\nPrimary=TowerCannon\nTechLevel=1\nCost=1000\nStrength=700\nFoundation=1x1\n\
             [ENEMY_HQ]\nOwner=EnemyNation\nBaseNormal=yes\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\n\
             [Clear]\nBuildable=yes\n",
        ))
        .unwrap();

        let mut sim = Simulation::with_seed(42);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        let skirmish = crate::sim::scenario_session::ScenarioGameMode::from_game_mode(5);
        crate::sim::world::install_session_admission(
            &mut sim.session,
            &mut sim.mapgen_rng,
            skirmish,
            None,
            skirmish
                .stock_rule_policy(None)
                .with_uses_managed_ai_base(true),
        );
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);

        // Register a local human player house so `trainer_update_ai_doctrine` works cleanly,
        // plus the dynamic AI house at (10, 14) and an enemy house with `ENEMY_HQ` at (34, 14).
        let human = sim.interner.intern("Player");
        let us = sim.interner.intern("Americans");
        let enemy_owner = sim.interner.intern("EnemyHouse");
        let enemy_cty = sim.interner.intern("EnemyNation");
        sim.houses
            .register(HouseState::new(human, 0, Some(us), true, 10_000, 10));
        sim.session.set_current_house_for_test(Some(human));

        let owner = sim.interner.intern("AllyAI_Crawl");
        let mut ai_house = HouseState::new(owner, 0, Some(us), false, 80_000, 10);
        ai_house.set_difficulty_for_test(HouseDifficulty::Hard);
        ai_house.play_ai_profile(AiProfile::Vera, &rules, 1, 0);
        ai_house.enable_ai_deploy_latches();
        ai_house.set_base_center((10, 14));
        ai_house.anchor_base_plan((10, 14));
        ai_house.set_enemy_house_for_test(Some(enemy_owner));
        sim.houses.register(ai_house);
        sim.houses
            .register(HouseState::new(enemy_owner, 1, Some(enemy_cty), false, 10_000, 10));

        sim.debug_tools.helper_ai_houses.push(owner);
        let _guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
            owner,
            &PRESET_CRAWL,
        );

        let yard = sim
            .spawn_object("CUSTOM_YARD", "AllyAI_Crawl", 10, 14, 0, &rules)
            .unwrap();
        let _pwr = sim
            .spawn_object("CUSTOM_PWR", "AllyAI_Crawl", 10, 17, 0, &rules)
            .unwrap();
        let _enemy_hq = sim
            .spawn_object("ENEMY_HQ", "EnemyHouse", 34, 14, 0, &rules)
            .unwrap();
        crate::sim::power_system::tick_power_states(
            &mut sim.power_states,
            &mut sim.substrate.entities,
            &rules,
            &sim.interner,
            sim.session.binary_frame(),
        );

        // 1. Verify `defense_build_time_pct = 20` (-80% build time) scales step_rate_frames
        // relative to an equal-cost (`Cost=1000`) non-defense `CUSTOM_PWR`, AND 0-frame
        // `AiProdSpeed` switching preserves the active build without clearing/refunding!
        let pwr_idx = rules.building_type_index("CUSTOM_PWR").unwrap();
        let tower_idx = rules.building_type_index("CUSTOM_CRAWL_TOWER").unwrap();
        let mut effects = FrameEffects::empty();

        sim.houses
            .get_mut(&owner)
            .unwrap()
            .ai_production_mut()
            .set_for_test(0, pwr_idx, true);
        crate::sim::production::factory_ai(&mut sim, &rules, yard, None, &mut effects);
        let normal_bldg_rate = sim
            .production
            .factories()
            .view(owner, ProductionCategory::Building)
            .unwrap()
            .step_rate_frames();
        let _ = crate::sim::production::cancel_production_for_owner(
            &mut sim,
            &rules,
            owner,
            crate::sim::production::ProductionCancellation::Category(ProductionCategory::Building),
            true,
            &mut effects,
        );
        sim.apply_call_follow_ups(&rules, &mut effects);

        sim.houses
            .get_mut(&owner)
            .unwrap()
            .ai_production_mut()
            .set_for_test(0, tower_idx, true);
        crate::sim::production::factory_ai(&mut sim, &rules, yard, None, &mut effects);
        let def_view_1x = sim
            .production
            .factories()
            .view(owner, ProductionCategory::Defense)
            .expect("defense factory active");
        let def_rate_1x = def_view_1x.step_rate_frames();
        let held_entity_before = def_view_1x.object.unwrap().entity_id;
        assert!(
            def_rate_1x * 3 <= normal_bldg_rate,
            "defense_build_time_pct=20 must cut step_rate_frames to ~20% of equal-cost building ({def_rate_1x} vs {normal_bldg_rate})"
        );

        // 0-frame switch to `Ultra4x`: active limbo product & queue survive untouched!
        sim.trainer_update_ai_doctrine(|d| {
            d.prod_speed = AiProdSpeed::Ultra4x;
        })
        .unwrap();
        sim.apply_debug_tools(&rules);
        let def_view_after_switch = sim
            .production
            .factories()
            .view(owner, ProductionCategory::Defense)
            .expect("defense factory preserved across 0-frame speed switch");
        assert_eq!(
            def_view_after_switch.object.unwrap().entity_id,
            held_entity_before,
            "0-frame speed switch must NOT abandon/refund active defense production"
        );
        assert!(
            def_view_after_switch.step_rate_frames() <= def_rate_1x,
            "0-frame speed switch to Ultra4x must stack with defense_build_time_pct"
        );
        let _ = crate::sim::production::cancel_production_for_owner(
            &mut sim,
            &rules,
            owner,
            crate::sim::production::ProductionCancellation::Category(ProductionCategory::Defense),
            true,
            &mut effects,
        );
        sim.apply_call_follow_ups(&rules, &mut effects);

        // 2. Place 5 consecutive `BaseNormal=no, Adjacent=3` `CUSTOM_CRAWL_TOWER` structures!
        // Without `defense_crawl` reservation stamping + `BaseNormal` anchor promotion, no tower
        // could ever be placed past X = 15 (`ConYard` at X=10..11 + `Adjacent=3` => max X = 15).
        // With `defense_crawl = true`, towers chain step-by-step well past X = 15 toward `ENEMY_HQ` at X = 34!
        let mut placed_xs: Vec<i16> = Vec::new();
        for step in 0..5 {
            sim.houses
                .get_mut(&owner)
                .unwrap()
                .base_plan_mut()
                .set_nodes_for_test(vec![BasePlanNode {
                    type_or_control: -1,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                }]);
            choose_building(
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
            assert_eq!(
                sim.houses[&owner].ai_production().building_choice(),
                tower_idx,
                "step={step}: expected CUSTOM_CRAWL_TOWER choice"
            );
            let limbo_tower = sim
                .construct_object_limbo_at_height(
                    "CUSTOM_CRAWL_TOWER",
                    "AllyAI_Crawl",
                    0,
                    0,
                    0,
                    0,
                    &rules,
                    &mut effects,
                )
                .unwrap();
            let exit = exit_building(&mut sim, &rules, yard, limbo_tower, None, &mut effects);
            assert_eq!(exit, BuildingExit::Placed, "step={step}: crawl tower must place cleanly");
            let e = sim.substrate.entities.get(limbo_tower).unwrap();
            placed_xs.push(e.position.rx() as i16);
        }
        assert!(
            *placed_xs.last().unwrap() > 16,
            "BaseNormal=no crawl towers must chain beyond ConYard's own Adjacent=3 reach (max 15) toward enemy at X=34, got Xs={placed_xs:?}"
        );
        assert!(
            placed_xs.last().unwrap() > placed_xs.first().unwrap(),
            "crawl towers must advance outward toward enemy base, got Xs={placed_xs:?}"
        );
    }

    #[test]
    fn multi_gunship_anchor_and_bypass_build_limit_building_expands_multiple_copies() {
        use crate::rules::vera_ai::AiProfile;
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiMultiGunshipSpawn, AiPresetExt, AiProdSpeed, AiRoleWeights,
            AiTacticalStyle, AiTechTempo,
        };
        use crate::sim::house_state::HouseDifficulty;

        static EXT_GUNSHIP_PAD: AiPresetExt = AiPresetExt {
            strict_queues: true,
            bypass_build_limit_types: &["CUSTOM_GUNSHIP_PAD"],
            multi_gunship_spawns: &[AiMultiGunshipSpawn {
                anchor_buildings: &["CUSTOM_GUNSHIP_PAD"],
                gunship_type: "CUSTOM_GUNSHIP_AIR",
                wave_count: 4,
                max_alive: 8,
                min_sector_spacing_cells: 14,
                interval_frames: 900,
            }],
            ..AiPresetExt::EMPTY
        };
        static PRESET_GUNSHIP_PAD: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_synth_multi_gunship_pad",
            name_zh: "测试多炮艇信标平台扩建",
            side_index: 0,
            country_hint: "Americans",
            style: AiTacticalStyle::MassAirAndFlyingArmor,
            tempo: AiTechTempo::T3HighTech,
            preferred_units: &[],
            weights: AiRoleWeights::new(10, 10, 20, 10, 20, 50, 50, 10),
            attack_threshold: 6,
            ext: &EXT_GUNSHIP_PAD,
        };

        let rules = {
            let _ares = crate::rules::ares_switch::read_ares_way(true);
            RuleSet::from_ini(&IniFile::from_str(
                "[AI]\nBuildConst=CUSTOM_YARD\nBuildPower=CUSTOM_PWR\nBuildTech=CUSTOM_TECH\n\
                 [Countries]\n0=Americans\n[Americans]\nSide=GDI\n[Sides]\nGDI=Americans\n\
                 [BuildingTypes]\n0=CUSTOM_YARD\n1=CUSTOM_PWR\n2=CUSTOM_TECH\n3=CUSTOM_GUNSHIP_PAD\n\
                 [CUSTOM_YARD]\nOwner=Americans\nConstructionYard=yes\nFactory=BuildingType\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\n\
                 [CUSTOM_PWR]\nOwner=Americans\nPower=800\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=800\nStrength=600\nFoundation=2x2\n\
                 [CUSTOM_TECH]\nOwner=Americans\nBaseNormal=yes\nAdjacent=4\nTechLevel=6\nCost=1500\nStrength=800\nPrerequisite=CUSTOM_PWR\nFoundation=2x2\n\
                 [CUSTOM_GUNSHIP_PAD]\nOwner=Americans\nBaseNormal=yes\nAdjacent=4\nTechLevel=9\nBuildLimit=1\nCost=2000\nStrength=900\nPrerequisite=CUSTOM_TECH\nFoundation=2x2\n\
                 [AircraftTypes]\n0=CUSTOM_GUNSHIP_AIR\n\
                 [CUSTOM_GUNSHIP_AIR]\nOwner=Americans\nCost=2500\nTechLevel=-1\nStrength=1200\n\
                 [Clear]\nBuildable=yes\n",
            ))
            .unwrap()
        };

        let mut sim = Simulation::with_seed(77);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.debug_tools.ai_doctrine_mut().prod_speed = AiProdSpeed::Ultra4x;

        let owner = sim.interner.intern("AllyAI_Pads");
        let us = sim.interner.intern("Americans");
        let mut house = HouseState::new(owner, 0, Some(us), false, 80_000, 10);
        house.set_difficulty_for_test(HouseDifficulty::Hard);
        house.play_ai_profile(AiProfile::Vera, &rules, 1, 0);
        house.enable_ai_deploy_latches();
        house.set_base_center((12, 12));
        house.anchor_base_plan((12, 12));
        sim.houses.register(house);
        sim.debug_tools.helper_ai_houses.push(owner);
        let _guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
            owner,
            &PRESET_GUNSHIP_PAD,
        );

        sim.spawn_object("CUSTOM_YARD", "AllyAI_Pads", 12, 12, 0, &rules)
            .unwrap();
        sim.spawn_object("CUSTOM_PWR", "AllyAI_Pads", 15, 12, 0, &rules)
            .unwrap();
        sim.spawn_object("CUSTOM_TECH", "AllyAI_Pads", 18, 12, 0, &rules)
            .unwrap();
        crate::sim::power_system::tick_power_states(
            &mut sim.power_states,
            &mut sim.substrate.entities,
            &rules,
            &sim.interner,
            sim.session.binary_frame(),
        );

        let pad_idx = rules.building_type_index("CUSTOM_GUNSHIP_PAD").unwrap();
        // 1st copy is climbed and spliced automatically by `sync_dynamic_ai_preset_base_plan`,
        // and subsequent copies (2nd & 3rd!) are expanded by `dynamic_ai_crazy_expansion` bypassing `BuildLimit=1`!
        for step in 0..3 {
            choose_building(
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
            assert_eq!(
                sim.houses[&owner].ai_production().building_choice(),
                pad_idx,
                "step={step}: BuildLimit=1 multi_gunship_spawns anchor in bypass_build_limit_types must build multiple copies"
            );
            let sx = 12 + (step as u16 * 3);
            sim.spawn_object("CUSTOM_GUNSHIP_PAD", "AllyAI_Pads", sx, 16, 0, &rules)
                .unwrap();
            if let Some(n_idx) = find_node(
                &sim.substrate,
                &sim.session,
                &mut sim.houses,
                sim.map.overlay_grid.as_ref(),
                &rules,
                owner,
                pad_idx,
                None,
            ) {
                let h = sim.houses.get_mut(&owner).unwrap();
                h.base_plan_mut()
                    .assign_site(n_idx, pack_base_plan_cell(i32::from(sx), 16));
                h.base_plan_mut().mark_placed(n_idx);
            }
            sim.houses
                .get_mut(&owner)
                .unwrap()
                .ai_production_mut()
                .clear_building_choice();
        }
    }

    #[test]
    fn early_defense_interleave_never_deadlocks_without_barracks_and_climbs_tech_chain() {
        use crate::rules::vera_ai::AiProfile;
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiPresetExt, AiProdSpeed, AiRatioItem, AiRoleWeights,
            AiTacticalStyle, AiTechTempo,
        };
        use crate::sim::house_state::HouseDifficulty;

        static EXT_TECH_CLIMB: AiPresetExt = AiPresetExt {
            strict_queues: true,
            vehicle_queue: &[AiRatioItem {
                type_id: "CUSTOM_T3_TANK",
                weight: 10,
            }],
            infantry_queue: &[AiRatioItem {
                type_id: "CUSTOM_T3_INF",
                weight: 10,
            }],
            ..AiPresetExt::EMPTY
        };
        static PRESET_TECH_CLIMB: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_synth_tech_climb_no_deadlock",
            name_zh: "测试防防御死锁与科技攀升",
            side_index: 1,
            country_hint: "Russians",
            style: AiTacticalStyle::InfantryArmorCombined,
            tempo: AiTechTempo::T3HighTech,
            preferred_units: &[],
            weights: AiRoleWeights::new(20, 40, 10, 10, 10, 5, 5, 10),
            attack_threshold: 6,
            ext: &EXT_TECH_CLIMB,
        };

        let rules = {
            let _ares = crate::rules::ares_switch::read_ares_way(true);
            RuleSet::from_ini(&IniFile::from_str(
                "[AI]\nBuildConst=CUSTOM_YARD\nBuildPower=CUSTOM_PWR\nBuildRefinery=CUSTOM_REF\n\
                 BuildBarracks=CUSTOM_RAX\nBuildWeapons=CUSTOM_WF,CUSTOM_WFB\nBuildRadar=CUSTOM_RADAR\n\
                 BuildTech=CUSTOM_TECH\nNodBaseDefense=CUSTOM_DEF\n\
                 [Countries]\n0=Americans\n1=Russians\n\
                 [Americans]\nSide=GDI\n[Russians]\nSide=Nod\nAI.PowerPlants=CUSTOM_PWR,CUSTOM_PWR_AI\n\
                 [Sides]\nGDI=Americans\nNod=Russians\n\
                 [BuildingTypes]\n0=CUSTOM_YARD\n1=CUSTOM_PWR\n2=CUSTOM_PWR_AI\n3=CUSTOM_REF\n\
                 4=CUSTOM_RAX\n5=CUSTOM_WF\n6=CUSTOM_WFB\n7=CUSTOM_RADAR\n8=CUSTOM_TECH\n9=CUSTOM_DEF\n\
                 [CUSTOM_YARD]\nOwner=Russians\nConstructionYard=yes\nFactory=BuildingType\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_PWR]\nOwner=Russians\nPower=400\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=600\nStrength=600\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_PWR_AI]\nOwner=Russians\nPower=300\nBaseNormal=yes\nAdjacent=4\nTechLevel=-1\nAIBuildThis=yes\nCost=600\nStrength=600\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_REF]\nOwner=Russians\nRefinery=yes\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=2000\nPower=-50\nStrength=1000\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_RAX]\nOwner=Russians\nFactory=InfantryType\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=500\nPower=-10\nStrength=500\nPrerequisite=CUSTOM_PWR\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_WF]\nOwner=Russians\nFactory=UnitType\nBaseNormal=yes\nAdjacent=4\nTechLevel=2\nCost=2000\nPower=-25\nStrength=1000\nPrerequisite=CUSTOM_REF\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_WFB]\nOwner=Russians\nFactory=UnitType\nBaseNormal=yes\nAdjacent=4\nTechLevel=-1\nAIBuildThis=yes\nCost=2000\nPower=-25\nStrength=1000\nPrerequisite=CUSTOM_REF\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_RADAR]\nOwner=Russians\nRadar=yes\nBaseNormal=yes\nAdjacent=4\nTechLevel=4\nCost=1000\nPower=-50\nStrength=600\nPrerequisite=CUSTOM_REF\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_TECH]\nOwner=Russians\nBaseNormal=yes\nAdjacent=4\nTechLevel=7\nCost=2000\nPower=-100\nStrength=800\nPrerequisite=CUSTOM_WF,CUSTOM_RADAR\nFoundation=2x2\nAIBasePlanningSide=1\n\
                 [CUSTOM_DEF]\nOwner=Russians\nIsBaseDefense=yes\nBaseNormal=yes\nAdjacent=4\nTechLevel=2\nCost=500\nPower=-25\nStrength=400\nPrerequisite=CUSTOM_RAX\nPrimary=TestGun\nFoundation=1x1\nAIBasePlanningSide=1\n\
                 [VehicleTypes]\n0=CUSTOM_T1_TANK\n1=CUSTOM_T3_TANK\n\
                 [CUSTOM_T1_TANK]\nOwner=Russians\nTechLevel=2\nCost=900\nStrength=400\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\nPrerequisite=CUSTOM_WF\nPrimary=TestGun\n\
                 [CUSTOM_T3_TANK]\nOwner=Russians\nTechLevel=8\nCost=1750\nStrength=800\nSpeed=5\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\nPrerequisite=CUSTOM_WF,CUSTOM_TECH\nPrimary=TestGun\n\
                 [InfantryTypes]\n0=CUSTOM_T3_INF\n\
                 [CUSTOM_T3_INF]\nOwner=Russians\nTechLevel=8\nCost=500\nStrength=200\nSpeed=4\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\nPrerequisite=CUSTOM_RAX,CUSTOM_TECH\nPrimary=TestGun\n\
                 [Weapons]\n0=TestGun\n\
                 [TestGun]\nDamage=50\nROF=30\nRange=5\nWarhead=TestWH\n\
                 [Warheads]\n0=TestWH\n[TestWH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
                 [Clear]\nBuildable=yes\n",
            ))
            .unwrap()
        };

        let mut sim = Simulation::with_seed(91);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.debug_tools.ai_doctrine_mut().prod_speed = AiProdSpeed::Normal1x;

        let owner = sim.interner.intern("AllyAI_Soviet");
        let ru = sim.interner.intern("Russians");
        let mut house = HouseState::new(owner, 1, Some(ru), false, 50_000, 10);
        house.set_difficulty_for_test(HouseDifficulty::Hard);
        house.play_ai_profile(AiProfile::Vera, &rules, 1, 0);
        house.enable_ai_deploy_latches();
        house.set_base_center((12, 12));
        house.anchor_base_plan((12, 12));
        // Seed dead TechLevel=-1 clones plus out-of-order Tech ahead of Radar and Barracks!
        let pwr_ai = rules.building_type_index("CUSTOM_PWR_AI").unwrap();
        let wfb = rules.building_type_index("CUSTOM_WFB").unwrap();
        let rax = rules.building_type_index("CUSTOM_RAX").unwrap();
        let radar = rules.building_type_index("CUSTOM_RADAR").unwrap();
        let tech = rules.building_type_index("CUSTOM_TECH").unwrap();
        for idx in [pwr_ai, wfb, tech, radar, rax] {
            let at = house.base_plan().nodes().len().max(1);
            house.base_plan_mut().insert(
                at,
                BasePlanNode {
                    type_or_control: idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            );
        }
        sim.houses.register(house);
        sim.debug_tools.helper_ai_houses.push(owner);
        let _guard = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
            owner,
            &PRESET_TECH_CLIMB,
        );

        sim.spawn_object("CUSTOM_YARD", "AllyAI_Soviet", 12, 12, 0, &rules).unwrap();
        sim.spawn_object("CUSTOM_PWR", "AllyAI_Soviet", 15, 12, 0, &rules).unwrap();
        sim.spawn_object("CUSTOM_PWR", "AllyAI_Soviet", 18, 12, 0, &rules).unwrap();
        sim.spawn_object("CUSTOM_REF", "AllyAI_Soviet", 12, 15, 0, &rules).unwrap();
        sim.spawn_object("CUSTOM_WF", "AllyAI_Soviet", 15, 15, 0, &rules).unwrap();
        crate::sim::power_system::tick_power_states(
            &mut sim.power_states,
            &mut sim.substrate.entities,
            &rules,
            &sim.interner,
            sim.session.binary_frame(),
        );

        // 1. With 0 Barracks, interleave_early_base_defense MUST NOT deadlock on `-1`,
        //    dead `TechLevel=-1` clones MUST be stripped, and `CUSTOM_RAX` MUST be chosen!
        let run_choose = |sim: &mut Simulation| {
            choose_building(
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
            sim.houses[&owner].ai_production().building_choice()
        };
        let pick1 = run_choose(&mut sim);
        assert_eq!(
            pick1, rax,
            "without Barracks, AI must pick CUSTOM_RAX instead of freezing on -1 defense or TL=-1 clones"
        );
        // 2. While T3 tech isn't built yet, strict_queues ground general must fall back to T1 tank
        //    so War Factory does not idle at 0 units!
        let t1_idx = rules
            .type_array_index(ObjectCategory::Vehicle, "CUSTOM_T1_TANK")
            .unwrap();
        let t3_idx = rules
            .type_array_index(ObjectCategory::Vehicle, "CUSTOM_T3_TANK")
            .unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .ai_unit_choices_mut()
            .clear(crate::sim::ai_unit_choice::UnitChoiceKind::Unit);
        crate::sim::ai_unit_choice::choose(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            sim.team_script_vm.as_ref(),
            &mut sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            crate::sim::ai_unit_choice::UnitChoiceKind::Unit,
        );
        let pre_tech_pick = sim.houses[&owner]
            .ai_unit_choices()
            .get(crate::sim::ai_unit_choice::UnitChoiceKind::Unit);
        assert_eq!(
            pre_tech_pick,
            t1_idx,
            "strict_queues ground general must build T1 tank while T3 queue has 0 unlocked units"
        );

        // 3. Place Barracks -> next building must climb Radar -> Tech!
        let place_planned = |sim: &mut Simulation, id: &str, bx: u16, by: u16| {
            sim.spawn_object(id, "AllyAI_Soviet", bx, by, 0, &rules).unwrap();
            let b_idx = rules.building_type_index(id).unwrap();
            if let Some(n_idx) = find_node(
                &sim.substrate,
                &sim.session,
                &mut sim.houses,
                sim.map.overlay_grid.as_ref(),
                &rules,
                owner,
                b_idx,
                None,
            ) {
                let h = sim.houses.get_mut(&owner).unwrap();
                h.base_plan_mut()
                    .assign_site(n_idx, pack_base_plan_cell(i32::from(bx), i32::from(by)));
                h.base_plan_mut().mark_placed(n_idx);
            }
            sim.houses
                .get_mut(&owner)
                .unwrap()
                .ai_production_mut()
                .clear_building_choice();
        };
        place_planned(&mut sim, "CUSTOM_RAX", 18, 15);
        let pick2 = run_choose(&mut sim);
        assert!(
            pick2 == radar || pick2 == rules.building_type_index("CUSTOM_DEF").unwrap(),
            "after Barracks stands, AI must progress to Radar or buildable Defense, got {pick2}"
        );
        place_planned(&mut sim, "CUSTOM_DEF", 21, 15);
        place_planned(&mut sim, "CUSTOM_RADAR", 12, 18);
        let pick3 = run_choose(&mut sim);
        assert_eq!(pick3, tech, "after Radar stands, AI must climb to CUSTOM_TECH");

        // 4. Once Tech stands, strict_queues switches strictly to T3 tank!
        sim.spawn_object("CUSTOM_TECH", "AllyAI_Soviet", 15, 18, 0, &rules).unwrap();
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .ai_unit_choices_mut()
            .clear(crate::sim::ai_unit_choice::UnitChoiceKind::Unit);
        crate::sim::ai_unit_choice::choose(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            sim.team_script_vm.as_ref(),
            &mut sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            crate::sim::ai_unit_choice::UnitChoiceKind::Unit,
        );
        let post_tech_pick = sim.houses[&owner]
            .ai_unit_choices()
            .get(crate::sim::ai_unit_choice::UnitChoiceKind::Unit);
        assert_eq!(
            post_tech_pick,
            t3_idx,
            "once T3 tech stands, strict_queues ground general must switch strictly to T3 tank"
        );
    }

    #[test]
    fn ares_power_plant_and_proactive_upgrade_install_power_turbines_and_skip_tl_minus_one() {
        use crate::rules::vera_ai::AiProfile;
        use crate::sim::house_state::HouseDifficulty;

        let rules = {
            let _ares = crate::rules::ares_switch::read_ares_way(true);
            RuleSet::from_ini(&IniFile::from_str(
                "[AI]\nBuildConst=CUSTOM_YARD\nBuildPower=CUSTOM_PWR\nBuildRadar=CUSTOM_RADAR\n\
                 [Countries]\n0=Americans\n\
                 [Americans]\nSide=GDI\nAI.PowerPlants=CUSTOM_PWR,CUSTOM_PWR_UPG,CUSTOM_PWR_AI\n\
                 [Sides]\nGDI=Americans\n\
                 [BuildingTypes]\n0=CUSTOM_YARD\n1=CUSTOM_PWR\n2=CUSTOM_PWR_UPG\n3=CUSTOM_PWR_AI\n4=CUSTOM_RADAR\n5=CUSTOM_DRAIN\n\
                 [CUSTOM_YARD]\nOwner=Americans\nConstructionYard=yes\nFactory=BuildingType\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\n\
                 [CUSTOM_PWR]\nOwner=Americans\nPower=200\nUpgrades=1\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=800\nStrength=600\nFoundation=2x2\n\
                 [CUSTOM_PWR_UPG]\nOwner=Americans\nPower=150\nPowersUpBuilding=CUSTOM_PWR\nPowersUpToLevel=-1\nAIBuildThis=yes\nBuildCat=Combat\nTechLevel=7\nCost=200\nPrerequisite=CUSTOM_PWR,CUSTOM_RADAR,CUSTOM_YARD\nFoundation=1x1\n\
                 [CUSTOM_PWR_AI]\nOwner=Americans\nPower=300\nAIBuildThis=yes\nTechLevel=-1\nCost=600\nStrength=600\nFoundation=2x2\n\
                 [CUSTOM_RADAR]\nOwner=Americans\nRadar=yes\nPower=-50\nBaseNormal=yes\nAdjacent=4\nTechLevel=4\nCost=1000\nStrength=600\nPrerequisite=CUSTOM_PWR\nFoundation=2x2\n\
                 [CUSTOM_DRAIN]\nOwner=Americans\nPower=-300\nBaseNormal=yes\nAdjacent=4\nTechLevel=5\nCost=1200\nStrength=600\nPrerequisite=CUSTOM_RADAR\nFoundation=2x2\n\
                 [Clear]\nBuildable=yes\n",
            ))
            .unwrap()
        };

        let mut sim = Simulation::with_seed(93);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);

        let owner = sim.interner.intern("AllyAI_Power");
        let us = sim.interner.intern("Americans");
        let mut house = HouseState::new(owner, 0, Some(us), false, 30_000, 10);
        house.set_difficulty_for_test(HouseDifficulty::Hard);
        house.play_ai_profile(AiProfile::Vera, &rules, 1, 0);
        house.enable_ai_deploy_latches();
        house.set_base_center((12, 12));
        house.anchor_base_plan((12, 12));
        let drain_idx = rules.building_type_index("CUSTOM_DRAIN").unwrap();
        house.base_plan_mut().insert(
            1,
            BasePlanNode {
                type_or_control: drain_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
        );
        sim.houses.register(house);
        sim.debug_tools.helper_ai_houses.push(owner);

        let pwr_idx = rules.building_type_index("CUSTOM_PWR").unwrap();
        let upg_idx = rules.building_type_index("CUSTOM_PWR_UPG").unwrap();
        let drain_ty = rules.building_type_at(drain_idx).unwrap();

        sim.spawn_object("CUSTOM_YARD", "AllyAI_Power", 12, 12, 0, &rules).unwrap();
        sim.spawn_object("CUSTOM_PWR", "AllyAI_Power", 15, 12, 0, &rules).unwrap();
        crate::sim::power_system::tick_power_states(
            &mut sim.power_states,
            &mut sim.substrate.entities,
            &rules,
            &sim.interner,
            sim.session.binary_frame(),
        );

        // Before Radar stands, power_plant_to_splice MUST reject TechLevel=-1 CUSTOM_PWR_AI
        // and pick CUSTOM_PWR!
        let before_radar = power_plant_to_splice(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &sim.houses,
            &sim.power_states,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            drain_ty,
        );
        assert_eq!(
            before_radar,
            Some(pwr_idx),
            "before Radar unlocks turbines, AI must choose CUSTOM_PWR (never TL=-1 CUSTOM_PWR_AI)"
        );

        // Once Radar stands and a bare CUSTOM_PWR has a free slot, both power_plant_to_splice
        // and proactive choose_building MUST choose CUSTOM_PWR_UPG!
        sim.spawn_object("CUSTOM_RADAR", "AllyAI_Power", 18, 12, 0, &rules).unwrap();
        crate::sim::power_system::tick_power_states(
            &mut sim.power_states,
            &mut sim.substrate.entities,
            &rules,
            &sim.interner,
            sim.session.binary_frame(),
        );
        let after_radar = power_plant_to_splice(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &sim.houses,
            &sim.power_states,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            owner,
            drain_ty,
        );
        assert_eq!(
            after_radar,
            Some(upg_idx),
            "once Radar stands and bare CUSTOM_PWR has free slot, AI must prioritize CUSTOM_PWR_UPG"
        );
        choose_building(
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
        assert_eq!(
            sim.houses[&owner].ai_production().building_choice(),
            upg_idx,
            "choose_building must proactively choose CUSTOM_PWR_UPG onto bare CUSTOM_PWR"
        );
    }

    #[test]
    fn campaign_dynamic_ai_cross_subfaction_builds_power_and_tech() {
        use crate::rules::rule_policy::RulePolicy;
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiFactoryCaps, AiPresetExt, AiRatioItem, AiRoleWeights,
            AiTacticalStyle, AiTechTempo,
        };
        use crate::sim::cheats::DebugSessionContext;

        static EXT_NAVY: AiPresetExt = AiPresetExt {
            bypass_campaign_tech_cap: true,
            cross_subfaction: true,
            strict_queues: true,
            defense_power_drain_pct: 20,
            disable_default_offensive_chrono: true,
            factory_caps: AiFactoryCaps {
                barracks: Some(2),
                war_factory: Some(2),
                airfield: Some(1),
                runway: Some(4),
                shipyard: Some(3),
                runway_types: &[],
            },
            naval_queue: &[AiRatioItem {
                type_id: "CUSTOM_SHIP",
                weight: 6,
            }],
            vehicle_queue: &[AiRatioItem {
                type_id: "CUSTOM_TANK",
                weight: 3,
            }],
            infantry_queue: &[AiRatioItem {
                type_id: "CUSTOM_INF",
                weight: 3,
            }],
            ..AiPresetExt::EMPTY
        };
        static PRESET_NAVY: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_campaign_navy",
            name_zh: "测试战役海军",
            side_index: 0,
            country_hint: "French",
            style: AiTacticalStyle::NavalAirAmphibious,
            tempo: AiTechTempo::T3HighTech,
            preferred_units: &[],
            weights: AiRoleWeights::new(35, 55, 80, 70, 85, 90, 90, 70),
            attack_threshold: 7,
            ext: &EXT_NAVY,
        };

        let rules = {
            let _ares = crate::rules::ares_switch::read_ares_way(true);
            RuleSet::from_ini(&IniFile::from_str(
                "[Sides]\nGDI=Americans,British,French\nThirdSide=YuriCountry\n\
                 [Countries]\n0=Americans\n1=British\n2=French\n3=YuriCountry\n\
                 [Americans]\nSide=GDI\nAI.PowerPlants=CUSTOM_PWR\n[British]\nSide=GDI\nAI.PowerPlants=CUSTOM_PWR\n[French]\nSide=GDI\nParentCountry=French\nAI.PowerPlants=CUSTOM_PWR\n[YuriCountry]\nSide=ThirdSide\n\
                 [General]\nBaseUnit=CUSTOM_MCV\nHarvesterUnit=CUSTOM_HARV\nPrerequisitePower=CUSTOM_PWR\nGDIPowerPlant=CUSTOM_PWR\n\
                 [AI]\nBuildConst=CUSTOM_YARD\nBuildPower=CUSTOM_PWR\nBuildRefinery=CUSTOM_REFN\nBuildBarracks=CUSTOM_BARR\nBuildWeapons=CUSTOM_WF\nBuildNavalYard=CUSTOM_SYARD\nBuildRadar=CUSTOM_RADAR\nBuildTech=CUSTOM_TECH\nBuildDummy=CUSTOM_PWR\nBuildDefense=CUSTOM_PILL\nAlliedBaseDefenses=CUSTOM_PILL\nPowerSurplus=50\nAIBaseSpacing=1\n\
                 BuildRefineryRatio=0.16\nBuildPowerRatio=0.30\nBuildDefenseRatio=0.20\nBuildBarracksRatio=0.10\nBuildWeaponsRatio=0.10\nBuildRadarRatio=0.05\nBuildTechRatio=0.05\n\
                 RefineryLimit=4,4,4\nPowerLimit=8,8,8\nDefenseLimit=10,10,10\nBarracksLimit=2,2,2\nWeaponsLimit=2,2,2\nRadarLimit=1,1,1\nTechLimit=1,1,1\n\
                 [GlobalControls]\nAllowBypassBuildLimit=no,no,no\nAllowParallelAIQueues=no\n\
                 [BuildingTypes]\n0=CUSTOM_YARD\n1=CUSTOM_PWR\n2=CUSTOM_BARR\n3=CUSTOM_REFN\n4=CUSTOM_WF\n5=CUSTOM_RADAR\n6=CUSTOM_TECH\n7=CUSTOM_SYARD\n8=CUSTOM_PWR_UPG\n9=CUSTOM_PILL\n10=CUSTOM_ADV_PWR\n\
                 [VehicleTypes]\n0=CUSTOM_MCV\n1=CUSTOM_HARV\n2=CUSTOM_TANK\n3=CUSTOM_SHIP\n\
                 [InfantryTypes]\n0=CUSTOM_INF\n\
                 [CUSTOM_YARD]\nStrength=1000\nCost=1500\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=-1\nOwner=Americans,British,French\nPower=60\nAIBasePlanningSide=0\nFoundation=4x4\nAIBuildThis=yes\n\
                 [CUSTOM_PWR]\nStrength=750\nCost=800\nPrerequisite=CUSTOM_YARD\nTechLevel=1\nOwner=Americans,British,French,YuriCountry\nPower=200\nAIBasePlanningSide=0\nFoundation=2x2\nUpgrades=1\n\
                 [CUSTOM_PWR_UPG]\nStrength=200\nCost=400\nPrerequisite=CUSTOM_PWR,CUSTOM_RADAR\nPowersUpBuilding=CUSTOM_PWR\nTechLevel=4\nOwner=Americans,British,French,YuriCountry\nPower=150\nAIBasePlanningSide=0\nFoundation=1x1\nAIBuildThis=yes\n\
                 [CUSTOM_PILL]\nStrength=400\nCost=500\nPrerequisite=CUSTOM_YARD,CUSTOM_BARR\nIsBaseDefense=yes\nTechLevel=2\nOwner=Americans,British,French,YuriCountry\nPower=-10\nAIBasePlanningSide=0\nFoundation=1x1\nAIBuildThis=yes\n\
                 [CUSTOM_BARR]\nStrength=500\nCost=500\nPrerequisite=CUSTOM_YARD\nFactory=InfantryType\nTechLevel=1\nOwner=Americans,British,French,YuriCountry\nPower=-10\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
                 [CUSTOM_REFN]\nStrength=1000\nCost=2000\nPrerequisite=CUSTOM_YARD\nRefinery=yes\nTechLevel=2\nOwner=Americans,British,French,YuriCountry\nPower=-40\nAIBasePlanningSide=0\nFoundation=3x2\nAIBuildThis=yes\n\
                 [CUSTOM_WF]\nStrength=1000\nCost=2000\nPrerequisite=CUSTOM_YARD,POWER,CUSTOM_REFN\nFactory=UnitType\nTechLevel=3\nOwner=Americans,British,French,YuriCountry\nPower=-50\nAIBasePlanningSide=0\nFoundation=3x3\nAIBuildThis=yes\n\
                 [CUSTOM_RADAR]\nStrength=600\nCost=1000\nPrerequisite=CUSTOM_YARD,POWER,CUSTOM_REFN\nFactory=AircraftType\nTechLevel=4\nOwner=Americans,British,French,YuriCountry\nPower=-50\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
                 [CUSTOM_TECH]\nStrength=500\nCost=2000\nPrerequisite=CUSTOM_YARD,CUSTOM_RADAR,CUSTOM_WF\nTechLevel=7\nOwner=Americans,British,French,YuriCountry\nPower=-100\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
                 [CUSTOM_ADV_PWR]\nStrength=800\nCost=1200\nPrerequisite=CUSTOM_YARD,CUSTOM_TECH\nTechLevel=8\nOwner=Americans,British,French,YuriCountry\nPower=1000\nAIBasePlanningSide=0\nFoundation=2x2\nAIBuildThis=yes\n\
                 [CUSTOM_SYARD]\nStrength=1000\nCost=1000\nPrerequisite=CUSTOM_YARD,POWER,CUSTOM_REFN\nFactory=UnitType\nNaval=yes\nTechLevel=3\nOwner=Americans,British,French,YuriCountry\nPower=-50\nAIBasePlanningSide=0\nFoundation=3x3\nAIBuildThis=yes\n\
                 [CUSTOM_MCV]\nStrength=1000\nCost=3000\nDeploysInto=CUSTOM_YARD\nOwner=Americans,British,French\nTechLevel=10\nSpeed=4\n\
                 [CUSTOM_HARV]\nStrength=1000\nCost=1400\nHarvester=yes\nOwner=Americans,British,French\nTechLevel=2\nSpeed=4\n\
                 [CUSTOM_TANK]\nStrength=400\nCost=750\nPrerequisite=CUSTOM_WF\nOwner=Americans,British,French\nTechLevel=2\nSpeed=6\n\
                 [CUSTOM_SHIP]\nStrength=600\nCost=1200\nPrerequisite=CUSTOM_SYARD\nNaval=yes\nOwner=Americans,British,French\nTechLevel=4\nSpeed=6\n\
                 [CUSTOM_INF]\nStrength=125\nCost=200\nPrerequisite=CUSTOM_BARR\nOwner=Americans,British,French\nTechLevel=1\nSpeed=4\n\
                 [Clear]\nBuildable=yes\n",
            ))
            .unwrap()
        };

        let mut sim = Simulation::with_seed(42);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        crate::sim::world::install_session_admission(
            &mut sim.session,
            &mut sim.mapgen_rng,
            crate::sim::scenario_session::ScenarioGameMode::Campaign,
            None,
            RulePolicy::stock_campaign(),
        );
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let human = sim.interner.intern("Yuri House");
        let yuri_c = sim.interner.intern("YuriCountry");
        sim.houses
            .register(HouseState::new(human, 2, Some(yuri_c), true, 20_000, 10));
        sim.session.set_current_house_for_test(Some(human));

        let (house_key, _) = sim
            .trainer_spawn_dynamic_ai_at_cell(
                Some((10, 10)),
                crate::sim::ai_doctrine::AiSpawnAllegiance::AllyHelper,
                0,
                None,
                &rules,
            )
            .expect("spawn campaign dynamic AI");
        let ally = sim.interner.intern(&house_key);
        let _guard =
            crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(ally, &PRESET_NAVY);
        let pwr_idx = rules.building_type_index("CUSTOM_PWR").unwrap();
        let yard_idx = rules.building_type_index("CUSTOM_YARD").unwrap();
        let barr_idx = rules.building_type_index("CUSTOM_BARR").unwrap();
        let refn_idx = rules.building_type_index("CUSTOM_REFN").unwrap();
        let yard_id = sim.houses[&ally].build_const_order().first().copied().expect("yard");
        let yard_pos = {
            let y = sim.substrate.entities.get(yard_id).unwrap();
            (y.position.rx(), y.position.ry())
        };
        // Seed the exact inversion that previously caused an infinite ping-pong between
        // `sync_dynamic_ai_preset_base_plan` (pulling Barracks ahead of Power) and
        // `power_plant_to_splice` (pulling Power ahead of Barracks and returning early):
        // ConYard at slot 0, Barracks at slot 1, Power Plant at slot 2, Refinery at slot 3.
        sim.houses
            .get_mut(&ally)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: yard_idx,
                    packed_cell: pack_base_plan_cell(i32::from(yard_pos.0), i32::from(yard_pos.1)),
                    filled: true,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: barr_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: pwr_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: refn_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);
        // Finish yard's initial Construction mission so factory_ai can accept orders.
        if let Some(yard_ent) = sim.substrate.entities.get_mut(yard_id) {
            let timer = yard_ent.mission.dispatch_timer();
            yard_ent.mission.apply_test_fixture(crate::sim::mission::state::MissionTestFixture {
                current: MissionId::from_known(MissionType::Guard),
                suspended: MissionId::NONE,
                queued: MissionId::NONE,
                movement_bypass_latch: 0,
                handler_state: 0,
                mission_start_frame: 0,
                ai_counter: 0,
                dispatch_timer: timer,
            });
        }
        crate::sim::power_system::tick_power_states(
            &mut sim.power_states,
            &mut sim.substrate.entities,
            &rules,
            &sim.interner,
            0,
        );
        assert_eq!(
            sim.power_states.get(&ally).map(|p| (p.total_output(), p.total_drain())),
            Some((60, 0)),
            "only the Construction Yard (+60) provides power initially"
        );

        // On the very first production choice tick (frame 8), `choose_building` must splice
        // CUSTOM_PWR ahead of CUSTOM_BARR and commit CUSTOM_PWR immediately without ping-ponging.
        sim.session.set_binary_frame_for_test(8);
        update_production_choices(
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
            ally,
            None,
        );
        assert_eq!(
            sim.houses[&ally].ai_production().building_choice(),
            pwr_idx,
            "campaign dynamic AI must choose CUSTOM_PWR on the first cycle instead of ping-ponging"
        );

        // And on the next tick, `factory_ai` must start producing CUSTOM_PWR at the yard.
        let mut eff = crate::sim::world::FrameEffects::default();
        crate::sim::production::factory_ai(&mut sim, &rules, yard_id, None, &mut eff);
        assert!(
            sim.production.factories().building_factory(yard_id).is_some(),
            "yard must start building CUSTOM_PWR under campaign RulePolicy"
        );

        // Verify a second `sync_dynamic_ai_preset_base_plan` pass never shoves unrelated
        // CUSTOM_BARR back ahead of CUSTOM_PWR when choice is cleared.
        sim.houses.get_mut(&ally).unwrap().ai_production_mut().clear_building_choice();
        sim.session.set_binary_frame_for_test(16);
        update_production_choices(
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
            ally,
            None,
        );
        assert_eq!(
            sim.houses[&ally].ai_production().building_choice(),
            pwr_idx,
            "second choice cycle must still pick CUSTOM_PWR cleanly"
        );

        // Verify an advanced pure power plant (`Power > 0`, no host) that genuinely requires
        // `CUSTOM_TECH` still has `CUSTOM_TECH` pulled ahead of it by `sync_dynamic_ai_preset_base_plan`.
        let tech_idx = rules.building_type_index("CUSTOM_TECH").unwrap();
        let adv_pwr_idx = rules.building_type_index("CUSTOM_ADV_PWR").unwrap();
        sim.houses
            .get_mut(&ally)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: yard_idx,
                    packed_cell: pack_base_plan_cell(i32::from(yard_pos.0), i32::from(yard_pos.1)),
                    filled: true,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: adv_pwr_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: tech_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);
        static EXT_ADV_PWR: AiPresetExt = AiPresetExt {
            strict_queues: true,
            bypass_build_limit_types: &["CUSTOM_ADV_PWR"],
            ..AiPresetExt::EMPTY
        };
        static PRESET_ADV_PWR: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_adv_pwr_prereq",
            name_zh: "测试高级电厂前置",
            side_index: 0,
            country_hint: "French",
            style: AiTacticalStyle::InfantryArmorCombined,
            tempo: AiTechTempo::T3HighTech,
            preferred_units: &[],
            weights: AiRoleWeights::new(20, 20, 40, 20, 20, 20, 20, 10),
            attack_threshold: 6,
            ext: &EXT_ADV_PWR,
        };
        let _guard2 = crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(
            ally,
            &PRESET_ADV_PWR,
        );
        let _ = crate::sim::ai_base_defense::sync_dynamic_ai_preset_base_plan(
            &sim.substrate,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.debug_tools,
            &mut sim.houses,
            sim.map.resolved_terrain.as_ref(),
            sim.map.overlay_grid.as_ref(),
            &rules,
            ally,
            None,
            false,
            false,
            false,
        );
        let nodes = sim.houses[&ally].base_plan().nodes();
        let tech_pos = nodes.iter().position(|n| n.type_or_control == tech_idx).unwrap();
        let adv_pos = nodes.iter().position(|n| n.type_or_control == adv_pwr_idx).unwrap();
        assert!(
            tech_pos < adv_pos,
            "CUSTOM_TECH must still be pulled ahead of CUSTOM_ADV_PWR when CUSTOM_ADV_PWR requires CUSTOM_TECH (nodes={nodes:?})"
        );
    }

    #[test]
    fn dynamic_ai_opening_builds_war_factory_before_second_power_or_refinery_and_normalizes_build_handicap() {
        use crate::rules::ini_parser::IniFile;
        use crate::sim::ai_doctrine::{
            AiDoctrinePreset, AiPresetExt, AiProdSpeed, AiRatioItem, AiRoleWeights,
            AiTacticalStyle, AiTechTempo,
        };
        use crate::sim::cheats::DebugSessionContext;

        let ini = IniFile::from_str(
            "[General]\nGDIPowerPlant=CUSTOM_PWR\n\
             [Sides]\nAllied=Americans,French\n\
             [Countries]\n0=Americans\n1=French\n\
             [Americans]\nSide=Allied\nAI.PowerPlants=CUSTOM_PWR\n\
             [French]\nSide=Allied\nAI.PowerPlants=CUSTOM_PWR\nBuildTimeBuildingsMult=1.5\n\
             [AI]\nBuildConst=CUSTOM_YARD\nBuildPower=CUSTOM_PWR\nBuildRefinery=CUSTOM_REF\nBuildWeapons=CUSTOM_WF\nBuildRadar=CUSTOM_AIR\n\
             [Weapons]\n0=TestGun\n[Warheads]\n0=TestAP\n\
             [TestAP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [TestGun]\nDamage=40\nROF=35\nRange=6\nWarhead=TestAP\n\
             [BuildingTypes]\n0=CUSTOM_YARD\n1=CUSTOM_PWR\n2=CUSTOM_BARR\n3=CUSTOM_REF\n4=CUSTOM_WF\n5=CUSTOM_AIR\n\
             [CUSTOM_YARD]\nOwner=Americans,French\nConstructionYard=yes\nFactory=BuildingType\nPower=0\nCost=2500\nTechLevel=1\nStrength=1000\nFoundation=3x3\n\
             [CUSTOM_PWR]\nOwner=Americans,French\nPower=200\nCost=800\nTechLevel=1\nStrength=600\nPrerequisite=CUSTOM_YARD\nFoundation=2x2\n\
             [CUSTOM_BARR]\nOwner=Americans,French\nFactory=InfantryType\nPower=-10\nCost=500\nTechLevel=1\nStrength=600\nPrerequisite=CUSTOM_PWR\nFoundation=2x2\n\
             [CUSTOM_REF]\nOwner=Americans,French\nRefinery=yes\nResourceDestination=yes\nPower=-50\nCost=2000\nTechLevel=1\nStrength=900\nPrerequisite=CUSTOM_PWR\nFoundation=3x3\n\
             [CUSTOM_WF]\nOwner=Americans,French\nFactory=UnitType\nPower=-50\nCost=2000\nTechLevel=2\nStrength=1000\nPrerequisite=CUSTOM_REF\nFoundation=3x3\n\
             [CUSTOM_AIR]\nOwner=Americans,French\nFactory=AircraftType\nPower=-50\nCost=1000\nTechLevel=3\nStrength=800\nPrerequisite=CUSTOM_REF\nFoundation=2x2\n\
             [VehicleTypes]\n0=CUSTOM_TANK\n\
             [CUSTOM_TANK]\nOwner=Americans,French\nPrerequisite=CUSTOM_WF,CUSTOM_AIR\nPrimary=TestGun\nCost=900\nTechLevel=4\nStrength=400\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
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

        let ally = sim.interner.intern("AllyAI_Open");
        let french = sim.interner.intern("French");
        let mut house = HouseState::new(ally, 0, Some(french), false, 15_000, 10);
        house.stamp_computer_iq(5);
        house.enable_ai_deploy_latches();
        crate::sim::cheats::apply_dynamic_ai_build_time_factor(
            &mut house,
            AiProdSpeed::Normal1x,
            &rules,
            "French",
        );
        // Campaign `BuildTimeBuildingsMult=1.5` must be counter-scaled for buildings only at `Normal1x`!
        let bldg_factor = house.module_build_time_factor_for(true);
        let unit_factor = house.module_build_time_factor_for(false);
        assert!(
            bldg_factor < (1 << 16) && bldg_factor > (1 << 15),
            "expected counter-scaled building factor (~43691) for BuildTimeBuildingsMult=1.5, got {bldg_factor}"
        );
        assert_eq!(
            unit_factor,
            1 << 16,
            "unit build time must remain untouched at Normal1x"
        );
        sim.houses.register(house);
        sim.debug_tools.helper_ai_houses.push(ally);

        static EXT_OPEN: AiPresetExt = AiPresetExt {
            strict_queues: true,
            cross_subfaction: true,
            vehicle_queue: &[AiRatioItem {
                type_id: "CUSTOM_TANK",
                weight: 4,
            }],
            ..AiPresetExt::EMPTY
        };
        static PRESET_OPEN: AiDoctrinePreset = AiDoctrinePreset {
            id: "test_opening_order",
            name_zh: "测试开局建筑顺序",
            side_index: 0,
            country_hint: "French",
            style: AiTacticalStyle::InfantryArmorCombined,
            tempo: AiTechTempo::T3HighTech,
            preferred_units: &[],
            weights: AiRoleWeights::new(20, 20, 40, 20, 20, 20, 20, 10),
            attack_threshold: 6,
            ext: &EXT_OPEN,
        };
        let _guard =
            crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(ally, &PRESET_OPEN);

        let yard_idx = rules.building_type_index("CUSTOM_YARD").unwrap();
        let pwr_idx = rules.building_type_index("CUSTOM_PWR").unwrap();
        let barr_idx = rules.building_type_index("CUSTOM_BARR").unwrap();
        let ref_idx = rules.building_type_index("CUSTOM_REF").unwrap();
        let wf_idx = rules.building_type_index("CUSTOM_WF").unwrap();
        let air_idx = rules.building_type_index("CUSTOM_AIR").unwrap();

        // Standing opening: ConYard(0) + 1 Power(+200) + 1 Barracks(-10) + 1 Refinery(-50).
        // Plan still has War Factory followed by a 2nd Refinery and Airfield.
        sim.spawn_object("CUSTOM_YARD", "AllyAI_Open", 10, 10, 0, &rules)
            .unwrap();
        sim.spawn_object("CUSTOM_PWR", "AllyAI_Open", 14, 10, 0, &rules)
            .unwrap();
        sim.spawn_object("CUSTOM_BARR", "AllyAI_Open", 14, 14, 0, &rules)
            .unwrap();
        sim.spawn_object("CUSTOM_REF", "AllyAI_Open", 10, 14, 0, &rules)
            .unwrap();
        let ps = sim.power_states.house_mut(ally);
        ps.set_total_output_for_test(200);
        ps.set_total_drain_for_test(60);

        sim.houses
            .get_mut(&ally)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: yard_idx,
                    packed_cell: pack_base_plan_cell(10, 10),
                    filled: true,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: wf_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: ref_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: air_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: pwr_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);
        sim.session.set_binary_frame_for_test(8);
        update_production_choices(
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
            ally,
            None,
        );
        // 1. Before War Factory stands: MUST pick CUSTOM_WF — NOT a 2nd CUSTOM_PWR and NOT a 2nd CUSTOM_REF!
        assert_eq!(
            sim.houses[&ally].ai_production().building_choice(),
            wf_idx,
            "with 1 Power(+200), 1 Barracks(-10), 1 Refinery(-50), opening must build War Factory before 2nd Power or 2nd Refinery"
        );

        // 2. Once War Factory is standing (total drain=110), dynamic surplus raises to +200 ->
        //    next choice MUST splice the 2nd Power Plant cleanly right after War Factory!
        sim.spawn_object("CUSTOM_WF", "AllyAI_Open", 18, 10, 0, &rules)
            .unwrap();
        let ps = sim.power_states.house_mut(ally);
        ps.set_total_output_for_test(200);
        ps.set_total_drain_for_test(110);
        sim.houses
            .get_mut(&ally)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: yard_idx,
                    packed_cell: pack_base_plan_cell(10, 10),
                    filled: true,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: air_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);
        sim.houses.get_mut(&ally).unwrap().ai_production_mut().clear_building_choice();
        sim.session.set_binary_frame_for_test(16);
        update_production_choices(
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
            ally,
            None,
        );
        assert_eq!(
            sim.houses[&ally].ai_production().building_choice(),
            pwr_idx,
            "once War Factory stands, safety surplus raises to +200 and splices 2nd Power Plant next"
        );
    }

    #[test]
    fn dynamic_ai_converting_defense_retires_stale_node_and_avoids_rebuilding_loop() {
        use crate::sim::ai_base_defense::{
            on_dynamic_ai_building_placed, rebind_converted_dynamic_ai_nodes,
        };
        use crate::sim::cheats::DebugSessionContext;

        let rules = RuleSet::from_ini_with_fixed_art_for_test(
            &IniFile::from_str(
                "[Countries]\n0=Americans\n[Americans]\nSide=GDI\n\
                 [BuildingTypes]\n0=CUSTOM_YARD\n1=CUSTOM_MORPH_DEF\n2=CUSTOM_DEPLOYED_DEF\n3=CUSTOM_NORMAL_DEF\n\
                 [InfantryTypes]\n[VehicleTypes]\n[AircraftTypes]\n\
                 [Warheads]\n0=WH\n[WH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
                 [Projectiles]\n0=PRJ\n[PRJ]\nAG=yes\n\
                 [WeaponTypes]\n0=DEF_GUN\n[DEF_GUN]\nDamage=60\nROF=30\nRange=7\nProjectile=PRJ\nWarhead=WH\n\
                 [CUSTOM_YARD]\nStrength=1000\nCost=2500\nOwner=Americans\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\n\
                 [CUSTOM_MORPH_DEF]\nStrength=600\nCost=1000\nOwner=Americans\nIsBaseDefense=yes\nBuildCat=Combat\nTechLevel=1\nPrimary=DEF_GUN\n\
                 [CUSTOM_DEPLOYED_DEF]\nStrength=600\nCost=1000\nOwner=Americans\nIsBaseDefense=yes\nBuildCat=Combat\nTechLevel=1\nPrimary=DEF_GUN\n\
                 [CUSTOM_NORMAL_DEF]\nStrength=600\nCost=900\nOwner=Americans\nIsBaseDefense=yes\nBuildCat=Combat\nTechLevel=1\nPrimary=DEF_GUN\n\
                 [Clear]\nBuildable=yes\n",
            ),
            &IniFile::from_str(
                "[CUSTOM_YARD]\nFoundation=2x2\n[CUSTOM_MORPH_DEF]\nFoundation=1x1\n\
                 [CUSTOM_DEPLOYED_DEF]\nFoundation=1x1\n[CUSTOM_NORMAL_DEF]\nFoundation=1x1\n",
            ),
        )
        .unwrap();

        let mut sim = Simulation::with_seed(91);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let ally = sim.interner.intern("AllyAI_Morph");
        let country = sim.interner.intern("Americans");
        sim.houses
            .register(HouseState::new(ally, 0, Some(country), false, 10_000, 10));
        sim.debug_tools.helper_ai_houses.push(ally);
        let morph_idx = rules.building_type_index("CUSTOM_MORPH_DEF").unwrap();
        let deployed_idx = rules.building_type_index("CUSTOM_DEPLOYED_DEF").unwrap();
        let normal_idx = rules.building_type_index("CUSTOM_NORMAL_DEF").unwrap();
        let morph_ty = rules.object("CUSTOM_MORPH_DEF").unwrap();

        // Case A: Placed building immediately converted to CUSTOM_DEPLOYED_DEF ->
        //         base_plan node must switch its type_or_control to deployed_idx and stay filled!
        let converted_id = sim
            .spawn_object("CUSTOM_DEPLOYED_DEF", "AllyAI_Morph", 14, 14, 0, &rules)
            .unwrap();
        sim.houses
            .get_mut(&ally)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: morph_idx,
                packed_cell: pack_base_plan_cell(14, 14),
                filled: false,
                retry_count: 0,
            }]);
        on_dynamic_ai_building_placed(
            &sim.substrate.entities,
            &mut sim.houses,
            &mut sim.debug_tools,
            ally,
            morph_ty,
            converted_id,
            Some(0),
            (14, 14),
        );
        let node0 = sim.houses[&ally].base_plan().nodes()[0];
        assert_eq!(
            node0.type_or_control, deployed_idx,
            "immediately converted defense must update node type to deployed_idx"
        );
        assert!(node0.filled, "immediately converted defense node must be marked filled");
        assert!(
            !sim.debug_tools
                .vanished_on_placement_buildings
                .contains(&(ally, morph_idx)),
            "in-place converted defense must not be flagged as vanished-on-placement"
        );

        // Case C: Self-vanishing building (entity missing on the exact synchronous placement call)
        //         retires its node AND records `(ally, morph_idx)` so defense candidate selection
        //         never loops rebuilding it every second!
        sim.houses
            .get_mut(&ally)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: morph_idx,
                packed_cell: pack_base_plan_cell(18, 18),
                filled: false,
                retry_count: 0,
            }]);
        on_dynamic_ai_building_placed(
            &sim.substrate.entities,
            &mut sim.houses,
            &mut sim.debug_tools,
            ally,
            morph_ty,
            999_999,
            Some(0),
            (18, 18),
        );
        assert!(
            sim.houses[&ally].base_plan().nodes().is_empty(),
            "building missing synchronously on placement must retire its node"
        );
        assert!(
            sim.debug_tools
                .vanished_on_placement_buildings
                .contains(&(ally, morph_idx)),
            "synchronous placement vanish must be recorded to stop infinite re-placement loops"
        );

        // Case B: Delayed in-place conversion (filled node at (16, 16) still says CUSTOM_MORPH_DEF,
        //         but the live building at (16, 16) has since morphed into CUSTOM_DEPLOYED_DEF).
        //         Meanwhile node 1 at (20, 20) is a combat-destroyed normal defense (cell is EMPTY).
        //         rebind_converted_dynamic_ai_nodes must rebind node 0 to deployed_idx and leave
        //         the destroyed normal defense node 1 untouched for normal rebuilding!
        let _later_morphed = sim
            .spawn_object("CUSTOM_DEPLOYED_DEF", "AllyAI_Morph", 16, 16, 0, &rules)
            .unwrap();
        sim.houses
            .get_mut(&ally)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: morph_idx,
                    packed_cell: pack_base_plan_cell(16, 16),
                    filled: true,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: normal_idx,
                    packed_cell: pack_base_plan_cell(20, 20),
                    filled: true,
                    retry_count: 0,
                },
            ]);
        rebind_converted_dynamic_ai_nodes(&sim.substrate, &mut sim.houses, &sim.debug_tools, ally);
        let nodes = sim.houses[&ally].base_plan().nodes();
        assert_eq!(
            nodes[0].type_or_control, deployed_idx,
            "delayed in-place converted defense at (16, 16) must rebind to deployed_idx"
        );
        assert!(nodes[0].filled);
        assert_eq!(
            nodes[1].type_or_control, normal_idx,
            "combat-destroyed normal defense on empty cell (20, 20) must remain intact for rebuild"
        );
    }

    const DYNAMIC_AI_BASE: &str = r#"
[General]
GDIPowerPlant=TESTPOWR
UnitPowerDrain=no
[Sides]
GDI=Americans
[Countries]
0=Americans
[Americans]
Side=GDI
[Clear]
Buildable=yes
[TESTYARD]
ConstructionYard=yes
Factory=BuildingType
Owner=Americans
AIBasePlanningSide=0
Foundation=1x1
TechLevel=1
Strength=1000
Cost=2000
BaseNormal=yes
Adjacent=4
[TESTPOWR]
Power=200
Owner=Americans
AIBasePlanningSide=0
Foundation=1x1
TechLevel=1
Strength=500
Cost=500
Prerequisite=TESTYARD
BaseNormal=yes
Adjacent=4
AIBuildThis=yes
[BuildingTypes]
0=TESTYARD
1=TESTPOWR
"#;

    fn dynamic_ai_sim(rules: &RuleSet) -> Simulation {
        use crate::rules::vera_ai::AiProfile;
        use crate::sim::house_state::HouseDifficulty;

        let mut sim = Simulation::with_seed(91);
        crate::sim::arena_fixture::flat_ground(&mut sim, rules);
        sim.intern_rule_type_ids(rules);
        sim.resolve_type_handles(rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        let owner = sim.interner.intern("AllyAI_Test");
        let country = sim.interner.intern("Americans");
        let mut house = HouseState::new(owner, 0, Some(country), false, 50_000, 10);
        house.set_difficulty_for_test(HouseDifficulty::Hard);
        house.play_ai_profile(AiProfile::Vera, rules, 0, 0);
        house.enable_ai_deploy_latches();
        house.set_base_center((12, 12));
        house.anchor_base_plan((12, 12));
        sim.houses.register(house);
        sim.debug_tools.helper_ai_houses.push(owner);
        sim.spawn_object("TESTYARD", "AllyAI_Test", 12, 12, 0, rules).unwrap();
        sim
    }

    fn tick_dynamic_ai_power(sim: &mut Simulation, rules: &RuleSet) {
        crate::sim::power_system::tick_power_states(
            &mut sim.power_states,
            &mut sim.substrate.entities,
            rules,
            &sim.interner,
            sim.session.binary_frame(),
        );
    }

    #[test]
    fn dynamic_ai_emp_power_plants_suppress_redundant_splice() {
        let ini = format!(
            r#"{DYNAMIC_AI_BASE}2=TESTREF
3=TESTRADAR
4=TESTLOAD
[TESTREF]
Power=-50
Foundation=1x1
Strength=500
Owner=Americans
[TESTRADAR]
Power=-50
TechLevel=2
Strength=500
Cost=1000
Owner=Americans
Prerequisite=TESTYARD
[TESTLOAD]
Power=-1750
Foundation=1x1
Strength=500
Owner=Americans
"#
        );
        let rules = RuleSet::from_ini(&IniFile::from_str(&ini)).unwrap();
        assert!(rules.phobos());
        let mut sim = dynamic_ai_sim(&rules);
        let owner = sim.interner.intern("AllyAI_Test");
        let powr_idx = rules.building_type_index("TESTPOWR").unwrap();
        let radar = rules
            .building_type_at(rules.building_type_index("TESTRADAR").unwrap())
            .unwrap();
        let splice = |sim: &mut Simulation| {
            power_plant_to_splice(
                &sim.substrate.entities,
                &sim.interner,
                &sim.type_tech_levels,
                &sim.production,
                &sim.session,
                &sim.debug_tools,
                &mut sim.scenario_rng,
                &sim.houses,
                &sim.power_states,
                &sim.trigger_runtime,
                &sim.ext_modules,
                &rules,
                owner,
                radar,
            )
        };
        let mut plants = Vec::new();
        for x in [14, 16] {
            let id = sim.spawn_object("TESTPOWR", "AllyAI_Test", x, 12, 0, &rules).unwrap();
            sim.substrate.entities.get_mut(id).unwrap().set_emp_remaining_for_test(120);
            plants.push(id);
        }
        sim.spawn_object("TESTREF", "AllyAI_Test", 12, 14, 0, &rules).unwrap();
        tick_dynamic_ai_power(&mut sim, &rules);
        let power = &sim.power_states[&owner];
        assert_eq!(power.total_output(), 0);
        assert_eq!(power.total_drain(), 50);
        assert_eq!(splice(&mut sim), None);

        // Before a war factory, one recovering plant covers 100 drain + 50 radar + 25 surplus.
        sim.substrate.entities.remove(plants.pop().unwrap());
        sim.spawn_object("TESTREF", "AllyAI_Test", 14, 14, 0, &rules).unwrap();
        tick_dynamic_ai_power(&mut sim, &rules);
        let power = &sim.power_states[&owner];
        assert_eq!(power.total_output(), 0);
        assert_eq!(power.total_drain(), 100);
        assert_eq!(splice(&mut sim), None);

        sim.substrate.entities.get_mut(plants[0]).unwrap().set_emp_remaining_for_test(0);
        for x in [16, 18, 20] {
            sim.spawn_object("TESTREF", "AllyAI_Test", x, 14, 0, &rules).unwrap();
        }
        tick_dynamic_ai_power(&mut sim, &rules);
        let power = &sim.power_states[&owner];
        assert_eq!(power.total_output(), 200);
        assert_eq!(power.total_drain(), 250);
        assert_eq!(splice(&mut sim), Some(powr_idx));

        // Even after EMP recovery, six plants cannot cover this load.
        sim.spawn_object("TESTLOAD", "AllyAI_Test", 12, 16, 0, &rules).unwrap();
        for x in [14, 16, 18, 20, 22] {
            plants.push(sim.spawn_object("TESTPOWR", "AllyAI_Test", x, 16, 0, &rules).unwrap());
        }
        for id in plants {
            sim.substrate.entities.get_mut(id).unwrap().set_emp_remaining_for_test(120);
        }
        tick_dynamic_ai_power(&mut sim, &rules);
        let power = &sim.power_states[&owner];
        assert_eq!(power.total_output(), 0);
        assert_eq!(power.total_drain(), 2000);
        assert_eq!(splice(&mut sim), None);
    }

    fn check_dynamic_ai_defenses(defenses: &[(&str, &str)]) {
        use std::fmt::Write;

        let mut ini = DYNAMIC_AI_BASE.to_owned();
        for (i, (name, _)) in defenses.iter().enumerate() {
            writeln!(ini, "{}={name}", i + 2).unwrap();
        }
        let names = defenses.iter().map(|&(name, _)| name).collect::<Vec<_>>();
        writeln!(ini, "[AI]\nAlliedBaseDefenses={}", names.join(",")).unwrap();
        for (name, flags) in defenses {
            writeln!(
                ini,
                r#"[{name}]
{flags}
IsBaseDefense=yes
AntiArmorValue=50
Primary=TestGun
Owner=Americans
AIBasePlanningSide=0
Foundation=1x1
Strength=400
Cost=500
Prerequisite=TESTYARD"#
            ).unwrap();
        }
        ini.push_str(
            "[Weapons]\n0=TestGun\n[TestGun]\nDamage=50\nROF=20\nRange=6\nWarhead=TestWH\n\
             [Warheads]\n0=TestWH\n[TestWH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n",
        );
        let rules = RuleSet::from_ini(&IniFile::from_str(&ini)).unwrap();
        let mut sim = dynamic_ai_sim(&rules);
        let owner = sim.interner.intern("AllyAI_Test");
        sim.spawn_object("TESTPOWR", "AllyAI_Test", 14, 12, 0, &rules).unwrap();
        tick_dynamic_ai_power(&mut sim, &rules);
        let yard = rules.building_type_index("TESTYARD").unwrap();
        let valid = rules.building_type_index("TESTDEF").unwrap();
        let yard_node = BasePlanNode {
            type_or_control: yard,
            packed_cell: pack_base_plan_cell(12, 12),
            filled: true,
            retry_count: 0,
        };
        let open = |type_or_control| BasePlanNode {
            type_or_control,
            packed_cell: 0,
            filled: false,
            retry_count: 0,
        };
        let plan = sim.houses.get_mut(&owner).unwrap().base_plan_mut();
        *plan = Default::default();
        plan.insert(0, yard_node);
        for name in &names {
            plan.insert(plan.nodes().len(), open(rules.building_type_index(name).unwrap()));
        }
        choose_building(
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
        let house = &sim.houses[&owner];
        for name in names.iter().filter(|&&name| name != "TESTDEF") {
            let idx = rules.building_type_index(name).unwrap();
            assert!(house.base_plan().nodes().iter().all(|n| n.type_or_control != idx),
                "{name} remained in the plan");
        }
        assert_eq!(house.ai_production().building_choice(), valid);

        // Resolve a fresh defense control node with no concrete defense in the plan.
        let plan = sim.houses.get_mut(&owner).unwrap().base_plan_mut();
        plan.remove(1);
        plan.insert(1, open(-1));
        assert!(crate::sim::ai_base_defense::choose_next_production(
            sim.playfield_bounds(),
            sim.playfield_size_height(),
            sim.object_placement_scope_depth(),
            &sim.substrate.occupancy,
            &sim.substrate.raw_cell_occupation,
            &sim.substrate.base_reservations,
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.terrain_objects,
            &sim.session,
            &sim.debug_tools,
            &mut sim.scenario_rng,
            &mut sim.houses,
            sim.map.zone_grid.as_ref(),
            sim.map.path_grid.as_deref(),
            sim.map.resolved_terrain.as_ref(),
            sim.map.overlay_grid.as_ref(),
            &rules,
            owner,
            1,
        ));
        assert_eq!(sim.houses[&owner].base_plan().nodes()[1].type_or_control, valid);
    }

    #[test]
    fn dynamic_ai_prunes_and_skips_unbuildable_negative_tech_defense() {
        check_dynamic_ai_defenses(&[
            ("TESTDEF_AI", "TechLevel=-1"),
            ("TESTDEF", "TechLevel=2"),
        ]);
    }

    #[test]
    fn dynamic_ai_filters_and_prunes_one_shot_trap_defenses() {
        check_dynamic_ai_defenses(&[
            ("TESTTRAP_INSIG", "TechLevel=1\nSelectable=no\nInsignificant=yes"),
            ("TESTDEF", "TechLevel=1\nSelectable=yes\nInsignificant=no"),
        ]);
    }

    #[path = "../ai_base_building_wave_tests.rs"]
    mod wave_tests;
}
