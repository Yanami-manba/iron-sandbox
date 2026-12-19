//! Per-pass coarse 8x8-cell spatial enemy presence & CSR entity bucket index
//! for high-density `greatest_threat` target acquisition.
//!
//! Built once per batched pass on the main thread in O(N) and shared read-only
//! across worker threads (100% deterministic, zero interior mutability/locks).

use crate::map::entities::EntityCategory;
use crate::map::resolved_terrain::ResolvedTerrainGrid;
use crate::sim::entity_store::EntityStore;
use crate::sim::intern::InternedId;

/// Live-entity threshold above which the ring walk caps redundant outer-ring
/// evaluations once nearby valid hostile targets have been found.
pub(super) const HIGH_DENSITY_RING_EARLY_EXIT_ENTITIES: usize = 256;
/// Valid hostile candidates scored before high-density ring early-exit triggers.
pub(super) const HIGH_DENSITY_RING_MAX_VALID: u32 = 4;

/// Live-entity threshold above which `global_list_scan` tries an expanding
/// spatial-grid walk before falling back to the full O(N) global entity scan.
pub(super) const SPATIAL_HUNT_ENTITY_THRESHOLD: usize = 128;
/// Maximum expanding ring radius (in cells) searched by `local_spatial_hunt_scan`.
pub(super) const SPATIAL_HUNT_MAX_RING: i32 = 28;
/// Valid hostile candidates scored before `local_spatial_hunt_scan` finishes.
pub(super) const SPATIAL_HUNT_MAX_VALID: u32 = 4;

/// Coarse 8x8-cell per-tick spatial target index mapping each tile to:
/// 1. a 64-bit owner presence bitmask (bits 0..63 = up to 63 distinct houses,
///    bit 63 = overflow bit so 64+ house scenarios stay 100% conservative), and
/// 2. a compact CSR bucket of live ground entities in that tile in deterministic
///    `EntityStore` order.
#[derive(Clone, Debug)]
pub(crate) struct SpatialEnemyTileGrid {
    width_tiles: usize,
    height_tiles: usize,
    owners: Vec<InternedId>,
    tiles: Vec<u64>,
    tile_offsets: Vec<u32>,
    tile_entries: Vec<(InternedId, u64)>,
}

impl SpatialEnemyTileGrid {
    pub(super) const TILE_SHIFT: u32 = 3; // 8x8 cells per tile
    const MAX_EXACT_OWNERS: usize = 63;
    const OVERFLOW_BIT: u64 = 1u64 << 63;

    pub(crate) fn build(entities: &EntityStore, terrain: &ResolvedTerrainGrid) -> Self {
        let width_tiles = (usize::from(terrain.width()) + 7) >> Self::TILE_SHIFT;
        let height_tiles = (usize::from(terrain.height()) + 7) >> Self::TILE_SHIFT;
        let tile_count = width_tiles.saturating_mul(height_tiles);
        let mut owners: Vec<InternedId> = Vec::with_capacity(8);
        let mut tiles = vec![0u64; tile_count];
        if tile_count == 0 {
            return Self {
                width_tiles,
                height_tiles,
                owners,
                tiles,
                tile_offsets: Vec::new(),
                tile_entries: Vec::new(),
            };
        }
        let mut counts = vec![0u32; tile_count];
        let mut live_count = 0usize;
        for entity in entities.values() {
            if !entity.lifecycle.cell_marked() || entity.lifecycle.in_limbo() {
                continue;
            }
            let owner = entity.owner();
            let bit = if let Some(idx) = owners.iter().position(|&o| o == owner) {
                1u64 << idx
            } else if owners.len() < Self::MAX_EXACT_OWNERS {
                let idx = owners.len();
                owners.push(owner);
                1u64 << idx
            } else {
                Self::OVERFLOW_BIT
            };
            let rx = usize::from(entity.position.rx());
            let ry = usize::from(entity.position.ry());
            let tx0 = (rx >> Self::TILE_SHIFT).min(width_tiles - 1);
            let ty0 = (ry >> Self::TILE_SHIFT).min(height_tiles - 1);
            let t0 = ty0 * width_tiles + tx0;
            counts[t0] += 1;
            live_count += 1;
            if entity.category() == EntityCategory::Structure {
                let tx1 = (rx.saturating_add(7) >> Self::TILE_SHIFT).min(width_tiles - 1);
                let ty1 = (ry.saturating_add(7) >> Self::TILE_SHIFT).min(height_tiles - 1);
                for ty in ty0..=ty1 {
                    let row = ty * width_tiles;
                    for tx in tx0..=tx1 {
                        tiles[row + tx] |= bit;
                    }
                }
            } else {
                tiles[t0] |= bit;
            }
        }
        let mut tile_offsets = vec![0u32; tile_count + 1];
        let mut sum = 0u32;
        for (i, &c) in counts.iter().enumerate() {
            tile_offsets[i] = sum;
            sum = sum.saturating_add(c);
        }
        tile_offsets[tile_count] = sum;
        let mut write_pos = tile_offsets[..tile_count].to_vec();
        let mut tile_entries = vec![(InternedId::from_index(0), 0u64); live_count];
        for entity in entities.values() {
            if !entity.lifecycle.cell_marked() || entity.lifecycle.in_limbo() {
                continue;
            }
            let rx = usize::from(entity.position.rx());
            let ry = usize::from(entity.position.ry());
            let tx = (rx >> Self::TILE_SHIFT).min(width_tiles - 1);
            let ty = (ry >> Self::TILE_SHIFT).min(height_tiles - 1);
            let t = ty * width_tiles + tx;
            let pos = write_pos[t] as usize;
            write_pos[t] += 1;
            tile_entries[pos] = (entity.owner(), entity.stable_id());
        }
        Self {
            width_tiles,
            height_tiles,
            owners,
            tiles,
            tile_offsets,
            tile_entries,
        }
    }

