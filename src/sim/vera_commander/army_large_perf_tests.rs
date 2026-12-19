// Modified for IronSandbox (2026-12-19) — GPLv3-only
//! Large-army `state.relief` promotion regression and 1,600-unit `VERA_AI` perf benchmark.
use super::*;

#[test]
#[ignore = "Isolated 1600-unit VERA_AI benchmark; run with --ignored --nocapture"]
fn bench_vera_commander_large_army_1600_units_isolated() {
    use super::super::super::view::Remembered;
    use crate::map::entities::EntityCategory;
    use crate::rules::ini_parser::IniFile;
    use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size};
    use std::time::Instant;

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[Warheads]\n0=SA\n\
[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Invisible\n\
[Invisible]\nInviso=yes\nAG=yes\nAA=yes\n\
[Cannon]\nDamage=60\nROF=45\nRange=6\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[SiegeGun]\nDamage=100\nROF=80\nRange=11\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[InfGun]\nDamage=20\nROF=25\nRange=4\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[DepGun]\nDamage=40\nROF=20\nRange=6\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[InfantryTypes]\n0=E1\n\
[VehicleTypes]\n0=MTNK\n1=SGTNK\n2=IFV\n\
[BuildingTypes]\n0=GACNST\n1=GAWEAP\n2=GAPILL\n\
[E1]\nStrength=125\nCost=200\nSpeed=4\nSight=7\nDeployer=yes\nPrimary=InfGun\nSecondary=DepGun\nLocomotor={4A582744-9839-11d1-B709-00A024DDAFD1}\n\
[MTNK]\nStrength=400\nCost=800\nSpeed=6\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[SGTNK]\nStrength=300\nCost=1200\nSpeed=5\nSight=9\nPrimary=SiegeGun\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[IFV]\nStrength=250\nCost=600\nSpeed=8\nSight=8\nPassengers=1\nGunner=yes\nSizeLimit=1\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nStrength=2000\nCost=2500\nConstructionYard=yes\n\
[GAWEAP]\nStrength=1000\nCost=2000\nFactory=UnitType\n\
[GAPILL]\nStrength=500\nCost=500\nIsBaseDefense=yes\nPrimary=Cannon\n";
    let art = "[GACNST]\nFoundation=2x2\n[GAWEAP]\nFoundation=2x2\n[GAPILL]\nFoundation=1x1\n";
    let rules = RuleSet::from_ini_with_fixed_art_for_test(
        &clear_ground_ini(ini),
        &IniFile::from_str(art),
    )
    .unwrap();
    let mut sim = rival_arena_with_size(&rules, 11, 128);
    sim.intern_rule_type_ids(&rules);
    let path_grid = crate::sim::pathfinding::PathGrid::from_resolved_terrain(
        sim.resolved_terrain().unwrap(),
    );
    sim.rebuild_zone_grid(&path_grid);

    let profiles = Profiles::new(sim.interner(), &rules);
    let owner = sim.interner().get("Americans").unwrap();
    let enemy_owner = sim.interner().get("Russians").unwrap();
    let mtnk = sim.interner().get("MTNK").unwrap();
    let sgtnk = sim.interner().get("SGTNK").unwrap();
    let e1 = sim.interner().get("E1").unwrap();
    let ifv = sim.interner().get("IFV").unwrap();
    let gacnst = sim.interner().get("GACNST").unwrap();
    let gaweap = sim.interner().get("GAWEAP").unwrap();
    let gapill = sim.interner().get("GAPILL").unwrap();

    let mut own = Vec::with_capacity(820);
    own.push(Own {
        type_id: gacnst,
        kind: Kind::Building,
        hp: 2000,
        category: EntityCategory::Structure,
        ..engineer_at(1, (14, 14))
    });
    for i in 0..8u64 {
        own.push(Own {
            type_id: gaweap,
            kind: Kind::Building,
            hp: 1000,
            category: EntityCategory::Structure,
            ..engineer_at(2 + i, (18 + (i as u16 % 4) * 3, 14 + (i as u16 / 4) * 3))
        });
    }
    let mut wave_ids = Vec::new();
    let mut relief_ids = Vec::new();
    for i in 0..150u64 {
        let id = 100 + i;
        let (ty, kind, cat, hp) = if i % 5 == 0 {
            (sgtnk, Kind::Vehicle, EntityCategory::Unit, 300)
        } else if i % 4 == 0 {
            (e1, Kind::Infantry, EntityCategory::Infantry, 125)
        } else {
            (mtnk, Kind::Vehicle, EntityCategory::Unit, 400)
        };
        let cell = (46 + (i as u16 % 18), 46 + (i as u16 / 18) * 2);
        own.push(Own {
            id,
            type_id: ty,
            kind,
            cell,
            hp,
            mission: Some(MissionType::Move),
            category: cat,
            ..engineer_at(id, cell)
        });
        wave_ids.push(id);
    }
    for i in 0..550u64 {
        let id = 1000 + i;
        let (ty, kind, cat, hp) = if i % 10 == 0 {
            (ifv, Kind::Vehicle, EntityCategory::Unit, 250)
        } else if i % 3 == 0 {
            (e1, Kind::Infantry, EntityCategory::Infantry, 125)
        } else {
            (mtnk, Kind::Vehicle, EntityCategory::Unit, 400)
        };
        let cell = (24 + (i as u16 % 25), 24 + (i as u16 / 25));
        own.push(Own {
            id,
            type_id: ty,
            kind,
            cell,
            hp,
            mission: Some(MissionType::Move),
            category: cat,
            ..engineer_at(id, cell)
        });
        relief_ids.push(id);
    }
    for i in 0..100u64 {
        let id = 2000 + i;
        let cell = (16 + (i as u16 % 10), 22 + (i as u16 / 10));
        own.push(Own {
            id,
            type_id: if i % 2 == 0 { mtnk } else { e1 },
            kind: if i % 2 == 0 { Kind::Vehicle } else { Kind::Infantry },
            cell,
            hp: if i % 2 == 0 { 400 } else { 125 },
            mission: Some(MissionType::Guard),
            category: if i % 2 == 0 { EntityCategory::Unit } else { EntityCategory::Infantry },
            ..engineer_at(id, cell)
        });
    }

    let mut seen = Vec::with_capacity(830);
    let mut memory = Memory::default();
    let target_id = 9000u64;
    seen.push(Seen {
        id: target_id,
        owner: enemy_owner,
        type_id: gacnst,
        kind: Kind::Building,
        cell: (100, 100),
        hp: 2000,
        cargo: Vec::new(),
        on_bridge: false,
        invulnerable: false,
    });
    memory.objects.insert(
        target_id,
        Remembered {
            owner: enemy_owner,
            type_id: gacnst,
            building: true,
            cell: (100, 100),
            hp: 2000,
            cargo: Vec::new(),
            seen: 1000,
            lost: false,
        },
    );
    for i in 0..24u64 {
        let id = 9001 + i;
        let cell = (86 + (i as u16 % 8) * 3, 86 + (i as u16 / 8) * 4);
        let ty = if i % 2 == 0 { gapill } else { gaweap };
        let kind = if i % 2 == 0 { Kind::Defense } else { Kind::Building };
        seen.push(Seen {
            id,
            owner: enemy_owner,
            type_id: ty,
            kind,
            cell,
            hp: 500,
            cargo: Vec::new(),
            on_bridge: false,
            invulnerable: false,
        });
        memory.objects.insert(
            id,
            Remembered {
                owner: enemy_owner,
                type_id: ty,
                building: true,
                cell,
                hp: 500,
                cargo: Vec::new(),
                seen: 1000,
                lost: false,
            },
        );
    }
    for i in 0..775u64 {
        let id = 10_000 + i;
        let cell = (68 + (i as u16 % 32), 68 + (i as u16 / 32));
        seen.push(Seen {
            id,
            owner: enemy_owner,
            type_id: if i % 3 == 0 { e1 } else { mtnk },
            kind: if i % 3 == 0 { Kind::Infantry } else { Kind::Vehicle },
            cell,
            hp: if i % 3 == 0 { 125 } else { 400 },
            cargo: Vec::new(),
            on_bridge: false,
            invulnerable: false,
        });
    }

    let mut view = huts_view(1200, own, Vec::new());
    view.owner = owner;
    view.base_center = (14, 14);
    view.map_size = (128, 128);
    view.seen = seen;
    view.enemies = vec![enemy_owner];
    view.starts = vec![(14, 14), (100, 100)];

    let tuning = BrainTuning {
        next_gen: true,
        multi_tactics: true,
        group_forces: true,
        deploy_infantry: true,
        fill_carriers: true,
        guard: true,
        routes: true,
        ..BrainTuning::default()
    };
    let mut base_state = ArmyState {
        mode: Mode::Advance,
        mode_frame: 900,
        rally: (22, 22),
        target: Some(target_id),
        target_cell: (100, 100),
        step: (70, 70),
        step_frame: 1150,
        progress_frame: 1150,
        progress_distance: 65,
        wave: wave_ids,
        relief: relief_ids,
        ..ArmyState::default()
    };

    let mut samples_us = Vec::with_capacity(20);
    let mut last_relief_len = 0usize;
    let mut last_wave_len = 0usize;
    for step in 0..20u32 {
        let frame = 1200 + step * 30;
        view.frame = frame;
        let mut state = base_state.clone();
        let mut orders = Orders::new(owner, u64::from(frame), frame);
        let mut dice = Dice::new(42 + step);
        let mut log = Vec::new();
        let t0 = Instant::now();
        think(
            &sim,
            &rules,
            &view,
            &memory,
            &profiles,
            &tuning,
            &mut state,
            &mut orders,
            &[],
            &mut dice,
            &mut log,
        );
        samples_us.push(t0.elapsed().as_micros());
        last_relief_len = state.relief.len();
        last_wave_len = state.wave.len();
        base_state = state;
    }
    samples_us.sort_unstable();
    let mean_ms = (samples_us.iter().sum::<u128>() as f64 / samples_us.len() as f64) / 1000.0;
    let p50_ms = samples_us[samples_us.len() / 2] as f64 / 1000.0;
    let p95_ms = samples_us[(samples_us.len() * 95) / 100] as f64 / 1000.0;
    let max_ms = *samples_us.last().unwrap() as f64 / 1000.0;
    println!(
        "=== VERA_AI_1600_BENCH === mean_ms={mean_ms:.3} p50_ms={p50_ms:.3} p95_ms={p95_ms:.3} max_ms={max_ms:.3} wave_len={last_wave_len} relief_len={last_relief_len}"
    );
}

