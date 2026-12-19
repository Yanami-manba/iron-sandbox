//! Comprehensive unit tests for the upgraded Air Force Commander, Chrono-staging
//! hold lock, offensive Chronosphere gate, and frontline defense anchor integration.

use super::*;
use crate::map::entities::EntityCategory;
use crate::rules::ini_parser::IniFile;
use crate::rules::mission_data::MissionType;
use crate::rules::native_processing::RulesLayerStack;
use crate::rules::ruleset::RuleSet;
use crate::rules::vera_ai::BrainTuning;
use crate::sim::command::Command;
use crate::sim::commander_state::{ArmyState, Mode};
use crate::sim::intern::InternedId;
use crate::sim::vera_commander::army::strikes::{
    frontline_defense_anchor_for_types, manage_hover_air_ops, strike_air,
};
use crate::sim::vera_commander::army::superweapons::manage_superweapons_inner;
use crate::sim::vera_commander::army::{HOVER_RETREAT, Orders};
use crate::sim::vera_commander::model::{AirRole, Kind, Profiles};
use crate::sim::vera_commander::view::{Memory, Own, Remembered, Seen, Sight, View};
use crate::sim::world::Simulation;

fn synthetic_air_rules() -> RuleSet {
    let _ares = crate::rules::ares_switch::read_ares_way(true);
    let ini = "\
[Countries]
0=Americans
1=Russians
[Americans]
Side=GDI
[Russians]
Side=Nod
[Warheads]
0=CARRIER_WH
1=CLUSTER_WH
2=DEBUFF_WH
3=BOMBER_WH
4=FIGHTER_WH
5=CRYO_WH
6=GUNSHIP_WH
7=AA_WH
[CARRIER_WH]
Verses=3%,3%,3%,3%,3%,3%,3%,3%,3%,3%,3%
[CLUSTER_WH]
CellSpread=0.5
PercentAtMax=1.0
Verses=115%,105%,100%,60%,60%,55%,25%,20%,15%,100%,100%
[DEBUFF_WH]
CellSpread=3.0
PercentAtMax=1.0
Verses=3%,3%,3%,3%,3%,3%,0%,0%,0%,0%,0%
AttachEffect.Duration=360
AttachEffect.SpeedMultiplier=0.5
AttachEffect.FirepowerMultiplier=0.5
[BOMBER_WH]
Verses=100%,100%,100%,60%,60%,60%,160%,200%,160%,100%,100%
[FIGHTER_WH]
Verses=100%,100%,100%,110%,110%,100%,35%,30%,25%,100%,100%
[CRYO_WH]
Verses=3%,3%,3%,3%,3%,3%,3%,3%,3%,3%,3%
AttachEffect.Duration=45
AttachEffect.ArmorMultiplier=0.25
EffectsRequireDamage=no
[GUNSHIP_WH]
Verses=90%,90%,80%,100%,95%,85%,40%,35%,30%,100%,100%
[AA_WH]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=SPLIT_PROJ
1=SUB_PROJ
2=AG_PROJ
3=CRYO_PROJ
4=AA_ONLY_PROJ
5=AA_AG_PROJ
[SPLIT_PROJ]
AG=yes
AA=no
Airburst=yes
AirburstWeapon=SPLIT_CHILD_WPN
Cluster=2
[SUB_PROJ]
AG=yes
AA=no
[AG_PROJ]
AG=yes
AA=no
[CRYO_PROJ]
Inviso=yes
AG=no
AA=no
[AA_ONLY_PROJ]
AG=no
AA=yes
[AA_AG_PROJ]
AG=yes
AA=yes
[WeaponTypes]
0=SPLIT_PARENT_WPN
1=SPLIT_CHILD_WPN
2=DEBUFF_WPN
3=BOMBER_WPN
4=FIGHTER_WPN
5=CRYO_BEAM
6=GUNSHIP_ROCKETS
7=SAM_LAUNCHER
8=TANK_GUN
[SPLIT_PARENT_WPN]
Damage=1
Burst=2
ROF=15
Range=8
Projectile=SPLIT_PROJ
Warhead=CARRIER_WH
[SPLIT_CHILD_WPN]
Damage=70
Burst=1
ROF=10
Range=8
Projectile=SUB_PROJ
Warhead=CLUSTER_WH
[DEBUFF_WPN]
Damage=1
Burst=1
ROF=12
Range=8
Projectile=AG_PROJ
Warhead=DEBUFF_WH
[BOMBER_WPN]
Damage=130
Burst=1
ROF=15
Range=8
Projectile=AG_PROJ
Warhead=BOMBER_WH
[FIGHTER_WPN]
Damage=95
Burst=2
ROF=12
Range=8
Projectile=AG_PROJ
Warhead=FIGHTER_WH
[CRYO_BEAM]
Damage=0
ROF=4
Range=11
IsLaser=true
Projectile=CRYO_PROJ
Warhead=CRYO_WH
[GUNSHIP_ROCKETS]
Damage=65
Burst=4
ROF=30
Range=8
Projectile=AA_AG_PROJ
Warhead=GUNSHIP_WH
[SAM_LAUNCHER]
Damage=110
Burst=2
ROF=20
Range=12
Projectile=AA_ONLY_PROJ
Warhead=AA_WH
[TANK_GUN]
Damage=90
ROF=45
Range=6
Projectile=AG_PROJ
Warhead=GUNSHIP_WH
[AircraftTypes]
0=SPLIT_JET
1=DEBUFF_JET
2=HVY_BOMBER
3=STRIKE_JET
[SPLIT_JET]
Strength=240
Cost=1350
Armor=light
Ammo=2
AirportBound=yes
Fighter=yes
Speed=14
Primary=SPLIT_PARENT_WPN
[DEBUFF_JET]
Strength=280
Cost=1400
Armor=light
Ammo=2
AirportBound=yes
Fighter=yes
Speed=15
Primary=DEBUFF_WPN
[HVY_BOMBER]
Strength=420
Cost=2000
Armor=medium
Ammo=2
AirportBound=yes
Fighter=yes
Speed=12
Primary=BOMBER_WPN
[STRIKE_JET]
Strength=230
Cost=1200
Armor=light
Ammo=1
AirportBound=yes
Fighter=yes
Speed=14
Primary=FIGHTER_WPN
[VehicleTypes]
0=CRYO_COPTER
1=HOVER_GUNSHIP
2=ENEMY_TANK
3=CAPITAL_TANK
4=AA_TRUCK
[CRYO_COPTER]
Strength=450
Cost=1400
Armor=light
Speed=12
SpeedType=Hover
JumpJet=yes
ConsideredAircraft=yes
MovementZone=Fly
Primary=CRYO_BEAM
[HOVER_GUNSHIP]
Strength=400
Cost=1450
Armor=medium
Speed=12
SpeedType=Hover
JumpJet=yes
ConsideredAircraft=yes
MovementZone=Fly
Primary=GUNSHIP_ROCKETS
[ENEMY_TANK]
Strength=500
Cost=900
Armor=heavy
Speed=6
Primary=TANK_GUN
[CAPITAL_TANK]
Strength=1200
Cost=2000
Armor=heavy
Speed=4
Primary=TANK_GUN
[AA_TRUCK]
Strength=280
Cost=700
Armor=light
Speed=8
Primary=SAM_LAUNCHER
[InfantryTypes]
0=WEAK_INF
1=AIR_TROOPER
[WEAK_INF]
Strength=100
Cost=100
Armor=none
Speed=4
Primary=TANK_GUN
[AIR_TROOPER]
Strength=150
Cost=500
Armor=flak
Speed=8
JumpJet=yes
ConsideredAircraft=yes
MovementZone=Fly
SpeedType=Hover
Primary=GUNSHIP_ROCKETS
[BuildingTypes]
0=AA_TURRET
1=CORE_CY
2=CORE_TECH
3=NADEPT
4=FRONT_TOWER
[AA_TURRET]
Strength=700
Cost=1000
Armor=steel
IsBaseDefense=yes
Primary=SAM_LAUNCHER
[CORE_CY]
Strength=2500
Cost=3000
Armor=concrete
Sight=10
ConstructionYard=yes
[CORE_TECH]
Strength=1200
Cost=2000
Armor=wood
TechLevel=9
[NADEPT]
Strength=800
Cost=800
Armor=wood
UnitRepair=yes
[FRONT_TOWER]
Strength=900
Cost=1200
Armor=steel
IsBaseDefense=yes
Primary=TANK_GUN
[Clear]
Buildable=yes
";
    RuleSet::from_processed_rules(
        &RulesLayerStack::new(IniFile::from_str(ini)).process().unwrap(),
    )
    .expect("synthetic air rules")
}

