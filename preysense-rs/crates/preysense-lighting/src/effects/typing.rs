// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Core typing/reactive effects that also operate as brightest-wins overlays.

use std::f64::consts::TAU;

use crate::effects::{
    Effect, EffectCategory, EffectContext, EffectMath, Frame, RGB_BLACK, RGB_WHITE, Rng,
    clamped_dt, light_max, rgb_from_hsv, rgb_lerp, rgb_scale,
};
use crate::layouts::{FRAME_CELL_COUNT, KeyGeometry, PhysicalLayout};

struct PressTracker<T> {
    rng: Rng,
    active: Vec<(T, f64, f64)>,
    last_time: f64,
    lifetime: f64,
    max_active: usize,
}

impl<T> std::fmt::Debug for PressTracker<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PressTracker")
            .field("active_len", &self.active.len())
            .field("lifetime", &self.lifetime)
            .finish()
    }
}

impl<T> PressTracker<T> {
    fn new(seed: u64, lifetime: f64, max_active: usize) -> Self {
        Self {
            rng: Rng::new(seed),
            active: Vec::new(),
            last_time: 0.0,
            lifetime,
            max_active,
        }
    }

    fn ingest(&mut self, ctx: &EffectContext<'_>, mut spawn: impl FnMut(usize, &mut Rng) -> T) {
        let now = ctx.time;
        if now < self.last_time {
            self.active.clear();
        }
        self.last_time = now;
        for &cell in ctx.presses {
            if KeyGeometry::has_key(cell) {
                let data = spawn(cell, &mut self.rng);
                let hue = self.rng.next_f64() * 360.0;
                self.active.push((data, now, hue));
            }
        }
        let life = self.lifetime;
        self.active.retain(|(_, start, _)| now - *start <= life);
        if self.active.len() > self.max_active {
            let excess = self.active.len() - self.max_active;
            self.active.drain(0..excess);
        }
    }
}

#[derive(Debug)]
pub struct ReactiveKeysEffect {
    heat: [f64; FRAME_CELL_COUNT],
    hues: [f64; FRAME_CELL_COUNT],
    rng: Rng,
}
impl Default for ReactiveKeysEffect {
    fn default() -> Self {
        Self {
            heat: [0.0; FRAME_CELL_COUNT],
            hues: [0.0; FRAME_CELL_COUNT],
            rng: Rng::new(0x1010_2020),
        }
    }
}
impl Effect for ReactiveKeysEffect {
    fn id(&self) -> &str {
        "reactive"
    }
    fn name(&self) -> &str {
        "Reactive keys"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in ctx.presses {
            if cell < FRAME_CELL_COUNT {
                self.heat[cell] = 1.0;
                self.hues[cell] = self.rng.next_f64() * 360.0;
            }
        }
        let cooling = (ctx.delta_time * ctx.settings.speed).max(0.0) / 0.8;
        for cell in 0..FRAME_CELL_COUNT {
            self.heat[cell] = (self.heat[cell] - cooling).max(0.0);
            let flash = if ctx.settings.auto_color {
                rgb_from_hsv(self.hues[cell], 1.0, 1.0)
            } else {
                ctx.settings.color2
            };
            let resting = if ctx.settings.auto_color {
                RGB_BLACK
            } else {
                ctx.settings.color
            };
            frame.set(cell, rgb_lerp(resting, flash, self.heat[cell]));
        }
    }
}

