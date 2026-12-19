//! Tests for the dashboard telemetry snapshot.
//!
//! Snapshot bounds, retained-owner observations and simulation invariance.

use crate::map::entities::EntityCategory;
use crate::rules::art_data::ArtRegistry;
use crate::rules::ini_parser::IniFile;
use crate::rules::ruleset::RuleSet;
use crate::sim::combat::Health;
use crate::sim::house_state::HouseState;
use crate::sim::telemetry::{HousePopulation, TELEMETRY_SCHEMA_VERSION, TelemetrySnapshot};
use crate::sim::world::Simulation;
use crate::sim::world::insert_synthetic_techno_for_diagnostics;

/// Minimal one-vehicle rules fixture, mirroring the animation tests' spawn
/// setup: a voxel Unit with the fields the constructor reads.
fn vehicle_rules() -> RuleSet {
    let rules_ini = IniFile::from_str(
        "[VehicleTypes]\n0=ACTOR\n[ACTOR]\nImage=IMAGE\nStrength=100\nWalkRate=3\nIdleRate=4\n",
    );
    let art = IniFile::from_str("[IMAGE]\nVoxel=yes\nFacings=8\nWalkFrames=6\nStandingFrames=1\n");
    let mut rules = RuleSet::from_ini_with_fixed_art_for_test(&rules_ini, &art).unwrap();
    rules.install_art_data(ArtRegistry::from_ini(&art));
    rules
}

fn house_row<'a>(snapshot: &'a TelemetrySnapshot, name: &str) -> &'a HousePopulation {
    snapshot
        .houses
        .iter()
        .find(|house| house.name == name)
        .unwrap_or_else(|| panic!("no house row for {name} in {snapshot:?}"))
}

#[test]
fn snapshot_tallies_entities_per_house() {
    let rules = vehicle_rules();
    let mut sim = Simulation::with_seed(31);
    let americans = sim.interner.intern("Americans");
    let soviets = sim.interner.intern("Soviets");
    sim.houses
        .register(HouseState::new(americans, 0, None, true, 1000, 10));
    sim.houses
        .register(HouseState::new(soviets, 1, None, false, 1000, 10));

    for _ in 0..2 {
        sim.spawn_object_limbo_at_height("ACTOR", "Americans", 3, 3, 0, 0, &rules)
            .expect("vehicle spawn");
    }
    sim.spawn_object_limbo_at_height("ACTOR", "Soviets", 40, 40, 0, 0, &rules)
        .expect("vehicle spawn");
    // An owner with no house row: counted in the total, absent from the
    // house rows — the anomaly stays visible instead of being hidden.
    sim.spawn_object_limbo_at_height("ACTOR", "French", 60, 60, 0, 0, &rules)
        .expect("vehicle spawn");

    let snapshot = sim.telemetry_snapshot();
    assert_eq!(snapshot.entities_total, 4);
    assert_eq!(snapshot.houses.len(), 2);

    let americans_row = house_row(&snapshot, "Americans");
    assert_eq!(americans_row.counts.unit, 2);
    assert_eq!(americans_row.counts.total(), 2);
    assert_eq!(americans_row.side_index, 0);
    assert!(americans_row.is_human);

    let soviets_row = house_row(&snapshot, "Soviets");
    assert_eq!(soviets_row.counts.unit, 1);
    assert_eq!(soviets_row.side_index, 1);
    assert!(!soviets_row.is_human);

    let housed: u32 = snapshot.houses.iter().map(|h| h.counts.total()).sum();
    assert_eq!(housed, 3, "house rows miss the orphan owner by design");
}

#[test]
fn snapshot_and_profiling_switches_leave_hash_and_saved_bytes_unchanged() {
    let rules = vehicle_rules();
    let mut sim = Simulation::with_seed(71);
    let owner = sim.interner.intern("Americans");
    sim.houses
        .register(HouseState::new(owner, 0, None, true, 1000, 10));
    sim.spawn_object_limbo_at_height("ACTOR", "Americans", 3, 3, 0, 0, &rules)
        .unwrap();
    let hash = sim.state_hash();
    let saved = crate::sim::snapshot::GameSnapshot::save_validated(&sim, 0, 0, "telemetry", 0);
    sim.set_frame_profiling(true);
    for _ in 0..3 {
        let snapshot = sim.telemetry_snapshot();
        assert_eq!(snapshot.entities_total, 1);
        assert!(snapshot.profile.is_none());
    }
    assert_eq!(sim.state_hash(), hash);
    assert_eq!(
        crate::sim::snapshot::GameSnapshot::save_validated(&sim, 0, 0, "telemetry", 0),
        saved
    );
    sim.set_frame_profiling(false);
    assert_eq!(sim.state_hash(), hash);
    assert_eq!(
        crate::sim::snapshot::GameSnapshot::save_validated(&sim, 0, 0, "telemetry", 0),
        saved
    );
}

