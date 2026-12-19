use super::*;
use crate::rules::ini_parser::IniFile;
use crate::rules::ruleset::RuleSet;
use crate::sim::ai_doctrine::{
    AiDeployShieldHunter, AiDoctrinePreset, AiPresetExt, AiProdSpeed, AiRoleWeights,
    AiTacticalStyle, AiTechTempo,
};
use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size};
use crate::sim::house_state::HouseState;
use crate::sim::scenario_session::ScenarioGameMode;
use crate::sim::world::{FrameEffects, path_grid_snapshot};
use std::time::Instant;

const PERF_WEIGHTS: AiRoleWeights = AiRoleWeights {
    infantry: 20,
    light_armor: 25,
    heavy_armor: 35,
    artillery: 15,
    anti_air: 15,
    fighter: 10,
    bomber: 10,
    superweapon: 20,
};

static SEIZER_UNITS: [&str; 1] = ["SEIZ_JET"];
static KAMIKAZE_UNITS: [&str; 1] = ["KAMI_TANK"];
static SHIELD_HUNTERS: [AiDeployShieldHunter; 1] = [AiDeployShieldHunter {
    attack_type: "SHLD_A",
    shield_type: "SHLD_B",
    engage_range_leptons: 2176,
    shield_hp_pct: 50,
}];

static STRESS_EXT: AiPresetExt = AiPresetExt {
    seizer_hit_and_run_units: &SEIZER_UNITS,
    kamikaze_rush_units: &KAMIKAZE_UNITS,
    deploy_shield_hunters: &SHIELD_HUNTERS,
    ..AiPresetExt::EMPTY
};

static STRESS_PRESET: AiDoctrinePreset = AiDoctrinePreset {
    id: "perf_stress_preset",
    name_zh: "perf_stress_preset",
    side_index: 0,
    country_hint: "",
    style: AiTacticalStyle::InfantryArmorCombined,
    tempo: AiTechTempo::T2Mid,
    preferred_units: &[],
    weights: PERF_WEIGHTS,
    attack_threshold: 6,
    ext: &STRESS_EXT,
};

fn stress_rules() -> RuleSet {
    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[General]\nBaseUnit=AMCV\n\
[Guard]\nRate=.016\n\
[Area Guard]\nRate=.016\n\
[Attack]\nRate=.016\n\
[Move]\nRate=.016\n\
[Warheads]\n0=SA\n1=MCWH\n\
[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[MCWH]\nMindControl=yes\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Invisible\n\
[Invisible]\nInviso=yes\nAG=yes\nAA=yes\n\
[Cannon]\nDamage=40\nROF=45\nRange=6\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[MindBeam]\nDamage=1\nROF=60\nRange=6\nSpeed=100\nProjectile=Invisible\nWarhead=MCWH\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=MTNK\n1=KAMI_TANK\n2=SHLD_A\n3=SHLD_B\n\
[AircraftTypes]\n0=SEIZ_JET\n\
[BuildingTypes]\n0=GACNST\n1=GAAIRC\n\
[E1]\nStrength=125\nCost=200\nSpeed=4\nSight=7\nPrimary=Cannon\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nStrength=350\nCost=800\nSpeed=6\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[KAMI_TANK]\nStrength=200\nCost=500\nSpeed=9\nSight=8\nExplodes=yes\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SHLD_A]\nStrength=400\nCost=1100\nSpeed=7\nSight=8\nPrimary=Cannon\nAmmo=2\nDeploysInto=SHLD_B\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SHLD_B]\nStrength=400\nCost=1100\nSpeed=9\nSight=8\nUndeploysInto=SHLD_A\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SEIZ_JET]\nStrength=250\nCost=1400\nSpeed=12\nSight=10\nPrimary=MindBeam\nAmmo=1\nAirportBound=yes\nDock=GAAIRC\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nStrength=2000\nCost=2500\nArmor=wood\n\
[GAAIRC]\nStrength=800\nCost=1000\nHelipad=yes\nNumberOfDocks=4\nFactory=AircraftType\n";
    let art = "[GACNST]\nFoundation=2x2\n[GAAIRC]\nFoundation=2x2\n";
    RuleSet::from_ini_with_fixed_art_for_test(&clear_ground_ini(ini), &IniFile::from_str(art))
        .unwrap()
}

