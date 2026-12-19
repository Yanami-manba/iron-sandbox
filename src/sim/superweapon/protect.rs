//! Ares `Type=Protect` (`src/Misc/SWTypes/Protect.cpp`): an Iron Curtain
//! over a rectangle or range with its own duration, sounds and blackout.
//!
//! Installed Ares: Activate `0x10074750`, Initialize `0x10074B60` (Iron
//! Curtain EVA lines, AnimHeight 5, AITargeting IronCurtain, the IronCurtain
//! cursor), LoadFromINI `0x10074C20` (`Protect.Duration`, `.PowerOutage`,
//! `.PlayFadeSoundTime`), GetRange `0x10074AD0` (the type's `SW.Range`, else
//! a 3x3 rectangle) and GetAnim `0x10074A90` (`SW.Animation`, else
//! `IronCurtainInvokeAnim=`, built by the common Launch). The Protect handler
//! also handles the stock Iron Curtain (`HandlesType 0x10074B40`). It is
//! never the Force Shield arm here: Protect_IsForceShield is set only for a
//! redirected `Type=ForceShield`, whose stock owner VERA keeps.
//!
//! Activate on a charged Super, at the target cell's GetCoords: the type's
//! `StartSound=`, then (with a `SpecialSound=`) the fade countdown of
//! duration less `Protect.PlayFadeSoundTime` (default 0), a positive
//! `Protect.PowerOutage` blackout of the owner, then each Techno on the
//! area's cells (`CellClass::GetContent`) once, in UniqueID order
//! (DistinctCollector), skipping an immobilized (`+0x27C`) or warping-out
//! (`+0x270`) one and those `SW.AffectsHouse`/`SW.AffectsTarget` exclude,
//! gets IronCurtain (vt+0x154) with the duration, the owner and force 0.
//! It reports activation even when uncharged.
//!
//! Ledger: the invoke anim's and each curtain receiver's own RNG draws; timer
//! writes of each curtain, the Super's fade countdown and the owner's
//! blackout; the curtain receivers' detach calls (a parasite's ExitUnit).
//! Each curtain's duration scales by the type's `IronCurtain.Modifier` in
//! the Techno curtain (hook 70E2B0, 1004A880; `invulnerability`).

use crate::map::entities::EntityCategory;
use crate::map::resolved_terrain::ResolvedTerrainGrid;
use crate::rules::ruleset::RuleSet;
use crate::rules::superweapon_targeting::{HouseMask, TargetMask};
use crate::rules::superweapon_type::SuperWeaponType;
use crate::sim::entity_store::EntityStore;
use crate::sim::house_diplomacy::HouseAlliances;
use crate::sim::houses::Houses;
use crate::sim::intern::InternedId;
use crate::sim::intern::StringInterner;
use crate::sim::occupancy::CellObjectMember;
use crate::sim::occupancy::OccupancyGrid;
use crate::sim::power_system::PowerStates;
use crate::sim::superweapon::SuperWeapons;
use crate::sim::superweapon::targeting::ares_house_relation;
use crate::sim::terrain_object::TerrainObjectStore;
use crate::sim::world::FrameChannel;
use crate::sim::world::ObjectSubstrate;
use crate::sim::world::SimSoundEvent;
use crate::sim::world::WorldMap;
use crate::sim::world::native_cell_content;

/// Prepared SW_Protect::Activate (`0x10074750`) walk for [`step_target`].
#[must_use = "curtain each target with step_target + apply_call_follow_ups"]
pub(super) struct ProtectLaunch {
    owner: InternedId,
    duration: i32,
    affects_house: HouseMask,
    affects_target: TargetMask,
    targets: Vec<u64>,
}

impl ProtectLaunch {
    pub(super) fn targets(&self) -> &[u64] {
        &self.targets
    }
}

