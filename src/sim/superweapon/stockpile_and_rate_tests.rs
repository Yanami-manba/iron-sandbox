// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Unit tests for Superweapon Charge Stockpile (`stored_charges`) and
//! 3-faction independent cooldown multipliers (`sw_player_rate`,
//! `sw_ally_rate`, `sw_enemy_rate`).

use super::*;
use crate::rules::ini_parser::IniFile;
use crate::sim::cheats::{CheatFlags, DebugSessionContext};
use crate::sim::house_state::HouseState;
use crate::sim::world::intern_rule_type_ids;

const PLAYER: &str = "Americans";
const ALLY: &str = "British";
const ENEMY: &str = "Russians";
const REVEAL: &str = "RevealSpecial";

#[test]
fn stockpile_and_concurrent_dominator_fields_persist_in_save_layout_and_roundtrip() {
    use crate::util::save_codec;
    use crate::util::save_codec::layout::describe;

    let superweapon = describe::<super::SuperWeaponInstance>().unwrap();
    assert!(superweapon.contains("paid_selection_spent_ready"));
    assert!(superweapon.contains("stored_charges"));
    let dominator = describe::<super::psychic_dominator::PsychicDominatorState>().unwrap();
    assert!(dominator.contains("more"));

    let mut interner = StringInterner::new();
    let type_id = interner.intern(REVEAL);
    let owner = interner.intern(PLAYER);
    let mut inst = SuperWeaponInstance::new(type_id, owner, 42);
    inst.set_is_active_for_test(true);
    inst.set_stored_charges_for_test(7);
    let encoded = save_codec::serialize(&inst).expect("serialize SuperWeaponInstance");
    let decoded: SuperWeaponInstance =
        save_codec::deserialize(&encoded).expect("deserialize SuperWeaponInstance");
    assert_eq!(decoded.stored_charges(), 7);
    assert_eq!(decoded.ready_shots(), 7);
}

fn test_rules() -> RuleSet {
    let ini = crate::sim::arena_fixture::clear_ground_ini(
        "[InfantryTypes]\n[VehicleTypes]\n[AircraftTypes]\n\
        [BuildingTypes]\n0=LAB\n1=SILO\n\
        [LAB]\nStrength=1000\nSuperWeapon=RevealSpecial\n\
        [SILO]\nStrength=1000\nSuperWeapon=RevealSpecial\nSuperWeaponPerBuilding=yes\n\
        [SuperWeaponTypes]\n0=RevealSpecial\n\
        [RevealSpecial]\nType=PsychicReveal\nRechargeTime=1\nIsPowered=no\n",
    );
    let art = IniFile::from_str("[LAB]\nFoundation=1x1\n[SILO]\nFoundation=1x1\n");
    RuleSet::from_ini_with_fixed_art_for_test(&ini, &art).unwrap()
}

fn setup_three_faction_world(rules: &RuleSet) -> Simulation {
    let mut sim = Simulation::with_seed(42);
    intern_rule_type_ids(&mut sim.interner, rules);
    sim.resolve_type_handles(rules);

    let player = sim.interner.intern(PLAYER);
    let ally = sim.interner.intern(ALLY);
    let enemy = sim.interner.intern(ENEMY);

    sim.houses
        .register(HouseState::new(player, 0, None, true, 5000, 10));
    sim.houses
        .register(HouseState::new(ally, 0, None, false, 5000, 10));
    sim.houses
        .register(HouseState::new(enemy, 1, None, false, 5000, 10));

    for house in [player, ally, enemy] {
        construct_house_supers(
            &mut sim.interner,
            &mut sim.native_unique_ids,
            &mut sim.super_weapons,
            sim.session.binary_frame(),
            rules,
            house,
            false,
        );
    }

    // Ally PLAYER <-> ALLY, hostile to ENEMY (HouseAllianceMap stores normalized uppercase keys).
    let p_key = PLAYER.to_ascii_uppercase();
    let a_key = ALLY.to_ascii_uppercase();
    let e_key = ENEMY.to_ascii_uppercase();
    let mut map = crate::map::houses::HouseAllianceMap::default();
    map.insert(
        p_key.clone(),
        [p_key.clone(), a_key.clone()].into_iter().collect(),
    );
    map.insert(a_key.clone(), [a_key, p_key].into_iter().collect());
    map.insert(e_key.clone(), [e_key].into_iter().collect());
    sim.house_alliances = crate::sim::house_diplomacy::HouseAlliances::new(map);
    assert!(sim.house_alliances.is_allied(&sim.interner, player, ally));
    assert!(!sim.house_alliances.is_allied(&sim.interner, player, enemy));

    sim.session.game_options_mut_for_test().super_weapons = true;
    sim.map.resolved_terrain = Some(crate::map::resolved_terrain::test_grid(32, 32, |x, y| {
        super::cell_receiver_tests::test_terrain_cell(x, y)
    }));
    sim.set_playfield_bounds_for_test(Some(super::cell_receiver_tests::test_playfield_bounds()));
    crate::sim::arena_fixture::supply_native_map(&mut sim);
    sim.set_debug_session_context(DebugSessionContext::Offline);
    sim
}

