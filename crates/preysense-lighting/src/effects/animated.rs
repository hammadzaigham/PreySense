// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Core animated, nature, music, Screen Mirror, and spatial effects.

use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use crate::effects::{
    DIRECTION_ALL_2D, DIRECTION_LEFT_RIGHT, Effect, EffectCategory, EffectContext, EffectMath,
    Frame, RGB_BLACK, RGB_WHITE, Rgb, Rng, Shaping, clamped_dt, directional_coord, rgb_from_hsv,
    rgb_lerp, rgb_scale,
};
use crate::layouts::{FRAME_CELL_COUNT, KeyGeometry, KeyGrid, KeyMap, PhysicalLayout, ZoneLayout};
use crate::screen_mirror::ScreenGrid;

#[derive(Debug, Default)]
pub struct GradientEffect;
impl Effect for GradientEffect {
    fn id(&self) -> &str {
        "gradient"
    }
    fn name(&self) -> &str {
        "Gradient"
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_ALL_2D
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let dir = ctx.settings.direction;
        for &cell in KeyGeometry::cells() {
            let u = directional_coord(dir, KeyGeometry::u(cell), KeyGeometry::v(cell));
            frame.set(
                cell,
                if ctx.settings.auto_color {
                    rgb_from_hsv(u * 300.0, 1.0, 1.0)
                } else {
                    ctx.palette(u)
                },
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct BreathingEffect;
impl Effect for BreathingEffect {
    fn id(&self) -> &str {
        "breathing"
    }
    fn name(&self) -> &str {
        "Breathing"
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let level = 0.5 - 0.5 * (ctx.time * TAU / 3.0).cos();
        for &cell in KeyGeometry::cells() {
            frame.set(cell, rgb_scale(ctx.primary(KeyGeometry::u(cell)), level));
        }
    }
}

#[derive(Debug, Default)]
pub struct RainbowWaveEffect;
impl Effect for RainbowWaveEffect {
    fn id(&self) -> &str {
        "rainbow"
    }
    fn name(&self) -> &str {
        "Rainbow wave"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_ALL_2D
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let pw = PhysicalLayout::width();
        let ph = PhysicalLayout::height();
        let dir = ctx.settings.direction;
        for cell in 0..FRAME_CELL_COUNT {
            let (u, v) = PhysicalLayout::for_cell(cell)
                .map(|r| (r.center_x() / pw, r.center_y() / ph))
                .unwrap_or_else(|| {
                    (
                        (cell / KeyMap::ROWS) as f64 / KeyMap::COLUMNS as f64,
                        (cell % KeyMap::ROWS) as f64 / KeyMap::ROWS.saturating_sub(1).max(1) as f64,
                    )
                });
            let axis = directional_coord(dir, u, v);
            frame.set(cell, rgb_from_hsv(axis * 300.0 - ctx.time * 120.0, 1.0, 1.0));
        }
    }
}

#[derive(Debug, Default)]
pub struct ColorWaveEffect;
impl Effect for ColorWaveEffect {
    fn id(&self) -> &str {
        "wave"
    }
    fn name(&self) -> &str {
        "Colour wave"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_ALL_2D
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let dir = ctx.settings.direction;
        for &cell in KeyGeometry::cells() {
            let axis = directional_coord(dir, KeyGeometry::u(cell), KeyGeometry::v(cell));
            let t = 0.5 + 0.5 * ((axis * 2.0 - ctx.time * 0.6) * TAU).sin();
            frame.set(
                cell,
                if ctx.settings.auto_color {
                    rgb_from_hsv(axis * 360.0 - ctx.time * 90.0, 1.0, 1.0)
                } else {
                    ctx.palette(t)
                },
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct NeonEffect;
impl Effect for NeonEffect {
    fn id(&self) -> &str {
        "neon"
    }
    fn name(&self) -> &str {
        "Neon"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        frame.fill(rgb_from_hsv(ctx.time * 45.0, 1.0, 1.0));
    }
}

fn snake_path() -> &'static [usize] {
    static PATH: OnceLock<Vec<usize>> = OnceLock::new();
    PATH.get_or_init(|| {
        let mut rows: std::collections::BTreeMap<i32, Vec<usize>> =
            std::collections::BTreeMap::new();
        for &cell in KeyGeometry::cells() {
            let ry = KeyGeometry::y(cell).round() as i32;
            rows.entry(ry).or_default().push(cell);
        }
        let mut path = Vec::new();
        for (idx, (_ry, mut row)) in rows.into_iter().enumerate() {
            row.sort_by(|&a, &b| {
                if idx % 2 == 0 {
                    KeyGeometry::x(a).total_cmp(&KeyGeometry::x(b))
                } else {
                    KeyGeometry::x(b).total_cmp(&KeyGeometry::x(a))
                }
            });
            path.extend(row);
        }
        path
    })
}

#[derive(Debug, Default)]
pub struct SnakeEffect;
impl Effect for SnakeEffect {
    fn id(&self) -> &str {
        "snake"
    }
    fn name(&self) -> &str {
        "Snake"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let path = snake_path();
        if path.is_empty() {
            return;
        }
        let len = path.len() as f64;
        let reverse = ctx.settings.direction == 0;
        let head = (ctx.time * 14.0).rem_euclid(len);
        for (i, &cell) in path.iter().enumerate() {
            let idx = if reverse {
                path.len() - 1 - i
            } else {
                i
            };
            let behind = (head - idx as f64 + len).rem_euclid(len);
            if behind > 12.0 {
                continue;
            }
            let level = 1.0 - behind / 12.0;
            frame.set(
                cell,
                rgb_scale(ctx.primary(1.0 - behind / len), level * level),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct RadarEffect;
impl Effect for RadarEffect {
    fn id(&self) -> &str {
        "radar"
    }
    fn name(&self) -> &str {
        "Radar sweep"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let cx = KeyGeometry::width() / 2.0;
        let cy = KeyGeometry::height() / 2.0;
        let reverse = ctx.settings.direction == 0;
        let beam = (ctx.time * PI).rem_euclid(TAU);
        for &cell in KeyGeometry::cells() {
            let angle = (KeyGeometry::y(cell) - cy).atan2(KeyGeometry::x(cell) - cx);
            let behind = if reverse {
                (angle + beam).rem_euclid(TAU)
            } else {
                (beam - angle).rem_euclid(TAU)
            };
            let level = (-behind * 2.2).exp();
            frame.set(
                cell,
                EffectMath::max(
                    rgb_scale(ctx.primary(angle / TAU + 0.5), level),
                    rgb_scale(ctx.settings.color2, 0.04),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct SpotlightEffect;
impl Effect for SpotlightEffect {
    fn id(&self) -> &str {
        "spotlight"
    }
    fn name(&self) -> &str {
        "Spotlight"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let x = KeyGeometry::width() * (0.5 + 0.42 * (ctx.time * 0.9).sin());
        let y = KeyGeometry::height() * (0.5 + 0.38 * (ctx.time * 1.7 + 1.0).sin());
        for &cell in KeyGeometry::cells() {
            let d = KeyGeometry::distance(cell, x, y) / 3.2;
            let level = (1.0 - d * d).max(0.0);
            frame.set(
                cell,
                rgb_lerp(
                    rgb_scale(ctx.settings.color2, 0.06),
                    ctx.primary(KeyGeometry::u(cell)),
                    level,
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct HeartbeatEffect;
impl Effect for HeartbeatEffect {
    fn id(&self) -> &str {
        "heartbeat"
    }
    fn name(&self) -> &str {
        "Heartbeat"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let cx = KeyGeometry::width() / 2.0;
        let cy = KeyGeometry::height() / 2.0;
        for &cell in KeyGeometry::cells() {
            let t = (ctx.time - KeyGeometry::distance(cell, cx, cy) * 0.025).rem_euclid(1.3);
            let a = (t - 0.12) / 0.06;
            let b = (t - 0.38) / 0.07;
            let beat = (-(a * a)).exp() + 0.65 * (-(b * b)).exp();
            frame.set(
                cell,
                rgb_scale(
                    ctx.primary(KeyGeometry::u(cell)),
                    0.06 + 0.94 * beat.min(1.0),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct AuroraEffect;
impl Effect for AuroraEffect {
    fn id(&self) -> &str {
        "aurora"
    }
    fn name(&self) -> &str {
        "Aurora"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mix = EffectMath::noise(x * 0.22 + ctx.time * 0.35, y * 0.3 - ctx.time * 0.15);
            let glow = 0.25 + 0.75 * EffectMath::noise(x * 0.4 - ctx.time * 0.5, y * 0.5 + 17.0);
            let color = if ctx.settings.auto_color {
                rgb_from_hsv(120.0 + mix * 200.0, 1.0, 1.0)
            } else {
                ctx.palette(mix)
            };
            frame.set(cell, rgb_scale(color, glow));
        }
    }
}

#[derive(Debug)]
pub struct RipplesEffect {
    rng: Rng,
    ripples: Vec<(f64, f64, f64, f64)>,
    next_spawn: f64,
    last_time: f64,
}
impl Default for RipplesEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0xA1B2_C3D4),
            ripples: Vec::new(),
            next_spawn: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for RipplesEffect {
    fn id(&self) -> &str {
        "ripples"
    }
    fn name(&self) -> &str {
        "Ripples"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let now = ctx.time;
        if now < self.last_time {
            self.ripples.clear();
            self.next_spawn = now;
        }
        self.last_time = now;
        let keys = KeyGeometry::cells();
        if now >= self.next_spawn && !keys.is_empty() {
            let origin = keys[self.rng.next_usize(keys.len())];
            self.ripples.push((
                KeyGeometry::x(origin),
                KeyGeometry::y(origin),
                now,
                self.rng.next_f64() * 360.0,
            ));
            self.next_spawn = now + 0.55 * (0.6 + self.rng.next_f64() * 0.8);
        }
        self.ripples.retain(|r| now - r.2 <= 1.6);
        for &cell in keys {
            let mut color = RGB_BLACK;
            for &(rx, ry, start, hue) in &self.ripples {
                let age = now - start;
                let ring = 1.0 - (KeyGeometry::distance(cell, rx, ry) - age * 9.0).abs();
                if ring <= 0.0 {
                    continue;
                }
                let tint = if ctx.settings.auto_color {
                    rgb_from_hsv(hue, 1.0, 1.0)
                } else {
                    ctx.settings.color
                };
                color = EffectMath::max(color, rgb_scale(tint, ring * (1.0 - age / 1.6)));
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct RainEffect {
    matrix: bool,
    rng: Rng,
    drops: Vec<(f64, f64, f64, f64)>,
    spawn_debt: f64,
}
impl RainEffect {
    pub fn rain() -> Self {
        Self {
            matrix: false,
            rng: Rng::new(0x1122_3344),
            drops: Vec::new(),
            spawn_debt: 0.0,
        }
    }
    pub fn matrix() -> Self {
        Self {
            matrix: true,
            rng: Rng::new(0x5566_7788),
            drops: Vec::new(),
            spawn_debt: 0.0,
        }
    }
}
impl Effect for RainEffect {
    fn id(&self) -> &str {
        if self.matrix { "matrix" } else { "raindrop" }
    }
    fn name(&self) -> &str {
        if self.matrix {
            "Matrix rain"
        } else {
            "Rain drop"
        }
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (rate, trail, speed) = if self.matrix {
            (9.0, 3.5, 4.0)
        } else {
            (7.0, 1.6, 5.0)
        };
        let dt = clamped_dt(ctx);
        let keys = KeyGeometry::cells();
        self.spawn_debt += dt * rate;
        while self.spawn_debt >= 1.0 {
            self.spawn_debt -= 1.0;
            let x = if self.matrix && !keys.is_empty() {
                KeyGeometry::x(keys[self.rng.next_usize(keys.len())])
            } else {
                self.rng.next_f64() * KeyGeometry::width()
            };
            self.drops.push((
                x,
                -trail * self.rng.next_f64(),
                speed * (0.7 + self.rng.next_f64() * 0.6),
                self.rng.next_f64() * 360.0,
            ));
        }
        for d in &mut self.drops {
            d.1 += d.2 * dt;
        }
        let h = KeyGeometry::height();
        self.drops.retain(|d| d.1 - trail <= h);

        for &cell in keys {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = RGB_BLACK;
            for &(dx, dy, _, hue) in &self.drops {
                let across = 1.0 - (x - dx).abs() / 0.7;
                let behind = dy - y;
                if across <= 0.0 || behind < -0.5 || behind > trail {
                    continue;
                }
                let level = across
                    * if behind < 0.0 {
                        1.0 + behind * 2.0
                    } else {
                        1.0 - behind / trail
                    };
                let along = behind / trail;
                let body = if ctx.settings.auto_color {
                    rgb_from_hsv(hue, 1.0, 1.0)
                } else {
                    ctx.settings.color
                };
                let drop_c = if self.matrix && along < 0.15 {
                    rgb_lerp(RGB_WHITE, body, along / 0.15)
                } else {
                    body
                };
                color = EffectMath::max(color, rgb_scale(drop_c, level));
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct SnowEffect {
    rng: Rng,
    flakes: Vec<(f64, f64, f64, f64)>,
    spawn_debt: f64,
}
impl Default for SnowEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x9988_7766),
            flakes: Vec::new(),
            spawn_debt: 0.0,
        }
    }
}
impl Effect for SnowEffect {
    fn id(&self) -> &str {
        "snow"
    }
    fn name(&self) -> &str {
        "Snow"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let dt = clamped_dt(ctx);
        self.spawn_debt += dt * 5.0;
        while self.spawn_debt >= 1.0 {
            self.spawn_debt -= 1.0;
            self.flakes.push((
                self.rng.next_f64() * KeyGeometry::width(),
                -0.5,
                0.9 + self.rng.next_f64() * 0.8,
                self.rng.next_f64() * 6.0,
            ));
        }
        for f in &mut self.flakes {
            f.1 += f.2 * dt;
        }
        let h = KeyGeometry::height();
        self.flakes.retain(|f| f.1 <= h + 0.5);
        let flake = if ctx.settings.auto_color {
            rgb_from_hsv(ctx.time * 60.0 + 200.0, 1.0, 1.0)
        } else {
            rgb_lerp(RGB_WHITE, ctx.settings.color, 0.45)
        };
        let sky = if ctx.settings.auto_color {
            Rgb::new(0, 20, 45)
        } else {
            rgb_scale(ctx.settings.color2, 0.15)
        };
        for &cell in KeyGeometry::cells() {
            let mut color = sky;
            for &(fx, fy, _, phase) in &self.flakes {
                let x = fx + 0.4 * (ctx.time * 1.5 + phase).sin();
                let level = 1.0 - KeyGeometry::distance(cell, x, fy) / 0.75;
                if level > 0.0 {
                    color = EffectMath::max(color, rgb_scale(flake, level));
                }
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct StarsEffect {
    rng: Rng,
    stars: Vec<(usize, f64, f64)>,
    spawn_debt: f64,
}
impl Default for StarsEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x1357_2468),
            stars: Vec::new(),
            spawn_debt: 0.0,
        }
    }
}
impl Effect for StarsEffect {
    fn id(&self) -> &str {
        "stars"
    }
    fn name(&self) -> &str {
        "Twinkling stars"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let now = ctx.time;
        let keys = KeyGeometry::cells();
        self.spawn_debt += clamped_dt(ctx) * 18.0;
        while self.spawn_debt >= 1.0 && !keys.is_empty() {
            self.spawn_debt -= 1.0;
            self.stars.push((
                keys[self.rng.next_usize(keys.len())],
                now,
                self.rng.next_f64() * 360.0,
            ));
        }
        self.stars.retain(|s| now - s.1 <= 1.0 && now >= s.1);
        let night = rgb_scale(ctx.settings.color2, 0.05);
        for &cell in keys {
            frame.set(cell, night);
        }
        for &(cell, start, hue) in &self.stars {
            let age = now - start;
            let level = if age < 0.2 {
                age / 0.2
            } else {
                1.0 - (age - 0.2) / 0.8
            };
            let color = if ctx.settings.auto_color {
                rgb_from_hsv(hue, 1.0, 1.0)
            } else {
                ctx.settings.color
            };
            let cur = frame.get(cell);
            frame.set(cell, EffectMath::max(cur, rgb_scale(color, level * level)));
        }
    }
}

#[derive(Debug)]
pub struct LightningEffect {
    rng: Rng,
    bolt: [f64; FRAME_CELL_COUNT],
    next_strike: f64,
    last_strike: f64,
}
impl Default for LightningEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0xDEAD_C0DE),
            bolt: [0.0; FRAME_CELL_COUNT],
            next_strike: 0.0,
            last_strike: -10.0,
        }
    }
}
impl LightningEffect {
    fn strike(&mut self) {
        self.bolt.fill(0.0);
        let mut x = KeyGeometry::width() * (0.15 + self.rng.next_f64() * 0.7);
        let h = KeyGeometry::height();
        let mut y = 0.0;
        while y <= h {
            x += (self.rng.next_f64() - 0.5) * 0.9;
            for &cell in KeyGeometry::cells() {
                let level = 1.0 - KeyGeometry::distance(cell, x, y) / 0.8;
                if level > self.bolt[cell] {
                    self.bolt[cell] = level;
                }
            }
            y += 0.25;
        }
    }
}
impl Effect for LightningEffect {
    fn id(&self) -> &str {
        "lightning"
    }
    fn name(&self) -> &str {
        "Lightning"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let now = ctx.time;
        if now >= self.next_strike || now < self.last_strike {
            self.strike();
            self.last_strike = now;
            self.next_strike = now + 0.7 + self.rng.next_f64() * 2.0;
        }
        let age = now - self.last_strike;
        let flash = if age < 0.06 {
            1.0
        } else if age < 0.1 {
            0.2
        } else if age < 0.16 {
            0.9
        } else {
            (1.0 - (age - 0.16) / 0.45).max(0.0)
        };
        let bolt_color = if ctx.settings.auto_color {
            rgb_from_hsv(self.last_strike * 97.0, 1.0, 1.0)
        } else {
            ctx.settings.color
        };
        let sky = rgb_scale(ctx.settings.color2, 0.04);
        for &cell in KeyGeometry::cells() {
            let level = self.bolt[cell] * flash;
            let mut color = rgb_lerp(
                sky,
                rgb_lerp(bolt_color, RGB_WHITE, 0.5 * self.bolt[cell]),
                level,
            );
            if age < 0.06 {
                color = EffectMath::max(color, rgb_scale(bolt_color, 0.25));
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct FireEffect;
impl Effect for FireEffect {
    fn id(&self) -> &str {
        "fire"
    }
    fn name(&self) -> &str {
        "Fire"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let v = KeyGeometry::v(cell);
            let flicker = EffectMath::noise(
                KeyGeometry::x(cell) * 0.7,
                KeyGeometry::y(cell) * 0.9 + ctx.time * 3.2,
            );
            let heat = v.powf(1.6) * (0.55 + 0.9 * flicker);
            frame.set(
                cell,
                if ctx.settings.auto_color {
                    rgb_scale(
                        rgb_from_hsv(260.0 + heat * 100.0, 1.0, 1.0),
                        heat.clamp(0.0, 1.0),
                    )
                } else {
                    EffectMath::fire(heat)
                },
            );
        }
    }
}

#[derive(Debug)]
pub struct FireballEffect {
    heat: [f64; FRAME_CELL_COUNT],
}
impl Default for FireballEffect {
    fn default() -> Self {
        Self {
            heat: [0.0; FRAME_CELL_COUNT],
        }
    }
}
impl Effect for FireballEffect {
    fn id(&self) -> &str {
        "fireball"
    }
    fn name(&self) -> &str {
        "Fireball"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let span = KeyGeometry::width() + 6.0;
        let raw_x = (ctx.time * 9.0).rem_euclid(span) - 3.0;
        let x = if ctx.settings.direction == 0 {
            KeyGeometry::width() - raw_x
        } else {
            raw_x
        };
        let y = KeyGeometry::height() * (0.5 + 0.28 * (ctx.time * 2.3).sin());
        let cooling = clamped_dt(ctx) * 1.8;
        for &cell in KeyGeometry::cells() {
            let core = 1.0 - KeyGeometry::distance(cell, x, y) / 1.6;
            self.heat[cell] = (self.heat[cell] - cooling).max(if core > 0.0 {
                (core * 1.4).min(1.0)
            } else {
                0.0
            });
            let flicker = 0.85 + 0.3 * EffectMath::noise(cell as f64 * 0.37, ctx.time * 9.0);
            let h = self.heat[cell] * flicker;
            frame.set(
                cell,
                if ctx.settings.auto_color {
                    rgb_scale(
                        rgb_from_hsv(ctx.time * 40.0 + h * 60.0, 1.0, 1.0),
                        h.min(1.0),
                    )
                } else {
                    EffectMath::fire(h)
                },
            );
        }
    }
}

#[derive(Debug)]
pub struct SpectrumEffect {
    bands: [f32; KeyMap::COLUMNS],
}
impl Default for SpectrumEffect {
    fn default() -> Self {
        Self {
            bands: [0.0; KeyMap::COLUMNS],
        }
    }
}
impl Effect for SpectrumEffect {
    fn id(&self) -> &str {
        "spectrum"
    }
    fn name(&self) -> &str {
        "Music spectrum"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some(audio) = ctx.audio.as_deref_mut() else {
            return;
        };
        audio.copy_bands(&mut self.bands);
        for (col, &band) in self.bands.iter().enumerate().take(KeyMap::COLUMNS) {
            let height = band as f64 * KeyMap::ROWS as f64;
            for row in 0..KeyMap::ROWS {
                let cell = col * KeyMap::ROWS + row;
                if cell >= FRAME_CELL_COUNT {
                    break;
                }
                let lit = (height - row as f64).clamp(0.0, 1.0);
                if lit <= 0.0 {
                    continue;
                }
                let color = ctx.palette(row as f64 / (KeyMap::ROWS - 1) as f64);
                frame.set(cell, rgb_scale(color, lit));
            }
        }
    }
}

#[derive(Debug)]
pub struct BassPulseEffect {
    bands: [f32; 16],
}
impl Default for BassPulseEffect {
    fn default() -> Self {
        Self { bands: [0.0; 16] }
    }
}
impl Effect for BassPulseEffect {
    fn id(&self) -> &str {
        "pulse"
    }
    fn name(&self) -> &str {
        "Bass pulse"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let bass = if let Some(audio) = ctx.audio.as_deref_mut() {
            audio.copy_bands(&mut self.bands);
            audio.bass() as f64
        } else {
            0.0
        };
        let color = ctx.palette(bass);
        frame.fill(rgb_scale(color, 0.12 + 0.88 * bass));
    }
}

/// Offline demo pattern used when desktop capture is unavailable (gallery thumbnails).
pub fn screen_mirror_demo(u: f64, v: f64, time: f64) -> Rgb {
    rgb_from_hsv(
        212.0 + 155.0 * u + 38.0 * (time * 1.4 + v * 3.0 + u * 4.0).sin(),
        0.84,
        1.0 - v * 0.45,
    )
}

#[derive(Debug, Default)]
pub struct ScreenMirrorEffect;
impl Effect for ScreenMirrorEffect {
    fn id(&self) -> &str {
        "screen-mirror"
    }
    fn name(&self) -> &str {
        "Screen Mirror"
    }
    fn category(&self) -> &str {
        EffectCategory::SCREEN
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let pw = PhysicalLayout::width();
        let ph = PhysicalLayout::height();
        let sw = ScreenGrid::WIDTH as f64;
        let sh = ScreenGrid::HEIGHT as f64;
        for cell in 0..FRAME_CELL_COUNT {
            let Some(rect) = PhysicalLayout::for_cell(cell) else {
                continue;
            };
            let c = if let Some(screen) = ctx.screen {
                screen.average(
                    (rect.x * sw / pw) as usize,
                    (rect.y * sh / ph) as usize,
                    ((rect.x + rect.width) * sw / pw).ceil() as usize,
                    ((rect.y + rect.height) * sh / ph).ceil() as usize,
                )
            } else {
                screen_mirror_demo(rect.center_x() / pw, rect.center_y() / ph, ctx.real_time)
            };
            frame.set(cell, c);
        }
    }
}

#[derive(Debug, Default)]
pub struct ZoneScreenMirrorEffect;
impl Effect for ZoneScreenMirrorEffect {
    fn id(&self) -> &str {
        "nitro-screen-mirror"
    }
    fn name(&self) -> &str {
        "Screen Mirror"
    }
    fn category(&self) -> &str {
        EffectCategory::SCREEN
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let count = ctx
            .settings
            .zone_count
            .clamp(1, ZoneLayout::MAX_CACHED_ZONES);
        let mut zones = [RGB_BLACK; ZoneLayout::MAX_CACHED_ZONES];
        for (i, slot) in zones.iter_mut().take(count).enumerate() {
            *slot = if let Some(screen) = ctx.screen {
                screen.average(
                    i * ScreenGrid::WIDTH / count,
                    0,
                    (i + 1) * ScreenGrid::WIDTH / count,
                    ScreenGrid::HEIGHT,
                )
            } else {
                screen_mirror_demo((i as f64 + 0.5) / count as f64, 0.5, ctx.real_time)
            };
        }
        ZoneLayout::spread(&zones[..count], frame.cells_mut(), count);
    }
}

#[derive(Debug, Default)]
pub struct ThundercloudEffect;
impl Effect for ThundercloudEffect {
    fn id(&self) -> &str {
        "nitro-thundercloud"
    }
    fn name(&self) -> &str {
        "Thundercloud"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let count = ctx
            .settings
            .zone_count
            .clamp(1, ZoneLayout::MAX_CACHED_ZONES);
        let mut zones = [RGB_BLACK; ZoneLayout::MAX_CACHED_ZONES];
        let cycle = (ctx.time / 5.0).floor();
        let origin = (cycle * 0.618 + 0.15).rem_euclid(1.0);
        let age = ctx.time.rem_euclid(5.0) - 0.8 - EffectMath::noise(cycle, 3.0) * 1.6;
        for (z, slot) in zones.iter_mut().take(count).enumerate() {
            let u = (z as f64 + 0.5) / count as f64;
            let dist = (u - origin).abs();
            let t = age - 0.95 * dist;
            let light = Shaping::smooth01(t / 0.18)
                * (-(t - 0.18).max(0.0) * 2.6).exp()
                * (1.0 - 0.75 * dist);
            let cloud = rgb_lerp(
                Rgb::new(7, 9, 38),
                Rgb::new(74, 36, 130),
                EffectMath::noise(u * 3.0 - ctx.time * 0.4, 7.0),
            );
            *slot = rgb_lerp(cloud, Rgb::new(182, 212, 255), light);
        }
        ZoneLayout::spread(&zones[..count], frame.cells_mut(), count);
    }
}

fn collision_sample(u: f64, row_distance: f64, width: f64, ctx: &EffectContext<'_>) -> Rgb {
    let phase = ctx.time.rem_euclid(3.6);
    let distance = (2.0 * u - 1.0).abs();
    let front = (phase - 1.8).abs() / 1.8;
    let offset = (distance - front + 0.32 * row_distance) / width;
    let glow = (-(offset * offset)).exp();
    let p = (phase - 1.8) / 0.32;
    let impact = (-(p * p) - 4.0 * distance - row_distance).exp();
    let color = if u < 0.5 {
        ctx.primary(0.0)
    } else {
        ctx.secondary(0.0)
    };
    rgb_lerp(rgb_scale(color, 0.035 + 0.96 * glow), RGB_WHITE, impact)
}

#[derive(Debug, Default)]
pub struct ZoneCollisionEffect;
impl Effect for ZoneCollisionEffect {
    fn id(&self) -> &str {
        "nitro-collision"
    }
    fn name(&self) -> &str {
        "Collision"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let count = ctx
            .settings
            .zone_count
            .clamp(1, ZoneLayout::MAX_CACHED_ZONES);
        let mut zones = [RGB_BLACK; ZoneLayout::MAX_CACHED_ZONES];
        let denom = count.saturating_sub(1).max(1) as f64;
        for (z, slot) in zones.iter_mut().take(count).enumerate() {
            *slot = collision_sample(z as f64 / denom, 0.0, 0.38, ctx);
        }
        ZoneLayout::spread(&zones[..count], frame.cells_mut(), count);
    }
}

#[derive(Debug, Default)]
pub struct CollisionEffect;
impl Effect for CollisionEffect {
    fn id(&self) -> &str {
        "collision"
    }
    fn name(&self) -> &str {
        "Collision"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            frame.set(
                cell,
                collision_sample(
                    KeyGeometry::u(cell),
                    (KeyGeometry::v(cell) - 0.5).abs(),
                    0.15,
                    ctx,
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct MarqueeEffect;
impl Effect for MarqueeEffect {
    fn id(&self) -> &str {
        "marquee"
    }
    fn name(&self) -> &str {
        "Marquee"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let dir_sign = if ctx.settings.direction == 0 { -1.0 } else { 1.0 };
        for &cell in KeyGeometry::cells() {
            let u = KeyGeometry::u(cell);
            let v = KeyGeometry::v(cell);
            let along = if v < 0.15 {
                18.0 * u
            } else if v > 0.84 {
                23.0 + 18.0 * (1.0 - u)
            } else if u > 0.95 {
                18.0 + 5.0 * v
            } else if u < 0.065 {
                41.0 + 5.0 * (1.0 - v)
            } else {
                continue;
            };
            let pulse = (1.0 + (TAU * (along / 4.6 - dir_sign * ctx.time * 0.85)).cos()) / 2.0;
            frame.set(
                cell,
                rgb_scale(ctx.primary(along / 46.0), 0.06 + 0.94 * pulse * pulse),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct HourglassEffect;
impl Effect for HourglassEffect {
    fn id(&self) -> &str {
        "hourglass"
    }
    fn name(&self) -> &str {
        "Hourglass"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let progress = ctx.time.rem_euclid(8.0) / 8.0;
        let flip = ctx.time.rem_euclid(16.0) >= 8.0;
        let half_w = KeyGeometry::width() / 2.0;
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let mut row = KeyGrid::row(cell) as i32;
            if flip {
                row = 5 - row;
            }
            let radius = (x - half_w).abs();
            let wall = 1.25 + 2.8 * ((row as f64 - 2.5).abs() - 0.5);
            if (radius - wall).abs() < 0.56 {
                frame.set(cell, rgb_scale(ctx.secondary(0.5), 0.55));
                continue;
            }
            if radius > wall {
                continue;
            }
            let depth = if row < 3 {
                row as f64 + 0.5 - 3.0 * progress
            } else {
                row as f64 - 5.5 + 3.0 * progress
            };
            let stream = if radius < 0.8 && (0.02..0.98).contains(&progress) {
                0.6 + 0.4 * (ctx.time * 14.0 - row as f64 * 2.0).cos()
            } else {
                0.0
            };
            frame.set(
                cell,
                rgb_scale(ctx.primary(0.5), stream.max((depth + 0.5).clamp(0.0, 1.0))),
            );
        }
    }
}

pub(crate) fn create_animated(id: &str) -> Option<Box<dyn Effect>> {
    match id {
        "gradient" => Some(Box::new(GradientEffect)),
        "breathing" => Some(Box::new(BreathingEffect)),
        "rainbow" => Some(Box::new(RainbowWaveEffect)),
        "wave" => Some(Box::new(ColorWaveEffect)),
        "neon" => Some(Box::new(NeonEffect)),
        "snake" => Some(Box::new(SnakeEffect)),
        "radar" => Some(Box::new(RadarEffect)),
        "spotlight" => Some(Box::new(SpotlightEffect)),
        "heartbeat" => Some(Box::new(HeartbeatEffect)),
        "aurora" => Some(Box::new(AuroraEffect)),
        "ripples" => Some(Box::new(RipplesEffect::default())),
        "raindrop" => Some(Box::new(RainEffect::rain())),
        "matrix" => Some(Box::new(RainEffect::matrix())),
        "snow" => Some(Box::new(SnowEffect::default())),
        "stars" => Some(Box::new(StarsEffect::default())),
        "lightning" => Some(Box::new(LightningEffect::default())),
        "fire" => Some(Box::new(FireEffect)),
        "fireball" => Some(Box::new(FireballEffect::default())),
        "spectrum" => Some(Box::new(SpectrumEffect::default())),
        "pulse" => Some(Box::new(BassPulseEffect::default())),
        "screen-mirror" => Some(Box::new(ScreenMirrorEffect)),
        "nitro-screen-mirror" => Some(Box::new(ZoneScreenMirrorEffect)),
        "nitro-thundercloud" => Some(Box::new(ThundercloudEffect)),
        "nitro-collision" => Some(Box::new(ZoneCollisionEffect)),
        "collision" => Some(Box::new(CollisionEffect)),
        "marquee" => Some(Box::new(MarqueeEffect)),
        "hourglass" => Some(Box::new(HourglassEffect)),
        _ => None,
    }
}