/// SW_Protect::Activate `0x10074750` opening for `owner`'s Super of `sw_type`:
/// checks charge, plays StartSound, arms fade, starts blackout, and collects
/// the UniqueID-ordered candidates for [`step_target`].
pub(super) fn begin_launch(
    occupancy: &OccupancyGrid,
    entities: &EntityStore,
    terrain_objects: &TerrainObjectStore,
    sounds: &mut FrameChannel<SimSoundEvent>,
    houses: &Houses,
    map: &WorldMap,
    power_states: &mut PowerStates,
    super_weapons: &mut SuperWeapons,
    binary_frame: u32,
    rules: &RuleSet,
    owner: InternedId,
    sw_type: InternedId,
    sw: &SuperWeaponType,
    (rx, ry): (u16, u16),
) -> Option<ProtectLaunch> {
    if !super::is_charged(super_weapons, owner, sw_type) {
        return None;
    }
    let metadata = rules.super_weapon_metadata(&sw.id)?;
    let launch = metadata.launch();
    let targeting = metadata.targeting();
    let duration = launch
        .protect_duration()
        .unwrap_or(rules.general.iron_curtain_duration);
    let coords @ [x, y, z] = super::deck_coords(map.resolved_terrain.as_ref(), (rx, ry));
    // 1007479B: StartSound (+0xC4) through VocClass::PlayAt.
    if sw.start_sound.is_some() {
        sounds.emit(SimSoundEvent::SuperWeaponActivation {
            sw_type,
            world: crate::sim::anim_class::AnimWorldCoord { x, y, z },
        });
    }
    // The SpecialSound countdown and its location (Super+0x50/+0x54).
    if sw.special_sound.is_some()
        && let Some(instance) = super_weapons.instance_mut(&owner, &sw_type)
    {
        let fade = launch.protect_fade_sound_time().unwrap_or(0);
        instance.arm_fade(duration.wrapping_sub(fade), coords);
    }
    // HouseClass::CreatePowerOutage (0x0050BC90) for a positive blackout.
    let outage = launch.protect_power_outage().unwrap_or(0);
    if outage > 0 && houses.contains_key(&owner) {
        let frame = binary_frame;
        power_states.house_mut(owner).start_blackout(frame, outage);
    }
    // GetRange10074AD0: the type's SW.Range, else a 3x3 rectangle.
    let range = match launch.range() {
        (width, height) if width < 0.0 && height < 0 => (3.0, 3),
        range => range,
    };
    let targets = area_technos(
        occupancy,
        entities,
        terrain_objects,
        map.resolved_terrain.as_ref(),
        range,
        (rx, ry),
    );
    Some(ProtectLaunch {
        owner,
        duration,
        affects_house: targeting.affects_house(),
        affects_target: targeting.affects_target(),
        targets,
    })
}

/// Apply IronCurtain (vt+0x154) to one collected candidate `id` if still
/// eligible; returns `true` when `curtain_object` ran and the caller must
/// drain follow-ups before checking the next candidate.
pub(super) fn step_target(
    substrate: &mut ObjectSubstrate,
    interner: &mut StringInterner,
    alliances: &HouseAlliances,
    map: &WorldMap,
    binary_frame: u32,
    launch: &ProtectLaunch,
    id: u64,
    rules: &RuleSet,
) -> bool {
    let Some(entity) = substrate.entities.get(id) else {
        return false;
    };
    if entity.chrono_warp_latch() || entity.is_warped_out() {
        return false;
    }
    let relation = ares_house_relation(interner, alliances, launch.owner, entity.owner());
    if !launch.affects_house.intersects(relation)
        || !techno_affected(map.resolved_terrain.as_ref(), entity, launch.affects_target)
    {
        return false;
    }
    let category = entity.category();
    super::iron_curtain::curtain_object(
        substrate,
        interner,
        binary_frame,
        rules,
        id,
        category,
        Some(launch.owner),
        launch.duration,
    );
    true
}

