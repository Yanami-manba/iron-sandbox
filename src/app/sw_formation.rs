// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Shift + Left-Drag Superweapon Formation Launcher geometry and transient
//! drag state.
//!
//! Normal single left-click superweapon firing stays 100% untouched; this
//! module is engaged only when the player holds `Shift` while dragging the
//! left mouse button on the tactical battlefield with a superweapon armed.

use std::cell::RefCell;

/// Default cell spacing when `sw_formation_spacing` is unset (`0`).
pub const DEFAULT_FORMATION_SPACING: u16 = 6;

/// Formation launch pattern selected by `CheatFlags::sw_formation_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum SwFormationMode {
    /// `0=自由画笔`: fires continuously along the cursor trail whenever the
    /// cursor moves at least `spacing` cells from the previous shot.
    #[default]
    FreehandBrush = 0,
    /// `1=直线轰炸`: on mouse release, evenly places shots along the drag
    /// segment `start -> end` at interval `spacing`.
    LineStrike = 1,
    /// `2=矩形覆盖`: on mouse release, fills the `start -> end` rectangle grid
    /// at step `spacing`.
    RectCarpet = 2,
    /// `3=圆形阵型`: on mouse release, places a center shot at `start` plus
    /// symmetric concentric rings out to radius `|end - start|` spaced by
    /// `spacing`.
    CircularRing = 3,
}

impl SwFormationMode {
    /// Convert raw `CheatFlags::sw_formation_mode` (`0..=3`) into a typed mode.
    #[inline]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::LineStrike,
            2 => Self::RectCarpet,
            3 => Self::CircularRing,
            _ => Self::FreehandBrush,
        }
    }
}

/// Normalize cell spacing (`4 / 6 / 8 / 12`, `0` -> default `6`, minimum `1`).
#[inline]
pub const fn normalize_spacing(spacing: u8) -> u16 {
    if spacing == 0 {
        DEFAULT_FORMATION_SPACING
    } else {
        spacing as u16
    }
}

/// Euclidean distance between two map cells.
#[inline]
pub fn cell_distance(a: (u16, u16), b: (u16, u16)) -> f64 {
    let dx = f64::from(b.0) - f64::from(a.0);
    let dy = f64::from(b.1) - f64::from(a.1);
    dx.hypot(dy)
}

/// Mode 0 (`自由画笔`): whether `cursor` is far enough from `last_fired` to
/// trigger the next shot at interval `spacing`.
#[inline]
pub fn freehand_should_fire(
    last_fired: Option<(u16, u16)>,
    cursor: (u16, u16),
    spacing: u16,
) -> bool {
    let Some(prev) = last_fired else {
        return true;
    };
    let min_dist = f64::from(spacing.max(1));
    cell_distance(prev, cursor) + 1e-6 >= min_dist
}

/// Mode 1 (`直线轰炸`): generate evenly spaced target cells along `start -> end`
/// at interval `spacing`, deduplicated and capped at `max_shots`.
pub fn generate_line_cells(
    start: (u16, u16),
    end: (u16, u16),
    spacing: u16,
    max_shots: usize,
) -> Vec<(u16, u16)> {
    if max_shots == 0 {
        return Vec::new();
    }
    let step = f64::from(spacing.max(1));
    let dx = f64::from(end.0) - f64::from(start.0);
    let dy = f64::from(end.1) - f64::from(start.1);
    let dist = dx.hypot(dy);
    if dist < 1e-6 || max_shots == 1 {
        return vec![start];
    }

    let intervals = (dist / step).floor() as usize;
    if intervals == 0 {
        return vec![start];
    }

    let mut cells = Vec::with_capacity((intervals + 1).min(max_shots));
    for i in 0..=intervals {
        if cells.len() >= max_shots {
            break;
        }
        let t = (i as f64) / (intervals as f64);
        let x = (f64::from(start.0) + dx * t).round().clamp(0.0, f64::from(u16::MAX)) as u16;
        let y = (f64::from(start.1) + dy * t).round().clamp(0.0, f64::from(u16::MAX)) as u16;
        let cell = (x, y);
        if cells.last().copied() != Some(cell) {
            cells.push(cell);
        }
    }
    cells
}

