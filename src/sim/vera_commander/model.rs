//! How VERA AI's commander weighs objects and fights (docs/en/vera-ai.md).
//!
//! Each type gets a [`Profile`] from its rules: what it costs, its health
//! and armor, and how much damage its weapons deal each armor on the ground
//! and in the air. A [`Force`] is a set of objects; two forces weigh against
//! each other by Lanchester's square law: a side's strength is the damage it
//! deals the other per frame times the health it has, each of its objects
//! spreading its fire over the enemies it can hit by their health. A weapon
//! with splash counts for the units it hits around its target. All of it is
//! integer math on the rules' values, so every machine weighs alike.

use std::collections::BTreeMap;

use crate::rules::armor::{ArmorId, RETAIL_ARMOR_NAMES};
use crate::rules::locomotor_type::{MovementZone, SpeedType};
use crate::rules::object_type::{FactoryType, ObjectCategory, ObjectType};
use crate::rules::ruleset::RuleSet;
use crate::sim::intern::{InternedId, StringInterner};

/// The retail armor classes.
pub(crate) const ARMORS: usize = 11;

/// Generic tactical role of an airborne or aircraft unit, inferred purely from
/// rules, weapon, projectile, warhead, and locomotor attributes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum AirRole {
    #[default]
    None,
    /// Fixed-wing support escort jet whose primary weapon (after `AirburstWeapon`
    /// resolution) deals minimal direct damage (`<= 5` or `max_verses <= 0.10`),
    /// has `0%` verses against structure armors, and applies an `AttachEffect`
    /// or `EMP` status debuff.
    DebuffSupportJet,
    /// `JumpJet` or flying `SpeedType::Hover` unit whose primary weapon has
    /// `damage <= 1` with `is_laser`, `EMP`, or `AttachEffect` freeze/debuff support.
    HoverSupportSead,
    /// Lethal `JumpJet` or flying `SpeedType::Hover` gunship / aerial vanguard.
    HoverGunshipSead,
    /// Lethal fixed-wing or heavy airship bomber (`cost >= 1800` or single-sortie
    /// structure damage `>= 450`).
    HeavyCoreBomber,
    /// Standard lethal fixed-wing tactical strike fighter.
    TacticalStrikeFighter,
}

/// What an object is to the commander.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Kind {
    Infantry,
    Vehicle,
    Air,
    Naval,
    /// An armed `IsBaseDefense=` building.
    Defense,
    Building,
    Harvester,
    Mcv,
    Engineer,
    /// An unarmed carrier of passengers.
    Transport,
    /// Neither fights nor counts: spies, spawned missiles and drones, walls.
    Other,
}

impl Kind {
    /// A unit the army leads.
    pub(crate) fn fights(self) -> bool {
        matches!(
            self,
            Self::Infantry | Self::Vehicle | Self::Air | Self::Naval
        )
    }

    pub(crate) fn building(self) -> bool {
        matches!(self, Self::Defense | Self::Building)
    }
}

/// One type as the commander weighs it.
#[derive(Clone, Debug)]
pub(crate) struct Profile {
    pub kind: Kind,
    pub cost: i32,
    pub hp: i32,
    pub armor: usize,
    /// Sight, in cells.
    pub sight: i32,
    pub speed: i32,
    /// The longest reach of its weapons, in cells, and of those that hit
    /// the ground.
    pub range: i32,
    pub ground_range: i32,
    /// Damage per 1000 frames against a ground (or naval) object of each
    /// armor.
    pub vs_ground: [i32; ARMORS],
    /// The same without its mind control, which takes no building and no
    /// unit immune to it (`ImmuneToPsionics=`).
    pub vs_plain: [i32; ARMORS],
    /// Mind control cannot take it.
    pub immune_psionics: bool,
    /// Damage per 1000 frames against an aircraft of each armor.
    pub vs_air: [i32; ARMORS],
    /// For an aircraft that reloads at an airfield: the damage one full
    /// load deals a ground object of each armor.
    pub sortie: [i32; ARMORS],
    /// Its weapon latches onto a vehicle and keeps hurting it from inside
    /// (a terror drone, `Parasite=`), out of reach of the victim's friends.
    pub parasite: bool,
    /// A vehicle that runs infantry over (`Crusher=`, `OmniCrusher=`), and
    /// infantry that can be run over (`Crushable=`).
    pub crusher: bool,
    pub crushable: bool,
    /// A submarine: only what hunts submarines hits it.
    pub underwater: bool,
    /// It flies (an aircraft, `ConsideredAircraft=`, `JumpJet=`): only
    /// anti-aircraft fire hits it.
    pub flies: bool,
    /// A ship, or a building on water.
    pub naval: bool,
    /// What its weapons may fire on (`LandTargeting=`,
    /// `NavalTargeting=`): land objects, ships, submarines, and only
    /// submarines.
    pub hits_land: bool,
    pub hits_ships: bool,
    pub hits_submerged: bool,
    pub only_submerged: bool,
    /// Flies back to its airfield to reload (`AirportBound=`, ammo).
    pub airport_bound: bool,
    /// What it carries (`Passengers=`), the most one passenger may take
    /// (`SizeLimit=`) and what it takes in a transport (`Size=`).
    pub passengers: i32,
    pub size_limit: i32,
    pub size: i32,
    /// A carrier its passengers fire out of (`OpenTopped=`: a Battle
    /// Fortress), and one whose weapon its gunner picks (`Gunner=`: an IFV).
    pub open_topped: bool,
    pub gunner: bool,
    /// A building infantry occupies and fires out of (`CanBeOccupied=`,
    /// `CanOccupyFire=`: a Battle Bunker, a garrisoned house), and how many
    /// it holds (`MaxNumberOccupants=`).
    pub occupy_fire: bool,
    pub occupants_most: i32,
    /// Where it moves (`MovementZone=`).
    pub zone: MovementZone,
    /// The factory that builds it, for a building that is one.
    pub factory: Option<FactoryType>,
    /// The kind of a building: a naval yard.
    pub naval_factory: bool,
    pub capturable_tech: bool,
    /// A building that takes in ore ([`is_refinery`]).
    pub refinery: bool,
    /// A mobile/undeploying refinery (Yuri's Slave Miner, `YAREFN`).
    pub mobile_refinery: bool,
    /// What a building makes (positive) or draws (negative) of power
    /// (`Power=`), and whether it stops while its owner draws more than it
    /// makes (`Powered=`): a prism tower, a tesla coil, a psychic tower.
    pub power: i32,
    pub powered: bool,
    /// A bridge repair hut (`BridgeRepairHut=`): an engineer that enters it
    /// mends its broken bridge.
    pub bridge_hut: bool,
    /// The damage one shot deals of its weapon that hits the ground with a
    /// warhead that breaks walls (`Wall=`): a shot at a bridge's deck breaks
    /// the bridge when that damage beats a roll of up to
    /// `BridgeStrength=` (`sim::bridge_state::damage_dispatch`). 0: none.
    pub bridge_blow: i32,
    /// Infantry that deploys to fire another weapon (`Deployer=`,
    /// `DeployFire=`): a GI, a Guardian GI. A Desolator's radiation and a
    /// psychic wave hurt the house's own infantry too; those deploy as the
    /// original AI has them deploy.
    pub deploys: bool,
    /// For infantry that deploys: its deployed weapon's damage per 1000
    /// frames against a ground object and an aircraft of each armor, and
    /// that weapon's reach in cells; and the same of the weapon it fires on
    /// the move.
    pub deployed_vs: [i32; ARMORS],
    pub deployed_vs_air: [i32; ARMORS],
    pub deployed_range: i32,
    pub walking_vs: [i32; ARMORS],
    pub walking_vs_air: [i32; ARMORS],
    /// Health per 1000 frames its weapon mends on an object of each armor
    /// (`Damage=` below zero: an IFV's RepairBullet with an engineer
    /// aboard), and that weapon's reach in cells.
    pub repair: [i32; ARMORS],
    pub repair_range: i32,
    /// A vehicle simple deployer that deploys to fire its artillery weapon
    /// (`IsSimpleDeployer=`, `DeployFire=`: a Siege Chopper).
    pub simple_deployer: bool,
    /// Has a weapon with `DrainWeapon=yes` (a Floating Disc that drains enemy
    /// Power Plants, Refineries, or defenses).
    pub drains_buildings: bool,
    /// An infiltration spy (`Agent=`, `Infiltrate=`, `CanDisguise=`: Spy).
    pub spy: bool,
    /// C4 sabotage commando (`C4=`: Tanya, Navy SEAL).
    pub c4: bool,
    /// A building that C4 can destroy (`CanC4=`).
    pub can_c4: bool,
    /// A building a spy can infiltrate (`Spyable=`).
    pub spyable: bool,
    /// Spots disguised spies (`DetectDisguise=`: Attack Dog, Psychic Sensor).
    pub detect_disguise: bool,
    /// Building that a `DrainWeapon=yes` unit (Floating Disc) can drain (`Drainable=`).
    pub drainable: bool,
    /// Organic unit (`Organic=yes`), killed by Iron Curtain / Chronosphere.
    pub organic: bool,
    /// Longest standoff range against ground/building targets (including
    /// deployed artillery range).
    pub siege_range: i32,
    /// Generic tactical air role for fixed-wing aircraft and hover/jumpjet fliers.
    pub air_role: AirRole,
    /// Non-airport-bound flying `JumpJet` or `SpeedType::Hover` platform eligible
    /// for `< 35%` HP preservation retreat and SEAD vanguard operations.
    pub hover_airborne: bool,
    /// Bitmask of target armors (`0..ARMORS`) affected (`verses > 0%`) by this
    /// unit's enemy-affecting debuff / EMP / freeze warheads.
    pub debuff_armors: u16,
}

/// Damage per 1000 frames a mind controller is counted to deal: it takes
/// a unit about every 150 frames.
const MIND_CONTROL_RATE: i64 = 4000;

