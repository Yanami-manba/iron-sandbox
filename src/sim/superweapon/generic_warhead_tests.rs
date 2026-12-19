//! Synthetic Ares regression scenes through the existing command/combat owners.
//! Expected outcomes are behavior checks, not captured native-execution goldens.

use super::*;
use crate::rules::ini_parser::IniFile;
use crate::rules::native_processing::RulesLayerStack;
use crate::sim::building_art::open_super_weapon_anims;
use crate::sim::building_art::update_super_weapon_anims;
use crate::sim::command::Command;
use crate::sim::superweapon::SuperWeaponInstance;
use crate::sim::world::FrameEffects;
use crate::sim::world::intern_rule_type_ids;

const RULES: &str = "\
[SuperWeaponTypes]
0=Strike
[Strike]
Type=GenericWarhead
SW.Warhead=Payload
SW.Damage=75
RechargeTime=1
IsPowered=no
[BuildingTypes]
0=LAUNCHER
1=TARGET
[LAUNCHER]
Strength=200
Armor=wood
SuperWeapon=Strike
[TARGET]
Strength=200
Armor=wood
[Payload]
CellSpread=1.5
PercentAtMax=1
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
";
const ART: &str = "[LAUNCHER]\nFoundation=1x1\n[TARGET]\nFoundation=1x1\n";

fn common_presentation_layers(visibility: &str) -> RulesLayerStack {
    let mut base = crate::sim::arena_fixture::clear_ground_ini(RULES);
    base.merge(&IniFile::from_str(&format!(
        "[Animations]\n0=INVOKE\n[Strike]\nSW.Animation=INVOKE\nSW.AnimationHeight=-9\n\
         SW.AnimationVisibility={visibility}\nSW.Sound=Launch\n"
    )));
    RulesLayerStack::new(base)
}

fn common_presentation_rules(layers: &RulesLayerStack) -> RuleSet {
    let art = IniFile::from_str(&format!("{ART}[INVOKE]\nEnd=4\nRate=1\n"));
    let processed = layers.process_with_fixed_art(&art).unwrap();
    let mut rules = RuleSet::from_processed_rules(&processed).unwrap();
    let sounds = crate::rules::sound_ini::SoundRegistry::from_ini(&IniFile::from_str(
        "[SoundList]\n0=Launch\n[Launch]\nSounds=launch\n",
    ));
    rules.bind_type_sound_references(processed.ini(), &sounds);
    let mut art = crate::rules::art_data::ArtRegistry::from_ini(&art);
    art.bind_anim_frame_count_for_test("INVOKE", 4);
    rules.install_art_data(art);
    rules
}

#[test]
fn ares_common_launch_visibility_snapshots_alliances_and_uniform_writes_replace_it() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let rules = common_presentation_rules(&common_presentation_layers("team"));
    let (mut sim, rules, owner, typ, _) = fixture_with_rules(rules, "Russians");
    let enemy = sim.interner.get("Americans").unwrap();
    let ally = sim.interner.intern("ViewerAlly");
    sim.houses
        .register(crate::sim::house_state::HouseState::new(
            ally, 0, None, false, 0, 10,
        ));
    sim.house_alliances_mut_for_test().insert(
        "RUSSIANS".to_owned(),
        std::collections::BTreeSet::from(["VIEWERALLY".to_owned()]),
    );
    assert!(fire(&mut sim, &rules, owner, typ, (15, 15)));
    let id = sim
        .anims()
        .find(|(_, anim)| sim.interner.resolve(anim.type_id()) == "INVOKE")
        .map(|(id, _)| *id)
        .unwrap();
    let anim = sim.anim(id).unwrap();
    assert!(!anim.hidden_for(Some(owner)) && !anim.hidden_for(Some(ally)));
    assert!(anim.hidden_for(Some(enemy)) && anim.hidden_for(None));
    let bytes = crate::util::save_codec::serialize(anim).unwrap();
    let saved: crate::sim::anim_class::AnimObject =
        crate::util::save_codec::deserialize(&bytes).unwrap();
    assert!(!saved.hidden_for(Some(ally)) && saved.hidden_for(Some(enemy)));
    sim.house_alliances_mut_for_test().clear();
    assert!(
        !sim.anim(id).unwrap().hidden_for(Some(ally)),
        "visibility is a spawn-time snapshot"
    );
    assert!(sim.substrate.set_anim_hidden(id, false));
    assert!(!sim.anim(id).unwrap().hidden_for(Some(enemy)));
    assert!(!sim.anim(id).unwrap().hidden_for(None));
}