#[test]
fn profiled_frames_preserve_gameplay_and_reset_only_at_observer_transitions() {
    let mut observed = Simulation::with_seed(79);
    let mut control = Simulation::with_seed(79);
    observed.set_frame_profiling(true);
    for _ in 0..3 {
        let actual = observed.advance_tick(&[], None, None, None, 67);
        let expected = control.advance_tick(&[], None, None, None, 67);
        assert_eq!(actual.tick, expected.tick);
        assert_eq!(actual.frame_committed, expected.frame_committed);
        assert_eq!(observed.state_hash(), control.state_hash());
        assert_eq!(
            crate::util::save_codec::serialize(&observed).unwrap(),
            crate::util::save_codec::serialize(&control).unwrap()
        );
    }
    assert_eq!(control.frame_profile().frames(), 0);
    let report = observed.frame_profile().report().unwrap();
    assert_eq!(report.frames, 3);
    assert!((report.phases_ms.iter().sum::<f64>() - report.mean_frame_ms).abs() < 1e-6);
    observed.set_frame_profiling(true);
    assert_eq!(observed.frame_profile().frames(), 3);
    let mut restored: Simulation = crate::util::save_codec::deserialize(
        &crate::util::save_codec::serialize(&observed).unwrap(),
    )
    .unwrap();
    assert_eq!(restored.frame_profile().frames(), 0);
    restored.advance_tick(&[], None, None, None, 67);
    assert_eq!(
        restored.frame_profile().frames(),
        0,
        "load defaults to disabled"
    );
    observed.set_frame_profiling(false);
    observed.advance_tick(&[], None, None, None, 67);
    assert_eq!(observed.frame_profile().frames(), 0);
}

#[test]
fn snapshot_bounds_long_names_house_rows_and_production_queues() {
    use crate::sim::production::ProductionCategory;
    use crate::sim::telemetry::{
        TELEMETRY_MAX_HOUSES, TELEMETRY_MAX_NAME_BYTES, TELEMETRY_MAX_QUEUE,
    };
    let mut sim = Simulation::with_seed(89);
    let kind = sim.interner.intern(&"é".repeat(200));
    let mut first = None;
    for index in 0..TELEMETRY_MAX_HOUSES + 3 {
        let owner = sim.interner.intern(&format!("House{index}"));
        first.get_or_insert(owner);
        sim.houses
            .register(HouseState::new(owner, 0, None, false, 0, 10));
    }
    let owner = first.unwrap();
    sim.production.factories_mut().test_enqueue_kernel(
        owner,
        ProductionCategory::Vehicle,
        kind,
        0,
        1,
    );
    for index in 0..TELEMETRY_MAX_QUEUE + 4 {
        sim.production.factories_mut().test_enqueue_kernel(
            owner,
            ProductionCategory::Vehicle,
            kind,
            index as u64 + 1,
            1,
        );
    }
    let snapshot = sim.telemetry_snapshot();
    assert_eq!(snapshot.houses.len(), TELEMETRY_MAX_HOUSES);
    let production = &snapshot.houses[0].production[0];
    assert_eq!(production.queue.len(), TELEMETRY_MAX_QUEUE);
    assert_eq!(
        production.active_type.as_ref().unwrap().len(),
        TELEMETRY_MAX_NAME_BYTES
    );
    assert!(
        production
            .queue
            .iter()
            .all(|name| name.len() <= TELEMETRY_MAX_NAME_BYTES)
    );
    let json = serde_json::to_value(&snapshot).unwrap();
    assert!(json.get("cheats").is_none());
    assert_eq!(json["version"], TELEMETRY_SCHEMA_VERSION);
}

