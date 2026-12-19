// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Shared Foot speed inputs and the exact retained native fraction.
use crate::rules::object_type::ObjectType;
use crate::rules::ruleset::RuleSet;
use crate::sim::game_entity::GameEntity;
use crate::sim::intern::StringInterner;
use crate::util::fixed_math::SimFixed;
use crate::util::native_x87::{MaskedX87Chop53 as X, NativeF32Bits, NativeF64Bits};

/// `HouseClass::GetSpeedBonus @ 0x0050C050` as the getter calls it: for the
/// Foot's owner (`Foot+0x21C`) and its type. 1.0 without a type or a House
/// (fixtures), like a constructor-default HouseType.
pub fn owner_speed_bonus(
    houses: &crate::sim::houses::Houses,
    entity: &GameEntity,
    object: Option<&ObjectType>,
) -> NativeF32Bits {
    object
        .zip(houses.get(&entity.owner()))
        .map_or(NativeF32Bits::ONE, |(object, house)| {
            house.speed_bonus(object.category)
        })
}

/// The adjusted type speed of `FootClass::GetCurrentSpeed @ 0x004DB1A0`
/// (stages 1 and 2), in leptons/second, read live: native keeps no order
/// speed and re-queries the getter each Process frame. Like the getter,
/// nothing about the other units ordered with this one enters it.
///
/// No minimum: none of the getter's truncations (`0x004DB1DB`, `0x004DB200`,
/// `0x004DB213`) clamp, so a `Speed=0` type moves at 0. Every retail mover
/// that authors `Speed=` reads at least 1. A fixture whose type the rules
/// lack moves as `Speed=4`.
pub(super) fn adjusted_speed(
    entity: &GameEntity,
    object: Option<&ObjectType>,
    veteran_speed: f64,
    houses: &crate::sim::houses::Houses,
) -> SimFixed {
    crate::sim::combat::veterancy::entity_mover_speed_leptons_per_second(
        entity,
        object,
        object.map_or(4, |object| object.speed),
        veteran_speed,
        owner_speed_bonus(houses, entity, object),
    )
}

/// Foot4DB1A0: truncate adjusted type speed, then apply Foot+578 and truncate.
/// Rust's adjusted input is in leptons/second (house, crate and FASTER already
/// in); native consumes a 15 Hz integer, then multiplies by the complete
/// Foot+578 double before its second truncation.
///
/// UNREACHABLE in skirmish: the getter's last step halves a Unit carrying a
/// CTF flag (`Unit+0x6CC != -1`, `0x004DB21E..0x004DB237`, truncating). Only
/// `UnitClass::AttachFlag @ 0x00740DF0` sets it, through `Flag_Attach_Unit
/// @ 0x004FC060` from `Generate_Random_Units @ 0x00688C02`, gated on
/// Scenario special-flag bit 0x10 (`0x00688BF8`). `SpecialClass::Init @
/// 0x006B8AE0` clears that bit at startup; network setup (`PregameSetup`
/// `0x005E74D4`) keeps it and the map's `[SpecialFlags]` reader
/// (`0x006B8CB0`) never writes it. Only modem setup (`0x005B8B22`, from
/// `CaptureTheFlag=`) or a peer's options event (`0x004C6E59`) set it. Not
/// ported.
pub(crate) fn owner_current_speed_from_native_fraction(
    adjusted_speed_per_second: SimFixed,
    current_speed_fraction: NativeF64Bits,
    ae_speed_multiplier: f64,
) -> i32 {
    let adjusted_type_speed = (adjusted_speed_per_second / SimFixed::from_num(15)).to_num::<i32>();
    let speed = X::ftol_i32_low_masked(X::mul(
        X::load_i32(adjusted_type_speed),
        X::load_f64(current_speed_fraction),
    ));
    // Phobos FootClass_GetMovementSpeed_SpeedMultiplier (0x4DB218, 6 bytes
    // replaced): the final int times the active effects' product, cast by C++.
    crate::sim::attach_effect::scale_i32(speed, ae_speed_multiplier)
}