#[derive(Debug)]
pub struct RippleEffect {
    tracker: PressTracker<(f64, f64)>,
}
impl Default for RippleEffect {
    fn default() -> Self {
        Self {
            tracker: PressTracker::new(0x2020_3030, 1.2, 32),
        }
    }
}
impl Effect for RippleEffect {
    fn id(&self) -> &str {
        "ripple"
    }
    fn name(&self) -> &str {
        "Typing ripple"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        let now = ctx.time;
        for cell in 0..FRAME_CELL_COUNT {
            let Some(rect) = PhysicalLayout::for_cell(cell) else {
                continue;
            };
            let x = rect.center_x() / PhysicalLayout::PITCH;
            let y = rect.center_y() / PhysicalLayout::PITCH;
            let mut best = RGB_BLACK;
            for &((ox, oy), start, hue) in &self.tracker.active {
                let age = now - start;
                let dist = ((x - ox) * (x - ox) + (y - oy) * (y - oy)).sqrt();
                let ring = 1.0 - (dist - age * 12.0).abs();
                if ring > 0.0 {
                    let intensity = ring * (1.0 - age / 1.2);
                    let color = if ctx.settings.auto_color {
                        rgb_from_hsv(hue, 1.0, 1.0)
                    } else {
                        ctx.settings.color2
                    };
                    best = EffectMath::max(best, rgb_scale(color, intensity));
                }
            }
            frame.set(cell, best);
        }
    }
}

#[derive(Debug)]
pub struct TypingLightningEffect {
    tracker: PressTracker<[f64; FRAME_CELL_COUNT]>,
}
impl Default for TypingLightningEffect {
    fn default() -> Self {
        Self {
            tracker: PressTracker::new(0x3030_4040, 0.6, 8),
        }
    }
}
impl Effect for TypingLightningEffect {
    fn id(&self) -> &str {
        "typing-lightning"
    }
    fn name(&self) -> &str {
        "Typing lightning"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker.ingest(ctx, |cell, rng| {
            let mut levels = [0.0; FRAME_CELL_COUNT];
            let x0 = KeyGeometry::x(cell);
            let y0 = KeyGeometry::y(cell);
            let h = KeyGeometry::height();
            for dir in [-1.0_f64, 1.0] {
                let mut x = x0;
                let mut y = y0;
                while (-0.5..=h + 0.5).contains(&y) {
                    x += (rng.next_f64() - 0.5) * 0.8;
                    for &c in KeyGeometry::cells() {
                        let lvl = 1.0 - KeyGeometry::distance(c, x, y) / 0.75;
                        if lvl > levels[c] {
                            levels[c] = lvl;
                        }
                    }
                    y += 0.25 * dir;
                }
            }
            levels
        });
        let now = ctx.time;
        for (levels, start, hue) in &self.tracker.active {
            let age = now - *start;
            let flash = if age < 0.05 {
                1.0
            } else if age < 0.09 {
                0.25
            } else if age < 0.14 {
                0.9
            } else {
                (1.0 - (age - 0.14) / 0.45).max(0.0)
            };
            let color = ctx.accent(*hue);
            for &cell in KeyGeometry::cells() {
                light_max(
                    frame,
                    cell,
                    rgb_lerp(color, RGB_WHITE, 0.45 * levels[cell]),
                    levels[cell] * flash,
                );
            }
        }
    }
}

#[derive(Debug)]
pub struct TypingFireballEffect {
    tracker: PressTracker<(f64, f64, f64)>,
}
impl Default for TypingFireballEffect {
    fn default() -> Self {
        let life = (KeyGeometry::width() + 6.0) / 14.0;
        Self {
            tracker: PressTracker::new(0x4040_5050, life, 10),
        }
    }
}
impl Effect for TypingFireballEffect {
    fn id(&self) -> &str {
        "typing-fireball"
    }
    fn name(&self) -> &str {
        "Typing fireball"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker.ingest(ctx, |cell, _| {
            (
                KeyGeometry::x(cell),
                KeyGeometry::y(cell),
                if KeyGeometry::u(cell) < 0.5 {
                    1.0
                } else {
                    -1.0
                },
            )
        });
        let now = ctx.time;
        for &((ox, oy, dir), start, hue) in &self.tracker.active {
            let age = now - start;
            let head = ox + dir * age * 14.0;
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let dy = (KeyGeometry::y(cell) - oy).abs();
                if dy > 1.1 {
                    continue;
                }
                let behind = (head - KeyGeometry::x(cell)) * dir;
                let mut heat = if behind < 0.0 {
                    1.0 + behind / 1.1
                } else {
                    1.0 - behind / 4.0
                };
                heat *= 1.0 - dy / 1.1;
                if heat <= 0.0 {
                    continue;
                }
                heat *= 0.85 + 0.3 * EffectMath::noise(cell as f64 * 0.41, now * 10.0);
                let fire = if ctx.settings.auto_color {
                    rgb_scale(color, heat.min(1.0))
                } else {
                    EffectMath::fire(heat)
                };
                let cur = frame.get(cell);
                frame.set(cell, EffectMath::max(cur, fire));
            }
        }
    }
}