fn build_8ai_stress_world(rules: &RuleSet, speed: AiProdSpeed) -> (Simulation, InternedId) {
    let mut sim = rival_arena_with_size(rules, 42, 64);
    sim.set_debug_session_context(DebugSessionContext::Offline);
    sim.session.set_game_mode(ScenarioGameMode::Skirmish);
    sim.intern_rule_type_ids(rules);
    sim.resolve_type_handles(rules);

    let human = sim.interner.intern("Americans");
    sim.session.set_current_house_for_test(Some(human));
    sim.houses.get_mut(&human).unwrap().set_is_human_for_test(true);
    sim.debug_tools.owner = Some(human);
    sim.debug_tools.sandbox_activated = true;
    sim.debug_tools.modified = true;
    sim.debug_tools.ai_doctrine.prod_speed = speed;
    assert!(
        sim.offline_sandbox_active(),
        "benchmark MUST run with offline_sandbox_active() == true"
    );

    let anchors: [(u16, u16, bool); 8] = [
        (8, 8, true),
        (8, 22, true),
        (8, 36, true),
        (8, 50, true),
        (52, 8, false),
        (52, 22, false),
        (52, 36, false),
        (52, 50, false),
    ];

    let mut effects = FrameEffects::empty();
    let mut all_ai = Vec::new();
    for (idx, &(ax, ay, is_ally)) in anchors.iter().enumerate() {
        let hname = if is_ally {
            format!("AllyStress_{idx}")
        } else {
            format!("EnemyStress_{idx}")
        };
        let hid = sim.interner.intern(&hname);
        let side = if is_ally { 0 } else { 1 };
        sim.houses
            .register(HouseState::new(hid, side, Some(human), false, 50_000, 10));
        if is_ally {
            sim.make_ally(human, hid, rules, None, &mut effects, false);
            sim.make_ally(hid, human, rules, None, &mut effects, false);
            sim.debug_tools.helper_ai_houses.push(hid);
        } else {
            sim.debug_tools.enemy_reinforcement_ai_houses.push(hid);
        }
        sim.debug_tools
            .general_ai
            .test_house_presets
            .insert(hid, &STRESS_PRESET);
        all_ai.push((hid, hname, ax, ay, is_ally));
    }
    // Ally teammates with each other so 4v4 battles cleanly.
    for i in 0..all_ai.len() {
        for j in 0..all_ai.len() {
            if i != j && all_ai[i].4 == all_ai[j].4 {
                sim.make_ally(all_ai[i].0, all_ai[j].0, rules, None, &mut effects, false);
            }
        }
    }

    for &(_, ref hname, ax, ay, _) in &all_ai {
        let _ = sim.spawn_object("GACNST", hname, ax, ay, 0, rules);
        let _ = sim.spawn_object("GAAIRC", hname, ax.saturating_add(3), ay, 0, rules);
        // 48 tanks + 12 infantry + 3 kamikaze + 3 shield hunters + 4 seizer jets = 70 units/house => ~576 entities total.
        for u in 0..48_u16 {
            let x = (ax.saturating_sub(4) + (u % 10)).min(60).max(2);
            let y = (ay.saturating_sub(3) + (u / 10)).min(60).max(2);
            let _ = sim.spawn_object("MTNK", hname, x, y, 0, rules);
        }
        for u in 0..12_u16 {
            let x = (ax.saturating_sub(3) + (u % 6)).min(60).max(2);
            let y = (ay + 3 + (u / 6)).min(60).max(2);
            let _ = sim.spawn_object("E1", hname, x, y, 0, rules);
        }
        for u in 0..3_u16 {
            let _ = sim.spawn_object("KAMI_TANK", hname, ax + u, ay.saturating_sub(2), 0, rules);
            let _ = sim.spawn_object("SHLD_A", hname, ax + u, ay + 2, 0, rules);
        }
        for u in 0..4_u16 {
            let _ = sim.spawn_object("SEIZ_JET", hname, ax + 3 + (u % 2), ay + (u / 2), 0, rules);
        }
    }
    (sim, human)
}

fn summarize_us(samples: &[u128]) -> serde_json::Value {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let n = sorted.len().max(1);
    let mean = sorted.iter().sum::<u128>() as f64 / n as f64;
    let pct = |p: f64| sorted[((n - 1) as f64 * p).round() as usize] as f64;
    serde_json::json!({
        "samples": samples.len(),
        "mean_us": (mean * 10.0).round() / 10.0,
        "p50_us": pct(0.50),
        "p95_us": pct(0.95),
        "p99_us": pct(0.99),
        "max_us": *sorted.last().unwrap_or(&0) as f64,
    })
}

