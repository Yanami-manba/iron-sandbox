// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Native-shaped CellRect passability and occupancy validators, and the
//! shared cell leaf `CellClass::CheckCellPassability @ 0x004834A0`
//! ([`check_cell_passability`]) that the passability rectangle and every
//! single-cell caller use.
//!
//! These are read-only substrate facades over the existing Rust grids. They do
//! not collapse terrain, overlays, reservations, and object-list occupancy into
//! one store; the point is to expose the two distinct gamemd validator surfaces
//! while preserving the current Rust-native ownership split.

use std::collections::BTreeMap;

use crate::map::playfield::rect_playfield_corners;
#[cfg(any(test, feature = "test-support"))]
use crate::map::resolved_terrain::SharedCellDummySnapshot;
use crate::map::resolved_terrain::{
    OverlayPassability, ResolvedTerrainGrid, SharedCellDummy, zone_class,
};
use crate::rules::locomotor_type::{MovementZone, SpeedType};
use crate::rules::terrain_rules::{LandType, SpeedCostProfile};
use crate::sim::movement::locomotor::MovementLayer;
use crate::sim::occupancy::{OccupancyGrid, RawCellOccupationGrid};
use crate::sim::overlay_grid::OverlayGrid;
use crate::sim::pathfinding::zone_map::ZoneGrid;
use crate::util::direction::DIRECTION_DELTAS;
use crate::util::lepton::BRIDGE_DECK_HEIGHT_LEVELS;

// Fixed cell indexing is map-owned (map::cell_index, F05); sim re-exports
// so runtime consumers keep their paths.
pub use crate::map::cell_index::{CELL_ROW_STRIDE, MAX_CELL_INDEX, cell_linear_index};
pub(crate) use crate::map::cell_index::{canonical_cell_coord, packed_cell_coord};
pub use crate::map::playfield::PlayfieldBounds;

pub use crate::sim::sim_geo::{
    CellRef, NativeStartBounds, canonical_cell_ref, cell_is_in_playfield_height_aware,
    cell_is_in_playfield_height_aware_in_query, cell_is_in_playfield_leptons,
    clamp_cell_to_playfield, get_cellclass_fallback, get_cellclass_fallback_leptons,
    get_cellclass_in_query, native_cell_ref, retained_cell_is_in_playfield,
};
#[cfg(any(test, feature = "test-support"))]
pub use crate::sim::sim_geo::cell_is_in_playfield_geometry_only;

/// Construct [`NativeStartBounds`] from the live [`crate::sim::scenario_session::ScenarioSession`]
/// extents, falling back to `terrain` dimensions in mapless fixtures.
pub fn native_start_bounds_from_session(
    session: &crate::sim::scenario_session::ScenarioSession,
    terrain: &ResolvedTerrainGrid,
) -> NativeStartBounds {
    let (extent_x, extent_y) = if session.map_width() != 0 && session.map_height() != 0 {
        (session.map_width(), session.map_height())
    } else {
        (terrain.width(), terrain.height())
    };
    NativeStartBounds::from_extents(extent_x, extent_y)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The seven arguments of `CellClass::CheckCellPassability @ 0x004834A0`,
/// in native order: `(SpeedType, ignoreInfantry, ignoreVehicles, zone,
/// MovementZone, level, isBridge)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellPassabilityArgs {
    pub speed_type: SpeedType,
    pub ignore_infantry: bool,
    pub ignore_vehicles: bool,
    /// `None` is native zone `-1`: no zone comparison.
    pub zone: Option<u32>,
    pub movement_zone: MovementZone,
    /// `None` is native level `-1`: the deck of a bridge cell, else ground.
    pub level: Option<i16>,
    /// Forwarded to the nested `GetZoneID`, and admits the ground plane of a
    /// bridge cell at its base level.
    pub is_bridge: bool,
}

/// The live map [`check_cell_passability`] reads through one CellClass.
#[derive(Clone, Copy)]
pub(crate) struct CellPassabilityMap<'a> {
    /// The CellClass array. `None` only before Fill, when every CellClass
    /// still holds constructor defaults (pre-Fill `Gather_Start_Positions`).
    pub terrain: Option<&'a ResolvedTerrainGrid>,
    /// Owner of a real cell's `+0x44` overlay identity.
    pub overlays: Option<&'a OverlayGrid>,
    /// `MapClass::GetZoneID @ 0x0056D230` for a zone argument other than -1.
    pub zones: Option<&'a ZoneGrid>,
    /// The query that resolved the cell, reused by the nested zone lookup.
    pub native_cells: Option<&'a crate::map::resolved_terrain::NativeCellQuery<'a>>,
    /// Live `+0x124`/`+0x128` occupation planes.
    pub raw_occupation: Option<&'a RawCellOccupationGrid>,
    /// Without raw planes, a listed object on a layer projects to bit 0x40.
    pub listed_occupancy: Option<&'a OccupancyGrid>,
}

/// The live map's cells, overlays, zones and raw occupation planes, for
/// [`check_cell_passability`] on a cell from the canonical lookup.
pub(crate) fn cell_passability_map<'w>(
    raw_occupation: &'w RawCellOccupationGrid,
    zone_grid: Option<&'w ZoneGrid>,
    terrain: Option<&'w ResolvedTerrainGrid>,
    overlays: Option<&'w OverlayGrid>,
) -> CellPassabilityMap<'w> {
    CellPassabilityMap {
        terrain,
        overlays,
        zones: zone_grid,
        native_cells: None,
        raw_occupation: Some(raw_occupation),
        listed_occupancy: None,
    }
}

/// Deterministic result of `CellClass::CheckCellPassability @ 0x004834A0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IsClearToMoveResult {
    /// Winged returns before CellClass selects a terrain or occupation plane.
    ClearWinged,
    Clear {
        selected_layer: MovementLayer,
    },
    ZoneMismatch,
    LevelMismatch,
    Occupied {
        remaining_bits: u8,
    },
    WallBlocked,
    LandBlocked,
}

impl IsClearToMoveResult {
    /// Whether `0x004834A0` returns true.
    pub(crate) fn admits(self) -> bool {
        matches!(self, Self::ClearWinged | Self::Clear { .. })
    }
}

/// `CellClass::CheckCellPassability @ 0x004834A0` on `cell`, the CellClass
/// its caller looked up. Every port of a native call to `0x004834A0` comes
/// here, directly or through [`check_rect_cell_passability`]
/// (`CellRect::CheckPassability @ 0x0056E7C0`). In order:
/// - Winged admits before any Cell read (`0x004834A7`);
/// - a zone other than -1 must equal `GetZoneID(+0x24, MovementZone,
///   isBridge)` (`0x004834BF..0x004834D6`);
/// - the level selects the ground (`+0x124`) or deck (`+0x128`) occupation
///   byte, or refuses (`0x004834E1..0x00483552`); the ignore arguments mask
///   it with `0xE0`/`0x5F` and any bit left refuses (`0x00483558..0x00483572`);
/// - the land half reads the cell ([`CellLand`], `0x0048357D..0x004835F4`).
pub(crate) fn check_cell_passability(
    cell: &CellRef<'_>,
    args: CellPassabilityArgs,
    map: &CellPassabilityMap<'_>,
) -> IsClearToMoveResult {
    if args.speed_type == SpeedType::Winged {
        return IsClearToMoveResult::ClearWinged;
    }
    let requested_zone = args.zone.filter(|&zone| zone != u32::MAX);
    // Raw row 0xFFFF and the missing-record DWORD 0xFFFFFFFF are distinct;
    // neither is projected through reduced layers. No answer never matches.
    let actual_zone = match (requested_zone, map.terrain, map.zones) {
        (None, _, _) => 0,
        (Some(_), Some(terrain), Some(zones)) => {
            let coord = match cell {
                CellRef::Real(cell) => (cell.rx, cell.ry),
                CellRef::Dummy { cell } => {
                    let (x, y) = cell.snapshot().coord;
                    (x as u16, y as u16)
                }
            };
            zones
                .get_zone_id_native_in_query(
                    terrain,
                    coord,
                    args.movement_zone,
                    args.is_bridge,
                    map.native_cells,
                )
                .unwrap_or(u32::MAX)
        }
        (Some(_), _, _) => u32::MAX,
    };
    let canonical = match cell {
        CellRef::Real(cell) => Some((cell.rx, cell.ry)),
        CellRef::Dummy { .. } => None,
    };
    let (ground_occupation_bits, deck_occupation_bits) = match map.raw_occupation {
        Some(raw) => {
            let key = canonical.map_or(crate::sim::occupancy::RawCellKey::Dummy, |(x, y)| {
                crate::sim::occupancy::RawCellKey::Real(x, y)
            });
            (
                raw.bits_at(key, MovementLayer::Ground),
                raw.bits_at(key, MovementLayer::Bridge),
            )
        }
        None => {
            let listed = |layer| {
                u8::from(canonical.is_some_and(|(x, y)| {
                    map.listed_occupancy
                        .is_some_and(|grid| grid.count_on_layer(x, y, layer) > 0)
                })) * 0x40
            };
            (listed(MovementLayer::Ground), listed(MovementLayer::Bridge))
        }
    };
    let base_level = i16::from(cell.signed_level());
    let has_bridge =
        cell.bridge_flags_0x1180() & crate::map::bridge_facts::BRIDGE_FLAG_STRUCTURAL != 0;
    let requested_level = args.level.filter(|&level| level != -1);
    let fixed_deck_level = if has_bridge && requested_level.is_some() {
        canonical.and_then(|coord| map.terrain?.corrected_high_bridge_deck_level(coord))
    } else {
        None
    };
    evaluate_is_clear_to_move(IsClearToMoveRequest {
        speed_type: args.speed_type,
        movement_zone: args.movement_zone,
        requested_zone,
        actual_zone,
        base_level,
        has_bridge,
        fixed_deck_level,
        requested_level,
        is_bridge: args.is_bridge,
        ground_occupation_bits,
        deck_occupation_bits,
        ignore_infantry: args.ignore_infantry,
        ignore_vehicles: args.ignore_vehicles,
        land: map
            .terrain
            .map(|terrain| CellLand::read(cell, terrain, map.overlays)),
    })
}