#[test]
fn capped_core_payload_leaves_room_in_the_eight_mib_transport_budget() {
    use crate::sim::telemetry::*;
    let name = "\0".repeat(TELEMETRY_MAX_NAME_BYTES);
    let count = TypeCount {
        type_name: name.clone(),
        category: EntityCategory::Structure,
        count: u32::MAX,
    };
    let mut sim = Simulation::new();
    let owner = sim.interner.intern("Owner");
    sim.houses
        .register(HouseState::new(owner, 0, None, false, 0, 10));
    let mut snapshot = sim.telemetry_snapshot();
    let mut house = snapshot.houses[0].clone();
    house.name = name.clone();
    house.side_name = Some(name.clone());
    house.roster = vec![count.clone(); TELEMETRY_MAX_ROSTER];
    house.production = vec![
        ProductionLine {
            category: "Infantry".to_owned(),
            active_type: Some(name.clone()),
            progress: 54,
            on_hold: false,
            suspended: false,
            queue: vec![name.clone(); TELEMETRY_MAX_QUEUE],
            ready_to_place: vec![name.clone()],
        };
        TELEMETRY_MAX_PRODUCTION
    ];
    house.squads = vec![
        AiSquad {
            id: u64::MAX,
            team_type: Some(name.clone()),
            task_force: Some(name.clone()),
            members: u32::MAX,
            composition: vec![count; TELEMETRY_MAX_COMPOSITION],
            script_step: i32::MIN,
            formed: false,
            under_strength: true,
            suspended: false,
        };
        TELEMETRY_MAX_SQUADS
    ];
    house.base_plan = vec![
        BasePlan {
            x: u16::MAX,
            y: u16::MAX,
            building: Some(name),
            is_base: true
        };
        TELEMETRY_MAX_BASE_PLAN
    ];
    snapshot.houses = vec![house; TELEMETRY_MAX_HOUSES];
    snapshot.spots = vec![
        EntitySpot {
            x: 65535.996,
            y: 65535.996,
            z: u8::MAX,
            category: EntityCategory::Structure,
            owner_index: u16::MAX
        };
        TELEMETRY_MAX_SPOTS
    ];
    // Control bytes expand to six-byte JSON escapes: this also checks the
    // worst string-escaping case, leaving at least one MiB for app observations.
    assert!(serde_json::to_vec(&snapshot).unwrap().len() < 7 * 1024 * 1024);
}

#[test]
fn project_scale_capture_counts_thirty_houses_and_caps_twenty_thousand_spots() {
    use crate::sim::telemetry::TELEMETRY_MAX_SPOTS;
    let mut sim = Simulation::with_seed(97);
    let kind = sim.interner.intern("ACTOR");
    let owners: Vec<_> = (0..30)
        .map(|index| {
            let owner = sim.interner.intern(&format!("Player{index}"));
            sim.houses
                .register(HouseState::new(owner, 0, None, false, 1000, 10));
            owner
        })
        .collect();
    for index in 0..=TELEMETRY_MAX_SPOTS {
        insert_synthetic_techno_for_diagnostics(
            &mut sim.substrate,
            &mut sim.scenario_rng,
            sim.session.binary_frame(),
            (index % 100) as u16,
            (index / 100) as u16,
            0,
            0,
            owners[index % owners.len()],
            Health::new(100),
            kind,
            EntityCategory::Unit,
            0,
            1,
            false,
        );
    }
    let hash = sim.state_hash();
    let snapshot = sim.telemetry_snapshot();
    assert_eq!(snapshot.entities_total, (TELEMETRY_MAX_SPOTS + 1) as u32);
    assert_eq!(snapshot.spots.len(), TELEMETRY_MAX_SPOTS);
    assert_eq!(snapshot.houses.len(), 30);
    assert_eq!(
        snapshot
            .houses
            .iter()
            .map(|house| house.counts.total())
            .sum::<u32>(),
        snapshot.entities_total
    );
    assert!(snapshot.spots.iter().all(|spot| spot.owner_index < 30));
    assert!(serde_json::to_vec(&snapshot).unwrap().len() < 8 * 1024 * 1024);
    assert_eq!(sim.state_hash(), hash);
}

#[test]
fn debug_panel_round_trips_through_save_codec() {
    use crate::sim::telemetry::{
        DebugPanel, EntityDesc, LandRow, MinerDebug, OverlayFlags, PathStep, SelectedDebug,
    };
    let debug = DebugPanel {
        cursor_cell: Some((12, 34)),
        cursor_elevation: 1,
        grid: Some((120, 120)),
        cursor_walkable: Some(true),
        land_rows: vec![LandRow {
            speed_type: "Foot".to_string(),
            cost: 100,
        }],
        active_speed_type: "Track".to_string(),
        vxl_sprites: Some(42),
        entities_at_cursor: vec![EntityDesc {
            type_name: "E1".to_string(),
            category: "Inf".to_string(),
            owner: "Americans".to_string(),
            hp: 90,
            max_hp: 125,
        }],
        footprint: Some("GAWALL (2x1) @ (10,20) Americans".to_string()),
        selected: vec![SelectedDebug {
            stable_id: 7,
            type_name: "HARV".to_string(),
            cell: (30, 40),
            sub: (128, 200),
            moving: true,
            path_steps_left: 3,
            path_blocked: true,
            goal: Some((35, 42)),
            path_preview: vec![PathStep {
                cell: (31, 40),
                walkable: false,
                first: true,
            }],
            miner: Some(MinerDebug {
                kind: "Ore".to_string(),
                state: "Harvest".to_string(),
                cargo: 3,
                capacity: 7,
                stage: 5,
                rate: 1,
                harvesting: true,
                archived_ore: Some((50, 60)),
                teleport_active: false,
            }),
            #[cfg(feature = "debug-tools")]
            inspector_active: false,
            #[cfg(feature = "debug-tools")]
            events: Vec::new(),
        }],
        overlays: OverlayFlags {
            terrain_costs: true,
            heightmap: false,
            cell_grid: true,
            fog: true,
            foot_path: false,
            paused: false,
            #[cfg(feature = "debug-tools")]
            unit_inspector: false,
        },
    };
    let bytes = crate::util::save_codec::serialize(&debug).expect("serialize");
    let restored: DebugPanel = crate::util::save_codec::deserialize(&bytes).expect("deserialize");
    assert_eq!(debug, restored);
    let json = serde_json::to_value(&debug).unwrap();
    #[cfg(not(feature = "debug-tools"))]
    {
        assert!(json["selected"][0].get("inspector_active").is_none());
        assert!(json["selected"][0].get("events").is_none());
        assert!(json["overlays"].get("unit_inspector").is_none());
    }
    #[cfg(feature = "debug-tools")]
    {
        assert_eq!(json["selected"][0]["inspector_active"], false);
        assert!(json["selected"][0]["events"].as_array().unwrap().is_empty());
        assert_eq!(json["overlays"]["unit_inspector"], false);
    }
}