#[test]
#[ignore = "Isolated performance benchmark; run explicitly with --ignored --nocapture"]
fn bench_late_game_dynamic_ai_8houses_isolated() {
    let rules = stress_rules();

    // Workload 1: Burst1000 (11x) 8-AI ~576-entity full tick + apply_debug_tools (600 ticks).
    let (mut sim_11x, _human) = build_8ai_stress_world(&rules, AiProdSpeed::Burst1000);
    let initial_entities_11x = sim_11x.entities().len();
    let mut debug_us_11x = Vec::with_capacity(600);
    let mut total_us_11x = Vec::with_capacity(600);
    let mut hashes_11x = serde_json::Map::new();
    for tick in 1..=600_usize {
        let t0 = Instant::now();
        sim_11x.apply_debug_tools(&rules);
        let dt_dbg = t0.elapsed().as_micros();
        let grid = path_grid_snapshot(&sim_11x.map.path_grid).map(|g| (*g).clone());
        let cmds = sim_11x.take_due_commands();
        sim_11x.advance_tick(&cmds, Some(&rules), grid.as_ref(), None, 33);
        let dt_tot = t0.elapsed().as_micros();
        debug_us_11x.push(dt_dbg);
        total_us_11x.push(dt_tot);
        if matches!(tick, 100 | 300 | 600) {
            hashes_11x.insert(
                format!("tick_{tick}"),
                serde_json::Value::String(format!("{:016x}", sim_11x.state_hash())),
            );
        }
    }

    // Workload 2: Ultra4x (4x) 8-AI 3,000-tick late-game drift & debug_tools cadence check.
    let (mut sim_4x, _human4) = build_8ai_stress_world(&rules, AiProdSpeed::Ultra4x);
    let mut debug_us_4x = Vec::with_capacity(3000);
    let mut hashes_4x = serde_json::Map::new();
    for tick in 1..=3000_usize {
        sim_4x.session.set_binary_frame_for_test(tick as u32);
        let t0 = Instant::now();
        sim_4x.apply_debug_tools(&rules);
        debug_us_4x.push(t0.elapsed().as_micros());
        if matches!(tick, 500 | 1500 | 3000) {
            hashes_4x.insert(
                format!("tick_{tick}"),
                serde_json::Value::String(format!("{:016x}", sim_4x.state_hash())),
            );
        }
    }

    let bucket_mean = |pred: fn(usize) -> bool| -> f64 {
        let mut sum = 0u128;
        let mut n = 0u128;
        for (i, &us) in debug_us_4x.iter().enumerate() {
            if pred(i + 1) {
                sum += us;
                n += 1;
            }
        }
        if n == 0 { 0.0 } else { sum as f64 / n as f64 }
    };
    let report = serde_json::json!({
        "workload_1_burst1000_8ai_600ticks": {
            "initial_entities": initial_entities_11x,
            "final_entities": sim_11x.entities().len(),
            "apply_debug_tools": summarize_us(&debug_us_11x),
            "full_tick": summarize_us(&total_us_11x),
            "first_200_debug_mean_us": debug_us_11x[..200].iter().sum::<u128>() as f64 / 200.0,
            "last_200_debug_mean_us": debug_us_11x[400..].iter().sum::<u128>() as f64 / 200.0,
            "hashes": hashes_11x,
        },
        "workload_2_ultra4x_8ai_3000ticks": {
            "entities": sim_4x.entities().len(),
            "apply_debug_tools": summarize_us(&debug_us_4x),
            "cadence_breakdown_mean_us": {
                "mod_75_rally": bucket_mean(|t| t % 75 == 0),
                "mod_20_stance": bucket_mean(|t| t % 20 == 0 && t % 75 != 0),
                "mod_15_armory_payload": bucket_mean(|t| t % 15 == 0 && t % 20 != 0 && t % 75 != 0),
                "mod_6_seizer": bucket_mean(|t| t % 6 == 0 && t % 15 != 0 && t % 20 != 0),
                "plain_frames": bucket_mean(|t| t % 6 != 0 && t % 15 != 0 && t % 20 != 0 && t % 75 != 0),
            },
            "first_500_debug_mean_us": debug_us_4x[..500].iter().sum::<u128>() as f64 / 500.0,
            "last_500_debug_mean_us": debug_us_4x[2500..].iter().sum::<u128>() as f64 / 500.0,
            "hashes": hashes_4x,
        }
    });

    let pretty = serde_json::to_string_pretty(&report).unwrap();
    println!("=== PERF_BENCHMARK_JSON ===\n{pretty}");
    if let Ok(out_path) = std::env::var("IRON_SANDBOX_PERF_OUT") {
        std::fs::write(&out_path, pretty).expect("write perf benchmark json");
    }
}
