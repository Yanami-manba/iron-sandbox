// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! The computer's base defense choice: `HouseClass::AI_ChooseNextProduction
//! @ 0x00506EF0`, which `AI_Choose_Building` (`sim::ai_base_building`) calls
//! for a `-1` node, or a `WallTower=` node without a cell, when its wall draw
//! builds no walls (`0x004FE633`).
//!
//! Without a perimeter vector, as every VERA plan is (module residual):
//! - Coverage (`0x005070D5..0x0050722F`): each building of the house
//!   (`HouseClass+0x6C`, in order) off the plan centre (`+0x5750`) whose
//!   `AntiAirValue=`, `AntiArmorValue=` and `AntiInfantryValue=` (BuildingClass
//!   `vt+0x2D4`, `+0x2D8`, `+0x2DC`) sum above zero adds them to its quadrant
//!   ([`quadrant`]) and spreads each into its own grid over the house's
//!   reserved bounds (`+0x5754`, [`CoverageGrid::spread`]).
//! - The weakest quadrant (`0x00507236..0x0050727B`): the first whose three
//!   sums total least, below 999999.
//! - The threat (`AI_UpdateEnemyThreatRatios @ 0x00508150`,
//!   [`threat_ratios`]): the designated enemy's (`+0x5600`) force values
//!   (`house_tracking`), each moved by a draw within
//!   `AIForcePredictionFudge=` percent, as shares of their total.
//! - The category (`0x0050738C..0x00507494`): each threat share less the
//!   weakest quadrant's share of that value (x87, 53-bit chop, stored as
//!   floats); air when its gap is the largest, else armor when its gap exceeds
//!   infantry's, else infantry.
//! - The candidates ([`DefenseChoice::candidates`], `0x00507B80`,
//!   `0x00507D70`, `0x00507F60`): the side's `[AI] *BaseDefenses=` list, last
//!   to first. An empty category falls back to armor, infantry, then air; with
//!   none the choice fails (`0x00507499..0x00507519`).
//! - The pick: a single candidate, else a `RandomRanged(1, total)` draw over
//!   the category values (`0x00507759`), cumulative (unsigned).
//! - The site: `FindBaseBuildingSite` with the defense key and twice the
//!   weakest quadrant (`0x00507A0B..0x00507A20`, `sim::ai_base_site`), for the
//!   node's own type when it has one (the WallTower), else the pick. No site
//!   fails the choice.
//! - The writes ([`crate::sim::base_plan::BasePlanState::place_defense`],
//!   `0x00507A4C..0x00507B7B`).
//!
//! Original RA2 (`-ra2`, [`RuleSet::ra2`]) plays game.exe's
//! `AI_ChooseNextProduction @ 0x004F1190` instead, the same body but for:
//! - the values: those game.exe derives from each base defense's Primary
//!   weapon (`0x0045EAA0`, after every Rules pass, `native_processing::ra2_base_defense`);
//! - the coverage values: each building's getter (`0x00451710`,
//!   `0x00451760`, `0x004517B0`, [`Category::building_value`]) reads its
//!   type's value when positive, else the first of its three upgrades'
//!   positive values, else 0;
//! - the threat: a third each, stored at `0x004F1541..0x004F154D` with no
//!   force values and no draws;
//! - the candidates (`0x004F1E50`, `0x004F1FF0`, `0x004F2190`): every
//!   BuildingType, first to last, under the same four tests;
//! - the pick's weights: each category value plus `10000 / Cost_Of(house)`
//!   (signed `IDIV`, `0x004F197E..0x004F19BD`).
//!
//! The grids, the threat shares (`+0x1609C..+0x160A4`, which only this call
//! writes before reading) and the grid pointer (`+0x16060`, cleared on every
//! return at `0x0050754F`) live only for the call.
//!
//! Evidence: instruction reading, and native execution
//! (`tools/ai_base_defense_oracle.py`, compared in `ai_base_defense_tests.rs`)
//! of the spread, the key, the threat shares with their draws, and 57 whole
//! choices with the draws and the site search call.
//!
//! RESIDUALS:
//! - The separate defense-cell vector (`HouseClass+0x5738`, passed when
//!   `+0x5748` is positive, `0x004FE61D..0x004FE62F`) is not ported. It is
//!   distinct from the primary reservation perimeter+5720. ScanBasePerimeter
//!   5082C0 appends wall/gate plan nodes, not cells to either vector.
//!   Trigger: loading positive defense cells (BaseLoad42EFFC..42F038);
//!   a fresh gameplay producer remains unestablished. Effect: VERA searches
//!   a site instead of consuming a supplied cell from the weakest quadrant.
//! - Native reads VERA defines, none reachable with retail rules: a quadrant
//!   total of 999999 or more in all four quadrants leaves the weakest at -1,
//!   whose sums are read from the stack (VERA reads 0); the fudge vector is
//!   indexed unchecked by the difficulty (VERA reads 0 past its end); a key
//!   cell outside the grid buffer reads the heap around it (VERA reads 0;
//!   the perimeter lies in the reserved bounds unless a reservation started
//!   at row or column 0, which the bounds writer mistakes for unset); the
//!   WallTower's successor is read past the node count (VERA writes nothing
//!   there, nor is anything past the count ever read). A negative grid size
//!   fails the allocation natively (VERA: an empty grid).
//! - RA2: a candidate whose `Cost_Of` is 0 divides by zero natively
//!   (`0x004F198C`, a crash); VERA adds no cost weight for it. game.exe's
//!   `Cost_Of` (`0x00458A70` over `0x006DAD30`) scales by the country factor
//!   alone (`0x004F5960`), while VERA's shared `RuleSet::cost_of` also takes
//!   the FactoryPlant factor; retail RA2 rules have no FactoryPlant, so the
//!   two agree there.

use crate::map::resolved_terrain::ResolvedTerrainGrid;
use crate::rules::object_type::{ObjectCategory, ObjectType};
use crate::rules::ruleset::{HouseCostFactors, RuleSet};
use crate::sim::ai_buildable::owner_allows;
use crate::sim::base_plan::pack_base_plan_cell;
use crate::sim::base_plan_generation::prerequisites_satisfied;
use crate::sim::cell_rect::CellReservationGrid;
use crate::sim::cell_rect::PlayfieldBounds;
use crate::sim::entity_store::EntityStore;
use crate::sim::house_tracking::ForceValues;
use crate::sim::houses::Houses;
use crate::sim::intern::InternedId;
use crate::sim::intern::StringInterner;
use crate::sim::occupancy::OccupancyGrid;
use crate::sim::occupancy::RawCellOccupationGrid;
use crate::sim::overlay_grid::OverlayGrid;
use crate::sim::pathfinding::PathGrid;
use crate::sim::pathfinding::zone_map::ZoneGrid;
use crate::sim::rng::SimRng;
use crate::sim::scenario_session::ScenarioSession;
use crate::sim::terrain_object::TerrainObjectStore;
#[cfg(all(test, tests_sim_a_b))]
use crate::sim::world::Simulation;
use crate::sim::world::TypeTechLevels;
use crate::sim::world::gated::DebugTools;
use crate::util::direction_tables::{facing16_from_delta, round_facing16_to_8};
use crate::util::native_x87::{
    MaskedX87Chop53 as X87, MaskedX87Ordering, MaskedX87Value, NativeF32Bits, NativeF64Bits,
    X87Chop53, sqrt_approx_f32,
};

/// The float the threat shares take without an enemy or forces
/// (`0x0050826C`, 0.33).
const THIRD: NativeF32Bits = NativeF32Bits::from_bits(0x3EA8_F5C3);
/// `[0x007EAAE0]`, the float 0.01 that scales the fudge percent.
const PERCENT: NativeF32Bits = NativeF32Bits::from_bits(0x3C23_D70A);
/// What `0x00508150` adds to each enemy force value (`0x0050818E`).
const FORCE_FLOOR: i32 = 3000;

/// The three defense values, in the order the grids and lists take them.
/// In RA2 they are the values game.exe derives (`+0x11D8..+0x11E0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Category {
    /// `AntiAirValue=` (`+0x1524`, `vt+0x2D4`, list `0x00507B80`).
    Air,
    /// `AntiArmorValue=` (`+0x1528`, `vt+0x2D8`, list `0x00507D70`).
    Armor,
    /// `AntiInfantryValue=` (`+0x152C`, `vt+0x2DC`, list `0x00507F60`).
    Infantry,
}

impl Category {
    const ALL: [Self; 3] = [Self::Air, Self::Armor, Self::Infantry];

    fn value(self, ty: &ObjectType) -> i32 {
        match self {
            Self::Air => ty.anti_air_value,
            Self::Armor => ty.anti_armor_value,
            Self::Infantry => ty.anti_infantry_value,
        }
    }

    /// The value the coverage pass reads for `building`: in YR its type's
    /// (`0x00459870`, `0x00459880`, `0x00459890`); in RA2 game.exe's getters
    /// (`0x00451710`, `0x00451760`, `0x004517B0`) keep the type's only when
    /// above 0, else take the first upgrade slot (`BuildingClass+0x4C0`, all
    /// three, holes skipped) whose value is above 0, else 0.
    fn building_value(self, building: &CoverBuilding, ra2: bool) -> i32 {
        let value = self.value(building.ty);
        if !ra2 || value > 0 {
            return value;
        }
        building
            .upgrades
            .iter()
            .flatten()
            .map(|upgrade| self.value(upgrade))
            .find(|&value| value > 0)
            .unwrap_or(0)
    }
}

/// One building of the house as the coverage pass reads it.
#[derive(Clone, Copy)]
pub(crate) struct CoverBuilding<'r> {
    /// Its cell (`vt+0x1B8`).
    pub cell: (i16, i16),
    pub ty: &'r ObjectType,
    /// Its upgrade types (`BuildingClass+0x5EC`, game.exe `+0x4C0`), holes
    /// and retained types as
    /// [`crate::sim::building_upgrades::BuildingUpgrades::types`] keeps them.
    pub upgrades: [Option<&'r ObjectType>; 3],
}

impl<'r> CoverBuilding<'r> {
    /// A building without upgrades.
    #[cfg(all(test, tests_sim_a_b))]
    pub(crate) fn plain(cell: (i16, i16), ty: &'r ObjectType) -> Self {
        Self {
            cell,
            ty,
            upgrades: [None; 3],
        }
    }
}

/// One coverage grid over the house's reserved bounds (`HouseClass+0x5754`
/// left, top, width, height), zeroed for each choice
/// (`0x00506F65..0x00506FDD`).
pub(crate) struct CoverageGrid {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    cells: Vec<i32>,
}

impl CoverageGrid {
    pub(crate) fn new((left, top, width, height): (i32, i32, i32, i32)) -> Self {
        const MAX_COVERAGE_GRID_CELLS: usize = 1_048_576;
        let valid_count = usize::try_from(width)
            .ok()
            .zip(usize::try_from(height).ok())
            .and_then(|(w, h)| w.checked_mul(h))
            .filter(|&count| count > 0 && count <= MAX_COVERAGE_GRID_CELLS);
        let Some(count) = valid_count else {
            return Self {
                left,
                top,
                width: 0,
                height: 0,
                cells: Vec::new(),
            };
        };
        Self {
            left,
            top,
            width,
            height,
            cells: vec![0; count],
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn cells(&self) -> &[i32] {
        &self.cells
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn cells_mut(&mut self) -> &mut [i32] {
        &mut self.cells
    }

    /// `HouseClass @ 0x00506D50`: spread `value` (1 when not positive) from
    /// the building at `cell` over the grid cells within its 13x13 window
    /// whose `Sqrt_Approx` distance is below 6, each taking
    /// `ftol(value / ((max(distance, 1) - 1) * 0.1 + 1) + cell)`.
    pub(crate) fn spread(&mut self, cell: (i16, i16), value: i32) {
        if self.width <= 0 || self.height <= 0 || self.cells.is_empty() {
            return;
        }
        let value = if value > 0 { value } else { 1 };
        let one = X87::load_f64(NativeF64Bits::ONE);
        let six = X87::load_f64(NativeF64Bits::from_bits(0x4018_0000_0000_0000));
        let tenth = X87::load_f64(NativeF64Bits::from_bits(0x3FB9_9999_9999_999A));
        let (x, y) = (i32::from(cell.0), i32::from(cell.1));
        let x_start = (x - 6).max(self.left);
        let x_end = self.left.saturating_add(self.width).min(x + 6);
        let y_start = (y - 6).max(self.top);
        let y_end = self.top.saturating_add(self.height).min(y + 6);
        for row in y_start..y_end {
            let dy = row - y;
            for column in x_start..x_end {
                let dx = column - x;
                let squared = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
                let root = sqrt_approx_f32(X87Chop53::load_i32(squared))
                    .expect("a squared window distance is a small finite value");
                let distance = X87::load_f32(root);
                if X87::compare(distance, six) != MaskedX87Ordering::Less {
                    continue;
                }
                let distance = if X87::compare(distance, one) == MaskedX87Ordering::Less {
                    one
                } else {
                    distance
                };
                let falloff = X87::add(X87::mul(X87::sub(distance, one), tenth), one);
                let Some(index) = usize::try_from(row - self.top)
                    .ok()
                    .zip(usize::try_from(self.width).ok())
                    .and_then(|(r, w)| r.checked_mul(w))
                    .and_then(|base| {
                        usize::try_from(column - self.left)
                            .ok()
                            .and_then(|c| base.checked_add(c))
                    })
                else {
                    continue;
                };
                let Some(slot) = self.cells.get_mut(index) else {
                    continue;
                };
                let sum = X87::add(
                    X87::div(X87::load_i32(value), falloff),
                    X87::load_i32(*slot),
                );
                *slot = X87::ftol_i32_low_masked(sum);
            }
        }
    }

    /// The defense key `0x00505FD0` for the perimeter cell at `index`:
    /// `index + 1000 * ((coverage << 7) + turn)`, where `turn` is 0 for
    /// argument -1, else the distance (of 256 steps around, folded to at
    /// most 128) between the cell's direction from `center` and the
    /// argument's (`argument * 32`).
    pub(crate) fn key(
        &self,
        index: i32,
        cell: (i16, i16),
        center: (i16, i16),
        argument: i32,
    ) -> i32 {
        let coverage = self.value_at(cell);
        let turn = if argument == -1 {
            0
        } else {
            let dx = i32::from(cell.0) - i32::from(center.0);
            let dy = i32::from(cell.1) - i32::from(center.1);
            let direction = i32::from(round_facing16_to_8(facing16_from_delta(dx, dy)));
            let turn = argument
                .wrapping_shl(5)
                .wrapping_sub(direction)
                .wrapping_abs();
            if turn >= 0x80 { 0xFF - turn } else { turn }
        };
        index.wrapping_add(
            coverage
                .wrapping_shl(7)
                .wrapping_add(turn)
                .wrapping_mul(1000),
        )
    }

    /// The key's unchecked read `(y - top) * width - left + x`
    /// (`0x00505FDA..0x00506002`); outside the buffer, 0 (module residual).
    fn value_at(&self, cell: (i16, i16)) -> i32 {
        let index = (i32::from(cell.1) - self.top)
            .wrapping_mul(self.width)
            .wrapping_sub(self.left)
            .wrapping_add(i32::from(cell.0));
        usize::try_from(index)
            .ok()
            .and_then(|index| self.cells.get(index))
            .copied()
            .unwrap_or(0)
    }
}

/// The quadrant of a building `delta` cells from the plan centre: its native
/// facing (`atan2` of `-dy, dx` through `0x004CAE30`, as `DirStruct`), in
/// four steps (`0x00507168..0x0050717B`).
pub(crate) fn quadrant(delta: (i16, i16)) -> usize {
    let facing = u32::from(facing16_from_delta(i32::from(delta.0), i32::from(delta.1)));
    ((((facing >> 13) + 1) >> 1) & 3) as usize
}

/// The threat shares `AI_UpdateEnemyThreatRatios` stores (`+0x1609C`
/// vehicles, `+0x160A0` air, `+0x160A4` infantry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ThreatRatios {
    pub vehicles: NativeF32Bits,
    pub air: NativeF32Bits,
    pub infantry: NativeF32Bits,
}

/// `HouseClass::AI_UpdateEnemyThreatRatios @ 0x00508150`: without an enemy a
/// third each; otherwise each of the enemy's air, vehicle and infantry values
/// plus 3000, in that order, moved by `RandomRanged(-r, r)` with
/// `r = ftol(fudge * 0.01f * value)`, as its share of their sum (a third each
/// when the sum is not positive).
pub(crate) fn threat_ratios(
    enemy: Option<ForceValues>,
    fudge: i32,
    mut draw: impl FnMut(i32, i32) -> i32,
) -> ThreatRatios {
    let thirds = ThreatRatios {
        vehicles: THIRD,
        air: THIRD,
        infantry: THIRD,
    };
    let Some(enemy) = enemy else {
        return thirds;
    };
    let mut air = enemy.air.wrapping_add(FORCE_FLOOR);
    let mut vehicles = enemy.vehicles.wrapping_add(FORCE_FLOOR);
    let mut infantry = enemy.infantry.wrapping_add(FORCE_FLOOR);
    for value in [&mut air, &mut vehicles, &mut infantry] {
        let range = X87::ftol_i32_low_masked(X87::mul(
            X87::mul(X87::load_i32(fudge), X87::load_f32(PERCENT)),
            X87::load_i32(*value),
        ));
        *value = value.wrapping_add(draw(range.wrapping_neg(), range));
    }
    let total = air.wrapping_add(vehicles).wrapping_add(infantry);
    if total <= 0 {
        return thirds;
    }
    let share = |value: i32| {
        X87::store_f32_masked_chop(X87::div(X87::load_i32(value), X87::load_i32(total)))
    };
    ThreatRatios {
        vehicles: share(vehicles),
        air: share(air),
        infantry: share(infantry),
    }
}

/// A House's inputs to one choice.
pub(crate) struct DefenseChoice<'r> {
    pub rules: &'r RuleSet,
    /// `HouseClass+0x5750`, the plan centre.
    pub center: (i16, i16),
    /// `HouseClass+0x5754..+0x5760`.
    pub bounds: (i32, i32, i32, i32),
    /// `HouseClass+0x6C`: each building's cell, type and upgrades.
    pub buildings: Vec<CoverBuilding<'r>>,
    /// `1 << FindIndexOfName(HouseTypeClass+0x98)` (`0x00507B92`); retail
    /// leaves every country's `ParentCountry=` at its own name.
    pub country_bit: u32,
    /// `HouseClass+0x1D4`.
    pub tech_level: i32,
    /// The types the candidate lists walk, in their order, each with its
    /// TechLevel ([`Self::candidate_pool`]). Gathered from the sole live type
    /// owner before this call's RNG draws; rebuilt for every choice, so no
    /// trigger needs to invalidate a cache.
    candidates: Vec<(&'r ObjectType, i32)>,
    /// The house's cost factors, for RA2's `Cost_Of` weights.
    pub cost_factors: Option<HouseCostFactors>,
    /// The enemy's force values; `None` for `+0x5600 == -1`.
    pub enemy: Option<ForceValues>,
    /// `AIForcePredictionFudge=` at the house's difficulty (`+0x184`).
    pub fudge: i32,
    /// The node's type: -1, or the `WallTower=` index.
    pub node_type: i32,
}

/// What the choice settled before its site search.
pub(crate) struct DefensePick<'r> {
    /// The chosen base defense.
    pub defense: &'r ObjectType,
    /// The BuildingType the site is sought for: the node's own for a
    /// WallTower node, else the defense (`0x005077DA..0x005077F7`).
    pub place: &'r ObjectType,
    /// The chosen category's grid, which the defense key reads.
    pub grid: CoverageGrid,
    /// The key's argument: twice the weakest quadrant.
    pub argument: i32,
}

impl<'r> DefenseChoice<'r> {
    /// The inputs of house `owner` for its node at `index`.
    /// `AI_ChooseNextProduction @ 0x00506EF0` reads each building's cell through
    /// `vt+0x1B8` in its coverage pass (`0x005070D5..0x0050722F`).
    fn of_house(
        entities: &EntityStore,
        interner: &StringInterner,
        type_tech_levels: &TypeTechLevels,
        houses: &Houses,
        rules: &'r RuleSet,
        owner: InternedId,
        index: usize,
    ) -> Option<Self> {
        let house = houses.get(&owner)?;
        let node_type = house.base_plan().nodes().get(index)?.type_or_control;
        let buildings = house
            .base_projection()
            .buildings()
            .iter()
            .filter_map(|&id| {
                let building = entities.get(id)?;
                let ty = interner.object_type(building.type_ref(), rules)?;
                let upgrades = building.building_upgrades().types().map(|upgrade| {
                    upgrade.and_then(|upgrade| {
                        interner.object_type_in_category(upgrade, ObjectCategory::Building, rules)
                    })
                });
                Some(CoverBuilding {
                    cell: (building.position.rx() as i16, building.position.ry() as i16),
                    ty,
                    upgrades,
                })
            })
            .collect();
        let country_name = interner.resolve(house.house_type_id());
        let country_bit = rules.country_owner_mask(country_name);
        let enemy = house
            .enemy_house()
            .and_then(|enemy| houses.get(&enemy))
            .map(|enemy| enemy.tracking().force_values());
        let fudge = house.difficulty_value(&rules.general.ai_force_prediction_fudge);
        let (x, y) = house.base_plan_center();
        let candidates = Self::candidate_pool(rules, house.side_index(), |object| {
            type_tech_levels.get(object)
        });
        Some(Self {
            rules,
            center: (x as i16, y as i16),
            bounds: house.base_reservation().bounds(),
            buildings,
            country_bit,
            tech_level: house.tech_level(),
            candidates,
            cost_factors: Some(house.cost_factors()),
            enemy,
            fudge,
            node_type,
        })
    }

