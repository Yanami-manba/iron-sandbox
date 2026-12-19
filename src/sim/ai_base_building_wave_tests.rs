use super::*;

fn synthetic_multi_sw_rules() -> RuleSet {
    RuleSet::from_ini(&IniFile::from_str(
        "[AI]\nBuildConst=SYN_CNST\nBuildPower=SYN_POWR\nBuildBarracks=SYN_BARR\n\
         BuildWeapons=SYN_WFAC\nBuildTech=SYN_TECH\nAlliedBaseDefenses=SYN_DEF\n\
         [Countries]\n0=SynCountry\n[SynCountry]\nSide=SynSide\n\
         [Sides]\nSynSide=SynCountry\n\
         [SuperWeaponTypes]\n0=SynPrimarySW\n1=SynSecondarySW\n\
         [SynPrimarySW]\nType=LightningStorm\nRechargeTime=10\nDisableableFromShell=yes\n\
         [SynSecondarySW]\nType=ChronoSphere\nRechargeTime=7\nDisableableFromShell=yes\n\
         [Warheads]\n0=SynWH\n[SynWH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [SynGun]\nDamage=50\nROF=30\nRange=6\nWarhead=SynWH\n\
         [BuildingTypes]\n0=SYN_CNST\n1=SYN_POWR\n2=SYN_BARR\n3=SYN_WFAC\n4=SYN_TECH\n\
         5=SYN_DEF\n6=SYN_SW1\n7=SYN_SW2\n\
         [SYN_CNST]\nStrength=1000\nCost=2500\nOwner=SynCountry\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nFoundation=2x2\n\
         [SYN_POWR]\nStrength=600\nCost=500\nOwner=SynCountry\nPower=200\nTechLevel=1\nFoundation=2x2\n\
         [SYN_BARR]\nStrength=600\nCost=500\nOwner=SynCountry\nFactory=InfantryType\nPrerequisite=SYN_CNST\nTechLevel=1\nFoundation=2x2\n\
         [SYN_WFAC]\nStrength=1000\nCost=2000\nOwner=SynCountry\nFactory=UnitType\nPrerequisite=SYN_CNST\nTechLevel=2\nFoundation=2x2\n\
         [SYN_TECH]\nStrength=800\nCost=2000\nOwner=SynCountry\nPrerequisite=SYN_WFAC\nTechLevel=6\nFoundation=2x2\n\
         [SYN_DEF]\nStrength=600\nCost=800\nOwner=SynCountry\nIsBaseDefense=yes\nPrimary=SynGun\nAntiArmorValue=50\nPrerequisite=SYN_CNST\nTechLevel=2\nFoundation=1x1\n\
         [SYN_SW1]\nStrength=1000\nCost=5000\nOwner=SynCountry\nPrerequisite=SYN_TECH\nSuperWeapon=SynPrimarySW\nBuildLimit=1\nTechLevel=10\nFoundation=2x2\n\
         [SYN_SW2]\nStrength=1000\nCost=2500\nOwner=SynCountry\nPrerequisite=SYN_TECH\nSuperWeapon=SynSecondarySW\nBuildLimit=1\nTechLevel=8\nFoundation=2x2\n\
         [Clear]\nBuildable=yes\n",
    ))
    .unwrap()
}

fn setup_synthetic_sw_house(
    rules: &RuleSet,
    house_name: &str,
    is_dynamic: bool,
    speed: crate::sim::ai_doctrine::AiProdSpeed,
    build_mode: crate::sim::ai_doctrine::AiBuildMode,
) -> (Simulation, InternedId) {
    let mut sim = Simulation::with_seed(42);
    crate::sim::arena_fixture::flat_ground(&mut sim, rules);
    // `flat_ground` leaves `water_base = -1` (no-WaterSet window `-1..13` matching tile 0),
    // which causes `BugRush` `is_clear_to_build` to treat tile 0 as water. Set a realistic
    // theater water-set base (`100`) so clear ground tiles (`0`) stay dry under `BugRush`.
    if let Some(terrain) = sim.map.resolved_terrain.as_mut() {
        terrain.set_projectile_water_set_base(100);
    }
    sim.intern_rule_type_ids(rules);
    sim.resolve_type_handles(rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);
    let owner = sim.interner.intern(house_name);
    let country = sim.interner.intern("SynCountry");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 50_000, 10));
    sim.power_states
        .map_mut_for_test()
        .insert(owner, PowerState::default());
    sim.debug_tools.ai_doctrine_mut().prod_speed = speed;
    sim.debug_tools.ai_doctrine_mut().build_mode = build_mode;
    if is_dynamic {
        sim.debug_tools.helper_ai_houses.push(owner);
    }
    sim.spawn_object("SYN_CNST", house_name, 10, 10, 0, rules)
        .unwrap();
    sim.spawn_object("SYN_POWR", house_name, 14, 10, 0, rules)
        .unwrap();
    sim.spawn_object("SYN_BARR", house_name, 18, 10, 0, rules)
        .unwrap();
    sim.spawn_object("SYN_WFAC", house_name, 22, 10, 0, rules)
        .unwrap();
    sim.spawn_object("SYN_TECH", house_name, 26, 10, 0, rules)
        .unwrap();
    (sim, owner)
}

