// Modified for IronSandbox (2026-12-18) — GPLv3-only
//! Layout, label helpers, hit-testing, and unit tests for the offline
//! "战略空降师团（战役级大场面）" controls in `CheatTab::EventsRts` and `CheatTab::Spawn`.

use super::{HitTarget, PanelButton, PanelRect};

pub const STRATEGIC_AIRDROP_PLANES_8: u8 = 8;
pub const STRATEGIC_AIRDROP_PLANES_10: u8 = 10;

#[inline]
pub const fn normalize_strategic_airdrop_planes(planes: u8) -> u8 {
    if planes == STRATEGIC_AIRDROP_PLANES_8 {
        STRATEGIC_AIRDROP_PLANES_8
    } else {
        STRATEGIC_AIRDROP_PLANES_10
    }
}

#[inline]
pub const fn toggle_strategic_airdrop_planes(planes: u8) -> u8 {
    if normalize_strategic_airdrop_planes(planes) == STRATEGIC_AIRDROP_PLANES_8 {
        STRATEGIC_AIRDROP_PLANES_10
    } else {
        STRATEGIC_AIRDROP_PLANES_8
    }
}

#[inline]
pub const fn strategic_airdrop_planes_label(planes: u8) -> &'static str {
    if normalize_strategic_airdrop_planes(planes) == STRATEGIC_AIRDROP_PLANES_8 {
        "8 架编队"
    } else {
        "10 架编队"
    }
}

