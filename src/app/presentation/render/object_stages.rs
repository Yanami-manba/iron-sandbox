//! Overlap-ordered stages for one retained Display layer replay.
//!
//! VERA scheduling only; no native counterpart. gamemd blits each Display
//! parent in order into one software surface, where switching blitters is
//! free. Here an ordinary GPU draw, a packed composite, a destination edit, a
//! combat light and a surface-line range each need their own render passes,
//! so replaying them strictly in parent order closes and reopens passes
//! around every Anim body, shadow, light and Spark.
//!
//! Draws whose pixel footprints are disjoint commute exactly: each pipeline
//! reads and writes colour and Z only inside its footprint (the packed read
//! halo, a light's copied scratch and a line range's gate and source reads
//! included). So every draw goes to the earliest stage after every earlier
//! draw it overlaps. Same-kind draws that already compose in sequence inside
//! one transaction (ordinary draws in one render pass, read-only edits in one
//! interval, read-write edits in one interval, combat lights in one replayed
//! pass) may share a stage even when they overlap; their order inside
//! the stage stays parent order. Where the adapter has the live depth interval,
//! destination edits and opaque Z-tested bodies compose too, so a row of
//! buildings with shadows falling on each other costs one interval instead of
//! a stage per link (`TerrainDrawRenderer::draw_interval_tail`).
//! Stages replay in index order.
//! Footprints are tested on a tile grid: a false overlap only costs a stage.

const TILE: u32 = 8;

/// Which transaction family replays a stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StageKind {
    /// One ordinary render pass; draws compose in submission order.
    Ordinary,
    /// An ordinary draw that a [`Self::DepthTested`] interval can also hold:
    /// an opaque Z-tested SHP body. Alone it replays as [`Self::Ordinary`].
    OpaqueBody,
    /// One packed wave: pairwise disjoint, of any selectors and Z policies.
    Packed,
    /// A packed composite with displaced reads, replayed alone.
    PackedAlone,
    /// Non-warping, non-Z-writing translucent SHP draws; overlapping ones
    /// compose in parent order inside shared windowed replay waves.
    TranslucentShp,
    /// One read-only interval; overlapping edits keep their order inside it.
    EditReadOnly,
    /// One read-write interval; overlapping edits keep their order inside it
    /// (waves, replays or the live depth test, `TerrainDrawRenderer::draw_span`).
    EditReadWrite,
    /// One interval against the live depth test: destination edits of either
    /// Z policy and opaque bodies, in parent order. Edits of one policy alone
    /// keep their own scheduling (`TerrainDrawRenderer::draw_span_tail`).
    /// Never planned on WebGL2, which has no such interval.
    DepthTested,
    /// Combat lights; overlapping ones edit in order within each pass.
    Light,
    /// Surface-line ranges sharing each snapshot/blend pair, pairwise disjoint.
    Lines,
}

impl StageKind {
    const COUNT: usize = 10;

    const fn index(self) -> usize {
        match self {
            Self::Ordinary => 0,
            Self::OpaqueBody => 1,
            Self::Packed => 2,
            Self::PackedAlone => 3,
            Self::TranslucentShp => 4,
            Self::EditReadOnly => 5,
            Self::EditReadWrite => 6,
            Self::DepthTested => 7,
            Self::Light => 8,
            Self::Lines => 9,
        }
    }

