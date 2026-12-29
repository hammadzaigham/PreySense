//! Shared `PortraitGameCard` (165×248 2:3 ratio) and row-virtualized `VirtualPortraitGrid`
//! matching `DESIGN.md`, `PortraitGameCard.xaml`, and `GameRowScrollViewer.cs`.

use std::time::Instant;

use crate::dpi::{DipPoint, DipRect};
use crate::layout::VirtualGridLayout;
use crate::motion::{
    AnimatedProperty, DURATION_HOVER, DURATION_PRESS, Easing, MotionEngine, TrackKey,
    anchor_scale_translate_matrix,
};
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};

use super::primitives::ThemedIcon;

/// Hover zoom target matching `PortraitGameCard.xaml.cs`.
pub const CARD_HOVER_SCALE: f32 = 1.025;
/// Press zoom target matching `PortraitGameCard.xaml.cs`.
pub const CARD_PRESS_SCALE: f32 = 0.98;

/// Optional decoded PBGRA32 artwork payload passed to `PortraitGameCard::draw_animated`.
#[derive(Debug, Clone, Copy)]
pub struct CardArtworkBitmap<'a> {
    pub cache_key: u64,
    pub width_px: u32,
    pub height_px: u32,
    pub pixels_pbgra: &'a [u8],
    pub has_title_gradient: bool,
}

/// Shared hover/press scale + overlay opacity animator for `PortraitGameCard` instances.
/// Reuses `MotionEngine` with zero idle timers.
#[derive(Debug, Clone, Copy)]
pub struct CardMotionState {
    pub scale: f32,
    pub hover_alpha: f32,
}

impl Default for CardMotionState {
    fn default() -> Self {
        Self {
            scale: 1.0,
            hover_alpha: 0.0,
        }
    }
}

/// Drives per-card scale (`1.0` / `1.025` / `0.98`) and hover overlay fade (`0.0..=1.0`)
/// tracks on a caller-owned `MotionEngine`, matching `PortraitGameCard.xaml.cs`.
/// Call once per state transition (hover/press/focus change) so in-flight curves never reset.
pub fn sync_portrait_card_motion(
    engine: &mut MotionEngine,
    node_id: u64,
    hovered: bool,
    pressed: bool,
    nav_focused: bool,
    now: Instant,
) -> CardMotionState {
    let active = hovered || nav_focused;
    let target_scale = if hovered {
        if pressed {
            CARD_PRESS_SCALE
        } else {
            CARD_HOVER_SCALE
        }
    } else {
        1.0
    };
    let target_alpha = if active { 1.0 } else { 0.0 };
    let scale_key = TrackKey::new(node_id, AnimatedProperty::Scale);
    let alpha_key = TrackKey::new(node_id, AnimatedProperty::Opacity);
    let scale_dur = if pressed {
        DURATION_PRESS
    } else {
        DURATION_HOVER
    };
    let cur_scale = engine.current_float(scale_key).unwrap_or(1.0);
    let cur_alpha = engine.current_float(alpha_key).unwrap_or(0.0);
    let upd = engine.start_float(
        scale_key,
        cur_scale,
        target_scale,
        scale_dur,
        Easing::EaseOut,
        now,
    );
    let scale = match upd.value {
        crate::motion::AnimatedValue::Float(v) => v,
        _ => target_scale,
    };
    let upd_a = engine.start_float(
        alpha_key,
        cur_alpha,
        target_alpha,
        DURATION_HOVER,
        Easing::EaseOut,
        now,
    );
    let hover_alpha = match upd_a.value {
        crate::motion::AnimatedValue::Float(v) => v.clamp(0.0, 1.0),
        _ => target_alpha,
    };
    CardMotionState { scale, hover_alpha }
}

/// Samples current animated `(scale, hover_alpha)` for a card node without starting new tracks.
pub fn sample_portrait_card_motion(
    engine: &MotionEngine,
    node_id: u64,
    hovered: bool,
    pressed: bool,
    nav_focused: bool,
) -> CardMotionState {
    let default_scale = if hovered {
        if pressed {
            CARD_PRESS_SCALE
        } else {
            CARD_HOVER_SCALE
        }
    } else {
        1.0
    };
    let default_alpha = if hovered || nav_focused { 1.0 } else { 0.0 };
    CardMotionState {
        scale: engine
            .current_float(TrackKey::new(node_id, AnimatedProperty::Scale))
            .unwrap_or(default_scale),
        hover_alpha: engine
            .current_float(TrackKey::new(node_id, AnimatedProperty::Opacity))
            .unwrap_or(default_alpha)
            .clamp(0.0, 1.0),
    }
}