/// A crusher in a fight with infantry runs one over about every this many
/// frames: a computer's vehicle drives over the infantry that fire on it from
/// close by (`AutoCrush=`), and infantry crowd around the vehicles they fight.
const CRUSH_FRAMES: i64 = 300;

/// The frames a fight lasts, for a weapon that fires once.
const FIGHT_FRAMES: i64 = 300;

/// The most damage per 1000 frames a magnetic beam and a psychedelic gas
/// are counted to deal: what a heavy tank's gun deals, and a little more.
const MAG_BEAM_RATE: i64 = 1500;
const PSYCHEDELIC_RATE: i64 = 2500;

/// A unit whose ground weapons reach this many cells farther than a
/// defense's takes this share of the defense's fire.
const OUTRANGE_CELLS: i32 = 2;
const OUTRANGED_PERCENT: i64 = 30;

/// The most a splash (`CellSpread=`) is counted to multiply a weapon's
/// damage, in percent: infantry crowd a cell, vehicles stand side by side.
const SPLASH_INFANTRY_MAX: i64 = 400;
const SPLASH_VEHICLE_MAX: i64 = 250;

/// The fineness of a fight's phases in [`Force::rate_vs`]: a phase's time
/// is counted in 1000 / `FIRE_SCALE` frames.
const FIRE_SCALE: i128 = 1_000_000;

/// A parasite's damage to a vehicle, in percent of its weapon's: once it
/// latches on nothing but a repair shakes it off, so it outlasts the fire
/// it would face in the open.
const PARASITE_PERCENT: i64 = 300;

/// About the frames a spawned missile takes from its launcher to its target,
/// and a spawned aircraft to strike and fly home.
const MISSILE_FLIGHT_FRAMES: i64 = 120;
const SORTIE_FRAMES: i64 = 200;

/// The least reach, in cells, of infantry that fires out of an open-topped
/// carrier: a dog's bite or a Brute's punch does not.
const RIDER_REACH: i32 = 2;

/// What a spawner's spawns deal: their damage per 1000 frames, before the
/// warhead's verses, the warhead, and whether it reaches aircraft and the
/// ground.
struct SpawnBlows {
    rate: i64,
    warhead: String,
    aa: bool,
    ag: bool,
}

/// The blows of `object`'s spawns (`Spawns=`, `SpawnsNumber=`) that its
/// `launcher` (`Spawner=`) sends, or none for spawns it does not count. A
/// missile (V3, Dreadnought, Boomer) strikes once with its family's damage
/// and warhead (`[General] V3RocketDamage=`, `[CombatDamage] V3Warhead=` and
/// theirs), and its place regrows it `SpawnRegenRate=` frames later; an
/// aircraft (a Carrier's Hornet) strikes with its own weapon, every round of
/// its ammunition, flies home and reloads for `SpawnReloadRate=` frames.
fn spawn_blows(
    object: &ObjectType,
    launcher: &crate::rules::weapon_type::WeaponType,
    rules: &RuleSet,
) -> Option<SpawnBlows> {
    let name = object.spawns.as_deref()?;
    let spawn = rules.object(name)?;
    // Spawns that strike only under the water (a Destroyer's anti-submarine
    // Osprey, `LandTargeting=1`) are left out: the profile could not keep
    // their blows off the land.
    if spawn.land_targeting == 1 {
        return None;
    }
    let count = i64::from(object.spawns_number.max(1));
    let launch = i64::from(launcher.rof.max(1));
    if let Some(family) = rules.missile_spawn.family_of(name) {
        let missile = rules.missile_spawn.params(family);
        let cycle = (i64::from(object.spawn_regen_rate) + MISSILE_FLIGHT_FRAMES).max(launch);
        return Some(SpawnBlows {
            rate: i64::from(missile.damage.max(0)) * count * 1000 / cycle,
            warhead: missile.warhead.clone(),
            aa: false,
            ag: true,
        });
    }
    let weapon = spawn
        .weapon_list
        .first()?
        .as_deref()
        .and_then(|name| rules.weapon(name))?;
    let (aa, ag) = reach_of(weapon, rules);
    let blow = i64::from(weapon.damage.max(0))
        * i64::from(weapon.burst.max(1))
        * i64::from(spawn.ammo.max(1));
    let cycle = (i64::from(object.spawn_reload_rate) + SORTIE_FRAMES).max(launch);
    Some(SpawnBlows {
        rate: blow * count * 1000 / cycle,
        warhead: weapon.warhead.clone()?,
        aa,
        ag,
    })
}

/// Whether `weapon`'s projectile reaches aircraft (`AA=`) and the ground
/// (`AG=`).
fn reach_of(weapon: &crate::rules::weapon_type::WeaponType, rules: &RuleSet) -> (bool, bool) {
    weapon
        .projectile
        .as_deref()
        .and_then(|name| rules.projectile(name))
        .map_or((false, true), |projectile| (projectile.aa, projectile.ag))
}

/// Read `warhead`'s multiplier against retail armor slot `armor` (`0..ARMORS`),
/// honoring both Ares retained `ares_verses` (`WarheadType::interaction`) and stock
/// `verses_f64`.
#[inline]
fn warhead_verse_at(warhead: &crate::rules::warhead_type::WarheadType, armor: usize) -> f64 {
    f64::from_bits(
        warhead
            .interaction(ArmorId::from_index(armor))
            .multiplier()
            .bits(),
    )
}

/// Map `object.armor` to its retail `0..ARMORS` slot (`none..special_2`), or
/// classify custom Ares armor names into the matching category bucket so custom
/// structure/vehicle/infantry armors never collapse onto `0` (`none`).
fn effective_armor_slot(object: &ObjectType) -> usize {
    if object.armor.trim().is_empty() {
        return 0;
    }
    if let Some(idx) = RETAIL_ARMOR_NAMES
        .iter()
        .position(|candidate| candidate.eq_ignore_ascii_case(&object.armor))
    {
        return idx;
    }
    let lower = object.armor.to_ascii_lowercase();
    match object.category {
        ObjectCategory::Building => {
            if lower.contains("concrete") {
                8
            } else if lower.contains("steel") || lower.contains("defense") {
                7
            } else {
                6
            }
        }
        ObjectCategory::Vehicle | ObjectCategory::Aircraft => {
            if lower.contains("heavy") || lower.contains("capital") {
                5
            } else if lower.contains("medium") {
                4
            } else {
                3
            }
        }
        ObjectCategory::Infantry => {
            if lower.contains("plate") || lower.contains("hero") {
                2
            } else if lower.contains("flak") || lower.contains("rock") {
                1
            } else {
                0
            }
        }
    }
}

impl Profile {
    /// `object`'s profile. A `Gunner=` carrier without its gunner fires the
    /// first weapon of its list.
    pub(crate) fn of(object: &ObjectType, rules: &RuleSet) -> Self {
        Self::arming(object, rules, object.gunner.then_some(0))
    }

    /// A `Gunner=` carrier's profile with `gunner` aboard: it fires the one
    /// weapon of its `WeaponN=` list that the gunner's `IFVMode=` picks, as
    /// `receive_gunner` (`sim::passenger`) sets it: an IFV with a GI fires a
    /// machine gun, with a Guardian GI missiles at tanks and aircraft. The
    /// gunner's cost is in its cost, and its health, behind the carrier's
    /// armor: see [`Part::Rider`]. None where that slot holds no weapon.
    fn with_gunner(carrier: &ObjectType, gunner: &ObjectType, rules: &RuleSet) -> Option<Self> {
        // A gunner that sets the weapon the carrier fires empty (`IFVMode=0`:
        // a dog) changes nothing.
        let slot = usize::try_from(gunner.ifv_mode)
            .ok()
            .filter(|&slot| slot > 0)?;
        carrier.weapon_list.get(slot)?.as_ref()?;
        let mut profile = Self::arming(carrier, rules, Some(slot));
        profile.kind = Self::of(carrier, rules).kind;
        profile.cost += gunner.cost.max(0);
        profile.hp += gunner.strength.max(1);
        Some(profile)
    }

    /// Infantry's profile as it fires out of the `OpenTopped=` `carrier`: the
    /// weapon its `OpenTransportWeapon=` names, else its own, at
    /// `OpenToppedDamageMultiplier=` times the damage and
    /// `OpenToppedRangeBonus=` cells farther, behind the carrier's armor:
    /// what hits it hits the carrier. Nothing runs it over, and it does not
    /// deploy. None for infantry that hurts nothing from there or only bites
    /// and punches up close.
    fn riding(object: &ObjectType, carrier: &ObjectType, rules: &RuleSet) -> Option<Self> {
        let slot = usize::try_from(object.open_transport_weapon).ok();
        let mut profile = Self::arming(object, rules, slot);
        if profile.kind != Kind::Infantry || profile.range < RIDER_REACH {
            return None;
        }
        let shell = Self::of(carrier, rules);
        profile.armor = shell.armor;
        profile.naval = shell.naval;
        profile.underwater = shell.underwater;
        profile.flies = shell.flies;
        let garrison = &rules.garrison_rules;
        // Percent, rounded: like the warheads' verses, a float read once.
        let percent = (f64::from(garrison.open_topped_damage_multiplier).clamp(0.0, 10.0) * 100.0)
            .round() as i64;
        let boost = |values: &mut [i32; ARMORS]| {
            for value in values.iter_mut() {
                *value = i32::try_from(i64::from(*value) * percent / 100).unwrap_or(i32::MAX);
            }
        };
        boost(&mut profile.vs_ground);
        boost(&mut profile.vs_plain);
        boost(&mut profile.vs_air);
        let bonus = garrison.open_topped_range_bonus.max(0);
        profile.range += bonus;
        if profile.ground_range > 0 {
            profile.ground_range += bonus;
        }
        profile.crushable = false;
        profile.deploys = false;
        Some(profile)
    }

