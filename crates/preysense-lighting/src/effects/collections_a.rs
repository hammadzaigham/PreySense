// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Collections A: Ambient (10), Patterns (14), Nature (12), Space (10), Retro (8) = 54 effects.

use std::collections::VecDeque;
use std::f64::consts::{PI, TAU};

use crate::effects::{
    Effect, EffectCategory, EffectContext, EffectMath, Frame, RGB_BLACK, RGB_WHITE, Rgb, Rng,
    Shaping, clamped_dt, rgb_from_hsv, rgb_lerp, rgb_scale,
};
use crate::layouts::{FRAME_CELL_COUNT, KeyGeometry, KeyGrid};

#[inline]
fn cx() -> f64 {
    KeyGeometry::width() / 2.0
}
#[inline]
fn cy() -> f64 {
    KeyGeometry::height() / 2.0
}
#[inline]
fn star_sky(cell: usize, time: f64, density: f64) -> Rgb {
    if Shaping::hash(cell as i32 + 4321) > density {
        return RGB_BLACK;
    }
    let twinkle = 0.25
        + 0.75 * Shaping::wave(time * (0.6 + Shaping::hash(cell as i32 + 7) * 1.4) + cell as f64);
    rgb_scale(Rgb::new(200, 210, 255), 0.18 * twinkle)
}

// ── Ambient (10) ──────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
pub struct CandlelightEffect;
impl Effect for CandlelightEffect {
    fn id(&self) -> &str {
        "amb-candle"
    }
    fn name(&self) -> &str {
        "Candlelight"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const STOPS: &[Rgb] = &[
            Rgb::new(150, 40, 0),
            Rgb::new(255, 120, 20),
            Rgb::new(255, 190, 90),
        ];
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let f = 0.55
                + 0.3 * EffectMath::noise(x * 0.45, ctx.time * 1.4)
                + 0.15 * EffectMath::noise(cell as f64 * 1.7, ctx.time * 3.5);
            frame.set(cell, rgb_scale(Shaping::palette(f, STOPS), 0.35 + 0.65 * f));
        }
    }
}

