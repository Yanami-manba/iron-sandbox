// IronSandbox (2026-12-18) — GPLv3-only
//! High-concurrency headless simulation matrix (7 multi-terrain / multi-mechanism
//! scenarios with strict anomaly probes, positive/negative controls, and bit-exact
//! determinism checks) and full interface-level verification suite (6 end-to-end
//! API suites covering default-off cheats + lockstep isolation, dynamic AI
//! lifecycle + ownership transfer, exact strategic airdrop manifests, SW stockpile
//! fire/exhaustion + isolated reveal_map/TargetShrouded, Lv.5 step-by-step + tech
//! bypass + armory RP/slot/live-profile + independent 11 enemy mutations, and
//! zero-side-effect telemetry probe / structured error / inbox checks).
//!
//! 100% synthetic rules, zero third-party mod IDs, zero retail/mod assets.

use super::*;
use crate::map::bridge_facts::BRIDGE_FLAG_STRUCTURAL;
use crate::map::entities::EntityCategory;
use crate::map::resolved_terrain::NativeCellQuery;
use crate::rules::ini_parser::IniFile;
use crate::rules::ruleset::RuleSet;
use crate::rules::superweapon_targeting::TargetReject;
use crate::sim::ai_doctrine::{
    AiBeaconKind, AiBuildMode, AiDeployShieldHunter, AiDoctrinePreset, AiPresetExt, AiProdSpeed,
    AiRoleWeights, AiSpawnAllegiance, AiTacticalStyle, AiTechTempo,
};
use crate::sim::arena_fixture::{clear_ground_ini, flood, rival_arena_with_size};
use crate::sim::armory::{CommanderArmory, EnemyMutationFlags};
use crate::sim::house_state::HouseState;
use crate::sim::mission::MissionType;
use crate::sim::scenario_session::ScenarioGameMode;
use crate::sim::snapshot::GameSnapshot;
use crate::sim::world::{FrameEffects, path_grid_snapshot};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

const MATRIX_WEIGHTS: AiRoleWeights = AiRoleWeights {
    infantry: 25,
    light_armor: 25,
    heavy_armor: 30,
    artillery: 10,
    anti_air: 15,
    fighter: 15,
    bomber: 15,
    superweapon: 20,
};

static MATRIX_SHIELD_HUNTERS: [AiDeployShieldHunter; 1] = [AiDeployShieldHunter {
    attack_type: "SHLD_A",
    shield_type: "SHLD_B",
    engage_range_leptons: 2176,
    shield_hp_pct: 50,
}];
static MATRIX_KAMI: [&str; 1] = ["KAMI_BOAT"];

static MATRIX_NAVAL_EXT: AiPresetExt = AiPresetExt {
    deploy_shield_hunters: &MATRIX_SHIELD_HUNTERS,
    kamikaze_rush_units: &MATRIX_KAMI,
    ..AiPresetExt::EMPTY
};

static MATRIX_NAVAL_PRESET: AiDoctrinePreset = AiDoctrinePreset {
    id: "matrix_naval_preset",
    name_zh: "matrix_naval_preset",
    side_index: 0,
    country_hint: "",
    style: AiTacticalStyle::InfantryArmorCombined,
    tempo: AiTechTempo::T2Mid,
    preferred_units: &[],
    weights: MATRIX_WEIGHTS,
    attack_threshold: 4,
    ext: &MATRIX_NAVAL_EXT,
};

fn emit_json_artifact(env_var: &str, name: &str, payload: &serde_json::Value) {
    if let Ok(dir) = std::env::var(env_var) {
        let path = std::path::PathBuf::from(dir).join(format!("{name}.json"));
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let pretty = serde_json::to_string_pretty(payload).unwrap_or_default();
        std::fs::write(&path, pretty).expect("write test telemetry json artifact");
    }
}

fn synthetic_full_rules() -> RuleSet {
    synthetic_full_rules_with_extra("")
}

fn synthetic_full_rules_with_extra(extra_ini: &str) -> RuleSet {
    let base_ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\nHarvesterUnit=HARV\nFlightLevel=1200\nParachuteMaxFallRate=-3\nCrewEscape=1.0\n\
[Water]\nFoot=0%\nTrack=0%\nWheel=0%\nFloat=100%\nHover=100%\nAmphibious=100%\n\
[Guard]\nRate=.016\n\
[Area Guard]\nRate=.016\n\
[Attack]\nRate=.016\n\
[Move]\nRate=.016\n\
[Harvest]\nRate=.016\n\
[Warheads]\n0=SA\n1=AP\n2=NUKEWH\n\
[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[NUKEWH]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Inviso\n\
[Inviso]\nInviso=yes\nAG=yes\nAA=yes\n\
[Cannon]\nDamage=45\nROF=35\nRange=6\nSpeed=100\nProjectile=Inviso\nWarhead=AP\n\
[Rifle]\nDamage=20\nROF=25\nRange=5\nSpeed=100\nProjectile=Inviso\nWarhead=SA\n\
[AirMissile]\nDamage=75\nROF=40\nRange=7\nSpeed=100\nProjectile=Inviso\nWarhead=AP\n\
[SuperWeaponTypes]\n0=NukeSpecial\n1=ShroudCheckSW\n2=WeedSpecial\n\
[NukeSpecial]\nType=MultiMissile\nAction=Nuke\nRechargeTime=1\nIsPowered=no\nSW.FireIntoShroud=yes\n\
[ShroudCheckSW]\nType=GenericWarhead\nAction=Custom\nRechargeTime=1\nIsPowered=no\nSW.Warhead=AP\nSW.Damage=50\nSW.FireIntoShroud=no\n\
[WeedSpecial]\nType=GenericWarhead\nAction=Custom\nRechargeTime=1\nIsPowered=no\nSW.Warhead=AP\nSW.Damage=25\nUseWeeds=yes\nUseWeeds.Amount=10\n\
[InfantryTypes]\n0=E1\n1=GGI\n\
[VehicleTypes]\n0=AMCV\n1=HARV\n2=MTNK\n3=HTNK\n4=DEST\n5=HOVER_TR\n6=SHLD_A\n7=SHLD_B\n8=KAMI_BOAT\n9=TL11_UNIT\n10=TLNEG_UNIT\n11=LIMITED_UNIT\n\
[AircraftTypes]\n0=BEAG\n1=PDPLANE2\n\
[BuildingTypes]\n0=GACNST\n1=GAPOWR\n2=GAREFN\n3=GAWEAP\n4=GAPILE\n5=GAAIRC\n6=GAYARD\n7=GATECH\n8=GASILO\n9=GASHROUD\n10=GTURR\n11=CABHUT\n12=CIVRUIN\n\
[E1]\nStrength=125\nCost=200\nTechLevel=1\nOwner=Americans,Russians\nPrerequisite=GAPILE\nSpeed=4\nSight=7\nPrimary=Rifle\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[GGI]\nStrength=140\nCost=300\nTechLevel=2\nOwner=Americans,Russians\nPrerequisite=GAPILE\nSpeed=4\nSight=7\nPrimary=Cannon\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[AMCV]\nStrength=1000\nCost=3000\nTechLevel=10\nOwner=Americans,Russians\nSpeed=4\nSight=6\nDeploysInto=GACNST\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[HARV]\nStrength=800\nCost=1400\nTechLevel=1\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nHarvester=yes\nResourceGatherer=yes\nSpeed=4\nSight=5\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nStrength=350\nCost=700\nTechLevel=2\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nSpeed=7\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[HTNK]\nStrength=650\nCost=1400\nTechLevel=7\nOwner=Americans,Russians\nPrerequisite=GAWEAP,GATECH\nSpeed=5\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[DEST]\nStrength=600\nCost=1000\nTechLevel=3\nOwner=Americans,Russians\nPrerequisite=GAYARD\nNaval=yes\nSpeed=6\nSight=8\nSpeedType=Float\nPrimary=Cannon\nLocomotor={2BEA74E1-7CCA-11d3-BE14-00104B62A16C}\nMovementZone=Water\n\
[HOVER_TR]\nStrength=400\nCost=900\nTechLevel=2\nOwner=Americans,Russians\nPrerequisite=GAYARD\nPassengers=6\nSizeLimit=6\nSpeed=7\nSight=7\nSpeedType=Hover\nSurvivor.RookiePassengerChance=100\nSurvivor.VeteranPassengerChance=100\nSurvivor.ElitePassengerChance=100\nLocomotor={4A582742-9839-11d1-B709-00A024DDAFD1}\nMovementZone=AmphibiousDestroyer\n\
[SHLD_A]\nStrength=450\nCost=1200\nTechLevel=4\nOwner=Americans,Russians\nNaval=yes\nSpeed=7\nSight=8\nSpeedType=Float\nPrimary=Cannon\nAmmo=2\nDeploysInto=SHLD_B\nLocomotor={2BEA74E1-7CCA-11d3-BE14-00104B62A16C}\nMovementZone=Water\n\
[SHLD_B]\nStrength=450\nCost=1200\nTechLevel=4\nOwner=Americans,Russians\nNaval=yes\nSpeed=9\nSight=8\nSpeedType=Float\nUndeploysInto=SHLD_A\nLocomotor={2BEA74E1-7CCA-11d3-BE14-00104B62A16C}\nMovementZone=Water\n\
[KAMI_BOAT]\nStrength=200\nCost=500\nTechLevel=3\nOwner=Americans,Russians\nNaval=yes\nExplodes=yes\nSpeed=9\nSight=8\nSpeedType=Float\nPrimary=Cannon\nLocomotor={2BEA74E1-7CCA-11d3-BE14-00104B62A16C}\nMovementZone=Water\n\
[TL11_UNIT]\nStrength=500\nCost=1500\nTechLevel=11\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nSpeed=6\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[TLNEG_UNIT]\nStrength=500\nCost=1500\nTechLevel=-1\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nSpeed=6\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[LIMITED_UNIT]\nStrength=500\nCost=1000\nTechLevel=2\nBuildLimit=1\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nSpeed=6\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[BEAG]\nStrength=250\nCost=1200\nTechLevel=4\nOwner=Americans,Russians\nPrerequisite=GAAIRC\nSpeed=14\nPitchSpeed=1.1\nFlightLevel=1200\nFighter=yes\nLandable=yes\nSight=10\nPrimary=AirMissile\nAmmo=2\nAirportBound=yes\nDock=GAAIRC\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
[PDPLANE2]\nStrength=600\nCost=100\nTechLevel=-1\nOwner=Americans,Russians\nSpeed=16\nPitchSpeed=1.1\nFlightLevel=1200\nLandable=no\nSight=10\nPassengers=12\nSizeLimit=12\nAirportBound=no\nSelectable=no\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nStrength=2000\nCost=2500\nTechLevel=1\nOwner=Americans,Russians\nConstructionYard=yes\nFactory=BuildingType\nPower=200\n\
[GAPOWR]\nStrength=750\nCost=600\nTechLevel=1\nOwner=Americans,Russians\nPower=250\n\
[GAREFN]\nStrength=1000\nCost=2000\nTechLevel=1\nOwner=Americans,Russians\nRefinery=yes\nStorage=200\nPower=-50\nDockUnload=yes\n\
[GAWEAP]\nStrength=1000\nCost=2000\nTechLevel=2\nOwner=Americans,Russians\nPrerequisite=GAREFN\nFactory=UnitType\nPower=-50\n\
[GAPILE]\nStrength=800\nCost=500\nTechLevel=1\nOwner=Americans,Russians\nPrerequisite=GAPOWR\nFactory=InfantryType\nPower=-10\n\
[GAAIRC]\nStrength=800\nCost=1000\nTechLevel=3\nOwner=Americans,Russians\nPrerequisite=GAPOWR\nFactory=AircraftType\nHelipad=yes\nNumberOfDocks=4\nPower=-50\n\
[GAYARD]\nStrength=1200\nCost=1000\nTechLevel=2\nOwner=Americans,Russians\nPrerequisite=GAPOWR\nFactory=UnitType\nNaval=yes\nWaterBound=yes\nPower=-50\n\
[GATECH]\nStrength=900\nCost=2000\nTechLevel=6\nOwner=Americans,Russians\nPrerequisite=GAWEAP\nPower=-100\n\
[GASILO]\nStrength=1000\nCost=2500\nTechLevel=8\nOwner=Americans,Russians\nSuperWeapon=NukeSpecial\nSuperWeaponPerBuilding=yes\nPower=-100\n\
[GASHROUD]\nStrength=1000\nCost=2500\nTechLevel=8\nOwner=Americans,Russians\nSuperWeapon=ShroudCheckSW\nPower=-100\n\
[GTURR]\nStrength=500\nCost=600\nTechLevel=2\nOwner=Americans,Russians\nIsBaseDefense=yes\nPrimary=Cannon\nPower=-25\n\
[CABHUT]\nStrength=1000\nCost=500\nTechLevel=-1\nBridgeRepairHut=yes\n\
[CIVRUIN]\nStrength=200\nCost=100\nTechLevel=-1\nInsignificant=yes\n";
    let art = "\
[GACNST]\nFoundation=2x2\n[GAPOWR]\nFoundation=2x2\n[GAREFN]\nFoundation=3x2\n\
[GAWEAP]\nFoundation=3x2\n[GAPILE]\nFoundation=2x2\n[GAAIRC]\nFoundation=2x2\n\
[GAYARD]\nFoundation=2x2\n[GATECH]\nFoundation=2x2\n[GASILO]\nFoundation=2x2\n\
[GASHROUD]\nFoundation=2x2\n[GTURR]\nFoundation=1x1\n[CABHUT]\nFoundation=2x2\n[CIVRUIN]\nFoundation=1x1\n";
    let base_ini_file = if extra_ini.is_empty() {
        clear_ground_ini(base_ini)
    } else {
        let mut merged = clear_ground_ini(base_ini);
        merged.merge(&IniFile::from_str(extra_ini));
        crate::rules::tiberium_type::with_tiberium_image_slots(&merged)
    };
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let mut layers = crate::rules::native_processing::RulesLayerStack::new(base_ini_file);
    layers.push(
        crate::rules::native_processing::RulesLayerKind::Scenario,
        IniFile::from_str(""),
    );
    let processed = layers
        .process_with_fixed_art(&IniFile::from_str(art))
        .unwrap();
    let rules = RuleSet::from_processed_rules(&processed).unwrap();
    assert!(rules.ares_form(), "synthetic_full_rules must enable Ares rule processing");
    rules
}

fn step_sim(sim: &mut Simulation, rules: &RuleSet, ticks: usize) {
    for _ in 0..ticks {
        sim.apply_debug_tools(rules);
        let grid = path_grid_snapshot(&sim.map.path_grid).map(|g| (*g).clone());
        let cmds = sim.take_due_commands();
        sim.advance_tick(&cmds, Some(rules), grid.as_ref(), None, 33);
    }
}

fn setup_offline_arena(rules: &RuleSet, seed: u64, size: u16) -> (Simulation, InternedId) {
    let mut sim = rival_arena_with_size(rules, seed, size);
    sim.fog = crate::sim::vision::FogState::new(size, size);
    sim.map.overlay_grid = Some(crate::sim::overlay_grid::OverlayGrid::new(size, size));
    sim.set_debug_session_context(DebugSessionContext::Offline);
    sim.session.set_game_mode(ScenarioGameMode::Skirmish);
    sim.session.game_options_mut_for_test().super_weapons = true;
    sim.intern_rule_type_ids(rules);
    sim.resolve_type_handles(rules);
    let human = sim.interner.intern("Americans");
    sim.session.set_current_house_for_test(Some(human));
    if let Some(h) = sim.houses.get_mut(&human) {
        h.set_is_human_for_test(true);
    }
    sim.debug_tools.owner = Some(human);
    (sim, human)
}

// =============================================================================
// PART A: 7 High-Concurrency Multi-Scenario Headless Stress Matrix & Probes
// =============================================================================

#[test]
fn headless_matrix_1_land_battle_4v4_probes_and_determinism() {
    let rules = synthetic_full_rules();
    let run_once = || -> (Vec<u64>, serde_json::Value) {
        let t0 = Instant::now();
        let (mut sim, human) = setup_offline_arena(&rules, 101, 64);
        sim.debug_tools.sandbox_activated = true;
        sim.debug_tools.modified = true;
        sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Ultra4x;
        let russians = sim.interner.intern("Russians");
        sim.spawn_object("GACNST", "Americans", 4, 4, 0, &rules)
            .expect("spawn Americans GACNST");
        sim.spawn_object("GACNST", "Russians", 56, 56, 0, &rules)
            .expect("spawn Russians GACNST");
        if let Some(h) = sim.houses.get_mut(&russians) {
            h.economy_mut().add_credits(25_000);
        }

        let mut effects = FrameEffects::empty();
        // True 4v4: Americans + 3 allied AIs vs Russians + 3 enemy AIs (8 active participants).
        let anchors: [(u16, u16, bool); 6] = [
            (10, 12, true),
            (10, 30, true),
            (10, 46, true),
            (48, 12, false),
            (48, 30, false),
            (48, 46, false),
        ];
        let mut ai_ids = Vec::new();
        let mut initial_combat_ids = BTreeSet::new();
        let mut initial_aircraft_ids = BTreeSet::new();
        for (i, &(ax, ay, ally)) in anchors.iter().enumerate() {
            let name = if ally {
                format!("AllyLand_{i}")
            } else {
                format!("EnemyLand_{i}")
            };
            let hid = sim.interner.intern(&name);
            sim.houses.register(HouseState::new(
                hid,
                if ally { 0 } else { 1 },
                Some(human),
                false,
                25_000,
                10,
            ));
            if ally {
                sim.make_ally(human, hid, &rules, None, &mut effects, false);
                sim.make_ally(hid, human, &rules, None, &mut effects, false);
                sim.debug_tools.helper_ai_houses.push(hid);
            } else {
                sim.make_ally(russians, hid, &rules, None, &mut effects, false);
                sim.make_ally(hid, russians, &rules, None, &mut effects, false);
                sim.debug_tools.enemy_reinforcement_ai_houses.push(hid);
            }
            sim.spawn_object("GACNST", &name, ax, ay, 0, &rules)
                .expect("spawn AI GACNST");
            sim.spawn_object("GAPOWR", &name, ax + 3, ay, 0, &rules)
                .expect("spawn AI GAPOWR");
            sim.spawn_object("GAREFN", &name, ax, ay + 3, 0, &rules)
                .expect("spawn AI GAREFN");
            sim.spawn_object("GAWEAP", &name, ax + 4, ay + 3, 0, &rules)
                .expect("spawn AI GAWEAP");
            sim.spawn_object("GAPILE", &name, ax + 3, ay.saturating_sub(3), 0, &rules)
                .expect("spawn AI GAPILE");
            sim.spawn_object("GAAIRC", &name, ax.saturating_sub(3), ay, 0, &rules)
                .expect("spawn AI GAAIRC");
            for u in 0..5_u16 {
                let tid = sim
                    .spawn_object("MTNK", &name, ax.saturating_sub(2) + u, ay + 6, 0, &rules)
                    .expect("spawn AI MTNK");
                initial_combat_ids.insert(tid);
                let iid = sim
                    .spawn_object("E1", &name, ax.saturating_sub(2) + u, ay + 7, 0, &rules)
                    .expect("spawn AI E1");
                initial_combat_ids.insert(iid);
            }
            let aid = sim
                .spawn_object("BEAG", &name, ax.saturating_sub(3), ay, 0, &rules)
                .expect("spawn AI BEAG");
            initial_aircraft_ids.insert(aid);
            initial_combat_ids.insert(aid);
            ai_ids.push(hid);
        }
        assert_eq!(
            sim.houses.order().len(),
            8,
            "true 4v4 scenario must have exactly 8 active participant houses"
        );
        for i in 0..ai_ids.len() {
            for j in 0..ai_ids.len() {
                if i != j && anchors[i].2 == anchors[j].2 {
                    sim.make_ally(ai_ids[i], ai_ids[j], &rules, None, &mut effects, false);
                }
            }
        }

        let initial_entities = sim.entities().len();
        let mut seen_ids: BTreeSet<u64> = sim.entities().values().map(|e| e.stable_id()).collect();
        let mut last_new_entity_tick: BTreeMap<InternedId, u32> =
            ai_ids.iter().map(|&h| (h, 0u32)).collect();
        let mut max_build_inactivity_ticks: u32 = 0;
        let mut air_non_fire_ticks: BTreeMap<u64, u32> = BTreeMap::new();
        let mut max_air_full_ammo_non_fire_ticks: u32 = 0;
        let mut air_ammo_expenditures: u32 = 0;
        let mut air_prev_ammo: BTreeMap<u64, i32> = BTreeMap::new();
        let mut hashes = Vec::new();

        // Run a full 1,000 ticks (strictly past the 900-tick build-stall threshold!),
        // sampling EVERY tick so intervening aircraft shots or stalls can never escape detection.
        let ai_id_set: BTreeSet<InternedId> = ai_ids.iter().copied().collect();
        let mut ai_newly_produced: u64 = 0;
        for tick in 1..=1000_u32 {
            step_sim(&mut sim, &rules, 1);
            if matches!(tick, 250 | 500 | 750 | 1000) {
                hashes.push(sim.state_hash());
            }
            for e in sim.entities().values() {
                let id = e.stable_id();
                if seen_ids.insert(id) && ai_id_set.contains(&e.owner()) {
                    ai_newly_produced += 1;
                    if let Some(slot) = last_new_entity_tick.get_mut(&e.owner()) {
                        *slot = tick;
                    }
                }
                if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                    continue;
                }
                let tname = sim.interner.resolve(e.type_ref());
                if tname == "BEAG"
                    && let Some(ammo) = e.ammo()
                {
                    let cur = ammo.current();
                    if let Some(&prev) = air_prev_ammo.get(&id)
                        && cur < prev
                    {
                        air_ammo_expenditures += 1;
                        air_non_fire_ticks.insert(id, 0);
                    }
                    air_prev_ammo.insert(id, cur);
                    // Measure continuous full-ammo non-firing ticks every single tick!
                    if ammo.max() > 0
                        && cur == ammo.max()
                        && e.attack_target.target().is_some()
                    {
                        let c = air_non_fire_ticks.entry(id).or_insert(0);
                        *c += 1;
                        max_air_full_ammo_non_fire_ticks =
                            max_air_full_ammo_non_fire_ticks.max(*c);
                    } else {
                        air_non_fire_ticks.remove(&id);
                    }
                }
            }
            if tick % 10 == 0 {
                for &hid in &ai_ids {
                    let rich_and_alive = sim
                        .houses
                        .get(&hid)
                        .is_some_and(|h| !h.is_defeated() && h.economy().credits() >= 5_000);
                    if rich_and_alive {
                        let gap = tick.saturating_sub(
                            last_new_entity_tick.get(&hid).copied().unwrap_or(0),
                        );
                        max_build_inactivity_ticks = max_build_inactivity_ticks.max(gap);
                    }
                }
            }
        }

        let initial_casualties = initial_combat_ids
            .iter()
            .filter(|&&id| {
                !sim.entities()
                    .get(id)
                    .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying())
            })
            .count();
        let newly_produced_entities = ai_newly_produced as usize;

        let metrics = serde_json::json!({
            "scenario": "headless_matrix_1_land_battle_4v4_1000ticks",
            "participants": sim.houses.order().len(),
            "ticks": 1000,
            "wall_ms": t0.elapsed().as_millis(),
            "initial_entities": initial_entities,
            "final_entities": sim.entities().len(),
            "newly_produced_entities": newly_produced_entities,
            "initial_combat_casualties": initial_casualties,
            "air_ammo_expenditures": air_ammo_expenditures,
            "max_build_inactivity_ticks": max_build_inactivity_ticks,
            "max_air_full_ammo_non_fire_ticks": max_air_full_ammo_non_fire_ticks,
            "hashes": hashes.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>(),
        });
        (hashes, metrics)
    };

    let (hashes_a, metrics_a) = run_once();
    let (hashes_b, _) = run_once();
    assert_eq!(
        hashes_a, hashes_b,
        "4v4 1000-tick land battle must be 100% bit-deterministic across identical-seed runs"
    );
    assert!(
        metrics_a["initial_combat_casualties"].as_u64().unwrap() > 0,
        "4v4 battle must produce genuine combat casualties: {metrics_a}"
    );
    assert!(
        metrics_a["newly_produced_entities"].as_u64().unwrap() > 0,
        "AI houses must actively produce new entities during 1000-tick run: {metrics_a}"
    );
    assert!(
        metrics_a["max_build_inactivity_ticks"].as_u64().unwrap() < 900,
        "rich AI houses must not stall production for 900+ ticks: {metrics_a}"
    );
    assert!(
        metrics_a["air_ammo_expenditures"].as_u64().unwrap() > 0,
        "combat aircraft must actively engage and expend ammo during 1000-tick 4v4 battle: {metrics_a}"
    );
    assert!(
        metrics_a["max_air_full_ammo_non_fire_ticks"].as_u64().unwrap() < 400,
        "full-ammo aircraft must not stall non-firing forever: {metrics_a}"
    );
    emit_json_artifact("IRON_SANDBOX_HEADLESS_OUT", "matrix_1_land_4v4", &metrics_a);
}