    /// Infantry's profile as it fires out of the building `shell` it
    /// occupies (`Occupier=`; `CanOccupyFire=`): the weapon its
    /// `OccupyWeapon=` names, else its own first, at
    /// `OccupyDamageMultiplier=` times the damage and `OccupyROFMultiplier=`
    /// times as often, as far as an occupied building reaches
    /// (`OccupyWeaponRange=` past half its foundation), behind the
    /// building's armor: what hits it hits the building. A Battle Bunker with
    /// five GIs fires five machine guns of 30 damage every 12 frames, six
    /// cells out. None for infantry that does not occupy buildings or hurts
    /// nothing from there.
    fn occupying(object: &ObjectType, shell: &ObjectType, rules: &RuleSet) -> Option<Self> {
        if !object.occupier || object.category != ObjectCategory::Infantry {
            return None;
        }
        let weapon = object
            .occupy_weapon
            .clone()
            .or_else(|| object.weapon_list.first().cloned().flatten())?;
        let mut armed = object.clone();
        armed.weapon_list = vec![Some(weapon)];
        let mut profile = Self::arming(&armed, rules, Some(0));
        if profile.kind != Kind::Infantry {
            return None;
        }
        let building = Self::of(shell, rules);
        profile.armor = building.armor;
        profile.naval = false;
        profile.underwater = false;
        profile.flies = false;
        let garrison = &rules.garrison_rules;
        // Percent, rounded: like the warheads' verses, floats read once.
        let damage =
            (f64::from(garrison.occupy_damage_multiplier).clamp(0.0, 10.0) * 100.0).round() as i64;
        let rate = if garrison.occupy_rof_multiplier > 0.0 {
            (f64::from(garrison.occupy_rof_multiplier).clamp(0.1, 10.0) * 100.0).round() as i64
        } else {
            100
        };
        let percent = damage * rate / 100;
        let boost = |values: &mut [i32; ARMORS]| {
            for value in values.iter_mut() {
                *value = i32::try_from(i64::from(*value) * percent / 100).unwrap_or(i32::MAX);
            }
        };
        boost(&mut profile.vs_ground);
        boost(&mut profile.vs_plain);
        boost(&mut profile.vs_air);
        let reach = crate::sim::commander_bridge::occupied_reach_cells(shell, rules).max(1);
        profile.range = reach;
        if profile.ground_range > 0 {
            profile.ground_range = reach;
        }
        profile.speed = 0;
        profile.crushable = false;
        profile.deploys = false;
        Some(profile)
    }