/// Helpers::Alex::for_each_in_rect_or_range over an SWRange, collected by a
/// DistinctCollector: the Technos in the cells' GetContent lists, each once,
/// in UniqueID order. An SWRange that is neither a rectangle nor a radius
/// covers nothing.
pub(super) fn area_technos(
    occupancy: &OccupancyGrid,
    entities: &EntityStore,
    terrain_objects: &TerrainObjectStore,
    terrain: Option<&ResolvedTerrainGrid>,
    range: (f32, i32),
    center: (u16, u16),
) -> Vec<u64> {
    area_technos_with(
        occupancy,
        entities,
        terrain_objects,
        terrain,
        range,
        center,
        false,
    )
}

/// Helpers::Alex::for_each_in_rect_or_spread (the Dominator's,
/// `10037840`): the same rectangle, else for a height of 0 or less the
/// CellSpread of `max(int(width), 0)` when positive.
pub(super) fn area_technos_in_spread(
    occupancy: &OccupancyGrid,
    entities: &EntityStore,
    terrain_objects: &TerrainObjectStore,
    terrain: Option<&ResolvedTerrainGrid>,
    range: (f32, i32),
    center: (u16, u16),
) -> Vec<u64> {
    area_technos_with(
        occupancy,
        entities,
        terrain_objects,
        terrain,
        range,
        center,
        true,
    )
}

fn area_technos_with(
    occupancy: &OccupancyGrid,
    entities: &EntityStore,
    terrain_objects: &TerrainObjectStore,
    resolved_terrain: Option<&ResolvedTerrainGrid>,
    (width, height): (f32, i32),
    center: (u16, u16),
    spread: bool,
) -> Vec<u64> {
    let Some(terrain) = resolved_terrain else {
        return Vec::new();
    };
    let map_w = i64::from(terrain.width());
    let map_h = i64::from(terrain.height());
    if map_w <= 0 || map_h <= 0 || !width.is_finite() {
        return Vec::new();
    }
    let (cx, cy) = (i64::from(center.0 as i16), i64::from(center.1 as i16));
    let mut found = std::collections::BTreeMap::new();
    let mut visit_cell = |x: i32, y: i32| {
        // MapClass::TryGetCellAt: only real cells.
        let crate::sim::cell_rect::CellRef::Real(real) =
            crate::sim::cell_rect::get_cellclass_fallback(Some(terrain), x, y)
        else {
            return;
        };
        for member in native_cell_content(
            occupancy,
            terrain_objects,
            Some(terrain),
            (real.rx, real.ry),
        ) {
            let CellObjectMember::Entity(id) = member else {
                continue;
            };
            if let Some(entity) = entities.get(id) {
                found.entry(entity.native_unique_id()).or_insert(id);
            }
        }
    };

    if spread && !(height > 0 && width >= 1.0) {
        if height <= 0 && width >= 1.0 {
            let band = (width as i64).clamp(0, i64::from(i32::MAX)) as usize;
            for &(dx, dy) in crate::sim::combat::cell_spread::sweep(band) {
                let x = cx.saturating_add(i64::from(dx));
                let y = cy.saturating_add(i64::from(dy));
                if (0..map_w).contains(&x) && (0..map_h).contains(&y) {
                    visit_cell(x as i32, y as i32);
                }
            }
        }
    } else if height > 0 && width >= 1.0 {
        // for_each_in_rect: width x height cells from center - size/2, clipped to map extent.
        let width_i64 = (width as i64).clamp(1, i64::from(i32::MAX));
        let height_i64 = i64::from(height);
        let left = cx.saturating_sub(width_i64 / 2);
        let top = cy.saturating_sub(height_i64 / 2);
        let x0 = left.max(0);
        let x1 = left.saturating_add(width_i64).min(map_w);
        let y0 = top.max(0);
        let y1 = top.saturating_add(height_i64).min(map_h);
        for y in y0..y1 {
            for x in x0..x1 {
                visit_cell(x as i32, y as i32);
            }
        }
    } else if height <= 0 && width >= 0.0 {
        // CellRangeEnumerator: LTRB of range = 2*floor(r+0.99)+1 from
        // center - range/2 to left/top + range (inclusive), kept within the
        // squared cell distance and clipped to map extent.
        let radius = f64::from(width);
        // Any in-map cell `(x, y)` lies in `[0, map_w) x [0, map_h)`, so the
        // furthest reachable in-map distance from `(cx, cy)` on either axis is
        // bounded by `max_reach`. Capping `half_span` at `max_reach` preserves
        // exact circle hits even for off-map centers while preventing `i64`
        // overflow on huge widths.
        let max_reach = cx
            .abs()
            .saturating_add(map_w)
            .max(cy.abs().saturating_add(map_h))
            .saturating_add(2);
        let floored = (radius + 0.99).floor();
        let half_span = if floored >= max_reach as f64 {
            max_reach
        } else {
            floored as i64
        };
        let range = half_span.saturating_mul(2).saturating_add(1);
        let left = cx.saturating_sub(range / 2);
        let top = cy.saturating_sub(range / 2);
        let x0 = left.max(0);
        let x1 = left.saturating_add(range).min(map_w - 1);
        let y0 = top.max(0);
        let y1 = top.saturating_add(range).min(map_h - 1);
        let r2 = radius * radius;
        for y in y0..=y1 {
            let dy = (y - cy) as f64;
            let dy2 = dy * dy;
            if dy2 > r2 {
                continue;
            }
            for x in x0..=x1 {
                let dx = (x - cx) as f64;
                if dx * dx + dy2 <= r2 {
                    visit_cell(x as i32, y as i32);
                }
            }
        }
    }
    found.into_values().collect()
}

