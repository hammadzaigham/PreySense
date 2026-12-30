// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Complete 128-cell lighting `Frame`, color math, `LedCurve`, `EffectMath`,
//! `Shaping`, `EffectKit`, animations, hardware previews, Screen Mirror effects,
//! spatial effects, typing effects, zone/Nitro effects, and ALL 10 collections
//! (`Ambient`, `Celebration`, `Handy`, `Music`, `Nature`, `Pattern`, `Retro`,
//! `SciFi`, `Space`, `Typing`).

pub mod animated;
pub mod basic;
pub mod collections_a;
pub mod collections_b;
pub mod typing;
pub mod zone;

use std::fmt;

use preysense_contracts::lighting::LightingRgb;

use crate::audio::AudioSpectrum;
use crate::layouts::{FRAME_CELL_COUNT, LaptopLayout};
use crate::screen_mirror::ScreenGrid;

pub use animated::*;
pub use basic::*;
pub use collections_a::*;
pub use collections_b::*;
pub use typing::*;
pub use zone::*;

/// Re-exported canonical 24-bit RGB color shared across engine, config, and transports.
pub type Rgb = LightingRgb;

pub const RGB_BLACK: Rgb = Rgb::new(0, 0, 0);
pub const RGB_WHITE: Rgb = Rgb::new(255, 255, 255);
pub const RGB_PREDATOR_TEAL: Rgb = Rgb::PREDATOR_TEAL;

#[inline]
fn to_byte(unit: f64) -> u8 {
    (unit * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Hue in degrees (any value, wraps), saturation and value `0..=1`.
pub fn rgb_from_hsv(hue: f64, saturation: f64, value: f64) -> Rgb {
    let h = ((hue % 360.0) + 360.0) % 360.0;
    let c = value * saturation;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = value - c;
    let (r, g, b) = match (h / 60.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Rgb::new(to_byte(r + m), to_byte(g + m), to_byte(b + m))
}

/// Hue in degrees `0..360`, saturation and value `0..=1`.
pub fn rgb_to_hsv(c: Rgb) -> (f64, f64, f64) {
    let r = c.r as f64 / 255.0;
    let g = c.g as f64 / 255.0;
    let b = c.b as f64 / 255.0;
    let max = r.max(g.max(b));
    let min = r.min(g.min(b));
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if (max - r).abs() < f64::EPSILON {
        60.0 * (((g - b) / delta) % 6.0)
    } else if (max - g).abs() < f64::EPSILON {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    (
        (hue + 360.0) % 360.0,
        if max == 0.0 { 0.0 } else { delta / max },
        max,
    )
}

#[inline]
pub fn rgb_lerp(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    Rgb::new(
        to_byte((a.r as f64 + (b.r as f64 - a.r as f64) * t) / 255.0),
        to_byte((a.g as f64 + (b.g as f64 - a.g as f64) * t) / 255.0),
        to_byte((a.b as f64 + (b.b as f64 - a.b as f64) * t) / 255.0),
    )
}

#[inline]
pub fn rgb_scale(c: Rgb, factor: f64) -> Rgb {
    Rgb::new(
        to_byte(c.r as f64 * factor / 255.0),
        to_byte(c.g as f64 * factor / 255.0),
        to_byte(c.b as f64 * factor / 255.0),
    )
}

#[inline]
pub fn rgb_max(a: Rgb, b: Rgb) -> Rgb {
    Rgb::new(a.r.max(b.r), a.g.max(b.g), a.b.max(b.b))
}

#[inline]
pub fn rgb_add(a: Rgb, b: Rgb) -> Rgb {
    Rgb::new(
        a.r.saturating_add(b.r),
        a.g.saturating_add(b.g),
        a.b.saturating_add(b.b),
    )
}

pub fn rgb_format_hex(c: Rgb) -> String {
    format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

pub fn rgb_parse_hex(hex: &str) -> Option<Rgb> {
    let trimmed = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let val = u32::from_str_radix(trimmed, 16).ok()?;
    Some(Rgb::new((val >> 16) as u8, (val >> 8) as u8, val as u8))
}

/// Deterministic zero-dep PRNG (`xorshift64*`) for reproducible particle/typing effects.
#[derive(Debug, Clone)]
pub(crate) struct Rng {
    state: u64,
}

impl Rng {
    pub(crate) const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64))
    }

    pub(crate) fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() as usize) % bound
        }
    }
}

