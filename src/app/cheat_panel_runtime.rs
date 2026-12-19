// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Runtime bridge between the floating offline Cheat Panel (`app::cheat_panel`)
//! and the active match sub-owners (`SimHost`, `MatchInputState`,
//! `MatchDiagnosticsState`).
//!
//! Strictly offline-only: active only in `SessionMode::Skirmish` or
//! `SessionMode::Campaign` when `[VERA] SkirmishCheats=` ("Allow cheat codes")
//! is enabled, never during network sessions (LAN/WOL), live network
//! transports, replays, or observer watching. Lives at `Layer::Input` and takes
//! explicit sub-owners so it never reaches up to `AppState` or `MatchState`.
//!
//! Single owner of [`DebugSessionContext`] and `sandbox_full_visibility`
//! updates across both default release builds and `debug-tools` builds.

use winit::event::MouseButton;
use winit::keyboard::Key;

use crate::app::cheat_panel::{
    AiComputerEntry, CheatPanelAction, CheatPanelSnapshot, CheatPanelState, CheatPanelTheme,
    CheatTab, PanelRect, SpawnHouseEntry, SuperweaponStatusEntry, ai_difficulty_label,
};
use crate::app::input::chat::SpawnOrder;
use crate::app::input::state::MatchInputState;
use crate::app::match_diagnostics::MatchDiagnosticsState;
use crate::app::match_runtime::session::SessionMode;
use crate::app::match_runtime::sim_host::{SimHost, SimWrite};
use crate::app::match_runtime::sim_tick;
use crate::app::persistence::options_profile::RetailOptionsProfile;
use crate::app::renderer_state::RendererState;
use crate::app::state::PlatformState;
use crate::app::strings::Strings;
use crate::app::types::TargetingMode;
use crate::i18n::{tr, tr_fill};
use crate::map::entities::EntityCategory;
use crate::map::houses::HouseColorMap;
use crate::rules::house_colors::{NO_REMAP, house_text_rgb};
use crate::rules::superweapon_type::SuperWeaponType;
use crate::sim::cheats::{
    CheatFlags, DebugSessionContext, MAX_DAMAGE_SCALE, MAX_MONEY_TARGET, TrainerAction,
    trainer_superweapon_launchable,
};
use crate::sim::house_state::HouseUiName;
use crate::sim::skirmish_cheats::{CheatEffect, skirmish_spawn_type};
use crate::sim::superweapon::superweapon_views_for_owner;
use crate::ui::game_screen::GameScreen;
use crate::ui::shell::geom::RectPx;
use crate::ui::sidebar::gadget_flash::SidebarGadgetState;

/// Facts checked to decide whether offline cheats are admitted in this match.
#[derive(Clone, Copy)]
pub struct AdmissionFacts {
    pub session_mode: SessionMode,
    pub live_network_active: bool,
    pub replay_playback: bool,
    pub watching_active: bool,
    pub frame_stopped: bool,
    pub scenario_exiting: bool,
}

/// Sentinel `SpawnOrder::type_id` values used to reuse the existing click-map
/// targeting flow for Helper AI MCV deployment, Selected-Unit Teleport, and Tactical Beacons.
pub const MAP_ORDER_DEPLOY_HELPER_AI: &str = "__ALLY_AI_MCV__";
pub const MAP_ORDER_TELEPORT_SELECTED: &str = "__TELEPORT_SELECTED__";
pub const MAP_ORDER_HELPER_ATTACK_BEACON: &str = "__HELPER_BEACON_ATTACK__";
pub const MAP_ORDER_HELPER_AIR_BEACON: &str = "__HELPER_BEACON_AIR__";
/// Sentinel `SpawnOrder::type_id()` used when arming surgical air-strike decapitation targeting.
pub const MAP_ORDER_HELPER_AIR_STRIKE: &str = "__HELPER_AIR_STRIKE__";
pub const MAP_ORDER_HELPER_DEFEND_BEACON: &str = "__HELPER_BEACON_DEFEND__";
pub const MAP_ORDER_PROTECT_ENTITY: &str = "__PROTECT_ENTITY__";
pub const MAP_ORDER_STRATEGIC_AIRDROP: &str = "__STRATEGIC_AIRDROP__";

/// Encode a strategic airdrop map-click order (`8` or `10` planes + default `3:1` vs custom squad).
pub fn encode_strategic_airdrop_spawn_order(
    plane_count: u8,
    use_custom_squad: bool,
) -> SpawnOrder {
    let planes: u16 = if plane_count == 8 { 8 } else { 10 };
    let mode_tag = if use_custom_squad {
        Some("custom".to_owned())
    } else {
        None
    };
    SpawnOrder::new_for_house(
        MAP_ORDER_STRATEGIC_AIRDROP.to_owned(),
        planes,
        None,
        mode_tag,
    )
}

/// Decode `(plane_count, use_custom_squad)` from an armed [`MAP_ORDER_STRATEGIC_AIRDROP`] order.
pub fn decode_strategic_airdrop_spawn_order(order: &SpawnOrder) -> (u8, bool) {
    let planes = if order.count() == 8 { 8 } else { 10 };
    let use_custom = order.target_label() == Some("custom");
    (planes, use_custom)
}

fn is_vibrant_ai_color_scheme(scheme: &crate::rules::color_scheme::ColorSchemeEntry) -> bool {
    let lower = scheme.name.trim().to_ascii_lowercase();
    if lower.is_empty()
        || lower == "black"
        || lower.contains("grey")
        || lower.contains("gray")
        || lower.contains("text")
        || lower.contains("load")
    {
        return false;
    }
    scheme.hsv[1] >= 80 && scheme.hsv[2] >= 115
}

/// Pick a crisp, distinct remap color for a dynamically deployed AI house,
/// strictly avoiding pitch-black, grey, and UI text/loading schemes across both
/// stock RA2/YR and custom 4-faction `[Colors]` tables.
pub fn assign_helper_ai_color(
    house_colors: &mut HouseColorMap,
    rules: &crate::rules::ruleset::RuleSet,
    house_key: &str,
) {
    let used: std::collections::HashSet<u8> = house_colors.values().map(|c| c.0).collect();
    let preferred = [
        "LightBlue",
        "SkyBlue",
        "Sky",
        "Cyan",
        "Aqua",
        "Teal",
        "Gold",
        "Yellow",
        "Orange",
        "Green",
        "NeonGreen",
        "Lime",
        "Olive",
        "Purple",
        "Purple3",
        "Magenta",
        "Pink",
        "Crimson",
        "NeonBlue",
        "Blue",
        "Red",
        "DarkRed",
        "DarkSky",
        "DarkBlue",
        "DarkGreen",
    ];
    for name in preferred {
        if let Some((idx, _)) = rules
            .color_schemes
            .iter()
            .enumerate()
            .find(|(i, s)| {
                s.name.eq_ignore_ascii_case(name)
                    && is_vibrant_ai_color_scheme(s)
                    && !used.contains(&(*i as u8))
            })
            && idx < u8::MAX as usize
        {
            house_colors.insert(
                house_key.to_owned(),
                crate::rules::house_colors::HouseColorIndex(idx as u8),
            );
            return;
        }
    }
    let vibrant: Vec<u8> = rules
        .color_schemes
        .iter()
        .enumerate()
        .filter(|(idx, s)| *idx < u8::MAX as usize && is_vibrant_ai_color_scheme(s))
        .map(|(idx, _)| idx as u8)
        .collect();
    if let Some(&unused_vibrant) = vibrant.iter().find(|idx| !used.contains(idx)) {
        house_colors.insert(
            house_key.to_owned(),
            crate::rules::house_colors::HouseColorIndex(unused_vibrant),
        );
        return;
    }
    if !vibrant.is_empty() {
        let cycled = vibrant[house_colors.len() % vibrant.len()];
        house_colors.insert(
            house_key.to_owned(),
            crate::rules::house_colors::HouseColorIndex(cycled),
        );
        return;
    }
    for (idx, scheme) in rules.color_schemes.iter().enumerate() {
        let lower = scheme.name.trim().to_ascii_lowercase();
        if idx < u8::MAX as usize
            && scheme.hsv[2] >= 100
            && lower != "black"
            && !lower.contains("text")
            && !used.contains(&(idx as u8))
        {
            house_colors.insert(
                house_key.to_owned(),
                crate::rules::house_colors::HouseColorIndex(idx as u8),
            );
            return;
        }
    }
    house_colors.insert(
        house_key.to_owned(),
        crate::rules::house_colors::HouseColorIndex(1),
    );
}

/// Mutable match sub-owners used while draining queued cheat actions inside
/// [`service`] once the simulation runtime is home.
struct CheatApplyContext<'a> {
    sim_runtime: &'a mut SimHost,
    match_diagnostics: &'a mut MatchDiagnosticsState,
    input: &'a mut MatchInputState,
    house_colors: &'a mut HouseColorMap,
    sidebar_gadgets: &'a mut SidebarGadgetState,
    sandbox_full_visibility: &'a mut bool,
    watching_whole_map: bool,
    spectator_map_view: bool,
    frame_stopped: bool,
    camera_center_cell: (u16, u16),
    strings: &'a Strings,
    panel: &'a mut CheatPanelState,
}

/// Whether the floating Cheat Panel is allowed in this match right now.
pub fn admitted(
    screen: &GameScreen,
    facts: AdmissionFacts,
    settings: &RetailOptionsProfile,
) -> bool {
    settings.skirmish_cheats()
        && *screen == GameScreen::InGame
        && matches!(
            facts.session_mode,
            SessionMode::Skirmish | SessionMode::Campaign
        )
        && !facts.live_network_active
        && !facts.replay_playback
        && !facts.watching_active
        && !facts.frame_stopped
        && !facts.scenario_exiting
}

