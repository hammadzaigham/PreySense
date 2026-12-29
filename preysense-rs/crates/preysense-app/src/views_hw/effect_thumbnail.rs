//! Deterministic mini-keyboard lighting effect thumbnail renderer.
//!
//! Port of `PreySense.Frontend/Controls/Lighting/EffectThumbnailControl.cs`.
//! Reuses `preysense-lighting` physical PH16-71 layout, effect instances, and
//! `DemoAudio`. Lazy-initializes effect state on first `advance(...)`, caches
//! pixel-to-cell raster maps (bounded to 12 entries), and releases cached state
//! cleanly via `release()`.

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use preysense_contracts::LightingRgb;
use preysense_lighting::audio::{AudioSpectrum, DemoAudio};
use preysense_lighting::effects::{
    Effect, EffectContext, EffectRegistry, EffectSettings, Frame, RGB_BLACK,
};
use preysense_lighting::layouts::{
    FRAME_CELL_COUNT, FourZoneLayout, KeyMap, PhysicalLayout, ThreeZoneLayout,
};
use preysense_ui::dpi::DipRect;
use preysense_ui::renderer::{Canvas, RenderError};
use preysense_ui::theme::Rgba;

pub const DEFAULT_THUMBNAIL_HEIGHT_DIP: f32 = 72.0;
pub const THUMBNAIL_GAP_SENTINEL: i16 = -1;
pub const THUMBNAIL_OUTSIDE_SENTINEL: i16 = -2;
pub const THUMBNAIL_PLATE_COLOR: Rgba = Rgba::from_rgb(0x10, 0x12, 0x1C);
pub const THUMBNAIL_OFF_KEY_COLOR: Rgba = Rgba::from_rgb(0x23, 0x26, 0x35);
const PLATE_BGRA_U32: u32 = 0xFF10_121C;
const OFF_KEY_BGRA_U32: u32 = 0xFF23_2635;
const MAX_PIXEL_MAP_ENTRIES: usize = 12;

/// Target keyboard topology matching `LightingKeyboardTopology`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThumbnailTopology {
    #[default]
    PerKey,
    FourZone,
    ThreeZone,
}

#[derive(Debug, Clone, Copy)]
struct KeyCapBox {
    cell: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

struct ThumbnailLayout {
    keys: Vec<KeyCapBox>,
    width: f32,
    height: f32,
}

fn thumbnail_layout() -> &'static ThumbnailLayout {
    static LAYOUT: OnceLock<ThumbnailLayout> = OnceLock::new();
    LAYOUT.get_or_init(|| {
        let mut keys = Vec::with_capacity(KeyMap::KEYS.len());
        for &key in KeyMap::KEYS {
            if let Some(rect) = PhysicalLayout::for_cell(key.cell) {
                keys.push(KeyCapBox {
                    cell: key.cell,
                    x: rect.x as f32,
                    y: rect.y as f32,
                    w: rect.width as f32,
                    h: rect.height as f32,
                });
            }
        }
        ThumbnailLayout {
            keys,
            width: PhysicalLayout::width().max(1.0) as f32,
            height: PhysicalLayout::height().max(1.0) as f32,
        }
    })
}

/// Shared bounded pixel-to-cell raster map cache (cleared at 12 entries before inserting a new size).
#[derive(Debug, Default)]
pub struct ThumbnailPixelMapCache {
    maps: HashMap<(u32, u32), Vec<i16>>,
}

impl ThumbnailPixelMapCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.maps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }

    pub fn clear(&mut self) {
        self.maps.clear();
    }

    pub fn get_or_build(&mut self, width: u32, height: u32) -> &[i16] {
        let key = (width.max(1), height.max(1));
        if !self.maps.contains_key(&key) {
            if self.maps.len() >= MAX_PIXEL_MAP_ENTRIES {
                self.maps.clear();
            }
            let built = build_pixel_map(key.0 as usize, key.1 as usize);
            self.maps.insert(key, built);
        }
        self.maps.get(&key).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// Stateful lazy mini-keyboard preview for one Effect Gallery tile.
pub struct EffectThumbnail {
    effect_id: String,
    topology: ThumbnailTopology,
    effect: Option<Box<dyn Effect>>,
    demo_audio: Option<DemoAudio>,
    frame: Frame,
    display_cells: [LightingRgb; FRAME_CELL_COUNT],
    last_rendered: [LightingRgb; FRAME_CELL_COUNT],
    palette_bgra: [u32; FRAME_CELL_COUNT],
    has_rendered_once: bool,
    pub last_seen_seconds: f64,
}

impl fmt::Debug for EffectThumbnail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EffectThumbnail")
            .field("effect_id", &self.effect_id)
            .field("topology", &self.topology)
            .field("holds_state", &self.holds_state())
            .field("has_rendered_once", &self.has_rendered_once)
            .field("last_seen_seconds", &self.last_seen_seconds)
            .finish_non_exhaustive()
    }
}