#[inline]
pub const fn strategic_airdrop_squad_label(use_custom_squad: bool) -> &'static str {
    if use_custom_squad {
        "自定义编队"
    } else {
        "默认 3:1 轻装师"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StrategicAirdropLayout {
    // CheatTab::EventsRts ("战场事件与编队") dedicated control group
    pub events_group: PanelRect,
    pub events_header: PanelRect,
    pub events_planes_8_btn: PanelRect,
    pub events_planes_10_btn: PanelRect,
    pub events_default_squad_btn: PanelRect,
    pub events_custom_squad_btn: PanelRect,
    pub events_camera_center_btn: PanelRect,
    pub events_click_map_btn: PanelRect,
    // CheatTab::Spawn ("刷兵与建筑") 1-row quick trigger bar
    pub spawn_planes_toggle_btn: PanelRect,
    pub spawn_squad_toggle_btn: PanelRect,
    pub spawn_camera_center_btn: PanelRect,
    pub spawn_click_map_btn: PanelRect,
}

impl StrategicAirdropLayout {
    #[allow(clippy::too_many_arguments)]
    pub fn compute(
        s: f32,
        inner_x: f32,
        inner_w: f32,
        g_inner_x: f32,
        g_inner_w: f32,
        gap: f32,
        small_gap: f32,
        events_top_y: f32,
        spawn_row_y: f32,
    ) -> Self {
        let events_group = PanelRect::new(inner_x, events_top_y, inner_w, 84.0 * s);
        let events_header =
            PanelRect::new(g_inner_x, events_group.y + 4.0 * s, g_inner_w, 15.0 * s);
        let r0_y = events_group.y + 23.0 * s;
        let r0_h = 25.0 * s;
        let q4_w = (g_inner_w - 3.0 * small_gap) / 4.0;
        let events_planes_8_btn = PanelRect::new(g_inner_x, r0_y, q4_w, r0_h);
        let events_planes_10_btn =
            PanelRect::new(events_planes_8_btn.right() + small_gap, r0_y, q4_w, r0_h);
        let events_default_squad_btn =
            PanelRect::new(events_planes_10_btn.right() + small_gap, r0_y, q4_w, r0_h);
        let events_custom_squad_btn = PanelRect::new(
            events_default_squad_btn.right() + small_gap,
            r0_y,
            q4_w,
            r0_h,
        );

        let r1_y = r0_y + r0_h + 4.0 * s;
        let r1_h = 26.0 * s;
        let half_w = (g_inner_w - gap) * 0.5;
        let events_camera_center_btn = PanelRect::new(g_inner_x, r1_y, half_w, r1_h);
        let events_click_map_btn =
            PanelRect::new(events_camera_center_btn.right() + gap, r1_y, half_w, r1_h);

        let spawn_h = 27.0 * s;
        let planes_w = 88.0 * s;
        let squad_w = 122.0 * s;
        let rem_w = (inner_w - planes_w - squad_w - 3.0 * small_gap).max(80.0 * s);
        let action_w = rem_w * 0.5;
        let spawn_planes_toggle_btn = PanelRect::new(inner_x, spawn_row_y, planes_w, spawn_h);
        let spawn_squad_toggle_btn = PanelRect::new(
            spawn_planes_toggle_btn.right() + small_gap,
            spawn_row_y,
            squad_w,
            spawn_h,
        );
        let spawn_camera_center_btn = PanelRect::new(
            spawn_squad_toggle_btn.right() + small_gap,
            spawn_row_y,
            action_w,
            spawn_h,
        );
        let spawn_click_map_btn = PanelRect::new(
            spawn_camera_center_btn.right() + small_gap,
            spawn_row_y,
            action_w,
            spawn_h,
        );

        Self {
            events_group,
            events_header,
            events_planes_8_btn,
            events_planes_10_btn,
            events_default_squad_btn,
            events_custom_squad_btn,
            events_camera_center_btn,
            events_click_map_btn,
            spawn_planes_toggle_btn,
            spawn_squad_toggle_btn,
            spawn_camera_center_btn,
            spawn_click_map_btn,
        }
    }

    pub fn hit_test_events_rts(&self, px: f32, py: f32) -> Option<HitTarget> {
        for (rect, btn) in [
            (
                self.events_planes_8_btn,
                PanelButton::StrategicAirdropSetPlanes(STRATEGIC_AIRDROP_PLANES_8),
            ),
            (
                self.events_planes_10_btn,
                PanelButton::StrategicAirdropSetPlanes(STRATEGIC_AIRDROP_PLANES_10),
            ),
            (
                self.events_default_squad_btn,
                PanelButton::StrategicAirdropSetCustomSquad(false),
            ),
            (
                self.events_custom_squad_btn,
                PanelButton::StrategicAirdropSetCustomSquad(true),
            ),
            (
                self.events_camera_center_btn,
                PanelButton::StrategicAirdropCameraCenter,
            ),
            (
                self.events_click_map_btn,
                PanelButton::StrategicAirdropClickMap,
            ),
        ] {
            if rect.contains(px, py) {
                return Some(HitTarget::Button(btn));
            }
        }
        None
    }

    pub fn hit_test_spawn(&self, px: f32, py: f32) -> Option<HitTarget> {
        for (rect, btn) in [
            (
                self.spawn_planes_toggle_btn,
                PanelButton::StrategicAirdropTogglePlanes,
            ),
            (
                self.spawn_squad_toggle_btn,
                PanelButton::StrategicAirdropToggleCustomSquad,
            ),
            (
                self.spawn_camera_center_btn,
                PanelButton::StrategicAirdropCameraCenter,
            ),
            (
                self.spawn_click_map_btn,
                PanelButton::StrategicAirdropClickMap,
            ),
        ] {
            if rect.contains(px, py) {
                return Some(HitTarget::Button(btn));
            }
        }
        None
    }
}

#[cfg(all(test, tests_app_leaf))]
mod tests {
    use winit::event::MouseButton;

    use super::*;
    use crate::app::cheat_panel::{
        CheatPanelAction, CheatPanelState, CheatTab, PrimaryTab, view,
    };

    fn click_rect(state: &mut CheatPanelState, rect: PanelRect) -> Option<CheatPanelAction> {
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        state.pointer_button(cx, cy, MouseButton::Left, true);
        state.pointer_button(cx, cy, MouseButton::Left, false).1
    }

    #[test]
    fn strategic_airdrop_controls_work_in_events_rts_and_spawn_tabs() {
        let mut state = CheatPanelState::new();
        state.set_admitted(true);
        state.set_open(true);
        let font = crate::render::bit_font::tests::make_vector_test_font();

        // Defaults: 10 planes, default 3:1 light division (`use_custom_squad == false`).
        assert_eq!(state.strategic_airdrop_planes(), 10);
        assert!(!state.strategic_airdrop_use_custom_squad());

        // 1. Navigate to Mutators -> EventsRts ("战场事件与编队").
        let mut_tab = state.layout().tabs[PrimaryTab::Mutators.index()].1;
        let _ = click_rect(&mut state, mut_tab);
        let events_sub = state.layout().sub_tabs[2].unwrap().1;
        let _ = click_rect(&mut state, events_sub);
        assert_eq!(state.active_tab(), CheatTab::EventsRts);
        assert!(view::rebuild_for_test(&mut state, &font));

        let l = state.layout();
        assert!(
            l.strategic_airdrop.events_group.y > l.dir_rts_group.bottom(),
            "airdrop group must sit cleanly below RTS group"
        );
        assert!(
            l.dir_qol_group.y > l.strategic_airdrop.events_group.bottom(),
            "airdrop group must sit right above custom squad / QoL group"
        );
        assert!(
            l.dir_qol_group.bottom() <= l.footer.y,
            "EventsRts bottom must stay clear of footer"
        );

        // Select 8 planes & custom squad on EventsRts, then trigger camera-center & click-map.
        assert_eq!(
            click_rect(&mut state, l.strategic_airdrop.events_planes_8_btn),
            None
        );
        assert_eq!(state.strategic_airdrop_planes(), 8);
        assert_eq!(
            click_rect(&mut state, l.strategic_airdrop.events_custom_squad_btn),
            None
        );
        assert!(state.strategic_airdrop_use_custom_squad());

        assert_eq!(
            click_rect(&mut state, l.strategic_airdrop.events_camera_center_btn),
            Some(CheatPanelAction::LaunchStrategicAirdropCameraCenter {
                plane_count: 8,
                use_custom_squad: true,
            })
        );
        assert_eq!(
            click_rect(&mut state, l.strategic_airdrop.events_click_map_btn),
            Some(CheatPanelAction::ArmStrategicAirdrop {
                plane_count: 8,
                use_custom_squad: true,
            })
        );

        // 2. Navigate to SpawnSw -> Spawn ("刷兵与建筑") and exercise the 1-row quick trigger.
        let spawn_primary = state.layout().tabs[PrimaryTab::SpawnSw.index()].1;
        let _ = click_rect(&mut state, spawn_primary);
        assert_eq!(state.active_tab(), CheatTab::Spawn);
        assert!(view::rebuild_for_test(&mut state, &font));

        let ls = state.layout();
        assert!(
            ls.strategic_airdrop.spawn_planes_toggle_btn.y > ls.spawn_click_map_btn.bottom(),
            "Spawn 1-row quick trigger must sit below regular spawn buttons"
        );
        assert!(
            ls.strategic_airdrop.spawn_click_map_btn.bottom() <= ls.footer.y,
            "Spawn 1-row quick trigger must fit above footer"
        );
        let mut armed_snap = state.snapshot().clone();
        armed_snap.active_spawn_prompt = Some("点击战场选点【战略空降师团】".to_owned());
        state.sync_snapshot(armed_snap);
        let ls_armed = state.layout();
        assert!(
            ls_armed.strategic_airdrop.spawn_click_map_btn.bottom() <= ls_armed.spawn_banner.y,
            "Spawn 1-row quick trigger must fit above armed spawn banner"
        );
        let mut unarmed_snap = state.snapshot().clone();
        unarmed_snap.active_spawn_prompt = None;
        state.sync_snapshot(unarmed_snap);

        // Toggle back from 8 -> 10 planes and custom -> default 3:1 squad via Spawn quick bar.
        assert_eq!(
            click_rect(&mut state, ls.strategic_airdrop.spawn_planes_toggle_btn),
            None
        );
        assert_eq!(state.strategic_airdrop_planes(), 10);
        assert_eq!(
            click_rect(&mut state, ls.strategic_airdrop.spawn_squad_toggle_btn),
            None
        );
        assert!(!state.strategic_airdrop_use_custom_squad());

        assert_eq!(
            click_rect(&mut state, ls.strategic_airdrop.spawn_camera_center_btn),
            Some(CheatPanelAction::LaunchStrategicAirdropCameraCenter {
                plane_count: 10,
                use_custom_squad: false,
            })
        );
        assert_eq!(
            click_rect(&mut state, ls.strategic_airdrop.spawn_click_map_btn),
            Some(CheatPanelAction::ArmStrategicAirdrop {
                plane_count: 10,
                use_custom_squad: false,
            })
        );

        // 3. Resetting for a new match restores `(10, false)` defaults.
        let _ = click_rect(&mut state, ls.strategic_airdrop.spawn_planes_toggle_btn);
        let _ = click_rect(&mut state, ls.strategic_airdrop.spawn_squad_toggle_btn);
        assert_eq!(state.strategic_airdrop_planes(), 8);
        assert!(state.strategic_airdrop_use_custom_squad());
        state.reset_for_new_match();
        assert_eq!(state.strategic_airdrop_planes(), 10);
        assert!(!state.strategic_airdrop_use_custom_squad());
    }
}