#[test]
fn dynamic_ai_with_ext_preset_builds_multi_superweapons_capped_by_tier() {
    use crate::sim::ai_base_defense::{
        dynamic_ai_allows_multi_superweapon_bypass, set_test_dynamic_ai_preset_for_house,
    };
    use crate::sim::ai_doctrine::{
        AiBuildMode, AiDoctrinePreset, AiFactoryCaps, AiPresetExt, AiProdSpeed, AiRatioItem,
        AiRoleWeights, AiTacticalStyle, AiTechTempo,
    };
    use crate::sim::production::{
        CanBuild, ai_order_within_build_limit, can_build, check_build_limit,
    };

    let rules = synthetic_multi_sw_rules();
    static DEF_QUEUE: [AiRatioItem; 1] = [AiRatioItem {
        type_id: "SYN_DEF",
        weight: 100,
    }];
    static EXT_MULTI: AiPresetExt = AiPresetExt {
        factory_caps: AiFactoryCaps {
            barracks: Some(1),
            war_factory: Some(1),
            airfield: None,
            runway: None,
            shipyard: None,
            runway_types: &[],
        },
        defense_queue: &DEF_QUEUE,
        ..AiPresetExt::EMPTY
    };
    static EXT_PRESET: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_syn_ext_multi_sw",
        name_zh: "TestExtMultiSW",
        side_index: 0,
        country_hint: "SynCountry",
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 20, 20, 20, 20, 20, 20),
        attack_threshold: 6,
        ext: &EXT_MULTI,
    };
    static EXT_ZERO: AiPresetExt = AiPresetExt {
        max_primary_sw: Some(0),
        max_secondary_sw: Some(0),
        ..AiPresetExt::EMPTY
    };
    static ZERO_SW_PRESET: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_syn_ext_zero_sw",
        name_zh: "TestExtZeroSW",
        side_index: 0,
        country_hint: "SynCountry",
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 20, 20, 20, 20, 20, 20),
        attack_threshold: 6,
        ext: &EXT_ZERO,
    };

    let sw1 = rules.object("SYN_SW1").unwrap();
    let sw2 = rules.object("SYN_SW2").unwrap();

    // 4x tier with non-empty `preset.ext` (no `bypass_build_limit_types`):
    // primary cap = 3, secondary cap = 2.
    let (mut sim, owner) = setup_synthetic_sw_house(
        &rules,
        "AllyAI_MultiSW4x",
        true,
        AiProdSpeed::Ultra4x,
        AiBuildMode::Conservative,
    );
    let _guard_ext = set_test_dynamic_ai_preset_for_house(owner, &EXT_PRESET);
    assert!(dynamic_ai_allows_multi_superweapon_bypass(
        &sim.interner,
        &sim.session,
        &sim.debug_tools,
        &sim.houses,
        &rules,
        &sim.type_tech_levels,
        owner,
        sw1,
    ));
    assert!(dynamic_ai_allows_multi_superweapon_bypass(
        &sim.interner,
        &sim.session,
        &sim.debug_tools,
        &sim.houses,
        &rules,
        &sim.type_tech_levels,
        owner,
        sw2,
    ));

    for i in 0..3u16 {
        assert_eq!(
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
                &rules,
                owner,
                sw1,
                true,
                false,
            ),
            CanBuild::Yes,
            "4x dynamic AI must be allowed to build primary SW #{}",
            i + 1
        );
        assert!(ai_order_within_build_limit(
            &sim.substrate.entities,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &rules,
            owner,
            sw1,
        ));
        assert!(!check_build_limit(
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
            sw1,
        ));
        sim.spawn_object("SYN_SW1", "AllyAI_MultiSW4x", 10 + i * 3, 18, 0, &rules)
            .unwrap();
    }
    // Once 3 primary SWs are standing on 4x, a 4th must be blocked at every checkpoint.
    assert_eq!(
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
            &rules,
            owner,
            sw1,
            true,
            false,
        ),
        CanBuild::AtLimit,
        "4x primary SW must strictly stop at cap 3"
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
        owner,
        sw1,
    ));
    assert!(check_build_limit(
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
        sw1,
    ));

    // Secondary SW on 4x allows 2 and blocks 3rd.
    for i in 0..2u16 {
        assert_eq!(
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
                &rules,
                owner,
                sw2,
                true,
                false,
            ),
            CanBuild::Yes,
            "4x dynamic AI must allow secondary SW #{}",
            i + 1
        );
        sim.spawn_object("SYN_SW2", "AllyAI_MultiSW4x", 10 + i * 3, 24, 0, &rules)
            .unwrap();
    }
    assert_eq!(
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
            &rules,
            owner,
            sw2,
            true,
            false,
        ),
        CanBuild::AtLimit,
        "4x secondary SW must strictly stop at cap 2"
    );

    // Switching to 11x Burst1000 raises primary cap to 5 and secondary cap to 3.
    sim.debug_tools.ai_doctrine_mut().prod_speed = AiProdSpeed::Burst1000;
    sim.debug_tools.ai_doctrine_mut().build_mode = AiBuildMode::BugRush;
    assert_eq!(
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
            &rules,
            owner,
            sw1,
            true,
            false,
        ),
        CanBuild::Yes,
        "11x dynamic AI must unlock primary SW #4..#5"
    );
    sim.spawn_object("SYN_SW1", "AllyAI_MultiSW4x", 22, 18, 0, &rules)
        .unwrap();
    sim.spawn_object("SYN_SW1", "AllyAI_MultiSW4x", 26, 18, 0, &rules)
        .unwrap();
    assert_eq!(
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
            &rules,
            owner,
            sw1,
            true,
            false,
        ),
        CanBuild::AtLimit,
        "11x primary SW must strictly stop at cap 5"
    );

    // 2x tier (`Fast2x` + `Conservative`): primary cap = 2, secondary cap = 1.
    let (mut sim_2x, owner_2x) = setup_synthetic_sw_house(
        &rules,
        "AllyAI_MultiSW2x",
        true,
        AiProdSpeed::Fast2x,
        AiBuildMode::Conservative,
    );
    let _guard_2x = set_test_dynamic_ai_preset_for_house(owner_2x, &EXT_PRESET);
    assert!(dynamic_ai_allows_multi_superweapon_bypass(
        &sim_2x.interner,
        &sim_2x.session,
        &sim_2x.debug_tools,
        &sim_2x.houses,
        &rules,
        &sim_2x.type_tech_levels,
        owner_2x,
        sw1,
    ));
    assert!(!dynamic_ai_allows_multi_superweapon_bypass(
        &sim_2x.interner,
        &sim_2x.session,
        &sim_2x.debug_tools,
        &sim_2x.houses,
        &rules,
        &sim_2x.type_tech_levels,
        owner_2x,
        sw2,
    ));
    sim_2x
        .spawn_object("SYN_SW1", "AllyAI_MultiSW2x", 10, 18, 0, &rules)
        .unwrap();
    assert_eq!(
        can_build(
            &sim_2x.substrate.entities,
            &sim_2x.interner,
            &sim_2x.type_tech_levels,
            &sim_2x.production,
            &sim_2x.session,
            &sim_2x.debug_tools,
            &sim_2x.houses,
            &sim_2x.trigger_runtime,
            &sim_2x.ext_modules,
            &rules,
            owner_2x,
            sw1,
            true,
            false,
        ),
        CanBuild::Yes,
        "2x dynamic AI must allow 2nd primary SW"
    );
    sim_2x
        .spawn_object("SYN_SW1", "AllyAI_MultiSW2x", 14, 18, 0, &rules)
        .unwrap();
    assert_eq!(
        can_build(
            &sim_2x.substrate.entities,
            &sim_2x.interner,
            &sim_2x.type_tech_levels,
            &sim_2x.production,
            &sim_2x.session,
            &sim_2x.debug_tools,
            &sim_2x.houses,
            &sim_2x.trigger_runtime,
            &sim_2x.ext_modules,
            &rules,
            owner_2x,
            sw1,
            true,
            false,
        ),
        CanBuild::AtLimit,
        "2x primary SW must strictly stop at cap 2"
    );
    sim_2x
        .spawn_object("SYN_SW2", "AllyAI_MultiSW2x", 10, 24, 0, &rules)
        .unwrap();
    assert_eq!(
        can_build(
            &sim_2x.substrate.entities,
            &sim_2x.interner,
            &sim_2x.type_tech_levels,
            &sim_2x.production,
            &sim_2x.session,
            &sim_2x.debug_tools,
            &sim_2x.houses,
            &sim_2x.trigger_runtime,
            &sim_2x.ext_modules,
            &rules,
            owner_2x,
            sw2,
            true,
            false,
        ),
        CanBuild::AtLimit,
        "2x secondary SW must strictly stop at cap 1"
    );

    // `max_primary_sw = Some(0)` disables bypass and expansion even on 11x.
    let (sim_zero, owner_zero) = setup_synthetic_sw_house(
        &rules,
        "AllyAI_ZeroSW",
        true,
        AiProdSpeed::Burst1000,
        AiBuildMode::BugRush,
    );
    let _guard_zero = set_test_dynamic_ai_preset_for_house(owner_zero, &ZERO_SW_PRESET);
    assert!(!dynamic_ai_allows_multi_superweapon_bypass(
        &sim_zero.interner,
        &sim_zero.session,
        &sim_zero.debug_tools,
        &sim_zero.houses,
        &rules,
        &sim_zero.type_tech_levels,
        owner_zero,
        sw1,
    ));
}

