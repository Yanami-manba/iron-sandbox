// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Retained-mode window-pixel view for the offline in-game RA2: Yuri's Revenge
//! Cheat Console.
//!
//! Renders the collapsed `[CHEATS]` HUD badge or expanded faction-themed
//! beveled metallic console into two `RetainedHud` runs (solid chrome fills
//! below text glyphs) so the window pass can draw it crisply at native window
//! pixels before the software cursor.

use vera20k_gui::{Layer, Origin, Rect, Rgba};

use crate::render::batch::{InstanceBufferPool, SpriteInstance};
use crate::render::bit_font::BitFont;
use crate::render::gpu::GpuContext;
use crate::render::hud_paint::{HudPaint, HudSpace, Material, NodeDraw};
use crate::render::retained_hud::{Rest, RetainedHud};
use crate::render::text_engine::Fit;

use super::{
    AI_DIFFICULTY_ORDER, CheatPanelData, CheatPanelState, CheatPanelTheme, CheatTab, CheatToggle,
    HitTarget, PanelButton, PanelLayout, PanelRect, SPAWN_VISIBLE_ROWS, SUPER_VISIBLE_ROWS, TextFieldId, ai_difficulty_label,
};

pub const SOLID_POOL_KEY: &str = "cheat_panel_solid";
pub const TEXT_POOL_KEY: &str = "cheat_panel_text";

const MAX_NODES: usize = 2048;
const SOLIDS: usize = 0;
const TEXTS: usize = 1;

// Authentic RA2 / Yuri's Revenge retail owner-draw base colours:
// - SHELL_LABEL_TEXT_RGB (#FFFF00)
// - OWNERDRAW_BEVEL_LIGHT (#A7BEC5) / OWNERDRAW_BEVEL_DARK (#687A80)
const BLACK_SEAM: Rgba = Rgba(4, 4, 6, 255);
const SHADOW_DROP: Rgba = Rgba(0, 0, 0, 165);
const CRT_BG: Rgba = Rgba(6, 8, 10, 252);
const CRT_SHADOW: Rgba = Rgba(2, 3, 4, 255);
const RA2_YELLOW: Rgba = Rgba(255, 255, 0, 255);
const RA2_GOLD: Rgba = Rgba(250, 212, 72, 255);
const TEXT_BRIGHT: Rgba = Rgba(240, 242, 246, 255);
const TEXT_MUTED: Rgba = Rgba(176, 182, 192, 255);
const LED_ON: Rgba = Rgba(68, 242, 114, 255);
const LED_ON_BG: Rgba = Rgba(18, 62, 30, 245);
const LED_OFF: Rgba = Rgba(88, 36, 36, 235);
const LED_OFF_BG: Rgba = Rgba(24, 14, 16, 240);
const BANNER_BG: Rgba = Rgba(92, 58, 12, 248);
const BANNER_TRIM: Rgba = Rgba(255, 214, 48, 255);
const DANGER_BG: Rgba = Rgba(124, 24, 24, 250);
const DANGER_HOVER: Rgba = Rgba(168, 34, 34, 255);
const DANGER_PRESSED: Rgba = Rgba(82, 14, 14, 255);
const DANGER_HI: Rgba = Rgba(224, 104, 96, 255);
const DANGER_LO: Rgba = Rgba(64, 12, 12, 255);
const PRIMARY_BG: Rgba = Rgba(28, 92, 44, 250);
const PRIMARY_HOVER: Rgba = Rgba(42, 128, 62, 255);
const PRIMARY_PRESSED: Rgba = Rgba(18, 62, 28, 255);
const PRIMARY_HI: Rgba = Rgba(114, 224, 138, 255);
const PRIMARY_LO: Rgba = Rgba(14, 48, 22, 255);

#[derive(Clone, Copy)]
struct ConsolePalette {
    body_bg: Rgba,
    group_bg: Rgba,
    header_bg: Rgba,
    header_sheen: Rgba,
    bevel_hi: Rgba,
    bevel_lo: Rgba,
    accent_trim: Rgba,
    bracket: Rgba,
    btn_bg: Rgba,
    btn_sheen: Rgba,
    btn_hover: Rgba,
    btn_pressed: Rgba,
    btn_hi: Rgba,
    btn_lo: Rgba,
    tab_bg: Rgba,
    tab_active: Rgba,
    row_hover: Rgba,
    row_selected: Rgba,
    section_text: Rgba,
}