    /// Whether `next` may share a stage with an earlier draw it overlaps.
    fn composes_in_order(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Ordinary | Self::OpaqueBody,
                Self::Ordinary | Self::OpaqueBody
            ) | (
                Self::OpaqueBody | Self::DepthTested,
                Self::OpaqueBody | Self::DepthTested
            ) | (Self::TranslucentShp, Self::TranslucentShp)
                | (Self::EditReadOnly, Self::EditReadOnly)
                | (Self::EditReadWrite, Self::EditReadWrite)
                | (Self::Light, Self::Light)
        )
    }

    fn joins(self, next: Self) -> bool {
        (self == next && self != Self::PackedAlone) || self.composes_in_order(next)
    }

    /// Bitmask of existing stage kinds that `self` (as `next`) can join.
    const fn joinable_existing_mask(self) -> u16 {
        match self {
            Self::Ordinary => (1 << 0) | (1 << 1),
            Self::OpaqueBody => (1 << 0) | (1 << 1) | (1 << 7),
            Self::Packed => 1 << 2,
            Self::PackedAlone => 0,
            Self::TranslucentShp => 1 << 4,
            Self::EditReadOnly => 1 << 5,
            Self::EditReadWrite => 1 << 6,
            Self::DepthTested => (1 << 1) | (1 << 7),
            Self::Light => 1 << 8,
            Self::Lines => 1 << 9,
        }
    }

    /// The kind of a stage of this kind once a `next` draw has joined it: an
    /// opaque body takes on what it shares a stage with.
    fn joined(self, next: Self) -> Self {
        if self == Self::OpaqueBody { next } else { self }
    }
}

/// Stages of one replay segment. A barrier command ends a segment: the caller
/// replays [`Self::take`] and starts again from an empty plan.
pub(super) struct ObjectStages<T> {
    columns: u32,
    rows: u32,
    /// Per tile: one past the highest stage touching it; 0 when untouched.
    grid: Vec<u32>,
    touched: Vec<usize>,
    stages: Vec<(StageKind, Vec<T>)>,
    /// Highest stage index currently holding each `StageKind` (`usize::MAX` if none),
    /// enabling O(1) rejection when no joinable stage exists at or after `first`.
    max_stage_by_kind: [usize; StageKind::COUNT],
    /// When enabled (`MassBattleFastRender`), skip 8x8 tile-grid tracking while
    /// all planned items are `StageKind::Ordinary`, falling back seamlessly if
    /// a non-ordinary stage (e.g. a warping unit) arrives mid-layer.
    fast_ordinary_only: bool,
    /// Whether stage 0 currently holds untracked `StageKind::Ordinary` items.
    untracked_ordinary_stage: bool,
}

impl<T> ObjectStages<T> {
    #[cfg(test)]
    pub(super) fn new(size: [u32; 2]) -> Self {
        Self::with_grid(size, Vec::new())
    }

    /// Reuse a caller-owned zeroed tile-grid buffer (sizing on mismatch) so
    /// Display passes avoid allocating and zeroing ~130 KiB per layer.
    pub(super) fn with_grid(size: [u32; 2], mut grid: Vec<u32>) -> Self {
        let columns = size[0].div_ceil(TILE).max(1);
        let rows = size[1].div_ceil(TILE).max(1);
        let needed = (columns * rows) as usize;
        if grid.len() != needed {
            grid.clear();
            grid.resize(needed, 0);
        }
        Self {
            columns,
            rows,
            grid,
            touched: Vec::new(),
            stages: Vec::new(),
            max_stage_by_kind: [usize::MAX; StageKind::COUNT],
            fast_ordinary_only: false,
            untracked_ordinary_stage: false,
        }
    }

    /// Enable the O(1) untracked-ordinary fast path for `MassBattleFastRender`.
    pub(super) fn set_fast_ordinary_only(&mut self, enabled: bool) {
        self.fast_ordinary_only = enabled;
    }

    /// Clear any touched tiles and hand the zeroed grid buffer back to the caller.
    pub(super) fn into_grid(mut self) -> Vec<u32> {
        for cell in self.touched.drain(..) {
            self.grid[cell] = 0;
        }
        self.grid
    }