impl EffectThumbnail {
    /// Creates a dormant thumbnail with zero effect/audio allocation until `advance`.
    pub fn new(effect_id: impl Into<String>, topology: ThumbnailTopology) -> Self {
        Self {
            effect_id: effect_id.into(),
            topology,
            effect: None,
            demo_audio: None,
            frame: Frame::new(),
            display_cells: [RGB_BLACK; FRAME_CELL_COUNT],
            last_rendered: [RGB_BLACK; FRAME_CELL_COUNT],
            palette_bgra: [OFF_KEY_BGRA_U32; FRAME_CELL_COUNT],
            has_rendered_once: false,
            last_seen_seconds: 0.0,
        }
    }

    pub fn effect_id(&self) -> &str {
        &self.effect_id
    }

    pub fn topology(&self) -> ThumbnailTopology {
        self.topology
    }

    /// Returns `true` when lazy effect/audio state or a rendered frame is held.
    pub fn holds_state(&self) -> bool {
        self.effect.is_some() || self.demo_audio.is_some() || self.has_rendered_once
    }

    pub fn has_rendered_frame(&self) -> bool {
        self.has_rendered_once
    }

    pub fn display_cells(&self) -> &[LightingRgb; FRAME_CELL_COUNT] {
        &self.display_cells
    }

    fn preview_effect_id(&self) -> &str {
        if self.topology != ThumbnailTopology::PerKey {
            if self.effect_id.eq_ignore_ascii_case("kb-breathing") {
                return "hw-preview-breathing";
            }
            if self.effect_id.eq_ignore_ascii_case("kb-ripple") {
                return "hw-preview-ripple";
            }
            if self.effect_id.eq_ignore_ascii_case("kb-zoom") {
                return "hw-preview-zoom";
            }
            if self.effect_id.eq_ignore_ascii_case("kb-snake") {
                return "hw-preview-snake";
            }
            if self.effect_id.eq_ignore_ascii_case("kb-disco") {
                return "hw-preview-disco";
            }
        }
        &self.effect_id
    }

    /// Advances the deterministic preview simulation and projects into `topology`.
    /// Returns `true` if the displayed cell colors changed since the last frame.
    pub fn advance(
        &mut self,
        time_seconds: f64,
        delta_seconds: f64,
        settings: &EffectSettings,
        use_demo_audio: bool,
        presses: &[usize],
    ) -> bool {
        if self.effect.is_none() {
            let preview_id = self.preview_effect_id();
            self.effect = EffectRegistry::create(preview_id);
        }
        self.frame.fill(RGB_BLACK);
        if let Some(effect) = self.effect.as_deref_mut() {
            let speed = if settings.speed.is_finite() {
                settings.speed.clamp(0.25, 3.0)
            } else {
                1.0
            };
            let now = if time_seconds.is_finite() {
                time_seconds.max(0.0)
            } else {
                0.0
            };
            let dt = if delta_seconds.is_finite() {
                delta_seconds.clamp(0.0, 0.1)
            } else {
                0.0
            };
            let audio_ref: Option<&mut dyn AudioSpectrum> = if effect.uses_audio() && use_demo_audio
            {
                let audio = self.demo_audio.get_or_insert_with(DemoAudio::new);
                audio.time = now;
                Some(audio)
            } else {
                None
            };
            let mut ctx = EffectContext {
                time: now * speed,
                real_time: now,
                delta_time: dt,
                settings,
                audio: audio_ref,
                presses,
                screen: None,
            };
            effect.render(&mut self.frame, &mut ctx);
        }

        match self.topology {
            ThumbnailTopology::ThreeZone => {
                let mut zones = [RGB_BLACK; 3];
                ThreeZoneLayout::average_into(self.frame.cells(), &mut zones);
                ThreeZoneLayout::spread(&zones, &mut self.display_cells);
            }
            ThumbnailTopology::FourZone => {
                let mut zones = [RGB_BLACK; 4];
                FourZoneLayout::average_into(self.frame.cells(), &mut zones);
                FourZoneLayout::spread(&zones, &mut self.display_cells);
            }
            ThumbnailTopology::PerKey => {
                self.display_cells = *self.frame.cells();
            }
        }

        if self.has_rendered_once && self.display_cells == self.last_rendered {
            return false;
        }
        self.last_rendered = self.display_cells;
        for (slot, &rgb) in self.palette_bgra.iter_mut().zip(self.display_cells.iter()) {
            *slot = if rgb == RGB_BLACK {
                OFF_KEY_BGRA_U32
            } else {
                0xFF00_0000 | ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | (rgb.b as u32)
            };
        }
        self.has_rendered_once = true;
        true
    }