fn make_own(
    id: u64,
    type_id: InternedId,
    kind: Kind,
    category: EntityCategory,
    cell: (u16, u16),
    hp: i32,
) -> Own {
    Own {
        id,
        type_id,
        kind,
        cell,
        hp,
        mission: Some(MissionType::Guard),
        in_team: false,
        category,
        ammo_full: true,
        airborne: false,
        on_bridge: false,
        passengers: 0,
        cargo: Vec::new(),
        docked: false,
        deployed: false,
        deploy_transitioning: false,
        disguised_as_enemy: false,
        invulnerable: false,
    }
}

fn make_seen(
    id: u64,
    owner: InternedId,
    type_id: InternedId,
    kind: Kind,
    cell: (u16, u16),
    hp: i32,
) -> Seen {
    Seen {
        id,
        owner,
        type_id,
        kind,
        cell,
        hp,
        on_bridge: false,
        cargo: Vec::new(),
        invulnerable: false,
    }
}

fn base_view(owner: InternedId, enemy: InternedId, own: Vec<Own>, seen: Vec<Seen>) -> View {
    View {
        sight: Sight::default(),
        frame: 300,
        owner,
        enemies: vec![enemy],
        own,
        allies: Vec::new(),
        seen,
        base_center: (10, 10),
        starts: vec![(10, 10), (50, 50)],
        map_size: (64, 64),
        tech: Vec::new(),
        huts: Vec::new(),
        neutral_garrisons: Vec::new(),
    }
}

#[test]
fn airburst_cluster_sortie_damage_and_generic_air_role_classification() {
    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(17);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);

    let split_jet = profiles
        .get(sim.interner().get("SPLIT_JET").unwrap())
        .unwrap();
    let enemy_tank = profiles
        .get(sim.interner().get("ENEMY_TANK").unwrap())
        .unwrap();
    let weak_inf = profiles
        .get(sim.interner().get("WEAK_INF").unwrap())
        .unwrap();
    let core_cy = profiles
        .get(sim.interner().get("CORE_CY").unwrap())
        .unwrap();

    // Follow Projectile.AirburstWeapon (70 * Cluster 2 * Burst 2 * Ammo 2 = 560 raw)!
    let sortie_vs_tank = split_jet.sortie_vs(enemy_tank);
    let sortie_vs_inf = split_jet.sortie_vs(weak_inf);
    assert!(
        sortie_vs_tank >= 250,
        "AirburstWeapon cluster jet sortie vs armor must be >= 250 (got {sortie_vs_tank})"
    );
    assert!(
        sortie_vs_inf >= 500,
        "AirburstWeapon cluster jet sortie vs infantry must be >= 500 (got {sortie_vs_inf})"
    );
    assert_eq!(split_jet.air_role, AirRole::TacticalStrikeFighter);

    // Generic role classification with zero hardcoded IDs.
    let debuff_jet = profiles
        .get(sim.interner().get("DEBUFF_JET").unwrap())
        .unwrap();
    assert_eq!(debuff_jet.kind, Kind::Air);
    assert_eq!(debuff_jet.air_role, AirRole::DebuffSupportJet);
    assert!(debuff_jet.debuff_affects(enemy_tank.armor));
    assert!(
        !debuff_jet.debuff_affects(core_cy.armor),
        "0%-verses concrete structure armor must not be marked debuff-eligible"
    );

    let cryo = profiles
        .get(sim.interner().get("CRYO_COPTER").unwrap())
        .unwrap();
    assert_eq!(cryo.kind, Kind::Air, "0-damage cryo laser hovercraft must join Kind::Air");
    assert_eq!(cryo.air_role, AirRole::HoverSupportSead);
    assert!(cryo.hover_airborne);

    let gunship = profiles
        .get(sim.interner().get("HOVER_GUNSHIP").unwrap())
        .unwrap();
    assert_eq!(gunship.air_role, AirRole::HoverGunshipSead);
    assert!(gunship.hover_airborne);

    let air_trooper = profiles
        .get(sim.interner().get("AIR_TROOPER").unwrap())
        .unwrap();
    assert_eq!(air_trooper.air_role, AirRole::HoverGunshipSead);
    assert!(air_trooper.hover_airborne);

    let bomber = profiles
        .get(sim.interner().get("HVY_BOMBER").unwrap())
        .unwrap();
    assert_eq!(bomber.air_role, AirRole::HeavyCoreBomber);
    assert!(bomber.sortie_vs(core_cy) >= 400);
}