#[test]
fn dynamic_ai_prioritizes_first_superweapon_ahead_of_defenses_and_exempts_max_nodes() {
    use crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house;
    use crate::sim::ai_doctrine::{
        AiBuildMode, AiDoctrinePreset, AiFactoryCaps, AiPresetExt, AiProdSpeed, AiRatioItem,
        AiRoleWeights, AiTacticalStyle, AiTechTempo,
    };

    let rules = synthetic_multi_sw_rules();
    static DEF_QUEUE: [AiRatioItem; 1] = [AiRatioItem {
        type_id: "SYN_DEF",
        weight: 100,
    }];
    static EXT_DEF: AiPresetExt = AiPresetExt {
        factory_caps: AiFactoryCaps {
            barracks: Some(1),
            war_factory: Some(1),
            airfield: None,
            runway: None,
            shipyard: None,
            runway_types: &[],
        },
        defense_queue: &DEF_QUEUE,
        defense_crawl: true,
        ..AiPresetExt::EMPTY
    };
    static DEF_PRESET: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_syn_def_priority_sw",
        name_zh: "TestDefPrioritySW",
        side_index: 0,
        country_hint: "SynCountry",
        style: AiTacticalStyle::BunkerCrawlArmorPush,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 20, 20, 20, 20, 20, 20),
        attack_threshold: 6,
        ext: &EXT_DEF,
    };

    let cnst_idx = rules.building_type_index("SYN_CNST").unwrap();
    let sw1_idx = rules.building_type_index("SYN_SW1").unwrap();
    let sw2_idx = rules.building_type_index("SYN_SW2").unwrap();

    let (mut sim, owner) = setup_synthetic_sw_house(
        &rules,
        "AllyAI_DefSW",
        true,
        AiProdSpeed::Ultra4x,
        AiBuildMode::Conservative,
    );
    let _guard_def = set_test_dynamic_ai_preset_for_house(owner, &DEF_PRESET);
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![BasePlanNode {
            type_or_control: cnst_idx,
            packed_cell: 0,
            filled: true,
            retry_count: 0,
        }]);

    // With 0 defenses and 0 superweapons after T3 + core production stand,
    // 1st primary SW must beat the 36-tower defense expansion!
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
        owner,
        None,
        false,
    );
    assert_eq!(
        pick,
        Some((1, sw1_idx)),
        "1st primary SW must jump ahead of 36 defense towers once T3 and core production stand"
    );

    // Even when `base_plan` is already saturated above `max_nodes` (100 >= 96) with
    // defense slots and a buried SW1 at the tail, expansion must exempt `max_nodes`
    // and promote SW1 to the front without duplicating it.
    let mut full_nodes = Vec::with_capacity(100);
    full_nodes.push(BasePlanNode {
        type_or_control: cnst_idx,
        packed_cell: 0,
        filled: true,
        retry_count: 0,
    });
    for _ in 0..97 {
        full_nodes.push(BasePlanNode {
            type_or_control: -1,
            packed_cell: 0,
            filled: false,
            retry_count: 0,
        });
    }
    full_nodes.push(BasePlanNode {
        type_or_control: sw1_idx,
        packed_cell: 0,
        filled: false,
        retry_count: 0,
    });
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(full_nodes);
    let len_before = sim.houses[&owner].base_plan().nodes().len();
    let promoted = dynamic_ai_crazy_expansion(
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
        owner,
        None,
        false,
    );
    assert_eq!(
        promoted,
        Some((1, sw1_idx)),
        "buried 1st primary SW must still be promoted when nodes.len() >= max_nodes"
    );
    crate::sim::ai_base_defense::insert_or_promote_dynamic_ai_plan_node(
        &sim.substrate,
        &sim.interner,
        &sim.type_tech_levels,
        &mut sim.houses,
        sim.map.overlay_grid.as_ref(),
        &rules,
        owner,
        None,
        1,
        sw1_idx,
    );
    let nodes_after = sim.houses[&owner].base_plan().nodes();
    assert_eq!(nodes_after[1].type_or_control, sw1_idx);
    assert_eq!(
        nodes_after.iter().filter(|n| n.type_or_control == sw1_idx).count(),
        1,
        "promoting buried SW1 must not duplicate the node"
    );
    assert_eq!(nodes_after.len(), len_before);

    // Next call while SW1 is at the front and SW2 is completely missing at `nodes.len() >= max_nodes`
    // must exempt `max_nodes` once to insert the missing 1st secondary SW too.
    let second = dynamic_ai_crazy_expansion(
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
        owner,
        None,
        false,
    );
    assert_eq!(
        second,
        Some((1, sw2_idx)),
        "missing 1st secondary SW must also be exempted once when nodes.len() >= max_nodes"
    );
}