#[test]
fn headless_matrix_2_naval_island_amphibious_and_water_survivors() {
    let rules = synthetic_full_rules();
    let run_once = || -> (u64, serde_json::Value) {
        let t0 = Instant::now();
        // Genuine Water + Dry Island arena: x < 18 is open Water, x >= 18 is dry Land island!
        let mut sim = rival_arena_with_size(&rules, 202, 32);
        flood(
            &mut sim,
            &rules,
            32,
            (0..32_u16).flat_map(|y| (0..18_u16).map(move |x| (x, y))),
        );
        sim.set_debug_session_context(DebugSessionContext::Offline);
        sim.session.set_game_mode(ScenarioGameMode::Skirmish);
        sim.intern_rule_type_ids(&rules);
        sim.resolve_type_handles(&rules);
        let human = sim.interner.intern("Americans");
        sim.session.set_current_house_for_test(Some(human));
        if let Some(h) = sim.houses.get_mut(&human) {
            h.set_is_human_for_test(true);
        }
        sim.debug_tools.owner = Some(human);
        sim.debug_tools.sandbox_activated = true;
        sim.debug_tools.modified = true;

        let mut effects = FrameEffects::empty();
        let ally_id = sim.interner.intern("AllyNaval");
        let enemy_id = sim.interner.intern("EnemyNaval");
        sim.houses.register(HouseState::new(ally_id, 0, Some(human), false, 20_000, 10));
        sim.houses.register(HouseState::new(enemy_id, 1, Some(human), false, 20_000, 10));
        sim.make_ally(human, ally_id, &rules, None, &mut effects, false);
        sim.make_ally(ally_id, human, &rules, None, &mut effects, false);
        sim.debug_tools.helper_ai_houses.push(ally_id);
        sim.debug_tools.enemy_reinforcement_ai_houses.push(enemy_id);
        sim.debug_tools.general_ai.test_house_presets.insert(ally_id, &MATRIX_NAVAL_PRESET);
        sim.debug_tools.general_ai.test_house_presets.insert(enemy_id, &MATRIX_NAVAL_PRESET);

        sim.spawn_object("DEST", "AllyNaval", 6, 8, 0, &rules).expect("ally DEST");
        sim.spawn_object("SHLD_A", "AllyNaval", 7, 10, 0, &rules).expect("ally SHLD_A");
        sim.spawn_object("KAMI_BOAT", "AllyNaval", 8, 12, 0, &rules).expect("ally KAMI_BOAT");
        sim.spawn_object("DEST", "EnemyNaval", 12, 22, 0, &rules).expect("enemy DEST");

        // 1. NEGATIVE CASE (Open Water): Hover transport carrying 3 E1 sunk at (10, 12) (deep water).
        assert!(sim.cell_is_pure_water_passable(10, 12), "(10,12) must be open water");
        let water_hover = sim
            .spawn_object("HOVER_TR", "AllyNaval", 10, 12, 0, &rules)
            .expect("spawn water HOVER_TR");
        assert_eq!(
            sim.board_transport_payload(water_hover, ally_id, &[("E1", 3)], false, &rules),
            3
        );
        let water_pax_ids: Vec<u64> = sim
            .entities()
            .get(water_hover)
            .unwrap()
            .passenger_role()
            .cargo()
            .unwrap()
            .passengers()
            .to_vec();
        assert_eq!(water_pax_ids.len(), 3);
        sim.substrate.entities.get_mut(water_hover).unwrap().health.set(1);
        let water_killer = sim
            .spawn_object("DEST", "EnemyNaval", 12, 12, 0, &rules)
            .expect("spawn water killer DEST");
        let mut atk_fx = FrameEffects::empty();
        let _ = sim.assign_target_represented(
            water_killer,
            Some(crate::sim::combat::TargetKind::Entity(water_hover)),
            &rules,
            &mut atk_fx,
        );
        crate::sim::mission::authority::queue_mission(
            &mut sim.substrate.entities,
            water_killer,
            MissionType::Attack,
        );

        // 2. POSITIVE CONTROL (Dry Island): Identical Hover transport carrying 3 E1 destroyed at
        //    (24, 12) on the dry island -> 100% passenger escape chance MUST let all 3 E1 survive!
        assert!(sim.cell_is_ground_vehicle_passable(24, 12, &rules), "(24,12) must be dry land");
        let land_hover = sim
            .spawn_object("HOVER_TR", "AllyNaval", 24, 12, 0, &rules)
            .expect("spawn land HOVER_TR");
        assert_eq!(
            sim.board_transport_payload(land_hover, ally_id, &[("E1", 3)], false, &rules),
            3
        );
        let land_pax_ids: Vec<u64> = sim
            .entities()
            .get(land_hover)
            .unwrap()
            .passenger_role()
            .cargo()
            .unwrap()
            .passengers()
            .to_vec();
        assert_eq!(land_pax_ids.len(), 3);
        sim.substrate.entities.get_mut(land_hover).unwrap().health.set(1);
        let land_killer = sim
            .spawn_object("MTNK", "EnemyNaval", 26, 12, 0, &rules)
            .expect("spawn land killer MTNK");
        let _ = sim.assign_target_represented(
            land_killer,
            Some(crate::sim::combat::TargetKind::Entity(land_hover)),
            &rules,
            &mut atk_fx,
        );
        crate::sim::mission::authority::queue_mission(
            &mut sim.substrate.entities,
            land_killer,
            MissionType::Attack,
        );

        // Step 25 ticks (enough for both 1-HP transports to die & eject, before the killer wipes
        // all surviving land infantry!), verify immediate survival outcomes, then continue 200 ticks!
        step_sim(&mut sim, &rules, 25);
        assert!(
            !sim.entities()
                .get(water_hover)
                .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying()),
            "water HOVER_TR must be destroyed"
        );
        assert!(
            !sim.entities()
                .get(land_hover)
                .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying()),
            "land HOVER_TR must be destroyed"
        );

        let water_pax_alive_or_limbo = water_pax_ids
            .iter()
            .filter(|&&id| {
                sim.entities()
                    .get(id)
                    .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying())
            })
            .count();
        let land_pax_survived_on_map = land_pax_ids
            .iter()
            .filter(|&&id| {
                sim.entities().get(id).is_some_and(|e| {
                    e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.death.is_dying()
                })
            })
            .count();

        step_sim(&mut sim, &rules, 200);
        let h = sim.state_hash();
        let metrics = serde_json::json!({
            "scenario": "headless_matrix_2_naval_island_with_land_control",
            "ticks": 225,
            "wall_ms": t0.elapsed().as_millis(),
            "water_pax_alive_or_limbo": water_pax_alive_or_limbo,
            "land_pax_survived_on_island": land_pax_survived_on_map,
            "final_hash": format!("{h:016x}"),
        });
        (h, metrics)
    };

    let (ha, metrics_a) = run_once();
    let (hb, _) = run_once();
    assert_eq!(ha, hb, "naval/island run must be 100% deterministic");
    assert_eq!(
        metrics_a["water_pax_alive_or_limbo"].as_u64().unwrap(),
        0,
        "all 3 E1 ejected over deep open water must drown cleanly (not alive, not stuck in limbo)"
    );
    assert_eq!(
        metrics_a["land_pax_survived_on_island"].as_u64().unwrap(),
        3,
        "with 100% passenger escape chance on dry land, ALL 3 passengers must survive on dry ground: {metrics_a}"
    );
    emit_json_artifact("IRON_SANDBOX_HEADLESS_OUT", "matrix_2_naval_island", &metrics_a);
}