#[test]
fn strike_air_never_paralyzes_under_heavy_enemy_aa_and_splits_bombs_without_overkill() {
    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(23);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");

    let split_ty = sim.interner().get("SPLIT_JET").unwrap();
    let inf_ty = sim.interner().get("WEAK_INF").unwrap();
    let tank_ty = sim.interner().get("ENEMY_TANK").unwrap();
    let aa_ty = sim.interner().get("AA_TURRET").unwrap();

    // 10 ready SPLIT_JET aircraft on pads.
    let jets: Vec<Own> = (1..=10)
        .map(|id| make_own(id, split_ty, Kind::Air, EntityCategory::Aircraft, (10, 10), 240))
        .collect();
    let jet_refs: Vec<&Own> = jets.iter().collect();

    // Heavy remembered AA ring (6 SAM turrets around target zone (40, 40)).
    let mut memory = Memory::default();
    for i in 0..6u64 {
        memory.objects.insert(
            500 + i,
            Remembered {
                owner: enemy,
                type_id: aa_ty,
                cell: (39 + (i as u16 % 3), 39 + (i as u16 / 3)),
                hp: 700,
                seen: 300,
                building: true,
                lost: false,
                cargo: Vec::new(),
            },
        );
    }

    // Subcase A: 1 weak infantry target (HP = 100) right inside heavy AA cover.
    // Must STILL launch (no AA paralysis!), AND must allocate ONLY 1 plane (zero 10-plane overkill!).
    let lone_weak = make_seen(100, enemy, inf_ty, Kind::Infantry, (40, 40), 100);
    let view_weak = base_view(us, enemy, jets.clone(), vec![lone_weak]);
    let mut orders_weak = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &view_weak,
        &memory,
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders_weak,
        &jet_refs,
        &[],
        &mut Vec::new(),
    );
    let weak_attacks: Vec<(u64, u64)> = orders_weak
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack {
                attacker_id,
                target_id,
            } => Some((attacker_id, target_id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        weak_attacks.len(),
        1,
        "10-plane wing must launch under heavy AA without dumping >1 plane on a 100-HP target: {weak_attacks:?}"
    );
    assert_eq!(weak_attacks[0].1, 100);

    // Subcase B: 5 separate enemy tanks (HP = 500 each -> 115% = 575, 2 jets per tank!) under heavy AA.
    // The 10-plane wing must split across all 5 targets simultaneously in one coordinated wave!
    let five_tanks: Vec<Seen> = (0..5u64)
        .map(|i| {
            make_seen(
                200 + i,
                enemy,
                tank_ty,
                Kind::Vehicle,
                (38 + (i as u16) * 2, 40),
                500,
            )
        })
        .collect();
    let view_multi = base_view(us, enemy, jets.clone(), five_tanks);
    let mut orders_multi = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &view_multi,
        &memory,
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders_multi,
        &jet_refs,
        &[],
        &mut Vec::new(),
    );
    let mut per_target: std::collections::BTreeMap<u64, usize> =
        std::collections::BTreeMap::new();
    for env in orders_multi.groups.iter().flatten() {
        if let Command::Attack { target_id, .. } = env.payload {
            *per_target.entry(target_id).or_default() += 1;
        }
    }
    assert_eq!(
        per_target.len(),
        5,
        "10 jets must split precision bomb loads across all 5 tanks simultaneously: {per_target:?}"
    );
    assert!(
        per_target.values().all(|&cnt| cnt == 2),
        "each 500-HP tank must receive exactly 2 cluster jets: {per_target:?}"
    );
}

#[test]
fn debuff_support_jets_never_solo_never_hit_buildings_and_escort_mobile_clusters() {
    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(29);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");

    let debuff_ty = sim.interner().get("DEBUFF_JET").unwrap();
    let bomber_ty = sim.interner().get("HVY_BOMBER").unwrap();
    let tank_ty = sim.interner().get("ENEMY_TANK").unwrap();
    let cy_ty = sim.interner().get("CORE_CY").unwrap();

    let d1 = make_own(1, debuff_ty, Kind::Air, EntityCategory::Aircraft, (10, 10), 280);
    let d2 = make_own(2, debuff_ty, Kind::Air, EntityCategory::Aircraft, (10, 11), 280);
    let b1 = make_own(3, bomber_ty, Kind::Air, EntityCategory::Aircraft, (11, 10), 420);
    let b2 = make_own(4, bomber_ty, Kind::Air, EntityCategory::Aircraft, (11, 11), 420);

    let tank_cluster = vec![
        make_seen(301, enemy, tank_ty, Kind::Vehicle, (35, 35), 500),
        make_seen(302, enemy, tank_ty, Kind::Vehicle, (36, 35), 500),
    ];
    let enemy_cy = make_seen(401, enemy, cy_ty, Kind::Building, (38, 36), 2500);

    // 1. Solo support jets (no lethal strike launching, Mode::Gather): NEVER launch solo!
    let view_solo = base_view(us, enemy, vec![d1.clone(), d2.clone()], tank_cluster.clone());
    let mut orders_solo = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &view_solo,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders_solo,
        &[&d1, &d2],
        &[],
        &mut Vec::new(),
    );
    assert!(
        orders_solo.groups.is_empty(),
        "Debuff support jets must never launch a solo suicide sortie"
    );

    // 2. Lethal bombers launching, ONLY buildings visible: bombers attack building, support jets stay home!
    let view_bldg_only = base_view(
        us,
        enemy,
        vec![d1.clone(), d2.clone(), b1.clone(), b2.clone()],
        vec![enemy_cy.clone()],
    );
    let mut orders_bldg = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &view_bldg_only,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders_bldg,
        &[&d1, &d2, &b1, &b2],
        &[],
        &mut Vec::new(),
    );
    let bldg_attackers: Vec<u64> = orders_bldg
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack { attacker_id, .. } => Some(attacker_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        bldg_attackers,
        vec![3, 4],
        "Debuff jets must never attack 0%-verses buildings even when bombers launch"
    );

    // 3. Lethal bombers (>= 2) launching AND mobile tank cluster visible: bombers hit CY while
    //    support escort jet blankets the mobile tank cluster!
    let mut mixed_seen = tank_cluster;
    mixed_seen.push(enemy_cy);
    let view_escort = base_view(
        us,
        enemy,
        vec![d1.clone(), d2.clone(), b1.clone(), b2.clone()],
        mixed_seen,
    );
    let mut orders_escort = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &view_escort,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders_escort,
        &[&d1, &d2, &b1, &b2],
        &[],
        &mut Vec::new(),
    );
    let escort_attacks: Vec<(u64, u64)> = orders_escort
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack {
                attacker_id,
                target_id,
            } => Some((attacker_id, target_id)),
            _ => None,
        })
        .collect();
    assert!(
        escort_attacks
            .iter()
            .any(|&(aid, tid)| (aid == 1 || aid == 2) && (tid == 301 || tid == 302)),
        "Debuff support jet must escort >=2 lethal strike planes onto enemy mobile tank cluster: {escort_attacks:?}"
    );
    assert!(
        !escort_attacks
            .iter()
            .any(|&(aid, tid)| (aid == 1 || aid == 2) && tid == 401),
        "Debuff support jet must never target the building: {escort_attacks:?}"
    );
}

#[test]
fn heavy_core_bombers_prioritize_core_structures_and_capital_units_over_infantry_fodder() {
    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(37);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");

    let bomber_ty = sim.interner().get("HVY_BOMBER").unwrap();
    let inf_ty = sim.interner().get("WEAK_INF").unwrap();
    let tech_ty = sim.interner().get("CORE_TECH").unwrap();
    let cap_ty = sim.interner().get("CAPITAL_TANK").unwrap();

    let b1 = make_own(1, bomber_ty, Kind::Air, EntityCategory::Aircraft, (10, 10), 420);
    let b2 = make_own(2, bomber_ty, Kind::Air, EntityCategory::Aircraft, (10, 11), 420);

    // Close cheap infantry fodder at (18, 18) vs core tech lab at (30, 30).
    let fodder = make_seen(11, enemy, inf_ty, Kind::Infantry, (18, 18), 100);
    let core_tech = make_seen(22, enemy, tech_ty, Kind::Building, (30, 30), 1200);
    let view_core = base_view(
        us,
        enemy,
        vec![b1.clone(), b2.clone()],
        vec![fodder.clone(), core_tech],
    );
    let mut orders_core = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &view_core,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders_core,
        &[&b1, &b2],
        &[],
        &mut Vec::new(),
    );
    let targets: Vec<u64> = orders_core
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack { target_id, .. } => Some(target_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        targets,
        vec![22, 22],
        "Heavy core bombers must focus core TechLab over nearby infantry fodder: {targets:?}"
    );

    // Close infantry fodder vs heavy capital vehicle (Cost=2000 >= 1600).
    let capital = make_seen(33, enemy, cap_ty, Kind::Vehicle, (28, 28), 1200);
    let view_cap = base_view(us, enemy, vec![b1.clone(), b2.clone()], vec![fodder, capital]);
    let mut orders_cap = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &view_cap,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders_cap,
        &[&b1, &b2],
        &[],
        &mut Vec::new(),
    );
    let cap_targets: Vec<u64> = orders_cap
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack { target_id, .. } => Some(target_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        cap_targets,
        vec![33, 33],
        "Heavy core bombers must focus heavy capital unit over nearby infantry fodder"
    );
}