    /// `object`'s profile, armed with its weapons or only the one in `only`
    /// of its weapon list.
    fn arming(object: &ObjectType, rules: &RuleSet, only: Option<usize>) -> Self {
        let mut profile = Self {
            kind: Kind::Other,
            cost: object.cost.max(0),
            hp: object.strength.max(1),
            armor: effective_armor_slot(object).min(ARMORS - 1),
            sight: object
                .sight
                .clamp(0, i32::from(crate::sim::vision::MAX_SIGHT_RANGE)),
            speed: object.speed.max(0),
            range: 0,
            ground_range: 0,
            vs_ground: [0; ARMORS],
            vs_plain: [0; ARMORS],
            immune_psionics: object.immune_to_psionics
                || object.category == ObjectCategory::Building,
            vs_air: [0; ARMORS],
            sortie: [0; ARMORS],
            parasite: false,
            crusher: object.category == ObjectCategory::Vehicle
                && !object.naval
                && (object.crusher || object.omni_crusher),
            crushable: object.category == ObjectCategory::Infantry && object.crushable,
            underwater: object.underwater,
            flies: object.category == ObjectCategory::Aircraft
                || object.considered_aircraft
                || object.jumpjet
                || object.movement_zone == MovementZone::Fly,
            naval: object.naval,
            // As `TechnoClass::SelectNavalTargetingWeapon` and the fire
            // error read them (`sim::combat`): 0 spares a submerged
            // submarine, 2 hits only submarines, 6 nothing on water.
            hits_land: object.land_targeting != 1,
            hits_ships: object.naval_targeting != 6,
            hits_submerged: !matches!(object.naval_targeting, 0 | 6),
            only_submerged: object.naval_targeting == 2,
            airport_bound: object.airport_bound && object.ammo > 0,
            passengers: object.passengers.max(0),
            size_limit: object.size_limit.round() as i32,
            size: (object.size.round() as i32).max(1),
            open_topped: object.open_topped && object.passengers > 0,
            gunner: object.gunner && object.passengers > 0,
            occupy_fire: object.category == ObjectCategory::Building
                && object.can_be_occupied
                && object.occupants_fire()
                && object.max_number_occupants > 0,
            occupants_most: i32::try_from(object.max_number_occupants).unwrap_or(0),
            zone: object.movement_zone,
            factory: object.factory_type(),
            naval_factory: object.category == ObjectCategory::Building && object.naval,
            capturable_tech: object.category == ObjectCategory::Building
                && object.capturable
                && object.needs_engineer,
            refinery: object.category == ObjectCategory::Building && is_refinery(rules, object),
            mobile_refinery: object.category == ObjectCategory::Building
                && is_refinery(rules, object)
                && object.undeploys_into.is_some(),
            bridge_hut: object.bridge_repair_hut,
            bridge_blow: 0,
            power: if object.category == ObjectCategory::Building {
                object.power
            } else {
                0
            },
            powered: object.category == ObjectCategory::Building && object.powered,
            deploys: object.category == ObjectCategory::Infantry
                && object.deployer
                && object.deploy_fire
                && object.undeploy_delay < 0
                && !object.immune_to_radiation,
            deployed_vs: [0; ARMORS],
            deployed_vs_air: [0; ARMORS],
            deployed_range: 0,
            walking_vs: [0; ARMORS],
            walking_vs_air: [0; ARMORS],
            repair: [0; ARMORS],
            repair_range: 0,
            simple_deployer: object.category == ObjectCategory::Vehicle
                && object.is_simple_deployer
                && object.deploy_fire
                && object.passengers <= 0
                && !object.harvester
                && !object.weeder
                && object.deploys_into.is_none(),
            drains_buildings: false,
            spy: object.category == ObjectCategory::Infantry
                && object.agent
                && object.infiltrate
                && object.can_disguise,
            c4: object.category == ObjectCategory::Infantry && object.c4,
            can_c4: object.category == ObjectCategory::Building && object.can_c4,
            spyable: object.category == ObjectCategory::Building && object.spyable,
            detect_disguise: object.detect_disguise,
            drainable: object.category == ObjectCategory::Building && object.drainable,
            organic: object.organic,
            siege_range: 0,
            air_role: AirRole::None,
            hover_airborne: false,
            debuff_armors: 0,
        };
        profile.hover_airborne = profile.flies
            && !profile.airport_bound
            && object.category != ObjectCategory::Building
            && (object.jumpjet || object.speed_type == SpeedType::Hover);
        // The weapon slot a deployed unit fires (`DeployFireWeapon=`).
        let deployed_slot = usize::try_from(object.deploy_fire_weapon).unwrap_or(1);
        // A gattling's weapons speed up as it keeps firing: its middle stage
        // stands for a fight.
        let stage = usize::from(
            object.is_gattling && object.weapon_list.get(2).is_some_and(Option::is_some),
        ) * 2;
        // A single weapon counts as no deployed one.
        let arms: Vec<(usize, &Option<String>)> = match only {
            Some(index) => object
                .weapon_list
                .get(index)
                .map(|weapon| (usize::MAX, weapon))
                .into_iter()
                .collect(),
            None => object
                .weapon_list
                .iter()
                .skip(stage)
                .take(2)
                .enumerate()
                .collect(),
        };
        let mut max_struct_sortie_load: i64 = 0;
        let mut saw_primary_weapon = false;
        let mut primary_max_damage: i32 = 0;
        let mut primary_max_verses: f64 = 0.0;
        let mut primary_struct_verses_zero = true;
        let mut primary_has_debuff = false;
        let mut primary_is_laser_or_debuff = false;
        let mut primary_vertical_bomb = false;
        let mut has_non_camera_weapon = false;

        for (slot, weapon) in arms {
            let Some(weapon) = weapon.as_ref().and_then(|weapon| rules.weapon(weapon)) else {
                continue;
            };
            // A weapon it never fires (`NeverUse=`: the scanner that lets a
            // dog, a Terror Drone or an engineer look farther for targets)
            // hurts nothing.
            if weapon.never_use {
                continue;
            }
            if !weapon.camera {
                has_non_camera_weapon = true;
            }
            profile.drains_buildings |= weapon.drain_weapon;
            let deployed = slot == deployed_slot;
            let is_primary_slot = slot == 0 || slot == usize::MAX;
            // A spawner's own weapon only launches (`Spawner=`): what it
            // deals is its spawns' blows.
            let spawns = if weapon.spawner {
                match spawn_blows(object, weapon, rules) {
                    Some(spawns) => Some(spawns),
                    // The launcher itself deals nothing, however far its
                    // spawns fly (`Range=-2`).
                    None => continue,
                }
            } else {
                None
            };
            let proj = if spawns.is_none() {
                weapon
                    .projectile
                    .as_deref()
                    .and_then(|name| rules.projectile(name))
            } else {
                None
            };
            let airburst_child = proj
                .and_then(|p| p.airburst_weapon.as_deref())
                .and_then(|name| rules.weapon(name))
                .filter(|child| !child.never_use);
            let proj_cluster = i64::from(proj.map_or(1, |p| p.cluster.max(1)));
            if is_primary_slot && !weapon.camera {
                saw_primary_weapon = true;
                primary_is_laser_or_debuff |= weapon.is_laser;
                primary_vertical_bomb |= proj.is_some_and(|p| p.vertical || p.dropping);
            }

            let rof = i64::from(weapon.rof.max(1));
            let range = if weapon.range_leptons < 0 {
                64
            } else {
                weapon.range_leptons / 256
            };

            let mut components: Vec<(
                &crate::rules::weapon_type::WeaponType,
                &crate::rules::warhead_type::WarheadType,
                bool,
                bool,
                i64,
                bool,
            )> = Vec::with_capacity(2);

            let parent_warhead_name = match &spawns {
                Some(spawns) => Some(spawns.warhead.as_str()),
                None => weapon.warhead.as_deref(),
            };
            if let Some(warhead) = parent_warhead_name.and_then(|name| rules.warhead(name)) {
                let (aa, ag) = match &spawns {
                    Some(spawns) => (spawns.aa, spawns.ag),
                    None => reach_of(weapon, rules),
                };
                let mult = if spawns.is_none() && airburst_child.is_none() && profile.flies {
                    proj_cluster
                } else {
                    1
                };
                components.push((weapon, warhead, aa, ag, mult, false));
            }
            if let Some(child) = airburst_child
                && let Some(child_wh) = child.warhead.as_deref().and_then(|n| rules.warhead(n))
            {
                let (parent_aa, parent_ag) = reach_of(weapon, rules);
                let (child_aa, child_ag) = reach_of(child, rules);
                let sub_mult = proj_cluster * i64::from(weapon.burst.max(1));
                components.push((
                    child,
                    child_wh,
                    child_aa || parent_aa,
                    child_ag || parent_ag,
                    sub_mult,
                    true,
                ));
            }

            for (sub_wpn, warhead, aa, ag, sub_mult, is_airburst_sub) in components {
                let can_affect_enemies = warhead.affects_enemies
                    && warhead.ares_rules().is_none_or(|a| {
                        a.can_affect_house(true, false, false, warhead.affects_allies)
                    });
                let has_debuff = can_affect_enemies
                    && !sub_wpn.camera
                    && (warhead.paralyzes > 0
                        || !sub_wpn.attach_effect.attach_types.is_empty()
                        || !warhead.attach_effect.info.attach_types.is_empty()
                        || warhead.ares_rules().is_some_and(|a| {
                            a.duration() > 0
                                || a.attach_effect().duration() != 0
                                || a.combat().disable_weapons_duration() > 0
                        }));
                if has_debuff {
                    profile.range = profile.range.max(range);
                    if ag || (!aa && !ag) {
                        profile.ground_range = profile.ground_range.max(range);
                    }
                    for armor in 0..ARMORS {
                        if warhead_verse_at(warhead, armor) > 0.0 {
                            profile.debuff_armors |= 1u16 << armor;
                        }
                    }
                }
                if is_primary_slot && !sub_wpn.camera && can_affect_enemies {
                    let sub_max_v = (0..ARMORS)
                        .map(|armor| warhead_verse_at(warhead, armor))
                        .fold(0.0_f64, f64::max);
                    if sub_max_v > 0.0 {
                        primary_max_damage = primary_max_damage.max(sub_wpn.damage.max(0));
                        primary_max_verses = primary_max_verses.max(sub_max_v);
                    }
                    if (6..=8).any(|armor| warhead_verse_at(warhead, armor) > 0.001) {
                        primary_struct_verses_zero = false;
                    }
                    primary_has_debuff |= has_debuff;
                    primary_is_laser_or_debuff |= sub_wpn.is_laser || has_debuff;
                }

                let blow_per_cycle = if is_airburst_sub {
                    i64::from(sub_wpn.damage.max(0))
                        * i64::from(sub_wpn.burst.max(1))
                        * sub_mult
                } else {
                    i64::from(sub_wpn.damage.max(0))
                        * i64::from(sub_wpn.burst.max(1))
                        * sub_mult
                };
                let mut rate = if !is_airburst_sub && let Some(spawns) = &spawns {
                    spawns.rate
                } else if !can_affect_enemies {
                    0
                } else {
                    blow_per_cycle * 1000 / rof
                };
                if warhead.mind_control {
                    rate = rate.max(MIND_CONTROL_RATE);
                }
                if warhead.ivan_bomb {
                    // The bomb goes off `IvanTimedDelay=` frames after it is
                    // planted, one to a target.
                    let damage = &rules.combat_damage;
                    rate = i64::from(damage.ivan_damage.max(0)) * 1000
                        / (i64::from(damage.ivan_timed_delay.max(0)) + rof);
                }
                if sub_wpn.suicide {
                    // One blast in a fight of about `FIGHT_FRAMES`.
                    rate = i64::from(sub_wpn.damage.max(0)) * 1000 / FIGHT_FRAMES;
                }
                if sub_wpn.is_mag_beam {
                    // The beam holds one vehicle at a time; it hurts when it
                    // drops it.
                    rate = rate.min(MAG_BEAM_RATE);
                }
                if warhead.psychedelic {
                    // Its gas turns units on their own side for a while.
                    rate = rate.min(PSYCHEDELIC_RATE);
                }
                // One load: every shot of its ammunition.
                let load = if can_affect_enemies {
                    blow_per_cycle * i64::from(object.ammo.max(1))
                } else {
                    0
                };
                if profile.airport_bound {
                    // Strikes, flies home and reloads: about a third of its time
                    // over the target.
                    rate /= 3;
                }
                let parasite = warhead.parasite && !warhead.culling;
                // It hunts vehicles if it latches on them: a Terror Drone, not a
                // dog, whose bite hurts infantry only.
                profile.parasite |= parasite
                    && rate > 0
                    && (3..=5).any(|armor| warhead_verse_at(warhead, armor) > 0.0);
                // Splash hits the units around the one it aims at as well,
                // falling off to `PercentAtMax=` at its edge; read in hundredths,
                // so the weighing stays integer math.
                let spread = (warhead.cell_spread_f64.clamp(0.0, 10.0) * 100.0).round() as i64;
                let falloff =
                    100 + (warhead.percent_at_max_f64.clamp(0.0, 1.0) * 100.0).round() as i64;
                let splash_infantry = (100 + spread * falloff / 100).min(SPLASH_INFANTRY_MAX);
                let splash_vehicle = (100 + spread * falloff * 3 / 1000).min(SPLASH_VEHICLE_MAX);
                if !is_airburst_sub && sub_wpn.damage < 0 {
                    // It mends what its warhead's verses let it.
                    let mend = i64::from(sub_wpn.damage).abs()
                        * i64::from(sub_wpn.burst.max(1))
                        * 1000
                        / rof;
                    for armor in 0..ARMORS {
                        let verses = warhead_verse_at(warhead, armor);
                        let percent = (verses * 100.0).round() as i64;
                        let value =
                            i32::try_from((mend * percent / 100).max(0)).unwrap_or(i32::MAX);
                        profile.repair[armor] = profile.repair[armor].max(value);
                    }
                    profile.repair_range = profile.repair_range.max(range.max(1));
                }
                if rate > 0 {
                    profile.range = profile.range.max(range);
                    if ag {
                        profile.ground_range = profile.ground_range.max(range);
                    }
                    // A shell of its own, not a spawn's or a bomb it plants.
                    if ag
                        && warhead.wall
                        && spawns.is_none()
                        && !is_airburst_sub
                        && !warhead.ivan_bomb
                        && !sub_wpn.suicide
                    {
                        profile.bridge_blow = profile.bridge_blow.max(sub_wpn.damage);
                    }
                    if (profile.deploys || profile.simple_deployer) && deployed {
                        profile.deployed_range = profile.deployed_range.max(range);
                    }
                }
                for armor in 0..ARMORS {
                    // Percent, rounded: the one float this model reads.
                    let verses = warhead_verse_at(warhead, armor);
                    let percent = (verses * 100.0).round() as i64;
                    let value = (rate * percent / 100).max(0);
                    // The infantry armors, then the vehicles'.
                    let splash = match armor {
                        0..=2 => splash_infantry,
                        3..=5 => splash_vehicle,
                        _ => 100,
                    };
                    let latched = if parasite && (3..=5).contains(&armor) {
                        PARASITE_PERCENT
                    } else {
                        100
                    };
                    let ground =
                        i32::try_from(value * splash / 100 * latched / 100).unwrap_or(i32::MAX);
                    let air = i32::try_from(value).unwrap_or(i32::MAX);
                    if ag {
                        profile.vs_ground[armor] = profile.vs_ground[armor].max(ground);
                        if !warhead.mind_control {
                            profile.vs_plain[armor] = profile.vs_plain[armor].max(ground);
                        }
                        let single_load_dmg = (load * percent / 100).max(0) * splash / 100;
                        if (6..=8).contains(&armor) {
                            max_struct_sortie_load = max_struct_sortie_load.max(single_load_dmg);
                        }
                        if profile.airport_bound {
                            profile.sortie[armor] = profile.sortie[armor]
                                .max(i32::try_from(single_load_dmg).unwrap_or(i32::MAX));
                        }
                    }
                    if aa {
                        profile.vs_air[armor] = profile.vs_air[armor].max(air);
                    }
                    if profile.deploys || profile.simple_deployer {
                        let (vs, vs_air) = if deployed {
                            (&mut profile.deployed_vs, &mut profile.deployed_vs_air)
                        } else {
                            (&mut profile.walking_vs, &mut profile.walking_vs_air)
                        };
                        if ag {
                            vs[armor] = vs[armor].max(ground);
                        }
                        if aa {
                            vs_air[armor] = vs_air[armor].max(air);
                        }
                    }
                }
            }
        }
        profile.siege_range = profile.ground_range.max(profile.deployed_range);
        let lethal_armed = profile.hits_ground() || profile.hits_air();
        let is_carrier_transport = object.passengers > 0
            && ((!lethal_armed && profile.debuff_armors == 0)
                || (!object.can_attack_move() && !object.can_passive_acquire));
        if profile.flies
            && has_non_camera_weapon
            && object.category != ObjectCategory::Building
            && !crate::sim::commander_bridge::is_spawner_child_object(rules, object)
            && !object.harvester
            && !object.resource_gatherer
            && !object.slaved
            && !object.engineer
            && !is_carrier_transport
        {
            let is_fixed_wing = object.category == ObjectCategory::Aircraft || profile.airport_bound;
            if is_fixed_wing {
                if saw_primary_weapon
                    && (primary_max_verses <= 0.10 || primary_max_damage <= 5)
                    && primary_has_debuff
                    && primary_struct_verses_zero
                    && max_struct_sortie_load == 0
                {
                    profile.air_role = AirRole::DebuffSupportJet;
                } else if lethal_armed && (profile.cost >= 1800 || max_struct_sortie_load >= 450) {
                    profile.air_role = AirRole::HeavyCoreBomber;
                } else if lethal_armed {
                    profile.air_role = AirRole::TacticalStrikeFighter;
                }
            } else if profile.hover_airborne
                && saw_primary_weapon
                && primary_max_damage <= 1
                && primary_is_laser_or_debuff
                && (!lethal_armed || max_struct_sortie_load <= 15)
            {
                profile.air_role = AirRole::HoverSupportSead;
            } else if lethal_armed
                && !profile.hits_air()
                && (profile.cost >= 1800 || max_struct_sortie_load >= 450)
                && (primary_vertical_bomb || profile.rate_vs_buildings() >= 2500)
            {
                profile.air_role = AirRole::HeavyCoreBomber;
            } else if lethal_armed && profile.hover_airborne {
                profile.air_role = AirRole::HoverGunshipSead;
            }
        }
        let armed = lethal_armed
            || matches!(
                profile.air_role,
                AirRole::DebuffSupportJet | AirRole::HoverSupportSead
            );
        profile.kind = match object.category {
            ObjectCategory::Building if object.wall => Kind::Other,
            ObjectCategory::Building if object.is_base_defense && armed => Kind::Defense,
            ObjectCategory::Building => Kind::Building,
            // Spawner children (`Spawned=yes`, `MissileSpawn=yes`, or any `Spawns=` target)
            // are unconditionally excluded from regular army/utility roles regardless of any
            // secondary flags (`Engineer=yes`, `DeploysInto=`, etc.).
            _ if crate::sim::commander_bridge::is_spawner_child_object(rules, object) => {
                Kind::Other
            }
            // A Slave Miner's slaves (`Slaved=`) gather too.
            _ if object.harvester || object.resource_gatherer || object.slaved => Kind::Harvester,
            _ if object
                .deploys_into
                .as_deref()
                .and_then(|name| rules.object(name))
                .is_some_and(|building| building.construction_yard) =>
            {
                Kind::Mcv
            }
            _ if object.engineer => Kind::Engineer,
            _ if !armed && object.passengers > 0 => Kind::Transport,
            // A carrier that fires only where it is told to, neither on its
            // way (`PreventAttackMove=`) nor at what comes near
            // (`CanPassiveAquire=no`): a Nighthawk does nothing in the fights
            // the army moves through, and carries.
            _ if object.passengers > 0
                && !object.can_attack_move()
                && !object.can_passive_acquire =>
            {
                Kind::Transport
            }
            _ if !armed => Kind::Other,
            ObjectCategory::Aircraft => Kind::Air,
            _ if object.considered_aircraft || object.jumpjet => Kind::Air,
            _ if object.naval => Kind::Naval,
            ObjectCategory::Infantry => Kind::Infantry,
            ObjectCategory::Vehicle => Kind::Vehicle,
        };
        profile
    }

