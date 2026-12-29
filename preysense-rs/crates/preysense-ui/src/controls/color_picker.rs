//! Shared `ColorWheel` (164×164 HSV wheel) and `ColorSwatchPicker` matching
//! `ColorWheelControl.cs`, `ColorSwatchPicker.xaml`, and `DESIGN.md`.

use crate::dpi::{DipPoint, DipRect};
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatSpec, TextWeight, VerticalAlign};
use crate::theme::{RadiiTokens, Rgba, SpacingTokens, ThemeTokens, TypographyTokens};

use super::primitives::{InteractionState, draw_focus_ring};

/// 164×164 HSV color wheel with thumb radius 7, outer stroke 2.5, inset 9.25.
#[derive(Debug, Clone)]
pub struct ColorWheel {
    pub selected: Rgba,
    pub draft: Rgba,
    pub dragging: bool,
}

impl Default for ColorWheel {
    fn default() -> Self {
        let teal = Rgba::from_rgb(0x00, 0xE5, 0xFF);
        Self {
            selected: teal,
            draft: teal,
            dragging: false,
        }
    }
}

impl ColorWheel {
    pub const SIZE_DIP: f32 = SpacingTokens::COLOR_WHEEL_SIZE;
    pub const THUMB_RADIUS: f32 = 7.0;
    pub const THUMB_OUTER_STROKE: f32 = 2.5;
    pub const WHEEL_INSET: f32 = Self::THUMB_RADIUS + Self::THUMB_OUTER_STROKE * 0.5 + 1.0;

    pub fn radius(rect: DipRect) -> f32 {
        (rect.width.min(rect.height) * 0.5 - Self::WHEEL_INSET).max(1.0)
    }

    /// Canonical circular hit test including thumb radius and 4 DIP grab tolerance.
    pub fn hit_test(rect: DipRect, pt: DipPoint) -> bool {
        let dx = pt.x - rect.center_x();
        let dy = pt.y - rect.center_y();
        let hit_r = Self::radius(rect) + Self::THUMB_RADIUS + 4.0;
        dx * dx + dy * dy <= hit_r * hit_r
    }

    /// Draws the HSV wheel bitmap, 2 DIP outer ring, and draggable thumb.
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
    ) -> Result<(), RenderError> {
        let rad = Self::radius(rect);
        canvas.draw_color_wheel(rect, rad)?;
        canvas.stroke_ellipse(
            DipPoint::new(rect.center_x(), rect.center_y()),
            rad,
            rad,
            theme.border_main,
            2.0,
        )?;
        self.draw_thumb(canvas, rect)
    }

    pub fn pick_at(&mut self, rect: DipRect, pt: DipPoint, commit: bool) -> Rgba {
        let cx = rect.center_x();
        let cy = rect.center_y();
        let rad = Self::radius(rect);
        let dx = (pt.x - cx) as f64;
        let dy = (pt.y - cy) as f64;
        let mut angle = dy.atan2(dx);
        if angle < 0.0 {
            angle += core::f64::consts::TAU;
        }
        let hue = angle * 180.0 / core::f64::consts::PI;
        let sat = ((dx * dx + dy * dy).sqrt() / rad as f64).clamp(0.0, 1.0);
        let color = Rgba::from_hsv(hue, sat, 1.0);
        self.draft = color;
        if commit {
            self.selected = color;
            self.dragging = false;
        }
        color
    }

    pub fn thumb_position(&self, rect: DipRect) -> DipPoint {
        let color = if self.dragging {
            self.draft
        } else {
            self.selected
        };
        let (h, s, _) = color.to_hsv();
        let rad = Self::radius(rect) as f64;
        let ang = h * core::f64::consts::PI / 180.0;
        DipPoint::new(
            rect.center_x() + (s * rad * ang.cos()) as f32,
            rect.center_y() + (s * rad * ang.sin()) as f32,
        )
    }

    /// Draws the wheel rings (or caller uploads cached wheel bitmap) plus the draggable thumb.
    pub fn draw_thumb(&self, canvas: &mut Canvas<'_>, rect: DipRect) -> Result<(), RenderError> {
        let color = if self.dragging {
            self.draft
        } else {
            self.selected
        };
        let pos = self.thumb_position(rect);
        canvas.fill_ellipse(pos, Self::THUMB_RADIUS, Self::THUMB_RADIUS, color)?;
        canvas.stroke_ellipse(
            pos,
            Self::THUMB_RADIUS,
            Self::THUMB_RADIUS,
            Rgba::BLACK,
            Self::THUMB_OUTER_STROKE,
        )?;
        canvas.stroke_ellipse(
            pos,
            Self::THUMB_RADIUS,
            Self::THUMB_RADIUS,
            Rgba::WHITE,
            1.5,
        )
    }
}