/// Apply the offline trainer / Armory 2.0 refit speed percentage (`100` = unmodified)
/// to a final per-frame movement speed budget. Returns `speed` untouched whenever
/// `pct == 100` or `speed <= 0` so vanilla / replay / network movement is bit-identical.
#[inline]
pub(crate) fn apply_trainer_refit_speed_pct(speed: i32, pct: u32) -> i32 {
    if pct == 100 || speed <= 0 {
        return speed;
    }
    ((i64::from(speed) * i64::from(pct)) / 100).max(1) as i32
}

/// Apply [`crate::sim::cheats::trainer_refit_speed_pct`] to `speed` when `debug_tools`
/// is supplied (strictly offline-trainer gated).
#[inline]
pub(crate) fn apply_trainer_refit_speed(
    speed: i32,
    debug_tools: Option<&crate::sim::world::gated::DebugTools>,
    entity_id: u64,
    frame: u32,
) -> i32 {
    let Some(debug_tools) = debug_tools else {
        return speed;
    };
    let pct = crate::sim::cheats::trainer_refit_speed_pct(debug_tools, entity_id, frame);
    apply_trainer_refit_speed_pct(speed, pct)
}

/// Fixed-input adapter for older component fixtures; production reads the
/// authoritative double through `owner_current_speed_from_native_fraction`.
#[cfg(any(test, feature = "test-support"))]
pub fn owner_current_speed_from_fraction(
    adjusted_speed_per_second: SimFixed,
    current_speed_fraction: SimFixed,
) -> i32 {
    owner_current_speed_from_native_fraction(
        adjusted_speed_per_second,
        NativeF64Bits::from_bits(current_speed_fraction.to_num::<f64>().to_bits()),
        1.0,
    )
}

/// What the live GetCurrentSpeed reads beyond the owner: its type, through
/// the interner's bound handles, and `VeteranSpeed`. A query that runs every
/// frame for every Foot must not resolve the type by name.
#[derive(Clone, Copy)]
pub struct SpeedRules<'a> {
    rules: &'a RuleSet,
    interner: &'a StringInterner,
    houses: &'a crate::sim::houses::Houses,
}

impl<'a> SpeedRules<'a> {
    pub fn new(
        rules: &'a RuleSet,
        interner: &'a StringInterner,
        houses: &'a crate::sim::houses::Houses,
    ) -> Self {
        Self {
            rules,
            interner,
            houses,
        }
    }

    /// Foot4DB1A0 for `entity`, live.
    pub fn owner_current_speed(self, entity: &GameEntity) -> i32 {
        owner_current_speed(
            entity,
            self.interner.object_type(entity.type_ref(), self.rules),
            self.rules.general.veteran_speed,
            self.houses,
        )
    }
}

/// Foot4DB1A0 for the live owner outside a locomotor's own step: its adjusted
/// type speed and its applied fraction (Foot+578), through the same shared
/// projection the movers use. FireAt's lead reads it (`0x0070BD4C`).
pub fn owner_current_speed(
    entity: &GameEntity,
    object: Option<&ObjectType>,
    veteran_speed: f64,
    houses: &crate::sim::houses::Houses,
) -> i32 {
    owner_current_speed_from_native_fraction(
        adjusted_speed(entity, object, veteran_speed, houses),
        entity.foot_speed.native_applied_fraction(),
        entity.effect_speed_multiplier(),
    )
}

/// `FootClass::GetCurrentSpeed` for a native whole-lepton type speed, with the
/// `Foot+578` fraction forced to 1.0. Phobos' Tunnel speed hook
/// (`TunnelLocomotionClass_ProcessDigging_SlowdownDistance @ 0x72958E`) writes
/// `SubterraneanSpeed` into Type+678, sets `SpeedPercentage=1.0`, calls the
/// getter and restores Type+678. This entry reproduces that one query without
/// mutating the shared type.
pub(crate) fn owner_current_speed_from_type_leptons(
    entity: &GameEntity,
    object: Option<&ObjectType>,
    type_speed_leptons: i32,
    veteran_speed: f64,
    houses: &crate::sim::houses::Houses,
) -> i32 {
    owner_current_speed_from_native_fraction(
        crate::sim::combat::veterancy::entity_mover_speed_leptons_per_second_from_type_leptons(
            entity,
            object,
            type_speed_leptons,
            veteran_speed,
            owner_speed_bonus(houses, entity, object),
        ),
        NativeF64Bits::ONE,
        entity.effect_speed_multiplier(),
    )
}