/// What the land half of `0x004834A0` reads from its CellClass
/// (`0x0048357D..0x004835DE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellLand {
    /// The row of table `0x0089EA40` the cell's Land (`+0xEC`) selects. A
    /// real cell keeps its resolved row; the shared Dummy keeps only its
    /// Land and indexes the grid's projection of the same rules.
    row: SpeedCostProfile,
    /// The Clear row, which a wall the mover passes switches to
    /// (`0x004835D3`).
    clear_row: SpeedCostProfile,
    /// `Wall=`/`Crushable=` of the type at `+0x44`: the OverlayGrid holds a
    /// real cell's identity, the Dummy its own.
    overlay: Option<OverlayPassability>,
}

impl CellLand {
    fn read(
        cell: &CellRef<'_>,
        terrain: &ResolvedTerrainGrid,
        overlays: Option<&OverlayGrid>,
    ) -> Self {
        let (row, overlay) = match cell {
            CellRef::Real(cell) => (
                cell.speed_costs,
                overlays
                    .and_then(|grid| grid.cell(cell.rx, cell.ry).overlay_id)
                    .map_or(-1, i32::from),
            ),
            CellRef::Dummy { cell } => (
                terrain.land_speed_costs(cell.land_type()),
                cell.overlay_identity_state().0,
            ),
        };
        Self {
            row,
            clear_row: terrain.land_speed_costs(i32::from(LandType::Clear.as_index())),
            overlay: terrain.overlay_passability(overlay),
        }
    }
}

/// The values `0x004834A0` decides on, once read from its CellClass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IsClearToMoveRequest {
    speed_type: SpeedType,
    movement_zone: MovementZone,
    /// `None` corresponds to native zone `-1` (no zone comparison).
    requested_zone: Option<u32>,
    actual_zone: u32,
    /// Native signed `CellClass+0x11B` base level.
    base_level: i16,
    /// Native `CellClass::Flags & 0x100` bridge gate.
    has_bridge: bool,
    /// A live authored deck, if this cell belongs to one.
    fixed_deck_level: Option<i16>,
    /// `None` corresponds to native level `-1` (select bridge occupation on a bridge cell).
    requested_level: Option<i16>,
    is_bridge: bool,
    /// Native normal `OccupationFlags+0x124` low byte.
    ground_occupation_bits: u8,
    /// Native alternate `AltOccupationFlags+0x128` low byte.
    deck_occupation_bits: u8,
    ignore_infantry: bool,
    ignore_vehicles: bool,
    /// `None` without a CellClass array (pre-Fill): VERA admits. Native's
    /// constructor-default cells read the Clear row, which refuses Float and
    /// FloatBeach; the one such caller, the pre-Fill start search, passes
    /// Track, which that row admits.
    land: Option<CellLand>,
}

fn evaluate_is_clear_to_move(input: IsClearToMoveRequest) -> IsClearToMoveResult {
    if input.speed_type == SpeedType::Winged {
        return IsClearToMoveResult::ClearWinged;
    }

    if input
        .requested_zone
        .is_some_and(|requested| requested != input.actual_zone)
    {
        return IsClearToMoveResult::ZoneMismatch;
    }

    let deck_level = input.fixed_deck_level.unwrap_or_else(|| {
        input
            .base_level
            .saturating_add(BRIDGE_DECK_HEIGHT_LEVELS as i16)
    });
    let selected_layer = match input.requested_level {
        // Native 4834A0 tests the ground first. A fixed deck can coincide
        // with the ground; a request for that deck must still see its list.
        Some(level) if input.has_bridge && input.fixed_deck_level == Some(level) => {
            MovementLayer::Bridge
        }
        Some(level) if level == input.base_level => {
            if input.has_bridge && !input.is_bridge {
                return IsClearToMoveResult::LevelMismatch;
            }
            MovementLayer::Ground
        }
        Some(level) if input.has_bridge && level == deck_level => MovementLayer::Bridge,
        Some(_) => return IsClearToMoveResult::LevelMismatch,
        None if input.has_bridge => MovementLayer::Bridge,
        None => MovementLayer::Ground,
    };

    let mut remaining_bits = match selected_layer {
        MovementLayer::Bridge => input.deck_occupation_bits,
        _ => input.ground_occupation_bits,
    };
    if input.ignore_infantry {
        remaining_bits &= 0xE0;
    }
    if input.ignore_vehicles {
        remaining_bits &= 0x5F;
    }
    if remaining_bits != 0 {
        return IsClearToMoveResult::Occupied { remaining_bits };
    }

    let Some(land) = input.land else {
        return IsClearToMoveResult::Clear { selected_layer };
    };
    // A Wall= type admits Destroyer, AmphibiousDestroyer, InfantryDestroyer
    // (`0x004835A2..0x004835AC`) and CrusherAll (`0x004835C5`); Crusher and
    // AmphibiousCrusher only when it is Crushable= (`0x004835B1..0x004835C3`).
    // The test precedes the deck bypass, so a wall refuses on a deck too.
    let row = match land.overlay {
        Some(overlay) if overlay.wall => {
            let passes = matches!(
                input.movement_zone,
                MovementZone::Destroyer
                    | MovementZone::AmphibiousDestroyer
                    | MovementZone::InfantryDestroyer
                    | MovementZone::CrusherAll
            ) || (overlay.crushable
                && matches!(
                    input.movement_zone,
                    MovementZone::Crusher | MovementZone::AmphibiousCrusher
                ));
            if !passes {
                return IsClearToMoveResult::WallBlocked;
            }
            land.clear_row
        }
        _ => land.row,
    };
    // `0x004835DE..0x004835F4`: a cost equal to 0.0 refuses unless the deck
    // was selected. A row the scenario rules lack reads as 0.0.
    if selected_layer != MovementLayer::Bridge
        && row
            .cost_for_speed_type(input.speed_type)
            .is_none_or(|cost| cost.is_zero())
    {
        return IsClearToMoveResult::LandBlocked;
    }
    IsClearToMoveResult::Clear { selected_layer }
}

impl CellRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn single(rx: u16, ry: u16) -> Self {
        Self::new(rx as i32, ry as i32, 1, 1)
    }
}