    /// The types the candidate lists walk, with `tech_level`'s answer for
    /// each: the side's `[AI] *BaseDefenses=` list, last to first
    /// (`0x00507B80`); in RA2, every BuildingType, first to last
    /// (`0x004F1E50`). A name without a BuildingType is skipped.
    pub(crate) fn candidate_pool(
        rules: &'r RuleSet,
        side_index: i32,
        tech_level: impl Fn(&ObjectType) -> i32,
    ) -> Vec<(&'r ObjectType, i32)> {
        let with_tech = |id: &String| {
            let object = rules.object_in_category(ObjectCategory::Building, id)?;
            Some((object, tech_level(object)))
        };
        if rules.ra2() {
            rules
                .type_array_ids(ObjectCategory::Building)
                .iter()
                .filter_map(with_tech)
                .collect()
        } else {
            rules
                .base_defense_types(side_index)
                .iter()
                .rev()
                .filter_map(with_tech)
                .collect()
        }
    }

    /// The body up to the site search: coverage, the weakest quadrant, the
    /// threat (its three draws), the category and the pick (its draw).
    /// `draw` answers `RandomRanged` on the Scenario RNG. `None` when no list
    /// holds a candidate.
    pub(crate) fn pick(&self, draw: impl FnMut(i32, i32) -> i32) -> Option<DefensePick<'r>> {
        self.pick_with_weight_adjust(|_, weight| weight, draw)
    }

    fn pick_with_weight_adjust(
        &self,
        mut adjust_weight: impl FnMut(&ObjectType, i32) -> i32,
        mut draw: impl FnMut(i32, i32) -> i32,
    ) -> Option<DefensePick<'r>> {
        let (grids, sums) = self.coverage();
        let (weakest, gaps) = self.weakest_and_gaps(&sums, &mut draw);
        let [air, armor, infantry] = gaps.map(X87::load_f32);
        let greater = |lhs, rhs| X87::compare(lhs, rhs) == MaskedX87Ordering::Greater;
        let preferred = if greater(air, armor) && greater(air, infantry) {
            Category::Air
        } else if greater(armor, infantry) {
            Category::Armor
        } else {
            Category::Infantry
        };

        let owned = self.owned_types();
        let lists = Category::ALL.map(|category| self.candidates(category, &owned));
        let category = std::iter::once(preferred)
            .chain([Category::Armor, Category::Infantry, Category::Air])
            .find(|&category| !lists[category as usize].is_empty())?;
        let list = &lists[category as usize];
        let defense = match list.as_slice() {
            [only] => *only,
            _ => weighted_pick(
                list,
                category,
                |ty| self.cost_weight(ty),
                &mut adjust_weight,
                &mut draw,
            )?,
        };
        let place = if self.node_type >= 0 {
            self.rules.building_type_at(self.node_type)?
        } else {
            defense
        };
        let [air_grid, armor_grid, infantry_grid] = grids;
        let grid = match category {
            Category::Air => air_grid,
            Category::Armor => armor_grid,
            Category::Infantry => infantry_grid,
        };
        Some(DefensePick {
            defense,
            place,
            grid,
            argument: weakest.map_or(-2, |quadrant| 2 * quadrant as i32),
        })
    }

    /// The weakest quadrant (`0x00507236..0x0050727B`), the threat and the
    /// gaps ([`category_gaps`]) from the coverage `sums`.
    fn weakest_and_gaps(
        &self,
        sums: &[[i32; 4]; 3],
        draw: &mut impl FnMut(i32, i32) -> i32,
    ) -> (Option<usize>, [NativeF32Bits; 3]) {
        let mut least = 999_999;
        let mut weakest = None;
        #[expect(
            clippy::needless_range_loop,
            reason = "sums three per-category quadrant tables in native order"
        )]
        for quadrant in 0..4 {
            let total = sums[2][quadrant]
                .wrapping_add(sums[1][quadrant])
                .wrapping_add(sums[0][quadrant]);
            if total < least {
                least = total;
                weakest = Some(quadrant);
            }
        }
        let weakest_sums = Category::ALL
            .map(|category| weakest.map_or(0, |quadrant| sums[category as usize][quadrant]));

        // RA2 stores a third each without force values or draws
        // (`0x004F1527..0x004F154D`), as `threat_ratios` does without an enemy.
        let enemy = if self.rules.ra2() { None } else { self.enemy };
        let threat = threat_ratios(enemy, self.fudge, draw);

        (weakest, category_gaps(&threat, least, weakest_sums))
    }

    /// Coverage (`0x005070D5..0x0050722F`, RA2 `0x004F1370..0x004F14C2`):
    /// each building off the plan centre whose three values sum above 0
    /// adds them to its quadrant's sums and spreads them into the grids, both
    /// in category order (air, armor, infantry).
    fn coverage(&self) -> ([CoverageGrid; 3], [[i32; 4]; 3]) {
        let ra2 = self.rules.ra2();
        let mut grids = Category::ALL.map(|_| CoverageGrid::new(self.bounds));
        let mut sums = [[0_i32; 4]; 3];
        for building in &self.buildings {
            let cell = building.cell;
            let delta = (
                cell.0.wrapping_sub(self.center.0),
                cell.1.wrapping_sub(self.center.1),
            );
            if delta == (0, 0) {
                continue;
            }
            let quadrant = quadrant(delta);
            let values = Category::ALL.map(|category| category.building_value(building, ra2));
            if values[2].wrapping_add(values[1]).wrapping_add(values[0]) <= 0 {
                continue;
            }
            for (slot, value) in values.into_iter().enumerate() {
                sums[slot][quadrant] = sums[slot][quadrant].wrapping_add(value);
                grids[slot].spread(cell, value);
            }
        }
        (grids, sums)
    }

    /// The prerequisite vector (`0x005072B3..0x0050735F`): the types of the
    /// house's buildings that are neither `IsBaseDefense=` nor the
    /// `WallTower=`, repeats kept.
    fn owned_types(&self) -> Vec<&'r ObjectType> {
        let wall_tower = self.rules.general.building_types.wall_tower.as_deref();
        self.buildings
            .iter()
            .map(|building| building.ty)
            .filter(|ty| {
                !ty.is_base_defense
                    && !wall_tower.is_some_and(|name| name.eq_ignore_ascii_case(&ty.id))
            })
            .collect()
    }

    /// `0x00507B80` and its two siblings (RA2 `0x004F1E50`, `0x004F1FF0`,
    /// `0x004F2190`): of the pool, each type the country may own, within the
    /// tech level, with a positive value of `category` and whose
    /// prerequisites `owned` meets.
    fn candidates(&self, category: Category, owned: &[&ObjectType]) -> Vec<&'r ObjectType> {
        self.candidates
            .iter()
            .filter(|&&(ty, tech_level)| {
                owner_allows(ty, self.country_bit, self.rules)
                    && tech_level <= self.tech_level
                    && category.value(ty) > 0
                    && prerequisites_satisfied(ty, owned, self.rules)
            })
            .map(|&(ty, _)| ty)
            .collect()
    }

    /// What RA2 adds to a candidate's weight: `10000 / Cost_Of(house)`
    /// (`0x004F197E..0x004F198C`, signed); 0 for a zero cost (module
    /// residual). YR adds nothing.
    fn cost_weight(&self, ty: &ObjectType) -> i32 {
        if !self.rules.ra2() {
            return 0;
        }
        let cost = self.rules.cost_of(ty, self.cost_factors.as_ref());
        10_000_i32.checked_div(cost).unwrap_or(0)
    }
}

/// `0x00507361..0x005073FA`: each threat share less the weakest quadrant's
/// share of that category (`least` is the quadrant's total; a zero total
/// leaves each share 0), stored as floats, in category order.
fn category_gaps(threat: &ThreatRatios, least: i32, weakest_sums: [i32; 3]) -> [NativeF32Bits; 3] {
    let shares: [MaskedX87Value; 3] = if least != 0 {
        let total = X87::load_f32(X87::store_f32_masked_chop(X87::load_i32(least)));
        weakest_sums.map(|sum| X87::div(X87::load_i32(sum), total))
    } else {
        [X87::load_f32(NativeF32Bits::POSITIVE_ZERO); 3]
    };
    let gap = |threat: NativeF32Bits, share: MaskedX87Value| {
        X87::store_f32_masked_chop(X87::sub(X87::load_f32(threat), share))
    };
    [
        gap(threat.air, shares[0]),
        gap(threat.vehicles, shares[1]),
        gap(threat.infantry, shares[2]),
    ]
}

/// `0x0050767B..0x00507787` (RA2 `0x004F196F..0x004F1A57`): a
/// `RandomRanged(1, total)` draw over the candidates' weights, each its
/// `category` value plus `bonus` ([`DefenseChoice::cost_weight`]), the first
/// whose running (unsigned) sum reaches it; no draw and no pick for a zero
/// total.
fn weighted_pick<'r>(
    list: &[&'r ObjectType],
    category: Category,
    bonus: impl Fn(&ObjectType) -> i32,
    adjust_weight: &mut impl FnMut(&ObjectType, i32) -> i32,
    draw: &mut impl FnMut(i32, i32) -> i32,
) -> Option<&'r ObjectType> {
    let mut weights: Vec<i32> = list
        .iter()
        .map(|ty| adjust_weight(ty, category.value(ty).wrapping_add(bonus(ty))))
        .collect();
    let mut total_i64: i64 = weights
        .iter()
        .map(|&weight| i64::from(weight.max(0)))
        .sum();
    if total_i64 <= 0 {
        return None;
    }
    // If cumulative positive weights exceed i32::MAX, downshift all positive
    // weights (keeping a floor of 1 for every positive candidate) until the
    // total fits in i32::MAX. This preserves single-draw RNG consumption while
    // guaranteeing every positive-weight candidate stays reachable.
    let mut shift = 0u32;
    while total_i64 > i64::from(i32::MAX) && shift < 31 {
        shift += 1;
        total_i64 = weights
            .iter()
            .map(|&w| if w > 0 { i64::from((w >> shift).max(1)) } else { 0 })
            .sum();
    }
    if shift > 0 {
        for w in &mut weights {
            if *w > 0 {
                *w = (*w >> shift).max(1);
            }
        }
    }
    let total = total_i64.min(i64::from(i32::MAX)) as i32;
    let roll = u64::from(draw(1, total).max(1) as u32);
    let mut running = 0_u64;
    list.iter()
        .zip(weights)
        .find(|&(_, weight)| {
            running = running.saturating_add(u64::from(weight.max(0) as u32));
            running >= roll
        })
        .map(|(&ty, _)| ty)
}