fn rules(extra: &str) -> RuleSet {
    let mut ini = crate::sim::arena_fixture::clear_ground_ini(RULES);
    ini.merge(&IniFile::from_str(extra));
    RuleSet::from_ini_with_fixed_art_for_test(&ini, &IniFile::from_str(ART)).unwrap()
}

fn fixture(extra: &str, owner_name: &str) -> (Simulation, RuleSet, InternedId, InternedId, u64) {
    let rules = rules(extra);
    fixture_with_rules(rules, owner_name)
}

fn fixture_with_rules(
    rules: RuleSet,
    owner_name: &str,
) -> (Simulation, RuleSet, InternedId, InternedId, u64) {
    let mut sim = crate::sim::arena_fixture::rival_arena(&rules, 17);
    intern_rule_type_ids(&mut sim.interner, &rules);
    sim.resolve_type_handles(&rules);
    let owner = sim.interner.intern(owner_name);
    let sw_type = sim.interner.intern("Strike");
    sim.spawn_object_at_height("LAUNCHER", owner_name, 6, 6, 0, 0, &rules)
        .unwrap();
    let target = sim
        .spawn_object_at_height("TARGET", "Americans", 15, 15, 0, 0, &rules)
        .unwrap();
    let mut instance = SuperWeaponInstance::new(sw_type, owner, 0);
    instance.is_active = true;
    instance.is_ready = true;
    instance.charge_start_tick = sim.session.binary_frame() as i32;
    instance.charge_duration = 900;
    sim.super_weapons
        .map_mut_for_test()
        .entry(owner)
        .or_default()
        .insert(sw_type, instance);
    (sim, rules, owner, sw_type, target)
}

fn fire(
    sim: &mut Simulation,
    rules: &RuleSet,
    owner: InternedId,
    sw_type: InternedId,
    cell: (u16, u16),
) -> bool {
    let owner_name = sim.interner.resolve(owner).to_owned();
    (sim.apply_command_with_overlays(
        crate::sim::command::CommandSender::Player(None),
        &owner_name,
        &Command::LaunchSuperWeapon {
            sw_type_id: sw_type,
            target_rx: cell.0,
            target_ry: cell.1,
        },
        rules,
        None,
        &mut FrameEffects::default(),
    ))
    .is_ok()
}

#[test]
fn ares_generic_warhead_one_time_consumption_survives_snapshot() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let (mut sim, rules, owner, sw_type, _) = fixture("", "Russians");
    sim.super_weapons
        .map_mut_for_test()
        .get_mut(&owner)
        .unwrap()
        .get_mut(&sw_type)
        .unwrap()
        .one_time = true;
    assert!(fire(&mut sim, &rules, owner, sw_type, (15, 15)));
    let bytes = crate::sim::snapshot::GameSnapshot::save(
        &sim,
        0,
        rules.simulation_config_hash(),
        "generic",
        0,
    );
    let mut restored = crate::sim::snapshot::GameSnapshot::load(&bytes)
        .unwrap()
        .sim;
    assert!(!restored.super_weapons[&owner][&sw_type].is_active);
    assert!(!restored.super_weapons[&owner][&sw_type].is_ready);
    assert!(!fire(&mut restored, &rules, owner, sw_type, (15, 15)));
}