/// Data snapshot for one rendered portrait game card.
#[derive(Debug, Clone)]
pub struct GameCardItem {
    pub id: String,
    pub display_name: String,
    pub is_favorite: bool,
    pub has_artwork: bool,
    pub has_app_icon: bool,
}

/// Shared 2:3 portrait game card (165×248 DIP, 10 DIP corner radius).
///
/// Enforces `DESIGN.md` rule: NO card-level hover tooltip. Icon-only Configure
/// and Favorite buttons expose localized accessible names and tooltips.
#[derive(Debug, Clone)]
pub struct PortraitGameCard {
    pub item: GameCardItem,
    pub is_preview: bool,
    pub is_hovered: bool,
    pub is_pressed: bool,
    pub is_navigation_focused: bool,
    pub configure_hovered: bool,
    pub favorite_hovered: bool,
    pub automation_prefix: String,
    pub configure_tooltip: String,
    pub favorite_tooltip: String,
}

impl PortraitGameCard {
    const TITLE_GRADIENT: [(f32, Rgba); 4] = [
        (0.56, Rgba::from_rgba(0, 0, 0, 0x00)),
        (0.714, Rgba::from_rgba(0, 0, 0, 0x33)),
        (0.868, Rgba::from_rgba(0, 0, 0, 0xB3)),
        (1.0, Rgba::from_rgba(0, 0, 0, 0xE6)),
    ];