/// Shared Murmur-style integer hash used by hardware previews and procedural effects.
#[inline]
pub fn preview_hash_mix(a: u32, b: u32) -> u32 {
    let mut x = a
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(b.wrapping_mul(0x85EB_CA77))
        .wrapping_add(0xC2B2_AE3D);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

/// One colour per lighting cell of the keyboard (128 cells).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    cells: [Rgb; FRAME_CELL_COUNT],
}

impl Default for Frame {
    fn default() -> Self {
        Self::new()
    }
}

impl Frame {
    pub const CELL_COUNT: usize = FRAME_CELL_COUNT;

    pub const fn new() -> Self {
        Self {
            cells: [RGB_BLACK; FRAME_CELL_COUNT],
        }
    }

    #[inline]
    pub fn cells(&self) -> &[Rgb; FRAME_CELL_COUNT] {
        &self.cells
    }

    #[inline]
    pub fn cells_mut(&mut self) -> &mut [Rgb; FRAME_CELL_COUNT] {
        &mut self.cells
    }

    #[inline]
    pub fn get(&self, cell: usize) -> Rgb {
        self.cells.get(cell).copied().unwrap_or(RGB_BLACK)
    }

    #[inline]
    pub fn set(&mut self, cell: usize, color: Rgb) {
        if let Some(slot) = self.cells.get_mut(cell) {
            *slot = color;
        }
    }

    #[inline]
    pub fn fill(&mut self, color: Rgb) {
        self.cells.fill(color);
    }

    #[inline]
    pub fn copy_to(&self, other: &mut Frame) {
        other.cells = self.cells;
    }

    #[inline]
    pub fn copy_to_slice(&self, dst: &mut [Rgb]) {
        let count = dst.len().min(FRAME_CELL_COUNT);
        dst[..count].copy_from_slice(&self.cells[..count]);
    }

    #[inline]
    pub fn same_as(&self, other: &Frame) -> bool {
        self.cells == other.cells
    }

    #[inline]
    pub fn same_as_slice(&self, other: &[Rgb]) -> bool {
        self.cells.as_slice() == other
    }
}

/// Floored gamma-2.2 LED curve turning screen-space colors into linear LED values.
#[derive(Debug)]
pub struct LedCurve;

impl LedCurve {
    pub const EXPONENT: f64 = 2.2;

    fn table() -> &'static [u8; 256] {
        static TABLE: std::sync::OnceLock<[u8; 256]> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            let mut t = [0u8; 256];
            for (i, slot) in t.iter_mut().enumerate() {
                *slot = (255.0 * (i as f64 / 255.0).powf(Self::EXPONENT) + 1e-9).floor() as u8;
            }
            t
        })
    }

    #[inline]
    pub fn apply_byte(value: u8) -> u8 {
        Self::table()[value as usize]
    }

    #[inline]
    pub fn apply(color: Rgb) -> Rgb {
        let t = Self::table();
        Rgb::new(
            t[color.r as usize],
            t[color.g as usize],
            t[color.b as usize],
        )
    }
}

/// Procedural math helpers matching RaptorSense's `EffectMath`.
#[derive(Debug)]
pub struct EffectMath;

impl EffectMath {
    pub fn noise(x: f64, y: f64) -> f64 {
        let ix = x.floor() as i32;
        let iy = y.floor() as i32;
        let fx = x - ix as f64;
        let fy = y - iy as f64;
        let sx = fx * fx * (3.0 - 2.0 * fx);
        let sy = fy * fy * (3.0 - 2.0 * fy);
        let a = Self::hash_2d(ix, iy);
        let b = Self::hash_2d(ix.wrapping_add(1), iy);
        let c = Self::hash_2d(ix, iy.wrapping_add(1));
        let d = Self::hash_2d(ix.wrapping_add(1), iy.wrapping_add(1));
        a + (b - a) * sx + (c - a) * sy + (a - b - c + d) * sx * sy
    }