    /// Releases cached effect instance, demo audio, and rendered frame state on hide/evict.
    pub fn release(&mut self) {
        self.effect = None;
        self.demo_audio = None;
        self.frame.fill(RGB_BLACK);
        self.display_cells.fill(RGB_BLACK);
        self.last_rendered.fill(RGB_BLACK);
        self.palette_bgra.fill(OFF_KEY_BGRA_U32);
        self.has_rendered_once = false;
    }

    /// Draws the thumbnail directly on a Direct2D `Canvas` with zero allocations.
    /// Renders the rounded plate placeholder when released or not yet rendered.
    pub fn draw(&self, canvas: &mut Canvas<'_>, bounds: DipRect) -> Result<(), RenderError> {
        if !is_drawable_bounds(bounds) {
            return Ok(());
        }
        if !self.has_rendered_once {
            return canvas.fill_rounded_rect(
                bounds,
                thumbnail_plate_radius(bounds),
                THUMBNAIL_PLATE_COLOR,
            );
        }
        draw_mini_keyboard_cells(canvas, bounds, &self.display_cells)
    }

    /// Software BGRA32 rasterization reusing the bounded pixel-to-cell cache.
    pub fn rasterize_bgra(
        &self,
        width_px: u32,
        height_px: u32,
        cache: &mut ThumbnailPixelMapCache,
        out_bgra: &mut Vec<u8>,
    ) {
        let w = width_px.max(8);
        let h = height_px.max(8);
        let Some(pixel_count) = (w as usize).checked_mul(h as usize) else {
            out_bgra.clear();
            return;
        };
        let Some(byte_len) = pixel_count.checked_mul(4) else {
            out_bgra.clear();
            return;
        };
        out_bgra.resize(byte_len, 0);
        let map = cache.get_or_build(w, h);
        for (i, &key) in map.iter().enumerate().take(pixel_count) {
            let color = if key >= 0 && (key as usize) < FRAME_CELL_COUNT {
                self.palette_bgra[key as usize]
            } else if key == THUMBNAIL_GAP_SENTINEL {
                PLATE_BGRA_U32
            } else {
                0
            };
            let base = i * 4;
            out_bgra[base..base + 4].copy_from_slice(&color.to_le_bytes());
        }
    }
}

fn is_drawable_bounds(bounds: DipRect) -> bool {
    bounds.x.is_finite()
        && bounds.y.is_finite()
        && bounds.width.is_finite()
        && bounds.height.is_finite()
        && bounds.width >= 8.0
        && bounds.height >= 8.0
}

fn thumbnail_plate_radius(bounds: DipRect) -> f32 {
    (bounds.width.min(bounds.height) * (6.0 / 72.0)).clamp(4.0, 24.0)
}

/// Stateless helper drawing any 128-cell frame as a compact mini-keyboard on `Canvas`.
pub fn draw_mini_keyboard_cells(
    canvas: &mut Canvas<'_>,
    bounds: DipRect,
    cells: &[LightingRgb; FRAME_CELL_COUNT],
) -> Result<(), RenderError> {
    if !is_drawable_bounds(bounds) {
        return Ok(());
    }
    let layout = thumbnail_layout();
    let pad_x = bounds.width * 0.03;
    let pad_y = bounds.height * 0.08;
    let scale = ((bounds.width - 2.0 * pad_x) / layout.width)
        .min((bounds.height - 2.0 * pad_y) / layout.height)
        .max(0.001);
    let left = bounds.x + (bounds.width - layout.width * scale) * 0.5;
    let top = bounds.y + (bounds.height - layout.height * scale) * 0.5;
    let plate_radius = thumbnail_plate_radius(bounds);
    let key_radius = (7.0 * scale).max(0.5);

    canvas.fill_rounded_rect(bounds, plate_radius, THUMBNAIL_PLATE_COLOR)?;
    for key in &layout.keys {
        let rgb = cells[key.cell];
        let color = if rgb == RGB_BLACK {
            THUMBNAIL_OFF_KEY_COLOR
        } else {
            Rgba::from_rgb(rgb.r, rgb.g, rgb.b)
        };
        let rect = DipRect::new(
            left + key.x * scale,
            top + key.y * scale,
            key.w * scale,
            key.h * scale,
        );
        canvas.fill_rounded_rect(rect, key_radius, color)?;
    }
    Ok(())
}