/// Authoritative [`DebugSessionContext`] for the installed simulation, owned
/// solely by this module (used by both the offline Cheat Panel and
/// `debug-tools` telemetry).
pub fn session_context(
    screen: &GameScreen,
    facts: AdmissionFacts,
    panel_admitted: bool,
    extra_debug_active: bool,
) -> DebugSessionContext {
    if facts.replay_playback {
        return DebugSessionContext::Replay;
    }
    if facts.live_network_active
        || matches!(
            facts.session_mode,
            SessionMode::Lan | SessionMode::Wol | SessionMode::Other
        )
    {
        return DebugSessionContext::Network;
    }
    let offline_allowed = panel_admitted
        || (extra_debug_active
            && *screen == GameScreen::InGame
            && !facts.scenario_exiting
            && !facts.frame_stopped
            && !facts.watching_active);
    if offline_allowed
        && matches!(
            facts.session_mode,
            SessionMode::Skirmish | SessionMode::Campaign
        )
    {
        DebugSessionContext::Offline
    } else {
        DebugSessionContext::Disabled
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_sim_and_drain(
    screen: &GameScreen,
    facts: AdmissionFacts,
    sim_runtime: &mut SimHost,
    match_diagnostics: &mut MatchDiagnosticsState,
    input: &mut MatchInputState,
    house_colors: &mut HouseColorMap,
    sidebar_gadgets: &mut SidebarGadgetState,
    sandbox_full_visibility: &mut bool,
    watching_whole_map: bool,
    panel: &mut CheatPanelState,
    strings: &Strings,
    settings: &RetailOptionsProfile,
    extra_debug_active: bool,
    spectator_map_view: bool,
) -> bool {
    sync_sim_and_drain_with_viewport(
        screen,
        facts,
        None,
        sim_runtime,
        match_diagnostics,
        input,
        house_colors,
        sidebar_gadgets,
        sandbox_full_visibility,
        watching_whole_map,
        panel,
        strings,
        settings,
        extra_debug_active,
        spectator_map_view,
    )
}

#[allow(clippy::too_many_arguments)]
fn sync_sim_and_drain_with_viewport(
    screen: &GameScreen,
    facts: AdmissionFacts,
    tactical_viewport: Option<(u32, u32, u32, u32)>,
    sim_runtime: &mut SimHost,
    match_diagnostics: &mut MatchDiagnosticsState,
    input: &mut MatchInputState,
    house_colors: &mut HouseColorMap,
    sidebar_gadgets: &mut SidebarGadgetState,
    sandbox_full_visibility: &mut bool,
    watching_whole_map: bool,
    panel: &mut CheatPanelState,
    strings: &Strings,
    settings: &RetailOptionsProfile,
    extra_debug_active: bool,
    spectator_map_view: bool,
) -> bool {
    if sim_runtime.is_lent() || sim_runtime.has_pending_job_result() {
        return false;
    }
    let panel_admitted = admitted(screen, facts, settings);
    let desired_context = session_context(screen, facts, panel_admitted, extra_debug_active);

    // Record whether the armed superweapon cursor belonged to a trainer grant
    // (including a paired PostClick stage like Chrono Warp) before context
    // revocation unwinds `granted_supers`.
    let armed_trainer_super = input
        .targeting_mode()
        .and_then(TargetingMode::as_super_weapon)
        .is_some_and(|section| {
            sim_runtime.runtime().is_some_and(|rt| {
                rt.simulation
                    .trainer_has_granted_or_paired_superweapon(&rt.resources.rules, section)
                    || rt
                        .simulation
                        .has_persisted_trainer_super_grant_for_section(&rt.resources.rules, section)
            })
        });

    // Check read-only before mutating so steady frames never bump
    // `SimHost::world_generation()` or invalidate `PresentationFrameCache`.
    let needs_context_write = sim_runtime.runtime().is_some_and(|rt| {
        let current = rt.simulation.debug_session_context();
        current != desired_context && current != DebugSessionContext::Replay
    });
    let needs_disabled_sw_cleanup = sim_runtime.runtime().is_some_and(|rt| {
        desired_context != DebugSessionContext::Offline
            && rt.simulation.debug_session_context() != DebugSessionContext::Replay
            && rt.simulation.has_persisted_trainer_super_grants()
    });
    if (needs_context_write || needs_disabled_sw_cleanup)
        && let Some(runtime) = sim_runtime.write_sim(SimWrite::Debug)
    {
        if desired_context != DebugSessionContext::Offline {
            // Immediately revoke building-less trainer superweapons while
            // `&runtime.resources.rules` is in scope so disabling cheats in
            // the paused Options menu or loading a `.sav` with cheats disabled
            // clears persisted trainer grants right away.
            if runtime.simulation.debug_session_context() == DebugSessionContext::Offline {
                let _ = runtime
                    .simulation
                    .trainer_clear_granted_superweapons(&runtime.resources.rules);
            } else {
                let _ = runtime
                    .simulation
                    .revoke_persisted_trainer_super_grants_when_disabled(&runtime.resources.rules);
            }
        }
        if needs_context_write {
            runtime.simulation.set_debug_session_context(desired_context);
        }
    }

    let trainer_ready = sim_runtime
        .runtime()
        .is_some_and(|rt| rt.simulation.trainer_available());
    let show_panel = panel_admitted && trainer_ready;
    panel.set_admitted(show_panel);
    if !show_panel {
        if input.skirmish_spawn_slot_mut().take().is_some() {
            input.tactical_mouse_mut().release();
        }
        if armed_trainer_super {
            input.clear_targeting_mode();
            input.armed_super_weapon_building_mut().clear();
        }
    }

    if show_panel && panel.has_pending_actions() {
        let (cx, cy) = match tactical_viewport {
            Some((vx, vy, vw, vh)) if vw > 0 && vh > 0 => (
                vx as f32 + (vw as f32 * 0.5).trunc(),
                vy as f32 + (vh as f32 * 0.5).trunc(),
            ),
            _ => {
                let vp = panel.snapshot().viewport;
                if vp.w > 0.0 && vp.h > 0.0 {
                    (vp.x + (vp.w * 0.5).trunc(), vp.y + (vp.h * 0.5).trunc())
                } else {
                    (400.0, 300.0)
                }
            }
        };
        let camera_center_cell =
            crate::app::input::camera::screen_point_to_world_cell(input, sim_runtime, cx, cy);
        let queued = panel.take_pending_actions();
        let mut ctx = CheatApplyContext {
            sim_runtime,
            match_diagnostics,
            input,
            house_colors,
            sidebar_gadgets,
            sandbox_full_visibility,
            watching_whole_map,
            spectator_map_view,
            frame_stopped: facts.frame_stopped,
            camera_center_cell,
            strings,
            panel,
        };
        for action in queued {
            apply_action(&mut ctx, action);
        }
    }

    if let Some(rt) = sim_runtime.runtime()
        && !spectator_map_view
    {
        let reveal = rt.simulation.debug_reveal_map();
        *sandbox_full_visibility = reveal || watching_whole_map;
    }
    show_panel
}

/// Synchronize simulation trainer admission, queued Cheat Panel writes,
/// visibility, unit catalog, and HUD snapshot once per frame.
///
/// Runs outside tick admission so snapshots and visibility stay current even
/// while paused; interactive panel input still respects the match's pause,
/// campaign-lock, and menu gates. Never calls `SimHost::write_sim` on steady
/// frames where neither the session context nor queued actions changed, so
/// `world_generation` and `PresentationFrameCache` remain untouched.
#[allow(clippy::too_many_arguments)]
pub fn service(
    platform: &PlatformState,
    renderer: &RendererState,
    screen: &GameScreen,
    tactical_viewport: (u32, u32, u32, u32),
    facts: AdmissionFacts,
    theme: CheatPanelTheme,
    sim_runtime: &mut SimHost,
    match_diagnostics: &mut MatchDiagnosticsState,
    input: &mut MatchInputState,
    house_colors: &mut HouseColorMap,
    sidebar_gadgets: &mut SidebarGadgetState,
    sandbox_full_visibility: &mut bool,
    watching_whole_map: bool,
    panel: &mut CheatPanelState,
    strings: &Strings,
    settings: &RetailOptionsProfile,
    extra_debug_active: bool,
    spectator_map_view: bool,
) {
    if !sync_sim_and_drain_with_viewport(
        screen,
        facts,
        Some(tactical_viewport),
        sim_runtime,
        match_diagnostics,
        input,
        house_colors,
        sidebar_gadgets,
        sandbox_full_visibility,
        watching_whole_map,
        panel,
        strings,
        settings,
        extra_debug_active,
        spectator_map_view,
    ) {
        return;
    }
    if sim_runtime
        .runtime()
        .is_some_and(|rt| rt.simulation.has_pending_dynamic_ai_colors())
        && let Some(rt) = sim_runtime.write_sim(SimWrite::Debug)
    {
        for house_key in rt.simulation.take_pending_dynamic_ai_colors() {
            assign_helper_ai_color(house_colors, &rt.resources.rules, &house_key);
        }
    }
    if sim_runtime
        .runtime()
        .is_some_and(|rt| rt.simulation.has_pending_toasts())
        && let Some(rt) = sim_runtime.write_sim(SimWrite::Debug)
    {
        if let Some(last_toast) = rt.simulation.trainer_take_pending_toasts().into_iter().last() {
            panel.set_status(last_toast);
        }
    }
    let Some(rt) = sim_runtime.runtime() else {
        return;
    };

    let window_size = [
        renderer.gpu.config().width as f32,
        renderer.gpu.config().height as f32,
    ];
    let (vx, vy, vw, vh) = tactical_viewport;
    let (zoom_scale, origin, frame_size) = renderer.tactical_zoom(screen).map_or(
        (
            1.0,
            (0, 0),
            (renderer.gpu.config().width, renderer.gpu.config().height),
        ),
        |zoom| (zoom.scale(), zoom.origin, zoom.frame_size()),
    );
    let viewport = PanelRect::new(
        origin.0 as f32 + vx as f32 * zoom_scale,
        origin.1 as f32 + vy as f32 * zoom_scale,
        vw as f32 * zoom_scale,
        vh as f32 * zoom_scale,
    );
    let frame_bounds = PanelRect::new(
        origin.0 as f32,
        origin.1 as f32,
        (frame_size.0 as f32).min((window_size[0] - origin.0 as f32).max(0.0)),
        (frame_size.1 as f32).min((window_size[1] - origin.1 as f32).max(0.0)),
    );
    let scale = zoom_scale
        .max(platform.window.scale_factor() as f32)
        .clamp(1.0, 2.0);

    let active_spawn_prompt = input
        .skirmish_spawn()
        .map(|order| {
            if order.type_id() == MAP_ORDER_DEPLOY_HELPER_AI {
                "点图投放动态AI: 普通左键1家 / Shift+连点或拖动批量 (右键/Esc 取消)".to_owned()
            } else if order.type_id() == MAP_ORDER_TELEPORT_SELECTED {
                "点击地图任意位置瞬移选中部队 (右键/Esc 取消)".to_owned()
            } else if order.type_id() == MAP_ORDER_HELPER_ATTACK_BEACON {
                "点图标注【对地进攻信标】: 按住 Shift+左键可连续标点 (右键/Esc 取消)".to_owned()
            } else if order.type_id() == MAP_ORDER_HELPER_AIR_BEACON {
                "点图标注【区域制空信标】(原生防空自动护航+补防空，Shift可连标)".to_owned()
            } else if order.type_id() == MAP_ORDER_HELPER_AIR_STRIKE {
                "点击敌方建筑/地面单位/舰船【空袭斩首(特种机队)】: 仅抽3~5架对地空军点杀 (右键/Esc 取消)"
                    .to_owned()
            } else if order.type_id() == MAP_ORDER_HELPER_DEFEND_BEACON {
                "点图标注【固守集结信标】: 按住 Shift+左键可连续标点 (右键/Esc 取消)".to_owned()
            } else if order.type_id() == MAP_ORDER_PROTECT_ENTITY {
                "点击地图任意己方/友军/任务建筑或单位切换【免伤+防友军AI误伤保护】(Shift可连点，右键取消)"
                    .to_owned()
            } else if order.type_id() == MAP_ORDER_STRATEGIC_AIRDROP {
                let (planes, use_custom) = decode_strategic_airdrop_spawn_order(order);
                let mode_lbl = if use_custom {
                    "自定义编队"
                } else {
                    "默认3:1轻装师"
                };
                format!(
                    "点击战场选点【战略空降师团: {planes}架 · {mode_lbl}】(Shift可连投，右键/Esc取消)"
                )
            } else if let Some(target) = order.target_label() {
                format!(
                    "点击地图刷兵: {}x {} -> {} (右键/Esc 取消)",
                    order.count(),
                    order.type_id(),
                    target
                )
            } else {
                format!(
                    "点击地图刷兵: {}x {} (右键/Esc 取消)",
                    order.count(),
                    order.type_id()
                )
            }
        })
        .or_else(|| {
            input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .filter(|section| {
                    panel.is_open()
                        || rt
                            .simulation
                            .trainer_has_granted_or_paired_superweapon(&rt.resources.rules, section)
                })
                .map(|section| {
                    let label =
                        resolve_superweapon_label_by_id(&rt.resources.rules, strings, section);
                    format!("点击地图发射: {label} (右键取消)")
                })
        });

    let flags = rt.simulation.cheat_flags();
    if !panel.is_open() {
        panel.sync_collapsed_snapshot(
            theme,
            flags,
            active_spawn_prompt,
            viewport,
            frame_bounds,
            window_size,
            scale,
        );
        return;
    }

    let rules_hash = rt.resources.rules.simulation_config_hash();
    if panel.needs_catalog(rules_hash) {
        let catalog =
            crate::app::cheat_panel::build_spawn_catalog(&rt.resources.rules, strings.table());
        let super_catalog = crate::app::cheat_panel::build_superweapon_catalog(
            &rt.resources.rules,
            strings.table(),
        );
        panel.install_catalog(catalog, super_catalog, rules_hash);
    }

    // Throttle steady-state open-panel telemetry refresh (~2.5 Hz) while still updating
    // IMMEDIATELY on any panel click, tab switch, spawn prompt, viewport/scale change, or
    // rules change — eliminates 60Hz full-entity scans & 1,440 Vec/s armory allocations!
    let sim_bucket = rt.simulation.session().binary_frame() / 6;
    let cache_key = (
        rules_hash,
        sim_bucket,
        panel.revision(),
        panel.active_tab(),
        active_spawn_prompt.clone(),
        [window_size[0].to_bits(), window_size[1].to_bits()],
        scale.to_bits(),
    );
    let mut skip_refresh = false;
    thread_local! {
        static LAST_OPEN_SNAPSHOT_KEY: std::cell::RefCell<
            Option<(u64, u32, u64, CheatTab, Option<String>, [u32; 2], u32)>,
        > = const { std::cell::RefCell::new(None) };
        static CACHED_ARMORY_META: std::cell::RefCell<
            Option<(u64, bool, [u8; 24], Vec<(String, String)>)>,
        > = const { std::cell::RefCell::new(None) };
    }
    LAST_OPEN_SNAPSHOT_KEY.with(|slot| {
        if slot.borrow().as_ref() == Some(&cache_key) {
            skip_refresh = true;
        }
    });
    if skip_refresh {
        return;
    }

    let current_owner = rt.simulation.session().current_house();
    let credits = current_owner
        .and_then(|owner| rt.simulation.houses().get(&owner))
        .map_or(0, |house| house.economy().credits());
    let selected_units = current_owner.map_or(0, |owner| {
        rt.simulation
            .entities()
            .values()
            .filter(|e| {
                e.owner() == owner
                    && e.lifecycle.object_alive()
                    && !e.death.is_dying()
                    && e.category() != EntityCategory::Structure
                    && e.seldom.selection.is_selected()
            })
            .count()
    });
    let houses = build_house_snapshot(
        &rt.simulation,
        &rt.resources.rules,
        house_colors,
        strings,
        current_owner,
    );
    let superweapons = if panel.active_tab() == CheatTab::Superweapons {
        current_owner
            .map(|owner| build_superweapon_statuses(&rt.simulation, &rt.resources.rules, owner))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let (war_entities, war_living_ai, helper_ai_count, war_warlords) =
        rt.simulation.trainer_war_telemetry();
    let helper_ai_boost_secs = rt.simulation.trainer_helper_ai_boost_secs();
    let helper_beacon = rt.simulation.trainer_helper_beacon();
    let ai_doctrine = rt.simulation.trainer_ai_doctrine().clone();
    let army_template_summary = rt.simulation.trainer_army_template_summary();
    let protected_entity_count = rt.simulation.trainer_protected_entity_count();
    let custom_ai_squad_summary = rt.simulation.trainer_custom_ai_squad_summary();
    let commander_profile = rt.simulation.trainer_commander_profile().clone();
    let has_csf = strings.table().is_some();
    let (armory_slot_available_counts, quick_tech_units) = CACHED_ARMORY_META.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((cached_hash, cached_csf, counts, ref quick)) = *guard
            && cached_hash == rules_hash
            && cached_csf == has_csf
        {
            return (counts, quick.clone());
        }
        let mut counts = [0u8; 24];
        for (idx, armory_slot) in crate::sim::armory::ARMORY_SLOTS.iter().take(24).enumerate() {
            counts[idx] = crate::sim::armory::available_blueprints_for_slot(
                armory_slot.key,
                &rt.resources.rules,
            )
            .len() as u8;
        }
        let quick = build_quick_tech_units(&rt.resources.rules, strings.table());
        *guard = Some((rules_hash, has_csf, counts, quick.clone()));
        (counts, quick)
    });
    let enemy_portal_count = rt.simulation.trainer_enemy_summon_portal_count();
    let ai_profile_set = crate::sim::ai_doctrine::AiProfileSet::detect(&rt.resources.rules);
    panel.sync_snapshot(CheatPanelSnapshot {
        theme,
        flags,
        mass_battle_fast_render: settings.mass_battle_fast_render(),
        credits,
        selected_units,
        helper_ai_count,
        helper_ai_boost_secs,
        war_entities,
        war_living_ai,
        war_warlords,
        helper_beacon,
        ai_profile_set,
        ai_doctrine,
        army_template_summary,
        protected_entity_count,
        custom_ai_squad_summary,
        commander_profile,
        armory_slot_available_counts,
        quick_tech_units,
        enemy_portal_count,
        active_spawn_prompt,
        houses: houses.spawn_houses,
        superweapons,
        ai_computers: houses.ai_computers,
        viewport,
        frame_bounds,
        window_size,
        scale,
    });
    let synced_key = (
        rules_hash,
        sim_bucket,
        panel.revision(),
        panel.active_tab(),
        cache_key.4,
        cache_key.5,
        cache_key.6,
    );
    LAST_OPEN_SNAPSHOT_KEY.with(|slot| {
        *slot.borrow_mut() = Some(synced_key);
    });
}

fn resolve_quick_unit_label(
    obj: &crate::rules::object_type::ObjectType,
    csf: Option<&crate::assets::csf_file::CsfFile>,
) -> String {
    if let Some(csf_text) = obj
        .ui_name
        .as_deref()
        .and_then(|label| csf.and_then(|table| table.get(label)))
        .and_then(|raw| raw.lines().map(str::trim).find(|line| !line.is_empty()))
    {
        return csf_text.to_owned();
    }
    if let Some(name) = obj
        .name
        .as_deref()
        .and_then(|raw| raw.lines().map(str::trim).find(|line| !line.is_empty()))
    {
        return name.to_owned();
    }
    obj.id.clone()
}

/// Builds up to 12 `(unit_id, display_name)` quick-attach loadout buttons for
/// the active `RuleSet`: prioritizes external `profiles/*.toml` `[tuning]
/// quick_tech_units` (filtered to units present in `rules`), then stock
/// `QUICK_TECH_UNITS` present in `rules`, and finally top `BuildLimit=1`/T3
/// combat units discovered in `rules`.
fn build_quick_tech_units(
    rules: &crate::rules::ruleset::RuleSet,
    csf: Option<&crate::assets::csf_file::CsfFile>,
) -> Vec<(String, String)> {
    use crate::rules::object_type::ObjectCategory;

    let tuning = crate::sim::ai_doctrine::active_profile_tuning_for_rules(rules);
    let mut out = Vec::with_capacity(12);
    let mut seen = std::collections::HashSet::with_capacity(16);

    for &raw_id in tuning.quick_tech_units {
        if out.len() >= 12 {
            break;
        }
        let Some(obj) = rules.object(raw_id) else {
            continue;
        };
        if seen.insert(obj.id.to_ascii_uppercase()) {
            out.push((obj.id.clone(), resolve_quick_unit_label(obj, csf)));
        }
    }

    if out.len() < 12 {
        for &(stock_id, _stock_label) in &crate::app::cheat_panel::QUICK_TECH_UNITS {
            if out.len() >= 12 {
                break;
            }
            let Some(obj) = rules.object(stock_id) else {
                continue;
            };
            if seen.insert(obj.id.to_ascii_uppercase()) {
                out.push((obj.id.clone(), resolve_quick_unit_label(obj, csf)));
            }
        }
    }

    if out.len() < 12 {
        let mut candidates = Vec::new();
        for cat in [
            ObjectCategory::Vehicle,
            ObjectCategory::Infantry,
            ObjectCategory::Aircraft,
        ] {
            for id in rules.type_array_ids(cat) {
                let Some(obj) = rules.object_in_category(cat, id) else {
                    continue;
                };
                let upper = obj.id.to_ascii_uppercase();
                let has_ailock = rules
                    .base_tech_manifest()
                    .get(&upper)
                    .is_some_and(|e| e.has_ai_lock)
                    || obj.prerequisite.iter().any(|&p| {
                        matches!(
                            p,
                            crate::rules::prerequisite::Prerequisite::Building(idx)
                                if rules.building_type_at(idx).is_some_and(|bt| {
                                    bt.tech_level < 0
                                        && bt.cost <= 0
                                        && !bt.construction_yard
                                        && !bt.capturable
                                })
                        )
                    });
                let has_combat = obj.weapon_at(0).is_some()
                    || obj.weapon_at(1).is_some()
                    || obj.spawns.is_some()
                    || obj.c4;
                if seen.contains(&upper)
                    || obj.civilian
                    || obj.insignificant
                    || obj.harvester
                    || obj.deploys_into.is_some()
                    || obj.strength < 150
                    || !has_combat
                    || has_ailock
                {
                    continue;
                }
                let epic_or_t3 = (obj.build_limit == 1
                    && (obj.c4 || obj.cost >= 1200 || obj.strength >= 300))
                    || ((8..=10).contains(&obj.tech_level) && obj.cost >= 1500);
                if epic_or_t3 {
                    candidates.push(obj);
                }
            }
        }
        candidates.sort_by(|a, b| {
            (b.build_limit == 1, b.cost, b.strength)
                .cmp(&(a.build_limit == 1, a.cost, a.strength))
                .then_with(|| a.id.cmp(&b.id))
        });
        for obj in candidates {
            if out.len() >= 12 {
                break;
            }
            if seen.insert(obj.id.to_ascii_uppercase()) {
                out.push((obj.id.clone(), resolve_quick_unit_label(obj, csf)));
            }
        }
    }

    out
}

fn resolve_superweapon_label(sw: &SuperWeaponType, strings: &Strings) -> String {
    sw.ui_name
        .as_deref()
        .and_then(|key| strings.table().and_then(|csf| csf.get(key)))
        .unwrap_or(sw.id.as_str())
        .to_owned()
}

fn resolve_superweapon_label_by_id(
    rules: &crate::rules::ruleset::RuleSet,
    strings: &Strings,
    sw_id: &str,
) -> String {
    rules
        .super_weapon(sw_id)
        .map(|sw| resolve_superweapon_label(sw, strings))
        .unwrap_or_else(|| sw_id.to_owned())
}

fn build_superweapon_statuses(
    sim: &crate::sim::world::Simulation,
    rules: &crate::rules::ruleset::RuleSet,
    owner: crate::sim::intern::InternedId,
) -> Vec<SuperweaponStatusEntry> {
    superweapon_views_for_owner(sim, rules, &owner)
        .into_iter()
        .map(|view| {
            let ready = view.is_ready || view.can_fire;
            let progress_pct = if ready {
                100
            } else {
                (view.progress.clamp(0.0, 1.0) * 100.0).round() as u8
            };
            SuperweaponStatusEntry {
                id: view.display_name,
                active: true,
                ready,
                suspended: !view.is_online,
                progress_pct,
                trainer_granted: sim.trainer_has_granted_superweapon_id(view.type_id),
                stored_charges: view.stored_charges,
            }
        })
        .collect()
}

fn resolve_country_label(
    rules: &crate::rules::ruleset::RuleSet,
    strings: &Strings,
    sim: &crate::sim::world::Simulation,
    country: Option<crate::sim::intern::InternedId>,
) -> Option<String> {
    let country = sim.interner().resolve(country?);
    let (ui_key, plain) = rules.country_display_name_sources(country);
    ui_key
        .and_then(|key| strings.table().and_then(|csf| csf.get(key)))
        .or(plain)
        .map(str::to_owned)
        .or_else(|| Some(country.to_owned()))
}

/// Two tab feeds from one pass over the houses: the Spawn tab's Give-to list
/// and the AI tab's computer rows.
///
/// Both tabs share the liveness, observer and neutral/special filters and the
/// AI numbering, so the pages cannot disagree about which houses exist or how
/// they are named.
struct HouseSnapshot {
    spawn_houses: Vec<SpawnHouseEntry>,
    ai_computers: Vec<AiComputerEntry>,
}

fn build_house_snapshot(
    sim: &crate::sim::world::Simulation,
    rules: &crate::rules::ruleset::RuleSet,
    house_colors: &HouseColorMap,
    strings: &Strings,
    current_owner: Option<crate::sim::intern::InternedId>,
) -> HouseSnapshot {
    let mut local = Vec::new();
    let mut combatants = Vec::new();
    let mut neutrals = Vec::new();
    let mut ai_computers = Vec::new();
    let mut ai_counter = 0usize;
    let policy = sim.session().rule_policy();

    for house in sim.houses().in_order() {
        let id = house.name();
        if house.is_defeated() || sim.session().is_observer_house(id) {
            continue;
        }
        let key = sim.interner().resolve(id);
        if key.eq_ignore_ascii_case("Special") {
            continue;
        }
        let is_local = current_owner == Some(id);
        let is_neutral = key.eq_ignore_ascii_case("Neutral")
            || key.eq_ignore_ascii_case("Civilian")
            || key.eq_ignore_ascii_case("Passive");
        let color_idx = house_colors.get(key).copied().unwrap_or(NO_REMAP);
        let color_rgb = house_text_rgb(&rules.color_schemes, color_idx);
        let country_label = resolve_country_label(rules, strings, sim, house.country());
        let base_label = match house.ui_name() {
            HouseUiName::Handle(handle) if !handle.trim().is_empty() => handle.clone(),
            HouseUiName::Computer => {
                ai_counter += 1;
                match country_label.as_deref() {
                    Some(country) => format!("电脑 #{ai_counter} ({country})"),
                    None => format!("电脑 #{ai_counter}"),
                }
            }
            HouseUiName::Csf(csf_key) => strings
                .table()
                .and_then(|csf| csf.get(csf_key))
                .map(str::to_owned)
                .unwrap_or_else(|| key.to_owned()),
            HouseUiName::TypeName | HouseUiName::Handle(_) => {
                country_label.clone().unwrap_or_else(|| key.to_owned())
            }
        };
        let display_name = if is_local {
            match country_label.as_deref() {
                Some(country) if !base_label.eq_ignore_ascii_case(country) => {
                    format!("己方 ({country})")
                }
                _ => format!("己方 ({base_label})"),
            }
        } else {
            base_label.clone()
        };
        let entry = SpawnHouseEntry {
            house_key: key.to_owned(),
            display_name,
            color_rgb,
            is_local,
        };
        // trainer_set_ai_difficulty refuses human-controlled, passive, defeated,
        // observer and neutral/special houses, so the AI tab lists only targets
        // whose buttons can act. Defeated, observer and Special houses were
        // skipped above; the remaining conditions are checked here.
        if !is_local
            && !is_neutral
            && !house.multiplay_passive()
            && !house.is_controlled_by_human(policy)
        {
            ai_computers.push(AiComputerEntry {
                house_key: entry.house_key.clone(),
                display_name: base_label,
                color_rgb,
                difficulty: house.difficulty(),
            });
        }
        if is_local {
            local.push(entry);
        } else if is_neutral {
            neutrals.push(entry);
        } else {
            combatants.push(entry);
        }
    }
    local.extend(combatants);
    local.extend(neutrals);
    HouseSnapshot {
        spawn_houses: local,
        ai_computers,
    }
}

/// Window-pixel cursor coordinate matching the panel's draw space.
pub fn window_cursor(
    renderer: &RendererState,
    screen: &GameScreen,
    input: &MatchInputState,
) -> (f32, f32) {
    input.window_cursor_position(renderer.tactical_zoom(screen))
}

pub fn pointer_over_panel(
    renderer: &RendererState,
    screen: &GameScreen,
    input: &MatchInputState,
    panel: &CheatPanelState,
    menu_open: bool,
) -> bool {
    if !panel.admitted() || menu_open {
        return false;
    }
    if panel.is_dragging() {
        return true;
    }
    let (wx, wy) = window_cursor(renderer, screen, input);
    panel.contains_point(wx, wy)
}

/// Focused text box bounds in window pixels for OS/Android IME positioning.
pub fn ime_edit_rect(
    screen: &GameScreen,
    panel: &CheatPanelState,
    menu_open: bool,
    paused: bool,
    campaign_locked: bool,
) -> Option<RectPx> {
    if *screen != GameScreen::InGame || menu_open || paused || campaign_locked {
        return None;
    }
    let rect = panel.focused_field_rect()?;
    Some(RectPx::new(
        rect.x.round() as i32,
        rect.y.round() as i32,
        rect.w.round().max(1.0) as i32,
        rect.h.round().max(1.0) as i32,
    ))
}

/// Returns `true` only while actively dragging the Cheat Panel title bar.
pub fn pointer_moved(
    renderer: &RendererState,
    screen: &GameScreen,
    input: &MatchInputState,
    panel: &mut CheatPanelState,
    menu_open: bool,
) -> bool {
    if !panel.admitted() || menu_open {
        return false;
    }
    let (wx, wy) = window_cursor(renderer, screen, input);
    panel.pointer_moved(wx, wy)
}

pub fn pointer_button(
    renderer: &RendererState,
    screen: &GameScreen,
    sim_runtime: &SimHost,
    input: &mut MatchInputState,
    panel: &mut CheatPanelState,
    menu_open: bool,
    button: MouseButton,
    pressed: bool,
) -> bool {
    if !panel.admitted() || menu_open {
        return false;
    }
    let (wx, wy) = window_cursor(renderer, screen, input);
    let (consumed, action) = panel.pointer_button(wx, wy, button, pressed);
    if let Some(action) = action {
        handle_input_action(sim_runtime, input, panel, action);
    }
    consumed
}

pub fn mouse_wheel(
    renderer: &RendererState,
    screen: &GameScreen,
    input: &MatchInputState,
    panel: &mut CheatPanelState,
    menu_open: bool,
    lines: f32,
) -> bool {
    if !panel.is_open() || menu_open {
        return false;
    }
    let (wx, wy) = window_cursor(renderer, screen, input);
    panel.mouse_wheel(wx, wy, lines)
}

pub fn key_escape(panel: &mut CheatPanelState, menu_open: bool) -> bool {
    if menu_open {
        return false;
    }
    panel.key_escape()
}

/// One-line live summary of the AI doctrine selection for F6/F7 hotkey toasts.
fn doctrine_hotkey_summary(doc: &crate::sim::ai_doctrine::AiDoctrineState) -> String {
    format!(
        "{} · {} · {} · {}",
        doc.selected_allegiance.label_zh(),
        doc.selected_preset().name_zh,
        doc.build_mode.label_zh(),
        doc.prod_speed.label_zh()
    )
}

fn return_fund_status(build: &str, prod: &str) -> String {
    format!("已向所有存活辅助AI各拨款 +20,000 ({build} · {prod})")
}

/// Global offline trainer tactical hotkeys (usable even while the Cheat Panel
/// is collapsed, strictly gated on `panel.admitted()`).
pub fn handle_trainer_hotkey(
    panel: &mut CheatPanelState,
    code: winit::keyboard::KeyCode,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> Option<String> {
    use crate::app::cheat_panel::CheatToggle;
    use winit::keyboard::KeyCode;

    if !panel.admitted() || !panel.snapshot().flags.global_hotkeys_enabled {
        return None;
    }
    if !ctrl && !alt && !shift {
        match code {
            KeyCode::F6 => {
                let summary = doctrine_hotkey_summary(&panel.snapshot().ai_doctrine);
                panel.queue_action(CheatPanelAction::DeployHelperAiAtBase);
                return Some(format!("快捷键 [F6]: 基地旁空降 {summary}"));
            }
            KeyCode::F7 => {
                let summary = doctrine_hotkey_summary(&panel.snapshot().ai_doctrine);
                panel.queue_action(CheatPanelAction::ArmDeployHelperAiOnMap);
                return Some(format!(
                    "快捷键 [F7]: 请点击地图空降 {summary} (按住 Shift 可连续/拖拽多点投放)"
                ));
            }
            KeyCode::F8 => {
                let next_stance = (panel.snapshot().flags.helper_ai_stance + 1) % 3;
                panel.queue_action(CheatPanelAction::CycleHelperAiStance);
                return Some(format!(
                    "快捷键 [F8]: 辅助AI -> {}",
                    crate::app::cheat_panel::helper_ai_stance_label(next_stance)
                ));
            }
            KeyCode::F9 => {
                let doc = &panel.snapshot().ai_doctrine;
                let msg = format!(
                    "快捷键 [F9]: 辅助AI 拨款 +20,000 ({} · {})",
                    doc.build_mode.label_zh(),
                    doc.prod_speed.label_zh()
                );
                panel.queue_action(CheatPanelAction::Action(TrainerAction::FundHelperAi));
                return Some(msg);
            }
            KeyCode::F10 => {
                let next_on = !panel.snapshot().flags.build_on_ruins;
                let money_target = panel.snapshot().flags.money_target;
                panel.queue_action(CheatPanelAction::ToggleFlag {
                    toggle: CheatToggle::BuildOnRuins,
                    money_target,
                });
                return Some(format!(
                    "快捷键 [F10]: 废墟可建基地 -> {}",
                    if next_on { "已开启" } else { "已关闭" }
                ));
            }
            KeyCode::F11 => {
                let current = if panel.snapshot().flags.instant_build {
                    4
                } else {
                    panel.snapshot().flags.build_speed_mode
                };
                let next = (current + 1) % 5;
                panel.queue_action(CheatPanelAction::SetBuildSpeedMode(next));
                return Some(format!(
                    "快捷键 [F11]: 己方建造速度 -> {}",
                    crate::app::cheat_panel::build_speed_mode_label(next)
                ));
            }
            _ => {}
        }
    } else if ctrl && alt && !shift {
        match code {
            KeyCode::KeyT => {
                panel.queue_action(CheatPanelAction::ArmTeleportSelected);
                return Some("快捷键 [Ctrl+Alt+T]: 请点击地图瞬移选中的己方部队".to_owned());
            }
            KeyCode::KeyH => {
                panel.queue_action(CheatPanelAction::Action(TrainerAction::HealSelected));
                return Some("快捷键 [Ctrl+Alt+H]: 选中单位瞬间回满血".to_owned());
            }
            KeyCode::KeyV => {
                panel.queue_action(CheatPanelAction::Action(TrainerAction::PromoteSelected));
                return Some("快捷键 [Ctrl+Alt+V]: 选中单位晋升一级 (超限启用后可至 Lv.5)".to_owned());
            }
            KeyCode::KeyI => {
                panel.queue_action(CheatPanelAction::Action(TrainerAction::IronSelected));
                let secs = panel.snapshot().flags.effective_mut_iron_duration_secs();
                return Some(format!("快捷键 [Ctrl+Alt+I]: 选中单位施加 {secs} 秒真铁幕"));
            }
            KeyCode::KeyR => {
                panel.queue_action(CheatPanelAction::Action(TrainerAction::DraftHelperAiArmy));
                return Some("快捷键 [Ctrl+Alt+R]: 已征调所有辅助AI前线战斗部队".to_owned());
            }
            KeyCode::KeyB => {
                panel.queue_action(CheatPanelAction::Action(
                    TrainerAction::RecallSelectedToBase,
                ));
                return Some("快捷键 [Ctrl+Alt+B]: 选中部队已超时空召回基地".to_owned());
            }
            KeyCode::KeyM => {
                panel.queue_action(CheatPanelAction::AddCredits(50_000));
                return Some("快捷键 [Ctrl+Alt+M]: 己方资金 +50,000".to_owned());
            }
            KeyCode::Digit1 => {
                panel.queue_action(CheatPanelAction::ArmHelperAttackBeacon);
                return Some("快捷键 [Ctrl+Alt+1]: 请点击地图下达辅助AI【总攻信标】".to_owned());
            }
            KeyCode::Digit2 => {
                panel.queue_action(CheatPanelAction::ArmHelperDefendBeacon);
                return Some("快捷键 [Ctrl+Alt+2]: 请点击地图下达辅助AI【死守信标】".to_owned());
            }
            KeyCode::Digit3 => {
                panel.queue_action(CheatPanelAction::ClearTacticalBeacons);
                return Some("快捷键 [Ctrl+Alt+3]: 已清空全部战术信标，AI 恢复自主作战".to_owned());
            }
            KeyCode::KeyS => {
                panel.queue_action(CheatPanelAction::Action(
                    TrainerAction::HelperAiSuperweaponSalvo,
                ));
                return Some("快捷键 [Ctrl+Alt+S]: 已下令所有辅助AI发射就绪超级武器！".to_owned());
            }
            KeyCode::KeyQ => {
                panel.queue_action(CheatPanelAction::Action(TrainerAction::SelectIdleCombat));
                return Some("快捷键 [Ctrl+Alt+Q]: 已全选己方空闲战斗部队".to_owned());
            }
            KeyCode::KeyE => {
                panel.queue_action(CheatPanelAction::Action(TrainerAction::SelectAllHarvesters));
                return Some("快捷键 [Ctrl+Alt+E]: 已全选己方全部采矿车".to_owned());
            }
            _ => {}
        }
    }
    None
}

pub fn key_press_while_typing(
    sim_runtime: &SimHost,
    input: &mut MatchInputState,
    panel: &mut CheatPanelState,
    menu_open: bool,
    logical: &Key,
    text: Option<&str>,
    ctrl_or_meta: bool,
) -> bool {
    if !panel.is_typing() || menu_open {
        return false;
    }
    let (consumed, action) = panel.key_press(logical, text, ctrl_or_meta);
    if let Some(action) = action {
        handle_input_action(sim_runtime, input, panel, action);
    }
    consumed
}

pub fn toggle_open(
    screen: &GameScreen,
    facts: AdmissionFacts,
    panel: &mut CheatPanelState,
    settings: &RetailOptionsProfile,
) -> bool {
    if !admitted(screen, facts, settings) || !panel.admitted() {
        return false;
    }
    panel.toggle_open();
    true
}

/// Apply pure UI/input actions immediately from winit callbacks, and queue
/// simulation-mutating actions onto `panel` so [`service`] drains them only
/// once `SimHost` is home (never blocking a lent threaded tick or racing
/// replay-segment closure).
fn handle_input_action(
    sim_runtime: &SimHost,
    input: &mut MatchInputState,
    panel: &mut CheatPanelState,
    action: CheatPanelAction,
) {
    match action {
        CheatPanelAction::ArmMapSpawn {
            type_id,
            count,
            target_house,
            target_label,
        } => {
            let valid_id = sim_runtime
                .rules()
                .and_then(|rules| skirmish_spawn_type(rules, &type_id, count).ok())
                .map(|obj| obj.id.clone());
            let Some(resolved) = valid_id else {
                panel.set_status(tr("VERA:CheatUnit"));
                return;
            };
            input.cancel_tactical_drag();
            if input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                input.clear_targeting_mode();
                input.armed_super_weapon_building_mut().clear();
            }
            let status = match target_label.as_deref() {
                Some(label) => format!("请点击地图放置: {count}x {resolved} -> {label}"),
                None => format!("请点击地图放置: {count}x {resolved}"),
            };
            *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                resolved,
                count,
                target_house,
                target_label,
            ));
            panel.set_status(status);
        }
        CheatPanelAction::ArmDeployHelperAiOnMap => {
            input.cancel_tactical_drag();
            if input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                input.clear_targeting_mode();
                input.armed_super_weapon_building_mut().clear();
            }
            *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_DEPLOY_HELPER_AI.to_owned(),
                1,
                None,
                None,
            ));
            panel.set_status("请点击地图任意位置空降辅助AI基地车");
        }
        CheatPanelAction::ArmTeleportSelected => {
            input.cancel_tactical_drag();
            if input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                input.clear_targeting_mode();
                input.armed_super_weapon_building_mut().clear();
            }
            *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_TELEPORT_SELECTED.to_owned(),
                1,
                None,
                None,
            ));
            panel.set_status("请点击地图任意位置瞬移选中部队");
        }
        CheatPanelAction::ArmHelperAttackBeacon => {
            input.cancel_tactical_drag();
            *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_HELPER_ATTACK_BEACON.to_owned(),
                1,
                None,
                None,
            ));
            panel.set_status("请点击地图标注【对地进攻信标】(按住 Shift+左键可连续标点)");
        }
        CheatPanelAction::ArmHelperAirBeacon => {
            input.cancel_tactical_drag();
            *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_HELPER_AIR_BEACON.to_owned(),
                1,
                None,
                None,
            ));
            panel.set_status("请点击地图标注【区域制空信标】(原生防空自动护航+补防空，Shift连标)");
        }
        CheatPanelAction::ArmHelperAirStrike => {
            input.cancel_tactical_drag();
            *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_HELPER_AIR_STRIKE.to_owned(),
                1,
                None,
                None,
            ));
            panel.set_status(
                "请点击敌方地面建筑/单位/舰船【空袭斩首(特种机队)】(仅派3~5架有弹药空军点杀，不拖走地面主力)",
            );
        }
        CheatPanelAction::ArmHelperDefendBeacon => {
            input.cancel_tactical_drag();
            *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_HELPER_DEFEND_BEACON.to_owned(),
                1,
                None,
                None,
            ));
            panel.set_status("请点击地图标注【固守集结信标】(按住 Shift+左键可连续标点)");
        }
        CheatPanelAction::ArmProtectEntityOnMap => {
            input.cancel_tactical_drag();
            if input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                input.clear_targeting_mode();
                input.armed_super_weapon_building_mut().clear();
            }
            *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_PROTECT_ENTITY.to_owned(),
                1,
                None,
                None,
            ));
            panel.set_status(
                "请点击地图上的关键建筑或单位切换【免伤+防友军AI误伤保护】(按住 Shift+左键可连续点选)",
            );
        }
        CheatPanelAction::ArmStrategicAirdrop {
            plane_count,
            use_custom_squad,
        } => {
            input.cancel_tactical_drag();
            if input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                input.clear_targeting_mode();
                input.armed_super_weapon_building_mut().clear();
            }
            let order = encode_strategic_airdrop_spawn_order(plane_count, use_custom_squad);
            let (planes, use_custom) = decode_strategic_airdrop_spawn_order(&order);
            let mode_lbl = if use_custom {
                "自定义编队"
            } else {
                "默认 3:1 轻装师"
            };
            *input.skirmish_spawn_slot_mut() = Some(order);
            panel.set_status(format!(
                "请点击战场目标落点：呼叫【战略空降师团: {planes}架 · {mode_lbl}】(Shift可连投)"
            ));
        }
        CheatPanelAction::CancelMapSpawn => {
            if input.skirmish_spawn_slot_mut().take().is_some() {
                input.tactical_mouse_mut().release();
                panel.set_status("已取消刷兵放置");
            } else if input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                input.clear_targeting_mode();
                input.armed_super_weapon_building_mut().clear();
                panel.set_status("已取消超武瞄准");
            }
        }
        sim_mutating => {
            panel.queue_action(sim_mutating);
        }
    }
}