    #[inline]
    pub(super) fn width_tiles(&self) -> usize {
        self.width_tiles
    }

    #[inline]
    pub(super) fn height_tiles(&self) -> usize {
        self.height_tiles
    }

    #[inline]
    pub(super) fn tile_mask_at_tile(&self, tx: usize, ty: usize) -> u64 {
        self.tiles[ty * self.width_tiles + tx]
    }

    #[inline]
    pub(super) fn tile_bucket(&self, tx: usize, ty: usize) -> &[(InternedId, u64)] {
        let idx = ty * self.width_tiles + tx;
        let start = self.tile_offsets[idx] as usize;
        let end = self.tile_offsets[idx + 1] as usize;
        &self.tile_entries[start..end]
    }

    #[inline]
    pub(super) fn hostile_mask(&self, mut is_ally_owner: impl FnMut(InternedId) -> bool) -> u64 {
        let mut mask = Self::OVERFLOW_BIT;
        for (idx, &owner) in self.owners.iter().enumerate() {
            if !is_ally_owner(owner) {
                mask |= 1u64 << idx;
            }
        }
        mask
    }

    #[inline]
    pub(super) fn tile_bits(&self, rx: u16, ry: u16) -> u64 {
        let tx = usize::from(rx) >> Self::TILE_SHIFT;
        let ty = usize::from(ry) >> Self::TILE_SHIFT;
        if tx < self.width_tiles && ty < self.height_tiles {
            self.tiles[ty * self.width_tiles + tx]
        } else {
            Self::OVERFLOW_BIT
        }
    }

    #[inline]
    pub(super) fn any_hostile_in_cell_box(
        &self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        hostile_mask: u64,
    ) -> bool {
        if self.width_tiles == 0 || self.height_tiles == 0 {
            return false;
        }
        let max_tx = self.width_tiles - 1;
        let max_ty = self.height_tiles - 1;
        let tx0 = (x0.max(0) as usize >> Self::TILE_SHIFT).min(max_tx);
        let ty0 = (y0.max(0) as usize >> Self::TILE_SHIFT).min(max_ty);
        let tx1 = (x1.max(0) as usize >> Self::TILE_SHIFT).min(max_tx);
        let ty1 = (y1.max(0) as usize >> Self::TILE_SHIFT).min(max_ty);
        for ty in ty0..=ty1 {
            let row = ty * self.width_tiles;
            for tx in tx0..=tx1 {
                if self.tiles[row + tx] & hostile_mask != 0 {
                    return true;
                }
            }
        }
        false
    }
}