#[test]
fn headless_matrix_3_multi_bridge_chokepoint_integrity() {
    let rules = synthetic_full_rules();
    let run_once = || -> (u64, serde_json::Value) {
        let t0 = Instant::now();
        let (mut sim, human) = setup_offline_arena(&rules, 303, 64);
        sim.debug_tools.sandbox_activated = true;
        sim.debug_tools.modified = true;
        sim.debug_tools.flags.build_on_ruins = true;
        sim.debug_tools.ai_doctrine.build_mode = AiBuildMode::BugRush;

        // Paint TWO distinct elevated bridge decks + a 2x2 BridgeRepairHut + an unprotected ruin!
        let mut bridge_cells = Vec::new();
        if let Some(terrain) = sim.map.resolved_terrain.as_mut() {
            for &(y_lo, y_hi) in &[(24_u16, 25_u16), (34_u16, 35_u16)] {
                for y in y_lo..=y_hi {
                    for x in 24..=28_u16 {
                        let cell = NativeCellQuery::canonical(terrain).lookup((x as i16, y as i16));
                        let existing = NativeCellQuery::canonical(terrain).flags(cell);
                        terrain.write_native_cell_flags(cell, existing | BRIDGE_FLAG_STRUCTURAL);
                        bridge_cells.push((x, y));
                    }
                }
            }
        }
        assert_eq!(bridge_cells.len(), 20, "two 5x2 bridge decks = 20 bridge cells");
        let hut_id = sim
            .spawn_object("CABHUT", "Americans", 22, 24, 0, &rules)
            .expect("spawn 2x2 CABHUT");
        // Positive cleanup control: an unprotected neutral ruin at (16, 16) MUST be cleared!
        let neutral = sim.interner.intern("Neutral");
        sim.houses
            .register(HouseState::new(neutral, 0, None, false, 0, 1));
        let unprotected_ruin = sim
            .spawn_object("CIVRUIN", "Neutral", 16, 16, 0, &rules)
            .expect("spawn unprotected CIVRUIN");
        sim.spawn_object("GACNST", "Americans", 12, 24, 0, &rules)
            .expect("spawn Americans GACNST");
        sim.spawn_object("GACNST", "Russians", 42, 24, 0, &rules)
            .expect("spawn Russians GACNST");

        let gacnst_ty = rules.object("GACNST").unwrap();
        let mut clear_fx = FrameEffects::empty();
        // Attempt clearing across hut, bridge 1, bridge 2, AND the unprotected ruin!
        sim.trainer_clear_ruins_under_footprint(human, gacnst_ty, (22, 24), &rules, None, &mut clear_fx);
        sim.trainer_clear_ruins_under_footprint(human, gacnst_ty, (25, 24), &rules, None, &mut clear_fx);
        sim.trainer_clear_ruins_under_footprint(human, gacnst_ty, (25, 34), &rules, None, &mut clear_fx);
        sim.trainer_clear_ruins_under_footprint(human, gacnst_ty, (16, 16), &rules, None, &mut clear_fx);

        let protected_bridge_hits = bridge_cells
            .iter()
            .filter(|&&(bx, by)| {
                crate::sim::build_site::cell_is_protected_bridge_infrastructure(
                    sim.map.resolved_terrain.as_ref(),
                    sim.map.overlay_grid.as_ref(),
                    &sim.substrate.occupancy,
                    &sim.substrate.entities,
                    &sim.interner,
                    &rules,
                    bx,
                    by,
                )
            })
            .count();
        // Query ALL 4 cells of the 2x2 CABHUT footprint!
        let hut_cells = [(22, 24), (23, 24), (22, 25), (23, 25)];
        let hut_protected_cells = hut_cells
            .iter()
            .filter(|&&(hx, hy)| {
                crate::sim::build_site::cell_is_protected_bridge_infrastructure(
                    sim.map.resolved_terrain.as_ref(),
                    sim.map.overlay_grid.as_ref(),
                    &sim.substrate.occupancy,
                    &sim.substrate.entities,
                    &sim.interner,
                    &rules,
                    hx,
                    hy,
                )
            })
            .count();
        let unprotected_cell_flagged = crate::sim::build_site::cell_is_protected_bridge_infrastructure(
            sim.map.resolved_terrain.as_ref(),
            sim.map.overlay_grid.as_ref(),
            &sim.substrate.occupancy,
            &sim.substrate.entities,
            &sim.interner,
            &rules,
            16,
            16,
        );

        // Exercise real site admission rejection on BOTH bridge decks AND the repair hut,
        // PLUS a positive control on a legal adjacent open site so an always-false stub cannot pass!
        let place_ok_bridge1 =
            sim.can_place_building_at_for_house_for_test(&rules, gacnst_ty, (25, 24), Some(human));
        let place_ok_bridge2 =
            sim.can_place_building_at_for_house_for_test(&rules, gacnst_ty, (25, 34), Some(human));
        let place_ok_hut =
            sim.can_place_building_at_for_house_for_test(&rules, gacnst_ty, (22, 24), Some(human));
        let place_ok_legal_open =
            sim.can_place_building_at_for_house_for_test(&rules, gacnst_ty, (16, 16), Some(human));

        step_sim(&mut sim, &rules, 250);

        let hut_alive = sim
            .entities()
            .get(hut_id)
            .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying());
        let ruin_cleared = !sim
            .entities()
            .get(unprotected_ruin)
            .is_some_and(|e| e.lifecycle.object_alive() && !e.death.is_dying());
        let bridge_flags_intact = bridge_cells
            .iter()
            .filter(|&&(bx, by)| {
                sim.map.resolved_terrain.as_ref().is_some_and(|t| {
                    let query = NativeCellQuery::canonical(t);
                    let cell = query.lookup((bx as i16, by as i16));
                    query.flags(cell) & BRIDGE_FLAG_STRUCTURAL != 0
                })
            })
            .count();
        // Inspect FULL building foundations (every cell of every structure's Foundation!), not just origins!
        let mut foundation_overlaps_bridge = 0usize;
        for e in sim.entities().values() {
            if !e.lifecycle.object_alive()
                || e.lifecycle.in_limbo()
                || e.category() != EntityCategory::Structure
            {
                continue;
            }
            if let Some(o) = sim.interner.object_type(e.type_ref(), &rules) {
                for (dx, dy) in o.foundation.cell_offsets() {
                    let cx = e.position.rx() as i32 + dx as i32;
                    let cy = e.position.ry() as i32 + dy as i32;
                    if cx >= 0 && cy >= 0 && bridge_cells.contains(&(cx as u16, cy as u16)) {
                        foundation_overlaps_bridge += 1;
                    }
                }
            }
        }

        let h = sim.state_hash();
        let metrics = serde_json::json!({
            "scenario": "headless_matrix_3_multi_bridge_integrity",
            "ticks": 250,
            "wall_ms": t0.elapsed().as_millis(),
            "bridge_cells_total": bridge_cells.len(),
            "protected_bridge_hits": protected_bridge_hits,
            "hut_protected_cells": hut_protected_cells,
            "unprotected_cell_flagged": unprotected_cell_flagged,
            "unprotected_ruin_cleared": ruin_cleared,
            "place_rejected_bridge1": !place_ok_bridge1,
            "place_rejected_bridge2": !place_ok_bridge2,
            "place_rejected_hut": !place_ok_hut,
            "place_accepted_legal_open": place_ok_legal_open,
            "hut_alive_after_clear_and_ticks": hut_alive,
            "bridge_flags_intact": bridge_flags_intact,
            "foundation_overlaps_bridge": foundation_overlaps_bridge,
            "bridge_integrity_pct": (bridge_flags_intact as f64 * 100.0) / (bridge_cells.len() as f64),
            "final_hash": format!("{h:016x}"),
        });
        (h, metrics)
    };

    let (ha, metrics_a) = run_once();
    let (hb, _) = run_once();
    assert_eq!(ha, hb, "multi-bridge run must be 100% deterministic");
    assert_eq!(metrics_a["protected_bridge_hits"].as_u64().unwrap(), 20);
    assert_eq!(metrics_a["hut_protected_cells"].as_u64().unwrap(), 4);
    assert!(!metrics_a["unprotected_cell_flagged"].as_bool().unwrap());
    assert!(metrics_a["unprotected_ruin_cleared"].as_bool().unwrap(), "positive control: unprotected ruin must be cleared");
    assert!(metrics_a["place_rejected_bridge1"].as_bool().unwrap());
    assert!(metrics_a["place_rejected_bridge2"].as_bool().unwrap());
    assert!(metrics_a["place_rejected_hut"].as_bool().unwrap(), "repair hut cell must reject building placement");
    assert!(metrics_a["place_accepted_legal_open"].as_bool().unwrap(), "positive control: legal open site must accept placement");
    assert!(metrics_a["hut_alive_after_clear_and_ticks"].as_bool().unwrap());
    assert_eq!(metrics_a["bridge_flags_intact"].as_u64().unwrap(), 20);
    assert_eq!(metrics_a["foundation_overlaps_bridge"].as_u64().unwrap(), 0);
    emit_json_artifact("IRON_SANDBOX_HEADLESS_OUT", "matrix_3_bridge_integrity", &metrics_a);
}

#[test]
fn headless_matrix_4_hot_tier_switch_1x_2x_4x_11x_and_wave_push() {
    let rules = synthetic_full_rules();
    let run_once = || -> (u64, serde_json::Value) {
        let t0 = Instant::now();
        let (mut sim, human) = setup_offline_arena(&rules, 404, 64);
        sim.debug_tools.sandbox_activated = true;
        sim.debug_tools.modified = true;
        sim.spawn_object("GACNST", "Americans", 4, 4, 0, &rules)
            .expect("spawn Americans GACNST");

        let mut effects = FrameEffects::empty();
        let ally = sim.interner.intern("AllyTier");
        let enemy = sim.interner.intern("EnemyTier");
        sim.houses.register(HouseState::new(ally, 0, Some(human), false, 50_000, 10));
        sim.houses.register(HouseState::new(enemy, 1, Some(human), false, 50_000, 10));
        sim.make_ally(human, ally, &rules, None, &mut effects, false);
        sim.make_ally(ally, human, &rules, None, &mut effects, false);
        sim.debug_tools.helper_ai_houses.push(ally);
        sim.debug_tools.enemy_reinforcement_ai_houses.push(enemy);

        sim.spawn_object("GACNST", "AllyTier", 10, 10, 0, &rules).expect("ally GACNST");
        sim.spawn_object("GAPOWR", "AllyTier", 13, 10, 0, &rules).expect("ally GAPOWR");
        sim.spawn_object("GAREFN", "AllyTier", 10, 13, 0, &rules).expect("ally GAREFN");
        sim.spawn_object("GAWEAP", "AllyTier", 14, 13, 0, &rules).expect("ally GAWEAP");
        sim.spawn_object("GACNST", "EnemyTier", 48, 48, 0, &rules).expect("enemy GACNST");

        // 1. NEGATIVE CONTROL A (19 waiting units under Burst1000 -> MUST NOT trigger wave push!).
        let mut assembled_ids = Vec::new();
        for u in 0..19_u16 {
            let uid = sim
                .spawn_object("MTNK", "AllyTier", 8 + (u % 6), 17 + (u / 6), 0, &rules)
                .expect("spawn MTNK");
            crate::sim::mission::authority::queue_mission(
                &mut sim.substrate.entities,
                uid,
                MissionType::Guard,
            );
            assembled_ids.push(uid);
        }
        sim.trainer_update_ai_doctrine(|d| d.prod_speed = AiProdSpeed::Burst1000).unwrap();
        assert!(sim.debug_tools.dynamic_ai_prod_rate_dirty);
        sim.tick_burst1000_twenty_unit_wave_push(&[ally], &rules);
        let pushing_at_19 = assembled_ids
            .iter()
            .filter(|&&id| {
                sim.entities().get(id).is_some_and(|e| {
                    matches!(
                        e.mission.queued().known().or_else(|| e.mission.current().known()),
                        Some(MissionType::AttackMove | MissionType::Attack | MissionType::Move)
                    )
                })
            })
            .count();
        assert_eq!(pushing_at_19, 0, "19 waiting units must NOT trigger 20-unit Burst1000 push");

        // 2. NEGATIVE CONTROL B (20 waiting units under Ultra4x -> MUST NOT trigger Burst1000 push!).
        let u20 = sim
            .spawn_object("MTNK", "AllyTier", 14, 20, 0, &rules)
            .expect("spawn 20th MTNK");
        crate::sim::mission::authority::queue_mission(
            &mut sim.substrate.entities,
            u20,
            MissionType::Guard,
        );
        assembled_ids.push(u20);
        sim.trainer_update_ai_doctrine(|d| d.prod_speed = AiProdSpeed::Ultra4x).unwrap();
        sim.tick_burst1000_twenty_unit_wave_push(&[ally], &rules);
        let pushing_non_burst = assembled_ids
            .iter()
            .filter(|&&id| {
                sim.entities().get(id).is_some_and(|e| {
                    matches!(
                        e.mission.queued().known().or_else(|| e.mission.current().known()),
                        Some(MissionType::AttackMove | MissionType::Attack | MissionType::Move)
                    )
                })
            })
            .count();
        assert_eq!(pushing_non_burst, 0, "non-Burst Ultra4x must NOT trigger Burst1000 wave push");

        // 3. POSITIVE CONTROL (Switch to Burst1000 with 20 Guarding units -> ALL 20 receive push!).
        sim.trainer_update_ai_doctrine(|d| d.prod_speed = AiProdSpeed::Burst1000).unwrap();
        sim.tick_burst1000_twenty_unit_wave_push(&[ally], &rules);
        let pushing_at_20_burst = assembled_ids
            .iter()
            .filter(|&&id| {
                sim.entities().get(id).is_some_and(|e| {
                    matches!(
                        e.mission.queued().known().or_else(|| e.mission.current().known()),
                        Some(MissionType::AttackMove | MissionType::Attack | MissionType::Move)
                    )
                })
            })
            .count();
        assert_eq!(
            pushing_at_20_burst, 20,
            "20 Guarding units under Burst1000 must ALL transition to newly issued frontline push orders"
        );

        // 4. Verify hot tier switches across all 4 speeds monotonically update production rates,
        //    clear dirty bit on the very next tick, AND produce real units on active factories!
        let mut tier_snapshots = Vec::new();
        let mut prev_mult = 0u16;
        let mut prev_btf: i64 = 65_536;
        let mut total_positive_prod = 0i64;
        for (tier, label) in [
            (AiProdSpeed::Normal1x, "1x"),
            (AiProdSpeed::Fast2x, "2x"),
            (AiProdSpeed::Ultra4x, "4x"),
            (AiProdSpeed::Burst1000, "11x"),
        ] {
            let mult = tier.speed_multiplier();
            assert!(mult > prev_mult, "tier {label} speed_multiplier ({mult}) must strictly exceed previous ({prev_mult})");
            prev_mult = mult;
            sim.trainer_update_ai_doctrine(|d| d.prod_speed = tier).unwrap();
            assert!(
                sim.debug_tools.dynamic_ai_prod_rate_dirty,
                "hot switch to {label} must set dynamic_ai_prod_rate_dirty"
            );
            step_sim(&mut sim, &rules, 1);
            assert!(
                !sim.debug_tools.dynamic_ai_prod_rate_dirty,
                "0-frame refresh must clear dirty bit on next tick for {label}"
            );
            // Verify live Q16.16 factory build-time factor strictly decreases as speed increases!
            if let Some(btf) = tier.build_time_factor() {
                assert!(
                    btf > 0 && btf < prev_btf,
                    "{label} accelerated Q16.16 build_time_factor must strictly decrease ({btf} < {prev_btf})"
                );
                prev_btf = btf;
            }
            let pre_cnt = sim
                .entities()
                .values()
                .filter(|e| e.owner() == ally && e.lifecycle.object_alive())
                .count();
            step_sim(&mut sim, &rules, 49);
            let post_cnt = sim
                .entities()
                .values()
                .filter(|e| e.owner() == ally && e.lifecycle.object_alive())
                .count();
            let delta = post_cnt as i64 - pre_cnt as i64;
            if delta > 0 {
                total_positive_prod += delta;
            }
            tier_snapshots.push(serde_json::json!({
                "tier": label,
                "speed_factor_mult": mult,
                "combat_budget": tier.global_dynamic_ai_combat_budget(),
                "entity_delta": delta,
            }));
        }
        assert!(
            total_positive_prod > 0,
            "active AI production across tier switches must produce real units (not stalled): {tier_snapshots:?}"
        );

        let h = sim.state_hash();
        let metrics = serde_json::json!({
            "scenario": "headless_matrix_4_hot_tier_switch",
            "wall_ms": t0.elapsed().as_millis(),
            "pushing_at_19_control": pushing_at_19,
            "pushing_non_burst_control": pushing_non_burst,
            "pushing_at_20_burst": pushing_at_20_burst,
            "tier_snapshots": tier_snapshots,
            "final_hash": format!("{h:016x}"),
        });
        (h, metrics)
    };

    let (ha, metrics_a) = run_once();
    let (hb, _) = run_once();
    assert_eq!(ha, hb, "hot tier switch run must be 100% deterministic");
    emit_json_artifact("IRON_SANDBOX_HEADLESS_OUT", "matrix_4_hot_tier_switch", &metrics_a);
}

#[test]
fn headless_matrix_5_sav_roundtrip_stored_charges_and_continuation() {
    let rules = synthetic_full_rules();
    let t0 = Instant::now();
    let (mut sim, human) = setup_offline_arena(&rules, 505, 48);
    sim.spawn_object("GACNST", "Americans", 8, 8, 0, &rules).expect("spawn Americans GACNST");
    sim.spawn_object("GASILO", "Americans", 12, 8, 0, &rules).expect("spawn GASILO");
    sim.spawn_object("GACNST", "Russians", 34, 34, 0, &rules).expect("spawn Russians GACNST");

    let mut flags = CheatFlags::default();
    flags.sw_charge_cap = 3;
    sim.set_cheat_flags(flags).unwrap();
    let nuke_id = sim
        .trainer_grant_superweapon("NukeSpecial", false, &rules)
        .expect("grant NukeSpecial");
    sim.request_trainer_action(TrainerAction::SuperweaponsReady)
        .expect("fill stockpile");
    step_sim(&mut sim, &rules, 30);

    let pre_charges = sim
        .super_weapons
        .get(&human)
        .and_then(|m| m.get(&nuke_id))
        .map(|i| i.stored_charges())
        .unwrap_or(0);
    assert_eq!(pre_charges, 3, "sw_charge_cap=3 + SuperweaponsReady must hold exactly 3 stored_charges");

    let pre_owners = sim.state_hash_owners();
    let pre_entity_count = sim.entities().len();
    let bytes = GameSnapshot::save(&sim, 0, 0, "snapshot-roundtrip", 0);
    assert!(bytes.len() > 128);

    let terrain_template = sim.map.resolved_terrain.clone().expect("arena terrain");
    let speed_cfg = crate::sim::pathfinding::terrain_speed::TerrainSpeedConfig::default();
    let overlay_reg = crate::rules::overlay_types::OverlayTypeRegistry::empty();
    let load_fresh = || -> Simulation {
        let loaded = GameSnapshot::load(&bytes).expect("GameSnapshot::load");
        let mut restored = loaded
            .restore_references_for_test()
            .expect("restore_references_for_test");
        restored.rebuild_caches_after_load(terrain_template.clone(), speed_cfg, &rules);
        restored
            .restore_map_authority_after_snapshot_load(&rules, &overlay_reg, None)
            .expect("restore_map_authority_after_snapshot_load");
        restored.set_debug_session_context(DebugSessionContext::Offline);
        restored
    };

    let mut r1 = load_fresh();
    let mut r2 = load_fresh();
    assert_eq!(r1.state_hash(), r2.state_hash(), "two loads of the same .sav must be bit-identical");
    assert_eq!(r1.entities().len(), pre_entity_count);
    // Verify EVERY gameplay state owner (entities, houses, super_weapons, fog, overlay_grid, etc.)
    // matches pre-save! (`fold_before_fog` differs solely due to documented stock player-load RNG/planning reset.)
    let post_owners = r1.state_hash_owners();
    assert_eq!(
        pre_owners.len(),
        post_owners.len(),
        "state_hash_owners length must match exactly across .sav roundtrip"
    );
    let unexpected_diffs: Vec<(&str, &str)> = pre_owners
        .iter()
        .zip(post_owners.iter())
        .filter(|((k1, a), (k2, b))| k1 != k2 || (*k1 != "fold_before_fog" && *k1 != "scenario_rng" && a != b))
        .map(|((k1, _), (k2, _))| (*k1, *k2))
        .collect();
    assert!(unexpected_diffs.is_empty(), "unexpected state drift: {unexpected_diffs:?}");
    assert_eq!(
        r1.super_weapons.get(&human).and_then(|m| m.get(&nuke_id)).map(|i| i.stored_charges()),
        Some(3),
        "exact stored_charges == 3 must survive .sav roundtrip"
    );

    // Post-load consumption: ACTUALLY FIRE all 3 banked charges (3 -> 2 -> 1 -> 0) and confirm 4th is rejected!
    let mut fx = FrameEffects::empty();
    for expected_after in [2u16, 1u16, 0u16] {
        let fired = r1.fire_super_weapon(
            &rules,
            human,
            nuke_id,
            (30, 30),
            Some(&overlay_reg),
            &mut fx,
            false,
        );
        assert!(fired, "banked shot must fire cleanly after .sav load (expecting {expected_after} left)");
        let left = r1
            .super_weapons
            .get(&human)
            .and_then(|m| m.get(&nuke_id))
            .map(|i| i.stored_charges())
            .unwrap_or(99);
        assert_eq!(left, expected_after, "stored_charges must decrement exactly 3->2->1->0");
    }
    let fired_4th = r1.fire_super_weapon(
        &rules,
        human,
        nuke_id,
        (30, 30),
        Some(&overlay_reg),
        &mut fx,
        false,
    );
    assert!(!fired_4th, "4th immediate launch after exhausting 3 banked charges must be rejected");

    // Verify deterministic continuation on r2 vs a fresh r3!
    let mut r3 = load_fresh();
    step_sim(&mut r2, &rules, 150);
    step_sim(&mut r3, &rules, 150);
    assert_eq!(r2.state_hash(), r3.state_hash(), "150-tick post-load continuation must be bit-deterministic");

    let metrics = serde_json::json!({
        "scenario": "headless_matrix_5_sav_roundtrip",
        "snapshot_bytes": bytes.len(),
        "pre_save_stored_charges": pre_charges,
        "post_load_3_shots_consumed_and_4th_rejected": !fired_4th,
        "continuation_150ticks_hash": format!("{:016x}", r2.state_hash()),
        "wall_ms": t0.elapsed().as_millis(),
    });
    emit_json_artifact("IRON_SANDBOX_HEADLESS_OUT", "matrix_5_sav_roundtrip", &metrics);
}