/// `HouseClass::AI_ChooseNextProduction @ 0x00506EF0` for house `owner`'s
/// node at `index`, without a perimeter vector: whether the node now holds
/// a defense (or the WallTower its cell).
pub(crate) fn choose_next_production(
    playfield_bounds: Option<PlayfieldBounds>,
    playfield_size_height: Option<i32>,
    object_placement_scope_depth: u32,
    occupancy: &OccupancyGrid,
    raw_occupation: &RawCellOccupationGrid,
    base_reservations: &CellReservationGrid,
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    terrain_objects: &TerrainObjectStore,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    rng: &mut SimRng,
    houses: &mut Houses,
    zone_grid: Option<&ZoneGrid>,
    path_grid: Option<&PathGrid>,
    terrain: Option<&ResolvedTerrainGrid>,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    index: usize,
) -> bool {
    let type_tech_levels = debug_tools.dynamic_ai_type_tech_levels(type_tech_levels, owner);
    let Some(mut choice) = DefenseChoice::of_house(
        entities,
        interner,
        type_tech_levels,
        &*houses,
        rules,
        owner,
        index,
    ) else {
        return false;
    };
    let is_dynamic_ai = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    let dyn_preset =
        crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(debug_tools, &*houses, rules, owner);
    let house = &houses[&owner];
    let player_rules = house.commander_uses_player_rules(session.rule_policy());
    let plays_commander = house.plays_commander();
    let country_name = interner.resolve(house.house_type_id());
    let cross_subfaction = dyn_preset.is_some_and(|p| p.ext.cross_subfaction);
    if cross_subfaction {
        choice.country_bit =
            crate::sim::ai_buildable::side_owner_mask(rules, country_name, house.side_index());
    }
    filter_defense_candidates_for_house(
        &mut choice.candidates,
        entities,
        interner,
        debug_tools,
        houses,
        rules,
        owner,
        house,
        country_name,
    );
    // Under player-rules (`AiProfile::Vera`) or dynamic AI, `[AI] *BaseDefenses=` may list
    // `TechLevel=-1` AI-only `*_AI` duplicates that `player_factory_for_new_order` rejects
    // forever while omitting the buildable player-facing defense types.
    // Strip unbuildable `live_tl < 0` entries under player-rules/dynamic AI and supplement any
    // missing buildable `IsBaseDefense=yes` faction defenses within the house's tech level.
    if player_rules || is_dynamic_ai {
        choice.candidates.retain(|&(ty, tl)| {
            let cap_bypass = crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(
                dyn_preset, rules, ty,
            );
            (tl >= 0 || cap_bypass)
                && !dyn_preset.is_some_and(|p| p.ext.forbids_building(&ty.id))
                && !rules
                    .base_tech_manifest()
                    .get(&ty.id)
                    .is_some_and(|e| e.has_ai_lock)
        });
        let sw_disabled =
            crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, houses, owner);
        let country_masks =
            crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country_name);
        let side = house.side_index();
        let bldg_count = rules.type_array_ids(ObjectCategory::Building).len();
        for idx in 0..bldg_count {
            let Some(ty) = rules.building_type_at(idx as i32) else {
                continue;
            };
            if !ty.is_base_defense
                || (is_dynamic_ai && is_disallowed_one_shot_defense(dyn_preset, ty))
                || ty.wall
                || ty.gate
                || ty.naval
                || ty.building_upgrade().host().is_some()
                || dyn_preset.is_some_and(|p| p.ext.forbids_building(&ty.id))
                || (ty.anti_air_value <= 0
                    && ty.anti_armor_value <= 0
                    && ty.anti_infantry_value <= 0)
            {
                continue;
            }
            let cap_bypass = crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(
                dyn_preset, rules, ty,
            );
            let tl = if cap_bypass {
                rules
                    .base_tech_manifest()
                    .get(&ty.id)
                    .map_or(ty.tech_level, |e| e.tech_level)
                    .clamp(1, 12)
            } else {
                type_tech_levels.get(ty)
            };
            let eff_house_tl = if cap_bypass {
                house.tech_level().max(12)
            } else {
                house.tech_level()
            };
            let allowed = if cap_bypass {
                true
            } else if cross_subfaction {
                !crate::sim::ai_buildable::building_requires_foreign_con_yard(
                    rules,
                    ty,
                    country_name,
                    country_masks,
                    side,
                    true,
                ) && crate::sim::ai_buildable::candidate_allowed_cross_subfaction(
                    ty,
                    country_name,
                    side,
                    !sw_disabled,
                    rules,
                )
            } else {
                ty.planned_for_side(side)
                    && crate::sim::ai_buildable::candidate_allowed(
                        ty,
                        country_masks,
                        side,
                        !sw_disabled,
                        rules,
                    )
            };
            if tl < 0
                || tl > eff_house_tl
                || rules
                    .base_tech_manifest()
                    .get(&ty.id)
                    .is_some_and(|e| e.has_ai_lock)
                || !allowed
            {
                continue;
            }
            if !choice
                .candidates
                .iter()
                .any(|(existing, _)| existing.id.eq_ignore_ascii_case(&ty.id))
            {
                choice.candidates.push((ty, tl));
            }
        }
        filter_defense_candidates_for_house(
            &mut choice.candidates,
            entities,
            interner,
            debug_tools,
            houses,
            rules,
            owner,
            house,
            country_name,
        );
    }
    let mut live_aa_defenses = 0usize;
    let mut live_ground_defenses = 0usize;
    if is_dynamic_ai || plays_commander {
        for b in &choice.buildings {
            if b.ty.is_base_defense {
                if b.ty.anti_air_value > 0 {
                    live_aa_defenses += 1;
                }
                if b.ty.anti_armor_value > 0 || b.ty.anti_infantry_value > 0 {
                    live_ground_defenses += 1;
                }
            }
        }
    }
    let enemy_has_air = choice.enemy.is_some_and(|e| e.air > 0);
    let needs_aa_defense = (is_dynamic_ai || plays_commander)
        && ((live_aa_defenses == 0 && (live_ground_defenses >= 1 || enemy_has_air))
            || (enemy_has_air && live_aa_defenses * 3 < live_ground_defenses));
    if is_dynamic_ai {
        let is_bunker_crawl = dyn_preset.is_some_and(|p| {
            p.style == crate::sim::ai_doctrine::AiTacticalStyle::BunkerCrawlArmorPush
        });
        choice.candidates.retain(|&(ty, _)| {
            if is_disallowed_one_shot_defense(dyn_preset, ty)
                || dyn_preset.is_some_and(|p| p.ext.forbids_building(&ty.id))
            {
                return false;
            }
            let explicitly_queued_def = dyn_preset.is_some_and(|p| {
                p.ext
                    .defense_queue
                    .iter()
                    .any(|item| item.weight > 0 && item.type_id.eq_ignore_ascii_case(&ty.id))
            });
            let is_bypass_or_gunship_anchor = dyn_preset.is_some_and(|p| {
                p.ext.bypasses_build_limit(&ty.id)
                    || p.ext.multi_gunship_spawns.iter().any(|m| {
                        m.anchor_buildings
                            .iter()
                            .any(|a| a.eq_ignore_ascii_case(&ty.id))
                    })
            });
            if is_bypass_or_gunship_anchor && !explicitly_queued_def {
                return false;
            }
            if !explicitly_queued_def
                && (ty.gap_generator || ty.cloak_generator)
                && !is_offensive_defense(ty, rules)
            {
                return false;
            }
            if is_bunker_crawl && !explicitly_queued_def && !is_offensive_defense(ty, rules) {
                return false;
            }
            if !explicitly_queued_def
                && !dyn_preset.is_some_and(|p| p.ext.bypasses_build_limit(&ty.id))
                && is_support_aura_building(ty, rules)
            {
                let owned = interner.get(&ty.id).map_or(0, |tid| {
                    house
                        .tracking()
                        .owned_count(crate::map::entities::EntityCategory::Structure, tid)
                });
                return owned < SUPPORT_AURA_BUILDING_CAP;
            }
            true
        });
    }
    let explicit_queue_pick: Option<DefensePick<'_>> =
        if let Some(preset) = dyn_preset.filter(|p| !p.ext.defense_queue.is_empty()) {
            let queued_ty = pick_exact_ratio_defense_from_queue(
                entities,
                interner,
                type_tech_levels,
                debug_tools,
                &*houses,
                rules,
                owner,
                house,
                country_name,
                preset,
            );
            if queued_ty.is_none() && preset.ext.strict_queues {
                return false;
            }
            queued_ty.and_then(|defense| {
                let place = if choice.node_type >= 0 {
                    rules.building_type_at(choice.node_type)?
                } else {
                    defense
                };
                let (grids, _) = choice.coverage();
                let [_, armor_grid, _] = grids;
                Some(DefensePick {
                    defense,
                    place,
                    grid: armor_grid,
                    argument: -1,
                })
            })
        } else {
            None
        };
    let Some(pick) = (if let Some(qpick) = explicit_queue_pick {
        Some(qpick)
    } else if is_dynamic_ai || needs_aa_defense {
        // When AA base coverage is missing while ground defenses already stand (or enemy fields
        // air power), ensure `ThreatRatios` biases toward `Category::Air` if any AA defense is
        // currently buildable, and weight AA turrets strongly inside mixed categories too.
        if needs_aa_defense {
            let owned_non_def = choice.owned_types();
            if !choice.candidates(Category::Air, &owned_non_def).is_empty() {
                let cur = choice.enemy.unwrap_or(ForceValues {
                    air: 0,
                    vehicles: 0,
                    infantry: 0,
                });
                choice.enemy = Some(ForceValues {
                    air: cur.air.max(cur.vehicles.saturating_add(cur.infantry)).max(12_000),
                    vehicles: cur.vehicles,
                    infantry: cur.infantry,
                });
            }
        }
        choice.pick_with_weight_adjust(
            |ty, base_weight| {
                let owned = interner
                    .get(&ty.id)
                    .and_then(|tid| {
                        houses.get(&owner).map(|h| {
                            h.tracking()
                                .owned_count(crate::map::entities::EntityCategory::Structure, tid)
                        })
                    })
                    .unwrap_or(0);
                let mut w = if is_dynamic_ai {
                    dynamic_defense_effective_weight(base_weight, owned)
                } else {
                    base_weight.max(1)
                };
                if needs_aa_defense && ty.anti_air_value > 0 {
                    w = w.saturating_mul(3);
                }
                w
            },
            |low, high| rng.next_range_i32_inclusive(low, high),
        )
    } else {
        choice.pick(|low, high| rng.next_range_i32_inclusive(low, high))
    }) else {
        return false;
    };
    let mut site = crate::sim::ai_base_site::find_base_building_site(
        playfield_bounds,
        playfield_size_height,
        object_placement_scope_depth,
        occupancy,
        raw_occupation,
        base_reservations,
        entities,
        interner,
        terrain_objects,
        session,
        debug_tools,
        &*houses,
        zone_grid,
        path_grid,
        terrain,
        overlays,
        rules,
        owner,
        pick.place,
        crate::sim::ai_base_site::SiteKey::Defense {
            grid: &pick.grid,
            argument: pick.argument,
        },
    );
    if site == (0, 0) && (is_dynamic_ai || plays_commander) {
        site = crate::sim::ai_base_site::find_base_building_site(
            playfield_bounds,
            playfield_size_height,
            object_placement_scope_depth,
            occupancy,
            raw_occupation,
            base_reservations,
            entities,
            interner,
            terrain_objects,
            session,
            debug_tools,
            &*houses,
            zone_grid,
            path_grid,
            terrain,
            overlays,
            rules,
            owner,
            pick.place,
            crate::sim::ai_base_site::SiteKey::Ordinary,
        );
    }
    if site == (0, 0) {
        return false;
    }
    if let Some(house) = houses.get_mut(&owner) {
        house.base_plan_mut().place_defense(
            index,
            pick.defense.base_plan_type_index,
            pack_base_plan_cell(i32::from(site.0), i32::from(site.1)),
        );
    }
    true
}

#[cfg(test)]
std::thread_local! {
    static TEST_DYNAMIC_AI_PRESETS: std::cell::RefCell<
        std::collections::BTreeMap<InternedId, &'static crate::sim::ai_doctrine::AiDoctrinePreset>,
    > = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

#[cfg(test)]
pub(crate) struct TestDynamicAiPresetGuard(InternedId);

#[cfg(test)]
impl Drop for TestDynamicAiPresetGuard {
    fn drop(&mut self) {
        TEST_DYNAMIC_AI_PRESETS.with(|m| {
            m.borrow_mut().remove(&self.0);
        });
    }
}

#[cfg(test)]
pub(crate) fn set_test_dynamic_ai_preset_for_house(
    owner: InternedId,
    preset: &'static crate::sim::ai_doctrine::AiDoctrinePreset,
) -> TestDynamicAiPresetGuard {
    TEST_DYNAMIC_AI_PRESETS.with(|m| {
        m.borrow_mut().insert(owner, preset);
    });
    TestDynamicAiPresetGuard(owner)
}

pub(crate) fn dynamic_ai_preset(
    debug_tools: &DebugTools,
    houses: &Houses,
    owner: InternedId,
) -> Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset> {
    if !crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner) {
        return None;
    }
    #[cfg(test)]
    if let Some(override_preset) = TEST_DYNAMIC_AI_PRESETS.with(|m| m.borrow().get(&owner).copied())
    {
        return Some(override_preset);
    }
    debug_tools.ai_doctrine().doctrine_for_house(houses, owner)
}

pub(crate) fn dynamic_ai_preset_for_rules(
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
) -> Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset> {
    if !crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner) {
        return None;
    }
    #[cfg(test)]
    if let Some(override_preset) = TEST_DYNAMIC_AI_PRESETS.with(|m| m.borrow().get(&owner).copied())
    {
        return Some(override_preset);
    }
    debug_tools
        .ai_doctrine()
        .doctrine_for_house_for_rules(houses, owner, rules)
}

pub(crate) fn dynamic_ai_whitelisted_cap_bypass(
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    rules: &RuleSet,
    obj: &ObjectType,
) -> bool {
    let Some(p) = preset else {
        return false;
    };
    if !p.ext.bypass_campaign_tech_cap || !p.ext.is_whitelisted_type(&obj.id) {
        return false;
    }
    let base_entry = rules.base_tech_manifest().get(&obj.id);
    let base_has_ai_lock = base_entry.is_some_and(|e| e.has_ai_lock);
    let pre_map_tl = base_entry.map_or(obj.tech_level, |e| e.tech_level);
    !base_has_ai_lock && pre_map_tl != -1
}

/// Negative live tech levels also block defenses. Preserve yard recovery and
/// the preset's explicit campaign tech exemptions.
pub(crate) fn base_plan_tech_allowed(
    type_tech_levels: &TypeTechLevels,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    rules: &RuleSet,
    ty: &ObjectType,
) -> bool {
    ty.construction_yard
        || type_tech_levels.get(ty) >= 0
        || dynamic_ai_whitelisted_cap_bypass(preset, rules, ty)
}

/// Keep the opening margin low between the first plant and first land factory.
/// When land factories are disabled, an airfield or shipyard qualifies.
pub(crate) fn dynamic_power_surplus(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    owner: InternedId,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
) -> i32 {
    use crate::map::entities::EntityCategory;
    use crate::rules::object_type::FactoryType;

    let wf_disabled = preset.is_some_and(|p| p.ext.factory_caps.war_factory == Some(0));
    let mut has_power_plant = false;
    for &id in entities.owned_ids(owner, EntityCategory::Structure) {
        let Some(e) = entities.get(id) else {
            continue;
        };
        if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
            continue;
        }
        let Some(ty) = interner.object_type(e.type_ref(), rules) else {
            continue;
        };
        if ty.power > 0 && !ty.construction_yard && ty.building_upgrade().host().is_none() {
            has_power_plant = true;
        }
        if !ty.is_base_defense
            && match ty.factory_type() {
                Some(FactoryType::UnitType) => !ty.naval || wf_disabled,
                Some(FactoryType::AircraftType) => wf_disabled,
                _ => false,
            }
        {
            return 200;
        }
    }
    if has_power_plant { 25 } else { 200 }
}

/// One-shot mine/trap spawners can trigger endless same-cell rebuilds on dynamic AIs.
/// Allow them only when the preset explicitly whitelists the type.
pub(crate) fn is_disallowed_one_shot_defense(
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    ty: &ObjectType,
) -> bool {
    !ty.wall
        && !ty.gate
        && !ty.selectable
        && ty.insignificant
        && !preset.is_some_and(|p| p.ext.is_whitelisted_type(&ty.id))
}

/// Estimate the output that will return when EMP expires. Count only producers
/// that would otherwise be online, and scale installed output with host health.
pub(crate) fn emp_power_plants_suppress_splice(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    owner: InternedId,
    power: &crate::sim::power_system::PowerState,
    drain: i32,
    surplus: i32,
) -> bool {
    use crate::map::entities::EntityCategory;

    let mut empd_power_plants = 0;
    let mut total_nominal_output = 0i32;
    let mut empd_nominal_output = 0i32;
    for &id in entities.owned_ids(owner, EntityCategory::Structure) {
        let Some(e) = entities.get(id) else {
            continue;
        };
        if !e.lifecycle.object_alive()
            || e.lifecycle.in_limbo()
            || e.death.is_dying()
            || e.is_warped_out()
            || !e.building_online()
        {
            continue;
        }
        let Some(obj) = interner.object_type(e.type_ref(), rules) else {
            continue;
        };
        let mut output = obj.power.max(0);
        let extra = obj.extra_power.output();
        if obj.absorbs_passengers() && extra > 0 {
            let occupants = e.passenger_role().cargo().map_or(0, |c| c.count()) as i32;
            output = output.saturating_add(extra.saturating_mul(occupants));
        }
        let upgrades = e.building_upgrades();
        if upgrades.count() != 0 {
            for type_ref in upgrades.types().iter().flatten() {
                if let Some(upgrade) = interner.object_type(*type_ref, rules) {
                    output = output.saturating_add(upgrade.power.max(0));
                }
            }
        }
        let strength = obj.strength.max(1);
        let hp = e.health.current().clamp(0, strength);
        let nominal = (i64::from(output) * i64::from(hp) / i64::from(strength)) as i32;
        total_nominal_output = total_nominal_output.saturating_add(nominal);
        if nominal > 0 && e.emp_remaining() > 0 {
            empd_power_plants += 1;
            empd_nominal_output = empd_nominal_output.saturating_add(nominal);
        }
    }
    if empd_power_plants == 0 {
        return false;
    }
    if empd_power_plants >= 6 {
        return true;
    }
    let nominal_needed = power
        .total_drain()
        .saturating_add(drain.max(0))
        .saturating_add(surplus.max(0));
    // Stock rules already include EMP-disabled producers in the reported output.
    let effective_nominal = if rules.phobos() || rules.ares_form() {
        power.total_output().saturating_add(empd_nominal_output)
    } else {
        power.total_output().max(total_nominal_output)
    };
    effective_nominal >= nominal_needed
}

pub(crate) fn dynamic_ai_live_and_queued_count(
    interner: &StringInterner,
    production: &crate::sim::production::ProductionState,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    obj: &ObjectType,
) -> i32 {
    use crate::map::entities::EntityCategory;
    use crate::sim::production::{FactoryHolder, primary_factory_category};
    let Some(house) = houses.get(&owner) else {
        return 0;
    };
    let count_for = |target: &ObjectType| -> i32 {
        let Some(tid) = interner.get(&target.id) else {
            return 0;
        };
        let owned = house
            .tracking()
            .owned_count(EntityCategory::from(target.category), tid);
        let strip = primary_factory_category(target);
        let held = production
            .factories()
            .holders_insertion_ordered()
            .filter(|(holder, factory)| {
                factory.owner() == owner
                    && matches!(
                        holder,
                        FactoryHolder::House(_, category) | FactoryHolder::PlayerBuilding(_, category)
                            if *category == strip
                    )
                    && factory
                        .object()
                        .is_some_and(|object| object.type_id == tid && object.entity_id.is_some())
            })
            .count() as i32;
        let waiting = production
            .count_total(owner, strip, tid)
            .saturating_sub(held)
            .max(0);
        owned.saturating_add(waiting)
    };
    let mut total = count_for(obj);
    if let Some(p) = preset {
        for pair in p.ext.deploy_shield_hunters {
            if pair.attack_type.eq_ignore_ascii_case(&obj.id)
                && !pair.shield_type.eq_ignore_ascii_case(&obj.id)
                && let Some(shield_obj) = rules.object(pair.shield_type)
            {
                total = total.saturating_add(count_for(shield_obj));
            }
        }
    }
    total
}

pub(crate) fn dynamic_ai_tier_idx(debug_tools: &DebugTools) -> usize {
    usize::from(debug_tools.ai_doctrine().prod_speed.as_u8()).min(3)
}