/// Mode 2 (`矩形覆盖`): fill the `start -> end` rectangle grid at step `spacing`,
/// traversing from `start`'s corner toward `end`'s corner, capped at `max_shots`.
pub fn generate_rect_cells(
    start: (u16, u16),
    end: (u16, u16),
    spacing: u16,
    max_shots: usize,
) -> Vec<(u16, u16)> {
    if max_shots == 0 {
        return Vec::new();
    }
    let step = i32::from(spacing.max(1));
    let xs = axis_steps(start.0, end.0, step);
    let ys = axis_steps(start.1, end.1, step);

    let mut cells = Vec::with_capacity(xs.len().saturating_mul(ys.len()).min(max_shots));
    for &y in &ys {
        for &x in &xs {
            if cells.len() >= max_shots {
                return cells;
            }
            cells.push((x, y));
        }
    }
    cells
}

fn axis_steps(from: u16, to: u16, step: i32) -> Vec<u16> {
    let start = i32::from(from);
    let end = i32::from(to);
    let dir = if end >= start { 1 } else { -1 };
    let mut out = Vec::new();
    let mut cur = start;
    loop {
        out.push(cur as u16);
        let next = cur + dir * step;
        if (dir > 0 && next > end) || (dir < 0 && next < end) {
            break;
        }
        cur = next;
    }
    out
}

/// Mode 3 (`圆形阵型`): place `center` plus symmetric concentric rings out to
/// `radius = |edge - center|` spaced by `spacing`, deduplicated and capped at
/// `max_shots`.
pub fn generate_circle_cells(
    center: (u16, u16),
    edge: (u16, u16),
    spacing: u16,
    max_shots: usize,
) -> Vec<(u16, u16)> {
    if max_shots == 0 {
        return Vec::new();
    }
    let mut cells = Vec::with_capacity(max_shots.min(64));
    cells.push(center);
    if max_shots == 1 {
        return cells;
    }

    let step = f64::from(spacing.max(1));
    let dx = f64::from(edge.0) - f64::from(center.0);
    let dy = f64::from(edge.1) - f64::from(center.1);
    let radius = dx.hypot(dy);
    if radius + 1e-6 < step {
        return cells;
    }

    let base_angle = dy.atan2(dx);
    let max_rings = (radius / step + 1e-6).floor() as usize;
    for ring in 1..=max_rings {
        if cells.len() >= max_shots {
            break;
        }
        let r = (ring as f64) * step;
        let ring_points = ((std::f64::consts::TAU * r) / step).round().max(6.0) as usize;
        for k in 0..ring_points {
            if cells.len() >= max_shots {
                break;
            }
            let angle = base_angle + std::f64::consts::TAU * (k as f64) / (ring_points as f64);
            let raw_x = (f64::from(center.0) + r * angle.cos()).round();
            let raw_y = (f64::from(center.1) + r * angle.sin()).round();
            if raw_x < 0.0 || raw_y < 0.0 || raw_x > f64::from(u16::MAX) || raw_y > f64::from(u16::MAX) {
                continue;
            }
            let cell = (raw_x as u16, raw_y as u16);
            if !cells.contains(&cell) {
                cells.push(cell);
            }
        }
    }
    cells
}

/// Generate the release-time salvo cells for formation modes 1..=3.
///
/// Mode 0 (`FreehandBrush`) fires incrementally during press/move and therefore
/// yields an empty release list.
pub fn generate_release_cells(
    mode: SwFormationMode,
    start: (u16, u16),
    end: (u16, u16),
    spacing: u8,
    max_shots: usize,
) -> Vec<(u16, u16)> {
    let step = normalize_spacing(spacing);
    match mode {
        SwFormationMode::FreehandBrush => Vec::new(),
        SwFormationMode::LineStrike => generate_line_cells(start, end, step, max_shots),
        SwFormationMode::RectCarpet => generate_rect_cells(start, end, step, max_shots),
        SwFormationMode::CircularRing => generate_circle_cells(start, end, step, max_shots),
    }
}