/// Fourth native history pins count/frame writes and limit admission. This
/// scene joins the real command/area-damage owner to persistent launch history,
/// grant invalidation, and the unavailable building-Anim fallback.
#[test]
fn successful_ares_launch_history_limits_commands_survives_save_and_keeps_fallback_body() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let (mut sim, mut rules, owner, typ, target) = fixture("[Strike]\nSW.Shots=2\n", "Russians");
    let native = crate::test_fixture::json("tools/rules_oracle/ares_super_anims.json");
    let rows = native["availability_history"].as_array().unwrap();
    sim.session.set_binary_frame_for_test(9000);
    assert!(fire(&mut sim, &rules, owner, typ, (15, 15)));
    let first = &sim.super_weapons[&owner][&typ];
    assert_eq!(
        first.ares_launch_count as i64,
        rows[7]["counter"]["count"].as_i64().unwrap()
    );
    assert_eq!(
        first.ares_charge_origin_frame.unwrap() as i64,
        rows[7]["counter"]["last_frame"].as_i64().unwrap()
    );
    assert_eq!(sim.entities().get(target).unwrap().health.current(), 125);
    assert!(
        !fire(&mut sim, &rules, owner, typ, (15, 15)),
        "not ready does not count"
    );
    assert_eq!(sim.super_weapons[&owner][&typ].ares_launch_count, 1);
    let bytes = crate::sim::snapshot::GameSnapshot::save(
        &sim,
        0,
        rules.simulation_config_hash(),
        "ares-super-history",
        0,
    );
    let mut restored = crate::sim::snapshot::GameSnapshot::load(&bytes)
        .unwrap()
        .sim;
    crate::sim::arena_fixture::flat_ground(&mut restored, &rules);
    restored.restore_after_snapshot_load().unwrap();
    assert_eq!(
        crate::util::save_codec::serialize(&restored.super_weapons).unwrap(),
        crate::util::save_codec::serialize(&sim.super_weapons).unwrap()
    );
    let hash = restored.state_hash();
    restored
        .super_weapons
        .map_mut_for_test()
        .get_mut(&owner)
        .unwrap()
        .get_mut(&typ)
        .unwrap()
        .ares_launch_count = 0;
    assert_ne!(restored.state_hash(), hash);
    restored
        .super_weapons
        .map_mut_for_test()
        .get_mut(&owner)
        .unwrap()
        .get_mut(&typ)
        .unwrap()
        .ares_launch_count = 1;
    restored.session.set_binary_frame_for_test(9001);
    restored
        .super_weapons
        .map_mut_for_test()
        .get_mut(&owner)
        .unwrap()
        .get_mut(&typ)
        .unwrap()
        .is_ready = true;
    restored.houses.get_mut(&owner).unwrap().take_tech_recheck();
    assert!(fire(&mut restored, &rules, owner, typ, (15, 15)));
    let second = &restored.super_weapons[&owner][&typ];
    assert_eq!(
        second.ares_launch_count as i64,
        rows[8]["counter"]["count"].as_i64().unwrap()
    );
    assert_eq!(
        second.ares_charge_origin_frame.unwrap() as i64,
        rows[8]["counter"]["last_frame"].as_i64().unwrap()
    );
    assert!(restored.houses[&owner].tech_recheck_pending());
    assert!(!crate::sim::superweapon::super_weapon_available(
        &restored.substrate.entities,
        &restored.interner,
        &restored.session,
        &restored.houses,
        &restored.super_weapons,
        &rules,
        owner,
        "Strike"
    ));
    let hp = restored.entities().get(target).unwrap().health.current();
    assert!(!fire(&mut restored, &rules, owner, typ, (15, 15)));
    assert_eq!(
        restored.entities().get(target).unwrap().health.current(),
        hp
    );
    // Original scene has no attached Art body. Bind a synthetic registered
    // slot14 to check unavailable-Super fallback through the real slot owner.
    let art = IniFile::from_str(
        "[LAUNCHER]\nFoundation=1x1\nSuperAnim=RESTING\n[TARGET]\nFoundation=1x1\n[RESTING]\nEnd=1\n",
    );
    let mut ini = crate::sim::arena_fixture::clear_ground_ini(RULES);
    ini.merge(&IniFile::from_str(
        "[Strike]\nSW.Shots=2\n[Animations]\n0=RESTING\n",
    ));
    rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art).unwrap();
    rules.install_art_data(crate::rules::art_data::ArtRegistry::from_ini(&art));
    // Fixed-ART parsing registers the type; real AnimClass allocation also
    // needs asset bounds. A one-frame fixture is enough to observe the slot.
    rules.bind_anim_frame_count_for_test("RESTING", 1);
    intern_rule_type_ids(&mut restored.interner, &rules);
    let building = restored.houses[&owner].base_projection().buildings()[0];
    open_super_weapon_anims(
        restored.object_placement_scope_depth(),
        &mut restored.substrate,
        &mut restored.interner,
        &restored.building_upgrade_art_names,
        &mut restored.terrain_objects,
        &restored.ore_growth_config,
        &mut restored.ore_growth_state,
        &restored.session,
        &mut restored.scenario_rng,
        &mut restored.native_unique_ids,
        &mut restored.fog,
        &mut restored.lifecycle_test_events,
        &mut restored.sound_events,
        &mut restored.projectiles,
        &mut restored.waves,
        &restored.houses,
        &mut restored.expiry_listeners,
        &mut restored.map,
        &mut restored.dirty_cells,
        &restored.power_states,
        &restored.super_weapons,
        &mut restored.alpha_shapes,
        building,
        false,
        false,
        &rules,
    );
    let id = restored
        .entities()
        .get(building)
        .unwrap()
        .building_art
        .anim_slots()[14]
        .unwrap();
    assert_eq!(
        restored
            .interner
            .resolve(restored.anim(id).unwrap().type_id()),
        "RESTING"
    );
    update_super_weapon_anims(
        restored.object_placement_scope_depth(),
        &mut restored.substrate,
        &mut restored.interner,
        &restored.building_upgrade_art_names,
        &mut restored.terrain_objects,
        &restored.ore_growth_config,
        &mut restored.ore_growth_state,
        &restored.session,
        &mut restored.scenario_rng,
        &mut restored.native_unique_ids,
        &mut restored.fog,
        &mut restored.lifecycle_test_events,
        &mut restored.sound_events,
        &mut restored.projectiles,
        &mut restored.waves,
        &restored.houses,
        &mut restored.expiry_listeners,
        &mut restored.map,
        &mut restored.dirty_cells,
        &restored.power_states,
        &restored.super_weapons,
        &mut restored.alpha_shapes,
        building,
        &rules,
    );
    assert_eq!(
        restored
            .entities()
            .get(building)
            .unwrap()
            .building_art
            .anim_slots()[14],
        Some(id)
    );
}