fn palette_for(theme: CheatPanelTheme) -> ConsolePalette {
    match theme {
        CheatPanelTheme::Yuri => ConsolePalette {
            body_bg: Rgba(22, 12, 30, 248),
            group_bg: Rgba(15, 8, 22, 242),
            header_bg: Rgba(48, 20, 66, 252),
            header_sheen: Rgba(86, 40, 114, 95),
            bevel_hi: Rgba(184, 152, 208, 255),
            bevel_lo: Rgba(64, 34, 88, 255),
            accent_trim: Rgba(174, 72, 232, 255),
            bracket: Rgba(248, 210, 74, 255),
            btn_bg: Rgba(48, 24, 68, 248),
            btn_sheen: Rgba(144, 92, 184, 62),
            btn_hover: Rgba(74, 38, 102, 252),
            btn_pressed: Rgba(30, 14, 44, 255),
            btn_hi: Rgba(178, 136, 212, 255),
            btn_lo: Rgba(34, 16, 48, 255),
            tab_bg: Rgba(34, 16, 48, 244),
            tab_active: Rgba(64, 28, 92, 252),
            row_hover: Rgba(64, 32, 88, 225),
            row_selected: Rgba(92, 42, 128, 248),
            section_text: Rgba(234, 184, 255, 255),
        },
        CheatPanelTheme::Soviet => ConsolePalette {
            body_bg: Rgba(28, 12, 12, 248),
            group_bg: Rgba(19, 8, 8, 242),
            header_bg: Rgba(74, 18, 18, 252),
            header_sheen: Rgba(138, 42, 36, 95),
            bevel_hi: Rgba(198, 154, 144, 255),
            bevel_lo: Rgba(84, 32, 28, 255),
            accent_trim: Rgba(214, 42, 32, 255),
            bracket: Rgba(252, 212, 64, 255),
            btn_bg: Rgba(68, 22, 20, 248),
            btn_sheen: Rgba(172, 74, 64, 62),
            btn_hover: Rgba(102, 32, 28, 252),
            btn_pressed: Rgba(42, 12, 12, 255),
            btn_hi: Rgba(208, 128, 118, 255),
            btn_lo: Rgba(48, 14, 12, 255),
            tab_bg: Rgba(46, 16, 16, 244),
            tab_active: Rgba(90, 24, 22, 252),
            row_hover: Rgba(88, 30, 26, 225),
            row_selected: Rgba(124, 36, 30, 248),
            section_text: Rgba(255, 210, 96, 255),
        },
        CheatPanelTheme::Allied => ConsolePalette {
            body_bg: Rgba(13, 21, 34, 248),
            group_bg: Rgba(8, 14, 24, 242),
            header_bg: Rgba(24, 46, 76, 252),
            header_sheen: Rgba(78, 124, 178, 95),
            bevel_hi: Rgba(167, 190, 197, 255),
            bevel_lo: Rgba(72, 92, 110, 255),
            accent_trim: Rgba(58, 140, 224, 255),
            bracket: Rgba(250, 214, 72, 255),
            btn_bg: Rgba(28, 48, 76, 248),
            btn_sheen: Rgba(114, 158, 206, 62),
            btn_hover: Rgba(44, 74, 114, 252),
            btn_pressed: Rgba(16, 28, 46, 255),
            btn_hi: Rgba(158, 186, 206, 255),
            btn_lo: Rgba(20, 34, 54, 255),
            tab_bg: Rgba(18, 32, 52, 244),
            tab_active: Rgba(36, 64, 102, 252),
            row_hover: Rgba(38, 62, 96, 225),
            row_selected: Rgba(50, 84, 134, 248),
            section_text: Rgba(168, 214, 255, 255),
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewCacheKey {
    revision: u64,
    viewport: [i32; 4],
    frame_bounds: [i32; 4],
    scale_bits: u32,
    uses_noto: bool,
    fetched_fonts: usize,
    catalog_revision: u64,
}

impl ViewCacheKey {
    fn of(data: &CheatPanelData, font: &BitFont) -> Self {
        let round_rect = |r: PanelRect| {
            [
                r.x.round() as i32,
                r.y.round() as i32,
                r.w.round() as i32,
                r.h.round() as i32,
            ]
        };
        Self {
            revision: data.revision,
            viewport: round_rect(data.snapshot.viewport),
            frame_bounds: round_rect(data.snapshot.frame_bounds),
            scale_bits: data.snapshot.scale.to_bits(),
            uses_noto: font.uses_noto(),
            fetched_fonts: crate::render::text_engine::fetched_fonts(),
            catalog_revision: crate::i18n::catalog_revision(),
        }
    }
}

pub struct CheatPanelView {
    nodes: RetainedHud,
    scale: f32,
    built_key: Option<ViewCacheKey>,
    built_atlas: std::sync::Weak<()>,
    solid_instances: Vec<SpriteInstance>,
    text_instances: Vec<SpriteInstance>,
}

impl Default for CheatPanelView {
    fn default() -> Self {
        Self::new()
    }
}

impl CheatPanelView {
    pub fn new() -> Self {
        Self {
            nodes: RetainedHud::new(Layer::Field, Origin::Host, MAX_NODES, 2, Rest::Hide),
            scale: 1.0,
            built_key: None,
            built_atlas: std::sync::Weak::new(),
            solid_instances: Vec::new(),
            text_instances: Vec::new(),
        }
    }

    pub fn clear_cache(&mut self) {
        self.built_key = None;
        self.built_atlas = std::sync::Weak::new();
        self.solid_instances.clear();
        self.text_instances.clear();
    }

    fn begin(&mut self, scale: f32) {
        self.scale = scale;
        self.nodes.begin();
        for run in [SOLIDS, TEXTS] {
            self.nodes.select(run);
            self.nodes.part(None);
        }
    }

    fn fill(&mut self, rect: PanelRect, color: Rgba) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let draw = NodeDraw {
            position: Some([rect.x, rect.y]),
            size: Some([rect.w, rect.h]),
            ..Default::default()
        };
        self.nodes.select(SOLIDS);
        self.nodes.fill(whole(rect), color, draw);
    }

    fn outline(&mut self, rect: PanelRect, color: Rgba, thickness: f32) {
        let t = thickness.max(1.0);
        self.fill(PanelRect::new(rect.x, rect.y, rect.w, t), color);
        self.fill(
            PanelRect::new(rect.x, rect.y + rect.h - t, rect.w, t),
            color,
        );
        self.fill(PanelRect::new(rect.x, rect.y, t, rect.h), color);
        self.fill(
            PanelRect::new(rect.x + rect.w - t, rect.y, t, rect.h),
            color,
        );
    }

    /// Classic RA2/YR raised (or depressed) 3D beveled metallic plate.
    fn bevel_plate(
        &mut self,
        rect: PanelRect,
        fill: Rgba,
        sheen: Option<Rgba>,
        hi: Rgba,
        lo: Rgba,
        pressed: bool,
    ) {
        let t = self.scale.max(1.0);
        self.fill(rect, fill);
        if let Some(sheen) = sheen {
            let sheen_h = (rect.h * 0.42).max(t);
            let sy = if pressed {
                rect.y + rect.h - sheen_h - t
            } else {
                rect.y + t
            };
            self.fill(
                PanelRect::new(rect.x + t, sy, (rect.w - 2.0 * t).max(0.0), sheen_h),
                sheen,
            );
        }
        let (top_left, bot_right) = if pressed { (lo, hi) } else { (hi, lo) };
        self.fill(PanelRect::new(rect.x, rect.y, rect.w, t), top_left);
        self.fill(PanelRect::new(rect.x, rect.y, t, rect.h), top_left);
        self.fill(
            PanelRect::new(rect.x, rect.bottom() - t, rect.w, t),
            bot_right,
        );
        self.fill(
            PanelRect::new(rect.right() - t, rect.y, t, rect.h),
            bot_right,
        );
    }

    /// Sunken RA2 CRT well (edit boxes, unit list, credits counter).
    fn sunken_crt(&mut self, rect: PanelRect, border_override: Option<Rgba>, pal: &ConsolePalette) {
        let t = self.scale.max(1.0);
        self.fill(rect, CRT_BG);
        if let Some(border) = border_override {
            self.outline(rect, border, (1.5 * self.scale).max(1.0));
        } else {
            self.fill(PanelRect::new(rect.x, rect.y, rect.w, t), CRT_SHADOW);
            self.fill(PanelRect::new(rect.x, rect.y, t, rect.h), CRT_SHADOW);
            self.fill(
                PanelRect::new(rect.x, rect.bottom() - t, rect.w, t),
                pal.bevel_lo,
            );
            self.fill(
                PanelRect::new(rect.right() - t, rect.y, t, rect.h),
                pal.bevel_lo,
            );
            self.outline(rect.inset(t, t), BLACK_SEAM, 1.0);
        }
    }

    /// Four crisp Command & Conquer metallic L-brackets on outer console corners.
    fn corner_brackets(&mut self, rect: PanelRect, color: Rgba) {
        let s = self.scale;
        let len = 11.0 * s;
        let t = (2.0 * s).max(1.5);
        // Top-left
        self.fill(PanelRect::new(rect.x, rect.y, len, t), color);
        self.fill(PanelRect::new(rect.x, rect.y, t, len), color);
        // Top-right
        self.fill(PanelRect::new(rect.right() - len, rect.y, len, t), color);
        self.fill(PanelRect::new(rect.right() - t, rect.y, t, len), color);
        // Bottom-left
        self.fill(PanelRect::new(rect.x, rect.bottom() - t, len, t), color);
        self.fill(PanelRect::new(rect.x, rect.bottom() - len, t, len), color);
        // Bottom-right
        self.fill(
            PanelRect::new(rect.right() - len, rect.bottom() - t, len, t),
            color,
        );
        self.fill(
            PanelRect::new(rect.right() - t, rect.bottom() - len, t, len),
            color,
        );
    }

    fn group_box(
        &mut self,
        font: &BitFont,
        group: PanelRect,
        header: PanelRect,
        title: &str,
        pal: &ConsolePalette,
    ) {
        let s = self.scale;
        let t = s.max(1.0);
        self.fill(group, pal.group_bg);
        self.outline(group, pal.bevel_lo, t);
        self.fill(
            PanelRect::new(group.x + t, group.y + t, group.w - 2.0 * t, t),
            BLACK_SEAM,
        );
        // Etched header accent bar + title.
        let bar_h = (2.0 * s).max(1.0);
        self.fill(
            PanelRect::new(group.x + 2.0 * s, header.bottom() + s, group.w - 4.0 * s, bar_h),
            pal.accent_trim,
        );
        self.text_at(font, header, title, pal.section_text, false);
    }

    fn text_at_scaled(
        &mut self,
        font: &BitFont,
        rect: PanelRect,
        text: &str,
        color: Rgba,
        font_scale_mul: f32,
    ) {
        if text.is_empty() || rect.w <= 2.0 {
            return;
        }
        let s = (self.scale * font_scale_mul).max(0.35);
        let max_font_w = ((rect.w / s).floor() as u32).max(1);
        let fitted = if font.text_width(text) > max_font_w {
            font.truncate_with_ellipsis(text, max_font_w, "...")
        } else {
            text.to_owned()
        };
        let text_w = font.text_width(&fitted) as f32 * s;
        let text_h = font.cell_height() * s;
        let x = rect.x;
        let y = rect.y + ((rect.h - text_h) * 0.5).max(0.0);
        let draw = NodeDraw {
            position: Some([x, y]),
            text_scale: Some(s),
            fit: Fit::default(),
            ..Default::default()
        };
        self.nodes.select(TEXTS);
        self.nodes.text(
            whole(PanelRect::new(x, y, text_w.max(1.0), text_h.max(1.0))),
            &fitted,
            color,
            draw,
        );
    }

    fn text_at(&mut self, font: &BitFont, rect: PanelRect, text: &str, color: Rgba, centered: bool) {
        if text.is_empty() || rect.w <= 2.0 {
            return;
        }
        let s = self.scale;
        let max_font_w = ((rect.w / s).floor() as u32).max(1);
        let fitted = if font.text_width(text) > max_font_w {
            font.truncate_with_ellipsis(text, max_font_w, "...")
        } else {
            text.to_owned()
        };
        let text_w = font.text_width(&fitted) as f32 * s;
        let text_h = font.cell_height() * s;
        let x = if centered {
            rect.x + ((rect.w - text_w) * 0.5).max(0.0)
        } else {
            rect.x
        };
        let y = rect.y + ((rect.h - text_h) * 0.5).max(0.0);
        let draw = NodeDraw {
            position: Some([x, y]),
            text_scale: Some(s),
            fit: Fit::default(),
            ..Default::default()
        };
        self.nodes.select(TEXTS);
        self.nodes.text(
            whole(PanelRect::new(x, y, text_w.max(1.0), text_h.max(1.0))),
            &fitted,
            color,
            draw,
        );
    }

    fn finish_paint(&mut self, font: &BitFont) -> &HudPaint {
        let space = HudSpace {
            origin: [0.0; 2],
            scale: 1.0,
        };
        self.nodes.finish(space, Some(font))
    }
}

fn rebuild_if_needed(state: &mut CheatPanelState, font: &BitFont) -> bool {
    let data = &state.data;
    let view = &mut state.view;
    let key = ViewCacheKey::of(data, font);
    let atlas_epoch = font.atlas_epoch();
    let same_atlas = view.built_atlas.strong_count() > 0
        && std::sync::Weak::ptr_eq(&view.built_atlas, &atlas_epoch);
    if view.built_key == Some(key) && same_atlas {
        return false;
    }
    let layout = data.layout();
    build_view(view, data, &layout, font);
    let mut solids = std::mem::take(&mut view.solid_instances);
    let mut texts = std::mem::take(&mut view.text_instances);
    solids.clear();
    texts.clear();
    let paint = view.finish_paint(font);
    for (material, range) in paint.runs() {
        let slice = &paint.instances()[range.start as usize..range.end as usize];
        match material {
            Material::Solid => solids.extend_from_slice(slice),
            Material::Glyphs => texts.extend_from_slice(slice),
            _ => {}
        }
    }
    view.solid_instances = solids;
    view.text_instances = texts;
    view.built_key = Some(key);
    view.built_atlas = atlas_epoch;
    true
}

#[cfg(test)]
pub fn rebuild_for_test(state: &mut CheatPanelState, font: &BitFont) -> bool {
    if !state.admitted() {
        return false;
    }
    rebuild_if_needed(state, font)
}

/// Rebuild the Cheat Panel sprite instances when its state, viewport, or glyph
/// atlas changed, and upload them into `pool` for the window pass. Returns
/// `true` when there are instances ready to draw this frame.
pub fn upload_panel(
    state: &mut CheatPanelState,
    gpu: &GpuContext,
    font: &BitFont,
    pool: &mut InstanceBufferPool,
) -> bool {
    if !state.admitted() {
        return false;
    }
    rebuild_if_needed(state, font);
    pool.upload(gpu, SOLID_POOL_KEY, &state.view.solid_instances);
    pool.upload(gpu, TEXT_POOL_KEY, &state.view.text_instances);
    !state.view.solid_instances.is_empty() || !state.view.text_instances.is_empty()
}

fn build_view(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
) {
    let s = layout.scale;
    let pal = palette_for(state.snapshot.theme);
    view.begin(s);

    if !state.open {
        if !state.snapshot.flags.clean_recording_mode {
            let chip = layout.collapsed_chip;
            let active_count = state.active_toggle_count();
            let hovered = state.hovered == Some(HitTarget::CollapsedChip);
            let pressed = state.pressed == Some(HitTarget::CollapsedChip);
            view.fill(
                PanelRect::new(chip.x + 2.0 * s, chip.y + 2.0 * s, chip.w, chip.h),
                SHADOW_DROP,
            );
            let bg = if pressed {
                pal.btn_pressed
            } else if hovered {
                pal.btn_hover
            } else {
                pal.header_bg
            };
            view.bevel_plate(
                chip,
                bg,
                Some(pal.btn_sheen),
                if hovered { pal.bracket } else { pal.bevel_hi },
                pal.bevel_lo,
                pressed,
            );
            view.outline(chip.inset(s, s), pal.accent_trim, s);
            // Active status LED on left of the chip.
            let led_size = 7.0 * s;
            let led_rect = PanelRect::new(
                chip.x + 7.0 * s,
                chip.y + (chip.h - led_size) * 0.5,
                led_size,
                led_size,
            );
            view.fill(led_rect, if active_count > 0 { LED_ON } else { LED_OFF });
            view.outline(led_rect, BLACK_SEAM, 1.0);
            let label = if active_count > 0 {
                format!("控制台 ({active_count})")
            } else {
                "控制台".to_owned()
            };
            let shift = if pressed { s } else { 0.0 };
            view.text_at(
                font,
                PanelRect::new(
                    led_rect.right() + 4.0 * s + shift,
                    chip.y + shift,
                    (chip.right() - led_rect.right() - 8.0 * s).max(1.0),
                    chip.h,
                ),
                &label,
                if active_count > 0 { LED_ON } else { RA2_YELLOW },
                true,
            );
        }

        if let Some(prompt) = state.snapshot.active_spawn_prompt.as_deref() {
            let banner = layout.collapsed_banner;
            view.fill(banner, BANNER_BG);
            view.outline(banner, BANNER_TRIM, (1.5 * s).max(1.0));
            view.text_at(font, banner.inset(7.0 * s, 2.0 * s), prompt, RA2_YELLOW, false);
        }
        return;
    }

    let panel = layout.panel;
    // Drop shadow + layered RA2/YR armored console frame.
    view.fill(
        PanelRect::new(panel.x + 4.0 * s, panel.y + 4.0 * s, panel.w, panel.h),
        SHADOW_DROP,
    );
    view.bevel_plate(panel, pal.body_bg, None, pal.bevel_hi, pal.bevel_lo, false);
    view.outline(panel, BLACK_SEAM, s);
    view.outline(panel.inset(2.0 * s, 2.0 * s), pal.accent_trim, (1.5 * s).max(1.0));
    view.corner_brackets(panel, pal.bracket);

    // Command Header (title bar + grip dots + CRT credits counter + close button).
    let title_active =
        state.hovered == Some(HitTarget::TitleBar) || state.dragging.is_some();
    view.bevel_plate(
        layout.title_bar,
        pal.header_bg,
        Some(pal.header_sheen),
        if title_active { RA2_YELLOW } else { pal.bevel_hi },
        pal.bevel_lo,
        false,
    );
    view.fill(
        PanelRect::new(
            layout.title_bar.x,
            layout.title_bar.bottom() - (2.0 * s).max(1.0),
            layout.title_bar.w,
            (2.0 * s).max(1.0),
        ),
        pal.accent_trim,
    );
    // Subtle 2x3 metallic drag-grip pips on the left of the header.
    let grip_color = if title_active { RA2_YELLOW } else { pal.bevel_hi };
    let pip = (2.0 * s).max(1.5);
    for col in 0..2 {
        for row in 0..3 {
            let gx = layout.title_bar.x + 7.0 * s + col as f32 * 4.0 * s;
            let gy = layout.title_bar.y + 8.0 * s + row as f32 * 5.0 * s;
            view.fill(PanelRect::new(gx, gy, pip, pip), grip_color);
        }
    }
    let title_rect = PanelRect::new(
        layout.title_bar.x + 18.0 * s,
        layout.title_bar.y,
        (layout.credits_meter.x - layout.title_bar.x - 24.0 * s).max(20.0),
        layout.title_bar.h,
    );
    view.text_at(font, title_rect, state.snapshot.theme.title(), RA2_YELLOW, false);

    // Sunken RA2 credits readout meter.
    view.sunken_crt(layout.credits_meter, None, &pal);
    let credits_str = format!("${}", format_credits(state.snapshot.credits));
    view.text_at(
        font,
        layout.credits_meter.inset(4.0 * s, 1.0 * s),
        &credits_str,
        RA2_YELLOW,
        true,
    );

    draw_button(
        view,
        font,
        layout.close_btn,
        "X",
        HitTarget::CloseButton,
        state,
        &pal,
        ButtonTone::Danger,
    );

    // Level-1 Primary Tabs row (5 wide RA2 beveled metallic categories).
    let active_primary = state.tab.primary();
    for &(primary, rect) in &layout.tabs {
        let active = active_primary == primary;
        let hovered = state.hovered == Some(HitTarget::PrimaryTab(primary));
        let pressed = state.pressed == Some(HitTarget::PrimaryTab(primary));
        let bg = if active {
            pal.tab_active
        } else if hovered {
            pal.btn_hover
        } else {
            pal.tab_bg
        };
        view.bevel_plate(
            rect,
            bg,
            Some(pal.btn_sheen),
            if active || hovered {
                pal.bracket
            } else {
                pal.bevel_hi
            },
            pal.bevel_lo,
            pressed,
        );
        if active {
            view.fill(
                PanelRect::new(rect.x + 2.0 * s, rect.y + s, rect.w - 4.0 * s, 2.5 * s),
                RA2_YELLOW,
            );
        }
        view.text_at(
            font,
            rect.inset(4.0 * s, 1.0 * s),
            primary.label(),
            if active { RA2_YELLOW } else { TEXT_BRIGHT },
            true,
        );
    }

    // Level-2 Sub-Tabs bar (sleek recessed tray under multi-page categories).
    if layout.sub_tab_count > 0 {
        view.sunken_crt(layout.sub_bar, None, &pal);
        for &(sub_tab, rect) in layout.sub_tabs.iter().take(layout.sub_tab_count).flatten() {
            let active = state.tab == sub_tab;
            let hovered = state.hovered == Some(HitTarget::Tab(sub_tab));
            let pressed = state.pressed == Some(HitTarget::Tab(sub_tab));
            let bg = if active {
                PRIMARY_BG
            } else if hovered {
                pal.btn_hover
            } else {
                pal.tab_bg
            };
            view.bevel_plate(
                rect,
                bg,
                None,
                if active { RA2_GOLD } else { pal.bevel_hi },
                pal.bevel_lo,
                pressed,
            );
            if active {
                view.fill(
                    PanelRect::new(
                        rect.x + 3.0 * s,
                        rect.bottom() - 2.5 * s,
                        rect.w - 6.0 * s,
                        2.0 * s,
                    ),
                    RA2_YELLOW,
                );
            }
            view.text_at(
                font,
                rect.inset(4.0 * s, 0.5 * s),
                sub_tab.label(),
                if active { RA2_YELLOW } else { TEXT_BRIGHT },
                true,
            );
        }
    }

    // Active leaf sub-tab body.
    match state.tab {
        CheatTab::General => draw_general_tab(view, state, layout, font, &pal),
        CheatTab::AmmoRank => draw_ammo_rank_tab(view, state, layout, font, &pal),
        CheatTab::Combat => draw_combat_tab(view, state, layout, font, &pal),
        CheatTab::TechLoadout => draw_tech_loadout_tab(view, state, layout, font, &pal),
        CheatTab::Armory => draw_armory_tab(view, state, layout, font, &pal),
        CheatTab::Mutators => draw_mutators_tab(view, state, layout, font, &pal),
        CheatTab::EnemyMutators => draw_enemy_mutators_tab(view, state, layout, font, &pal),
        CheatTab::EventsRts => draw_events_rts_tab(view, state, layout, font, &pal),
        CheatTab::HelperDeploy => draw_helper_deploy_tab(view, state, layout, font, &pal),
        CheatTab::WarDirector => draw_war_director_tab(view, state, layout, font, &pal),
        CheatTab::Ai => draw_ai_tab(view, state, layout, font, &pal),
        CheatTab::Spawn => draw_spawn_tab(view, state, layout, font, &pal),
        CheatTab::Superweapons => draw_superweapons_tab(view, state, layout, font, &pal),
    }

    // Active map-spawn banner (visible across all tabs while armed).
    if let Some(prompt) = state.snapshot.active_spawn_prompt.as_deref() {
        view.fill(layout.spawn_banner, BANNER_BG);
        view.outline(layout.spawn_banner, BANNER_TRIM, (1.5 * s).max(1.0));
        let text_rect = PanelRect::new(
            layout.spawn_banner.x + 8.0 * s,
            layout.spawn_banner.y,
            (layout.spawn_banner.w - layout.cancel_spawn_btn.w - 16.0 * s).max(1.0),
            layout.spawn_banner.h,
        );
        view.text_at(font, text_rect, prompt, RA2_YELLOW, false);
        draw_button(
            view,
            font,
            layout.cancel_spawn_btn,
            "取消",
            HitTarget::Button(PanelButton::CancelSpawn),
            state,
            &pal,
            ButtonTone::Danger,
        );
    }

    // Two-row Footer: Global Utility Strip + Full-width CRT Status Bar.
    view.fill(layout.footer, pal.header_bg);
    view.fill(
        PanelRect::new(layout.footer.x, layout.footer.y, layout.footer.w, (1.5 * s).max(1.0)),
        pal.accent_trim,
    );
    draw_button(
        view,
        font,
        layout.save_default_btn,
        "存为默认配置",
        HitTarget::Button(PanelButton::SaveDefaultConfig),
        state,
        &pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.load_saved_btn,
        "读取默认配置",
        HitTarget::Button(PanelButton::LoadSavedProfile),
        state,
        &pal,
        ButtonTone::Primary,
    );
    let hk_on = state.snapshot.flags.global_hotkeys_enabled;
    draw_button(
        view,
        font,
        layout.hotkeys_btn,
        if hk_on { "全局热键:开" } else { "全局热键:关" },
        HitTarget::Button(PanelButton::ToggleGlobalHotkeys),
        state,
        &pal,
        if hk_on {
            ButtonTone::Primary
        } else {
            ButtonTone::Danger
        },
    );
    let rec_on = state.snapshot.flags.clean_recording_mode;
    draw_button(
        view,
        font,
        layout.clean_rec_btn,
        if rec_on { "纯净录屏:开" } else { "纯净录屏:关" },
        HitTarget::Button(PanelButton::ToggleCleanRecording),
        state,
        &pal,
        if rec_on {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    let fast_render_on = state.snapshot.mass_battle_fast_render;
    draw_button(
        view,
        font,
        layout.fast_render_btn,
        if fast_render_on {
            "极速渲染:开"
        } else {
            "极速渲染:关"
        },
        HitTarget::Button(PanelButton::ToggleMassBattleFastRender),
        state,
        &pal,
        if fast_render_on {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.reset_btn,
        "全部重置",
        HitTarget::Button(PanelButton::ResetAll),
        state,
        &pal,
        ButtonTone::Danger,
    );
    view.sunken_crt(layout.status_box, None, &pal);
    view.text_at(
        font,
        layout.status_box.inset(6.0 * s, 1.0 * s),
        &state.status_message,
        RA2_GOLD,
        false,
    );
    let notice_plate = PanelRect::new(
        layout.disclaimer_rects[0].x,
        layout.disclaimer_rects[0].y,
        layout.disclaimer_rects[0].w,
        (layout.disclaimer_rects[3].bottom() - layout.disclaimer_rects[0].y).max(1.0),
    );
    view.fill(notice_plate, BANNER_BG);
    view.outline(notice_plate, BANNER_TRIM, (1.0 * s).max(1.0));
    for (idx, line) in super::CONSOLE_ISOLATION_NOTICE_LINES.iter().enumerate() {
        let color = if idx < 2 { RA2_YELLOW } else { TEXT_BRIGHT };
        view.text_at_scaled(
            font,
            layout.disclaimer_rects[idx].inset(4.0 * s, 0.5 * s),
            line,
            color,
            super::CONSOLE_ISOLATION_FONT_SCALE,
        );
    }
}

fn draw_general_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    view.group_box(
        font,
        layout.money_group,
        layout.money_group_header,
        "资金操控",
        pal,
    );
    draw_text_field(
        view,
        font,
        layout.money_field,
        &state.money_input,
        "50000",
        TextFieldId::MoneyAmount,
        state,
        pal,
    );
    draw_button(
        view,
        font,
        layout.money_add_btn,
        "+增加",
        HitTarget::Button(PanelButton::MoneyAdd),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.money_set_btn,
        "设为",
        HitTarget::Button(PanelButton::MoneySet),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.money_50k_btn,
        "+5万",
        HitTarget::Button(PanelButton::MoneyQuick50k),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.money_500k_btn,
        "+50万",
        HitTarget::Button(PanelButton::MoneyQuick500k),
        state,
        pal,
        ButtonTone::Normal,
    );

    view.group_box(
        font,
        layout.toggles_group,
        layout.toggles_group_header,
        "核心修改开关 (4项)",
        pal,
    );
    for &(toggle, rect) in &layout.general_toggles {
        draw_toggle_card(view, font, rect, toggle, state, pal);
    }

    let ai_pct = state.snapshot.flags.ai_income_percent();
    let gs_mode = state.snapshot.flags.game_speed_mode;
    let pace_header = format!(
        "局内经济与节奏 (电脑经济: {ai_pct}% | 游戏速度: {})",
        super::game_speed_mode_label(gs_mode)
    );
    view.group_box(
        font,
        layout.pace_group,
        layout.pace_group_header,
        &pace_header,
        pal,
    );
    view.text_at(font, layout.ai_income_label, "电脑经济:", pal.section_text, false);
    for &(pct, rect) in &layout.ai_income_btns {
        let active = ai_pct == pct;
        draw_button(
            view,
            font,
            rect,
            &format!("{pct}%"),
            HitTarget::Button(PanelButton::AiIncomePreset(pct)),
            state,
            pal,
            if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
    view.text_at(font, layout.game_speed_label, "游戏变速:", pal.section_text, false);
    for &(mode, rect) in &layout.game_speed_btns {
        let active = gs_mode == mode;
        draw_button(
            view,
            font,
            rect,
            super::game_speed_mode_label(mode),
            HitTarget::Button(PanelButton::GameSpeedPreset(mode)),
            state,
            pal,
            if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    view.group_box(
        font,
        layout.build_group,
        layout.build_group_header,
        "细化建造控制 [F11切速] (仅己方生效)",
        pal,
    );
    let current_speed = if state.snapshot.flags.instant_build {
        4
    } else {
        state.snapshot.flags.build_speed_mode
    };
    for &(mode, rect) in &layout.build_speed_btns {
        let lbl = if mode == 4 {
            "0秒极速[F11]"
        } else {
            super::build_speed_mode_label(mode)
        };
        draw_button(
            view,
            font,
            rect,
            lbl,
            HitTarget::Button(PanelButton::BuildSpeedPreset(mode)),
            state,
            pal,
            if current_speed == mode {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
    view.text_at(font, layout.build_scope_label, "加速作用域:", pal.section_text, false);
    let current_scope = state.snapshot.flags.build_speed_scope;
    for &(scope, rect) in &layout.build_scope_btns {
        draw_button(
            view,
            font,
            rect,
            super::build_speed_scope_label(scope),
            HitTarget::Button(PanelButton::BuildSpeedScope(scope)),
            state,
            pal,
            if current_scope == scope {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
    for &(toggle, rect) in &layout.build_toggles {
        draw_toggle_card(view, font, rect, toggle, state, pal);
    }
}

fn draw_ammo_rank_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    let s = layout.scale;
    let flags = state.snapshot.flags;
    let rof = flags.effective_rof_scale_tenths();
    let rof_str = format!("{}.{}x", rof / 10, rof % 10);
    let ammo_header = format!(
        "弹药、射速冷却与子机重生 (当前射速冷却: {rof_str} | 子机重生: {})",
        super::spawn_regen_mult_label(flags.spawn_regen_mult)
    );
    view.group_box(
        font,
        layout.ammo_group,
        layout.ammo_group_header,
        &ammo_header,
        pal,
    );
    draw_toggle_card(
        view,
        font,
        layout.air_no_reload_toggle,
        CheatToggle::AirNoReload,
        state,
        pal,
    );
    draw_button(
        view,
        font,
        layout.rof_minus_btn,
        "-0.1",
        HitTarget::Button(PanelButton::RofMinus),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.rof_val_btn,
        &format!("射速冷却: {rof_str}"),
        HitTarget::Button(PanelButton::RofCycle),
        state,
        pal,
        if rof < 10 {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.rof_plus_btn,
        "+0.1",
        HitTarget::Button(PanelButton::RofPlus),
        state,
        pal,
        ButtonTone::Normal,
    );
    view.text_at(font, layout.rof_preset_label, "射速预设:", pal.section_text, false);
    for &(tenths, rect) in &layout.rof_preset_btns {
        let lbl = match tenths {
            10 => "1.0 原版",
            5 => "0.5 双倍",
            2 => "0.2 五倍",
            1 => "0.1 十倍",
            _ => "1.0",
        };
        draw_button(
            view,
            font,
            rect,
            lbl,
            HitTarget::Button(PanelButton::RofPreset(tenths)),
            state,
            pal,
            if rof == tenths {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
    view.text_at(font, layout.spawn_regen_label, "子机/导弹重生:", pal.section_text, false);
    for &(mode, rect) in &layout.spawn_regen_btns {
        draw_button(
            view,
            font,
            rect,
            super::spawn_regen_mult_label(mode),
            HitTarget::Button(PanelButton::SpawnRegenPreset(mode)),
            state,
            pal,
            if flags.spawn_regen_mult == mode {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    let rank_header = format!(
        "超限军衔系统 (出厂默认: {} | 超限晋升: {})",
        super::initial_vet_level_label(flags.initial_vet_level),
        if flags.overcap_vet_enabled { "开启" } else { "关闭" }
    );
    view.group_box(
        font,
        layout.rank_group,
        layout.rank_group_header,
        &rank_header,
        pal,
    );
    draw_toggle_card(
        view,
        font,
        layout.overcap_vet_toggle,
        CheatToggle::OvercapVetEnabled,
        state,
        pal,
    );
    view.text_at(font, layout.init_vet_label, "出厂等级:", pal.section_text, false);
    for &(lvl, rect) in &layout.init_vet_btns {
        draw_button(
            view,
            font,
            rect,
            super::initial_vet_level_label(lvl),
            HitTarget::Button(PanelButton::InitialVetPreset(lvl)),
            state,
            pal,
            if flags.initial_vet_level == lvl {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
    view.sunken_crt(layout.rank_summary_box, None, pal);
    let sb = layout.rank_summary_box.inset(6.0 * s, 3.0 * s);
    let line_h = sb.h / 3.0;
    let r1 = PanelRect::new(sb.x, sb.y, sb.w, line_h);
    let r2 = PanelRect::new(sb.x, sb.y + line_h, sb.w, line_h);
    let r3 = PanelRect::new(sb.x, sb.y + 2.0 * line_h, sb.w, line_h);
    view.text_at(
        font,
        r1,
        "Lv.3 王牌: 火力+25% | 减伤15% | 移速+10% | 射速+15%",
        TEXT_BRIGHT,
        false,
    );
    view.text_at(
        font,
        r2,
        "Lv.4 传奇: 火力+55% | 减伤30% | 移速+20% | 射速+30% | 2倍自愈",
        RA2_GOLD,
        false,
    );
    view.text_at(
        font,
        r3,
        "Lv.5 战神: 火力+100% | 减伤45% | 移速+30% | 射速+50% | 4倍自愈",
        RA2_YELLOW,
        false,
    );

    let heal_header = format!(
        "医院与维修回血 (当前倍率: {} | 涵盖医院/维修厂/机场/建筑与自愈)",
        super::heal_rate_mult_label(flags.heal_rate_mult)
    );
    view.group_box(
        font,
        layout.heal_group,
        layout.heal_group_header,
        &heal_header,
        pal,
    );
    view.text_at(font, layout.heal_rate_label, "医院/维修倍率:", pal.section_text, false);
    for &(mode, rect) in &layout.heal_rate_btns {
        draw_button(
            view,
            font,
            rect,
            super::heal_rate_mult_label(mode),
            HitTarget::Button(PanelButton::HealRatePreset(mode)),
            state,
            pal,
            if flags.heal_rate_mult == mode {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
    draw_toggle_card(
        view,
        font,
        layout.heal_auto_bldg_toggle,
        CheatToggle::AutoRepairBuildings,
        state,
        pal,
    );
    draw_toggle_card(
        view,
        font,
        layout.heal_auto_unit_toggle,
        CheatToggle::AutoRepairUnits,
        state,
        pal,
    );
}

fn draw_combat_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    view.group_box(
        font,
        layout.damage_group,
        layout.damage_group_header,
        "火力倍率 (1x - 100x) 与秒杀",
        pal,
    );
    draw_button(
        view,
        font,
        layout.damage_minus_btn,
        "-",
        HitTarget::Button(PanelButton::DamageMinus),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_text_field(
        view,
        font,
        layout.damage_field,
        &state.damage_input,
        "1",
        TextFieldId::DamageScale,
        state,
        pal,
    );
    draw_button(
        view,
        font,
        layout.damage_plus_btn,
        "+",
        HitTarget::Button(PanelButton::DamagePlus),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_toggle_card(
        view,
        font,
        layout.combat_onehit_toggle,
        CheatToggle::OneHitKill,
        state,
        pal,
    );
    for &(preset, rect) in &layout.damage_presets {
        let active = state.snapshot.flags.damage_scale.max(1) == preset;
        draw_button(
            view,
            font,
            rect,
            &format!("{preset}x"),
            HitTarget::Button(PanelButton::DamagePreset(preset)),
            state,
            pal,
            if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    view.group_box(
        font,
        layout.crate_group,
        layout.crate_group_header,
        "原生箱子 Buff (给选中己方单位施加固定高阶增益，附原声效)",
        pal,
    );
    draw_button(
        view,
        font,
        layout.crate_fp_btn,
        "箱子:+火力(+35%)",
        HitTarget::Button(PanelButton::CrateFirepower),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.crate_armor_btn,
        "箱子:+装甲(+35%)",
        HitTarget::Button(PanelButton::CrateArmor),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.crate_speed_btn,
        "箱子:+移速(+25%)",
        HitTarget::Button(PanelButton::CrateSpeed),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.crate_triple_btn,
        "箱子:三连满配",
        HitTarget::Button(PanelButton::CrateTriple),
        state,
        pal,
        ButtonTone::Primary,
    );

    view.group_box(
        font,
        layout.actions_group,
        layout.actions_group_header,
        "战场与选中快捷操作",
        pal,
    );
    let promote_label = if state.snapshot.selected_units > 0 {
        format!("选中晋升+1 ({})", state.snapshot.selected_units)
    } else {
        "选中晋升(至Lv.5)".to_owned()
    };
    let iron_selected_label = format!(
        "选中套铁幕({}s)",
        state.snapshot.flags.effective_mut_iron_duration_secs()
    );
    let buttons = [
        (layout.heal_all_btn, "全体满血", PanelButton::HealAll, ButtonTone::Primary),
        (layout.veteran_all_btn, "全体升精英", PanelButton::VeteranAll, ButtonTone::Normal),
        (layout.superweapons_btn, "超武全就绪", PanelButton::SuperweaponsReady, ButtonTone::Normal),
        (layout.reveal_once_btn, "全图探开", PanelButton::RevealOnce, ButtonTone::Normal),
        (layout.heal_selected_btn, "选中满血", PanelButton::HealSelected, ButtonTone::Normal),
        (layout.promote_selected_btn, promote_label.as_str(), PanelButton::PromoteSelected, ButtonTone::Primary),
        (layout.iron_selected_btn, iron_selected_label.as_str(), PanelButton::IronSelected, ButtonTone::Normal),
        (layout.buff_selected_hp_btn, "选中血量×3", PanelButton::BuffSelectedHp, ButtonTone::Normal),
        (layout.capture_selected_btn, "选中占为己有", PanelButton::CaptureSelected, ButtonTone::Primary),
        (layout.sell_selected_btn, "强制售卖选中", PanelButton::SellSelected, ButtonTone::Danger),
        (layout.teleport_selected_btn, "点图瞬移选中", PanelButton::TeleportSelectedMap, ButtonTone::Primary),
        (layout.recall_selected_btn, "超时空召回基地", PanelButton::RecallSelectedToBase, ButtonTone::Normal),
    ];
    for (rect, label, btn, tone) in buttons {
        draw_button(
            view,
            font,
            rect,
            label,
            HitTarget::Button(btn),
            state,
            pal,
            tone,
        );
    }

    let micro_header = format!(
        "贴身微操副驾与 RTS 便利 ({})",
        state.snapshot.army_template_summary
    );
    view.group_box(
        font,
        layout.combat_micro_group,
        layout.combat_micro_header,
        &micro_header,
        pal,
    );
    for &(toggle, rect) in &layout.combat_micro_toggles {
        draw_toggle_card(view, font, rect, toggle, state, pal);
    }
    let tpl_on = state.snapshot.flags.army_template_enabled;
    draw_button(
        view,
        font,
        layout.combat_template_toggle_btn,
        if tpl_on { "自动补兵:开" } else { "自动补兵:关" },
        HitTarget::Toggle(CheatToggle::ArmyTemplateEnabled),
        state,
        pal,
        if tpl_on {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.combat_template_snap_btn,
        "记住配比",
        HitTarget::Button(PanelButton::DirSnapshotTemplate),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.combat_template_clr_btn,
        "清空配比",
        HitTarget::Button(PanelButton::DirClearTemplate),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.combat_sel_idle_btn,
        "选空闲战力",
        HitTarget::Button(PanelButton::DirSelectIdleCombat),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.combat_sel_harv_btn,
        "全选采矿车",
        HitTarget::Button(PanelButton::DirSelectHarvesters),
        state,
        pal,
        ButtonTone::Normal,
    );
}

fn draw_tech_loadout_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    let tech = &state.snapshot.commander_profile.tech;
    view.group_box(
        font,
        layout.tech_top_group,
        layout.tech_top_header,
        "阵营科技树预设 & 战役锁科技穿透 (走正常科技树, 不改地图)",
        pal,
    );
    let preset_label = format!("科技预设: {}", tech.preset.label());
    draw_button(
        view,
        font,
        layout.tech_preset_btn,
        &preset_label,
        HitTarget::Button(PanelButton::TechPresetCycle),
        state,
        pal,
        if tech.preset != crate::sim::armory::TechPreset::Vanilla {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.tech_clear_custom_btn,
        "清空附加槽",
        HitTarget::Button(PanelButton::TechClearCustomUnits),
        state,
        pal,
        ButtonTone::Danger,
    );
    draw_button(
        view,
        font,
        layout.tech_bypass_lock_btn,
        if tech.bypass_map_tech_lock {
            "穿透锁科技: 开"
        } else {
            "穿透锁科技: 关"
        },
        HitTarget::Button(PanelButton::TechToggleBypassMapLock),
        state,
        pal,
        if tech.bypass_map_tech_lock {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.tech_sw_fallback_btn,
        if tech.bypass_map_sw_fallback {
            "T3替代超武: 开"
        } else {
            "T3替代超武: 关"
        },
        HitTarget::Button(PanelButton::TechToggleSwFallback),
        state,
        pal,
        if tech.bypass_map_sw_fallback {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.tech_ignore_prereq_btn,
        if tech.ignore_prerequisites {
            "忽略前置: 开"
        } else {
            "正常攀科技树"
        },
        HitTarget::Button(PanelButton::TechToggleIgnorePrereq),
        state,
        pal,
        if tech.ignore_prerequisites {
            ButtonTone::Danger
        } else {
            ButtonTone::Normal
        },
    );

    let quick_header = format!(
        "快捷附加单位到配装 ({}/32 | 更多单位可在[刷兵]页点[+加入配装])",
        tech.custom_units.len()
    );
    view.group_box(
        font,
        layout.tech_quick_group,
        layout.tech_quick_header,
        &quick_header,
        pal,
    );
    for (idx, &btn_rect) in layout.tech_quick_btns.iter().enumerate() {
        let Some((unit_id, name)) = state.snapshot.quick_tech_unit_at(idx) else {
            continue;
        };
        let on = tech.has_custom_unit(unit_id);
        let label = if on {
            format!("√ {name}")
        } else {
            format!("+ {name}")
        };
        draw_button(
            view,
            font,
            btn_rect,
            &label,
            HitTarget::Button(PanelButton::TechQuickUnitToggle(idx)),
            state,
            pal,
            if on {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
}

fn draw_armory_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    let s = layout.scale;
    let armory = &state.snapshot.commander_profile.armory;
    let rp_mult = state
        .snapshot
        .commander_profile
        .enemy_mutations
        .rp_multiplier_tenths();
    let mult_str = format!("{}.{}x", rp_mult / 10, rp_mult % 10);
    let top_header = format!(
        "指挥官军械库 2.0 (可用: {} RP | 成就: {}/10 | 敌方突变RP倍率: {mult_str})",
        armory.available_rp(),
        armory.unlocked_achievement_count(),
    );
    view.group_box(
        font,
        layout.armory_top_group,
        layout.armory_top_header,
        &top_header,
        pal,
    );
    draw_button(
        view,
        font,
        layout.armory_sandbox_btn,
        if armory.sandbox_unlock_all {
            "沙盒直通: 开 (零门槛免费)"
        } else {
            "沙盒直通: 关 (点此零门槛)"
        },
        HitTarget::Button(PanelButton::ArmoryToggleSandbox),
        state,
        pal,
        if armory.sandbox_unlock_all {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    view.sunken_crt(layout.armory_mode_badge, None, pal);
    view.text_at(
        font,
        layout.armory_mode_badge.inset(5.0 * s, 1.0 * s),
        "四阵营标准军械库",
        TEXT_MUTED,
        true,
    );

    let side_names = ["盟军军械", "苏军军械", "尤里军械", "第四阵营"];
    let cur_side = state.armory_side.min(3);
    for (i, &rect) in layout.armory_side_btns.iter().enumerate() {
        draw_button(
            view,
            font,
            rect,
            side_names[i],
            HitTarget::Button(PanelButton::ArmorySelectSide(i as u8)),
            state,
            pal,
            if cur_side as usize == i {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    let slots_header = format!(
        "{} · 兵种槽位蓝图 (2 RP/槽 · 点击切换)",
        side_names[cur_side as usize]
    );
    view.group_box(
        font,
        layout.armory_slots_group,
        layout.armory_slots_header,
        &slots_header,
        pal,
    );
    let side_offset = (cur_side as usize) * 6;
    for row in 0..6 {
        let slot_idx = side_offset + row;
        let Some(slot_def) = crate::sim::armory::ARMORY_SLOTS.get(slot_idx) else {
            break;
        };
        view.sunken_crt(layout.armory_slot_labels[row], None, pal);
        view.text_at(
            font,
            layout.armory_slot_labels[row].inset(3.0 * s, 1.0 * s),
            slot_def.slot.label_zh(),
            RA2_GOLD,
            true,
        );
        let selected_bp = armory.selected_blueprint(slot_def.key);
        let avail_cnt = state
            .snapshot
            .armory_slot_available_counts
            .get(slot_idx)
            .copied()
            .unwrap_or(0);
        let btn_label = match selected_bp {
            Some(bp) => format!("√ {}", bp.name_zh),
            None if avail_cnt > 0 => format!("原版默认 [{avail_cnt}套可选]"),
            None => "原版默认".to_owned(),
        };
        draw_button(
            view,
            font,
            layout.armory_slot_cycle_btns[row],
            &btn_label,
            HitTarget::Button(PanelButton::ArmoryCycleSlot(row)),
            state,
            pal,
            if selected_bp.is_some() {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
        draw_button(
            view,
            font,
            layout.armory_slot_reset_btns[row],
            "还原",
            HitTarget::Button(PanelButton::ArmoryResetSlot(row)),
            state,
            pal,
            if selected_bp.is_some() {
                ButtonTone::Danger
            } else {
                ButtonTone::Normal
            },
        );
    }

    view.group_box(
        font,
        layout.armory_bottom_group,
        layout.armory_bottom_header,
        "通用兵种军械升级 (2 RP/项) & 生涯成就进度条",
        pal,
    );
    let perks = [
        (0_u8, "复合装甲+25%", armory.perk_composite_armor),
        (1_u8, "穿甲火力+25%", armory.perk_ap_shells),
        (2_u8, "纳米持续回血", armory.perk_nano_repair),
        (3_u8, "心控屏蔽芯片", armory.perk_anti_mind),
    ];
    for (i, (idx, name, on)) in perks.into_iter().enumerate() {
        let label = name.to_owned();
        draw_button(
            view,
            font,
            layout.armory_perk_btns[i],
            &label,
            HitTarget::Button(PanelButton::ArmoryTogglePerk(idx)),
            state,
            pal,
            if on {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    view.sunken_crt(layout.armory_stats_box, None, pal);
    let st = &armory.stats;
    let line1 = format!(
        "击毁:{} | 造车:{} | 步兵:{} | 超武:{} | 胜场:{} (突变加成:+{} RP)",
        st.total_kills,
        st.total_vehicles_built,
        st.total_infantry_built,
        st.total_superweapons_fired,
        st.matches_won,
        armory.mutation_bonus_rp,
    );
    let b = layout.armory_stats_box.inset(6.0 * s, 2.0 * s);
    let r1 = PanelRect::new(b.x, b.y, b.w, b.h * 0.48);
    let r2 = PanelRect::new(b.x, b.y + b.h * 0.50, b.w, b.h * 0.48);
    view.text_at(font, r1, &line1, TEXT_BRIGHT, false);

    if let Some(ach) = crate::sim::armory::ArmoryAchievement::ALL
        .iter()
        .find(|a| armory.unlocked_achievements & a.bit() == 0)
    {
        let (cur, target) = ach.progress(st);
        let frac = if target == 0 {
            1.0
        } else {
            (cur as f32 / target as f32).clamp(0.0, 1.0)
        };
        let bar_w = 110.0 * s;
        let bar_h = (r2.h - 4.0 * s).max(8.0 * s);
        let bar_rect = PanelRect::new(
            r2.right() - bar_w,
            r2.y + (r2.h - bar_h) * 0.5,
            bar_w,
            bar_h,
        );
        let text_rect = PanelRect::new(r2.x, r2.y, (bar_rect.x - r2.x - 6.0 * s).max(20.0), r2.h);
        let ach_lbl = format!(
            "下一成就: {} (+{}RP) [{cur}/{target}]",
            ach.title(),
            ach.reward_rp()
        );
        view.text_at(font, text_rect, &ach_lbl, RA2_YELLOW, false);
        view.fill(bar_rect, LED_OFF_BG);
        if frac > 0.0 {
            view.fill(
                PanelRect::new(
                    bar_rect.x + 1.0,
                    bar_rect.y + 1.0,
                    ((bar_rect.w - 2.0) * frac).max(1.0),
                    (bar_rect.h - 2.0).max(1.0),
                ),
                LED_ON,
            );
        }
        view.outline(bar_rect, pal.bevel_hi, 1.0);
    } else {
        view.text_at(font, r2, "★ 全部 10 项指挥官成就已达成！", LED_ON, false);
    }
}

fn draw_enemy_mutators_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    let s = layout.scale;
    let emut = state.snapshot.commander_profile.enemy_mutations;
    view.group_box(
        font,
        layout.emut_combat_group,
        layout.emut_combat_header,
        "敌方战斗突变因子 2.0 (6项 | 开启越多，军械库成就研发点倍率越高!)",
        pal,
    );
    let combat_items = [
        (0_u8, "敌军重甲 (+50%耐久)", emut.enemy_armor_boost),
        (1_u8, "敌军狂暴 (+50%火力)", emut.enemy_damage_boost),
        (2_u8, "敌军再生 (持续回血)", emut.enemy_regen),
        (3_u8, "敌军钢铁长城 (亡语铁幕)", emut.enemy_death_iron),
        (8_u8, "复仇战士 (亡语狂暴光环)", emut.avenger),
        (9_u8, "基因裂变 (击杀进化高阶)", emut.transmutation),
    ];
    for (i, (idx, name, on)) in combat_items.into_iter().enumerate() {
        let label = if on {
            format!("● {name} [开]")
        } else {
            format!("{name} [关]")
        };
        draw_button(
            view,
            font,
            layout.emut_combat_btns[i],
            &label,
            HitTarget::Button(PanelButton::EnemyMutToggle(idx)),
            state,
            pal,
            if on {
                ButtonTone::Danger
            } else {
                ButtonTone::Normal
            },
        );
    }

    let bldg_header = format!(
        "敌方AI建筑与生产突变 2.0 (5项 | 当前活跃召唤平台: {} 座)",
        state.snapshot.enemy_portal_count
    );
    view.group_box(
        font,
        layout.emut_bldg_group,
        layout.emut_bldg_header,
        &bldg_header,
        pal,
    );
    let bldg_items = [
        (4_u8, "建造【召唤平台】刷兵", emut.enemy_summon_portals),
        (5_u8, "敌方超武突变(主动建)", emut.enemy_sw_mutation),
        (6_u8, "敌方史诗/跨阵营出兵", emut.enemy_epic_units),
        (7_u8, "战役AI进化(动态暴铺)", emut.enemy_hyper_expand),
        (10_u8, "前线空投炮塔 (空投防塔)", emut.tower_rush),
    ];
    for (i, (idx, name, on)) in bldg_items.into_iter().enumerate() {
        let label = if on {
            format!("★ {name} [开]")
        } else {
            format!("{name} [关]")
        };
        draw_button(
            view,
            font,
            layout.emut_bldg_btns[i],
            &label,
            HitTarget::Button(PanelButton::EnemyMutToggle(idx)),
            state,
            pal,
            if on {
                ButtonTone::Danger
            } else {
                ButtonTone::Normal
            },
        );
    }
    let mult_tenths = emut.rp_multiplier_tenths();
    let mult_label = format!(
        "突变→RP倍率: {}.{}x (已开{}项)",
        mult_tenths / 10,
        mult_tenths % 10,
        emut.active_count()
    );
    view.sunken_crt(layout.emut_rp_mult_badge, None, pal);
    view.text_at(
        font,
        layout.emut_rp_mult_badge.inset(5.0 * s, 1.0 * s),
        &mult_label,
        if mult_tenths > 10 { LED_ON } else { RA2_GOLD },
        true,
    );

    view.group_box(
        font,
        layout.emut_preset_group,
        layout.emut_preset_header,
        "一键突变预设 (支持战役 & 遭遇战随时开关)",
        pal,
    );
    draw_button(
        view,
        font,
        layout.emut_clear_btn,
        "清空敌方突变",
        HitTarget::Button(PanelButton::EnemyMutClearAll),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.emut_portal_preset_btn,
        "一键:虚空召唤突变",
        HitTarget::Button(PanelButton::EnemyMutPresetPortals),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.emut_hell_preset_btn,
        "一键:地狱全突变(11项)",
        HitTarget::Button(PanelButton::EnemyMutPresetHell),
        state,
        pal,
        ButtonTone::Danger,
    );
}

fn draw_mutators_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    view.group_box(
        font,
        layout.mut_controls_group,
        layout.mut_controls_header,
        "钢铁长城参数、预设与生效阵营",
        pal,
    );
    draw_button(
        view,
        font,
        layout.mut_preset_iron_btn,
        "一键钢铁长城",
        HitTarget::Button(PanelButton::MutPresetIronWall),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.mut_clear_btn,
        "清空全部词条",
        HitTarget::Button(PanelButton::MutClearAll),
        state,
        pal,
        ButtonTone::Danger,
    );
    draw_button(
        view,
        font,
        layout.mut_scope_btn,
        super::mutator_scope_label(state.snapshot.flags.mutator_scope),
        HitTarget::Button(PanelButton::MutScopeCycle),
        state,
        pal,
        ButtonTone::Normal,
    );

    let radius_label = format!(
        "铁幕范围: {} 格",
        state.snapshot.flags.effective_mut_iron_radius()
    );
    let dur_label = format!(
        "铁幕时长: {}秒",
        state.snapshot.flags.effective_mut_iron_duration_secs()
    );
    draw_button(
        view,
        font,
        layout.mut_iron_radius_minus_btn,
        "-",
        HitTarget::Button(PanelButton::MutIronRadiusMinus),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.mut_iron_radius_val_btn,
        &radius_label,
        HitTarget::Button(PanelButton::MutIronRadiusCycle),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.mut_iron_radius_plus_btn,
        "+",
        HitTarget::Button(PanelButton::MutIronRadiusPlus),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.mut_iron_dur_minus_btn,
        "-",
        HitTarget::Button(PanelButton::MutIronDurMinus),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.mut_iron_dur_val_btn,
        &dur_label,
        HitTarget::Button(PanelButton::MutIronDurCycle),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.mut_iron_dur_plus_btn,
        "+",
        HitTarget::Button(PanelButton::MutIronDurPlus),
        state,
        pal,
        ButtonTone::Normal,
    );

    view.group_box(
        font,
        layout.mut_toggles_group,
        layout.mut_toggles_header,
        "11 项高燃挑战词条 (铁幕全兵种安全)",
        pal,
    );
    for &(toggle, rect) in &layout.mut_toggles {
        draw_toggle_card(view, font, rect, toggle, state, pal);
    }
}

fn draw_helper_deploy_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    use crate::sim::ai_doctrine::{
        AiBuildMode, AiSpawnAllegiance, default_preset_for_side_in_set, presets_for_side_in_set,
        side_name_zh_for_set,
    };
    let doc = &state.snapshot.ai_doctrine;
    let preset_header = format!(
        "投放归属 · 大阵营(子阵营随机)与 5 套核心战术偏好 (存活AI:{} | 辅助:{} | 军阀:{})",
        state.snapshot.war_living_ai,
        state.snapshot.helper_ai_count,
        state.snapshot.war_warlords,
    );
    view.group_box(
        font,
        layout.ai_preset_group,
        layout.ai_preset_header,
        &preset_header,
        pal,
    );
    view.text_at(font, layout.ai_allegiance_label, "投放归属:", pal.section_text, false);
    for &(allegiance, rect) in &layout.ai_allegiance_btns {
        let active = doc.selected_allegiance == allegiance;
        let tone = if active {
            match allegiance {
                AiSpawnAllegiance::AllyHelper => ButtonTone::Primary,
                AiSpawnAllegiance::EnemyReinforcement | AiSpawnAllegiance::IndependentWarlord => {
                    ButtonTone::Danger
                }
            }
        } else {
            ButtonTone::Normal
        };
        draw_button(
            view,
            font,
            rect,
            allegiance.label_zh(),
            HitTarget::Button(PanelButton::AiSetAllegiance(allegiance)),
            state,
            pal,
            tone,
        );
    }

    view.text_at(font, layout.ai_side_label, "阵营战术:", pal.section_text, false);
    let cur_side = doc.selected_side.clamp(0, 3);
    let profile_set = state.snapshot.ai_profile_set;
    for &(side, rect) in &layout.ai_side_btns {
        let lbl = side_name_zh_for_set(side, profile_set);
        draw_button(
            view,
            font,
            rect,
            lbl,
            HitTarget::Button(PanelButton::AiSelectSide(side)),
            state,
            pal,
            if cur_side == side {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    let selected_id = if presets_for_side_in_set(cur_side, profile_set)
        .any(|p| p.id.eq_ignore_ascii_case(&doc.selected_doctrine_id))
    {
        doc.selected_doctrine_id.as_str()
    } else {
        default_preset_for_side_in_set(cur_side, profile_set).id
    };
    for (slot_idx, preset) in presets_for_side_in_set(cur_side, profile_set)
        .take(10)
        .enumerate()
    {
        let active = preset.id.eq_ignore_ascii_case(selected_id);
        draw_button(
            view,
            font,
            layout.ai_doctrine_btns[slot_idx],
            preset.name_zh,
            HitTarget::Button(PanelButton::AiSelectDoctrineSlot(slot_idx)),
            state,
            pal,
            if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    view.group_box(
        font,
        layout.ai_deploy_group,
        layout.ai_deploy_header,
        "动态AI投放与接管 ([F7]点图Shift批量 | 按Alt+A开关外交绿/红关系色)",
        pal,
    );
    draw_button(
        view,
        font,
        layout.helper_deploy_map_btn,
        "点图投放 [F7]",
        HitTarget::Button(PanelButton::HelperDeployOnMap),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.helper_deploy_base_btn,
        "基地空降 [F6]",
        HitTarget::Button(PanelButton::HelperDeployAtBase),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.helper_draft_btn,
        "征调前线",
        HitTarget::Button(PanelButton::HelperDraftArmy),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.helper_absorb_btn,
        "全面接管",
        HitTarget::Button(PanelButton::HelperAbsorbAll),
        state,
        pal,
        ButtonTone::Danger,
    );
    draw_button(
        view,
        font,
        layout.helper_dismiss_btn,
        "遣散全部AI",
        HitTarget::Button(PanelButton::HelperDismissAll),
        state,
        pal,
        ButtonTone::Danger,
    );

    view.group_box(
        font,
        layout.ai_matrix_group,
        layout.ai_matrix_header,
        "AI 强度预设 · 建设模式 · 细控开关 (选「Bug级建造」自动开启暴铺规则，可手动覆写)",
        pal,
    );
    view.text_at(font, layout.ai_build_mode_label, "建设模式:", pal.section_text, false);
    for &(mode, rect) in &layout.ai_build_mode_btns {
        let active = doc.build_mode == mode;
        let tone = if active {
            if mode == AiBuildMode::BugRush {
                ButtonTone::Danger
            } else {
                ButtonTone::Primary
            }
        } else {
            ButtonTone::Normal
        };
        draw_button(
            view,
            font,
            rect,
            mode.label_zh(),
            HitTarget::Button(PanelButton::AiSetBuildMode(mode)),
            state,
            pal,
            tone,
        );
    }

    view.text_at(font, layout.ai_prod_speed_label, "强度预设:", pal.section_text, false);
    for &(speed, rect) in &layout.ai_prod_speed_btns {
        let active = doc.prod_speed == speed;
        let tone = if active {
            if speed == crate::sim::ai_doctrine::AiProdSpeed::Burst1000 {
                ButtonTone::Danger
            } else {
                ButtonTone::Primary
            }
        } else {
            ButtonTone::Normal
        };
        draw_button(
            view,
            font,
            rect,
            speed.label_zh(),
            HitTarget::Button(PanelButton::AiSetProdSpeed(speed)),
            state,
            pal,
            tone,
        );
    }

    draw_toggle_card(
        view,
        font,
        layout.helper_protect_ore_toggle,
        CheatToggle::ProtectOreAndTechOil,
        state,
        pal,
    );
    let ally_sw_allowed = state.snapshot.flags.sw_ally_rate != 0;
    draw_button(
        view,
        font,
        layout.helper_ally_sw_btn,
        if ally_sw_allowed {
            "友方AI超武: 开"
        } else {
            "友方AI超武: 禁用"
        },
        HitTarget::Button(PanelButton::HelperAllySwToggle),
        state,
        pal,
        if ally_sw_allowed {
            ButtonTone::Primary
        } else {
            ButtonTone::Danger
        },
    );
    draw_button(
        view,
        font,
        layout.ai_fighter_aa_btn,
        if doc.allow_ai_fighter_aa {
            "战机对空: 开"
        } else {
            "战机对空: 关"
        },
        HitTarget::Button(PanelButton::AiToggleFighterAa),
        state,
        pal,
        if doc.allow_ai_fighter_aa {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.ai_unit_cap_btn,
        if doc.enforce_unit_cap {
            "兵力上限: 防卡"
        } else {
            "兵力上限: 不限"
        },
        HitTarget::Button(PanelButton::AiToggleUnitCap),
        state,
        pal,
        if doc.enforce_unit_cap {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
}

fn draw_war_director_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    let s = layout.scale;
    let doc = &state.snapshot.ai_doctrine;
    let script_header = format!(
        "AI 运行脚本选择 & 战机对空拦截增强 (当前脚本: {})",
        doc.script_profile.label_zh()
    );
    view.group_box(
        font,
        layout.ai_script_group,
        layout.ai_script_header,
        &script_header,
        pal,
    );
    for &(profile, rect) in &layout.ai_script_btns {
        draw_button(
            view,
            font,
            rect,
            profile.short_label_zh(),
            HitTarget::Button(PanelButton::AiSetScriptProfile(profile)),
            state,
            pal,
            if doc.script_profile == profile {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
    draw_button(
        view,
        font,
        layout.ai_fighter_boost_btn,
        if doc.fighter_aa_boost {
            "√ 战机对空拦截增强: 已开启 (主动起飞拦截基洛夫/轰炸机/敌方空军)"
        } else {
            "战机对空拦截增强: 关闭 (点击开启主动空中拦截与制空巡逻)"
        },
        HitTarget::Button(PanelButton::AiToggleFighterAaBoost),
        state,
        pal,
        if doc.fighter_aa_boost {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );

    let beacon_header = format!(
        "多目标战术信标面板 ({}/{} | 瞄准时按住 Shift+左键可连续标点)",
        doc.beacons.len(),
        crate::sim::ai_doctrine::MAX_AI_TACTICAL_BEACONS
    );
    view.group_box(
        font,
        layout.ai_beacons_group,
        layout.ai_beacons_header,
        &beacon_header,
        pal,
    );
    draw_button(
        view,
        font,
        layout.ai_beacon_ground_btn,
        "+对地",
        HitTarget::Button(PanelButton::AiBeaconAddGround),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.ai_beacon_air_strike_btn,
        "+空袭斩首",
        HitTarget::Button(PanelButton::AiBeaconAddAirStrike),
        state,
        pal,
        ButtonTone::Danger,
    );
    draw_button(
        view,
        font,
        layout.ai_beacon_air_btn,
        "+制空",
        HitTarget::Button(PanelButton::AiBeaconAddAir),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.ai_beacon_defend_btn,
        "+固守",
        HitTarget::Button(PanelButton::AiBeaconAddDefend),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.ai_all_out_attack_btn,
        "全军出击",
        HitTarget::Button(PanelButton::AiHelperAllOutAttack),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.dir_sw_salvo_btn,
        "超武齐射",
        HitTarget::Button(PanelButton::DirHelperSwSalvo),
        state,
        pal,
        ButtonTone::Danger,
    );
    draw_button(
        view,
        font,
        layout.ai_beacon_clear_btn,
        "清信标",
        HitTarget::Button(PanelButton::AiBeaconClearAll),
        state,
        pal,
        ButtonTone::Danger,
    );

    view.sunken_crt(layout.ai_beacon_list_box, None, pal);
    if doc.beacons.is_empty() {
        view.text_at(
            font,
            layout.ai_beacon_list_box.inset(10.0 * s, 8.0 * s),
            "暂无活跃战术信标 — 点击 [+对地 / +空袭斩首(特种机队) / +制空 / +固守] 后点图标点",
            TEXT_MUTED,
            true,
        );
    } else {
        for (slot, beacon) in doc.beacons.iter().take(layout.ai_beacon_rows.len()).enumerate() {
            let row_rect = layout.ai_beacon_rows[slot];
            view.fill(row_rect, pal.tab_bg);
            view.outline(row_rect, pal.bevel_lo, 1.0);
            let label = format!(
                "#{}  [{}]  {}  —  坐标 ({}, {})",
                beacon.id,
                beacon.kind.short_tag(),
                beacon.kind.label_zh(),
                beacon.cell.0,
                beacon.cell.1
            );
            view.text_at(
                font,
                row_rect.inset(7.0 * s, 1.0 * s),
                &label,
                RA2_YELLOW,
                false,
            );
            draw_button(
                view,
                font,
                layout.ai_beacon_revoke_btns[slot],
                "撤销",
                HitTarget::Button(PanelButton::AiBeaconRemoveSlot(slot)),
                state,
                pal,
                ButtonTone::Danger,
            );
        }
    }
}

fn draw_events_rts_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    view.group_box(
        font,
        layout.dir_events_group,
        layout.dir_events_header,
        "动态战场事件导演 (肉鸽补给 / 联军援军 / 无尽守城)",
        pal,
    );
    for &(toggle, rect) in &layout.dir_event_toggles {
        draw_toggle_card(view, font, rect, toggle, state, pal);
    }

    let rts_header = format!(
        "现代RTS编队补兵与快捷选兵 ({} | 滚轮0.2x广角已解锁)",
        state.snapshot.army_template_summary
    );
    view.group_box(
        font,
        layout.dir_rts_group,
        layout.dir_rts_header,
        &rts_header,
        pal,
    );
    draw_toggle_card(
        view,
        font,
        layout.dir_template_toggle,
        CheatToggle::ArmyTemplateEnabled,
        state,
        pal,
    );
    draw_button(
        view,
        font,
        layout.dir_template_snap_btn,
        "记住选中配比",
        HitTarget::Button(PanelButton::DirSnapshotTemplate),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.dir_template_clr_btn,
        "清空配比模板",
        HitTarget::Button(PanelButton::DirClearTemplate),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.dir_sel_idle_btn,
        "全选空闲战力 [Ctrl+Alt+Q]",
        HitTarget::Button(PanelButton::DirSelectIdleCombat),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.dir_sel_harv_btn,
        "全选采矿车 [Ctrl+Alt+E]",
        HitTarget::Button(PanelButton::DirSelectHarvesters),
        state,
        pal,
        ButtonTone::Normal,
    );

    let planes = super::strategic_airdrop_ui::normalize_strategic_airdrop_planes(
        state.strategic_airdrop_planes,
    );
    let use_custom = state.strategic_airdrop_use_custom_squad;
    view.group_box(
        font,
        layout.strategic_airdrop.events_group,
        layout.strategic_airdrop.events_header,
        "战略空降师团（战役级大场面 · 梯队运输机群 3:1 轻装混编伞降）",
        pal,
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.events_planes_8_btn,
        "8 架编队",
        HitTarget::Button(PanelButton::StrategicAirdropSetPlanes(
            super::strategic_airdrop_ui::STRATEGIC_AIRDROP_PLANES_8,
        )),
        state,
        pal,
        if planes == super::strategic_airdrop_ui::STRATEGIC_AIRDROP_PLANES_8 {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.events_planes_10_btn,
        "10 架编队",
        HitTarget::Button(PanelButton::StrategicAirdropSetPlanes(
            super::strategic_airdrop_ui::STRATEGIC_AIRDROP_PLANES_10,
        )),
        state,
        pal,
        if planes == super::strategic_airdrop_ui::STRATEGIC_AIRDROP_PLANES_10 {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.events_default_squad_btn,
        "默认 3:1 轻装师",
        HitTarget::Button(PanelButton::StrategicAirdropSetCustomSquad(false)),
        state,
        pal,
        if !use_custom {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.events_custom_squad_btn,
        "自定义编队",
        HitTarget::Button(PanelButton::StrategicAirdropSetCustomSquad(true)),
        state,
        pal,
        if use_custom {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.events_camera_center_btn,
        "空降当前镜头中心",
        HitTarget::Button(PanelButton::StrategicAirdropCameraCenter),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.events_click_map_btn,
        "点击战场选点空降",
        HitTarget::Button(PanelButton::StrategicAirdropClickMap),
        state,
        pal,
        ButtonTone::Danger,
    );

    let s = layout.scale;
    let prot_cnt = state.snapshot.protected_entity_count;
    let qol_header = format!(
        "战役关键目标护航 · AI自定义编队 · 一键通关 (受保护目标: {prot_cnt} 个)"
    );
    view.group_box(
        font,
        layout.dir_qol_group,
        layout.dir_qol_header,
        &qol_header,
        pal,
    );
    let prot_sel_lbl = if prot_cnt > 0 {
        format!("保护选中免伤 ({prot_cnt})")
    } else {
        "保护选中免伤".to_owned()
    };
    draw_button(
        view,
        font,
        layout.dir_protect_sel_btn,
        &prot_sel_lbl,
        HitTarget::Button(PanelButton::ProtectSelectedToggle),
        state,
        pal,
        if prot_cnt > 0 {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.dir_protect_map_btn,
        "点图保护目标",
        HitTarget::Button(PanelButton::ProtectClickMap),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.dir_protect_clr_btn,
        "清空全部保护",
        HitTarget::Button(PanelButton::ProtectClearAll),
        state,
        pal,
        if prot_cnt > 0 {
            ButtonTone::Danger
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.dir_ai_squad_rec_btn,
        "录制选中为AI编队",
        HitTarget::Button(PanelButton::RecordCustomAiSquad),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.dir_ai_squad_clr_btn,
        "清空AI自定义编队",
        HitTarget::Button(PanelButton::ClearCustomAiSquad),
        state,
        pal,
        ButtonTone::Normal,
    );
    let win_armed = state.instant_win_confirm_armed();
    draw_button(
        view,
        font,
        layout.dir_instant_win_btn,
        if win_armed {
            "再点确认通关!"
        } else {
            "战役一键通关"
        },
        HitTarget::Button(PanelButton::InstantWinMatch),
        state,
        pal,
        if win_armed {
            ButtonTone::Danger
        } else {
            ButtonTone::Normal
        },
    );
    view.sunken_crt(layout.dir_qol_hint_box, None, pal);
    let hb = layout.dir_qol_hint_box.inset(6.0 * s, 3.0 * s);
    let lh = hb.h / 3.0;
    let r1 = PanelRect::new(hb.x, hb.y, hb.w, lh);
    let r2 = PanelRect::new(hb.x, hb.y + lh, hb.w, lh);
    let r3 = PanelRect::new(hb.x, hb.y + 2.0 * lh, hb.w, lh);
    let squad_line = format!(
        "AI自定义编队: {} (受保护目标免受伤害且免疫友军AI误炸)",
        state.snapshot.custom_ai_squad_summary
    );
    view.text_at(font, r1, &squad_line, RA2_GOLD, false);
    view.text_at(
        font,
        r2,
        "外交色提示: 按 Alt+A 切换外交关系色(盟友统一显绿色,再按恢复各阵营颜色)",
        RA2_YELLOW,
        false,
    );
    view.text_at(
        font,
        r3,
        "观战席提示: 单人遭遇战玩家阵营下拉框最底部可选【观察者】开启全图观战",
        TEXT_BRIGHT,
        false,
    );
}

fn draw_superweapons_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    let s = layout.scale;
    let flags = state.snapshot.flags;
    view.group_box(
        font,
        layout.super_controls_group,
        layout.super_controls_header,
        "三方充能倍率 · 超武蓄能库 · Shift+左键拖动阵型",
        pal,
    );
    let pr = if flags.instant_superweapons {
        5
    } else {
        flags.sw_player_rate
    };
    draw_button(
        view,
        font,
        layout.sw_player_rate_btn,
        &format!("己方充能: {}", super::sw_player_rate_label(pr)),
        HitTarget::Button(PanelButton::SwPlayerRateCycle),
        state,
        pal,
        if pr != 1 {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.sw_ally_rate_btn,
        &format!("友方AI: {}", super::sw_ai_rate_label(flags.sw_ally_rate)),
        HitTarget::Button(PanelButton::SwAllyRateCycle),
        state,
        pal,
        if flags.sw_ally_rate == 0 {
            ButtonTone::Danger
        } else if flags.sw_ally_rate != 2 {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.sw_enemy_rate_btn,
        &format!("敌方AI: {}", super::sw_ai_rate_label(flags.sw_enemy_rate)),
        HitTarget::Button(PanelButton::SwEnemyRateCycle),
        state,
        pal,
        if flags.sw_enemy_rate == 0 {
            ButtonTone::Danger
        } else if flags.sw_enemy_rate != 2 {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );

    view.text_at(font, layout.sw_cap_label, "超武蓄能库:", pal.section_text, false);
    for &(cap, rect) in &layout.sw_cap_btns {
        draw_button(
            view,
            font,
            rect,
            super::sw_charge_cap_label(cap),
            HitTarget::Button(PanelButton::SwChargeCapPreset(cap)),
            state,
            pal,
            if flags.sw_charge_cap == cap {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    view.text_at(font, layout.sw_form_label, "Shift+拖阵型:", pal.section_text, false);
    for &(mode, rect) in &layout.sw_form_btns {
        draw_button(
            view,
            font,
            rect,
            super::sw_formation_mode_label(mode),
            HitTarget::Button(PanelButton::SwFormationMode(mode)),
            state,
            pal,
            if flags.sw_formation_mode == mode {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    view.text_at(font, layout.sw_spacing_label, "间距:", pal.section_text, false);
    let cur_spacing = flags.effective_sw_formation_spacing();
    for &(sp, rect) in &layout.sw_spacing_btns {
        draw_button(
            view,
            font,
            rect,
            &format!("{sp}格"),
            HitTarget::Button(PanelButton::SwFormationSpacing(sp)),
            state,
            pal,
            if cur_spacing == sp {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }
    draw_button(
        view,
        font,
        layout.super_charge_all_btn,
        "全部充能",
        HitTarget::Button(PanelButton::SuperweaponsReady),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.super_grant_all_btn,
        "全部授予",
        HitTarget::Button(PanelButton::SuperGrantAll),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.super_clear_btn,
        "清空",
        HitTarget::Button(PanelButton::SuperClearGranted),
        state,
        pal,
        ButtonTone::Danger,
    );

    // Search input + Clear button.
    draw_text_field(
        view,
        font,
        layout.super_search_field,
        &state.super_search,
        "搜索超级武器 (如 核弹 / 闪电 / 超时空 / Nuke)...",
        TextFieldId::SuperSearch,
        state,
        pal,
    );
    draw_button(
        view,
        font,
        layout.super_search_clear_btn,
        "清空",
        HitTarget::Button(PanelButton::SuperSearchClear),
        state,
        pal,
        ButtonTone::Normal,
    );

    // Sunken CRT Arsenal list + interactive RA2 scrollbar.
    view.sunken_crt(layout.super_list_box, None, pal);
    let total = state.filtered_super_indices.len();
    if total == 0 {
        let empty_msg = if state.super_catalog.is_empty() {
            "当前规则中没有可发射的超级武器"
        } else {
            "没有匹配的超级武器"
        };
        view.text_at(
            font,
            layout.super_list_box.inset(10.0 * s, 8.0 * s),
            empty_msg,
            TEXT_MUTED,
            false,
        );
    } else {
        for (slot, &row_rect) in layout.super_rows.iter().enumerate() {
            let idx = state.super_scroll + slot;
            let Some(&catalog_idx) = state.filtered_super_indices.get(idx) else {
                break;
            };
            let entry = &state.super_catalog[catalog_idx];
            let selected = state
                .selected_super_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&entry.id));
            let hovered = state.hovered == Some(HitTarget::Button(PanelButton::SuperRow(slot)));
            if selected {
                view.fill(row_rect, pal.row_selected);
                view.fill(
                    PanelRect::new(row_rect.x, row_rect.y, 3.0 * s, row_rect.h),
                    RA2_YELLOW,
                );
            } else if hovered {
                view.fill(row_rect, pal.row_hover);
            }

            let status = state.super_status(&entry.id);
            let trainer_granted = status.is_some_and(|st| st.trainer_granted);
            let pill_w = 54.0 * s;
            let pill_h = (row_rect.h - 6.0 * s).max(14.0 * s);
            let pill = PanelRect::new(
                row_rect.right() - pill_w - 5.0 * s,
                row_rect.y + (row_rect.h - pill_h) * 0.5,
                pill_w,
                pill_h,
            );
            let stored_charges = status.map_or(0, |st| st.stored_charges);
            let badge_text = match (trainer_granted, stored_charges > 0) {
                (true, true) => format!("[+] ×{stored_charges}"),
                (true, false) => "[+]".to_owned(),
                (false, true) => format!("×{stored_charges}"),
                (false, false) => String::new(),
            };
            let badge_w = match (trainer_granted, stored_charges > 0) {
                (true, true) => 58.0 * s,
                (true, false) => 26.0 * s,
                (false, true) => 34.0 * s,
                (false, false) => 0.0,
            };
            let label_rect = PanelRect::new(
                row_rect.x + 8.0 * s,
                row_rect.y,
                (pill.x - row_rect.x - badge_w - 14.0 * s).max(20.0),
                row_rect.h,
            );
            view.text_at(
                font,
                label_rect,
                &entry.display_name,
                if selected { RA2_YELLOW } else { TEXT_BRIGHT },
                false,
            );
            if !badge_text.is_empty() {
                let badge_rect = PanelRect::new(
                    pill.x - badge_w - 4.0 * s,
                    row_rect.y,
                    badge_w,
                    row_rect.h,
                );
                view.text_at(font, badge_rect, &badge_text, RA2_GOLD, true);
            }

            match status {
                Some(st) if st.active && st.suspended => {
                    view.fill(pill, BANNER_BG);
                    view.outline(pill, BANNER_TRIM, 1.0);
                    view.text_at(font, pill, "暂停", BANNER_TRIM, true);
                }
                Some(st) if st.active && st.ready => {
                    view.fill(pill, PRIMARY_BG);
                    view.outline(pill, LED_ON, 1.0);
                    view.text_at(font, pill, "就绪", LED_ON, true);
                }
                Some(st) if st.active => {
                    view.fill(pill, LED_OFF_BG);
                    view.outline(pill, pal.bevel_lo, 1.0);
                    let pct = format!("{}%", st.progress_pct);
                    view.text_at(font, pill, &pct, RA2_GOLD, true);
                }
                _ => {
                    view.text_at(font, pill, "--", TEXT_MUTED, true);
                }
            }
        }
    }

    // RA2 scrollbar: ^ button, sunken track + metallic thumb, v button.
    draw_button(
        view,
        font,
        layout.super_scroll_up_btn,
        "^",
        HitTarget::Button(PanelButton::SuperScrollUp),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.super_scroll_down_btn,
        "v",
        HitTarget::Button(PanelButton::SuperScrollDown),
        state,
        pal,
        ButtonTone::Normal,
    );
    view.sunken_crt(layout.super_scroll_track, None, pal);
    if total > SUPER_VISIBLE_ROWS {
        let track = layout.super_scroll_track.inset(s, s);
        let frac = (SUPER_VISIBLE_ROWS as f32 / total as f32).clamp(0.14, 1.0);
        let thumb_h = (track.h * frac).max(16.0 * s).min(track.h);
        let max_scroll = total.saturating_sub(SUPER_VISIBLE_ROWS).max(1);
        let scroll_frac = (state.super_scroll as f32 / max_scroll as f32).clamp(0.0, 1.0);
        let thumb_y = track.y + (track.h - thumb_h) * scroll_frac;
        let thumb = PanelRect::new(track.x, thumb_y, track.w, thumb_h);
        let thumb_active = state.hovered == Some(HitTarget::Button(PanelButton::SuperScrollTrack))
            || state.pressed == Some(HitTarget::Button(PanelButton::SuperScrollTrack));
        view.bevel_plate(
            thumb,
            if thumb_active { pal.btn_hover } else { pal.btn_bg },
            Some(pal.btn_sheen),
            pal.bevel_hi,
            pal.bevel_lo,
            false,
        );
    }

    // Bottom launch action bar: FIRE, + SIDEBAR, REMOVE.
    let selected_entry = state.resolved_super_entry();
    let selected_status = selected_entry.and_then(|e| state.super_status(&e.id));
    let fire_label = match selected_entry {
        Some(entry) => format!("发射: {}", entry.display_name),
        None => "发射".to_owned(),
    };
    let grant_label = match selected_status {
        Some(st) if st.active && st.ready && !st.suspended => "已在侧边栏",
        Some(st) if st.active => "立即就绪",
        _ => "+ 加入侧边栏",
    };
    let revoke_tone = if selected_status.is_some_and(|st| st.trainer_granted) {
        ButtonTone::Danger
    } else {
        ButtonTone::Normal
    };
    draw_button(
        view,
        font,
        layout.super_fire_btn,
        &fire_label,
        HitTarget::Button(PanelButton::SuperFireSelected),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.super_grant_btn,
        grant_label,
        HitTarget::Button(PanelButton::SuperGrantSelected),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.super_revoke_btn,
        "移除",
        HitTarget::Button(PanelButton::SuperRevokeSelected),
        state,
        pal,
        revoke_tone,
    );
}

fn draw_spawn_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    let s = layout.scale;
    // Search input + Clear button.
    draw_text_field(
        view,
        font,
        layout.spawn_search_field,
        &state.spawn_search,
        "搜索单位名称或ID (如 ZEP, MTNK, 犀牛, 天启)...",
        TextFieldId::SpawnSearch,
        state,
        pal,
    );
    draw_button(
        view,
        font,
        layout.spawn_search_clear_btn,
        "清空",
        HitTarget::Button(PanelButton::SpawnSearchClear),
        state,
        pal,
        ButtonTone::Normal,
    );

    // Category filter buttons (7: 全部 | 限定英雄 | 步兵 | 战车 | 海军 | 空军 | 建筑).
    for &(filter, rect) in &layout.spawn_filters {
        let active = state.spawn_filter == filter;
        draw_button(
            view,
            font,
            rect,
            filter.label(),
            HitTarget::Button(PanelButton::SpawnFilter(filter)),
            state,
            pal,
            if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    // Faction filter buttons (6: 全部 | 盟军 | 苏军 | 尤里 | 第四阵营 | 科技中立).
    for &(faction, rect) in &layout.spawn_factions {
        let active = state.spawn_faction == faction;
        draw_button(
            view,
            font,
            rect,
            faction.label(),
            HitTarget::Button(PanelButton::SpawnFaction(faction)),
            state,
            pal,
            if active {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    // Sunken unit list box + interactive RA2 scrollbar.
    view.sunken_crt(layout.spawn_list_box, None, pal);
    let total = state.filtered_indices.len();
    if total == 0 {
        view.text_at(
            font,
            layout.spawn_list_box.inset(10.0 * s, 8.0 * s),
            "未匹配到单位 (输入准确ID仍可直接刷出)",
            TEXT_MUTED,
            false,
        );
    } else {
        for (slot, &row_rect) in layout.spawn_rows.iter().enumerate() {
            let idx = state.spawn_scroll + slot;
            let Some(&catalog_idx) = state.filtered_indices.get(idx) else {
                break;
            };
            let entry = &state.catalog[catalog_idx];
            let selected = state
                .selected_spawn_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&entry.id));
            let hovered = state.hovered == Some(HitTarget::Button(PanelButton::SpawnRow(slot)));
            if selected {
                view.fill(row_rect, pal.row_selected);
                view.fill(
                    PanelRect::new(row_rect.x, row_rect.y, 3.0 * s, row_rect.h),
                    RA2_YELLOW,
                );
            } else if hovered {
                view.fill(row_rect, pal.row_hover);
            }
            let tag_w = 42.0 * s;
            let label_rect = PanelRect::new(
                row_rect.x + 8.0 * s,
                row_rect.y,
                (row_rect.w - tag_w - 10.0 * s).max(20.0),
                row_rect.h,
            );
            let tag_rect = PanelRect::new(row_rect.right() - tag_w - 4.0 * s, row_rect.y, tag_w, row_rect.h);
            let text = if entry.display_name.eq_ignore_ascii_case(&entry.id) {
                entry.id.clone()
            } else {
                format!("{}  -  {}", entry.id, entry.display_name)
            };
            view.text_at(
                font,
                label_rect,
                &text,
                if selected { RA2_YELLOW } else { TEXT_BRIGHT },
                false,
            );
            view.text_at(
                font,
                tag_rect,
                &format!("[{}]", entry.category.short_tag()),
                if selected { RA2_GOLD } else { TEXT_MUTED },
                true,
            );
        }
    }

    // RA2 scrollbar: ▲ button, sunken track + metallic thumb, ▼ button.
    draw_button(
        view,
        font,
        layout.spawn_scroll_up_btn,
        "^",
        HitTarget::Button(PanelButton::SpawnScrollUp),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.spawn_scroll_down_btn,
        "v",
        HitTarget::Button(PanelButton::SpawnScrollDown),
        state,
        pal,
        ButtonTone::Normal,
    );
    view.sunken_crt(layout.spawn_scroll_track, None, pal);
    if total > SPAWN_VISIBLE_ROWS {
        let track = layout.spawn_scroll_track.inset(s, s);
        let frac = (SPAWN_VISIBLE_ROWS as f32 / total as f32).clamp(0.14, 1.0);
        let thumb_h = (track.h * frac).max(16.0 * s).min(track.h);
        let max_scroll = total.saturating_sub(SPAWN_VISIBLE_ROWS).max(1);
        let scroll_frac = (state.spawn_scroll as f32 / max_scroll as f32).clamp(0.0, 1.0);
        let thumb_y = track.y + (track.h - thumb_h) * scroll_frac;
        let thumb = PanelRect::new(track.x, thumb_y, track.w, thumb_h);
        let thumb_active = state.hovered == Some(HitTarget::Button(PanelButton::SpawnScrollTrack))
            || state.pressed == Some(HitTarget::Button(PanelButton::SpawnScrollTrack));
        view.bevel_plate(
            thumb,
            if thumb_active { pal.btn_hover } else { pal.btn_bg },
            Some(pal.btn_sheen),
            pal.bevel_hi,
            pal.bevel_lo,
            false,
        );
    }

    // Give-to (Owner) selector row with house colour swatch.
    view.text_at(font, layout.spawn_owner_label, "归属:", pal.section_text, false);
    draw_button(
        view,
        font,
        layout.spawn_owner_prev_btn,
        "<",
        HitTarget::Button(PanelButton::SpawnOwnerPrev),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_owner_pill(view, font, layout.spawn_owner_pill, state, pal);
    draw_button(
        view,
        font,
        layout.spawn_owner_next_btn,
        ">",
        HitTarget::Button(PanelButton::SpawnOwnerNext),
        state,
        pal,
        ButtonTone::Normal,
    );
    let is_me = state.active_spawn_owner().is_none_or(|h| h.is_local);
    draw_button(
        view,
        font,
        layout.spawn_owner_me_btn,
        "己方",
        HitTarget::Button(PanelButton::SpawnOwnerResetMe),
        state,
        pal,
        if is_me {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );

    // Count input + 1..=2000 quick presets.
    view.text_at(font, layout.spawn_count_label, "数量:", pal.section_text, false);
    draw_text_field(
        view,
        font,
        layout.spawn_count_field,
        &state.spawn_count_input,
        "10",
        TextFieldId::SpawnCount,
        state,
        pal,
    );
    let current_count = state.parsed_spawn_count();
    for &(preset, rect) in &layout.spawn_count_presets {
        draw_button(
            view,
            font,
            rect,
            &preset.to_string(),
            HitTarget::Button(PanelButton::SpawnCountPreset(preset)),
            state,
            pal,
            if current_count == preset {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        );
    }

    // Inherit initial rank toggle row.
    draw_toggle_card(
        view,
        font,
        layout.spawn_inherit_rank_toggle,
        CheatToggle::SpawnInheritRank,
        state,
        pal,
    );

    // Primary launch buttons.
    let resolved_id = state.resolved_spawn_id().unwrap_or("...");
    let click_label = match state.active_spawn_owner() {
        Some(owner) if !owner.is_local => {
            format!("点击地图刷兵: {current_count}x {resolved_id} -> {}", owner.display_name)
        }
        _ => format!("点击地图刷兵: {current_count}x {resolved_id}"),
    };
    draw_button(
        view,
        font,
        layout.spawn_click_map_btn,
        &click_label,
        HitTarget::Button(PanelButton::SpawnClickMap),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.spawn_at_base_btn,
        "基地附近刷出",
        HitTarget::Button(PanelButton::SpawnAtBase),
        state,
        pal,
        ButtonTone::Normal,
    );
    let in_loadout = state
        .snapshot
        .commander_profile
        .tech
        .has_custom_unit(resolved_id);
    draw_button(
        view,
        font,
        layout.spawn_attach_tech_btn,
        if in_loadout { "√ 已入配装" } else { "+加入配装" },
        HitTarget::Button(PanelButton::SpawnToggleLoadout),
        state,
        pal,
        if in_loadout {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );

    // 1-row quick trigger for "战略空降师团（战役级大场面）".
    let planes_lbl = super::strategic_airdrop_ui::strategic_airdrop_planes_label(
        state.strategic_airdrop_planes,
    );
    let squad_lbl = super::strategic_airdrop_ui::strategic_airdrop_squad_label(
        state.strategic_airdrop_use_custom_squad,
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.spawn_planes_toggle_btn,
        planes_lbl,
        HitTarget::Button(PanelButton::StrategicAirdropTogglePlanes),
        state,
        pal,
        ButtonTone::Normal,
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.spawn_squad_toggle_btn,
        squad_lbl,
        HitTarget::Button(PanelButton::StrategicAirdropToggleCustomSquad),
        state,
        pal,
        if state.strategic_airdrop_use_custom_squad {
            ButtonTone::Primary
        } else {
            ButtonTone::Normal
        },
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.spawn_camera_center_btn,
        "空降当前镜头中心",
        HitTarget::Button(PanelButton::StrategicAirdropCameraCenter),
        state,
        pal,
        ButtonTone::Primary,
    );
    draw_button(
        view,
        font,
        layout.strategic_airdrop.spawn_click_map_btn,
        "点击战场选点空降",
        HitTarget::Button(PanelButton::StrategicAirdropClickMap),
        state,
        pal,
        ButtonTone::Danger,
    );
}

fn draw_ai_tab(
    view: &mut CheatPanelView,
    state: &CheatPanelData,
    layout: &PanelLayout,
    font: &BitFont,
    pal: &ConsolePalette,
) {
    let s = layout.scale;
    let total = state.snapshot.ai_computers.len();
    // The header carries the total: a list cut at AI_VISIBLE_ROWS still tells
    // the player how many computers the match has.
    let header = format!("电脑玩家实时调级 ({total})");
    view.group_box(font, layout.ai_group, layout.ai_group_header, &header, pal);

    if total == 0 {
        view.text_at(
            font,
            layout.ai_rows[0],
            "本局没有存活的电脑玩家",
            TEXT_MUTED,
            false,
        );
        return;
    }

    for (slot, &name_rect) in layout.ai_rows.iter().enumerate() {
        let Some(entry) = state.snapshot.ai_computers.get(slot) else {
            break;
        };
        view.sunken_crt(name_rect, None, pal);

        let swatch_size = 12.0 * s;
        let swatch = PanelRect::new(
            name_rect.x + 6.0 * s,
            name_rect.y + (name_rect.h - swatch_size) * 0.5,
            swatch_size,
            swatch_size,
        );
        view.fill(
            swatch,
            Rgba(
                entry.color_rgb[0],
                entry.color_rgb[1],
                entry.color_rgb[2],
                255,
            ),
        );
        view.outline(swatch, BLACK_SEAM, 1.0);

        // Spell the current difficulty out on the right of the name bar; with the
        // highlighted button it stays readable without comparing three button tones.
        let tag_w = 52.0 * s;
        let tag = PanelRect::new(
            name_rect.right() - tag_w - 5.0 * s,
            name_rect.y,
            tag_w,
            name_rect.h,
        );
        let label_rect = PanelRect::new(
            swatch.right() + 7.0 * s,
            name_rect.y,
            (tag.x - swatch.right() - 12.0 * s).max(1.0),
            name_rect.h,
        );
        view.text_at(font, label_rect, &entry.display_name, TEXT_BRIGHT, false);
        view.text_at(
            font,
            tag,
            ai_difficulty_label(entry.difficulty),
            RA2_GOLD,
            true,
        );

        for (index, &btn_rect) in layout.ai_difficulty_btns[slot].iter().enumerate() {
            let difficulty = AI_DIFFICULTY_ORDER[index];
            draw_button(
                view,
                font,
                btn_rect,
                ai_difficulty_label(difficulty),
                HitTarget::Button(PanelButton::AiDifficulty(slot, difficulty)),
                state,
                pal,
                if entry.difficulty == difficulty {
                    ButtonTone::Primary
                } else {
                    ButtonTone::Normal
                },
            );
        }
    }
}

fn draw_owner_pill(
    view: &mut CheatPanelView,
    font: &BitFont,
    rect: PanelRect,
    state: &CheatPanelData,
    pal: &ConsolePalette,
) {
    let s = view.scale;
    let target = HitTarget::Button(PanelButton::SpawnOwnerNext);
    let hovered = state.hovered == Some(target);
    view.sunken_crt(rect, hovered.then_some(RA2_YELLOW), pal);
    let (label, swatch_rgb, is_other) = match state.active_spawn_owner() {
        Some(entry) => (entry.display_name.as_str(), entry.color_rgb, !entry.is_local),
        None => ("己方 (本地玩家)", [255, 224, 72], false),
    };
    let swatch_size = 13.0 * s;
    let swatch = PanelRect::new(
        rect.x + 6.0 * s,
        rect.y + (rect.h - swatch_size) * 0.5,
        swatch_size,
        swatch_size,
    );
    view.fill(swatch, Rgba(swatch_rgb[0], swatch_rgb[1], swatch_rgb[2], 255));
    view.outline(swatch, BLACK_SEAM, 1.0);
    let text_rect = PanelRect::new(
        swatch.right() + 7.0 * s,
        rect.y,
        (rect.right() - swatch.right() - 10.0 * s).max(1.0),
        rect.h,
    );
    let text_color = if is_other {
        Rgba(
            swatch_rgb[0].saturating_add(50),
            swatch_rgb[1].saturating_add(50),
            swatch_rgb[2].saturating_add(50),
            255,
        )
    } else {
        RA2_YELLOW
    };
    view.text_at(font, text_rect, label, text_color, false);
}

#[derive(Clone, Copy)]
enum ButtonTone {
    Normal,
    Primary,
    Danger,
}

fn draw_button(
    view: &mut CheatPanelView,
    font: &BitFont,
    rect: PanelRect,
    label: &str,
    target: HitTarget,
    state: &CheatPanelData,
    pal: &ConsolePalette,
    tone: ButtonTone,
) {
    let s = view.scale;
    let hovered = state.hovered == Some(target);
    let pressed = state.pressed == Some(target);
    let (bg, hi, lo, text_color) = match tone {
        ButtonTone::Normal => (
            if pressed {
                pal.btn_pressed
            } else if hovered {
                pal.btn_hover
            } else {
                pal.btn_bg
            },
            if hovered { RA2_YELLOW } else { pal.btn_hi },
            pal.btn_lo,
            if hovered { RA2_YELLOW } else { TEXT_BRIGHT },
        ),
        ButtonTone::Primary => (
            if pressed {
                PRIMARY_PRESSED
            } else if hovered {
                PRIMARY_HOVER
            } else {
                PRIMARY_BG
            },
            if hovered { RA2_YELLOW } else { PRIMARY_HI },
            PRIMARY_LO,
            RA2_YELLOW,
        ),
        ButtonTone::Danger => (
            if pressed {
                DANGER_PRESSED
            } else if hovered {
                DANGER_HOVER
            } else {
                DANGER_BG
            },
            if hovered { RA2_YELLOW } else { DANGER_HI },
            DANGER_LO,
            if hovered { RA2_YELLOW } else { TEXT_BRIGHT },
        ),
    };
    view.bevel_plate(rect, bg, Some(pal.btn_sheen), hi, lo, pressed);
    let shift = if pressed { s } else { 0.0 };
    let text_rect = PanelRect::new(
        rect.x + 4.0 * s + shift,
        rect.y + s + shift,
        (rect.w - 8.0 * s).max(1.0),
        (rect.h - 2.0 * s).max(1.0),
    );
    view.text_at(font, text_rect, label, text_color, true);
}

fn draw_toggle_card(
    view: &mut CheatPanelView,
    font: &BitFont,
    rect: PanelRect,
    toggle: CheatToggle,
    state: &CheatPanelData,
    pal: &ConsolePalette,
) {
    let s = view.scale;
    let target = HitTarget::Toggle(toggle);
    let hovered = state.hovered == Some(target);
    let pressed = state.pressed == Some(target);
    let checked = toggle.is_set(&state.snapshot.flags);
    let bg = if pressed {
        pal.btn_pressed
    } else if checked {
        if hovered { PRIMARY_HOVER } else { LED_ON_BG }
    } else if hovered {
        pal.btn_hover
    } else {
        pal.btn_bg
    };
    let hi = if hovered {
        RA2_YELLOW
    } else if checked {
        PRIMARY_HI
    } else {
        pal.btn_hi
    };
    let lo = if checked { PRIMARY_LO } else { pal.btn_lo };
    view.bevel_plate(rect, bg, Some(pal.btn_sheen), hi, lo, pressed);

    // Vertical glowing LED status strip on the left.
    let led_w = 5.0 * s;
    let led = PanelRect::new(rect.x + 4.0 * s, rect.y + 4.0 * s, led_w, (rect.h - 8.0 * s).max(4.0));
    view.fill(led, if checked { LED_ON } else { LED_OFF });
    view.outline(led, BLACK_SEAM, 1.0);

    // Explicit ON/OFF badge on the right.
    let pill_w = 34.0 * s;
    let pill_h = (rect.h - 10.0 * s).max(14.0 * s);
    let pill = PanelRect::new(
        rect.right() - pill_w - 6.0 * s,
        rect.y + (rect.h - pill_h) * 0.5,
        pill_w,
        pill_h,
    );
    view.fill(pill, if checked { PRIMARY_BG } else { LED_OFF_BG });
    view.outline(pill, if checked { LED_ON } else { pal.bevel_lo }, 1.0);
    view.text_at(
        font,
        pill,
        if checked { "开" } else { "关" },
        if checked { LED_ON } else { TEXT_MUTED },
        true,
    );

    let shift = if pressed { s } else { 0.0 };
    let label_rect = PanelRect::new(
        led.right() + 7.0 * s + shift,
        rect.y + shift,
        (pill.x - led.right() - 11.0 * s).max(1.0),
        rect.h,
    );
    view.text_at(
        font,
        label_rect,
        toggle.label(),
        if checked { RA2_YELLOW } else { TEXT_BRIGHT },
        false,
    );
}

fn draw_text_field(
    view: &mut CheatPanelView,
    font: &BitFont,
    rect: PanelRect,
    value: &str,
    placeholder: &str,
    id: TextFieldId,
    state: &CheatPanelData,
    pal: &ConsolePalette,
) {
    let s = view.scale;
    let focused = state.focused_field == Some(id);
    let hovered = state.hovered == Some(HitTarget::TextField(id));
    let border = if focused {
        Some(RA2_YELLOW)
    } else if hovered {
        Some(pal.bevel_hi)
    } else {
        None
    };
    view.sunken_crt(rect, border, pal);
    let inner = rect.inset(6.0 * s, 1.0 * s);
    if value.is_empty() && !focused {
        view.text_at(font, inner, placeholder, TEXT_MUTED, false);
    } else if focused {
        let shown = format!("{value}|");
        view.text_at(font, inner, &shown, RA2_YELLOW, false);
    } else {
        view.text_at(font, inner, value, TEXT_BRIGHT, false);
    }
}

fn whole(rect: PanelRect) -> Rect {
    let left = rect.x.floor() as i32;
    let top = rect.y.floor() as i32;
    Rect::new(
        left,
        top,
        ((rect.x + rect.w).ceil() as i32)
            .saturating_sub(left)
            .max(1),
        ((rect.y + rect.h).ceil() as i32)
            .saturating_sub(top)
            .max(1),
    )
}

fn format_credits(amount: i32) -> String {
    let negative = amount < 0;
    let digits = amount.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if negative {
        out.push('-');
    }
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}