fn close_unmodified_recording(ctx: &mut CheatApplyContext<'_>) {
    if ctx
        .sim_runtime
        .home_runtime()
        .is_some_and(|runtime| !runtime.simulation.trainer_modified())
    {
        sim_tick::close_home_replay_segment_for_new_timeline(
            ctx.sim_runtime,
            ctx.match_diagnostics,
            ctx.frame_stopped,
        );
    }
}

fn apply_flags(ctx: &mut CheatApplyContext<'_>, mutate: impl FnOnce(&mut CheatFlags)) {
    close_unmodified_recording(ctx);
    let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
        return;
    };
    let mut flags = rt.simulation.cheat_flags();
    mutate(&mut flags);
    if let Err(err) = rt.simulation.set_cheat_flags(flags) {
        ctx.panel.set_status(format!("Denied: {err}"));
        return;
    }
    rt.simulation.apply_debug_tools(&rt.resources.rules);
    let applied = rt.simulation.cheat_flags();
    let reveal = rt.simulation.debug_reveal_map();
    if !ctx.spectator_map_view {
        *ctx.sandbox_full_visibility = reveal || ctx.watching_whole_map;
    }
    let mut next_snap = ctx.panel.snapshot().clone();
    next_snap.flags = applied;
    ctx.panel.sync_snapshot(next_snap);
    ctx.panel.set_status(summarize_flags(applied));
}