/// Tier cap for dynamic AI special anchor buildings (`multi_gunship_spawns` /
/// non-factory `bypass_build_limit_types`) unless overridden by `unit_caps`/`scaled_unit_caps`.
pub(crate) fn dynamic_ai_bypass_anchor_tier_cap(debug_tools: &DebugTools) -> usize {
    match debug_tools.ai_doctrine().prod_speed {
        crate::sim::ai_doctrine::AiProdSpeed::Normal1x => 2,
        crate::sim::ai_doctrine::AiProdSpeed::Fast2x => 3,
        crate::sim::ai_doctrine::AiProdSpeed::Ultra4x => 4,
        crate::sim::ai_doctrine::AiProdSpeed::Burst1000 => 4,
    }
}

/// Effective live+queued cap for dynamic AI anchor buildings listed in
/// `multi_gunship_spawns.anchor_buildings` or non-factory/non-defense-queue/non-power
/// `bypass_build_limit_types`. Explicit `unit_caps`/`scaled_unit_caps` always take priority.
pub(crate) fn dynamic_ai_bypass_anchor_building_cap(
    debug_tools: &DebugTools,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    ty: &ObjectType,
) -> Option<usize> {
    if ty.category != ObjectCategory::Building {
        return None;
    }
    let p = preset?;
    let is_gunship_anchor = p.ext.multi_gunship_spawns.iter().any(|m| {
        m.anchor_buildings
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&ty.id))
    });
    let is_non_factory_bypass_anchor = p.ext.bypasses_build_limit(&ty.id)
        && !p.ext.is_in_defense_queue(&ty.id)
        && ty.factory_type().is_none()
        && !(ty.power > 0 && ty.building_upgrade().host().is_none());
    if !is_gunship_anchor && !is_non_factory_bypass_anchor {
        return None;
    }
    let tier_idx = dynamic_ai_tier_idx(debug_tools);
    if let Some(explicit) = p.ext.effective_unit_cap(&ty.id, tier_idx) {
        return Some(usize::from(explicit));
    }
    Some(dynamic_ai_bypass_anchor_tier_cap(debug_tools))
}

pub(crate) fn dynamic_ai_effective_unit_cap(
    debug_tools: &DebugTools,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    type_id: &str,
) -> Option<u16> {
    let tier_idx = dynamic_ai_tier_idx(debug_tools);
    preset.and_then(|p| p.ext.effective_unit_cap(type_id, tier_idx))
}

/// Combined live+queued cap for any unit or special anchor building on a dynamic AI house.
pub(crate) fn dynamic_ai_effective_building_or_unit_cap(
    debug_tools: &DebugTools,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    obj: &ObjectType,
) -> Option<u16> {
    dynamic_ai_effective_unit_cap(debug_tools, preset, &obj.id).or_else(|| {
        dynamic_ai_bypass_anchor_building_cap(debug_tools, preset, obj)
            .map(|c| c.min(usize::from(u16::MAX)) as u16)
    })
}

/// Shared dynamic AI plan-node legality filter used across `sync_dynamic_ai_preset_base_plan`,
/// `queue_next_planned_building`, and `choose_building`'s `node_is_dead`:
/// - `preset.ext.forbids_building(&ty.id)`;
/// - one-shot trap defenses (`is_disallowed_one_shot_defense`);
/// - unarmed `GapGenerator=yes` / `CloakGenerator=yes` unless explicitly weighted in `defense_queue`;
/// - campaign quantitative economy `OrePurifier=yes` or extra refinery while one lives/builds.
pub(crate) fn is_dynamic_ai_disallowed_plan_building(
    rules: &RuleSet,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    ty: &ObjectType,
    campaign_quant_econ: bool,
    has_live_or_building_refinery: bool,
) -> bool {
    let explicitly_queued_def = preset.is_some_and(|p| {
        p.ext
            .defense_queue
            .iter()
            .any(|i| i.weight > 0 && i.type_id.eq_ignore_ascii_case(&ty.id))
    });
    (has_live_or_building_refinery && crate::sim::commander_bridge::is_refinery(rules, ty))
        || (campaign_quant_econ && ty.ore_purifier)
        || preset.is_some_and(|p| p.ext.forbids_building(&ty.id))
        || (ty.is_base_defense && is_disallowed_one_shot_defense(preset, ty))
        || ((ty.gap_generator || ty.cloak_generator)
            && !explicitly_queued_def
            && !is_offensive_defense(ty, rules))
}

pub(crate) fn is_active_t3_tech_lab_type(bt: &ObjectType, rules: &RuleSet) -> bool {
    if rules
        .build_tech_types
        .iter()
        .any(|id| id.eq_ignore_ascii_case(&bt.id))
    {
        return true;
    }
    if bt.is_base_defense
        || bt.wall
        || bt.refinery
        || bt.construction_yard
        || bt.factory_type().is_some()
        || bt.build_cat == Some(crate::rules::object_type::BuildCategory::Power)
        || rules
            .build_power_types
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&bt.id))
    {
        return false;
    }
    let tl = rules
        .base_tech_manifest()
        .get(&bt.id)
        .map_or(bt.tech_level, |e| e.tech_level);
    (8..=12).contains(&tl)
}

pub(crate) fn dynamic_ai_house_owns_active_t3_tech_lab(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &crate::sim::house_state::HouseState,
) -> bool {
    for &id in house.base_projection().buildings() {
        let Some(b) = entities.get(id) else {
            continue;
        };
        if !b.lifecycle.object_alive()
            || b.lifecycle.in_limbo()
            || b.death.is_dying()
            || b.constructing_or_selling()
        {
            continue;
        }
        if let Some(bt) = interner.object_type(b.type_ref(), rules)
            && is_active_t3_tech_lab_type(bt, rules)
        {
            return true;
        }
        if b.building_upgrades()
            .types()
            .iter()
            .flatten()
            .filter_map(|&upg| interner.object_type(upg, rules))
            .any(|ubt| is_active_t3_tech_lab_type(ubt, rules))
        {
            return true;
        }
    }
    false
}

/// Maximum living + in-production support aura buildings (weaponized with `Damage <= 0`
/// or `NeverUse=yes`) allowed per dynamic AI house.
pub(crate) const SUPPORT_AURA_BUILDING_CAP: i32 = 2;

pub(crate) fn map_has_water_cells(terrain: Option<&ResolvedTerrainGrid>) -> bool {
    terrain.is_some_and(ResolvedTerrainGrid::has_water_cells)
}

pub(crate) fn specific_building_owned_or_installed(
    entities: &EntityStore,
    interner: &StringInterner,
    rules: &RuleSet,
    house: &crate::sim::house_state::HouseState,
    b_idx: i32,
) -> bool {
    use crate::map::entities::EntityCategory;
    let Some(ty) = rules.building_type_at(b_idx) else {
        return false;
    };
    let Some(tid) = interner.get(&ty.id) else {
        return false;
    };
    if house.tracking().active_count(EntityCategory::Structure, tid) > 0 {
        return true;
    }
    if ty.building_upgrade().host().is_some() {
        return house.base_projection().buildings().iter().any(|&id| {
            entities.get(id).is_some_and(|b| {
                b.is_alive()
                    && !b.in_limbo()
                    && b.building_upgrades().types().contains(&Some(tid))
            })
        });
    }
    false
}

fn infer_dynamic_ai_preset_tech_chain(
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    house: &crate::sim::house_state::HouseState,
    rules: &RuleSet,
    preset: &crate::sim::ai_doctrine::AiDoctrinePreset,
    sw_disabled: bool,
    include_naval: bool,
) -> Vec<i32> {
    use crate::rules::object_type::FactoryType;
    let country = interner.resolve(house.house_type_id());
    let country_masks = crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country);
    let side = house.side_index();
    let cross = preset.ext.cross_subfaction;

    let mut targets: Vec<&str> = Vec::new();
    for q in [
        preset.ext.infantry_queue,
        preset.ext.vehicle_queue,
        preset.ext.aircraft_queue,
        if include_naval {
            preset.ext.naval_queue
        } else {
            &[]
        },
        preset.ext.defense_queue,
    ] {
        for item in q {
            if item.weight > 0 && !item.type_id.trim().is_empty() {
                targets.push(item.type_id);
            }
        }
    }
    if preset.ext.factory_caps.runway.unwrap_or(0) > 0 {
        for &rt in preset.ext.factory_caps.runway_types {
            if !rt.trim().is_empty() {
                targets.push(rt);
            }
        }
    }
    if preset.ext.factory_caps.barracks != Some(0)
        && let Some(rax) = crate::sim::ai_buildable::first_buildable_from_array_for_side(
            rules,
            &rules.build_barracks_types,
            country,
            side,
            !sw_disabled,
            cross,
        )
    {
        targets.push(&rax.id);
    }
    if preset.ext.factory_caps.war_factory != Some(0)
        && let Some(wf) = crate::sim::ai_buildable::first_buildable_from_array_for_side(
            rules,
            &rules.build_weapons_types,
            country,
            side,
            !sw_disabled,
            cross,
        )
    {
        targets.push(&wf.id);
    }
    if preset.ext.factory_caps.airfield.unwrap_or(0) > 0 {
        let bldg_len = rules.type_array_ids(ObjectCategory::Building).len();
        if let Some(af) = (0..bldg_len)
            .filter_map(|i| rules.building_type_at(i as i32))
            .find(|ty| {
                ty.factory_type() == Some(FactoryType::AircraftType)
                    && !ty.naval
                    && !ty.is_base_defense
                    && !preset.ext.is_runway_type(&ty.id)
                    && !preset.ext.forbids_building(&ty.id)
                    && if cross {
                        crate::sim::ai_buildable::candidate_allowed_cross_subfaction(
                            ty,
                            country,
                            side,
                            !sw_disabled,
                            rules,
                        )
                    } else {
                        crate::sim::ai_buildable::candidate_allowed(
                            ty,
                            country_masks,
                            side,
                            !sw_disabled,
                            rules,
                        )
                    }
            })
        {
            targets.push(&af.id);
        }
    }
    if include_naval
        && preset.ext.factory_caps.shipyard.unwrap_or(0) > 0
        && let Some(sy) = crate::sim::ai_buildable::first_buildable_from_array_for_side(
            rules,
            &rules.shipyard_types,
            country,
            side,
            !sw_disabled,
            cross,
        )
    {
        targets.push(&sy.id);
    }

    let mut anchors: Vec<&str> = Vec::new();
    for sp in preset.ext.building_periodic_spawns {
        for &a in sp.anchor_buildings {
            if !a.trim().is_empty() {
                anchors.push(a);
            }
        }
    }
    for ad in preset.ext.airdrop_reinforcements {
        for &a in ad.anchor_buildings {
            if !a.trim().is_empty() && !preset.ext.is_in_defense_queue(a) {
                anchors.push(a);
            }
        }
    }
    for ms in preset.ext.multi_gunship_spawns {
        for &a in ms.anchor_buildings {
            if !a.trim().is_empty() && !preset.ext.is_in_defense_queue(a) {
                anchors.push(a);
            }
        }
    }
    for uh in preset.ext.unmanned_hijack_events {
        for &a in uh.anchor_buildings {
            if !a.trim().is_empty() && !preset.ext.is_in_defense_queue(a) {
                anchors.push(a);
            }
        }
    }
    for &b_id in preset.ext.bypass_build_limit_types {
        if !b_id.trim().is_empty()
            && !preset.ext.is_in_defense_queue(b_id)
            && rules
                .object_in_category(ObjectCategory::Building, b_id)
                .is_some()
        {
            anchors.push(b_id);
        }
    }
    if preset.ext.strict_queues
        && (!targets.is_empty() || !anchors.is_empty())
        && let Some(refn) = crate::sim::ai_buildable::first_buildable_from_array_for_side(
            rules,
            &rules.build_refinery_types,
            country,
            side,
            !sw_disabled,
            cross,
        )
    {
        anchors.push(&refn.id);
    }

    let house_tl = if preset.ext.bypass_campaign_tech_cap {
        house.tech_level().max(12)
    } else {
        house.tech_level()
    };
    let seed_only_explicit = preset.ext.strict_queues && (!targets.is_empty() || !anchors.is_empty());
    crate::sim::ai_buildable::infer_reverse_prerequisite_tech_chain_with_targets(
        rules,
        |ty| {
            if crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(
                Some(preset),
                rules,
                ty,
            ) {
                rules
                    .base_tech_manifest()
                    .get(&ty.id)
                    .map_or(ty.tech_level, |e| e.tech_level)
                    .clamp(1, 12)
            } else {
                type_tech_levels.get(ty)
            }
        },
        house_tl,
        country,
        country_masks,
        side,
        !sw_disabled,
        include_naval,
        cross,
        |id| preset.ext.forbids_building(id),
        &targets,
        &anchors,
        seed_only_explicit,
    )
}

fn prereq_entry_mentions(
    rules: &RuleSet,
    entry: crate::rules::prerequisite::Prerequisite,
    prereq_idx: i32,
    depth: u8,
) -> bool {
    use crate::rules::prerequisite::Prerequisite;

    if depth > 5 {
        return false;
    }
    if rules.ares_form()
        && let Some(group) = rules.ares_prerequisite_group(entry)
    {
        return group
            .members()
            .iter()
            .any(|&member| prereq_entry_mentions(rules, member, prereq_idx, depth + 1));
    }
    match entry {
        Prerequisite::Building(idx) => idx == prereq_idx,
        Prerequisite::Group(grp) => rules
            .prerequisite_list(grp)
            .iter()
            .any(|&member| prereq_entry_mentions(rules, member, prereq_idx, depth + 1)),
        Prerequisite::GenericGroup(_) => false,
    }
}