#[test]
fn headless_matrix_6_240_house_slot_staggered_stress() {
    let rules = synthetic_full_rules();
    let run_once = || -> (u64, serde_json::Value) {
        let t0 = Instant::now();
        let (mut sim, human) = setup_offline_arena(&rules, 606, 64);
        sim.debug_tools.sandbox_activated = true;
        sim.debug_tools.modified = true;

        let start_count = sim.houses.order().len();
        for idx in start_count..240usize {
            let name = format!("SlotHouse_{idx:03}");
            let hid = sim.interner.intern(&name);
            sim.houses
                .register(HouseState::new(hid, (idx % 2) as i32, Some(human), false, 10_000, 10));
            if matches!(idx, 127 | 128 | 199 | 239) {
                let x = 6 + ((idx as u16 * 5) % 48);
                let y = 6 + ((idx as u16 * 7) % 48);
                sim.spawn_object("GACNST", &name, x, y, 0, &rules)
                    .expect("spawn high-slot GACNST");
                sim.spawn_object("MTNK", &name, x.saturating_add(3).min(58), y, 0, &rules)
                    .expect("spawn high-slot MTNK");
            }
        }
        assert_eq!(sim.houses.order().len(), 240);

        let start_frame = sim.session.binary_frame();
        let initial_hash = sim.state_hash();
        let mut tick_us = Vec::with_capacity(80);
        for _ in 0..80 {
            let ts = Instant::now();
            step_sim(&mut sim, &rules, 1);
            tick_us.push(ts.elapsed().as_micros());
        }
        assert!(
            sim.session.binary_frame() > start_frame + 20,
            "240-house simulation must advance >20 binary frames over 80 ticks (not frozen, got {})",
            sim.session.binary_frame() - start_frame
        );
        let mean_us = tick_us.iter().sum::<u128>() as f64 / tick_us.len() as f64;
        let max_us = *tick_us.iter().max().unwrap_or(&0);
        let h = sim.state_hash();
        assert_ne!(h, initial_hash, "240-house simulation state hash must evolve over 80 ticks");
        let metrics = serde_json::json!({
            "scenario": "headless_matrix_6_240_house_slots",
            "house_count": sim.houses.order().len(),
            "ticks": 80,
            "mean_tick_us": (mean_us * 10.0).round() / 10.0,
            "max_tick_us": max_us,
            "wall_ms": t0.elapsed().as_millis(),
            "final_hash": format!("{h:016x}"),
        });
        (h, metrics)
    };

    let (ha, metrics_a) = run_once();
    let (hb, _) = run_once();
    assert_eq!(ha, hb, "240-house simulation must be 100% deterministic");
    emit_json_artifact("IRON_SANDBOX_HEADLESS_OUT", "matrix_6_240_houses", &metrics_a);
}

#[test]
fn headless_matrix_7_r2_regression_guards() {
    let rules = synthetic_full_rules();
    let (mut sim, human) = setup_offline_arena(&rules, 707, 48);
    sim.debug_tools.sandbox_activated = true;
    sim.debug_tools.modified = true;

    // 1. u16::MAX coordinate boundary safety (no panic / no wraparound).
    assert!(!sim.cell_is_pure_water_passable(u16::MAX, 1));
    assert!(!sim.cell_is_pure_water_passable(1, u16::MAX));
    assert!(!sim.cell_is_ground_vehicle_passable(u16::MAX, 1, &rules));
    assert!(!sim.cell_is_ground_vehicle_passable(1, u16::MAX, &rules));

    // 2. Forward rally cell search strictly honors documented 2..=6 Chebyshev range & forward arc!
    let ally = sim.interner.intern("AllyRally");
    let enemy = sim.interner.intern("EnemyRally");
    sim.houses.register(HouseState::new(ally, 0, Some(human), false, 20_000, 10));
    sim.houses.register(HouseState::new(enemy, 1, Some(human), false, 20_000, 10));
    let mut ally_fx = FrameEffects::empty();
    sim.make_ally(ally, human, &rules, None, &mut ally_fx, false);
    sim.make_ally(human, ally, &rules, None, &mut ally_fx, false);
    // Keep human, ally, and enemy alive across all steps so defeat checks do not clear debug_tools.
    sim.spawn_object("GACNST", "Americans", 6, 6, 0, &rules).expect("human anchor");
    sim.spawn_object("GACNST", "AllyRally", 10, 6, 0, &rules).expect("ally anchor");
    sim.spawn_object("GACNST", "EnemyRally", 38, 20, 0, &rules).expect("enemy anchor");
    let fwd = (20_u16, 20_u16);
    for slot in 0..16 {
        let cell = sim
            .find_rally_cell_near_forward_anchor(
                ally,
                fwd,
                slot,
                crate::rules::locomotor_type::SpeedType::Track,
                crate::rules::locomotor_type::MovementZone::Normal,
                &rules,
                &[],
            )
            .expect("rally cell must exist on clear map");
        let cheb = (i32::from(cell.0) - i32::from(fwd.0))
            .abs()
            .max((i32::from(cell.1) - i32::from(fwd.1)).abs());
        assert!(
            (2..=6).contains(&cheb),
            "rally cell {cell:?} must lie within 2..=6 cells of {fwd:?}, got cheb={cheb}"
        );
        assert!(
            cell.0 > fwd.0,
            "with enemy due east at (38,20), rally cell {cell:?} must lie forward (east) of {fwd:?}"
        );
    }

    // 3. Ungranted or suspended Weed superweapon must NEVER consume house weeds!
    if let Some(h) = sim.houses.get_mut(&human) {
        h.economy_mut().give_weed(50, 0, 100);
    }
    let weed_sw_id = sim
        .trainer_grant_superweapon("WeedSpecial", false, &rules)
        .expect("grant WeedSpecial so instance exists for active/suspended tests");
    {
        let inst = sim
            .super_weapons
            .instance_mut(&human, &weed_sw_id)
            .expect("WeedSpecial instance must exist for human");
        inst.set_is_active_for_test(false);
        inst.set_is_suspended_for_test(false);
    }
    step_sim(&mut sim, &rules, 5);
    assert_eq!(
        sim.houses.get(&human).unwrap().economy().weed_storage_total(),
        50,
        "ungranted WeedSpecial must NOT drain house weeds"
    );
    {
        let inst = sim
            .super_weapons
            .instance_mut(&human, &weed_sw_id)
            .expect("WeedSpecial instance must exist for human");
        inst.set_is_active_for_test(true);
        inst.set_is_suspended_for_test(true);
    }
    step_sim(&mut sim, &rules, 5);
    assert_eq!(
        sim.houses.get(&human).unwrap().economy().weed_storage_total(),
        50,
        "suspended WeedSpecial must NOT drain house weeds"
    );

    // 4. Captured airdrop transport must IMMEDIATELY drop tracking on tick 1 & NEVER be deleted!
    sim.debug_tools.helper_ai_houses.push(ally);
    let tr_id = sim
        .spawn_object("HOVER_TR", "Americans", 16, 16, 0, &rules)
        .expect("spawn captured transport owned by Americans (not AllyRally)");
    sim.debug_tools.general_ai.active_airdrops.insert(
        tr_id,
        crate::sim::cheats::cheats_general_ai::ActiveAirdropFlight {
            ai_house: ally,
            rule_idx: 0,
            anchor_cell: (16, 16),
            drop_cell: (16, 16),
            target_cell: (38, 20),
            spawned_frame: 0,
            arrived_drop_frame: Some(0),
            unloaded_frame: Some(0),
        },
    );
    step_sim(&mut sim, &rules, 1);
    assert!(
        !sim.debug_tools.general_ai.active_airdrops.contains_key(&tr_id),
        "captured transport must be dropped on the very first tick"
    );
    step_sim(&mut sim, &rules, 4);
    assert!(
        sim.entities()
            .get(tr_id)
            .is_some_and(|e| e.lifecycle.object_alive() && e.owner() == human),
        "captured transport must NOT be deleted or reclaimed by original AI"
    );

    // 5. Third-party captured hijack vehicle must IMMEDIATELY abandon on tick 1 & stay alive!
    let neutral_h = sim.interner.intern("NeutralHijack");
    sim.houses.register(HouseState::new(neutral_h, 0, None, false, 0, 1));
    let cap_veh = sim
        .spawn_object("MTNK", "Americans", 18, 18, 0, &rules)
        .expect("third-party captured MTNK");
    let hij = sim
        .spawn_object("E1", "AllyRally", 19, 18, 0, &rules)
        .expect("hijacker");
    sim.debug_tools.marshal_events.active_hijacks.push(
        crate::sim::cheats::cheats_marshal_events::ActiveUnmannedHijackPair {
            ai_house: ally,
            neutral_owner: neutral_h,
            vehicle_id: cap_veh,
            hijacker_id: hij,
            spawned_frame: 0,
        },
    );
    step_sim(&mut sim, &rules, 1);
    assert!(
        sim.debug_tools.marshal_events.active_hijacks.is_empty(),
        "third-party captured hijack pair must be abandoned on the very first tick"
    );
    step_sim(&mut sim, &rules, 4);
    assert!(
        sim.debug_tools.marshal_events.active_hijacks.is_empty(),
        "third-party captured hijack pair must be abandoned immediately"
    );
    assert!(
        sim.entities()
            .get(cap_veh)
            .is_some_and(|e| e.lifecycle.object_alive() && e.owner() == human),
        "third-party captured vehicle must keep its new owner and stay alive"
    );

    emit_json_artifact(
        "IRON_SANDBOX_HEADLESS_OUT",
        "matrix_7_r2_regression_guards",
        &serde_json::json!({
            "scenario": "headless_matrix_7_r2_regression_guards",
            "u16_max_bounds_safe": true,
            "forward_rally_2_to_6_verified": true,
            "weed_ungranted_and_suspended_preserved": true,
            "captured_airdrop_transport_safe": true,
            "third_party_hijack_vehicle_safe": true,
        }),
    );
}

// =============================================================================
// PART B: 6 Hardened Interface-Level API Suites (`scratch/interface_test_results/`)
// =============================================================================

#[test]
fn interface_suite_1_default_off_cheats_and_offline_isolation() {
    let rules = synthetic_full_rules();
    // 1. Live offline simulation must initialize completely inert & unmodified, and ticking
    //    must leave gameplay credits/flags/entities completely untouched!
    let (mut live_sim, human) = setup_offline_arena(&rules, 700, 48);
    let gacnst_id = live_sim.spawn_object("GACNST", "Americans", 8, 8, 0, &rules).expect("GACNST");
    let enemy_cnst_id = live_sim.spawn_object("GACNST", "Russians", 36, 36, 0, &rules).expect("enemy GACNST");
    assert!(!live_sim.debug_tools.sandbox_activated);
    assert!(!live_sim.debug_tools.modified);
    assert!(!live_sim.debug_tools.flags.active());
    assert!(!live_sim.debug_tools.flags.infinite_money);
    assert!(!live_sim.debug_tools.flags.infinite_power);
    assert!(!live_sim.debug_tools.flags.instant_build);
    assert!(!live_sim.debug_tools.flags.invincible);
    assert!(!live_sim.debug_tools.flags.one_hit_kill);
    assert_eq!(live_sim.debug_tools.flags.damage_scale, 0);
    assert!(!live_sim.debug_tools.flags.overcap_vet_enabled);
    assert!(!live_sim.debug_tools.flags.untrainable_gain_xp);
    assert!(!live_sim.debug_tools.flags.reveal_map);
    assert!(!live_sim.debug_tools.flags.build_anywhere);
    assert!(!live_sim.debug_tools.flags.ignore_build_limit);
    assert_eq!(live_sim.debug_tools.flags.sw_charge_cap, 0);
    assert!(!live_sim.debug_tools.flags.any_mutator_active());
    assert_eq!(live_sim.trainer_commander_profile().enemy_mutations.active_count(), 0);
    assert!(live_sim.trainer_commander_profile().armory.slot_blueprints.is_empty());

    let start_credits = live_sim.houses.get(&human).unwrap().economy().credits();
    step_sim(&mut live_sim, &rules, 20);
    assert!(!live_sim.debug_tools.sandbox_activated);
    assert!(!live_sim.debug_tools.modified);
    assert!(!live_sim.debug_tools.flags.active());
    assert_eq!(live_sim.trainer_commander_profile().enemy_mutations.active_count(), 0);
    assert!(live_sim.trainer_commander_profile().armory.slot_blueprints.is_empty());
    assert!(live_sim.entities().get(gacnst_id).is_some_and(|e| e.lifecycle.object_alive()));
    assert!(live_sim.entities().get(enemy_cnst_id).is_some_and(|e| e.lifecycle.object_alive()));
    assert_eq!(
        live_sim.houses.get(&human).unwrap().economy().credits(),
        start_credits,
        "inert offline simulation must not silently inject money or armory config"
    );

    // 2. Negative isolation: Network, Replay, Disabled, AND Offline-with-LockstepNetwork MUST
    //    return exact `Err(DebugToolsError::Unavailable)` with ZERO state side effects!
    let mut rejections = serde_json::Map::new();
    for (ctx, mode, label) in [
        (DebugSessionContext::Network, ScenarioGameMode::Skirmish, "network"),
        (DebugSessionContext::Replay, ScenarioGameMode::Skirmish, "replay"),
        (DebugSessionContext::Disabled, ScenarioGameMode::Skirmish, "disabled"),
        (DebugSessionContext::Offline, ScenarioGameMode::Lan, "offline_lockstep_lan"),
    ] {
        let (mut sim, h_id) = setup_offline_arena(&rules, 701, 48);
        sim.spawn_object("GACNST", "Americans", 8, 8, 0, &rules).expect("GACNST");
        sim.set_debug_session_context(ctx);
        sim.session.set_game_mode(mode);

        let before = (
            sim.houses.get(&h_id).unwrap().economy().credits(),
            sim.debug_tools.flags,
            sim.debug_tools.pending,
            sim.houses.order().len(),
            sim.entities().len(),
            sim.state_hash(),
        );
        assert!(!sim.trainer_available(), "{label} must report trainer_available() == false");
        assert_eq!(
            sim.set_cheat_flags(CheatFlags { infinite_money: true, ..CheatFlags::default() }),
            Err(DebugToolsError::Unavailable)
        );
        assert_eq!(
            sim.request_trainer_action(TrainerAction::HealAll),
            Err(DebugToolsError::Unavailable)
        );
        assert_eq!(sim.trainer_add_credits(50_000), Err(DebugToolsError::Unavailable));
        assert_eq!(
            sim.trainer_deploy_helper_ai(Some((12, 12)), &rules),
            Err(DebugToolsError::Unavailable)
        );
        assert_eq!(
            sim.trainer_launch_strategic_airdrop(8, false, (24, 24), &rules),
            Err(DebugToolsError::Unavailable)
        );

        let after = (
            sim.houses.get(&h_id).unwrap().economy().credits(),
            sim.debug_tools.flags,
            sim.debug_tools.pending,
            sim.houses.order().len(),
            sim.entities().len(),
            sim.state_hash(),
        );
        assert_eq!(before, after, "{label} rejected calls must leave simulation 100% unchanged");
        rejections.insert(label.to_owned(), serde_json::json!({"exact_unavailable_zero_side_effects": true}));
    }

    emit_json_artifact(
        "IRON_SANDBOX_INTERFACE_OUT",
        "interface_1_default_off_and_isolation",
        &serde_json::json!({
            "suite": "interface_suite_1_default_off_cheats_and_offline_isolation",
            "live_offline_default_inert_after_20_ticks": true,
            "non_offline_and_lockstep_rejections": rejections,
        }),
    );
}