fn apply_action(ctx: &mut CheatApplyContext<'_>, action: CheatPanelAction) {
    if !ctx.panel.admitted() {
        return;
    }
    match action {
        CheatPanelAction::ToggleFlag {
            toggle,
            money_target,
        } => {
            apply_flags(ctx, |flags| toggle.flip(flags, money_target));
        }
        CheatPanelAction::SetDamageScale(scale) => {
            let clamped = scale.clamp(1, MAX_DAMAGE_SCALE);
            apply_flags(ctx, |flags| flags.damage_scale = clamped);
        }
        CheatPanelAction::SetMoneyTarget(target) => {
            let clamped = target.clamp(0, MAX_MONEY_TARGET);
            apply_flags(ctx, |flags| flags.money_target = clamped);
        }
        CheatPanelAction::SetAiIncomePct(pct) => {
            apply_flags(ctx, |flags| {
                flags.ai_income_pct = if pct == 100 { None } else { Some(pct) };
            });
            let eff = ctx.panel.snapshot().flags.ai_income_percent();
            ctx.panel.set_status(format!("电脑经济倍率已设为 {eff}%"));
        }
        CheatPanelAction::SetGameSpeedMode(mode) => {
            let clamped = mode.min(3);
            apply_flags(ctx, |flags| flags.game_speed_mode = clamped);
            ctx.panel.set_status(format!(
                "游戏速度已设为: {}",
                crate::app::cheat_panel::game_speed_mode_label(clamped)
            ));
        }
        CheatPanelAction::SetBuildSpeedScope(scope) => {
            let clamped = scope.min(2);
            apply_flags(ctx, |flags| flags.build_speed_scope = clamped);
            ctx.panel.set_status(format!(
                "建造加速作用域已设为: {}",
                crate::app::cheat_panel::build_speed_scope_label(clamped)
            ));
        }
        CheatPanelAction::SetRofScaleTenths(tenths) => {
            let clamped = tenths.clamp(1, 10);
            apply_flags(ctx, |flags| flags.rof_scale_tenths = clamped);
            ctx.panel.set_status(format!(
                "射速冷却倍率已设为 {}.{}x (数值越小射速越快)",
                clamped / 10,
                clamped % 10
            ));
        }
        CheatPanelAction::SetSpawnRegenMult(mode) => {
            let clamped = mode.min(4);
            apply_flags(ctx, |flags| flags.spawn_regen_mult = clamped);
            ctx.panel.set_status(format!(
                "子机/导弹重生速度已设为: {}",
                crate::app::cheat_panel::spawn_regen_mult_label(clamped)
            ));
        }
        CheatPanelAction::SetInitialVetLevel(level) => {
            let clamped = level.min(5);
            apply_flags(ctx, |flags| {
                flags.initial_vet_level = clamped;
                if clamped >= 3 {
                    flags.overcap_vet_enabled = true;
                }
            });
            ctx.panel.set_status(format!(
                "出厂初始军衔已设为: {}",
                crate::app::cheat_panel::initial_vet_level_label(clamped)
            ));
        }
        CheatPanelAction::SetHealRateMult(mode) => {
            let clamped = mode.min(4);
            apply_flags(ctx, |flags| flags.heal_rate_mult = clamped);
            ctx.panel.set_status(format!(
                "医院与维修回血倍率已设为: {}",
                crate::app::cheat_panel::heal_rate_mult_label(clamped)
            ));
        }
        CheatPanelAction::CycleSwPlayerRate => {
            apply_flags(ctx, |flags| {
                let cur = if flags.instant_superweapons {
                    5
                } else {
                    flags.sw_player_rate
                };
                let next = (cur + 1) % 6;
                flags.sw_player_rate = next;
                flags.instant_superweapons = next == 5;
            });
            let r = ctx.panel.snapshot().flags.sw_player_rate;
            ctx.panel.set_status(format!(
                "己方超级武器充能倍率: {}",
                crate::app::cheat_panel::sw_player_rate_label(r)
            ));
        }
        CheatPanelAction::CycleSwAllyRate => {
            apply_flags(ctx, |flags| {
                flags.sw_ally_rate = (flags.sw_ally_rate + 1) % 5;
            });
            let r = ctx.panel.snapshot().flags.sw_ally_rate;
            ctx.panel.set_status(format!(
                "友方AI超级武器充能倍率: {}",
                crate::app::cheat_panel::sw_ai_rate_label(r)
            ));
        }
        CheatPanelAction::CycleSwEnemyRate => {
            apply_flags(ctx, |flags| {
                flags.sw_enemy_rate = (flags.sw_enemy_rate + 1) % 5;
            });
            let r = ctx.panel.snapshot().flags.sw_enemy_rate;
            ctx.panel.set_status(format!(
                "敌方AI超级武器充能倍率: {}",
                crate::app::cheat_panel::sw_ai_rate_label(r)
            ));
        }
        CheatPanelAction::ToggleHelperAllySw => {
            apply_flags(ctx, |flags| {
                flags.sw_ally_rate = if flags.sw_ally_rate == 0 { 2 } else { 0 };
            });
            let disabled = ctx.panel.snapshot().flags.sw_ally_rate == 0;
            ctx.panel.set_status(if disabled {
                "已禁用友方/辅助AI超级武器（不再建造或发射超武）"
            } else {
                "已恢复友方/辅助AI超级武器（1x 正常充能）"
            });
        }
        CheatPanelAction::SetSwChargeCap(cap) => {
            let clamped = cap.min(99);
            apply_flags(ctx, |flags| flags.sw_charge_cap = clamped);
            ctx.panel.set_status(format!(
                "超武蓄能库上限已设为: {}",
                crate::app::cheat_panel::sw_charge_cap_label(clamped)
            ));
        }
        CheatPanelAction::SetSwFormationMode(mode) => {
            let clamped = mode.min(3);
            apply_flags(ctx, |flags| flags.sw_formation_mode = clamped);
            ctx.panel.set_status(format!(
                "Shift+左键拖动超武阵型已切为: {}",
                crate::app::cheat_panel::sw_formation_mode_label(clamped)
            ));
        }
        CheatPanelAction::SetSwFormationSpacing(spacing) => {
            let clamped = spacing.clamp(2, 16);
            apply_flags(ctx, |flags| flags.sw_formation_spacing = clamped);
            ctx.panel.set_status(format!("超武阵型落点间距已设为 {clamped} 格"));
        }
        CheatPanelAction::LoadSavedProfile => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_load_saved_profile() {
                Ok(()) => ctx.panel.set_status("已读取默认配置"),
                Err(err) => ctx.panel.set_status(format!("读取默认配置失败: {err}")),
            }
        }
        CheatPanelAction::SaveDefaultConfig => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_save_default_config() {
                Ok(()) => ctx
                    .panel
                    .set_status("已保存自定义配置快照 (commander_armory.json)，需手动点击读取生效"),
                Err(err) => ctx.panel.set_status(format!("保存配置快照失败: {err}")),
            }
        }
        CheatPanelAction::Action(trainer_action) => {
            if trainer_action == TrainerAction::PromoteSelected
                && ctx
                    .sim_runtime
                    .home_runtime()
                    .is_none_or(|rt| !rt.simulation.trainer_can_promote_selected())
            {
                ctx.panel.set_status("未选中可升级的己方单位".to_owned());
                return;
            }
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.request_trainer_action(trainer_action) {
                Ok(()) => {
                    rt.simulation.apply_debug_tools(&rt.resources.rules);
                    if trainer_action == TrainerAction::FundHelperAi {
                        let doc = &ctx.panel.snapshot().ai_doctrine;
                        let msg = return_fund_status(doc.build_mode.label_zh(), doc.prod_speed.label_zh());
                        ctx.panel.set_status(msg);
                        return;
                    }
                    let msg = match trainer_action {
                        TrainerAction::HealAll => "已将全体己方单位与建筑回满血",
                        TrainerAction::VeteranAll => "已将全体己方单位晋升三星精英",
                        TrainerAction::PromoteSelected => "已将选中单位晋升一级 (支持超限至 Lv.5 战神)",
                        TrainerAction::SuperweaponsReady => "所有超级武器已充能至 100% 就绪",
                        TrainerAction::RevealMapOnce => "已瞬间探开整张地图",
                        TrainerAction::HealSelected => "已将选中目标回满生命",
                        TrainerAction::CaptureSelected => "已将选中敌方/中立目标占为己有",
                        TrainerAction::IronSelected => "已为选中单位套上真铁幕",
                        TrainerAction::BuffSelectedHp => "已将选中目标生命超载至 3 倍",
                        TrainerAction::SellSelected => "已强制售卖选中的己方目标",
                        TrainerAction::RecallSelectedToBase => "已将选中部队超时空召回基地",
                        TrainerAction::CrateFirepowerSelected => "已为选中单位施加原生箱子【+35%火力】增益",
                        TrainerAction::CrateArmorSelected => "已为选中单位施加原生箱子【+35%装甲】增益",
                        TrainerAction::CrateSpeedSelected => "已为选中单位施加原生箱子【+25%移速】增益",
                        TrainerAction::CrateTripleSelected => "已为选中单位施加原生箱子【三连满配】增益",
                        TrainerAction::DismissAllHelperAi => "已一键遣散全部辅助AI及其建筑与部队",
                        TrainerAction::FundHelperAi => "已向所有存活辅助AI各拨款 +20,000",
                        TrainerAction::DraftHelperAiArmy => "已征调辅助AI前线战斗部队归你指挥",
                        TrainerAction::AbsorbHelperAi => "已全面接管辅助AI全部建筑与部队",
                        TrainerAction::HelperAiSuperweaponSalvo => {
                            "已触发所有辅助AI就绪超级武器协同齐射！"
                        }
                        TrainerAction::ClearHelperAiBeacon => {
                            "已取消战术信标，辅助AI恢复常规姿态作战"
                        }
                        TrainerAction::SnapshotArmyTemplate => {
                            "已记住选中编队配比，并自动开启「编队自动补兵」！"
                        }
                        TrainerAction::ClearArmyTemplate => "已清空编队配比模板",
                        TrainerAction::SelectIdleCombat => "已一键全选所有空闲己方战斗单位",
                        TrainerAction::SelectAllHarvesters => "已一键全选全部己方采矿车",
                    };
                    ctx.panel.set_status(msg);
                }
                Err(err) => {
                    ctx.panel.set_status(format!("操作被拒绝: {err}"));
                }
            }
        }
        CheatPanelAction::AddCredits(amount) => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_add_credits(amount) {
                Ok(balance) => {
                    ctx.panel
                        .set_status(format!("已增加 {amount} 资金 (当前: {balance})"));
                }
                Err(err) => {
                    ctx.panel.set_status(format!("操作被拒绝: {err}"));
                }
            }
        }
        CheatPanelAction::SetCredits(target) => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_set_credits(target) {
                Ok(balance) => {
                    let mut flags = rt.simulation.cheat_flags();
                    if flags.infinite_money {
                        flags.money_target = balance.clamp(0, MAX_MONEY_TARGET);
                        let _ = rt.simulation.set_cheat_flags(flags);
                    }
                    ctx.panel.set_status(format!("资金已设为 {balance}"));
                }
                Err(err) => {
                    ctx.panel.set_status(format!("操作被拒绝: {err}"));
                }
            }
        }
        CheatPanelAction::FireSuperweapon { sw_id } => {
            let Some((section, display_name, one_time, needs_target)) =
                ctx.sim_runtime.runtime().and_then(|rt| {
                    if !rt.simulation.trainer_available() {
                        return None;
                    }
                    let sw = trainer_superweapon_launchable(&rt.resources.rules, &sw_id)?;
                    let display_name = resolve_superweapon_label(sw, ctx.strings);
                    let one_time = !sw.pre_click && !sw.use_charge_drain;
                    let needs_target = sw
                        .action
                        .as_deref()
                        .is_some_and(|action| !action.eq_ignore_ascii_case("none"))
                        && !rt.resources.rules.super_weapon_uses_ai_targeting(&sw.id);
                    Some((sw.id.clone(), display_name, one_time, needs_target))
                })
            else {
                ctx.panel.set_status("Superweapon unavailable");
                return;
            };
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            let sw_type_id = match rt.simulation.trainer_grant_superweapon(
                &section,
                one_time,
                &rt.resources.rules,
            ) {
                Ok(id) => id,
                Err(err) => {
                    ctx.panel.set_status(format!("Denied: {err}"));
                    return;
                }
            };
            let owner_name = rt
                .simulation
                .session()
                .current_house()
                .map(|id| rt.simulation.interner().resolve(id).to_owned());
            let _ = rt;

            ctx.input.skirmish_spawn_slot_mut().take();
            ctx.input.cancel_tactical_drag();
            ctx.input.armed_super_weapon_building_mut().clear();
            ctx.sidebar_gadgets.disable_cursor_modes();
            if needs_target {
                // Deselect units just like clicking a real sidebar superweapon
                // cameo so `tactical_pointer_mode` enters `SuperWeapon` mode.
                ctx.input.replace_selection_order(Vec::new(), true);
                ctx.input.guard_zone_mut().disarm();
                if let Some(owner_name) = owner_name.as_deref() {
                    crate::app::input::commands::try_schedule_command(
                        ctx.sim_runtime,
                        ctx.match_diagnostics,
                        None,
                        owner_name,
                        crate::sim::command::Command::Select {
                            entity_ids: Vec::new(),
                            additive: false,
                        },
                    );
                }
                ctx.input.arm_super_weapon(section);
                ctx.panel.set_status(format!("请点击地图发射: {display_name}"));
            } else {
                ctx.input.clear_targeting_mode();
                if let Some(owner_name) = owner_name.as_deref() {
                    crate::app::input::commands::queue_super_weapon_click_from_building(
                        ctx.sim_runtime,
                        ctx.match_diagnostics,
                        None,
                        owner_name,
                        sw_type_id,
                        None,
                        (0, 0),
                    );
                }
                ctx.panel.set_status(format!("已发射超武: {display_name}"));
            }
        }
        CheatPanelAction::GrantSuperweapon { sw_id } => {
            let Some((section, display_name)) = ctx.sim_runtime.runtime().and_then(|rt| {
                if !rt.simulation.trainer_available() {
                    return None;
                }
                let sw = trainer_superweapon_launchable(&rt.resources.rules, &sw_id)?;
                Some((sw.id.clone(), resolve_superweapon_label(sw, ctx.strings)))
            }) else {
                ctx.panel.set_status("Superweapon unavailable");
                return;
            };
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt
                .simulation
                .trainer_grant_superweapon(&section, false, &rt.resources.rules)
            {
                Ok(_) => {
                    ctx.panel
                        .set_status(format!("已授予 {display_name} 至侧边栏 (就绪)"));
                }
                Err(err) => {
                    ctx.panel.set_status(format!("Denied: {err}"));
                }
            }
        }
        CheatPanelAction::RevokeSuperweapon { sw_id } => {
            let Some((has_grant, display_name)) = ctx.sim_runtime.runtime().map(|rt| {
                (
                    rt.simulation.trainer_has_granted_superweapon(&sw_id),
                    resolve_superweapon_label_by_id(&rt.resources.rules, ctx.strings, &sw_id),
                )
            }) else {
                return;
            };
            if !has_grant {
                ctx.panel
                    .set_status(format!("{display_name} is not trainer-granted"));
                return;
            }
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt
                .simulation
                .trainer_revoke_superweapon(&sw_id, &rt.resources.rules)
            {
                Ok(true) => {
                    let still_active =
                        is_local_superweapon_active(&rt.simulation, &rt.resources.rules, &sw_id);
                    if !still_active
                        && ctx
                            .input
                            .targeting_mode()
                            .and_then(TargetingMode::as_super_weapon)
                            .is_some_and(|armed| {
                                armed_matches_or_pairs_with(
                                    &rt.simulation,
                                    &rt.resources.rules,
                                    armed,
                                    &sw_id,
                                )
                            })
                    {
                        ctx.input.clear_targeting_mode();
                        ctx.input.armed_super_weapon_building_mut().clear();
                    }
                    if still_active {
                        ctx.panel.set_status(format!(
                            "Kept {display_name} (active from building or mission)"
                        ));
                    } else {
                        ctx.panel.set_status(format!("Removed {display_name}"));
                    }
                }
                Ok(false) => {
                    ctx.panel
                        .set_status(format!("{display_name} is not trainer-granted"));
                }
                Err(err) => {
                    ctx.panel.set_status(format!("Denied: {err}"));
                }
            }
        }
        CheatPanelAction::GrantAllSuperweapons => {
            let has_any = ctx.sim_runtime.runtime().is_some_and(|rt| {
                rt.simulation.trainer_available()
                    && rt
                        .resources
                        .rules
                        .super_weapon_order
                        .iter()
                        .any(|id| trainer_superweapon_launchable(&rt.resources.rules, id).is_some())
            });
            if !has_any {
                ctx.panel.set_status("No superweapons in active rules");
                return;
            }
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_grant_all_superweapons(&rt.resources.rules) {
                Ok(count) => {
                    ctx.panel
                        .set_status(format!("已授予全部 {count} 项超级武器至侧边栏"));
                }
                Err(err) => {
                    ctx.panel.set_status(format!("Denied: {err}"));
                }
            }
        }
        CheatPanelAction::ClearGrantedSuperweapons => {
            let has_granted = ctx
                .sim_runtime
                .runtime()
                .is_some_and(|rt| rt.simulation.has_any_trainer_granted_superweapon());
            if !has_granted {
                ctx.panel
                    .set_status("No trainer-granted superweapons to clear");
                return;
            }
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt
                .simulation
                .trainer_clear_granted_superweapons(&rt.resources.rules)
            {
                Ok(count) => {
                    if let Some(armed) = ctx
                        .input
                        .targeting_mode()
                        .and_then(TargetingMode::as_super_weapon)
                        .map(str::to_owned)
                        && !is_local_superweapon_active(
                            &rt.simulation,
                            &rt.resources.rules,
                            &armed,
                        )
                    {
                        ctx.input.clear_targeting_mode();
                        ctx.input.armed_super_weapon_building_mut().clear();
                    }
                    ctx.panel
                        .set_status(format!("Cleared {count} trainer-granted superweapon(s)"));
                }
                Err(err) => {
                    ctx.panel.set_status(format!("Denied: {err}"));
                }
            }
        }
        CheatPanelAction::SetAiDifficulty {
            house_key,
            difficulty,
        } => {
            // Earlier actions in this queue may have changed the same house
            // since the panel was drawn.
            let Some(rt) = ctx.sim_runtime.home_runtime() else {
                return;
            };
            let current = match rt.simulation.trainer_ai_difficulty(&house_key) {
                Ok(current) => current,
                Err(err) => {
                    ctx.panel.set_status(format!("Denied: {err}"));
                    return;
                }
            };
            if current == difficulty {
                ctx.panel.set_status(format!(
                    "AI {house_key}: {} already",
                    ai_difficulty_label(difficulty)
                ));
                return;
            }
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            // The entry returns the previous difficulty; report the one the player
            // just picked, which is also what the row will show.
            match rt.simulation.trainer_set_ai_difficulty(
                &house_key,
                difficulty,
                &rt.resources.rules,
            ) {
                Ok(_) => ctx.panel.set_status(format!(
                    "电脑 {house_key} 难度已切为: {}",
                    ai_difficulty_label(difficulty)
                )),
                Err(err) => ctx.panel.set_status(format!("操作被拒绝: {err}")),
            }
        }
        CheatPanelAction::ApplyMutatorPresetIronWall => {
            apply_flags(ctx, |flags| {
                flags.mut_death_iron_curtain = true;
                flags.mut_anti_mind_control = true;
                flags.mut_last_stand = true;
            });
            let f = ctx.panel.snapshot().flags;
            ctx.panel.set_status(format!(
                "已启用【钢铁长城】三件套 (范围{}格 · 时长{}秒)",
                f.effective_mut_iron_radius(),
                f.effective_mut_iron_duration_secs()
            ));
        }
        CheatPanelAction::ClearMutators => {
            apply_flags(ctx, |flags| {
                flags.mut_nuclear_surge = false;
                flags.mut_death_iron_curtain = false;
                flags.mut_anti_mind_control = false;
                flags.mut_perma_iron_curtain = false;
                flags.mut_perma_force_shield = false;
                flags.mut_stealth_army = false;
                flags.mut_last_stand = false;
                flags.mut_vampiric = false;
                flags.mut_rapid_vet = false;
                flags.mut_heroic_aura = false;
                flags.mut_thorns = false;
            });
            ctx.panel.set_status("已清空全部挑战词条");
        }
        CheatPanelAction::CycleMutatorScope => {
            apply_flags(ctx, |flags| {
                flags.mutator_scope = (flags.mutator_scope + 1) % 3;
            });
            let scope = ctx.panel.snapshot().flags.mutator_scope;
            ctx.panel.set_status(format!(
                "词条{}",
                crate::app::cheat_panel::mutator_scope_label(scope)
            ));
        }
        CheatPanelAction::SetMutIronRadius(radius) => {
            apply_flags(ctx, |flags| {
                flags.mut_iron_radius = radius;
            });
            let eff = ctx.panel.snapshot().flags.effective_mut_iron_radius();
            ctx.panel
                .set_status(format!("钢铁长城亡语铁幕波及范围已设为 {eff} 格 (1~12格)"));
        }
        CheatPanelAction::SetMutIronDurationSecs(secs) => {
            apply_flags(ctx, |flags| {
                flags.mut_iron_duration_secs = secs;
            });
            let f = ctx.panel.snapshot().flags;
            ctx.panel.set_status(format!(
                "钢铁长城铁幕时长已设为 {} 秒 ({} 帧，4~40秒)",
                f.effective_mut_iron_duration_secs(),
                f.effective_mut_iron_duration_frames()
            ));
        }
        CheatPanelAction::ArmTeleportSelected => {
            ctx.input.cancel_tactical_drag();
            *ctx.input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_TELEPORT_SELECTED.to_owned(),
                1,
                None,
                None,
            ));
            ctx.panel.set_status("请点击地图任意位置瞬移选中部队");
        }
        CheatPanelAction::ArmDeployHelperAiOnMap => {
            ctx.input.cancel_tactical_drag();
            *ctx.input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_DEPLOY_HELPER_AI.to_owned(),
                1,
                None,
                None,
            ));
            ctx.panel.set_status("请点击地图任意位置空降辅助AI基地车");
        }
        CheatPanelAction::DeployHelperAiAtBase => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            let doc = rt.simulation.trainer_ai_doctrine().clone();
            let preset_name = doc.selected_preset().name_zh;
            match rt.simulation.trainer_spawn_dynamic_ai_at_cell(
                None,
                doc.selected_allegiance,
                doc.selected_side,
                Some(&doc.selected_doctrine_id),
                &rt.resources.rules,
            ) {
                Ok((house_key, mcv_type)) => {
                    assign_helper_ai_color(ctx.house_colors, &rt.resources.rules, &house_key);
                    ctx.panel.set_status(format!(
                        "已空降【{}】({house_key} / {mcv_type}) | 预设: {preset_name} | {} · {}",
                        doc.selected_allegiance.label_zh(),
                        doc.build_mode.short_label_zh(),
                        doc.prod_speed.label_zh(),
                    ));
                }
                Err(err) => ctx.panel.set_status(format!("投放动态AI失败: {err}")),
            }
        }
        CheatPanelAction::DismissAllDynamicAis => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt
                .simulation
                .trainer_dismiss_all_dynamic_ais(&rt.resources.rules)
            {
                Ok(n) => ctx
                    .panel
                    .set_status(format!("已一键遣散全部 {n} 家动态AI及其建筑与部队")),
                Err(err) => ctx.panel.set_status(format!("遣散动态AI失败: {err}")),
            }
        }
        CheatPanelAction::CycleHelperAiStance => {
            apply_flags(ctx, |flags| {
                flags.helper_ai_stance = (flags.helper_ai_stance + 1) % 3;
            });
            let stance = ctx.panel.snapshot().flags.helper_ai_stance;
            ctx.panel.set_status(format!(
                "辅助AI{}",
                crate::app::cheat_panel::helper_ai_stance_label(stance)
            ));
        }
        CheatPanelAction::AiSetAllegiance(allegiance) => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt
                .simulation
                .trainer_update_ai_doctrine(|d| d.selected_allegiance = allegiance)
                .is_ok()
            {
                ctx.panel
                    .set_status(format!("动态AI投放归属已切为: {}", allegiance.label_zh()));
            }
        }
        CheatPanelAction::AiSelectSide(side) => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            let set = crate::sim::ai_doctrine::AiProfileSet::detect(&rt.resources.rules);
            if let Ok(preset_name) = rt.simulation.trainer_update_ai_doctrine(|d| {
                d.select_side_in_set(side, set);
                d.selected_preset().name_zh
            }) {
                ctx.panel.set_status(format!(
                    "AI阵营已切为【{}】· 默认战术: {preset_name}",
                    crate::sim::ai_doctrine::side_name_zh_for_set(side, set)
                ));
            }
        }
        CheatPanelAction::AiSelectDoctrine(id) => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(preset_name) = rt.simulation.trainer_update_ai_doctrine(|d| {
                d.select_doctrine(&id);
                d.selected_preset().name_zh
            }) {
                ctx.panel
                    .set_status(format!("已选中 AI 性格预设: 【{preset_name}】"));
            }
        }
        CheatPanelAction::AiSetBuildMode(mode) => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt
                .simulation
                .trainer_update_ai_doctrine(|d| d.build_mode = mode)
                .is_ok()
            {
                ctx.panel
                    .set_status(format!("AI 建设模式已切为: 【{}】", mode.label_zh()));
            }
        }
        CheatPanelAction::AiSetProdSpeed(speed) => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            let paired_mode = speed.default_build_mode();
            if rt
                .simulation
                .trainer_update_ai_doctrine(|d| {
                    d.prod_speed = speed;
                    d.build_mode = paired_mode;
                })
                .is_ok()
            {
                ctx.panel.set_status(format!(
                    "AI 强度预设已切为: 【{}】（建设模式联动: {}）",
                    speed.label_zh(),
                    paired_mode.short_label_zh()
                ));
            }
        }
        CheatPanelAction::AiToggleFighterAa => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(on) = rt.simulation.trainer_update_ai_doctrine(|d| {
                d.allow_ai_fighter_aa = !d.allow_ai_fighter_aa;
                d.allow_ai_fighter_aa
            }) {
                ctx.panel.set_status(if on {
                    "已开启【允许AI战机对空】：AI 制空战机将主动拦截敌方空军"
                } else {
                    "已关闭【允许AI战机对空】"
                });
            }
        }
        CheatPanelAction::AiToggleUnitCap => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(on) = rt.simulation.trainer_update_ai_doctrine(|d| {
                d.enforce_unit_cap = !d.enforce_unit_cap;
                d.enforce_unit_cap
            }) {
                ctx.panel.set_status(if on {
                    "已开启【AI兵力上限(防卡)】：各家 AI 独立按档位单家限额防卡顿（无共享总上限，互不饿死）"
                } else {
                    "已关闭【AI兵力上限】：完全取消兵力上限，各家 AI 有钱即持续出兵"
                });
            }
        }
        CheatPanelAction::AiSetScriptProfile(profile) => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt
                .simulation
                .trainer_update_ai_doctrine(|d| d.script_profile = profile)
                .is_ok()
            {
                ctx.panel
                    .set_status(format!("AI 运行脚本已切为: 【{}】", profile.label_zh()));
            }
        }
        CheatPanelAction::AiToggleFighterAaBoost => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(on) = rt.simulation.trainer_update_ai_doctrine(|d| {
                d.fighter_aa_boost = !d.fighter_aa_boost;
                d.fighter_aa_boost
            }) {
                ctx.panel.set_status(if on {
                    "已开启【战机对空拦截增强】：战机将主动升空拦截轰炸机/基洛夫并巡逻制空信标！"
                } else {
                    "已关闭【战机对空拦截增强】"
                });
            }
        }
        CheatPanelAction::ArmHelperAttackBeacon => {
            ctx.input.cancel_tactical_drag();
            *ctx.input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_HELPER_ATTACK_BEACON.to_owned(),
                1,
                None,
                None,
            ));
            ctx.panel
                .set_status("请点击地图标注【对地进攻信标】(按住 Shift+左键可连续标点)");
        }
        CheatPanelAction::ArmHelperAirBeacon => {
            ctx.input.cancel_tactical_drag();
            *ctx.input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_HELPER_AIR_BEACON.to_owned(),
                1,
                None,
                None,
            ));
            ctx.panel
                .set_status("请点击地图标注【区域制空信标】(原生防空自动护航+补防空，Shift连标)");
        }
        CheatPanelAction::ArmHelperAirStrike => {
            ctx.input.cancel_tactical_drag();
            *ctx.input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_HELPER_AIR_STRIKE.to_owned(),
                1,
                None,
                None,
            ));
            ctx.panel.set_status(
                "请点击敌方地面建筑/单位/舰船【空袭斩首(特种机队)】(仅派3~5架有弹药空军点杀，不拖走地面主力)",
            );
        }
        CheatPanelAction::ArmHelperDefendBeacon => {
            ctx.input.cancel_tactical_drag();
            *ctx.input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_HELPER_DEFEND_BEACON.to_owned(),
                1,
                None,
                None,
            ));
            ctx.panel
                .set_status("请点击地图标注【固守集结信标】(按住 Shift+左键可连续标点)");
        }
        CheatPanelAction::RemoveTacticalBeacon(id) => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt.simulation.trainer_remove_tactical_beacon(id).is_ok() {
                ctx.panel.set_status(format!("已撤销战术信标 #{id}"));
            }
        }
        CheatPanelAction::ClearTacticalBeacons => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt.simulation.trainer_clear_tactical_beacons().is_ok() {
                ctx.panel
                    .set_status("已清空全部战术信标，AI 立即脱离旧任务恢复自主作战");
            }
        }
        CheatPanelAction::AiHelperAllOutAttack => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt
                .simulation
                .trainer_helper_all_out_attack(&rt.resources.rules)
            {
                Ok(0) => {
                    ctx.panel
                        .set_status("当前暂无可调度的友军 AI 战斗单位（请先投放友军 AI）");
                }
                Ok(n) => {
                    ctx.panel.set_status(format!(
                        "全军出击！已解绑并调度 {n} 个友军战斗单位按对地/对空分工发起总攻"
                    ));
                }
                Err(_) => {
                    ctx.panel.set_status("全军出击仅在单人离线对局可用");
                }
            }
        }
        CheatPanelAction::SetBuildSpeedMode(mode) => {
            let clamped = mode.min(4);
            apply_flags(ctx, |flags| {
                flags.build_speed_mode = clamped;
                flags.instant_build = clamped == 4;
            });
            ctx.panel.set_status(format!(
                "己方建造速度已设为: {}",
                crate::app::cheat_panel::build_speed_mode_label(clamped)
            ));
        }
        CheatPanelAction::TechPresetCycle => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(next) = rt.simulation.trainer_update_commander_profile(|p| {
                p.tech.preset = p.tech.preset.next();
                p.tech.preset
            }) {
                ctx.panel.set_status(format!(
                    "科技配装预设已切换为【{}】(已保存，走正常科技树)",
                    next.label()
                ));
            }
        }
        CheatPanelAction::TechToggleBypassMapLock => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(on) = rt.simulation.trainer_update_commander_profile(|p| {
                p.tech.bypass_map_tech_lock = !p.tech.bypass_map_tech_lock;
                p.tech.bypass_map_tech_lock
            }) {
                ctx.panel.set_status(if on {
                    "已开启【穿透战役地图锁科技】：自动按基础规则配置恢复被地图锁死的科技与建造上限"
                } else {
                    "已关闭【穿透战役地图锁科技】"
                });
            }
        }
        CheatPanelAction::TechToggleSwFallback => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(on) = rt.simulation.trainer_update_commander_profile(|p| {
                p.tech.bypass_map_sw_fallback = !p.tech.bypass_map_sw_fallback;
                p.tech.bypass_map_sw_fallback
            }) {
                ctx.panel.set_status(if on {
                    "已开启【T3防锁替代超武】：攀至T3高科自动解锁本阵营标志超武，无视地图锁超武"
                } else {
                    "已关闭【T3防锁替代超武】"
                });
            }
        }
        CheatPanelAction::TechToggleIgnorePrereq => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(on) = rt.simulation.trainer_update_commander_profile(|p| {
                p.tech.ignore_prerequisites = !p.tech.ignore_prerequisites;
                p.tech.ignore_prerequisites
            }) {
                ctx.panel.set_status(if on {
                    "已开启【忽略前置建筑】：配装与预设单位可直接跳过高科前置建造"
                } else {
                    "已恢复【正常攀科技树】：配装与预设单位按 T1/T2/T3 建筑自然解锁"
                });
            }
        }
        CheatPanelAction::TechToggleCustomUnit(unit_id) => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok((added, count)) = rt.simulation.trainer_update_commander_profile(|p| {
                let added = p.tech.toggle_custom_unit(&unit_id);
                (added, p.tech.custom_units.len())
            }) {
                ctx.panel.set_status(if added {
                    format!("已将 [{unit_id}] 加入个人科技配装 (共 {count} 项，按科技等级自动解锁)！")
                } else {
                    format!("已将 [{unit_id}] 移出个人科技配装 (剩余 {count} 项)")
                });
            }
        }
        CheatPanelAction::TechClearCustomUnits => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt
                .simulation
                .trainer_update_commander_profile(|p| p.tech.custom_units.clear())
                .is_ok()
            {
                ctx.panel.set_status("已清空全部自定义附加科技单位");
            }
        }
        CheatPanelAction::ArmoryToggleSandbox => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(on) = rt.simulation.trainer_update_commander_profile(|p| {
                p.armory.sandbox_unlock_all = !p.armory.sandbox_unlock_all;
                p.armory.sandbox_unlock_all
            }) {
                ctx.panel.set_status(if on {
                    "军械库【沙盒直通】已开启：可零门槛自由切换全部科技分支与兵种升级！"
                } else {
                    "军械库【沙盒直通】已关闭：回归成就赚研发点养成模式"
                });
            }
        }
        CheatPanelAction::ArmoryCycleSlot(slot_key) => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt
                .simulation
                .trainer_cycle_armory_slot(&slot_key, &rt.resources.rules)
            {
                Ok(Some(bp)) => ctx.panel.set_status(format!(
                    "军械库槽位已替换为【{}】({} | 已保存，立即生效)",
                    bp.name_zh, bp.summary_zh
                )),
                Ok(None) => ctx
                    .panel
                    .set_status("该兵种槽位已恢复为原版默认单位"),
                Err(msg) => ctx.panel.set_status(msg),
            }
        }
        CheatPanelAction::ArmoryResetSlot(slot_key) => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt
                .simulation
                .trainer_select_armory_slot(&slot_key, None)
            {
                Ok(_) => ctx.panel.set_status("已将该槽位还原为原版默认单位 (研发点已返还)"),
                Err(msg) => ctx.panel.set_status(msg),
            }
        }
        CheatPanelAction::ArmoryTogglePerk(perk) => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok(res) = rt
                .simulation
                .trainer_update_commander_profile(|p| p.armory.toggle_perk(perk))
            {
                match res {
                    Ok(on) => ctx.panel.set_status(if on {
                        "军械库兵种科技升级已激活并永久保存！"
                    } else {
                        "已卸下该项军械库兵种升级（研发点已返还）"
                    }),
                    Err(msg) => ctx.panel.set_status(msg),
                }
            }
        }
        CheatPanelAction::EnemyMutToggle(idx) => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if let Ok((name, on)) = rt.simulation.trainer_update_commander_profile(|p| {
                let m = &mut p.enemy_mutations;
                match idx {
                    0 => {
                        m.enemy_armor_boost = !m.enemy_armor_boost;
                        ("敌军重甲 (+50%耐久)", m.enemy_armor_boost)
                    }
                    1 => {
                        m.enemy_damage_boost = !m.enemy_damage_boost;
                        ("敌军狂暴 (+50%火力)", m.enemy_damage_boost)
                    }
                    2 => {
                        m.enemy_regen = !m.enemy_regen;
                        ("敌军再生 (持续回血)", m.enemy_regen)
                    }
                    3 => {
                        m.enemy_death_iron = !m.enemy_death_iron;
                        ("敌军钢铁长城 (亡语铁幕)", m.enemy_death_iron)
                    }
                    4 => {
                        m.enemy_summon_portals = !m.enemy_summon_portals;
                        ("敌方建造【召唤平台】刷兵", m.enemy_summon_portals)
                    }
                    5 => {
                        m.enemy_sw_mutation = !m.enemy_sw_mutation;
                        ("敌方超武突变", m.enemy_sw_mutation)
                    }
                    6 => {
                        m.enemy_epic_units = !m.enemy_epic_units;
                        ("敌方史诗/跨阵营出兵", m.enemy_epic_units)
                    }
                    7 => {
                        m.enemy_hyper_expand = !m.enemy_hyper_expand;
                        ("战役AI进化(动态暴铺)", m.enemy_hyper_expand)
                    }
                    8 => {
                        m.avenger = !m.avenger;
                        ("复仇战士 (亡语狂暴光环)", m.avenger)
                    }
                    9 => {
                        m.transmutation = !m.transmutation;
                        ("基因裂变 (击杀进化高阶)", m.transmutation)
                    }
                    _ => {
                        m.tower_rush = !m.tower_rush;
                        ("前线空投炮塔 (空投防塔)", m.tower_rush)
                    }
                }
            }) {
                ctx.panel.set_status(format!(
                    "敌方突变【{name}】已{}",
                    if on { "开启！" } else { "关闭" }
                ));
            }
        }
        CheatPanelAction::EnemyMutClearAll => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt
                .simulation
                .trainer_update_commander_profile(|p| {
                    p.enemy_mutations = crate::sim::armory::EnemyMutationFlags::default();
                })
                .is_ok()
            {
                ctx.panel.set_status("已清空全部敌方AI突变因子");
            }
        }
        CheatPanelAction::EnemyMutPresetPortals => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt
                .simulation
                .trainer_update_commander_profile(|p| {
                    p.enemy_mutations.enemy_summon_portals = true;
                    p.enemy_mutations.enemy_epic_units = true;
                    p.enemy_mutations.enemy_armor_boost = true;
                })
                .is_ok()
            {
                ctx.panel.set_status(
                    "已开启【虚空召唤突变】：敌军将自动建造召唤平台并周期刷出精英突击队！",
                );
            }
        }
        CheatPanelAction::EnemyMutPresetHell => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            if rt
                .simulation
                .trainer_update_commander_profile(|p| {
                    p.enemy_mutations = crate::sim::armory::EnemyMutationFlags {
                        enemy_armor_boost: true,
                        enemy_damage_boost: true,
                        enemy_regen: true,
                        enemy_death_iron: true,
                        enemy_summon_portals: true,
                        enemy_sw_mutation: true,
                        enemy_epic_units: true,
                        enemy_hyper_expand: true,
                        avenger: true,
                        transmutation: true,
                        tower_rush: true,
                    };
                })
                .is_ok()
            {
                ctx.panel.set_status("⚠ 已开启【地狱全突变】：11项敌方战斗与建筑突变全部生效 (RP倍率 3.0x)！");
            }
        }
        CheatPanelAction::ToggleProtectSelected => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_toggle_protect_selected() {
                Ok((0, _, total)) => {
                    ctx.panel.set_status(format!(
                        "当前未选中单位/建筑（如需保护不可选中的友军/任务建筑，请点【点图保护目标】；已保护 {total} 个）"
                    ));
                }
                Ok((affected, true, total)) => {
                    ctx.panel.set_status(format!(
                        "已为 {affected} 个选中目标开启【免伤+防友军AI误伤保护】（当前共保护 {total} 个目标）"
                    ));
                }
                Ok((affected, false, total)) => {
                    ctx.panel.set_status(format!(
                        "已解除 {affected} 个选中目标的免伤保护（剩余保护 {total} 个目标）"
                    ));
                }
                Err(err) => ctx.panel.set_status(format!("操作被拒绝: {err}")),
            }
        }
        CheatPanelAction::ArmProtectEntityOnMap => {
            ctx.input.cancel_tactical_drag();
            *ctx.input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                MAP_ORDER_PROTECT_ENTITY.to_owned(),
                1,
                None,
                None,
            ));
            ctx.panel.set_status(
                "请点击地图上的关键建筑或单位切换【免伤+防友军AI误伤保护】(按住 Shift+左键可连续点选)",
            );
        }
        CheatPanelAction::ClearProtectedEntities => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_clear_protected_entities() {
                Ok(n) => ctx
                    .panel
                    .set_status(format!("已清空全部 {n} 个受保护目标")),
                Err(err) => ctx.panel.set_status(format!("操作被拒绝: {err}")),
            }
        }
        CheatPanelAction::RecordCustomAiSquad => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt
                .simulation
                .trainer_record_selected_as_ai_squad(&rt.resources.rules)
            {
                Ok(0) => ctx
                    .panel
                    .set_status("未选中可录制的战斗单位（请先框选一队作战部队再点录制）"),
                Ok(n) => {
                    let summary = rt.simulation.trainer_custom_ai_squad_summary();
                    ctx.panel.set_status(format!(
                        "已录制 {n} 个选中单位为辅助AI自定义编队 ({summary})"
                    ));
                }
                Err(err) => ctx.panel.set_status(format!("录制AI编队失败: {err}")),
            }
        }
        CheatPanelAction::ClearCustomAiSquad => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_clear_custom_ai_squad() {
                Ok(n) => ctx.panel.set_status(format!(
                    "已清空辅助AI自定义编队（共移除 {n} 类兵种配比，恢复按战术预设出兵）"
                )),
                Err(err) => ctx.panel.set_status(format!("操作被拒绝: {err}")),
            }
        }
        CheatPanelAction::ArmStrategicAirdrop {
            plane_count,
            use_custom_squad,
        } => {
            ctx.input.cancel_tactical_drag();
            if ctx
                .input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                ctx.input.clear_targeting_mode();
                ctx.input.armed_super_weapon_building_mut().clear();
            }
            let order = encode_strategic_airdrop_spawn_order(plane_count, use_custom_squad);
            let (planes, use_custom) = decode_strategic_airdrop_spawn_order(&order);
            let mode_lbl = if use_custom {
                "自定义编队"
            } else {
                "默认 3:1 轻装师"
            };
            *ctx.input.skirmish_spawn_slot_mut() = Some(order);
            ctx.panel.set_status(format!(
                "请点击战场目标落点：呼叫【战略空降师团: {planes}架 · {mode_lbl}】(Shift可连投)"
            ));
        }
        CheatPanelAction::LaunchStrategicAirdropCameraCenter {
            plane_count,
            use_custom_squad,
        } => {
            let planes = if plane_count == 8 { 8 } else { 10 };
            let target_cell = ctx.camera_center_cell;
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            let mode_lbl = if use_custom_squad {
                "自定义编队"
            } else {
                "默认 3:1 轻装师"
            };
            match rt.simulation.trainer_launch_strategic_airdrop(
                planes,
                use_custom_squad,
                target_cell,
                &rt.resources.rules,
            ) {
                Ok(0) => ctx.panel.set_status(format!(
                    "镜头中心 ({}, {}) 附近无可用陆地落点或当前规则无运输机",
                    target_cell.0, target_cell.1
                )),
                Ok(spawned_planes) => ctx.panel.set_status(format!(
                    "【战略空降师团】已向镜头中心 ({}, {}) 呼入 {spawned_planes} 架运输机梯队 ({mode_lbl})！",
                    target_cell.0, target_cell.1
                )),
                Err(err) => ctx
                    .panel
                    .set_status(format!("呼叫战略空降师团被拒绝: {err}")),
            }
        }
        CheatPanelAction::InstantWinMatch => {
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            match rt.simulation.trainer_instant_win_match(&rt.resources.rules) {
                Ok(true) => ctx
                    .panel
                    .set_status("已触发单机一键通关：本局立即结算胜利！"),
                Ok(false) => ctx
                    .panel
                    .set_status("当前会话状态无法结算一键通关"),
                Err(err) => ctx.panel.set_status(format!("一键通关被拒绝: {err}")),
            }
        }
        CheatPanelAction::ArmMapSpawn {
            type_id,
            count,
            target_house,
            target_label,
        } => {
            let valid_id = ctx
                .sim_runtime
                .rules()
                .and_then(|rules| skirmish_spawn_type(rules, &type_id, count).ok())
                .map(|obj| obj.id.clone());
            let Some(resolved) = valid_id else {
                ctx.panel.set_status(tr("VERA:CheatUnit"));
                return;
            };
            ctx.input.cancel_tactical_drag();
            if ctx
                .input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                ctx.input.clear_targeting_mode();
                ctx.input.armed_super_weapon_building_mut().clear();
            }
            let status = match target_label.as_deref() {
                Some(label) => format!("Click map: {count}x {resolved} -> {label}"),
                None => format!("Click map to place {count}x {resolved}"),
            };
            *ctx.input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new_for_house(
                resolved,
                count,
                target_house,
                target_label,
            ));
            ctx.panel.set_status(status);
        }
        CheatPanelAction::SpawnAtBase {
            type_id,
            count,
            target_house,
            target_label,
        } => {
            // Pre-validate read-only so rejected spawns (e.g. Neutral with no
            // base) do not terminate replay recording or take a write lock.
            if let Some(rt) = ctx.sim_runtime.runtime()
                && let Err(err) = rt.simulation.can_trainer_spawn_units(
                    &type_id,
                    count,
                    None,
                    target_house.as_deref(),
                    &rt.resources.rules,
                )
            {
                ctx.panel.set_status(format_spawn_result(Err(err)));
                return;
            }
            close_unmodified_recording(ctx);
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            let result = rt.simulation.trainer_spawn_units(
                &type_id,
                count,
                None,
                target_house.as_deref(),
                &rt.resources.rules,
            );
            let status = match (&result, target_label.as_deref()) {
                (
                    Ok(CheatEffect::Spawned {
                        placed,
                        requested,
                        type_id,
                    }),
                    Some(label),
                ) => format!("Spawned {placed}/{requested} {type_id} for {label}"),
                _ => format_spawn_result(result),
            };
            ctx.panel.set_status(status);
        }
        CheatPanelAction::CancelMapSpawn => {
            if ctx.input.skirmish_spawn_slot_mut().take().is_some() {
                ctx.input.tactical_mouse_mut().release();
                ctx.panel.set_status("已取消地图点选");
            } else if ctx
                .input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .is_some()
            {
                ctx.input.clear_targeting_mode();
                ctx.input.armed_super_weapon_building_mut().clear();
                ctx.panel.set_status("已取消超武瞄准");
            }
        }
        CheatPanelAction::ToggleMassBattleFastRender => {
            let next = !ctx.panel.snapshot().mass_battle_fast_render;
            ctx.panel.set_pending_mass_battle_fast_render(next);
            ctx.panel.set_status(if next {
                "千军万马极速渲染: 已开启（合并重叠阴影/烟雾/粒子至单通道）"
            } else {
                "千军万马极速渲染: 已关闭（恢复原生逐像素精确合成）"
            });
        }
        CheatPanelAction::ResetAll => {
            let Some(rt) = ctx.sim_runtime.write_sim(SimWrite::Debug) else {
                return;
            };
            let _ = rt.simulation.set_cheat_flags(CheatFlags::default());
            let _ = rt
                .simulation
                .trainer_clear_granted_superweapons(&rt.resources.rules);
            rt.simulation.apply_debug_tools(&rt.resources.rules);
            if !ctx.spectator_map_view {
                *ctx.sandbox_full_visibility = ctx.watching_whole_map;
            }
            *ctx.input.skirmish_spawn_slot_mut() = None;
            if let Some(armed) = ctx
                .input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon)
                .map(str::to_owned)
                && !is_local_superweapon_active(&rt.simulation, &rt.resources.rules, &armed)
            {
                ctx.input.clear_targeting_mode();
                ctx.input.armed_super_weapon_building_mut().clear();
            }
            ctx.panel
                .set_status("已重置全部修改项、词条、微操与授予超武");
        }
    }
}