/// Whether building `dep_idx` directly depends on `prereq_idx` via `PowersUpBuilding=` or any
/// `Prerequisite=` / Ares `Prerequisite.ListN=` entry (including nested prerequisite groups).
fn building_directly_depends_on(rules: &RuleSet, dep_idx: i32, prereq_idx: i32) -> bool {
    use crate::rules::prerequisite::Prerequisite;

    if dep_idx == prereq_idx {
        return false;
    }
    let (Some(dep_ty), Some(prereq_ty)) = (
        rules.building_type_at(dep_idx),
        rules.building_type_at(prereq_idx),
    ) else {
        return false;
    };
    if dep_ty
        .building_upgrade()
        .host()
        .is_some_and(|host| host.eq_ignore_ascii_case(&prereq_ty.id))
    {
        return true;
    }
    let list_mentions = |list: &[Prerequisite]| -> bool {
        list.iter()
            .any(|&entry| prereq_entry_mentions(rules, entry, prereq_idx, 0))
    };
    if rules.ares_form() {
        dep_ty.ares_prerequisite_lists().any(list_mentions)
    } else {
        list_mentions(dep_ty.prerequisite.as_slice())
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_dynamic_ai_preset_base_plan(
    substrate: &crate::sim::world::ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    debug_tools: &DebugTools,
    houses: &mut Houses,
    terrain: Option<&ResolvedTerrainGrid>,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&crate::rules::overlay_types::OverlayTypeRegistry>,
    sw_disabled: bool,
    campaign_quant_econ: bool,
    has_live_or_building_refinery: bool,
) -> Option<Vec<i32>> {
    use crate::map::entities::EntityCategory;
    use crate::rules::object_type::FactoryType;
    use crate::sim::ai_base_building::{find_upgrade_host_cell_in, node_satisfied};
    use crate::sim::base_plan::BasePlanNode;

    let preset =
        crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(debug_tools, &*houses, rules, owner)?;
    if preset.ext.is_empty() {
        return None;
    }
    let include_naval = houses
        .get(&owner)
        .is_some_and(|h| h.ai_production().naval_allowed())
        && map_has_water_cells(terrain);
    let tech_allowed = |ty: &ObjectType| {
        base_plan_tech_allowed(type_tech_levels, Some(preset), rules, ty)
    };
    let mut tech_chain = infer_dynamic_ai_preset_tech_chain(
        interner,
        type_tech_levels,
        &houses[&owner],
        rules,
        preset,
        sw_disabled,
        include_naval,
    );
    tech_chain.retain(|&idx| {
        rules.building_type_at(idx).is_some_and(|ty| {
            tech_allowed(ty)
                && !is_dynamic_ai_disallowed_plan_building(
                    rules,
                    Some(preset),
                    ty,
                    campaign_quant_econ,
                    has_live_or_building_refinery,
                )
        })
    });

    let mut remove_indices: Vec<usize> = Vec::new();
    {
        let house = &houses[&owner];
        let mut kept_open_anchor: std::collections::BTreeMap<i32, usize> =
            std::collections::BTreeMap::new();
        for (idx, n) in house.base_plan().nodes().iter().enumerate() {
            if n.type_or_control < 0
                || node_satisfied(substrate, overlays, rules, owner, n, registry)
            {
                continue;
            }
            let Some(ty) = rules.building_type_at(n.type_or_control) else {
                continue;
            };
            if !tech_allowed(ty)
                || is_dynamic_ai_disallowed_plan_building(
                    rules,
                    Some(preset),
                    ty,
                    campaign_quant_econ,
                    has_live_or_building_refinery,
                )
            {
                remove_indices.push(idx);
                continue;
            }
            if let Some(anchor_cap) =
                dynamic_ai_bypass_anchor_building_cap(debug_tools, Some(preset), ty)
            {
                let owned_live = interner.get(&ty.id).map_or(0usize, |tid| {
                    house
                        .tracking()
                        .owned_count(EntityCategory::Structure, tid)
                        .max(0) as usize
                });
                let kept = kept_open_anchor.entry(n.type_or_control).or_insert(0);
                if owned_live.saturating_add(*kept) >= anchor_cap {
                    remove_indices.push(idx);
                    continue;
                }
                *kept += 1;
            }
            let zero_capped = !tech_chain.contains(&n.type_or_control)
                && match ty.factory_type() {
                    Some(FactoryType::InfantryType) => preset.ext.factory_caps.barracks == Some(0),
                    Some(FactoryType::UnitType) if !ty.naval => {
                        preset.ext.factory_caps.war_factory == Some(0)
                    }
                    Some(FactoryType::UnitType) if ty.naval => {
                        preset.ext.factory_caps.shipyard == Some(0)
                    }
                    Some(FactoryType::AircraftType) if preset.ext.is_runway_type(&ty.id) => {
                        preset.ext.factory_caps.runway == Some(0)
                    }
                    Some(FactoryType::AircraftType) => preset.ext.factory_caps.airfield == Some(0),
                    _ => false,
                };
            if zero_capped {
                remove_indices.push(idx);
            }
        }
    }
    if let Some(house) = houses.get_mut(&owner) {
        for idx in remove_indices.into_iter().rev() {
            house.base_plan_mut().remove(idx);
        }
    }

    let mut missing: Vec<i32> = Vec::new();
    {
        let house = &houses[&owner];
        for &b_idx in &tech_chain {
            if specific_building_owned_or_installed(
                &substrate.entities,
                interner,
                rules,
                house,
                b_idx,
            ) {
                continue;
            }
            let already_open = house.base_plan().nodes().iter().any(|n| {
                n.type_or_control == b_idx
                    && !node_satisfied(substrate, overlays, rules, owner, n, registry)
            });
            if !already_open {
                missing.push(b_idx);
            }
        }
    }
    if !missing.is_empty()
        && let Some(house) = houses.get_mut(&owner)
    {
        let min_pos = usize::from(
            house
                .base_plan()
                .nodes()
                .first()
                .and_then(|n| rules.building_type_at(n.type_or_control))
                .is_some_and(|t| t.construction_yard),
        );
        let mut insert_at = house
            .base_plan()
            .nodes()
            .iter()
            .position(|n| {
                !node_satisfied(substrate, overlays, rules, owner, n, registry)
                    && !rules.building_type_at(n.type_or_control).is_some_and(|t| {
                        t.construction_yard
                            || (t.power > 0 && t.building_upgrade().host().is_none())
                            || crate::sim::commander_bridge::is_refinery(rules, t)
                            || (t.factory_type() == Some(FactoryType::InfantryType)
                                && !t.is_base_defense)
                            || (t.factory_type() == Some(FactoryType::UnitType)
                                && !t.naval
                                && !t.is_base_defense)
                    })
            })
            .unwrap_or_else(|| house.base_plan().nodes().len())
            .max(min_pos)
            .min(house.base_plan().nodes().len());
        for b_idx in missing {
            house.base_plan_mut().insert(
                insert_at,
                BasePlanNode {
                    type_or_control: b_idx,
                    packed_cell: 0,
                    filled: false,
                    retry_count: 0,
                },
            );
            insert_at += 1;
        }
    }
    if !tech_chain.is_empty()
        && let Some(house) = houses.get_mut(&owner)
    {
        let min_pos = usize::from(
            house
                .base_plan()
                .nodes()
                .first()
                .and_then(|n| rules.building_type_at(n.type_or_control))
                .is_some_and(|t| t.construction_yard),
        );
        // Walk `tech_chain` and keep earlier stages ahead of later stages, EXCEPT never pull a
        // non-power building ahead of an unsatisfied pure power plant (`power > 0` without a
        // `PowersUpBuilding=` host) unless that power plant genuinely depends on it. Pulling e.g.
        // a Barracks ahead of a basic Power Plant creates an infinite ping-pong deadlock with
        // `power_plant_to_splice` when power is below safety margin.
        for i in 0..tech_chain.len() {
            let prereq_idx = tech_chain[i];
            // Once at least one copy of `prereq_idx` is already standing/installed, its
            // tech prerequisite is satisfied; never yank extra future copies (such as a
            // 2nd/3rd Refinery or Power Plant) ahead of War Factory, Radar, Shipyard, or
            // Tech Lab!
            if specific_building_owned_or_installed(
                &substrate.entities,
                interner,
                rules,
                house,
                prereq_idx,
            ) {
                continue;
            }
            let prereq_is_power_plant = rules.building_type_at(prereq_idx).is_some_and(|t| {
                t.power > 0 && t.building_upgrade().host().is_none()
            });
            let Some(prereq_pos) = house.base_plan().nodes().iter().position(|n| {
                n.type_or_control == prereq_idx
                    && !node_satisfied(substrate, overlays, rules, owner, n, registry)
            }) else {
                continue;
            };
            let earliest_dep = tech_chain[i + 1..]
                .iter()
                .filter(|&&dep_idx| {
                    let dep_is_pure_power = rules.building_type_at(dep_idx).is_some_and(|t| {
                        t.power > 0 && t.building_upgrade().host().is_none()
                    });
                    !dep_is_pure_power
                        || prereq_is_power_plant
                        || building_directly_depends_on(rules, dep_idx, prereq_idx)
                })
                .filter_map(|&dep_idx| {
                    house.base_plan().nodes().iter().position(|n| {
                        n.type_or_control == dep_idx
                            && !node_satisfied(substrate, overlays, rules, owner, n, registry)
                    })
                })
                .min();
            if let Some(dep_pos) = earliest_dep
                && prereq_pos > dep_pos
            {
                let mut target_pos = dep_pos.max(min_pos);
                if !prereq_is_power_plant {
                    // Never pull a non-power prerequisite across an intervening unsatisfied
                    // pure power plant that does not depend on `prereq_idx`.
                    let last_blocking_power = house
                        .base_plan()
                        .nodes()
                        .iter()
                        .enumerate()
                        .skip(target_pos)
                        .take(prereq_pos.saturating_sub(target_pos))
                        .filter(|(_, n)| {
                            n.type_or_control >= 0
                                && !node_satisfied(substrate, overlays, rules, owner, n, registry)
                                && rules.building_type_at(n.type_or_control).is_some_and(|t| {
                                    t.power > 0 && t.building_upgrade().host().is_none()
                                })
                                && !building_directly_depends_on(
                                    rules,
                                    n.type_or_control,
                                    prereq_idx,
                                )
                        })
                        .map(|(pos, _)| pos)
                        .max();
                    if let Some(p_pos) = last_blocking_power {
                        target_pos = (p_pos + 1).min(prereq_pos);
                    }
                }
                if prereq_pos > target_pos {
                    house.base_plan_mut().move_ahead(prereq_pos, target_pos);
                }
            }
        }
    }

    let extra_host: Option<(usize, i32)> = {
        let house = &houses[&owner];
        let nodes = house.base_plan().nodes();
        nodes.iter().enumerate().find_map(|(pos, n)| {
            if n.type_or_control < 0
                || node_satisfied(substrate, overlays, rules, owner, n, registry)
            {
                return None;
            }
            let plug_ty = rules.building_type_at(n.type_or_control)?;
            let host_name = plug_ty.building_upgrade().host()?;
            let host_idx = rules.building_type_index(host_name)?;
            let host_ty = rules.building_type_at(host_idx)?;
            let slots = host_ty.building_upgrade().slots().max(0) as usize;
            if slots == 0 || preset.ext.forbids_building(&host_ty.id) || !tech_allowed(host_ty) {
                return None;
            }
            if find_upgrade_host_cell_in(
                &substrate.entities,
                interner,
                &*houses,
                rules,
                owner,
                plug_ty,
            )
            .is_some()
            {
                return None;
            }
            let pending_hosts = nodes
                .iter()
                .filter(|m| {
                    m.type_or_control == host_idx
                        && !node_satisfied(substrate, overlays, rules, owner, m, registry)
                })
                .count();
            if pending_hosts > 0 {
                return None;
            }
            let standing_hosts = interner
                .get(&host_ty.id)
                .map_or(0, |hid| {
                    house.tracking().owned_count(EntityCategory::Structure, hid)
                })
                .max(0) as usize;
            if !preset.ext.bypasses_build_limit(&host_ty.id)
                && host_ty.build_limit > 0
                && standing_hosts >= host_ty.build_limit as usize
            {
                return None;
            }
            Some((pos.max(1), host_idx))
        })
    };
    if let Some((pos, host_idx)) = extra_host
        && let Some(house) = houses.get_mut(&owner)
    {
        house.base_plan_mut().insert(
            pos,
            BasePlanNode {
                type_or_control: host_idx,
                packed_cell: 0,
                filled: false,
                retry_count: 0,
            },
        );
    }

    Some(tech_chain)
}

/// Proactively schedule ready `PowersUpBuilding=` power-plant upgrades (e.g. power turbines)
/// and preset tech plugs onto owned hosts with a free slot so bare power plants / tech hosts
/// get upgraded promptly instead of remaining bare forever.
#[allow(clippy::too_many_arguments)]
pub(crate) fn splice_ready_building_upgrade(
    substrate: &crate::sim::world::ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    production: &crate::sim::production::ProductionState,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &mut Houses,
    overlays: Option<&OverlayGrid>,
    triggers: &crate::sim::trigger_runtime::TriggerRuntime,
    ext_modules: &crate::sim::ext_modules::ExtModules,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&crate::rules::overlay_types::OverlayTypeRegistry>,
    player_rules: bool,
    dyn_preset: Option<&'static crate::sim::ai_doctrine::AiDoctrinePreset>,
    preset_tech_chain: Option<&[i32]>,
) {
    use crate::sim::ai_base_building::{find_upgrade_host_cell_in, node_satisfied};
    use crate::sim::base_plan::BasePlanNode;

    let is_dynamic_house = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner);
    if !player_rules && !is_dynamic_house {
        return;
    }
    let Some(house) = houses.get(&owner) else {
        return;
    };
    if house.economy().available_money() < 200 || house.base_plan().nodes().len() >= 96 {
        return;
    }
    let nodes = house.base_plan().nodes();
    let first_unsat = nodes
        .iter()
        .position(|n| !node_satisfied(substrate, overlays, rules, owner, n, registry));
    let first_is_core = first_unsat.is_some_and(|u| {
        rules.building_type_at(nodes[u].type_or_control).is_some_and(|t| {
            t.construction_yard
                || (t.power > 0 && t.building_upgrade().host().is_none())
                || crate::sim::commander_bridge::is_refinery(rules, t)
        })
    });
    if first_is_core {
        return;
    }
    let bldg_len = rules.type_array_ids(ObjectCategory::Building).len();
    let sw_disabled =
        crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, &*houses, owner);
    let ready_upg = (0..bldg_len)
        .filter_map(|i| rules.building_type_at(i as i32))
        .find(|upg| {
            let is_power_upg = upg.power > 0 && upg.ai_build_this;
            let is_missing_tech_plug = preset_tech_chain
                .is_some_and(|c| c.contains(&upg.base_plan_type_index))
                && !specific_building_owned_or_installed(
                    &substrate.entities,
                    interner,
                    rules,
                    house,
                    upg.base_plan_type_index,
                );
            upg.building_upgrade().host().is_some()
                && (is_power_upg || is_missing_tech_plug)
                && base_plan_tech_allowed(type_tech_levels, dyn_preset, rules, upg)
                && !dyn_preset.is_some_and(|p| p.ext.forbids_building(&upg.id))
                && !(sw_disabled
                    && !is_missing_tech_plug
                    && (upg.super_weapon.is_some() || upg.super_weapon2.is_some()))
                && find_upgrade_host_cell_in(
                    &substrate.entities,
                    interner,
                    &*houses,
                    rules,
                    owner,
                    upg,
                )
                .is_some()
                && crate::sim::production::buildable_by_player(
                    &substrate.entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    &*houses,
                    triggers,
                    ext_modules,
                    rules,
                    owner,
                    upg,
                )
                && crate::sim::production::player_factory_for_new_order(
                    &substrate.entities,
                    interner,
                    type_tech_levels,
                    production,
                    session,
                    debug_tools,
                    &*houses,
                    triggers,
                    ext_modules,
                    rules,
                    owner,
                    upg,
                )
                .is_some()
        })
        .map(|upg| upg.base_plan_type_index);
    let Some(upg_idx) = ready_upg else {
        return;
    };
    let min_pos = usize::from(
        nodes
            .first()
            .and_then(|n| rules.building_type_at(n.type_or_control))
            .is_some_and(|t| t.construction_yard),
    );
    let target_at = first_unsat.unwrap_or(nodes.len()).max(min_pos).min(nodes.len());
    let existing = nodes.iter().position(|n| {
        n.type_or_control == upg_idx
            && !node_satisfied(substrate, overlays, rules, owner, n, registry)
    });
    if let Some(house) = houses.get_mut(&owner) {
        match existing {
            Some(pos) if pos > target_at => {
                house.base_plan_mut().move_ahead(pos, target_at);
            }
            Some(_) => {}
            None => {
                house.base_plan_mut().insert(
                    target_at,
                    BasePlanNode {
                        type_or_control: upg_idx,
                        packed_cell: 0,
                        filled: false,
                        retry_count: 0,
                    },
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn dynamic_ai_defers_defense_until_production_ready(
    entities: &EntityStore,
    interner: &StringInterner,
    debug_tools: &DebugTools,
    houses: &Houses,
    terrain: Option<&ResolvedTerrainGrid>,
    rules: &RuleSet,
    owner: InternedId,
    tech_chain: Option<&[i32]>,
) -> bool {
    use crate::map::entities::EntityCategory;
    use crate::rules::object_type::FactoryType;

    let Some(preset) =
        crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(debug_tools, houses, rules, owner)
    else {
        return false;
    };
    if !preset.ext.defense_after_production {
        return false;
    }
    let Some(house) = houses.get(&owner) else {
        return false;
    };
    if let Some(chain) = tech_chain
        && chain
            .iter()
            .any(|&b_idx| !specific_building_owned_or_installed(entities, interner, rules, house, b_idx))
    {
        return true;
    }
    let mut live_rax = 0usize;
    let mut live_wf = 0usize;
    let mut live_air = 0usize;
    let mut live_runway = 0usize;
    let mut live_ship = 0usize;
    for &bid in entities.owned_ids(owner, EntityCategory::Structure) {
        let Some(e) = entities.get(bid) else {
            continue;
        };
        if !e.lifecycle.object_alive() || e.lifecycle.in_limbo() || e.death.is_dying() {
            continue;
        }
        let Some(ty) = interner.object_type(e.type_ref(), rules) else {
            continue;
        };
        match ty.factory_type() {
            Some(FactoryType::InfantryType) if !ty.is_base_defense => live_rax += 1,
            Some(FactoryType::UnitType) if !ty.naval && !ty.is_base_defense => live_wf += 1,
            Some(FactoryType::UnitType) if ty.naval && !ty.is_base_defense => live_ship += 1,
            Some(FactoryType::AircraftType) if !ty.naval && !ty.is_base_defense => {
                if preset.ext.is_runway_type(&ty.id) {
                    live_runway += 1;
                } else {
                    live_air += 1;
                }
            }
            _ => {}
        }
    }
    let country = interner.resolve(house.house_type_id());
    let side = house.side_index();
    let cross = preset.ext.cross_subfaction;
    let cap_target = |opt_cap: Option<u8>, sample: Option<&ObjectType>| -> usize {
        let Some(c) = opt_cap else {
            return 0;
        };
        let Some(ty) = sample else {
            return 0;
        };
        let raw = usize::from(c);
        if !preset.ext.bypasses_build_limit(&ty.id) && ty.build_limit > 0 {
            raw.min(ty.build_limit as usize)
        } else {
            raw
        }
    };
    let rax_ty = crate::sim::ai_buildable::first_buildable_from_array_for_side(
        rules,
        &rules.build_barracks_types,
        country,
        side,
        true,
        cross,
    )
    .filter(|t| !preset.ext.forbids_building(&t.id));
    if live_rax < cap_target(preset.ext.factory_caps.barracks, rax_ty) {
        return true;
    }
    let wf_ty = crate::sim::ai_buildable::first_buildable_from_array_for_side(
        rules,
        &rules.build_weapons_types,
        country,
        side,
        true,
        cross,
    )
    .filter(|t| !preset.ext.forbids_building(&t.id));
    if live_wf < cap_target(preset.ext.factory_caps.war_factory, wf_ty) {
        return true;
    }
    let bldg_len = rules.type_array_ids(ObjectCategory::Building).len();
    let country_masks = crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country);
    let air_ty = (0..bldg_len)
        .filter_map(|i| rules.building_type_at(i as i32))
        .find(|ty| {
            ty.factory_type() == Some(FactoryType::AircraftType)
                && !ty.naval
                && !ty.is_base_defense
                && !preset.ext.is_runway_type(&ty.id)
                && !preset.ext.forbids_building(&ty.id)
                && if cross {
                    crate::sim::ai_buildable::candidate_allowed_cross_subfaction(
                        ty,
                        country,
                        side,
                        true,
                        rules,
                    )
                } else {
                    crate::sim::ai_buildable::candidate_allowed(ty, country_masks, side, true, rules)
                }
        });
    if live_air < cap_target(preset.ext.factory_caps.airfield, air_ty) {
        return true;
    }
    if let Some(rcap) = preset.ext.factory_caps.runway
        && !preset.ext.factory_caps.runway_types.is_empty()
    {
        let runway_ty = preset
            .ext
            .factory_caps
            .runway_types
            .iter()
            .filter_map(|id| rules.object_in_category(ObjectCategory::Building, id))
            .find(|ty| {
                !preset.ext.forbids_building(&ty.id)
                    && (crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(
                        Some(preset),
                        rules,
                        ty,
                    ) || if cross {
                        crate::sim::ai_buildable::side_cross_subfaction_admits(
                            ty, country, side, rules,
                        )
                    } else {
                        crate::sim::ai_buildable::owner_allows(ty, country_masks.owner_bit(), rules)
                    })
            });
        if live_runway < cap_target(Some(rcap), runway_ty) {
            return true;
        }
    }
    if house.ai_production().naval_allowed() && map_has_water_cells(terrain) {
        let ship_ty = crate::sim::ai_buildable::first_buildable_from_array_for_side(
            rules,
            &rules.shipyard_types,
            country,
            side,
            true,
            cross,
        )
        .filter(|t| !preset.ext.forbids_building(&t.id));
        if live_ship < cap_target(preset.ext.factory_caps.shipyard, ship_ty) {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stamp_defense_crawl_reservation(
    base_reservations: &mut CellReservationGrid,
    houses: &mut Houses,
    terrain: Option<&ResolvedTerrainGrid>,
    rules: &RuleSet,
    owner: InternedId,
    ty: &ObjectType,
    rx: u16,
    ry: u16,
) {
    let Some(house_index) = crate::sim::world::base_reservation_house_index(houses, owner) else {
        return;
    };
    let spacing = rules.ai_base_spacing.clamp(0, 32);
    let (fw, fh) = ty.foundation.dimensions();
    let rect = crate::sim::cell_rect::CellRect::new(
        i32::from(rx).saturating_sub(spacing),
        i32::from(ry).saturating_sub(spacing),
        i32::from(fw).saturating_add(spacing.saturating_mul(2)),
        i32::from(fh).saturating_add(spacing.saturating_mul(2)),
    );
    base_reservations.reserve_rect(terrain, rect, house_index);
    if let Some(house) = houses.get_mut(&owner) {
        house
            .base_reservation_mut()
            .update_bounds(rect.x, rect.y, rect.width, rect.height);
    }
    let px0 = rect.x.saturating_sub(1);
    let py0 = rect.y.saturating_sub(1);
    let px1 = rect.x.saturating_add(rect.width).saturating_add(1);
    let py1 = rect.y.saturating_add(rect.height).saturating_add(1);
    for y in py0..py1 {
        for x in px0..px1 {
            let mask =
                base_reservations.house_reservation_neighbor_mask(terrain, x, y, house_index);
            let packed = pack_base_plan_cell(x, y);
            if let Some(house) = houses.get_mut(&owner) {
                match mask {
                    0x0000_00ff => house.base_reservation_mut().remove_perimeter_cell(packed),
                    1..=0x0000_00fe => house
                        .base_reservation_mut()
                        .append_perimeter_cell_if_absent(packed),
                    _ => {}
                }
            }
        }
    }
}

/// Handle dynamic AI post-placement stabilization for immediately converting or
/// self-consuming structures (e.g. a defense/special building that morphs into
/// another `BuildingType` or vanishes immediately upon placement).
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_dynamic_ai_building_placed(
    entities: &EntityStore,
    houses: &mut Houses,
    debug_tools: &mut DebugTools,
    owner: InternedId,
    ty: &ObjectType,
    product: u64,
    node: Option<usize>,
    site: (i16, i16),
) {
    use crate::sim::base_plan::pack_base_plan_cell;

    let Some(index) = node else {
        return;
    };
    if ty.wall || ty.construction_yard || ty.building_upgrade().host().is_some() {
        return;
    }
    let Some(house) = houses.get_mut(&owner) else {
        return;
    };
    if index >= house.base_plan().nodes().len() {
        return;
    }
    let product_state = entities
        .get(product)
        .filter(|e| e.is_alive() && !e.in_limbo())
        .map(|e| e.seldom.type_facts.base_plan_type_index());
    match product_state {
        Some(live_idx) if live_idx == ty.base_plan_type_index => {}
        Some(converted_idx) if converted_idx >= 0 => {
            house.base_plan_mut().rebind_placed(
                index,
                converted_idx,
                pack_base_plan_cell(i32::from(site.0), i32::from(site.1)),
            );
        }
        _ => {
            house.base_plan_mut().remove(index);
            if ty.base_plan_type_index >= 0 {
                debug_tools
                    .vanished_on_placement_buildings
                    .insert((owner, ty.base_plan_type_index));
            }
        }
    }
}

/// Rebind dynamic AI `filled` base-plan nodes whose building converted in-place
/// on a later frame (e.g. after Construction animation finishes) into a different
/// `BuildingType` at the exact same `(rx, ry)` origin cell. Because a combat-destroyed
/// building leaves its cell empty, this has zero false positives on normal defenses.
pub(crate) fn rebind_converted_dynamic_ai_nodes(
    substrate: &crate::sim::world::ObjectSubstrate,
    houses: &mut Houses,
    debug_tools: &DebugTools,
    owner: InternedId,
) {
    use crate::sim::base_plan::unpack_base_plan_cell;
    use crate::sim::movement::locomotor::MovementLayer;

    if !crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner) {
        return;
    }
    let Some(house) = houses.get_mut(&owner) else {
        return;
    };
    let len = house.base_plan().nodes().len();
    for index in 0..len {
        let node = house.base_plan().nodes()[index];
        if !node.filled || node.packed_cell == 0 || node.type_or_control < 0 {
            continue;
        }
        let (x, y) = unpack_base_plan_cell(node.packed_cell);
        let (Ok(rx), Ok(ry)) = (u16::try_from(x), u16::try_from(y)) else {
            continue;
        };
        let Some(id) = substrate
            .occupancy
            .first_building_on_layer(rx, ry, MovementLayer::Ground)
        else {
            continue;
        };
        let Some(building) = substrate.entities.get(id) else {
            continue;
        };
        if !building.is_alive()
            || building.in_limbo()
            || building.owner() != owner
            || (building.position.rx(), building.position.ry()) != (rx, ry)
        {
            continue;
        }
        let live_idx = building.seldom.type_facts.base_plan_type_index();
        if live_idx >= 0 && live_idx != node.type_or_control {
            house
                .base_plan_mut()
                .rebind_placed(index, live_idx, node.packed_cell);
        }
    }
}

/// Generic attribute-driven check for whether a building has real offensive capability:
/// at least one primary/secondary weapon with `Damage > 0 && !NeverUse`, or `Spawns=`.
pub(crate) fn is_offensive_defense(ty: &ObjectType, rules: &RuleSet) -> bool {
    if ty.spawns.is_some() {
        return true;
    }
    [ty.primary(), ty.weapon_at(1)]
        .into_iter()
        .flatten()
        .any(|id| {
            rules
                .weapon(id)
                .is_some_and(|w| w.damage > 0 && !w.never_use)
        })
}

/// Generic attribute-driven check for pure non-damaging support aura structures
/// (e.g. shield/cloak/buff emitters with `Damage=0` or `NeverUse=yes` weapons) that are
/// not power plants, factories, refineries, ConYards, radar/tech, superweapons, upgrades,
/// or walls.
pub(crate) fn is_support_aura_building(ty: &ObjectType, rules: &RuleSet) -> bool {
    if ty.power > 0
        || ty.factory_type().is_some()
        || ty.refinery
        || ty.construction_yard
        || ty.super_weapon.is_some()
        || ty.super_weapon2.is_some()
        || ty.building_upgrade().host().is_some()
        || ty.wall
    {
        return false;
    }
    if rules
        .build_radar_types
        .iter()
        .chain(rules.build_tech_types.iter())
        .any(|id| id.eq_ignore_ascii_case(&ty.id))
    {
        return false;
    }
    (ty.primary().is_some() || ty.weapon_at(1).is_some()) && !is_offensive_defense(ty, rules)
}

/// Dynamic AI balanced defense weighting: boosts unbuilt defense types (`base * 2`) and
/// applies inverse-stock decay (`base / (1 + owned * 2)`) so expensive single turret types
/// cannot monopolize base defenses.
pub(crate) fn dynamic_defense_effective_weight(base_weight: i32, owned_count: i32) -> i32 {
    let base = base_weight.max(1);
    let owned = owned_count.max(0);
    if owned == 0 {
        base.saturating_mul(2)
    } else {
        (base / (1_i32.saturating_add(owned.saturating_mul(2)))).max(1)
    }
}

#[cfg(all(test, tests_sim_a_b))]
#[path = "ai_base_defense_tests.rs"]
mod tests;

#[cfg(all(test, tests_sim_a_b))]
mod defense_balance_tests {
    use super::*;
    use crate::rules::ini_parser::IniFile;

    #[test]
    fn offensive_defense_and_support_aura_classification_is_attribute_driven() {
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[Weapons]\n0=GunW\n1=AuraW\n\
             [GunW]\nDamage=50\n\
             [AuraW]\nDamage=0\nNeverUse=yes\n\
             [BuildingTypes]\n0=TURR\n1=AURA\n2=SPAWNER\n\
             [TURR]\nPrimary=GunW\nIsBaseDefense=yes\n\
             [AURA]\nPrimary=AuraW\nIsBaseDefense=yes\n\
             [SPAWNER]\nSpawns=HORNET\nIsBaseDefense=yes\n",
        ))
        .unwrap();

        let turr = rules.object("TURR").unwrap();
        let aura = rules.object("AURA").unwrap();
        let spawner = rules.object("SPAWNER").unwrap();

        assert!(is_offensive_defense(turr, &rules));
        assert!(!is_support_aura_building(turr, &rules));

        assert!(!is_offensive_defense(aura, &rules));
        assert!(is_support_aura_building(aura, &rules));

        assert!(is_offensive_defense(spawner, &rules));
        assert!(!is_support_aura_building(spawner, &rules));
    }

    #[test]
    fn dynamic_defense_weight_decays_spammed_expensive_turret_and_boosts_unbuilt() {
        // Expensive turret (base=100) with 2 already owned vs cheaper turret (base=40) with 0 owned.
        let expensive_w = dynamic_defense_effective_weight(100, 2);
        let unbuilt_w = dynamic_defense_effective_weight(40, 0);
        assert_eq!(expensive_w, 20);
        assert_eq!(unbuilt_w, 80);
        assert!(unbuilt_w > expensive_w * 3);

        // Verify weighted_pick strongly favors the unbuilt turret across the full roll range.
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[BuildingTypes]\n0=EXP\n1=CHEAP\n\
             [EXP]\nAntiArmorValue=100\n\
             [CHEAP]\nAntiArmorValue=40\n",
        ))
        .unwrap();
        let exp = rules.object("EXP").unwrap();
        let cheap = rules.object("CHEAP").unwrap();
        let list = [exp, cheap];
        let mut cheap_picks = 0;
        let total = expensive_w + unbuilt_w;
        for roll in 1..=total {
            let picked = weighted_pick(
                &list,
                Category::Armor,
                |_| 0,
                &mut |ty, w| {
                    let owned = if ty.id == "EXP" { 2 } else { 0 };
                    dynamic_defense_effective_weight(w, owned)
                },
                &mut |_, _| roll,
            )
            .unwrap();
            if picked.id == "CHEAP" {
                cheap_picks += 1;
            }
        }
        assert_eq!(cheap_picks, 80);
    }

    #[test]
    fn phase3_r6_coverage_grid_overflow_weighted_pick_negative_build_limit_and_vanished_queue() {
        // 1. Overflowing CoverageGrid dimensions (both zero-wrap 65536x65536 and
        //    nonzero-wrap 65537x65536) must NOT panic on spread; valid small grid updates coverage.
        for (w, h) in [(65536, 65536), (65537, 65536)] {
            let mut bad_grid = CoverageGrid::new((0, 0, w, h));
            assert!(bad_grid.cells().is_empty());
            bad_grid.spread((1, 1), 100);
            assert!(bad_grid.cells().is_empty());
        }
        let mut ok_grid = CoverageGrid::new((0, 0, 16, 16));
        ok_grid.spread((4, 4), 100);
        assert!(ok_grid.cells().iter().any(|&v| v > 0));

        // 2. Huge weights in weighted_pick must not wrap total negative and pass reversed bounds.
        let rules = RuleSet::from_ini(&IniFile::from_str(
            "[Countries]\n0=Americans\n\
             [Sides]\nGDI=Americans\n\
             [Americans]\nSide=GDI\n\
             [BuildingTypes]\n0=GACNST\n1=TURR_A\n2=TURR_B\n3=ONCE_DEF\n4=MIN_DEF\n\
             [GACNST]\nStrength=1000\nConstructionYard=yes\nOwner=Americans\nTechLevel=1\n\
             [TURR_A]\nStrength=400\nOwner=Americans\nTechLevel=1\nIsBaseDefense=yes\nAntiArmorValue=1500000000\n\
             [TURR_B]\nStrength=400\nOwner=Americans\nTechLevel=1\nIsBaseDefense=yes\nAntiArmorValue=1500000000\n\
             [ONCE_DEF]\nStrength=400\nOwner=Americans\nTechLevel=1\nIsBaseDefense=yes\nAntiArmorValue=50\nBuildLimit=-1\n\
             [MIN_DEF]\nStrength=400\nOwner=Americans\nTechLevel=1\nIsBaseDefense=yes\nAntiArmorValue=50\nBuildLimit=-2147483648\n",
        ))
        .unwrap();
        let a = rules.object("TURR_A").unwrap();
        let b = rules.object("TURR_B").unwrap();
        let once = rules.object("ONCE_DEF").unwrap();
        let list = [a, b, once];
        let mut saw_bounds = (0, 0);
        let picked = weighted_pick(
            &list,
            Category::Armor,
            |_| 0,
            &mut |_, w| w,
            &mut |lo, hi| {
                saw_bounds = (lo, hi);
                assert!(lo <= hi, "RNG bounds must never invert on weight overflow");
                hi
            },
        );
        assert_eq!(
            picked.map(|t| t.id.as_str()),
            Some("ONCE_DEF"),
            "3rd candidate beyond i32::MAX cumulative weight must remain reachable"
        );
        // [1.5B, 1.5B, 50] downshifts by 1 -> [750M, 750M, 25], total = 1_500_000_025 <= i32::MAX.
        assert_eq!(saw_bounds, (1, 1_500_000_025));
        assert_eq!(
            weighted_pick(&list, Category::Armor, |_| 0, &mut |_, w| w, &mut |_, _| 750_000_000)
                .map(|t| t.id.as_str()),
            Some("TURR_A")
        );
        assert_eq!(
            weighted_pick(&list, Category::Armor, |_| 0, &mut |_, w| w, &mut |_, _| 750_000_001)
                .map(|t| t.id.as_str()),
            Some("TURR_B")
        );
        // Pigeonhole edge case: [i32::MAX, 1, 1] -> downshifts to [i32::MAX/2, 1, 1]; all 3 reachable!
        let mut idx = 0usize;
        let pigeon_weights = [i32::MAX, 1, 1];
        let pick_mid = weighted_pick(
            &list,
            Category::Armor,
            |_| 0,
            &mut |_, _| {
                let w = pigeon_weights[idx];
                idx += 1;
                w
            },
            &mut |_, hi| hi - 1,
        );
        assert_eq!(
            pick_mid.map(|t| t.id.as_str()),
            Some("TURR_B"),
            "single-weight middle candidate in [i32::MAX, 1, 1] must stay reachable"
        );

        // 3. Exhausted negative BuildLimit (-1) rejected by BOTH general filter & exact-ratio picker;
        //    i32::MIN BuildLimit with 0 produced must NOT be rejected due to wrapping_abs overflow.
        let mut sim = Simulation::with_seed(77);
        sim.set_debug_session_context(crate::sim::cheats::DebugSessionContext::Offline);
        sim.intern_rule_type_ids(&rules);
        let owner = sim.interner.intern("Americans");
        let mut house = crate::sim::house_state::HouseState::new(owner, 0, Some(owner), false, 10_000, 10);
        let once_idx = rules.type_array_index(ObjectCategory::Building, "ONCE_DEF").unwrap();
        house.set_produced_count_for_test(ObjectCategory::Building, once_idx, 1);
        sim.houses.register(house);
        let house_ref = sim.houses.get(&owner).unwrap();
        let once_ty = rules.object("ONCE_DEF").unwrap();
        let min_ty = rules.object("MIN_DEF").unwrap();
        assert!(
            !defense_within_build_limit(
                &sim.substrate.entities,
                &sim.interner,
                &sim.houses,
                &rules,
                owner,
                house_ref,
                once_ty,
                0,
            ),
            "BuildLimit=-1 with produced=1 must be rejected"
        );
        assert!(
            defense_within_build_limit(
                &sim.substrate.entities,
                &sim.interner,
                &sim.houses,
                &rules,
                owner,
                house_ref,
                min_ty,
                0,
            ),
            "BuildLimit=i32::MIN with produced=0 must remain eligible"
        );
        let mut candidates = vec![(once_ty, 1), (min_ty, 1)];
        filter_defense_candidates_for_house(
            &mut candidates,
            &sim.substrate.entities,
            &sim.interner,
            &sim.debug_tools,
            &sim.houses,
            &rules,
            owner,
            house_ref,
            "Americans",
        );
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].0.id, "MIN_DEF");

        // Exact-ratio picker must ALSO reject exhausted BuildLimit=-1 and admit BuildLimit=i32::MIN.
        static LIMIT_EXT: crate::sim::ai_doctrine::AiPresetExt =
            crate::sim::ai_doctrine::AiPresetExt {
                defense_queue: &[
                    crate::sim::ai_doctrine::AiRatioItem {
                        type_id: "ONCE_DEF",
                        weight: 10,
                    },
                    crate::sim::ai_doctrine::AiRatioItem {
                        type_id: "MIN_DEF",
                        weight: 10,
                    },
                ],
                ..crate::sim::ai_doctrine::AiPresetExt::EMPTY
            };
        let limit_preset = crate::sim::ai_doctrine::AiDoctrinePreset {
            id: "test_neg_limit_exact",
            name_zh: "test",
            side_index: 0,
            country_hint: "Americans",
            style: crate::sim::ai_doctrine::AiTacticalStyle::BunkerCrawlArmorPush,
            tempo: crate::sim::ai_doctrine::AiTechTempo::T2Mid,
            preferred_units: &[],
            weights: crate::sim::ai_doctrine::AiRoleWeights::new(20, 20, 20, 10, 10, 10, 5, 5),
            attack_threshold: 10,
            ext: &LIMIT_EXT,
        };
        let ttl = TypeTechLevels::default();
        let chosen_limit = pick_exact_ratio_defense_from_queue(
            &sim.substrate.entities,
            &sim.interner,
            &ttl,
            &sim.debug_tools,
            &sim.houses,
            &rules,
            owner,
            sim.houses.get(&owner).unwrap(),
            "Americans",
            &limit_preset,
        );
        assert_eq!(
            chosen_limit.map(|ty| ty.id.as_str()),
            Some("MIN_DEF"),
            "exact-ratio picker must reject exhausted ONCE_DEF (BuildLimit=-1) and pick MIN_DEF"
        );

        // 4. Exact-ratio picker picks TURR_A first before vanishing, skips vanished TURR_A to pick
        //    surviving TURR_B, and restores TURR_A once the vanished marker is cleared.
        sim.debug_tools.helper_ai_houses.push(owner);
        static VANISH_EXT: crate::sim::ai_doctrine::AiPresetExt =
            crate::sim::ai_doctrine::AiPresetExt {
                defense_queue: &[
                    crate::sim::ai_doctrine::AiRatioItem {
                        type_id: "TURR_A",
                        weight: 10,
                    },
                    crate::sim::ai_doctrine::AiRatioItem {
                        type_id: "TURR_B",
                        weight: 10,
                    },
                ],
                ..crate::sim::ai_doctrine::AiPresetExt::EMPTY
            };
        let preset = crate::sim::ai_doctrine::AiDoctrinePreset {
            id: "test_vanished_exact",
            name_zh: "test",
            side_index: 0,
            country_hint: "Americans",
            style: crate::sim::ai_doctrine::AiTacticalStyle::BunkerCrawlArmorPush,
            tempo: crate::sim::ai_doctrine::AiTechTempo::T2Mid,
            preferred_units: &[],
            weights: crate::sim::ai_doctrine::AiRoleWeights::new(20, 20, 20, 10, 10, 10, 5, 5),
            attack_threshold: 10,
            ext: &VANISH_EXT,
        };
        let before_vanish = pick_exact_ratio_defense_from_queue(
            &sim.substrate.entities,
            &sim.interner,
            &ttl,
            &sim.debug_tools,
            &sim.houses,
            &rules,
            owner,
            sim.houses.get(&owner).unwrap(),
            "Americans",
            &preset,
        );
        assert_eq!(
            before_vanish.map(|ty| ty.id.as_str()),
            Some("TURR_A"),
            "baseline queue order must select TURR_A before vanished marker is recorded"
        );
        sim.debug_tools
            .vanished_on_placement_buildings
            .insert((owner, a.base_plan_type_index));
        let chosen = pick_exact_ratio_defense_from_queue(
            &sim.substrate.entities,
            &sim.interner,
            &ttl,
            &sim.debug_tools,
            &sim.houses,
            &rules,
            owner,
            sim.houses.get(&owner).unwrap(),
            "Americans",
            &preset,
        );
        assert_eq!(
            chosen.map(|ty| ty.id.as_str()),
            Some("TURR_B"),
            "exact-ratio picker must skip vanished TURR_A and select surviving TURR_B"
        );
        sim.debug_tools
            .vanished_on_placement_buildings
            .remove(&(owner, a.base_plan_type_index));
        let after_clear = pick_exact_ratio_defense_from_queue(
            &sim.substrate.entities,
            &sim.interner,
            &ttl,
            &sim.debug_tools,
            &sim.houses,
            &rules,
            owner,
            sim.houses.get(&owner).unwrap(),
            "Americans",
            &preset,
        );
        assert_eq!(
            after_clear.map(|ty| ty.id.as_str()),
            Some("TURR_A"),
            "clearing vanished marker must restore TURR_A selection"
        );
    }
}