#[test]
fn zero_damage_generic_warhead_installs_cloak_runtime_emp_and_sonar() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let extra = "\
[SuperWeaponTypes]
0=Strike
1=CloakRing
2=EmpPulseSw
[CloakRing]
Type=GenericWarhead
Action=Custom
Money.Amount=-800
SW.Warhead=CloakRingWH
SW.Damage=0
RechargeTime=1
IsPowered=no
[EmpPulseSw]
Type=GenericWarhead
Action=Custom
SW.Warhead=ZeroEmpWH
SW.Damage=0
RechargeTime=1
IsPowered=no
[CloakRingWH]
CellSpread=3
PercentAtMax=1
AffectsEnemies=no
AffectsAllies=yes
AttachEffect.Duration=750
AttachEffect.Cloakable=yes
Verses=100%,100%,100%,100%,100%,100%,0%,0%,0%,0%,0%
[ZeroEmpWH]
CellSpread=3
PercentAtMax=1
AffectsAllies=no
AffectsEnemies=yes
EMP.Duration=180
Sonar.Duration=120
EffectsRequireDamage=no
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[VehicleTypes]
0=TANKA
[TANKA]
Strength=300
Armor=heavy
Speed=6
Cloakable=no
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
[LAUNCHER]
SuperWeapons=CloakRing,EmpPulseSw
";
    let (mut sim, rules, owner, _, _) = fixture(extra, "Russians");
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .economy_mut()
        .set_credits_for_test(2000);
    let own_tank = sim
        .spawn_object_at_height("TANKA", "Russians", 10, 10, 0, 0, &rules)
        .unwrap();
    let foe_tank = sim
        .spawn_object_at_height("TANKA", "Americans", 20, 20, 0, 0, &rules)
        .unwrap();
    assert!(
        sim.entities().get(own_tank).unwrap().cloak().is_none(),
        "non-cloakable vehicle starts with no CloakRuntime"
    );

    for name in ["CloakRing", "EmpPulseSw"] {
        let sw_id = sim.interner.intern(name);
        let mut inst = SuperWeaponInstance::new(sw_id, owner, 0);
        inst.is_active = true;
        inst.is_ready = true;
        inst.charge_duration = 900;
        sim.super_weapons
            .map_mut_for_test()
            .entry(owner)
            .or_default()
            .insert(sw_id, inst);
    }

    let cloak_sw = sim.interner.get("CloakRing").unwrap();
    assert!(fire(&mut sim, &rules, owner, cloak_sw, (10, 10)));
    assert_eq!(sim.houses[&owner].economy().credits(), 1200);
    let tank_after = sim.entities().get(own_tank).unwrap();
    assert_eq!(tank_after.health.current(), 300);
    assert!(tank_after.cloak_attached());
    assert!(
        tank_after.cloak().is_some(),
        "AttachEffect.Cloakable=yes from SW.Damage=0 GenericWarhead must install CloakRuntime"
    );

    let emp_sw = sim.interner.get("EmpPulseSw").unwrap();
    assert!(fire(&mut sim, &rules, owner, emp_sw, (20, 20)));
    assert!(
        sim.entities().get(foe_tank).unwrap().emp_remaining() > 0,
        "SW.Damage=0 GenericWarhead with EMP.Duration must EMP hostile vehicle"
    );
    assert!(
        sim.entities()
            .get(foe_tank)
            .unwrap()
            .seldom
            .ares
            .sonar_timer
            .remaining(sim.session.binary_frame() as i32)
            > 0,
        "SW.Damage=0 GenericWarhead with Sonar.Duration and EffectsRequireDamage=no must set sonar timer"
    );
}