    pub(crate) fn hits_ground(&self) -> bool {
        self.vs_ground.iter().any(|&value| value > 0)
    }

    /// Whether it mends anything.
    pub(crate) fn repairs(&self) -> bool {
        self.repair.iter().any(|&value| value > 0)
    }

    pub(crate) fn hits_air(&self) -> bool {
        self.vs_air.iter().any(|&value| value > 0)
    }

    /// For infantry that deploys: how much more its deployed weapon does to
    /// `target` than the weapon it fires on the move, per 1000 frames.
    pub(crate) fn deploy_gain(&self, target: &Profile) -> i64 {
        if !self.deploys || target.underwater {
            return 0;
        }
        let (deployed, walking) = if target.flies {
            (
                self.deployed_vs_air[target.armor],
                self.walking_vs_air[target.armor],
            )
        } else {
            (
                self.deployed_vs[target.armor],
                self.walking_vs[target.armor],
            )
        };
        i64::from(deployed) - i64::from(walking)
    }

    /// Damage per 1000 frames it deals `target`.
    pub(crate) fn rate_vs(&self, target: &Profile) -> i64 {
        if target.flies {
            return i64::from(self.vs_air[target.armor]);
        }
        let may = if target.underwater {
            self.hits_submerged
        } else if target.naval {
            self.hits_ships && !self.only_submerged
        } else {
            self.hits_land && !self.only_submerged
        };
        let fire = if may && target.immune_psionics {
            i64::from(self.vs_plain[target.armor])
        } else if may {
            i64::from(self.vs_ground[target.armor])
        } else {
            0
        };
        if self.crusher && target.crushable {
            fire + i64::from(target.hp) * 1000 / CRUSH_FRAMES
        } else {
            fire
        }
    }

    /// The damage one full load of an aircraft that reloads at an airfield
    /// deals `target` on the ground.
    pub(crate) fn sortie_vs(&self, target: &Profile) -> i64 {
        if target.flies || self.rate_vs(target) <= 0 {
            return 0;
        }
        i64::from(self.sortie[target.armor])
    }

    /// Damage per 1000 frames it deals buildings, concrete armor.
    pub(crate) fn rate_vs_buildings(&self) -> i64 {
        i64::from(self.vs_plain[8].max(self.vs_plain[7]))
    }

    /// Peak single-sortie damage against building armors (`wood=6, steel=7, concrete=8`).
    pub(crate) fn max_building_sortie(&self) -> i64 {
        self.sortie[6..9]
            .iter()
            .copied()
            .map(i64::from)
            .max()
            .unwrap_or(0)
    }

    /// Peak single-sortie damage against armored vehicle armors (`light=3, medium=4, heavy=5`).
    pub(crate) fn max_vehicle_sortie(&self) -> i64 {
        self.sortie[3..6]
            .iter()
            .copied()
            .map(i64::from)
            .max()
            .unwrap_or(0)
    }

    /// Whether this aircraft is a pure attribute-derived anti-building specialist bomber:
    /// `HeavyCoreBomber` whose warhead deals at least 2x as much sortie damage against
    /// building armors (`wood/steel/concrete`) as against armored vehicles (`light/medium/heavy`),
    /// and strictly more against buildings than against infantry (`none/flak/plate`).
    pub(crate) fn is_anti_building_specialist(&self) -> bool {
        if self.air_role != AirRole::HeavyCoreBomber {
            return false;
        }
        let bldg = self.max_building_sortie();
        let veh = self.max_vehicle_sortie();
        let inf = self.sortie[0..3]
            .iter()
            .copied()
            .map(i64::from)
            .max()
            .unwrap_or(0);
        bldg > 0 && bldg >= veh.saturating_mul(2) && bldg > inf
    }

    /// Whether its debuff/freeze/EMP warhead affects `armor` (`verses > 0%`).
    pub(crate) fn debuff_affects(&self, armor: usize) -> bool {
        armor < ARMORS && (self.debuff_armors & (1u16 << armor)) != 0
    }
}

/// Every type's profile, by its interned name.
pub(crate) struct Profiles {
    by_type: BTreeMap<InternedId, Profile>,
    /// Each `Gunner=` carrier's profile with each infantry type as its
    /// gunner ([`Profile::with_gunner`]), and each infantry type's as it
    /// fires out of each `OpenTopped=` carrier ([`Profile::riding`]).
    gunners: BTreeMap<(InternedId, InternedId), Profile>,
    riders: BTreeMap<(InternedId, InternedId), Profile>,
    // Estimate enemy occupants from the pip a player sees. Types with the
    // same pip are indistinguishable, so use one representative for each.
    pub(crate) occupant_by_pip: BTreeMap<u32, InternedId>,
    /// How a force's fire is weighed (`FocusFire=`): see [`Force::rate_vs`].
    pub focus_fire: bool,
}

impl Profiles {
    pub(crate) fn new(interner: &StringInterner, rules: &RuleSet) -> Self {
        let objects: Vec<(InternedId, &ObjectType)> = rules
            .all_objects()
            .filter_map(|object| Some((interner.get(&object.id)?, object)))
            .collect();
        let by_type = objects
            .iter()
            .map(|&(type_id, object)| (type_id, Profile::of(object, rules)))
            .collect();
        let infantry: Vec<(InternedId, &ObjectType)> = objects
            .iter()
            .copied()
            .filter(|(_, object)| object.category == ObjectCategory::Infantry)
            .collect();
        let mut gunners = BTreeMap::new();
        let mut riders = BTreeMap::new();
        for &(carrier_id, carrier) in objects.iter().filter(|(_, object)| object.passengers > 0) {
            for &(member_id, member) in &infantry {
                if carrier.gunner
                    && let Some(profile) = Profile::with_gunner(carrier, member, rules)
                {
                    gunners.insert((carrier_id, member_id), profile);
                } else if carrier.open_topped
                    && !carrier.gunner
                    && let Some(profile) = Profile::riding(member, carrier, rules)
                {
                    riders.insert((carrier_id, member_id), profile);
                }
            }
        }
        // Infantry firing out of the buildings it occupies rides them too.
        for &(shell_id, shell) in objects.iter().filter(|(_, object)| {
            object.category == ObjectCategory::Building
                && object.can_be_occupied
                && object.can_occupy_fire
                && object.max_number_occupants > 0
        }) {
            for &(member_id, member) in &infantry {
                if let Some(profile) = Profile::occupying(member, shell, rules) {
                    riders.insert((shell_id, member_id), profile);
                }
            }
        }
        let mut occupant_by_pip = BTreeMap::new();
        for (id, object) in infantry {
            if object.occupier {
                let representative = occupant_by_pip.entry(object.occupy_pip()).or_insert(id);
                *representative = id.min(*representative);
            }
        }
        Self {
            by_type,
            gunners,
            riders,
            occupant_by_pip,
            focus_fire: true,
        }
    }