/// Deterministic exact-ratio deficit scheduler over `preset.ext.defense_queue`:
/// - Admits any buildable queued defense structure (including `IsBaseDefense=no` +
///   `BuildCat=Combat` or `Anti*Value == 0` heavy emplacements once prerequisites stand);
/// - Enforces `forbidden_buildings`, `unit_caps`, and `BuildLimit` (unless `bypasses_build_limit`);
/// - Prioritizes any buildable `BuildLimit == 1` (or `unit_cap == 1`) structure at count `0`,
///   then minimizes `owned_count / item.weight` via exact integer cross-multiplication
///   (tie-breaking by queue order).
#[allow(clippy::too_many_arguments)]
fn pick_exact_ratio_defense_from_queue<'r>(
    entities: &EntityStore,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &'r RuleSet,
    owner: InternedId,
    house: &crate::sim::house_state::HouseState,
    country_name: &str,
    preset: &crate::sim::ai_doctrine::AiDoctrinePreset,
) -> Option<&'r ObjectType> {
    use crate::map::entities::EntityCategory;

    let ares = rules.ares_form();
    let cross_subfaction = preset.ext.cross_subfaction;
    let country_masks =
        crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country_name);
    let side = house.side_index();

    let mut best_non_vanished: Option<(bool, i32, u16, usize, &'r ObjectType)> = None;
    let mut best_any: Option<(bool, i32, u16, usize, &'r ObjectType)> = None;
    let check_vanished = crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner)
        && !debug_tools.vanished_on_placement_buildings.is_empty();
    for (q_idx, item) in preset.ext.defense_queue.iter().enumerate() {
        if item.weight == 0 || item.type_id.trim().is_empty() {
            continue;
        }
        let Some(ty) = rules.object_in_category(ObjectCategory::Building, item.type_id) else {
            continue;
        };
        if ty.wall
            || ty.gate
            || ty.construction_yard
            || preset.ext.forbids_building(&ty.id)
            || !base_plan_tech_allowed(type_tech_levels, Some(preset), rules, ty)
            || rules
                .base_tech_manifest()
                .get(&ty.id)
                .is_some_and(|e| e.has_ai_lock)
        {
            continue;
        }
        if ty.naval && !house.ai_production().naval_allowed() {
            continue;
        }
        let cap_bypass = crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(
            Some(preset),
            rules,
            ty,
        );
        let tl = if cap_bypass {
            rules
                .base_tech_manifest()
                .get(&ty.id)
                .map_or(ty.tech_level, |e| e.tech_level)
                .clamp(1, 12)
        } else {
            type_tech_levels.get(ty)
        };
        let eff_house_tl = if cap_bypass {
            house.tech_level().max(12)
        } else {
            house.tech_level()
        };
        if tl < 0 || tl > eff_house_tl {
            continue;
        }
        if !cap_bypass {
            if cross_subfaction {
                if crate::sim::ai_buildable::building_requires_foreign_con_yard(
                    rules,
                    ty,
                    country_name,
                    country_masks,
                    side,
                    true,
                ) || !crate::sim::ai_buildable::side_cross_subfaction_admits(
                    ty,
                    country_name,
                    side,
                    rules,
                ) {
                    continue;
                }
            } else {
                if !owner_allows(ty, country_masks.owner_bit(), rules) {
                    continue;
                }
                let required = ty.required_houses_mask(rules);
                if required != u32::MAX && required & country_masks.actual_bit() == 0 {
                    continue;
                }
                let forbidden = ty.forbidden_houses_mask(rules);
                if forbidden != u32::MAX && forbidden & country_masks.actual_bit() != 0 {
                    continue;
                }
            }
        }
        if ares
            && ty
                .techno_combat()
                .prerequisites()
                .negatives()
                .iter()
                .any(|&entry| house_owns_prereq_entry(interner, rules, house, entry))
        {
            continue;
        }
        if ty.building_upgrade().host().is_some()
            && crate::sim::ai_base_building::find_upgrade_host_cell_in(
                entities, interner, houses, rules, owner, ty,
            )
            .is_none()
        {
            continue;
        }
        if !crate::sim::production::owns_prerequisites(entities, interner, rules, house, ty) {
            continue;
        }
        let owned = interner
            .get(&ty.id)
            .map_or(0, |tid| {
                house.tracking().owned_count(EntityCategory::Structure, tid)
            })
            .max(0);
        let unit_cap = dynamic_ai_effective_building_or_unit_cap(debug_tools, Some(preset), ty);
        if let Some(max_alive) = unit_cap
            && owned >= i32::from(max_alive)
        {
            continue;
        }
        let bypass_bl = preset.ext.bypasses_build_limit(&ty.id);
        if !bypass_bl
            && !defense_within_build_limit(
                entities, interner, houses, rules, owner, house, ty, owned,
            )
        {
            continue;
        }
        let is_unique_zero = owned == 0
            && (unit_cap == Some(1) || (!bypass_bl && ty.build_limit.unsigned_abs() == 1));
        let rank_key = (is_unique_zero, owned, item.weight, q_idx, ty);
        let beats = |cur: Option<(bool, i32, u16, usize, &'r ObjectType)>| -> bool {
            match cur {
                None => true,
                Some((best_unique, best_cnt, best_w, best_q_idx, _)) => {
                    if is_unique_zero != best_unique {
                        is_unique_zero
                    } else {
                        let lhs = (owned as u128) * u128::from(best_w);
                        let rhs = (best_cnt as u128) * u128::from(item.weight);
                        lhs < rhs || (lhs == rhs && q_idx < best_q_idx)
                    }
                }
            }
        };
        if beats(best_any) {
            best_any = Some(rank_key);
        }
        let vanished = check_vanished
            && debug_tools
                .vanished_on_placement_buildings
                .contains(&(owner, ty.base_plan_type_index));
        if !vanished && beats(best_non_vanished) {
            best_non_vanished = Some(rank_key);
        }
    }
    best_non_vanished.or(best_any).map(|(_, _, _, _, ty)| ty)
}