#[cfg(any(test, feature = "test-support"))]
/// An entity's live GetCurrentSpeed, for tests that observe a step's
/// speed budget.
pub fn current_speed_for_test(
    entities: &crate::sim::entity_store::EntityStore,
    interner: &StringInterner,
    houses: &crate::sim::houses::Houses,
    id: u64,
    rules: &RuleSet,
) -> i32 {
    let entity = entities.get(id).expect("live entity");
    owner_current_speed(
        entity,
        interner.object_type(entity.type_ref(), rules),
        rules.general.veteran_speed,
        houses,
    )
}

#[cfg(all(test, tests_sim_movement))]
mod tests {
    use super::*;

    /// Phobos `FootClass_GetMovementSpeed_SpeedMultiplier` (`0x4DB218`): the
    /// final getter int times the active effects' product, with C++
    /// truncation toward zero.
    #[test]
    fn attach_effect_speed_multiplier_scales_the_final_getter() {
        let adjusted = SimFixed::from_num(30 * 15);
        let fraction = NativeF64Bits::ONE;
        let speed =
            |multiplier| owner_current_speed_from_native_fraction(adjusted, fraction, multiplier);
        assert_eq!(speed(1.0), 30, "identity");
        assert_eq!(speed(1.5), 45);
        assert_eq!(speed(0.55), 16, "16.5 truncates toward zero");
        assert_eq!(speed(0.0), 0);
        assert_eq!(speed(-1.0), -30);
        assert_eq!(speed(f64::NAN), i32::MIN, "C++'s out-of-range/NaN int cast");
    }