fn is_local_superweapon_active(
    sim: &crate::sim::world::Simulation,
    rules: &crate::rules::ruleset::RuleSet,
    sw_id: &str,
) -> bool {
    let Some(owner) = sim.session().current_house() else {
        return false;
    };
    let target_id = if let Some(sw) = rules.super_weapon(sw_id)
        && sw.post_click
    {
        let Some(pre_id) = sim.paired_pre_click_superweapon(rules, owner, sw) else {
            return false;
        };
        pre_id
    } else {
        let Some(type_id) = sim.interner().get(sw_id) else {
            return false;
        };
        type_id
    };
    sim.super_weapons()
        .get(&owner)
        .and_then(|weapons| weapons.get(&target_id))
        .is_some_and(|instance| instance.is_active())
}

fn armed_matches_or_pairs_with(
    sim: &crate::sim::world::Simulation,
    rules: &crate::rules::ruleset::RuleSet,
    armed: &str,
    sw_id: &str,
) -> bool {
    if armed.eq_ignore_ascii_case(sw_id) {
        return true;
    }
    let Some(owner) = sim.session().current_house() else {
        return false;
    };
    let Some(armed_sw) = rules.super_weapon(armed) else {
        return false;
    };
    sim.paired_pre_click_superweapon(rules, owner, armed_sw)
        .is_some_and(|pre_id| sim.interner().resolve(pre_id).eq_ignore_ascii_case(sw_id))
}