fn build_pixel_map(width: usize, height: usize) -> Vec<i16> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let layout = thumbnail_layout();
    let w_f = width as f64;
    let h_f = height as f64;
    let pad_x = w_f * 0.03;
    let pad_y = h_f * 0.08;
    let scale = ((w_f - 2.0 * pad_x) / layout.width as f64)
        .min((h_f - 2.0 * pad_y) / layout.height as f64)
        .max(0.001);
    let left = (w_f - layout.width as f64 * scale) * 0.5;
    let top = (h_f - layout.height as f64 * scale) * 0.5;
    let plate_radius = (w_f.min(h_f) * (6.0 / 72.0)).clamp(4.0, 24.0);
    let key_radius = 7.0 * scale;

    let mut map = vec![THUMBNAIL_GAP_SENTINEL; width * height];
    for y in 0..height {
        for x in 0..width {
            if !inside_rounded(
                x as f64 + 0.5,
                y as f64 + 0.5,
                0.0,
                0.0,
                w_f,
                h_f,
                plate_radius,
            ) {
                map[y * width + x] = THUMBNAIL_OUTSIDE_SENTINEL;
            }
        }
    }

    for key in &layout.keys {
        let x0 = left + key.x as f64 * scale;
        let y0 = top + key.y as f64 * scale;
        let w = key.w as f64 * scale;
        let h = key.h as f64 * scale;
        if !x0.is_finite() || !y0.is_finite() || !w.is_finite() || !h.is_finite() {
            continue;
        }
        let min_y = (y0 as isize).max(0) as usize;
        let max_y = ((y0 + h) as isize).min(height as isize - 1).max(0) as usize;
        let min_x = (x0 as isize).max(0) as usize;
        let max_x = ((x0 + w) as isize).min(width as isize - 1).max(0) as usize;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                if inside_rounded(x as f64 + 0.5, y as f64 + 0.5, x0, y0, w, h, key_radius) {
                    map[y * width + x] = key.cell as i16;
                }
            }
        }
    }
    map
}

