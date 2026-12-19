// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! `Apply_area_damage @ 0x00489280`: the area receivers around an impact,
//! the Ares detonation boundary around them, then the area rocking and bridge
//! damage.
//!
//! Source: `docs/en/ares-generic-warhead.md`; `world_receiver` keeps the
//! receiver transaction and re-exports this entry.

use super::*;

/// Pure `MapClass::DamageArea @ 0x00489280` without Ares
/// `WarheadTypeExt::Detonate` (ripples, `AttachEffect`, `IronCurtain`, `EMP`).
///
/// In `gamemd.exe + Ares 3.0`, `WarheadTypeExt::Detonate` is hooked on
/// `BulletClass::Detonate` (`0x0046920B`) and invoked explicitly by
/// `SW_GenericWarhead::Activate`; direct `MapClass::DamageArea` callers such
/// as `TAction 42` (`DoExplosionAt @ 0x006E2390`) and crate blasts never run
/// `EMPulse::CreateEMPulse` or other `WarheadTypeExt::Detonate` hooks.
pub fn apply_damage_area(
    world: &mut Simulation,
    rules: &RuleSet,
    overlay_registry: Option<&OverlayTypeRegistry>,
    impact: ProjectileCoord,
    damage: i32,
    warhead: &WarheadType,
    affects_tiberium: bool,
    origin: (u64, Option<InternedId>, InternedId),
    effects: &mut FrameEffects<'_>,
) -> AreaDamageApply {
    let mut run = ReceiverRun::default().with_effects(effects);
    let mut pings = Vec::new();
    let (death, crit_active, area_result) = apply_area_damage_in_run(
        world,
        &mut run,
        rules,
        overlay_registry,
        impact,
        damage,
        warhead,
        affects_tiberium,
        origin,
        None,
        &mut pings,
    );
    let navigation = run.finish();
    let receipt = world.absorb_noncombat_damage_effects(rules, death, pings, navigation, effects);
    AreaDamageApply {
        bridge_state_changed: receipt.bridge_state_changed,
        crit_active,
        area_result,
    }
}

/// `Apply_area_damage @ 0x00489280` outside a damage transaction (an
/// anim's landing at `0x00423EAB`, the Psychic Dominator at `0x0053B16B`, a
/// bomb's fuse at `0x006FA712`):
/// the area's receivers around `impact` committed in order, then area rocking
/// (`0x00489B49`) and bridge damage (`0x00489E87`). `origin` is the source object, the source
/// house and the warhead's id.
/// `affects_tiberium` gates only the per-cell Reduce_Tiberium call at
/// `0x00489648..0x00489665` (original gamemd.exe); all other area effects remain active.
pub fn apply_area_damage(
    world: &mut Simulation,
    rules: &RuleSet,
    overlay_registry: Option<&OverlayTypeRegistry>,
    impact: ProjectileCoord,
    damage: i32,
    warhead: &WarheadType,
    affects_tiberium: bool,
    origin: (u64, Option<InternedId>, InternedId),
    effects: &mut FrameEffects<'_>,
) -> AreaDamageApply {
    // Ares `WarheadTypeExt::Detonate` runs this boundary before
    // `MapClass::DamageArea`, so a warhead's own `AttachEffect` - an armour
    // multiplier included - reaches the target for that same strike.
    world.ares_apply_ripples([impact.x, impact.y, impact.z], warhead);
    world.apply_ares_attach_effect_detonation(impact, origin.1, warhead, rules);
    world
        .substrate
        .install_effect_cloaks(world.session.binary_frame(), warhead);
    if damage == 0
        && !crate::sim::combat::combat_aoe::area_damage_enters(
            damage,
            warhead,
            world.session.no_damage(),
            rules.ares(),
        )
    {
        crate::sim::combat::ares_warhead_effects::apply_ares_zero_damage_aftermath_detonation(
            &mut world.substrate,
            &world.interner,
            &world.session,
            &world.fog,
            &world.house_alliances,
            &world.terrain_objects,
            world.map.resolved_terrain.as_ref(),
            impact,
            origin.1,
            warhead,
            rules,
        );
    }
    let mut run = ReceiverRun::default().with_effects(effects);
    let mut pings = Vec::new();
    let (mut death, crit_active, area_result) = apply_area_damage_in_run(
        world,
        &mut run,
        rules,
        overlay_registry,
        impact,
        damage,
        warhead,
        affects_tiberium,
        origin,
        None,
        &mut pings,
    );
    // The curtain grant and EMP follow the receivers: neither changes the
    // damage this strike deals. Ares' curtain branch would deal it again, so
    // the grant passes zero and a curtain warhead bites once.
    world.apply_ares_iron_curtain_detonation(
        &mut run,
        impact,
        origin.1,
        warhead,
        0,
        rules,
        overlay_registry,
        &mut death,
    );
    let emp_source = (origin.0 != crate::sim::combat::RAD_NO_ATTACKER).then_some(origin.0);
    world.apply_ares_emp_detonation(impact, emp_source, origin.1, warhead, rules, run.effects());
    let navigation = run.finish();
    let receipt = world.absorb_noncombat_damage_effects(rules, death, pings, navigation, effects);
    AreaDamageApply {
        bridge_state_changed: receipt.bridge_state_changed,
        crit_active,
        area_result,
    }
}
