// Modified for IronSandbox (2026-12-18) — GPLv3-only
use super::*;

#[test]
fn phase3_r15_commander_bridge_profile_scout_release_and_expand_bounds() {
    use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size};

    let rules = RuleSet::from_ini(&clear_ground_ini(
        "[Countries]\n0=Americans\n1=Russians\n\
         [InfantryTypes]\n0=ENGINEER\n1=E1\n\
         [ENGINEER]\nStrength=75\nCost=500\nSpeed=4\nEngineer=yes\n\
         [E1]\nStrength=100\nCost=200\nSpeed=4\n",
    ))
    .unwrap();
    let mut sim = rival_arena_with_size(&rules, 8, 32);
    sim.intern_rule_type_ids(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let owner = sim.interner().get("Russians").unwrap();
    let unknown_ty = sim.interner_mut_for_test().intern("UNKNOWN_ENG");

    // 1) bridges::engineer_goes with missing profile must return false and emit no orders.
    let mut eng = engineer_at(42, (10, 10));
    eng.type_id = unknown_ty;
    let view = huts_view(100, vec![eng.clone()], Vec::new());
    let memory = Memory::default();
    let dangers = Dangers::new(&view, &memory, &profiles, &[]);
    let mut state = ArmyState::default();
    let mut orders = Orders::new(owner, 100, 100);
    let claimed = bridges::engineer_goes(
        &sim,
        &profiles,
        &mut state,
        &mut orders,
        Some(&dangers),
        &eng,
        999,
        (16, 10),
    );
    assert!(
        !claimed && orders.groups.is_empty(),
        "missing engineer profile must not claim hut or emit orders"
    );

    // 2) expand::count_ore_near with radius = u16::MAX (> 46340) must not overflow i32.
    assert_eq!(expand::count_ore_near(&sim, (10, 10), u16::MAX), 0);

    // 3) scouting with cheap_scout=false & next_gen=false releases unreachable scout
    //    instead of looping forever on the already-explored state.scout_cell.
    if let Some(terrain) = sim.resolved_terrain_mut_for_test() {
        let water = crate::rules::terrain_rules::LandType::Water.as_index();
        let h = terrain.height();
        for y in 0..h {
            for x in 14..18u16 {
                if let Some(cell) = terrain.cell_mut_for_test(x, y) {
                    cell.land_type = water;
                    cell.zone_type = crate::map::resolved_terrain::zone_class::IMPASSABLE;
                    cell.ground_walk_blocked = true;
                }
            }
        }
    }
    let path_grid =
        crate::sim::pathfinding::PathGrid::from_resolved_terrain(sim.resolved_terrain().unwrap());
    sim.rebuild_zone_grid(&path_grid);
    let e1 = sim.interner().get("E1").unwrap();
    let mut land_scout = engineer_at(77, (8, 8));
    land_scout.type_id = e1;
    land_scout.kind = Kind::Infantry;
    assert!(
        !unit_reaches(&sim, &profiles, &land_scout, (26, 26), 5),
        "test setup must separate (8,8) and (26,26) into disconnected ground zones"
    );
    let scout_view = huts_view(200, vec![land_scout.clone()], Vec::new());
    let mut scout_state = ArmyState {
        scout: Some(77),
        scout_cell: (8, 8),
        ..ArmyState::default()
    };
    let mut scout_orders = Orders::new(owner, 200, 200);
    let legacy_tuning = BrainTuning {
        cheap_scout: false,
        next_gen: false,
        ..BrainTuning::default()
    };
    scout(
        &sim,
        &scout_view,
        &memory,
        &profiles,
        &legacy_tuning,
        &mut scout_state,
        &mut scout_orders,
        &[&land_scout],
        &[],
        &[(26, 26)],
        Some((26, 26)),
        None,
        &mut Vec::new(),
    );
    assert_eq!(
        scout_state.scout, None,
        "legacy scout unable to reach any remaining unexplored start must be released"
    );
}