    fn hash_2d(x: i32, y: i32) -> f64 {
        let mut h = x
            .wrapping_mul(374_761_393)
            .wrapping_add(y.wrapping_mul(668_265_263)) as u32;
        h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
        (h ^ (h >> 16)) as f64 / u32::MAX as f64
    }

    pub fn fire(heat: f64) -> Rgb {
        let heat = heat.clamp(0.0, 1.0);
        if heat < 0.35 {
            rgb_lerp(RGB_BLACK, Rgb::new(200, 10, 0), heat / 0.35)
        } else if heat < 0.65 {
            rgb_lerp(
                Rgb::new(200, 10, 0),
                Rgb::new(255, 110, 0),
                (heat - 0.35) / 0.3,
            )
        } else if heat < 0.9 {
            rgb_lerp(
                Rgb::new(255, 110, 0),
                Rgb::new(255, 220, 40),
                (heat - 0.65) / 0.25,
            )
        } else {
            rgb_lerp(Rgb::new(255, 220, 40), RGB_WHITE, (heat - 0.9) / 0.1)
        }
    }

    #[inline]
    pub fn max(a: Rgb, b: Rgb) -> Rgb {
        rgb_max(a, b)
    }
}

/// Curve shaping & palette helpers matching RaptorSense's `Shaping`.
#[derive(Debug)]
pub struct Shaping;

impl Shaping {
    #[inline]
    pub fn smooth(edge0: f64, edge1: f64, x: f64) -> f64 {
        let denom = edge1 - edge0;
        let t = if denom.abs() < f64::EPSILON {
            if x < edge0 { 0.0 } else { 1.0 }
        } else {
            ((x - edge0) / denom).clamp(0.0, 1.0)
        };
        t * t * (3.0 - 2.0 * t)
    }

    #[inline]
    pub fn smooth01(t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    #[inline]
    pub fn glow(distance: f64, radius: f64) -> f64 {
        (-(distance * distance) / (radius * radius)).exp()
    }

    #[inline]
    pub fn fract(x: f64) -> f64 {
        x - x.floor()
    }

    #[inline]
    pub fn wave(phase: f64) -> f64 {
        0.5 + 0.5 * phase.sin()
    }

    #[inline]
    pub fn hash(n: i32) -> f64 {
        let mut h = (n as u32).wrapping_mul(2_654_435_761);
        h ^= h >> 15;
        h = h.wrapping_mul(2_246_822_519);
        h ^= h >> 13;
        h as f64 / u32::MAX as f64
    }

    #[inline]
    pub fn cloud(x: f64, y: f64) -> f64 {
        EffectMath::noise(x, y) * 0.65 + EffectMath::noise(x * 2.1 + 31.0, y * 2.1 + 17.0) * 0.35
    }

    pub fn to_segment(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
        let dx = bx - ax;
        let dy = by - ay;
        let length = dx * dx + dy * dy;
        let t = if length == 0.0 {
            0.0
        } else {
            (((px - ax) * dx + (py - ay) * dy) / length).clamp(0.0, 1.0)
        };
        let cx = ax + t * dx - px;
        let cy = ay + t * dy - py;
        (cx * cx + cy * cy).sqrt()
    }

    pub fn palette(t: f64, stops: &[Rgb]) -> Rgb {
        if stops.is_empty() {
            return RGB_BLACK;
        }
        if stops.len() == 1 {
            return stops[0];
        }
        let t = t.clamp(0.0, 1.0) * (stops.len() - 1) as f64;
        let i = (t as usize).min(stops.len() - 2);
        rgb_lerp(stops[i], stops[i + 1], t - i as f64)
    }

    pub fn cycle(t: f64, stops: &[Rgb]) -> Rgb {
        if stops.is_empty() {
            return RGB_BLACK;
        }
        let t = Self::fract(t) * stops.len() as f64;
        let i = (t as usize) % stops.len();
        rgb_lerp(stops[i], stops[(i + 1) % stops.len()], t - t.floor())
    }

    pub fn turn(color: Rgb, degrees: f64) -> Rgb {
        let (h, s, v) = rgb_to_hsv(color);
        rgb_from_hsv(h + degrees, s, v)
    }

    #[inline]
    pub fn add(a: Rgb, b: Rgb) -> Rgb {
        rgb_add(a, b)
    }
}

/// Direction bitmask flags matching `LightingModeInfo::directions_for_flags`.
pub const DIRECTION_LEFT_RIGHT: u32 = 0x02;
pub const DIRECTION_UP_DOWN: u32 = 0x04;
pub const DIRECTION_HORIZ_VERT: u32 = 0x08;
pub const DIRECTION_ALL_2D: u32 = DIRECTION_LEFT_RIGHT | DIRECTION_UP_DOWN | DIRECTION_HORIZ_VERT;

/// Default effect direction (`1` = Right), matching `MainViewModel.LightingDirection.cs`.
pub const DEFAULT_EFFECT_DIRECTION: u8 = 1;

/// Projects normalized `(u, v)` coordinates onto a directional sweep axis
/// (`0 = Left`, `1 = Right`, `2 = Up`, `3 = Down`, `4 = Horizontal`, `5 = Vertical`).
/// With default `1` (Right), returns `u` so existing effects render identically.
#[inline]
pub fn directional_coord(direction: u8, u: f64, v: f64) -> f64 {
    match direction {
        0 => 1.0 - u,
        2 => 1.0 - v,
        3 => v,
        4 => (2.0 * u - 1.0).abs(),
        5 => (2.0 * v - 1.0).abs(),
        _ => u,
    }
}

/// Settings shared by every effect, mutated live by the UI or engine.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectSettings {
    pub color: Rgb,
    pub color2: Rgb,
    pub color3: Rgb,
    pub color4: Rgb,
    pub speed: f64,
    pub auto_color: bool,
    pub zone_count: usize,
    /// Direction code matching `LightingModeInfo::directions_for_flags`:
    /// `0 = Left`, `1 = Right`, `2 = Up`, `3 = Down`, `4 = Horizontal`, `5 = Vertical`.
    pub direction: u8,
}