#[test]
fn paid_charge_drain_battery_deducts_on_activation_and_toggles_off_without_funds() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let extra = "\
[SuperWeaponTypes]
0=Strike
1=PaidBattery
[PaidBattery]
Type=Battery
Action=Custom
UseChargeDrain=yes
SW.ChargeToDrainRatio=0.25
Money.Amount=-800
Battery.Power=500
RechargeTime=1
IsPowered=no
[LAUNCHER]
SuperWeapon2=PaidBattery
";
    let (mut sim, rules, owner, _, _) = fixture(extra, "Russians");
    sim.houses
        .get_mut(&owner)
        .unwrap()
        .economy_mut()
        .set_credits_for_test(800);
    let bat_id = sim.interner.intern("PaidBattery");
    let mut inst = SuperWeaponInstance::new(bat_id, owner, 0);
    inst.is_active = true;
    inst.set_charged(
        rules.super_weapon("PaidBattery").unwrap(),
        sim.session.binary_frame(),
    );
    sim.super_weapons
        .map_mut_for_test()
        .entry(owner)
        .or_default()
        .insert(bat_id, inst);

    assert!(
        fire(&mut sim, &rules, owner, bat_id, (0, 0)),
        "paid UseChargeDrain Battery must activate when owner can afford Money.Amount"
    );
    assert_eq!(sim.houses[&owner].economy().credits(), 0);
    assert_eq!(sim.super_weapons[&owner][&bat_id].charge_drain_state(), 2);

    // Even with 0 credits remaining, toggling the active drain OFF must succeed.
    assert!(
        fire(&mut sim, &rules, owner, bat_id, (0, 0)),
        "active paid UseChargeDrain Battery must toggle off even with 0 credits"
    );
    assert_eq!(sim.super_weapons[&owner][&bat_id].charge_drain_state(), 1);
}