#[test]
fn phase3_r17_siege_chopper_undeploys_outside_range_and_ic_skips_adjacent_enemy_tank() {
    use crate::map::entities::EntityCategory;
    use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size};

    let rules = RuleSet::from_ini(&clear_ground_ini(
        "[Countries]\n0=Americans\n1=Russians\n\
         [SuperWeaponTypes]\n0=IronCurtainSpecial\n\
         [IronCurtainSpecial]\nType=IronCurtain\nRechargeTime=5\n\
         [Warheads]\n0=AP\n[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [Gun]\nDamage=30\nROF=40\nRange=6\nWarhead=AP\nProjectile=SHELL\n\
         [Arty]\nDamage=90\nROF=100\nRange=8\nWarhead=AP\nProjectile=SHELL\n\
         [SHELL]\nAG=yes\n\
         [VehicleTypes]\n0=SCHP\n1=MTNK\n\
         [SCHP]\nStrength=300\nCost=1100\nSpeed=12\nSight=10\nConsideredAircraft=yes\nIsSimpleDeployer=yes\nDeployFire=yes\nPrimary=Gun\nSecondary=Arty\n\
         [MTNK]\nStrength=400\nCost=900\nSpeed=6\nPrimary=Gun\n\
         [BuildingTypes]\n0=GACNST\n1=ATESLA\n\
         [GACNST]\nStrength=1000\nCost=3000\nConstructionYard=yes\n\
         [ATESLA]\nStrength=600\nCost=1500\nIsBaseDefense=yes\nPrimary=Gun\n",
    ))
    .unwrap();
    let mut sim = rival_arena_with_size(&rules, 8, 40);
    sim.intern_rule_type_ids(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let owner = sim.interner().get("Russians").unwrap();
    let enemy = sim.interner().get("Americans").unwrap();
    let schp = sim.interner().get("SCHP").unwrap();
    let mtnk = sim.interner().get("MTNK").unwrap();
    let gacnst = sim.interner().get("GACNST").unwrap();
    let atesla = sim.interner().get("ATESLA").unwrap();
    let ic_id = sim.interner().get("IronCurtainSpecial").unwrap();
    let tuning = BrainTuning {
        multi_tactics: true,
        ..BrainTuning::default()
    };

    // 1) Deployed Siege Chopper (deployed_range=8) with enemy defense at distance 10
    //    (range + 2): must enter SIEGE_IDLE and undeploy after 90 frames instead of stalling.
    let chopper = Own {
        type_id: schp,
        kind: Kind::Air,
        hp: 300,
        category: EntityCategory::Unit,
        deployed: true,
        ..engineer_at(1, (10, 10))
    };
    let out_of_range_def = Seen {
        id: 500,
        owner: enemy,
        type_id: atesla,
        kind: Kind::Defense,
        cell: (20, 10),
        hp: 600,
        on_bridge: false,
        cargo: Vec::new(),
        invulnerable: false,
    };
    let mut state = ArmyState {
        mode: Mode::Advance,
        ..ArmyState::default()
    };
    let mut view1 = huts_view(500, vec![chopper.clone()], Vec::new());
    view1.seen.push(out_of_range_def.clone());
    let mut orders1 = Orders::new(owner, 500, 500);
    tactics::manage_siege_choppers(
        &sim,
        &view1,
        &profiles,
        &tuning,
        &mut state,
        &mut orders1,
        &mut Vec::new(),
    );
    assert!(
        !orders1
            .groups
            .iter()
            .flatten()
            .any(|env| matches!(env.payload, Command::DeployMcv { entity_id: 1 })),
        "frame 500 should start SIEGE_IDLE countdown without immediate undeploy"
    );
    let mut view_before = huts_view(589, vec![chopper.clone()], Vec::new());
    view_before.seen.push(out_of_range_def.clone());
    let mut orders_before = Orders::new(owner, 589, 589);
    tactics::manage_siege_choppers(
        &sim,
        &view_before,
        &profiles,
        &tuning,
        &mut state,
        &mut orders_before,
        &mut Vec::new(),
    );
    assert!(
        !orders_before
            .groups
            .iter()
            .flatten()
            .any(|env| matches!(env.payload, Command::DeployMcv { entity_id: 1 })),
        "frame 589 (89 frames idle) must still withhold undeploy"
    );
    let mut view2 = huts_view(590, vec![chopper], Vec::new());
    view2.seen.push(out_of_range_def);
    let mut orders2 = Orders::new(owner, 590, 590);
    tactics::manage_siege_choppers(
        &sim,
        &view2,
        &profiles,
        &tuning,
        &mut state,
        &mut orders2,
        &mut Vec::new(),
    );
    assert!(
        orders2
            .groups
            .iter()
            .flatten()
            .any(|env| matches!(env.payload, Command::DeployMcv { entity_id: 1 })),
        "deployed Siege Chopper with only out-of-range enemy at range+2 must undeploy at exact 90-frame threshold"
    );

    // 2) Iron Curtain Priority 2 must NOT shield a damaged ConYard when an enemy tank
    //    stands inside its 3x3 area at (21,21) (offset (1,1)), and MUST shield once at (22,20) (offset (2,0)).
    let mut ic_inst = crate::sim::superweapon::SuperWeaponInstance::new(ic_id, owner, 0);
    ic_inst.set_is_active_for_test(true);
    ic_inst.set_is_ready_for_test(true);
    crate::sim::commander_bridge::fixtures::insert_super_weapon(&mut sim, owner, ic_id, ic_inst);
    let damaged_cy = Own {
        type_id: gacnst,
        kind: Kind::Building,
        hp: 400,
        category: EntityCategory::Structure,
        ..engineer_at(10, (20, 20))
    };
    let mut ic_view_adj = huts_view(700, vec![damaged_cy.clone()], Vec::new());
    ic_view_adj.owner = owner;
    ic_view_adj.seen.push(Seen {
        id: 601,
        owner: enemy,
        type_id: mtnk,
        kind: Kind::Vehicle,
        cell: (21, 21),
        hp: 400,
        on_bridge: false,
        cargo: Vec::new(),
        invulnerable: false,
    });
    let mut ic_state = ArmyState::default();
    let mut ic_orders_adj = Orders::new(owner, 700, 700);
    superweapons::try_iron_curtain_for_test(
        &sim,
        &rules,
        &ic_view_adj,
        &profiles,
        &mut ic_state,
        &mut ic_orders_adj,
        &[],
    );
    assert!(
        ic_orders_adj.groups.is_empty(),
        "Iron Curtain must refuse to cast on ConYard when an enemy tank sits at diagonal (1,1) inside 3x3"
    );

    let mut ic_view_safe = huts_view(730, vec![damaged_cy], Vec::new());
    ic_view_safe.owner = owner;
    ic_view_safe.seen.push(Seen {
        id: 601,
        owner: enemy,
        type_id: mtnk,
        kind: Kind::Vehicle,
        cell: (22, 20),
        hp: 400,
        on_bridge: false,
        cargo: Vec::new(),
        invulnerable: false,
    });
    let mut ic_orders_safe = Orders::new(owner, 730, 730);
    superweapons::try_iron_curtain_for_test(
        &sim,
        &rules,
        &ic_view_safe,
        &profiles,
        &mut ic_state,
        &mut ic_orders_safe,
        &[],
    );
    assert!(
        ic_orders_safe
            .groups
            .iter()
            .flatten()
            .any(|env| matches!(env.payload, Command::LaunchSuperWeapon { target_rx: 20, target_ry: 20, .. })),
        "Iron Curtain must save damaged ConYard once enemy tank is at offset (2,0) outside 3x3"
    );
}

