//! `Games.Window` — 5-column virtualized 2:3 portrait library (width 920, `ShowInTaskbar = true`).
//!
//! Contracts enforced (`DESIGN.md` §4):
//! - Single-row toolbar (`Search Games | Sort | Import | Add Game | Settings`) without game count.
//! - 5 columns × up to 3 complete rows of 165×248 2:3 `PortraitGameCard`s; whole-row scroll;
//!   work-area fallback reduces complete rows rather than clipping a partial row.
//! - NO card-level hover tooltip on `PortraitGameCard`.
//! - Anchored library settings popover (`RoundedPasswordBoxStyle` SteamGridDB key + Clear Cache).
//! - Lazy `PortraitArtworkCache` released immediately on hide/close.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use preysense_core::games::GameStorePlatform;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, CARD_HOVER_SCALE, CARD_PRESS_SCALE, CardAction, CardArtworkBitmap,
    CardMotionState, GameCardItem, PasswordBox, PortraitGameCard, SearchBox, ThemedIcon,
    VirtualPortraitGrid, WindowTitleBar, sample_portrait_card_motion, sync_portrait_card_motion,
};
use preysense_ui::dpi::DpiScale;
use preysense_ui::dpi::{DipPoint, DipRect, PxRect};
use preysense_ui::motion::{
    AnimatedProperty, DURATION_HOVER, DURATION_PRESS, Easing, MotionEngine, TrackKey,
    animations_allowed_for, control_child_node_id,
};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, ThemeTokens, TypographyTokens};
use preysense_ui::uia::{UiaControlKind, UiaTreeStore};

use super::overlay_settings::PopupLayout;
use crate::automation_ids;
use crate::game_library_view_state::{
    GAMES_WINDOW_BOTTOM_MARGIN_DIP, GAMES_WINDOW_DEFAULT_ROWS, GameSortEntry,
    GameSortOrder, GameStoreKind, sort_games,
};
use crate::window_specs::WindowSurfaceId;
use preysense_ui::window::MouseButton;

use super::artwork_cache::{
    ArtworkViewHandle, DecodedPortraitBitmap, PortraitArtworkCache, RoundedCacheKey,
    SharedArtworkBitmap, SharedArtworkStore, earliest_deadline,
};
use super::common::{
    HwViewAction, HwViewContext, HwViewSurface, clamped_portrait_grid_viewport,
    dip_rect_to_screen_px, draw_localized_title_bar, finish_uia_root, push_close_button_uia,
    push_uia_node, standard_content_rect,
};

/// Per-view handle onto the shared, bounded cache of cover-cropped,
/// anti-aliased rounded-corner PBGRA bitmaps decoded off the UI thread.
#[derive(Debug)]
pub(super) struct RoundedArtworkCache(ArtworkViewHandle);

impl Default for RoundedArtworkCache {
    fn default() -> Self {
        Self(ArtworkViewHandle::new(SharedArtworkStore::shared(
            prepare_cover_rounded_pbgra,
        )))
    }
}

impl RoundedArtworkCache {
    pub(super) fn is_active(&self) -> bool {
        self.0.is_active()
    }

    pub(super) fn set_active(&mut self, active: bool) {
        self.0.set_active(active);
    }

    pub(super) fn invalidate_path(&mut self, path: &str) {
        self.0.invalidate_path(path);
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn revalidate(&mut self) {
        self.0.revalidate();
    }

    pub(super) fn poll(&mut self) -> bool {
        self.0.poll()
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.0.next_deadline(now)
    }

    fn ensure_entry(
        &mut self,
        path: &str,
        rect: DipRect,
        radius_dip: f32,
        dpi: DpiScale,
        title_gradient: bool,
    ) -> Option<(u64, &SharedArtworkBitmap)> {
        if !self.0.is_active() || path.trim().is_empty() || rect.is_empty() {
            return None;
        }
        let radius_px = (radius_dip * dpi.dpi_x as f32 / 96.0).max(0.0);
        let key = RoundedCacheKey {
            path_lower: path.trim().to_ascii_lowercase(),
            target_w_px: dpi.dip_to_px_x(rect.width).max(1) as u32,
            target_h_px: dpi.dip_to_px_y(rect.height).max(1) as u32,
            radius_x10: (radius_px * 10.0).round() as u32,
            title_gradient,
        };
        let base_key = hash_rounded_artwork_key(&key, 0);
        let bmp = self.0.get(key, path, radius_px)?;
        let cache_key = base_key ^ bmp.serial.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        Some((cache_key, bmp))
    }

    pub(super) fn bitmap_for(
        &mut self,
        path: &str,
        rect: DipRect,
        radius_dip: f32,
        dpi: DpiScale,
        title_gradient: bool,
    ) -> Option<CardArtworkBitmap<'_>> {
        let (cache_key, bmp) = self.ensure_entry(path, rect, radius_dip, dpi, title_gradient)?;
        Some(CardArtworkBitmap {
            cache_key,
            width_px: bmp.width_px,
            height_px: bmp.height_px,
            pixels_pbgra: &bmp.pixels_pbgra,
            has_title_gradient: title_gradient,
        })
    }

    pub(super) fn draw_bitmap(
        &mut self,
        canvas: &mut Canvas<'_>,
        path: &str,
        rect: DipRect,
        radius_dip: f32,
        dpi: DpiScale,
    ) -> Result<bool, RenderError> {
        let Some((cache_key, bmp)) = self.ensure_entry(path, rect, radius_dip, dpi, false) else {
            return Ok(false);
        };
        canvas.draw_pbgra_bitmap(
            cache_key,
            bmp.width_px,
            bmp.height_px,
            &bmp.pixels_pbgra,
            rect,
        )
    }
}

fn hash_rounded_artwork_key(key: &RoundedCacheKey, revision: u64) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.path_lower.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    for v in [
        u64::from(key.target_w_px),
        u64::from(key.target_h_px),
        u64::from(key.radius_x10),
        u64::from(key.title_gradient),
        revision,
    ] {
        for b in v.to_le_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    // Separate namespace from personalization boot-logo keys.
    hash ^ 0x4152_5457_4f52_4b00
}