/// Draws a rounded color preview swatch with the standard theme border.
pub fn draw_color_swatch(
    canvas: &mut Canvas<'_>,
    rect: DipRect,
    color: Rgba,
    radius: f32,
    theme: &ThemeTokens,
) -> Result<(), RenderError> {
    canvas.fill_rounded_rect(rect, radius, color)?;
    canvas.stroke_rounded_rect(rect, radius, theme.border_main, 1.0)
}

/// Named color swatch entry.
#[derive(Debug, Clone)]
pub struct ColorSwatch {
    pub name: String,
    pub color: Rgba,
}

/// Grid of color swatch cards matching `ColorSwatchPicker.xaml`:
/// 22 DIP color strip (radius 4), caption label below, centered 22×3 accent underline.
#[derive(Debug, Clone)]
pub struct ColorSwatchPicker {
    pub columns: usize,
    pub swatches: Vec<ColorSwatch>,
    pub selected_index: usize,
    pub states: Vec<InteractionState>,
}

impl ColorSwatchPicker {
    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        theme: &ThemeTokens,
        locale: &str,
    ) -> Result<(), RenderError> {
        let cols = self.columns.max(1);
        let cell_w = rect.width / cols as f32;
        let cell_h = 54.0_f32;
        let fmt = TextFormatSpec::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_CAPTION,
            TextWeight::Medium,
            locale,
        )
        .with_align(TextAlign::Center, VerticalAlign::Top)
        .with_wrap(true);
        for (i, swatch) in self.swatches.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let cell = DipRect::new(
                rect.x + col as f32 * cell_w + 2.0,
                rect.y + row as f32 * cell_h + 2.0,
                (cell_w - 4.0).max(0.0),
                cell_h - 4.0,
            );
            let st = self.states.get(i).copied().unwrap_or_default();
            if st.hovered {
                canvas.fill_rounded_rect(cell, RadiiTokens::CONTROL, theme.button_hover)?;
            }
            let bar = DipRect::new(
                cell.x + 4.0,
                cell.y + 4.0,
                (cell.width - 8.0).max(0.0),
                22.0,
            );
            canvas.fill_rounded_rect(bar, 4.0, swatch.color)?;
            let lr = DipRect::new(
                cell.x + 2.0,
                bar.bottom() + 4.0,
                (cell.width - 4.0).max(0.0),
                16.0,
            );
            canvas.draw_text_spec(&swatch.name, lr, fmt, theme.text_primary, None)?;
            if i == self.selected_index {
                let ul = DipRect::new(
                    cell.center_x() - SpacingTokens::UNDERLINE_WIDTH * 0.5,
                    cell.bottom() - SpacingTokens::UNDERLINE_HEIGHT - 1.0,
                    SpacingTokens::UNDERLINE_WIDTH,
                    SpacingTokens::UNDERLINE_HEIGHT,
                );
                canvas.fill_rounded_rect(ul, RadiiTokens::UNDERLINE, theme.accent)?;
            }
            draw_focus_ring(
                canvas,
                cell,
                RadiiTokens::CONTROL,
                theme,
                st.keyboard_focused,
            )?;
        }
        Ok(())
    }
}