    pub(crate) fn get(&self, type_id: InternedId) -> Option<&Profile> {
        self.by_type.get(&type_id)
    }

    /// The flying transports ([`Kind::Transport`] that flies), by name.
    pub(crate) fn lifts(&self) -> impl Iterator<Item = (InternedId, &Profile)> {
        self.by_type
            .iter()
            .filter(|(_, profile)| {
                profile.kind == Kind::Transport && profile.flies && profile.passengers > 0
            })
            .map(|(&type_id, profile)| (type_id, profile))
    }

    /// Whether `gunner` aboard the `Gunner=` carrier `carrier` makes it mend
    /// vehicles (an engineer in an IFV).
    pub(crate) fn repairs_in(&self, carrier: InternedId, gunner: InternedId) -> bool {
        self.gunners
            .get(&(carrier, gunner))
            .is_some_and(|profile| profile.repairs())
    }

    /// A `Gunner=` carrier and the gunner that make it mend vehicles (an
    /// IFV with an engineer), and its profile so: the first such pair.
    pub(crate) fn repair_kit(&self) -> Option<(InternedId, InternedId, &Profile)> {
        self.gunners
            .iter()
            .find(|(_, profile)| profile.repairs())
            .map(|(&(carrier, gunner), profile)| (carrier, gunner, profile))
    }

    /// The profile `part` fights with.
    pub(crate) fn part(&self, part: Part) -> Option<&Profile> {
        match part {
            Part::Plain(type_id) => self.by_type.get(&type_id),
            Part::Gunner(carrier, gunner) => self.gunners.get(&(carrier, gunner)),
            Part::Rider(carrier, rider) => self.riders.get(&(carrier, rider)),
        }
    }
}

/// How objects of a type fight in a force.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Part {
    /// On their own.
    Plain(InternedId),
    /// A `Gunner=` carrier with its gunner, by their types: it fires the
    /// weapon the gunner picks ([`Profile::with_gunner`]).
    Gunner(InternedId, InternedId),
    /// Infantry firing out of an `OpenTopped=` carrier, or out of a
    /// building it occupies, by their types ([`Profile::riding`],
    /// [`Profile::occupying`]). It fires all it can until the carrier dies
    /// and dies with it, where the square law has a unit's fire fall with
    /// its health: its health counts as long as the carrier's does, behind
    /// the carrier's armor.
    Rider(InternedId, InternedId),
}

/// What a force holds of one part: objects in hundredths, their health, and
/// their cost by the health they have left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Share {
    count: i64,
    hp: i64,
    value: i64,
}

/// A set of objects as one side of a fight: count and health by part.
#[derive(Clone, Debug, Default)]
pub(crate) struct Force {
    parts: BTreeMap<Part, Share>,
    /// Their health together.
    pub hp: i64,
    /// Their cost by the health they have left.
    pub value: i64,
}

impl Force {
    pub(crate) fn add(&mut self, type_id: InternedId, profile: &Profile, hp: i32) {
        self.add_weighted(type_id, profile, hp, 100);
    }

    /// Adds `percent` of one object of `hp` health.
    pub(crate) fn add_weighted(
        &mut self,
        type_id: InternedId,
        profile: &Profile,
        hp: i32,
        percent: i64,
    ) {
        self.add_part(Part::Plain(type_id), profile, hp, percent);
    }

    /// Adds `percent` of one object of `part`, of `hp` health and fighting
    /// as `profile`.
    pub(crate) fn add_part(&mut self, part: Part, profile: &Profile, hp: i32, percent: i64) {
        let hp = i64::from(hp.clamp(0, profile.hp)) * percent / 100;
        if hp <= 0 {
            return;
        }
        let value = i64::from(profile.cost) * hp / i64::from(profile.hp.max(1));
        let share = self.parts.entry(part).or_default();
        share.count += percent;
        share.hp += hp;
        share.value += value;
        self.hp += hp;
        self.value += value;
    }

    /// Adds a unit of `type_id` with `hp` health and the passengers of
    /// `cargo` it carries, the first aboard first: a `Gunner=` carrier fires
    /// the weapon its gunner picks, and the infantry in an `OpenTopped=` one
    /// fires out of it, each with its health by the carrier's share of its
    /// own.
    pub(crate) fn add_loaded(
        &mut self,
        profiles: &Profiles,
        type_id: InternedId,
        hp: i32,
        cargo: &[InternedId],
    ) {
        let Some(profile) = profiles.get(type_id) else {
            return;
        };
        if profile.gunner
            && let Some(&gunner) = cargo.first()
            && let Some(armed) = profiles.part(Part::Gunner(type_id, gunner))
        {
            self.add_part(
                Part::Gunner(type_id, gunner),
                armed,
                carried_hp(armed, profile, hp),
                100,
            );
            return;
        }
        self.add(type_id, profile, hp);
        if profile.open_topped || profile.occupy_fire {
            for &rider in cargo {
                let part = Part::Rider(type_id, rider);
                if let Some(riding) = profiles.part(part) {
                    self.add_part(part, riding, carried_hp(riding, profile, hp), 100);
                }
            }
        }
    }

    /// Takes out one object of `part` of `hp` health, as far as it holds it.
    pub(crate) fn remove(&mut self, part: Part, profile: &Profile, hp: i32) {
        let Some(share) = self.parts.get_mut(&part) else {
            return;
        };
        let hp = i64::from(hp.clamp(0, profile.hp));
        let value = i64::from(profile.cost) * hp / i64::from(profile.hp.max(1));
        let taken = Share {
            count: share.count.min(100),
            hp: share.hp.min(hp),
            value: share.value.min(value),
        };
        share.count -= taken.count;
        share.hp -= taken.hp;
        share.value -= taken.value;
        if share.count <= 0 {
            let rest = *share;
            self.parts.remove(&part);
            self.hp -= rest.hp;
            self.value -= rest.value;
        }
        self.hp -= taken.hp;
        self.value -= taken.value;
    }

    pub(crate) fn merge(&mut self, other: &Force) {
        for (&part, share) in &other.parts {
            let own = self.parts.entry(part).or_default();
            own.count += share.count;
            own.hp += share.hp;
            own.value += share.value;
        }
        self.hp += other.hp;
        self.value += other.value;
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.hp <= 0
    }

    /// The parts of it that take part in a fight with `other`: those that
    /// hurt some part of `other` or that some part of `other` hurts. A part
    /// that does neither, such as a submerged dolphin against tanks ashore,
    /// deals none of that fight's fire and soaks none of it; counted in, its
    /// health would add to its side's strength and thin the fire the other
    /// side seems to deal.
    pub(crate) fn engaged(&self, other: &Force, profiles: &Profiles) -> Force {
        let fights = |own: &Profile| {
            other.parts.keys().any(|&their_part| {
                profiles
                    .part(their_part)
                    .is_some_and(|their| own.rate_vs(their) > 0 || their.rate_vs(own) > 0)
            })
        };
        let mut force = Force::default();
        for (&part, &share) in &self.parts {
            if !profiles.part(part).is_some_and(&fights) {
                continue;
            }
            force.parts.insert(part, share);
            force.hp += share.hp;
            force.value += share.value;
        }
        force
    }

    /// The damage per 1000 frames it deals `other`, as `profiles` weighs
    /// fire (`FocusFire=`).
    pub(crate) fn rate_vs(&self, other: &Force, profiles: &Profiles) -> i64 {
        if profiles.focus_fire {
            self.focused_rate_vs(other, profiles)
        } else {
            self.spread_rate_vs(other, profiles)
        }
    }

    /// Its damage per 1000 frames with each of its types spreading its fire
    /// over `other` by health.
    fn spread_rate_vs(&self, other: &Force, profiles: &Profiles) -> i64 {
        let all: i128 = other
            .parts
            .iter()
            .filter(|(their_part, _)| profiles.part(**their_part).is_some())
            .map(|(_, share)| i128::from(share.hp))
            .sum();
        if all <= 0 {
            return 0;
        }
        let mut total: i128 = 0;
        for (&own_part, share) in &self.parts {
            let Some(own) = profiles.part(own_part) else {
                continue;
            };
            let dealt: i128 = other
                .parts
                .iter()
                .filter_map(|(&their_part, their_share)| {
                    let rate = outranged_rate(own, profiles.part(their_part)?);
                    (rate > 0).then(|| i128::from(rate) * i128::from(their_share.hp))
                })
                .sum();
            // `count` is in hundredths of an object.
            total += dealt * i128::from(share.count) / all / 100;
        }
        i64::try_from(total).unwrap_or(i64::MAX)
    }