#[test]
fn plural_superweapons_autofire_unit_delivery_spawns_once_for_human_house() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let base = crate::sim::arena_fixture::clear_ground_ini(
        "\
[InfantryTypes]
0=MEDIC_UNIT
[MEDIC_UNIT]
Strength=100
Armor=none
Speed=4
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}
[BuildingTypes]
0=DEPOT_BLDG
[DEPOT_BLDG]
Strength=1000
Armor=wood
Powered=no
SuperWeapons=AutoMedicDelivery
[SuperWeaponTypes]
0=AutoMedicDelivery
[AutoMedicDelivery]
Type=UnitDelivery
Action=Custom
IsPowered=false
RechargeTime=.15
Range=1
SW.RequiresTarget=land
SW.FireIntoShroud=yes
SW.AITargeting=Self
SW.AIRequiresTarget=land
SW.UseAITargeting=true
SW.InitialReady=yes
SW.ManualFire=false
SW.AutoFire=true
SW.ShowCameo=false
SW.AllowAI=no
SW.Shots=1
Deliver.Types=MEDIC_UNIT,MEDIC_UNIT
",
    );
    let art = IniFile::from_str("[DEPOT_BLDG]\nFoundation=2x2\n");
    let processed = RulesLayerStack::new(base)
        .process_with_fixed_art(&art)
        .unwrap();
    let mut rules = RuleSet::from_processed_rules(&processed).unwrap();
    rules.install_art_data(crate::rules::art_data::ArtRegistry::from_ini(&art));

    let mut sim = crate::sim::arena_fixture::rival_arena(&rules, 23);
    intern_rule_type_ids(&mut sim.interner, &rules);
    sim.resolve_type_handles(&rules);
    let human = sim.interner.intern("Americans");
    sim.session.set_current_house_for_test(Some(human));
    sim.houses
        .get_mut(&human)
        .unwrap()
        .set_player_control_for_test(true);
    crate::sim::superweapon::construct_house_supers(
        &mut sim.interner,
        &mut sim.native_unique_ids,
        &mut sim.super_weapons,
        sim.session.binary_frame(),
        &rules,
        human,
        false,
    );
    let _depot = sim
        .spawn_object_at_height("DEPOT_BLDG", "Americans", 12, 12, 0, 0, &rules)
        .unwrap();
    crate::sim::superweapon::grant_provided_supers(
        &mut sim.substrate,
        &sim.interner,
        &sim.session,
        &sim.houses,
        &sim.power_states,
        &mut sim.super_weapons,
        &rules,
        human,
    );
    let sw_id = sim.interner.get("AutoMedicDelivery").unwrap();
    assert!(sim.super_weapons[&human][&sw_id].is_ready());

    crate::sim::superweapon::ai_fire::try_fire(
        &mut sim,
        &rules,
        human,
        None,
        &mut FrameEffects::default(),
    );
    assert_eq!(
        sim.super_weapons[&human][&sw_id].ares_launch_count, 1,
        "SW.AutoFire=true + SW.AllowAI=no must launch immediately for a human house"
    );
    // UnitDelivery defaults to a 20-frame SW.Deferment before spawning units.
    for _ in 0..22 {
        sim.advance_tick(&[], Some(&rules), None, None, 66);
    }
    let spawned = sim
        .entities()
        .values()
        .filter(|e| sim.interner.resolve(e.type_ref()) == "MEDIC_UNIT" && !e.in_limbo())
        .count();
    assert_eq!(
        spawned, 2,
        "SuperWeapons= auto-fire UnitDelivery must deliver both units for a human house"
    );
    assert_eq!(sim.super_weapons[&human][&sw_id].ares_launch_count, 1);
}