#[test]
fn sead_vanguard_prioritizes_enemy_aa_and_hover_retreats_below_35_pct_until_60_pct() {
    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(41);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");

    let gunship_ty = sim.interner().get("HOVER_GUNSHIP").unwrap();
    let cryo_ty = sim.interner().get("CRYO_COPTER").unwrap();
    let depot_ty = sim.interner().get("NADEPT").unwrap();
    let tank_ty = sim.interner().get("ENEMY_TANK").unwrap();
    let aa_truck_ty = sim.interner().get("AA_TRUCK").unwrap();

    // Own Service Depot at (8, 8) for hurt vehicle hover retreat.
    let depot = make_own(99, depot_ty, Kind::Building, EntityCategory::Structure, (8, 8), 800);
    let healthy_gunship =
        make_own(1, gunship_ty, Kind::Air, EntityCategory::Unit, (20, 20), 400);
    let healthy_cryo = make_own(2, cryo_ty, Kind::Air, EntityCategory::Unit, (19, 20), 450);

    // Closer non-AA tank at (24, 20) vs mobile AA vehicle along attack vector at (27, 27).
    let non_aa_tank = make_seen(501, enemy, tank_ty, Kind::Vehicle, (24, 20), 500);
    let mobile_aa = make_seen(502, enemy, aa_truck_ty, Kind::Vehicle, (27, 27), 280);

    let view_sead = base_view(
        us,
        enemy,
        vec![depot.clone(), healthy_gunship, healthy_cryo],
        vec![non_aa_tank.clone(), mobile_aa.clone()],
    );
    let mut fliers: Vec<&Own> = view_sead
        .own
        .iter()
        .filter(|u| u.kind == Kind::Air)
        .collect();
    let mut state = ArmyState::default();
    let mut orders = Orders::new(us, 300, 300);
    manage_hover_air_ops(
        &sim,
        &rules,
        &view_sead,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut state,
        &mut orders,
        &mut fliers,
        0,
        2,
        Some((45, 45)),
        &mut Vec::new(),
    );
    let sead_attacks: Vec<(u64, u64)> = orders
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack {
                attacker_id,
                target_id,
            } => Some((attacker_id, target_id)),
            _ => None,
        })
        .collect();
    assert!(
        sead_attacks.contains(&(1, 502)) && sead_attacks.contains(&(2, 502)),
        "SEAD gunship and escorting cryo hovercraft must prioritize enemy hits_air() AA target 502: {sead_attacks:?}"
    );

    // Drop gunship HP to 120/400 (30% < 35%): must immediately disengage and Move to Service Depot (8, 8)!
    let mut hurt_gunship =
        make_own(1, gunship_ty, Kind::Air, EntityCategory::Unit, (25, 25), 120);
    hurt_gunship.mission = Some(MissionType::Attack);
    let view_hurt = base_view(
        us,
        enemy,
        vec![depot.clone(), hurt_gunship],
        vec![non_aa_tank.clone(), mobile_aa.clone()],
    );
    let mut fliers_hurt: Vec<&Own> = view_hurt
        .own
        .iter()
        .filter(|u| u.kind == Kind::Air)
        .collect();
    let mut orders_hurt = Orders::new(us, 330, 330);
    manage_hover_air_ops(
        &sim,
        &rules,
        &view_hurt,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut state,
        &mut orders_hurt,
        &mut fliers_hurt,
        0,
        2,
        Some((45, 45)),
        &mut Vec::new(),
    );
    assert!(
        fliers_hurt.is_empty(),
        "retreating <35% HP gunship must be removed from combat fliers"
    );
    assert_eq!(state.orders.get(&1).map(|o| o.kind), Some(HOVER_RETREAT));
    assert!(
        orders_hurt.groups.iter().flatten().any(|env| matches!(
            env.payload,
            Command::Move {
                entity_id: 1,
                target_rx: 8,
                target_ry: 8
            }
        )),
        "hurt vehicle hover gunship must retreat directly to friendly Service Depot (8, 8)"
    );

    // At 200/400 (50% <= 60%): hysteresis keeps it in preservation retreat!
    let half_healed = make_own(1, gunship_ty, Kind::Air, EntityCategory::Unit, (8, 8), 200);
    let view_half = base_view(
        us,
        enemy,
        vec![depot.clone(), half_healed],
        vec![mobile_aa.clone()],
    );
    let mut fliers_half: Vec<&Own> = view_half
        .own
        .iter()
        .filter(|u| u.kind == Kind::Air)
        .collect();
    let mut orders_half = Orders::new(us, 360, 360);
    manage_hover_air_ops(
        &sim,
        &rules,
        &view_half,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut state,
        &mut orders_half,
        &mut fliers_half,
        0,
        2,
        Some((45, 45)),
        &mut Vec::new(),
    );
    assert!(
        fliers_half.is_empty(),
        "50% HP gunship must stay out of combat until repaired above 60% HP"
    );
    assert_eq!(state.orders.get(&1).map(|o| o.kind), Some(HOVER_RETREAT));

    // At 260/400 (65% > 60%): clears HOVER_RETREAT and rejoins SEAD combat!
    let repaired = make_own(1, gunship_ty, Kind::Air, EntityCategory::Unit, (8, 8), 260);
    let view_repaired = base_view(us, enemy, vec![depot, repaired], vec![mobile_aa]);
    let mut fliers_repaired: Vec<&Own> = view_repaired
        .own
        .iter()
        .filter(|u| u.kind == Kind::Air)
        .collect();
    let mut orders_repaired = Orders::new(us, 390, 390);
    manage_hover_air_ops(
        &sim,
        &rules,
        &view_repaired,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut state,
        &mut orders_repaired,
        &mut fliers_repaired,
        0,
        2,
        Some((45, 45)),
        &mut Vec::new(),
    );
    assert_ne!(state.orders.get(&1).map(|o| o.kind), Some(HOVER_RETREAT));
    assert!(
        orders_repaired.groups.iter().flatten().any(|env| matches!(
            env.payload,
            Command::Attack {
                attacker_id: 1,
                target_id: 502
            }
        )),
        "gunship healed above 60% HP must resume SEAD attacks"
    );
}