#[test]
fn dense_combat_120_frame_profile_benchmark() {
    use crate::sim::components::NavTargetRef;
    use crate::sim::frame_profile::{PHASE_KEYS, phase};
    use crate::sim::mission::{MissionId, MissionType};
    use crate::sim::overlay_grid::OverlayGrid;
    use crate::sim::scenario_session::ScenarioGameMode;
    use crate::sim::world::FrameEffects;

    let ini = crate::sim::arena_fixture::clear_ground_ini(
        "[General]\n\
         ConditionYellow=50%\n\
         ConditionRed=25%\n\
         [CombatDamage]\n\
         DefaultSparkSystem=SPARKSYS\n\
         [Animations]\n\
         0=MUZZLE1\n\
         1=EXPLODE1\n\
         [ParticleSystems]\n\
         0=SMOKESYS\n\
         1=SPARKSYS\n\
         [Particles]\n\
         0=SMOKEPART\n\
         1=SPARKPART\n\
         [VoxelAnims]\n\
         0=DEBRIS1\n\
         [VehicleTypes]\n\
         0=TANK\n\
         [InfantryTypes]\n\
         0=TROOP\n\
         [BuildingTypes]\n\
         0=HQ\n\
         [HQ]\n\
         Image=HQIMG\n\
         Strength=50000\n\
         Sight=4\n\
         [TANK]\n\
         Image=TANKIMG\n\
         Strength=180\n\
         Speed=6\n\
         Sight=9\n\
         GuardRange=10\n\
         Primary=TankCannon\n\
         DamageParticleSystems=SMOKESYS\n\
         DestroyParticleSystems=SMOKESYS\n\
         DamageSmokeOffset=0,0,0\n\
         DamSmkOffScrnRel=no\n\
         DebrisTypes=DEBRIS1\n\
         DebrisMaximums=6\n\
         Explosion=EXPLODE1\n\
         Locomotor={4A582741-9839-11D1-B709-00A024DDAFD1}\n\
         [TROOP]\n\
         Image=TROOPIMG\n\
         Strength=80\n\
         Speed=4\n\
         Sight=8\n\
         GuardRange=9\n\
         Primary=RifleGun\n\
         Locomotor={4A582744-9839-11D1-B709-00A024DDAFD1}\n\
         [TankCannon]\n\
         Damage=50\n\
         ROF=8\n\
         Range=9\n\
         Speed=40\n\
         Anim=MUZZLE1\n\
         UseSparkParticles=yes\n\
         Projectile=ShellProj\n\
         Warhead=ShellWH\n\
         [RifleGun]\n\
         Damage=20\n\
         ROF=8\n\
         Range=8\n\
         Anim=MUZZLE1\n\
         Projectile=InvisoProj\n\
         Warhead=BulletWH\n\
         [ShellProj]\n\
         Image=NONE\n\
         AA=no\n\
         AG=yes\n\
         Inviso=yes\n\
         [InvisoProj]\n\
         Image=NONE\n\
         AA=no\n\
         AG=yes\n\
         Inviso=yes\n\
         [ShellWH]\n\
         AnimList=EXPLODE1\n\
         Particle=SPARKSYS\n\
         Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [BulletWH]\n\
         AnimList=MUZZLE1\n\
         Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [MUZZLE1]\n\
         Rate=450\n\
         [EXPLODE1]\n\
         Rate=450\n\
         [SMOKESYS]\n\
         HoldsWhat=SMOKEPART\n\
         Spawns=yes\n\
         SpawnFrames=1\n\
         Lifetime=60\n\
         SpawnCutoff=20\n\
         BehavesLike=Smoke\n\
         [SMOKEPART]\n\
         MaxEC=24\n\
         Damage=0\n\
         BehavesLike=Smoke\n\
         [SPARKSYS]\n\
         HoldsWhat=SPARKPART\n\
         Spawns=yes\n\
         SpawnFrames=2\n\
         Lifetime=20\n\
         BehavesLike=Spark\n\
         [SPARKPART]\n\
         MaxEC=16\n\
         Damage=0\n\
         BehavesLike=Spark\n\
         [DEBRIS1]\n\
         Duration=30\n\
         Damage=0\n\
         MaxXYVel=18\n\
         MaxZVel=24\n\
         MinZVel=10\n\
         Elasticity=0.5\n",
    );
    let art_ini = IniFile::from_str(
        "[HQIMG]\nFoundation=2x2\n\
         [TANKIMG]\nVoxel=yes\nFacings=8\n\
         [TROOPIMG]\nSequence=NONE\n\
         [MUZZLE1]\nRate=450\n\
         [EXPLODE1]\nRate=450\n",
    );
    let mut rules =
        RuleSet::from_ini_with_fixed_art_for_test(&ini, &art_ini).expect("bench rules");
    let mut art = ArtRegistry::from_ini(&art_ini);
    art.bind_anim_frame_count_for_test("MUZZLE1", 8);
    art.bind_anim_frame_count_for_test("EXPLODE1", 12);
    rules.replace_art_registry_for_test(art);

    let map_size = 96u16;
    let mut sim = crate::sim::arena_fixture::rival_arena_with_size(&rules, 0xC0BA7_120, map_size);
    sim.session.set_game_mode(ScenarioGameMode::Skirmish);
    // Disable macro AI so this benchmark strictly isolates combat/targeting/movement/effects.
    for house_name in ["Americans", "Russians"] {
        let hid = sim.interner.intern(house_name);
        if let Some(house) = sim.houses.get_mut(&hid) {
            house.set_current_iq_for_test(0);
        }
    }
    sim.map.overlay_grid = Some(OverlayGrid::new(map_size, map_size));
    sim.batch_path_searches();
    sim.batch_target_scans();
    sim.present_effect_anims();
    sim.separate_turn_streams(true);
    sim.sleep_idle_objects_in_match();

    // Anchor buildings so Skirmish defeat logic never wipes out either house.
    sim.spawn_object_at_height("HQ", "Americans", 4, 4, 0, 0, &rules)
        .expect("spawn Americans HQ");
    sim.spawn_object_at_height("HQ", "Russians", 90, 90, 0, 0, &rules)
        .expect("spawn Russians HQ");

    // Spawn 2,000 dense combat units (1,000 per side: 800 TANK + 200 TROOP) in tightly packed
    // opposing formations so front ranks engage immediately, mid ranks hunt, back ranks jam
    // and try to repath, and combat spawns explosions, damage smoke particles, and death debris.
    let mut effects = FrameEffects::default();
    let mut spawned_count = 0usize;
    for (house, x_start, goal_x) in [("Americans", 20u16, 75u16), ("Russians", 48u16, 18u16)] {
        for dx in 0u16..25 {
            for dy in 0u16..40 {
                let x = x_start + dx;
                let y = 26 + dy;
                let kind = if dy % 5 == 0 { "TROOP" } else { "TANK" };
                let id = sim
                    .spawn_object_at_height(kind, house, x, y, 0, 0, &rules)
                    .expect("spawn combatant");
                // Order inner/rear ranks to move through the friendly pack (creates heavy
                // blocked-unit pathfinding load) and front ranks to hunt/engage.
                if (house == "Americans" && dx < 15) || (house == "Russians" && dx >= 10) {
                    let _ = sim.assign_destination_represented(
                        id,
                        Some(NavTargetRef::cell(goal_x, y)),
                        &rules,
                        &mut effects,
                    );
                    if let Some(ent) = sim.substrate.entities.get_mut(id) {
                        ent.mission
                            .assign_transition(MissionId::from_known(MissionType::Move), 0);
                    }
                } else if let Some(ent) = sim.substrate.entities.get_mut(id) {
                    ent.mission
                        .assign_transition(MissionId::from_known(MissionType::Hunt), 0);
                }
                spawned_count += 1;
            }
        }
    }
    assert_eq!(spawned_count, 2000);

    sim.set_frame_profiling(true);
    let ticks = 120usize;
    let mut peak_local_anims = 0usize;
    let mut peak_psys = 0usize;
    let mut peak_presented_psys = 0usize;
    let mut peak_presented_parts = 0usize;
    let mut peak_voxels = 0usize;
    for _ in 0..ticks {
        sim.advance_tick(&[], Some(&rules), None, None, 67);
        peak_local_anims = peak_local_anims.max(sim.substrate.anims.local_iter().count());
        peak_psys = peak_psys.max(sim.substrate.particle_systems.len());
        peak_presented_psys = peak_presented_psys
            .max(sim.substrate.particle_systems.presented_systems().count());
        peak_presented_parts = peak_presented_parts
            .max(sim.substrate.particle_systems.presented_particle_places().count());
        peak_voxels = peak_voxels.max(sim.substrate.voxel_anims.len());
    }

    let report = sim.frame_profile().report().expect("profile report");
    let alive = sim.substrate.entities.len().saturating_sub(2);
    let live_anims = sim.substrate.anims.len();
    let live_local_anims = sim.substrate.anims.local_iter().count();
    let live_particles = sim.substrate.particle_systems.len();
    let live_voxels = sim.substrate.voxel_anims.len();
    eprintln!(
        "\n=== DENSE COMBAT 120-FRAME PROFILE ({spawned_count} spawned, {alive} alive, anims={live_anims}/local={live_local_anims}(peak {peak_local_anims}), psys={live_particles}(peak {peak_psys})/pres={peak_presented_psys}(parts {peak_presented_parts}), voxels={live_voxels}(peak {peak_voxels})) ==="
    );
    eprintln!(
        "TOTAL mean={:.3} ms/tick  peak={:.3} ms  (logic={:.3}, objects={:.3}, vision={:.3}, tail={:.3})",
        report.mean_frame_ms,
        report.peak_frame_ms,
        report.logic_ms,
        report.objects_ms,
        report.vision_ms,
        report.tail_ms,
    );
    eprintln!(
        "KEY PHASES: UNIT_AI={:.3} ms | PATH={:.3} ms | TARGETING={:.3} ms | MOVEMENT={:.3} ms | FIRING={:.3} ms | BULLETS={:.3} ms | EFFECTS={:.3} ms | COMBAT={:.3} ms | ANIMS={:.3} ms | VISION={:.3} ms",
        report.phases_ms[phase::UNIT_AI],
        report.phases_ms[phase::PATHFINDING],
        report.phases_ms[phase::TARGETING],
        report.phases_ms[phase::MOVEMENT],
        report.phases_ms[phase::FIRING],
        report.phases_ms[phase::BULLETS],
        report.phases_ms[phase::EFFECTS],
        report.phases_ms[phase::COMBAT],
        report.phases_ms[phase::ANIMS],
        report.phases_ms[phase::VISION],
    );
    for (idx, key) in PHASE_KEYS.iter().enumerate() {
        if report.phases_ms[idx] >= 0.05 {
            eprintln!("  {:20}: {:7.3} ms", key, report.phases_ms[idx]);
        }
    }
    eprintln!("=== END BENCHMARK (hash={:#018x}) ===\n", sim.state_hash());

    assert_eq!(report.frames, ticks as u64);
    assert!(alive < spawned_count, "combat should produce casualties");
}