/// Deterministic expanding-ring spatial-grid scan for high-density `Mission::Hunt`
/// (`global_list_scan`). When a per-pass [`SpatialEnemyTileGrid`] is available,
/// walks expanding 8x8 coarse tile rings directly over CSR hostile buckets
/// (skipping friendly/empty 64-cell tiles in a single integer AND); otherwise
/// falls back to the `OccupancyGrid::dense_filled()` cell bitset walk.
pub(super) fn local_spatial_hunt_scan(
    ctx: &super::ScanContext<'_>,
    state: &mut super::ScanState,
    walk: super::WalkArgs,
    zone: Option<u32>,
) -> Option<(u64, f64)> {
    let cx = i32::from((ctx.scan_coord[0] / 256) as i16);
    let cy = i32::from((ctx.scan_coord[1] / 256) as i16);
    if let Some(tile_grid) = ctx.fire_world.and_then(|world| world.spatial_tiles)
        && tile_grid.width_tiles() > 0
        && tile_grid.height_tiles() > 0
    {
        let hostile_mask = tile_grid.hostile_mask(|o| ctx.is_ally_owner(state, o));
        let max_tile_ring = ((SPATIAL_HUNT_MAX_RING + 7) >> SpatialEnemyTileGrid::TILE_SHIFT) as i32;
        let ctx_tx = (cx.max(0) >> SpatialEnemyTileGrid::TILE_SHIFT)
            .min(tile_grid.width_tiles() as i32 - 1);
        let ctx_ty = (cy.max(0) >> SpatialEnemyTileGrid::TILE_SHIFT)
            .min(tile_grid.height_tiles() as i32 - 1);
        let mut best: Option<(u64, f64)> = None;
        let mut valid_evaluated: u32 = 0;
        let mut first_hit_ring: Option<i32> = None;

        let visit_tile = |tx: i32,
                          ty: i32,
                          state: &mut super::ScanState,
                          best: &mut Option<(u64, f64)>,
                          valid_evaluated: &mut u32| {
            if tx < 0
                || ty < 0
                || (tx as usize) >= tile_grid.width_tiles()
                || (ty as usize) >= tile_grid.height_tiles()
            {
                return;
            }
            let (utx, uty) = (tx as usize, ty as usize);
            if tile_grid.tile_mask_at_tile(utx, uty) & hostile_mask == 0 {
                return;
            }
            for &(owner, candidate_id) in tile_grid.tile_bucket(utx, uty) {
                if candidate_id == ctx.attacker.stable_id || ctx.is_ally_owner(state, owner) {
                    continue;
                }
                if !ctx.house_gates_admit_owner(state, owner) {
                    continue;
                }
                if let Some(world) = ctx.fire_world
                    && world.display_layer_of(candidate_id)
                        != Some(crate::sim::world::display_layers::DisplayLayer::GROUND)
                {
                    continue;
                }
                let Some(candidate) = ctx.entities.get(candidate_id) else {
                    continue;
                };
                if let Some(score) = super::evaluate_candidate(ctx, state, walk, candidate) {
                    *valid_evaluated = valid_evaluated.saturating_add(1);
                    let best_score = best.map_or(super::initial_best_score(), |(_, s)| s);
                    if super::keeps_score(crate::sim::combat::ThreatOrder::Greatest, score, best_score) {
                        *best = Some((candidate_id, score));
                    }
                }
            }
        };

        let merge_airborne_non_aircraft = |state: &mut super::ScanState,
                                           best: &mut Option<(u64, f64)>| {
            // `global_list_scan` already scored `EntityCategory::Aircraft`, but
            // airborne jumpjet Infantry/Units sit in `DisplayLayer::AIR` and were
            // skipped by the ground tile filter above. Merge them here whenever
            // the walk admits air targets (`walk.flags & 4 != 0`).
            if walk.flags & 4 == 0 {
                return;
            }
            for candidate_id in ctx.entities.airborne_ids() {
                if candidate_id == ctx.attacker.stable_id {
                    continue;
                }
                let Some(candidate) = ctx.entities.get(candidate_id) else {
                    continue;
                };
                if candidate.category() == crate::map::entities::EntityCategory::Aircraft {
                    continue;
                }
                let owner = candidate.owner();
                if ctx.is_ally_owner(state, owner) || !ctx.house_gates_admit_owner(state, owner) {
                    continue;
                }
                if let Some(score) = super::evaluate_candidate(ctx, state, walk, candidate) {
                    let best_score = best.map_or(super::initial_best_score(), |(_, s)| s);
                    if super::keeps_score(crate::sim::combat::ThreatOrder::Greatest, score, best_score)
                    {
                        *best = Some((candidate_id, score));
                    }
                }
            }
        };

        for tr in 0..=max_tile_ring {
            if tr == 0 {
                visit_tile(ctx_tx, ctx_ty, state, &mut best, &mut valid_evaluated);
            } else {
                for tx in (ctx_tx - tr)..=(ctx_tx + tr) {
                    visit_tile(tx, ctx_ty - tr, state, &mut best, &mut valid_evaluated);
                    visit_tile(tx, ctx_ty + tr, state, &mut best, &mut valid_evaluated);
                }
                for ty in (ctx_ty - tr + 1)..(ctx_ty + tr) {
                    visit_tile(ctx_tx - tr, ty, state, &mut best, &mut valid_evaluated);
                    visit_tile(ctx_tx + tr, ty, state, &mut best, &mut valid_evaluated);
                }
            }
            if best.is_some() {
                let hit = *first_hit_ring.get_or_insert(tr);
                // Always finish at least tile-ring 1 when the first hit is in the attacker's own
                // 8x8 tile so an enemy 1 cell across a tile border is never skipped.
                if (tr >= 1 && valid_evaluated >= SPATIAL_HUNT_MAX_VALID) || tr > hit {
                    merge_airborne_non_aircraft(state, &mut best);
                    return best;
                }
            }
        }
        merge_airborne_non_aircraft(state, &mut best);
        return best;
    }

    let (side, shift, filled) = ctx.cells.dense_filled()?;
    let size_diamond = ctx.fire_world.and_then(|world| world.size_diamond());
    let mut best: Option<(u64, f64)> = None;
    let mut valid_evaluated: u32 = 0;
    let mut first_hit_ring: Option<i32> = None;
    let visit_slot = |rx: u16,
                      ry: u16,
                      slot: usize,
                      state: &mut super::ScanState,
                      best: &mut Option<(u64, f64)>,
                      valid_evaluated: &mut u32| {
        if let Some((width, height)) = size_diamond
            && !crate::map::playfield::size_diamond_contains(width, height, (rx as i16, ry as i16))
        {
            return;
        }
        let Some(occ) = ctx.cells.get_dense_slot(slot) else {
            return;
        };
        let Some((slot_hint, candidate_id)) =
            super::scan_occupied_cell_for_target(ctx, state, rx, ry, (rx, ry), occ, zone)
        else {
            return;
        };
        if let Some(world) = ctx.fire_world
            && world.display_layer_of(candidate_id)
                != Some(crate::sim::world::display_layers::DisplayLayer::GROUND)
        {
            return;
        }
        let Some((_, candidate)) = ctx.entities.get_with_slot_hint(slot_hint, candidate_id) else {
            return;
        };
        if !ctx.house_gates_admit(state, candidate) {
            return;
        }
        if let Some(score) = super::evaluate_candidate(ctx, state, walk, candidate) {
            *valid_evaluated = valid_evaluated.saturating_add(1);
            let best_score = best.map_or(super::initial_best_score(), |(_, s)| s);
            if super::keeps_score(crate::sim::combat::ThreatOrder::Greatest, score, best_score) {
                *best = Some((candidate_id, score));
            }
        }
    };
    for ring in 0..=SPATIAL_HUNT_MAX_RING {
        for (x, y) in crate::map::cell_index::square_ring_cells((cx, cy), ring) {
            if x >= 0 && y >= 0 && ((x as usize) | (y as usize)) < side {
                let sn = ((x as usize) << shift) | (y as usize);
                if filled[sn >> 6] & (1u64 << (sn & 63)) != 0 {
                    visit_slot(x as u16, y as u16, sn, state, &mut best, &mut valid_evaluated);
                }
            }
        }
        if best.is_some() {
            let hit = *first_hit_ring.get_or_insert(ring);
            if valid_evaluated >= SPATIAL_HUNT_MAX_VALID || ring > hit {
                return best;
            }
        }
    }
    best
}