/// Native CellRect scan: x outer, y inner, wrapping endpoints and signed
/// comparisons. Returning false from `visit` stops at the first failed cell.
pub(crate) fn scan_cell_rect(rect: CellRect, mut visit: impl FnMut(i32, i32) -> bool) -> bool {
    let end_x = rect.x.wrapping_add(rect.width);
    let end_y = rect.y.wrapping_add(rect.height);
    let mut x = rect.x;
    while x < end_x {
        let mut y = rect.y;
        while y < end_y {
            if !visit(x, y) {
                return false;
            }
            y = y.wrapping_add(1);
        }
        x = x.wrapping_add(1);
    }
    true
}

/// Sparse authority for CellClass `+0xDC`. A fixed-stride coordinate selects a
/// real entry only when the active terrain has an allocated CellClass pointer;
/// every invalid or valid-but-unallocated lookup shares `dummy_mask`.
///
/// One bit per House id. Native allocates a 32-bit word per cell, and the
/// retail game never holds more than thirty-two Houses; VERA's offline
/// 256-bit House reservation word (`[u64; 4]`) supporting up to 256 Houses
/// (`0..=255`) with zero heap allocation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ReservationBits([u64; 4]);

impl ReservationBits {
    const ZERO: Self = Self([0; 4]);

    #[inline]
    const fn is_zero(self) -> bool {
        (self.0[0] | self.0[1] | self.0[2] | self.0[3]) == 0
    }

    #[inline]
    const fn single(bit: u32) -> Self {
        let mut words = [0u64; 4];
        words[((bit >> 6) & 3) as usize] = 1u64 << (bit & 63);
        Self(words)
    }

    #[inline]
    const fn intersects(self, other: Self) -> bool {
        ((self.0[0] & other.0[0])
            | (self.0[1] & other.0[1])
            | (self.0[2] & other.0[2])
            | (self.0[3] & other.0[3]))
            != 0
    }

    #[inline]
    fn or_assign(&mut self, other: Self) {
        self.0[0] |= other.0[0];
        self.0[1] |= other.0[1];
        self.0[2] |= other.0[2];
        self.0[3] |= other.0[3];
    }

    #[inline]
    fn and_not_assign(&mut self, other: Self) {
        self.0[0] &= !other.0[0];
        self.0[1] &= !other.0[1];
        self.0[2] &= !other.0[2];
        self.0[3] &= !other.0[3];
    }

    #[inline]
    const fn low_u128(self) -> u128 {
        (self.0[0] as u128) | ((self.0[1] as u128) << 64)
    }

    #[inline]
    const fn high_u128(self) -> u128 {
        (self.0[2] as u128) | ((self.0[3] as u128) << 64)
    }

    #[inline]
    const fn from_u128_pair(low: u128, high: u128) -> Self {
        Self([
            low as u64,
            (low >> 64) as u64,
            high as u64,
            (high >> 64) as u64,
        ])
    }

    #[inline]
    fn or_u32_group(&mut self, group: u32, word: u32) {
        let word_idx = ((group >> 1) & 3) as usize;
        let shift = (group & 1) * 32;
        self.0[word_idx] |= u64::from(word) << shift;
    }

    #[inline]
    const fn u32_group(self, group: u32) -> u32 {
        let word_idx = ((group >> 1) & 3) as usize;
        let shift = (group & 1) * 32;
        (self.0[word_idx] >> shift) as u32
    }
}

/// Sparse cell reservation flags matching `CellClass+0xDC` (`ReservedFlags`).
/// Skirmish seats up to 240 players beside Neutral and Special, so the word
/// widens to 256 bits (`[u64; 4]`, [`crate::skirmish_launch::SKIRMISH_MAX_SLOT_COUNT`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CellReservationGrid {
    #[serde(with = "saved_reservations")]
    masks: BTreeMap<(u16, u16), ReservationBits>,
    /// Native save iterates allocated CellClass pointers only. The process-global
    /// fallback CellClass is reconstructed cleared during load/Resize.
    #[serde(skip)]
    dummy_mask: ReservationBits,
}

// Saves have always held a map from (u16, u16) to a 32-bit reservation word.
// A real cell uses at most ten coordinate bits. The top two bits of the saved
// x select groups 0..3 (houses 0..127), and the top bit of y selects the upper
// bank of groups 4..7 (houses 128..255).
mod saved_reservations {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serializer, ser::SerializeMap};

    use super::ReservationBits;

    const GROUP_X_SHIFT: u32 = u16::BITS - 2;
    const GROUP_Y_SHIFT: u32 = u16::BITS - 1;
    const _: () = assert!(crate::map::cell_index::MAX_CELL_SIDE <= 1 << GROUP_X_SHIFT);

    fn words(
        cells: &BTreeMap<(u16, u16), ReservationBits>,
    ) -> impl Iterator<Item = ((u16, u16), u32)> + '_ {
        cells.iter().flat_map(|(&(x, y), &bits)| {
            (0..8_u32).filter_map(move |group| {
                let word = bits.u32_group(group);
                if word == 0 {
                    return None;
                }
                let gx = (group & 3) as u16;
                let gy = ((group >> 2) & 1) as u16;
                Some(((x | (gx << GROUP_X_SHIFT), y | (gy << GROUP_Y_SHIFT)), word))
            })
        })
    }

    pub(super) fn serialize<S: Serializer>(
        cells: &BTreeMap<(u16, u16), ReservationBits>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(words(cells).count()))?;
        for (key, word) in words(cells) {
            map.serialize_entry(&key, &word)?;
        }
        map.end()
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<(u16, u16), ReservationBits>, D::Error> {
        let mut cells: BTreeMap<(u16, u16), ReservationBits> = BTreeMap::new();
        for ((saved_x, saved_y), word) in BTreeMap::<(u16, u16), u32>::deserialize(deserializer)? {
            let x = saved_x & (u16::MAX >> 2);
            let y = saved_y & (u16::MAX >> 1);
            let gx = u32::from(saved_x >> GROUP_X_SHIFT);
            let gy = u32::from(saved_y >> GROUP_Y_SHIFT);
            let group = gx | (gy << 2);
            if x >= crate::map::cell_index::MAX_CELL_SIDE
                || y >= crate::map::cell_index::MAX_CELL_SIDE
            {
                return Err(serde::de::Error::custom("invalid reservation cell"));
            }
            if word != 0 {
                cells.entry((x, y)).or_default().or_u32_group(group, word);
            }
        }
        Ok(cells)
    }
}

#[derive(Debug, Clone)]
enum ReservationCellSelection {
    Real(u16, u16),
    SharedDummy(SharedCellDummy),
    /// Unit-level/detached callers have no persistent shared dummy coordinate,
    /// but retain the existing real fixed-stride versus fallback mask split.
    DetachedDummy {
        requested: (i32, i32),
    },
}

impl ReservationCellSelection {
    fn live_coord(&self) -> (i32, i32) {
        match self {
            Self::Real(rx, ry) => (i32::from(*rx), i32::from(*ry)),
            Self::SharedDummy(cell) => cell.snapshot().coord,
            Self::DetachedDummy { requested } => *requested,
        }
    }
}

fn resolve_reservation_cell(
    terrain: Option<&ResolvedTerrainGrid>,
    x: i32,
    y: i32,
) -> ReservationCellSelection {
    let Some(terrain) = terrain else {
        return canonical_cell_coord(x, y).map_or_else(
            || ReservationCellSelection::DetachedDummy {
                requested: packed_cell_coord(x, y),
            },
            |(rx, ry)| ReservationCellSelection::Real(rx, ry),
        );
    };
    match get_cellclass_fallback(Some(terrain), x, y) {
        CellRef::Real(cell) => ReservationCellSelection::Real(cell.rx, cell.ry),
        CellRef::Dummy { cell } => ReservationCellSelection::SharedDummy(cell),
    }
}

pub(crate) fn resolve_reservation_real_cell(
    terrain: Option<&ResolvedTerrainGrid>,
    x: i32,
    y: i32,
) -> Option<(u16, u16)> {
    match resolve_reservation_cell(terrain, x, y) {
        ReservationCellSelection::Real(rx, ry) => Some((rx, ry)),
        ReservationCellSelection::SharedDummy(_)
        | ReservationCellSelection::DetachedDummy { .. } => None,
    }
}