#[test]
fn stockpile_banks_ready_charges_and_firing_preserves_background_recharge() {
    let rules = test_rules();
    let sw = rules.super_weapon(REVEAL).unwrap();
    let mut interner = StringInterner::new();
    let type_id = interner.intern(REVEAL);
    let owner = interner.intern(PLAYER);

    let mut inst = SuperWeaponInstance::new(type_id, owner, 0);
    inst.set_is_active_for_test(true);
    inst.set_recharge_time_for_test(100);
    inst.set_is_ready_for_test(true);
    inst.store_charge_timer(CdTimer::started(100, 0));

    // Banking with cap = 3 converts ready -> stored_charges=1 and restarts background recharge at 100.
    assert!(inst.try_bank_stockpile(sw, 3, 100));
    assert_eq!(inst.stored_charges(), 1);
    assert!(!inst.is_ready());
    assert_eq!(inst.charge_remaining(100), 100);
    assert!(inst.can_fire(sw));
    assert!(inst.click_fire_admits());
    assert_eq!(inst.ready_shots(), 1);

    // Advance background timer to 50% (frame 150 -> 50 frames left), then bank a second ready shot.
    inst.set_is_ready_for_test(true);
    assert!(inst.try_bank_stockpile(sw, 3, 200));
    assert_eq!(inst.stored_charges(), 2);
    assert!(!inst.is_ready());
    assert_eq!(inst.charge_remaining(200), 100);

    // At frame 260, background recharge has 40 frames left. Firing MUST consume 1 banked charge
    // WITHOUT resetting those 40 frames of background progress!
    assert_eq!(inst.charge_remaining(260), 40);
    inst.finish_click_fire(sw, 260);
    assert_eq!(inst.stored_charges(), 1);
    assert_eq!(
        inst.charge_remaining(260),
        40,
        "firing a banked charge must NOT reset active background recharge"
    );
    assert!(inst.can_fire(sw));

    // Fire the last banked charge at frame 270 (30 frames left). Still keeps background timer!
    assert_eq!(inst.charge_remaining(270), 30);
    inst.finish_click_fire(sw, 270);
    assert_eq!(inst.stored_charges(), 0);
    assert_eq!(inst.charge_remaining(270), 30);
    assert!(
        !inst.can_fire(sw),
        "no stored charges and not ready => unfireable"
    );

    // Once background timer finishes (is_ready = true, stored_charges = 0), firing consumes
    // ready and restarts recharge normally.
    inst.set_is_ready_for_test(true);
    inst.store_charge_timer(CdTimer::started(300, 0));
    assert!(inst.can_fire(sw));
    inst.finish_click_fire(sw, 300);
    assert!(!inst.is_ready());
    assert_eq!(inst.stored_charges(), 0);
    assert_eq!(inst.charge_remaining(300), 100);
}

