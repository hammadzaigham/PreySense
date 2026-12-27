//! Shared `PortraitGameCard` (165×248 2:3 ratio) and row-virtualized `VirtualPortraitGrid`
//! matching `DESIGN.md`, `PortraitGameCard.xaml`, and `GameRowScrollViewer.cs`.

use crate::dpi::{DipPoint, DipRect};
use crate::layout::VirtualGridLayout;
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};

use super::primitives::ThemedIcon;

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
        let radius = RadiiTokens::PORTRAIT_CARD;
        // Placeholder card background (#242629 matching PortraitGameCard.xaml).
        canvas.fill_rounded_rect(rect, radius, Rgba::from_rgb(0x24, 0x26, 0x29))?;

        if !self.item.has_artwork && !self.item.has_app_icon {
            let icon_rect =
                DipRect::new(rect.center_x() - 16.0, rect.center_y() - 16.0, 32.0, 32.0);
            ThemedIcon::stroke("Lucide.Gamepad2").draw(
                canvas,
                icon_rect,
                Rgba::from_rgba(255, 255, 255, 0x75),
            )?;
        }

        if !self.is_preview {
            // Lower 44% contrast scrim matching `GameCoverTitleGradient` in Controls.xaml.
            let stops = [
                (0.56_f32, Rgba::from_rgba(0, 0, 0, 0x00)),
                (0.714_f32, Rgba::from_rgba(0, 0, 0, 0x33)),
                (0.868_f32, Rgba::from_rgba(0, 0, 0, 0xB3)),
                (1.0_f32, Rgba::from_rgba(0, 0, 0, 0xE6)),
            ];
            canvas.fill_vertical_gradient_rounded_rect(rect, radius, &stops)?;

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

            if self.show_favorite_overlay() {
                let fr = self.favorite_button_rect(rect);
                let bg = if self.favorite_hovered {
                    Rgba::from_rgba(0x18, 0x18, 0x18, 0xD8)
                } else {
                    Rgba::from_rgba(0x18, 0x18, 0x18, 0xAD)
                };
                canvas.fill_rounded_rect(fr, RadiiTokens::CONTROL, bg)?;
                let star_color = if self.item.is_favorite {
                    theme.accent
                } else {
                    Rgba::WHITE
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

            if self.show_configure_overlay() {
                let cr = self.configure_button_rect(rect);
                let bg = if self.configure_hovered {
                    theme.button_hover
                } else {
                    Rgba::from_rgba(0x18, 0x18, 0x18, 0xAD)
                };
                canvas.fill_rounded_rect(cr, RadiiTokens::CONTROL, bg)?;
                let icon_color = if self.configure_hovered {
                    theme.text_primary
                } else {
                    Rgba::WHITE
                };
                ThemedIcon::stroke("Lucide.Settings").draw(
                    canvas,
                    DipRect::new(cr.center_x() - 7.0, cr.center_y() - 7.0, 14.0, 14.0),
                    icon_color,
                )?;
            }
        }

        // Hover subtle accent outline (1 DIP, 0.55 alpha) vs keyboard/controller focus (2 DIP, opaque accent).
        if self.is_navigation_focused && !self.is_preview {
            canvas.stroke_rounded_rect(rect, radius, theme.accent, 2.0)?;
        } else if self.is_hovered && !self.is_preview {
            canvas.stroke_rounded_rect(rect, radius, theme.accent.with_alpha(0x8C), 1.0)?;
        }
        Ok(())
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