/// Retain only cells within the inclusive playfield bounds `[min_x..=max_x]`,
/// `[min_y..=max_y]`.
pub fn filter_cells_in_bounds(
    cells: Vec<(u16, u16)>,
    min_x: u16,
    max_x: u16,
    min_y: u16,
    max_y: u16,
) -> Vec<(u16, u16)> {
    cells
        .into_iter()
        .filter(|&(x, y)| x >= min_x && x <= max_x && y >= min_y && y <= max_y)
        .collect()
}

/// Transient main-thread drag session for an active `Shift + Left-Drag`
/// superweapon formation gesture.
#[derive(Debug, Clone)]
pub struct SwFormationDrag {
    pub section: String,
    pub mode: SwFormationMode,
    pub spacing: u16,
    pub start_cell: (u16, u16),
    pub last_fired_cell: Option<(u16, u16)>,
    pub remaining_shots: usize,
    pub shots_fired: usize,
}

impl SwFormationDrag {
    /// Start a new formation drag session. For `FreehandBrush`, returns the
    /// initial shot cell (`Some(start_cell)`) if at least 1 shot is available.
    pub fn start(
        section: String,
        mode: SwFormationMode,
        spacing: u8,
        start_cell: (u16, u16),
        available_shots: usize,
    ) -> (Self, Option<(u16, u16)>) {
        let mut drag = Self {
            section,
            mode,
            spacing: normalize_spacing(spacing),
            start_cell,
            last_fired_cell: None,
            remaining_shots: available_shots,
            shots_fired: 0,
        };
        let immediate = if drag.mode == SwFormationMode::FreehandBrush && drag.remaining_shots > 0 {
            drag.last_fired_cell = Some(start_cell);
            drag.remaining_shots -= 1;
            drag.shots_fired += 1;
            Some(start_cell)
        } else {
            None
        };
        (drag, immediate)
    }

    /// Update cursor cell during drag. In `FreehandBrush` mode, returns
    /// `Some(cursor_cell)` whenever distance from `last_fired_cell` reaches
    /// `spacing` and shots remain.
    pub fn on_cursor_cell(&mut self, cursor_cell: (u16, u16)) -> Option<(u16, u16)> {
        if self.mode != SwFormationMode::FreehandBrush || self.remaining_shots == 0 {
            return None;
        }
        if freehand_should_fire(self.last_fired_cell, cursor_cell, self.spacing) {
            self.last_fired_cell = Some(cursor_cell);
            self.remaining_shots -= 1;
            self.shots_fired += 1;
            Some(cursor_cell)
        } else {
            None
        }
    }

    /// Finish the drag on mouse release and compute the final salvo target
    /// cells (empty for `FreehandBrush`, which already fired along the trail).
    pub fn finish(self, end_cell: (u16, u16), live_available_shots: usize) -> Vec<(u16, u16)> {
        if self.mode == SwFormationMode::FreehandBrush || live_available_shots == 0 {
            return Vec::new();
        }
        let spacing_u8 = self.spacing.min(u16::from(u8::MAX)) as u8;
        generate_release_cells(
            self.mode,
            self.start_cell,
            end_cell,
            spacing_u8,
            live_available_shots,
        )
    }
}

thread_local! {
    static ACTIVE_FORMATION_DRAG: RefCell<Option<SwFormationDrag>> = const { RefCell::new(None) };
}