#[test]
fn stockpile_stops_banking_at_cap_and_zero_cap_is_inactive() {
    let rules = test_rules();
    let sw = rules.super_weapon(REVEAL).unwrap();
    let mut interner = StringInterner::new();
    let type_id = interner.intern(REVEAL);
    let owner = interner.intern(PLAYER);

    let mut inst = SuperWeaponInstance::new(type_id, owner, 0);
    inst.set_is_active_for_test(true);
    inst.set_recharge_time_for_test(60);
    inst.set_is_ready_for_test(true);

    // Cap 0 does not bank.
    assert!(!inst.try_bank_stockpile(sw, 0, 10));
    assert_eq!(inst.stored_charges(), 0);
    assert!(inst.is_ready());

    // Cap 3 banks up to 3; the third bank brings the total to exactly 3 shots.
    for expected in 1..=3 {
        inst.set_is_ready_for_test(true);
        assert!(inst.try_bank_stockpile(sw, 3, 10 + u32::from(expected)));
        assert_eq!(inst.stored_charges(), expected);
    }
    assert!(!inst.is_ready());
    assert_eq!(inst.ready_shots(), 3, "cap 3 holds exactly 3 ready shots");
    // A 4th readiness is refused while the bank is full.
    inst.set_is_ready_for_test(true);
    assert!(!inst.try_bank_stockpile(sw, 3, 50));
    assert_eq!(inst.stored_charges(), 3);
}

#[test]
fn full_stockpile_holds_exactly_cap_shots_and_resumes_recharge_after_firing() {
    let rules = test_rules();
    let mut sim = setup_three_faction_world(&rules);
    let player = sim.interner.get(PLAYER).unwrap();
    let sw_id = sim.interner.get(REVEAL).unwrap();
    sim.spawn_object_at_height("LAB", PLAYER, 5, 10, 0, 0, &rules)
        .unwrap();
    sim.recheck_house_tech_tree(player, &rules, &mut Default::default());
    {
        let inst = sim.super_weapons.instance_mut(&player, &sw_id).unwrap();
        inst.set_recharge_time_for_test(10);
        inst.store_charge_timer(CdTimer::started(0, 10));
        inst.set_is_ready_for_test(false);
    }
    sim.debug_tools.set_cheat_flags_for_test(CheatFlags {
        sw_charge_cap: 3,
        ..Default::default()
    });
    // Far longer than 4 recharges: the bank must top out at exactly cap shots.
    for frame in 1..=80_u32 {
        sim.session.set_binary_frame_for_test(frame);
        tick_house_superweapon_instances(&mut sim, &rules, player, &mut Default::default());
    }
    let inst = &sim.super_weapons[&player][&sw_id];
    assert_eq!(inst.stored_charges(), 3);
    assert!(!inst.is_ready(), "a full bank leaves no extra ready shot");
    assert_eq!(inst.ready_shots(), 3);

    // Firing one shot drops below the cap: the recharge resumes at once and the
    // bank refills to exactly 3 again.
    {
        let sw = rules.super_weapon(REVEAL).unwrap();
        let inst = sim.super_weapons.instance_mut(&player, &sw_id).unwrap();
        inst.finish_click_fire(sw, 80);
        assert_eq!(inst.stored_charges(), 2);
        assert_eq!(inst.ready_shots(), 2);
    }
    for frame in 81..=140_u32 {
        sim.session.set_binary_frame_for_test(frame);
        tick_house_superweapon_instances(&mut sim, &rules, player, &mut Default::default());
    }
    let inst = &sim.super_weapons[&player][&sw_id];
    assert_eq!(inst.stored_charges(), 3);
    assert!(!inst.is_ready());
    assert_eq!(inst.ready_shots(), 3);
}