#[test]
fn offensive_chrono_gate_keeps_iron_curtain_and_frontline_anchor_picks_forward_tower() {
    let sw_ini = "\
[Countries]
0=Americans
1=Russians
[Americans]
Side=GDI
[Russians]
Side=Nod
[SuperWeaponTypes]
0=IronCurtainSpecial
1=ChronoSphereSpecial
2=ChronoWarpSpecial
[IronCurtainSpecial]
Type=IronCurtain
RechargeTime=1
[ChronoSphereSpecial]
Type=ChronoSphere
RechargeTime=1
[ChronoWarpSpecial]
Type=ChronoWarp
RechargeTime=1
AuxBuilding=GACSPH
[Warheads]
0=AP
[AP]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Projectiles]
0=AG
[AG]
AG=yes
[WeaponTypes]
0=GUN
[GUN]
Damage=100
ROF=30
Range=6
Projectile=AG
Warhead=AP
[VehicleTypes]
0=MTNK
[MTNK]
Strength=400
Cost=900
Armor=heavy
Speed=6
Primary=GUN
[BuildingTypes]
0=GACSPH
1=GAIRON
2=FRONT_TOWER
3=CORE_CY
[GACSPH]
Strength=1000
Cost=2500
SuperWeapon=ChronoSphereSpecial
[GAIRON]
Strength=1000
Cost=2500
SuperWeapon=IronCurtainSpecial
[FRONT_TOWER]
Strength=900
Cost=1200
IsBaseDefense=yes
Primary=GUN
[CORE_CY]
Strength=2500
Cost=3000
ConstructionYard=yes
";
    let rules = RuleSet::from_ini(&IniFile::from_str(sw_ini)).expect("sw rules");
    let mut sim = Simulation::with_seed(53);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(us, 0, Some(us), false, 10_000, 10),
    );
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(enemy, 1, Some(enemy), false, 10_000, 10),
    );

    let ic_id = sim.interner().get("IronCurtainSpecial").unwrap();
    let cs_id = sim.interner().get("ChronoSphereSpecial").unwrap();
    let cw_id = sim.interner().get("ChronoWarpSpecial").unwrap();
    for sw_id in [ic_id, cs_id, cw_id] {
        let mut inst = crate::sim::superweapon::SuperWeaponInstance::new(sw_id, us, 0);
        inst.set_is_active_for_test(true);
        inst.set_is_ready_for_test(true);
        crate::sim::commander_bridge::fixtures::insert_super_weapon(&mut sim, us, sw_id, inst);
    }

    let tank_ty = sim.interner().get("MTNK").unwrap();
    let tower_ty = sim.interner().get("FRONT_TOWER").unwrap();
    let cy_ty = sim.interner().get("CORE_CY").unwrap();

    // 1. Frontline defense anchor picks the live owned FRONT_TOWER closest to enemy objective (55, 55).
    let rear_tower = make_own(10, tower_ty, Kind::Defense, EntityCategory::Structure, (16, 16), 900);
    let mid_tower = make_own(11, tower_ty, Kind::Defense, EntityCategory::Structure, (28, 28), 900);
    let forward_tower =
        make_own(12, tower_ty, Kind::Defense, EntityCategory::Structure, (42, 42), 900);
    let t1 = make_own(1, tank_ty, Kind::Vehicle, EntityCategory::Unit, (20, 20), 400);
    let t2 = make_own(2, tank_ty, Kind::Vehicle, EntityCategory::Unit, (20, 21), 400);
    let t3 = make_own(3, tank_ty, Kind::Vehicle, EntityCategory::Unit, (21, 20), 400);
    let enemy_tank = make_seen(200, enemy, tank_ty, Kind::Vehicle, (25, 20), 400);
    let enemy_cy_id = 300u64;

    let view = base_view(
        us,
        enemy,
        vec![
            rear_tower,
            mid_tower,
            forward_tower,
            t1.clone(),
            t2.clone(),
            t3.clone(),
        ],
        vec![enemy_tank],
    );
    let anchor =
        frontline_defense_anchor_for_types(&sim, &view, &["FRONT_TOWER"], Some((55, 55)))
            .expect("must find forward-most FRONT_TOWER");
    assert!(
        anchor.0 >= 42 && anchor.1 >= 42,
        "frontline anchor must escort forward of the forward-most tower (42, 42), got {anchor:?}"
    );

    // 2. When `disable_default_offensive_chrono == true`, `try_iron_curtain` fires on engaged armor
    //    while `try_chronosphere` is skipped completely!
    let mut memory = Memory::default();
    memory.objects.insert(
        enemy_cy_id,
        Remembered {
            owner: enemy,
            type_id: cy_ty,
            cell: (55, 55),
            hp: 2500,
            seen: 300,
            building: true,
            lost: false,
            cargo: Vec::new(),
        },
    );
    let mut state = ArmyState {
        mode: Mode::Advance,
        wave: vec![1, 2, 3],
        target_cell: (25, 20),
        ..ArmyState::default()
    };
    let mut orders = Orders::new(us, 300, 300);
    let main_refs = [&t1, &t2, &t3];
    let enemy_buildings = [(enemy_cy_id, (55, 55), cy_ty)];
    let warped = manage_superweapons_inner(
        &sim,
        &rules,
        &view,
        &memory,
        &profiles,
        &BrainTuning {
            multi_tactics: true,
            ..BrainTuning::default()
        },
        &mut state,
        &mut orders,
        &main_refs,
        &enemy_buildings,
        true,
        &mut Vec::new(),
    );
    assert!(warped.is_empty(), "disable_default_offensive_chrono must skip Chronosphere drops");
    let launched_sws: Vec<InternedId> = orders
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::LaunchSuperWeapon { sw_type_id, .. } => Some(sw_type_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        launched_sws,
        vec![ic_id],
        "Iron Curtain must remain active while offensive Chronosphere is gated off"
    );

    // 3. Staged Chrono ambush units (`in_team == true` from `sim.is_chrono_staged_unit`) are
    //    excluded from `View::army()` so `vera_commander` never pulls them out of their 3x3 box!
    let mut staged_tank = t1.clone();
    staged_tank.in_team = true;
    let view_staged = base_view(us, enemy, vec![staged_tank, t2], Vec::new());
    let army_ids: Vec<u64> = view_staged.army().map(|u| u.id).collect();
    assert_eq!(
        army_ids,
        vec![2],
        "Chrono-staged unit must be excluded from commander army groups"
    );
}