#[test]
fn non_dynamic_ai_and_sw_disabled_preserve_build_limit_one() {
    use crate::sim::ai_base_defense::dynamic_ai_allows_multi_superweapon_bypass;
    use crate::sim::ai_doctrine::{AiBuildMode, AiProdSpeed};
    use crate::sim::production::{
        CanBuild, ai_order_within_build_limit, can_build, check_build_limit,
    };

    let rules = synthetic_multi_sw_rules();
    let sw1 = rules.object("SYN_SW1").unwrap();
    let cnst_idx = rules.building_type_index("SYN_CNST").unwrap();
    let sw1_idx = rules.building_type_index("SYN_SW1").unwrap();

    // 1. Ordinary non-dynamic AI house keeps stock BuildLimit=1 even when doctrine speed is 11x.
    let (mut sim_stock, stock_ai) = setup_synthetic_sw_house(
        &rules,
        "StockAI",
        false,
        AiProdSpeed::Burst1000,
        AiBuildMode::BugRush,
    );
    sim_stock
        .spawn_object("SYN_SW1", "StockAI", 10, 18, 0, &rules)
        .unwrap();
    assert!(!dynamic_ai_allows_multi_superweapon_bypass(
        &sim_stock.interner,
        &sim_stock.session,
        &sim_stock.debug_tools,
        &sim_stock.houses,
        &rules,
        &sim_stock.type_tech_levels,
        stock_ai,
        sw1,
    ));
    assert_eq!(
        can_build(
            &sim_stock.substrate.entities,
            &sim_stock.interner,
            &sim_stock.type_tech_levels,
            &sim_stock.production,
            &sim_stock.session,
            &sim_stock.debug_tools,
            &sim_stock.houses,
            &sim_stock.trigger_runtime,
            &sim_stock.ext_modules,
            &rules,
            stock_ai,
            sw1,
            true,
            false,
        ),
        CanBuild::AtLimit
    );
    assert!(!ai_order_within_build_limit(
        &sim_stock.substrate.entities,
        &sim_stock.interner,
        &sim_stock.type_tech_levels,
        &sim_stock.production,
        &sim_stock.session,
        &sim_stock.debug_tools,
        &sim_stock.houses,
        &rules,
        stock_ai,
        sw1,
    ));
    assert!(check_build_limit(
        &sim_stock.substrate.entities,
        &sim_stock.interner,
        &sim_stock.type_tech_levels,
        &sim_stock.production,
        &sim_stock.session,
        &sim_stock.debug_tools,
        &sim_stock.houses,
        &sim_stock.trigger_runtime,
        &sim_stock.ext_modules,
        &rules,
        stock_ai,
        sw1,
    ));

    // 2. Dynamic AI with `sw_ally_rate = 0` (`sw_disabled == true`) gets zero bypass and zero SW plan.
    let (mut sim_off, dyn_off) = setup_synthetic_sw_house(
        &rules,
        "AllyAI_SwOff",
        true,
        AiProdSpeed::Burst1000,
        AiBuildMode::BugRush,
    );
    sim_off.debug_tools.flags.sw_ally_rate = 0;
    sim_off.debug_tools.flags.sw_enemy_rate = 0;
    sim_off
        .spawn_object("SYN_SW1", "AllyAI_SwOff", 10, 18, 0, &rules)
        .unwrap();
    assert!(!dynamic_ai_allows_multi_superweapon_bypass(
        &sim_off.interner,
        &sim_off.session,
        &sim_off.debug_tools,
        &sim_off.houses,
        &rules,
        &sim_off.type_tech_levels,
        dyn_off,
        sw1,
    ));
    assert_eq!(
        can_build(
            &sim_off.substrate.entities,
            &sim_off.interner,
            &sim_off.type_tech_levels,
            &sim_off.production,
            &sim_off.session,
            &sim_off.debug_tools,
            &sim_off.houses,
            &sim_off.trigger_runtime,
            &sim_off.ext_modules,
            &rules,
            dyn_off,
            sw1,
            true,
            false,
        ),
        CanBuild::AtLimit
    );

    // 3. Dynamic AI at 1x (`Normal1x` + `Conservative`) still respects `BuildLimit=1`,
    //    yet actively replenishes its 1st primary SW if missing from `base_plan`.
    let (mut sim_1x, dyn_1x) = setup_synthetic_sw_house(
        &rules,
        "AllyAI_1x",
        true,
        AiProdSpeed::Normal1x,
        AiBuildMode::Conservative,
    );
    assert!(!dynamic_ai_allows_multi_superweapon_bypass(
        &sim_1x.interner,
        &sim_1x.session,
        &sim_1x.debug_tools,
        &sim_1x.houses,
        &rules,
        &sim_1x.type_tech_levels,
        dyn_1x,
        sw1,
    ));
    sim_1x
        .houses
        .get_mut(&dyn_1x)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![BasePlanNode {
            type_or_control: cnst_idx,
            packed_cell: 0,
            filled: true,
            retry_count: 0,
        }]);
    let pick_1x = dynamic_ai_crazy_expansion(
        &sim_1x.substrate,
        &sim_1x.interner,
        &sim_1x.type_tech_levels,
        &sim_1x.production,
        &sim_1x.session,
        &sim_1x.debug_tools,
        &sim_1x.houses,
        sim_1x.map.resolved_terrain.as_ref(),
        sim_1x.map.overlay_grid.as_ref(),
        &sim_1x.trigger_runtime,
        &sim_1x.ext_modules,
        &rules,
        dyn_1x,
        None,
        false,
    );
    assert_eq!(
        pick_1x,
        Some((1, sw1_idx)),
        "1x dynamic AI must still actively replenish a missing 1st primary SW"
    );
}