impl CellReservationGrid {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reserve(
        &mut self,
        terrain: Option<&ResolvedTerrainGrid>,
        x: i32,
        y: i32,
        reservation_arg: i32,
    ) {
        let mask = reservation_mask(reservation_arg);
        if mask.is_zero() {
            return;
        }
        match resolve_reservation_cell(terrain, x, y) {
            ReservationCellSelection::Real(rx, ry) => {
                self.masks.entry((rx, ry)).or_default().or_assign(mask);
            }
            ReservationCellSelection::SharedDummy(_)
            | ReservationCellSelection::DetachedDummy { .. } => self.dummy_mask.or_assign(mask),
        }
    }

    pub fn clear(
        &mut self,
        terrain: Option<&ResolvedTerrainGrid>,
        x: i32,
        y: i32,
        reservation_arg: i32,
    ) {
        let mask = reservation_mask(reservation_arg);
        if mask.is_zero() {
            return;
        }
        match resolve_reservation_cell(terrain, x, y) {
            ReservationCellSelection::Real(rx, ry) => {
                let cell = (rx, ry);
                if let Some(bits) = self.masks.get_mut(&cell) {
                    bits.and_not_assign(mask);
                    if bits.is_zero() {
                        self.masks.remove(&cell);
                    }
                }
            }
            ReservationCellSelection::SharedDummy(_)
            | ReservationCellSelection::DetachedDummy { .. } => {
                self.dummy_mask.and_not_assign(mask);
            }
        }
    }

    pub fn raw_mask(&self, terrain: Option<&ResolvedTerrainGrid>, x: i32, y: i32) -> u128 {
        self.raw_bits_for_selection(&resolve_reservation_cell(terrain, x, y))
            .low_u128()
    }

    pub fn raw_mask_words(&self, terrain: Option<&ResolvedTerrainGrid>, x: i32, y: i32) -> [u64; 4] {
        self.raw_bits_for_selection(&resolve_reservation_cell(terrain, x, y)).0
    }

    fn raw_bits_for_selection(&self, cell: &ReservationCellSelection) -> ReservationBits {
        match cell {
            ReservationCellSelection::Real(rx, ry) => self
                .masks
                .get(&(*rx, *ry))
                .copied()
                .unwrap_or(ReservationBits::ZERO),
            ReservationCellSelection::SharedDummy(_)
            | ReservationCellSelection::DetachedDummy { .. } => self.dummy_mask,
        }
    }

    fn raw_bits_for_cell_ref(&self, cell: &CellRef<'_>) -> ReservationBits {
        match cell {
            CellRef::Real(cell) => self
                .masks
                .get(&(cell.rx, cell.ry))
                .copied()
                .unwrap_or(ReservationBits::ZERO),
            CellRef::Dummy { .. } => self.dummy_mask,
        }
    }

    pub fn has_reservation(
        &self,
        terrain: Option<&ResolvedTerrainGrid>,
        x: i32,
        y: i32,
        reservation_arg: i32,
    ) -> bool {
        let mask = reservation_mask(reservation_arg);
        !mask.is_zero()
            && self
                .raw_bits_for_selection(&resolve_reservation_cell(terrain, x, y))
                .intersects(mask)
    }

    pub(crate) fn reserve_rect(
        &mut self,
        terrain: Option<&ResolvedTerrainGrid>,
        rect: CellRect,
        reservation_arg: i32,
    ) {
        scan_cell_rect(rect, |x, y| {
            self.reserve(terrain, x, y, reservation_arg);
            true
        });
    }

    pub(crate) fn clear_rect(
        &mut self,
        terrain: Option<&ResolvedTerrainGrid>,
        rect: CellRect,
        reservation_arg: i32,
    ) {
        scan_cell_rect(rect, |x, y| {
            self.clear(terrain, x, y, reservation_arg);
            true
        });
    }

    /// Same-house reservation connectivity around a center cell. Bits are
    /// N, NE, E, SE, S, SW, W, NW. A center without the requested house bit
    /// returns the native `-1` sentinel as `u32::MAX`.
    pub fn house_reservation_neighbor_mask(
        &self,
        terrain: Option<&ResolvedTerrainGrid>,
        x: i32,
        y: i32,
        reservation_arg: i32,
    ) -> u32 {
        let mask = reservation_mask(reservation_arg);
        if mask.is_zero() {
            return u32::MAX;
        }
        let center = resolve_reservation_cell(terrain, x, y);
        if !self.raw_bits_for_selection(&center).intersects(mask) {
            return u32::MAX;
        }
        let mut result = 0u32;
        for (index, (dx, dy)) in DIRECTION_DELTAS.into_iter().enumerate() {
            let (origin_x, origin_y) = center.live_coord();
            let neighbor = resolve_reservation_cell(
                terrain,
                origin_x.wrapping_add(dx),
                origin_y.wrapping_add(dy),
            );
            if self.raw_bits_for_selection(&neighbor).intersects(mask) {
                result |= 1u32 << index;
            }
        }
        result
    }

    pub(crate) fn entries(&self) -> impl ExactSizeIterator<Item = (u16, u16, u128)> + '_ {
        self.masks
            .iter()
            .map(|(&(rx, ry), &mask)| (rx, ry, mask.low_u128()))
    }

    pub fn entries_full(&self) -> impl ExactSizeIterator<Item = (u16, u16, u128, u128)> + '_ {
        self.masks
            .iter()
            .map(|(&(rx, ry), &mask)| (rx, ry, mask.low_u128(), mask.high_u128()))
    }

    pub fn dummy_mask(&self) -> u128 {
        self.dummy_mask.low_u128()
    }

    pub fn dummy_mask_high(&self) -> u128 {
        self.dummy_mask.high_u128()
    }

    pub(crate) fn restore_saved_dummy_mask(&mut self, mask: u128) {
        self.dummy_mask = ReservationBits::from_u128_pair(mask, 0);
    }

    pub fn restore_saved_dummy_mask_pair(&mut self, low: u128, high: u128) {
        self.dummy_mask = ReservationBits::from_u128_pair(low, high);
    }

    /// Reconstruct only the split `+0xDC` state of the fixed fallback
    /// CellClass; real-cell reservation authority is deliberately untouched.
    ///
    /// `MapClass::Resize @ 0x00565C10` reconstructs the fixed dummy through
    /// `CellClass::Constructor @ 0x0047BBF0`, whose write at `0x0047BC76`
    /// clears `CellClass+0xDC`.
    pub(crate) fn reconstruct_dummy_for_map_resize(&mut self) {
        self.dummy_mask = ReservationBits::ZERO;
    }
}

pub struct CellRectPassabilityContext<'a> {
    /// Optional input-owned fallback identity for this whole nested query.
    pub native_cells: Option<&'a crate::map::resolved_terrain::NativeCellQuery<'a>>,
    pub rect: CellRect,
    pub speed_type: SpeedType,
    pub required_zone_id: Option<u32>,
    pub movement_zone: MovementZone,
    pub required_height_or_level: Option<i16>,
    pub bridge_aware_zone: bool,
    pub reject_any_overlay: bool,
    pub resolved_terrain: Option<&'a ResolvedTerrainGrid>,
    pub overlay_grid: Option<&'a OverlayGrid>,
    pub occupancy: Option<&'a OccupancyGrid>,
    pub zone_grid: Option<&'a ZoneGrid>,
}

pub struct CellRectOccupancyContext<'a> {
    /// Optional input-owned fallback identity for this whole nested query.
    pub native_cells: Option<&'a crate::map::resolved_terrain::NativeCellQuery<'a>>,
    pub rect: CellRect,
    pub reservation_arg: i32,
    pub reservations: Option<&'a CellReservationGrid>,
    pub occupancy: Option<&'a OccupancyGrid>,
    /// Derived index of live TerrainClass objects in the active ground list.
    pub terrain_object_cells: Option<&'a BTreeMap<(u16, u16), u64>>,
    pub resolved_terrain: Option<&'a ResolvedTerrainGrid>,
    pub overlay_grid: Option<&'a OverlayGrid>,
    /// The configured map's final normalized isometric-diamond fields. Absence
    /// rejects the query: active MapClass has no rectangular/unbounded substitute
    /// for `IsRectInPlayfield @ 0x00578390`.
    pub playfield_bounds: Option<PlayfieldBounds>,
}