#[test]
fn dense_combat_optimizations_are_lockstep_deterministic() {
    use crate::sim::components::NavTargetRef;
    use crate::sim::mission::{MissionId, MissionType};
    use crate::sim::overlay_grid::OverlayGrid;
    use crate::sim::scenario_session::ScenarioGameMode;
    use crate::sim::world::FrameEffects;

    let run = || {
        let ini = crate::sim::arena_fixture::clear_ground_ini(
            "[General]\nConditionYellow=50%\nConditionRed=25%\n\
             [CombatDamage]\nDefaultSparkSystem=SPARKSYS\n\
             [Animations]\n0=EXPLODE1\n\
             [ParticleSystems]\n0=SPARKSYS\n\
             [Particles]\n0=SPARKPART\n\
             [VehicleTypes]\n0=TANK\n\
             [BuildingTypes]\n0=HQ\n\
             [HQ]\nImage=HQIMG\nStrength=50000\nSight=4\n\
             [TANK]\nImage=TANKIMG\nStrength=180\nSpeed=6\nSight=9\nGuardRange=10\n\
             Primary=TankCannon\nExplosion=EXPLODE1\n\
             Locomotor={4A582741-9839-11D1-B709-00A024DDAFD1}\n\
             [TankCannon]\nDamage=50\nROF=8\nRange=9\nSpeed=40\n\
             UseSparkParticles=yes\nProjectile=ShellProj\nWarhead=ShellWH\n\
             [ShellProj]\nImage=NONE\nAA=no\nAG=yes\nInviso=yes\n\
             [ShellWH]\nAnimList=EXPLODE1\nParticle=SPARKSYS\n\
             Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
             [EXPLODE1]\nRate=450\n\
             [SPARKSYS]\nHoldsWhat=SPARKPART\nSpawns=yes\nSpawnFrames=2\nLifetime=20\nBehavesLike=Spark\n\
             [SPARKPART]\nMaxEC=16\nDamage=0\nBehavesLike=Spark\n",
        );
        let art_ini = IniFile::from_str(
            "[HQIMG]\nFoundation=2x2\n[TANKIMG]\nVoxel=yes\nFacings=8\n[EXPLODE1]\nRate=450\n",
        );
        let mut rules =
            RuleSet::from_ini_with_fixed_art_for_test(&ini, &art_ini).expect("det rules");
        let mut art = ArtRegistry::from_ini(&art_ini);
        art.bind_anim_frame_count_for_test("EXPLODE1", 10);
        rules.replace_art_registry_for_test(art);

        let mut sim = crate::sim::arena_fixture::rival_arena_with_size(&rules, 0xDE7E_0001, 64);
        sim.session.set_game_mode(ScenarioGameMode::Skirmish);
        for house_name in ["Americans", "Russians"] {
            let hid = sim.interner.intern(house_name);
            if let Some(house) = sim.houses.get_mut(&hid) {
                house.set_current_iq_for_test(0);
            }
        }
        sim.map.overlay_grid = Some(OverlayGrid::new(64, 64));
        sim.batch_path_searches();
        sim.batch_target_scans();
        sim.present_effect_anims();
        sim.separate_turn_streams(true);
        sim.sleep_idle_objects_in_match();
        sim.spawn_object_at_height("HQ", "Americans", 4, 4, 0, 0, &rules)
            .unwrap();
        sim.spawn_object_at_height("HQ", "Russians", 58, 58, 0, 0, &rules)
            .unwrap();

        let mut effects = FrameEffects::default();
        // 320 units (> 256 threshold so spatial tile grid, jam backoff, and decorative throttling all engage)
        for (house, x0, gx) in [("Americans", 14u16, 52u16), ("Russians", 34u16, 12u16)] {
            for dx in 0u16..10 {
                for dy in 0u16..16 {
                    let id = sim
                        .spawn_object_at_height("TANK", house, x0 + dx, 20 + dy, 0, 0, &rules)
                        .unwrap();
                    if (house == "Americans" && dx < 6) || (house == "Russians" && dx >= 4) {
                        let _ = sim.assign_destination_represented(
                            id,
                            Some(NavTargetRef::cell(gx, 20 + dy)),
                            &rules,
                            &mut effects,
                        );
                        sim.substrate
                            .entities
                            .get_mut(id)
                            .unwrap()
                            .mission
                            .assign_transition(MissionId::from_known(MissionType::Move), 0);
                    } else {
                        sim.substrate
                            .entities
                            .get_mut(id)
                            .unwrap()
                            .mission
                            .assign_transition(MissionId::from_known(MissionType::Hunt), 0);
                    }
                }
            }
        }
        for _ in 0..30 {
            sim.advance_tick(&[], Some(&rules), None, None, 67);
        }
        (sim.state_hash(), sim.substrate.entities.len())
    };

    let (hash_a, alive_a) = run();
    let (hash_b, alive_b) = run();
    assert_eq!(hash_a, hash_b, "high-load optimizations must stay deterministic");
    assert_eq!(alive_a, alive_b);
}