#[test]
fn building_production_queue_skips_and_purges_unarmed_gap_generators() {
    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[General]\nBuildingProductionQueue=yes\n\
         [AI]\nBuildConst=SYN_YARD\nBuildPower=SYN_PWR\nBuildWeapons=SYN_WF\n\
         [Countries]\n0=SynCountry\n[SynCountry]\nSide=SynSide\n\
         [Sides]\nSynSide=SynCountry\n\
         [BuildingTypes]\n0=SYN_YARD\n1=SYN_PWR\n2=SYN_GAP\n3=SYN_WF\n\
         [SYN_YARD]\nOwner=SynCountry\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\n\
         [SYN_PWR]\nOwner=SynCountry\nPower=300\nTechLevel=1\nCost=500\nStrength=600\nFoundation=2x2\n\
         [SYN_GAP]\nOwner=SynCountry\nGapGenerator=yes\nIsBaseDefense=yes\nTechLevel=2\nCost=1000\nStrength=600\nFoundation=2x2\n\
         [SYN_WF]\nOwner=SynCountry\nFactory=UnitType\nTechLevel=2\nCost=2000\nStrength=1000\nFoundation=2x2\n\
         [Clear]\nBuildable=yes\n",
    ))
    .unwrap();
    assert!(rules.general.building_production_queue);

    let mut sim = Simulation::with_seed(91);
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    if let Some(terrain) = sim.map.resolved_terrain.as_mut() {
        terrain.set_projectile_water_set_base(100);
    }
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);

    let owner = sim.interner.intern("AllyAI_GapQueue");
    let country = sim.interner.intern("SynCountry");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 30_000, 10));
    sim.power_states
        .map_mut_for_test()
        .insert(owner, PowerState::default());
    sim.debug_tools.helper_ai_houses.push(owner);
    sim.spawn_object("SYN_YARD", "AllyAI_GapQueue", 10, 10, 0, &rules)
        .unwrap();
    sim.spawn_object("SYN_PWR", "AllyAI_GapQueue", 14, 10, 0, &rules)
        .unwrap();
    crate::sim::power_system::tick_power_states(
        &mut sim.power_states,
        &mut sim.substrate.entities,
        &rules,
        &sim.interner,
        sim.session.binary_frame(),
    );

    let yard_idx = rules.building_type_index("SYN_YARD").unwrap();
    let pwr_idx = rules.building_type_index("SYN_PWR").unwrap();
    let gap_idx = rules.building_type_index("SYN_GAP").unwrap();
    let wf_idx = rules.building_type_index("SYN_WF").unwrap();
    sim.houses
        .get_mut(&owner)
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
                type_or_control: gap_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
            BasePlanNode {
                type_or_control: gap_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
            BasePlanNode {
                type_or_control: wf_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
        ]);
    // Simulate an active building choice so `BuildingProductionQueue=yes` triggers
    // `queue_next_planned_building` lookahead behind it!
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .ai_production_mut()
        .set_for_test(1, pwr_idx, false);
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
    let queued = sim.houses[&owner].ai_production().queued_buildings().to_vec();
    assert!(
        !queued.contains(&gap_idx),
        "BuildingProductionQueue lookahead must never enqueue unarmed GapGenerator=yes: {queued:?}"
    );
    assert_eq!(
        queued,
        vec![wf_idx],
        "lookahead must skip both unarmed gap nodes and queue SYN_WF"
    );

    // Clearing active choice and running `choose_building` purges both gap nodes and picks SYN_WF.
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .ai_production_mut()
        .clear_building_choice();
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
    assert_eq!(sim.houses[&owner].ai_production().building_choice(), wf_idx);
    assert!(
        !sim.houses[&owner]
            .base_plan()
            .nodes()
            .iter()
            .any(|n| n.type_or_control == gap_idx),
        "choose_building must purge all unarmed GapGenerator=yes nodes from base_plan"
    );
}