#[cfg(any(test, feature = "test-support"))]
pub fn check_passability_rect(ctx: CellRectPassabilityContext<'_>) -> bool {
    check_passability_rect_with_raw_occupation(ctx, None)
}

/// Native rectangle query with the caller's live +124/+128 planes. Legacy
/// callers without this authority retain their declared list projection.
pub(crate) fn check_passability_rect_with_raw_occupation(
    ctx: CellRectPassabilityContext<'_>,
    raw: Option<&RawCellOccupationGrid>,
) -> bool {
    scan_cell_rect(ctx.rect, |x, y| {
        check_rect_cell_passability(&ctx, raw, x, y)
    })
}

pub fn check_occupancy_rect(ctx: CellRectOccupancyContext<'_>) -> bool {
    let mask = reservation_mask(ctx.reservation_arg);

    if !scan_cell_rect(ctx.rect, |x, y| {
        occupancy_blocker_at(&ctx, x, y, mask).is_none()
    }) {
        return false;
    }

    rect_playfield_corners(ctx.rect.x, ctx.rect.y, ctx.rect.width, ctx.rect.height)
        .into_iter()
        .all(|cell| {
            cell_is_in_playfield_height_aware_in_query(
                cell,
                ctx.playfield_bounds,
                ctx.resolved_terrain,
                ctx.native_cells,
            )
        })
}