fn summarize_flags(flags: CheatFlags) -> String {
    let mut active = Vec::new();
    if flags.infinite_power {
        active.push("无限电力");
    }
    if flags.instant_build {
        active.push("0秒极速建造");
    } else if flags.build_speed_mode > 0 {
        active.push(crate::app::cheat_panel::build_speed_mode_label(
            flags.build_speed_mode,
        ));
    }
    if flags.chrono_factory_exit {
        active.push("超时空出厂");
    }
    if flags.build_on_ruins {
        active.push("废墟可建");
    }
    if flags.build_anywhere {
        active.push("随处建造");
    }
    if flags.ignore_build_limit {
        active.push("无视建造上限");
    }
    if flags.reveal_map {
        active.push("地图全开");
    }
    if flags.game_speed_mode != 1 {
        active.push(crate::app::cheat_panel::game_speed_mode_label(
            flags.game_speed_mode,
        ));
    }
    if flags.air_no_reload {
        active.push("空军免返航");
    }
    if flags.effective_rof_scale_tenths() < 10 {
        active.push("射速加速");
    }
    if flags.spawn_regen_mult > 0 {
        active.push("子机加速重生");
    }
    if flags.overcap_vet_enabled {
        active.push("超限晋升Lv.5");
    }
    if flags.initial_vet_level > 0 {
        active.push(crate::app::cheat_panel::initial_vet_level_label(
            flags.initial_vet_level,
        ));
    }
    if flags.heal_rate_mult > 0 {
        active.push("维修回血加速");
    }
    if flags.spawn_inherit_rank {
        active.push("刷兵继承军衔");
    }
    if flags.one_hit_kill {
        active.push("一击必杀");
    }
    if flags.sw_player_rate != 1 || flags.instant_superweapons {
        active.push("己方超武调速");
    }
    if flags.sw_ally_rate == 0 {
        active.push("友方超武禁用");
    }
    if flags.sw_enemy_rate == 0 {
        active.push("敌方超武禁用");
    }
    if flags.sw_charge_cap > 0 {
        active.push("超武蓄能库");
    }
    if flags.auto_repeat_prod {
        active.push("产线自动循环");
    }
    if flags.auto_repair_buildings || flags.auto_repair_units {
        active.push("自动维修回血");
    }
    if flags.any_mutator_active() {
        active.push("挑战词条");
    }
    if flags.micro_enabled {
        active.push("微操副驾");
    }
    if flags.ai_income_pct.is_some() {
        active.push("电脑经济倍率");
    }
    if !flags.global_hotkeys_enabled {
        active.push("全局热键已关");
    }
    if flags.clean_recording_mode {
        active.push("纯净录屏");
    }
    if flags.damage_scale > 1 {
        let mut msg = format!("火力 {}x", flags.damage_scale);
        if !active.is_empty() {
            msg.push_str(" | ");
            msg.push_str(&active.join("、"));
        }
        return msg;
    }
    if active.is_empty() {
        "所有开关已默认".to_owned()
    } else {
        format!("当前生效: {}", active.join("、"))
    }
}