/// SWTypeExt::IsTechnoAffected: the Techno's cell must match the land/water
/// bits and its kind the content bits of `SW.AffectsTarget`, each only when
/// the mask names any of them.
pub(super) fn techno_affected(
    resolved_terrain: Option<&ResolvedTerrainGrid>,
    entity: &crate::sim::game_entity::GameEntity,
    allowed: TargetMask,
) -> bool {
    if allowed.intersects(TargetMask::ALL_CELLS) {
        let coords = crate::sim::movement::ground_pose::object_get_coords(entity, resolved_terrain);
        let water = resolved_terrain
            .and_then(|terrain| terrain.cell((coords.x / 256) as u16, (coords.y / 256) as u16))
            .is_some_and(|cell| {
                cell.land_type == crate::rules::terrain_rules::LandType::Water.as_index()
            });
        let needed = if water {
            TargetMask::WATER
        } else {
            TargetMask::LAND
        };
        if !allowed.intersects(needed) {
            return false;
        }
    }
    if allowed.intersects(TargetMask::ALL_CONTENTS) {
        let kind = match entity.category() {
            EntityCategory::Infantry => TargetMask::INFANTRY,
            EntityCategory::Unit | EntityCategory::Aircraft => TargetMask::UNIT,
            EntityCategory::Structure => TargetMask::BUILDING,
        };
        return allowed.intersects(kind);
    }
    true
}

#[cfg(all(test, tests_sim_superweapon))]
mod tests {
    use super::*;
    use crate::rules::ini_parser::IniFile;
    use crate::rules::ruleset::RuleSet;
    use crate::sim::world::Simulation;