/// Shared `BuildLimit=` eligibility check for both exact-ratio defense queues and
/// general base-defense filtering:
/// - `BuildLimit == 0`: never buildable;
/// - `BuildLimit > 0`: live-cap (or Ares shared build-limit remaining);
/// - `BuildLimit < 0`: lifetime produced count strictly below `build_limit.unsigned_abs()`
///   (overflow-safe even for `i32::MIN`).
#[allow(clippy::too_many_arguments)]
fn defense_within_build_limit(
    entities: &EntityStore,
    interner: &StringInterner,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    house: &crate::sim::house_state::HouseState,
    ty: &ObjectType,
    owned: i32,
) -> bool {
    if ty.build_limit == 0 {
        return false;
    }
    if ty.build_limit > 0 {
        if rules.ares_form() {
            crate::sim::production::ares_build_limit_remaining(
                entities, interner, houses, rules, owner, ty,
            ) > 0
        } else {
            owned < ty.build_limit
        }
    } else {
        let produced = rules
            .type_array_index(ObjectCategory::Building, &ty.id)
            .map_or(0, |idx| house.produced_count(ObjectCategory::Building, idx));
        u32::try_from(produced.max(0))
            .is_ok_and(|p| p < ty.build_limit.unsigned_abs())
    }
}

/// Enforce `RequiredHouses=`, `ForbiddenHouses=`, Ares `Prerequisite.Negative=`,
/// and `BuildLimit=` on base-defense candidates (preserving `tech_level <= house.tech_level()`
/// so `TechLevel=-1` AI-only defenses remain eligible).
#[allow(clippy::too_many_arguments)]
fn filter_defense_candidates_for_house(
    candidates: &mut Vec<(&ObjectType, i32)>,
    entities: &EntityStore,
    interner: &StringInterner,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
    house: &crate::sim::house_state::HouseState,
    country_name: &str,
) {
    let dyn_preset = crate::sim::ai_base_defense::dynamic_ai_preset_for_rules(
        debug_tools, houses, rules, owner,
    );
    let cross_subfaction = dyn_preset.is_some_and(|p| p.ext.cross_subfaction);
    let country_masks =
        crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country_name);
    let actual_bit = country_masks.actual_bit();
    let side = house.side_index();
    let ares = rules.ares_form();
    let stock_ares_bypass_limit = dyn_preset.is_none()
        && ares
        && rules.ares_ai_bypasses_build_limit(house.difficulty().table_index());
    candidates.retain(|&(ty, _)| {
        if dyn_preset.is_some_and(|p| p.ext.forbids_building(&ty.id)) {
            return false;
        }
        let cap_bypass = crate::sim::ai_base_defense::dynamic_ai_whitelisted_cap_bypass(
            dyn_preset, rules, ty,
        );
        if !cap_bypass {
            if cross_subfaction && !ty.owner.is_empty() {
                if crate::sim::ai_buildable::building_requires_foreign_con_yard(
                    rules,
                    ty,
                    country_name,
                    country_masks,
                    side,
                    true,
                ) || !crate::sim::ai_buildable::side_cross_subfaction_admits(
                    ty,
                    country_name,
                    side,
                    rules,
                ) {
                    return false;
                }
            } else {
                let required = ty.required_houses_mask(rules);
                if required != u32::MAX && required & actual_bit == 0 {
                    return false;
                }
                let forbidden = ty.forbidden_houses_mask(rules);
                if forbidden != u32::MAX && forbidden & actual_bit != 0 {
                    return false;
                }
            }
        }
        if ares {
            let negatives = ty.techno_combat().prerequisites().negatives();
            if negatives
                .iter()
                .any(|&entry| house_owns_prereq_entry(interner, rules, house, entry))
            {
                return false;
            }
        }
        if let Some(max_alive) =
            dynamic_ai_effective_building_or_unit_cap(debug_tools, dyn_preset, ty)
            && let Some(type_id) = interner.get(&ty.id)
            && house
                .tracking()
                .owned_count(crate::map::entities::EntityCategory::Structure, type_id)
                >= i32::from(max_alive)
        {
            return false;
        }
        let bypass_limit = stock_ares_bypass_limit
            || dyn_preset.is_some_and(|p| p.ext.bypasses_build_limit(&ty.id));
        if !bypass_limit {
            let owned = interner
                .get(&ty.id)
                .map_or(0, |type_id| {
                    house
                        .tracking()
                        .owned_count(crate::map::entities::EntityCategory::Structure, type_id)
                })
                .max(0);
            if !defense_within_build_limit(
                entities, interner, houses, rules, owner, house, ty, owned,
            ) {
                return false;
            }
        }
        true
    });
    // Strictly AFTER all legality filters, skip defense types that vanished on the exact
    // synchronous placement call (impossible for normal combat losses) when another legal
    // defense remains, preventing infinite 1-second re-placement loops.
    if crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner)
        && !debug_tools.vanished_on_placement_buildings.is_empty()
    {
        let has_non_vanishing = candidates.iter().any(|&(ty, _)| {
            !debug_tools
                .vanished_on_placement_buildings
                .contains(&(owner, ty.base_plan_type_index))
        });
        if has_non_vanishing {
            candidates.retain(|&(ty, _)| {
                !debug_tools
                    .vanished_on_placement_buildings
                    .contains(&(owner, ty.base_plan_type_index))
            });
        }
    }
}

fn house_owns_prereq_entry(
    interner: &StringInterner,
    rules: &RuleSet,
    house: &crate::sim::house_state::HouseState,
    entry: crate::rules::prerequisite::Prerequisite,
) -> bool {
    house_owns_prereq_entry_recursive(interner, rules, house, entry, 0)
}

fn house_owns_prereq_entry_recursive(
    interner: &StringInterner,
    rules: &RuleSet,
    house: &crate::sim::house_state::HouseState,
    entry: crate::rules::prerequisite::Prerequisite,
    depth: u8,
) -> bool {
    use crate::map::entities::EntityCategory;
    use crate::rules::prerequisite::Prerequisite;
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

/// Resolve the dynamic AI house's `(primary_sw_cap, secondary_sw_cap)` target counts,
/// combining the active [`crate::sim::ai_doctrine::AiProdSpeed`] tier gradient,
/// `TechRush` floor, and optional preset `max_primary_sw` / `max_secondary_sw` overrides.
pub(crate) fn dynamic_ai_superweapon_target_caps(
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    owner: InternedId,
) -> (usize, usize) {
    let doctrine = debug_tools.ai_doctrine();
    let bug_rush = doctrine.build_mode.allows_dense_multi_factory();
    let (mut primary, mut secondary) = doctrine.prod_speed.superweapon_caps(bug_rush);
    if doctrine.script_for_house(houses, owner) == crate::sim::ai_doctrine::AiScriptProfile::TechRush
    {
        primary = primary.max(1);
    }
    if let Some(preset) = dynamic_ai_preset_for_rules(debug_tools, houses, rules, owner) {
        if let Some(cap) = preset.ext.max_primary_sw {
            primary = usize::from(cap);
        }
        if let Some(cap) = preset.ext.max_secondary_sw {
            secondary = usize::from(cap);
        }
    }
    (primary, secondary)
}

/// When `owner` is an offline dynamic AI with superweapons enabled and `ty` is a
/// non-forbidden terminal superweapon building whose tier/preset target cap exceeds 1,
/// returns `Some(cap)` (strictly `>= 2`). Otherwise returns `None`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn dynamic_ai_superweapon_multi_cap(
    interner: &StringInterner,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    type_tech_levels: &TypeTechLevels,
    owner: InternedId,
    ty: &ObjectType,
) -> Option<usize> {
    if !debug_tools.is_offline()
        || session.execution_topology().is_lockstep()
        || !crate::sim::cheats::trainer_is_dynamic_ai_house(debug_tools, owner)
        || crate::sim::cheats::trainer_ai_sw_disabled(session, debug_tools, houses, owner)
    {
        return None;
    }
    let shell_sw_blocked = !session.game_options().super_weapons
        && [&ty.super_weapon, &ty.super_weapon2]
            .into_iter()
            .flatten()
            .any(|name| {
                rules
                    .super_weapon(name)
                    .is_some_and(|sw| sw.disableable_from_shell)
            });
    if shell_sw_blocked {
        return None;
    }
    let preset = dynamic_ai_preset_for_rules(debug_tools, houses, rules, owner);
    if preset.is_some_and(|p| p.ext.forbids_building(&ty.id)) {
        return None;
    }
    let eff_tl = debug_tools.dynamic_ai_type_tech_levels(type_tech_levels, owner);
    let live_tl = if dynamic_ai_whitelisted_cap_bypass(preset, rules, ty) {
        rules
            .base_tech_manifest()
            .get(&ty.id)
            .map_or(ty.tech_level, |e| e.tech_level)
            .clamp(1, 12)
    } else {
        eff_tl.get(ty)
    };
    if !crate::sim::ai_buildable::is_terminal_superweapon_building(rules, ty, live_tl) {
        return None;
    }
    let (primary_cap, secondary_cap) =
        dynamic_ai_superweapon_target_caps(debug_tools, houses, rules, owner);
    if primary_cap <= 1 && secondary_cap <= 1 {
        return None;
    }
    let house = houses.get(&owner)?;
    let country = interner.resolve(house.house_type_id());
    let side = house.side_index();
    let cross = preset.is_some_and(|p| p.ext.cross_subfaction);
    let country_masks = crate::sim::ai_buildable::CountryBuildMasks::for_country(rules, country);
    let eff_house_tl = if preset.is_some_and(|p| p.ext.bypass_campaign_tech_cap) {
        house.tech_level().max(12)
    } else {
        house.tech_level()
    };
    let ranked = crate::sim::ai_buildable::rank_faction_superweapon_buildings_for_side(
        rules,
        |b| {
            if dynamic_ai_whitelisted_cap_bypass(preset, rules, b) {
                rules
                    .base_tech_manifest()
                    .get(&b.id)
                    .map_or(b.tech_level, |e| e.tech_level)
                    .clamp(1, 12)
            } else {
                eff_tl.get(b)
            }
        },
        eff_house_tl,
        country,
        country_masks,
        side,
        true,
        cross,
    );
    let mut eligible = ranked
        .into_iter()
        .filter_map(|idx| rules.building_type_at(idx))
        .filter(|b| !preset.is_some_and(|p| p.ext.forbids_building(&b.id)));
    let primary_idx = eligible.next().map(|b| b.base_plan_type_index);
    let secondary_idx = eligible.next().map(|b| b.base_plan_type_index);
    let cap = if Some(ty.base_plan_type_index) == primary_idx {
        primary_cap
    } else if Some(ty.base_plan_type_index) == secondary_idx {
        secondary_cap
    } else {
        0
    };
    (cap > 1).then_some(cap)
}