impl Default for EffectSettings {
    fn default() -> Self {
        Self {
            color: RGB_PREDATOR_TEAL,
            color2: Rgb::new(255, 0, 128),
            color3: Rgb::new(140, 0, 255),
            color4: Rgb::new(0, 255, 60),
            speed: 1.0,
            auto_color: false,
            zone_count: 4,
            direction: DEFAULT_EFFECT_DIRECTION,
        }
    }
}

/// Per-frame rendering inputs passed to `Effect::render`.
pub struct EffectContext<'a> {
    pub time: f64,
    pub real_time: f64,
    pub delta_time: f64,
    pub settings: &'a EffectSettings,
    pub audio: Option<&'a mut dyn AudioSpectrum>,
    pub presses: &'a [usize],
    pub screen: Option<&'a ScreenGrid>,
}

impl fmt::Debug for EffectContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EffectContext")
            .field("time", &self.time)
            .field("real_time", &self.real_time)
            .field("delta_time", &self.delta_time)
            .field("settings", &self.settings)
            .field("has_audio", &self.audio.is_some())
            .field("presses_len", &self.presses.len())
            .field("has_screen", &self.screen.is_some())
            .finish()
    }
}

impl EffectContext<'_> {
    pub fn primary(&self, u: f64) -> Rgb {
        if self.settings.auto_color {
            rgb_from_hsv(u * 300.0 + self.time * 60.0, 1.0, 1.0)
        } else {
            self.settings.color
        }
    }

    pub fn accent(&self, hue: f64) -> Rgb {
        if self.settings.auto_color {
            rgb_from_hsv(hue, 1.0, 1.0)
        } else {
            self.settings.color2
        }
    }

    pub fn secondary(&self, u: f64) -> Rgb {
        if self.settings.auto_color {
            rgb_from_hsv(u * 300.0 + self.time * 60.0 + 180.0, 1.0, 1.0)
        } else {
            self.settings.color2
        }
    }

    pub fn blend(&self, t: f64, u: f64) -> Rgb {
        if self.settings.auto_color {
            rgb_lerp(self.primary(u), self.secondary(u), t)
        } else {
            self.palette(t)
        }
    }

    pub fn palette(&self, t: f64) -> Rgb {
        let pos = t.clamp(0.0, 1.0) * 3.0;
        if pos < 1.0 {
            rgb_lerp(self.settings.color, self.settings.color2, pos)
        } else if pos < 2.0 {
            rgb_lerp(self.settings.color2, self.settings.color3, pos - 1.0)
        } else {
            rgb_lerp(self.settings.color3, self.settings.color4, pos - 2.0)
        }
    }
}