/// Begin an active `Shift + Left-Drag` superweapon formation session on the
/// UI thread. Returns an immediate target cell if `FreehandBrush` should fire
/// right away on mouse press.
pub(crate) fn begin_active_drag(
    section: String,
    mode: SwFormationMode,
    spacing: u8,
    start_cell: (u16, u16),
    available_shots: usize,
) -> Option<(u16, u16)> {
    let (drag, immediate) =
        SwFormationDrag::start(section, mode, spacing, start_cell, available_shots);
    ACTIVE_FORMATION_DRAG.with(|slot| {
        *slot.borrow_mut() = Some(drag);
    });
    immediate
}

/// Whether a superweapon formation drag is currently active.
pub(crate) fn is_drag_active() -> bool {
    ACTIVE_FORMATION_DRAG.with(|slot| slot.borrow().is_some())
}

/// The superweapon section name of the active formation drag, if any.
pub(crate) fn active_drag_section() -> Option<String> {
    ACTIVE_FORMATION_DRAG.with(|slot| slot.borrow().as_ref().map(|drag| drag.section.clone()))
}

/// Advance an active `FreehandBrush` drag to `cursor_cell`, returning
/// `Some((section, cell, remaining_shots))` if a shot should fire now.
pub(crate) fn step_active_freehand(
    cursor_cell: (u16, u16),
    live_available_shots: usize,
) -> Option<(String, (u16, u16), usize)> {
    ACTIVE_FORMATION_DRAG.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let drag = borrow.as_mut()?;
        drag.remaining_shots = drag.remaining_shots.min(live_available_shots);
        let cell = drag.on_cursor_cell(cursor_cell)?;
        Some((drag.section.clone(), cell, drag.remaining_shots))
    })
}

/// Complete the active formation drag on left-button release.
pub(crate) fn finish_active_drag() -> Option<SwFormationDrag> {
    ACTIVE_FORMATION_DRAG.with(|slot| slot.borrow_mut().take())
}