#[test]
fn interface_suite_2_dynamic_ai_lifecycle_beacons_tier_absorb_dismiss() {
    let rules = synthetic_full_rules();
    let (mut sim, human) = setup_offline_arena(&rules, 702, 64);
    let russians = sim.interner.intern("Russians");
    sim.spawn_object("GACNST", "Americans", 8, 8, 0, &rules).expect("Americans GACNST");
    sim.spawn_object("GACNST", "Russians", 52, 52, 0, &rules).expect("Russians GACNST");

    let (ally_key, _) = sim
        .trainer_spawn_dynamic_ai_at_cell(Some((16, 16)), AiSpawnAllegiance::AllyHelper, 0, None, &rules)
        .expect("spawn AllyHelper");
    let (warlord_key, _) = sim
        .trainer_spawn_dynamic_ai_at_cell(Some((40, 16)), AiSpawnAllegiance::IndependentWarlord, 1, None, &rules)
        .expect("spawn IndependentWarlord");
    let (enemy_key, _) = sim
        .trainer_spawn_dynamic_ai_at_cell(Some((40, 40)), AiSpawnAllegiance::EnemyReinforcement, 1, None, &rules)
        .expect("spawn EnemyReinforcement");

    let ally_id = sim.interner.intern(&ally_key);
    let warlord_id = sim.interner.intern(&warlord_key);
    let enemy_id = sim.interner.intern(&enemy_key);
    // COMPLETE 10-pair reciprocal allegiance matrix across all 5 houses!
    let expected_allied = |a: InternedId, b: InternedId| -> bool {
        a == b
            || (a == human && b == ally_id)
            || (a == ally_id && b == human)
            || (a == russians && b == enemy_id)
            || (a == enemy_id && b == russians)
    };
    let all_five = [human, russians, ally_id, warlord_id, enemy_id];
    for &a in &all_five {
        for &b in &all_five {
            if a == b {
                continue;
            }
            assert_eq!(
                sim.house_alliances.is_allied(&sim.interner, a, b),
                expected_allied(a, b),
                "allegiance mismatch for ({}, {})",
                sim.interner.resolve(a),
                sim.interner.resolve(b),
            );
        }
    }

    // Tactical beacons CRUD verifying surviving beacon ID, kind, and exact coordinates!
    let b1 = sim.trainer_add_tactical_beacon(AiBeaconKind::GroundAttack, (40, 40)).unwrap();
    let b2 = sim.trainer_add_tactical_beacon(AiBeaconKind::DefendRally, (14, 14)).unwrap();
    assert_eq!(sim.trainer_ai_doctrine().beacons.len(), 2);
    assert!(sim.trainer_remove_tactical_beacon(b1.id).unwrap());
    assert_eq!(sim.trainer_ai_doctrine().beacons.len(), 1);
    let survivor = &sim.trainer_ai_doctrine().beacons[0];
    assert_eq!(survivor.id, b2.id);
    assert_eq!(survivor.kind, AiBeaconKind::DefendRally);
    assert_eq!(survivor.cell, (14, 14));
    sim.trainer_clear_tactical_beacons().unwrap();
    assert!(sim.trainer_ai_doctrine().beacons.is_empty());

    // Capture exact helper entity IDs before absorption!
    let helper_entities: Vec<u64> = sim
        .entities()
        .values()
        .filter(|e| e.owner() == ally_id && e.lifecycle.object_alive())
        .map(|e| e.stable_id())
        .collect();
    assert!(!helper_entities.is_empty(), "AllyHelper must own live entities before absorb");

    sim.trainer_update_ai_doctrine(|d| d.prod_speed = AiProdSpeed::Ultra4x).unwrap();
    assert_eq!(sim.trainer_ai_doctrine().prod_speed, AiProdSpeed::Ultra4x);
    step_sim(&mut sim, &rules, 5);

    sim.request_trainer_action(TrainerAction::AbsorbHelperAi).unwrap();
    step_sim(&mut sim, &rules, 2);
    assert_eq!(sim.trainer_helper_ai_count(), 0);
    for &eid in &helper_entities {
        let ent = sim.entities().get(eid).expect("absorbed helper entity must still exist");
        assert_eq!(ent.owner(), human, "absorbed helper entity {eid} must transfer ownership to human");
    }

    // Dismiss remaining dynamic AIs -> exact count == 2, houses defeated, their entities removed,
    // AND absorbed helper entities owned by human preserved alive!
    let dismissed = sim.trainer_dismiss_all_dynamic_ais(&rules).unwrap();
    assert_eq!(dismissed, 2, "must dismiss exactly Warlord + EnemyReinforcement");
    assert!(sim.debug_tools.warlord_ai_houses.is_empty());
    assert!(sim.debug_tools.enemy_reinforcement_ai_houses.is_empty());
    assert!(sim.houses.get(&warlord_id).unwrap().is_defeated());
    assert!(sim.houses.get(&enemy_id).unwrap().is_defeated());
    assert_eq!(
        sim.entities().values().filter(|e| (e.owner() == warlord_id || e.owner() == enemy_id) && e.lifecycle.object_alive()).count(),
        0,
        "dismissed dynamic AI entities must be removed"
    );
    for &eid in &helper_entities {
        assert!(
            sim.entities().get(eid).is_some_and(|e| e.lifecycle.object_alive() && e.owner() == human),
            "dismissing other AIs must preserve absorbed helper assets"
        );
    }

    emit_json_artifact(
        "IRON_SANDBOX_INTERFACE_OUT",
        "interface_2_dynamic_ai_lifecycle",
        &serde_json::json!({
            "suite": "interface_suite_2_dynamic_ai_lifecycle_beacons_tier_absorb_dismiss",
            "allegiance_matrix_verified": true,
            "surviving_beacon_verified": true,
            "absorbed_entity_count": helper_entities.len(),
            "dismissed_exact": dismissed,
        }),
    );
}

#[test]
fn interface_suite_3_strategic_airdrop_8_and_10_planes_and_custom_squad() {
    let rules = synthetic_full_rules();
    let (mut sim, human) = setup_offline_arena(&rules, 703, 64);
    sim.set_playfield_bounds_for_test(Some(crate::sim::cell_rect::PlayfieldBounds {
        base: 64,
        off_fc: -256,
        off_100: -256,
        off_104: 512,
        off_108: 512,
    }));
    sim.set_playfield_size_height_for_test(Some(64));
    sim.spawn_object("GACNST", "Americans", 34, 34, 0, &rules).expect("Americans GACNST");
    sim.spawn_object("GACNST", "Russians", 56, 56, 0, &rules).expect("Russians GACNST");

    // 1. Default 8-plane 3:1 light-combined division: exact manifest = 48 infantry + 16 vehicles!
    let launched_8 = sim
        .trainer_launch_strategic_airdrop(8, false, (44, 26), &rules)
        .expect("launch 8-plane default airdrop");
    assert_eq!(launched_8, 8);
    let mut wave1_inf_ids = BTreeSet::new();
    let mut wave1_veh_ids = BTreeSet::new();
    for &pid in sim.debug_tools.strategic_airdrop.active_planes.keys() {
        let pax = sim
            .entities()
            .get(pid)
            .unwrap()
            .passenger_role()
            .cargo()
            .unwrap()
            .passengers();
        assert_eq!(pax.len(), 8, "each default plane must carry 6 inf + 2 veh = 8");
        let mut plane_inf = 0usize;
        let mut plane_veh = 0usize;
        for &cid in pax {
            match sim.entities().get(cid).unwrap().category() {
                EntityCategory::Infantry => {
                    assert!(wave1_inf_ids.insert(cid), "duplicate infantry passenger ID {cid}");
                    plane_inf += 1;
                }
                EntityCategory::Unit => {
                    assert!(wave1_veh_ids.insert(cid), "duplicate vehicle passenger ID {cid}");
                    plane_veh += 1;
                }
                other => panic!("unexpected default cargo category: {other:?}"),
            }
        }
        assert_eq!((plane_inf, plane_veh), (6, 2), "each default plane must carry exactly 6 inf + 2 veh");
    }
    assert_eq!(wave1_inf_ids.len(), 48, "8-plane 3:1 manifest must carry exactly 48 unique infantry");
    assert_eq!(wave1_veh_ids.len(), 16, "8-plane 3:1 manifest must carry exactly 16 unique vehicles");

    step_sim(&mut sim, &rules, 400);
    assert!(sim.debug_tools.strategic_airdrop.active_planes.is_empty());
    for &cid in wave1_inf_ids.iter().chain(wave1_veh_ids.iter()) {
        let e = sim.entities().get(cid).expect("paradropped unit must exist");
        assert!(e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.is_falling_down());
        assert_eq!(e.owner(), human);
    }

    // 2. Custom vehicle-only squad (`HTNK`) 10-plane airdrop: exact manifest = 4 HTNK/plane = 40!
    let seed_htnk = sim.spawn_object("HTNK", "Americans", 36, 36, 0, &rules).expect("seed HTNK");
    sim.substrate.entities.get_mut(seed_htnk).unwrap().seldom.selection.select();
    assert_eq!(sim.trainer_record_selected_as_ai_squad(&rules).unwrap(), 1);

    let launched_10 = sim
        .trainer_launch_strategic_airdrop(10, true, (40, 34), &rules)
        .expect("launch 10-plane custom squad airdrop");
    assert_eq!(launched_10, 10);
    let mut custom_htnk_ids = BTreeSet::new();
    for &pid in sim.debug_tools.strategic_airdrop.active_planes.keys() {
        let pax = sim
            .entities()
            .get(pid)
            .unwrap()
            .passenger_role()
            .cargo()
            .unwrap()
            .passengers();
        assert_eq!(pax.len(), 4, "vehicle-only custom manifest must pack exactly 4 HTNK per plane");
        for &cid in pax {
            let e = sim.entities().get(cid).unwrap();
            assert_eq!(sim.interner.resolve(e.type_ref()), "HTNK", "no unintended cargo allowed");
            assert!(custom_htnk_ids.insert(cid), "duplicate custom HTNK ID {cid}");
        }
    }
    assert_eq!(custom_htnk_ids.len(), 40, "10-plane custom HTNK wave must carry exactly 40 unique HTNK");

    step_sim(&mut sim, &rules, 400);
    assert!(
        sim.debug_tools.strategic_airdrop.active_planes.is_empty(),
        "all 10 custom-wave planes must recycle off-map"
    );
    for &cid in &custom_htnk_ids {
        let e = sim.entities().get(cid).expect("custom HTNK must exist");
        assert!(e.lifecycle.object_alive() && !e.lifecycle.in_limbo() && !e.is_falling_down());
        assert_eq!(e.owner(), human);
    }

    emit_json_artifact(
        "IRON_SANDBOX_INTERFACE_OUT",
        "interface_3_strategic_airdrop",
        &serde_json::json!({
            "suite": "interface_suite_3_strategic_airdrop_8_and_10_planes_and_custom_squad",
            "default_8_planes_exact_manifest": {"infantry": 48, "vehicles": 16},
            "custom_10_planes_exact_htnk": 40,
            "all_planes_recycled": true,
        }),
    );
}

#[test]
fn interface_suite_4_superweapon_stockpile_reveal_map_and_fire_into_shroud() {
    let rules = synthetic_full_rules();
    let (mut sim, human) = setup_offline_arena(&rules, 704, 48);
    sim.set_playfield_size_height_for_test(None);
    sim.spawn_object("GACNST", "Americans", 6, 6, 0, &rules).expect("GACNST");
    sim.spawn_object("GASHROUD", "Americans", 10, 6, 0, &rules).expect("GASHROUD");
    sim.spawn_object("GACNST", "Russians", 42, 42, 0, &rules).expect("enemy GACNST");

    let sw_id = sim
        .trainer_grant_superweapon("ShroudCheckSW", false, &rules)
        .expect("grant ShroudCheckSW");
    let far_cell = (40_u16, 40_u16);
    assert!(!sim.fog.is_cell_revealed(human, far_cell.0, far_cell.1));
    assert_eq!(
        sim.super_weapon_target_check(&rules, human, sw_id, far_cell, false),
        Err(TargetReject::TargetShrouded),
        "SW.FireIntoShroud=no MUST return exact Err(TargetReject::TargetShrouded) while shrouded"
    );

    // 1. Isolate `reveal_map = true` ALONE (no stockpile/ready changes yet)!
    let mut reveal_only = CheatFlags::default();
    reveal_only.reveal_map = true;
    sim.set_cheat_flags(reveal_only).unwrap();
    step_sim(&mut sim, &rules, 2);
    assert!(sim.fog.is_cell_revealed(human, far_cell.0, far_cell.1));
    assert_eq!(
        sim.super_weapon_target_check(&rules, human, sw_id, far_cell, false),
        Ok(()),
        "reveal_map alone must clear TargetReject::TargetShrouded"
    );

    // 2. Now enable `sw_charge_cap = 3` + `SuperweaponsReady`, fire 3 times, verify 4th rejected!
    let mut with_cap = reveal_only;
    with_cap.sw_charge_cap = 3;
    sim.set_cheat_flags(with_cap).unwrap();
    sim.request_trainer_action(TrainerAction::SuperweaponsReady).unwrap();
    step_sim(&mut sim, &rules, 2);
    assert_eq!(
        sim.super_weapons.get(&human).and_then(|m| m.get(&sw_id)).map(|i| i.stored_charges()),
        Some(3)
    );
    let overlay_reg = crate::rules::overlay_types::OverlayTypeRegistry::empty();
    let mut fx = FrameEffects::empty();
    for expected_left in [2u16, 1u16, 0u16] {
        assert!(sim.fire_super_weapon(&rules, human, sw_id, far_cell, Some(&overlay_reg), &mut fx, false));
        assert_eq!(
            sim.super_weapons.get(&human).and_then(|m| m.get(&sw_id)).map(|i| i.stored_charges()),
            Some(expected_left)
        );
    }
    assert!(
        !sim.fire_super_weapon(&rules, human, sw_id, far_cell, Some(&overlay_reg), &mut fx, false),
        "4th immediate launch after exhausting stockpile must be rejected"
    );

    emit_json_artifact(
        "IRON_SANDBOX_INTERFACE_OUT",
        "interface_4_sw_stockpile_and_reveal_map",
        &serde_json::json!({
            "suite": "interface_suite_4_superweapon_stockpile_reveal_map_and_fire_into_shroud",
            "exact_target_shrouded_before": true,
            "isolated_reveal_map_clears_shroud": true,
            "three_banked_shots_fired_and_4th_rejected": true,
        }),
    );
}