/// Offline `build_on_ruins` variant of [`check_occupancy_rect`]: permits
/// `TerrainObject`s, non-ore non-bridge overlays, and clearable ruin buildings
/// (`is_clearable_ruin_entity`) inside an AI's candidate base rect while still
/// enforcing reservations, ground zone, flat slope, live buildings, and bounds.
pub(crate) fn check_occupancy_rect_allowing_ruins(
    ctx: CellRectOccupancyContext<'_>,
    entities: &crate::sim::entity_store::EntityStore,
    interner: &crate::sim::intern::StringInterner,
    houses: &crate::sim::houses::Houses,
    rules: &crate::rules::ruleset::RuleSet,
    allow_ore: bool,
) -> bool {
    let mask = reservation_mask(ctx.reservation_arg);
    let overlay_reg = rules.overlay_registry();

    if !scan_cell_rect(ctx.rect, |x, y| {
        let cell = get_cellclass_in_query(ctx.resolved_terrain, x, y, ctx.native_cells);
        let canonical = match &cell {
            CellRef::Real(real) => Some((real.rx, real.ry)),
            CellRef::Dummy { .. } => None,
        };
        let reserved = !mask.is_zero()
            && ctx.reservations.is_some_and(|reservations| {
                let raw_bits = match &cell {
                    CellRef::Real(_) => reservations.raw_bits_for_cell_ref(&cell),
                    CellRef::Dummy { .. } if ctx.resolved_terrain.is_some() => {
                        reservations.raw_bits_for_cell_ref(&cell)
                    }
                    CellRef::Dummy { .. } => {
                        reservations.raw_bits_for_selection(&resolve_reservation_cell(None, x, y))
                    }
                };
                raw_bits.intersects(mask)
            });
        if reserved {
            return false;
        }
        if match &cell {
            CellRef::Real(real) => real.slope_type != 0,
            CellRef::Dummy { cell } => cell.snapshot().slope_type != 0,
        } {
            return false;
        }
        let mut has_clearable_ruin_overlay = false;
        if let Some((rx, ry)) = canonical {
            if let Some(oid) = ctx.overlay_grid.and_then(|g| g.cell(rx, ry).overlay_id) {
                let (is_bridge, is_water) = ctx.resolved_terrain.map_or((false, false), |t| {
                    let q = crate::map::resolved_terrain::NativeCellQuery::canonical(t);
                    let id = q.lookup((rx as i16, ry as i16));
                    (
                        q.flags(id) & (0x100 | 0x400) != 0,
                        t.native_cell_is_water_set_tile(id),
                    )
                });
                let is_ore = !allow_ore
                    && overlay_reg
                        .tiberium_type_for_overlay(&rules.tiberium_types, oid)
                        .ok()
                        .flatten()
                        .is_some();
                if is_bridge || is_ore || is_water {
                    return false;
                }
                has_clearable_ruin_overlay = true;
            }
            if ctx.occupancy.is_some_and(|occ| {
                occ.first_building_on_layer(rx, ry, MovementLayer::Ground)
                    .is_some_and(|bid| {
                        !crate::sim::cheats::is_clearable_ruin_entity(
                            entities, interner, houses, rules, bid,
                        )
                    })
            }) {
                return false;
            }
        }
        if !has_clearable_ruin_overlay
            && matches!(&cell, CellRef::Real(real) if real.zone_type != zone_class::GROUND)
        {
            return false;
        }
        true
    }) {
        return false;
    }

    rect_playfield_corners(ctx.rect.x, ctx.rect.y, ctx.rect.width, ctx.rect.height)
        .into_iter()
        .all(|cell| {
            cell_is_in_playfield_height_aware_in_query(
                cell,
                ctx.playfield_bounds,
                ctx.resolved_terrain,
                ctx.native_cells,
            )
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OccupancyBlocker {
    TerrainObject,
    Reservation,
    Overlay,
    ZoneType,
    Slope,
    Building,
}

fn occupancy_blocker_at(
    ctx: &CellRectOccupancyContext<'_>,
    x: i32,
    y: i32,
    reservation_mask: ReservationBits,
) -> Option<OccupancyBlocker> {
    // Native `CellRect::CheckOccupancy @ 0x00586780` resolves the never-null
    // CellClass first. All following columns therefore observe the lookup's
    // shared-dummy coordinate write before their own first-blocker return.
    let cell = get_cellclass_in_query(ctx.resolved_terrain, x, y, ctx.native_cells);
    let canonical = match &cell {
        CellRef::Real(cell) => Some((cell.rx, cell.ry)),
        CellRef::Dummy { .. } => None,
    };

    if canonical.is_some_and(|cell| {
        ctx.terrain_object_cells
            .is_some_and(|terrain| terrain.contains_key(&cell))
    }) {
        return Some(OccupancyBlocker::TerrainObject);
    }
    let reserved = !reservation_mask.is_zero()
        && ctx.reservations.is_some_and(|reservations| {
            let raw_bits = match &cell {
                CellRef::Real(_) => reservations.raw_bits_for_cell_ref(&cell),
                CellRef::Dummy { .. } if ctx.resolved_terrain.is_some() => {
                    reservations.raw_bits_for_cell_ref(&cell)
                }
                // Detached tests have no shared CellClass identity to stamp.
                // Preserve CellReservationGrid's established canonical
                // real-versus-fallback split without inventing dummy state.
                CellRef::Dummy { .. } => {
                    reservations.raw_bits_for_selection(&resolve_reservation_cell(None, x, y))
                }
            };
            raw_bits.intersects(reservation_mask)
        });
    if reserved {
        return Some(OccupancyBlocker::Reservation);
    }
    if canonical.is_some_and(|(rx, ry)| overlay_present(ctx.overlay_grid, rx, ry)) {
        return Some(OccupancyBlocker::Overlay);
    }

    if matches!(&cell, CellRef::Real(cell) if cell.zone_type != zone_class::GROUND) {
        return Some(OccupancyBlocker::ZoneType);
    }
    if match &cell {
        CellRef::Real(cell) => cell.slope_type != 0,
        CellRef::Dummy { cell } => cell.snapshot().slope_type != 0,
    } {
        return Some(OccupancyBlocker::Slope);
    }
    // Original 586846 asks47C520 after every preceding blocker gate.
    if canonical.is_some_and(|(rx, ry)| {
        ctx.occupancy.is_some_and(|occupancy| {
            occupancy
                .first_building_on_layer(rx, ry, MovementLayer::Ground)
                .is_some()
        })
    }) {
        return Some(OccupancyBlocker::Building);
    }
    None
}

/// One cell of `CellRect::CheckPassability @ 0x0056E7C0`: the packed
/// `MapClass::GetCellClass @ 0x005657A0` lookup (`0x0056E7E8..0x0056E832`),
/// which Winged performs too, then the optional any-overlay refusal
/// (`0x0056E832..0x0056E83E`), then [`check_cell_passability`] with both
/// ignore arguments 0 (`0x0056E840..0x0056E859`). Fixed-stride aliases use
/// the real backing CellClass.
pub(crate) fn check_rect_cell_passability(
    ctx: &CellRectPassabilityContext<'_>,
    raw: Option<&RawCellOccupationGrid>,
    x: i32,
    y: i32,
) -> bool {
    let cell = get_cellclass_in_query(ctx.resolved_terrain, x, y, ctx.native_cells);
    if ctx.reject_any_overlay
        && matches!(&cell, CellRef::Real(cell) if overlay_present(ctx.overlay_grid, cell.rx, cell.ry))
    {
        return false;
    }
    check_cell_passability(
        &cell,
        CellPassabilityArgs {
            speed_type: ctx.speed_type,
            ignore_infantry: false,
            ignore_vehicles: false,
            zone: ctx.required_zone_id,
            movement_zone: ctx.movement_zone,
            level: ctx.required_height_or_level,
            is_bridge: ctx.bridge_aware_zone,
        },
        &CellPassabilityMap {
            terrain: ctx.resolved_terrain,
            overlays: ctx.overlay_grid,
            zones: ctx.zone_grid,
            native_cells: ctx.native_cells,
            raw_occupation: raw,
            listed_occupancy: ctx.occupancy,
        },
    )
    .admits()
}

fn overlay_present(overlay_grid: Option<&OverlayGrid>, rx: u16, ry: u16) -> bool {
    overlay_grid
        .map(|grid| grid.cell(rx, ry).overlay_id.is_some())
        .unwrap_or(false)
}

/// Height-aware `MapClass::IsRectInPlayfield @ 0x00578390`: test NW, NE,
/// SW, then SE with native wrapping/truncation and short-circuit order.
/// Missing configured bounds reject instead of substituting a rectangular or
/// unbounded approximation that active MapClass does not have.
#[cfg(any(test, feature = "test-support"))]
fn rect_is_in_playfield_height_aware(
    rect: CellRect,
    bounds: Option<PlayfieldBounds>,
    terrain: Option<&ResolvedTerrainGrid>,
) -> bool {
    let Some(bounds) = bounds else {
        return false;
    };
    rect_playfield_corners(rect.x, rect.y, rect.width, rect.height)
        .into_iter()
        .all(|cell| cell_is_in_playfield_height_aware(cell, Some(bounds), terrain))
}



/// The native ground lists while GameActive(A8E9A0) is set. An absent
/// projection means the caller is in the inactive loading/teardown phase;
/// ScenarioSession.started is a different native byte.
#[derive(Clone, Copy)]
pub(crate) struct BurrowingContents<'a> {
    pub occupancy: &'a OccupancyGrid,
    pub terrain_objects: &'a BTreeMap<(u16, u16), u64>,
}

/// CellClass::PassesTileAndOccupancyChecks486FF0. The incoming Cell pointer
/// survives nested queries: this leaf never resolves its coordinate again.
/// Outside the playfield succeeds immediately; invalid signed tile indices
/// skip only the tile permission, not slope, bridge or active ground lists.
pub(crate) fn cell_allows_burrowing(
    cells: &crate::map::resolved_terrain::NativeCellQuery<'_>,
    cell: crate::map::cell_index::NativeCellIdentity,
    bounds: Option<PlayfieldBounds>,
    contents: Option<BurrowingContents<'_>>,
) -> bool {
    if !retained_cell_is_in_playfield(cell, bounds, cells) {
        return true;
    }
    let terrain = cells.terrain();
    if !terrain.tile_allows_burrowing(terrain.native_cell_tile_index(cell))
        || cells.ground_fields(cell).1 != 0
        || cells.flags(cell) & 0x500 != 0
    {
        return false;
    }
    if let Some(contents) = contents {
        let coord = cells.coord(cell);
        let coord = (coord.0 as u16, coord.1 as u16);
        if contents
            .occupancy
            .first_building_on_layer(coord.0, coord.1, MovementLayer::Ground)
            .is_some()
            || contents.terrain_objects.contains_key(&coord)
        {
            return false;
        }
    }
    true
}



/// One bit per House id (0..=255), where native takes the low five of its
/// 32-bit word. `-1` reserves nothing; other negative arguments keep the native
/// five-bit alias (`-2` is bit 30), so they never reach a widened bit.
fn reservation_mask(reservation_arg: i32) -> ReservationBits {
    // Players + Neutral/Special + reserved slots fill the 256-bit word.
    const _: () = assert!(crate::skirmish_launch::SKIRMISH_HOUSE_SLOT_COUNT <= 256);
    match reservation_arg {
        -1 => ReservationBits::ZERO,
        arg if arg < 0 => ReservationBits::single((arg as u32) & 0x1F),
        arg => ReservationBits::single((arg as u32) & 0xFF),
    }
}

#[cfg(all(test, tests_sim_c_g))]
#[path = "cell_rect_clamp_tests.rs"]
mod clamp_tests;

/// YRpp `CellSpreadEnumerator` (`Helpers/Enumerators.h`): cell offsets from
/// the center outward, ring by ring, clamped to its `Max` of 0x100. Ring 1 is
/// `(0,0), (-1,-1), (0,-1), (1,-1), (-1,0), (1,0), (-1,1), (0,1), (1,1)`.
/// Enumerated as it is walked, as the native enumerator is: a walk builds no
/// list.
pub fn cell_spread_offsets(spread: usize) -> CellSpreadOffsets {
    /// `CellSpreadEnumerator::Max`.
    const MAX_SPREAD: usize = 0x100;
    CellSpreadOffsets {
        spread: spread.min(MAX_SPREAD),
        curspread: 0,
        current: (0, 0),
        has_two: true,
        had_two: true,
    }
}

/// The walk [`cell_spread_offsets`] returns: the enumerator's state.
#[derive(Debug, Clone)]
pub struct CellSpreadOffsets {
    spread: usize,
    curspread: usize,
    current: (i16, i16),
    has_two: bool,
    had_two: bool,
}

impl Iterator for CellSpreadOffsets {
    type Item = (i16, i16);

    fn next(&mut self) -> Option<(i16, i16)> {
        if self.curspread > self.spread {
            return None;
        }
        let cell = self.current;
        self.step();
        Some(cell)
    }
}

impl CellSpreadOffsets {
    /// The enumerator's `operator++`: the cell after `current`.
    fn step(&mut self) {
        let current = &mut self.current;
        if *current == (0, 0) || (current.0 == 1 && current.1 == self.curspread as i16) {
            self.curspread += 1;
            *current = (-1, -(self.curspread as i16));
            self.has_two = true;
            self.had_two = true;
            return;
        }
        if self.has_two {
            current.0 += 1;
            self.has_two = current.0 == 0;
            return;
        }
        if current.0 < 0 {
            current.0 = -current.0;
            self.has_two = self.had_two;
            return;
        }
        current.1 += 1;
        let change_sign = current.1 > 0;
        if change_sign {
            current.1 = -current.1;
        }
        current.0 = (self.curspread as i16 + current.1)
            .wrapping_mul(-2)
            .wrapping_sub(1);
        let diff = current.0 - current.1;
        self.has_two = diff >= 0;
        self.had_two = self.has_two;
        if diff == -1 {
            current.0 += 1;
        } else if diff < 0 {
            current.0 = current
                .1
                .wrapping_neg()
                .wrapping_div(2)
                .wrapping_sub(self.curspread as i16);
        }
        if change_sign {
            current.1 = -current.1;
        }
    }
}

#[cfg(all(test, tests_sim_c_g))]
mod tests {
    use super::*;
    use crate::map::bridge_facts::BRIDGE_FLAG_STRUCTURAL;
    use crate::map::map_file::MapHeader;
    use crate::map::resolved_terrain::test_retail_clear_speed_costs;
    use crate::rules::terrain_rules::SpeedCostProfile;
    use crate::sim::occupancy::CellListInsertion;

    include!("cell_rect_native_tests.rs");

    fn map_header_with_rects(size: (i32, i32), local: [i32; 4]) -> MapHeader {
        MapHeader {
            theater: "TEMPERATE".to_string(),
            fill: "Clear".to_string(),
            level: 0,
            width: size.0 as u32,
            height: size.1 as u32,
            local_left: local[0] as u32,
            local_top: local[1] as u32,
            local_width: local[2] as u32,
            local_height: local[3] as u32,
        }
    }

    fn clear_land() -> CellLand {
        CellLand {
            row: test_retail_clear_speed_costs(),
            clear_row: test_retail_clear_speed_costs(),
            overlay: None,
        }
    }

    fn clear_to_move_request() -> IsClearToMoveRequest {
        IsClearToMoveRequest {
            speed_type: SpeedType::Track,
            movement_zone: MovementZone::Normal,
            requested_zone: None,
            actual_zone: 7,
            base_level: 2,
            has_bridge: false,
            fixed_deck_level: None,
            requested_level: Some(2),
            is_bridge: false,
            ground_occupation_bits: 0,
            deck_occupation_bits: 0,
            ignore_infantry: false,
            ignore_vehicles: false,
            land: Some(clear_land()),
        }
    }

    /// The land half of a request whose cell row refuses every SpeedType.
    fn zero_row_land(overlay: Option<OverlayPassability>) -> Option<CellLand> {
        Some(CellLand {
            row: SpeedCostProfile {
                foot: Some(crate::util::native_x87::NativeF32Bits::POSITIVE_ZERO),
                track: Some(crate::util::native_x87::NativeF32Bits::POSITIVE_ZERO),
                wheel: Some(crate::util::native_x87::NativeF32Bits::POSITIVE_ZERO),
                float: Some(crate::util::native_x87::NativeF32Bits::POSITIVE_ZERO),
                amphibious: Some(crate::util::native_x87::NativeF32Bits::POSITIVE_ZERO),
                float_beach: Some(crate::util::native_x87::NativeF32Bits::POSITIVE_ZERO),
                hover: Some(crate::util::native_x87::NativeF32Bits::POSITIVE_ZERO),
                winged: Some(crate::util::native_x87::NativeF32Bits::ONE),
            },
            overlay,
            ..clear_land()
        })
    }

    const WALL: OverlayPassability = OverlayPassability {
        wall: true,
        crushable: false,
    };

    #[test]
    fn is_clear_to_move_keeps_winged_and_raw_ignore_masks_separate() {
        let winged = IsClearToMoveRequest {
            speed_type: SpeedType::Winged,
            requested_zone: Some(99),
            ground_occupation_bits: 0xFF,
            deck_occupation_bits: 0xFF,
            land: zero_row_land(Some(WALL)),
            ..clear_to_move_request()
        };
        assert_eq!(
            evaluate_is_clear_to_move(winged),
            IsClearToMoveResult::ClearWinged
        );

        let infantry_ignored = IsClearToMoveRequest {
            ground_occupation_bits: 0x01,
            ignore_infantry: true,
            ..clear_to_move_request()
        };
        assert!(matches!(
            evaluate_is_clear_to_move(infantry_ignored),
            IsClearToMoveResult::Clear { .. }
        ));

        let vehicle_ignored = IsClearToMoveRequest {
            ground_occupation_bits: 0x20,
            ignore_vehicles: true,
            ..clear_to_move_request()
        };
        assert!(matches!(
            evaluate_is_clear_to_move(vehicle_ignored),
            IsClearToMoveResult::Clear { .. }
        ));

        let generic_remains = IsClearToMoveRequest {
            ground_occupation_bits: 0x61,
            ignore_infantry: true,
            ignore_vehicles: true,
            ..clear_to_move_request()
        };
        assert_eq!(
            evaluate_is_clear_to_move(generic_remains),
            IsClearToMoveResult::Occupied {
                remaining_bits: 0x40
            }
        );
    }

    #[test]
    fn explicit_fixed_deck_level_selects_deck_occupation() {
        use crate::map::bridge_facts::BRIDGE_FLAG_ANCHOR_SELF;

        let mut terrain = crate::map::resolved_terrain::test_flat_ground_grid(8);
        let cell = terrain.native_cell_identity((3, 3));
        terrain.write_native_cell_flags(cell, BRIDGE_FLAG_ANCHOR_SELF | BRIDGE_FLAG_STRUCTURAL);
        terrain.write_native_cell_level(cell, 8);
        terrain.set_authored_high_bridge_deck(cell, 10);
        let mut listed = OccupancyGrid::new();
        listed.add(
            3,
            3,
            1,
            MovementLayer::Bridge,
            None,
            CellListInsertion::PrependNonBuilding,
        );
        let map = CellPassabilityMap {
            terrain: Some(&terrain),
            overlays: None,
            zones: None,
            native_cells: None,
            raw_occupation: None,
            listed_occupancy: Some(&listed),
        };
        let mut args = mover(SpeedType::Track, MovementZone::Normal);
        let cell = canonical_cell_ref(&terrain, cell);
        args.level = Some(10);
        assert_eq!(
            check_cell_passability(&cell, args, &map),
            IsClearToMoveResult::Occupied {
                remaining_bits: 0x40
            }
        );
        args.level = Some(8);
        assert_eq!(
            check_cell_passability(&cell, args, &map),
            IsClearToMoveResult::Clear {
                selected_layer: MovementLayer::Ground
            }
        );
        args.level = Some(12);
        assert_eq!(
            check_cell_passability(&cell, args, &map),
            IsClearToMoveResult::LevelMismatch
        );
    }

    #[test]
    fn is_clear_to_move_preserves_bridge_and_wall_admission_order() {
        let bridge_unspecified = IsClearToMoveRequest {
            has_bridge: true,
            requested_level: None,
            deck_occupation_bits: 0,
            land: zero_row_land(None),
            ..clear_to_move_request()
        };
        assert_eq!(
            evaluate_is_clear_to_move(bridge_unspecified),
            IsClearToMoveResult::Clear {
                selected_layer: MovementLayer::Bridge
            }
        );

        let bridge_uses_deck_occupation = IsClearToMoveRequest {
            has_bridge: true,
            requested_level: None,
            ground_occupation_bits: 0x40,
            deck_occupation_bits: 0x20,
            ..clear_to_move_request()
        };
        assert_eq!(
            evaluate_is_clear_to_move(bridge_uses_deck_occupation),
            IsClearToMoveResult::Occupied {
                remaining_bits: 0x20
            }
        );

        let base_without_bridge_flag = IsClearToMoveRequest {
            has_bridge: true,
            requested_level: Some(2),
            is_bridge: false,
            ..clear_to_move_request()
        };
        assert_eq!(
            evaluate_is_clear_to_move(base_without_bridge_flag),
            IsClearToMoveResult::LevelMismatch
        );

        let crusher_wall = IsClearToMoveRequest {
            movement_zone: MovementZone::Crusher,
            land: zero_row_land(Some(OverlayPassability {
                wall: true,
                crushable: true,
            })),
            ..clear_to_move_request()
        };
        assert!(matches!(
            evaluate_is_clear_to_move(crusher_wall),
            IsClearToMoveResult::Clear {
                selected_layer: MovementLayer::Ground
            }
        ));

        let normal_wall = IsClearToMoveRequest {
            land: zero_row_land(Some(WALL)),
            ..clear_to_move_request()
        };
        assert_eq!(
            evaluate_is_clear_to_move(normal_wall),
            IsClearToMoveResult::WallBlocked
        );

        // `0x00483598` precedes the `0x004835F2` deck bypass.
        let wall_on_deck = IsClearToMoveRequest {
            has_bridge: true,
            requested_level: None,
            land: zero_row_land(Some(WALL)),
            ..clear_to_move_request()
        };
        assert_eq!(
            evaluate_is_clear_to_move(wall_on_deck),
            IsClearToMoveResult::WallBlocked
        );
    }

    fn mover(speed_type: SpeedType, movement_zone: MovementZone) -> CellPassabilityArgs {
        CellPassabilityArgs {
            speed_type,
            ignore_infantry: false,
            ignore_vehicles: false,
            zone: None,
            movement_zone,
            level: None,
            is_bridge: true,
        }
    }

    /// Clear cells carrying the retail Clear row, with the grid's rule rows
    /// bound as a loaded scenario binds them.
    fn flat_terrain(width: u16, height: u16) -> ResolvedTerrainGrid {
        crate::map::resolved_terrain::test_retail_clear_grid(width, height)
    }

    fn clear_passability_context<'a>(
        rect: CellRect,
        terrain: Option<&'a ResolvedTerrainGrid>,
    ) -> CellRectPassabilityContext<'a> {
        CellRectPassabilityContext {
            native_cells: None,
            rect,
            speed_type: SpeedType::Track,
            required_zone_id: None,
            movement_zone: MovementZone::Normal,
            required_height_or_level: None,
            bridge_aware_zone: false,
            reject_any_overlay: false,
            resolved_terrain: terrain,
            overlay_grid: None,
            occupancy: None,
            zone_grid: None,
        }
    }

    #[test]
    fn cellrect_dummy_land_speed_matches_original_4834a0() {
        use crate::map::resolved_terrain::NativeCellQuery;
        use crate::rules::ini_parser::IniFile;
        use crate::rules::terrain_rules::TerrainRules;
        use crate::sim::occupancy::RawCellKey;

        let native: serde_json::Value = serde_json::from_str(crate::test_fixture::text(
            "tools/procedural_drawing_oracle/rally_input.json",
        ))
        .unwrap();
        let rows = native["passability_cases"].as_array().unwrap();
        assert_eq!(rows.len(), 28);
        for row in rows {
            let input = &row["input"];
            let clear = input["table_clear_factor"].as_f64().unwrap();
            let water = input["table_water_factor"].as_f64().unwrap();
            let rules = TerrainRules::from_ini(&IniFile::from_str(&format!(
                "[Clear]\nFoot={clear}\nAmphibious={clear}\n\
                 [Water]\nFoot={water}\nAmphibious={water}\n"
            )));
            let mut terrain = flat_terrain(1, 1);
            terrain.set_land_speed_rules_for_test(&rules);
            let land = input["land_type"].as_i64().unwrap() as i32;
            let flags = input["flags"].as_u64().unwrap() as u32;
            let level = input["level"].as_i64().unwrap() as i8;
            let dummy = input["identity"] == "dummy";
            let coord = if dummy { (1, 0) } else { (0, 0) };
            if dummy {
                let cell = terrain.shared_cell_dummy();
                cell.test_set_land_type(land);
                cell.write_raw_flags(flags);
                terrain.test_set_dummy_cell_level_slope(level, 0);
            } else {
                let costs = terrain.land_speed_costs(land);
                let cell = &mut terrain.cells_mut_for_test()[0];
                cell.land_type = land as u8;
                cell.speed_costs = costs;
                cell.zone_type = zone_class::GROUND;
                cell.level = level as u8;
                cell.bridge_facts.raw_flags = flags;
            }
            let key = if dummy {
                RawCellKey::Dummy
            } else {
                RawCellKey::Real(0, 0)
            };
            let mut raw = RawCellOccupationGrid::default();
            for (layer, field) in [
                (MovementLayer::Ground, "ground_raw"),
                (MovementLayer::Bridge, "deck_raw"),
            ] {
                raw.write_occupant(key, layer, input[field].as_u64().unwrap() as u8, None, true);
            }
            assert_eq!(input["ignore_infantry"], false);
            assert_eq!(input["ignore_vehicles"], false);
            for isolated in [false, true] {
                terrain.stamp_dummy_cell_requested_coord(99, 98);
                let query = if isolated {
                    NativeCellQuery::isolated(&terrain)
                } else {
                    NativeCellQuery::canonical(&terrain)
                };
                let mut ctx =
                    clear_passability_context(CellRect::single(coord.0, coord.1), Some(&terrain));
                ctx.native_cells = Some(&query);
                ctx.speed_type = match input["speed_type"].as_u64().unwrap() {
                    0 => SpeedType::Foot,
                    4 => SpeedType::Winged,
                    6 => SpeedType::Amphibious,
                    value => panic!("uncovered native speed {value}"),
                };
                ctx.movement_zone = match input["movement_zone"].as_u64().unwrap() {
                    0 => MovementZone::Normal,
                    4 => MovementZone::AmphibiousCrusher,
                    9 => MovementZone::Fly,
                    value => panic!("uncovered native movement zone {value}"),
                };
                let zone = input["required_zone"].as_i64().unwrap();
                ctx.required_zone_id = (zone != -1).then_some(zone as u32);
                let height = input["required_level"].as_i64().unwrap();
                ctx.required_height_or_level = (height != -1).then_some(height as i16);
                ctx.bridge_aware_zone = input["bridge_aware"].as_bool().unwrap();
                assert_eq!(
                    check_rect_cell_passability(
                        &ctx,
                        Some(&raw),
                        i32::from(coord.0),
                        i32::from(coord.1)
                    ),
                    row["accepted"].as_bool().unwrap(),
                    "{input}; isolated={isolated}"
                );
                if isolated {
                    assert_eq!(terrain.dummy_cell_requested_coord(), (99, 98));
                }
            }
        }
    }

    #[test]
    fn gsi_04_01_lookup_allocation_probe_has_no_dummy_side_effect() {
        let mut terrain = flat_terrain(512, 2);
        terrain.test_set_native_allocated_cells(&[(0, 0), (511, 0)]);
        terrain.test_set_dummy_cell_level_slope(-4, 9);
        let _ = get_cellclass_fallback(Some(&terrain), -3, 0);
        assert_eq!(terrain.dummy_cell_requested_coord(), (-3, 0));

        assert!(terrain.cellclass_allocation_probe(0, 0));
        assert!(terrain.cellclass_allocation_probe(-1, 1));
        assert!(!terrain.cellclass_allocation_probe(1, 0));
        assert!(!terrain.cellclass_allocation_probe(512, 0));
        assert!(!terrain.cellclass_allocation_probe(-1, 0));
        assert_eq!(terrain.dummy_cell_requested_coord(), (-3, 0));
        assert_eq!(terrain.dummy_cell_level_slope(), (-4, 9));
    }

    #[test]
    fn playfield_absence_does_not_use_rectangular_or_unbounded_fallback() {
        assert!(!cell_is_in_playfield_height_aware((1, 1), None, None));
        assert!(!rect_is_in_playfield_height_aware(
            CellRect::single(1, 1),
            None,
            None,
        ));
    }

    /// A diamond bounds fixture chosen so the playable region is a clean interior:
    /// pass iff `12 < sx+sy <= 26` AND `sx-sy < 14` AND `sy-sx < 6` (flat terrain,
    /// so the height extension `h = 0`). Derived from the resolved formula in
    /// the canonical MapClass playfield predicate with these five values:
    ///   base=10, off_fc=2, off_100=1, off_104=10, off_108=6
    ///   LOW=off_100*2 = 2; HIGH=2+(off_108+off_100)*2 = 16;
    ///   RIGHT=(off_104+off_fc)*2-base = 14; LEFT=base-off_fc*2 = 6;
    /// so base+LOW=12 (strict low), base+HIGH=26 (inclusive high).
    fn diamond_bounds() -> PlayfieldBounds {
        PlayfieldBounds {
            base: 10,
            off_fc: 2,
            off_100: 1,
            off_104: 10,
            off_108: 6,
        }
    }

    fn occupancy_with_bounds(rect: CellRect) -> CellRectOccupancyContext<'static> {
        CellRectOccupancyContext {
            native_cells: None,
            rect,
            reservation_arg: -1,
            reservations: None,
            occupancy: None,
            terrain_object_cells: None,
            resolved_terrain: None,
            overlay_grid: None,
            playfield_bounds: Some(diamond_bounds()),
        }
    }

    #[test]
    fn gsi_04_05_reservation_rect_scan_wraps_and_empty_rects_still_test_corners() {
        let mut visited = Vec::new();
        assert!(scan_cell_rect(CellRect::new(i32::MAX, 0, 2, 1), |x, y| {
            visited.push((x, y));
            true
        }));
        assert!(
            visited.is_empty(),
            "wrapped endpoint is below the signed start, so native scan skips"
        );
        assert!(check_occupancy_rect(occupancy_with_bounds(CellRect::new(
            13, 13, 0, 0
        ))));
        assert!(!check_occupancy_rect(occupancy_with_bounds(CellRect::new(
            7, 6, 0, 0
        ))));
        assert!(!check_occupancy_rect(occupancy_with_bounds(CellRect::new(
            7, 6, -1, -1
        ))));
    }
}