#[derive(Debug)]
pub struct CometEffect {
    tracker: PressTracker<(f64, f64)>,
}
impl Default for CometEffect {
    fn default() -> Self {
        let life = (KeyGeometry::width() + 4.0) / 18.0;
        Self {
            tracker: PressTracker::new(0x5050_6060, life, 24),
        }
    }
}
impl Effect for CometEffect {
    fn id(&self) -> &str {
        "typing-comet"
    }
    fn name(&self) -> &str {
        "Comet"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        let now = ctx.time;
        for &((ox, oy), start, hue) in &self.tracker.active {
            let travelled = (now - start) * 18.0;
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                if (KeyGeometry::y(cell) - oy).abs() > 0.5 {
                    continue;
                }
                let behind = travelled - (KeyGeometry::x(cell) - ox).abs();
                if !(-0.5..=4.0).contains(&behind) {
                    continue;
                }
                let level = if behind < 0.0 {
                    1.0 + behind * 2.0
                } else {
                    1.0 - behind / 4.0
                };
                let tint = if behind < 0.5 {
                    rgb_lerp(RGB_WHITE, color, 0.4)
                } else {
                    color
                };
                light_max(frame, cell, tint, level * level);
            }
        }
    }
}

#[derive(Debug)]
pub struct BurstEffect {
    tracker: PressTracker<(f64, f64)>,
}
impl Default for BurstEffect {
    fn default() -> Self {
        Self {
            tracker: PressTracker::new(0x6060_7070, 0.7, 24),
        }
    }
}
impl Effect for BurstEffect {
    fn id(&self) -> &str {
        "typing-burst"
    }
    fn name(&self) -> &str {
        "Burst"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        let now = ctx.time;
        for &((ox, oy), start, hue) in &self.tracker.active {
            let age = now - start;
            let t = age / 0.7;
            let radius = 3.5 * t.max(0.0).sqrt();
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let d = KeyGeometry::distance(cell, ox, oy);
                if d > radius {
                    continue;
                }
                let level = (1.0 - d / 3.5)
                    * (1.0 - t)
                    * (0.8 + 0.4 * EffectMath::noise(cell as f64 * 0.7, age * 12.0));
                let tint = if d < 0.6 {
                    rgb_lerp(RGB_WHITE, color, t)
                } else {
                    color
                };
                light_max(frame, cell, tint, level);
            }
        }
    }
}

#[derive(Debug)]
pub struct SplashEffect {
    tracker: PressTracker<(f64, f64, [f64; 3], [f64; 3])>,
}
impl Default for SplashEffect {
    fn default() -> Self {
        Self {
            tracker: PressTracker::new(0x7070_8080, 1.4, 24),
        }
    }
}
impl Effect for SplashEffect {
    fn id(&self) -> &str {
        "typing-splash"
    }
    fn name(&self) -> &str {
        "Splash"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker.ingest(ctx, |cell, rng| {
            (
                KeyGeometry::x(cell),
                KeyGeometry::y(cell),
                [
                    -0.6 + rng.next_f64() * 0.2,
                    rng.next_f64() * 0.2 - 0.1,
                    0.4 + rng.next_f64() * 0.2,
                ],
                [
                    5.0 + rng.next_f64() * 2.0,
                    6.0 + rng.next_f64() * 2.0,
                    5.0 + rng.next_f64() * 2.0,
                ],
            )
        });
        let now = ctx.time;
        for &((ox, oy, offsets, speeds), start, hue) in &self.tracker.active {
            let age = now - start;
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let x = KeyGeometry::x(cell);
                let y = KeyGeometry::y(cell);
                if age < 0.25 && KeyGeometry::distance(cell, ox, oy) < 0.6 {
                    light_max(frame, cell, RGB_WHITE, 1.0 - age / 0.25);
                }
                for i in 0..3 {
                    let across = 1.0 - (x - ox - offsets[i]).abs() / 0.7;
                    let behind = oy + age * speeds[i] - y;
                    if across <= 0.0 || !(-0.4..=1.4).contains(&behind) || y < oy {
                        continue;
                    }
                    let lvl = across
                        * if behind < 0.0 {
                            1.0 + behind * 2.5
                        } else {
                            1.0 - behind / 1.4
                        };
                    light_max(frame, cell, color, lvl);
                }
            }
        }
    }
}