#[test]
fn interface_suite_5_overcap_lv5_tech_bypass_12_refits_and_11_mutations() {
    let rules = synthetic_full_rules();
    let (mut sim, human) = setup_offline_arena(&rules, 705, 48);
    sim.spawn_object("GACNST", "Americans", 8, 8, 0, &rules).expect("GACNST");
    sim.spawn_object("GAWEAP", "Americans", 12, 8, 0, &rules).expect("GAWEAP");
    sim.spawn_object("GATECH", "Americans", 16, 8, 0, &rules).expect("GATECH");
    sim.spawn_object("GACNST", "Russians", 38, 38, 0, &rules).expect("enemy GACNST");
    let tank = sim.spawn_object("MTNK", "Americans", 14, 14, 0, &rules).expect("MTNK");
    sim.substrate.entities.get_mut(tank).unwrap().seldom.selection.select();

    // 1. Step-by-step promotion verification: 0 -> 1 -> 2 -> 2 (cap), then 2 -> 3 -> 4 -> 5 -> 5!
    assert_eq!(sim.trainer_overcap_rank(tank), 0);
    for expected in [1u8, 2, 2] {
        sim.request_trainer_action(TrainerAction::PromoteSelected).unwrap();
        step_sim(&mut sim, &rules, 1);
        assert_eq!(sim.trainer_overcap_rank(tank), expected);
    }
    let mut flags = CheatFlags::default();
    flags.overcap_vet_enabled = true;
    sim.set_cheat_flags(flags).unwrap();
    for expected in [3u8, 4, 5, 5] {
        sim.request_trainer_action(TrainerAction::PromoteSelected).unwrap();
        step_sim(&mut sim, &rules, 1);
        assert_eq!(sim.trainer_overcap_rank(tank), expected);
    }

    // 2. Real campaign technology gate bypass: explicitly set Campaign mode + house TL=3,
    //    `HTNK` (TL=7) is rejected before `tech_boost` and admitted after `tech_boost=true`,
    //    while internal `TL11_UNIT` (base TL=11), `TLNEG_UNIT` (TL=-1), and `BuildLimit=1`
    //    (`LIMITED_UNIT`) are STILL strictly enforced!
    sim.session.set_game_mode(ScenarioGameMode::Campaign);
    if let Some(h) = sim.houses.get_mut(&human) {
        h.set_tech_level_for_test(3);
    }
    let htnk_obj = rules.object("HTNK").unwrap();
    let tl11_obj = rules.object("TL11_UNIT").unwrap();
    let tlneg_obj = rules.object("TLNEG_UNIT").unwrap();
    let limited_obj = rules.object("LIMITED_UNIT").unwrap();
    assert!(
        !crate::sim::production::buildable_by_player(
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
            human,
            htnk_obj,
        ),
        "HTNK (TL=7) must be rejected at campaign TL=3 before tech_boost"
    );
    flags.tech_boost = true;
    sim.set_cheat_flags(flags).unwrap();
    assert!(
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
            human,
            htnk_obj,
        ),
        "HTNK (TL=7) must be admitted once tech_boost=true"
    );
    assert!(
        !crate::sim::production::buildable_by_player(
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
            human,
            tl11_obj,
        ),
        "base TL=11 internal actor must STILL be excluded from player sidebar under tech_boost"
    );
    assert!(
        !crate::sim::production::buildable_by_player(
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
            human,
            tlneg_obj,
        ),
        "TL=-1 internal actor must STILL be excluded under tech_boost"
    );
    // Positive control: BEFORE spawning LIMITED_UNIT, player factory admits it!
    assert!(
        crate::sim::production::player_factory_for_new_order(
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
            human,
            limited_obj,
        )
        .is_some(),
        "positive control: LIMITED_UNIT must be buildable BEFORE reaching BuildLimit=1"
    );
    // Spawn 1 LIMITED_UNIT (BuildLimit=1) -> must now be blocked even with tech_boost=true!
    sim.spawn_object("LIMITED_UNIT", "Americans", 16, 14, 0, &rules).expect("spawn LIMITED_UNIT");
    assert!(
        crate::sim::production::player_factory_for_new_order(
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
            human,
            limited_obj,
        )
        .is_none(),
        "BuildLimit=1 must still be enforced when only tech_boost is enabled"
    );

    // 3. Armory: zero-RP rejection, starter-4-RP spend & exhaustion, clear-slot refund,
    //    exact slot mapping, and all 12 classic refits!
    let mut locked_armory = CommanderArmory::default();
    locked_armory.bonus_rp = 0;
    let first_slot = crate::sim::armory::ARMORY_SLOTS[0];
    let second_slot = crate::sim::armory::ARMORY_SLOTS[1];
    let third_slot = crate::sim::armory::ARMORY_SLOTS[2];
    let first_bp = crate::sim::armory::available_blueprints_for_slot(first_slot.key, &rules)[0];
    let second_bp = crate::sim::armory::available_blueprints_for_slot(second_slot.key, &rules)[0];
    let third_bp = crate::sim::armory::available_blueprints_for_slot(third_slot.key, &rules)[0];
    assert!(
        locked_armory.select_blueprint(first_slot.key, Some(first_bp.id)).is_err(),
        "locked armory with 0 RP must reject 2-RP blueprint"
    );
    let mut starter_armory = CommanderArmory::default();
    assert_eq!(starter_armory.available_rp(), 4, "default armory grants 4 starter RP");
    starter_armory.select_blueprint(first_slot.key, Some(first_bp.id)).unwrap();
    starter_armory.select_blueprint(second_slot.key, Some(second_bp.id)).unwrap();
    assert_eq!(starter_armory.available_rp(), 0);
    assert!(
        starter_armory.select_blueprint(third_slot.key, Some(third_bp.id)).is_err(),
        "3rd blueprint must be rejected once 4 starter RP are exhausted"
    );
    starter_armory.select_blueprint(first_slot.key, None).unwrap();
    assert_eq!(starter_armory.available_rp(), 2, "clearing slot must refund 2 RP");
    starter_armory.select_blueprint(third_slot.key, Some(third_bp.id)).unwrap();

    let mut armory = CommanderArmory::default();
    armory.sandbox_unlock_all = true;
    let mut equipped_refits = BTreeSet::new();
    for slot in crate::sim::armory::ARMORY_SLOTS {
        for bp in crate::sim::armory::available_blueprints_for_slot(slot.key, &rules) {
            let crate::sim::armory::ArmoryBlueprintKind::ClassicRefit(kind) = bp.kind;
            armory.select_blueprint(slot.key, Some(bp.id)).unwrap();
            assert_eq!(
                armory.slot_blueprints.get(slot.key).map(String::as_str),
                Some(bp.id),
                "exact slot_blueprints mapping must update for {}",
                slot.key
            );
            assert!(armory.has_refit(kind));
            equipped_refits.insert(kind as u8);
        }
        armory.select_blueprint(slot.key, None).unwrap();
        assert!(!armory.slot_blueprints.contains_key(slot.key), "clearing slot must remove entry");
    }
    assert_eq!(equipped_refits.len(), 12);

    // 4. Exercise ALL 11 EnemyMutationFlags individually AND prove live enemy_regen gameplay effect
    //    while keeping player units isolated!
    let setters: [(&str, fn(&mut EnemyMutationFlags, bool)); 11] = [
        ("enemy_armor_boost", |m, v| m.enemy_armor_boost = v),
        ("enemy_damage_boost", |m, v| m.enemy_damage_boost = v),
        ("enemy_regen", |m, v| m.enemy_regen = v),
        ("enemy_death_iron", |m, v| m.enemy_death_iron = v),
        ("enemy_summon_portals", |m, v| m.enemy_summon_portals = v),
        ("enemy_sw_mutation", |m, v| m.enemy_sw_mutation = v),
        ("enemy_epic_units", |m, v| m.enemy_epic_units = v),
        ("enemy_hyper_expand", |m, v| m.enemy_hyper_expand = v),
        ("avenger", |m, v| m.avenger = v),
        ("transmutation", |m, v| m.transmutation = v),
        ("tower_rush", |m, v| m.tower_rush = v),
    ];
    for (name, setter) in setters {
        let mut m = EnemyMutationFlags::default();
        setter(&mut m, true);
        assert_eq!(m.active_count(), 1, "enabling {name} alone must give active_count == 1");
        setter(&mut m, false);
        assert_eq!(m.active_count(), 0, "disabling {name} must return active_count == 0");
    }
    // Live gameplay proof for `enemy_regen` WITH negative disabled baseline first!
    let human_rookie = sim
        .spawn_object("MTNK", "Americans", 18, 14, 0, &rules)
        .expect("human rookie MTNK");
    let enemy_tank = sim.spawn_object("MTNK", "Russians", 34, 34, 0, &rules).expect("enemy MTNK");
    sim.substrate.entities.get_mut(human_rookie).unwrap().health.set(100);
    sim.substrate.entities.get_mut(enemy_tank).unwrap().health.set(100);
    // Negative baseline: with enemy_regen=false, NEITHER rookie tank heals over 45 ticks!
    step_sim(&mut sim, &rules, 45);
    assert_eq!(
        sim.entities().get(enemy_tank).unwrap().health.current(),
        100,
        "negative control: disabled enemy_regen must NOT heal damaged rookie enemy"
    );
    assert_eq!(
        sim.entities().get(human_rookie).unwrap().health.current(),
        100,
        "negative control: rookie player tank must stay at 100 HP"
    );
    // Positive proof: enable enemy_regen -> enemy heals > 100 while player stays at exact 100!
    sim.trainer_update_commander_profile(|p| {
        p.enemy_mutations = EnemyMutationFlags {
            enemy_regen: true,
            ..EnemyMutationFlags::default()
        };
    })
    .unwrap();
    step_sim(&mut sim, &rules, 45);
    assert!(
        sim.entities().get(enemy_tank).unwrap().health.current() > 100,
        "enemy_regen must visibly heal damaged enemy unit"
    );
    assert_eq!(
        sim.entities().get(human_rookie).unwrap().health.current(),
        100,
        "enemy_regen must NOT heal rookie player units"
    );

    emit_json_artifact(
        "IRON_SANDBOX_INTERFACE_OUT",
        "interface_5_vet_armory_mutations",
        &serde_json::json!({
            "suite": "interface_suite_5_overcap_lv5_tech_bypass_12_refits_and_11_mutations",
            "step_by_step_rank_0_to_5_verified": true,
            "tech_boost_and_build_limit_retention_verified": true,
            "armory_rp_rejection_and_12_refits_verified": true,
            "all_11_mutations_isolated_and_live_regen_verified": true,
        }),
    );
}

#[test]
fn headless_matrix_8_regression_toml_fuzz_and_multicycle_sav() {
    let rules = synthetic_full_rules();
    let t0 = Instant::now();

    // 1. `build_site.rs`: WaterBound (`GAYARD`) MUST reject bridge-flagged water under
    //    build-on-ruins / dynamic AI, while accepting open water without bridge flags!
    let (mut sim, human) = setup_offline_arena(&rules, 808, 48);
    sim.debug_tools.sandbox_activated = true;
    sim.debug_tools.modified = true;
    sim.spawn_object("GACNST", "Americans", 30, 30, 0, &rules).expect("Americans GACNST");
    sim.spawn_object("GACNST", "Russians", 40, 40, 0, &rules).expect("Russians GACNST");
    flood(
        &mut sim,
        &rules,
        48,
        (4..20_u16).flat_map(|y| (4..20_u16).map(move |x| (x, y))),
    );
    let t = sim
        .map
        .resolved_terrain
        .as_mut()
        .expect("arena resolved_terrain must exist");
    for bx in 8..=12_u16 {
        let cell = NativeCellQuery::canonical(t).lookup((bx as i16, 10));
        let existing = NativeCellQuery::canonical(t).flags(cell);
        t.write_native_cell_flags(cell, existing | BRIDGE_FLAG_STRUCTURAL);
    }
    let mut flags = CheatFlags::default();
    flags.build_on_ruins = true;
    sim.set_cheat_flags(flags).unwrap();
    let gayard_ty = rules.object("GAYARD").expect("GAYARD");
    assert!(
        !sim.can_place_building_at_for_house_for_test(&rules, gayard_ty, (9, 9), Some(human)),
        "WaterBound GAYARD must reject bridge-flagged water cell even under build_on_ruins"
    );
    assert!(
        sim.can_place_building_at_for_house_for_test(&rules, gayard_ty, (6, 6), Some(human)),
        "positive control: WaterBound GAYARD must accept open non-bridge water cell"
    );

    // 2. `cheats.rs`:
    //    (a) `BuffSelectedHp` repeated clicks stay strictly capped at 3x base strength (never 9x)!
    //    (b) `pending_helper_spawns` drains even when CheatFlags are completely default/off!
    //    (c) Beacon eviction reconciles `helper_ai_beacon` ONLY on actual eviction (8th insert)!
    let mtnk = sim.spawn_object("MTNK", "Americans", 26, 26, 0, &rules).expect("MTNK");
    let base_hp = rules.object("MTNK").unwrap().strength;
    sim.substrate.entities.get_mut(mtnk).unwrap().seldom.selection.select();
    for _ in 0..3 {
        sim.request_trainer_action(TrainerAction::BuffSelectedHp).unwrap();
        step_sim(&mut sim, &rules, 1);
    }
    assert_eq!(
        sim.entities().get(mtnk).unwrap().health.current(),
        base_hp * 3,
        "repeated BuffSelectedHp must stay strictly capped at 3x base_strength"
    );

    sim.set_cheat_flags(CheatFlags::default()).unwrap();
    let pre_helpers = sim.trainer_helper_ai_count();
    sim.debug_tools.pending_helper_spawns.push_back((24, 30));
    step_sim(&mut sim, &rules, 10);
    assert!(
        sim.debug_tools.pending_helper_spawns.is_empty() && sim.trainer_helper_ai_count() > pre_helpers,
        "queued pending_helper_spawns must drain even with default CheatFlags"
    );

    let defend_b = sim
        .trainer_add_tactical_beacon(AiBeaconKind::DefendRally, (28, 28))
        .unwrap();
    assert_eq!(sim.trainer_helper_beacon(), Some((2, 28, 28)));
    for i in 0..7_i32 {
        sim.trainer_add_tactical_beacon(AiBeaconKind::AirSuperiority, (20 + i, 20)).unwrap();
    }
    assert!(
        sim.trainer_ai_doctrine().beacons.iter().any(|b| b.id == defend_b.id),
        "DefendRally beacon must still survive after 7 AirSuperiority inserts (cap=8)"
    );
    assert_eq!(
        sim.trainer_helper_beacon(),
        Some((2, 28, 28)),
        "helper_ai_beacon must NOT clear prematurely before DefendRally is evicted"
    );
    // 8th AirSuperiority insert evicts the oldest beacon (DefendRally)!
    sim.trainer_add_tactical_beacon(AiBeaconKind::AirSuperiority, (27, 20)).unwrap();
    assert!(
        !sim.trainer_ai_doctrine().beacons.iter().any(|b| b.id == defend_b.id),
        "8th AirSuperiority insert must evict oldest DefendRally beacon"
    );
    assert!(
        sim.trainer_helper_beacon().is_none(),
        "evicting DefendRally must clear dangling helper_ai_beacon"
    );

    // 3. Adversarial TOML Profile Fuzzer:
    //    (a) Unequivocally malformed payloads MUST return Err (never panic, never silently succeed).
    let malformed_payloads = [
        "[[[[[[[[",
        "require_all_types = [\"A\", \"B\"",
        "require_all_types = 999999999999999999999999999999999",
        "[[presets]]\nid = \"fuzz\"\nside_index = -999999999999\n",
        "[[presets]]\n[presets.weights]\nheavy_armor = -1\n",
        "[[presets]]\n[presets.weights]\nheavy_armor = NaN\n",
        "[[presets]]\n[presets.ext]\ndefense_build_time_multiplier = -0.0\ndefense_power_drain_multiplier = 1e308\n",
        "[[presets]]\n[[presets.ext.periodic_spawns]]\ninterval_frames = 0\ncount = 999999999\n",
        "[[presets]]\n[[presets.ext.airdrops]]\nbase_interval_frames = -5\nmax_active = 999999\n",
        "[[presets]]\n[[presets.ext.transport_payloads]]\npassengers = [\"\", \"中文🔥\", \"\\x00\"]\n",
        "[tuning]\nwarhead_emp_overrides = { A = \"bad\" }\n",
        "[[tuning.warhead_emp_overrides]]\nwarhead = \"\"\nframes = -1\n",
        "side_names_zh = [\"盟军\", \"苏军\", \"第三方\", \"第四方\", \"多余\", \"超长\"]\n",
        "key_without_equals\n=value_without_key\n===\n",
        "\"unterminated_string = \"abc\n",
        "[[presets]]\nid = \"p1\"\n[[presets]]\nid = \"p1\"\n",
        "[[presets]]\n[presets.ext.factory_caps]\nbarracks = 99999999999999\n",
        "[[presets]]\n[presets.ext.unit_caps]\nMTNK = 0\nHTNK = -5\n",
    ];
    let mut parsed_err = 0usize;
    for (idx, payload) in malformed_payloads.iter().enumerate() {
        assert!(
            crate::sim::ai_doctrine::parse_ai_profile_toml_pack(payload).is_err(),
            "malformed TOML payload #{idx} must return Err, not Ok"
        );
        parsed_err += 1;
    }
    //    (b) Empty/comment-only packs must not panic.
    let mut benign_cases = 0usize;
    for payload in ["", "\u{feff}", "# comment only\n   \r\n\t\n"] {
        let _ = crate::sim::ai_doctrine::parse_ai_profile_toml_pack(payload);
        benign_cases += 1;
    }
    //    (c) 12 valid generated multi-preset TOML packs MUST parse Ok AND decode exact fields.
    let mut generated_ok = 0usize;
    for seed in 0..12_usize {
        let mut s = String::from("require_all_types = [\"GACNST\", \"MTNK\"]\n");
        for k in 0..8 {
            let expected_w = 10 + (seed * 31 + k * 17) % 90;
            s.push_str(&format!(
                "[[presets]]\nid = \"gen_{seed}_{k}\"\nname_zh = \"测试{seed}_{k}\"\nside_index = {}\n[presets.weights]\nheavy_armor = {expected_w}\n[presets.ext.vehicle_queue]\nMTNK = {}\n",
                k % 4,
                1 + (k % 5)
            ));
        }
        let pack = crate::sim::ai_doctrine::parse_ai_profile_toml_pack(&s)
            .unwrap_or_else(|e| panic!("valid generated TOML pack {seed} failed to parse: {e}"));
        assert_eq!(pack.require_all_types, vec!["GACNST".to_owned(), "MTNK".to_owned()]);
        assert_eq!(pack.presets.len(), 8, "generated valid pack must parse all 8 presets");
        for (k, preset) in pack.presets.iter().enumerate() {
            assert_eq!(preset.id, format!("gen_{seed}_{k}"));
            assert_eq!(preset.name_zh, format!("测试{seed}_{k}"));
            assert_eq!(preset.side_index, (k % 4) as i32);
            assert_eq!(preset.weights.heavy_armor, (10 + (seed * 31 + k * 17) % 90) as u8);
            assert_eq!(
                preset.ext.vehicle_queue,
                vec![crate::sim::ai_doctrine::OwnedAiRatioItem {
                    type_id: "MTNK".to_owned(),
                    weight: (1 + (k % 5)) as u16,
                }]
            );
        }
        generated_ok += 1;
    }
    assert_eq!(parsed_err, malformed_payloads.len());
    assert_eq!(generated_ok, 12);

    // 4. Multi-cycle `.sav` roundtrip:
    //    - Capture live AI helper count & partially depleted stored_charges (2 < cap 3!)
    //    - Save #1 -> load (owner parity + helper continuity + exact charge 2) -> tick 50
    //    - Save #2 -> load into 2a & 2b -> tick 50 alongside uninterrupted cycle1 control!
    let mut sw_flags = CheatFlags::default();
    sw_flags.sw_charge_cap = 3;
    sw_flags.reveal_map = true;
    sim.set_cheat_flags(sw_flags).unwrap();
    let nuke_id = sim.trainer_grant_superweapon("NukeSpecial", false, &rules).unwrap();
    sim.request_trainer_action(TrainerAction::SuperweaponsReady).unwrap();
    step_sim(&mut sim, &rules, 4);
    assert_eq!(
        sim.super_weapons.get(&human).and_then(|m| m.get(&nuke_id)).map(|i| i.stored_charges()),
        Some(3),
        "SuperweaponsReady must fill stockpile to cap=3 before partial depletion"
    );
    let overlay_reg = crate::rules::overlay_types::OverlayTypeRegistry::empty();
    let mut fx = FrameEffects::empty();
    assert!(
        sim.fire_super_weapon(&rules, human, nuke_id, (40, 40), Some(&overlay_reg), &mut fx, false),
        "firing once must deplete stored_charges from 3 to partially-depleted 2"
    );
    assert_eq!(
        sim.super_weapons.get(&human).and_then(|m| m.get(&nuke_id)).map(|i| i.stored_charges()),
        Some(2),
        "pre-save stored_charges must be strictly below cap (2 < 3)"
    );
    // Keep an active helper AI alive across both save/load cycles (verify re-adoption + alliances).
    let helper_house_ids_pre: Vec<InternedId> = sim.debug_tools.helper_ai_houses.clone();
    assert!(!helper_house_ids_pre.is_empty(), "helper AI house IDs must be populated before save #1");
    step_sim(&mut sim, &rules, 46);
    let pre1_helpers = sim.trainer_helper_ai_count();
    let pre1_frame = sim.session().binary_frame();
    let pre1_charges = sim
        .super_weapons
        .get(&human)
        .and_then(|m| m.get(&nuke_id))
        .map(|i| i.stored_charges())
        .expect("nuke sw pre-save");
    assert!(pre1_helpers > 0, "at least one helper AI must be live before save #1");
    assert_eq!(
        pre1_charges, 2,
        "pre-save stored_charges must remain strictly partially depleted (got {pre1_charges}, cap=3)"
    );

    let terrain_template = sim.map.resolved_terrain.clone().expect("arena terrain");
    let speed_cfg = crate::sim::pathfinding::terrain_speed::TerrainSpeedConfig::default();
    let reload = |bytes: &[u8]| -> Simulation {
        let loaded = GameSnapshot::load(bytes).expect("GameSnapshot::load");
        let mut r = loaded.restore_references_for_test().expect("restore");
        r.rebuild_caches_after_load(terrain_template.clone(), speed_cfg, &rules);
        r.restore_map_authority_after_snapshot_load(&rules, &overlay_reg, None).expect("map auth");
        r.set_debug_session_context(DebugSessionContext::Offline);
        r
    };
    let assert_gameplay_owners_match = |label: &str, before: &[(&str, u64)], after: &[(&str, u64)]| {
        assert_eq!(before.len(), after.len(), "{label}: owner list length drift");
        // Snapshot reload intentionally excludes transient fog/RNG fold markers; verify all other gameplay owners match bit-for-bit.
        let diffs: Vec<(&str, &str)> = before
            .iter()
            .zip(after.iter())
            .filter(|((k1, a), (k2, b))| k1 != k2 || (*k1 != "fold_before_fog" && *k1 != "scenario_rng" && a != b))
            .map(|((k1, _), (k2, _))| (*k1, *k2))
            .collect();
        assert!(diffs.is_empty(), "{label}: unexpected state_hash_owners drift: {diffs:?}");
    };

    let pre1_owners = sim.state_hash_owners();
    let sav1 = GameSnapshot::save(&sim, 0, 0, "cycle1", 0);
    let mut cycle1 = reload(&sav1);
    assert_gameplay_owners_match("cycle1", &pre1_owners, &cycle1.state_hash_owners());
    assert_eq!(cycle1.session().binary_frame(), pre1_frame);
    assert_eq!(cycle1.trainer_helper_ai_count(), pre1_helpers, "helper AI count must survive save/load #1 via offline re-adoption");
    assert_eq!(cycle1.debug_tools.helper_ai_houses, helper_house_ids_pre, "exact helper AI house IDs must survive save/load #1");
    assert!(
        helper_house_ids_pre
            .iter()
            .all(|&h| cycle1.house_alliances.is_allied(&cycle1.interner, h, human)),
        "all helper AI alliances with player must survive save/load #1"
    );
    assert_eq!(
        cycle1.super_weapons.get(&human).and_then(|m| m.get(&nuke_id)).map(|i| i.stored_charges()),
        Some(2),
        "partially depleted stored_charges must NOT refill to cap or reset on load #1"
    );
    step_sim(&mut cycle1, &rules, 50);
    let pre2_frame = cycle1.session().binary_frame();
    assert!(pre2_frame > pre1_frame, "cycle1 must actually advance binary_frame during continuation");

    let pre2_owners = cycle1.state_hash_owners();
    let pre2_helpers = cycle1.trainer_helper_ai_count();
    let pre2_charges = cycle1
        .super_weapons
        .get(&human)
        .and_then(|m| m.get(&nuke_id))
        .map(|i| i.stored_charges())
        .expect("nuke sw pre-save #2");
    assert_eq!(pre2_helpers, pre1_helpers, "helper AI count must remain live before save #2");
    assert_eq!(pre2_charges, 2, "pre-save #2 stored_charges must stay strictly partially depleted (2 < cap 3)");
    let sav2 = GameSnapshot::save(&cycle1, 0, 0, "cycle2", 0);
    let mut cycle2a = reload(&sav2);
    let mut cycle2b = reload(&sav2);
    assert_gameplay_owners_match("cycle2", &pre2_owners, &cycle2a.state_hash_owners());
    assert_eq!(cycle2a.state_hash(), cycle2b.state_hash(), "multi-cycle save #2 must restore bit-identically");
    assert_eq!(cycle2a.trainer_helper_ai_count(), pre1_helpers, "helper AI count must survive save/load #2");
    assert_eq!(cycle2a.debug_tools.helper_ai_houses, helper_house_ids_pre, "exact helper AI house IDs must survive save/load #2");
    assert!(
        helper_house_ids_pre
            .iter()
            .all(|&h| cycle2a.house_alliances.is_allied(&cycle2a.interner, h, human)),
        "all helper AI alliances with player must survive save/load #2"
    );
    assert_eq!(
        cycle2a.super_weapons.get(&human).and_then(|m| m.get(&nuke_id)).map(|i| i.stored_charges()),
        Some(2),
        "partially depleted stored_charges (2 < cap 3) must survive 2 consecutive save->load->tick cycles intact"
    );

    // Step uninterrupted control (`cycle1`) AND both restored branches (`cycle2a`, `cycle2b`) by 50 ticks.
    step_sim(&mut cycle1, &rules, 50);
    step_sim(&mut cycle2a, &rules, 50);
    step_sim(&mut cycle2b, &rules, 50);
    assert!(
        cycle2a.session().binary_frame() > pre2_frame,
        "cycle2a must actually advance binary_frame during final continuation"
    );
    assert_eq!(cycle2a.session().binary_frame(), cycle1.session().binary_frame());
    assert_eq!(cycle2a.trainer_helper_ai_count(), pre1_helpers);
    assert_eq!(cycle2a.trainer_helper_ai_count(), cycle1.trainer_helper_ai_count());
    assert_eq!(cycle2a.debug_tools.helper_ai_houses, helper_house_ids_pre);
    assert!(
        helper_house_ids_pre
            .iter()
            .all(|&h| cycle2a.house_alliances.is_allied(&cycle2a.interner, h, human)),
        "all helper AI alliances with player must survive final 50-tick continuation"
    );
    assert_eq!(
        cycle2a.super_weapons.get(&human).and_then(|m| m.get(&nuke_id)).map(|i| i.stored_charges()),
        Some(2),
        "restored continuation stored_charges must stay exact Some(2) after final 50 ticks"
    );
    assert_eq!(
        cycle1.super_weapons.get(&human).and_then(|m| m.get(&nuke_id)).map(|i| i.stored_charges()),
        Some(2),
        "uninterrupted control stored_charges must also stay exact Some(2) after final 50 ticks"
    );
    assert_eq!(cycle2a.state_hash(), cycle2b.state_hash(), "multi-cycle continuation must be 100% deterministic");

    emit_json_artifact(
        "IRON_SANDBOX_HEADLESS_OUT",
        "matrix_8_r3_fuzz_and_multicycle_sav",
        &serde_json::json!({
            "scenario": "headless_matrix_8_regression_toml_fuzz_and_multicycle_sav",
            "wall_ms": t0.elapsed().as_millis(),
            "waterbound_bridge_veto_verified": true,
            "buff_hp_3x_cap_verified": true,
            "queued_helper_spawn_default_flags_drained": true,
            "beacon_eviction_reconciled": true,
            "toml_fuzz_malformed_err": parsed_err,
            "toml_fuzz_benign_cases": benign_cases,
            "toml_fuzz_generated_ok": generated_ok,
            "pre1_partial_charges": pre1_charges,
            "pre1_helpers": pre1_helpers,
            "final_frame": cycle2a.session().binary_frame(),
            "multicycle_sav_2x_roundtrip_hash": format!("{:016x}", cycle2a.state_hash()),
        }),
    );
}