#[test]
fn bypass_and_gunship_anchor_stops_strictly_at_tier_cap_and_never_snowballs() {
    use crate::sim::ai_base_defense::{
        set_test_dynamic_ai_preset_for_house, sync_dynamic_ai_preset_base_plan,
    };
    use crate::sim::ai_doctrine::{
        AiBuildMode, AiDoctrinePreset, AiMultiGunshipSpawn, AiPresetExt, AiProdSpeed,
        AiRoleWeights, AiTacticalStyle, AiTechTempo, AiUnitCap,
    };
    use crate::sim::production::{
        CanBuild, ai_order_within_build_limit, can_build, check_build_limit,
    };

    static EXT_ANCHOR_CAP: AiPresetExt = AiPresetExt {
        strict_queues: true,
        bypass_build_limit_types: &["SYN_ANCHOR"],
        multi_gunship_spawns: &[AiMultiGunshipSpawn {
            anchor_buildings: &["SYN_ANCHOR"],
            gunship_type: "SYN_GUNSHIP",
            wave_count: 2,
            max_alive: 4,
            min_sector_spacing_cells: 14,
            interval_frames: 900,
        }],
        ..AiPresetExt::EMPTY
    };
    static PRESET_ANCHOR_CAP: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_syn_anchor_tier_cap",
        name_zh: "TestAnchorTierCap",
        side_index: 0,
        country_hint: "SynCountry",
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 20, 20, 20, 20, 20, 20),
        attack_threshold: 6,
        ext: &EXT_ANCHOR_CAP,
    };
    static HIGHER_CAPS: [AiUnitCap; 1] = [AiUnitCap {
        type_id: "SYN_ANCHOR",
        max_alive: 6,
    }];
    static EXT_ANCHOR_EXPLICIT_SIX: AiPresetExt = AiPresetExt {
        strict_queues: true,
        bypass_build_limit_types: &["SYN_ANCHOR"],
        unit_caps: &HIGHER_CAPS,
        multi_gunship_spawns: &[AiMultiGunshipSpawn {
            anchor_buildings: &["SYN_ANCHOR"],
            gunship_type: "SYN_GUNSHIP",
            wave_count: 2,
            max_alive: 4,
            min_sector_spacing_cells: 14,
            interval_frames: 900,
        }],
        ..AiPresetExt::EMPTY
    };
    static PRESET_ANCHOR_SIX: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_syn_anchor_explicit_six",
        name_zh: "TestAnchorExplicitSix",
        side_index: 0,
        country_hint: "SynCountry",
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 20, 20, 20, 20, 20, 20),
        attack_threshold: 6,
        ext: &EXT_ANCHOR_EXPLICIT_SIX,
    };

    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[AI]\nBuildConst=SYN_YARD\nBuildPower=SYN_PWR\nBuildTech=SYN_TECH\n\
         [Countries]\n0=SynCountry\n[SynCountry]\nSide=SynSide\n\
         [Sides]\nSynSide=SynCountry\n\
         [BuildingTypes]\n0=SYN_YARD\n1=SYN_PWR\n2=SYN_TECH\n3=SYN_ANCHOR\n\
         [SYN_YARD]\nOwner=SynCountry\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\n\
         [SYN_PWR]\nOwner=SynCountry\nPower=800\nTechLevel=1\nCost=500\nStrength=600\nFoundation=2x2\n\
         [SYN_TECH]\nOwner=SynCountry\nTechLevel=6\nCost=1500\nStrength=800\nPrerequisite=SYN_PWR\nFoundation=2x2\n\
         [SYN_ANCHOR]\nOwner=SynCountry\nTechLevel=8\nBuildLimit=1\nCost=2000\nStrength=900\nPrerequisite=SYN_TECH\nFoundation=2x2\n\
         [AircraftTypes]\n0=SYN_GUNSHIP\n\
         [SYN_GUNSHIP]\nOwner=SynCountry\nTechLevel=-1\nCost=2500\nStrength=1000\n\
         [Clear]\nBuildable=yes\n",
    ))
    .unwrap();

    let anchor_ty = rules.object("SYN_ANCHOR").unwrap();
    let yard_idx = rules.building_type_index("SYN_YARD").unwrap();
    let anchor_idx = rules.building_type_index("SYN_ANCHOR").unwrap();

    for (speed, mode) in [
        (AiProdSpeed::Ultra4x, AiBuildMode::Conservative),
        (AiProdSpeed::Burst1000, AiBuildMode::BugRush),
    ] {
        let mut sim = Simulation::with_seed(92);
        crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
        if let Some(terrain) = sim.map.resolved_terrain.as_mut() {
            terrain.set_projectile_water_set_base(100);
        }
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.debug_tools.ai_doctrine_mut().prod_speed = speed;
        sim.debug_tools.ai_doctrine_mut().build_mode = mode;

        let owner = sim.interner.intern("AllyAI_AnchorCap");
        let country = sim.interner.intern("SynCountry");
        sim.houses
            .register(HouseState::new(owner, 0, Some(country), false, 80_000, 10));
        sim.power_states
            .map_mut_for_test()
            .insert(owner, PowerState::default());
        sim.debug_tools.helper_ai_houses.push(owner);
        let _guard = set_test_dynamic_ai_preset_for_house(owner, &PRESET_ANCHOR_CAP);

        sim.spawn_object("SYN_YARD", "AllyAI_AnchorCap", 6, 6, 0, &rules)
            .unwrap();
        sim.spawn_object("SYN_PWR", "AllyAI_AnchorCap", 10, 6, 0, &rules)
            .unwrap();
        sim.spawn_object("SYN_TECH", "AllyAI_AnchorCap", 14, 6, 0, &rules)
            .unwrap();
        crate::sim::power_system::tick_power_states(
            &mut sim.power_states,
            &mut sim.substrate.entities,
            &rules,
            &sim.interner,
            sim.session.binary_frame(),
        );

        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![BasePlanNode {
                type_or_control: yard_idx,
                packed_cell: pack_base_plan_cell(6, 6),
                filled: true,
                retry_count: 0,
            }]);

        // Copies #1..#4 are allowed and expanded cleanly, never adding a 5th pending node!
        for i in 0..4u16 {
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
                owner,
                None,
                false,
            );
            assert_eq!(
                pick.map(|(_, idx)| idx),
                Some(anchor_idx),
                "speed={speed:?} copy #{}: anchor must expand up to tier_cap=4",
                i + 1
            );
            assert!(ai_order_within_build_limit(
                &sim.substrate.entities,
                &sim.interner,
                &sim.type_tech_levels,
                &sim.production,
                &sim.session,
                &sim.debug_tools,
                &sim.houses,
                &rules,
                owner,
                anchor_ty,
            ));
            sim.spawn_object("SYN_ANCHOR", "AllyAI_AnchorCap", 6 + i * 3, 12, 0, &rules)
                .unwrap();
        }

        // Once 4 copies stand, EVERY checkpoint must strictly block a 5th copy!
        assert_eq!(
            dynamic_ai_crazy_expansion(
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
                owner,
                None,
                false,
            ),
            None,
            "speed={speed:?}: dynamic_ai_crazy_expansion must strictly stop at tier_cap=4"
        );
        assert_eq!(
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
                &rules,
                owner,
                anchor_ty,
                true,
                false,
            ),
            CanBuild::AtLimit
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
            owner,
            anchor_ty,
        ));
        assert!(check_build_limit(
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
            anchor_ty,
        ));

        // Even if extra open anchor nodes exist in `base_plan`, `sync_dynamic_ai_preset_base_plan`
        // prunes them and `choose_building` refuses to pick a 5th copy!
        sim.houses
            .get_mut(&owner)
            .unwrap()
            .base_plan_mut()
            .set_nodes_for_test(vec![
                BasePlanNode {
                    type_or_control: yard_idx,
                    packed_cell: pack_base_plan_cell(6, 6),
                    filled: true,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: anchor_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
                BasePlanNode {
                    type_or_control: anchor_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            ]);
        let _ = sync_dynamic_ai_preset_base_plan(
            &sim.substrate,
            &sim.interner,
            &sim.type_tech_levels,
            &sim.debug_tools,
            &mut sim.houses,
            sim.map.resolved_terrain.as_ref(),
            sim.map.overlay_grid.as_ref(),
            &rules,
            owner,
            None,
            false,
            false,
            false,
        );
        assert!(
            !sim.houses[&owner]
                .base_plan()
                .nodes()
                .iter()
                .any(|n| n.type_or_control == anchor_idx),
            "excess open anchor nodes beyond tier_cap must be pruned by sync_dynamic_ai_preset_base_plan"
        );

        // Explicit higher `unit_caps = 6` raises the cap cleanly to 6!
        drop(_guard);
        let _guard_six = set_test_dynamic_ai_preset_for_house(owner, &PRESET_ANCHOR_SIX);
        assert_eq!(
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
                &rules,
                owner,
                anchor_ty,
                true,
                false,
            ),
            CanBuild::Yes,
            "explicit higher unit_cap=6 must allow copies #5..#6"
        );
    }
}

