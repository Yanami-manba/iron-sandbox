// Modified for IronSandbox (2026-12-18) — GPLv3-only
//! Extracted upgrade-host and prerequisite-satisfaction helpers for `ai_base_building`.

use crate::map::entities::EntityCategory;
use crate::rules::object_type::ObjectType;
use crate::rules::prerequisite::Prerequisite;
use crate::rules::ruleset::RuleSet;
use crate::sim::base_plan::unpack_base_plan_cell;
use crate::sim::entity_store::EntityStore;
use crate::sim::house_state::HouseState;
use crate::sim::houses::Houses;
use crate::sim::intern::{InternedId, StringInterner};
use crate::sim::production::{ProductionCategory, ProductionState};
use crate::sim::world::ObjectSubstrate;

/// Whether `owner` already owns at least one alive, non-limbo, non-dying refinery
/// structure OR currently has a refinery under construction in a Building factory.
pub(crate) fn house_has_live_or_building_refinery(
    entities: &EntityStore,
    interner: &StringInterner,
    production: &ProductionState,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
) -> bool {
    let has_live = houses.get(&owner).is_some_and(|house| {
        house.base_projection().buildings().iter().any(|&id| {
            entities.get(id).is_some_and(|e| {
                e.is_alive()
                    && !e.in_limbo()
                    && !e.death.is_dying()
                    && interner
                        .object_type(e.type_ref(), rules)
                        .is_some_and(|ty| crate::sim::commander_bridge::is_refinery(rules, ty))
            })
        })
    });
    if has_live {
        return true;
    }
    production
        .factories()
        .iter_insertion_ordered()
        .into_iter()
        .any(|factory| {
            factory.owner() == owner
                && factory.category() == ProductionCategory::Building
                && factory
                    .object()
                    .and_then(|obj| interner.object_type(obj.type_id, rules))
                    .is_some_and(|ty| crate::sim::commander_bridge::is_refinery(rules, ty))
        })
}

/// Removes house `owner`'s node `index`
/// ([`crate::sim::base_plan::BasePlanState::remove`]).
pub(super) fn remove_node(houses: &mut Houses, owner: InternedId, index: usize) {
    if let Some(house) = houses.get_mut(&owner) {
        house.base_plan_mut().remove(index);
    }
}

/// A node cell as a map cell. `MapClass::operator[] @ 0x005657A0` answers
/// its empty dummy for a cell off the map, which holds no object and no
/// overlay; a negative word is always off the map.
pub(super) fn map_cell(packed_cell: u32) -> Option<(u16, u16)> {
    let (x, y) = unpack_base_plan_cell(packed_cell);
    Some((u16::try_from(x).ok()?, u16::try_from(y).ok()?))
}

pub(super) fn map_cell_offset(rx: u16, ry: u16, dx: i32, dy: i32) -> Option<(u16, u16)> {
    let x = u16::try_from(i32::from(rx) + dx).ok()?;
    let y = u16::try_from(i32::from(ry) + dy).ok()?;
    Some((x, y))
}

/// Locate an owned, live, non-selling host building with a free upgrade slot
/// for a `PowersUpBuilding=` upgrade type `ty`, returning its top-left cell.
pub(super) fn find_upgrade_host_cell(
    substrate: &ObjectSubstrate,
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    ty: &ObjectType,
) -> Option<(i16, i16)> {
    find_upgrade_host_cell_in(&substrate.entities, interner, houses, rules, owner, ty)
}

pub(crate) fn find_upgrade_host_cell_in(
    entities: &EntityStore,
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    ty: &ObjectType,
) -> Option<(i16, i16)> {
    ty.building_upgrade().host()?;
    let house = houses.get(&owner)?;
    house
        .base_projection()
        .buildings()
        .iter()
        .find_map(|&id| {
            let host = entities.get(id)?;
            if !host.is_alive() || host.in_limbo() || host.constructing_or_selling() {
                return None;
            }
            crate::sim::building_upgrades::can_install_building_upgrade(
                entities, interner, id, ty, owner, rules,
            )
            .then_some((host.position.rx() as i16, host.position.ry() as i16))
        })
}

pub(super) fn house_owns_prereq_entry_for_building(
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    entry: Prerequisite,
) -> bool {
    house_owns_prereq_entry_recursive(interner, rules, house, entry, 0)
}

fn house_owns_prereq_entry_recursive(
    interner: &StringInterner,
    rules: &RuleSet,
    house: &HouseState,
    entry: Prerequisite,
    depth: u8,
) -> bool {
    if depth > 5 {
        return false;
    }
    let owns_building = |index: i32| -> bool {
        rules
            .building_type_at(index)
            .and_then(|b| interner.get(&b.id))
            .is_some_and(|id| house.tracking().active_count(EntityCategory::Structure, id) > 0)
    };
    if let Some(group) = rules.ares_prerequisite_group(entry) {
        return group.members().iter().any(|&member| {
            house_owns_prereq_entry_recursive(interner, rules, house, member, depth + 1)
        }) || group.alternates().iter().any(|alt| {
            interner.get(alt.id()).is_some_and(|id| {
                house
                    .tracking()
                    .owned_count(EntityCategory::from(alt.category()), id)
                    != 0
            })
        });
    }
    match entry {
        Prerequisite::Building(index) => owns_building(index),
        Prerequisite::Group(group) => rules.prerequisite_list(group).iter().any(|&member| {
            house_owns_prereq_entry_recursive(interner, rules, house, member, depth + 1)
        }),
        Prerequisite::GenericGroup(_) => false,
    }
}