/// Canonical effect picker categories.
#[derive(Debug)]
pub struct EffectCategory;

impl EffectCategory {
    pub const BASIC: &'static str = "Basic";
    pub const ANIMATED: &'static str = "Animated";
    pub const NATURE: &'static str = "Nature";
    pub const MUSIC: &'static str = "Music";
    pub const SCREEN: &'static str = "Screen";
    pub const TYPING: &'static str = "Typing";
    pub const AMBIENT: &'static str = "Ambient";
    pub const PATTERNS: &'static str = "Patterns";
    pub const SPACE: &'static str = "Space";
    pub const RETRO: &'static str = "Retro";
    pub const SCI_FI: &'static str = "Sci-fi";
    pub const CELEBRATIONS: &'static str = "Celebrations";
    pub const HANDY: &'static str = "Handy";
    pub const KEYBOARD: &'static str = "Built into the keyboard";

    pub const ORDER: &'static [&'static str] = &[
        Self::BASIC,
        Self::ANIMATED,
        Self::AMBIENT,
        Self::PATTERNS,
        Self::NATURE,
        Self::SPACE,
        Self::RETRO,
        Self::SCI_FI,
        Self::CELEBRATIONS,
        Self::HANDY,
        Self::MUSIC,
        Self::SCREEN,
        Self::TYPING,
        Self::KEYBOARD,
    ];

    pub fn describe(category: &str) -> &'static str {
        match category {
            Self::BASIC => "Plain colours, your painting and your own animations.",
            Self::ANIMATED => "Classic moving effects.",
            Self::AMBIENT => "Slow and calm, for working or the evening.",
            Self::PATTERNS => "Shapes and colour fields in motion.",
            Self::NATURE => "Water, fire, weather and growing things.",
            Self::SPACE => "Stars, planets and things far away.",
            Self::RETRO => "Little games and pixel-era looks that play themselves.",
            Self::SCI_FI => "Screens, scanners and energy.",
            Self::CELEBRATIONS => "Festive lights for special days.",
            Self::HANDY => "Useful layouts: the time, gaming keys, a focus timer.",
            Self::MUSIC => "Follow what your computer is playing.",
            Self::SCREEN => "Mirror the colors of your primary display.",
            Self::TYPING => "React to the keys you press.",
            Self::KEYBOARD => "Run by the keyboard itself, even when PreySense is closed.",
            _ => "",
        }
    }
}

/// Built-in hardware effect IDs executed autonomously by the keyboard controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BuiltInEffect {
    Static = 1,
    Breathing = 2,
    Wave = 3,
    Snake = 5,
    Ripple = 6,
    Neon = 8,
    Raindrop = 10,
    Lightning = 18,
    Spot = 37,
    Star = 38,
    Fireball = 39,
    Snow = 40,
    Heartbeat = 41,
}