    /// Place one draw whose colour/Z reads and writes stay inside `rect`
    /// (`[x, y, width, height]` in attachment pixels, non-empty).
    pub(super) fn push(&mut self, kind: StageKind, rect: [u32; 4], item: T) {
        if self.fast_ordinary_only
            && kind == StageKind::Ordinary
            && (self.stages.is_empty()
                || (self.stages.len() == 1 && self.untracked_ordinary_stage))
        {
            if self.stages.is_empty() {
                self.stages.push((StageKind::Ordinary, Vec::new()));
                self.max_stage_by_kind[StageKind::Ordinary.index()] = 0;
            }
            self.untracked_ordinary_stage = true;
            self.stages[0].1.push(item);
            return;
        }
        let [x0, y0, x1, y1] = self.tiles(rect);
        let mut first = 0;
        for ty in y0..=y1 {
            let row_base = (ty * self.columns) as usize;
            for tx in x0..=x1 {
                let above = self.grid[row_base + tx as usize] as usize;
                if above != 0 {
                    let stage = above - 1;
                    let after = if self.stages[stage].0.composes_in_order(kind) {
                        stage
                    } else {
                        stage + 1
                    };
                    if after > first {
                        first = after;
                    }
                }
            }
        }
        if self.untracked_ordinary_stage && kind != StageKind::Ordinary && first == 0 {
            first = 1;
        }
        // O(1) check: if no joinable stage kind has any stage >= `first`, skip
        // scanning `self.stages[first..]`.
        let mut can_join_existing = false;
        let mut mask = kind.joinable_existing_mask();
        while mask != 0 {
            let k = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let max_s = self.max_stage_by_kind[k];
            if max_s != usize::MAX && max_s >= first {
                can_join_existing = true;
                break;
            }
        }
        let stage = if can_join_existing {
            match (first..self.stages.len()).find(|&s| self.stages[s].0.joins(kind)) {
                Some(stage) => stage,
                None => {
                    self.stages.push((kind, Vec::new()));
                    self.stages.len() - 1
                }
            }
        } else {
            self.stages.push((kind, Vec::new()));
            self.stages.len() - 1
        };
        let new_kind = self.stages[stage].0.joined(kind);
        self.stages[stage].0 = new_kind;
        let k_idx = new_kind.index();
        if self.max_stage_by_kind[k_idx] == usize::MAX || stage > self.max_stage_by_kind[k_idx] {
            self.max_stage_by_kind[k_idx] = stage;
        }
        self.stages[stage].1.push(item);
        let mark = stage as u32 + 1;
        for ty in y0..=y1 {
            let row_base = (ty * self.columns) as usize;
            for tx in x0..=x1 {
                let cell = row_base + tx as usize;
                let prev = self.grid[cell];
                if prev == 0 {
                    self.touched.push(cell);
                }
                if mark > prev {
                    self.grid[cell] = mark;
                }
            }
        }
    }

    /// The planned stages in replay order; the plan is empty afterwards.
    pub(super) fn take(&mut self) -> Vec<(StageKind, Vec<T>)> {
        for cell in self.touched.drain(..) {
            self.grid[cell] = 0;
        }
        self.max_stage_by_kind = [usize::MAX; StageKind::COUNT];
        self.untracked_ordinary_stage = false;
        std::mem::take(&mut self.stages)
    }

    fn tiles(&self, [x, y, width, height]: [u32; 4]) -> [u32; 4] {
        #[cfg(test)]
        if SERIAL.get() {
            return [0, 0, self.columns - 1, self.rows - 1];
        }
        let last = |start: u32, extent: u32| start.saturating_add(extent.max(1) - 1);
        [
            (x / TILE).min(self.columns - 1),
            (y / TILE).min(self.rows - 1),
            (last(x, width) / TILE).min(self.columns - 1),
            (last(y, height) / TILE).min(self.rows - 1),
        ]
    }
}

#[cfg(test)]
thread_local! {
    /// Test hook: every footprint covers the whole surface, so the replay
    /// keeps strict parent order. The reference for pixel-equality tests.
    pub(super) static SERIAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, tests_app_presentation_render))]
mod tests {
    use super::*;

    fn stage_items(plan: &mut ObjectStages<u32>) -> Vec<(StageKind, Vec<u32>)> {
        plan.take()
    }