pub fn format_spawn_result(result: Result<CheatEffect, &'static str>) -> String {
    match result {
        Ok(CheatEffect::Spawned {
            placed,
            requested,
            type_id,
        }) => tr_fill(
            "VERA:CheatSpawn",
            &[("placed", &placed), ("count", &requested), ("unit", &type_id)],
        ),
        Ok(CheatEffect::Money(amount)) => tr_fill("VERA:CheatMoney", &[("amount", &amount)]),
        Ok(CheatEffect::SpySat) => tr("VERA:CheatSpySat"),
        Err(key) => tr(key),
    }
}

#[cfg(all(test, tests_app_input_d_z))]
mod tests {
    use super::*;

    fn base_facts() -> AdmissionFacts {
        AdmissionFacts {
            session_mode: SessionMode::Skirmish,
            live_network_active: false,
            replay_playback: false,
            watching_active: false,
            frame_stopped: false,
            scenario_exiting: false,
        }
    }

    #[test]
    fn session_context_admits_only_offline_skirmish_and_campaign() {
        let base = base_facts();
        for mode in [SessionMode::Skirmish, SessionMode::Campaign] {
            let facts = AdmissionFacts {
                session_mode: mode,
                ..base
            };
            assert_eq!(
                session_context(&GameScreen::InGame, facts, true, false),
                DebugSessionContext::Offline
            );
            assert_eq!(
                session_context(&GameScreen::InGame, facts, false, true),
                DebugSessionContext::Offline
            );
            assert_eq!(
                session_context(&GameScreen::InGame, facts, false, false),
                DebugSessionContext::Disabled
            );
            assert_eq!(
                session_context(
                    &GameScreen::InGame,
                    AdmissionFacts {
                        frame_stopped: true,
                        ..facts
                    },
                    false,
                    true,
                ),
                DebugSessionContext::Disabled
            );
            assert_eq!(
                session_context(
                    &GameScreen::InGame,
                    AdmissionFacts {
                        watching_active: true,
                        ..facts
                    },
                    false,
                    true,
                ),
                DebugSessionContext::Disabled
            );
            assert_eq!(
                session_context(
                    &GameScreen::InGame,
                    AdmissionFacts {
                        live_network_active: true,
                        ..facts
                    },
                    true,
                    true,
                ),
                DebugSessionContext::Network
            );
            assert_eq!(
                session_context(
                    &GameScreen::InGame,
                    AdmissionFacts {
                        replay_playback: true,
                        ..facts
                    },
                    true,
                    true,
                ),
                DebugSessionContext::Replay
            );
        }
        for mode in [SessionMode::Lan, SessionMode::Wol, SessionMode::Other] {
            let facts = AdmissionFacts {
                session_mode: mode,
                ..base
            };
            assert_eq!(
                session_context(&GameScreen::InGame, facts, true, true),
                DebugSessionContext::Network
            );
            assert_eq!(
                session_context(&GameScreen::InGame, facts, false, false),
                DebugSessionContext::Network
            );
        }
    }