impl BuiltInEffect {
    pub const ALL: &'static [BuiltInEffect] = &[
        Self::Static,
        Self::Breathing,
        Self::Wave,
        Self::Snake,
        Self::Ripple,
        Self::Neon,
        Self::Raindrop,
        Self::Lightning,
        Self::Spot,
        Self::Star,
        Self::Fireball,
        Self::Snow,
        Self::Heartbeat,
    ];

    pub const fn from_byte(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Static),
            2 => Some(Self::Breathing),
            3 => Some(Self::Wave),
            5 => Some(Self::Snake),
            6 => Some(Self::Ripple),
            8 => Some(Self::Neon),
            10 => Some(Self::Raindrop),
            18 => Some(Self::Lightning),
            37 => Some(Self::Spot),
            38 => Some(Self::Star),
            39 => Some(Self::Fireball),
            40 => Some(Self::Snow),
            41 => Some(Self::Heartbeat),
            _ => None,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Static => "kb-static",
            Self::Breathing => "kb-breathing",
            Self::Wave => "kb-wave",
            Self::Snake => "kb-snake",
            Self::Ripple => "kb-ripple",
            Self::Neon => "kb-neon",
            Self::Raindrop => "kb-raindrop",
            Self::Lightning => "kb-lightning",
            Self::Spot => "kb-spot",
            Self::Star => "kb-star",
            Self::Fireball => "kb-fireball",
            Self::Snow => "kb-snow",
            Self::Heartbeat => "kb-heartbeat",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Static => "Static",
            Self::Breathing => "Breathing",
            Self::Wave => "Wave",
            Self::Snake => "Snake",
            Self::Ripple => "Ripple",
            Self::Neon => "Neon",
            Self::Raindrop => "Rain drop",
            Self::Lightning => "Lightning",
            Self::Spot => "Spot",
            Self::Star => "Star",
            Self::Fireball => "Fireball",
            Self::Snow => "Snow",
            Self::Heartbeat => "Heartbeat",
        }
    }

    pub const fn preview_id(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Breathing => "breathing",
            Self::Wave => "rainbow",
            Self::Snake => "snake",
            Self::Ripple => "ripples",
            Self::Neon => "neon",
            Self::Raindrop => "raindrop",
            Self::Lightning => "lightning",
            Self::Spot => "spotlight",
            Self::Star => "stars",
            Self::Fireball => "fireball",
            Self::Snow => "snow",
            Self::Heartbeat => "heartbeat",
        }
    }

    pub const fn uses_color(self) -> bool {
        !matches!(self, Self::Wave | Self::Neon)
    }
}

/// Trait implemented by every lighting effect rendered into a 128-cell `Frame`.
pub trait Effect: Send {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn category(&self) -> &str {
        EffectCategory::BASIC
    }
    fn uses_audio(&self) -> bool {
        false
    }
    fn uses_keys(&self) -> bool {
        false
    }
    fn uses_screen(&self) -> bool {
        self.category() == EffectCategory::SCREEN
    }
    fn works_as_overlay(&self) -> bool {
        false
    }
    /// Returns `false` for static/painted/paused-animation/hardware-builtin effects so the engine parks.
    fn is_continuous(&self) -> bool {
        true
    }
    /// Returns `Some((built_in, uses_color))` for hardware-driven keyboard effects.
    fn built_in_effect(&self) -> Option<(BuiltInEffect, bool)> {
        None
    }
    /// Bitmask of supported direction options matching `LightingModeInfo::directions_for_flags`.
    fn direction_flags(&self) -> u32 {
        0
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>);
}

#[inline]
pub(crate) fn light_max(frame: &mut Frame, cell: usize, color: Rgb, level: f64) {
    if level > 0.0 && cell < FRAME_CELL_COUNT {
        let scaled = rgb_scale(color, level.min(1.0));
        let cur = frame.get(cell);
        frame.set(cell, EffectMath::max(cur, scaled));
    }
}

#[inline]
pub(crate) fn clamped_dt(ctx: &EffectContext<'_>) -> f64 {
    (ctx.delta_time * ctx.settings.speed).clamp(0.0, 0.1)
}

/// Registry constructing fresh, isolated instances of every effect in PreySense.
#[derive(Debug)]
pub struct EffectRegistry;