#[test]
fn ai_offensive_superweapon_vetoes_allied_base_and_rejects_in_place_ai_chronowarp() {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let extra = "\
[SuperWeaponTypes]
0=Strike
1=StormSw
2=SphereSw
3=WarpSw
[StormSw]
Type=LightningStorm
RechargeTime=1
IsPowered=no
[SphereSw]
Type=ChronoSphere
PreClick=yes
RechargeTime=1
IsPowered=no
[WarpSw]
Type=ChronoWarp
PostClick=yes
PreDependent=ChronoSphere
IsPowered=no
[BuildingTypes]
0=LAUNCHER
1=TARGET
2=CONYARD
[CONYARD]
Strength=1000
Armor=concrete
Cost=3000
Factory=BuildingType
";
    let art_extra = IniFile::from_str(&format!("{ART}[CONYARD]\nFoundation=2x2\n"));
    let mut ini = crate::sim::arena_fixture::clear_ground_ini(RULES);
    ini.merge(&IniFile::from_str(extra));
    let rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art_extra).unwrap();

    let (mut sim, rules, ai_helper, _, _) = fixture_with_rules(rules, "Russians");
    let enemy = sim.interner.get("Americans").unwrap();
    let ally = sim.interner.intern("AllyBase");
    sim.houses
        .register(crate::sim::house_state::HouseState::new(
            ally, 2, None, false, 5000, 10,
        ));
    sim.house_alliances_mut_for_test().insert(
        "RUSSIANS".to_owned(),
        std::collections::BTreeSet::from(["ALLYBASE".to_owned()]),
    );
    sim.houses
        .get_mut(&ai_helper)
        .unwrap()
        .set_enemy_house_for_test(Some(enemy));

    // High-value enemy ConYard sitting right next to an allied structure at (14, 15)
    // (and fixture's TARGET at (15, 15)) vs a lower-value enemy building far away at (28, 28).
    sim.spawn_object_at_height("TARGET", "AllyBase", 14, 15, 0, 0, &rules)
        .unwrap();
    sim.spawn_object_at_height("CONYARD", "Americans", 16, 15, 0, 0, &rules)
        .unwrap();
    sim.spawn_object_at_height("TARGET", "Americans", 28, 28, 0, 0, &rules)
        .unwrap();

    let storm_id = sim.interner.intern("StormSw");
    let mut storm_inst = SuperWeaponInstance::new(storm_id, ai_helper, 0);
    storm_inst.is_active = true;
    storm_inst.is_ready = true;
    storm_inst.charge_duration = 900;
    sim.super_weapons
        .map_mut_for_test()
        .entry(ai_helper)
        .or_default()
        .insert(storm_id, storm_inst);

    crate::sim::superweapon::ai_fire::try_fire(
        &mut sim,
        &rules,
        ai_helper,
        None,
        &mut FrameEffects::default(),
    );
    assert!(
        !sim.super_weapons[&ai_helper][&storm_id].is_ready,
        "AI helper must launch LightningStorm at the safe distant enemy target"
    );
    let (_, _, _, _, _, storm_cell, _) = sim.lightning_storm.globals_for_test();
    assert_eq!(
        storm_cell,
        (28, 28),
        "AI helper must veto enemy cluster near allied structure (14,15) and strike (28,28) instead"
    );

    // Also verify AI Chronosphere warp rejects source == destination.
    let sphere_id = sim.interner.intern("SphereSw");
    let warp_id = sim.interner.intern("WarpSw");
    for id in [sphere_id, warp_id] {
        let mut inst = SuperWeaponInstance::new(id, ai_helper, 0);
        inst.is_active = true;
        inst.is_ready = id == sphere_id;
        inst.charge_duration = 900;
        sim.super_weapons
            .map_mut_for_test()
            .entry(ai_helper)
            .or_default()
            .insert(id, inst);
    }
    assert!(sim.fire_super_weapon(
        &rules,
        ai_helper,
        sphere_id,
        (18, 18),
        None,
        &mut FrameEffects::default(),
        false,
    ));
    assert!(
        !sim.fire_super_weapon(
            &rules,
            ai_helper,
            warp_id,
            (18, 18),
            None,
            &mut FrameEffects::default(),
            false,
        ),
        "AI Chronosphere warp must reject in-place source == destination"
    );
}