#[test]
fn special_micro_aircraft_excluded_from_commander_view_strike_and_hover_ops() {
    use crate::sim::ai_doctrine::{
        AiDoctrinePreset, AiMultiGunshipSpawn, AiPresetExt, AiRoleWeights, AiTacticalStyle,
        AiTechTempo,
    };
    use crate::sim::cheats::DebugSessionContext;
    use crate::sim::vera_commander::army::strikes::set_test_commander_preset_for_house;

    static HUB_ANCHORS: [&str; 1] = ["CORE_TECH"];
    static MULTI_GUNSHIPS: [AiMultiGunshipSpawn; 1] = [AiMultiGunshipSpawn {
        anchor_buildings: &HUB_ANCHORS,
        gunship_type: "HOVER_GUNSHIP",
        wave_count: 4,
        max_alive: 8,
        min_sector_spacing_cells: 14,
        interval_frames: 900,
    }];
    static SEIZER_UNITS: [&str; 1] = ["SPLIT_JET"];
    static SPECIAL_EXT: AiPresetExt = AiPresetExt {
        multi_gunship_spawns: &MULTI_GUNSHIPS,
        seizer_hit_and_run_units: &SEIZER_UNITS,
        ..AiPresetExt::EMPTY
    };
    static SPECIAL_PRESET: AiDoctrinePreset = AiDoctrinePreset {
        id: "test_commander_special_micro_air",
        name_zh: "指挥官特战航空排除测试",
        side_index: 0,
        country_hint: "Americans",
        style: AiTacticalStyle::MassAirAndFlyingArmor,
        tempo: AiTechTempo::T3HighTech,
        preferred_units: &[],
        weights: AiRoleWeights::new(20, 30, 80, 70, 20, 20, 40, 50),
        attack_threshold: 6,
        ext: &SPECIAL_EXT,
    };

    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(101);
    crate::sim::arena_fixture::flat_ground(&mut sim, &rules);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);

    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(us, 0, Some(us), false, 10_000, 10),
    );
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(enemy, 1, Some(enemy), false, 10_000, 10),
    );
    let _preset_guard = set_test_commander_preset_for_house(us, &SPECIAL_PRESET);

    // 1. Live `View::read` marks both `seizer_hit_and_run_units` (`SPLIT_JET`) and
    //    `multi_gunship_spawns` (`HOVER_GUNSHIP`) as `in_team == true`, excluding them from
    //    `view.army()` while keeping normal `STRIKE_JET`, `HVY_BOMBER`, and `AIR_TROOPER` in `view.army()`.
    let live_seize = sim
        .spawn_object("SPLIT_JET", "Americans", 10, 10, 0, &rules)
        .unwrap();
    let live_std_jet = sim
        .spawn_object("STRIKE_JET", "Americans", 10, 11, 0, &rules)
        .unwrap();
    let live_orbit_gunship = sim
        .spawn_object("HOVER_GUNSHIP", "Americans", 12, 10, 0, &rules)
        .unwrap();
    let live_std_hover = sim
        .spawn_object("AIR_TROOPER", "Americans", 12, 11, 0, &rules)
        .unwrap();

    let profiles = Profiles::new(sim.interner(), &rules);
    let read_view = View::read(&sim, &rules, &profiles, us, false, true).expect("view");
    let army_ids: Vec<u64> = read_view.army().map(|u| u.id).collect();
    assert!(
        !army_ids.contains(&live_seize) && !army_ids.contains(&live_orbit_gunship),
        "View::army() must exclude special micro aircraft (`seizer_hit_and_run_units` & `multi_gunship_spawns`), got {army_ids:?}"
    );
    assert!(
        army_ids.contains(&live_std_jet) && army_ids.contains(&live_std_hover),
        "View::army() must retain normal strike aircraft and non-special hover units, got {army_ids:?}"
    );

    // 2. Direct `strike_air` defense-in-depth: even if passed in `strike`, `SPLIT_JET` receives
    //    zero orders while normal `STRIKE_JET` launches normally.
    let seize_ty = sim.interner().get("SPLIT_JET").unwrap();
    let fighter_ty = sim.interner().get("STRIKE_JET").unwrap();
    let gunship_ty = sim.interner().get("HOVER_GUNSHIP").unwrap();
    let std_hover_ty = sim.interner().get("AIR_TROOPER").unwrap();
    let tank_ty = sim.interner().get("ENEMY_TANK").unwrap();
    let aa_ty = sim.interner().get("AA_TRUCK").unwrap();

    let own_seize = make_own(1, seize_ty, Kind::Air, EntityCategory::Aircraft, (10, 10), 240);
    let own_fighter = make_own(2, fighter_ty, Kind::Air, EntityCategory::Aircraft, (10, 11), 230);
    let enemy_tank = make_seen(201, enemy, tank_ty, Kind::Vehicle, (24, 24), 400);
    let enemy_aa = make_seen(202, enemy, aa_ty, Kind::Vehicle, (20, 20), 280);

    let view_strike = base_view(
        us,
        enemy,
        vec![own_seize.clone(), own_fighter.clone()],
        vec![enemy_tank, enemy_aa.clone()],
    );
    let mut orders_strike = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &view_strike,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders_strike,
        &[&own_seize, &own_fighter],
        &[],
        &mut Vec::new(),
    );
    let strike_attackers: Vec<u64> = orders_strike
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack { attacker_id, .. } => Some(attacker_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        strike_attackers,
        vec![2],
        "strike_air must never commandeer special hit-and-run aircraft (id 1)"
    );

    // 3. Direct `manage_hover_air_ops` defense-in-depth: even at <35% HP, special multi-gunship
    //    `HOVER_GUNSHIP` receives zero retreat/SEAD orders while normal `AIR_TROOPER` still acts.
    let hurt_special_gunship =
        make_own(11, gunship_ty, Kind::Air, EntityCategory::Unit, (15, 15), 80);
    let normal_hover =
        make_own(12, std_hover_ty, Kind::Air, EntityCategory::Infantry, (16, 15), 150);
    let view_hover = base_view(
        us,
        enemy,
        vec![hurt_special_gunship.clone(), normal_hover.clone()],
        vec![enemy_aa],
    );
    let mut fliers = vec![&hurt_special_gunship, &normal_hover];
    let mut orders_hover = Orders::new(us, 300, 300);
    let mut hover_state = ArmyState {
        mode: Mode::Advance,
        ..ArmyState::default()
    };
    manage_hover_air_ops(
        &sim,
        &rules,
        &view_hover,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut hover_state,
        &mut orders_hover,
        &mut fliers,
        0,
        0,
        Some((28, 28)),
        &mut Vec::new(),
    );
    assert!(
        !hover_state.orders.contains_key(&11) && !orders_hover.held(11),
        "manage_hover_air_ops must leave special multi-sector gunships 100% uncontested"
    );
    assert!(
        orders_hover.groups.iter().flatten().any(|env| matches!(
            env.payload,
            Command::Attack {
                attacker_id: 12,
                target_id: 202
            }
        )),
        "normal non-special hover/jumpjet SEAD units must continue targeting enemy AA"
    );
}