    /// The damage per 1000 frames it deals `other`, over the time it takes to
    /// destroy all of `other` it can hit. Each of its types fires at the part
    /// of `other` where it does most next to the rest of the force (a flak
    /// track at infantry while tanks take the tanks) and turns to what is
    /// left once that part is destroyed, so a force that hardly hurts one
    /// part of `other` is held up by it. It loses the share of `other` it
    /// cannot hit at all, which fights on.
    fn focused_rate_vs(&self, other: &Force, profiles: &Profiles) -> i64 {
        let theirs: Vec<(i128, &Profile)> = other
            .parts
            .iter()
            .filter(|(_, share)| share.hp > 0)
            .filter_map(|(&their_part, share)| {
                Some((i128::from(share.hp), profiles.part(their_part)?))
            })
            .collect();
        let n_theirs = theirs.len();
        let all: i128 = theirs.iter().map(|&(hp, _)| hp).sum();
        if all <= 0 {
            return 0;
        }
        // Flat row-major damage matrix (stride = `n_theirs`) and per-target
        // column sums `total[part]`. Because `total[part]` depends only on the
        // fixed rows and never changes while `part` stays alive, each row's
        // best alive target only needs to be recomputed when its current target
        // is destroyed — reducing O(|A| * |B|^2) + O(|A|) heap allocs to
        // O(|A| * |B|) with bit-exact identical results.
        let mut fire: Vec<i128> = Vec::with_capacity(self.parts.len() * n_theirs);
        let mut total: Vec<i128> = vec![0; n_theirs];
        let mut n_rows = 0usize;
        for (&own_part, share) in &self.parts {
            let Some(own) = profiles.part(own_part) else {
                continue;
            };
            let count = i128::from(share.count.max(0));
            if count == 0 {
                continue;
            }
            let row_start = fire.len();
            let mut any_pos = false;
            for (part, &(_, their)) in theirs.iter().enumerate() {
                let dealt = i128::from(outranged_rate(own, their).max(0)) * count;
                if dealt > 0 {
                    any_pos = true;
                    total[part] += dealt;
                }
                fire.push(dealt);
            }
            if any_pos {
                n_rows += 1;
            } else {
                fire.truncate(row_start);
            }
        }
        let mut reachable: i128 = 0;
        let mut alive_count: usize = 0;
        let mut left: Vec<i128> = Vec::with_capacity(n_theirs);
        for (part, &(hp, _)) in theirs.iter().enumerate() {
            if total[part] > 0 {
                reachable += hp;
                alive_count += 1;
                left.push(hp * 100 * FIRE_SCALE);
            } else {
                left.push(0);
            }
        }
        if reachable <= 0 {
            return 0;
        }
        let mut aimed: Vec<i128> = vec![0; n_theirs];
        let mut cur_target: Vec<usize> = vec![usize::MAX; n_rows];
        let pick_best = |row: &[i128], left: &[i128], total: &[i128]| -> usize {
            let mut best: usize = usize::MAX;
            for part in 0..n_theirs {
                let dealt = row[part];
                if left[part] > 0 && dealt > 0 {
                    if best == usize::MAX
                        || dealt * total[best] > row[best] * total[part]
                    {
                        best = part;
                    }
                }
            }
            best
        };
        for r in 0..n_rows {
            let row = &fire[r * n_theirs..(r + 1) * n_theirs];
            let best = pick_best(row, &left, &total);
            cur_target[r] = best;
            if best != usize::MAX {
                aimed[best] += row[best];
            }
        }
        let mut time: i128 = 0;
        // Each phase destroys at least one part.
        while alive_count > 0 {
            let mut step: i128 = i128::MAX;
            for part in 0..n_theirs {
                let l = left[part];
                let a = aimed[part];
                if l > 0 && a > 0 {
                    let s = (l + a - 1) / a;
                    if s < step {
                        step = s;
                    }
                }
            }
            if step == i128::MAX {
                break;
            }
            let mut any_died = false;
            for part in 0..n_theirs {
                if left[part] > 0 && aimed[part] > 0 {
                    let rem = left[part] - aimed[part] * step;
                    if rem <= 0 {
                        left[part] = 0;
                        aimed[part] = 0;
                        alive_count -= 1;
                        any_died = true;
                    } else {
                        left[part] = rem;
                    }
                }
            }
            time += step;
            if alive_count == 0 || !any_died {
                break;
            }
            for r in 0..n_rows {
                let prev = cur_target[r];
                if prev != usize::MAX && left[prev] == 0 {
                    let row = &fire[r * n_theirs..(r + 1) * n_theirs];
                    let next = pick_best(row, &left, &total);
                    cur_target[r] = next;
                    if next != usize::MAX {
                        aimed[next] += row[next];
                    }
                }
            }
        }
        if time <= 0 {
            return 0;
        }
        // Health destroyed over the time, rounded, by the share it can hit.
        let rate = (reachable * FIRE_SCALE * reachable + time * all / 2) / (time * all);
        i64::try_from(rate).unwrap_or(i64::MAX)
    }

    /// Its Lanchester strength against `other`.
    pub(crate) fn strength_vs(&self, other: &Force, profiles: &Profiles) -> i128 {
        i128::from(self.rate_vs(other, profiles)) * i128::from(self.hp)
    }

    /// Its anti-aircraft damage per 1000 frames against `air`.
    pub(crate) fn anti_air_vs(&self, air: &Force, profiles: &Profiles) -> i64 {
        let only_air = Force {
            parts: air
                .parts
                .iter()
                .filter(|(part, _)| profiles.part(**part).is_some_and(|profile| profile.flies))
                .map(|(&part, &share)| (part, share))
                .collect(),
            hp: 0,
            value: 0,
        };
        self.rate_vs(&only_air, profiles)
    }

    /// The same mix of objects, `percent` as many.
    pub(crate) fn scaled(&self, percent: i64) -> Force {
        let percent = percent.max(0);
        Force {
            parts: self
                .parts
                .iter()
                .map(|(&part, share)| {
                    let scale = |amount: i64| amount * percent / 100;
                    (
                        part,
                        Share {
                            count: scale(share.count),
                            hp: scale(share.hp),
                            value: scale(share.value),
                        },
                    )
                })
                .filter(|(_, share)| share.count > 0 && share.hp > 0)
                .collect(),
            hp: self.hp * percent / 100,
            value: self.value * percent / 100,
        }
    }

    /// Its parts: count in hundredths of an object, and health.
    pub(crate) fn parts(&self) -> impl Iterator<Item = (Part, i64, i64)> + '_ {
        self.parts
            .iter()
            .map(|(&part, share)| (part, share.count, share.hp))
    }
}

/// The health of a passenger fighting as `passenger` aboard a carrier of
/// `carrier`'s type with `hp` health: its own by the carrier's share of its
/// health (a gunner's [`Profile::hp`] counts the carrier's too).
pub(crate) fn carried_hp(passenger: &Profile, carrier: &Profile, hp: i32) -> i32 {
    let hp = i64::from(hp.clamp(0, carrier.hp));
    i32::try_from(i64::from(passenger.hp) * hp / i64::from(carrier.hp.max(1))).unwrap_or(0)
}

/// `own`'s damage per 1000 frames to one `their`. A defense hardly answers
/// a unit that outranges it: the unit fires from where the defense cannot
/// reach.
fn outranged_rate(own: &Profile, their: &Profile) -> i64 {
    let rate = own.rate_vs(their);
    if own.kind == Kind::Defense
        && !their.flies
        && their.ground_range >= own.ground_range + OUTRANGE_CELLS
    {
        rate * OUTRANGED_PERCENT / 100
    } else {
        rate
    }
}

/// `a`'s strength over `b`'s, in percent, capped at 10000.
pub(crate) fn ratio(a: &Force, b: &Force, profiles: &Profiles) -> i64 {
    // Only the parts that fight each other count ([`Force::engaged`]).
    let (a, b) = (&a.engaged(b, profiles), &b.engaged(a, profiles));
    let ours = a.strength_vs(b, profiles);
    let theirs = b.strength_vs(a, profiles);
    if theirs <= 0 {
        return if ours > 0 || b.is_empty() { 10000 } else { 100 };
    }
    i64::try_from((ours * 100 / theirs).min(10000)).unwrap_or(10000)
}

/// The strength of `army` over `enemy` as a fraction, uncapped:
/// millionths.
pub(crate) fn edge(army: &Force, enemy: &Force, profiles: &Profiles) -> i128 {
    // Only the parts that fight each other count ([`Force::engaged`]): a
    // unit that neither hurts the enemy nor is hurt by it adds nothing.
    let (army, enemy) = (
        &army.engaged(enemy, profiles),
        &enemy.engaged(army, profiles),
    );
    let ours = army.strength_vs(enemy, profiles);
    let theirs = enemy.strength_vs(army, profiles).max(1);
    ours * 1_000_000 / theirs
}

/// Whether a BuildingType takes in ore: `Refinery=`, or one of the
/// `BuildRefinery=` buildings the AI builds as its refineries. Yuri's slave
/// miner (YAREFN) is only the latter.
pub(crate) use crate::sim::commander_bridge::is_refinery;
pub(crate) use crate::sim::commander_state::{distance_sq, isqrt};

/// The cell `steps` cells from `from` towards `to` (all of the way when
/// closer).
pub(crate) fn toward(from: (u16, u16), to: (u16, u16), steps: i32) -> (u16, u16) {
    let distance = isqrt(distance_sq(from, to));
    if distance <= steps || distance == 0 {
        return to;
    }
    let dx = i32::from(to.0) - i32::from(from.0);
    let dy = i32::from(to.1) - i32::from(from.1);
    (
        (i32::from(from.0) + dx * steps / distance).clamp(0, i32::from(u16::MAX)) as u16,
        (i32::from(from.1) + dy * steps / distance).clamp(0, i32::from(u16::MAX)) as u16,
    )
}

#[cfg(all(test, tests_sim_commander))]
mod spawner_child_classification_tests {
    use super::*;
    use crate::rules::ini_parser::IniFile;