    #[test]
    fn disjoint_anims_share_stages_and_overlaps_keep_parent_order() {
        let packed = StageKind::Packed;
        let mut plan = ObjectStages::new([256, 64]);
        // Building, its translucent Anim on top, its shadow; then a second
        // building group far to the right; then a sprite clear of both groups
        // and one over the first Anim.
        plan.push(StageKind::Ordinary, [0, 0, 40, 40], 0);
        plan.push(packed, [10, 10, 20, 20], 1);
        plan.push(StageKind::EditReadOnly, [12, 12, 20, 20], 2);
        plan.push(StageKind::Ordinary, [128, 0, 40, 40], 3);
        plan.push(packed, [138, 10, 20, 20], 4);
        plan.push(StageKind::EditReadOnly, [140, 12, 20, 20], 5);
        plan.push(StageKind::Ordinary, [64, 40, 16, 16], 6);
        plan.push(StageKind::Ordinary, [15, 15, 4, 4], 7);
        assert_eq!(
            stage_items(&mut plan),
            [
                (StageKind::Ordinary, vec![0, 3, 6]),
                (packed, vec![1, 4]),
                (StageKind::EditReadOnly, vec![2, 5]),
                (StageKind::Ordinary, vec![7]),
            ]
        );
    }

    #[test]
    fn exclusive_waves_never_take_an_overlapping_member() {
        let mut plan = ObjectStages::new([64, 64]);
        let packed = StageKind::Packed;
        plan.push(packed, [0, 0, 20, 20], 0);
        plan.push(packed, [10, 10, 20, 20], 1);
        plan.push(StageKind::PackedAlone, [48, 48, 4, 4], 4);
        plan.push(StageKind::PackedAlone, [56, 56, 4, 4], 5);
        assert_eq!(
            stage_items(&mut plan),
            [
                (packed, vec![0]),
                (packed, vec![1]),
                (StageKind::PackedAlone, vec![4]),
                (StageKind::PackedAlone, vec![5]),
            ]
        );
        // The grid is cleared with the plan.
        plan.push(StageKind::Ordinary, [0, 0, 64, 64], 6);
        assert_eq!(stage_items(&mut plan), [(StageKind::Ordinary, vec![6])]);
    }

    /// Overlapping trees share a read-write interval, in order, until an
    /// ordinary draw they overlap comes between.
    #[test]
    fn overlapping_read_write_edits_share_a_stage_until_another_draw_meets_them() {
        let edit = StageKind::EditReadWrite;
        let mut plan = ObjectStages::new([64, 64]);
        plan.push(edit, [0, 0, 8, 8], 0);
        plan.push(edit, [4, 4, 8, 8], 1);
        plan.push(StageKind::Ordinary, [6, 6, 8, 8], 2);
        plan.push(edit, [10, 10, 8, 8], 3);
        plan.push(edit, [40, 40, 8, 8], 4);
        assert_eq!(
            stage_items(&mut plan),
            [
                (edit, vec![0, 1, 4]),
                (StageKind::Ordinary, vec![2]),
                (edit, vec![3]),
            ]
        );
    }

    /// Overlapping shadows and opaque bodies share one interval until a draw
    /// that needs an ordinary pass meets them. Bodies alone stay ordinary.
    #[test]
    fn opaque_bodies_and_depth_tested_edits_share_a_stage_until_an_ordinary_draw_meets_them() {
        let (body, edit) = (StageKind::OpaqueBody, StageKind::DepthTested);
        let mut plan = ObjectStages::new([64, 64]);
        plan.push(body, [0, 0, 8, 8], 0);
        plan.push(edit, [4, 4, 8, 8], 1);
        plan.push(body, [6, 6, 8, 8], 2);
        plan.push(edit, [10, 10, 8, 8], 3);
        plan.push(StageKind::Ordinary, [12, 12, 8, 8], 4);
        plan.push(body, [16, 16, 8, 8], 5);
        plan.push(edit, [18, 18, 8, 8], 6);
        assert_eq!(
            stage_items(&mut plan),
            [
                (edit, vec![0, 1, 2, 3]),
                (StageKind::Ordinary, vec![4, 5]),
                (edit, vec![6]),
            ]
        );
        plan.push(body, [0, 0, 8, 8], 7);
        plan.push(StageKind::Ordinary, [4, 4, 8, 8], 8);
        plan.push(body, [40, 40, 8, 8], 9);
        assert_eq!(
            stage_items(&mut plan),
            [(StageKind::Ordinary, vec![7, 8, 9])]
        );
    }