#[test]
fn wave1_c1_2_3_4_ic_chrono_mutex_ares_paid_chrono_and_island_ground_reach() {
    use crate::map::entities::EntityCategory;
    use crate::rules::locomotor_type::MovementZone;
    use crate::sim::arena_fixture::{clear_ground_ini, rival_arena_with_size};
    use crate::sim::commander_state::Remembered;

    let ini = clear_ground_ini(
        "[General]\nAINavalYardAdjacency=8\nBaseUnit=AMCV\n\
         [Sides]\nGDI=Americans\nNod=Russians\n\
         [Countries]\n0=Americans\n1=Russians\n\
         [Americans]\nSide=GDI\n[Russians]\nSide=Nod\n\
         [SuperWeaponTypes]\n0=IronCurtainSpecial\n1=ChronoSphereSpecial\n2=ChronoWarpSpecial\n\
         [IronCurtainSpecial]\nType=IronCurtain\nRechargeTime=5\nIsPowered=no\n\
         [ChronoSphereSpecial]\nType=ChronoSphere\nRechargeTime=5\nIsPowered=no\nPreClick=yes\nMoney.Amount=-500\n\
         [ChronoWarpSpecial]\nType=ChronoWarp\nRechargeTime=1\nIsPowered=no\nPostClick=yes\nPreDependent=ChronoSphereSpecial\n\
         [Warheads]\n0=AP\n[AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n\
         [Gun]\nDamage=50\nROF=40\nRange=6\nWarhead=AP\nProjectile=SHELL\n[SHELL]\nAG=yes\n\
         [VehicleTypes]\n0=HTNK\n1=AMCV\n2=HARV\n\
         [HTNK]\nStrength=400\nCost=1000\nSpeed=6\nPrimary=Gun\nSpeedType=Track\nMovementZone=Normal\n\
         [AMCV]\nStrength=600\nCost=3000\nSpeed=4\nDeploysInto=GACNST\nOwner=Americans,Russians\nSpeedType=Track\nMovementZone=Normal\n\
         [HARV]\nStrength=600\nCost=1400\nSpeed=4\nHarvester=yes\nSpeedType=Track\nMovementZone=Normal\n\
         [BuildingTypes]\n0=GACNST\n1=GAWEAP\n2=GAREFN\n3=GAYARD\n\
         [GACNST]\nStrength=1000\nCost=3000\nConstructionYard=yes\nUndeploysInto=AMCV\nOwner=Americans,Russians\n\
         [GAWEAP]\nStrength=1000\nCost=2000\nFactory=UnitType\nOwner=Americans,Russians\n\
         [GAREFN]\nStrength=1000\nCost=2000\nRefinery=yes\nOwner=Americans,Russians\n\
         [GAYARD]\nStrength=1000\nCost=1000\nFactory=UnitType\nNaval=yes\nWaterBound=yes\nTechLevel=2\nOwner=Americans,Russians\n",
    );
    let art = crate::rules::ini_parser::IniFile::from_str(
        "[GACNST]\nFoundation=2x2\n[GAWEAP]\nFoundation=2x2\n[GAREFN]\nFoundation=2x2\n[GAYARD]\nFoundation=2x2\n",
    );

    // Part A (C1-2, non-Ares): ready Iron Curtain + ready Chronosphere on same 3x3 tank cluster
    // must NOT double-target the cluster or strip tanks from state.wave into state.raiders.
    {
        let _ares = crate::rules::ares_switch::read_ares_way(false);
        let rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art).unwrap();
        let mut sim = rival_arena_with_size(&rules, 8, 48);
        sim.intern_rule_type_ids(&rules);
        let path_grid = crate::sim::pathfinding::PathGrid::from_resolved_terrain(
            sim.resolved_terrain().unwrap(),
        );
        sim.rebuild_zone_grid(&path_grid);
        let profiles = Profiles::new(sim.interner(), &rules);
        let owner = sim.interner().get("Russians").unwrap();
        let enemy = sim.interner().get("Americans").unwrap();
        let htnk = sim.interner().get("HTNK").unwrap();
        let gacnst = sim.interner().get("GACNST").unwrap();
        let ic_id = sim.interner().get("IronCurtainSpecial").unwrap();
        let cs_id = sim.interner().get("ChronoSphereSpecial").unwrap();
        let cw_id = sim.interner().get("ChronoWarpSpecial").unwrap();
        for sw_id in [ic_id, cs_id, cw_id] {
            let mut inst = crate::sim::superweapon::SuperWeaponInstance::new(sw_id, owner, 0);
            inst.set_is_active_for_test(true);
            inst.set_is_ready_for_test(true);
            crate::sim::commander_bridge::fixtures::insert_super_weapon(
                &mut sim, owner, sw_id, inst,
            );
        }

        let tanks: Vec<Own> = [(10u16, 10u16), (11, 10), (10, 11)]
            .into_iter()
            .enumerate()
            .map(|(i, cell)| Own {
                type_id: htnk,
                kind: Kind::Vehicle,
                hp: 400,
                category: EntityCategory::Unit,
                ..engineer_at(100 + i as u64, cell)
            })
            .collect();
        let main_refs: Vec<&Own> = tanks.iter().collect();
        let mut view = huts_view(600, tanks.clone(), Vec::new());
        view.owner = owner;
        view.map_size = (48, 48);
        view.seen.push(Seen {
            id: 900,
            owner: enemy,
            type_id: gacnst,
            kind: Kind::Building,
            cell: (36, 36),
            hp: 1000,
            on_bridge: false,
            cargo: Vec::new(),
            invulnerable: false,
        });
        let mut memory = Memory {
            explored_width: 16,
            ..Memory::default()
        };
        for y in 0..48u16 {
            for x in 0..48u16 {
                memory.mark_explored((x, y), 1);
            }
        }
        memory.objects.insert(
            900,
            Remembered {
                owner: enemy,
                type_id: gacnst,
                cell: (36, 36),
                hp: 1000,
                seen: 1,
                building: true,
                lost: false,
                cargo: Vec::new(),
            },
        );
        let mut state = ArmyState {
            mode: Mode::Advance,
            target_cell: (20, 10),
            wave: [100u64, 101, 102].into_iter().collect(),
            ..ArmyState::default()
        };
        let mut orders = Orders::new(owner, 600, 600);
        let raiders = superweapons::manage_superweapons_inner(
            &sim,
            &rules,
            &view,
            &memory,
            &profiles,
            &BrainTuning::default(),
            &mut state,
            &mut orders,
            &main_refs,
            &[(900, (36, 36), gacnst)],
            false,
            &mut Vec::new(),
        );
        assert!(raiders.is_empty() && state.raiders.is_empty());
        assert_eq!(state.wave.len(), 3, "shielded spearhead must stay in state.wave");
        let cmds: Vec<&Command> = orders.groups.iter().flatten().map(|e| &e.payload).collect();
        assert_eq!(cmds.len(), 1, "only Iron Curtain should fire on the single 3x3 cluster");
        assert!(matches!(cmds[0], Command::LaunchSuperWeapon { sw_type_id, .. } if *sw_type_id == ic_id));
    }

    // Part B (C1-3, Ares Money.Amount=-500): Chronosphere emits paired BeginPaidSuperWeapon +
    // CompletePaidSuperWeapon when funded, and skips cleanly without deadlocking when broke.
    {
        let _ares = crate::rules::ares_switch::read_ares_way(true);
        let rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art).unwrap();
        let mut sim = rival_arena_with_size(&rules, 8, 48);
        sim.intern_rule_type_ids(&rules);
        let path_grid = crate::sim::pathfinding::PathGrid::from_resolved_terrain(
            sim.resolved_terrain().unwrap(),
        );
        sim.rebuild_zone_grid(&path_grid);
        let profiles = Profiles::new(sim.interner(), &rules);
        let owner = sim.interner().get("Russians").unwrap();
        let enemy = sim.interner().get("Americans").unwrap();
        let htnk = sim.interner().get("HTNK").unwrap();
        let gacnst = sim.interner().get("GACNST").unwrap();
        let cs_id = sim.interner().get("ChronoSphereSpecial").unwrap();
        let cw_id = sim.interner().get("ChronoWarpSpecial").unwrap();
        for sw_id in [cs_id, cw_id] {
            let mut inst = crate::sim::superweapon::SuperWeaponInstance::new(sw_id, owner, 0);
            inst.set_is_active_for_test(true);
            inst.set_is_ready_for_test(true);
            inst.set_trainer_permanent();
            crate::sim::commander_bridge::fixtures::insert_super_weapon(
                &mut sim, owner, sw_id, inst,
            );
        }

        let tanks: Vec<Own> = [(10u16, 10u16), (11, 10), (10, 11)]
            .into_iter()
            .enumerate()
            .map(|(i, cell)| Own {
                type_id: htnk,
                kind: Kind::Vehicle,
                hp: 400,
                category: EntityCategory::Unit,
                ..engineer_at(200 + i as u64, cell)
            })
            .collect();
        let main_refs: Vec<&Own> = tanks.iter().collect();
        let mut view = huts_view(700, tanks.clone(), Vec::new());
        view.owner = owner;
        view.map_size = (48, 48);
        let mut memory = Memory {
            explored_width: 16,
            ..Memory::default()
        };
        for y in 0..48u16 {
            for x in 0..48u16 {
                memory.mark_explored((x, y), 1);
            }
        }
        memory.objects.insert(
            901,
            Remembered {
                owner: enemy,
                type_id: gacnst,
                cell: (36, 36),
                hp: 1000,
                seen: 1,
                building: true,
                lost: false,
                cargo: Vec::new(),
            },
        );

        // Broke house (0 credits < 500 + 2000 buffer) -> skips cleanly without polluting raiders.
        sim.houses_mut_for_test()
            .get_mut(&owner)
            .unwrap()
            .economy_mut()
            .set_credits_for_test(100);
        let mut broke_state = ArmyState {
            mode: Mode::Advance,
            wave: [200u64, 201, 202].into_iter().collect(),
            ..ArmyState::default()
        };
        let mut broke_orders = Orders::new(owner, 700, 700);
        let broke_raiders = superweapons::try_chronosphere_for_test(
            &sim,
            &rules,
            &view,
            &memory,
            &profiles,
            &BrainTuning::default(),
            &mut broke_state,
            &mut broke_orders,
            &main_refs,
            &[(901, (36, 36), gacnst)],
        );
        assert!(broke_raiders.is_empty() && broke_orders.groups.is_empty());

        // Funded house (5000 credits) -> emits BeginPaidSuperWeapon + CompletePaidSuperWeapon!
        sim.houses_mut_for_test()
            .get_mut(&owner)
            .unwrap()
            .economy_mut()
            .set_credits_for_test(5_000);
        let mut funded_state = ArmyState {
            mode: Mode::Advance,
            wave: [200u64, 201, 202].into_iter().collect(),
            ..ArmyState::default()
        };
        let mut funded_orders = Orders::new(owner, 710, 710);
        let funded_raiders = superweapons::try_chronosphere_for_test(
            &sim,
            &rules,
            &view,
            &memory,
            &profiles,
            &BrainTuning::default(),
            &mut funded_state,
            &mut funded_orders,
            &main_refs,
            &[(901, (36, 36), gacnst)],
        );
        assert_eq!(funded_raiders.len(), 3);
        let cmds: Vec<Command> = funded_orders
            .groups
            .into_iter()
            .flatten()
            .map(|e| e.payload)
            .collect();
        assert_eq!(cmds.len(), 2);
        assert!(matches!(cmds[0], Command::BeginPaidSuperWeapon { .. }));
        assert!(matches!(cmds[1], Command::CompletePaidSuperWeapon { .. }));
    }

    // Part C (C1-4): Island ConYard whose own cell is ZONE_INVALID resolves its island reach
    // via ground_reach_near and NEVER packs up for a coastal site on a disconnected island!
    {
        let _ares = crate::rules::ares_switch::read_ares_way(false);
        let rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &art).unwrap();
        let mut sim = rival_arena_with_size(&rules, 8, 48);
        sim.intern_rule_type_ids(&rules);
        // Split map vertically with impassable water channel x=20..=26; also surround home
        // island perimeter with steep cliff (impassable to Normal ground, no coastal site on home
        // island) while eastern island x=27..45 borders water directly (valid coastal site across sea).
        if let Some(terrain) = sim.resolved_terrain_mut_for_test() {
            let water = crate::rules::terrain_rules::LandType::Water.as_index();
            let rock = crate::rules::terrain_rules::LandType::Rock.as_index();
            for y in 0..48u16 {
                for x in 17..=19u16 {
                    if let Some(cell) = terrain.cell_mut_for_test(x, y) {
                        cell.land_type = rock;
                        cell.zone_type = crate::map::resolved_terrain::zone_class::IMPASSABLE;
                        cell.ground_walk_blocked = true;
                    }
                }
                for x in 20..=26u16 {
                    if let Some(cell) = terrain.cell_mut_for_test(x, y) {
                        cell.land_type = water;
                        cell.zone_type = crate::map::resolved_terrain::zone_class::WATER;
                        cell.ground_walk_blocked = true;
                    }
                }
            }
            // Mark building cell (8, 8) as blocked like a standing ConYard footprint.
            if let Some(cell) = terrain.cell_mut_for_test(8, 8) {
                cell.zone_type = crate::map::resolved_terrain::zone_class::IMPASSABLE;
                cell.ground_walk_blocked = true;
            }
        }
        let path_grid = crate::sim::pathfinding::PathGrid::from_resolved_terrain(
            sim.resolved_terrain().unwrap(),
        );
        sim.rebuild_zone_grid(&path_grid);
        assert_eq!(reach_at(&sim, MovementZone::Normal, (8, 8)), None);
        let home_reach = ground_reach_near(&sim, MovementZone::Normal, (8, 8))
            .expect("ground_reach_near must resolve passable neighbor around ConYard");
        let east_reach = reach_at(&sim, MovementZone::Normal, (30, 10)).unwrap();
        assert_ne!(home_reach, east_reach);

        let profiles = Profiles::new(sim.interner(), &rules);
        let owner = sim.interner().get("Russians").unwrap();
        sim.houses_mut_for_test()
            .get_mut(&owner)
            .unwrap()
            .economy_mut()
            .set_credits_for_test(1_000);
        let gacnst = sim.interner().get("GACNST").unwrap();
        let gaweap = sim.interner().get("GAWEAP").unwrap();
        let garefn = sim.interner().get("GAREFN").unwrap();
        let harv = sim.interner().get("HARV").unwrap();
        let own_units = vec![
            Own {
                type_id: gacnst,
                kind: Kind::Building,
                hp: 1000,
                category: EntityCategory::Structure,
                ..engineer_at(1, (8, 8))
            },
            Own {
                type_id: gaweap,
                kind: Kind::Building,
                hp: 1000,
                category: EntityCategory::Structure,
                ..engineer_at(2, (8, 12))
            },
            Own {
                type_id: garefn,
                kind: Kind::Building,
                hp: 1000,
                category: EntityCategory::Structure,
                ..engineer_at(3, (12, 8))
            },
            Own {
                type_id: harv,
                kind: Kind::Harvester,
                hp: 600,
                category: EntityCategory::Unit,
                ..engineer_at(4, (12, 12))
            },
        ];
        let mut view = huts_view(1_000, own_units, Vec::new());
        view.owner = owner;
        view.base_center = (8, 8);
        view.map_size = (48, 48);
        let mut state = ArmyState {
            land_reach: Some(false),
            ..ArmyState::default()
        };
        let mut orders = Orders::new(owner, 1_000, 1_000);
        let tuning = BrainTuning {
            expand_bases: true,
            ..BrainTuning::default()
        };
        expand::manage_mcv(
            &sim,
            &view,
            &Memory::default(),
            &profiles,
            &rules,
            &tuning,
            None,
            &mut state,
            &mut orders,
            Some((40, 40)),
            false,
            true,
            &mut Vec::new(),
        );
        assert!(
            orders.groups.is_empty(),
            "inland ConYard must NOT pack up for an across-water coastal site on another island"
        );
    }
}