impl EffectRegistry {
    /// All per-key effect IDs in canonical order (matches C# `Effects.All`).
    pub fn per_key_ids() -> &'static [&'static str] {
        &[
            // Basic
            "static",
            "custom",
            "animation",
            "gradient",
            "breathing",
            // Animated
            "rainbow",
            "wave",
            "neon",
            "snake",
            "radar",
            "spotlight",
            "heartbeat",
            "aurora",
            // Nature
            "ripples",
            "raindrop",
            "matrix",
            "snow",
            "stars",
            "lightning",
            "fire",
            "fireball",
            // Music
            "spectrum",
            "pulse",
            // Typing
            "reactive",
            "ripple",
            "typing-lightning",
            "typing-fireball",
            "typing-comet",
            "typing-burst",
            "typing-splash",
            "typing-cross",
            "typing-heatmap",
            "typing-confetti",
            "typing-sparkle",
            // Collection: Ambient (10)
            "amb-candle",
            "amb-tide",
            "amb-clouds",
            "amb-sunset",
            "amb-fireflies",
            "amb-breath-wave",
            "amb-deep-sea",
            "amb-zen",
            "amb-moonlight",
            "amb-lava",
            // Collection: Patterns (14)
            "pat-plasma",
            "pat-kaleido",
            "pat-spiral",
            "pat-tunnel",
            "pat-checker",
            "pat-stripes",
            "pat-moire",
            "pat-cells",
            "pat-chevrons",
            "pat-diamonds",
            "pat-interference",
            "pat-dissolve",
            "pat-turning-gradient",
            "pat-ribbons",
            // Collection: Nature (12)
            "nat-ocean",
            "nat-sunrise",
            "nat-forest",
            "nat-waterfall",
            "nat-lava-flow",
            "nat-rainstorm",
            "nat-leaves",
            "nat-bubbles",
            "nat-reef",
            "nat-volcano",
            "nat-frost",
            "nat-meadow",
            // Collection: Space (10)
            "spc-warp",
            "spc-galaxy",
            "spc-nebula",
            "spc-shooting-stars",
            "spc-orbits",
            "spc-black-hole",
            "spc-pulsar",
            "spc-eclipse",
            "spc-constellations",
            "spc-sun-surface",
            // Collection: Retro (8)
            "ret-life",
            "ret-blocks",
            "ret-bounce",
            "ret-rally",
            "ret-snake-hunt",
            "ret-sort",
            "ret-loading",
            "ret-8bit-rainbow",
            // Collection: Sci-fi (10)
            "sci-circuit",
            "sci-scan-beam",
            "sci-hologram",
            "sci-data-stream",
            "sci-hud",
            "sci-glitch",
            "sci-reactor",
            "sci-dna",
            "sci-terminal",
            "sci-charging",
            // Collection: Celebrations (6)
            "cel-fireworks",
            "cel-festive-lights",
            "cel-diyas",
            "cel-colour-festival",
            "cel-candy-cane",
            "cel-hearts",
            // Collection: Handy (6)
            "hnd-clock",
            "hnd-gaming",
            "hnd-typing-guide",
            "hnd-focus",
            "hnd-shortcuts",
            "hnd-night-light",
            // Collection: Music (12)
            "mus-vu",
            "mus-mirror",
            "mus-spectrogram",
            "mus-beat-rings",
            "mus-fire",
            "mus-bass-wave",
            "mus-treble-sparkle",
            "mus-disco",
            "mus-aurora",
            "mus-mood",
            "mus-row-eq",
            "mus-circle",
            // Collection: Typing (12)
            "typ-rainbow",
            "typ-trail",
            "typ-column",
            "typ-row-sweep",
            "typ-fireworks",
            "typ-frost",
            "typ-paint",
            "typ-bloom",
            "typ-arc",
            "typ-gravity",
            "typ-shadow",
            "typ-chain",
            // Extras
            "dazzling",
            "blue-matrix",
            "screen-mirror",
            "collision",
            "marquee",
            "hourglass",
            // Built-in keyboard effects
            "kb-static",
            "kb-breathing",
            "kb-wave",
            "kb-snake",
            "kb-ripple",
            "kb-neon",
            "kb-raindrop",
            "kb-lightning",
            "kb-spot",
            "kb-star",
            "kb-fireball",
            "kb-snow",
            "kb-heartbeat",
        ]
    }

    /// All Nitro/4-zone effect IDs (matches C# `Effects.Nitro`).
    pub fn nitro_ids() -> &'static [&'static str] {
        &[
            "static",
            "custom",
            "animation",
            "nitro-drift",
            "nitro-sweep",
            "nitro-scanner",
            "nitro-fill",
            "nitro-lava",
            "nitro-party",
            "nitro-siren",
            "nitro-breathe-wave",
            "nitro-chase",
            "nitro-pastel",
            "nitro-comet",
            "nitro-ocean",
            "nitro-embers",
            "nitro-day",
            "nitro-aurora",
            "nitro-forest",
            "nitro-stars",
            "nitro-candle",
            "nitro-music-zones",
            "nitro-beat",
            "nitro-music-meter",
            "nitro-music-flow",
            "nitro-screen-mirror",
            "nitro-thundercloud",
            "nitro-collision",
            "nitro-type-flash",
            "nitro-type-ripple",
            "nitro-type-heat",
            "nitro-type-speed",
            "nitro-type-rainbow",
        ]
    }

    /// All 3-zone effect IDs (matches Nitro IDs; collision adapts to any zone count).
    pub fn three_zone_ids() -> Vec<&'static str> {
        Self::nitro_ids().to_vec()
    }

    /// All 5 hardware preview effect IDs.
    pub fn hardware_preview_ids() -> &'static [&'static str] {
        &[
            "hw-preview-breathing",
            "hw-preview-ripple",
            "hw-preview-zoom",
            "hw-preview-snake",
            "hw-preview-disco",
        ]
    }

    /// Effect IDs appropriate for the given laptop layout.
    pub fn ids_for_layout(layout: LaptopLayout) -> Vec<&'static str> {
        Self::ids_for_zone_count(layout.zone_count())
    }

    pub fn ids_for_zone_count(zone_count: usize) -> Vec<&'static str> {
        match zone_count {
            1..=3 => Self::three_zone_ids(),
            4..=8 => Self::nitro_ids().to_vec(),
            _ => Self::per_key_ids().to_vec(),
        }
    }

    pub fn default_id_for_layout(layout: LaptopLayout) -> &'static str {
        if layout.has_zones() {
            "nitro-drift"
        } else {
            "static"
        }
    }

    /// Returns the supported direction bitmask (`0x02`/`0x04`/`0x08`) for a software effect ID.
    pub fn direction_flags(id: &str) -> u32 {
        match id.trim().to_ascii_lowercase().as_str() {
            "gradient" | "rainbow" | "wave" => DIRECTION_ALL_2D,
            "snake"
            | "radar"
            | "fireball"
            | "marquee"
            | "pat-stripes"
            | "pat-chevrons"
            | "pat-turning-gradient"
            | "sci-scan-beam"
            | "cel-candy-cane"
            | "nitro-drift"
            | "nitro-sweep"
            | "nitro-scanner"
            | "nitro-fill"
            | "nitro-breathe-wave"
            | "nitro-chase"
            | "nitro-comet"
            | "nitro-music-flow" => DIRECTION_LEFT_RIGHT,
            _ => 0,
        }
    }

    /// Creates a fresh effect instance by case-insensitive ID.
    pub fn create(id: &str) -> Option<Box<dyn Effect>> {
        let key = id.to_ascii_lowercase();
        if let Some(fx) = basic::create_basic(&key) {
            return Some(fx);
        }
        if let Some(fx) = animated::create_animated(&key) {
            return Some(fx);
        }
        if let Some(fx) = typing::create_typing(&key) {
            return Some(fx);
        }
        if let Some(fx) = zone::create_zone(&key) {
            return Some(fx);
        }
        if let Some(fx) = collections_a::create_collection_a(&key) {
            return Some(fx);
        }
        collections_b::create_collection_b(&key)
    }

    /// Creates all per-key effects as boxed trait objects.
    pub fn all_per_key() -> Vec<Box<dyn Effect>> {
        Self::per_key_ids()
            .iter()
            .filter_map(|id| Self::create(id))
            .collect()
    }

    /// Creates all Nitro/4-zone effects as boxed trait objects.
    pub fn all_nitro() -> Vec<Box<dyn Effect>> {
        Self::nitro_ids()
            .iter()
            .filter_map(|id| Self::create(id))
            .collect()
    }
}