fn prepare_cover_rounded_pbgra(
    src: &DecodedPortraitBitmap,
    dst_w: u32,
    dst_h: u32,
    radius_px: f32,
    title_gradient: bool,
) -> Option<Vec<u8>> {
    let src_w = src.width_px;
    let src_h = src.height_px;
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    let src_expected = (src_w as usize)
        .checked_mul(src_h as usize)?
        .checked_mul(4)?;
    if src.pixels_pbgra.len() < src_expected {
        return None;
    }
    let dst_len = (dst_w as usize)
        .checked_mul(dst_h as usize)?
        .checked_mul(4)?;
    let mut out = if src_w == dst_w && src_h == dst_h {
        src.pixels_pbgra[..src_expected].to_vec()
    } else if src_w.saturating_mul(2) < dst_w && src_h.saturating_mul(2) < dst_h {
        // Keep small fallback icons centered at native resolution rather than blurring.
        let mut buf = vec![0u8; dst_len];
        let ox = ((dst_w - src_w) / 2) as usize;
        let oy = ((dst_h - src_h) / 2) as usize;
        let row_bytes = (src_w as usize) * 4;
        for y in 0..src_h as usize {
            let src_off = y * row_bytes;
            let dst_off = ((oy + y) * (dst_w as usize) + ox) * 4;
            buf[dst_off..dst_off + row_bytes]
                .copy_from_slice(&src.pixels_pbgra[src_off..src_off + row_bytes]);
        }
        buf
    } else {
        // Centered uniform "cover" crop preserving aspect ratio with bilinear sampling
        // in premultiplied BGRA space.
        let src_aspect = src_w as f64 / src_h as f64;
        let dst_aspect = dst_w as f64 / dst_h as f64;
        let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
            let cw = (src_h as f64 * dst_aspect).clamp(1.0, src_w as f64);
            ((src_w as f64 - cw) * 0.5, 0.0, cw, src_h as f64)
        } else {
            let ch = (src_w as f64 / dst_aspect).clamp(1.0, src_h as f64);
            (0.0, (src_h as f64 - ch) * 0.5, src_w as f64, ch)
        };
        let mut buf = vec![0u8; dst_len];
        let sw_max = (src_w - 1) as f64;
        let sh_max = (src_h - 1) as f64;
        let src_stride = (src_w as usize) * 4;
        for dy in 0..dst_h {
            let sy =
                (crop_y + ((dy as f64 + 0.5) / dst_h as f64) * crop_h - 0.5).clamp(0.0, sh_max);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min((src_h - 1) as usize);
            let fy = (sy - y0 as f64) as f32;
            let ify = 1.0 - fy;
            for dx in 0..dst_w {
                let sx =
                    (crop_x + ((dx as f64 + 0.5) / dst_w as f64) * crop_w - 0.5).clamp(0.0, sw_max);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min((src_w - 1) as usize);
                let fx = (sx - x0 as f64) as f32;
                let ifx = 1.0 - fx;

                let p00 = y0 * src_stride + x0 * 4;
                let p10 = y0 * src_stride + x1 * 4;
                let p01 = y1 * src_stride + x0 * 4;
                let p11 = y1 * src_stride + x1 * 4;
                let w00 = ifx * ify;
                let w10 = fx * ify;
                let w01 = ifx * fy;
                let w11 = fx * fy;
                let di = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
                for c in 0..4 {
                    let v = src.pixels_pbgra[p00 + c] as f32 * w00
                        + src.pixels_pbgra[p10 + c] as f32 * w10
                        + src.pixels_pbgra[p01 + c] as f32 * w01
                        + src.pixels_pbgra[p11 + c] as f32 * w11;
                    buf[di + c] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        buf
    };

    if title_gradient {
        PortraitGameCard::apply_title_gradient(&mut out, dst_w);
    }

    // Anti-aliased rounded-corner alpha mask applied strictly to the four corner quadrants.
    let r = radius_px.min(dst_w as f32 * 0.5).min(dst_h as f32 * 0.5);
    if r > 0.01 {
        let r_ceil = (r + 1.0).ceil() as u32;
        let wf = dst_w as f32;
        let hf = dst_h as f32;
        for dy in 0..dst_h {
            if dy >= r_ceil && dy < dst_h.saturating_sub(r_ceil) {
                continue;
            }
            let py = dy as f32 + 0.5;
            let cy = if py < r {
                r
            } else if py > hf - r {
                hf - r
            } else {
                continue;
            };
            for dx in 0..dst_w {
                if dx >= r_ceil && dx < dst_w.saturating_sub(r_ceil) {
                    continue;
                }
                let px = dx as f32 + 0.5;
                let cx = if px < r {
                    r
                } else if px > wf - r {
                    wf - r
                } else {
                    continue;
                };
                let dist = ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt() - r;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov < 1.0 {
                    let di = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
                    out[di] = (out[di] as f32 * cov).round() as u8;
                    out[di + 1] = (out[di + 1] as f32 * cov).round() as u8;
                    out[di + 2] = (out[di + 2] as f32 * cov).round() as u8;
                    out[di + 3] = (out[di + 3] as f32 * cov).round() as u8;
                }
            }
        }
    }
    Some(out)
}

/// Draws a realized `PortraitGameCard` grid using `PortraitGameCard::draw_animated`
/// so rounded cover artwork scales cleanly inside the clipped card frame alongside
/// animated hover/focus overlays.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_clamped_portrait_grid_with_artwork<'a>(
    grid: &VirtualPortraitGrid,
    artwork_for: impl Fn(&str) -> Option<&'a str>,
    motion_for: impl Fn(usize, &PortraitGameCard) -> CardMotionState,
    cache: &RefCell<RoundedArtworkCache>,
    canvas: &mut Canvas<'_>,
    origin: DipPoint,
    available_height_dip: f32,
    theme: &ThemeTokens,
    locale: &str,
    dpi: DpiScale,
) -> Result<(), RenderError> {
    let total_rows = grid.total_rows();
    if total_rows == 0 {
        return Ok(());
    }
    let (visible_rows, scroll_row) = clamped_portrait_grid_viewport(grid, available_height_dip);
    let clip_h = grid.layout.viewport_height_for_rows(visible_rows);
    let clip_pad = 6.0;
    let clip = DipRect::new(
        origin.x - clip_pad,
        origin.y - clip_pad,
        grid.layout.grid_content_width() + clip_pad * 2.0,
        clip_h + clip_pad * 2.0,
    );
    let range = grid
        .layout
        .visible_row_range(scroll_row, visible_rows, total_rows);
    let cols = grid.layout.columns.max(1);
    canvas.push_clip(clip);
    let res = (|| -> Result<(), RenderError> {
        for row in range {
            for col in 0..cols {
                let idx = row * cols + col;
                if idx >= grid.items.len() {
                    break;
                }
                let card = &grid.items[idx];
                let local = grid.layout.slot_rect(idx, grid.items.len(), scroll_row);
                let rect = DipRect::new(
                    origin.x + local.x,
                    origin.y + local.y,
                    local.width,
                    local.height,
                );
                let motion = motion_for(idx, card);
                let art_path = artwork_for(&card.item.id).filter(|p| !p.trim().is_empty());
                if let Some(path) = art_path
                    && cache.borrow().is_active()
                {
                    let mut cache_ref = cache.borrow_mut();
                    let bmp = cache_ref.bitmap_for(
                        path,
                        rect,
                        RadiiTokens::PORTRAIT_CARD,
                        dpi,
                        !card.is_preview,
                    );
                    card.draw_animated(canvas, rect, theme, locale, bmp, motion)?;
                } else {
                    card.draw_animated(canvas, rect, theme, locale, None, motion)?;
                }
            }
        }
        Ok(())
    })();
    canvas.pop_clip();
    res
}

const CARD_MOTION_NODE_BASE: u64 = 0x3700_0000;

fn transition_card_motion(
    engine: &mut MotionEngine,
    node_id: u64,
    prev: (bool, bool, bool),
    next: (bool, bool, bool),
    now: Instant,
) {
    let scale_key = TrackKey::new(node_id, AnimatedProperty::Scale);
    let alpha_key = TrackKey::new(node_id, AnimatedProperty::Opacity);
    if prev == (false, false, false)
        || (engine.current_float(scale_key).is_some() && engine.current_float(alpha_key).is_some())
    {
        sync_portrait_card_motion(engine, node_id, next.0, next.1, next.2, now);
        return;
    }
    let (ph, pp, pf) = prev;
    let (nh, np, nf) = next;
    let prev_scale = if ph {
        if pp {
            CARD_PRESS_SCALE
        } else {
            CARD_HOVER_SCALE
        }
    } else {
        1.0
    };
    let prev_alpha = if ph || pf { 1.0 } else { 0.0 };
    let next_scale = if nh {
        if np {
            CARD_PRESS_SCALE
        } else {
            CARD_HOVER_SCALE
        }
    } else {
        1.0
    };
    let next_alpha = if nh || nf { 1.0 } else { 0.0 };
    // Seed any settled property whose completed track was evicted so press/leave
    // transitions never snap or flash from default 1.0 / 0.0.
    let cur_scale = engine.current_float(scale_key).unwrap_or(prev_scale);
    let cur_alpha = engine.current_float(alpha_key).unwrap_or(prev_alpha);
    if (cur_scale - next_scale).abs() >= 0.0005 {
        let dur = if np { DURATION_PRESS } else { DURATION_HOVER };
        engine.start_float(scale_key, cur_scale, next_scale, dur, Easing::EaseOut, now);
    }
    if (cur_alpha - next_alpha).abs() >= 0.0005 {
        engine.start_float(
            alpha_key,
            cur_alpha,
            next_alpha,
            DURATION_HOVER,
            Easing::EaseOut,
            now,
        );
    }
}

/// Games and Quick Gaming use the same work-area clamping, slot_rect (including
/// centered incomplete launcher rows), and demand-driven per-card motion scheduler.
#[derive(Debug, Default)]
pub(super) struct GridPointer {
    hovered: Option<usize>,
    pressed: Option<(MouseButton, CardAction, String)>,
    wheel_remainder: f32,
    motion: MotionEngine,
    last_motion_states: HashMap<usize, (bool, bool, bool)>,
}

impl GridPointer {
    pub(super) fn card_node_id(idx: usize) -> u64 {
        control_child_node_id(CARD_MOTION_NODE_BASE, idx)
    }

    pub(super) fn card_motion(&self, idx: usize, card: &PortraitGameCard) -> CardMotionState {
        if card.is_preview {
            return CardMotionState::default();
        }
        sample_portrait_card_motion(
            &self.motion,
            Self::card_node_id(idx),
            card.is_hovered,
            card.is_pressed,
            card.is_navigation_focused,
        )
    }

    pub(super) fn set_animations_allowed(&mut self, allowed: bool) {
        self.motion.set_animations_allowed(allowed);
        if !allowed {
            self.last_motion_states.clear();
        }
    }

    pub(super) fn poll_motion(&mut self, now: Instant) -> bool {
        !self.motion.tick(now).is_empty()
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.motion.next_deadline(now)
    }

    /// Starts or updates card motion tracks strictly when a card's
    /// `(is_hovered, is_pressed, is_navigation_focused)` state changes.
    pub(super) fn sync_card_motion(&mut self, grid: &VirtualPortraitGrid, now: Instant) -> bool {
        let mut changed = false;
        let prev_indices: Vec<usize> = self.last_motion_states.keys().copied().collect();
        for idx in prev_indices {
            let next_state = grid
                .items
                .get(idx)
                .filter(|c| !c.is_preview)
                .map(|c| (c.is_hovered, c.is_pressed, c.is_navigation_focused))
                .unwrap_or((false, false, false));
            let Some(&prev_state) = self.last_motion_states.get(&idx) else {
                continue;
            };
            if prev_state != next_state {
                transition_card_motion(
                    &mut self.motion,
                    Self::card_node_id(idx),
                    prev_state,
                    next_state,
                    now,
                );
                if next_state == (false, false, false) {
                    self.last_motion_states.remove(&idx);
                } else {
                    self.last_motion_states.insert(idx, next_state);
                }
                changed = true;
            }
        }
        for (idx, card) in grid.items.iter().enumerate() {
            if card.is_preview {
                continue;
            }
            let next_state = (card.is_hovered, card.is_pressed, card.is_navigation_focused);
            if next_state != (false, false, false) && !self.last_motion_states.contains_key(&idx) {
                transition_card_motion(
                    &mut self.motion,
                    Self::card_node_id(idx),
                    (false, false, false),
                    next_state,
                    now,
                );
                self.last_motion_states.insert(idx, next_state);
                changed = true;
            }
        }
        changed
    }

    pub(super) fn leave(&mut self, grid: &mut VirtualPortraitGrid) -> bool {
        if let Some(card) = self.hovered.take().and_then(|i| grid.items.get_mut(i)) {
            card.is_hovered = false;
            card.is_pressed = false;
            card.configure_hovered = false;
            card.favorite_hovered = false;
        }
        self.pressed = None;
        self.sync_card_motion(grid, Instant::now())
    }

    pub(super) fn reset(&mut self, grid: &mut VirtualPortraitGrid) {
        if let Some(card) = self.hovered.take().and_then(|i| grid.items.get_mut(i)) {
            card.is_hovered = false;
            card.is_pressed = false;
            card.configure_hovered = false;
            card.favorite_hovered = false;
        }
        self.pressed = None;
        self.wheel_remainder = 0.0;
        self.motion.clear_all();
        self.last_motion_states.clear();
    }

    fn slot(grid: &VirtualPortraitGrid, area: DipRect, pt: DipPoint) -> Option<(usize, DipRect)> {
        if !area.contains(pt) {
            return None;
        }
        let (rows, scroll) = clamped_portrait_grid_viewport(grid, area.height);
        let cols = grid.layout.columns.max(1);
        for i in scroll * cols..((scroll + rows) * cols).min(grid.items.len()) {
            let r = grid.layout.slot_rect(i, grid.items.len(), scroll);
            let rect = DipRect::new(area.x + r.x, area.y + r.y, r.width, r.height);
            if rect.contains(pt) {
                return Some((i, rect));
            }
        }
        None
    }

    fn hover_inner(&mut self, grid: &mut VirtualPortraitGrid, area: DipRect, pt: DipPoint) -> bool {
        let slot = Self::slot(grid, area, pt);
        let next = slot.map(|(i, _)| i);
        let changed = self.hovered != next;
        if changed && let Some(card) = self.hovered.and_then(|i| grid.items.get_mut(i)) {
            card.is_hovered = false;
            card.configure_hovered = false;
            card.favorite_hovered = false;
            card.is_pressed = false;
        }
        self.hovered = next;
        let Some((i, r)) = slot else {
            return changed;
        };
        let card = &mut grid.items[i];
        card.is_hovered = true;
        let action = card.hit_test_action(r, pt);
        let configure = action == Some(CardAction::Configure);
        let favorite = action == Some(CardAction::ToggleFavorite);
        let repaint =
            changed || card.configure_hovered != configure || card.favorite_hovered != favorite;
        card.configure_hovered = configure;
        card.favorite_hovered = favorite;
        card.is_pressed = self
            .pressed
            .as_ref()
            .is_some_and(|(btn, _, id)| *btn == MouseButton::Left && *id == card.item.id);
        repaint
    }

    pub(super) fn hover_at(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        now: Instant,
    ) -> bool {
        let repaint = self.hover_inner(grid, area, pt);
        let motion_changed = self.sync_card_motion(grid, now);
        repaint || motion_changed
    }

    pub(super) fn hover(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
    ) -> bool {
        self.hover_at(grid, area, pt, Instant::now())
    }

    fn target(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        button: MouseButton,
    ) -> Option<(MouseButton, CardAction, String)> {
        self.hover_inner(grid, area, pt);
        let i = self.hovered?;
        let card = &mut grid.items[i];
        let action = if button == MouseButton::Right || card.configure_hovered {
            CardAction::Configure
        } else if card.favorite_hovered {
            CardAction::ToggleFavorite
        } else {
            CardAction::Launch
        };
        Some((button, action, card.item.id.clone()))
    }

    pub(super) fn down_at(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        button: MouseButton,
        now: Instant,
    ) -> bool {
        self.pressed = self.target(grid, area, pt, button);
        if button == MouseButton::Left
            && let Some(i) = self.hovered
        {
            grid.items[i].is_pressed = true;
        }
        self.sync_card_motion(grid, now);
        self.pressed.is_some()
    }

    pub(super) fn down(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        button: MouseButton,
    ) -> bool {
        self.down_at(grid, area, pt, button, Instant::now())
    }

    pub(super) fn up_at(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        button: MouseButton,
        now: Instant,
    ) -> Option<(CardAction, String)> {
        let pressed = self.pressed.take()?;
        let target = self.target(grid, area, pt, button);
        if let Some(i) = self.hovered {
            grid.items[i].is_pressed = false;
        }
        self.sync_card_motion(grid, now);
        if target.as_ref() != Some(&pressed) {
            return None;
        }
        Some((pressed.1, pressed.2))
    }

    pub(super) fn up(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        button: MouseButton,
    ) -> Option<(CardAction, String)> {
        self.up_at(grid, area, pt, button, Instant::now())
    }

    pub(super) fn wheel(
        &mut self,
        grid: &mut VirtualPortraitGrid,
        area: DipRect,
        pt: DipPoint,
        delta: f32,
    ) -> bool {
        if !area.contains(pt) || !delta.is_finite() {
            return false;
        }
        self.wheel_remainder += delta;
        let steps = self.wheel_remainder.trunc() as i32;
        self.wheel_remainder -= steps as f32;
        let (rows, scroll) = clamped_portrait_grid_viewport(grid, area.height);
        let next = grid
            .layout
            .scroll_by_wheel(scroll, steps, rows, grid.total_rows());
        if next == scroll {
            return false;
        }
        self.pressed = None;
        grid.scroll_row = next;
        self.hover(grid, area, pt);
        true
    }
}

const SORTS: [(GameSortOrder, StringKey); 6] = [
    (GameSortOrder::LastPlayed, StringKey::Last_Played),
    (GameSortOrder::NameAsc, StringKey::Name_A_Z),
    (GameSortOrder::NameDesc, StringKey::Name_Z_A),
    (GameSortOrder::Store, StringKey::Store),
    (GameSortOrder::Favorites, StringKey::Favorites),
    (GameSortOrder::RecentlyAdded, StringKey::Recently_Added),
];
const IMPORTS: [(Option<GameStorePlatform>, StringKey); 6] = [
    (None, StringKey::Import_All_Stores),
    (Some(GameStorePlatform::Steam), StringKey::Store_Steam),
    (Some(GameStorePlatform::Epic), StringKey::Store_Epic),
    (Some(GameStorePlatform::Gog), StringKey::Store_Gog),
    (Some(GameStorePlatform::Xbox), StringKey::Store_Xbox),
    (Some(GameStorePlatform::Standalone), StringKey::Scan_Folder),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Menu {
    Sort,
    Import,
    EmptyImport,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Search,
    Menu(Menu),
    Item(usize),
    Add,
    EmptyAdd,
    Gear,
    Key,
    Clear,
}

struct Layout {
    toolbar: DipRect,
    search: DipRect,
    sort: DipRect,
    import: DipRect,
    add: DipRect,
    gear: DipRect,
    grid: DipRect,
    pop: DipRect,
    input: DipRect,
    clear: DipRect,
}
use super::common::title_bar_rect;

fn settings_gear_hit_rect(bar: DipRect) -> DipRect {
    super::common::title_bar_settings_gear_rect(bar)
}

impl Layout {
    fn new(bounds: DipRect) -> Self {
        let bar = title_bar_rect(bounds);
        let toolbar = standard_content_rect(
            bounds,
            bounds.y + SpacingTokens::TITLE_BAR_HEIGHT + 10.0,
            56.0,
        );
        let y = toolbar.y + 11.0;
        let search = DipRect::new(
            toolbar.x + 12.0,
            y,
            (toolbar.width - 390.0).max(120.0),
            34.0,
        );
        let sort = DipRect::new(search.right() + 8.0, y, 150.0, 34.0);
        let import = DipRect::new(sort.right() + 6.0, y, 92.0, 34.0);
        let add = DipRect::new(import.right() + 6.0, y, 106.0, 34.0);
        let gear = settings_gear_hit_rect(bar);
        let top = toolbar.bottom() + 10.0;
        let grid = DipRect::new(
            bounds.x + 16.0,
            top,
            bounds.width - 32.0,
            (bounds.bottom() - top - GAMES_WINDOW_BOTTOM_MARGIN_DIP as f32).max(0.0),
        );
        let pop = DipRect::new(
            (bounds.right() - 280.0 - 8.0).max(bounds.x + 8.0),
            bar.bottom() + 4.0,
            280.0,
            96.0,
        );
        let input = DipRect::new(pop.x + 12.0, pop.y + 12.0, pop.width - 24.0, 30.0);
        let clear = DipRect::new(input.x, input.bottom() + 12.0, input.width, 30.0);
        Self {
            toolbar,
            search,
            sort,
            import,
            add,
            gear,
            grid,
            pop,
            input,
            clear,
        }
    }
    const EMPTY_BADGE_SIZE: f32 = 64.0;
    const EMPTY_ICON_TO_TITLE_GAP: f32 = 10.0;
    const EMPTY_TITLE_HEIGHT: f32 = 26.0;
    const EMPTY_TITLE_TO_ACTIONS_GAP: f32 = 16.0;
    const EMPTY_ACTIONS_HEIGHT: f32 = 34.0;

    fn empty_group_top(&self, with_actions: bool) -> f32 {
        let group_h = Self::EMPTY_BADGE_SIZE
            + Self::EMPTY_ICON_TO_TITLE_GAP
            + Self::EMPTY_TITLE_HEIGHT
            + if with_actions {
                Self::EMPTY_TITLE_TO_ACTIONS_GAP + Self::EMPTY_ACTIONS_HEIGHT
            } else {
                0.0
            };
        self.grid.center_y() - group_h * 0.5
    }

    fn empty_actions(&self) -> [DipRect; 2] {
        let top = self.empty_group_top(true)
            + Self::EMPTY_BADGE_SIZE
            + Self::EMPTY_ICON_TO_TITLE_GAP
            + Self::EMPTY_TITLE_HEIGHT
            + Self::EMPTY_TITLE_TO_ACTIONS_GAP;
        [
            DipRect::new(
                self.grid.center_x() - 144.0,
                top,
                140.0,
                Self::EMPTY_ACTIONS_HEIGHT,
            ),
            DipRect::new(
                self.grid.center_x() + 4.0,
                top,
                140.0,
                Self::EMPTY_ACTIONS_HEIGHT,
            ),
        ]
    }

    fn popup(&self, bounds: DipRect, menu: Menu) -> PopupLayout {
        let count = match menu {
            Menu::Sort => SORTS.len(),
            Menu::Import | Menu::EmptyImport => IMPORTS.len(),
        };
        let anchor = match menu {
            Menu::Sort => self.sort,
            Menu::Import => self.import,
            Menu::EmptyImport => self.empty_actions()[1],
        };
        let min_width = match menu {
            Menu::Sort => anchor.width.max(176.0),
            Menu::Import | Menu::EmptyImport => anchor.width.max(156.0),
        };
        PopupLayout::new_with_min_width(bounds, anchor, count, min_width)
    }
}

/// Library entry metadata displayed inside `Games.Window`.
#[derive(Debug, Clone)]
pub struct LibraryGameEntry {
    pub sort: GameSortEntry,
    pub artwork_path: Option<String>,
    pub has_app_icon: bool,
}

/// View state for `Games.Window`.
#[derive(Debug)]
pub struct GamesLibraryView {
    pub title_bar: WindowTitleBar,
    pub search_box: SearchBox,
    pub sort_order: GameSortOrder,
    pub settings_popover_open: bool,
    pub steam_grid_db_key_box: PasswordBox,
    steam_grid_db_key_dirty: bool,
    pub grid: VirtualPortraitGrid,
    pub artwork_cache: PortraitArtworkCache,
    rounded_artwork_cache: RefCell<RoundedArtworkCache>,
    pub all_games: Vec<LibraryGameEntry>,
    pub selected_game_id: Option<String>,
    pub status_text: Option<String>,
    pointer: GridPointer,
    menu: Option<Menu>,
    hover: Option<Target>,
    pressed: Option<Target>,
    popup_motion: preysense_ui::motion::MotionEngine,
    pending_actions: Vec<HwViewAction>,
}

impl Default for GamesLibraryView {
    fn default() -> Self {
        Self::new()
    }
}

impl GamesLibraryView {
    pub fn new() -> Self {
        let title_bar = super::common::title_bar_for(automation_ids::games::WINDOW);
        let mut search_box = SearchBox::new("");
        search_box.inner.automation_id = "Games.SearchBox".to_string();
        let mut key_box = PasswordBox::new("");
        key_box.automation_id = "Games.SteamGridDbApiKeyBox".to_string();
        Self {
            title_bar,
            search_box,
            sort_order: GameSortOrder::LastPlayed,
            settings_popover_open: false,
            steam_grid_db_key_box: key_box,
            steam_grid_db_key_dirty: false,
            grid: VirtualPortraitGrid::games_library(),
            artwork_cache: PortraitArtworkCache::default(),
            rounded_artwork_cache: RefCell::new(RoundedArtworkCache::default()),
            all_games: Vec::new(),
            selected_game_id: None,
            status_text: None,
            pointer: GridPointer::default(),
            menu: None,
            hover: None,
            pressed: None,
            popup_motion: preysense_ui::motion::MotionEngine::default(),
            pending_actions: Vec::new(),
        }
    }

    fn hit(&self, pt: DipPoint, bounds: DipRect) -> Option<Target> {
        let l = Layout::new(bounds);
        if let Some(menu) = self.menu {
            return l.popup(bounds, menu).hit(pt).map(Target::Item);
        }
        if l.gear.contains(pt) {
            return Some(Target::Gear);
        }
        if self.settings_popover_open {
            return if l.input.contains(pt) {
                Some(Target::Key)
            } else if l.clear.contains(pt) {
                Some(Target::Clear)
            } else {
                None
            };
        }
        if self.all_games.is_empty() {
            let [add, import] = l.empty_actions();
            if add.contains(pt) {
                return Some(Target::EmptyAdd);
            }
            if import.contains(pt) {
                return Some(Target::Menu(Menu::EmptyImport));
            }
        }
        [
            (l.search, Target::Search),
            (l.sort, Target::Menu(Menu::Sort)),
            (l.import, Target::Menu(Menu::Import)),
            (l.add, Target::Add),
        ]
        .into_iter()
        .find_map(|(r, t)| r.contains(pt).then_some(t))
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        let allowed = animations_allowed_for(reduced);
        self.popup_motion.set_animations_allowed(allowed);
        self.pointer.set_animations_allowed(allowed);
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.artwork_cache.set_active(visible);
        self.rounded_artwork_cache.borrow_mut().set_active(visible);
        if !visible {
            self.popup_motion.clear_all();
            self.pointer.reset(&mut self.grid);
            self.settings_popover_open = false;
            self.search_box.inner.focused = false;
            self.flush_steam_grid_db_key();
            self.menu = None;
            self.hover = None;
            self.pressed = None;
        }
    }

    pub fn set_games(&mut self, games: Vec<LibraryGameEntry>) {
        self.all_games = games;
        self.rounded_artwork_cache.get_mut().revalidate();
        self.rebuild_grid();
    }

    pub fn set_sort_order(&mut self, order: GameSortOrder) {
        self.sort_order = order;
        self.rebuild_grid();
    }

    pub fn set_search_query(&mut self, query: &str) {
        self.search_box.inner.set_text(query);
        self.rebuild_grid();
    }

    pub fn rebuild_grid(&mut self) {
        self.pointer.reset(&mut self.grid);
        let needle = self.search_box.inner.text().trim().to_ascii_lowercase();
        let mut sort_entries: Vec<GameSortEntry> = self
            .all_games
            .iter()
            .filter(|g| {
                needle.is_empty() || g.sort.display_name.to_ascii_lowercase().contains(&needle)
            })
            .map(|g| g.sort.clone())
            .collect();
        sort_games(&mut sort_entries, self.sort_order);

        self.grid.items = sort_entries
            .into_iter()
            .map(|entry| {
                let meta = self.all_games.iter().find(|g| g.sort.id == entry.id);
                let mut card = PortraitGameCard::new(
                    GameCardItem {
                        id: entry.id,
                        display_name: entry.display_name,
                        is_favorite: entry.favorite,
                        has_artwork: meta.is_some_and(|m| m.artwork_path.is_some()),
                        has_app_icon: meta.is_some_and(|m| m.has_app_icon),
                    },
                    false,
                );
                card.automation_prefix = "Games".to_string();
                card
            })
            .collect();
        self.grid.scroll_row = 0;
    }

    pub fn launch_game(&mut self, game_id: String) {
        self.pending_actions.push(HwViewAction::LaunchGame(game_id));
    }

    pub fn configure_game(&mut self, game_id: String) {
        self.pending_actions
            .push(HwViewAction::OpenGameConfig(game_id));
    }

    pub fn toggle_favorite(&mut self, game_id: String) {
        if let Some(g) = self.all_games.iter_mut().find(|g| g.sort.id == game_id) {
            g.sort.favorite = !g.sort.favorite;
        }
        let scroll = self.grid.scroll_row;
        self.rebuild_grid();
        self.grid.scroll_row = scroll;
        self.pending_actions
            .push(HwViewAction::ToggleFavorite(game_id));
    }

    pub fn select_game(&mut self, game_id: Option<String>) {
        self.selected_game_id = game_id;
    }

    pub fn open_discovery(&mut self, store: Option<GameStorePlatform>) {
        self.pending_actions
            .push(HwViewAction::OpenGameDiscovery(store));
    }

    pub fn add_game_manual(&mut self) {
        self.pending_actions.push(HwViewAction::AddGameManual);
    }

    fn flush_steam_grid_db_key(&mut self) {
        self.steam_grid_db_key_box.focused = false;
        if !self.steam_grid_db_key_dirty {
            return;
        }
        self.steam_grid_db_key_dirty = false;
        let key = self.steam_grid_db_key_box.secret().trim().to_string();
        self.steam_grid_db_key_box.set_secret(key.clone());
        self.pending_actions
            .push(HwViewAction::UpdateSteamGridDbApiKey(key));
    }

    pub fn toggle_settings_popover(&mut self) {
        self.pointer.reset(&mut self.grid);
        self.flush_steam_grid_db_key();
        self.settings_popover_open = !self.settings_popover_open;
        self.popup_motion.trigger_popup_open(
            0x3610,
            self.settings_popover_open,
            Instant::now(),
        );
    }

    pub fn update_steam_grid_db_key(&mut self, key: String) {
        self.steam_grid_db_key_dirty = false;
        self.steam_grid_db_key_box.set_secret(key.clone());
        self.pending_actions
            .push(HwViewAction::UpdateSteamGridDbApiKey(key));
    }

    pub fn clear_artwork_cache(&mut self) {
        self.artwork_cache.clear();
        self.rounded_artwork_cache.borrow_mut().clear();
        self.pending_actions.push(HwViewAction::ClearArtworkCache);
    }

    pub fn invalidate_artwork_path(&mut self, path: &str) {
        self.artwork_cache.invalidate_path(path);
        self.rounded_artwork_cache
            .borrow_mut()
            .invalidate_path(path);
    }

    pub fn clear_decoded_artwork(&mut self) {
        self.artwork_cache.clear();
        self.rounded_artwork_cache.borrow_mut().clear();
    }

    fn artwork_path_for(&self, game_id: &str) -> Option<&str> {
        self.all_games
            .iter()
            .find(|g| g.sort.id == game_id)
            .and_then(|g| g.artwork_path.as_deref())
    }

    pub fn convert_store_platform(platform: GameStorePlatform) -> GameStoreKind {
        match platform {
            GameStorePlatform::Epic => GameStoreKind::Epic,
            GameStorePlatform::Gog => GameStoreKind::Gog,
            GameStorePlatform::Steam => GameStoreKind::Steam,
            GameStorePlatform::Xbox => GameStoreKind::Xbox,
            GameStorePlatform::Standalone => GameStoreKind::Standalone,
        }
    }

    /// Hydrates the library from persisted `preysense_config::schema::GameProfile` records,
    /// preserving store platform, timestamps, favorites, and artwork metadata.
    pub fn hydrate_from_config_profiles(
        &mut self,
        profiles: &[preysense_config::schema::GameProfile],
    ) {
        let entries = profiles
            .iter()
            .map(|g| {
                let store = match g.store {
                    Some(preysense_config::schema::GameStorePlatform::Epic) => GameStoreKind::Epic,
                    Some(preysense_config::schema::GameStorePlatform::Gog) => GameStoreKind::Gog,
                    Some(preysense_config::schema::GameStorePlatform::Steam) => {
                        GameStoreKind::Steam
                    }
                    Some(preysense_config::schema::GameStorePlatform::Xbox) => GameStoreKind::Xbox,
                    Some(preysense_config::schema::GameStorePlatform::Standalone) => {
                        GameStoreKind::Standalone
                    }
                    None if g.steam_app_id.is_some() => GameStoreKind::Steam,
                    None => GameStoreKind::Standalone,
                };
                let artwork_path = g
                    .custom_artwork_path
                    .clone()
                    .or_else(|| g.cached_artwork_path.clone());
                LibraryGameEntry {
                    sort: GameSortEntry {
                        id: g.id.clone(),
                        display_name: g.display_name.clone(),
                        store,
                        favorite: g.is_favorite,
                        last_played_unix_secs: g
                            .last_played_utc
                            .as_deref()
                            .and_then(parse_iso_utc_unix_secs)
                            .unwrap_or(0),
                        added_unix_secs: g
                            .date_added_utc
                            .as_deref()
                            .and_then(parse_iso_utc_unix_secs)
                            .unwrap_or(0),
                    },
                    has_app_icon: !g.executable_path.trim().is_empty(),
                    artwork_path,
                }
            })
            .collect();
        self.set_games(entries);
    }

    /// Hydrates the library from `preysense_core::games::GameProfile` records.
    pub fn hydrate_from_core_profiles(&mut self, profiles: &[preysense_core::games::GameProfile]) {
        let entries = profiles
            .iter()
            .map(|g| LibraryGameEntry {
                sort: GameSortEntry {
                    id: g.id.clone(),
                    display_name: g.display_name.clone(),
                    store: Self::convert_store_platform(g.effective_store()),
                    favorite: g.is_favorite,
                    last_played_unix_secs: g.last_played_unix_ms.unwrap_or(0) / 1000,
                    added_unix_secs: g.date_added_unix_ms.unwrap_or(0) / 1000,
                },
                artwork_path: g
                    .custom_artwork_path
                    .clone()
                    .or_else(|| g.cached_artwork_path.clone()),
                has_app_icon: !g.executable_path.trim().is_empty(),
            })
            .collect();
        self.set_games(entries);
    }
}

fn parse_iso_utc_unix_secs(raw: &str) -> Option<i64> {
    preysense_core::games::parse_iso_utc_unix_ms(raw).map(|ms| ms.div_euclid(1_000))
}

impl HwViewSurface for GamesLibraryView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Games
    }

    fn title(&self, ctx: &HwViewContext) -> String {
        ctx.tr(StringKey::AppTitle_Games).to_string()
    }

    fn hit_test_title_bar_control(&self, pt: DipPoint, bounds: DipRect) -> bool {
        settings_gear_hit_rect(title_bar_rect(bounds)).contains(pt)
    }

    fn measure_height_dip(&self, ctx: &HwViewContext) -> f32 {
        // Exact chrome + complete visible rows (up to 3 rows, without trailing row gap)
        // regardless of whether the library is empty, ending with a 16 DIP bottom margin.
        let top_chrome = SpacingTokens::TITLE_BAR_HEIGHT + 10.0 + 56.0 + 10.0;
        let bottom_margin = GAMES_WINDOW_BOTTOM_MARGIN_DIP as f32;
        let max_work_h = ctx.max_work_height_dip();
        let avail = (max_work_h - top_chrome - bottom_margin).max(0.0);
        let visible_rows = self
            .grid
            .layout
            .fit_complete_rows(avail, GAMES_WINDOW_DEFAULT_ROWS)
            .max(1);
        (top_chrome
            + self.grid.layout.viewport_height_for_rows(visible_rows)
            + bottom_margin)
            .min(max_work_h)
    }

    fn wants_text_cursor(&self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        matches!(self.hit(pt, bounds), Some(Target::Search | Target::Key))
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, bounds: DipRect, _ctx: &HwViewContext) -> bool {
        let l = Layout::new(bounds);
        if self.pressed == Some(Target::Search) {
            return self.search_box.inner.handle_pointer_drag(l.search, pt);
        }
        if self.pressed == Some(Target::Key) {
            return self.steam_grid_db_key_box.handle_pointer_drag(l.input, pt);
        }
        let next = self.hit(pt, bounds);
        let changed = std::mem::replace(&mut self.hover, next) != next;
        if self.menu.is_some() || self.settings_popover_open {
            return changed;
        }
        self.pointer.hover(&mut self.grid, l.grid, pt) || changed
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        let l = Layout::new(bounds);
        let target = self.hit(pt, bounds);
        let was_focused = self.search_box.inner.focused || self.steam_grid_db_key_box.focused;
        self.pressed = target.filter(|_| button == MouseButton::Left);
        let shift = super::common::is_shift_held();
        match self.pressed {
            Some(Target::Search) => {
                self.flush_steam_grid_db_key();
                if self.search_box.handle_pointer_down(l.search, pt, shift) {
                    self.rebuild_grid();
                }
                return true;
            }
            Some(Target::Key) => {
                self.search_box.inner.focused = false;
                self.steam_grid_db_key_box
                    .handle_pointer_down(l.input, pt, shift);
                return true;
            }
            Some(_) => {
                self.search_box.inner.focused = false;
                self.flush_steam_grid_db_key();
                return true;
            }
            None => {
                self.search_box.inner.focused = false;
                self.flush_steam_grid_db_key();
            }
        }
        if let Some(open_menu) = self.menu
            && !matches!(self.pressed, Some(Target::Item(_)))
        {
            self.menu = None;
            self.popup_motion
                .trigger_popup_open(0x3600 + open_menu as u64, false, Instant::now());
            if self.pressed == Some(Target::Menu(open_menu)) {
                self.pressed = None;
            }
            return true;
        }
        if self.settings_popover_open {
            if !l.pop.contains(pt) {
                self.toggle_settings_popover();
                if self.pressed == Some(Target::Gear) {
                    self.pressed = None;
                }
            }
            return true;
        }
        self.pointer.down(&mut self.grid, l.grid, pt, button) || was_focused
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        let l = Layout::new(bounds);
        if let Some(target) = self.pressed.take() {
            if button != MouseButton::Left {
                return true;
            }
            if matches!(target, Target::Search | Target::Key) {
                return true;
            }
            if self.hit(pt, bounds) != Some(target) {
                return true;
            }
            match target {
                Target::Search | Target::Key => {}
                Target::Menu(menu) => {
                    self.pointer.reset(&mut self.grid);
                    self.menu = Some(menu);
                    self.popup_motion.trigger_popup_open(
                        0x3600 + menu as u64,
                        true,
                        Instant::now(),
                    );
                }
                Target::Item(i) => match self.menu.take() {
                    Some(Menu::Sort) => self.set_sort_order(SORTS[i].0),
                    Some(Menu::Import | Menu::EmptyImport) => self.open_discovery(IMPORTS[i].0),
                    None => {}
                },
                Target::Add | Target::EmptyAdd => self.add_game_manual(),
                Target::Gear => self.toggle_settings_popover(),
                Target::Clear => self.clear_artwork_cache(),
            }
            return true;
        }
        if let Some((action, id)) = self.pointer.up(&mut self.grid, l.grid, pt, button) {
            match action {
                CardAction::Launch => self.launch_game(id),
                CardAction::Configure => self.configure_game(id),
                CardAction::ToggleFavorite => self.toggle_favorite(id),
            }
            return true;
        }
        false
    }

    fn handle_key_down(&mut self, vk: u16, _ctx: &HwViewContext) -> bool {
        if vk == 0x1B {
            if self.menu.take().is_some() {
                return true;
            }
            if self.settings_popover_open {
                self.toggle_settings_popover();
                return true;
            }
        }
        if vk == 0x46 && super::common::is_ctrl_held() {
            self.menu = None;
            if self.settings_popover_open {
                self.toggle_settings_popover();
            }
            self.search_box.inner.focus_for_typing();
            return true;
        }
        if self.search_box.inner.focused {
            let before = self.search_box.inner.text().to_owned();
            let handled = self.search_box.inner.handle_key_down(
                vk,
                super::common::is_ctrl_held(),
                super::common::is_shift_held(),
            );
            if handled && self.search_box.inner.text() != before {
                self.rebuild_grid();
            }
            return handled;
        }
        if self.steam_grid_db_key_box.focused {
            if vk == 0x0D {
                self.steam_grid_db_key_dirty = true;
                self.flush_steam_grid_db_key();
                return true;
            }
            let before = self.steam_grid_db_key_box.secret().to_owned();
            let handled = self.steam_grid_db_key_box.handle_key_down(
                vk,
                super::common::is_ctrl_held(),
                super::common::is_shift_held(),
            );
            if handled && self.steam_grid_db_key_box.secret() != before {
                self.steam_grid_db_key_dirty = true;
            }
            return handled;
        }
        false
    }

    fn handle_char(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        if self.search_box.inner.focused {
            self.search_box.inner.insert_char(ch);
            self.rebuild_grid();
            return true;
        }
        if self.steam_grid_db_key_box.focused {
            self.steam_grid_db_key_box.insert_char(ch);
            self.steam_grid_db_key_dirty = true;
            return true;
        }
        false
    }

    fn handle_mouse_wheel(
        &mut self,
        pt: DipPoint,
        delta: f32,
        bounds: DipRect,
        _ctx: &HwViewContext,
    ) -> bool {
        if self.settings_popover_open || self.menu.is_some() {
            return false;
        }
        self.pointer
            .wheel(&mut self.grid, Layout::new(bounds).grid, pt, delta)
    }

    fn handle_pointer_leave(&mut self) {
        self.hover = None;
        self.pointer.leave(&mut self.grid);
    }

    fn poll_motion(&mut self, now: Instant) -> bool {
        let popup_changed = !self.popup_motion.tick(now).is_empty();
        let cards_changed = self.pointer.poll_motion(now);
        let artwork_changed = self.rounded_artwork_cache.get_mut().poll();
        popup_changed || cards_changed || artwork_changed
    }

    fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        earliest_deadline(
            earliest_deadline(
                self.popup_motion.next_deadline(now),
                self.pointer.next_deadline(now),
            ),
            self.rounded_artwork_cache.borrow().next_deadline(now),
        )
    }

    fn drain_actions(&mut self) -> Vec<HwViewAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn set_motion_allowed(&mut self, allowed: bool) {
        self.popup_motion.set_animations_allowed(allowed);
        self.pointer.set_animations_allowed(allowed);
    }

    fn cancel_pointer(&mut self) {
        self.pressed = None;
        self.hover = None;
        self.pointer.reset(&mut self.grid);
    }

    fn on_shown(&mut self) {
        self.set_visible(true);
    }

    fn on_hidden(&mut self) {
        self.set_visible(false);
    }

    fn handle_uia_edit(&mut self, id: &str, value: Option<&str>) -> bool {
        if id != "Games.SearchBox" {
            return false;
        }
        self.search_box.inner.focused = true;
        self.steam_grid_db_key_box.focused = false;
        if let Some(query) = value {
            self.set_search_query(query);
        }
        true
    }

    fn register_uia(&self, store: &mut UiaTreeStore, ctx: &HwViewContext, origin_px: PxRect) {
        let root_id = 1701;
        let mut children = Vec::new();
        let layout = Layout::new(DipRect::new(
            0.0,
            0.0,
            ctx.dpi.px_to_dip_x(origin_px.width()),
            ctx.dpi.px_to_dip_y(origin_px.height()),
        ));
        let screen = |rect| dip_rect_to_screen_px(rect, origin_px, ctx.dpi);
        push_uia_node(
            store,
            root_id,
            &mut children,
            1707,
            "Games.AddToolbar",
            ctx.tr(StringKey::Add_Game),
            UiaControlKind::Button,
            screen(layout.add),
            true,
            None,
            None,
            None,
            None,
        );
        if self.all_games.is_empty() {
            let [add, import] = layout.empty_actions();
            for (id, name, key, rect) in [
                (1708, "Games.Empty.Add", StringKey::Add_Game, add),
                (1709, "Games.Empty.Import", StringKey::Import, import),
            ] {
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    id,
                    name,
                    ctx.tr(key),
                    UiaControlKind::Button,
                    screen(rect),
                    true,
                    None,
                    None,
                    None,
                    None,
                );
            }
        }
        push_uia_node(
            store,
            root_id,
            &mut children,
            1702,
            "Games.SearchBox",
            ctx.tr(StringKey::Search_games),
            UiaControlKind::Edit,
            screen(layout.search),
            true,
            Some(self.search_box.inner.text().to_string()),
            None,
            None,
            None,
        );
        let sort_selected = SORTS
            .iter()
            .position(|(order, _)| *order == self.sort_order)
            .unwrap_or(0);
        push_uia_node(
            store,
            root_id,
            &mut children,
            1703,
            "Games.SortDropdown",
            ctx.tr(StringKey::Sort),
            UiaControlKind::ComboBox,
            screen(layout.sort),
            true,
            Some(ctx.tr(SORTS[sort_selected].1).to_owned()),
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1704,
            "Games.ImportToolbar",
            ctx.tr(StringKey::Import),
            UiaControlKind::Button,
            screen(layout.import),
            true,
            None,
            None,
            None,
            None,
        );
        push_uia_node(
            store,
            root_id,
            &mut children,
            1705,
            "Games.BtnLibrarySettings",
            ctx.tr(StringKey::Game_Library),
            UiaControlKind::Button,
            screen(layout.gear),
            true,
            None,
            Some(self.settings_popover_open),
            None,
            None,
        );
        if self.settings_popover_open {
            push_uia_node(
                store,
                root_id,
                &mut children,
                1706,
                "Games.SteamGridDbApiKeyBox",
                ctx.tr(StringKey::SteamGridDB_API_Key),
                UiaControlKind::PasswordEdit,
                screen(layout.input),
                true,
                None,
                None,
                None,
                None,
            );
            push_uia_node(
                store,
                root_id,
                &mut children,
                1710,
                "Games.ClearCache",
                ctx.tr(StringKey::Clear_Cache),
                UiaControlKind::Button,
                screen(layout.clear),
                true,
                None,
                None,
                None,
                None,
            );
        }
        let (visible_rows, scroll_row) =
            clamped_portrait_grid_viewport(&self.grid, layout.grid.height);
        let row_range =
            self.grid
                .layout
                .visible_row_range(scroll_row, visible_rows, self.grid.total_rows());
        let cols = self.grid.layout.columns.max(1);
        let mut slot_i = 0u64;
        for row in row_range {
            for col in 0..cols {
                let idx = row * cols + col;
                let Some(item) = self.grid.items.get(idx) else {
                    break;
                };
                let slot = self
                    .grid
                    .layout
                    .slot_rect(idx, self.grid.items.len(), scroll_row);
                let rect = DipRect::new(
                    layout.grid.x + slot.x,
                    layout.grid.y + slot.y,
                    slot.width,
                    slot.height,
                );
                push_uia_node(
                    store,
                    root_id,
                    &mut children,
                    1720 + slot_i,
                    &format!("Games.Card.{}", item.item.id),
                    &item.item.display_name,
                    UiaControlKind::Button,
                    screen(rect.intersect(layout.grid).unwrap_or(DipRect::ZERO)),
                    self.menu.is_none() && !self.settings_popover_open,
                    None,
                    None,
                    None,
                    None,
                );
                slot_i += 1;
            }
        }
        push_close_button_uia(
            store,
            root_id,
            &mut children,
            automation_ids::games::WINDOW,
            ctx,
            origin_px,
        );
        finish_uia_root(
            store,
            root_id,
            automation_ids::games::WINDOW,
            &self.title(ctx),
            origin_px,
            children,
        );
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        bounds: DipRect,
        ctx: &HwViewContext,
    ) -> Result<(), RenderError> {
        let theme = &ctx.theme;
        let loc = ctx.locale_code();
        let bar = DipRect::new(
            bounds.x,
            bounds.y,
            bounds.width,
            SpacingTokens::TITLE_BAR_HEIGHT,
        );
        draw_localized_title_bar(
            &self.title_bar,
            canvas,
            bar,
            theme,
            loc,
            ctx.tr(StringKey::Games),
        )?;
        let _ = super::common::draw_title_bar_settings_gear(
            canvas,
            bar,
            self.hover == Some(Target::Gear) || self.settings_popover_open,
            self.pressed == Some(Target::Gear),
            theme,
        )?;

        // Toolbar card: Search | Sort | Import | Add Game
        let l = Layout::new(bounds);
        let toolbar = l.toolbar;
        canvas.fill_rounded_rect(toolbar, RadiiTokens::CARD, theme.card_bg)?;
        ctx.draw_game_search(&self.search_box, canvas, l.search)?;
        let sort_rect = l.sort;
        let selected = SORTS
            .iter()
            .position(|(s, _)| *s == self.sort_order)
            .unwrap_or(0);
        let sort_label = ctx.tr(SORTS[selected].1);
        preysense_ui::controls::draw_dropdown_trigger(
            canvas,
            sort_rect,
            sort_label,
            self.menu == Some(Menu::Sort),
            preysense_ui::controls::InteractionState {
                hovered: self.hover == Some(Target::Menu(Menu::Sort)),
                pressed: self.pressed == Some(Target::Menu(Menu::Sort)),
                ..Default::default()
            },
            theme,
            loc,
            None,
        )?;
        let import_rect = l.import;
        preysense_ui::controls::draw_dropdown_trigger(
            canvas,
            import_rect,
            ctx.tr(StringKey::Import),
            self.menu == Some(Menu::Import),
            preysense_ui::controls::InteractionState {
                hovered: self.hover == Some(Target::Menu(Menu::Import)),
                pressed: self.pressed == Some(Target::Menu(Menu::Import)),
                ..Default::default()
            },
            theme,
            loc,
            None,
        )?;
        let mut add_btn = Button::primary(ctx.tr(StringKey::Add_Game));
        add_btn.icon_key = Some("Lucide.Plus");
        add_btn.automation_id = "Games.AddButton".to_string();
        add_btn.state.hovered = self.hover == Some(Target::Add);
        add_btn.state.pressed = self.pressed == Some(Target::Add);
        add_btn.draw(canvas, l.add, theme, loc)?;
        let grid_origin = DipPoint::new(l.grid.x, l.grid.y);
        if self.grid.items.is_empty() {
            let with_actions = self.all_games.is_empty();
            let top_y = l.empty_group_top(with_actions);
            let badge_size = Layout::EMPTY_BADGE_SIZE;
            let badge = DipRect::new(
                bounds.center_x() - badge_size * 0.5,
                top_y,
                badge_size,
                badge_size,
            );
            canvas.fill_rounded_rect(badge, badge_size * 0.5, theme.accent.with_alpha(36))?;
            ThemedIcon::stroke("Lucide.Gamepad2").draw(
                canvas,
                DipRect::new(badge.center_x() - 14.0, badge.center_y() - 14.0, 28.0, 28.0),
                theme.accent.with_alpha(230),
            )?;
            let empty_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_TITLE,
                TextWeight::SemiBold,
                loc,
            )
            .with_align(TextAlign::Center, VerticalAlign::Center);
            canvas.draw_text(
                ctx.tr(if self.all_games.is_empty() {
                    StringKey::No_games_in_your_library
                } else {
                    StringKey::No_games_found
                }),
                DipRect::new(
                    bounds.x + 40.0,
                    badge.bottom() + Layout::EMPTY_ICON_TO_TITLE_GAP,
                    bounds.width - 80.0,
                    Layout::EMPTY_TITLE_HEIGHT,
                ),
                &empty_fmt,
                theme.text_primary,
                None,
            )?;
            if self.all_games.is_empty() {
                let [add, import] = l.empty_actions();
                add_btn.automation_id = "Games.EmptyAddButton".to_string();
                add_btn.state.hovered = self.hover == Some(Target::EmptyAdd);
                add_btn.state.pressed = self.pressed == Some(Target::EmptyAdd);
                add_btn.draw(canvas, add, theme, loc)?;
                preysense_ui::controls::draw_dropdown_trigger(
                    canvas,
                    import,
                    ctx.tr(StringKey::Import),
                    self.menu == Some(Menu::EmptyImport),
                    preysense_ui::controls::InteractionState {
                        hovered: self.hover == Some(Target::Menu(Menu::EmptyImport)),
                        pressed: self.pressed == Some(Target::Menu(Menu::EmptyImport)),
                        ..Default::default()
                    },
                    theme,
                    loc,
                    None,
                )?;
            }
        } else {
            let avail_h = l.grid.height;
            draw_clamped_portrait_grid_with_artwork(
                &self.grid,
                |id| self.artwork_path_for(id),
                |idx, card| self.pointer.card_motion(idx, card),
                &self.rounded_artwork_cache,
                canvas,
                grid_origin,
                avail_h,
                theme,
                loc,
                ctx.dpi,
            )?;
        }

        // Anchored Library Settings popover (150 ms fade + 4 DIP slide)
        let pop_p = self
            .popup_motion
            .popup_progress(0x3610, self.settings_popover_open);
        if pop_p > 0.001 {
            let pop = l.pop;
            let animated = pop_p < 0.999;
            let slide_y = -4.0 * (1.0 - pop_p);
            let layered = if animated {
                canvas.push_transform(
                    preysense_ui::motion::anchor_scale_translate_matrix(
                        pop.center_x(),
                        pop.y,
                        1.0,
                        slide_y,
                    ),
                );
                let layer_r = DipRect::new(pop.x - 8.0, pop.y - 6.0, pop.width + 16.0, pop.height + 18.0);
                canvas.push_opacity_layer(layer_r, pop_p)
            } else {
                false
            };
            let pop_res = (|| -> Result<(), RenderError> {
                preysense_ui::controls::DropdownPopup::draw_shadow(canvas, pop, theme, 1.0)?;
                preysense_ui::controls::DropdownPopup::draw_surface(
                    canvas,
                    pop,
                    theme.popup_bg,
                    theme.popup_border,
                )?;
                let input = l.input;
                let key_box = &self.steam_grid_db_key_box;
                let placeholder = key_box
                    .secret()
                    .is_empty()
                    .then(|| ctx.tr(StringKey::SteamGridDB_API_Key));
                key_box.draw_with_placeholder(canvas, input, theme, loc, placeholder)?;
                let mut clear_btn = Button::new(ctx.tr(StringKey::Clear_Cache), ButtonVariant::Standard);
                clear_btn.icon_key = Some("Lucide.RotateCcw");
                clear_btn.automation_id = "Games.ClearArtworkCache".to_string();
                clear_btn.state.hovered = self.hover == Some(Target::Clear);
                clear_btn.state.pressed = self.pressed == Some(Target::Clear);
                clear_btn.draw(canvas, l.clear, theme, loc)
            })();
            if layered {
                canvas.pop_opacity_layer();
            }
            if animated {
                canvas.pop_transform();
            }
            pop_res?;
        }
        if let Some(menu) = self.menu {
            let hovered = if let Some(Target::Item(i)) = self.hover {
                Some(i)
            } else {
                None
            };
            let progress = self.popup_motion.popup_progress(0x3600 + menu as u64, true);
            l.popup(bounds, menu).draw_animated(
                canvas,
                ctx,
                (menu == Menu::Sort).then_some(selected),
                hovered,
                progress,
                |i| {
                    ctx.tr(match menu {
                        Menu::Sort => SORTS[i].1,
                        Menu::Import | Menu::EmptyImport => IMPORTS[i].1,
                    })
                    .to_string()
                },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::overlay_settings::click;
    use super::*;

    #[test]
    fn title_gradient_reaches_the_last_row_and_leaves_previews_untouched() {
        let white = DecodedPortraitBitmap {
            width_px: 40,
            height_px: 60,
            pixels_pbgra: vec![255; 40 * 60 * 4],
        };
        let cover = prepare_cover_rounded_pbgra(&white, 40, 60, 8.0, true).unwrap();
        let preview = prepare_cover_rounded_pbgra(&white, 40, 60, 8.0, false).unwrap();
        assert_eq!(&cover[..30 * 40 * 4], &preview[..30 * 40 * 4]);
        let last = (59 * 40 + 20) * 4;
        assert_eq!(preview[last], 255);
        assert!(cover[last] < 32 && cover[last] < cover[last - 40 * 4]);
        for pixel in cover[59 * 40 * 4..].as_chunks::<4>().0 {
            assert!(pixel[0] <= 32 && pixel[0] <= pixel[3]);
        }
        assert_eq!(cover[59 * 40 * 4 + 3], 0);
    }

    #[test]
    fn background_artwork_decode_wakes_the_view_and_is_shared() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../pics/v4.0.0/Games.png"
        );
        let rect = DipRect::new(0.0, 0.0, 40.0, 60.0);
        let mut view = GamesLibraryView::new();
        view.set_visible(true);
        let cache = view.rounded_artwork_cache.get_mut();
        assert!(
            cache
                .bitmap_for(path, rect, 4.0, DpiScale::STANDARD, true)
                .is_none()
        );
        assert!(view.next_deadline().is_some());
        let limit = Instant::now() + std::time::Duration::from_secs(10);
        while !view.poll_motion(Instant::now()) {
            assert!(Instant::now() < limit, "artwork decode timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(view.next_deadline().is_none());
        let first = view
            .rounded_artwork_cache
            .get_mut()
            .bitmap_for(path, rect, 4.0, DpiScale::STANDARD, true)
            .expect("decoded artwork")
            .cache_key;
        let mut other = RoundedArtworkCache::default();
        other.set_active(true);
        let shared = other
            .bitmap_for(path, rect, 4.0, DpiScale::STANDARD, true)
            .expect("shared artwork");
        assert_eq!(
            (shared.cache_key, shared.width_px, shared.height_px),
            (first, 40, 60)
        );
    }

    #[test]
    fn card_motion_animates_hover_press_and_leave_then_goes_idle() {
        let mut view = GamesLibraryView::new();
        view.set_games(sample_games(4));
        view.pointer.set_animations_allowed(true);
        let bounds = DipRect::new(0.0, 0.0, 920.0, 666.0);
        let layout = Layout::new(bounds);
        let pt = DipPoint::new(layout.grid.x + 70.0, layout.grid.y + 100.0);
        let outside = DipPoint::new(layout.grid.right() - 2.0, layout.grid.bottom() - 2.0);
        let t0 = Instant::now();

        // Hover starts 1.025 scale + 1.0 overlay fade.
        assert!(view.pointer.hover_at(&mut view.grid, layout.grid, pt, t0));
        assert!(view.pointer.next_deadline(t0).is_some());
        let t_mid = t0 + std::time::Duration::from_millis(60);
        assert!(view.poll_motion(t_mid));
        let mid = view.pointer.card_motion(0, &view.grid.items[0]);
        assert!(mid.scale > 1.0 && mid.scale < CARD_HOVER_SCALE);
        assert!(mid.hover_alpha > 0.0 && mid.hover_alpha < 1.0);

        // Moving inside the same card does not restart the active curve.
        assert!(!view.pointer.sync_card_motion(&view.grid, t_mid));
        let still_mid = view.pointer.card_motion(0, &view.grid.items[0]);
        assert!((still_mid.scale - mid.scale).abs() < 1e-6);

        let t_hover_done = t0 + std::time::Duration::from_millis(130);
        assert!(view.poll_motion(t_hover_done));
        let settled_hover = view.pointer.card_motion(0, &view.grid.items[0]);
        assert!((settled_hover.scale - CARD_HOVER_SCALE).abs() < 1e-4);
        assert!((settled_hover.hover_alpha - 1.0).abs() < 1e-4);
        assert_eq!(view.pointer.next_deadline(t_hover_done), None);

        // Press switches scale to 0.98 without flashing overlay opacity.
        let t_press = t_hover_done + std::time::Duration::from_millis(50);
        assert!(
            view.pointer
                .down_at(&mut view.grid, layout.grid, pt, MouseButton::Left, t_press)
        );
        assert!(view.pointer.next_deadline(t_press).is_some());
        let t_press_mid = t_press + std::time::Duration::from_millis(40);
        assert!(view.poll_motion(t_press_mid));
        let press_mid = view.pointer.card_motion(0, &view.grid.items[0]);
        assert!(press_mid.scale > CARD_PRESS_SCALE && press_mid.scale < CARD_HOVER_SCALE);
        assert!((press_mid.hover_alpha - 1.0).abs() < 1e-4);
        let t_press_done = t_press + std::time::Duration::from_millis(100);
        assert!(view.poll_motion(t_press_done));
        assert!(
            (view.pointer.card_motion(0, &view.grid.items[0]).scale - CARD_PRESS_SCALE).abs()
                < 1e-4
        );
        assert_eq!(view.pointer.next_deadline(t_press_done), None);

        // Release returns smoothly toward hover scale and emits Launch.
        let t_up = t_press_done + std::time::Duration::from_millis(20);
        assert_eq!(
            view.pointer
                .up_at(&mut view.grid, layout.grid, pt, MouseButton::Left, t_up),
            Some((CardAction::Launch, "id-0".into()))
        );
        assert!(!view.grid.items[0].is_pressed);
        let t_up_done = t_up + std::time::Duration::from_millis(130);
        assert!(view.poll_motion(t_up_done));
        assert!(
            (view.pointer.card_motion(0, &view.grid.items[0]).scale - CARD_HOVER_SCALE).abs()
                < 1e-4
        );
        assert_eq!(view.pointer.next_deadline(t_up_done), None);

        // Leaving animates back to 1.0 / 0.0 and clears deadline when idle.
        let t_leave = t_up_done + std::time::Duration::from_millis(20);
        assert!(
            view.pointer
                .hover_at(&mut view.grid, layout.grid, outside, t_leave)
        );
        assert!(view.pointer.next_deadline(t_leave).is_some());
        let t_leave_mid = t_leave + std::time::Duration::from_millis(60);
        assert!(view.poll_motion(t_leave_mid));
        let leave_mid = view.pointer.card_motion(0, &view.grid.items[0]);
        assert!(leave_mid.scale > 1.0 && leave_mid.scale < CARD_HOVER_SCALE);
        assert!(leave_mid.hover_alpha > 0.0 && leave_mid.hover_alpha < 1.0);
        let t_leave_done = t_leave + std::time::Duration::from_millis(130);
        assert!(view.poll_motion(t_leave_done));
        let settled_out = view.pointer.card_motion(0, &view.grid.items[0]);
        assert!((settled_out.scale - 1.0).abs() < 1e-4);
        assert!(settled_out.hover_alpha.abs() < 1e-4);
        assert_eq!(view.pointer.next_deadline(t_leave_done), None);
        assert_eq!(view.next_deadline(), None);

        // Reduced motion snaps with zero active tracks.
        view.set_reduced_motion(true);
        assert!(
            view.pointer
                .hover_at(&mut view.grid, layout.grid, pt, t_leave_done)
        );
        assert_eq!(view.pointer.next_deadline(t_leave_done), None);
        let snapped = view.pointer.card_motion(0, &view.grid.items[0]);
        assert!((snapped.scale - CARD_HOVER_SCALE).abs() < 1e-4);
        assert!((snapped.hover_alpha - 1.0).abs() < 1e-4);
    }

    #[test]
    fn right_click_on_portrait_card_configures_without_press_squish() {
        let mut view = GamesLibraryView::new();
        view.set_games(sample_games(4));
        let ctx = HwViewContext::default();
        let bounds = DipRect::new(0.0, 0.0, 920.0, 666.0);
        let layout = Layout::new(bounds);
        let pt = DipPoint::new(layout.grid.x + 70.0, layout.grid.y + 100.0);

        assert!(view.handle_pointer_down(pt, MouseButton::Right, bounds, &ctx));
        assert!(!view.grid.items[0].is_pressed);
        assert!(view.handle_pointer_up(pt, MouseButton::Right, bounds, &ctx));
        assert_eq!(
            view.drain_actions(),
            vec![HwViewAction::OpenGameConfig("id-0".into())]
        );
    }

    #[test]
    fn quick_gaming_title_distinguishes_launcher_and_tuning() {
        use super::super::quick_gaming::QuickGamingView;

        let ctx = HwViewContext::default();
        let mut view = QuickGamingView::new();
        assert_eq!(view.title(&ctx), ctx.tr(StringKey::Game_Launcher));
        use crate::game_tuning::{GameEdit, GameTuning, Overrides};
        let tuning = GameTuning {
            enabled: true,
            mode: preysense_contracts::PowerMode::Balanced,
            overrides: Overrides::default(),
        };
        view.enter_tuning_mode(
            GameEdit {
                game_id: "demo".into(),
                generation: 1,
                tuning,
            },
            tuning,
            [Overrides::default(); 5],
            "Demo".into(),
            Instant::now(),
        );
        assert_eq!(view.title(&ctx), ctx.tr(StringKey::Game_Tuning));
        assert_ne!(
            ctx.tr(StringKey::Game_Launcher),
            ctx.tr(StringKey::Game_Tuning)
        );
    }

    #[test]
    fn empty_library_actions_use_their_own_buttons_and_popup_anchor() {
        let mut view = GamesLibraryView::new();
        let bounds = DipRect::new(0.0, 0.0, 920.0, 666.0);
        let layout = Layout::new(bounds);
        let [add, import] = layout.empty_actions();
        click(&mut view, bounds, add);
        assert_eq!(view.drain_actions(), [HwViewAction::AddGameManual]);
        click(&mut view, bounds, import);
        assert_eq!(view.menu, Some(Menu::EmptyImport));
        click(
            &mut view,
            bounds,
            layout.popup(bounds, Menu::EmptyImport).row(0),
        );
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::OpenGameDiscovery(IMPORTS[0].0)]
        );
        assert!(view.handle_uia_edit("Games.SearchBox", Some("query")));
        assert_eq!(view.search_box.inner.text(), "query");
    }

    #[test]
    fn toolbar_popups_focus_clear_and_dispatch_expected_actions() {
        let mut v = GamesLibraryView::new();
        let b = DipRect::new(0.0, 0.0, 920.0, 666.0);
        let l = Layout::new(b);
        click(&mut v, b, l.search);
        assert!(v.search_box.inner.focused);
        v.set_search_query("Title");
        let clear = v.search_box.clear_button_rect(l.search).unwrap();
        click(&mut v, b, clear);
        assert!(v.search_box.inner.text().is_empty());
        for (i, (sort, _)) in SORTS.iter().enumerate() {
            click(&mut v, b, l.sort);
            click(&mut v, b, l.popup(b, Menu::Sort).row(i));
            assert_eq!(v.sort_order, *sort);
            assert_eq!(v.menu, None);
        }
        for (i, (store, _)) in IMPORTS.iter().enumerate() {
            click(&mut v, b, l.import);
            click(&mut v, b, l.popup(b, Menu::Import).row(i));
            assert_eq!(
                v.drain_actions(),
                vec![HwViewAction::OpenGameDiscovery(*store)]
            );
        }
        click(&mut v, b, l.add);
        click(&mut v, b, l.gear);
        click(&mut v, b, l.input);
        assert!(v.steam_grid_db_key_box.focused);
        assert!(!v.search_box.inner.focused);
        click(&mut v, b, l.clear);
        click(&mut v, b, l.gear);
        assert!(!v.settings_popover_open);
        assert_eq!(
            v.drain_actions(),
            vec![HwViewAction::AddGameManual, HwViewAction::ClearArtworkCache]
        );
    }

    #[test]
    fn scrolled_cards_route_overlays_and_cancel_mismatched_releases() {
        let mut v = GamesLibraryView::new();
        v.set_games(sample_games(20));
        let ctx = HwViewContext::default();
        let b = DipRect::new(0.0, 0.0, 920.0, 410.0);
        let l = Layout::new(b);
        let pt = DipPoint::new(l.grid.x + 70.0, l.grid.y + 100.0);
        assert!(v.handle_mouse_wheel(pt, -2.0, b, &ctx));
        assert_eq!(v.grid.scroll_row, 2);
        let (i, r) = GridPointer::slot(&v.grid, l.grid, pt).unwrap();
        assert_eq!(i, 10);
        let configure = v.grid.items[i].configure_button_rect(r);
        let favorite = v.grid.items[i].favorite_button_rect(r);
        click(&mut v, b, r);
        click(&mut v, b, configure);
        click(&mut v, b, favorite);
        assert!(v.grid.items[i].item.is_favorite);
        v.handle_pointer_down(pt, MouseButton::Right, b, &ctx);
        v.handle_pointer_up(pt, MouseButton::Right, b, &ctx);
        v.handle_pointer_down(pt, MouseButton::Left, b, &ctx);
        v.handle_pointer_up(
            DipPoint::new(l.grid.x + 220.0, pt.y),
            MouseButton::Left,
            b,
            &ctx,
        );
        click(&mut v, b, l.gear);
        click(&mut v, b, r);
        assert!(!v.settings_popover_open);
        assert_eq!(
            v.drain_actions(),
            vec![
                HwViewAction::LaunchGame("id-10".into()),
                HwViewAction::OpenGameConfig("id-10".into()),
                HwViewAction::ToggleFavorite("id-10".into()),
                HwViewAction::OpenGameConfig("id-10".into()),
            ]
        );
    }

    fn sample_games(count: usize) -> Vec<LibraryGameEntry> {
        (0..count)
            .map(|i| LibraryGameEntry {
                sort: GameSortEntry {
                    id: format!("id-{i}"),
                    display_name: format!("Title {i}"),
                    store: GameStoreKind::Steam,
                    favorite: i == 0,
                    last_played_unix_secs: 1000 - i as i64,
                    added_unix_secs: i as i64,
                },
                artwork_path: None,
                has_app_icon: false,
            })
            .collect()
    }

    #[test]
    fn games_5_col_grid_has_no_card_tooltip_and_releases_artwork_on_hide() {
        let mut view = GamesLibraryView::new();
        assert_eq!(view.spec().width_dip, 920);
        assert!(view.spec().show_in_taskbar);
        assert_eq!(view.grid.layout.columns, 5);
        assert!(!view.search_box.inner.focused); // NO auto-focus on open

        view.set_visible(true);
        view.set_games(sample_games(20));
        assert_eq!(view.grid.realized_slots(DipPoint::new(0.0, 0.0)).len(), 15);
        for card in &view.grid.items {
            assert_eq!(card.card_tooltip(), None);
        }

        // Password box masks secret and never exposes plaintext in Debug.
        view.update_steam_grid_db_key("sgdb_secret_123".into());
        assert!(!format!("{:?}", view.steam_grid_db_key_box).contains("sgdb_secret_123"));

        view.on_hidden();
        assert!(!view.artwork_cache.is_active());
        assert!(!view.rounded_artwork_cache.borrow().is_active());
    }

    #[test]
    fn uia_tracks_scrolled_realized_rows_and_work_area_clamps_whole_rows() {
        let mut view = GamesLibraryView::new();
        view.set_games(sample_games(20));
        view.grid.scroll_row = 1;
        let ctx = HwViewContext {
            work_area: PxRect::new(0, 0, 1280, 720),
            ..Default::default()
        };
        let (vis_rows, clamped_scroll) = clamped_portrait_grid_viewport(&view.grid, 560.0);
        assert_eq!(vis_rows, 2);
        assert_eq!(clamped_scroll, 1);

        let mut store = UiaTreeStore::new(Default::default(), 1);
        view.register_uia(&mut store, &ctx, PxRect::new(0, 0, 920, 680));
        // Realized cards start at row 1 (index 5 = "id-5"), NOT row 0 ("id-0").
        assert_eq!(
            store.get(1720).map(|n| n.automation_id.as_str()),
            Some("Games.Card.id-5")
        );
        assert!(store.get(1730).is_none());
        let card = store.get(1720).unwrap().bounds_screen_px;
        click(
            &mut view,
            ctx.client_bounds(PxRect::new(0, 0, 920, 680)),
            ctx.dpi.px_to_dip_rect(card),
        );
        assert_eq!(
            view.drain_actions(),
            [HwViewAction::LaunchGame("id-5".into())]
        );
    }

    #[test]
    fn hydrate_from_config_profiles_preserves_store_timestamps_and_artwork() {
        let mut view = GamesLibraryView::new();
        let prof: preysense_config::schema::GameProfile = serde_json::from_str(
            r#"{
                "Id": "steam-620",
                "DisplayName": "Portal 2",
                "ExecutablePath": "D:\\Steam\\Portal2\\portal2.exe",
                "Store": "Steam",
                "IsFavorite": true,
                "LastPlayedUtc": "2026-12-20T12:00:00Z",
                "DateAddedUtc": "2026-01-01T00:00:00Z",
                "CachedArtworkPath": "D:\\Cache\\portal2.jpg"
            }"#,
        )
        .expect("valid GameProfile JSON");

        view.hydrate_from_config_profiles(&[prof]);
        assert_eq!(view.all_games.len(), 1);
        assert_eq!(view.all_games[0].sort.store, GameStoreKind::Steam);
        assert!(view.all_games[0].sort.last_played_unix_secs > 1_700_000_000);
        assert!(view.all_games[0].sort.added_unix_secs > 1_700_000_000);
        assert_eq!(
            parse_iso_utc_unix_secs("2023-11-14T16:13:20-06:00"),
            Some(1_700_000_000)
        );
        assert_eq!(parse_iso_utc_unix_secs("2023-02-29T00:00:00Z"), None);
        assert_eq!(
            view.all_games[0].artwork_path.as_deref(),
            Some(r"D:\Cache\portal2.jpg")
        );
        assert!(view.all_games[0].has_app_icon);
    }

    #[test]
    fn empty_and_populated_games_window_size_matches_csharp_row_rules() {
        let mut view = GamesLibraryView::new();
        let ctx_1080 = HwViewContext {
            work_area: PxRect::new(0, 0, 1920, 1032),
            ..Default::default()
        };
        let empty_h = view.measure_height_dip(&ctx_1080);
        assert_eq!(
            empty_h,
            SpacingTokens::TITLE_BAR_HEIGHT + 10.0 + 56.0 + 10.0 + 16.0 + (3.0 * 248.0 + 2.0 * 12.0)
        );
        view.set_games(sample_games(20));
        assert_eq!(view.measure_height_dip(&ctx_1080), empty_h);

        let ctx_720 = HwViewContext {
            work_area: PxRect::new(0, 0, 1280, 720),
            ..Default::default()
        };
        let expected_720 =
            SpacingTokens::TITLE_BAR_HEIGHT + 10.0 + 56.0 + 10.0 + 16.0 + (2.0 * 248.0 + 12.0);
        assert_eq!(view.measure_height_dip(&ctx_720), expected_720);

        // Layout bottom margin reserves 16 DIP matching C# Margin="16,0,16,16".
        let l = Layout::new(DipRect::new(0.0, 0.0, 920.0, empty_h));
        assert_eq!(l.grid.bottom(), empty_h - 16.0);
        assert_eq!(
            view.grid.layout.fit_complete_rows(l.grid.height, GAMES_WINDOW_DEFAULT_ROWS),
            3
        );
    }

    #[test]
    fn steam_grid_db_key_auto_persists_on_dismiss_and_toolbar_rows_align() {
        let mut view = GamesLibraryView::new();
        let bounds = DipRect::new(0.0, 0.0, 920.0, 800.0);
        let l = Layout::new(bounds);
        assert_eq!(l.search.height, 34.0);
        assert_eq!(l.sort.height, 34.0);
        assert_eq!(l.import.height, 34.0);
        assert_eq!(l.add.height, 34.0);
        assert_eq!(l.gear.y, bounds.y);
        assert_eq!(l.gear.height, SpacingTokens::TITLE_BAR_HEIGHT);
        assert!(view.hit_test_title_bar_control(
            DipPoint::new(l.gear.center_x(), l.gear.center_y()),
            bounds
        ));
        assert_eq!(l.search.y, l.sort.y);

        // Open popover, focus key box, type key, and dismiss without pressing Enter.
        view.settings_popover_open = true;
        view.steam_grid_db_key_box.focus_for_typing();
        assert!(view.handle_char('a'));
        assert!(view.handle_char('b'));
        view.toggle_settings_popover();
        assert!(!view.settings_popover_open);
        assert!(
            view.pending_actions
                .iter()
                .any(|a| matches!(a, HwViewAction::UpdateSteamGridDbApiKey(k) if k == "ab"))
        );

        // Unmodified click-away does not emit a duplicate write.
        view.pending_actions.clear();
        view.settings_popover_open = true;
        view.steam_grid_db_key_box.focus_for_typing();
        view.toggle_settings_popover();
        assert!(view.pending_actions.is_empty());
    }

    #[test]
    fn settings_popover_uia_has_unique_ids_and_valid_integrity() {
        let mut view = GamesLibraryView::new();
        view.set_games(sample_games(4));
        view.settings_popover_open = true;
        let ctx = HwViewContext::default();
        let origin = PxRect::new(0, 0, 920, 666);
        let mut store = UiaTreeStore::new(Default::default(), 1701);
        view.register_uia(&mut store, &ctx, origin);
        store
            .validate_integrity()
            .expect("Games UIA tree must have unique child IDs with settings popover open");
        assert_eq!(
            store.get(1707).map(|n| n.automation_id.as_str()),
            Some("Games.AddToolbar")
        );
        assert_eq!(
            store.get(1710).map(|n| n.automation_id.as_str()),
            Some("Games.ClearCache")
        );
    }
}