    #[test]
    fn trainer_refit_speed_pct_scales_cryo_and_magnetron_and_leaves_vanilla_unchanged() {
        use crate::rules::ini_parser::IniFile;
        use crate::sim::cheats::DebugSessionContext;
        use crate::sim::combat::EntityDamageEvent;
        use crate::sim::house_state::HouseState;
        use crate::sim::world::Simulation;

        assert_eq!(apply_trainer_refit_speed_pct(20, 100), 20);
        assert_eq!(apply_trainer_refit_speed_pct(20, 80), 16);
        assert_eq!(apply_trainer_refit_speed_pct(20, 60), 12);
        assert_eq!(apply_trainer_refit_speed_pct(20, 25), 5);
        assert_eq!(apply_trainer_refit_speed_pct(3, 25), 1, "positive speed floors at 1");
        assert_eq!(apply_trainer_refit_speed_pct(0, 25), 0, "zero speed stays 0");

        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[Countries]\n0=Americans\n1=Soviets\n\
             [InfantryTypes]\n0=E1\n\
             [VehicleTypes]\n0=MTNK\n\
             [Warheads]\n0=AP\n\
             [E1]\nStrength=200\nArmor=none\n\
             [MTNK]\nStrength=1000\nArmor=heavy\n\
             [AP]\nVerses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%\n",
        ))
        .unwrap();
        let mut sim = Simulation::new();
        sim.resolve_type_handles(&rules);
        let americans = sim.interner.intern("Americans");
        let soviets = sim.interner.intern("Soviets");
        sim.houses
            .register(HouseState::new(americans, 0, None, true, 0, 10));
        sim.houses
            .register(HouseState::new(soviets, 1, None, false, 1, 10));
        sim.session.set_current_house_for_test(Some(americans));
        sim.session.set_binary_frame_for_test(10);
        sim.set_debug_session_context(DebugSessionContext::Offline);

        let cryo_inf = sim.spawn_object("E1", "Americans", 5, 5, 0, &rules).unwrap();
        let mag_tank = sim.spawn_object("MTNK", "Americans", 6, 5, 0, &rules).unwrap();
        let enemy = sim.spawn_object("MTNK", "Soviets", 8, 5, 0, &rules).unwrap();
        let wh = sim.interner.intern("AP");

        // Un-debuffed enemy => 100% (unmodified).
        assert_eq!(apply_trainer_refit_speed(20, Some(&sim.debug_tools), enemy, 10), 20);

        // Equip AlliedCryoRefit: 1st hit => 80% (16), 2nd hit => 60% (12), 3rd hit => 25% (5).
        sim.trainer_update_commander_profile(|p| {
            p.armory
                .slot_blueprints
                .insert("allied_cryo".into(), "refit_allied_cryo".into());
        })
        .unwrap();
        let cryo_hit = EntityDamageEvent::area(enemy, 10, 0, cryo_inf, Some(americans), wh);
        sim.commit_noncombat_aoe_hits(&rules, None, &[cryo_hit], &mut Default::default());
        assert_eq!(apply_trainer_refit_speed(20, Some(&sim.debug_tools), enemy, 10), 16);
        sim.commit_noncombat_aoe_hits(&rules, None, &[cryo_hit], &mut Default::default());
        assert_eq!(apply_trainer_refit_speed(20, Some(&sim.debug_tools), enemy, 10), 12);
        sim.commit_noncombat_aoe_hits(&rules, None, &[cryo_hit], &mut Default::default());
        assert_eq!(apply_trainer_refit_speed(20, Some(&sim.debug_tools), enemy, 10), 5);
        // After expiry (10 + 90 = 100): back to 100% unmodified.
        assert_eq!(apply_trainer_refit_speed(20, Some(&sim.debug_tools), enemy, 100), 20);

        // Equip Side3SlowBeamRefit: vehicle hit slows enemy to 60% (12).
        let enemy2 = sim.spawn_object("MTNK", "Soviets", 9, 5, 0, &rules).unwrap();
        sim.trainer_update_commander_profile(|p| {
            p.armory.slot_blueprints.clear();
            p.armory
                .slot_blueprints
                .insert("side3_mbt".into(), "refit_side3_magnetron".into());
        })
        .unwrap();
        let mag_hit = EntityDamageEvent::area(enemy2, 10, 0, mag_tank, Some(americans), wh);
        sim.commit_noncombat_aoe_hits(&rules, None, &[mag_hit], &mut Default::default());
        assert_eq!(apply_trainer_refit_speed(20, Some(&sim.debug_tools), enemy2, 10), 12);

        // Network context => strictly unmodified.
        sim.set_debug_session_context(DebugSessionContext::Network);
        assert_eq!(apply_trainer_refit_speed(20, Some(&sim.debug_tools), enemy2, 10), 20);
    }

    /// Physical Battle rules in authored legal ground/water arenas. Actual
    /// construction, Move and full frames supply the complete braking history.
    #[test]
    #[ignore = "slow; CI runs it"]
    fn retail_track_moves_preserve_native_braking_and_paid_budget() {
        use crate::sim::command::Command;
        use crate::sim::movement::track_process::TrackFamily;
        use crate::util::native_x87::NativeF64Bits;
        let Some(retail) =
            crate::rules::retail_ini_fixture::retail_battle_rules_for_map("XMP03T4.MAP")
        else {
            return;
        };
        let rules = retail.rules;
        'scenario: for (kind, family) in [("APOC", TrackFamily::Drive), ("SUB", TrackFamily::Ship)]
        {
            let object = rules.object(kind).unwrap();
            assert_eq!(object.speed, 4);
            assert_eq!(object.decel_factor.bits(), 0x3f60_624d_d2f1_a9fc);
            assert_eq!(object.slowdown_distance, 500);
            let mut sim = if family == TrackFamily::Ship {
                crate::sim::arena_fixture::rival_water_arena(&rules, 43710, 64)
            } else {
                crate::sim::arena_fixture::rival_arena_with_size(&rules, 43710, 64)
            };
            crate::sim::world::intern_rule_type_ids(&mut sim.interner, &rules);
            sim.resolve_type_handles(&rules);
            sim.session.game_options_mut_for_test().short_game = false;
            let owner = sim.interner.get("Americans").unwrap();
            sim.session.set_current_house_for_test(Some(owner));
            let actor = sim
                .spawn_object(kind, "Americans", 12, 12, 0, &rules)
                .unwrap();
            assert!(sim.apply_command(
                "Americans",
                &Command::Move {
                    entity_id: actor,
                    target_rx: 40,
                    target_ry: 12,
                },
                Some(&rules)
            ));
            let mut full_speed = false;
            let mut brakes = 0;
            for _ in 0..1500 {
                let entity = sim.entities().get(actor).unwrap();
                let before = entity.foot_speed.applied_fraction().to_bits();
                let prior = entity.locomotor.as_ref().unwrap().track_progress(family);
                let head = entity.locomotor.as_ref().unwrap().track_head(family);
                let commands = sim.take_due_commands();
                sim.advance_app_frame(
                    &commands,
                    &rules,
                    33,
                    crate::sim::world::TickLane::Ordinary,
                    &mut Default::default(),
                )
                .unwrap();
                let entity = sim.entities().get(actor).unwrap();
                let applied = entity.foot_speed.applied_fraction().to_bits();
                let loco = entity.locomotor.as_ref().unwrap();
                let target = loco.track_target_fraction_native(family).unwrap();
                if before == 65536 {
                    full_speed = true;
                }
                // This range only identifies the five uninterrupted visits in
                // both the old fixed code and the exact native implementation.
                if full_speed
                    && target == NativeF64Bits::ONE
                    && (1308..=1312).contains(&(before - applied))
                {
                    assert!(loco.track_progress(family).unwrap().turn_index() < 64);
                    brakes += 1;
                } else if brakes > 0 && before != applied {
                    brakes = 0;
                    full_speed = applied == 65536;
                }
                if brakes == 5 {
                    assert_eq!(
                        entity.foot_speed.native_applied_fraction().bits(),
                        0x3fec_cccc_cccc_cccc,
                        "{kind} exact fifth brake"
                    );
                    assert_eq!(
                        super::SpeedRules::new(&rules, &sim.interner, &sim.houses)
                            .owner_current_speed(entity),
                        8,
                        "{kind} getter"
                    );
                    let before = prior.unwrap();
                    let after = loco.track_progress(family).unwrap();
                    assert_eq!(loco.track_head(family), head, "{kind} paid segment");
                    assert_eq!(after.turn_index(), before.turn_index());
                    assert_eq!(after.reversed(), before.reversed());
                    assert_eq!(
                        7 * (after.cursor() - before.cursor()) + after.residual()
                            - before.residual(),
                        8,
                        "{kind} native budget must reach the paid track cursor"
                    );
                    continue 'scenario;
                }
            }
            panic!("ordinary {kind} Move never produced the full-speed braking history");
        }
    }
    /// The retail movers `adjusted_speed`'s missing minimum can reach: every
    /// registered infantry, vehicle and aircraft type whose `Speed=` reads
    /// below 1 through the production reader. They are exactly the five
    /// registry entries that author no `Speed=` (the Visceroids come from
    /// `[General]`; `[DeathDummy]` authors only a weapon), so no authored
    /// retail mover saw the former 25-lepton floor or `.max(1)` clamps.
    #[test]
    fn retail_movers_below_speed_one_author_no_speed() {
        let Some(ini) = crate::rules::retail_ini_fixture::retail_ini("rulesmd.ini") else {
            return;
        };
        let rules =
            crate::rules::retail_ini_fixture::retail_rulesmd_rules().expect("retail rulesmd.ini");
        let slow: Vec<&str> = rules
            .infantry_ids
            .iter()
            .chain(&rules.vehicle_ids)
            .chain(&rules.aircraft_ids)
            .filter(|id| rules.object(id).is_none_or(|object| object.speed < 1))
            .map(String::as_str)
            .collect();
        assert_eq!(
            slow,
            ["DeathDummy", "YDUM", "VISC_LRG", "VISC_SML", "APACHE"]
        );
        assert!(slow.iter().all(|id| {
            ini.section(id)
                .is_none_or(|section| !section.is_present("Speed"))
        }));
    }

    /// `HouseClass::GetSpeedBonus` reaches the live getter through the
    /// owner's House: `SpeedUnitsMult=1.5` turns MTNK's type speed 17 into
    /// ftol(25.5) = 25, and `SpeedInfantryMult=3` turns E1's 10 into 30; each
    /// key applies only to its WhatAmI (`0x0050C050`).
    #[test]
    fn owner_house_speed_bonus_reaches_the_live_getter() {
        use crate::rules::ini_parser::IniFile;
        use crate::sim::house_state::HouseState;
        use crate::sim::intern::{test_intern, test_interner};
        let rules = crate::rules::ruleset::RuleSet::from_ini(&IniFile::from_str(
            "[Countries]\n0=Americans\n[Americans]\nSpeedUnitsMult=1.5\nSpeedInfantryMult=3\n\
             [VehicleTypes]\n0=MTNK\n[MTNK]\nSpeed=7\n\
             [InfantryTypes]\n0=E1\n[E1]\nSpeed=4\n",
        ))
        .unwrap();
        let mut mtnk =
            crate::sim::game_entity::GameEntity::test_default(1, "MTNK", "Americans", 0, 0);
        mtnk.foot_speed
            .set_speed_fraction(crate::util::fixed_math::SIM_ONE);
        let americans = test_intern("Americans");
        let mut house = HouseState::new(americans, 0, None, false, 0, 10);
        house.project_country_mults(&rules, &test_interner());
        let houses = [house].into_iter().collect::<crate::sim::houses::Houses>();
        let speed = |houses| super::owner_current_speed(&mtnk, rules.object("MTNK"), 1.0, houses);
        let no_houses = crate::sim::houses::Houses::default();
        assert_eq!(speed(&no_houses), 17);
        assert_eq!(speed(&houses), 25);
        let mut e1 = crate::sim::game_entity::GameEntity::test_default(2, "E1", "Americans", 0, 0);
        e1.foot_speed
            .set_speed_fraction(crate::util::fixed_math::SIM_ONE);
        assert_eq!(
            super::owner_current_speed(&e1, rules.object("E1"), 1.0, &houses),
            30
        );
    }

    /// The getter rows of `tools/spatial_oracle/track_speed_native.json`
    /// (Foot `0x004DB1A0` executed with House `0x0050C050`) through the
    /// production stages: [`current_type_speed`] for house, crate and FASTER,
    /// the Foot+578 store, then [`owner_current_speed_from_native_fraction`].
    ///
    /// Not compared: a type speed outside 0..=255, which TechnoType's reader
    /// never stores (`0x0071465F..0x0071469F` clamps), and a fraction the
    /// setter `0x004D3710` never stores (negative). A CTF flag carrier's row
    /// takes the native halving here: production does not port it (dormant,
    /// see [`owner_current_speed_from_native_fraction`]). All admitted rows
    /// compare exactly, including the former 0.2 projection disagreements.
    ///
    /// [`current_type_speed`]: crate::sim::combat::veterancy::current_type_speed
    #[test]
    fn getter_matches_original_rows_exactly() {
        use super::{SimFixed, owner_current_speed_from_native_fraction};
        use crate::sim::components::FootSpeedState;
        use crate::util::native_x87::{NativeF32Bits, NativeF64Bits};
        let corpus: serde_json::Value = serde_json::from_str(crate::test_fixture::text(
            "tools/spatial_oracle/track_speed_native.json",
        ))
        .unwrap();
        let bits64 = |value: &serde_json::Value| {
            NativeF64Bits::from_bits(u64::from_str_radix(value.as_str().unwrap(), 16).unwrap())
        };
        let mut compared = 0;
        for case in corpus["getters"].as_array().unwrap() {
            let input = &case["input"];
            let raw = input["raw"].as_i64().unwrap() as i32;
            let applied = bits64(&input["applied_bits"]);
            if !(0..=255).contains(&raw)
                || FootSpeedState::stored_speed_fraction(applied) != applied
            {
                continue;
            }
            let type_speed = crate::sim::combat::veterancy::current_type_speed(
                raw,
                NativeF32Bits::from_bits(
                    u32::from_str_radix(input["house_bits"].as_str().unwrap(), 16).unwrap(),
                ),
                bits64(&input["crate_bits"]),
                input["faster"]
                    .as_bool()
                    .unwrap()
                    .then(|| f64::from_bits(bits64(&input["veteran_bits"]).bits())),
            );
            let mut owner = FootSpeedState::default();
            owner.set_speed_fraction_native_bits(applied.bits());
            let mut speed = owner_current_speed_from_native_fraction(
                SimFixed::from_num(type_speed * 15),
                owner.native_applied_fraction(),
                1.0,
            );
            if input["flag_owner"].as_i64().unwrap() != -1 {
                speed /= 2;
            }
            let native = case["output"].as_i64().unwrap() as i32;
            assert_eq!(speed, native, "getter {input}");
            compared += 1;
        }
        assert_eq!(compared, 61);
    }
}