#[derive(Debug, Default)]
pub struct TideEffect;
impl Effect for TideEffect {
    fn id(&self) -> &str {
        "amb-tide"
    }
    fn name(&self) -> &str {
        "Tide"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let kh = KeyGeometry::height();
        let height = kh * (0.5 + 0.32 * (ctx.time * TAU / 9.0).sin());
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let surface = kh - height + 0.3 * (x * 0.8 + ctx.time * 1.6).sin();
            let under = Shaping::smooth(surface - 0.4, surface + 0.4, y);
            let depth = ((y - surface) / kh).clamp(0.0, 1.0);
            let water = rgb_scale(ctx.primary(u), 1.0 - 0.55 * depth);
            let foam = rgb_scale(
                rgb_lerp(water, RGB_WHITE, 0.5),
                Shaping::glow(y - surface, 0.35),
            );
            frame.set(
                cell,
                EffectMath::max(
                    rgb_lerp(rgb_scale(ctx.secondary(u), 0.08), water, under),
                    rgb_scale(foam, 0.6),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct DriftingCloudsEffect;
impl Effect for DriftingCloudsEffect {
    fn id(&self) -> &str {
        "amb-clouds"
    }
    fn name(&self) -> &str {
        "Drifting clouds"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let u = KeyGeometry::u(cell);
            let cloud = Shaping::smooth(
                0.45,
                0.78,
                Shaping::cloud(
                    KeyGeometry::x(cell) * 0.22 - ctx.time * 0.25,
                    KeyGeometry::y(cell) * 0.35 + 3.0,
                ),
            );
            let sky = rgb_scale(ctx.primary(u), 0.3);
            let white = rgb_lerp(RGB_WHITE, ctx.secondary(u), 0.15);
            frame.set(cell, rgb_lerp(sky, rgb_scale(white, 0.85), cloud));
        }
    }
}

#[derive(Debug, Default)]
pub struct SunsetEffect;
impl Effect for SunsetEffect {
    fn id(&self) -> &str {
        "amb-sunset"
    }
    fn name(&self) -> &str {
        "Sunset glow"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const SKY: &[Rgb] = &[
            Rgb::new(40, 0, 90),
            Rgb::new(170, 0, 120),
            Rgb::new(255, 40, 60),
            Rgb::new(255, 120, 0),
            Rgb::new(255, 200, 60),
        ];
        for &cell in KeyGeometry::cells() {
            let t = KeyGeometry::v(cell)
                + 0.12 * (KeyGeometry::x(cell) * 0.35 + ctx.time * 0.5).sin()
                + 0.06 * (ctx.time * 0.21).sin();
            frame.set(cell, Shaping::palette(t, SKY));
        }
    }
}

#[derive(Debug, Default)]
pub struct FirefliesEffect;
impl Effect for FirefliesEffect {
    fn id(&self) -> &str {
        "amb-fireflies"
    }
    fn name(&self) -> &str {
        "Fireflies"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let mut flies = [(0.0, 0.0, 0.0); 11];
        for (i, slot) in flies.iter_mut().enumerate() {
            let a = Shaping::hash((i * 3 + 1) as i32);
            let b = Shaping::hash((i * 3 + 2) as i32);
            let c = Shaping::hash((i * 3 + 3) as i32);
            *slot = (
                KeyGeometry::width()
                    * (0.5 + 0.47 * (ctx.time * (0.13 + 0.12 * a) + a * 20.0).sin()),
                KeyGeometry::height()
                    * (0.5 + 0.45 * (ctx.time * (0.17 + 0.15 * b) + b * 20.0).sin()),
                Shaping::wave(ctx.time * (1.2 + c) + c * 30.0).powi(3),
            );
        }
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let mut color = rgb_scale(ctx.secondary(u), 0.05);
            for &(fx, fy, fg) in &flies {
                let lvl =
                    fg * Shaping::glow(((x - fx) * (x - fx) + (y - fy) * (y - fy)).sqrt(), 0.9);
                if lvl >= 0.02 {
                    color = EffectMath::max(color, rgb_scale(ctx.primary(u), lvl));
                }
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct BreathingWaveEffect;
impl Effect for BreathingWaveEffect {
    fn id(&self) -> &str {
        "amb-breath-wave"
    }
    fn name(&self) -> &str {
        "Breathing wave"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let u = KeyGeometry::u(cell);
            let lvl = 0.5 - 0.5 * (TAU * (ctx.time / 4.5 - u * 0.7)).cos();
            frame.set(cell, rgb_scale(ctx.blend(u, u), 0.08 + 0.92 * lvl));
        }
    }
}

#[derive(Debug, Default)]
pub struct DeepSeaEffect;
impl Effect for DeepSeaEffect {
    fn id(&self) -> &str {
        "amb-deep-sea"
    }
    fn name(&self) -> &str {
        "Deep sea"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let v = KeyGeometry::v(cell);
            let water = rgb_lerp(Rgb::new(0, 90, 150), Rgb::new(0, 6, 35), v);
            let a = EffectMath::noise(x * 0.55 + ctx.time * 0.25, y * 0.55);
            let b = EffectMath::noise(x * 0.55 - ctx.time * 0.2 + 7.0, y * 0.55 + 4.0);
            let caustic = (1.0 - (a - b).abs() * 5.0).max(0.0).powi(3) * (1.0 - 0.6 * v);
            frame.set(
                cell,
                EffectMath::max(water, rgb_scale(Rgb::new(120, 220, 255), caustic * 0.8)),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct ZenGardenEffect;
impl Effect for ZenGardenEffect {
    fn id(&self) -> &str {
        "amb-zen"
    }
    fn name(&self) -> &str {
        "Zen garden"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const STONES: &[(f64, f64)] = &[(4.6, 2.4), (12.6, 3.6)];
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let mut near = f64::MAX;
            for &(sx, sy) in STONES {
                near = near.min(((x - sx) * (x - sx) + (y - sy) * (y - sy) * 1.6).sqrt());
            }
            if near < 0.7 {
                frame.set(cell, rgb_scale(ctx.primary(u), 0.8));
            } else {
                let rake = 0.5 + 0.5 * (TAU * (near / 1.5 - ctx.time * 0.12)).cos();
                frame.set(
                    cell,
                    rgb_scale(
                        rgb_lerp(Rgb::new(200, 160, 105), ctx.secondary(u), 0.55),
                        0.18 + 0.45 * rake,
                    ),
                );
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct MoonlightEffect;
impl Effect for MoonlightEffect {
    fn id(&self) -> &str {
        "amb-moonlight"
    }
    fn name(&self) -> &str {
        "Moonlight"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let t = ctx.time / 40.0 * TAU;
        let mx = KeyGeometry::width() * (0.5 - 0.55 * t.cos());
        let my = KeyGeometry::height() * (0.55 - 0.35 * t.sin());
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let night = rgb_lerp(Rgb::new(4, 8, 30), ctx.secondary(u), 0.08);
            let haze = 0.12 * EffectMath::noise(x * 0.3 + ctx.time * 0.05, y * 0.4);
            let glow = Shaping::glow(((x - mx) * (x - mx) + (y - my) * (y - my)).sqrt(), 3.2);
            let moon = rgb_lerp(Rgb::new(220, 230, 255), ctx.primary(u), 0.35);
            frame.set(cell, rgb_lerp(night, moon, (glow * 0.85 + haze).min(1.0)));
        }
    }
}

#[derive(Debug, Default)]
pub struct LavaBlobsEffect;
impl Effect for LavaBlobsEffect {
    fn id(&self) -> &str {
        "amb-lava"
    }
    fn name(&self) -> &str {
        "Lava lamp"
    }
    fn category(&self) -> &str {
        EffectCategory::AMBIENT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let mut blobs = [(0.0, 0.0, 0.0); 6];
        for (i, slot) in blobs.iter_mut().enumerate() {
            let a = Shaping::hash(i as i32 + 40);
            let b = Shaping::hash(i as i32 + 80);
            *slot = (
                KeyGeometry::width() * (0.08 + 0.84 * (i as f64 + 0.5) / 6.0)
                    + 1.2 * (ctx.time * 0.21 + a * 9.0).sin(),
                KeyGeometry::height()
                    * (0.5 + 0.62 * (ctx.time * (0.25 + 0.2 * b) + b * 12.0).sin()),
                1.3 + 0.7 * a,
            );
        }
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let mut field = 0.0;
            for &(bx, by, r) in &blobs {
                field += r * r / ((x - bx) * (x - bx) + (y - by) * (y - by) * 1.8 + 0.2);
            }
            let lava = rgb_lerp(
                ctx.primary(u),
                RGB_WHITE,
                Shaping::smooth(2.5, 5.0, field) * 0.35,
            );
            frame.set(
                cell,
                rgb_lerp(
                    rgb_scale(ctx.secondary(u), 0.12),
                    lava,
                    Shaping::smooth(0.8, 1.3, field),
                ),
            );
        }
    }
}

// ── Patterns (14) ─────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
pub struct PlasmaEffect;
impl Effect for PlasmaEffect {
    fn id(&self) -> &str {
        "pat-plasma"
    }
    fn name(&self) -> &str {
        "Plasma"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let t = ctx.time * 0.8;
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let dx = x - cx;
            let dy = y - cy;
            let v = (x * 0.55 + t).sin()
                + (y * 0.9 - t * 1.3).sin()
                + ((x + y) * 0.35 + t * 0.7).sin()
                + ((dx * dx + dy * dy * 2.0).sqrt() * 0.75 - t * 1.1).sin();
            frame.set(
                cell,
                if ctx.settings.auto_color {
                    rgb_from_hsv(v * 50.0 + ctx.time * 25.0, 1.0, 1.0)
                } else {
                    ctx.blend(Shaping::wave(v * PI / 2.0), KeyGeometry::u(cell))
                },
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct KaleidoscopeEffect;
impl Effect for KaleidoscopeEffect {
    fn id(&self) -> &str {
        "pat-kaleido"
    }
    fn name(&self) -> &str {
        "Kaleidoscope"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const SLICE: f64 = PI / 3.0;
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 1.6;
            let r = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx) + ctx.time * 0.25;
            let folded = (angle.rem_euclid(SLICE) - SLICE / 2.0).abs();
            let v = EffectMath::noise(folded * 4.0 + 3.0, r * 0.45 - ctx.time * 0.6);
            let lvl = 0.25 + 0.75 * Shaping::smooth(0.25, 0.75, v);
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(v * 260.0 + r * 12.0 + ctx.time * 30.0, 1.0, 1.0)
            } else {
                ctx.blend(v, folded)
            };
            frame.set(cell, rgb_scale(c, lvl));
        }
    }
}

#[derive(Debug, Default)]
pub struct SpiralEffect;
impl Effect for SpiralEffect {
    fn id(&self) -> &str {
        "pat-spiral"
    }
    fn name(&self) -> &str {
        "Spiral"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 1.5;
            let r = (dx * dx + dy * dy).sqrt();
            let s = dy.atan2(dx) / TAU * 3.0 + r * 0.28 - ctx.time * 0.5;
            let arm = Shaping::wave(TAU * s).powi(2);
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(s * 120.0, 1.0, 1.0)
            } else if Shaping::fract(s * 0.5) < 0.5 {
                ctx.settings.color
            } else {
                ctx.settings.color2
            };
            frame.set(cell, rgb_scale(c, 0.06 + 0.94 * arm));
        }
    }
}

#[derive(Debug, Default)]
pub struct TunnelEffect;
impl Effect for TunnelEffect {
    fn id(&self) -> &str {
        "pat-tunnel"
    }
    fn name(&self) -> &str {
        "Tunnel"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 2.2;
            let r = (dx * dx + dy * dy).sqrt();
            let depth = (r + 0.6).ln() * 3.0 - ctx.time * 1.4;
            let ring = depth.floor() as i32;
            let fr = Shaping::fract(depth);
            let edge = Shaping::smooth(0.0, 0.25, fr) * Shaping::smooth(1.0, 0.75, fr);
            let near = (r / 7.0).clamp(0.15, 1.0);
            let c = if ctx.settings.auto_color {
                rgb_from_hsv((ring * 40) as f64, 1.0, 1.0)
            } else if (ring & 1) == 0 {
                ctx.settings.color
            } else {
                ctx.settings.color2
            };
            frame.set(cell, rgb_scale(c, near * (0.35 + 0.65 * edge)));
        }
    }
}

#[derive(Debug, Default)]
pub struct CheckerboardEffect;
impl Effect for CheckerboardEffect {
    fn id(&self) -> &str {
        "pat-checker"
    }
    fn name(&self) -> &str {
        "Checkerboard"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let even = ((KeyGrid::column(cell) + KeyGrid::row(cell)) & 1) == 0;
            let swap = Shaping::smooth(
                -0.6,
                0.6,
                (TAU * (ctx.time / 4.0 - KeyGeometry::x(cell) / 25.0)).sin(),
            );
            frame.set(
                cell,
                ctx.blend(if even { swap } else { 1.0 - swap }, KeyGeometry::u(cell)),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct StripesEffect;
impl Effect for StripesEffect {
    fn id(&self) -> &str {
        "pat-stripes"
    }
    fn name(&self) -> &str {
        "Diagonal stripes"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn direction_flags(&self) -> u32 {
        crate::effects::DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let dir_sign = if ctx.settings.direction == 0 { -1.0 } else { 1.0 };
        for &cell in KeyGeometry::cells() {
            let s = (KeyGeometry::x(cell) + KeyGeometry::y(cell) * 0.9) * 0.3
                - dir_sign * ctx.time * 0.55;
            frame.set(
                cell,
                ctx.blend(
                    Shaping::smooth(0.35, 0.65, Shaping::wave(TAU * s)),
                    KeyGeometry::u(cell),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct MoireEffect;
impl Effect for MoireEffect {
    fn id(&self) -> &str {
        "pat-moire"
    }
    fn name(&self) -> &str {
        "Moiré"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (cx, cy) = (cx(), cy());
        let ax = cx + 5.0 * (ctx.time * 0.31).sin();
        let ay = cy + 2.0 * (ctx.time * 0.43).cos();
        let bx = cx - 5.0 * (ctx.time * 0.27 + 1.0).sin();
        let by = cy - 2.0 * (ctx.time * 0.37 + 2.0).cos();
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let d1 = ((x - ax) * (x - ax) + (y - ay) * (y - ay)).sqrt();
            let d2 = ((x - bx) * (x - bx) + (y - by) * (y - by)).sqrt();
            let v = (d1 * 2.1).cos() * (d2 * 2.1).cos();
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(d1 * 25.0 + ctx.time * 30.0, 1.0, 1.0)
            } else {
                ctx.blend(Shaping::wave(d2), KeyGeometry::u(cell))
            };
            frame.set(
                cell,
                rgb_scale(c, 0.1 + 0.9 * Shaping::smooth(-0.2, 0.8, v)),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct LivingCellsEffect;
impl Effect for LivingCellsEffect {
    fn id(&self) -> &str {
        "pat-cells"
    }
    fn name(&self) -> &str {
        "Living cells"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let mut seeds = [(0.0, 0.0); 9];
        for (i, slot) in seeds.iter_mut().enumerate() {
            let a = Shaping::hash(i as i32 + 7);
            let b = Shaping::hash(i as i32 + 99);
            *slot = (
                KeyGeometry::width()
                    * (0.5 + 0.48 * (ctx.time * (0.11 + 0.1 * a) + a * 40.0).sin()),
                KeyGeometry::height()
                    * (0.5 + 0.5 * (ctx.time * (0.13 + 0.1 * b) + b * 40.0).sin()),
            );
        }
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let (mut first, mut second, mut owner) = (f64::MAX, f64::MAX, 0i32);
            for (i, &(sx, sy)) in seeds.iter().enumerate() {
                let d = ((x - sx) * (x - sx) + (y - sy) * (y - sy) * 1.5).sqrt();
                if d < first {
                    second = first;
                    first = d;
                    owner = i as i32;
                } else if d < second {
                    second = d;
                }
            }
            let wall = Shaping::smooth(0.15, 0.7, second - first);
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(owner as f64 * 40.0 + ctx.time * 8.0, 1.0, 1.0)
            } else {
                ctx.blend(Shaping::hash(owner + 3), 0.5)
            };
            frame.set(cell, rgb_scale(c, 0.1 + 0.9 * wall));
        }
    }
}

#[derive(Debug, Default)]
pub struct ChevronsEffect;
impl Effect for ChevronsEffect {
    fn id(&self) -> &str {
        "pat-chevrons"
    }
    fn name(&self) -> &str {
        "Chevrons"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn direction_flags(&self) -> u32 {
        crate::effects::DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let cy = cy();
        let dir_sign = if ctx.settings.direction == 0 { -1.0 } else { 1.0 };
        for &cell in KeyGeometry::cells() {
            let s = (KeyGeometry::x(cell) - (KeyGeometry::y(cell) - cy).abs() * 1.1) * 0.28
                - dir_sign * ctx.time * 0.7;
            let band = Shaping::smooth(0.4, 0.6, Shaping::fract(s));
            frame.set(
                cell,
                rgb_scale(ctx.blend(band, KeyGeometry::u(cell)), 0.3 + 0.7 * band),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct DiamondsEffect;
impl Effect for DiamondsEffect {
    fn id(&self) -> &str {
        "pat-diamonds"
    }
    fn name(&self) -> &str {
        "Diamonds"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let s = ((KeyGeometry::x(cell) - cx).abs() + (KeyGeometry::y(cell) - cy).abs() * 1.7)
                * 0.32
                - ctx.time * 0.6;
            let ring = Shaping::wave(TAU * s).powf(1.5);
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(s.floor() * 50.0, 1.0, 1.0)
            } else if Shaping::fract(s * 0.5) < 0.5 {
                ctx.settings.color
            } else {
                ctx.settings.color2
            };
            frame.set(cell, rgb_scale(c, 0.08 + 0.92 * ring));
        }
    }
}

#[derive(Debug, Default)]
pub struct InterferenceEffect;
impl Effect for InterferenceEffect {
    fn id(&self) -> &str {
        "pat-interference"
    }
    fn name(&self) -> &str {
        "Interference"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let sx = 3.5 * (ctx.time * 0.2).sin();
        let kw = KeyGeometry::width();
        let cy = cy();
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let d1 = ((x - 3.0 - sx).powi(2) + (y - cy).powi(2)).sqrt();
            let d2 = ((x - kw + 3.0 - sx).powi(2) + (y - cy).powi(2)).sqrt();
            let sum = ((d1 * 1.5 - ctx.time * 2.5).sin() + (d2 * 1.5 - ctx.time * 2.5).sin()) / 2.0;
            frame.set(
                cell,
                EffectMath::max(
                    rgb_scale(ctx.secondary(u), 0.08),
                    rgb_scale(ctx.primary(u), sum * sum),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct DissolveEffect;
impl Effect for DissolveEffect {
    fn id(&self) -> &str {
        "pat-dissolve"
    }
    fn name(&self) -> &str {
        "Dissolve"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let cycle = (ctx.time / 10.0).rem_euclid(1.0);
        let progress = if cycle < 0.5 {
            cycle * 2.0
        } else {
            2.0 * (1.0 - cycle)
        };
        for &cell in KeyGeometry::cells() {
            let threshold = 0.04 + 0.92 * Shaping::hash(cell as i32 + 500);
            frame.set(
                cell,
                ctx.blend(
                    Shaping::smooth(threshold - 0.04, threshold + 0.04, progress),
                    KeyGeometry::u(cell),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct TurningGradientEffect;
impl Effect for TurningGradientEffect {
    fn id(&self) -> &str {
        "pat-turning-gradient"
    }
    fn name(&self) -> &str {
        "Turning gradient"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn direction_flags(&self) -> u32 {
        crate::effects::DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let dir_sign = if ctx.settings.direction == 0 { -1.0 } else { 1.0 };
        let cos = (dir_sign * ctx.time * 0.45).cos();
        let sin = (dir_sign * ctx.time * 0.45).sin();
        let (cx, cy, kw) = (cx(), cy(), KeyGeometry::width());
        for &cell in KeyGeometry::cells() {
            let along =
                ((KeyGeometry::x(cell) - cx) * cos + (KeyGeometry::y(cell) - cy) * 2.5 * sin) / kw
                    + 0.5;
            frame.set(
                cell,
                if ctx.settings.auto_color {
                    rgb_from_hsv(along * 300.0, 1.0, 1.0)
                } else {
                    ctx.palette(along)
                },
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct RibbonsEffect;
impl Effect for RibbonsEffect {
    fn id(&self) -> &str {
        "pat-ribbons"
    }
    fn name(&self) -> &str {
        "Ribbons"
    }
    fn category(&self) -> &str {
        EffectCategory::PATTERNS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let cy = cy();
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let mut color = RGB_BLACK;
            for i in 0..3 {
                let centre = cy
                    + 1.9
                        * (x * (0.3 + 0.07 * i as f64)
                            + ctx.time * (0.7 + 0.25 * i as f64)
                            + i as f64 * 2.1)
                            .sin();
                let lvl = Shaping::glow(y - centre, 0.6);
                let tint = if ctx.settings.auto_color {
                    rgb_from_hsv(i as f64 * 120.0 + ctx.time * 20.0, 1.0, 1.0)
                } else {
                    ctx.blend(i as f64 / 2.0, u)
                };
                color = EffectMath::max(color, rgb_scale(tint, lvl));
            }
            frame.set(cell, color);
        }
    }
}

// ── Nature (12) ───────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
pub struct OceanWavesEffect;
impl Effect for OceanWavesEffect {
    fn id(&self) -> &str {
        "nat-ocean"
    }
    fn name(&self) -> &str {
        "Ocean waves"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let swell =
                Shaping::wave(y * 1.05 - ctx.time * 1.3 + 0.5 * (x * 0.28 + ctx.time * 0.3).sin());
            let crest = swell.powi(8) * (0.6 + 0.4 * EffectMath::noise(x * 0.9, ctx.time));
            frame.set(
                cell,
                rgb_lerp(
                    rgb_lerp(Rgb::new(0, 30, 90), Rgb::new(0, 130, 190), swell),
                    Rgb::new(220, 245, 255),
                    crest,
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct SunriseEffect;
impl Effect for SunriseEffect {
    fn id(&self) -> &str {
        "nat-sunrise"
    }
    fn name(&self) -> &str {
        "Sunrise"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let t = Shaping::fract(ctx.time / 24.0);
        let height = (PI * t).sin();
        let sun_x = KeyGeometry::width() * (0.1 + 0.8 * t);
        let sun_y = KeyGeometry::height() + 1.2 - (KeyGeometry::height() + 0.6) * height;
        let base_sky = if height < 0.4 {
            rgb_lerp(Rgb::new(3, 4, 22), Rgb::new(255, 80, 40), height / 0.4)
        } else {
            rgb_lerp(
                Rgb::new(255, 80, 40),
                Rgb::new(70, 160, 255),
                (height - 0.4) / 0.6,
            )
        };
        for &cell in KeyGeometry::cells() {
            let sky = rgb_scale(
                rgb_lerp(
                    base_sky,
                    Rgb::new(255, 80, 40),
                    KeyGeometry::v(cell) * (1.0 - height) * 0.5,
                ),
                0.35 + 0.65 * height.max(0.15),
            );
            let sun = Shaping::glow(
                ((KeyGeometry::x(cell) - sun_x).powi(2) + (KeyGeometry::y(cell) - sun_y).powi(2))
                    .sqrt(),
                1.6,
            );
            frame.set(cell, rgb_lerp(sky, Rgb::new(255, 220, 120), sun));
        }
    }
}

#[derive(Debug, Default)]
pub struct ForestCanopyEffect;
impl Effect for ForestCanopyEffect {
    fn id(&self) -> &str {
        "nat-forest"
    }
    fn name(&self) -> &str {
        "Forest canopy"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let leaves = rgb_lerp(
                Rgb::new(0, 35, 5),
                Rgb::new(30, 140, 20),
                Shaping::cloud(x * 0.4, y * 0.45 + ctx.time * 0.08),
            );
            let light = Shaping::smooth(
                0.62,
                0.85,
                EffectMath::noise(x * 0.55 + ctx.time * 0.3, y * 0.6 - ctx.time * 0.1),
            );
            frame.set(cell, rgb_lerp(leaves, Rgb::new(210, 255, 120), light * 0.8));
        }
    }
}

#[derive(Debug, Default)]
pub struct WaterfallEffect;
impl Effect for WaterfallEffect {
    fn id(&self) -> &str {
        "nat-waterfall"
    }
    fn name(&self) -> &str {
        "Waterfall"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let lane = (x * 1.4).floor() as i32;
            let speed = 2.2 + 1.6 * Shaping::hash(lane);
            let streak = Shaping::wave(
                TAU * (y * 0.45 - ctx.time * speed * 0.5 + Shaping::hash(lane + 50) * 10.0),
            )
            .powi(3);
            let c = rgb_lerp(
                Rgb::new(0, 25, 60),
                Rgb::new(60, 170, 255),
                0.25 + 0.75 * streak,
            );
            let foam = Shaping::smooth(4.3, 5.3, y)
                * (0.5 + 0.5 * EffectMath::noise(x * 1.5, ctx.time * 4.0));
            frame.set(cell, rgb_lerp(c, Rgb::new(230, 250, 255), foam));
        }
    }
}

#[derive(Debug, Default)]
pub struct LavaFlowEffect;
impl Effect for LavaFlowEffect {
    fn id(&self) -> &str {
        "nat-lava-flow"
    }
    fn name(&self) -> &str {
        "Lava flow"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let n = Shaping::cloud(x * 0.32 - ctx.time * 0.18, y * 0.5 + ctx.time * 0.05);
            let crack = (1.0 - (n - 0.5).abs() * 7.0).max(0.0);
            frame.set(
                cell,
                EffectMath::fire(
                    (0.12 + 0.85 * crack + 0.1 * EffectMath::noise(x, ctx.time * 2.0)) * 0.92,
                ),
            );
        }
    }
}

#[derive(Debug)]
pub struct RainstormEffect {
    rng: Rng,
    drops: Vec<(f64, f64, f64)>,
    splashes: Vec<(f64, f64)>,
    spawn: f64,
    time: f64,
    last_time: f64,
}
impl Default for RainstormEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x1111_2222),
            drops: Vec::new(),
            splashes: Vec::new(),
            spawn: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for RainstormEffect {
    fn id(&self) -> &str {
        "nat-rainstorm"
    }
    fn name(&self) -> &str {
        "Rainstorm"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.drops.clear();
            self.splashes.clear();
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.time += dt;
        self.spawn += dt * 22.0;
        while self.spawn >= 1.0 {
            self.spawn -= 1.0;
            self.drops.push((
                self.rng.next_f64() * (KeyGeometry::width() + 3.0) - 1.0,
                -0.5,
                9.0 + self.rng.next_f64() * 4.0,
            ));
        }
        let kh = KeyGeometry::height();
        let time = self.time;
        let mut i = self.drops.len();
        while i > 0 {
            i -= 1;
            self.drops[i].0 += self.drops[i].2 * 0.3 * dt;
            self.drops[i].1 += self.drops[i].2 * dt;
            if self.drops[i].1 > kh - 0.3 {
                self.splashes.push((self.drops[i].0, time));
                self.drops.swap_remove(i);
            }
        }
        self.splashes.retain(|s| time - s.1 <= 0.5);
        if self.splashes.len() > 40 {
            self.splashes.drain(0..self.splashes.len() - 40);
        }
        let drop_c = Rgb::new(150, 190, 255);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = rgb_lerp(
                Rgb::new(5, 10, 25),
                Rgb::new(10, 25, 60),
                KeyGeometry::v(cell),
            );
            for &(dx, dy, _) in &self.drops {
                let lvl = 1.0 - Shaping::to_segment(x, y, dx, dy, dx - 0.25, dy - 0.85) / 0.45;
                if lvl > 0.0 {
                    color = EffectMath::max(color, rgb_scale(drop_c, lvl));
                }
            }
            if y > kh - 1.4 {
                for &(sx, start) in &self.splashes {
                    let age = time - start;
                    let ring = 1.0 - ((x - sx).abs() - age * 3.0).abs() / 0.6;
                    if ring > 0.0 {
                        color = EffectMath::max(
                            color,
                            rgb_scale(drop_c, ring * (1.0 - age / 0.5) * 0.8),
                        );
                    }
                }
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct FallingLeavesEffect {
    rng: Rng,
    leaves: Vec<(f64, f64, f64, f64, Rgb)>,
    spawn: f64,
    time: f64,
    last_time: f64,
}
impl Default for FallingLeavesEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x2222_3333),
            leaves: Vec::new(),
            spawn: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for FallingLeavesEffect {
    fn id(&self) -> &str {
        "nat-leaves"
    }
    fn name(&self) -> &str {
        "Falling leaves"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const COLOURS: &[Rgb] = &[
            Rgb::new(230, 60, 10),
            Rgb::new(255, 140, 0),
            Rgb::new(220, 180, 20),
            Rgb::new(160, 50, 10),
            Rgb::new(200, 30, 30),
        ];
        if ctx.time < self.last_time {
            self.leaves.clear();
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.time += dt;
        self.spawn += dt * 2.2;
        while self.spawn >= 1.0 {
            self.spawn -= 1.0;
            self.leaves.push((
                self.rng.next_f64() * KeyGeometry::width(),
                -0.6,
                0.7 + self.rng.next_f64() * 0.6,
                self.rng.next_f64() * 6.0,
                COLOURS[self.rng.next_usize(COLOURS.len())],
            ));
        }
        for l in &mut self.leaves {
            l.1 += l.2 * dt;
        }
        let kh = KeyGeometry::height();
        self.leaves.retain(|l| l.1 <= kh + 0.6);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = Rgb::new(18, 7, 0);
            for &(lx, ly, _, phase, lc) in &self.leaves {
                let sx = lx + 1.1 * (self.time * 1.3 + phase).sin();
                let lvl = 1.0 - ((x - sx).powi(2) + (y - ly).powi(2) * 1.5).sqrt() / 0.85;
                if lvl > 0.0 {
                    color = EffectMath::max(color, rgb_scale(lc, (lvl * 1.4).min(1.0)));
                }
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct BubblesEffect {
    rng: Rng,
    bubbles: Vec<(f64, f64, f64, f64, f64)>,
    spawn: f64,
    time: f64,
    last_time: f64,
}
impl Default for BubblesEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x3333_4444),
            bubbles: Vec::new(),
            spawn: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for BubblesEffect {
    fn id(&self) -> &str {
        "nat-bubbles"
    }
    fn name(&self) -> &str {
        "Bubbles"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.bubbles.clear();
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.time += dt;
        self.spawn += dt * 3.2;
        while self.spawn >= 1.0 {
            self.spawn -= 1.0;
            self.bubbles.push((
                self.rng.next_f64() * KeyGeometry::width(),
                KeyGeometry::height() + 0.6,
                1.0 + self.rng.next_f64() * 1.2,
                0.45 + self.rng.next_f64() * 0.5,
                self.rng.next_f64() * 6.0,
            ));
        }
        for b in &mut self.bubbles {
            b.1 -= b.2 * dt;
        }
        self.bubbles.retain(|b| b.1 >= -0.8);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let mut color = rgb_scale(ctx.secondary(u), 0.1);
            for &(bx, by, _, size, phase) in &self.bubbles {
                let sx = bx + 0.35 * (self.time * 3.0 + phase).sin();
                let d = ((x - sx).powi(2) + (y - by).powi(2)).sqrt();
                let rim = Shaping::glow(d - size, 0.35);
                if rim > 0.05 {
                    color = EffectMath::max(
                        color,
                        rgb_scale(rgb_lerp(ctx.primary(u), RGB_WHITE, 0.3), rim),
                    );
                }
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct CoralReefEffect;
impl Effect for CoralReefEffect {
    fn id(&self) -> &str {
        "nat-reef"
    }
    fn name(&self) -> &str {
        "Coral reef"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const CORAL: &[Rgb] = &[
            Rgb::new(255, 60, 120),
            Rgb::new(255, 120, 40),
            Rgb::new(170, 60, 255),
            Rgb::new(255, 200, 60),
        ];
        let span = KeyGeometry::width() + 4.0;
        let kw = KeyGeometry::width();
        let mut fish = [(0.0, 0.0); 3];
        for (i, slot) in fish.iter_mut().enumerate() {
            let x = (ctx.time * (1.6 + 0.7 * i as f64) + i as f64 * 7.0).rem_euclid(span) - 2.0;
            *slot = (
                if i % 2 == 0 { x } else { kw - x },
                0.8 + i as f64 * 1.1 + 0.3 * (ctx.time * 2.0 + i as f64).sin(),
            );
        }
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let sway = 0.5 * (ctx.time * 0.9 + x * 0.6).sin();
            let lane = (x * 0.9).floor() as i32;
            let coral_top = 3.4 + 0.9 * Shaping::hash(lane) + sway * 0.4;
            let mut color = if y > coral_top {
                let ci = (Shaping::hash(lane + 20) * CORAL.len() as f64) as usize % CORAL.len();
                rgb_scale(CORAL[ci], 0.55 + 0.45 * Shaping::wave(ctx.time + x))
            } else {
                rgb_scale(
                    rgb_lerp(
                        Rgb::new(0, 120, 170),
                        Rgb::new(0, 70, 120),
                        KeyGeometry::v(cell),
                    ),
                    0.5 + 0.2 * EffectMath::noise(x * 0.5 + ctx.time * 0.3, y),
                )
            };
            for (i, &(fx, fy)) in fish.iter().enumerate() {
                let lvl = Shaping::glow(((x - fx).powi(2) + (y - fy).powi(2) * 2.0).sqrt(), 0.7);
                if lvl > 0.05 {
                    let fc = if i == 1 {
                        Rgb::new(255, 230, 40)
                    } else {
                        Rgb::new(255, 150, 0)
                    };
                    color = EffectMath::max(color, rgb_scale(fc, lvl));
                }
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct VolcanoEffect {
    rng: Rng,
    sparks: Vec<(f64, f64, f64, f64, f64)>,
    spawn: f64,
    time: f64,
    last_time: f64,
}
impl Default for VolcanoEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x4444_5555),
            sparks: Vec::new(),
            spawn: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for VolcanoEffect {
    fn id(&self) -> &str {
        "nat-volcano"
    }
    fn name(&self) -> &str {
        "Volcano"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.sparks.clear();
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.time += dt;
        let vcx = KeyGeometry::width() * 0.42;
        let kh = KeyGeometry::height();
        self.spawn += dt * 14.0;
        while self.spawn >= 1.0 {
            self.spawn -= 1.0;
            self.sparks.push((
                vcx + (self.rng.next_f64() - 0.5) * 1.2,
                kh - 1.2,
                (self.rng.next_f64() - 0.5) * 6.0,
                -(5.0 + self.rng.next_f64() * 4.0),
                1.0,
            ));
        }
        for s in &mut self.sparks {
            s.0 += s.2 * dt;
            s.1 += s.3 * dt;
            s.3 += 9.0 * dt;
            s.4 -= dt * 0.6;
        }
        self.sparks.retain(|s| s.4 > 0.0 && s.1 <= kh + 0.5);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let cone = (y - (kh - 1.4)) - (x - vcx).abs() * 0.55;
            let heat = if cone > 0.0 {
                (0.4 + cone * 0.5).min(1.0) * (0.75 + 0.25 * EffectMath::noise(x, self.time * 3.0))
            } else {
                0.0
            };
            let glow = 0.08 * Shaping::glow(((x - vcx).powi(2) + (y - kh).powi(2)).sqrt(), 6.0);
            let mut color = EffectMath::fire((heat * 0.9).max(glow));
            for &(sx, sy, _, _, life) in &self.sparks {
                let lvl = 1.0 - ((x - sx).powi(2) + (y - sy).powi(2)).sqrt() / 0.6;
                if lvl > 0.0 {
                    color = EffectMath::max(
                        color,
                        rgb_scale(EffectMath::fire(0.5 + 0.45 * life), lvl * life),
                    );
                }
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct FrostEffect;
impl Effect for FrostEffect {
    fn id(&self) -> &str {
        "nat-frost"
    }
    fn name(&self) -> &str {
        "Frost"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let kw = KeyGeometry::width();
        let kh = KeyGeometry::height();
        let reach = 3.2 * (0.5 - 0.5 * (TAU * ctx.time / 16.0).cos());
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let edge = (x.min(kw - x) / 2.2).min(y.min(kh - y));
            let crystal = EffectMath::noise(x * 1.3, y * 1.3) * 0.8;
            let frozen = Shaping::smooth(reach + 0.4, reach - 0.4, edge + crystal);
            let sparkle = frozen * 0.25 * EffectMath::noise(x * 2.5 + 9.0, ctx.time * 0.8).powi(4);
            frame.set(
                cell,
                rgb_lerp(
                    Rgb::new(0, 25, 60),
                    Rgb::new(200, 235, 255),
                    frozen * 0.85 + sparkle,
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct MeadowEffect;
impl Effect for MeadowEffect {
    fn id(&self) -> &str {
        "nat-meadow"
    }
    fn name(&self) -> &str {
        "Meadow"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const FLOWERS: &[Rgb] = &[
            Rgb::new(255, 60, 160),
            Rgb::new(255, 220, 40),
            Rgb::new(190, 90, 255),
            RGB_WHITE,
        ];
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let ground = 1.7 + 0.35 * (x * 0.4).sin();
            let c = if y < ground {
                rgb_scale(
                    rgb_lerp(Rgb::new(40, 120, 230), Rgb::new(150, 200, 255), y / ground),
                    0.7,
                )
            } else {
                let gust = Shaping::wave(x * 0.55 - ctx.time * 1.6 + y * 0.4);
                if Shaping::hash(cell as i32 + 900) > 0.82 {
                    let fi = (Shaping::hash(cell as i32 + 77) * FLOWERS.len() as f64) as usize
                        % FLOWERS.len();
                    rgb_scale(FLOWERS[fi], 0.6 + 0.4 * gust)
                } else {
                    rgb_lerp(
                        Rgb::new(10, 70, 5),
                        Rgb::new(80, 200, 30),
                        gust * (y - ground + 0.5) / 3.0,
                    )
                }
            };
            frame.set(cell, c);
        }
    }
}

// ── Space (10) ────────────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct WarpSpeedEffect {
    rng: Rng,
    stars: Vec<(f64, f64, f64)>,
    spawn: f64,
    last_time: f64,
}
impl Default for WarpSpeedEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x5555_6666),
            stars: Vec::new(),
            spawn: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for WarpSpeedEffect {
    fn id(&self) -> &str {
        "spc-warp"
    }
    fn name(&self) -> &str {
        "Warp speed"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.stars.clear();
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.spawn += dt * 30.0;
        while self.spawn >= 1.0 {
            self.spawn -= 1.0;
            self.stars.push((
                self.rng.next_f64() * TAU,
                0.3 + self.rng.next_f64(),
                self.rng.next_f64() * 360.0,
            ));
        }
        for s in &mut self.stars {
            s.1 += dt * (1.0 + s.1 * 1.6);
        }
        self.stars.retain(|s| s.1 <= 13.0);
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = RGB_BLACK;
            for &(angle, r, hue) in &self.stars {
                let c = angle.cos();
                let si = angle.sin() * 0.45;
                let tail = (r * 0.25).max(0.2);
                let d = Shaping::to_segment(
                    x,
                    y,
                    cx + c * r,
                    cy + si * r,
                    cx + c * (r - tail),
                    cy + si * (r - tail),
                );
                let lvl = (1.0 - d / 0.5) * (r / 4.0).min(1.0);
                if lvl <= 0.0 {
                    continue;
                }
                let tint = if ctx.settings.auto_color {
                    rgb_from_hsv(hue, 1.0, 1.0)
                } else {
                    rgb_lerp(RGB_WHITE, ctx.settings.color, 0.35)
                };
                color = EffectMath::max(color, rgb_scale(tint, lvl));
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct GalaxyEffect;
impl Effect for GalaxyEffect {
    fn id(&self) -> &str {
        "spc-galaxy"
    }
    fn name(&self) -> &str {
        "Galaxy"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 2.4;
            let r = (dx * dx + dy * dy).sqrt() + 0.01;
            let angle = dy.atan2(dx);
            let arms = Shaping::wave(2.0 * (angle - r.ln() * 2.2 + ctx.time * 0.35)).powi(3)
                * (-r / 6.0).exp();
            let u = KeyGeometry::u(cell);
            let mut c = rgb_scale(
                rgb_lerp(ctx.primary(u), ctx.secondary(u), Shaping::wave(r * 0.6)),
                (arms * 1.6).min(1.0),
            );
            c = EffectMath::max(
                c,
                rgb_scale(
                    rgb_lerp(Rgb::new(255, 230, 170), ctx.primary(0.5), 0.35),
                    Shaping::glow(r, 1.4),
                ),
            );
            frame.set(cell, EffectMath::max(c, star_sky(cell, ctx.time, 0.25)));
        }
    }
}

#[derive(Debug, Default)]
pub struct NebulaEffect;
impl Effect for NebulaEffect {
    fn id(&self) -> &str {
        "spc-nebula"
    }
    fn name(&self) -> &str {
        "Nebula"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let a = Shaping::cloud(x * 0.2 + ctx.time * 0.06, y * 0.3);
            let b = Shaping::cloud(x * 0.25 - ctx.time * 0.05 + 20.0, y * 0.35 + 9.0);
            let mut gas = Shaping::add(
                rgb_scale(ctx.primary(u), Shaping::smooth(0.45, 0.8, a) * 0.8),
                rgb_scale(ctx.secondary(u), Shaping::smooth(0.5, 0.85, b) * 0.7),
            );
            gas = Shaping::add(
                gas,
                rgb_scale(rgb_lerp(ctx.primary(u), ctx.secondary(u), 0.5), 0.2),
            );
            frame.set(cell, EffectMath::max(gas, star_sky(cell, ctx.time, 0.3)));
        }
    }
}

#[derive(Debug)]
pub struct ShootingStarsEffect {
    rng: Rng,
    meteors: Vec<(f64, f64, f64)>,
    next: f64,
    time: f64,
    last_time: f64,
}
impl Default for ShootingStarsEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x6666_7777),
            meteors: Vec::new(),
            next: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for ShootingStarsEffect {
    fn id(&self) -> &str {
        "spc-shooting-stars"
    }
    fn name(&self) -> &str {
        "Shooting stars"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.meteors.clear();
            self.next = 0.0;
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.time += dt;
        if self.time >= self.next {
            self.meteors.push((
                self.rng.next_f64() * KeyGeometry::width() * 0.7 - 2.0,
                -0.5 + self.rng.next_f64() * 1.5,
                0.0,
            ));
            self.next = self.time + 0.6 + self.rng.next_f64() * 1.4;
        }
        for m in &mut self.meteors {
            m.2 += dt;
        }
        self.meteors.retain(|m| m.2 <= 1.3);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = star_sky(cell, self.time, 0.35);
            for &(mx, my, age) in &self.meteors {
                let hx = mx + age * 13.0;
                let hy = my + age * 4.5;
                let d = Shaping::to_segment(x, y, hx, hy, hx - 3.6, hy - 1.25);
                let along = (((x - hx).powi(2) + (y - hy).powi(2)).sqrt() / 3.8).clamp(0.0, 1.0);
                let lvl = (1.0 - d / 0.55) * (1.0 - along) * (1.0 - age / 1.3);
                if lvl <= 0.0 {
                    continue;
                }
                let tint = if ctx.settings.auto_color {
                    rgb_from_hsv(mx * 30.0, 1.0, 1.0)
                } else {
                    rgb_lerp(RGB_WHITE, ctx.settings.color, along)
                };
                color = EffectMath::max(color, rgb_scale(tint, lvl));
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct OrbitsEffect;
impl Effect for OrbitsEffect {
    fn id(&self) -> &str {
        "spc-orbits"
    }
    fn name(&self) -> &str {
        "Orbits"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const PLANETS: &[(f64, f64, Rgb)] = &[
            (2.6, 0.9, Rgb::new(255, 140, 60)),
            (4.6, 0.55, Rgb::new(60, 160, 255)),
            (7.2, 0.32, Rgb::new(200, 90, 255)),
        ];
        let (cx, cy) = (cx(), cy());
        let mut at = [(0.0, 0.0); 3];
        for (i, &(radius, speed, _)) in PLANETS.iter().enumerate() {
            let a = ctx.time * speed + i as f64 * 2.0;
            at[i] = (cx + a.cos() * radius, cy + a.sin() * radius * 0.36);
        }
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let dx = x - cx;
            let dy = (y - cy) / 0.36;
            let r = (dx * dx + dy * dy).sqrt();
            let mut color = rgb_scale(
                Rgb::new(255, 200, 60),
                Shaping::glow((dx * dx + dy * dy * 0.13).sqrt(), 1.2),
            );
            for (i, &(radius, _, tint)) in PLANETS.iter().enumerate() {
                color = EffectMath::max(
                    color,
                    rgb_scale(tint, 0.07 * Shaping::glow(r - radius, 0.45)),
                );
                let d = ((x - at[i].0).powi(2) + (y - at[i].1).powi(2)).sqrt();
                color = EffectMath::max(color, rgb_scale(tint, Shaping::glow(d, 0.75)));
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct BlackHoleEffect;
impl Effect for BlackHoleEffect {
    fn id(&self) -> &str {
        "spc-black-hole"
    }
    fn name(&self) -> &str {
        "Black hole"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 1.9;
            let r = (dx * dx + dy * dy).sqrt();
            if r < 1.1 {
                frame.set(cell, RGB_BLACK);
                continue;
            }
            let swirl = Shaping::wave(dy.atan2(dx) * 3.0 - ctx.time * 2.6 + r * 1.6);
            let disc = Shaping::glow(r - 2.6, 1.3) * (0.45 + 0.55 * swirl);
            let edge = Shaping::glow(r - 1.3, 0.25);
            let hot = EffectMath::fire(0.55 + 0.45 * Shaping::glow(r - 1.6, 0.9));
            let c = EffectMath::max(
                rgb_scale(hot, disc.min(1.0)),
                rgb_scale(Rgb::new(255, 240, 220), edge * 0.9),
            );
            frame.set(cell, EffectMath::max(c, star_sky(cell, ctx.time, 0.2)));
        }
    }
}

#[derive(Debug, Default)]
pub struct PulsarEffect;
impl Effect for PulsarEffect {
    fn id(&self) -> &str {
        "spc-pulsar"
    }
    fn name(&self) -> &str {
        "Pulsar"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (cx, cy) = (cx(), cy());
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 2.0;
            let r = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx);
            let beam = (angle - ctx.time * 1.4).cos().abs().powi(14) * (0.3 + r / 6.0).min(1.0);
            let tint = ctx.primary(angle / TAU + 0.5);
            let mut c = rgb_scale(rgb_lerp(tint, RGB_WHITE, 0.3), beam);
            c = EffectMath::max(
                c,
                rgb_scale(
                    RGB_WHITE,
                    Shaping::glow(r, 0.9) * (0.75 + 0.25 * Shaping::wave(ctx.time * 2.0)),
                ),
            );
            frame.set(cell, EffectMath::max(c, star_sky(cell, ctx.time, 0.2)));
        }
    }
}

#[derive(Debug, Default)]
pub struct EclipseEffect;
impl Effect for EclipseEffect {
    fn id(&self) -> &str {
        "spc-eclipse"
    }
    fn name(&self) -> &str {
        "Eclipse"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const SUN_R: f64 = 2.1;
        let (cx, cy) = (cx(), cy());
        let moon_x = cx + (Shaping::fract(ctx.time / 18.0) * 2.0 - 1.0) * 8.0;
        let cover = Shaping::smooth(SUN_R * 1.8, 0.0, (moon_x - cx).abs());
        let gold = Rgb::new(255, 190, 60);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let sun = ((x - cx).powi(2) + (y - cy).powi(2) * 1.8).sqrt();
            let moon = ((x - moon_x).powi(2) + (y - cy).powi(2) * 1.8).sqrt();
            let mut c = rgb_scale(
                gold,
                Shaping::smooth(SUN_R + 0.5, SUN_R - 0.5, sun) * (1.0 - 0.6 * cover),
            );
            c = EffectMath::max(
                c,
                rgb_scale(
                    rgb_lerp(gold, RGB_WHITE, 0.6),
                    Shaping::glow(sun - SUN_R, 0.9) * cover,
                ),
            );
            if moon < SUN_R * 0.95 {
                c = rgb_lerp(
                    c,
                    RGB_BLACK,
                    Shaping::smooth(SUN_R * 0.95, SUN_R * 0.7, moon),
                );
            }
            frame.set(
                cell,
                EffectMath::max(c, rgb_scale(star_sky(cell, ctx.time, 0.15), cover)),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct ConstellationsEffect;
impl Effect for ConstellationsEffect {
    fn id(&self) -> &str {
        "spc-constellations"
    }
    fn name(&self) -> &str {
        "Constellations"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const SHAPES: &[&[(f64, f64)]] = &[
            &[(1.5, 1.2), (2.8, 2.1), (4.2, 1.6), (5.4, 2.6), (4.6, 4.0)],
            &[(7.6, 3.9), (8.3, 2.2), (9.6, 1.3), (10.9, 2.3), (11.5, 4.1)],
            &[
                (13.0, 1.0),
                (14.6, 1.8),
                (15.4, 3.3),
                (16.8, 2.4),
                (17.6, 4.2),
            ],
        ];
        let mut shown = [0.0; 3];
        for (i, slot) in shown.iter_mut().enumerate() {
            *slot = Shaping::smooth(0.15, 0.6, Shaping::wave(ctx.time * 0.5 - i as f64 * 2.1));
        }
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = star_sky(cell, ctx.time, 0.3);
            for (i, &stars) in SHAPES.iter().enumerate() {
                if shown[i] <= 0.01 {
                    continue;
                }
                let mut line = 0.0_f64;
                let mut star = 0.0_f64;
                for j in 0..stars.len() {
                    star = star.max(Shaping::glow(
                        ((x - stars[j].0).powi(2) + (y - stars[j].1).powi(2)).sqrt(),
                        0.5,
                    ));
                    if j > 0 {
                        line = line.max(Shaping::glow(
                            Shaping::to_segment(
                                x,
                                y,
                                stars[j - 1].0,
                                stars[j - 1].1,
                                stars[j].0,
                                stars[j].1,
                            ),
                            0.32,
                        ));
                    }
                }
                let tint = if ctx.settings.auto_color {
                    rgb_from_hsv(i as f64 * 120.0 + ctx.time * 10.0, 1.0, 1.0)
                } else {
                    ctx.settings.color
                };
                color = EffectMath::max(
                    color,
                    rgb_scale(
                        EffectMath::max(rgb_scale(tint, line * 0.45), rgb_scale(RGB_WHITE, star)),
                        shown[i],
                    ),
                );
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct SolarSurfaceEffect;
impl Effect for SolarSurfaceEffect {
    fn id(&self) -> &str {
        "spc-sun-surface"
    }
    fn name(&self) -> &str {
        "Solar surface"
    }
    fn category(&self) -> &str {
        EffectCategory::SPACE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let granules = EffectMath::noise(x * 1.1 + ctx.time * 0.4, y * 1.1 - ctx.time * 0.3);
            let flare = Shaping::smooth(
                0.6,
                0.9,
                EffectMath::noise(x * 0.25 - ctx.time * 0.15, y * 0.3 + 5.0),
            );
            frame.set(cell, EffectMath::fire(0.5 + 0.3 * granules + 0.2 * flare));
        }
    }
}

// ── Retro (8) ─────────────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct GameOfLifeEffect {
    rng: Rng,
    alive: [[bool; KeyGrid::ROWS]; KeyGrid::COLUMNS],
    next: [[bool; KeyGrid::ROWS]; KeyGrid::COLUMNS],
    shown: [[f64; KeyGrid::ROWS]; KeyGrid::COLUMNS],
    history: VecDeque<i32>,
    clock: f64,
    generation: usize,
    started: bool,
    last_time: f64,
}
impl Default for GameOfLifeEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x7777_8888),
            alive: [[false; KeyGrid::ROWS]; KeyGrid::COLUMNS],
            next: [[false; KeyGrid::ROWS]; KeyGrid::COLUMNS],
            shown: [[0.0; KeyGrid::ROWS]; KeyGrid::COLUMNS],
            history: VecDeque::new(),
            clock: 0.0,
            generation: 0,
            started: false,
            last_time: 0.0,
        }
    }
}
impl GameOfLifeEffect {
    fn seed(&mut self) {
        for c in 0..KeyGrid::COLUMNS {
            for r in 0..KeyGrid::ROWS {
                self.alive[c][r] = self.rng.next_f64() < 0.38;
            }
        }
        self.generation = 0;
        self.history.clear();
    }
    fn advance(&mut self) {
        let mut pop = 0usize;
        let mut sig = 17i32;
        for c in 0..KeyGrid::COLUMNS {
            for r in 0..KeyGrid::ROWS {
                let mut n = 0;
                for dc in -1i32..=1 {
                    for dr in -1i32..=1 {
                        if dc == 0 && dr == 0 {
                            continue;
                        }
                        let nc = (c as i32 + dc).rem_euclid(KeyGrid::COLUMNS as i32) as usize;
                        let nr = (r as i32 + dr).rem_euclid(KeyGrid::ROWS as i32) as usize;
                        if self.alive[nc][nr] {
                            n += 1;
                        }
                    }
                }
                let live = if self.alive[c][r] {
                    n == 2 || n == 3
                } else {
                    n == 3
                };
                self.next[c][r] = live;
                if live {
                    pop += 1;
                    sig = sig.wrapping_mul(31).wrapping_add((c * 7 + r) as i32);
                }
            }
        }
        std::mem::swap(&mut self.alive, &mut self.next);
        self.generation += 1;
        let repeating = self.history.contains(&sig);
        self.history.push_back(sig);
        if self.history.len() > 6 {
            self.history.pop_front();
        }
        if pop < 4 || repeating || self.generation > 90 {
            self.seed();
        }
    }
}
impl Effect for GameOfLifeEffect {
    fn id(&self) -> &str {
        "ret-life"
    }
    fn name(&self) -> &str {
        "Game of Life"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.clock = 0.0;
            self.started = false;
        }
        self.last_time = ctx.time;
        if !self.started {
            self.seed();
            self.started = true;
        }
        let dt = clamped_dt(ctx);
        self.clock += dt;
        while self.clock >= 0.32 {
            self.clock -= 0.32;
            self.advance();
        }
        let fade = dt / 0.2;
        for c in 0..KeyGrid::COLUMNS {
            for r in 0..KeyGrid::ROWS {
                self.shown[c][r] = if self.alive[c][r] {
                    (self.shown[c][r] + fade).min(1.0)
                } else {
                    (self.shown[c][r] - fade * 0.6).max(0.0)
                };
            }
        }
        for &cell in KeyGeometry::cells() {
            let lvl = self.shown[KeyGrid::column(cell)][KeyGrid::row(cell)];
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(
                    KeyGrid::column(cell) as f64 * 18.0 + ctx.time * 20.0,
                    1.0,
                    1.0,
                )
            } else {
                ctx.settings.color
            };
            frame.set(
                cell,
                EffectMath::max(rgb_scale(ctx.secondary(0.5), 0.05), rgb_scale(c, lvl)),
            );
        }
    }
}

#[derive(Debug)]
pub struct FallingBlocksEffect {
    rng: Rng,
    board: [[f64; KeyGrid::ROWS]; KeyGrid::COLUMNS],
    clearing: [f64; KeyGrid::ROWS],
    col: Option<usize>,
    row: f64,
    tone: f64,
    wipe: f64,
    last_time: f64,
}
impl Default for FallingBlocksEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x8888_9999),
            board: [[0.0; KeyGrid::ROWS]; KeyGrid::COLUMNS],
            clearing: [0.0; KeyGrid::ROWS],
            col: None,
            row: 0.0,
            tone: 0.0,
            wipe: 0.0,
            last_time: 0.0,
        }
    }
}
impl FallingBlocksEffect {
    fn reset(&mut self) {
        self.board = [[0.0; KeyGrid::ROWS]; KeyGrid::COLUMNS];
        self.clearing = [0.0; KeyGrid::ROWS];
        self.col = None;
        self.wipe = 0.0;
    }
    fn height(&self, c: usize) -> usize {
        let mut h = 0;
        while h < KeyGrid::ROWS && self.board[c][KeyGrid::ROWS - 1 - h] > 0.0 {
            h += 1;
        }
        h
    }
    fn spawn(&mut self) {
        let mut lowest = KeyGrid::ROWS;
        let mut choices = [0; KeyGrid::COLUMNS];
        let mut count = 0;
        for c in 0..KeyGrid::COLUMNS {
            let height = self.height(c);
            if height < lowest {
                lowest = height;
                count = 0;
            }
            if height == lowest {
                choices[count] = c;
                count += 1;
            }
        }
        self.col = Some(choices[self.rng.next_usize(count)]);
        self.row = -1.0;
        self.tone = self.rng.next_f64();
    }
}
impl Effect for FallingBlocksEffect {
    fn id(&self) -> &str {
        "ret-blocks"
    }
    fn name(&self) -> &str {
        "Falling blocks"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.reset();
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        if self.wipe > 0.0 {
            self.wipe -= dt;
            if self.wipe <= 0.0 {
                self.reset();
            }
        } else {
            for r in 0..KeyGrid::ROWS {
                if self.clearing[r] <= 0.0 {
                    continue;
                }
                self.clearing[r] -= dt;
                if self.clearing[r] > 0.0 {
                    continue;
                }
                for rr in (1..=r).rev() {
                    for col in &mut self.board {
                        col[rr] = col[rr - 1];
                    }
                }
                for col in &mut self.board {
                    col[0] = 0.0;
                }
            }
            if self.col.is_none() {
                self.spawn();
            }
            let mut rem = dt * 14.0;
            while rem > 0.0 {
                let Some(col) = self.col else {
                    break;
                };
                let step = rem.min(0.5);
                rem -= step;
                self.row += step;
                let below = (self.row.floor() + 1.0) as usize;
                if self.board[col].get(below).is_none_or(|&v| v > 0.0) {
                    self.col = None;
                    let Some(landed) = below.checked_sub(1) else {
                        // The spawn row is occupied. Never overwrite the settled block.
                        self.wipe = 1.0;
                        break;
                    };
                    self.board[col][landed] = 1.0 + self.tone;
                    if landed == 0 {
                        self.wipe = 1.0;
                    }
                    if (0..KeyGrid::COLUMNS).all(|c| self.board[c][landed] > 0.0) {
                        self.clearing[landed] = 0.45;
                    }
                }
            }
        }
        let wipe_lvl = if self.wipe > 0.0 { self.wipe } else { 1.0 };
        for &cell in KeyGeometry::cells() {
            let c = KeyGrid::column(cell);
            let r = KeyGrid::row(cell);
            let v = self.board[c][r];
            let mut color = rgb_scale(ctx.secondary(0.5), 0.04);
            if v > 0.0 {
                let mut block = if ctx.settings.auto_color {
                    rgb_from_hsv((v - 1.0) * 360.0, 1.0, 1.0)
                } else {
                    ctx.blend(v - 1.0, c as f64 / KeyGrid::COLUMNS as f64)
                };
                if self.clearing[r] > 0.0 {
                    let f = self.clearing[r] / 0.45;
                    block = rgb_scale(rgb_lerp(RGB_WHITE, block, f), f);
                }
                color = rgb_scale(block, wipe_lvl);
            }
            if self.col == Some(c) && r as i32 == self.row.floor() as i32 {
                color = if ctx.settings.auto_color {
                    rgb_from_hsv(self.tone * 360.0, 1.0, 1.0)
                } else {
                    rgb_lerp(ctx.blend(self.tone, 0.5), RGB_WHITE, 0.3)
                };
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct BouncingBallEffect {
    trail: [f64; FRAME_CELL_COUNT],
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    hue: f64,
    second: bool,
    last_time: f64,
}
impl Default for BouncingBallEffect {
    fn default() -> Self {
        Self {
            trail: [0.0; FRAME_CELL_COUNT],
            x: 3.0,
            y: 1.5,
            vx: 5.5,
            vy: 3.4,
            hue: 0.0,
            second: false,
            last_time: 0.0,
        }
    }
}
impl Effect for BouncingBallEffect {
    fn id(&self) -> &str {
        "ret-bounce"
    }
    fn name(&self) -> &str {
        "Bouncing ball"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.trail.fill(0.0);
            self.x = 3.0;
            self.y = 1.5;
            self.vx = 5.5;
            self.vy = 3.4;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        let kw = KeyGeometry::width();
        let kh = KeyGeometry::height();
        self.x += self.vx * dt;
        self.y += self.vy * dt;
        if self.x < 0.4 || self.x > kw - 0.4 {
            self.vx = -self.vx;
            self.x = self.x.clamp(0.4, kw - 0.4);
            self.hue += 57.0;
            self.second = !self.second;
        }
        if self.y < 0.3 || self.y > kh - 0.3 {
            self.vy = -self.vy;
            self.y = self.y.clamp(0.3, kh - 0.3);
            self.hue += 57.0;
            self.second = !self.second;
        }
        let ball = if ctx.settings.auto_color {
            rgb_from_hsv(self.hue, 1.0, 1.0)
        } else if self.second {
            ctx.settings.color2
        } else {
            ctx.settings.color
        };
        for &cell in KeyGeometry::cells() {
            let near = Shaping::glow(KeyGeometry::distance(cell, self.x, self.y), 0.75);
            self.trail[cell] = (self.trail[cell] - dt * 1.8).max(near);
            frame.set(cell, rgb_scale(ball, self.trail[cell] * self.trail[cell]));
        }
    }
}

#[derive(Debug)]
pub struct PaddleRallyEffect {
    rng: Rng,
    bx: f64,
    by: f64,
    vx: f64,
    vy: f64,
    ly: f64,
    ry: f64,
    last_time: f64,
}
impl Default for PaddleRallyEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x9999_AAAA),
            bx: 0.0,
            by: 0.0,
            vx: 0.0,
            vy: 0.0,
            ly: 0.0,
            ry: 0.0,
            last_time: 0.0,
        }
    }
}
impl PaddleRallyEffect {
    fn serve(&mut self, dir: f64) {
        self.bx = cx();
        self.by = cy();
        self.vx = 7.5 * dir;
        self.vy = (self.rng.next_f64() - 0.5) * 6.0;
        self.ly = cy();
        self.ry = cy();
    }
}
impl Effect for PaddleRallyEffect {
    fn id(&self) -> &str {
        "ret-rally"
    }
    fn name(&self) -> &str {
        "Paddle rally"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time || self.vx == 0.0 {
            self.serve(1.0);
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        let kw = KeyGeometry::width();
        let kh = KeyGeometry::height();
        let left = 0.45;
        let right = kw - 0.45;
        self.bx += self.vx * dt;
        self.by += self.vy * dt;
        if self.by < 0.3 || self.by > kh - 0.3 {
            self.vy = -self.vy;
            self.by = self.by.clamp(0.3, kh - 0.3);
        }
        self.ly += (self.by - self.ly).clamp(-4.2 * dt, 4.2 * dt);
        self.ry += (self.by - self.ry).clamp(-4.2 * dt, 4.2 * dt);
        if self.vx < 0.0 && self.bx <= left + 0.6 {
            if (self.by - self.ly).abs() < 1.3 {
                self.vx = -self.vx;
                self.vy += (self.by - self.ly) * 3.0;
            } else if self.bx < -1.0 {
                self.serve(1.0);
            }
        }
        if self.vx > 0.0 && self.bx >= right - 0.6 {
            if (self.by - self.ry).abs() < 1.3 {
                self.vx = -self.vx;
                self.vy += (self.by - self.ry) * 3.0;
            } else if self.bx > kw + 1.0 {
                self.serve(-1.0);
            }
        }
        self.vy = self.vy.clamp(-6.0, 6.0);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = RGB_BLACK;
            if (x - kw / 2.0).abs() < 0.5 && KeyGrid::row(cell).is_multiple_of(2) {
                color = rgb_scale(ctx.secondary(0.5), 0.25);
            }
            if x < left + 0.7 && (y - self.ly).abs() < 1.2 {
                color = ctx.secondary(0.0);
            }
            if x > right - 0.7 && (y - self.ry).abs() < 1.2 {
                color = ctx.secondary(1.0);
            }
            let ball = Shaping::glow(KeyGeometry::distance(cell, self.bx, self.by), 0.6);
            frame.set(
                cell,
                EffectMath::max(
                    color,
                    rgb_scale(rgb_lerp(ctx.primary(0.5), RGB_WHITE, 0.3), ball),
                ),
            );
        }
    }
}

#[derive(Debug)]
pub struct SnakeHuntEffect {
    rng: Rng,
    body: VecDeque<(i32, i32)>,
    shade: [[f64; KeyGrid::ROWS]; KeyGrid::COLUMNS],
    food: (i32, i32),
    clock: f64,
    ate: f64,
    last_time: f64,
}
impl Default for SnakeHuntEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0xAAAA_BBBB),
            body: VecDeque::new(),
            shade: [[0.0; KeyGrid::ROWS]; KeyGrid::COLUMNS],
            food: (0, 0),
            clock: 0.0,
            ate: 1.0,
            last_time: 0.0,
        }
    }
}
impl SnakeHuntEffect {
    fn start(&mut self) {
        self.body.clear();
        self.body.push_front((
            self.rng.next_usize(KeyGrid::COLUMNS) as i32,
            self.rng.next_usize(KeyGrid::ROWS) as i32,
        ));
        self.place_food();
    }
    fn place_food(&mut self) {
        for _ in 0..256 {
            let candidate = (
                self.rng.next_usize(KeyGrid::COLUMNS) as i32,
                self.rng.next_usize(KeyGrid::ROWS) as i32,
            );
            if !self.body.contains(&candidate) {
                self.food = candidate;
                return;
            }
        }
    }
    fn is_free(&self, p: (i32, i32)) -> bool {
        if !(0..KeyGrid::COLUMNS as i32).contains(&p.0) || !(0..KeyGrid::ROWS as i32).contains(&p.1)
        {
            return false;
        }
        let check = self.body.len().saturating_sub(1);
        !self.body.iter().take(check).any(|&b| b == p)
    }
    fn step_move(&mut self) {
        let Some(&head) = self.body.front() else {
            self.start();
            return;
        };
        let candidates = [
            (head.0 + 1, head.1),
            (head.0 - 1, head.1),
            (head.0, head.1 + 1),
            (head.0, head.1 - 1),
        ];
        let best = candidates
            .into_iter()
            .filter(|&p| self.is_free(p))
            .min_by_key(|p| {
                let room = [
                    (p.0 + 1, p.1),
                    (p.0 - 1, p.1),
                    (p.0, p.1 + 1),
                    (p.0, p.1 - 1),
                ]
                .into_iter()
                .filter(|&q| self.is_free(q))
                .count();
                let dist = (p.0 - self.food.0).abs() + (p.1 - self.food.1).abs();
                (room == 0, dist)
            });
        let Some(best) = best else {
            self.start();
            return;
        };
        self.body.push_front(best);
        if best == self.food {
            self.ate = 0.0;
            if self.body.len() >= 32 {
                self.start();
                return;
            }
            self.place_food();
        } else {
            self.body.pop_back();
        }
    }
}
impl Effect for SnakeHuntEffect {
    fn id(&self) -> &str {
        "ret-snake-hunt"
    }
    fn name(&self) -> &str {
        "Snake hunt"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.body.clear();
            self.clock = 0.0;
        }
        self.last_time = ctx.time;
        if self.body.is_empty() {
            self.start();
        }
        let dt = clamped_dt(ctx);
        self.clock += dt;
        while self.clock >= 0.13 {
            self.clock -= 0.13;
            self.step_move();
        }
        self.ate += dt;
        self.shade = [[0.0; KeyGrid::ROWS]; KeyGrid::COLUMNS];
        let blen = self.body.len().max(1) as f64;
        for (i, &(c, r)) in self.body.iter().enumerate() {
            let s = 1.0 - 0.75 * i as f64 / blen;
            if s > self.shade[c as usize][r as usize] {
                self.shade[c as usize][r as usize] = s;
            }
        }
        let head = self.body.front().copied();
        for &cell in KeyGeometry::cells() {
            let c = KeyGrid::column(cell);
            let r = KeyGrid::row(cell);
            let mut color = rgb_scale(
                ctx.primary(c as f64 / KeyGrid::COLUMNS as f64),
                self.shade[c][r],
            );
            if (c as i32, r as i32) == self.food {
                color = EffectMath::max(
                    color,
                    rgb_scale(
                        ctx.secondary(0.5),
                        0.55 + 0.45 * Shaping::wave(ctx.time * 6.0),
                    ),
                );
            }
            if self.ate < 0.3 && head == Some((c as i32, r as i32)) {
                color = rgb_lerp(RGB_WHITE, color, self.ate / 0.3);
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct SortingEffect {
    rng: Rng,
    heights: [usize; KeyGrid::COLUMNS],
    pass: usize,
    at: usize,
    swaps: usize,
    clock: f64,
    hold: f64,
    last_time: f64,
}
impl Default for SortingEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0xBBBB_CCCC),
            heights: [0; KeyGrid::COLUMNS],
            pass: 0,
            at: 0,
            swaps: 0,
            clock: 0.0,
            hold: 0.0,
            last_time: 0.0,
        }
    }
}
impl SortingEffect {
    fn shuffle(&mut self) {
        for h in &mut self.heights {
            *h = 1 + self.rng.next_usize(KeyGrid::ROWS);
        }
        self.pass = 0;
        self.at = 0;
        self.swaps = 0;
        self.hold = 0.0;
    }
    fn compare(&mut self) {
        if self.hold > 0.0 {
            return;
        }
        if self.heights[self.at] > self.heights[self.at + 1] {
            self.heights.swap(self.at, self.at + 1);
            self.swaps += 1;
        }
        self.at += 1;
        if self.at < KeyGrid::COLUMNS - 1 - self.pass {
            return;
        }
        if self.swaps == 0 || self.pass >= KeyGrid::COLUMNS - 2 {
            self.hold = 2.2;
            return;
        }
        self.pass += 1;
        self.at = 0;
        self.swaps = 0;
    }
}
impl Effect for SortingEffect {
    fn id(&self) -> &str {
        "ret-sort"
    }
    fn name(&self) -> &str {
        "Sorting"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.shuffle();
            self.clock = 0.0;
        }
        self.last_time = ctx.time;
        if self.heights[0] == 0 {
            self.shuffle();
        }
        let dt = clamped_dt(ctx);
        if self.hold > 0.0 {
            self.hold -= dt;
            if self.hold <= 0.0 {
                self.shuffle();
            }
        }
        self.clock += dt;
        while self.clock >= 0.06 {
            self.clock -= 0.06;
            self.compare();
        }
        for &cell in KeyGeometry::cells() {
            let c = KeyGrid::column(cell);
            let from_bottom = KeyGrid::ROWS - 1 - KeyGrid::row(cell);
            if from_bottom >= self.heights[c] {
                frame.set(cell, RGB_BLACK);
                continue;
            }
            let t = (self.heights[c] - 1) as f64 / (KeyGrid::ROWS - 1) as f64;
            let color = if ctx.settings.auto_color {
                rgb_from_hsv(t * 280.0, 1.0, 1.0)
            } else {
                ctx.blend(t, t)
            };
            let comparing = self.hold <= 0.0 && (c == self.at || c == self.at + 1);
            frame.set(
                cell,
                if comparing {
                    rgb_lerp(color, RGB_WHITE, 0.6)
                } else if self.hold > 0.0 {
                    color
                } else {
                    rgb_scale(color, 0.75)
                },
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct LoadingBarEffect;
impl Effect for LoadingBarEffect {
    fn id(&self) -> &str {
        "ret-loading"
    }
    fn name(&self) -> &str {
        "Loading bar"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const FILL: f64 = 6.0;
        const HOLD: f64 = 0.8;
        const FADE: f64 = 0.8;
        let t = ctx.time.rem_euclid(FILL + HOLD + FADE);
        let filled = (t.min(FILL) / FILL * (KeyGrid::COLUMNS as f64 + 0.99)).floor() as usize;
        for &cell in KeyGeometry::cells() {
            let row = KeyGrid::row(cell);
            let col = KeyGrid::column(cell);
            if row == 1 || row == 5 {
                frame.set(cell, rgb_scale(ctx.secondary(0.5), 0.12));
                continue;
            }
            if row == 0 {
                frame.set(cell, RGB_BLACK);
                continue;
            }
            let mut lvl = if col < filled { 1.0 } else { 0.0 };
            if t > FILL + HOLD {
                lvl *= 1.0 - (t - FILL - HOLD) / FADE;
            }
            let shine = Shaping::glow(
                col as f64 - ((ctx.time * 9.0).rem_euclid(KeyGrid::COLUMNS as f64 + 6.0) - 3.0),
                1.2,
            ) * 0.45;
            let u = col as f64 / KeyGrid::COLUMNS as f64;
            frame.set(
                cell,
                rgb_scale(rgb_lerp(ctx.blend(u, u), RGB_WHITE, shine * lvl), lvl),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct EightBitRainbowEffect;
impl Effect for EightBitRainbowEffect {
    fn id(&self) -> &str {
        "ret-8bit-rainbow"
    }
    fn name(&self) -> &str {
        "8-bit rainbow"
    }
    fn category(&self) -> &str {
        EffectCategory::RETRO
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const COLOURS: &[Rgb] = &[
            Rgb::new(255, 0, 0),
            Rgb::new(255, 128, 0),
            Rgb::new(255, 230, 0),
            Rgb::new(0, 220, 0),
            Rgb::new(0, 150, 255),
            Rgb::new(80, 0, 255),
            Rgb::new(200, 0, 255),
        ];
        let step = (ctx.time * 5.0).floor() as i32;
        for &cell in KeyGeometry::cells() {
            let idx = ((KeyGrid::column(cell) as i32 + KeyGrid::row(cell) as i32 + step) / 2)
                .rem_euclid(COLOURS.len() as i32) as usize;
            frame.set(cell, COLOURS[idx]);
        }
    }
}

pub(crate) fn create_collection_a(id: &str) -> Option<Box<dyn Effect>> {
    match id {
        // Ambient
        "amb-candle" => Some(Box::new(CandlelightEffect)),
        "amb-tide" => Some(Box::new(TideEffect)),
        "amb-clouds" => Some(Box::new(DriftingCloudsEffect)),
        "amb-sunset" => Some(Box::new(SunsetEffect)),
        "amb-fireflies" => Some(Box::new(FirefliesEffect)),
        "amb-breath-wave" => Some(Box::new(BreathingWaveEffect)),
        "amb-deep-sea" => Some(Box::new(DeepSeaEffect)),
        "amb-zen" => Some(Box::new(ZenGardenEffect)),
        "amb-moonlight" => Some(Box::new(MoonlightEffect)),
        "amb-lava" => Some(Box::new(LavaBlobsEffect)),
        // Patterns
        "pat-plasma" => Some(Box::new(PlasmaEffect)),
        "pat-kaleido" => Some(Box::new(KaleidoscopeEffect)),
        "pat-spiral" => Some(Box::new(SpiralEffect)),
        "pat-tunnel" => Some(Box::new(TunnelEffect)),
        "pat-checker" => Some(Box::new(CheckerboardEffect)),
        "pat-stripes" => Some(Box::new(StripesEffect)),
        "pat-moire" => Some(Box::new(MoireEffect)),
        "pat-cells" => Some(Box::new(LivingCellsEffect)),
        "pat-chevrons" => Some(Box::new(ChevronsEffect)),
        "pat-diamonds" => Some(Box::new(DiamondsEffect)),
        "pat-interference" => Some(Box::new(InterferenceEffect)),
        "pat-dissolve" => Some(Box::new(DissolveEffect)),
        "pat-turning-gradient" => Some(Box::new(TurningGradientEffect)),
        "pat-ribbons" => Some(Box::new(RibbonsEffect)),
        // Nature
        "nat-ocean" => Some(Box::new(OceanWavesEffect)),
        "nat-sunrise" => Some(Box::new(SunriseEffect)),
        "nat-forest" => Some(Box::new(ForestCanopyEffect)),
        "nat-waterfall" => Some(Box::new(WaterfallEffect)),
        "nat-lava-flow" => Some(Box::new(LavaFlowEffect)),
        "nat-rainstorm" => Some(Box::new(RainstormEffect::default())),
        "nat-leaves" => Some(Box::new(FallingLeavesEffect::default())),
        "nat-bubbles" => Some(Box::new(BubblesEffect::default())),
        "nat-reef" => Some(Box::new(CoralReefEffect)),
        "nat-volcano" => Some(Box::new(VolcanoEffect::default())),
        "nat-frost" => Some(Box::new(FrostEffect)),
        "nat-meadow" => Some(Box::new(MeadowEffect)),
        // Space
        "spc-warp" => Some(Box::new(WarpSpeedEffect::default())),
        "spc-galaxy" => Some(Box::new(GalaxyEffect)),
        "spc-nebula" => Some(Box::new(NebulaEffect)),
        "spc-shooting-stars" => Some(Box::new(ShootingStarsEffect::default())),
        "spc-orbits" => Some(Box::new(OrbitsEffect)),
        "spc-black-hole" => Some(Box::new(BlackHoleEffect)),
        "spc-pulsar" => Some(Box::new(PulsarEffect)),
        "spc-eclipse" => Some(Box::new(EclipseEffect)),
        "spc-constellations" => Some(Box::new(ConstellationsEffect)),
        "spc-sun-surface" => Some(Box::new(SolarSurfaceEffect)),
        // Retro
        "ret-life" => Some(Box::new(GameOfLifeEffect::default())),
        "ret-blocks" => Some(Box::new(FallingBlocksEffect::default())),
        "ret-bounce" => Some(Box::new(BouncingBallEffect::default())),
        "ret-rally" => Some(Box::new(PaddleRallyEffect::default())),
        "ret-snake-hunt" => Some(Box::new(SnakeHuntEffect::default())),
        "ret-sort" => Some(Box::new(SortingEffect::default())),
        "ret-loading" => Some(Box::new(LoadingBarEffect)),
        "ret-8bit-rainbow" => Some(Box::new(EightBitRainbowEffect)),
        _ => None,
    }
}