#[test]
fn three_faction_cooldown_rates_scale_and_disable_independently() {
    let rules = test_rules();
    let mut sim = setup_three_faction_world(&rules);
    let player = sim.interner.get(PLAYER).unwrap();
    let ally = sim.interner.get(ALLY).unwrap();
    let enemy = sim.interner.get(ENEMY).unwrap();
    let sw_id = sim.interner.get(REVEAL).unwrap();

    // Grant LAB to all 3 factions with 100-frame recharge.
    for (house_name, x) in [(PLAYER, 5), (ALLY, 10), (ENEMY, 15)] {
        sim.spawn_object_at_height("LAB", house_name, x, 10, 0, 0, &rules)
            .unwrap();
        let hid = sim.interner.get(house_name).unwrap();
        sim.recheck_house_tech_tree(hid, &rules, &mut Default::default());
        let inst = sim.super_weapons.instance_mut(&hid, &sw_id).unwrap();
        inst.set_recharge_time_for_test(100);
        inst.store_charge_timer(CdTimer::started(0, 100));
        inst.set_is_ready_for_test(false);
    }

    // Player = 4x (3), Ally = 0.5x (1), Enemy = Disabled (0).
    let flags = CheatFlags {
        sw_player_rate: 3, // 4x
        sw_ally_rate: 1,   // 0.5x
        sw_enemy_rate: 0,  // Disabled
        sw_charge_cap: 3,
        ..Default::default()
    };
    sim.debug_tools.set_cheat_flags_for_test(flags);

    assert_eq!(sw_cooldown_rate_for(&sim, player), SwCooldownRate::Fast4x);
    assert_eq!(sw_cooldown_rate_for(&sim, ally), SwCooldownRate::Half);
    assert_eq!(sw_cooldown_rate_for(&sim, enemy), SwCooldownRate::Disabled);

    // Step 20 ticks (frames 1..=20).
    for frame in 1..=20_u32 {
        sim.session.set_binary_frame_for_test(frame);
        for house in [player, ally, enemy] {
            tick_house_superweapon_instances(&mut sim, &rules, house, &mut Default::default());
        }
    }

    let p_rem = sim.super_weapons[&player][&sw_id].charge_remaining(20);
    let a_rem = sim.super_weapons[&ally][&sw_id].charge_remaining(20);
    let e_rem = sim.super_weapons[&enemy][&sw_id].charge_remaining(20);

    // Player at 4x: 20 ticks * 4 = 80 frames deducted -> 20 remaining.
    assert_eq!(
        p_rem, 20,
        "player 4x cooldown should advance 80 frames in 20 ticks"
    );
    // Ally at 0.5x: 10 odd frames advance -> 90 remaining.
    assert_eq!(
        a_rem, 90,
        "ally 0.5x cooldown should advance 10 frames in 20 ticks"
    );
    // Enemy disabled: 0 frames deducted -> 100 remaining.
    assert_eq!(
        e_rem, 100,
        "enemy disabled cooldown must stay frozen at 100"
    );

    // Step 5 more ticks (frames 21..=25): player reaches 0 and auto-banks charge #1!
    for frame in 21..=25_u32 {
        sim.session.set_binary_frame_for_test(frame);
        tick_house_superweapon_instances(&mut sim, &rules, player, &mut Default::default());
    }
    let p_inst = &sim.super_weapons[&player][&sw_id];
    assert_eq!(
        p_inst.stored_charges(),
        1,
        "player should auto-bank 1 charge on expiry"
    );
    assert!(
        !p_inst.is_ready(),
        "background recharge immediately restarted"
    );
    assert_eq!(p_inst.charge_remaining(25), 100);

    // A charged enemy superweapon must not launch while 敌方AI is 禁用, even by a
    // direct fire call (Brutal VERA Commander / scripted triggers); it fires once
    // the rate is back to 1x.
    {
        let inst = sim.super_weapons.instance_mut(&enemy, &sw_id).unwrap();
        inst.set_is_ready_for_test(true);
    }
    assert!(!sim.fire_super_weapon(
        &rules,
        enemy,
        sw_id,
        (10, 10),
        None,
        &mut Default::default(),
        true
    ));
    assert!(
        sim.super_weapons[&enemy][&sw_id].is_ready(),
        "disabled AI keeps its charge"
    );
    sim.debug_tools.set_cheat_flags_for_test(CheatFlags {
        sw_player_rate: 3,
        sw_ally_rate: 1,
        sw_enemy_rate: 2,
        sw_charge_cap: 3,
        ..Default::default()
    });
    assert!(sim.fire_super_weapon(
        &rules,
        enemy,
        sw_id,
        (10, 10),
        None,
        &mut Default::default(),
        true
    ));
}