#[test]
fn large_army_relief_200_units_joining_150_unit_wave_promotes_cleanly_without_jitter() {
    use super::super::super::view::Remembered;
    use crate::map::entities::EntityCategory;
    use crate::rules::ini_parser::IniFile;
    use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size};

    let ini = "\
[Countries]\n0=Americans\n1=Russians\n\
[Sides]\nGDI=Americans\nNod=Russians\n\
[Americans]\nSide=GDI\n\
[Russians]\nSide=Nod\n\
[Warheads]\n0=SA\n\
[SA]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
[Projectiles]\n0=Invisible\n\
[Invisible]\nInviso=yes\nAG=yes\nAA=yes\n\
[Cannon]\nDamage=60\nROF=45\nRange=6\nSpeed=100\nProjectile=Invisible\nWarhead=SA\n\
[VehicleTypes]\n0=MTNK\n\
[BuildingTypes]\n0=GACNST\n\
[MTNK]\nStrength=400\nCost=800\nSpeed=6\nSight=8\nPrimary=Cannon\nLocomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n\
[GACNST]\nStrength=2000\nCost=2500\nConstructionYard=yes\n";
    let art = "[GACNST]\nFoundation=2x2\n";
    let rules = RuleSet::from_ini_with_fixed_art_for_test(
        &clear_ground_ini(ini),
        &IniFile::from_str(art),
    )
    .unwrap();
    let mut sim = rival_arena_with_size(&rules, 23, 128);
    sim.intern_rule_type_ids(&rules);
    let path_grid = crate::sim::pathfinding::PathGrid::from_resolved_terrain(
        sim.resolved_terrain().unwrap(),
    );
    sim.rebuild_zone_grid(&path_grid);

    let profiles = Profiles::new(sim.interner(), &rules);
    let owner = sim.interner().get("Americans").unwrap();
    let enemy_owner = sim.interner().get("Russians").unwrap();
    let mtnk = sim.interner().get("MTNK").unwrap();
    let gacnst = sim.interner().get("GACNST").unwrap();

    let mut own = Vec::with_capacity(380);
    own.push(Own {
        type_id: gacnst,
        kind: Kind::Building,
        hp: 2000,
        category: EntityCategory::Structure,
        ..engineer_at(1, (10, 10))
    });

    // 150-unit active wave spread around (60, 60)
    let mut wave_ids = Vec::with_capacity(150);
    for i in 0..150u64 {
        let id = 100 + i;
        let cell = (52 + (i as u16 % 16), 54 + (i as u16 / 16));
        own.push(Own {
            id,
            type_id: mtnk,
            kind: Kind::Vehicle,
            cell,
            hp: 400,
            mission: Some(MissionType::Move),
            category: EntityCategory::Unit,
            ..engineer_at(id, cell)
        });
        wave_ids.push(id);
    }

    // 200-unit relief group queued 13..34 cells behind & flanking the 150-unit wave
    // (every single unit is > JOIN_CELLS=12 from wave_center ~(60, 59)!)
    let mut relief_ids = Vec::with_capacity(200);
    for i in 0..180u64 {
        let id = 1000 + i;
        let cell = (32 + (i as u16 % 18), 40 + (i as u16 / 18) * 2);
        own.push(Own {
            id,
            type_id: mtnk,
            kind: Kind::Vehicle,
            cell,
            hp: 400,
            mission: Some(MissionType::Move),
            category: EntityCategory::Unit,
            ..engineer_at(id, cell)
        });
        relief_ids.push(id);
    }
    // 20 forward-flanking relief units already closer to target (110, 110) than wave_center
    for i in 0..20u64 {
        let id = 1500 + i;
        let cell = (76 + (i as u16 % 5), 76 + (i as u16 / 5));
        own.push(Own {
            id,
            type_id: mtnk,
            kind: Kind::Vehicle,
            cell,
            hp: 400,
            mission: Some(MissionType::Move),
            category: EntityCategory::Unit,
            ..engineer_at(id, cell)
        });
        relief_ids.push(id);
    }

    // 10 genuinely distant relief units back near (14, 14) already moving toward the front:
    // verify they stay in `state.relief` WITHOUT jittering when wave_center shifts slightly.
    let mut far_relief_ids = Vec::new();
    let mut initial_orders = BTreeMap::new();
    for i in 0..10u64 {
        let id = 2000 + i;
        let cell = (12 + (i as u16 % 5), 14 + (i as u16 / 5));
        own.push(Own {
            id,
            type_id: mtnk,
            kind: Kind::Vehicle,
            cell,
            hp: 400,
            mission: Some(MissionType::Move),
            category: EntityCategory::Unit,
            ..engineer_at(id, cell)
        });
        relief_ids.push(id);
        far_relief_ids.push(id);
        initial_orders.insert(
            id,
            LastOrder {
                kind: ATTACK_MOVE,
                target: cell_key((72, 72)),
                frame: 1170,
            },
        );
    }

    let target_id = 9000u64;
    let mut memory = Memory::default();
    memory.objects.insert(
        target_id,
        Remembered {
            owner: enemy_owner,
            type_id: gacnst,
            building: true,
            cell: (110, 110),
            hp: 2000,
            cargo: Vec::new(),
            seen: 1000,
            lost: false,
        },
    );

    let mut view = huts_view(1200, own, Vec::new());
    view.owner = owner;
    view.base_center = (10, 10);
    view.map_size = (128, 128);
    view.enemies = vec![enemy_owner];
    view.starts = vec![(10, 10), (110, 110)];

    let tuning = BrainTuning {
        next_gen: true,
        group_forces: true,
        ..BrainTuning::default()
    };
    let mut state = ArmyState {
        mode: Mode::Advance,
        mode_frame: 900,
        rally: (20, 20),
        target: Some(target_id),
        target_cell: (110, 110),
        step: (74, 74),
        step_frame: 1160,
        progress_frame: 1160,
        progress_distance: 72,
        wave: wave_ids,
        relief: relief_ids,
        orders: initial_orders,
        ..ArmyState::default()
    };
    let mut orders = Orders::new(owner, 1200, 1200);
    let mut dice = Dice::new(7);
    let mut log = Vec::new();
    think(
        &sim,
        &rules,
        &view,
        &memory,
        &profiles,
        &tuning,
        &mut state,
        &mut orders,
        &[],
        &mut dice,
        &mut log,
    );

    // All 200 near/chokepoint/flanking relief units must promote cleanly into `state.wave`!
    assert!(
        state.wave.len() >= 340,
        "expected >=340 units in state.wave (150 base + ~200 promoted relief), got wave={} relief={}",
        state.wave.len(),
        state.relief.len()
    );
    assert!(
        state.relief.len() <= 20,
        "large relief group must not remain trapped in state.relief, got relief={}",
        state.relief.len()
    );
    // All 20 forward-flanking relief units must be in `state.wave`, never pulled backward.
    for id in 1500..1520u64 {
        assert!(
            state.wave.contains(&id),
            "forward relief unit {id} closer to target than wave_center must promote into wave"
        );
    }
    // Distant relief units already actively heading to `(72, 72)` along the front vector must NOT
    // receive redundant jittery `AttackMove` commands.
    let reordered_far: Vec<u64> = orders
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::AttackMove { entity_id, .. } if far_relief_ids.contains(&entity_id) => {
                Some(entity_id)
            }
            _ => None,
        })
        .collect();
    assert!(
        reordered_far.is_empty(),
        "far relief units already moving toward the front must not get jitter re-orders, got {:?}",
        reordered_far
    );
}