    #[test]
    fn admitted_rejects_network_live_transport_replay_watching_and_disabled_setting() {
        let mut profile = RetailOptionsProfile::default();
        let base = base_facts();
        // Out-of-the-box default enables SkirmishCheats=yes in offline sessions;
        // unticking AllowCheats disables admission cleanly.
        assert!(admitted(&GameScreen::InGame, base, &profile));
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            false,
        );
        assert!(!admitted(&GameScreen::InGame, base, &profile));
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            true,
        );
        assert!(admitted(&GameScreen::InGame, base, &profile));
        assert!(admitted(
            &GameScreen::InGame,
            AdmissionFacts {
                session_mode: SessionMode::Campaign,
                ..base
            },
            &profile
        ));
        for mode in [SessionMode::Lan, SessionMode::Wol, SessionMode::Other] {
            assert!(!admitted(
                &GameScreen::InGame,
                AdmissionFacts {
                    session_mode: mode,
                    ..base
                },
                &profile
            ));
        }
        assert!(!admitted(
            &GameScreen::InGame,
            AdmissionFacts {
                live_network_active: true,
                ..base
            },
            &profile
        ));
        assert!(!admitted(
            &GameScreen::InGame,
            AdmissionFacts {
                replay_playback: true,
                ..base
            },
            &profile
        ));
        assert!(!admitted(
            &GameScreen::InGame,
            AdmissionFacts {
                watching_active: true,
                ..base
            },
            &profile
        ));
        assert!(!admitted(&GameScreen::MainMenu, base, &profile));
    }

    fn test_host_with_human_house() -> (SimHost, crate::sim::intern::InternedId) {
        use crate::sim::house_state::HouseState;
        use crate::sim::runtime::SimRuntime;
        use crate::sim::world::Simulation;
        let mut sim = Simulation::new();
        let owner = sim.intern("Allies");
        sim.register_house(HouseState::new(owner, 0, None, true, 5_000, 10));
        sim.session_mut_for_test()
            .set_current_house_for_test(Some(owner));
        let mut host = SimHost::without_drivers_for_test();
        host.install(Some(SimRuntime::from_simulation(sim)));
        (host, owner)
    }

    #[test]
    fn queued_ai_changes_use_the_live_difficulty_before_the_panel_refreshes() {
        use crate::sim::house_state::{HouseDifficulty, HouseState};
        let (mut host, _) = test_host_with_human_house();
        let sim = &mut host.write_sim(SimWrite::Debug).unwrap().simulation;
        let computer = sim.intern("Computer1");
        sim.register_house(HouseState::new(computer, 1, None, false, 0, 10));
        let mut profile = RetailOptionsProfile::default();
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            true,
        );
        let mut panel = CheatPanelState::new();
        panel.set_admitted(true);
        panel.sync_snapshot(CheatPanelSnapshot {
            ai_computers: vec![AiComputerEntry {
                house_key: "Computer1".to_owned(),
                display_name: "AI #1".to_owned(),
                color_rgb: [0; 3],
                difficulty: HouseDifficulty::Normal,
            }],
            ..Default::default()
        });
        for difficulty in [HouseDifficulty::Hard, HouseDifficulty::Normal] {
            panel.queue_action(CheatPanelAction::SetAiDifficulty {
                house_key: "Computer1".to_owned(),
                difficulty,
            });
        }
        let mut visible = false;
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base_facts(),
            &mut host,
            &mut MatchDiagnosticsState::default(),
            &mut MatchInputState::new(Default::default()),
            &mut HouseColorMap::default(),
            &mut SidebarGadgetState::default(),
            &mut visible,
            false,
            &mut panel,
            &Strings::new(None),
            &profile,
            false,
            false,
        ));
        let sim = &host.home_runtime().unwrap().simulation;
        assert!(sim.trainer_modified(), "the first change was applied");
        assert_eq!(sim.houses()[&computer].difficulty(), HouseDifficulty::Normal);
    }

    #[test]
    fn steady_frames_never_bump_world_generation_and_queued_actions_drain_cleanly() {
        use crate::app::cheat_panel::CheatToggle;
        let (mut host, owner) = test_host_with_human_house();
        let mut diag = MatchDiagnosticsState::default();
        let mut input = MatchInputState::new(Default::default());
        let mut gadgets = SidebarGadgetState::default();
        let strings = Strings::new(None);
        let mut vis = false;
        let mut panel = CheatPanelState::new();
        let mut profile = RetailOptionsProfile::default();
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            false,
        );
        let base = base_facts();

        // 1. Cheats disabled: zero world_generation bumps across repeated frames.
        let gen0 = host.world_generation();
        for _ in 0..3 {
            assert!(!sync_sim_and_drain(
                &GameScreen::InGame,
                base,
                &mut host,
                &mut diag,
                &mut input,
                &mut HouseColorMap::default(),
                &mut gadgets,
                &mut vis,
                false,
                &mut panel,
                &strings,
                &profile,
                false,
                false,
            ));
        }
        assert_eq!(host.world_generation(), gen0);

        // 2. LAN session transitions once (Disabled -> Network), then zero bumps.
        let lan = AdmissionFacts {
            session_mode: SessionMode::Lan,
            ..base
        };
        assert!(!sync_sim_and_drain(
            &GameScreen::InGame,
            lan,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        let gen_lan = host.world_generation();
        for _ in 0..3 {
            assert!(!sync_sim_and_drain(
                &GameScreen::InGame,
                lan,
                &mut host,
                &mut diag,
                &mut input,
                &mut HouseColorMap::default(),
                &mut gadgets,
                &mut vis,
                false,
                &mut panel,
                &strings,
                &profile,
                false,
                false,
            ));
        }
        assert_eq!(host.world_generation(), gen_lan);

        // 3. Offline cheats enabled transitions once (Network -> Offline), then zero bumps.
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            true,
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        let gen_offline = host.world_generation();
        for _ in 0..3 {
            assert!(sync_sim_and_drain(
                &GameScreen::InGame,
                base,
                &mut host,
                &mut diag,
                &mut input,
                &mut HouseColorMap::default(),
                &mut gadgets,
                &mut vis,
                false,
                &mut panel,
                &strings,
                &profile,
                false,
                false,
            ));
        }
        assert_eq!(host.world_generation(), gen_offline);

        // 4. Queued actions (including ToggleFlag + SetCredits(0) while InfiniteMoney is on)
        // drain in order and update money_target so the next tick does not snap credits back.
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::ToggleFlag {
                toggle: CheatToggle::InfiniteMoney,
                money_target: 50_000,
            },
        );
        handle_input_action(&host, &mut input, &mut panel, CheatPanelAction::SetCredits(0));
        assert!(panel.has_pending_actions());
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert!(!panel.has_pending_actions());
        let rt = host.write_sim(SimWrite::Debug).unwrap();
        assert!(rt.simulation.cheat_flags().infinite_money);
        assert_eq!(rt.simulation.cheat_flags().money_target, 0);
        assert_eq!(rt.simulation.houses()[&owner].economy().credits(), 0);
        rt.simulation.apply_debug_tools(&rt.resources.rules);
        assert_eq!(rt.simulation.houses()[&owner].economy().credits(), 0);
    }

    #[test]
    fn ime_edit_rect_tracks_typing_and_blocks_pause_menu_or_lock() {
        let mut panel = CheatPanelState::new();
        panel.set_admitted(true);
        panel.set_open(true);
        assert!(ime_edit_rect(&GameScreen::InGame, &panel, false, false, false).is_none());

        let mf = panel.layout().money_field;
        panel.pointer_button(mf.x + 4.0, mf.y + 4.0, MouseButton::Left, true);
        panel.pointer_button(mf.x + 4.0, mf.y + 4.0, MouseButton::Left, false);

        assert!(ime_edit_rect(&GameScreen::InGame, &panel, false, false, false).is_some());
        assert!(ime_edit_rect(&GameScreen::MainMenu, &panel, false, false, false).is_none());
        assert!(ime_edit_rect(&GameScreen::InGame, &panel, true, false, false).is_none());
        assert!(ime_edit_rect(&GameScreen::InGame, &panel, false, true, false).is_none());
        assert!(ime_edit_rect(&GameScreen::InGame, &panel, false, false, true).is_none());
    }

    #[test]
    fn build_house_snapshot_orders_spawn_houses_and_lists_only_living_ai() {
        use crate::sim::house_state::{HouseDifficulty, HouseState};
        use crate::sim::world::Simulation;
        let mut sim = Simulation::new();
        let neutral = sim.intern("Neutral");
        let special = sim.intern("Special");
        let enemy = sim.intern("Soviet");
        let defeated = sim.intern("Defeated");
        let me = sim.intern("Allies");
        sim.register_house(HouseState::new(neutral, 0, None, false, 0, 10));
        sim.register_house(HouseState::new(special, 1, None, false, 0, 10));
        sim.register_house(HouseState::new(enemy, 2, None, false, 1000, 10));
        let mut dead_house = HouseState::new(defeated, 3, None, false, 0, 10);
        dead_house.set_is_defeated_for_test(true);
        sim.register_house(dead_house);
        sim.register_house(HouseState::new(me, 4, None, true, 5000, 10));
        sim.session_mut_for_test()
            .set_current_house_for_test(Some(me));

        let rules = crate::rules::ruleset::RuleSet::empty_for_test();
        let colors = HouseColorMap::default();
        let strings = Strings::new(None);
        let snapshot = build_house_snapshot(&sim, rules, &colors, &strings, Some(me));
        let keys: Vec<&str> = snapshot
            .spawn_houses
            .iter()
            .map(|h| h.house_key.as_str())
            .collect();
        assert_eq!(keys, vec!["Allies", "Soviet", "Neutral"]);
        assert!(snapshot.spawn_houses[0].is_local);
        assert!(!snapshot.spawn_houses[1].is_local);
        assert!(!snapshot.spawn_houses[2].is_local);

        // Human, neutral, Special and defeated houses never reach the AI tab.
        let ai_keys: Vec<&str> = snapshot
            .ai_computers
            .iter()
            .map(|h| h.house_key.as_str())
            .collect();
        assert_eq!(ai_keys, vec!["Soviet"]);
        assert_eq!(snapshot.ai_computers[0].difficulty, HouseDifficulty::Normal);
    }

    #[test]
    fn admission_loss_clears_armed_spawn_and_rejected_base_spawn_stays_unmodified() {
        let (mut host, _owner) = test_host_with_human_house();
        let mut diag = MatchDiagnosticsState::default();
        let mut input = MatchInputState::new(Default::default());
        let mut gadgets = SidebarGadgetState::default();
        let strings = Strings::new(None);
        let mut vis = false;
        let mut panel = CheatPanelState::new();
        let mut profile = RetailOptionsProfile::default();
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            true,
        );
        let base = base_facts();

        // Admit panel once, then queue a SpawnAtBase that fails pre-validation (no base).
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        let gen_before = host.world_generation();
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::SpawnAtBase {
                type_id: "MTNK".to_owned(),
                count: 5,
                target_house: None,
                target_label: None,
            },
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert_eq!(
            host.world_generation(),
            gen_before,
            "rejected SpawnAtBase must not take SimWrite::Debug or bump world_generation"
        );
        assert!(!host.runtime().unwrap().simulation.trainer_modified());

        // Arm a map spawn, then revoke AllowCheats mid-match -> armed spawn clears immediately.
        *input.skirmish_spawn_slot_mut() = Some(SpawnOrder::new("MTNK".to_owned(), 10));
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            false,
        );
        assert!(!sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert!(input.skirmish_spawn().is_none());
    }

    #[test]
    fn superweapon_fire_grant_revoke_clear_and_reset_runtime_flow() {
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;
        use crate::sim::house_state::HouseState;
        use crate::sim::runtime::SimRuntime;
        use crate::sim::world::Simulation;

        let rules = RuleSet::from_ini(&IniFile::from_str(
            "\
[SuperWeaponTypes]
0=NukeSpecial
1=ChronoSphereSpecial
2=ChronoWarpSpecial
[NukeSpecial]
Name=Nuclear Missile
Type=MultiMissile
Action=Nuke
RechargeTime=5
[ChronoSphereSpecial]
Name=Chronosphere
Type=ChronoSphere
Action=ChronoSphere
PreClick=yes
RechargeTime=5
[ChronoWarpSpecial]
Name=Chrono Warp
Type=ChronoWarp
Action=ChronoWarp
PostClick=yes
PreDependent=ChronoSphere
RechargeTime=1
",
        ))
        .unwrap();
        let mut sim = Simulation::new();
        let owner = sim.intern("Allies");
        sim.register_house(HouseState::new(owner, 0, None, true, 5_000, 10));
        sim.session_mut_for_test()
            .set_current_house_for_test(Some(owner));
        let runtime = SimRuntime {
            simulation: sim,
            resources: std::sync::Arc::new(crate::sim::runtime::SimResources {
                rules,
                ..crate::sim::runtime::SimResources::empty()
            }),
        };
        let mut host = SimHost::without_drivers_for_test();
        host.install(Some(runtime));

        let mut diag = MatchDiagnosticsState::default();
        let mut input = MatchInputState::new(Default::default());
        let mut gadgets = SidebarGadgetState::default();
        let strings = Strings::new(None);
        let mut vis = false;
        let mut panel = CheatPanelState::new();
        let mut profile = RetailOptionsProfile::default();
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            true,
        );
        let base = base_facts();

        // Admit panel.
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));

        // 1. No-op Revoke and Clear do not take a write lock or mark trainer_modified.
        let gen0 = host.world_generation();
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::RevokeSuperweapon {
                sw_id: "NukeSpecial".to_owned(),
            },
        );
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::ClearGrantedSuperweapons,
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert_eq!(host.world_generation(), gen0);
        assert!(!host.runtime().unwrap().simulation.trainer_modified());

        // 2. FireSuperweapon grants one-time Nuke, clears repair/sell & selection,
        // and arms TargetingMode::SuperWeapon("NukeSpecial").
        gadgets.repair_mode_on = true;
        input.replace_selection_order(vec![42], false);
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::FireSuperweapon {
                sw_id: "NukeSpecial".to_owned(),
            },
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert!(!gadgets.repair_mode_on);
        assert!(input.selection_order().is_empty());
        assert_eq!(
            input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon),
            Some("NukeSpecial")
        );
        let sim_ref = &host.runtime().unwrap().simulation;
        let nuke_id = sim_ref.interner().get("NukeSpecial").unwrap();
        let nuke_inst = sim_ref.super_weapons().get(&owner).unwrap().get(&nuke_id).unwrap();
        assert!(nuke_inst.is_active() && nuke_inst.is_ready() && nuke_inst.is_one_time());

        // 3. FireSuperweapon on PreClick ChronoSphere grants permanently (!one_time)
        // so stage 1 does not deactivate before ChronoWarp stage 2.
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::FireSuperweapon {
                sw_id: "ChronoSphereSpecial".to_owned(),
            },
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert_eq!(
            input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon),
            Some("ChronoSphereSpecial")
        );
        let sim_ref = &host.runtime().unwrap().simulation;
        let chrono_id = sim_ref.interner().get("ChronoSphereSpecial").unwrap();
        let chrono_inst = sim_ref
            .super_weapons()
            .get(&owner)
            .unwrap()
            .get(&chrono_id)
            .unwrap();
        assert!(chrono_inst.is_active() && chrono_inst.is_ready() && !chrono_inst.is_one_time());

        // 4. ResetAll clears granted superweapons and drops the armed cursor.
        handle_input_action(&host, &mut input, &mut panel, CheatPanelAction::ResetAll);
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert!(input.targeting_mode().is_none());
        assert!(!host.runtime().unwrap().simulation.has_any_trainer_granted_superweapon());

        // 5. Revoking AllowCheats mid-match clears an armed trainer superweapon cursor.
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::FireSuperweapon {
                sw_id: "NukeSpecial".to_owned(),
            },
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert_eq!(
            input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon),
            Some("NukeSpecial")
        );
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            false,
        );
        assert!(!sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert!(input.targeting_mode().is_none());
        // Building-less Nuke deactivated immediately on AllowCheats-off without waiting for a tick.
        let sim_ref = &host.runtime().unwrap().simulation;
        let nuke_id = sim_ref.interner().get("NukeSpecial").unwrap();
        assert!(
            !sim_ref
                .super_weapons()
                .get(&owner)
                .unwrap()
                .get(&nuke_id)
                .unwrap()
                .is_active()
        );
    }

    #[test]
    fn chronowarp_stage2_revoke_clears_trainer_and_preserves_building_owned_warp() {
        use crate::rules::ini_parser::IniFile;
        use crate::rules::ruleset::RuleSet;
        use crate::sim::house_state::HouseState;
        use crate::sim::runtime::SimRuntime;
        use crate::sim::world::Simulation;

        let rules = RuleSet::from_ini(&IniFile::from_str(
            "\
[SuperWeaponTypes]
0=NukeSpecial
1=IronCurtainSpecial
2=LightningStormSpecial
3=ChronoSphereSpecial
4=ChronoWarpSpecial
5=InstantSpecial
[BuildingTypes]
0=GACSPH
[NukeSpecial]
Name=Nuclear Missile
Type=MultiMissile
Action=Nuke
RechargeTime=5
[IronCurtainSpecial]
Name=Iron Curtain
Type=IronCurtain
Action=IronCurtain
RechargeTime=5
[LightningStormSpecial]
Name=Lightning Storm
Type=LightningStorm
Action=LightningStorm
RechargeTime=5
[ChronoSphereSpecial]
Name=Chronosphere
Type=ChronoSphere
Action=ChronoSphere
PreClick=yes
RechargeTime=5
[ChronoWarpSpecial]
Name=Chrono Warp
Type=ChronoWarp
Action=ChronoWarp
PostClick=yes
PreDependent=ChronoSphere
RechargeTime=1
[InstantSpecial]
Name=Instant Power
Type=PsychicReveal
Action=None
RechargeTime=1
[GACSPH]
Name=Chronosphere
Strength=1000
SuperWeapon=ChronoSphereSpecial
",
        ))
        .unwrap();
        let mut sim = Simulation::new();
        let owner = sim.intern("Allies");
        sim.register_house(HouseState::new(owner, 0, None, true, 5_000, 10));
        sim.session_mut_for_test()
            .set_current_house_for_test(Some(owner));
        let runtime = SimRuntime {
            simulation: sim,
            resources: std::sync::Arc::new(crate::sim::runtime::SimResources {
                rules,
                ..crate::sim::runtime::SimResources::empty()
            }),
        };
        let mut host = SimHost::without_drivers_for_test();
        host.install(Some(runtime));

        let mut diag = MatchDiagnosticsState::default();
        let mut input = MatchInputState::new(Default::default());
        let mut gadgets = SidebarGadgetState::default();
        let strings = Strings::new(None);
        let mut vis = false;
        let mut panel = CheatPanelState::new();
        let mut profile = RetailOptionsProfile::default();
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            true,
        );
        let base = base_facts();
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));

        // 1. Trainer grants ChronoSphere, stage 2 arms ChronoWarpSpecial, then Revoke
        // on ChronoSphereSpecial clears ChronoWarpSpecial immediately.
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::GrantSuperweapon {
                sw_id: "ChronoSphereSpecial".to_owned(),
            },
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        input.arm_super_weapon("ChronoWarpSpecial");
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::RevokeSuperweapon {
                sw_id: "ChronoSphereSpecial".to_owned(),
            },
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert!(
            input.targeting_mode().is_none(),
            "revoking trainer ChronoSphere must also disarm paired ChronoWarpSpecial"
        );

        // 2. Clearing an unrelated trainer Nuke while aiming a building-owned
        // ChronoWarpSpecial must NOT clear the legitimate ChronoWarpSpecial cursor.
        {
            let rt = host.write_sim(SimWrite::Debug).unwrap();
            let csph_type = rt.simulation.intern("GACSPH");
            let mut bld = crate::sim::game_entity::GameEntity::new_at_frame_zero_for_test(
                1,
                10,
                10,
                0,
                0,
                owner,
                crate::sim::combat::Health::new(1000),
                csph_type,
                crate::map::entities::EntityCategory::Structure,
                0,
                1,
                false,
            );
            bld.lifecycle.set_in_limbo_for_test(false);
            rt.simulation.entities_mut_for_test().insert(bld);
            rt.simulation.append_house_base_building_for_test(1);
            let sphere_id = rt.simulation.intern("ChronoSphereSpecial");
            let _ = rt
                .simulation
                .trainer_grant_superweapon("ChronoSphereSpecial", false, &rt.resources.rules);
            let _ = rt
                .simulation
                .trainer_revoke_superweapon("ChronoSphereSpecial", &rt.resources.rules);
            assert!(
                rt.simulation
                    .super_weapons()
                    .get(&owner)
                    .unwrap()
                    .get(&sphere_id)
                    .unwrap()
                    .is_active(),
                "building-owned ChronoSphere stays active"
            );
        }
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::GrantSuperweapon {
                sw_id: "NukeSpecial".to_owned(),
            },
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        input.arm_super_weapon("ChronoWarpSpecial");
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::ClearGrantedSuperweapons,
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert_eq!(
            input
                .targeting_mode()
                .and_then(TargetingMode::as_super_weapon),
            Some("ChronoWarpSpecial"),
            "clearing unrelated trainer Nuke must preserve building-backed ChronoWarpSpecial"
        );

        // 3. Action=None superweapon launches immediately without arming a targeting cursor.
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::FireSuperweapon {
                sw_id: "InstantSpecial".to_owned(),
            },
        );
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert!(
            input.targeting_mode().is_none(),
            "Action=None superweapon must launch immediately instead of arming a cursor"
        );
    }

    #[test]
    fn global_hotkeys_disabled_blocks_tactical_hotkeys_but_keeps_toggle_open() {
        use winit::keyboard::KeyCode;
        let mut profile = RetailOptionsProfile::default();
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            true,
        );
        let mut panel = CheatPanelState::new();
        panel.set_admitted(true);

        // Default: global_hotkeys_enabled == true -> F6 and Ctrl+Alt+M work.
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::F6, false, false, false).is_some());
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::KeyM, true, true, false).is_some());

        // Turn OFF global hotkeys -> F6..F11 and Ctrl+Alt+* are blocked.
        let mut snap = panel.snapshot().clone();
        snap.flags.global_hotkeys_enabled = false;
        panel.sync_snapshot(snap);
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::F6, false, false, false).is_none());
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::F11, false, false, false).is_none());
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::KeyM, true, true, false).is_none());

        // Ctrl+Alt+C (`toggle_open`) still opens & closes the panel!
        assert!(toggle_open(&GameScreen::InGame, base_facts(), &mut panel, &profile));
        assert!(panel.is_open());
        assert!(toggle_open(&GameScreen::InGame, base_facts(), &mut panel, &profile));
        assert!(!panel.is_open());
    }

    #[test]
    fn trainer_hotkeys_never_collide_with_default_window_commands() {
        use winit::keyboard::{Key, KeyCode, KeyLocation, ModifiersState};

        let bindings = crate::app::input::hotkeys::HotkeyBindings::from_ini_bytes(None);
        let ctrl_alt = ModifiersState::CONTROL | ModifiersState::ALT;
        let mut panel = CheatPanelState::new();
        panel.set_admitted(true);

        // Verify PerformanceStats (Ctrl+Alt+F) and ThreadStats (Ctrl+Alt+G) remain
        // unshadowed window commands, while relocated trainer bindings (Q/R) work cleanly.
        assert!(bindings.window_command(&Key::Character("f".into()), KeyLocation::Standard, ctrl_alt).is_some());
        assert!(bindings.window_command(&Key::Character("g".into()), KeyLocation::Standard, ctrl_alt).is_some());
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::KeyF, true, true, false).is_none());
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::KeyG, true, true, false).is_none());
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::KeyQ, true, true, false).is_some());
        assert!(handle_trainer_hotkey(&mut panel, KeyCode::KeyR, true, true, false).is_some());

        // Every Ctrl+Alt+<letter/digit> trainer hotkey must not collide with window_command.
        for (code, ch) in [
            (KeyCode::KeyT, "t"),
            (KeyCode::KeyH, "h"),
            (KeyCode::KeyV, "v"),
            (KeyCode::KeyI, "i"),
            (KeyCode::KeyR, "r"),
            (KeyCode::KeyB, "b"),
            (KeyCode::KeyM, "m"),
            (KeyCode::KeyS, "s"),
            (KeyCode::KeyQ, "q"),
            (KeyCode::KeyE, "e"),
            (KeyCode::Digit1, "1"),
            (KeyCode::Digit2, "2"),
            (KeyCode::Digit3, "3"),
        ] {
            assert!(
                handle_trainer_hotkey(&mut panel, code, true, true, false).is_some(),
                "expected trainer hotkey for Ctrl+Alt+{ch}"
            );
            assert!(
                bindings
                    .window_command(&Key::Character(ch.into()), KeyLocation::Standard, ctrl_alt)
                    .is_none(),
                "trainer hotkey Ctrl+Alt+{ch} collides with a global window_command"
            );
        }
    }

    #[test]
    fn assign_helper_ai_color_picks_vibrant_schemes_and_skips_black_grey_and_text() {
        use crate::rules::color_scheme::ColorSchemeEntry;
        let mut rules = crate::rules::ruleset::RuleSet::from_ini(
            &crate::rules::ini_parser::IniFile::empty(),
        )
        .unwrap();
        rules.color_schemes = [
            ("LightGold", [25, 255, 255]),
            ("Gold", [43, 239, 255]),
            ("LightGrey", [0, 0, 255]),
            ("BrightGrey", [0, 0, 210]),
            ("Grey", [0, 0, 128]),
            ("Black", [0, 255, 0]),
            ("FirstText", [130, 255, 255]),
            ("SecondText", [150, 255, 255]),
            ("ThirdText", [180, 255, 255]),
            ("FourthText", [210, 255, 255]),
            ("AlliedLoad", [145, 220, 240]),
            ("Teal", [122, 220, 225]),
            ("Purple", [201, 201, 189]),
            ("Orange", [25, 230, 255]),
            ("Magenta", [221, 102, 255]),
            ("Crimson", [248, 230, 220]),
            ("Sky", [136, 175, 255]),
            ("Pink", [234, 130, 255]),
            ("Olive", [64, 190, 175]),
        ]
        .into_iter()
        .map(|(name, hsv)| ColorSchemeEntry {
            name: name.to_owned(),
            hsv,
        })
        .collect();

        let mut house_colors = HouseColorMap::default();
        for idx in 0..20 {
            let key = format!("HelperAI_{idx}");
            assign_helper_ai_color(&mut house_colors, &rules, &key);
            let assigned = house_colors[&key].0 as usize;
            let entry = &rules.color_schemes[assigned];
            let lower = entry.name.to_ascii_lowercase();
            assert!(
                lower != "black"
                    && !lower.contains("grey")
                    && !lower.contains("text")
                    && !lower.contains("load"),
                "dynamic AI {key} received forbidden dark/grey/UI scheme {:?}",
                entry.name
            );
                assert!(
                    entry.hsv[1] >= 80 && entry.hsv[2] >= 115,
                    "dynamic AI {key} received low-visibility HSV {:?} ({})",
                    entry.hsv,
                    entry.name
                );
            }
    }

    #[test]
    fn build_quick_tech_units_resolves_csf_labels_and_discovers_epic_t3_units() {
        let rules = crate::rules::ruleset::RuleSet::from_ini(&crate::rules::ini_parser::IniFile::from_str(
            "[InfantryTypes]\n0=TANY\n1=HERO_SPEC\n\
             [VehicleTypes]\n0=APOC\n1=EPIC_MECH\n2=CHEAP_CAR\n\
             [TANY]\nUIName=Name:TANY\nName=Tanya\nStrength=300\nCost=1500\nBuildLimit=1\nC4=yes\n\
             [HERO_SPEC]\nUIName=Name:HERO_SPEC\nName=Spec Commando\nStrength=450\nCost=1800\nBuildLimit=1\nC4=yes\n\
             [APOC]\nUIName=Name:APOC\nName=Apocalypse\nStrength=800\nCost=1750\nTechLevel=10\nPrimary=120mm\n\
             [EPIC_MECH]\nUIName=Name:EPIC_MECH\nName=Titan Mech\nStrength=900\nCost=2200\nTechLevel=10\nPrimary=120mm\n\
             [CHEAP_CAR]\nName=Scout\nStrength=120\nCost=500\nTechLevel=2\nPrimary=120mm\n\
             [120mm]\nDamage=100\nROF=60\nRange=6\n",
        ))
        .unwrap();
        let csf = crate::assets::csf_file::test_csf(&[
            ("Name:TANY", "特工谭雅\n精英突击队员"),
            ("Name:APOC", "天启重坦"),
            ("Name:HERO_SPEC", "特种英雄"),
            ("Name:EPIC_MECH", "泰坦机甲"),
        ]);
        let list = build_quick_tech_units(&rules, Some(&csf));
        assert_eq!(
            list,
            vec![
                ("TANY".to_owned(), "特工谭雅".to_owned()),
                ("APOC".to_owned(), "天启重坦".to_owned()),
                ("HERO_SPEC".to_owned(), "特种英雄".to_owned()),
                ("EPIC_MECH".to_owned(), "泰坦机甲".to_owned()),
            ]
        );
    }

    #[test]
    fn strategic_airdrop_arm_and_camera_center_dispatch_flow() {
        let (mut host, _owner) = test_host_with_human_house();
        let mut diag = MatchDiagnosticsState::default();
        let mut input = MatchInputState::new(Default::default());
        let mut gadgets = SidebarGadgetState::default();
        let strings = Strings::new(None);
        let mut vis = false;
        let mut panel = CheatPanelState::new();
        let mut profile = RetailOptionsProfile::default();
        profile.tick_box(
            crate::ui::main_menu_dialogs::options::LauncherCheckboxId::AllowCheats,
            true,
        );
        let base = base_facts();
        assert!(sync_sim_and_drain(
            &GameScreen::InGame,
            base,
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));

        // 1. ArmStrategicAirdrop arms MAP_ORDER_STRATEGIC_AIRDROP immediately and clears any SW cursor.
        input.arm_super_weapon("NukeSpecial");
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::ArmStrategicAirdrop {
                plane_count: 8,
                use_custom_squad: true,
            },
        );
        assert!(input.targeting_mode().is_none());
        let armed = input.skirmish_spawn().expect("strategic airdrop order armed");
        assert_eq!(armed.type_id(), MAP_ORDER_STRATEGIC_AIRDROP);
        assert_eq!(decode_strategic_airdrop_spawn_order(armed), (8, true));

        // 2. LaunchStrategicAirdropCameraCenter queues onto panel and drains against simulation cleanly.
        handle_input_action(
            &host,
            &mut input,
            &mut panel,
            CheatPanelAction::LaunchStrategicAirdropCameraCenter {
                plane_count: 10,
                use_custom_squad: false,
            },
        );
        assert!(panel.has_pending_actions());
        assert!(sync_sim_and_drain_with_viewport(
            &GameScreen::InGame,
            base,
            Some((0, 0, 800, 600)),
            &mut host,
            &mut diag,
            &mut input,
            &mut HouseColorMap::default(),
            &mut gadgets,
            &mut vis,
            false,
            &mut panel,
            &strings,
            &profile,
            false,
            false,
        ));
        assert!(!panel.has_pending_actions());
    }
}