    #[test]
    fn overlapping_lights_share_a_stage_until_another_draw_meets_them() {
        let light = StageKind::Light;
        let mut plan = ObjectStages::new([64, 64]);
        plan.push(light, [0, 0, 20, 20], 0);
        plan.push(light, [10, 10, 20, 20], 1);
        plan.push(StageKind::Ordinary, [12, 12, 4, 4], 2);
        plan.push(light, [14, 14, 4, 4], 3);
        assert_eq!(
            stage_items(&mut plan),
            [
                (light, vec![0, 1]),
                (StageKind::Ordinary, vec![2]),
                (light, vec![3]),
            ]
        );
    }

    #[test]
    fn overlapping_translucent_shps_share_a_stage_until_another_draw_meets_them() {
        let smoke = StageKind::TranslucentShp;
        let mut plan = ObjectStages::new([64, 64]);
        plan.push(smoke, [0, 0, 20, 20], 0);
        plan.push(smoke, [8, 8, 20, 20], 1);
        plan.push(StageKind::Ordinary, [10, 10, 4, 4], 2);
        plan.push(smoke, [12, 12, 16, 16], 3);
        plan.push(smoke, [40, 40, 16, 16], 4);
        plan.push(StageKind::Packed, [14, 14, 16, 16], 5);
        plan.push(smoke, [16, 16, 16, 16], 6);
        assert_eq!(
            stage_items(&mut plan),
            [
                (smoke, vec![0, 1, 4]),
                (StageKind::Ordinary, vec![2]),
                (smoke, vec![3]),
                (StageKind::Packed, vec![5]),
                (smoke, vec![6]),
            ]
        );
    }

    #[test]
    fn fast_ordinary_only_skips_tile_grid_until_non_ordinary_arrives() {
        let mut plan = ObjectStages::new([64, 64]);
        plan.set_fast_ordinary_only(true);
        plan.push(StageKind::Ordinary, [0, 0, 16, 16], 0);
        plan.push(StageKind::Ordinary, [4, 4, 16, 16], 1);
        assert!(
            plan.touched.is_empty(),
            "pure ordinary fast path must not touch the 8x8 tile grid"
        );
        // A rare warp arrives: must land after stage 0, and any subsequent
        // ordinary item overlapping it must land after the warp while a
        // disjoint ordinary item still joins stage 0.
        plan.push(StageKind::PackedAlone, [8, 8, 16, 16], 2);
        plan.push(StageKind::Ordinary, [10, 10, 8, 8], 3);
        plan.push(StageKind::Ordinary, [48, 48, 8, 8], 4);
        assert_eq!(
            stage_items(&mut plan),
            [
                (StageKind::Ordinary, vec![0, 1, 4]),
                (StageKind::PackedAlone, vec![2]),
                (StageKind::Ordinary, vec![3]),
            ]
        );
    }

    /// Synthetic 3,500-entity massive battle benchmark measuring `ObjectStages`
    /// stage splits, estimated render passes, and CPU planning time.
    #[test]
    fn mass_battle_3500_entity_object_stages_benchmark() {
        use std::time::Instant;

        let size = [1600u32, 900u32];
        let mut seed = 0xDEAD_BEEFu32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };

        // Generate 3,500 Y-sorted overlapping battle entities across 6 dense fronts:
        // ~35% Ordinary (voxel tanks / status), ~25% OpaqueBody (SHP infantry/buildings),
        // ~18% DepthTested (Z-tested shadows/terrain), ~17% TranslucentShp (smoke/explosions),
        // ~3% Packed (no-Z anim shadows / cloaked units), ~2% Light (combat lights).
        let mut draws: Vec<(u32, StageKind, [u32; 4])> = Vec::with_capacity(3500);
        for _ in 0..3500 {
            let front = next() % 6;
            let cx = 240 + (front % 3) * 520;
            let cy = 220 + (front / 3) * 420;
            let x = (cx + (next() % 340)).saturating_sub(170).min(size[0] - 64);
            let y = (cy + (next() % 260)).saturating_sub(130).min(size[1] - 64);
            let r = next() % 100;
            let (kind, w, h) = if r < 35 {
                (StageKind::Ordinary, 40 + next() % 24, 36 + next() % 24)
            } else if r < 60 {
                (StageKind::OpaqueBody, 28 + next() % 36, 32 + next() % 36)
            } else if r < 78 {
                (StageKind::DepthTested, 36 + next() % 28, 24 + next() % 20)
            } else if r < 95 {
                (StageKind::TranslucentShp, 32 + next() % 48, 32 + next() % 48)
            } else if r < 98 {
                (StageKind::Packed, 36 + next() % 28, 36 + next() % 28)
            } else {
                (StageKind::Light, 96, 64)
            };
            draws.push((y, kind, [x, y, w, h]));
        }
        // Native Ground Layer 2 is sorted back-to-front by Y.
        draws.sort_by_key(|d| d.0);

        let iters = 10;
        let t0 = Instant::now();
        let mut last_stages = Vec::new();
        let mut grid = Vec::new();
        for _ in 0..iters {
            let mut plan = ObjectStages::with_grid(size, grid);
            for (idx, &(_, kind, rect)) in draws.iter().enumerate() {
                plan.push(kind, rect, idx as u32);
            }
            last_stages = plan.take();
            grid = plan.into_grid();
        }
        let cpu_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let mut ordinary = 0usize;
        let mut depth_tested = 0usize;
        let mut translucent = 0usize;
        let mut packed = 0usize;
        let mut light = 0usize;
        let mut est_passes = 0usize;
        let mut tail_pending = false;
        for (kind, items) in &last_stages {
            let folds = matches!(kind, StageKind::Ordinary | StageKind::OpaqueBody);
            if !folds && tail_pending {
                est_passes += 1;
            }
            match kind {
                StageKind::Ordinary | StageKind::OpaqueBody => {
                    ordinary += 1;
                    est_passes += 1;
                    tail_pending = false;
                }
                StageKind::DepthTested => {
                    depth_tested += 1;
                    // 1 depth pass + 1 shadow words snapshot + 1 tail resolve
                    est_passes += 2;
                    tail_pending = true;
                }
                StageKind::TranslucentShp => {
                    translucent += 1;
                    // Minimum 1 wave (snapshot + tail); real multi-atlas/zoomed splits multiply this
                    est_passes += 1;
                    tail_pending = true;
                }
                StageKind::Packed | StageKind::PackedAlone => {
                    packed += 1;
                    let waves = items.len().clamp(1, 4);
                    est_passes += waves * 2 - 1;
                    tail_pending = true;
                }
                StageKind::Light => {
                    light += 1;
                    est_passes += 1;
                    tail_pending = false;
                }
                _ => {
                    est_passes += 2;
                    tail_pending = false;
                }
            }
        }
        if tail_pending {
            est_passes += 1;
        }
        eprintln!(
            "[OBJECT-STAGES-BENCH 3500 entities] stages={} (ord={}, depth={}, trans={}, packed={}, light={}) | min_est_passes={} | cpu_plan={cpu_ms:.3}ms",
            last_stages.len(),
            ordinary,
            depth_tested,
            translucent,
            packed,
            light,
            est_passes
        );
    }
}