#[test]
fn decorative_throttling_caps_visual_effects_but_never_throttles_damaging_effects() {
    use crate::sim::anim_class::AnimWorldCoord;
    use crate::sim::components::AnimClassSpawnDescriptor;

    let ini = crate::sim::arena_fixture::clear_ground_ini(
        "[Animations]\n0=VIS_PUFF\n1=DMG_BLAST\n\
         [ParticleSystems]\n0=VIS_SPARK\n1=DMG_GAS\n\
         [Particles]\n0=VIS_SP\n1=DMG_GP\n\
         [VehicleTypes]\n0=TANK\n\
         [TANK]\nStrength=200\n\
         [VIS_PUFF]\nRate=450\n\
         [DMG_BLAST]\nRate=450\nDamage=25\n\
         [VIS_SPARK]\nHoldsWhat=VIS_SP\nSpawns=yes\nSpawnFrames=1\nLifetime=30\nBehavesLike=Spark\n\
         [VIS_SP]\nMaxEC=20\nDamage=0\nBehavesLike=Spark\n\
         [DMG_GAS]\nHoldsWhat=DMG_GP\nSpawns=yes\nSpawnFrames=1\nLifetime=30\nBehavesLike=Gas\n\
         [DMG_GP]\nMaxEC=20\nDamage=15\nBehavesLike=Gas\n",
    );
    let art_ini = IniFile::from_str("[VIS_PUFF]\nRate=450\n[DMG_BLAST]\nRate=450\nDamage=25\n");
    let mut rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art_ini).expect("rules");
    let mut art = ArtRegistry::from_ini(&art_ini);
    art.bind_anim_frame_count_for_test("VIS_PUFF", 8);
    art.bind_anim_frame_count_for_test("DMG_BLAST", 8);
    rules.replace_art_registry_for_test(art);

    let vis_psys = rules.ps_type_id_by_name("VIS_SPARK").unwrap();
    let dmg_psys = rules.ps_type_id_by_name("DMG_GAS").unwrap();

    // 0. Small battles (< 256 entities) must NEVER throttle decorative presentation
    // particle systems even when `present_effect_anims()` is active.
    {
        let mut small_sim =
            crate::sim::arena_fixture::rival_arena_with_size(&rules, 0xEFF_0000, 48);
        small_sim.present_effect_anims();
        for i in 0u16..10 {
            let _ = small_sim.spawn_object_at_height("TANK", "Americans", 2 + i, 2, 0, 0, &rules);
        }
        assert!(small_sim.substrate.entities.len() < 256);
        for _ in 0..40 {
            small_sim.spawn_effect_particle_system(
                vis_psys,
                glam::IVec3::new(2560, 2560, 0),
                None,
                None,
                glam::IVec3::ZERO,
                None,
                &rules,
            );
        }
        let small_counts = small_sim.substrate.particle_systems.counts();
        assert_eq!(
            small_counts.systems, 40,
            "small battles (< 256 entities) must never throttle decorative presentation particles, got {}",
            small_counts.systems
        );
    }

    let mut sim = crate::sim::arena_fixture::rival_arena_with_size(&rules, 0xEFF_0001, 48);
    sim.present_effect_anims();

    // Populate > 256 entities so high-load thresholds activate.
    for i in 0u16..270 {
        let _ = sim.spawn_object_at_height("TANK", "Americans", 2 + (i % 40), 2 + (i / 40), 0, 0, &rules);
    }

    // 1. Presentation-only anims must be capped under high load.
    let vis_anim_id = sim.interner.intern("VIS_PUFF");
    let mut vis_spawned = 0usize;
    for _ in 0..400 {
        if sim
            .spawn_effect_anim_object(
                &rules,
                AnimClassSpawnDescriptor::new(
                    vis_anim_id,
                    10,
                    10,
                    crate::util::fixed_math::SIM_ZERO,
                    crate::util::fixed_math::SIM_ZERO,
                    0,
                ),
            )
            .is_ok()
        {
            vis_spawned += 1;
        }
    }
    assert!(
        vis_spawned <= 256,
        "decorative presentation anims should be capped at <= 256, got {vis_spawned}"
    );

    // 2. Damaging anims must NEVER be throttled even while decorative anims are at hard cap.
    let dmg_anim_id = sim.interner.intern("DMG_BLAST");
    for _ in 0..20 {
        assert!(
            sim.spawn_anim_at_world(
                &rules,
                AnimClassSpawnDescriptor::new(
                    dmg_anim_id,
                    12,
                    12,
                    crate::util::fixed_math::SIM_ZERO,
                    crate::util::fixed_math::SIM_ZERO,
                    0,
                ),
                AnimWorldCoord {
                    x: 12 * 256,
                    y: 12 * 256,
                    z: 0,
                },
            )
            .is_ok(),
            "damaging anim must never be throttled"
        );
    }

    // 3. Decorative presentation Spark particle systems must be capped under high load
    // (`<= 32`), while shared-sim/damaging particle systems must NEVER be throttled.
    for _ in 0..80 {
        sim.spawn_effect_particle_system(
            vis_psys,
            glam::IVec3::new(2560, 2560, 0),
            None,
            None,
            glam::IVec3::ZERO,
            None,
            &rules,
        );
    }
    let vis_psys_spawned = sim.substrate.particle_systems.counts().systems;
    assert!(
        vis_psys_spawned <= 32,
        "decorative presentation spark particle systems should be capped at <= 32 under high load, got {vis_psys_spawned}"
    );
    for _ in 0..10 {
        assert!(
            sim.spawn_particle_system(
                dmg_psys,
                glam::IVec3::new(2560, 2560, 0),
                None,
                None,
                glam::IVec3::ZERO,
                None,
                &rules,
            )
            .is_some(),
            "damaging gas particle system must never be throttled"
        );
    }
}