fn inside_rounded(px: f64, py: f64, x: f64, y: f64, w: f64, h: f64, radius: f64) -> bool {
    if px < x || py < y || px >= x + w || py >= y + h {
        return false;
    }
    let r = radius.clamp(0.0, w.min(h) * 0.5);
    let dx = (x + r - px).max(px - (x + w - r)).max(0.0);
    let dy = (y + r - py).max(py - (y + h - r)).max(0.0);
    dx * dx + dy * dy <= r * r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_state_initializes_on_advance_and_releases_cleanly() {
        let mut thumb = EffectThumbnail::new("static", ThumbnailTopology::PerKey);
        assert!(!thumb.holds_state());
        assert!(!thumb.has_rendered_frame());

        let settings = EffectSettings {
            color: LightingRgb::new(0x00, 0xAE, 0xC7),
            ..EffectSettings::default()
        };
        assert!(thumb.advance(0.0, 0.016, &settings, false, &[]));
        assert!(thumb.holds_state());
        assert!(thumb.has_rendered_frame());
        // Identical static frame returns false (no redundant repaint).
        assert!(!thumb.advance(0.5, 0.016, &settings, false, &[]));

        thumb.release();
        assert!(!thumb.holds_state());
        assert!(!thumb.has_rendered_frame());
        assert!(thumb.display_cells().iter().all(|&c| c == RGB_BLACK));
    }

    #[test]
    fn deterministic_audio_and_zone_projections_work() {
        let settings = EffectSettings::default();
        let mut a = EffectThumbnail::new("spectrum", ThumbnailTopology::FourZone);
        let mut b = EffectThumbnail::new("spectrum", ThumbnailTopology::FourZone);
        assert!(a.advance(0.25, 0.016, &settings, true, &[]));
        assert!(b.advance(0.25, 0.016, &settings, true, &[]));
        assert_eq!(a.display_cells(), b.display_cells());

        let mut c = EffectThumbnail::new("rainbow", ThumbnailTopology::ThreeZone);
        assert!(c.advance(0.5, 0.016, &settings, false, &[]));
        assert!(c.display_cells().iter().any(|&rgb| rgb != RGB_BLACK));

        a.release();
        b.release();
        c.release();
        assert!(!a.holds_state() && !b.holds_state() && !c.holds_state());
    }

    #[test]
    fn pixel_map_cache_is_bounded_and_rasterizes_plate_and_keys() {
        let mut cache = ThumbnailPixelMapCache::new();
        for i in 0..16 {
            let _ = cache.get_or_build(120 + i, 72);
        }
        assert!(cache.len() <= MAX_PIXEL_MAP_ENTRIES);

        let mut thumb = EffectThumbnail::new("static", ThumbnailTopology::PerKey);
        let settings = EffectSettings {
            color: LightingRgb::new(255, 0, 128),
            ..EffectSettings::default()
        };
        thumb.advance(0.0, 0.016, &settings, false, &[]);
        let mut buf = Vec::new();
        thumb.rasterize_bgra(160, 72, &mut cache, &mut buf);
        assert_eq!(buf.len(), 160 * 72 * 4);
        // Very top-left corner lies outside rounded plate radius.
        assert_eq!(&buf[0..4], &[0, 0, 0, 0]);
        // At least one lit pixel matches BGRA(128, 0, 255, 255).
        assert!(
            buf.as_chunks::<4>().0.contains(&[128, 0, 255, 255]),
            "expected lit key pixel in BGRA output"
        );
    }

    #[test]
    fn software_d2d_draws_placeholder_and_rendered_thumbnail_without_panic() {
        use preysense_platform::windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        use preysense_ui::dpi::{DpiScale, PxSize};
        use preysense_ui::renderer::{DashboardRenderer, RendererBackendMode};
        use preysense_ui::window::{
            WindowConfig, WindowEvent, WindowEventHandler, WindowHost, create_window,
        };

        struct NoopHandler;
        impl WindowEventHandler for NoopHandler {
            fn on_event(&mut self, _host: &mut WindowHost, _event: WindowEvent) {}
        }

        let hwnd = create_window(
            WindowConfig {
                width_dip: 200.0,
                height_dip: 80.0,
                show_in_taskbar: false,
                ..Default::default()
            },
            RendererBackendMode::Software,
            Box::new(NoopHandler),
        )
        .expect("create hidden software test HWND");
        let mut renderer = DashboardRenderer::new(RendererBackendMode::Software);
        let mut thumb = EffectThumbnail::new("rainbow", ThumbnailTopology::PerKey);
        let bounds = DipRect::new(0.0, 0.0, 180.0, DEFAULT_THUMBNAIL_HEIGHT_DIP);

        // Placeholder draw before first advance
        let res_placeholder = renderer.render_frame(
            hwnd,
            PxSize {
                width: 200,
                height: 80,
            },
            DpiScale::STANDARD,
            false,
            Rgba::from_rgb(0x14, 0x16, 0x1E),
            |canvas| thumb.draw(canvas, bounds),
        );
        assert!(res_placeholder.is_ok(), "{res_placeholder:?}");

        // Rendered draw after advance
        thumb.advance(0.4, 0.016, &EffectSettings::default(), false, &[]);
        let res_live = renderer.render_frame(
            hwnd,
            PxSize {
                width: 200,
                height: 80,
            },
            DpiScale::STANDARD,
            false,
            Rgba::from_rgb(0x14, 0x16, 0x1E),
            |canvas| thumb.draw(canvas, bounds),
        );
        assert!(res_live.is_ok(), "{res_live:?}");

        thumb.release();
        // Exact 12-entry cap: 12 distinct sizes fit, 13th clears and leaves 1.
        let mut exact_cache = ThumbnailPixelMapCache::new();
        for i in 0..MAX_PIXEL_MAP_ENTRIES {
            let _ = exact_cache.get_or_build(100 + i as u32, 72);
        }
        assert_eq!(exact_cache.len(), MAX_PIXEL_MAP_ENTRIES);
        let _ = exact_cache.get_or_build(200, 72);
        assert_eq!(exact_cache.len(), 1);
        exact_cache.clear();
        assert!(exact_cache.is_empty());

        // Oversized corner radius clamps cleanly inside `inside_rounded`.
        assert!(inside_rounded(5.0, 5.0, 0.0, 0.0, 10.0, 10.0, 50.0));
        assert!(!inside_rounded(0.1, 0.1, 0.0, 0.0, 10.0, 10.0, 50.0));

        // Non-finite timing/speed values sanitize cleanly instead of poisoning effects.
        let mut thumb_nan = EffectThumbnail::new("rainbow", ThumbnailTopology::PerKey);
        let bad_settings = EffectSettings {
            speed: f64::NAN,
            ..EffectSettings::default()
        };
        assert!(thumb_nan.advance(f64::INFINITY, f64::NAN, &bad_settings, false, &[]));
        assert!(
            thumb_nan
                .display_cells()
                .iter()
                .any(|&rgb| rgb != RGB_BLACK)
        );
        thumb_nan.release();

        renderer.release_all();
        // SAFETY: Destroys the test-owned hidden window handle created above.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