/// Cancel any active formation drag (e.g. right-click, Escape, pause, disarm).
pub(crate) fn cancel_active_drag() {
    ACTIVE_FORMATION_DRAG.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

// ============================================================================
// Shift Multi-Point AI Deployment (Click / Line-or-Box Drag) &
// Shift Multi-Point Tactical Beacon Placement
// ============================================================================

/// Default spacing (in cells) between AI MCV drop points during a
/// `Shift + Left-Drag` multi-AI deployment gesture.
pub const DEFAULT_AI_DROP_SPACING: u16 = 8;

/// Maximum AI houses deployed by a single `Shift + Left-Drag` gesture.
pub const MAX_AI_DROP_PER_DRAG: usize = 16;

/// Minimum drag distance (in cells) before a `Shift + Left-Drag` in
/// `DropHelperAi` mode switches from single-point click to multi-point
/// line/box deployment.
pub const AI_DROP_DRAG_THRESHOLD_CELLS: f64 = 5.0;

/// Generate multi-point AI deployment cells for a `Shift + Left-Drag` gesture
/// from `start` to `end`:
/// - Short drag (`dist < AI_DROP_DRAG_THRESHOLD_CELLS`): returns `[end]`.
/// - Narrow/linear drag (`|dx| < spacing || |dy| < spacing`): evenly spaced
///   line from `start -> end` at interval `spacing`.
/// - Wide 2D drag (`|dx| >= spacing && |dy| >= spacing`): rectangle grid from
///   `start -> end` at step `spacing`.
/// Capped at `max_count`.
pub fn generate_ai_drop_cells(
    start: (u16, u16),
    end: (u16, u16),
    spacing: u16,
    max_count: usize,
) -> Vec<(u16, u16)> {
    if max_count == 0 {
        return Vec::new();
    }
    if cell_distance(start, end) + 1e-6 < AI_DROP_DRAG_THRESHOLD_CELLS || max_count == 1 {
        return vec![end];
    }
    let step = spacing.max(2);
    let dx = start.0.abs_diff(end.0);
    let dy = start.1.abs_diff(end.1);
    if dx < step || dy < step {
        generate_line_cells(start, end, step, max_count)
    } else {
        generate_rect_cells(start, end, step, max_count)
    }
}

/// Transient main-thread state for `Shift + Click/Drag` multi-point AI
/// deployment (`DropHelperAi`) and `Shift + Click` multi-point tactical beacon
/// placement (`GroundAttack` / `AirSuperiority` / `DefendRally`).
#[derive(Debug, Default, Clone)]
pub(crate) struct MultiPointOrderState {
    /// Start cell recorded on `MouseButton::Left` press for Shift+Drag AI drop.
    pub drag_start_cell: Option<(u16, u16)>,
    /// True once at least one placement was committed while holding Shift so
    /// releasing Shift exits targeting mode cleanly.
    pub shift_multi_placed: bool,
}

thread_local! {
    static MULTI_POINT_ORDER: RefCell<MultiPointOrderState> =
        RefCell::new(MultiPointOrderState::default());
}

pub(crate) fn begin_multi_point_press(start_cell: (u16, u16)) {
    MULTI_POINT_ORDER.with(|slot| {
        slot.borrow_mut().drag_start_cell = Some(start_cell);
    });
}

pub(crate) fn take_multi_point_press_start() -> Option<(u16, u16)> {
    MULTI_POINT_ORDER.with(|slot| slot.borrow_mut().drag_start_cell.take())
}

pub(crate) fn mark_shift_multi_placed() {
    MULTI_POINT_ORDER.with(|slot| {
        slot.borrow_mut().shift_multi_placed = true;
    });
}

pub(crate) fn take_shift_multi_placed() -> bool {
    MULTI_POINT_ORDER.with(|slot| {
        let mut s = slot.borrow_mut();
        let was = s.shift_multi_placed;
        s.shift_multi_placed = false;
        s.drag_start_cell = None;
        was
    })
}

pub(crate) fn clear_multi_point_order() {
    MULTI_POINT_ORDER.with(|slot| {
        *slot.borrow_mut() = MultiPointOrderState::default();
    });
}

/// Clear both UI-thread drag/placement `thread_local!` states on window focus
/// loss or scenario exit so a missed mouse-up can never leave `FreehandBrush`
/// firing without a held button.
pub(crate) fn cancel_all_drags_on_focus_loss() {
    ACTIVE_FORMATION_DRAG.with(|slot| {
        *slot.borrow_mut() = None;
    });
    clear_multi_point_order();
}

#[cfg(all(test, tests_app))]
mod tests {
    use super::*;

    #[test]
    fn spacing_normalizes_zero_to_default_and_preserves_presets() {
        assert_eq!(normalize_spacing(0), 6);
        assert_eq!(normalize_spacing(4), 4);
        assert_eq!(normalize_spacing(6), 6);
        assert_eq!(normalize_spacing(8), 8);
        assert_eq!(normalize_spacing(12), 12);
    }

    #[test]
    fn mode_from_u8_maps_all_four_modes() {
        assert_eq!(SwFormationMode::from_u8(0), SwFormationMode::FreehandBrush);
        assert_eq!(SwFormationMode::from_u8(1), SwFormationMode::LineStrike);
        assert_eq!(SwFormationMode::from_u8(2), SwFormationMode::RectCarpet);
        assert_eq!(SwFormationMode::from_u8(3), SwFormationMode::CircularRing);
        assert_eq!(SwFormationMode::from_u8(99), SwFormationMode::FreehandBrush);
    }

    #[test]
    fn freehand_brush_fires_on_start_and_every_spacing_step_until_empty() {
        let (mut drag, first) = SwFormationDrag::start(
            "NukeSpecial".to_owned(),
            SwFormationMode::FreehandBrush,
            6,
            (20, 20),
            3,
        );
        assert_eq!(first, Some((20, 20)));
        assert_eq!(drag.remaining_shots, 2);

        // Moving less than spacing (5 cells < 6) does not fire.
        assert_eq!(drag.on_cursor_cell((25, 20)), None);
        assert_eq!(drag.remaining_shots, 2);

        // Moving >= 6 cells fires shot #2.
        assert_eq!(drag.on_cursor_cell((26, 20)), Some((26, 20)));
        assert_eq!(drag.remaining_shots, 1);

        // Diagonal move sqrt(4^2 + 5^2) = 6.40 >= 6 fires shot #3.
        assert_eq!(drag.on_cursor_cell((30, 25)), Some((30, 25)));
        assert_eq!(drag.remaining_shots, 0);

        // Out of charges: further movement does not fire.
        assert_eq!(drag.on_cursor_cell((50, 50)), None);
        assert_eq!(drag.shots_fired, 3);
    }

    #[test]
    fn line_strike_generates_evenly_spaced_cells_and_respects_shot_cap() {
        let full = generate_line_cells((10, 10), (28, 10), 6, 10);
        assert_eq!(full, vec![(10, 10), (16, 10), (22, 10), (28, 10)]);

        // Truncated by available shots cap.
        let capped = generate_line_cells((10, 10), (28, 10), 6, 2);
        assert_eq!(capped, vec![(10, 10), (16, 10)]);

        // Zero shots yields empty list.
        assert!(generate_line_cells((10, 10), (28, 10), 6, 0).is_empty());

        // Short drag (< spacing) yields single start cell.
        assert_eq!(generate_line_cells((10, 10), (13, 10), 6, 5), vec![(10, 10)]);

        // Diagonal line at spacing 8: dist = hypot(24, 32) = 40 => 5 intervals => 6 points.
        let diag = generate_line_cells((10, 10), (34, 42), 8, 10);
        assert_eq!(diag.len(), 6);
        assert_eq!(diag.first().copied(), Some((10, 10)));
        assert_eq!(diag.last().copied(), Some((34, 42)));
    }

    #[test]
    fn rect_carpet_fills_grid_in_drag_direction_and_truncates_to_cap() {
        let grid = generate_rect_cells((10, 10), (22, 22), 6, 20);
        assert_eq!(
            grid,
            vec![
                (10, 10),
                (16, 10),
                (22, 10),
                (10, 16),
                (16, 16),
                (22, 16),
                (10, 22),
                (16, 22),
                (22, 22),
            ]
        );

        // Reversed drag starts from (22, 22) and covers the same 9 grid cells.
        let rev = generate_rect_cells((22, 22), (10, 10), 6, 20);
        assert_eq!(rev.len(), 9);
        assert_eq!(rev[0], (22, 22));
        assert_eq!(*rev.last().unwrap(), (10, 10));

        // Capped at 4 shots.
        let capped = generate_rect_cells((10, 10), (22, 22), 6, 4);
        assert_eq!(capped, vec![(10, 10), (16, 10), (22, 10), (10, 16)]);

        // Spacing 4 over 8x4 rectangle -> 3x2 = 6 cells.
        let dense = generate_rect_cells((10, 10), (18, 14), 4, 20);
        assert_eq!(dense.len(), 6);
    }

    #[test]
    fn circular_ring_places_center_and_concentric_rings_with_cap() {
        // Radius = 6, spacing = 6 -> center (1) + 1st ring (6) = 7 cells.
        let one_ring = generate_circle_cells((50, 50), (56, 50), 6, 20);
        assert_eq!(one_ring.len(), 7);
        assert_eq!(one_ring[0], (50, 50));
        assert!(one_ring.contains(&(56, 50)));
        assert!(one_ring.contains(&(44, 50)));

        // Radius = 12, spacing = 6 -> center (1) + ring 1 (6) + ring 2 (13) = 20 cells.
        let two_rings = generate_circle_cells((50, 50), (62, 50), 6, 50);
        assert_eq!(two_rings.len(), 20);
        assert_eq!(two_rings[0], (50, 50));
        // All cells distinct.
        let unique: std::collections::HashSet<_> = two_rings.iter().copied().collect();
        assert_eq!(unique.len(), two_rings.len());

        // Shot cap truncation.
        let capped = generate_circle_cells((50, 50), (62, 50), 6, 5);
        assert_eq!(capped.len(), 5);
        assert_eq!(capped[0], (50, 50));

        // Radius smaller than spacing yields just center.
        assert_eq!(generate_circle_cells((50, 50), (53, 50), 6, 10), vec![(50, 50)]);
    }

    #[test]
    fn generate_release_cells_dispatches_modes_and_bounds_filter_works() {
        assert!(
            generate_release_cells(SwFormationMode::FreehandBrush, (10, 10), (30, 10), 6, 10)
                .is_empty()
        );
        assert_eq!(
            generate_release_cells(SwFormationMode::LineStrike, (10, 10), (22, 10), 0, 10),
            vec![(10, 10), (16, 10), (22, 10)]
        );
        assert_eq!(
            generate_release_cells(SwFormationMode::RectCarpet, (10, 10), (22, 22), 12, 10),
            vec![(10, 10), (22, 10), (10, 22), (22, 22)]
        );
        let circle = generate_release_cells(SwFormationMode::CircularRing, (5, 5), (17, 5), 6, 30);
        let clipped = filter_cells_in_bounds(circle, 2, 20, 2, 20);
        assert!(clipped.iter().all(|&(x, y)| (2..=20).contains(&x) && (2..=20).contains(&y)));
    }

    #[test]
    fn ai_drop_cells_handles_click_line_box_and_cap() {
        // Short click (< threshold) yields single drop at end cell.
        assert_eq!(
            generate_ai_drop_cells((20, 20), (22, 21), DEFAULT_AI_DROP_SPACING, 16),
            vec![(22, 21)]
        );
        // Horizontal drag (dy < spacing) yields evenly spaced line.
        assert_eq!(
            generate_ai_drop_cells((10, 20), (34, 20), 8, 16),
            vec![(10, 20), (18, 20), (26, 20), (34, 20)]
        );
        // 2D box drag (dx >= spacing && dy >= spacing) yields rectangle grid.
        assert_eq!(
            generate_ai_drop_cells((10, 10), (26, 26), 8, 16),
            vec![
                (10, 10),
                (18, 10),
                (26, 10),
                (10, 18),
                (18, 18),
                (26, 18),
                (10, 26),
                (18, 26),
                (26, 26),
            ]
        );
        // Respects max_count cap.
        assert_eq!(generate_ai_drop_cells((10, 10), (42, 42), 8, 5).len(), 5);
        assert!(generate_ai_drop_cells((10, 10), (42, 42), 8, 0).is_empty());
    }

    #[test]
    fn multi_point_order_tracks_shift_click_drag_and_release_exit() {
        clear_multi_point_order();
        assert_eq!(take_multi_point_press_start(), None);
        assert!(!take_shift_multi_placed());

        // Shift+Drag press records start cell, release consumes it and keeps mode active.
        begin_multi_point_press((12, 18));
        assert_eq!(take_multi_point_press_start(), Some((12, 18)));
        assert_eq!(take_multi_point_press_start(), None);
        mark_shift_multi_placed();

        // Subsequent Shift+Click beacon or AI drop keeps `shift_multi_placed = true`.
        begin_multi_point_press((30, 40));
        assert_eq!(take_multi_point_press_start(), Some((30, 40)));
        mark_shift_multi_placed();

        // Releasing Shift consumes the latch so targeting mode exits once.
        assert!(take_shift_multi_placed());
        assert!(!take_shift_multi_placed());

        // Cancel clears pending press and latch cleanly.
        begin_multi_point_press((5, 5));
        mark_shift_multi_placed();
        clear_multi_point_order();
        assert_eq!(take_multi_point_press_start(), None);
        assert!(!take_shift_multi_placed());
    }
}
