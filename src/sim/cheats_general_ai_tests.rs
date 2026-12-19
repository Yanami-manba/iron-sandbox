use super::*;
use crate::rules::base_tech_manifest::BaseTechManifest;
use crate::rules::ini_parser::IniFile;
use crate::rules::ruleset::RuleSet;
use crate::sim::ai_doctrine::{
    AiAirdropReinforcement, AiDeployShieldHunter, AiDoctrinePreset, AiPeriodicSpawn,
    AiPresetExt, AiProdSpeed, AiRatioItem, AiRoleWeights, AiSpawnAllegiance, AiTacticalStyle,
    AiTechTempo, AiTransportPayload,
};
use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size, rival_water_arena};
use crate::sim::house_state::HouseState;
use crate::sim::scenario_session::ScenarioGameMode;
use crate::sim::superweapon::chronosphere::charge_super_for_test;
use crate::sim::world::path_grid_snapshot;

const DEFAULT_TEST_WEIGHTS: AiRoleWeights = AiRoleWeights {
    infantry: 20,
    light_armor: 25,
    heavy_armor: 35,
    artillery: 15,
    anti_air: 15,
    fighter: 10,
    bomber: 10,
    superweapon: 20,
};

const fn make_test_preset(
    id: &'static str,
    side_index: i32,
    ext: &'static AiPresetExt,
) -> AiDoctrinePreset {
    AiDoctrinePreset {
        id,
        name_zh: id,
        side_index,
        country_hint: "",
        style: AiTacticalStyle::InfantryArmorCombined,
        tempo: AiTechTempo::T2Mid,
        preferred_units: &[],
        weights: DEFAULT_TEST_WEIGHTS,
        attack_threshold: 6,
        ext,
    }
}

fn advance_sim_ticks(sim: &mut Simulation, rules: &RuleSet, ticks: usize) {
    for _ in 0..ticks {
        let grid = path_grid_snapshot(&sim.map.path_grid).map(|g| (*g).clone());
        let cmds = sim.take_due_commands();
        sim.advance_tick(&cmds, Some(rules), grid.as_ref(), None, 33);
    }
}

fn setup_offline_dynamic_houses(
    sim: &mut Simulation,
    rules: &RuleSet,
) -> (InternedId, InternedId, InternedId) {
    sim.set_debug_session_context(DebugSessionContext::Offline);
    sim.session.set_game_mode(ScenarioGameMode::Skirmish);
    sim.intern_rule_type_ids(rules);
    sim.resolve_type_handles(rules);
    let human = sim.interner.intern("Americans");
    let enemy = sim.interner.intern("Russians");
    let ally = sim.interner.intern("AllyAI_1");
    sim.houses
        .register(HouseState::new(ally, 0, Some(human), false, 50_000, 10));
    sim.session.set_current_house_for_test(Some(human));
    sim.houses.get_mut(&human).unwrap().set_is_human_for_test(true);
    let mut effects = FrameEffects::empty();
    sim.make_ally(human, ally, rules, None, &mut effects, false);
    sim.make_ally(ally, human, rules, None, &mut effects, false);
    sim.debug_tools.owner = Some(human);
    sim.debug_tools.modified = true;
    sim.debug_tools.helper_ai_houses.push(ally);
    (human, ally, enemy)
}

#[test]
fn per_house_preset_independence_and_bypass_campaign_tech_cap_promotes_tl11_12_without_human_leak()
{
    static BYPASS_VEH_Q: [AiRatioItem; 4] = [
        AiRatioItem {
            type_id: "SYNTH_EPIC_TANK",
            weight: 10,
        },
        AiRatioItem {
            type_id: "MTNK",
            weight: 10,
        },
        AiRatioItem {
            type_id: "TRUE_DISABLED",
            weight: 10,
        },
        AiRatioItem {
            type_id: "LOCKED_T3",
            weight: 10,
        },
    ];
    static BYPASS_EXT: AiPresetExt = AiPresetExt {
        bypass_campaign_tech_cap: true,
        vehicle_queue: &BYPASS_VEH_Q,
        ..AiPresetExt::EMPTY
    };
    static BYPASS_PRESET: AiDoctrinePreset =
        make_test_preset("test_general_bypass", 0, &BYPASS_EXT);
    static STANDARD_PRESET: AiDoctrinePreset =
        make_test_preset("test_standard_ally", 0, &AiPresetExt::EMPTY);

    let base_ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[VehicleTypes]\n0=AMCV\n1=MTNK\n2=SYNTH_EPIC_TANK\n3=UNLISTED_TL12\n4=TRUE_DISABLED\n5=LOCKED_T3\n\
[BuildingTypes]\n0=GACNST\n1=GAPOWR\n2=GAREFN\n3=GAWEAP\n4=AILOCK\n\
[AMCV]\nStrength=800\nSpeed=6\nDeploysInto=GACNST\nOwner=Americans,Russians\nTechLevel=10\nCost=3000\n\
[MTNK]\nStrength=400\nSpeed=6\nOwner=Americans\nTechLevel=3\nCost=700\nPrerequisite=GAWEAP\n\
[SYNTH_EPIC_TANK]\nStrength=1200\nSpeed=5\nOwner=Americans\nTechLevel=11\nCost=2500\nPrerequisite=GAWEAP\n\
[UNLISTED_TL12]\nStrength=1200\nSpeed=5\nOwner=Americans\nTechLevel=12\nCost=2500\nPrerequisite=GAWEAP\n\
[TRUE_DISABLED]\nStrength=500\nSpeed=5\nOwner=Americans\nTechLevel=-1\nCost=900\nPrerequisite=GAWEAP\n\
[LOCKED_T3]\nStrength=900\nSpeed=5\nOwner=Americans\nTechLevel=11\nCost=2000\nPrerequisite=GAWEAP,AILOCK\n\
[GACNST]\nConstructionYard=yes\nFactory=BuildingType\nStrength=1000\nTechLevel=10\nOwner=Americans,Russians\nCost=3000\n\
[GAPOWR]\nStrength=750\nTechLevel=1\nOwner=Americans\nCost=800\nPower=300\nPrerequisite=GACNST\n\
[GAREFN]\nStrength=1000\nTechLevel=2\nOwner=Americans\nCost=2000\nPower=-50\nPrerequisite=GACNST\n\
[GAWEAP]\nStrength=1200\nTechLevel=3\nOwner=Americans\nWeaponsFactory=yes\nFactory=UnitType\nCost=2000\nPower=-50\nPrerequisite=GAWEAP_NONE\n\
[AILOCK]\nStrength=100\nTechLevel=-1\n";
    let base_ini = base_ini.replace("GAWEAP_NONE", "GACNST");
    let manifest = BaseTechManifest::from_base_ini(&IniFile::from_str(&base_ini));
    let map_ini = format!("{base_ini}\n[MTNK]\nTechLevel=-1\n");
    let art = "[GACNST]\nFoundation=2x2\n[GAPOWR]\nFoundation=2x2\n[GAREFN]\nFoundation=2x2\n[GAWEAP]\nFoundation=3x3\n";
    let mut rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(&map_ini), &IniFile::from_str(art))
            .unwrap();
    rules.set_base_tech_manifest(manifest);

    let mut sim = rival_arena_with_size(&rules, 11, 64);
    let (human, ally_general, _enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    let ally_standard = sim.interner.intern("AllyAI_2");
    sim.houses
        .register(HouseState::new(ally_standard, 0, Some(human), false, 50_000, 10));
    let mut effects = FrameEffects::empty();
    sim.make_ally(human, ally_standard, &rules, None, &mut effects, false);
    sim.make_ally(ally_standard, human, &rules, None, &mut effects, false);
    sim.debug_tools.helper_ai_houses.push(ally_standard);

    // Verify per-house preset independence in `AiDoctrineState` AND `test_house_presets`.
    let idx1 = AiDoctrineState::house_index_of(&sim.houses, ally_general).unwrap();
    let idx2 = AiDoctrineState::house_index_of(&sim.houses, ally_standard).unwrap();
    sim.debug_tools
        .ai_doctrine
        .assign_house_doctrine(idx1, "allied_air_flying_armor", AiSpawnAllegiance::AllyHelper);
    sim.debug_tools
        .ai_doctrine
        .assign_house_doctrine(idx2, "allied_balanced", AiSpawnAllegiance::AllyHelper);
    assert_ne!(
        sim.debug_tools.ai_doctrine.doctrine_for_house(&sim.houses, ally_general).map(|p| p.id),
        sim.debug_tools.ai_doctrine.doctrine_for_house(&sim.houses, ally_standard).map(|p| p.id),
        "multiple dynamic AI houses on the same map must keep independent per-house presets"
    );

    sim.debug_tools
        .general_ai
        .test_house_presets
        .insert(ally_general, &BYPASS_PRESET);
    sim.debug_tools
        .general_ai
        .test_house_presets
        .insert(ally_standard, &STANDARD_PRESET);
    sim.session.set_game_mode(ScenarioGameMode::Campaign);
    sim.houses
        .get_mut(&human)
        .unwrap()
        .set_player_control_for_test(true);
    sim.houses
        .get_mut(&human)
        .unwrap()
        .set_tech_level_for_test(2);
    sim.tick_general_ai_runtime(human, 1, &rules);

    for (h_name, x0) in [("Americans", 8_u16), ("AllyAI_1", 22), ("AllyAI_2", 38)] {
        sim.spawn_object("GACNST", h_name, x0, 14, 0, &rules).unwrap();
        sim.spawn_object("GAPOWR", h_name, x0 + 3, 14, 0, &rules).unwrap();
        sim.spawn_object("GAWEAP", h_name, x0, 18, 0, &rules).unwrap();
    }

    let can_build_id = |sim: &Simulation, who: InternedId, type_id: &str| {
        crate::sim::commander_bridge::player_can_build(
            &sim.substrate.entities,
            &sim.interner,
            sim.trainer_effective_type_tech_levels(who),
            &sim.production,
            &sim.session,
            &sim.debug_tools,
            &sim.houses,
            &sim.trigger_runtime,
            &sim.ext_modules,
            &rules,
            who,
            rules.object(type_id).unwrap(),
        )
    };

    assert!(
        can_build_id(&sim, ally_general, "SYNTH_EPIC_TANK"),
        "bypass_campaign_tech_cap must promote whitelisted TL=11 SYNTH_EPIC_TANK to buildable TL=10"
    );
    assert!(can_build_id(&sim, ally_general, "MTNK"));
    assert!(
        !can_build_id(&sim, ally_general, "UNLISTED_TL12"),
        "non-whitelisted TL=12 type must NOT be promoted"
    );
    assert!(
        !can_build_id(&sim, ally_general, "TRUE_DISABLED"),
        "base TechLevel=-1 type must remain disabled"
    );
    assert!(
        !can_build_id(&sim, ally_general, "LOCKED_T3"),
        "AILOCK-gated type must remain blocked even when whitelisted"
    );
    assert!(
        !can_build_id(&sim, ally_standard, "SYNTH_EPIC_TANK")
            && can_build_id(&sim, ally_standard, "MTNK"),
        "sibling dynamic AI without bypass_campaign_tech_cap must keep TL=11 locked while restoring standard TL=3"
    );
    assert!(
        !can_build_id(&sim, human, "SYNTH_EPIC_TANK") && !can_build_id(&sim, human, "MTNK"),
        "human player campaign TechLevels must never be mutated by General AI unlocks"
    );
}