#[test]
fn superweapon_and_dominator_save_codec_layouts_include_singleplayer_persistence_fields() {
    let sw_layout = crate::util::save_codec::layout::describe::<super::SuperWeaponInstance>()
        .expect("describe SuperWeaponInstance");
    assert!(
        sw_layout.contains("paid_selection_spent_ready"),
        "SuperWeaponInstance save_codec layout must persist paid_selection_spent_ready: {sw_layout}"
    );
    assert!(
        sw_layout.contains("stored_charges"),
        "SuperWeaponInstance save_codec layout must persist stored_charges: {sw_layout}"
    );

    let dom_layout = crate::util::save_codec::layout::describe::<
        super::psychic_dominator::PsychicDominatorState,
    >()
    .expect("describe PsychicDominatorState");
    assert!(
        dom_layout.contains("more"),
        "PsychicDominatorState save_codec layout must persist extra runtime slots: {dom_layout}"
    );
}

#[test]
fn offline_trainer_raises_concurrent_lightning_storm_cap_for_formation_salvos() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let ini = crate::sim::arena_fixture::clear_ground_ini(
        "[InfantryTypes]\n[VehicleTypes]\n[AircraftTypes]\n\
        [BuildingTypes]\n0=GAWEAT\n\
        [SuperWeaponTypes]\n0=LightningStormSpecial\n\
        [GAWEAT]\nStrength=1000\nCost=5000\nOwner=Americans\nSuperWeapon=LightningStormSpecial\n\
        [LightningStormSpecial]\nName=Lightning Storm\nType=LightningStorm\nRechargeTime=1\n\
        Action=LightningStorm\nIsPowered=false\nSW.Deferment=15\nLightning.Duration=90\n",
    );
    let art = IniFile::from_str("[GAWEAT]\nFoundation=1x1\n");
    let processed = crate::rules::native_processing::RulesLayerStack::new(ini)
        .process_with_fixed_art(&art)
        .unwrap();
    let rules = RuleSet::from_processed_rules(&processed).unwrap();
    assert!(rules.ares_form());
    assert_eq!(
        rules.general.lightning_storm_max_concurrent, 1,
        "vanilla rules default must stay 1"
    );

    let mut sim = Simulation::with_seed(88);
    intern_rule_type_ids(&mut sim.interner, &rules);
    sim.resolve_type_handles(&rules);
    let player = sim.interner.intern(PLAYER);
    sim.houses
        .register(HouseState::new(player, 0, None, true, 5000, 10));
    construct_house_supers(
        &mut sim.interner,
        &mut sim.native_unique_ids,
        &mut sim.super_weapons,
        sim.session.binary_frame(),
        &rules,
        player,
        false,
    );
    sim.session.game_options_mut_for_test().super_weapons = true;
    sim.map.resolved_terrain = Some(crate::map::resolved_terrain::test_grid(32, 32, |x, y| {
        super::cell_receiver_tests::test_terrain_cell(x, y)
    }));
    sim.set_playfield_bounds_for_test(Some(super::cell_receiver_tests::test_playfield_bounds()));
    crate::sim::arena_fixture::supply_native_map(&mut sim);
    sim.set_debug_session_context(DebugSessionContext::Offline);
    sim.session.set_binary_frame_for_test(100);

    sim.spawn_object_at_height("GAWEAT", PLAYER, 5, 5, 0, 0, &rules)
        .unwrap();
    sim.recheck_house_tech_tree(player, &rules, &mut Default::default());
    let sw_id = sim.interner.get("LightningStormSpecial").unwrap();

    // Non-offline / Network sessions enforce retail cap == 1; default Offline unseals >= 256.
    sim.set_debug_session_context(DebugSessionContext::Network);
    assert_eq!(super::effective_concurrent_storm_cap(&sim, &rules), 1);
    sim.set_debug_session_context(DebugSessionContext::Offline);
    assert!(super::effective_concurrent_storm_cap(&sim, &rules) >= 256);

    // Enabling stockpile cap raises effective concurrent storm cap and allows
    // `SuperweaponsReady` to top up banked charges and fire a 5-storm formation.
    sim.debug_tools.set_cheat_flags_for_test(CheatFlags {
        sw_charge_cap: 10,
        ..Default::default()
    });
    assert!(super::effective_concurrent_storm_cap(&sim, &rules) >= 256);

    {
        let sw = rules.super_weapon("LightningStormSpecial").unwrap();
        let inst = sim.super_weapons.instance_mut(&player, &sw_id).unwrap();
        inst.debug_charge_full(sw, 100);
        inst.debug_fill_stockpile(sw, 10);
        assert_eq!(inst.stored_charges(), 10);
        assert_eq!(inst.ready_shots(), 10);
    }

    let targets = [(10, 10), (16, 10), (22, 10), (16, 16), (22, 16)];
    for &cell in &targets {
        assert!(
            sim.fire_super_weapon(
                &rules,
                player,
                sw_id,
                cell,
                None,
                &mut Default::default(),
                false
            ),
            "concurrent Lightning Storm launch at {cell:?} must succeed"
        );
    }
    assert_eq!(
        sim.lightning_storm.count_occupied(),
        5,
        "all 5 concurrent Lightning Storms must occupy independent storm slots"
    );
    assert_eq!(
        sim.super_weapons[&player][&sw_id].stored_charges(),
        5,
        "5 of 10 banked charges should be consumed"
    );

    // Network session must always revert to vanilla cap == 1.
    sim.set_debug_session_context(DebugSessionContext::Network);
    assert_eq!(super::effective_concurrent_storm_cap(&sim, &rules), 1);
}