    /// Bake the title contrast into a cached cover before rounding its corners.
    /// The bitmap and gradient then have exactly one antialiased edge at any DPI.
    pub fn apply_title_gradient(pixels: &mut [u8], width: u32) {
        let stride = width as usize * 4;
        if stride == 0 || pixels.len() < stride {
            return;
        }
        let height = pixels.len() / stride;
        let mut stops = Self::TITLE_GRADIENT.as_slice();
        for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
            let pos = (y as f32 + 0.5) / height as f32;
            if pos < stops[0].0 {
                continue;
            }
            while stops.len() > 2 && pos > stops[1].0 {
                stops = &stops[1..];
            }
            let (start, from) = stops[0];
            let (end, to) = stops[1];
            let t = (pos - start) / (end - start);
            let alpha = (f32::from(from.a) + t * f32::from(to.a - from.a)).round() as u16;
            let keep = 255 - alpha;
            for pixel in row.as_chunks_mut::<4>().0 {
                for channel in &mut pixel[..3] {
                    *channel = ((u16::from(*channel) * keep + 127) / 255) as u8;
                }
                pixel[3] = (alpha + (u16::from(pixel[3]) * keep + 127) / 255) as u8;
            }
        }
    }

    pub fn new(item: GameCardItem, is_preview: bool) -> Self {
        Self {
            item,
            is_preview,
            is_hovered: false,
            is_pressed: false,
            is_navigation_focused: false,
            configure_hovered: false,
            favorite_hovered: false,
            automation_prefix: "Games".to_string(),
            configure_tooltip: "Configure".to_string(),
            favorite_tooltip: "Favorite".to_string(),
        }
    }

    /// Always `None`: `DESIGN.md` forbids card-level hover tooltips on `PortraitGameCard`.
    pub const fn card_tooltip(&self) -> Option<&str> {
        None
    }

    /// Hover/press visual scale matching `PortraitGameCard.xaml.cs`.
    pub fn artwork_scale(&self) -> f32 {
        if self.is_preview || !self.is_hovered {
            1.0
        } else if self.is_pressed {
            0.98
        } else {
            1.025
        }
    }

    pub fn favorite_button_rect(&self, card_rect: DipRect) -> DipRect {
        // DESIGN.md §4: favorite sits top-left with 10 DIP margin.
        DipRect::new(card_rect.x + 10.0, card_rect.y + 10.0, 32.0, 32.0)
    }

    pub fn configure_button_rect(&self, card_rect: DipRect) -> DipRect {
        // DESIGN.md §4: hover Configure sits top-right with 10 DIP margin.
        DipRect::new(card_rect.right() - 40.0, card_rect.y + 10.0, 30.0, 30.0)
    }

    pub fn configure_automation_id(&self) -> String {
        format!("{}.Configure.{}", self.automation_prefix, self.item.id)
    }

    pub fn favorite_automation_id(&self) -> String {
        format!("{}.Favorite.{}", self.automation_prefix, self.item.id)
    }

    pub fn show_configure_overlay(&self) -> bool {
        !self.is_preview && (self.is_hovered || self.is_navigation_focused)
    }

    pub fn show_favorite_overlay(&self) -> bool {
        !self.is_preview && (self.item.is_favorite || self.is_hovered || self.is_navigation_focused)
    }

    pub fn hit_test_action(&self, card_rect: DipRect, pt: DipPoint) -> Option<CardAction> {
        if self.is_preview || !card_rect.contains(pt) {
            return None;
        }
        if self.show_configure_overlay() && self.configure_button_rect(card_rect).contains(pt) {
            return Some(CardAction::Configure);
        }
        if self.show_favorite_overlay() && self.favorite_button_rect(card_rect).contains(pt) {
            return Some(CardAction::ToggleFavorite);
        }
        Some(CardAction::Launch)
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let hover_alpha = if self.is_hovered || self.is_navigation_focused {
            1.0
        } else {
            0.0
        };
        self.draw_animated(
            canvas,
            rect,
            theme,
            locale,
            None,
            CardMotionState {
                scale: self.artwork_scale(),
                hover_alpha,
            },
        )
    }

    /// Full C# `PortraitGameCard.xaml` rendering pipeline with animated whole-card zoom
    /// (`1.025` hover / `0.98` press preserving rounded corners) and smooth overlay fade.
    pub fn draw_animated(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
        artwork: Option<CardArtworkBitmap<'_>>,
        motion: CardMotionState,
    ) -> Result<(), RenderError> {
        let radius = RadiiTokens::PORTRAIT_CARD;
        let scale = motion.scale.clamp(0.9, 1.15);
        let hover_alpha = motion.hover_alpha.clamp(0.0, 1.0);
        let scaled = !self.is_preview && (scale - 1.0).abs() > 0.0005;
        let res = (|| -> Result<(), RenderError> {
            if scaled {
                canvas.push_transform(anchor_scale_translate_matrix(
                    rect.center_x(),
                    rect.center_y(),
                    scale,
                    0.0,
                ));
            }
            // Placeholder card background (#242629 matching PortraitGameCard.xaml).
            canvas.fill_rounded_rect(rect, radius, Rgba::from_rgb(0x24, 0x26, 0x29))?;

            // Clipped artwork/fallback layer inside card bounds.
            canvas.push_clip(rect);
            let artwork_res = if let Some(bmp) = artwork {
                // Uniform-to-fill covering `rect` while preserving source aspect ratio.
                let src_w = bmp.width_px.max(1) as f32;
                let src_h = bmp.height_px.max(1) as f32;
                let fit = (rect.width / src_w).max(rect.height / src_h);
                let draw_w = src_w * fit;
                let draw_h = src_h * fit;
                let dst = DipRect::new(
                    rect.center_x() - draw_w * 0.5,
                    rect.center_y() - draw_h * 0.5,
                    draw_w,
                    draw_h,
                );
                canvas
                    .draw_pbgra_bitmap(
                        bmp.cache_key,
                        bmp.width_px,
                        bmp.height_px,
                        bmp.pixels_pbgra,
                        dst,
                    )
                    .map(|_| ())
            } else {
                let icon_rect =
                    DipRect::new(rect.center_x() - 16.0, rect.center_y() - 16.0, 32.0, 32.0);
                ThemedIcon::stroke("Lucide.Gamepad2").draw(
                    canvas,
                    icon_rect,
                    Rgba::from_rgba(255, 255, 255, 0x75),
                )
            };
            canvas.pop_clip();
            artwork_res?;

            if !self.is_preview {
                if !artwork.is_some_and(|bmp| bmp.has_title_gradient) {
                    canvas.fill_vertical_gradient_rounded_rect(
                        rect,
                        radius,
                        &Self::TITLE_GRADIENT,
                    )?;
                }

                // Up to 2 lines of white 16 DIP SemiBold title with 12 DIP side/bottom insets.
                let title_rect = DipRect::new(
                    rect.x + 12.0,
                    rect.bottom() - 12.0 - 40.0,
                    (rect.width - 24.0).max(0.0),
                    40.0,
                );
                let title_fmt = TextFormatSpec::new(
                    TypographyTokens::DISPLAY_FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_GAME_TITLE,
                    TextWeight::SemiBold,
                    locale,
                )
                .with_wrap(true)
                .with_ellipsis(true)
                .with_align(TextAlign::Leading, VerticalAlign::Bottom);
                canvas.draw_text_spec(
                    &self.item.display_name,
                    title_rect,
                    title_fmt,
                    Rgba::WHITE,
                    Some(20.0),
                )?;

                let fav_alpha = if self.item.is_favorite {
                    1.0
                } else {
                    hover_alpha
                };
                if fav_alpha > 0.01 {
                    let fr = self.favorite_button_rect(rect);
                    let base_a: u8 = if self.favorite_hovered { 0xD8 } else { 0xAD };
                    let bg =
                        Rgba::from_rgba(0x18, 0x18, 0x18, (f32::from(base_a) * fav_alpha) as u8);
                    canvas.fill_rounded_rect(fr, RadiiTokens::CONTROL, bg)?;
                    let star_color = if self.item.is_favorite {
                        theme.accent
                    } else {
                        Rgba::WHITE.with_alpha((255.0 * fav_alpha) as u8)
                    };
                    ThemedIcon {
                        icon_key: "Lucide.Star",
                        stroke_thickness: 1.3,
                        filled: self.item.is_favorite,
                    }
                    .draw(
                        canvas,
                        DipRect::new(fr.center_x() - 8.0, fr.center_y() - 8.0, 16.0, 16.0),
                        star_color,
                    )?;
                }

                if hover_alpha > 0.01 {
                    let cr = self.configure_button_rect(rect);
                    let bg = if self.configure_hovered {
                        theme
                            .button_hover
                            .with_alpha((f32::from(theme.button_hover.a) * hover_alpha) as u8)
                    } else {
                        Rgba::from_rgba(0x18, 0x18, 0x18, (f32::from(0xAD_u8) * hover_alpha) as u8)
                    };
                    canvas.fill_rounded_rect(cr, RadiiTokens::CONTROL, bg)?;
                    let icon_color = if self.configure_hovered {
                        theme
                            .text_primary
                            .with_alpha((f32::from(theme.text_primary.a) * hover_alpha) as u8)
                    } else {
                        Rgba::WHITE.with_alpha((255.0 * hover_alpha) as u8)
                    };
                    ThemedIcon::stroke("Lucide.Settings").draw(
                        canvas,
                        DipRect::new(cr.center_x() - 7.0, cr.center_y() - 7.0, 14.0, 14.0),
                        icon_color,
                    )?;
                }
            }

            // Inset focus outline strictly for keyboard/controller navigation so it never clips on grid edges.
            if self.is_navigation_focused && !self.is_preview {
                let inset = 1.0;
                let border_rect = DipRect::new(
                    rect.x + inset,
                    rect.y + inset,
                    (rect.width - inset * 2.0).max(0.0),
                    (rect.height - inset * 2.0).max(0.0),
                );
                canvas.stroke_rounded_rect(
                    border_rect,
                    (radius - inset).max(0.0),
                    theme.accent,
                    2.0,
                )?;
            }
            Ok(())
        })();
        if scaled {
            canvas.pop_transform();
        }
        res
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardAction {
    Launch,
    Configure,
    ToggleFavorite,
}

/// Row-virtualized portrait grid wrapping `VirtualGridLayout`.
/// Only realizes visible rows inside the clipped viewport.
#[derive(Debug, Clone)]
pub struct VirtualPortraitGrid {
    pub layout: VirtualGridLayout,
    pub scroll_row: usize,
    pub viewport_rows: usize,
    pub items: Vec<PortraitGameCard>,
    pub focused_index: Option<usize>,
}

impl VirtualPortraitGrid {
    pub fn games_library() -> Self {
        Self {
            layout: VirtualGridLayout::GAMES_LIBRARY,
            scroll_row: 0,
            viewport_rows: 3,
            items: Vec::new(),
            focused_index: None,
        }
    }

    pub fn game_launcher() -> Self {
        Self {
            layout: VirtualGridLayout::GAME_LAUNCHER,
            scroll_row: 0,
            viewport_rows: 2,
            items: Vec::new(),
            focused_index: None,
        }
    }

    pub fn total_rows(&self) -> usize {
        self.layout.total_rows(self.items.len())
    }

    pub fn update_viewport_for_work_area(&mut self, available_height_dip: f32) -> f32 {
        let rows = self
            .layout
            .fit_complete_rows(available_height_dip, self.total_rows());
        self.viewport_rows = rows;
        let max_scroll = self.total_rows().saturating_sub(rows);
        self.scroll_row = self.scroll_row.min(max_scroll);
        self.layout.viewport_height_for_rows(rows)
    }

    pub fn scroll_wheel(&mut self, notches: i32) {
        self.scroll_row = self.layout.scroll_by_wheel(
            self.scroll_row,
            notches,
            self.viewport_rows,
            self.total_rows(),
        );
    }

    /// Returns realized `(item_index, rect)` pairs strictly for visible rows.
    pub fn realized_slots(&self, origin: DipPoint) -> Vec<(usize, DipRect)> {
        let total_rows = self.total_rows();
        let range = self
            .layout
            .visible_row_range(self.scroll_row, self.viewport_rows, total_rows);
        let cols = self.layout.columns.max(1);
        let mut out = Vec::with_capacity(range.len() * cols);
        self.for_each_realized_slot(origin, |idx, rect| {
            out.push((idx, rect));
            Ok(())
        })
        .expect("infallible push");
        out
    }

    fn for_each_realized_slot<F>(&self, origin: DipPoint, mut f: F) -> Result<(), RenderError>
    where
        F: FnMut(usize, DipRect) -> Result<(), RenderError>,
    {
        let total_rows = self.total_rows();
        let range = self
            .layout
            .visible_row_range(self.scroll_row, self.viewport_rows, total_rows);
        let cols = self.layout.columns.max(1);
        for row in range {
            for col in 0..cols {
                let idx = row * cols + col;
                if idx >= self.items.len() {
                    break;
                }
                let local = self
                    .layout
                    .slot_rect(idx, self.items.len(), self.scroll_row);
                f(
                    idx,
                    DipRect::new(
                        origin.x + local.x,
                        origin.y + local.y,
                        local.width,
                        local.height,
                    ),
                )?;
            }
        }
        Ok(())
    }

    /// Renders only realized visible cards inside the exact whole-row viewport.
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        origin: DipPoint,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let clip_h = self.layout.viewport_height_for_rows(self.viewport_rows);
        let clip = DipRect::new(origin.x, origin.y, self.layout.grid_content_width(), clip_h);
        canvas.push_clip(clip);
        let res = self.for_each_realized_slot(origin, |idx, rect| {
            self.items[idx].draw(canvas, rect, theme, locale)
        });
        canvas.pop_clip();
        res
    }

    pub fn default_window_width(&self) -> f32 {
        if self.layout.columns >= 5 {
            SpacingTokens::GAMES_WINDOW_WIDTH
        } else {
            SpacingTokens::LAUNCHER_WINDOW_WIDTH
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_cards(n: usize) -> Vec<PortraitGameCard> {
        (0..n)
            .map(|i| {
                PortraitGameCard::new(
                    GameCardItem {
                        id: format!("g{i}"),
                        display_name: format!("Game {i}"),
                        is_favorite: i == 0,
                        has_artwork: false,
                        has_app_icon: false,
                    },
                    false,
                )
            })
            .collect()
    }

    #[test]
    fn portrait_card_has_no_card_tooltip_and_ratio_is_2_to_3() {
        let card = make_cards(1).pop().unwrap();
        assert_eq!(card.card_tooltip(), None);
        let ratio = SpacingTokens::PORTRAIT_CARD_WIDTH / SpacingTokens::PORTRAIT_CARD_HEIGHT;
        assert!((ratio - 2.0 / 3.0).abs() < 0.01);
        assert_eq!(card.configure_automation_id(), "Games.Configure.g0");
        assert_eq!(card.favorite_automation_id(), "Games.Favorite.g0");
    }

    #[test]
    fn preview_mode_suppresses_interactive_overlays_and_hits() {
        let mut card = make_cards(1).pop().unwrap();
        card.is_preview = true;
        card.is_hovered = true;
        assert!(!card.show_configure_overlay());
        assert!(!card.show_favorite_overlay());
        let rect = DipRect::new(0.0, 0.0, 165.0, 248.0);
        assert_eq!(card.hit_test_action(rect, DipPoint::new(80.0, 120.0)), None);
    }

    #[test]
    fn virtual_grid_realizes_only_visible_rows() {
        let mut grid = VirtualPortraitGrid::games_library();
        grid.items = make_cards(50); // 10 rows of 5
        grid.update_viewport_for_work_area(1000.0);
        let slots = grid.realized_slots(DipPoint::new(0.0, 0.0));
        assert_eq!(slots.len(), 15); // 3 rows * 5 cols
        assert_eq!(slots.first().unwrap().0, 0);
        assert_eq!(slots.last().unwrap().0, 14);

        grid.scroll_wheel(-2);
        let shifted = grid.realized_slots(DipPoint::new(0.0, 0.0));
        assert_eq!(shifted.first().unwrap().0, 10);
        assert_eq!(shifted.last().unwrap().0, 24);
    }
}