#[test]
fn burst1000_forces_20_unit_wave_push_excluding_chrono_staged_units_and_0_frame_tier_switch() {
    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[Warheads]\n0=AP\n\
[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Cannon\n\
[Cannon]\nAG=yes\n\
[90mm]\nDamage=50\nROF=30\nRange=5\nProjectile=Cannon\nWarhead=AP\n\
[VehicleTypes]\n0=MTNK\n\
[BuildingTypes]\n0=GACNST\n1=NACNST\n\
[MTNK]\nStrength=400\nCost=700\nSpeed=6\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nConstructionYard=yes\nStrength=1000\nCost=3000\n\
[NACNST]\nConstructionYard=yes\nStrength=1000\nCost=3000\n";
    let art = "[GACNST]\nFoundation=2x2\n[NACNST]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 19, 64);
    let (human, ally, _enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.spawn_object("GACNST", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    sim.spawn_object("NACNST", "Russians", 50, 50, 0, &rules).unwrap();

    let mut non_staged = Vec::new();
    for i in 0..19_u16 {
        let x = 12 + (i % 7);
        let y = 12 + (i / 7);
        let uid = sim.spawn_object("MTNK", "AllyAI_1", x, y, 0, &rules).unwrap();
        sim.park_unit_on_guard(uid, 1, &rules);
        non_staged.push(uid);
    }
    let staged_a = sim.spawn_object("MTNK", "AllyAI_1", 8, 14, 0, &rules).unwrap();
    let staged_b = sim.spawn_object("MTNK", "AllyAI_1", 9, 14, 0, &rules).unwrap();
    for sid in [staged_a, staged_b] {
        sim.park_unit_on_guard(sid, 1, &rules);
        sim.debug_tools.general_ai.chrono_staged_units.insert(sid);
        assert!(sim.is_chrono_staged_unit(sid));
    }

    // 19 non-staged + 2 Chrono-staged at Burst1000: below 20 non-staged threshold -> no forced push!
    sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
    sim.tick_general_ai_runtime(human, 5, &rules);
    assert!(
        non_staged
            .iter()
            .all(|&id| pending_or_current_mission(sim.entities().get(id).unwrap()) == Some(MissionType::Guard)),
        "19 non-staged units must not trigger the 20-unit Burst1000 wave push prematurely"
    );

    // Spawn 20th non-staged tank while at Normal1x (still Guard), then switch to Burst1000 -> 0-frame push!
    sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
    let u20 = sim.spawn_object("MTNK", "AllyAI_1", 18, 15, 0, &rules).unwrap();
    sim.park_unit_on_guard(u20, 6, &rules);
    non_staged.push(u20);
    sim.tick_general_ai_runtime(human, 6, &rules);
    assert_eq!(
        pending_or_current_mission(sim.entities().get(u20).unwrap()),
        Some(MissionType::Guard)
    );

    sim.trainer_update_ai_doctrine(|d| d.prod_speed = AiProdSpeed::Burst1000)
        .unwrap();
    sim.tick_general_ai_runtime(human, 7, &rules);
    assert!(
        non_staged.iter().all(|&id| {
            let e = sim.entities().get(id).unwrap();
            matches!(
                pending_or_current_mission(e),
                Some(MissionType::Move | MissionType::AttackMove | MissionType::Attack)
            ) && e.navigation.nav_com().is_some()
        }),
        "all 20 non-staged combat units must immediately push on the very frame Burst1000 reaches >= 20"
    );
    for sid in [staged_a, staged_b] {
        assert_eq!(
            pending_or_current_mission(sim.entities().get(sid).unwrap()),
            Some(MissionType::Guard),
            "Chrono-staged ambush units must never be yanked out of their 3x3 staging box"
        );
        let _ = ally;
    }
}

#[test]
fn overcapacity_open_topped_payloads_board_8_in_4_slot_and_2_in_1_slot_and_all_riders_fire() {
    static PAYLOADS: [AiTransportPayload; 2] = [
        AiTransportPayload {
            transport_type: "BFRT",
            passengers: &[("E1", 4), ("GGGI", 4)],
            overcapacity: true,
            ..AiTransportPayload::EMPTY
        },
        AiTransportPayload {
            transport_type: "TEST_HVY_TANK",
            passengers: &[("E1", 2)],
            overcapacity: true,
            ..AiTransportPayload::EMPTY
        },
    ];
    static EXT: AiPresetExt = AiPresetExt {
        transport_payloads: &PAYLOADS,
        ..AiPresetExt::EMPTY
    };
    static PRESET: AiDoctrinePreset = make_test_preset("test_payloads", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\nOpenToppedDamageMultiplier=1.0\n\
[Guard]\nRate=.016\n\
[Attack]\nRate=.016\n\
[Warheads]\n0=SA\n\
[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Invisible\n\
[Invisible]\nInviso=yes\nAG=yes\n\
[RiderGun]\nDamage=25\nROF=100\nRange=7\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[InfantryTypes]\n0=E1\n1=GGGI\n\
[VehicleTypes]\n0=BFRT\n1=TEST_HVY_TANK\n\
[BuildingTypes]\n0=NACNST\n\
[E1]\nStrength=125\nCost=200\nSpeed=4\nSight=9\nSize=1\nPrimary=RiderGun\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[GGGI]\nStrength=150\nCost=400\nSpeed=4\nSight=9\nSize=1\nPrimary=RiderGun\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[BFRT]\nStrength=900\nCost=2000\nSpeed=4\nSight=9\nPassengers=4\nSizeLimit=1\nOpenTopped=yes\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[TEST_HVY_TANK]\nStrength=700\nCost=1500\nSpeed=5\nPassengers=1\nSizeLimit=1\nOpenTopped=yes\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[NACNST]\nStrength=2000\nCost=2500\nArmor=wood\n";
    let art = "[NACNST]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 23, 48);
    let (human, ally, _enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.debug_tools
        .general_ai
        .test_house_presets
        .insert(ally, &PRESET);

    let bfrt = sim.spawn_object("BFRT", "AllyAI_1", 16, 16, 0, &rules).unwrap();
    let tank = sim
        .spawn_object("TEST_HVY_TANK", "AllyAI_1", 34, 34, 0, &rules)
        .unwrap();
    let target_bldg = sim.spawn_object("NACNST", "Russians", 19, 16, 0, &rules).unwrap();

    sim.tick_general_ai_runtime(human, 1, &rules);

    let bfrt_e = sim.entities().get(bfrt).unwrap();
    assert_eq!(
        bfrt_e.passenger_role().passenger_count(),
        8,
        "overcapacity=true must load all 8 riders into a 4-slot OpenTopped=yes BFRT"
    );
    assert_eq!(
        sim.entities().get(tank).unwrap().passenger_role().passenger_count(),
        2,
        "overcapacity=true must load 2 riders into a 1-slot OpenTopped=yes tank"
    );

    let rider_ids: Vec<u64> = bfrt_e
        .passenger_role()
        .cargo()
        .unwrap()
        .passengers()
        .to_vec();
    for &pid in &rider_ids {
        let p = sim.entities().get(pid).unwrap();
        assert!(p.lifecycle.in_limbo());
        assert!(
            p.passenger_role()
                .carrier_link()
                .is_some_and(|l| l.open_topped()),
            "every overcapacity rider in OpenTopped=yes must carry an open_topped carrier link"
        );
        assert!(
            p.seldom.in_logic_vector.is_member(),
            "every overcapacity rider in OpenTopped=yes must stay registered in LogicClass"
        );
    }
    assert_eq!(rider_ids.len(), 8);

    // Order BFRT to attack `target_bldg`: `SetTargetForPassengers` propagates `target_bldg`
    // to all 8 overcapacity riders, and all 8 fire simultaneously (`8 * 25 = 200` damage in 1 volley;
    // 4 riders could deal at most 100 damage with `ROF=100`)!
    let _ = sim.apply_megamission_command(
        bfrt,
        MissionType::Attack,
        Some(TargetKind::Entity(target_bldg)),
        None,
        MegaMissionTarget::Null,
        &rules,
        &mut FrameEffects::empty(),
    );
    assert!(
        rider_ids
            .iter()
            .all(|&pid| sim.entities().get(pid).unwrap().attack_target.target()
                == Some(TargetKind::Entity(target_bldg))),
        "SetTargetForPassengers must reach all 8 overcapacity OpenTopped riders"
    );
    advance_sim_ticks(&mut sim, &rules, 12);
    let remaining_hp = sim.entities().get(target_bldg).unwrap().health.current();
    let dealt = 2000 - remaining_hp;
    assert!(
        dealt >= 200,
        "all 8 overcapacity OpenTopped riders must fire out of BFRT (expected >= 200 damage in first volley, dealt {dealt})"
    );
}

#[test]
fn airdrop_reinforcements_scale_interval_and_cap_across_tiers_fly_unload_and_recycle() {
    assert_eq!(airdrop_tier_schedule(1800, AiProdSpeed::Normal1x), (1800, 2));
    assert_eq!(airdrop_tier_schedule(1800, AiProdSpeed::Fast2x), (900, 4));
    assert_eq!(airdrop_tier_schedule(1800, AiProdSpeed::Ultra4x), (450, 6));
    assert_eq!(airdrop_tier_schedule(1800, AiProdSpeed::Burst1000), (180, 8));

    static AIRDROP_PAX: [(&str, u8); 1] = [("E1", 3)];
    static AIRDROP_ANCHORS: [&str; 1] = ["GAAIRC"];
    static AIRDROPS: [AiAirdropReinforcement; 1] = [AiAirdropReinforcement {
        anchor_buildings: &AIRDROP_ANCHORS,
        transport_type: "TEST_AIRDROP",
        passengers: &AIRDROP_PAX,
        base_interval_frames: 1800,
    }];
    static EXT: AiPresetExt = AiPresetExt {
        airdrop_reinforcements: &AIRDROPS,
        ..AiPresetExt::EMPTY
    };
    static PRESET: AiDoctrinePreset = make_test_preset("test_airdrop", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[Warheads]\n0=SA\n\
[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Invisible\n\
[Invisible]\nInviso=yes\nAG=yes\n\
[Rifle]\nDamage=15\nROF=20\nRange=5\nProjectile=Invisible\nWarhead=SA\n\
[InfantryTypes]\n0=E1\n\
[AircraftTypes]\n0=TEST_AIRDROP\n\
[BuildingTypes]\n0=GAAIRC\n1=NACNST\n\
[E1]\nStrength=125\nCost=100\nSpeed=5\nPrimary=Rifle\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[TEST_AIRDROP]\nStrength=400\nCost=800\nSpeed=14\nPassengers=3\nLandable=yes\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
[GAAIRC]\nStrength=800\nCost=1000\nFactory=AircraftType\n\
[NACNST]\nStrength=1200\nCost=2500\n";
    let art = "[GAAIRC]\nFoundation=2x2\n[NACNST]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 31, 48);
    let (human, ally, _enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.debug_tools
        .general_ai
        .test_house_presets
        .insert(ally, &PRESET);
    sim.spawn_object("GAAIRC", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    let enemy_bldg = sim.spawn_object("NACNST", "Russians", 28, 10, 0, &rules).unwrap();

    // Normal1x spawns flight #1 at frame 10; does NOT spawn flight #2 at frame 200 (< 1800),
    // UNTIL we switch `prod_speed` to `Burst1000` (interval 180f) -> 0-frame spawn on frame 200!
    sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
    sim.tick_general_ai_runtime(human, 10, &rules);
    assert_eq!(sim.debug_tools.general_ai.active_airdrops.len(), 1);
    let first_tid = *sim.debug_tools.general_ai.active_airdrops.keys().next().unwrap();
    assert_eq!(
        sim.entities().get(first_tid).unwrap().passenger_role().passenger_count(),
        3
    );

    sim.tick_general_ai_runtime(human, 200, &rules);
    assert_eq!(sim.debug_tools.general_ai.active_airdrops.len(), 1);

    sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;
    sim.tick_general_ai_runtime(human, 200, &rules);
    assert_eq!(
        sim.debug_tools.general_ai.active_airdrops.len(),
        2,
        "switching to Burst1000 (180f interval) must launch due airdrop with 0-frame delay"
    );

    // Move `first_tid` onto its frontline drop cell, run `tick_general_ai_runtime` to unload
    // troops onto passable ground + engage enemy, then verify unarmed empty transport recycles!
    let drop_cell = sim.debug_tools.general_ai.active_airdrops[&first_tid].drop_cell;
    let anchor_cell = sim.debug_tools.general_ai.active_airdrops[&first_tid].anchor_cell;
    {
        let coord = crate::sim::components::DriveCoord::cell(drop_cell.0, drop_cell.1, 0);
        crate::sim::movement::ground_pose::foot_set_location(
            &mut sim.substrate.entities,
            first_tid,
            coord,
            &rules,
            &sim.interner,
        );
    }
    sim.tick_general_ai_runtime(human, 205, &rules);
    assert_eq!(
        sim.entities().get(first_tid).unwrap().passenger_role().passenger_count(),
        0,
        "airdrop transport at drop cell must unload all passengers"
    );
    let ground_troops: Vec<u64> = sim
        .entities()
        .values()
        .filter(|e| {
            e.owner() == ally
                && e.category() == EntityCategory::Infantry
                && e.lifecycle.object_alive()
                && !e.lifecycle.in_limbo()
        })
        .map(|e| e.stable_id())
        .collect();
    assert_eq!(ground_troops.len(), 3, "all 3 infantry must be placed on ground out of limbo");
    assert!(
        ground_troops.iter().all(|&id| {
            let e = sim.entities().get(id).unwrap();
            e.attack_target.target() == Some(TargetKind::Entity(enemy_bldg))
                || matches!(
                    pending_or_current_mission(e),
                    Some(MissionType::Attack | MissionType::AttackMove)
                )
        }),
        "airdropped infantry must immediately receive frontline combat orders"
    );

    // Return empty unarmed transport over `anchor_cell` -> recycled cleanly!
    {
        let coord = crate::sim::components::DriveCoord::cell(anchor_cell.0, anchor_cell.1, 0);
        crate::sim::movement::ground_pose::foot_set_location(
            &mut sim.substrate.entities,
            first_tid,
            coord,
            &rules,
            &sim.interner,
        );
    }
    sim.tick_general_ai_runtime(human, 210, &rules);
    assert!(
        !sim.debug_tools.general_ai.active_airdrops.contains_key(&first_tid)
            && sim.entities().get(first_tid).is_none_or(|e| !e.lifecycle.object_alive()),
        "empty unarmed airdrop transport must recycle cleanly upon returning to airbase"
    );
}

#[test]
fn land_two_stage_chronosphere_chronowarp_ambush_and_narrow_map_fallback_work() {
    static PAYLOADS: [AiTransportPayload; 1] = [AiTransportPayload {
        transport_type: "BFRT",
        passengers: &[("E1", 8)],
        overcapacity: true,
        ..AiTransportPayload::EMPTY
    }];
    static ANCHORS: [&str; 1] = ["GAWEAP"];
    static COMP: [(&str, u8); 2] = [("BFRT", 2), ("MTNK", 2)];
    static SPAWNS: [AiPeriodicSpawn; 1] = [AiPeriodicSpawn {
        anchor_buildings: &ANCHORS,
        composition: &COMP,
        interval_frames: 300,
        maintain_count: true,
        chrono_strike: true,
        is_naval_staging: false,
        ..AiPeriodicSpawn::EMPTY
    }];
    static EXT: AiPresetExt = AiPresetExt {
        transport_payloads: &PAYLOADS,
        building_periodic_spawns: &SPAWNS,
        ..AiPresetExt::EMPTY
    };
    static PRESET: AiDoctrinePreset = make_test_preset("test_land_chrono", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\nChronoDelay=60\n\
[SuperWeaponTypes]\n0=Dummy0\n1=Dummy1\n2=Dummy2\n3=ChronoSphereSpecial\n4=ChronoWarpSpecial\n\
[Dummy0]\nType=NoEffect\n[Dummy1]\nType=NoEffect\n[Dummy2]\nType=NoEffect\n\
[ChronoSphereSpecial]\nType=ChronoSphere\nRechargeTime=5\nAction=ChronoSphere\nPreClick=yes\n\
[ChronoWarpSpecial]\nType=ChronoWarp\nAction=ChronoWarp\nPostClick=yes\nPreDependent=ChronoSphere\n\
[Warheads]\n0=AP\n\
[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Cannon\n\
[Cannon]\nAG=yes\n\
[90mm]\nDamage=50\nROF=30\nRange=6\nProjectile=Cannon\nWarhead=AP\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=BFRT\n1=MTNK\n\
[BuildingTypes]\n0=GAWEAP\n1=NACNST\n2=GAPILL\n\
[E1]\nStrength=125\nCost=100\nSpeed=4\nPrimary=90mm\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[BFRT]\nStrength=900\nCost=2000\nSpeed=4\nPassengers=4\nSizeLimit=1\nOpenTopped=yes\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nStrength=400\nCost=700\nSpeed=6\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GAWEAP]\nStrength=1200\nCost=2000\nWeaponsFactory=yes\nFactory=UnitType\n\
[NACNST]\nStrength=1500\nCost=2500\n\
[GAPILL]\nStrength=400\nCost=500\nIsBaseDefense=yes\n";
    let art = "[GAWEAP]\nFoundation=2x2\n[NACNST]\nFoundation=2x2\n[GAPILL]\nFoundation=1x1\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();

    // --- Part A: True two-stage `ChronoSphere -> ChronoWarp` ambush ---
    let mut sim = rival_arena_with_size(&rules, 41, 64);
    let (human, ally, _enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.debug_tools
        .general_ai
        .test_house_presets
        .insert(ally, &PRESET);
    sim.spawn_object("GAWEAP", "Americans", 2, 2, 0, &rules).unwrap();
    sim.spawn_object("GAWEAP", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    sim.spawn_object("NACNST", "Russians", 46, 46, 0, &rules).unwrap();

    let sphere_id = charge_super_for_test(&mut sim, ally, "ChronoSphereSpecial");
    let warp_id = charge_super_for_test(&mut sim, ally, "ChronoWarpSpecial");
    crate::sim::superweapon::reset_super(
        &sim.interner,
        &sim.session,
        &mut sim.substrate,
        &mut sim.sound_events,
        &mut sim.super_weapons,
        &rules,
        ally,
        "ChronoSphereSpecial",
    );

    // Tick while Chronosphere is charging: 4 vehicles (2 BFRT + 2 MTNK) assemble in 3x3 box!
    sim.tick_general_ai_runtime(human, 10, &rules);
    let staged: Vec<u64> = sim
        .debug_tools
        .general_ai
        .chrono_staged_units
        .iter()
        .copied()
        .collect();
    assert_eq!(staged.len(), 4, "must stage 2 BFRT + 2 MTNK in 3x3 box while SW charges");
    let bfrt_riders: usize = staged
        .iter()
        .filter(|&&id| {
            sim.interner
                .resolve(sim.entities().get(id).unwrap().type_ref())
                == "BFRT"
        })
        .map(|&id| sim.entities().get(id).unwrap().passenger_role().passenger_count() as usize)
        .sum();
    assert_eq!(
        bfrt_riders, 16,
        "both Chrono-staged BFRTs must automatically receive 8 overcapacity OpenTopped riders each"
    );

    // Ready `ChronoSphereSpecial` and tick -> fires two-stage `ChronoSphere -> ChronoWarp`!
    let _ = charge_super_for_test(&mut sim, ally, "ChronoSphereSpecial");
    sim.tick_general_ai_runtime(human, 20, &rules);

    assert!(
        !sim.super_weapons.get(&ally).unwrap().get(&sphere_id).unwrap().is_ready(),
        "ChronoSphereSpecial must discharge when launching 2-stage Chrono ambush"
    );
    assert!(
        sim.debug_tools.general_ai.chrono_staged_units.is_empty(),
        "all warped units must immediately leave chrono_staged_units on launch"
    );
    let _ = warp_id;

    // Advance through Teleport shimmer -> units land near (46, 46) and attack!
    advance_sim_ticks(&mut sim, &rules, 85);
    sim.tick_general_ai_runtime(human, 95, &rules);
    for &uid in &staged {
        let e = sim.entities().get(uid).unwrap();
        let dist_to_enemy = (i32::from(e.position.rx()) - 46)
            .abs()
            .max((i32::from(e.position.ry()) - 46).abs());
        assert!(
            dist_to_enemy <= 16,
            "warped unit {uid} must arrive near enemy base (46,46), got {:?}",
            (e.position.rx(), e.position.ry())
        );
        assert!(
            matches!(
                pending_or_current_mission(e),
                Some(MissionType::Attack | MissionType::AttackMove | MissionType::Move)
            ),
            "warped unit {uid} must receive frontline engagement order after landing"
        );
    }

    // --- Part B: Narrow-map fallback (no 3x3 destination fits, single passable cells open) ---
    let mut fsim = rival_arena_with_size(&rules, 43, 64);
    let (fhuman, fally, _fenemy) = setup_offline_dynamic_houses(&mut fsim, &rules);
    fsim.debug_tools
        .general_ai
        .test_house_presets
        .insert(fally, &PRESET);
    fsim.spawn_object("GAWEAP", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    fsim.spawn_object("NACNST", "Russians", 42, 42, 0, &rules).unwrap();
    // Place a checkerboard of 1x1 `GAPILL` pillars every 2 cells around (42, 42) so NO `3x3`
    // empty destination box exists within `r=3..=16`, while odd cells remain passable!
    for py in (22_i32..=60).step_by(2) {
        for px in (22_i32..=60).step_by(2) {
            if (42..=43).contains(&px) && (42..=43).contains(&py) {
                continue;
            }
            let _ =
                fsim.spawn_object("GAPILL", "Americans", px as u16, py as u16, 0, &rules);
        }
    }
    let fsphere = charge_super_for_test(&mut fsim, fally, "ChronoSphereSpecial");
    let _fwarp = charge_super_for_test(&mut fsim, fally, "ChronoWarpSpecial");
    crate::sim::superweapon::reset_super(
        &fsim.interner,
        &fsim.session,
        &mut fsim.substrate,
        &mut fsim.sound_events,
        &mut fsim.super_weapons,
        &rules,
        fally,
        "ChronoSphereSpecial",
    );
    fsim.tick_general_ai_runtime(fhuman, 10, &rules);
    let fstaged: Vec<u64> = fsim
        .debug_tools
        .general_ai
        .chrono_staged_units
        .iter()
        .copied()
        .collect();
    assert_eq!(fstaged.len(), 4);
    assert!(
        fsim.find_chrono_destination_3x3(fally, (13, 10), false, &rules)
            .is_none(),
        "checkerboard pillars must block strict 3x3 ChronoWarp destination"
    );

    let _ = charge_super_for_test(&mut fsim, fally, "ChronoSphereSpecial");
    fsim.tick_general_ai_runtime(fhuman, 20, &rules);
    assert!(
        !fsim.super_weapons.get(&fally).unwrap().get(&fsphere).unwrap().is_ready(),
        "narrow-map fallback must still consume the ChronoSphere charge cleanly"
    );
    assert!(fsim.debug_tools.general_ai.chrono_staged_units.is_empty());
    for &uid in &fstaged {
        let e = fsim.entities().get(uid).unwrap();
        let d = (i32::from(e.position.rx()) - 42)
            .abs()
            .max((i32::from(e.position.ry()) - 42).abs());
        assert!(
            d <= 16,
            "narrow-map fallback must relocate staged unit {uid} near enemy objective, got {:?}",
            (e.position.rx(), e.position.ry())
        );
    }
}

#[test]
fn naval_chronosphere_chronowarp_stages_in_3x3_pure_water_and_skips_pure_land_map() {
    static NAVAL_ANCHORS: [&str; 1] = ["GAYARD"];
    static NAVAL_COMP: [(&str, u8); 1] = [("DEST", 4)];
    static NAVAL_SPAWNS: [AiPeriodicSpawn; 1] = [AiPeriodicSpawn {
        anchor_buildings: &NAVAL_ANCHORS,
        composition: &NAVAL_COMP,
        interval_frames: 300,
        maintain_count: true,
        chrono_strike: true,
        is_naval_staging: true,
        ..AiPeriodicSpawn::EMPTY
    }];
    static EXT: AiPresetExt = AiPresetExt {
        building_periodic_spawns: &NAVAL_SPAWNS,
        ..AiPresetExt::EMPTY
    };
    static PRESET: AiDoctrinePreset = make_test_preset("test_naval_chrono", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\nChronoDelay=60\n\
[Water]\nFloat=100%\nTrack=0%\nFoot=0%\nBuildable=no\n\
[SuperWeaponTypes]\n0=Dummy0\n1=Dummy1\n2=Dummy2\n3=ChronoSphereSpecial\n4=ChronoWarpSpecial\n\
[Dummy0]\nType=NoEffect\n[Dummy1]\nType=NoEffect\n[Dummy2]\nType=NoEffect\n\
[ChronoSphereSpecial]\nType=ChronoSphere\nRechargeTime=5\nAction=ChronoSphere\nPreClick=yes\n\
[ChronoWarpSpecial]\nType=ChronoWarp\nAction=ChronoWarp\nPostClick=yes\nPreDependent=ChronoSphere\n\
[Warheads]\n0=AP\n\
[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Cannon\n\
[Cannon]\nAG=yes\n\
[155mm]\nDamage=60\nROF=40\nRange=8\nProjectile=Cannon\nWarhead=AP\n\
[VehicleTypes]\n0=DEST\n\
[BuildingTypes]\n0=GAYARD\n1=GACNST\n2=NACNST\n\
[DEST]\nStrength=600\nCost=1000\nSpeed=6\nNaval=yes\nSpeedType=Float\nMovementZone=Water\nPrimary=155mm\nLocomotor={2BEA74E1-7CCA-11d3-BEAA-00104B62A16C}\n\
[GAYARD]\nStrength=1500\nCost=1000\nNaval=yes\nWaterBound=yes\nFactory=UnitType\nWeaponsFactory=yes\n\
[GACNST]\nConstructionYard=yes\nStrength=1000\nCost=3000\n\
[NACNST]\nConstructionYard=yes\nStrength=1000\nCost=3000\n";
    let art = "[GAYARD]\nFoundation=2x2\n[GACNST]\nFoundation=2x2\n[NACNST]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();

    // 1) Pure-land map: silently skips `is_naval_staging == true` without spawning ships or wasting SW!
    let mut land_sim = rival_arena_with_size(&rules, 51, 64);
    let (lhuman, lally, _) = setup_offline_dynamic_houses(&mut land_sim, &rules);
    land_sim
        .debug_tools
        .general_ai
        .test_house_presets
        .insert(lally, &PRESET);
    land_sim.spawn_object("GAYARD", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    land_sim.spawn_object("NACNST", "Russians", 45, 45, 0, &rules).unwrap();
    let lsphere = charge_super_for_test(&mut land_sim, lally, "ChronoSphereSpecial");
    let _lwarp = charge_super_for_test(&mut land_sim, lally, "ChronoWarpSpecial");
    land_sim.tick_general_ai_runtime(lhuman, 10, &rules);
    assert!(
        land_sim.debug_tools.general_ai.chrono_staged_units.is_empty()
            && land_sim.super_weapons.get(&lally).unwrap().get(&lsphere).unwrap().is_ready(),
        "naval Chrono staging must silently skip pure-land maps without wasting Chronosphere"
    );

    // 2) Pure-water naval arena: stages 4 `DEST` warships in a 3x3 pure-water box and warps
    // them to a 3x3 pure-water destination beside the enemy fleet!
    let mut sea_sim = rival_water_arena(&rules, 53, 64);
    let (shuman, sally, _) = setup_offline_dynamic_houses(&mut sea_sim, &rules);
    sea_sim
        .debug_tools
        .general_ai
        .test_house_presets
        .insert(sally, &PRESET);
    sea_sim.spawn_object("GAYARD", "Americans", 2, 2, 0, &rules).unwrap();
    sea_sim.spawn_object("GAYARD", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    sea_sim.spawn_object("GAYARD", "Russians", 52, 52, 0, &rules).unwrap();
    sea_sim.spawn_object("DEST", "Russians", 46, 46, 0, &rules).unwrap();
    let ssphere = charge_super_for_test(&mut sea_sim, sally, "ChronoSphereSpecial");
    let _swarp = charge_super_for_test(&mut sea_sim, sally, "ChronoWarpSpecial");
    crate::sim::superweapon::reset_super(
        &sea_sim.interner,
        &sea_sim.session,
        &mut sea_sim.substrate,
        &mut sea_sim.sound_events,
        &mut sea_sim.super_weapons,
        &rules,
        sally,
        "ChronoSphereSpecial",
    );

    sea_sim.tick_general_ai_runtime(shuman, 10, &rules);
    let staged_ships: Vec<u64> = sea_sim
        .debug_tools
        .general_ai
        .chrono_staged_units
        .iter()
        .copied()
        .collect();
    assert_eq!(staged_ships.len(), 4, "must stage 4 DEST ships in 3x3 pure-water grid");
    for &sid in &staged_ships {
        let e = sea_sim.entities().get(sid).unwrap();
        assert!(sea_sim.cell_is_pure_water_passable(e.position.rx(), e.position.ry()));
    }

    let _ = charge_super_for_test(&mut sea_sim, sally, "ChronoSphereSpecial");
    sea_sim.tick_general_ai_runtime(shuman, 20, &rules);
    assert!(
        !sea_sim.super_weapons.get(&sally).unwrap().get(&ssphere).unwrap().is_ready()
            && sea_sim.debug_tools.general_ai.chrono_staged_units.is_empty(),
        "ready Chronosphere must fire 2-stage naval warp and unstage the fleet"
    );
    advance_sim_ticks(&mut sea_sim, &rules, 85);
    for &sid in &staged_ships {
        let e = sea_sim.entities().get(sid).unwrap();
        assert!(sea_sim.cell_is_pure_water_passable(e.position.rx(), e.position.ry()));
        let d = (i32::from(e.position.rx()) - 46)
            .abs()
            .max((i32::from(e.position.ry()) - 46).abs());
        assert!(
            d <= 16,
            "warped ship {sid} must land in 3x3 pure water near enemy fleet (46,46), got {:?}",
            (e.position.rx(), e.position.ry())
        );
    }
}

#[test]
fn all_seven_specialized_micro_scripts_execute_expected_tactical_behaviors() {
    static SHIELD_HUNTERS: [AiDeployShieldHunter; 1] = [AiDeployShieldHunter {
        attack_type: "SHIELD_SHIP_A",
        shield_type: "SHIELD_SHIP_B",
        engage_range_leptons: 2176, // 8.5 cells
        shield_hp_pct: 50,
    }];
    static EXT: AiPresetExt = AiPresetExt {
        abductor_auto_release_units: &["TEST_ABDUCTOR"],
        deploy_shield_hunters: &SHIELD_HUNTERS,
        high_threat_only_units: &["TEST_SNIPER_TANK"],
        building_hunter_units: &["TEST_SIEGE_BOT"],
        decapitation_units: &["TEST_DECAP_JET"],
        kamikaze_rush_units: &["DEMO_BOAT"],
        frontline_defense_anchor_types: &["GAPILL"],
        ..AiPresetExt::EMPTY
    };
    static PRESET: AiDoctrinePreset = make_test_preset("test_all_micro", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[Unload]\nRate=0.016\n\
[Guard]\nRate=0.05\n\
[SuperWeaponTypes]\n0=ChronoSphereSpecial\n\
[ChronoSphereSpecial]\nType=ChronoSphere\nRechargeTime=5\n\
[Warheads]\n0=AP\n1=TempWH\n\
[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[TempWH]\nTemporal=yes\nVerses=100%,100%,100%,100%,100%,100%,0%,0%,0%,100%,100%\n\
[Projectiles]\n0=Cannon\n\
[Cannon]\nAG=yes\n\
[90mm]\nDamage=50\nROF=30\nRange=12\nProjectile=Cannon\nWarhead=AP\n\
[EraseBeam]\nDamage=100\nROF=20\nRange=8.5\nProjectile=Cannon\nWarhead=TempWH\n\
[DemoCharge]\nDamage=800\nROF=60\nRange=1.5\nProjectile=Cannon\nWarhead=AP\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=MTNK\n1=TEST_ABDUCTOR\n2=SHIELD_SHIP_A\n3=SHIELD_SHIP_B\n4=TEST_SNIPER_TANK\n5=TEST_SIEGE_BOT\n6=TEST_DECAP_JET\n7=DEMO_BOAT\n8=TEST_HERO_TANK\n9=IMMUNE_TARGET\n\
[BuildingTypes]\n0=GAWEAP\n1=GAWEAT\n2=GATECH\n3=NACNST\n4=GAPILL\n\
[E1]\nStrength=100\nCost=100\nSpeed=4\nPrimary=90mm\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nStrength=400\nCost=700\nSpeed=6\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[TEST_HERO_TANK]\nStrength=900\nCost=1800\nSpeed=5\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[IMMUNE_TARGET]\nStrength=800\nCost=2000\nSpeed=4\nWarpable=no\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[TEST_ABDUCTOR]\nStrength=500\nCost=1200\nSpeed=8\nPassengers=2\nSizeLimit=6\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SHIELD_SHIP_A]\nStrength=600\nCost=1600\nSpeed=6\nAmmo=1\nReload=20\nIsSimpleDeployer=yes\nConvert.Deploy=SHIELD_SHIP_B\nPrimary=EraseBeam\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SHIELD_SHIP_B]\nStrength=600\nCost=1600\nSpeed=9\nAmmo=1\nReload=20\nIsSimpleDeployer=yes\nConvert.Deploy=SHIELD_SHIP_A\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[TEST_SNIPER_TANK]\nStrength=350\nCost=1400\nSpeed=6\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[TEST_SIEGE_BOT]\nStrength=450\nCost=1300\nSpeed=5\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[TEST_DECAP_JET]\nStrength=500\nCost=1700\nSpeed=8\nPrimary=90mm\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[DEMO_BOAT]\nStrength=400\nCost=1100\nSpeed=8\nDeployFire=yes\nPrimary=DemoCharge\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GAWEAP]\nStrength=1000\nCost=2000\nTechLevel=3\nFactory=UnitType\nWeaponsFactory=yes\n\
[GAWEAT]\nStrength=1000\nCost=5000\nTechLevel=10\nSuperWeapon=ChronoSphereSpecial\n\
[GATECH]\nStrength=800\nCost=2000\nTechLevel=9\n\
[NACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\nTechLevel=1\n\
[GAPILL]\nStrength=400\nCost=500\nIsBaseDefense=yes\n";
    let art = "\
[GAWEAP]\nFoundation=2x2\n[GAWEAT]\nFoundation=2x2\n[GATECH]\nFoundation=2x2\n\
[NACNST]\nFoundation=2x2\n[GAPILL]\nFoundation=1x1\n";
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();

    // --- 1) `abductor_auto_release_units` ---
    {
        let mut sim = rival_arena_with_size(&rules, 61, 64);
        let (human, ally, _enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
        sim.debug_tools.general_ai.test_house_presets.insert(ally, &PRESET);
        let abductor = sim
            .spawn_object("TEST_ABDUCTOR", "AllyAI_1", 16, 16, 0, &rules)
            .unwrap();
        let enemy_hq = sim.spawn_object("NACNST", "Russians", 24, 16, 0, &rules).unwrap();
        let mut effects = FrameEffects::empty();
        let victim_obj = rules.object("MTNK").unwrap();
        let enemy_id = sim.interner.intern("Russians");
        let victim = sim
            .construct_resolved_object_limbo_at_height(
                victim_obj,
                enemy_id,
                16,
                16,
                0,
                0,
                &rules,
                &mut effects,
            )
            .unwrap();
        assert!(sim.ares_abduct_into_hold(
            victim,
            abductor,
            1.0,
            false,
            false,
            UninitContext::new(&rules).with_effects(&mut effects),
        ));
        sim.apply_call_follow_ups(&rules, &mut effects);
        assert_eq!(sim.entities().get(abductor).unwrap().passenger_role().passenger_count(), 1);

        sim.tick_general_ai_runtime(human, 10, &rules);
        assert_eq!(
            sim.entities().get(abductor).unwrap().passenger_role().passenger_count(),
            0,
            "abductor must immediately auto-release captured passenger"
        );
        let ve = sim.entities().get(victim).unwrap();
        assert!(!ve.lifecycle.in_limbo());
        assert_eq!(ve.owner(), ally, "released passenger must belong to AI house");
        assert_eq!(ve.attack_target.target(), Some(TargetKind::Entity(enemy_hq)));
    }

    // --- 2) `deploy_shield_hunters` (damaged + out-of-ammo entry, immediate revert on recovery/timeout) ---
    {
        let mut sim = rival_arena_with_size(&rules, 63, 64);
        let (human, ally, _) = setup_offline_dynamic_houses(&mut sim, &rules);
        sim.debug_tools.general_ai.test_house_presets.insert(ally, &PRESET);
        sim.spawn_object("GAWEAP", "AllyAI_1", 8, 8, 0, &rules).unwrap();
        let hunter = sim
            .spawn_object("SHIELD_SHIP_A", "AllyAI_1", 20, 20, 0, &rules)
            .unwrap();
        let _immune = sim
            .spawn_object("IMMUNE_TARGET", "Russians", 23, 20, 0, &rules)
            .unwrap();
        let valid_near = sim
            .spawn_object("TEST_HERO_TANK", "Russians", 25, 20, 0, &rules)
            .unwrap();

        // 2a) Full HP + loaded: stays in attack form and targets non-immune high-value enemy.
        sim.tick_general_ai_runtime(human, 10, &rules);
        assert_eq!(sim.interner.resolve(sim.entities().get(hunter).unwrap().type_ref()), "SHIELD_SHIP_A");
        assert_eq!(
            sim.entities().get(hunter).unwrap().attack_target.target(),
            Some(TargetKind::Entity(valid_near))
        );
        // 2b) Damaged while still loaded -> must NOT deploy into shield form!
        sim.substrate.entities.get_mut(hunter).unwrap().health.set(500);
        sim.tick_general_ai_runtime(human, 11, &rules);
        assert_ne!(pending_or_current_mission(sim.entities().get(hunter).unwrap()), Some(MissionType::Unload));
        // 2c) Ammo exhausted while recently damaged -> deploys into shield form!
        sim.substrate.entities.get_mut(hunter).unwrap().ammo_mut().unwrap().decrease_by(1);
        sim.tick_general_ai_runtime(human, 12, &rules);
        assert_eq!(pending_or_current_mission(sim.entities().get(hunter).unwrap()), Some(MissionType::Unload));
        let _ = sim.unit_simple_mission_unload(hunter, &rules, &mut FrameEffects::empty());
        assert_eq!(sim.interner.resolve(sim.entities().get(hunter).unwrap().type_ref()), "SHIELD_SHIP_B");
        // 2d) Ammo restored in shield form (even if HP dropped from self-drain) -> immediately reverts!
        {
            let e = sim.substrate.entities.get_mut(hunter).unwrap();
            e.health.set(420);
            e.ammo_mut().unwrap().add_for_test(1);
        }
        sim.tick_general_ai_runtime(human, 13, &rules);
        assert_eq!(pending_or_current_mission(sim.entities().get(hunter).unwrap()), Some(MissionType::Unload));
        let _ = sim.unit_simple_mission_unload(hunter, &rules, &mut FrameEffects::empty());
        assert_eq!(sim.interner.resolve(sim.entities().get(hunter).unwrap().type_ref()), "SHIELD_SHIP_A");
        // 2e) Shield HP drain must NOT re-trigger shield even if ammo empties without a fresh hit!
        sim.tick_general_ai_runtime(human, 35, &rules);
        sim.substrate.entities.get_mut(hunter).unwrap().ammo_mut().unwrap().decrease_by(1);
        sim.tick_general_ai_runtime(human, 36, &rules);
        assert_ne!(pending_or_current_mission(sim.entities().get(hunter).unwrap()), Some(MissionType::Unload));
        // 2f) Fresh hit while empty -> enters shield; max shield window forces revert even if still empty!
        sim.substrate.entities.get_mut(hunter).unwrap().health.set(380);
        sim.tick_general_ai_runtime(human, 40, &rules);
        let _ = sim.unit_simple_mission_unload(hunter, &rules, &mut FrameEffects::empty());
        assert_eq!(sim.interner.resolve(sim.entities().get(hunter).unwrap().type_ref()), "SHIELD_SHIP_B");
        sim.tick_general_ai_runtime(human, 90, &rules);
        assert_eq!(pending_or_current_mission(sim.entities().get(hunter).unwrap()), Some(MissionType::Unload));
        let _ = sim.unit_simple_mission_unload(hunter, &rules, &mut FrameEffects::empty());
        assert_eq!(sim.interner.resolve(sim.entities().get(hunter).unwrap().type_ref()), "SHIELD_SHIP_A");
    }

    // --- 3..7) `high_threat_only`, `building_hunter`, `decapitation`, `kamikaze_rush`, `frontline_defense_anchor` ---
    {
        let mut sim = rival_arena_with_size(&rules, 67, 64);
        let (human, ally, _) = setup_offline_dynamic_houses(&mut sim, &rules);
        sim.debug_tools.general_ai.test_house_presets.insert(ally, &PRESET);

        // Friendly base + rear & forward `GAPILL` pushing defense towers + War Factory:
        let wf = sim.spawn_object("GAWEAP", "AllyAI_1", 10, 20, 0, &rules).unwrap();
        let _rear_tower = sim.spawn_object("GAPILL", "AllyAI_1", 14, 20, 0, &rules).unwrap();
        let _fwd_tower = sim.spawn_object("GAPILL", "AllyAI_1", 28, 20, 0, &rules).unwrap();
        let escort_tank = sim.spawn_object("MTNK", "AllyAI_1", 12, 22, 0, &rules).unwrap();
        sim.park_unit_on_guard(escort_tank, 1, &rules);

        // Specialized AI attackers:
        let sniper = sim
            .spawn_object("TEST_SNIPER_TANK", "AllyAI_1", 32, 36, 0, &rules)
            .unwrap();
        let siege = sim
            .spawn_object("TEST_SIEGE_BOT", "AllyAI_1", 32, 40, 0, &rules)
            .unwrap();
        let decap = sim
            .spawn_object("TEST_DECAP_JET", "AllyAI_1", 40, 20, 0, &rules)
            .unwrap();
        let demo_far = sim
            .spawn_object("DEMO_BOAT", "AllyAI_1", 34, 48, 0, &rules)
            .unwrap();
        let demo_close = sim
            .spawn_object("DEMO_BOAT", "AllyAI_1", 45, 48, 0, &rules)
            .unwrap();

        // Enemy targets:
        let _cheap_inf = sim.spawn_object("E1", "Russians", 34, 36, 0, &rules).unwrap();
        let hero_tank = sim
            .spawn_object("TEST_HERO_TANK", "Russians", 38, 36, 0, &rules)
            .unwrap();
        let enemy_pill = sim.spawn_object("GAPILL", "Russians", 39, 40, 0, &rules).unwrap();
        let _e_wf = sim.spawn_object("GAWEAP", "Russians", 43, 18, 0, &rules).unwrap();
        let _e_sw = sim.spawn_object("GAWEAT", "Russians", 43, 21, 0, &rules).unwrap();
        let _e_tech = sim.spawn_object("GATECH", "Russians", 45, 18, 0, &rules).unwrap();
        let e_cy = sim.spawn_object("NACNST", "Russians", 46, 20, 0, &rules).unwrap();
        let _cluster_hq = sim
            .spawn_object("TEST_HERO_TANK", "Russians", 46, 48, 0, &rules)
            .unwrap();

        assert_eq!(
            sim.dynamic_ai_forward_defense_anchor(ally, &rules),
            Some((28, 20)),
            "must select forward-most GAPILL closest to enemy base"
        );
        sim.assign_dynamic_ai_outer_rally_points(human, &rules);
        let wf_rally = sim.entities().get(wf).unwrap().rally_cell().unwrap();
        assert!(
            (i32::from(wf_rally.0) - 28).abs() <= 7 && (i32::from(wf_rally.1) - 20).abs() <= 7,
            "War Factory rally must advance alongside forward-most defense tower (28,20), got {wf_rally:?}"
        );

        if let Some(dormant) = sim
            .team_script_vm
            .as_any_mut()
            .downcast_mut::<crate::sim::teams::DormantTeams>()
        {
            dormant.attach_member_for_test(sniper, 76);
        }
        assert_eq!(
            sim.team_script_vm.team_of(sniper),
            Some(76),
            "sniper must start attached to AI group 76 before high-threat engagement"
        );

        sim.tick_general_ai_runtime(human, 10, &rules);

        assert_eq!(
            sim.entities().get(sniper).unwrap().attack_target.target(),
            Some(TargetKind::Entity(hero_tank)),
            "high_threat_only_units must prioritize high-cost hero tank over closer cheap E1"
        );
        assert_eq!(
            sim.team_script_vm.team_of(sniper),
            None,
            "high_threat_only_units must detach from AI group when locking onto a high-threat target"
        );
        // When only low-threat enemies remain in range, high_threat_only_units must NOT detach
        // from its AI group or force-target a cheap grunt.
        let sniper_low_only = sim
            .spawn_object("TEST_SNIPER_TANK", "AllyAI_1", 10, 10, 0, &rules)
            .unwrap();
        let low_team = 77_u64;
        if let Some(dormant) = sim
            .team_script_vm
            .as_any_mut()
            .downcast_mut::<crate::sim::teams::DormantTeams>()
        {
            dormant.attach_member_for_test(sniper_low_only, low_team);
        }
        assert_eq!(
            sim.team_script_vm.team_of(sniper_low_only),
            Some(low_team),
            "sniper_low_only must start attached to its AI group"
        );
        let _cheap_only = sim
            .spawn_object("E1", "Russians", 14, 10, 0, &rules)
            .unwrap();
        let mut effects_clear = FrameEffects::empty();
        sim.uninit_with_context(
            hero_tank,
            UninitContext::new(&rules).with_effects(&mut effects_clear),
        );
        sim.tick_general_ai_runtime(human, 40, &rules);
        assert_eq!(
            sim.entities().get(sniper_low_only).unwrap().attack_target.target(),
            None,
            "high_threat_only_units must not force-target a low-threat cheap E1 when no high-threat unit is in range"
        );
        assert_eq!(
            sim.team_script_vm.team_of(sniper_low_only),
            Some(low_team),
            "high_threat_only_units must retain its AI group membership when no high-threat target exists"
        );
        assert_eq!(
            sim.entities().get(siege).unwrap().attack_target.target(),
            Some(TargetKind::Entity(enemy_pill)),
            "building_hunter_units must prioritize enemy structures/defenses over mobile units"
        );
        assert_eq!(
            sim.entities().get(decap).unwrap().attack_target.target(),
            Some(TargetKind::Entity(e_cy)),
            "decapitation_units must prioritize ConstructionYard > TechLab > SuperWeapon > Factory"
        );
        assert_eq!(
            pending_or_current_mission(sim.entities().get(demo_far).unwrap()),
            Some(MissionType::Move),
            "distant kamikaze_rush_units must charge directly at full speed"
        );
        assert_eq!(
            pending_or_current_mission(sim.entities().get(demo_close).unwrap()),
            Some(MissionType::Unload),
            "kamikaze_rush_units within <= 1.5 cells must trigger DeployFire (MissionType::Unload)"
        );
        assert!(
            {
                let e = sim.entities().get(escort_tank).unwrap();
                matches!(
                    pending_or_current_mission(e),
                    Some(MissionType::Move | MissionType::AttackMove)
                ) && e.navigation.nav_com().is_some()
            },
            "frontline_defense_anchor_types must advance rear armor to escort the forward tower"
        );
    }
}

#[test]
fn pure_periodic_spawns_maintain_count_garrison_and_assault_waves_work() {
    static ANCHORS: [&str; 1] = ["GAPILE"];
    static GARRISON_COMP: [(&str, u8); 1] = [("E1", 3)];
    static WAVE_COMP: [(&str, u8); 1] = [("MTNK", 2)];
    static SPAWNS: [AiPeriodicSpawn; 2] = [
        AiPeriodicSpawn {
            anchor_buildings: &ANCHORS,
            composition: &GARRISON_COMP,
            interval_frames: 120,
            maintain_count: true,
            chrono_strike: false,
            is_naval_staging: false,
            ..AiPeriodicSpawn::EMPTY
        },
        AiPeriodicSpawn {
            anchor_buildings: &ANCHORS,
            composition: &WAVE_COMP,
            interval_frames: 200,
            maintain_count: false,
            chrono_strike: false,
            is_naval_staging: false,
            ..AiPeriodicSpawn::EMPTY
        },
    ];
    static EXT: AiPresetExt = AiPresetExt {
        building_periodic_spawns: &SPAWNS,
        ..AiPresetExt::EMPTY
    };
    static PRESET: AiDoctrinePreset = make_test_preset("test_pure_periodic", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=MTNK\n\
[BuildingTypes]\n0=GAPILE\n1=NACNST\n\
[E1]\nStrength=100\nCost=100\nSpeed=4\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nStrength=400\nCost=700\nSpeed=6\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GAPILE]\nStrength=800\nCost=500\nFactory=InfantryType\n\
[NACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\n";
    let art = "[GAPILE]\nFoundation=2x2\n[NACNST]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 71, 64);
    let (human, ally, _) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.debug_tools.general_ai.test_house_presets.insert(ally, &PRESET);
    sim.spawn_object("GAPILE", "AllyAI_1", 12, 12, 0, &rules).unwrap();
    sim.spawn_object("NACNST", "Russians", 44, 44, 0, &rules).unwrap();

    // Frame 10: `maintain_count=true` immediately populates up to 3 `E1` on `AreaGuard` (and does NOT over-spawn at frame 150)!
    sim.tick_general_ai_runtime(human, 10, &rules);
    let count_type = |sim: &Simulation, t: &str| {
        sim.entities()
            .values()
            .filter(|e| {
                e.owner() == ally
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && sim.interner.resolve(e.type_ref()) == t
            })
            .count()
    };
    assert_eq!(count_type(&sim, "E1"), 3);
    assert_eq!(count_type(&sim, "MTNK"), 0);

    sim.tick_general_ai_runtime(human, 150, &rules);
    assert_eq!(count_type(&sim, "E1"), 3, "maintain_count=true must cap live garrison at sum(count)");

    // Frame 210 (`>= 200`): `maintain_count=false` spawns wave #1 (`2 MTNK`) pushing enemy; frame 420 spawns wave #2 (`4 MTNK` total)!
    sim.tick_general_ai_runtime(human, 210, &rules);
    assert_eq!(count_type(&sim, "MTNK"), 2);
    sim.tick_general_ai_runtime(human, 420, &rules);
    assert_eq!(count_type(&sim, "MTNK"), 4);
}

fn set_house_credits_for_test(houses: &mut crate::sim::houses::Houses, id: InternedId, target: i32) {
    let cur = crate::sim::credit_income::available_money(houses, id);
    if target != cur {
        crate::sim::credit_income::add_credits(houses, id, target - cur);
    }
}

#[test]
fn campaign_dynamic_ai_quantitative_economy_exact_rate_cap_no_overshoot_and_isolation() {
    use crate::sim::ai_doctrine::AiBuildMode;
    use crate::sim::credit_income::available_money;

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=AMCV\n\
[BuildingTypes]\n0=GACNST\n1=NACNST\n\
[E1]\nStrength=100\nCost=100\nSpeed=4\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[AMCV]\nStrength=1000\nCost=3000\nSpeed=4\nDeploysInto=GACNST\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\n\
[NACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\n";
    let art = "[GACNST]\nFoundation=2x2\n[NACNST]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 73, 64);
    let (human, ally, enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.session.set_game_mode(ScenarioGameMode::Campaign);
    sim.session.set_current_house_for_test(Some(human));

    assert!(
        sim.trainer_uses_campaign_quantitative_economy(ally),
        "offline campaign dynamic AI must enable quantitative economy"
    );
    assert!(
        !sim.trainer_uses_campaign_quantitative_economy(human),
        "human house must never use campaign quantitative economy"
    );
    assert!(
        !sim.trainer_uses_campaign_quantitative_economy(enemy),
        "native campaign AI must never use campaign quantitative economy"
    );

    let yard = sim.spawn_object("GACNST", "AllyAI_1", 12, 12, 0, &rules).unwrap();
    sim.spawn_object("NACNST", "Russians", 44, 44, 0, &rules).unwrap();
    set_house_credits_for_test(&mut sim.houses, ally, 0);
    set_house_credits_for_test(&mut sim.houses, human, 1_000);
    set_house_credits_for_test(&mut sim.houses, enemy, 1_000);
    sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
    sim.debug_tools.ai_doctrine.build_mode = AiBuildMode::Conservative;

    // 1x Conservative: 180 cr/s (12 cr/tick at 15 ticks/sec), cap 10,000.
    // Pulse at frame 20 anchors `campaign_econ_acc = (20, 0)`.
    // Pulsing every 20 frames through frame 180 settles 160 elapsed frames = 160 * 180 / 15 = 1,920 cr!
    let flags = sim.debug_tools.flags;
    for f in (20..=180u32).step_by(20) {
        sim.apply_helper_ai_stance(human, flags, f, &rules);
    }
    assert_eq!(
        available_money(&sim.houses, ally),
        1_920,
        "1x campaign quantitative economy over 160 settled frames must equal exact 1,920 credits"
    );
    assert_eq!(available_money(&sim.houses, human), 1_000);
    assert_eq!(available_money(&sim.houses, enemy), 1_000);

    // Register 16 extra dynamic AI houses so cadence switches to 30 frames (>16 dynamic AIs),
    // and pulse through frame 300 (+120 frames -> exact +1,440 cr = 3,360 total!).
    for idx in 2..=17 {
        let extra = sim.interner.intern(&format!("AllyAI_{idx}"));
        sim.houses
            .register(HouseState::new(extra, 0, Some(human), false, 0, 10));
        sim.debug_tools.helper_ai_houses.push(extra);
    }
    for f in (210..=300u32).step_by(30) {
        sim.apply_helper_ai_stance(human, flags, f, &rules);
    }
    assert_eq!(
        available_money(&sim.houses, ally),
        3_360,
        "switching from 20-frame to 30-frame cadence must preserve exact rate with zero drift"
    );

    // Switch to Ultra4x (1,000 cr/s, cap 32,000) and test exact clamp + zero banked burst!
    sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Ultra4x;
    set_house_credits_for_test(&mut sim.houses, ally, 31_500);
    for f in (330..=450u32).step_by(30) {
        sim.apply_helper_ai_stance(human, flags, f, &rules);
    }
    assert_eq!(
        available_money(&sim.houses, ally),
        32_000,
        "Ultra4x balance must strictly clamp at 32,000 with zero overshoot"
    );

    // Spend 5,000 right after sitting capped for multiple intervals -> next 30-frame interval
    // must pay ONLY 30 frames * 1,000 / 15 = 2,000 cr (to 29,000), never banked capped ticks!
    set_house_credits_for_test(&mut sim.houses, ally, 27_000);
    sim.apply_helper_ai_stance(human, flags, 480, &rules);
    assert_eq!(
        available_money(&sim.houses, ally),
        29_000,
        "capped time must not bank credits for a burst payout after spending"
    );

    // Destroy sole live base structure: income must stop immediately (no zombie income),
    // and spawning an MCV restores income without paying the dead-base gap!
    let mut effects = FrameEffects::empty();
    let ctx = crate::sim::world::UninitContext::new(&rules).with_effects(&mut effects);
    let _ = sim.techno_limbo_with_context(yard, ctx);
    for f in (510..=570u32).step_by(30) {
        sim.apply_helper_ai_stance(human, flags, f, &rules);
    }
    assert_eq!(
        available_money(&sim.houses, ally),
        29_000,
        "dynamic AI without live structures or MCV must receive zero quantitative credits"
    );
    sim.spawn_object("AMCV", "AllyAI_1", 16, 16, 0, &rules).unwrap();
    sim.apply_helper_ai_stance(human, flags, 600, &rules);
    assert_eq!(
        available_money(&sim.houses, ally),
        31_000,
        "live MCV must restore exact quantitative income without paying dead-base gap"
    );

    // In Skirmish mode, campaign quantitative economy must be OFF.
    sim.session.set_game_mode(ScenarioGameMode::Skirmish);
    assert!(
        !sim.trainer_uses_campaign_quantitative_economy(ally),
        "Skirmish dynamic AI must keep normal harvesting economy"
    );
}

#[test]
fn campaign_dynamic_ai_zero_harvesters_single_refinery_cap_and_rebuild() {
    use crate::sim::credit_income::available_money;

    static STRICT_WITH_MINER_Q: [AiRatioItem; 3] = [
        AiRatioItem {
            type_id: "CMIN",
            weight: 100,
        },
        AiRatioItem {
            type_id: "SMIN",
            weight: 100,
        },
        AiRatioItem {
            type_id: "MTNK",
            weight: 1,
        },
    ];
    static EXT: AiPresetExt = AiPresetExt {
        strict_queues: true,
        vehicle_queue: &STRICT_WITH_MINER_Q,
        ..AiPresetExt::EMPTY
    };
    static PRESET: AiDoctrinePreset = make_test_preset("test_zero_miner", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\nHarvesterUnit=CMIN\nBuildPower=GAPOWR\nBuildRefinery=GAREFN\nBuildWeapons=GAWEAP\n\
[VehicleTypes]\n0=CMIN\n1=SMIN\n2=MTNK\n3=AMCV\n\
[BuildingTypes]\n0=GACNST\n1=GAPOWR\n2=GAREFN\n3=GAWEAP\n4=YAREFN\n\
[CMIN]\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nStrength=600\nCost=1400\nTechLevel=1\nSpeed=6\nHarvester=yes\nResourceGatherer=yes\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SMIN]\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nStrength=900\nCost=1500\nTechLevel=1\nSpeed=5\nDeploysInto=YAREFN\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nStrength=400\nCost=700\nTechLevel=1\nSpeed=6\nPrimary=TestGun\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[AMCV]\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nStrength=1000\nCost=3000\nTechLevel=1\nSpeed=4\nDeploysInto=GACNST\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nOwner=Americans,Russians\nConstructionYard=yes\nStrength=1500\nCost=3000\nPower=0\nTechLevel=1\n\
[GAPOWR]\nOwner=Americans,Russians\nStrength=750\nCost=800\nPower=200\nTechLevel=1\n\
[GAREFN]\nOwner=Americans,Russians\nPrerequisite=GAPOWR\nRefinery=yes\nFreeUnit=CMIN\nStrength=1000\nCost=2000\nPower=-50\nTechLevel=1\n\
[YAREFN]\nOwner=Americans,Russians\nPrerequisite=GAPOWR\nRefinery=yes\nUndeploysInto=SMIN\nStrength=1000\nCost=1500\nPower=-50\nTechLevel=1\n\
[GAWEAP]\nOwner=Americans,Russians\nPrerequisite=GAREFN\nFactory=UnitType\nStrength=1000\nCost=2000\nPower=-25\nTechLevel=1\n\
[TestGun]\nDamage=60\nROF=40\nRange=5\nProjectile=TestProj\nWarhead=TestWH\n\
[TestProj]\nInviso=yes\n\
[TestWH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n";
    let art = "[GACNST]\nFoundation=2x2\n[GAPOWR]\nFoundation=2x2\n[GAREFN]\nFoundation=3x3\n[GAWEAP]\nFoundation=3x3\n[YAREFN]\nFoundation=3x3\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 75, 64);
    let (human, ally, enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.session.set_game_mode(ScenarioGameMode::Campaign);
    sim.session.set_current_house_for_test(Some(human));
    sim.debug_tools.general_ai.test_house_presets.insert(ally, &PRESET);
    let _preset_guard =
        crate::sim::ai_base_defense::set_test_dynamic_ai_preset_for_house(ally, &PRESET);
    set_house_credits_for_test(&mut sim.houses, ally, 20_000);
    set_house_credits_for_test(&mut sim.houses, enemy, 20_000);

    sim.spawn_object("GACNST", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    sim.spawn_object("GAPOWR", "AllyAI_1", 14, 10, 0, &rules).unwrap();
    let ally_ref = sim.spawn_object("GAREFN", "AllyAI_1", 18, 10, 0, &rules).unwrap();
    sim.spawn_object("GAWEAP", "AllyAI_1", 10, 16, 0, &rules).unwrap();
    let enemy_ref = sim.spawn_object("GAREFN", "Russians", 42, 42, 0, &rules).unwrap();

    // 1. FreeUnit suppression for campaign dynamic AI (no CMIN spawned, no refund),
    //    while native campaign AI still gets its FreeUnit!
    let ally_credits_before = available_money(&sim.houses, ally);
    let mut effects = FrameEffects::empty();
    let ally_site = crate::sim::production::building_free_unit_site(
        &sim.substrate.entities,
        &sim.interner,
        &sim.session,
        &sim.houses,
        ally_ref,
        &rules,
    )
    .expect("ally refinery must produce a FreeUnitSite");
    let spawned_ally = crate::sim::production::try_spawn_building_free_unit(
        &mut sim,
        &rules,
        ally_site,
        None,
        &mut effects,
    );
    assert!(!spawned_ally, "campaign dynamic AI refinery must NOT spawn FreeUnit harvester");
    assert_eq!(
        available_money(&sim.houses, ally),
        ally_credits_before,
        "suppressed FreeUnit must NOT refund harvester cost"
    );
    let enemy_site = crate::sim::production::building_free_unit_site(
        &sim.substrate.entities,
        &sim.interner,
        &sim.session,
        &sim.houses,
        enemy_ref,
        &rules,
    )
    .expect("enemy refinery must produce a FreeUnitSite");
    let spawned_enemy = crate::sim::production::try_spawn_building_free_unit(
        &mut sim,
        &rules,
        enemy_site,
        None,
        &mut effects,
    );
    assert!(spawned_enemy, "native campaign AI refinery must still spawn FreeUnit harvester");

    // 2. Unit choice (both choose + advance_refused_choice) MUST skip CMIN & SMIN even when
    //    resource_gatherers == 0 and preset queue explicitly lists them at weight 100!
    let mtnk_idx = rules.type_array_index(ObjectCategory::Vehicle, "MTNK").unwrap();
    let cmin_idx = rules.type_array_index(ObjectCategory::Vehicle, "CMIN").unwrap();
    let smin_idx = rules.type_array_index(ObjectCategory::Vehicle, "SMIN").unwrap();
    sim.houses
        .get_mut(&ally)
        .unwrap()
        .ai_unit_choices_mut()
        .set(crate::sim::ai_unit_choice::UnitChoiceKind::Unit, -1);
    crate::sim::ai_unit_choice::choose(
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
        ally,
        crate::sim::ai_unit_choice::UnitChoiceKind::Unit,
    );
    let chosen = sim
        .houses
        .get(&ally)
        .unwrap()
        .ai_unit_choices()
        .get(crate::sim::ai_unit_choice::UnitChoiceKind::Unit);
    assert_eq!(
        chosen, mtnk_idx,
        "campaign dynamic AI must pick MTNK and never CMIN ({cmin_idx}) or SMIN ({smin_idx})"
    );
    crate::sim::ai_unit_choice::advance_refused_choice(
        &sim.substrate.entities,
        &sim.interner,
        &sim.type_tech_levels,
        &sim.production,
        &sim.session,
        &sim.debug_tools,
        &mut sim.scenario_rng,
        &mut sim.houses,
        &sim.trigger_runtime,
        &sim.ext_modules,
        &rules,
        ally,
        crate::sim::ai_unit_choice::UnitChoiceKind::Unit,
    );
    let after_refusal = sim
        .houses
        .get(&ally)
        .unwrap()
        .ai_unit_choices()
        .get(crate::sim::ai_unit_choice::UnitChoiceKind::Unit);
    assert_ne!(after_refusal, cmin_idx, "refusal advance must never pick CMIN");
    assert_ne!(after_refusal, smin_idx, "refusal advance must never pick SMIN");

    // 3. Single-refinery cap helper: true while ally_ref stands, false once destroyed (enabling rebuild).
    assert!(
        crate::sim::ai_base_building::house_has_live_or_building_refinery(
            &sim.substrate.entities,
            &sim.interner,
            &sim.production,
            &sim.houses,
            &rules,
            ally,
        ),
        "live refinery must block extra refinery admission"
    );
    let ctx = crate::sim::world::UninitContext::new(&rules).with_effects(&mut effects);
    let _ = sim.techno_limbo_with_context(ally_ref, ctx);
    assert!(
        !crate::sim::ai_base_building::house_has_live_or_building_refinery(
            &sim.substrate.entities,
            &sim.interner,
            &sim.production,
            &sim.houses,
            &rules,
            ally,
        ),
        "destroying sole refinery must allow rebuilding one prerequisite refinery"
    );

    // 4. BasePlan optimization with campaign_quant_econ=true keeps <=1 refinery globally.
    let ref_idx = rules.type_array_index(ObjectCategory::Building, "GAREFN").unwrap();
    let pow_idx = rules.type_array_index(ObjectCategory::Building, "GAPOWR").unwrap();
    let wf_idx = rules.type_array_index(ObjectCategory::Building, "GAWEAP").unwrap();
    let mut plan = crate::sim::base_plan::BasePlanState::default();
    for b_idx in [pow_idx, ref_idx, ref_idx, wf_idx, ref_idx] {
        plan.nodes_mut_for_test()
            .push(crate::sim::base_plan::BasePlanNode {
                type_or_control: b_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            });
    }
    crate::sim::cheats::optimize_dynamic_base_plan_tech_climb(
        &mut plan,
        &rules,
        &sim.type_tech_levels,
        10,
        "Americans",
        0,
        false,
        false,
        AiTacticalStyle::InfantryArmorCombined,
        true,
    );
    let ref_count = plan
        .nodes()
        .iter()
        .filter(|n| {
            rules
                .building_type_at(n.type_or_control)
                .is_some_and(|b| crate::sim::commander_bridge::is_refinery(&rules, b))
        })
        .count();
    assert!(
        ref_count <= 1,
        "campaign_quant_econ base plan must keep at most 1 refinery, got {ref_count}"
    );
}

#[test]
fn campaign_dynamic_ai_enslaves_refinery_zero_slaves_and_no_relocation() {
    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[InfantryTypes]\n0=SLAV\n\
[VehicleTypes]\n0=SMIN\n\
[BuildingTypes]\n0=GACNST\n1=YAREFN\n2=NACNST\n\
[SLAV]\nStrength=150\nCost=100\nSpeed=4\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[SMIN]\nStrength=900\nCost=1500\nSpeed=5\nDeploysInto=YAREFN\nEnslaves=SLAV\nSlavesNumber=5\nSlaveRegenRate=1\nSlaveReloadRate=1\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[YAREFN]\nRefinery=yes\nUndeploysInto=SMIN\nEnslaves=SLAV\nSlavesNumber=5\nSlaveRegenRate=1\nSlaveReloadRate=1\nStrength=1000\nCost=1500\nPower=0\n\
[GACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\n\
[NACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\n";
    let art = "[GACNST]\nFoundation=2x2\n[NACNST]\nFoundation=2x2\n[YAREFN]\nFoundation=3x3\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 77, 64);
    let (_human, ally, enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.session.set_game_mode(ScenarioGameMode::Campaign);

    sim.spawn_object("GACNST", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    let ally_yarefn = sim.spawn_object("YAREFN", "AllyAI_1", 16, 16, 0, &rules).unwrap();
    sim.spawn_object("NACNST", "Russians", 44, 44, 0, &rules).unwrap();
    let _enemy_yarefn = sim.spawn_object("YAREFN", "Russians", 38, 38, 0, &rules).unwrap();

    // Advance 90 ticks on a zero-ore map:
    // - Ally's YAREFN must deploy 0 slaves onto the map AND must NOT undeploy into SMIN!
    advance_sim_ticks(&mut sim, &rules, 90);

    let count_map_slaves = |sim: &Simulation, who: InternedId| {
        sim.entities()
            .values()
            .filter(|e| {
                e.owner() == who
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && sim.interner.resolve(e.type_ref()) == "SLAV"
            })
            .count()
    };
    let count_smin = |sim: &Simulation, who: InternedId| {
        sim.entities()
            .values()
            .filter(|e| {
                e.owner() == who
                    && e.lifecycle.object_alive()
                    && !e.lifecycle.in_limbo()
                    && sim.interner.resolve(e.type_ref()) == "SMIN"
            })
            .count()
    };

    assert_eq!(
        count_map_slaves(&sim, ally),
        0,
        "campaign dynamic AI Enslaves= refinery must deploy 0 slaves"
    );
    assert_eq!(
        count_smin(&sim, ally),
        0,
        "campaign dynamic AI Enslaves= refinery must NEVER undeploy to relocate for ore"
    );
    assert!(
        sim.entities()
            .get(ally_yarefn)
            .is_some_and(|e| e.lifecycle.object_alive() && !e.lifecycle.in_limbo()),
        "campaign dynamic AI YAREFN must stay planted as a live structure"
    );

    // Destroy ally's YAREFN: verify 0 slaves are freed onto the map!
    let mut effects = FrameEffects::empty();
    let warhead = sim.interner.intern(&rules.bridge_warheads.c4_name);
    let dmg = crate::sim::combat::EntityDamageEvent::direct_receiver(
        ally_yarefn,
        10_000,
        0,
        crate::sim::combat::RAD_NO_ATTACKER,
        None,
        warhead,
        crate::sim::combat::ReceiverCallFlags {
            ignore_defenses: true,
            arg6: false,
        },
    );
    sim.commit_direct_damage_receiver(&rules, None, dmg, &mut effects);
    advance_sim_ticks(&mut sim, &rules, 5);
    assert_eq!(
        count_map_slaves(&sim, ally),
        0,
        "destroying campaign dynamic AI YAREFN must free 0 slaves onto the map"
    );
    // Sanity check that native AI's YAREFN was NOT blocked from running slave manager:
    // on a zero-ore map it either deployed slaves or undeployed into SMIN to hunt ore.
    let enemy_slaves_or_smin = count_map_slaves(&sim, enemy) + count_smin(&sim, enemy);
    assert!(
        enemy_slaves_or_smin > 0,
        "native campaign AI Enslaves= refinery must remain unaffected (slaves/smin = {enemy_slaves_or_smin})"
    );
}

#[test]
fn hover_transport_leaving_map_exits_border_while_combat_hover_stays_clamped() {
    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[VehicleTypes]\n0=LCRF\n1=HOVR\n\
[BuildingTypes]\n0=GACNST\n\
[LCRF]\nOwner=Americans\nStrength=400\nCost=900\nSpeed=10\nPassengers=6\nMovementZone=Amphibious\nSpeedType=Hover\nLocomotor={4A582742-9839-11d1-B709-00A024DDAFD1}\n\
[HOVR]\nOwner=Americans\nStrength=400\nCost=900\nSpeed=10\nMovementZone=Amphibious\nSpeedType=Hover\nLocomotor={4A582742-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\n";
    let art = "[GACNST]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 79, 48);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    // Isometric playfield bounds on a 48x48 diamond (`base = 24`): find an interior cell
    // whose immediate south neighbor `(edge_x, edge_y + 1)` crosses out of the playfield.
    let bounds = crate::sim::cell_rect::PlayfieldBounds {
        base: 24,
        off_fc: 2,
        off_100: 2,
        off_104: 20,
        off_108: 16,
    };
    sim.set_playfield_bounds_for_test(Some(bounds));
    let (edge_x, edge_y) = (6..42u16)
        .flat_map(|x| (6..40u16).map(move |y| (x, y)))
        .find(|&(x, y)| {
            crate::sim::cell_rect::cell_is_in_playfield_height_aware(
                (i32::from(x), i32::from(y)),
                Some(bounds),
                sim.map.resolved_terrain.as_ref(),
            ) && crate::sim::cell_rect::cell_is_in_playfield_height_aware(
                (i32::from(x + 2), i32::from(y)),
                Some(bounds),
                sim.map.resolved_terrain.as_ref(),
            ) && !crate::sim::cell_rect::cell_is_in_playfield_height_aware(
                (i32::from(x), i32::from(y + 1)),
                Some(bounds),
                sim.map.resolved_terrain.as_ref(),
            )
        })
        .expect("isometric playfield must have a south border cell");
    let offmap_y = edge_y + 3;

    let leaving = sim
        .spawn_object("LCRF", "Americans", edge_x, edge_y, 0, &rules)
        .unwrap();
    sim.substrate
        .entities
        .get_mut(leaving)
        .unwrap()
        .set_in_playfield(true);
    let _ = sim.apply_megamission_command(
        leaving,
        MissionType::Retreat,
        None,
        Some(TargetKind::Cell(edge_x, offmap_y)),
        MegaMissionTarget::Null,
        &rules,
        &mut FrameEffects::empty(),
    );

    let combat = sim
        .spawn_object("HOVR", "Americans", edge_x + 2, edge_y, 0, &rules)
        .unwrap();
    sim.substrate
        .entities
        .get_mut(combat)
        .unwrap()
        .set_in_playfield(true);
    // Even if an ordinary combat hover unit is given an off-map Move target without
    // Retreat / mission-only / leaving-team / transport-archive exit intent, it must stay clamped.
    let _ = sim.apply_megamission_command(
        combat,
        MissionType::Move,
        None,
        Some(TargetKind::Cell(edge_x + 2, offmap_y)),
        MegaMissionTarget::Null,
        &rules,
        &mut FrameEffects::empty(),
    );

    advance_sim_ticks(&mut sim, &rules, 45);
    assert!(
        sim.entities().get(leaving).is_none(),
        "hover transport leaving map toward off-map destination must cross border and UnInit"
    );
    assert!(
        sim.entities()
            .get(combat)
            .is_some_and(|e| e.lifecycle.object_alive()),
        "normal hover unit without off-map exit destination must remain alive inside playfield"
    );
}

#[test]
fn spawner_children_are_banned_from_dynamic_ai_and_ground_orphans_are_destroyed_on_parent_death() {
    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[VehicleTypes]\n0=CARR\n1=MTNK\n\
[AircraftTypes]\n0=DRNE\n\
[BuildingTypes]\n0=GACNST\n1=GAAIRC\n\
[CARR]\nOwner=Americans\nStrength=800\nCost=1800\nSpeed=5\nSpawns=DRNE\nSpawnsNumber=2\nSpawnRegenRate=200\nSpawnReloadRate=50\nPrimary=CarrierLaunch\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[DRNE]\nOwner=Americans\nPrerequisite=GAAIRC\nStrength=120\nCost=200\nTechLevel=1\nSpeed=12\nAirportBound=no\nPrimary=DroneGun\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nOwner=Americans\nStrength=400\nCost=700\nTechLevel=1\nSpeed=6\nPrimary=DroneGun\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\n\
[GAAIRC]\nOwner=Americans\nFactory=AircraftType\nStrength=800\nCost=1000\nNumberOfDocks=4\n\
[CarrierLaunch]\nDamage=1\nROF=10\nRange=10\nSpawner=yes\nProjectile=TestProj\nWarhead=TestWH\n\
[DroneGun]\nDamage=25\nROF=30\nRange=5\nProjectile=TestProj\nWarhead=TestWH\n\
[TestProj]\nInviso=yes\n\
[TestWH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n";
    let art = "[GACNST]\nFoundation=2x2\n[GAAIRC]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 81, 64);
    let (_human, ally, _enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.spawn_object("GACNST", "AllyAI_1", 10, 10, 0, &rules).unwrap();
    sim.spawn_object("GAAIRC", "AllyAI_1", 14, 10, 0, &rules).unwrap();

    // 1. Even WITHOUT `Spawned=yes`, `DRNE` is referenced by `CARR`'s `Spawns=DRNE`:
    //    `is_spawner_child_object` must detect it, and dynamic AI `can_build` MUST reject it!
    let drne_obj = rules.object("DRNE").unwrap();
    assert!(!drne_obj.spawned, "fixture intentionally omits Spawned=yes");
    assert!(
        crate::sim::commander_bridge::is_spawner_child_object(&rules, drne_obj),
        "Spawns= child must be recognized by is_spawner_child_object even without Spawned=yes"
    );
    let verdict = crate::sim::production::can_build(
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
        ally,
        drne_obj,
        false,
        true,
    );
    assert_eq!(
        verdict,
        crate::sim::production::CanBuild::No,
        "dynamic AI must NEVER be allowed to directly build a Spawns= child"
    );

    // 2. When parent spawner dies while a spawned child is out on the map at ground height (z=0),
    //    `kill_all_spawns` must destroy/uninit the child instead of leaving a live orphan forever!
    let carrier = sim.spawn_object("CARR", "AllyAI_1", 20, 20, 0, &rules).unwrap();
    let orphan = sim.spawn_object("DRNE", "AllyAI_1", 22, 20, 0, &rules).unwrap();
    // Place the child in the carrier's SpawnManager in `Attacking` state at ground height (z=0).
    let drne_id = sim.interner.intern("DRNE");
    let slot = crate::sim::spawn_manager::SpawnSlot::for_test(
        Some(orphan),
        crate::sim::spawn_manager::SpawnSlotState::Attacking,
        crate::sim::timer::CdTimer::default(),
        false,
    );
    let mut sm = crate::sim::spawn_manager::SpawnManagerState::for_test(drne_id, vec![slot]);
    sm.set_current_target_for_test(None);
    sim.substrate.spawn_managers.insert_for_test(carrier, sm);
    let mut effects = FrameEffects::empty();
    crate::sim::spawn_manager::kill_all_spawns_with_context(
        &mut sim,
        carrier,
        crate::sim::world::UninitContext::new(&rules).with_effects(&mut effects),
    );
    let still_alive_orphan = sim.entities().get(orphan).is_some_and(|e| {
        e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying()
    });
    assert!(
        !still_alive_orphan,
        "ground-height non-missile spawned child must NOT survive parent death as an orphan"
    );
}

#[test]
fn build_on_ruins_clears_pure_decorative_passive_cars_and_protects_scripted_or_functional_vehicles() {
    let ini = "\
[Countries]\n0=Americans\n1=Russians\n2=Neutral\n\
[Sides]\nGDI=Americans\nNod=Russians\nCivilian=Neutral\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[Neutral]\nSide=Civilian\nMultiplayPassive=yes\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=CIVCAR\n1=ARMEDCAR\n2=BOMBTRUCK\n3=DRIVERLESS\n4=PAXVAN\n5=BUILDINSIG\n6=BUILDZERO\n\
[BuildingTypes]\n0=GACNST\n1=GAPOWR\n\
[E1]\nStrength=100\nCost=100\nSpeed=4\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[CIVCAR]\nStrength=80\nCost=0\nTechLevel=-1\nSpeed=4\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[ARMEDCAR]\nStrength=200\nCost=0\nTechLevel=-1\nSpeed=4\nPrimary=CarGun\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[BOMBTRUCK]\nStrength=100\nCost=0\nTechLevel=-1\nSpeed=4\nExplodes=yes\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[DRIVERLESS]\nStrength=300\nCost=0\nTechLevel=-1\nSpeed=4\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[PAXVAN]\nStrength=150\nCost=0\nTechLevel=-1\nSpeed=4\nPassengers=3\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[BUILDINSIG]\nOwner=Americans\nStrength=200\nCost=500\nTechLevel=1\nInsignificant=yes\nSpeed=5\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[BUILDZERO]\nOwner=Americans\nStrength=200\nCost=0\nTechLevel=1\nSpeed=5\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nConstructionYard=yes\nStrength=1500\nCost=3000\n\
[GAPOWR]\nOwner=Americans\nStrength=750\nCost=800\nPower=200\nTechLevel=1\n\
[CarGun]\nDamage=20\nROF=30\nRange=4\nProjectile=TestProj\nWarhead=TestWH\n\
[TestProj]\nInviso=yes\n\
[TestWH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n";
    let art = "[GACNST]\nFoundation=2x2\n[GAPOWR]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 83, 64);
    let (human, ally, _enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.session.set_game_mode(ScenarioGameMode::Campaign);
    sim.session.set_current_house_for_test(Some(human));
    let neutral = sim.interner.intern("Neutral");
    let mut neutral_house = HouseState::new(neutral, 2, None, false, 0, 10);
    neutral_house.set_multiplay_passive_for_test(true);
    sim.houses.register(neutral_house);
    sim.debug_tools.flags.build_on_ruins = true;

    let pure_car = sim.spawn_object("CIVCAR", "Neutral", 14, 14, 0, &rules).unwrap();
    let tagged_car = sim.spawn_object("CIVCAR", "Neutral", 18, 14, 0, &rules).unwrap();
    let protected_car = sim.spawn_object("CIVCAR", "Neutral", 22, 14, 0, &rules).unwrap();
    let armed_car = sim.spawn_object("ARMEDCAR", "Neutral", 26, 14, 0, &rules).unwrap();
    let bomb_truck = sim.spawn_object("BOMBTRUCK", "Neutral", 30, 14, 0, &rules).unwrap();
    let driverless = sim.spawn_object("DRIVERLESS", "Neutral", 34, 14, 0, &rules).unwrap();
    let pax_van = sim.spawn_object("PAXVAN", "Neutral", 38, 14, 0, &rules).unwrap();
    let rider = sim.spawn_object("E1", "Neutral", 39, 14, 0, &rules).unwrap();
    let build_insig = sim.spawn_object("BUILDINSIG", "Neutral", 42, 14, 0, &rules).unwrap();
    let build_zero = sim.spawn_object("BUILDZERO", "Neutral", 46, 14, 0, &rules).unwrap();

    sim.trigger_runtime
        .attachments_mut_for_test()
        .insert(crate::sim::trigger_runtime::TagAttachment::Object(tagged_car), 0);
    sim.debug_tools.protected_entity_ids.insert(protected_car);
    sim.substrate
        .entities
        .get_mut(driverless)
        .unwrap()
        .seldom
        .ares
        .vehicle_driver
        .set_killed_from_owner(true);
    sim.substrate
        .entities
        .get_mut(pax_van)
        .unwrap()
        .passenger_role_mut()
        .occupants_mut_for_test()
        .add_for_test(rider);

    let check = |id: u64| {
        crate::sim::cheats::is_clearable_ruin_entity_guarded(
            &sim.substrate.entities,
            &sim.interner,
            &sim.houses,
            Some(&sim.trigger_runtime),
            Some(&sim.debug_tools.protected_entity_ids),
            &rules,
            id,
        )
    };
    assert!(check(pure_car), "pure decorative passive civilian car must be clearable");
    assert!(!check(tagged_car), "tagged civilian car must be 100% protected");
    assert!(!check(protected_car), "protected_entity_ids car must be 100% protected");
    assert!(!check(armed_car), "armed vehicle must be 100% protected");
    assert!(!check(bomb_truck), "Explodes=yes fuel/bomb truck must be 100% protected");
    assert!(!check(driverless), "driver_killed hijackable hull must be 100% protected");
    assert!(!check(pax_van), "vehicle carrying passengers must be 100% protected");
    assert!(
        !check(build_insig),
        "buildable vehicle (TechLevel>=0 + Owner) with Insignificant=yes must NOT be clearable"
    );
    assert!(
        !check(build_zero),
        "buildable vehicle (TechLevel>=0 + Owner) with Cost=0 must NOT be clearable"
    );
    assert!(
        !crate::sim::cheats::is_clearable_ruin_entity(
            sim.entities(),
            sim.interner(),
            &sim.houses,
            &rules,
            pure_car,
        ),
        "unguarded is_clearable_ruin_entity must fail closed for Unit entities without safety contexts"
    );

    // Verify `flush_for_placement_with_ruins` admits pure_car and blocks tagged_car,
    // and `trainer_clear_ruins_under_footprint` silently removes pure_car with zero damage.
    let pow_ty = rules.object_in_category(ObjectCategory::Building, "GAPOWR").unwrap();
    let guard = crate::sim::build_site::RuinPlacementGuard::from_flags(
        true,
        &sim.trigger_runtime,
        &sim.debug_tools.protected_entity_ids,
    );
    let flush_pure = crate::sim::build_site::flush_for_placement_with_ruins(
        sim.playfield_bounds(),
        sim.playfield_size_height(),
        &sim.substrate.occupancy,
        &sim.substrate.entities,
        &mut sim.substrate.call_follow_ups,
        &sim.interner,
        &sim.terrain_objects,
        &sim.house_alliances,
        &sim.houses,
        sim.map.overlay_grid.as_ref(),
        &rules,
        pow_ty,
        (14, 14),
        ally,
        guard,
    );
    assert_eq!(flush_pure, crate::sim::build_site::Flush::Clear);
    let flush_tagged = crate::sim::build_site::flush_for_placement_with_ruins(
        sim.playfield_bounds(),
        sim.playfield_size_height(),
        &sim.substrate.occupancy,
        &sim.substrate.entities,
        &mut sim.substrate.call_follow_ups,
        &sim.interner,
        &sim.terrain_objects,
        &sim.house_alliances,
        &sim.houses,
        sim.map.overlay_grid.as_ref(),
        &rules,
        pow_ty,
        (18, 14),
        ally,
        guard,
    );
    assert_eq!(flush_tagged, crate::sim::build_site::Flush::Blocked);

    let mut effects = FrameEffects::empty();
    sim.trainer_clear_ruins_under_footprint(ally, pow_ty, (14, 14), &rules, None, &mut effects);
    assert!(
        sim.entities()
            .get(pure_car)
            .is_none_or(|e| !e.lifecycle.object_alive() || e.lifecycle.in_limbo()),
        "pure decorative civilian car must be silently removed from the map under footprint"
    );
    advance_sim_ticks(&mut sim, &rules, 1);
    assert!(
        sim.entities().get(pure_car).is_none(),
        "pure decorative civilian car must be fully uninitialized after deferred delete"
    );
    assert!(
        sim.entities()
            .get(tagged_car)
            .is_some_and(|e| e.lifecycle.object_alive()),
        "tagged civilian car must remain alive"
    );
}

#[test]
#[ignore = "Isolated 1600-unit GENERAL_AI benchmark; run with --ignored --nocapture"]
fn bench_general_ai_large_army_1600_units_isolated() {
    use crate::sim::ai_doctrine::{
        AiAirdropReinforcement, AiDeployShieldHunter, AiPeriodicSpawn, AiProdSpeed,
        AiTransportPayload,
    };
    use std::time::Instant;

    static KAMI: [&str; 1] = ["KAMI_TANK"];
    static HIGH: [&str; 1] = ["HT_TANK"];
    static BHUNT: [&str; 1] = ["BH_TANK"];
    static SHIELD: [AiDeployShieldHunter; 1] = [AiDeployShieldHunter {
        attack_type: "SHLD_A",
        shield_type: "SHLD_B",
        engage_range_leptons: 2176,
        shield_hp_pct: 50,
    }];
    static AIRDROP_PAX: [(&str, u8); 1] = [("E1", 2)];
    static AIRDROPS: [AiAirdropReinforcement; 1] = [AiAirdropReinforcement {
        transport_type: "CARRYALL",
        passengers: &AIRDROP_PAX,
        anchor_buildings: &["GAAIRC"],
        base_interval_frames: 900,
    }];
    static PERIODIC_COMP: [(&str, u8); 1] = [("E1", 2)];
    static PERIODICS: [AiPeriodicSpawn; 1] = [AiPeriodicSpawn {
        anchor_buildings: &["GACNST"],
        composition: &PERIODIC_COMP,
        interval_frames: 900,
        maintain_count: false,
        chrono_strike: false,
        is_naval_staging: false,
        ferry_transport_type: "",
        spawn_at_frontline_defense: false,
        drop_pod_frontline: false,
    }];
    static PAYLOAD_PAX: [(&str, u8); 1] = [("E1", 1)];
    static PAYLOADS: [AiTransportPayload; 1] = [AiTransportPayload {
        transport_type: "APC_T",
        passengers: &PAYLOAD_PAX,
        overcapacity: false,
        replace_initial_payload: false,
    }];
    static EXT: AiPresetExt = AiPresetExt {
        transport_payloads: &PAYLOADS,
        airdrop_reinforcements: &AIRDROPS,
        building_periodic_spawns: &PERIODICS,
        deploy_shield_hunters: &SHIELD,
        high_threat_only_units: &HIGH,
        building_hunter_units: &BHUNT,
        kamikaze_rush_units: &KAMI,
        ..AiPresetExt::EMPTY
    };
    static PRESET: AiDoctrinePreset = make_test_preset("gen_perf_1600", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[Warheads]\n0=SA\n\
[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Invisible\n\
[Invisible]\nInviso=yes\nAG=yes\nAA=yes\n\
[Cannon]\nDamage=50\nROF=45\nRange=6\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=MTNK\n1=KAMI_TANK\n2=HT_TANK\n3=BH_TANK\n4=SHLD_A\n5=SHLD_B\n6=APC_T\n\
[AircraftTypes]\n0=CARRYALL\n\
[BuildingTypes]\n0=GACNST\n1=GAAIRC\n\
[E1]\nStrength=125\nCost=200\nSpeed=4\nSight=7\nPrimary=Cannon\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nStrength=350\nCost=800\nSpeed=6\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[KAMI_TANK]\nStrength=200\nCost=500\nSpeed=9\nSight=8\nExplodes=yes\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[HT_TANK]\nStrength=600\nCost=1500\nSpeed=5\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[BH_TANK]\nStrength=500\nCost=1300\nSpeed=5\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SHLD_A]\nStrength=400\nCost=1100\nSpeed=7\nSight=8\nPrimary=Cannon\nAmmo=2\nDeploysInto=SHLD_B\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SHLD_B]\nStrength=400\nCost=1100\nSpeed=9\nSight=8\nUndeploysInto=SHLD_A\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[APC_T]\nStrength=300\nCost=600\nSpeed=8\nSight=7\nPassengers=4\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[CARRYALL]\nStrength=300\nCost=900\nSpeed=12\nSight=9\nPassengers=4\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nStrength=2000\nCost=2500\nConstructionYard=yes\n\
[GAAIRC]\nStrength=800\nCost=1000\nHelipad=yes\nNumberOfDocks=4\nFactory=AircraftType\n";
    let art = "[GACNST]\nFoundation=2x2\n[GAAIRC]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 99, 96);
    let (human, ally1, enemy1) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000;

    let ally2 = sim.interner.intern("AllyAI_2");
    let enemy2 = sim.interner.intern("EnemyAI_2");
    let mut fx = FrameEffects::empty();
    sim.houses
        .register(HouseState::new(ally2, 0, Some(human), false, 50_000, 10));
    sim.houses
        .register(HouseState::new(enemy2, 1, Some(human), false, 50_000, 10));
    sim.make_ally(human, ally2, &rules, None, &mut fx, false);
    sim.make_ally(ally2, human, &rules, None, &mut fx, false);
    sim.make_ally(ally1, ally2, &rules, None, &mut fx, false);
    sim.make_ally(ally2, ally1, &rules, None, &mut fx, false);
    sim.make_ally(enemy1, enemy2, &rules, None, &mut fx, false);
    sim.make_ally(enemy2, enemy1, &rules, None, &mut fx, false);
    sim.debug_tools.helper_ai_houses.push(ally2);
    sim.debug_tools.enemy_reinforcement_ai_houses.push(enemy2);

    let ally1_name = sim.interner.resolve(ally1).to_owned();
    let ally2_name = sim.interner.resolve(ally2).to_owned();
    let enemy1_name = sim.interner.resolve(enemy1).to_owned();
    let enemy2_name = sim.interner.resolve(enemy2).to_owned();
    let houses = [
        (ally1, ally1_name.as_str(), 12u16, 12u16),
        (ally2, ally2_name.as_str(), 12u16, 68u16),
        (enemy1, enemy1_name.as_str(), 76u16, 12u16),
        (enemy2, enemy2_name.as_str(), 76u16, 68u16),
    ];
    for &(hid, name, ax, ay) in &houses {
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(hid, &PRESET);
        let _ = sim.spawn_object("GACNST", name, ax, ay, 0, &rules);
        let _ = sim.spawn_object("GAAIRC", name, ax + 3, ay, 0, &rules);
        // 400 combat units per house * 4 houses = 1,600 units + 8 buildings = 1,608 entities!
        for i in 0..380u16 {
            let x = (ax.saturating_sub(6) + (i % 20)).min(92).max(2);
            let y = (ay.saturating_sub(4) + (i / 20)).min(92).max(2);
            let ty = if i % 4 == 0 { "E1" } else { "MTNK" };
            let _ = sim.spawn_object(ty, name, x, y, 0, &rules);
        }
        for i in 0..5u16 {
            let _ = sim.spawn_object("KAMI_TANK", name, ax + i, ay + 4, 0, &rules);
            let _ = sim.spawn_object("HT_TANK", name, ax + i, ay + 5, 0, &rules);
            let _ = sim.spawn_object("BH_TANK", name, ax + i, ay + 6, 0, &rules);
            let _ = sim.spawn_object("SHLD_A", name, ax + i, ay + 7, 0, &rules);
        }
    }

    let entity_count = sim.entities().len();
    let mut samples_us = Vec::with_capacity(60);
    for frame in 1..=60u32 {
        sim.session.set_binary_frame_for_test(frame);
        let t0 = Instant::now();
        sim.tick_general_ai_runtime(human, frame, &rules);
        samples_us.push(t0.elapsed().as_micros());
    }
    samples_us.sort_unstable();
    let mean_ms = (samples_us.iter().sum::<u128>() as f64 / samples_us.len() as f64) / 1000.0;
    let p50_ms = samples_us[samples_us.len() / 2] as f64 / 1000.0;
    let p95_ms = samples_us[(samples_us.len() * 95) / 100] as f64 / 1000.0;
    let max_ms = *samples_us.last().unwrap() as f64 / 1000.0;
    println!(
        "=== GENERAL_AI_1600_BENCH === entities={entity_count} mean_ms={mean_ms:.3} p50_ms={p50_ms:.3} p95_ms={p95_ms:.3} max_ms={max_ms:.3}"
    );
}

#[test]
fn forward_assault_units_from_drops_and_chrono_stay_excluded_from_rally_and_press_forward() {
    use crate::sim::ai_doctrine::{AiBeaconKind, AiTacticalBeacon};

    static EXT: AiPresetExt = AiPresetExt::EMPTY;
    static PRESET: AiDoctrinePreset = make_test_preset("fwd_assault_test", 0, &EXT);

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[Warheads]\n0=SA\n\
[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Invisible\n\
[Invisible]\nInviso=yes\nAG=yes\nAA=yes\n\
[Cannon]\nDamage=50\nROF=45\nRange=6\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=MTNK\n\
[AircraftTypes]\n0=CARRYALL\n\
[BuildingTypes]\n0=GACNST\n\
[E1]\nStrength=125\nCost=200\nSpeed=4\nSight=7\nPrimary=Cannon\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nStrength=350\nCost=800\nSpeed=6\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[CARRYALL]\nStrength=300\nCost=900\nSpeed=12\nSight=9\nPassengers=4\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nStrength=2000\nCost=2500\nConstructionYard=yes\n";
    let art = "[GACNST]\nFoundation=2x2\n";
    let rules =
        RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
            .unwrap();
    let mut sim = rival_arena_with_size(&rules, 77, 64);
    let (human, ally, enemy) = setup_offline_dynamic_houses(&mut sim, &rules);
    sim.debug_tools
        .general_ai
        .test_house_presets
        .insert(ally, &PRESET);

    let enemy_name = sim.interner.resolve(enemy).to_owned();
    let _ = sim.spawn_object("GACNST", "AllyAI_1", 8, 8, 0, &rules);
    let _ = sim.spawn_object("GACNST", &enemy_name, 54, 54, 0, &rules);

    // 1) Chrono-strike arrival path: register in `chrono_post_warp_attack` and tick.
    let chrono_tank = sim.spawn_object("MTNK", "AllyAI_1", 40, 40, 0, &rules).unwrap();
    sim.debug_tools
        .general_ai
        .chrono_post_warp_attack
        .insert(chrono_tank, (ally, (54, 54)));

    // 2) Strategic airdrop touchdown path: register in `pending_ai_touchdown_orders` and tick.
    let para_inf = sim.spawn_object("E1", "AllyAI_1", 42, 42, 0, &rules).unwrap();
    sim.debug_tools
        .strategic_airdrop
        .pending_ai_touchdown_orders
        .insert(para_inf, (ally, (54, 54)));

    // 3) Reinforcement airdrop transport unload path: spawn transport with passenger at drop cell.
    let trans = sim.spawn_object("CARRYALL", "AllyAI_1", 44, 44, 0, &rules).unwrap();
    assert_eq!(
        sim.board_transport_payload(trans, ally, &[("E1", 1)], true, &rules),
        1
    );
    let pax_id = sim
        .substrate
        .entities
        .get(trans)
        .unwrap()
        .passenger_role()
        .cargo()
        .unwrap()
        .passengers()[0];
    sim.debug_tools.general_ai.active_airdrops.insert(
        trans,
        ActiveAirdropFlight {
            ai_house: ally,
            rule_idx: 0,
            anchor_cell: (8, 8),
            drop_cell: (44, 44),
            target_cell: (54, 54),
            spawned_frame: 1,
            arrived_drop_frame: None,
            unloaded_frame: None,
        },
    );
    sim.debug_tools
        .general_ai
        .airdrop_passenger_ids
        .insert(trans, vec![pax_id]);

    // Tick frame 10: all 3 forward-drop paths must enlist their troops into `forward_assault_units`.
    sim.session.set_binary_frame_for_test(10);
    sim.tick_general_ai_runtime(human, 10, &rules);

    for uid in [chrono_tank, para_inf, pax_id] {
        assert!(
            sim.debug_tools
                .general_ai
                .forward_assault_units
                .contains_key(&uid),
            "forward-dropped/chrono unit {uid} must be enlisted in forward_assault_units"
        );
        assert!(
            sim.is_general_ai_special_controlled_unit(uid, &rules),
            "forward_assault unit {uid} must be excluded from vera_commander rally control"
        );
        assert!(
            sim.is_general_ai_special_controlled_unit_with_preset(uid, Some(&PRESET)),
            "fast-path special control check must also exclude forward_assault unit {uid}"
        );
    }

    // Set an active player GroundAttack beacon at (50, 18), park chrono_tank on Guard,
    // and advance 30 frames: `tick_forward_assault_units` must push it toward the beacon!
    sim.debug_tools.ai_doctrine.beacons.push(AiTacticalBeacon {
        id: 1,
        kind: AiBeaconKind::GroundAttack,
        cell: (50, 18),
        target_entity_id: None,
        target_house_idx: None,
    });
    sim.park_unit_on_guard(chrono_tank, 20, &rules);
    sim.session.set_binary_frame_for_test(40);
    sim.tick_general_ai_runtime(human, 40, &rules);
    let e = sim.substrate.entities.get(chrono_tank).unwrap();
    assert!(
        matches!(
            pending_or_current_mission(e),
            Some(MissionType::Move | MissionType::AttackMove)
        ),
        "idle forward_assault unit must be pushed forward every 30 frames, got {:?}",
        pending_or_current_mission(e)
    );
    assert_eq!(
        e.navigation.nav_com(),
        Some(crate::sim::components::NavTargetRef::cell(50, 18)),
        "forward_assault unit must press toward active player GroundAttack beacon, not home rally"
    );

    // Owner change (capture/mind control) must prune unit cleanly on next tick!
    sim.substrate
        .entities
        .get_mut(para_inf)
        .unwrap()
        .set_owner_for_test(enemy);
    sim.session.set_binary_frame_for_test(41);
    sim.tick_general_ai_runtime(human, 41, &rules);
    assert!(
        !sim.debug_tools
            .general_ai
            .forward_assault_units
            .contains_key(&para_inf),
        "captured/owner-changed unit must be pruned from forward_assault_units"
    );
    assert!(
        !sim.is_general_ai_special_controlled_unit(para_inf, &rules),
        "pruned captured unit must no longer be special-controlled"
    );
}