    #[test]
    fn spawner_children_always_classify_as_other_even_with_engineer_or_mcv_flags() {
        let ini = IniFile::from_str(
            "[Countries]\n0=Americans\n\
             [Sides]\nGDI=Americans\n\
             [Americans]\nSide=GDI\n\
             [BuildingTypes]\n0=GACNST\n\
             [VehicleTypes]\n0=CARR\n1=CHILDE\n2=CHILDM\n3=HSEEK\n4=UNSEL\n\
             [AircraftTypes]\n0=DRNE\n1=BOMB_BLDG\n2=JET_ARMOR\n\
             [GACNST]\nConstructionYard=yes\nStrength=1500\n\
             [CARR]\nSpawns=DRNE\nStrength=800\n\
             [DRNE]\nEngineer=yes\nStrength=100\n\
             [CHILDE]\nSpawned=yes\nEngineer=yes\nStrength=100\n\
             [CHILDM]\nMissileSpawn=yes\nDeploysInto=GACNST\nStrength=100\n\
             [HSEEK]\nHunterSeeker=yes\nSelectable=no\nStrength=250\nPrimary=BldgBombWpn\nLocomotor={4A582746-9839-11d1-B709-00A024DDAFD1}\n\
             [UNSEL]\nSelectable=no\nStrength=200\nPrimary=ArmorJetWpn\n\
             [BOMB_BLDG]\nCost=2000\nStrength=340\nAmmo=2\nAirportBound=yes\nPrimary=BldgBombWpn\n\
             [JET_ARMOR]\nCost=1400\nStrength=260\nAmmo=1\nAirportBound=yes\nPrimary=ArmorJetWpn\n\
             [BldgBombWpn]\nDamage=125\nROF=10\nRange=8\nProjectile=AirProj\nWarhead=BldgSpecWH\n\
             [ArmorJetWpn]\nDamage=220\nROF=10\nRange=8\nProjectile=AirProj\nWarhead=ArmorSpecWH\n\
             [AirProj]\nInviso=yes\n\
             [BldgSpecWH]\nVerses=100%,100%,100%,40%,45%,40%,155%,210%,150%,100%,100%\n\
             [ArmorSpecWH]\nVerses=30%,30%,30%,100%,100%,100%,75%,75%,75%,100%,100%\n",
        );
        let rules = RuleSet::from_ini(&ini).unwrap();
        for id in ["DRNE", "CHILDE", "CHILDM", "HSEEK", "UNSEL"] {
            let obj = rules.object(id).expect(id);
            let prof = Profile::of(obj, &rules);
            assert_eq!(
                prof.kind,
                Kind::Other,
                "autonomous/spawner/unselectable unit {id} must classify as Kind::Other"
            );
            assert_eq!(prof.air_role, AirRole::None);
        }
        let bldg_bomber = Profile::of(rules.object("BOMB_BLDG").unwrap(), &rules);
        assert_eq!(bldg_bomber.air_role, AirRole::HeavyCoreBomber);
        assert!(
            bldg_bomber.is_anti_building_specialist(),
            "bomber with 210% vs steel and 40%-45% vs vehicles must be classified as anti-building specialist"
        );
        let armor_jet = Profile::of(rules.object("JET_ARMOR").unwrap(), &rules);
        assert!(
            !armor_jet.is_anti_building_specialist(),
            "anti-armor fighter must NOT be restricted as an anti-building specialist"
        );
    }

    /// Reference O(|A| * |B|^2) implementation of `focused_rate_vs` used to prove
    /// bit-exact equivalence of the flat incremental implementation across diverse
    /// multi-type forces.
    fn reference_focused_rate_vs(attacker: &Force, defender: &Force, profiles: &Profiles) -> i64 {
        let theirs: Vec<(i128, &Profile)> = defender
            .parts
            .iter()
            .filter(|(_, share)| share.hp > 0)
            .filter_map(|(&their_part, share)| {
                Some((i128::from(share.hp), profiles.part(their_part)?))
            })
            .collect();
        let all: i128 = theirs.iter().map(|&(hp, _)| hp).sum();
        if all <= 0 {
            return 0;
        }
        let fire: Vec<Vec<i128>> = attacker
            .parts
            .iter()
            .filter_map(|(&own_part, share)| {
                let own = profiles.part(own_part)?;
                let row: Vec<i128> = theirs
                    .iter()
                    .map(|&(_, their)| {
                        i128::from(outranged_rate(own, their).max(0))
                            * i128::from(share.count.max(0))
                    })
                    .collect();
                row.iter().any(|&dealt| dealt > 0).then_some(row)
            })
            .collect();
        let hit: Vec<bool> = (0..theirs.len())
            .map(|part| fire.iter().any(|row| row[part] > 0))
            .collect();
        let reachable: i128 = theirs
            .iter()
            .zip(&hit)
            .filter(|&(_, &hit)| hit)
            .map(|(&(hp, _), _)| hp)
            .sum();
        if reachable <= 0 {
            return 0;
        }
        let mut left: Vec<i128> = theirs
            .iter()
            .zip(&hit)
            .map(|(&(hp, _), &hit)| if hit { hp * 100 * FIRE_SCALE } else { 0 })
            .collect();
        let mut time: i128 = 0;
        let mut aimed = vec![0_i128; theirs.len()];
        while left.iter().any(|&health| health > 0) {
            let alive = |part: usize| left[part] > 0;
            let total: Vec<i128> = (0..theirs.len())
                .map(|part| {
                    if alive(part) {
                        fire.iter().map(|row| row[part]).sum()
                    } else {
                        0
                    }
                })
                .collect();
            aimed.iter_mut().for_each(|dealt| *dealt = 0);
            for row in &fire {
                let mut best: Option<usize> = None;
                for part in (0..theirs.len()).filter(|&part| alive(part) && row[part] > 0) {
                    if best
                        .is_none_or(|chosen| row[part] * total[chosen] > row[chosen] * total[part])
                    {
                        best = Some(part);
                    }
                }
                if let Some(part) = best {
                    aimed[part] += row[part];
                }
            }
            let Some(step) = (0..theirs.len())
                .filter(|&part| alive(part) && aimed[part] > 0)
                .map(|part| (left[part] + aimed[part] - 1) / aimed[part])
                .min()
            else {
                break;
            };
            for part in 0..theirs.len() {
                left[part] = (left[part] - aimed[part] * step).max(0);
            }
            time += step;
        }
        if time <= 0 {
            return 0;
        }
        let rate = (reachable * FIRE_SCALE * reachable + time * all / 2) / (time * all);
        i64::try_from(rate).unwrap_or(i64::MAX)
    }

    #[test]
    fn incremental_focused_rate_vs_is_bit_exact_across_diverse_forces() {
        let mut ini_str = String::from(
            "[Countries]\n0=Americans\n[Sides]\nGDI=Americans\n[Americans]\nSide=GDI\n\
             [Warheads]\n0=WH0\n1=WH1\n2=WH2\n3=WH3\n\
             [WH0]\nVerses=100%,90%,80%,30%,25%,20%,50%,40%,30%,100%,100%\n\
             [WH1]\nVerses=20%,20%,20%,100%,100%,90%,80%,75%,70%,100%,100%\n\
             [WH2]\nVerses=60%,60%,60%,60%,60%,60%,100%,100%,100%,100%,100%\n\
             [WH3]\nVerses=0%,0%,0%,100%,100%,100%,0%,0%,0%,100%,100%\n\
             [Projectiles]\n0=P_AG\n1=P_AA\n2=P_BOTH\n\
             [P_AG]\nInviso=yes\nAG=yes\nAA=no\n\
             [P_AA]\nInviso=yes\nAG=no\nAA=yes\n\
             [P_BOTH]\nInviso=yes\nAG=yes\nAA=yes\n\
             [VehicleTypes]\n",
        );
        let armors = ["none", "flak", "plate", "light", "medium", "heavy", "wood", "steel"];
        for i in 0..24 {
            ini_str.push_str(&format!("{i}=U{i}\n"));
        }
        for i in 0..24 {
            let wh = format!("WH{}", i % 4);
            let proj = match i % 5 {
                0 => "P_AA",
                1 => "P_BOTH",
                _ => "P_AG",
            };
            let dmg = 20 + (i * 17) % 150;
            let rof = 15 + (i * 11) % 60;
            let range = 4 + (i % 8);
            let hp = 100 + (i * 73) % 700;
            let armor = armors[i % armors.len()];
            let flies = if i % 6 == 0 {
                "Locomotor={92612C46-F71F-11d1-AC9F-006008055BB5}\n"
            } else {
                ""
            };
            ini_str.push_str(&format!(
                "[W{i}]\nDamage={dmg}\nROF={rof}\nRange={range}\nProjectile={proj}\nWarhead={wh}\n\
                 [U{i}]\nStrength={hp}\nCost={}\nArmor={armor}\nPrimary=W{i}\n{flies}",
                200 + i * 100
            ));
        }
        let rules = RuleSet::from_ini(&IniFile::from_str(&ini_str)).unwrap();
        let mut interner = crate::sim::intern::StringInterner::new();
        let ids: Vec<InternedId> = (0..24).map(|i| interner.intern(&format!("U{i}"))).collect();
        let mut profiles = Profiles::new(&interner, &rules);
        profiles.focus_fire = true;

        let mut seed: u64 = 0x5EED_1234_ABCD_9876;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize
        };
        for case in 0..150 {
            let mut a = Force::default();
            let mut b = Force::default();
            let na = 1 + next() % 20;
            let nb = 1 + next() % 20;
            for _ in 0..na {
                let tid = ids[next() % ids.len()];
                let p = profiles.get(tid).unwrap();
                a.add(tid, p, 1 + (next() as i32 % p.hp.max(1)));
            }
            for _ in 0..nb {
                let tid = ids[next() % ids.len()];
                let p = profiles.get(tid).unwrap();
                b.add(tid, p, 1 + (next() as i32 % p.hp.max(1)));
            }
            let fast = a.focused_rate_vs(&b, &profiles);
            let expected = reference_focused_rate_vs(&a, &b, &profiles);
            assert_eq!(fast, expected, "case {case} diverged");
            let fast_rev = b.focused_rate_vs(&a, &profiles);
            let expected_rev = reference_focused_rate_vs(&b, &a, &profiles);
            assert_eq!(fast_rev, expected_rev, "case {case} reverse diverged");
        }
    }
}