/// Whether an offline dynamic AI house may bypass `BuildLimit=` for terminal superweapon
/// building `ty` (bounded strictly by `dynamic_ai_superweapon_multi_cap`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn dynamic_ai_allows_multi_superweapon_bypass(
    interner: &StringInterner,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    type_tech_levels: &TypeTechLevels,
    owner: InternedId,
    ty: &ObjectType,
) -> bool {
    dynamic_ai_superweapon_multi_cap(
        interner,
        session,
        debug_tools,
        houses,
        rules,
        type_tech_levels,
        owner,
        ty,
    )
    .is_some()
}

/// Raise `BuildLimit=` to the dynamic AI tier/preset superweapon cap when multi-superweapon
/// bypass applies, leaving `BuildLimit=0` (unbuildable) and non-dynamic houses untouched.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_dynamic_ai_superweapon_build_limit(
    limit: i32,
    interner: &StringInterner,
    session: &ScenarioSession,
    debug_tools: &DebugTools,
    houses: &Houses,
    rules: &RuleSet,
    type_tech_levels: &TypeTechLevels,
    owner: InternedId,
    ty: &ObjectType,
) -> i32 {
    let Some(sw_cap) = dynamic_ai_superweapon_multi_cap(
        interner,
        session,
        debug_tools,
        houses,
        rules,
        type_tech_levels,
        owner,
        ty,
    ) else {
        return limit;
    };
    let cap_i32 = i32::try_from(sw_cap).unwrap_or(i32::MAX);
    if limit > 0 {
        limit.max(cap_i32)
    } else if limit < 0 {
        -(limit.wrapping_abs().max(cap_i32))
    } else {
        limit
    }
}

/// Whether a dynamic AI house already has its minimum core production line standing
/// so its first primary/secondary superweapon can jump ahead of mass defense expansion.
#[allow(clippy::too_many_arguments)]
pub(crate) fn dynamic_ai_basic_production_ready(
    interner: &StringInterner,
    house: &crate::sim::house_state::HouseState,
    war_factory: Option<&ObjectType>,
    wf_cap: usize,
    barracks: Option<&ObjectType>,
    rax_cap: usize,
    airfield: Option<&ObjectType>,
    air_cap: usize,
    naval_yard: Option<&ObjectType>,
    naval_cap: usize,
) -> bool {
    use crate::map::entities::EntityCategory;
    let owns_type = |ty: &ObjectType| -> bool {
        interner.get(&ty.id).is_some_and(|tid| {
            house
                .tracking()
                .owned_count(EntityCategory::Structure, tid)
                > 0
        })
    };
    let need_wf = war_factory.is_some() && wf_cap > 0;
    let need_rax = barracks.is_some() && rax_cap > 0;
    if need_wf && !war_factory.is_some_and(owns_type) {
        return false;
    }
    if need_rax && !barracks.is_some_and(owns_type) {
        return false;
    }
    if !need_wf && !need_rax {
        if airfield.is_some() && air_cap > 0 && !airfield.is_some_and(owns_type) {
            return false;
        }
        if airfield.is_none()
            && naval_yard.is_some()
            && naval_cap > 0
            && !naval_yard.is_some_and(owns_type)
        {
            return false;
        }
    }
    true
}

/// Evaluate whether a dynamic AI house is missing its 1st primary or 1st secondary
/// superweapon (or has its only open node buried behind later open nodes such as 36
/// defense slots), returning `(priority_sw_type_index, missing_slots_to_reserve)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn dynamic_ai_priority_first_sw(
    interner: &StringInterner,
    house: &crate::sim::house_state::HouseState,
    nodes: &[crate::sim::base_plan::BasePlanNode],
    stands: impl Fn(&crate::sim::base_plan::BasePlanNode) -> bool,
    can_add_type: impl Fn(&ObjectType) -> bool,
    superweapon: Option<&ObjectType>,
    sw_c: usize,
    secondary_sw: Option<&ObjectType>,
    sec_sw_cap: usize,
    sw_front_at: usize,
    max_nodes: usize,
    basic_prod_ready: bool,
) -> (Option<i32>, usize) {
    use crate::map::entities::EntityCategory;
    let mut missing_slots = 0usize;
    let mut promote_or_insert: Option<i32> = None;
    let sw_front_holds_first_sw = nodes
        .get(sw_front_at)
        .filter(|n| !stands(n))
        .is_some_and(|front_node| {
            [(superweapon, sw_c), (secondary_sw, sec_sw_cap)]
                .into_iter()
                .any(|(sw_opt, cap)| {
                    sw_opt.filter(|_| cap > 0).is_some_and(|ty| {
                        ty.base_plan_type_index == front_node.type_or_control
                            && can_add_type(ty)
                    })
                })
        });
    for (sw_opt, cap) in [(superweapon, sw_c), (secondary_sw, sec_sw_cap)] {
        let Some(ty) = sw_opt.filter(|_| cap > 0) else {
            continue;
        };
        let idx = ty.base_plan_type_index;
        let live = interner.get(&ty.id).map_or(0usize, |tid| {
            house
                .tracking()
                .owned_count(EntityCategory::Structure, tid)
                .max(0) as usize
        });
        let standing_node = nodes
            .iter()
            .any(|n| n.type_or_control == idx && stands(n));
        if live > 0 || standing_node {
            continue;
        }
        let open_pos = nodes
            .iter()
            .position(|n| n.type_or_control == idx && !stands(n));
        if open_pos.is_none() {
            missing_slots += 1;
        }
        if promote_or_insert.is_none() && basic_prod_ready && can_add_type(ty) {
            match open_pos {
                None if nodes.len() < max_nodes.saturating_add(4) => {
                    promote_or_insert = Some(idx);
                }
                Some(pos) if pos > sw_front_at && !sw_front_holds_first_sw => {
                    promote_or_insert = Some(idx);
                }
                _ => {}
            }
        }
    }
    (promote_or_insert, missing_slots)
}

/// Insert an expansion node from `dynamic_ai_crazy_expansion` at `at`; when promoting a
/// buried 1st terminal superweapon node (`live == 0` and no standing copy), removes the
/// buried unsatisfied copy first so `base_plan` never accumulates duplicates.
#[allow(clippy::too_many_arguments)]
pub(crate) fn insert_or_promote_dynamic_ai_plan_node(
    substrate: &crate::sim::world::ObjectSubstrate,
    interner: &StringInterner,
    type_tech_levels: &TypeTechLevels,
    houses: &mut Houses,
    overlays: Option<&OverlayGrid>,
    rules: &RuleSet,
    owner: InternedId,
    registry: Option<&crate::rules::overlay_types::OverlayTypeRegistry>,
    at: usize,
    factory: i32,
) {
    use crate::map::entities::EntityCategory;
    use crate::sim::ai_base_building::{is_superweapon_building, node_satisfied};
    use crate::sim::base_plan::BasePlanNode;

    let Some(house) = houses.get_mut(&owner) else {
        return;
    };
    if factory >= 0
        && let Some(ty) = rules.building_type_at(factory)
        && is_superweapon_building(rules, type_tech_levels, ty)
    {
        let live = interner.get(&ty.id).map_or(0usize, |tid| {
            house
                .tracking()
                .owned_count(EntityCategory::Structure, tid)
                .max(0) as usize
        });
        let has_standing = house.base_plan().nodes().iter().any(|n| {
            n.type_or_control == factory && node_satisfied(substrate, overlays, rules, owner, n, registry)
        });
        if live == 0 && !has_standing
            && let Some(buried) = house
                .base_plan()
                .nodes()
                .iter()
                .enumerate()
                .skip(at)
                .find_map(|(i, n)| {
                    (n.type_or_control == factory
                        && !node_satisfied(substrate, overlays, rules, owner, n, registry))
                    .then_some(i)
                })
        {
            house.base_plan_mut().remove(buried);
        }
    }
    let insert_at = at.min(house.base_plan().nodes().len());
    house.base_plan_mut().insert(
        insert_at,
        BasePlanNode {
            type_or_control: factory,
            packed_cell: 0,
            filled: false,
            retry_count: 0,
        },
    );
}

/// Select the least-built eligible special anchor building (`multi_gunship_spawns` /
/// non-factory non-`defense_queue` `bypass_build_limit_types`) strictly under its
/// tier/explicit cap, counting both `base_plan` nodes and live/in-production structures.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pick_dynamic_ai_bypass_anchor_expansion<'r>(
    interner: &StringInterner,
    debug_tools: &DebugTools,
    house: &crate::sim::house_state::HouseState,
    rules: &'r RuleSet,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    nodes: &[crate::sim::base_plan::BasePlanNode],
    stands: impl Fn(&crate::sim::base_plan::BasePlanNode) -> bool,
    is_legal_expansion_type: impl Fn(&ObjectType) -> bool,
    can_add_type: impl Fn(&ObjectType) -> bool,
) -> (Option<&'r ObjectType>, usize) {
    use crate::map::entities::EntityCategory;

    let Some(p) = preset else {
        return (None, 0);
    };
    let mut candidate: Option<(&'r ObjectType, usize, usize)> = None;
    let iter_ids = p
        .ext
        .multi_gunship_spawns
        .iter()
        .flat_map(|m| m.anchor_buildings.iter().copied())
        .chain(p.ext.bypass_build_limit_types.iter().copied());
    for id in iter_ids {
        let Some(ty) = rules.object_in_category(ObjectCategory::Building, id) else {
            continue;
        };
        if !p.ext.bypasses_build_limit(&ty.id)
            || p.ext.is_in_defense_queue(&ty.id)
            || ty.factory_type().is_some()
            || !is_legal_expansion_type(ty)
            || !can_add_type(ty)
        {
            continue;
        }
        let Some(anchor_cap) = dynamic_ai_bypass_anchor_building_cap(debug_tools, Some(p), ty)
        else {
            continue;
        };
        if anchor_cap == 0 {
            continue;
        }
        let idx = ty.base_plan_type_index;
        let mut standing = 0usize;
        let mut pending = 0usize;
        for n in nodes.iter().filter(|n| n.type_or_control == idx) {
            if stands(n) {
                standing += 1;
            } else {
                pending += 1;
            }
        }
        let owned_live = interner.get(&ty.id).map_or(0usize, |tid| {
            house
                .tracking()
                .owned_count(EntityCategory::Structure, tid)
                .max(0) as usize
        });
        let total = standing.max(owned_live).saturating_add(pending);
        if total < anchor_cap && candidate.is_none_or(|(_, _, best_cnt)| total < best_cnt) {
            candidate = Some((ty, anchor_cap, total));
        }
    }
    candidate.map_or((None, 0), |(ty, cap, _)| (Some(ty), cap))
}

/// Early airfield/runway priority boost for `MassAirAndFlyingArmor` dynamic AIs:
/// once an airfield or runway is buildable, expand up to 3 total air structures early
/// (right after opening power/refinery, ahead of pending T2/T3 tech labs and plugs)
/// so airforce generals field air wings promptly instead of stalling behind T3.
#[allow(clippy::too_many_arguments)]
pub(crate) fn dynamic_ai_mass_air_early_airfield_pick(
    interner: &StringInterner,
    house: &crate::sim::house_state::HouseState,
    rules: &RuleSet,
    preset: Option<&crate::sim::ai_doctrine::AiDoctrinePreset>,
    nodes: &[crate::sim::base_plan::BasePlanNode],
    stands: impl Fn(&crate::sim::base_plan::BasePlanNode) -> bool,
    can_add_type: impl Fn(&ObjectType) -> bool,
    airfield: Option<&ObjectType>,
    air_cap: usize,
    runway_building: Option<&ObjectType>,
    runway_cap: usize,
) -> Option<(usize, i32)> {
    use crate::map::entities::EntityCategory;

    const EARLY_AIR_TARGET: usize = 3;
    let count_single = |ty: &ObjectType| -> usize {
        let idx = ty.base_plan_type_index;
        let mut standing = 0usize;
        let mut pending = 0usize;
        for n in nodes.iter().filter(|n| n.type_or_control == idx) {
            if stands(n) {
                standing += 1;
            } else {
                pending += 1;
            }
        }
        let owned_live = interner.get(&ty.id).map_or(0usize, |tid| {
            house
                .tracking()
                .owned_count(EntityCategory::Structure, tid)
                .max(0) as usize
        });
        standing.max(owned_live).saturating_add(pending)
    };
    let count_runway_pool = || -> usize {
        let Some(p) = preset else {
            return 0;
        };
        let mut standing = 0usize;
        let mut pending = 0usize;
        for n in nodes.iter() {
            if rules
                .building_type_at(n.type_or_control)
                .is_some_and(|t| p.ext.is_runway_type(&t.id))
            {
                if stands(n) {
                    standing += 1;
                } else {
                    pending += 1;
                }
            }
        }
        let owned_live: usize = p
            .ext
            .factory_caps
            .runway_types
            .iter()
            .filter_map(|id| interner.get(id))
            .map(|tid| {
                house
                    .tracking()
                    .owned_count(EntityCategory::Structure, tid)
                    .max(0) as usize
            })
            .sum();
        standing.max(owned_live).saturating_add(pending)
    };
    let eff_cap = |ty: &ObjectType, cap: usize| -> usize {
        let bypass = preset.is_some_and(|p| p.ext.bypasses_build_limit(&ty.id));
        if !bypass && ty.build_limit > 0 {
            cap.min(ty.build_limit as usize)
        } else {
            cap
        }
    };
    let af_total = airfield.map_or(0, count_single);
    let rw_total = if runway_building.is_some() {
        count_runway_pool()
    } else {
        0
    };
    // Count ALL standing/owned + pending aircraft factories (including a `BuildLimit=1`
    // airfield HQ whose `can_add_type` is already false so `airfield` is `None`).
    let total_air = {
        let mut seen_types = std::collections::BTreeSet::new();
        let mut sum = 0usize;
        for b_idx in 0..rules.type_array_ids(ObjectCategory::Building).len() {
            let Some(ty) = rules.building_type_at(b_idx as i32) else {
                continue;
            };
            if ty.factory_type() == Some(crate::rules::object_type::FactoryType::AircraftType)
                && !ty.naval
                && !ty.is_base_defense
                && seen_types.insert(ty.base_plan_type_index)
            {
                sum = sum.saturating_add(count_single(ty));
            }
        }
        sum.max(af_total.saturating_add(rw_total))
    };
    if total_air >= EARLY_AIR_TARGET {
        return None;
    }
    let chosen_idx = airfield
        .filter(|af| {
            let cap = eff_cap(af, air_cap);
            cap > 0 && af_total < cap.min(EARLY_AIR_TARGET) && can_add_type(af)
        })
        .map(|af| af.base_plan_type_index)
        .or_else(|| {
            runway_building
                .filter(|rw| {
                    let cap = eff_cap(rw, runway_cap);
                    cap > 0 && rw_total < cap.min(EARLY_AIR_TARGET) && can_add_type(rw)
                })
                .map(|rw| rw.base_plan_type_index)
        })?;
    // Insert right after ConYard and any unsatisfied opening pure power plant / 1st refinery
    // so early airfields never starve opening power/economy while jumping ahead of T2/T3 labs.
    let insert_at = nodes
        .iter()
        .position(|n| {
            !stands(n)
                && !rules.building_type_at(n.type_or_control).is_some_and(|t| {
                    t.construction_yard
                        || (t.power > 0 && t.building_upgrade().host().is_none())
                        || crate::sim::commander_bridge::is_refinery(rules, t)
                })
        })
        .unwrap_or(nodes.len())
        .max(1)
        .min(nodes.len());
    Some((insert_at, chosen_idx))
}