#[test]
fn headless_matrix_9_long_endurance_2000ticks_multiseed() {
    let t0 = Instant::now();
    let tib_text = crate::sim::tiberium::test_support::tiberium_rules_text();
    let tib_overlays = &tib_text[tib_text.find("[OverlayTypes]").expect("OverlayTypes")..];
    let ore_extra = format!(
        "[Clear]\nFoot=100%\nTrack=100%\nWheel=100%\nHover=100%\nAmphibious=100%\n\
         [Tiberium]\nFoot=100%\nTrack=100%\nWheel=100%\nHover=100%\nAmphibious=100%\n\
         [Enter]\nRate=.016\n[Unload]\nRate=.016\n\
         [HARV]\nROT=5\nDock=GAREFN\nStorage=40\nMovementZone=Crusher\n\
         [GAREFN]\nNumberOfDocks=1\n\
         [Tiberiums]\n0=Riparius\n[Riparius]\nImage=1\nValue=25\n{tib_overlays}\n"
    );
    let rules = synthetic_full_rules_with_extra(&ore_extra);
    let overlay_reg = rules.retain_overlay_registry();
    let seeds: [u64; 3] = [901, 902, 903];
    let step_with_ore = |sim: &mut Simulation, ticks: usize| {
        for _ in 0..ticks {
            sim.apply_debug_tools(&rules);
            let grid = path_grid_snapshot(&sim.map.path_grid).map(|g| (*g).clone());
            let cmds = sim.take_due_commands();
            sim.advance_tick(&cmds, Some(&rules), grid.as_ref(), Some(&overlay_reg), 33);
        }
    };

    let build_endurance_sim =
        |seed: u64| -> (Simulation, InternedId, InternedId, Vec<InternedId>, InternedId) {
            let (mut sim, human) = setup_offline_arena(&rules, seed, 64);
            let mut flags = CheatFlags::default();
            flags.sw_charge_cap = 3;
            sim.set_cheat_flags(flags).expect("enable sw_charge_cap=3");
            sim.debug_tools.sandbox_activated = true;
            sim.debug_tools.modified = true;
            sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Normal1x;
            let russians = sim.interner.intern("Russians");
            sim.spawn_object("GACNST", "Americans", 4, 4, 0, &rules)
                .expect("spawn Americans GACNST");
            sim.spawn_object("GAPOWR", "Americans", 7, 4, 0, &rules)
                .expect("spawn Americans GAPOWR");
            sim.spawn_object("GASILO", "Americans", 4, 8, 0, &rules)
                .expect("spawn Americans GASILO");
            sim.spawn_object("GACNST", "Russians", 56, 56, 0, &rules)
                .expect("spawn Russians GACNST");
            if let Some(h) = sim.houses.get_mut(&human) {
                h.economy_mut().add_credits(30_000);
            }
            if let Some(h) = sim.houses.get_mut(&russians) {
                h.economy_mut().add_credits(30_000);
            }

            // Seed real registered Riparius ore cells (Image=1 -> OverlayTypes slot 102) near both bases
            // and update cell LandType via recalc_overlay_passability so miners detect genuine Tiberium.
            let mut ore_cells_placed = 0usize;
            if let (Some(ov), Some(terrain)) = (
                sim.map.overlay_grid.as_mut(),
                sim.map.resolved_terrain.as_mut(),
            ) {
                for ry in 21..27_u16 {
                    for rx in 20..26_u16 {
                        ov.place_overlay(rx, ry, 102, 8);
                        let _ = crate::sim::overlay_grid::recalc_overlay_passability(
                            ov,
                            terrain,
                            &overlay_reg,
                            rx,
                            ry,
                        );
                        if ov.cell(rx, ry).overlay_id == Some(102) {
                            ore_cells_placed += 1;
                        }
                    }
                }
                for ry in 36..42_u16 {
                    for rx in 36..42_u16 {
                        ov.place_overlay(rx, ry, 102, 8);
                        let _ = crate::sim::overlay_grid::recalc_overlay_passability(
                            ov,
                            terrain,
                            &overlay_reg,
                            rx,
                            ry,
                        );
                        if ov.cell(rx, ry).overlay_id == Some(102) {
                            ore_cells_placed += 1;
                        }
                    }
                }
            }
            assert!(
                ore_cells_placed >= 64,
                "seed {seed}: ore fixture must place at least 64 cells (got {ore_cells_placed})"
            );

            // Exercise real trainer superweapon grant + ready + single launch to reach
            // genuinely partially depleted stored_charges == 2 (< cap 3).
            let nuke_id = sim
                .trainer_grant_superweapon("NukeSpecial", false, &rules)
                .expect("grant NukeSpecial");
            sim.request_trainer_action(TrainerAction::SuperweaponsReady)
                .expect("fill stockpile");
            step_with_ore(&mut sim, 15);
            assert_eq!(
                sim.super_weapons
                    .get(&human)
                    .and_then(|m| m.get(&nuke_id))
                    .map(|i| i.stored_charges()),
                Some(3),
                "seed {seed}: stockpile must reach 3 before depletion"
            );
            let mut fx = FrameEffects::empty();
            let depleted = sim.fire_super_weapon(
                &rules,
                human,
                nuke_id,
                (32, 32),
                Some(&overlay_reg),
                &mut fx,
                false,
            );
            assert!(depleted, "seed {seed}: single launch must deplete stockpile 3->2");
            assert_eq!(
                sim.super_weapons
                    .get(&human)
                    .and_then(|m| m.get(&nuke_id))
                    .map(|i| i.stored_charges()),
                Some(2),
                "seed {seed}: partially depleted stored_charges must be exact 2 (< cap 3)"
            );

            // Register canonical AllyAI_1 / EnemyAI_1 houses with rich economy and active bases.
            let mut effects = FrameEffects::empty();
            let mut dynamic_ais = Vec::new();
            let specs: [(&str, u16, u16, bool); 2] = [
                ("AllyAI_1", 12, 14, true),
                ("EnemyAI_1", 46, 46, false),
            ];
            for (name, ax, ay, ally) in specs {
                let hid = sim.interner.intern(name);
                sim.houses.register(HouseState::new(
                    hid,
                    if ally { 0 } else { 1 },
                    Some(human),
                    false,
                    50_000,
                    10,
                ));
                if ally {
                    sim.make_ally(human, hid, &rules, None, &mut effects, false);
                    sim.make_ally(hid, human, &rules, None, &mut effects, false);
                    sim.debug_tools.helper_ai_houses.push(hid);
                } else {
                    sim.make_ally(russians, hid, &rules, None, &mut effects, false);
                    sim.make_ally(hid, russians, &rules, None, &mut effects, false);
                    sim.debug_tools.enemy_reinforcement_ai_houses.push(hid);
                }
                sim.spawn_object("GACNST", name, ax, ay, 0, &rules)
                    .expect("spawn AI GACNST");
                sim.spawn_object("GAPOWR", name, ax + 3, ay, 0, &rules)
                    .expect("spawn AI GAPOWR");
                sim.spawn_object("GAREFN", name, ax, ay + 3, 0, &rules)
                    .expect("spawn AI GAREFN");
                sim.spawn_object("GAWEAP", name, ax + 4, ay + 3, 0, &rules)
                    .expect("spawn AI GAWEAP");
                sim.spawn_object("GAPILE", name, ax + 3, ay.saturating_sub(3), 0, &rules)
                    .expect("spawn AI GAPILE");
                sim.spawn_object("GAAIRC", name, ax.saturating_sub(3), ay, 0, &rules)
                    .expect("spawn AI GAAIRC");
                let harv_id = sim
                    .spawn_object("HARV", name, ax + 1, ay + 5, 0, &rules)
                    .expect("spawn AI HARV");
                crate::sim::world::queue_and_commence(
                    &mut sim.substrate,
                    &sim.interner,
                    &sim.houses,
                    sim.map.resolved_terrain.as_ref(),
                    sim.session.binary_frame(),
                    harv_id,
                    MissionType::Harvest,
                    &rules,
                );
                for u in 0..3_u16 {
                    sim.spawn_object("MTNK", name, ax + 1 + u, ay + 6, 0, &rules)
                        .expect("spawn AI MTNK");
                }
                for a in 0..3_u16 {
                    sim.spawn_object("BEAG", name, ax.saturating_sub(3) + (a % 2), ay + (a / 2), 0, &rules)
                        .expect("spawn AI BEAG");
                }
                dynamic_ais.push(hid);
            }
            (sim, human, russians, dynamic_ais, nuke_id)
        };

    // Part 1: Deterministic 400-tick control on seed 901 crossing a live tier switch.
    let run_det_check = || -> Vec<u64> {
        let (mut sim, _, _, _, _) = build_endurance_sim(901);
        let mut hs = Vec::new();
        for tick in 1..=400_u32 {
            if tick == 201 {
                sim.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Fast2x;
            }
            step_with_ore(&mut sim, 1);
            if matches!(tick, 100 | 200 | 300 | 400) {
                hs.push(sim.state_hash());
            }
        }
        hs
    };
    let det_a = run_det_check();
    let det_b = run_det_check();
    assert_eq!(
        det_a, det_b,
        "endurance seed 901 must be 100% bit-deterministic across tier switch"
    );

    // Part 2: Full 3-seed x 2,000-tick endurance run with mid-match .sav roundtrip at tick 1,000,
    // authoritative state_hash_owners comparison, dual restored deterministic continuation, and
    // uninterrupted control run.
    let speed_cfg = crate::sim::pathfinding::terrain_speed::TerrainSpeedConfig::default();
    let mut seed_reports = Vec::new();
    for &seed in &seeds {
        let s0 = Instant::now();
        let (mut sim, human, _russians, dynamic_ais, nuke_id) = build_endurance_sim(seed);
        let terrain_template = sim.map.resolved_terrain.clone().expect("arena terrain");
        let dynamic_set: BTreeSet<InternedId> = dynamic_ais.iter().copied().collect();
        let mut seen_ids: BTreeSet<u64> = sim.entities().values().map(|e| e.stable_id()).collect();

        // Per-house consecutive rich-credit build-stall tracking (only counts eligible ticks).
        let mut consec_rich_stall: BTreeMap<InternedId, u32> =
            dynamic_ais.iter().map(|&h| (h, 0u32)).collect();
        let mut max_rich_build_stall_ticks: u32 = 0;
        let mut rich_eligible_ticks_by_house: BTreeMap<InternedId, u32> =
            dynamic_ais.iter().map(|&h| (h, 0u32)).collect();
        let mut produced_by_house: BTreeMap<InternedId, u64> =
            dynamic_ais.iter().map(|&h| (h, 0u64)).collect();

        // Harvester coverage & movement/mission progress (retire dead IDs cleanly).
        let mut harv_last_state: BTreeMap<u64, ((u16, u16), i32)> = BTreeMap::new();
        let mut harv_stall_ticks: BTreeMap<u64, u32> = BTreeMap::new();
        let mut max_harv_stall_ticks: u32 = 0;
        let mut harv_alive_observed_ticks: u64 = 0;
        let mut harv_progress_events: u64 = 0;

        // Aircraft engagement & firing telemetry.
        let mut air_prev_ammo: BTreeMap<u64, i32> = BTreeMap::new();
        let mut air_non_fire_ticks: BTreeMap<u64, u32> = BTreeMap::new();
        let mut max_air_full_ammo_stall_ticks: u32 = 0;
        let mut air_ammo_expenditures: u64 = 0;

        let mut peak_living_entities: usize = 0;
        let mut sav_roundtrip_verified = false;
        let mut restored_continuation_deterministic = false;
        let mut control_opt: Option<Simulation> = None;
        let mut twin_restored_opt: Option<Simulation> = None;

        for tick in 1..=2000_u32 {
            let apply_tier = |s: &mut Simulation| match tick {
                501 => s.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Fast2x,
                1001 => s.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Ultra4x,
                1501 => s.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Burst1000,
                _ => {}
            };
            apply_tier(&mut sim);
            step_with_ore(&mut sim, 1);
            if let Some(ref mut ctrl) = control_opt {
                apply_tier(ctrl);
                step_with_ore(ctrl, 1);
            }
            if let Some(ref mut twin) = twin_restored_opt {
                apply_tier(twin);
                step_with_ore(twin, 1);
                if matches!(tick, 1250 | 1500 | 1750 | 2000) {
                    assert_eq!(
                        sim.state_hash(),
                        twin.state_hash(),
                        "seed {seed} tick {tick}: post-load continuation must be bit-identical"
                    );
                }
            }

            // Mid-match .sav roundtrip at tick 1,000 using full production load sequence.
            // First fire one banked shot at tick 1,000 (right before save) so stored_charges is
            // strictly partially depleted (`< cap 3`, i.e. 2) even after 900+ ticks of natural recharge!
            if tick == 1000 {
                let before_pre_fire = sim
                    .super_weapons
                    .get(&human)
                    .and_then(|m| m.get(&nuke_id))
                    .map(|i| i.stored_charges())
                    .unwrap_or(0);
                assert!(
                    before_pre_fire >= 2,
                    "seed {seed}: silo stockpile must remain charged through tick 1000 (got {before_pre_fire})"
                );
                if before_pre_fire == 3 {
                    let mut pre_fx = FrameEffects::empty();
                    assert!(
                        sim.fire_super_weapon(
                            &rules,
                            human,
                            nuke_id,
                            (34, 34),
                            Some(&overlay_reg),
                            &mut pre_fx,
                            false,
                        ),
                        "seed {seed}: pre-save depletion shot 3->2 must succeed"
                    );
                }
                let pre_helpers = sim.debug_tools.helper_ai_houses.clone();
                let pre_enemies = sim.debug_tools.enemy_reinforcement_ai_houses.clone();
                let pre_owners = sim.state_hash_owners();
                let pre_charges = sim
                    .super_weapons
                    .get(&human)
                    .and_then(|m| m.get(&nuke_id))
                    .map(|i| i.stored_charges());
                assert_eq!(pre_charges, Some(2), "seed {seed}: stored_charges before mid-sav must be strictly partially depleted (2 < 3)");

                let bytes = GameSnapshot::save(&sim, 0, 0, "endurance-mid", 0);
                let load_copy = || -> Simulation {
                    let loaded = GameSnapshot::load(&bytes).expect("load mid-endurance sav");
                    let mut restored = loaded
                        .restore_references_for_test()
                        .expect("restore_references_for_test");
                    restored.rebuild_caches_after_load(terrain_template.clone(), speed_cfg, &rules);
                    restored
                        .restore_map_authority_after_snapshot_load(&rules, &overlay_reg, None)
                        .expect("restore_map_authority_after_snapshot_load");
                    restored.set_debug_session_context(DebugSessionContext::Offline);
                    restored
                };
                let mut r1 = load_copy();
                let mut r2 = load_copy();

                // Assert BEFORE any session-local test override that persistence & auto-adoption succeeded!
                assert_eq!(
                    r1.state_hash(),
                    r2.state_hash(),
                    "seed {seed}: two loads of tick-1000 .sav must be bit-identical"
                );
                let post_owners = r1.state_hash_owners();
                assert_eq!(
                    pre_owners.len(),
                    post_owners.len(),
                    "seed {seed}: state_hash_owners length must match exactly across tick-1000 .sav roundtrip"
                );
                // Per native player-load contract (simulation_restore.rs:453-484 & attach_effect.rs:750-762):
                // `fold_before_fog`/`scenario_rng`, `navigation_history` (rebuilt via 67E8CD->581F50),
                // and transient per-entity audio/distributed-fire load resets (`entities`) transition
                // deliberately on player load; every other authoritative owner must match bit-for-bit,
                // AND every entity's identity/owner/type/HP/position must survive 100% intact!
                let unexpected_diffs: Vec<(&str, &str)> = pre_owners
                    .iter()
                    .zip(post_owners.iter())
                    .filter(|((k1, a), (k2, b))| {
                        k1 != k2
                            || (!matches!(
                                *k1,
                                "fold_before_fog"
                                    | "scenario_rng"
                                    | "navigation_history"
                                    | "entities"
                            ) && a != b)
                    })
                    .map(|((k1, _), (k2, _))| (*k1, *k2))
                    .collect();
                assert!(
                    unexpected_diffs.is_empty(),
                    "seed {seed}: unexpected tick-1000 .sav state drift: {unexpected_diffs:?}"
                );
                let entity_fingerprint = |w: &Simulation| -> Vec<(u64, InternedId, InternedId, i32, u16, u16, bool)> {
                    w.entities()
                        .iter_sorted()
                        .map(|(id, e)| {
                            (
                                id,
                                e.owner(),
                                e.type_ref(),
                                e.health.current(),
                                e.position.rx(),
                                e.position.ry(),
                                e.lifecycle.object_alive(),
                            )
                        })
                        .collect()
                };
                assert_eq!(
                    entity_fingerprint(&r1),
                    entity_fingerprint(&sim),
                    "seed {seed}: every entity's id/owner/type/hp/cell/alive must survive tick-1000 .sav load identically"
                );
                assert_eq!(
                    r1.debug_tools.helper_ai_houses, pre_helpers,
                    "seed {seed}: helper_ai_houses must auto-adopt identically after .sav load"
                );
                assert_eq!(
                    r1.debug_tools.enemy_reinforcement_ai_houses, pre_enemies,
                    "seed {seed}: enemy_reinforcement_ai_houses must auto-adopt identically after .sav load"
                );
                assert_eq!(
                    r1.super_weapons
                        .get(&human)
                        .and_then(|m| m.get(&nuke_id))
                        .map(|i| i.stored_charges()),
                    Some(2),
                    "seed {seed}: stored_charges=2 must survive tick-1000 .sav roundtrip"
                );

                // Re-apply intentional session-local UI/debug settings (not persisted in .sav wire format).
                for r in [&mut r1, &mut r2] {
                    r.debug_tools.sandbox_activated = true;
                    r.debug_tools.modified = true;
                    r.debug_tools.flags.sw_charge_cap = 3;
                    r.debug_tools.owner = Some(human);
                    r.debug_tools.ai_doctrine.prod_speed = AiProdSpeed::Fast2x;
                    r.session.set_current_house_for_test(Some(human));
                }
                sav_roundtrip_verified = true;
                // Keep uninterrupted control (`sim`) running alongside restored pair (`r1`, `r2`).
                control_opt = Some(sim);
                twin_restored_opt = Some(r2);
                sim = r1;
            }

            let mut living_count = 0usize;
            let mut living_harv_ids: BTreeSet<u64> = BTreeSet::new();
            let mut house_has_factory: BTreeSet<InternedId> = BTreeSet::new();
            let mut produced_this_tick: BTreeSet<InternedId> = BTreeSet::new();
            for e in sim.entities().values() {
                let id = e.stable_id();
                if seen_ids.insert(id) && dynamic_set.contains(&e.owner()) {
                    *produced_by_house.entry(e.owner()).or_insert(0) += 1;
                    produced_this_tick.insert(e.owner());
                }
                if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
                    continue;
                }
                living_count += 1;
                let tname = sim.interner.resolve(e.type_ref());
                if matches!(tname, "GAWEAP" | "GAPILE" | "GAAIRC") {
                    house_has_factory.insert(e.owner());
                }
                if tname == "HARV" {
                    living_harv_ids.insert(id);
                    let cur_state = ((e.position.rx(), e.position.ry()), e.mission.current().raw());
                    if let Some(&prev) = harv_last_state.get(&id) {
                        if prev != cur_state {
                            harv_progress_events += 1;
                            harv_stall_ticks.insert(id, 0);
                        } else {
                            let c = harv_stall_ticks.entry(id).or_insert(0);
                            *c += 1;
                            max_harv_stall_ticks = max_harv_stall_ticks.max(*c);
                        }
                    }
                    harv_last_state.insert(id, cur_state);
                }
                if tname == "BEAG"
                    && let Some(ammo) = e.ammo()
                {
                    let cur = ammo.current();
                    if let Some(&prev) = air_prev_ammo.get(&id)
                        && cur < prev
                    {
                        air_ammo_expenditures += 1;
                        air_non_fire_ticks.insert(id, 0);
                    }
                    air_prev_ammo.insert(id, cur);
                    if ammo.max() > 0 && cur == ammo.max() && e.attack_target.target().is_some() {
                        let c = air_non_fire_ticks.entry(id).or_insert(0);
                        *c += 1;
                        max_air_full_ammo_stall_ticks = max_air_full_ammo_stall_ticks.max(*c);
                    } else {
                        air_non_fire_ticks.insert(id, 0);
                    }
                }
            }
            // Retire dead harvesters cleanly so death is never miscounted as stall or silent loss,
            // and count distinct simulation ticks where at least one harvester was observed alive.
            if !living_harv_ids.is_empty() {
                harv_alive_observed_ticks += 1;
            }
            harv_last_state.retain(|id, _| living_harv_ids.contains(id));
            harv_stall_ticks.retain(|id, _| living_harv_ids.contains(id));

            peak_living_entities = peak_living_entities.max(living_count);
            assert!(
                living_count < 600,
                "seed {seed} tick {tick}: entity leak suspected (living={living_count})"
            );

            for &hid in &dynamic_ais {
                let is_rich_eligible = sim.houses.get(&hid).is_some_and(|h| {
                    !h.is_defeated()
                        && h.economy().credits() >= 5_000
                        && house_has_factory.contains(&hid)
                });
                let slot = consec_rich_stall.entry(hid).or_insert(0);
                if !is_rich_eligible || produced_this_tick.contains(&hid) {
                    *slot = 0;
                    if is_rich_eligible {
                        *rich_eligible_ticks_by_house.entry(hid).or_insert(0) += 1;
                    }
                } else {
                    *rich_eligible_ticks_by_house.entry(hid).or_insert(0) += 1;
                    *slot += 1;
                    max_rich_build_stall_ticks = max_rich_build_stall_ticks.max(*slot);
                }
            }
        }

        if let Some(ref twin) = twin_restored_opt {
            assert_eq!(sim.state_hash(), twin.state_hash());
            restored_continuation_deterministic = true;
        }
        let ctrl = control_opt.expect("uninterrupted control must exist");
        let ctrl_final_charges = ctrl
            .super_weapons
            .get(&human)
            .and_then(|m| m.get(&nuke_id))
            .map(|i| i.stored_charges())
            .unwrap_or(0);
        let restored_final_charges = sim
            .super_weapons
            .get(&human)
            .and_then(|m| m.get(&nuke_id))
            .map(|i| i.stored_charges())
            .unwrap_or(0);
        assert!(
            (2..=3).contains(&ctrl_final_charges),
            "seed {seed}: uninterrupted control stored_charges must stay in 2..=3 through tick 2,000 (got {ctrl_final_charges})"
        );
        assert_eq!(
            restored_final_charges, ctrl_final_charges,
            "seed {seed}: restored stored_charges must match uninterrupted control through tick 2,000"
        );
        assert!(sav_roundtrip_verified, "seed {seed}: tick-1000 .sav roundtrip must pass");
        assert!(
            restored_continuation_deterministic,
            "seed {seed}: post-load continuation determinism must be verified"
        );
        for &hid in &dynamic_ais {
            let cnt = produced_by_house.get(&hid).copied().unwrap_or(0);
            assert!(
                cnt >= 5,
                "seed {seed}: dynamic AI house {:?} must independently produce >= 5 entities (got {cnt})",
                sim.interner.resolve(hid)
            );
            let eligible = rich_eligible_ticks_by_house.get(&hid).copied().unwrap_or(0);
            assert!(
                eligible >= 900,
                "seed {seed}: dynamic AI house {:?} must have >= 900 rich-credit eligible ticks so stall threshold is genuinely exercised (got {eligible})",
                sim.interner.resolve(hid)
            );
        }
        assert!(
            max_rich_build_stall_ticks < 900,
            "seed {seed}: rich-credit build stall exceeded 900 ticks ({max_rich_build_stall_ticks})"
        );
        assert!(
            harv_alive_observed_ticks >= 200,
            "seed {seed}: harvesters must be observed alive for >= 200 ticks (got {harv_alive_observed_ticks})"
        );
        assert!(
            harv_progress_events > 0,
            "seed {seed}: harvesters must record non-zero movement/harvest progress"
        );
        assert!(
            max_harv_stall_ticks < 600,
            "seed {seed}: harvester stall exceeded 600 ticks ({max_harv_stall_ticks})"
        );
        assert!(
            air_ammo_expenditures > 0,
            "seed {seed}: aircraft must actually fire at least once during 2,000-tick battle"
        );
        assert!(
            max_air_full_ammo_stall_ticks < 450,
            "seed {seed}: full-ammo aircraft non-fire stall exceeded 450 ticks ({max_air_full_ammo_stall_ticks})"
        );

        let total_produced: u64 = produced_by_house.values().sum();
        seed_reports.push(serde_json::json!({
            "seed": seed,
            "ticks": 2000,
            "wall_ms": s0.elapsed().as_millis(),
            "ai_newly_produced_total": total_produced,
            "max_rich_build_stall_ticks": max_rich_build_stall_ticks,
            "harv_alive_observed_ticks": harv_alive_observed_ticks,
            "harv_progress_events": harv_progress_events,
            "max_harv_stall_ticks": max_harv_stall_ticks,
            "air_ammo_expenditures": air_ammo_expenditures,
            "max_air_full_ammo_stall_ticks": max_air_full_ammo_stall_ticks,
            "peak_living_entities": peak_living_entities,
            "sav_roundtrip_verified": sav_roundtrip_verified,
            "restored_continuation_deterministic": restored_continuation_deterministic,
            "final_restored_hash": format!("{:016x}", sim.state_hash()),
            "final_control_hash": format!("{:016x}", ctrl.state_hash()),
        }));
    }

    emit_json_artifact(
        "IRON_SANDBOX_HEADLESS_OUT",
        "matrix_9_long_endurance_2000ticks_multiseed",
        &serde_json::json!({
            "scenario": "headless_matrix_9_long_endurance_2000ticks_multiseed",
            "wall_ms": t0.elapsed().as_millis(),
            "total_endurance_ticks": 6000,
            "determinism_seed_901_400ticks_matched": det_a == det_b,
            "seeds": seed_reports,
        }),
    );
}