#[test]
fn general_defense_slot_never_picks_bypass_or_gunship_anchor_outside_defense_queue() {
    use crate::sim::ai_base_defense::{
        choose_next_production, set_test_dynamic_ai_preset_for_house,
    };
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiMultiGunshipSpawn, AiPresetExt, AiProdSpeed, AiRoleWeights,
        AiTacticalStyle, AiTechTempo,
    };

    static EXT_NO_DEF_Q: AiPresetExt = AiPresetExt {
        bypass_build_limit_types: &["SYN_ANCHOR_DEF"],
        multi_gunship_spawns: &[AiMultiGunshipSpawn {
            anchor_buildings: &["SYN_ANCHOR_DEF"],
            gunship_type: "SYN_GUNSHIP",
            wave_count: 2,
            max_alive: 4,
            min_sector_spacing_cells: 14,
            interval_frames: 900,
        }],
        ..AiPresetExt::EMPTY
    };
    static PRESET_NO_DEF_Q: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_syn_anchor_not_in_def_q",
        name_zh: "TestAnchorNotInDefQ",
        side_index: 0,
        country_hint: "SynCountry",
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 20, 20, 20, 20, 20, 20, 20),
        attack_threshold: 6,
        ext: &EXT_NO_DEF_Q,
    };

    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[AI]\nBuildConst=SYN_YARD\nAlliedBaseDefenses=SYN_ANCHOR_DEF,SYN_TURR\n\
         [Countries]\n0=SynCountry\n[SynCountry]\nSide=SynSide\n\
         [Sides]\nSynSide=SynCountry\n\
         [Warheads]\n0=SynWH\n[SynWH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [SynGun]\nDamage=50\nROF=30\nRange=6\nWarhead=SynWH\n\
         [BuildingTypes]\n0=SYN_YARD\n1=SYN_ANCHOR_DEF\n2=SYN_TURR\n\
         [SYN_YARD]\nOwner=SynCountry\nConstructionYard=yes\nFactory=BuildingType\nBaseNormal=yes\nAdjacent=4\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\n\
         [SYN_ANCHOR_DEF]\nOwner=SynCountry\nIsBaseDefense=yes\nPrimary=SynGun\nAntiArmorValue=5000\nAntiInfantryValue=5000\nAntiAirValue=5000\nBuildLimit=1\nTechLevel=1\nCost=2000\nStrength=900\nFoundation=1x1\n\
         [SYN_TURR]\nOwner=SynCountry\nIsBaseDefense=yes\nPrimary=SynGun\nAntiArmorValue=50\nAntiInfantryValue=50\nAntiAirValue=50\nTechLevel=1\nCost=600\nStrength=400\nFoundation=1x1\n\
         [AircraftTypes]\n0=SYN_GUNSHIP\n[SYN_GUNSHIP]\nOwner=SynCountry\nTechLevel=-1\nCost=2500\nStrength=1000\n\
         [Clear]\nBuildable=yes\n",
    ))
    .unwrap();

    let mut sim = Simulation::with_seed(93);
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    if let Some(terrain) = sim.map.resolved_terrain.as_mut() {
        terrain.set_projectile_water_set_base(100);
    }
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);
    sim.debug_tools.ai_doctrine_mut().prod_speed = AiProdSpeed::Ultra4x;

    let owner = sim.interner.intern("AllyAI_DefNoAnchor");
    let country = sim.interner.intern("SynCountry");
    let mut house = HouseState::new(owner, 0, Some(country), false, 50_000, 10);
    house.set_base_center((12, 12));
    house.anchor_base_plan((12, 12));
    sim.houses.register(house);
    sim.debug_tools.helper_ai_houses.push(owner);
    let _guard = set_test_dynamic_ai_preset_for_house(owner, &PRESET_NO_DEF_Q);

    sim.spawn_object("SYN_YARD", "AllyAI_DefNoAnchor", 12, 12, 0, &rules)
        .unwrap();
    let turr_idx = rules.building_type_index("SYN_TURR").unwrap();
    let anchor_idx = rules.building_type_index("SYN_ANCHOR_DEF").unwrap();

    for _ in 0..8 {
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
        let picked = choose_next_production(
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
            0,
        );
        assert!(picked);
        let chosen_idx = sim.houses[&owner].base_plan().nodes()[0].type_or_control;
        assert_ne!(
            chosen_idx, anchor_idx,
            "-1 general defense must never pick a bypass/gunship anchor outside defense_queue"
        );
        assert_eq!(chosen_idx, turr_idx);
    }
}