#[derive(Debug)]
pub struct CrosshairEffect {
    tracker: PressTracker<(f64, f64)>,
}
impl Default for CrosshairEffect {
    fn default() -> Self {
        Self {
            tracker: PressTracker::new(0x8080_9090, 0.65, 24),
        }
    }
}
impl Effect for CrosshairEffect {
    fn id(&self) -> &str {
        "typing-cross"
    }
    fn name(&self) -> &str {
        "Crosshair"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        let now = ctx.time;
        let w = KeyGeometry::width();
        let h = KeyGeometry::height();
        for &((ox, oy), start, hue) in &self.tracker.active {
            let age = now - start;
            let reach = age * 28.0;
            let fade = 1.0 - age / 0.65;
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let dx = (KeyGeometry::x(cell) - ox).abs();
                let dy = (KeyGeometry::y(cell) - oy).abs();
                let row = if dy < 0.5 && dx <= reach {
                    1.0 - dx / (w * 0.8)
                } else {
                    0.0
                };
                let col = if dx < 0.6 && dy <= reach {
                    1.0 - dy / h
                } else {
                    0.0
                };
                light_max(frame, cell, color, row.max(col) * fade);
            }
        }
    }
}

#[derive(Debug)]
pub struct HeatmapEffect {
    heat: [f64; FRAME_CELL_COUNT],
}
impl Default for HeatmapEffect {
    fn default() -> Self {
        Self {
            heat: [0.0; FRAME_CELL_COUNT],
        }
    }
}
impl Effect for HeatmapEffect {
    fn id(&self) -> &str {
        "typing-heatmap"
    }
    fn name(&self) -> &str {
        "Heatmap"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &pressed in ctx.presses {
            if !KeyGeometry::has_key(pressed) {
                continue;
            }
            let px = KeyGeometry::x(pressed);
            let py = KeyGeometry::y(pressed);
            for &cell in KeyGeometry::cells() {
                let d = KeyGeometry::distance(cell, px, py);
                if d < 0.1 {
                    self.heat[cell] = (self.heat[cell] + 0.22).min(1.2);
                } else if d < 1.3 {
                    self.heat[cell] = (self.heat[cell] + 0.05).min(1.2);
                }
            }
        }
        let cooling = clamped_dt(ctx) * 0.05;
        for &cell in KeyGeometry::cells() {
            self.heat[cell] = (self.heat[cell] - cooling).max(0.0);
            let h = self.heat[cell].min(1.0);
            if h <= 0.0 {
                continue;
            }
            let color = if ctx.settings.auto_color {
                rgb_scale(
                    rgb_from_hsv(240.0 - 240.0 * h, 1.0, 1.0),
                    (h * 2.0).min(1.0),
                )
            } else {
                EffectMath::fire(h)
            };
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct ConfettiEffect {
    tracker: PressTracker<Vec<(usize, f64, f64)>>,
}
impl Default for ConfettiEffect {
    fn default() -> Self {
        Self {
            tracker: PressTracker::new(0x9090_A0A0, 1.8, 24),
        }
    }
}
impl Effect for ConfettiEffect {
    fn id(&self) -> &str {
        "typing-confetti"
    }
    fn name(&self) -> &str {
        "Confetti"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker.ingest(ctx, |cell, rng| {
            let cx = KeyGeometry::x(cell);
            let cy = KeyGeometry::y(cell);
            let mut near: Vec<usize> = KeyGeometry::cells()
                .iter()
                .copied()
                .filter(|&c| c != cell && KeyGeometry::distance(c, cx, cy) < 2.2)
                .collect();
            let mut items = vec![(cell, rng.next_f64() * 360.0, 0.0)];
            for _ in 0..5.min(near.len()) {
                let idx = rng.next_usize(near.len());
                let c = near.swap_remove(idx);
                items.push((c, rng.next_f64() * 360.0, rng.next_f64() * 0.25));
            }
            items
        });
        let now = ctx.time;
        for (items, start, _) in &self.tracker.active {
            let age = now - *start;
            for &(cell, hue, delay) in items {
                let t = age - delay;
                if t < 0.0 {
                    continue;
                }
                let level = if t < 0.8 {
                    1.0
                } else {
                    1.0 - (t - 0.8) / (1.8 - 0.8 - delay).max(0.05)
                };
                light_max(frame, cell, rgb_from_hsv(hue, 1.0, 1.0), level);
            }
        }
    }
}

#[derive(Debug)]
pub struct SparkleEffect {
    tracker: PressTracker<Vec<(usize, f64)>>,
}
impl Default for SparkleEffect {
    fn default() -> Self {
        Self {
            tracker: PressTracker::new(0xA0A0_B0B0, 0.9, 24),
        }
    }
}
impl Effect for SparkleEffect {
    fn id(&self) -> &str {
        "typing-sparkle"
    }
    fn name(&self) -> &str {
        "Sparkle"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn works_as_overlay(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        self.tracker.ingest(ctx, |cell, rng| {
            let cx = KeyGeometry::x(cell);
            let cy = KeyGeometry::y(cell);
            let mut near: Vec<usize> = KeyGeometry::cells()
                .iter()
                .copied()
                .filter(|&c| c != cell && KeyGeometry::distance(c, cx, cy) < 2.8)
                .collect();
            let mut items = vec![(cell, 0.0)];
            for _ in 0..8.min(near.len()) {
                let idx = rng.next_usize(near.len());
                items.push((near.swap_remove(idx), rng.next_f64() * 0.35));
            }
            items
        });
        let now = ctx.time;
        let _ = TAU;
        for (items, start, hue) in &self.tracker.active {
            let age = now - *start;
            let color = ctx.accent(*hue);
            for &(cell, delay) in items {
                let t = (age - delay) / 0.5;
                if !(0.0..=1.0).contains(&t) {
                    continue;
                }
                let level = if t < 0.25 {
                    t / 0.25
                } else {
                    1.0 - (t - 0.25) / 0.75
                };
                light_max(frame, cell, rgb_lerp(RGB_WHITE, color, 0.5), level * level);
            }
        }
    }
}

pub(crate) fn create_typing(id: &str) -> Option<Box<dyn Effect>> {
    match id {
        "reactive" => Some(Box::new(ReactiveKeysEffect::default())),
        "ripple" => Some(Box::new(RippleEffect::default())),
        "typing-lightning" => Some(Box::new(TypingLightningEffect::default())),
        "typing-fireball" => Some(Box::new(TypingFireballEffect::default())),
        "typing-comet" => Some(Box::new(CometEffect::default())),
        "typing-burst" => Some(Box::new(BurstEffect::default())),
        "typing-splash" => Some(Box::new(SplashEffect::default())),
        "typing-cross" => Some(Box::new(CrosshairEffect::default())),
        "typing-heatmap" => Some(Box::new(HeatmapEffect::default())),
        "typing-confetti" => Some(Box::new(ConfettiEffect::default())),
        "typing-sparkle" => Some(Box::new(SparkleEffect::default())),
        _ => None,
    }
}