#[test]
fn off_map_enemy_building_filtered_from_view_and_strike_air() {
    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(77);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(us, 0, Some(us), false, 10_000, 10),
    );
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(enemy, 1, Some(enemy), false, 10_000, 10),
    );
    // Diamond playfield: Size 32x32, LocalSize [2, 2, 28, 28].
    // Center cell (30, 30) is well inside; cell (58, 58) is strictly outside playfield bounds.
    let bounds = crate::sim::cell_rect::PlayfieldBounds::from_raw_local_size(32, 32, [2, 2, 28, 28]);
    sim.set_playfield_bounds_for_test(Some(bounds));
    assert!(crate::sim::cell_rect::cell_is_in_playfield_height_aware(
        (30, 30),
        Some(bounds),
        sim.resolved_terrain()
    ));
    assert!(!crate::sim::cell_rect::cell_is_in_playfield_height_aware(
        (58, 58),
        Some(bounds),
        sim.resolved_terrain()
    ));

    let own_cy = sim
        .spawn_object("CORE_CY", "Americans", 26, 26, 0, &rules)
        .expect("spawn own CY");
    // Place an own spotter right next to the off-map enemy building as well, proving
    // PlayfieldBounds filters it even when directly within sight range.
    let _off_spotter = sim
        .spawn_object("CORE_CY", "Americans", 56, 56, 0, &rules)
        .expect("spawn spotter near off-map");
    let in_enemy_cy = sim
        .spawn_object("CORE_CY", "Russians", 30, 30, 0, &rules)
        .expect("spawn in-bounds enemy CY");
    let off_enemy_cy = sim
        .spawn_object("CORE_CY", "Russians", 58, 58, 0, &rules)
        .expect("spawn off-map enemy CY");
    assert!(own_cy != 0 && in_enemy_cy != 0 && off_enemy_cy != 0);

    // 1. View::read_with_memory must exclude off-map non-allied structures outside PlayfieldBounds.
    let view = View::read_with_memory(&sim, &rules, &profiles, us, false, false, None)
        .expect("commander view");
    assert!(
        view.seen.iter().any(|s| s.id == in_enemy_cy),
        "in-playfield enemy building must be visible in commander view"
    );
    assert!(
        !view.seen.iter().any(|s| s.id == off_enemy_cy),
        "off-map enemy building outside LocalSize must be filtered from commander view"
    );

    // 2. strike_air defense-in-depth: even if an off-map Seen is injected directly,
    //    target_has_fire_slot rejects it and attacks only the in-playfield building.
    let fighter_ty = sim.interner().get("STRIKE_JET").unwrap();
    let cy_ty = sim.interner().get("CORE_CY").unwrap();
    let jet = make_own(1, fighter_ty, Kind::Air, EntityCategory::Aircraft, (26, 26), 230);
    let off_seen = make_seen(off_enemy_cy, enemy, cy_ty, Kind::Building, (58, 58), 2500);
    let in_seen = make_seen(in_enemy_cy, enemy, cy_ty, Kind::Building, (30, 30), 2500);
    let synth_view = base_view(us, enemy, vec![jet.clone()], vec![off_seen, in_seen]);
    let mut orders = Orders::new(us, 300, 300);
    strike_air(
        &sim,
        &rules,
        &synth_view,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut orders,
        &[&jet],
        &[],
        &mut Vec::new(),
    );
    let targets: Vec<u64> = orders
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack { target_id, .. } => Some(target_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        targets,
        vec![in_enemy_cy],
        "strike_air must reject off-map/unshootable target and strike only the in-playfield building"
    );

    // 3. Airborne full-ammo aircraft returning (`MissionType::Enter` after its previous target
    //    died mid-flight) must immediately retarget in mid-air instead of U-turning to base,
    //    whereas an empty-ammo returning aircraft must NOT be pulled off its landing run.
    let mut full_rtb = make_own(2, fighter_ty, Kind::Air, EntityCategory::Aircraft, (24, 24), 230);
    full_rtb.airborne = true;
    full_rtb.ammo_full = true;
    full_rtb.mission = Some(MissionType::Enter);
    let mut empty_rtb = make_own(3, fighter_ty, Kind::Air, EntityCategory::Aircraft, (24, 25), 230);
    empty_rtb.airborne = true;
    empty_rtb.ammo_full = false;
    empty_rtb.mission = Some(MissionType::Enter);
    let in_seen2 = make_seen(in_enemy_cy, enemy, cy_ty, Kind::Building, (30, 30), 2500);
    let rtb_view = base_view(us, enemy, vec![full_rtb.clone(), empty_rtb.clone()], vec![in_seen2]);
    let mut rtb_orders = Orders::new(us, 330, 330);
    strike_air(
        &sim,
        &rules,
        &rtb_view,
        &Memory::default(),
        &profiles,
        &BrainTuning::default(),
        &mut ArmyState::default(),
        &mut rtb_orders,
        &[&full_rtb, &empty_rtb],
        &[],
        &mut Vec::new(),
    );
    let redirected: Vec<(u64, u64)> = rtb_orders
        .groups
        .iter()
        .flatten()
        .filter_map(|env| match env.payload {
            Command::Attack {
                attacker_id,
                target_id,
            } => Some((attacker_id, target_id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        redirected,
        vec![(2, in_enemy_cy)],
        "full-ammo airborne Enter jet must redirect in mid-air while empty-ammo Enter jet lands to reload"
    );
}

#[test]
fn dynamic_ai_on_campaign_map_derives_starts_from_real_in_playfield_enemy_bases() {
    use crate::sim::cheats::DebugSessionContext;

    let rules = synthetic_air_rules();
    // Simulate the real desktop campaign loader (`FreshScenarioPrefix::Campaign`), which
    // populates `mp_start_waypoints` from raw `[Waypoints] 0..7` (often sitting right inside
    // the player's own base or bottom edge) while `game_mode == ScenarioGameMode::Campaign`.
    let mut bogus_mp_starts = std::collections::BTreeMap::new();
    bogus_mp_starts.insert(0, (44, 46));
    bogus_mp_starts.insert(1, (45, 48));
    let mut sim = Simulation::synthetic(
        99,
        &crate::sim::scenario_session::ScenarioDescriptor {
            mp_start_waypoints: bogus_mp_starts,
            ..Default::default()
        },
    );
    assert_eq!(
        sim.session().game_mode(),
        crate::sim::scenario_session::ScenarioGameMode::Campaign
    );
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    sim.set_debug_session_context(DebugSessionContext::Offline);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(us, 0, Some(us), false, 10_000, 10),
    );
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(enemy, 1, Some(enemy), false, 10_000, 10),
    );
    sim.register_helper_ai_house_for_test(us);

    let bounds = crate::sim::cell_rect::PlayfieldBounds::from_raw_local_size(40, 40, [2, 2, 36, 36]);
    sim.set_playfield_bounds_for_test(Some(bounds));

    // Own base at (44, 44); real enemy base at (28, 28); hidden off-map enemy at (76, 76).
    sim.spawn_object("CORE_CY", "Americans", 44, 44, 0, &rules)
        .expect("spawn own CY");
    sim.spawn_object("CORE_CY", "Russians", 28, 28, 0, &rules)
        .expect("spawn real enemy CY");
    sim.spawn_object("CORE_CY", "Russians", 76, 76, 0, &rules)
        .expect("spawn off-map enemy CY");

    // Campaign mode must ignore bogus `mp_start_waypoints` (44,46)/(45,48) and derive
    // starts[0]=own (44,44) and starts[1]=real in-playfield enemy base (28,28), ignoring off-map (76,76)!
    let view = View::read_with_memory(&sim, &rules, &profiles, us, false, false, None)
        .expect("commander view");
    assert_eq!(
        view.starts,
        vec![(44, 44), (28, 28)],
        "dynamic AI on campaign map must ignore bogus mp_start_waypoints and target real in-playfield enemy base"
    );
}