#[test]
fn default_offline_multi_nuclear_silos_maintain_independent_cooldowns() {
    let ini = crate::sim::arena_fixture::clear_ground_ini(
        "[InfantryTypes]\n[VehicleTypes]\n[AircraftTypes]\n\
         [SuperWeaponTypes]\n\
         0=NuclearSpecial\n\
         [BuildingTypes]\n\
         0=NAMISL\n\
         [NAMISL]\n\
         SuperWeapon=NuclearSpecial\n\
         NukeSilo=yes\n\
         Strength=1000\n\
         [NuclearSpecial]\n\
         RechargeTime=5\n\
         Type=MultiMissile\n\
         Action=Nuke\n\
         WeaponType=NukePayload\n\
         IsPowered=no\n\
         [NukePayload]\n\
         Damage=1000\n\
         Range=30\n\
         Projectile=InvisibleLow\n\
         Warhead=NUKE\n\
         [InvisibleLow]\n\
         Inviso=yes\n\
         [NUKE]\n\
         Spread=6\n\
         Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n",
    );
    let art = IniFile::from_str("[NAMISL]\nFoundation=1x1\n");
    let rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art).unwrap();

    let mut sim = setup_three_faction_world(&rules);
    let player = sim.interner.intern(PLAYER);
    sim.session.set_binary_frame_for_test(100);

    // Build silo #1 at frame 100 (zero cheat switches touched!).
    let silo1 = sim
        .spawn_object_at_height("NAMISL", PLAYER, 6, 6, 0, 0, &rules)
        .unwrap();
    sim.recheck_house_tech_tree(player, &rules, &mut Default::default());
    let sw_id = sim.interner.get("NuclearSpecial").unwrap();
    // Single silo keeps stock house timer (`charge_owner == None`).
    assert_eq!(sim.super_weapons[&player][&sw_id].charge_owner(), None);

    // Advance 1000 frames, then capture/spawn silo #2 at frame 1100.
    sim.session.set_binary_frame_for_test(1100);
    let silo2 = sim
        .spawn_object_at_height("NAMISL", PLAYER, 12, 6, 0, 0, &rules)
        .unwrap();
    sim.recheck_house_tech_tree(player, &rules, &mut Default::default());

    let rem1 = sim.super_weapons[&player][&sw_id]
        .building_charge_remaining(silo1, 1100)
        .expect("silo #1 independent charge timer");
    let rem2 = sim.super_weapons[&player][&sw_id]
        .building_charge_remaining(silo2, 1100)
        .expect("silo #2 independent charge timer");
    assert!(
        rem1 + 900 <= rem2,
        "silo #1 ({rem1}) must preserve its 1000-frame head start over newly built silo #2 ({rem2})"
    );
}