#[test]
fn mass_air_style_builds_early_airfields_and_runways_before_t3_tech_finishes() {
    use crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house;
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiFactoryCaps, AiPresetExt, AiProdSpeed, AiRoleWeights,
        AiTacticalStyle, AiTechTempo,
    };

    static EXT_AIR_EARLY: AiPresetExt = AiPresetExt {
        factory_caps: AiFactoryCaps {
            barracks: Some(1),
            war_factory: Some(2),
            airfield: Some(1),
            runway: Some(4),
            shipyard: Some(0),
            runway_types: &["SYN_RUNWAY"],
        },
        ..AiPresetExt::EMPTY
    };
    static PRESET_AIR_EARLY: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_syn_mass_air_early",
        name_zh: "TestMassAirEarly",
        side_index: 0,
        country_hint: "SynCountry",
        style: AiTacticalStyle::MassAirAndFlyingArmor,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(10, 10, 20, 10, 50, 100, 100, 30),
        attack_threshold: 6,
        ext: &EXT_AIR_EARLY,
    };

    let rules = RuleSet::from_ini(&IniFile::from_str(
        "[AI]\nBuildConst=SYN_YARD\nBuildPower=SYN_PWR\nBuildWeapons=SYN_WF\nBuildTech=SYN_TECH\n\
         [Countries]\n0=SynCountry\n[SynCountry]\nSide=SynSide\n\
         [Sides]\nSynSide=SynCountry\n\
         [BuildingTypes]\n0=SYN_YARD\n1=SYN_PWR\n2=SYN_WF\n3=SYN_AIR\n4=SYN_RUNWAY\n5=SYN_TECH\n\
         [SYN_YARD]\nOwner=SynCountry\nConstructionYard=yes\nFactory=BuildingType\nTechLevel=1\nCost=2500\nStrength=1000\nFoundation=2x2\n\
         [SYN_PWR]\nOwner=SynCountry\nPower=600\nTechLevel=1\nCost=500\nStrength=600\nFoundation=2x2\n\
         [SYN_WF]\nOwner=SynCountry\nFactory=UnitType\nTechLevel=2\nCost=2000\nStrength=1000\nPrerequisite=SYN_PWR\nFoundation=2x2\n\
         [SYN_AIR]\nOwner=SynCountry\nFactory=AircraftType\nHelipad=yes\nNumberOfDocks=4\nBuildLimit=1\nTechLevel=2\nCost=1000\nStrength=700\nPrerequisite=SYN_PWR\nFoundation=2x2\n\
         [SYN_RUNWAY]\nOwner=SynCountry\nFactory=AircraftType\nHelipad=yes\nNumberOfDocks=4\nTechLevel=2\nCost=800\nStrength=600\nPrerequisite=SYN_AIR\nFoundation=2x2\n\
         [SYN_TECH]\nOwner=SynCountry\nTechLevel=6\nCost=2000\nStrength=800\nPrerequisite=SYN_WF\nFoundation=2x2\n\
         [Clear]\nBuildable=yes\n",
    ))
    .unwrap();

    let mut sim = Simulation::with_seed(94);
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    if let Some(terrain) = sim.map.resolved_terrain.as_mut() {
        terrain.set_projectile_water_set_base(100);
    }
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);
    sim.debug_tools.ai_doctrine_mut().prod_speed = AiProdSpeed::Ultra4x;

    let owner = sim.interner.intern("AllyAI_MassAir");
    let country = sim.interner.intern("SynCountry");
    sim.houses
        .register(HouseState::new(owner, 0, Some(country), false, 50_000, 10));
    sim.debug_tools.helper_ai_houses.push(owner);
    let _guard = set_test_dynamic_ai_preset_for_house(owner, &PRESET_AIR_EARLY);

    sim.spawn_object("SYN_YARD", "AllyAI_MassAir", 8, 8, 0, &rules)
        .unwrap();
    sim.spawn_object("SYN_PWR", "AllyAI_MassAir", 12, 8, 0, &rules)
        .unwrap();
    sim.spawn_object("SYN_AIR", "AllyAI_MassAir", 16, 8, 0, &rules)
        .unwrap();

    let yard_idx = rules.building_type_index("SYN_YARD").unwrap();
    let air_idx = rules.building_type_index("SYN_AIR").unwrap();
    let runway_idx = rules.building_type_index("SYN_RUNWAY").unwrap();
    let tech_idx = rules.building_type_index("SYN_TECH").unwrap();
    // `SYN_TECH` (T3) is still open/pending in `base_plan`, yet `MassAirAndFlyingArmor`
    // must immediately splice early runways (#2 & #3 total air structures) ahead of it!
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .base_plan_mut()
        .set_nodes_for_test(vec![
            BasePlanNode {
                type_or_control: yard_idx,
                packed_cell: pack_base_plan_cell(8, 8),
                filled: true,
                retry_count: 0,
            },
            BasePlanNode {
                type_or_control: air_idx,
                packed_cell: pack_base_plan_cell(16, 8),
                filled: true,
                retry_count: 0,
            },
            BasePlanNode {
                type_or_control: tech_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
        ]);

    for step in 0..2 {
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
            owner,
            None,
            false,
        );
        assert_eq!(
            pick,
            Some((2, runway_idx)),
            "step={step}: MassAirAndFlyingArmor must splice early runway ahead of pending T3 tech"
        );
        sim.houses.get_mut(&owner).unwrap().base_plan_mut().insert(
            2,
            BasePlanNode {
                type_or_control: runway_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
        );
    }

    // Once 3 total air structures (1 airfield + 2 runways) are standing/planned, early boost
    // yields back to `pending_core_tech` so T3 tech finishes before expanding air structures #4..#5!
    let after_three = dynamic_ai_crazy_expansion(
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
        owner,
        None,
        false,
    );
    assert_eq!(
        after_three, None,
        "after reaching 3 early air structures, MassAirAndFlyingArmor must let pending T3 tech finish"
    );
}