#[test]
fn advance_retains_wave_when_all_fliers_temporarily_held_by_sead_vanguard() {
    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(88);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");

    let gunship_ty = sim.interner().get("HOVER_GUNSHIP").unwrap();
    let aa_ty = sim.interner().get("AA_TRUCK").unwrap();
    let cy_ty = sim.interner().get("CORE_CY").unwrap();

    // 4 hover gunships already assigned to an active Advance wave.
    let mut fliers_own: Vec<Own> = Vec::new();
    for id in 1u64..=4 {
        fliers_own.push(make_own(
            id,
            gunship_ty,
            Kind::Air,
            EntityCategory::Unit,
            (20 + id as u16, 20),
            400,
        ));
    }
    let enemy_aa = make_seen(501, enemy, aa_ty, Kind::Vehicle, (26, 24), 280);
    let enemy_cy = make_seen(502, enemy, cy_ty, Kind::Building, (32, 32), 2500);

    let mut view = base_view(us, enemy, fliers_own, vec![enemy_aa, enemy_cy]);
    let mut memory = Memory::default();
    memory.objects.insert(
        502,
        Remembered {
            owner: enemy,
            type_id: cy_ty,
            cell: (32, 32),
            hp: 2500,
            seen: 300,
            building: true,
            lost: false,
            cargo: Vec::new(),
        },
    );
    let mut state = ArmyState {
        mode: Mode::Advance,
        wave: vec![1, 2, 3, 4],
        target: Some(502),
        target_cell: (32, 32),
        rally: (16, 16),
        ..ArmyState::default()
    };
    let mut orders = Orders::new(us, 300, 300);
    let mut dice = crate::sim::vera_commander::Dice::new(7);
    let mut log = Vec::new();

    // Think 1: manage_hover_air_ops borrows all 4 gunships for SEAD against AA 501.
    // advance() sees empty `group`, but all 4 are alive & held -> MUST stay in Advance and retain wave!
    crate::sim::vera_commander::army::think(
        &sim,
        &rules,
        &view,
        &memory,
        &profiles,
        &BrainTuning::default(),
        &mut state,
        &mut orders,
        &[],
        &mut dice,
        &mut log,
    );
    assert_eq!(
        state.mode,
        Mode::Advance,
        "borrowing all wave fliers for SEAD must not collapse Advance -> Gather (log: {log:?})"
    );
    assert_eq!(
        state.wave,
        vec![1, 2, 3, 4],
        "held alive wave fliers must remain on state.wave"
    );
    assert!(
        !log.iter().any(|entry| entry.contains("attack spent")),
        "must not emit false 'attack spent' when wave fliers are alive and held: {log:?}"
    );

    // Think 1b: if a held wave stalls past STALL_FRAMES without breaking anything or closing in,
    // advance() must enforce the bounded stall exit instead of deadlocking Mode::Advance forever!
    let mut stalled_state = state.clone();
    stalled_state.progress_frame = 0;
    stalled_state.progress_distance = 0;
    view.frame = 3000;
    let mut orders_stall = Orders::new(us, 3000, 3000);
    let mut log_stall = Vec::new();
    crate::sim::vera_commander::army::think(
        &sim,
        &rules,
        &view,
        &memory,
        &profiles,
        &BrainTuning::default(),
        &mut stalled_state,
        &mut orders_stall,
        &[],
        &mut dice,
        &mut log_stall,
    );
    assert_eq!(
        stalled_state.mode,
        Mode::Gather,
        "stalled held wave must exit Advance cleanly past STALL_FRAMES (log: {log_stall:?})"
    );
    assert!(
        log_stall.iter().any(|entry| entry.contains("attack stalled")),
        "stalled held wave must log 'attack stalled': {log_stall:?}"
    );

    // Think 2: once all 4 fliers are actually gone (dead), advance() must cleanly end the wave!
    let view_empty = base_view(us, enemy, Vec::new(), vec![make_seen(502, enemy, cy_ty, Kind::Building, (32, 32), 2500)]);
    let mut orders2 = Orders::new(us, 330, 330);
    let mut log2 = Vec::new();
    crate::sim::vera_commander::army::think(
        &sim,
        &rules,
        &view_empty,
        &memory,
        &profiles,
        &BrainTuning::default(),
        &mut state,
        &mut orders2,
        &[],
        &mut dice,
        &mut log2,
    );
    assert_eq!(state.mode, Mode::Gather, "dead wave must transition to Gather");
    assert!(state.wave.is_empty(), "dead wave must clear roster");
    assert!(
        log2.iter().any(|entry| entry.contains("attack spent")),
        "dead wave must emit 'attack spent': {log2:?}"
    );
}

#[test]
fn stranded_move_with_no_navcom_retries_after_cooldown() {
    let rules = synthetic_air_rules();
    let mut sim = Simulation::with_seed(91);
    sim.intern_rule_type_ids(&rules);
    sim.resolve_type_handles(&rules);
    let profiles = Profiles::new(sim.interner(), &rules);
    let us = sim.intern("Americans");
    let enemy = sim.intern("Russians");
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(us, 0, Some(us), false, 10_000, 10),
    );
    sim.houses_mut_for_test().register(
        crate::sim::house_state::HouseState::new(enemy, 1, Some(enemy), false, 10_000, 10),
    );
    let tank_id = sim
        .spawn_object("ENEMY_TANK", "Americans", 10, 10, 0, &rules)
        .expect("spawn unit");
    let tank_ty = sim.entities().get(tank_id).unwrap().type_ref();
    let unit = Own {
        id: tank_id,
        type_id: tank_ty,
        kind: Kind::Vehicle,
        cell: (10, 10),
        hp: 300,
        mission: Some(MissionType::Move),
        in_team: false,
        category: EntityCategory::Unit,
        ammo_full: true,
        airborne: false,
        on_bridge: false,
        passengers: 0,
        cargo: Vec::new(),
        docked: false,
        deployed: false,
        deploy_transitioning: false,
        disguised_as_enemy: false,
        invulnerable: false,
    };
    let view = base_view(us, enemy, vec![unit.clone()], Vec::new());
    let memory = Memory::default();
    let mut state = ArmyState::default();

    // Order 1 at frame 100 -> issues AttackMove to (40, 40).
    let avoid = crate::sim::vera_commander::army::obstacles::StructureAvoidance::new(
        &sim, &rules, &view, &memory, &profiles,
    );
    let mut o1 = Orders::new(us, 100, 100).with_structure_avoidance(avoid);
    o1.attack_move(&mut state, &[&unit], (40, 40));
    assert_eq!(o1.groups.len(), 1, "initial order must emit");

    // Order 2 at frame 130 (< 60-frame cooldown) -> still suppressed even with nav_com=None.
    let mut o2 = Orders::new(us, 130, 130).with_structure_avoidance(avoid);
    o2.attack_move(&mut state, &[&unit], (40, 40));
    assert!(o2.groups.is_empty(), "cooldown must prevent per-tick order spam");

    // Order 3 at frame 170 (>= 60-frame cooldown) while unit is away with Move + nav_com=None -> retries!
    let mut o3 = Orders::new(us, 170, 170).with_structure_avoidance(avoid);
    o3.attack_move(&mut state, &[&unit], (40, 40));
    assert_eq!(
        o3.groups.len(),
        1,
        "stranded Move with nav_com=None and target=None away from dest must retry after cooldown"
    );
}