    #[test]
    fn area_technos_handles_huge_radius_huge_rect_nonfinite_and_normal_bounds() {
        let ini = crate::sim::arena_fixture::clear_ground_ini(
            "[Countries]\n0=Americans\n[Sides]\nAllied=Americans\n\
             [VehicleTypes]\n0=MTNK\n\
             [MTNK]\nStrength=300\nSpeed=6\nSpeedType=Track\nMovementZone=Normal\n\
             Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}\n",
        );
        let rules = RuleSet::from_ini_with_fixed_art_for_test(&ini, &IniFile::empty()).unwrap();
        let mut sim = Simulation::with_seed(0);
        crate::sim::arena_fixture::flat_arena(&mut sim, &rules);
        let near = sim.spawn_object("MTNK", "Americans", 10, 10, 0, &rules).unwrap();
        let diag = sim.spawn_object("MTNK", "Americans", 11, 11, 0, &rules).unwrap();
        let two_away = sim.spawn_object("MTNK", "Americans", 12, 10, 0, &rules).unwrap();
        let far = sim.spawn_object("MTNK", "Americans", 14, 10, 0, &rules).unwrap();
        let beyond_spread = sim.spawn_object("MTNK", "Americans", 24, 10, 0, &rules).unwrap();

        let query = |terrain: Option<&ResolvedTerrainGrid>,
                     range: (f32, i32),
                     center: (u16, u16),
                     spread: bool| {
            area_technos_with(
                &sim.substrate.occupancy,
                &sim.substrate.entities,
                &sim.terrain_objects,
                terrain,
                range,
                center,
                spread,
            )
        };
        let terrain = sim.map.resolved_terrain.as_ref();

        // Missing terrain with massive rectangle must return empty without allocation.
        assert!(query(None, (65536.0, 65536), (10, 10), false).is_empty());
        // Non-finite widths must return empty cleanly.
        assert!(query(terrain, (f32::INFINITY, 0), (10, 10), false).is_empty());
        assert!(query(terrain, (f32::NAN, 0), (10, 10), false).is_empty());

        // Huge radius (previously panicked in i32 * 2) must cover the whole map safely.
        let huge_radius = query(terrain, (1_073_741_824.0_f32, 0), (10, 10), false);
        assert!(
            huge_radius.contains(&near)
                && huge_radius.contains(&diag)
                && huge_radius.contains(&two_away)
                && huge_radius.contains(&far)
                && huge_radius.contains(&beyond_spread)
        );

        // Huge rectangle (previously materialized 4B Vec entries) must clip to map bounds safely.
        let huge_rect = query(terrain, (65536.0_f32, 65536), (10, 10), false);
        assert!(
            huge_rect.contains(&near)
                && huge_rect.contains(&diag)
                && huge_rect.contains(&two_away)
                && huge_rect.contains(&far)
                && huge_rect.contains(&beyond_spread)
        );

        // Huge spread band must clamp inside cell_spread::sweep (max band 11) and exclude dist 14.
        let huge_spread = query(terrain, (1_073_741_824.0_f32, 0), (10, 10), true);
        assert!(huge_spread.contains(&near) && huge_spread.contains(&far));
        assert!(!huge_spread.contains(&beyond_spread));

        // Exact circle radius boundary: radius 1.5 includes (10,10) and diagonal (11,11) (dist sqrt(2) <= 1.5),
        // excludes (12,10) (dist 2.0 > 1.5); radius 2.0 includes (12,10) and excludes (14,10).
        let r15 = query(terrain, (1.5_f32, 0), (10, 10), false);
        assert!(r15.contains(&near) && r15.contains(&diag));
        assert!(!r15.contains(&two_away) && !r15.contains(&far));

        let r20 = query(terrain, (2.0_f32, 0), (10, 10), false);
        assert!(r20.contains(&near) && r20.contains(&diag) && r20.contains(&two_away));
        assert!(!r20.contains(&far));

        // Off-map center strictly exceeding the old `max_dim * 2` cap: derive from terrain size.
        let t = terrain.unwrap();
        let max_dim = t.width().max(t.height());
        let off_cx = t.width() + max_dim * 2 + 10;
        let hit_radius = (off_cx - 10) as f32;
        let off_map_hit = query(terrain, (hit_radius, 0), (off_cx, 10), false);
        assert!(off_map_hit.contains(&near) && off_map_hit.contains(&far));

        let off_map_edge = query(terrain, (hit_radius - 0.5, 0), (off_cx, 10), false);
        assert!(!off_map_edge.contains(&near) && off_map_edge.contains(&far));
    }
}
