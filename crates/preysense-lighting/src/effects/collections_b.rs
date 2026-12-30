// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Collections B: Sci-fi (10), Celebrations (6), Handy (6), Music (12), Typing (12) = 46 effects.

use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use crate::audio::BeatDetector;
use crate::effects::{
    Effect, EffectCategory, EffectContext, EffectMath, Frame, RGB_BLACK, RGB_WHITE, Rgb, Rng,
    Shaping, clamped_dt, light_max, rgb_from_hsv, rgb_lerp, rgb_scale,
};
use crate::layouts::{FRAME_CELL_COUNT, KeyGeometry, KeyGrid, KeyMap};

// ── Sci-fi (10) ───────────────────────────────────────────────────────────────

type CircuitGrid = (Vec<Vec<(usize, usize)>>, Vec<Vec<Vec<(usize, usize)>>>);

fn circuit_data() -> &'static CircuitGrid {
    static DATA: OnceLock<CircuitGrid> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut rng = Rng::new(7);
        let mut paths = Vec::with_capacity(7);
        for _ in 0..7 {
            let mut path = Vec::new();
            let mut c = rng.next_usize(KeyGrid::COLUMNS) as i32;
            let mut r = rng.next_usize(KeyGrid::ROWS) as i32;
            let mut dc = 1i32;
            let mut dr = 0i32;
            let len = 14 + rng.next_usize(10);
            while path.len() < len {
                path.push((c as usize, r as usize));
                if rng.next_f64() < 0.3 {
                    if dr == 0 {
                        dc = 0;
                        dr = if rng.next_usize(2) == 0 { -1 } else { 1 };
                    } else {
                        dc = if rng.next_usize(2) == 0 { -1 } else { 1 };
                        dr = 0;
                    }
                }
                if !(0..KeyGrid::COLUMNS as i32).contains(&(c + dc)) {
                    dc = -dc;
                }
                if !(0..KeyGrid::ROWS as i32).contains(&(r + dr)) {
                    dr = -dr;
                }
                c += dc;
                r += dr;
            }
            paths.push(path);
        }
        let mut on_path = vec![vec![Vec::new(); KeyGrid::ROWS]; KeyGrid::COLUMNS];
        for (p, path) in paths.iter().enumerate() {
            for (i, &(c, r)) in path.iter().enumerate() {
                on_path[c][r].push((p, i));
            }
        }
        (paths, on_path)
    })
}

#[derive(Debug, Default)]
pub struct CircuitBoardEffect;
impl Effect for CircuitBoardEffect {
    fn id(&self) -> &str {
        "sci-circuit"
    }
    fn name(&self) -> &str {
        "Circuit board"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let (paths, on_path) = circuit_data();
        let mut lit = [[0.0_f64; KeyGrid::ROWS]; KeyGrid::COLUMNS];
        for (c, col) in on_path.iter().enumerate() {
            for (r, entries) in col.iter().enumerate() {
                let mut lvl = 0.0_f64;
                for &(p, i) in entries {
                    let span = paths[p].len() as f64 + 8.0;
                    let head = (ctx.time * (6.0 + p as f64) + Shaping::hash(p as i32) * span)
                        .rem_euclid(span)
                        - 4.0;
                    let behind = head - i as f64;
                    lvl = lvl.max(if (0.0..=4.0).contains(&behind) {
                        1.0 - behind / 4.0
                    } else {
                        0.12
                    });
                }
                lit[c][r] = lvl;
            }
        }
        for &cell in KeyGeometry::cells() {
            let lvl = lit[KeyGrid::column(cell)][KeyGrid::row(cell)];
            let c = if lvl <= 0.0 {
                Rgb::new(0, 12, 6)
            } else if lvl <= 0.12 {
                rgb_scale(ctx.secondary(KeyGeometry::u(cell)), 0.2)
            } else {
                rgb_scale(
                    rgb_lerp(ctx.primary(KeyGeometry::u(cell)), RGB_WHITE, lvl * 0.3),
                    lvl,
                )
            };
            frame.set(cell, c);
        }
    }
}

#[derive(Debug, Default)]
pub struct ScanBeamEffect;
impl Effect for ScanBeamEffect {
    fn id(&self) -> &str {
        "sci-scan-beam"
    }
    fn name(&self) -> &str {
        "Scan beam"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn direction_flags(&self) -> u32 {
        crate::effects::DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let reverse = ctx.settings.direction == 0;
        let t = Shaping::fract(ctx.time / 2.8) * 2.0;
        let eased = 0.5 - 0.5 * (PI * if t < 1.0 { t } else { 2.0 - t }).cos();
        let raw_pos = eased * KeyGeometry::width();
        let pos = if reverse {
            KeyGeometry::width() - raw_pos
        } else {
            raw_pos
        };
        let dir = if (t < 1.0) ^ reverse { 1.0 } else { -1.0 };
        for &cell in KeyGeometry::cells() {
            let behind = (pos - KeyGeometry::x(cell)) * dir;
            let lvl = if behind < 0.0 {
                Shaping::glow(behind, 0.5)
            } else {
                (-behind / 2.2).exp()
            };
            let u = KeyGeometry::u(cell);
            frame.set(
                cell,
                EffectMath::max(
                    rgb_scale(ctx.secondary(u), 0.05),
                    rgb_scale(ctx.primary(u), lvl),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct HologramEffect;
impl Effect for HologramEffect {
    fn id(&self) -> &str {
        "sci-hologram"
    }
    fn name(&self) -> &str {
        "Hologram"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let kh = KeyGeometry::height();
        for &cell in KeyGeometry::cells() {
            let band = Shaping::glow(
                KeyGeometry::y(cell) - (kh + 1.0 - Shaping::fract(ctx.time * 0.35) * (kh + 2.5)),
                0.7,
            );
            let shimmer = 0.08 * EffectMath::noise(cell as f64 * 0.9, ctx.time * 5.0);
            let lines = if KeyGrid::row(cell).is_multiple_of(2) {
                1.0
            } else {
                0.75
            };
            let tint = if ctx.settings.auto_color {
                rgb_from_hsv(180.0 + ctx.time * 15.0, 1.0, 1.0)
            } else {
                ctx.settings.color
            };
            frame.set(
                cell,
                rgb_scale(
                    rgb_lerp(tint, RGB_WHITE, band * 0.4),
                    (0.3 + 0.6 * band + shimmer) * lines,
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct DataStreamEffect;
impl Effect for DataStreamEffect {
    fn id(&self) -> &str {
        "sci-data-stream"
    }
    fn name(&self) -> &str {
        "Data stream"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let row = KeyGrid::row(cell) as i32;
            let speed =
                (2.0 + 4.0 * Shaping::hash(row + 11)) * if row % 2 == 0 { 1.0 } else { -1.0 };
            let pos = KeyGeometry::x(cell) * 1.3 + ctx.time * speed;
            let bit = pos.floor() as i32;
            let edge = Shaping::fract(pos);
            let on =
                if Shaping::hash(bit.wrapping_mul(31).wrapping_add(row.wrapping_mul(1013))) > 0.5 {
                    Shaping::smooth(0.0, 0.15, edge) * Shaping::smooth(1.0, 0.85, edge)
                } else {
                    0.0
                };
            let lvl = on * (0.4 + 0.6 * Shaping::hash(bit.wrapping_mul(7).wrapping_add(row)));
            let u = KeyGeometry::u(cell);
            frame.set(
                cell,
                EffectMath::max(
                    rgb_scale(ctx.secondary(u), 0.05),
                    rgb_scale(ctx.primary(u), lvl),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct HudRingsEffect;
impl Effect for HudRingsEffect {
    fn id(&self) -> &str {
        "sci-hud"
    }
    fn name(&self) -> &str {
        "HUD rings"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const RINGS: &[(f64, f64, f64)] = &[(1.6, 3.0, 1.2), (3.7, 5.0, -0.6), (6.3, 8.0, 0.35)];
        let cx = KeyGeometry::width() / 2.0;
        let cy = KeyGeometry::height() / 2.0;
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 2.3;
            let r = (dx * dx + dy * dy).sqrt();
            let turn = (dy.atan2(dx) / TAU + 1.0) % 1.0;
            let mut color = rgb_scale(ctx.secondary(0.5), Shaping::glow(r, 0.6));
            for (i, &(radius, segs, speed)) in RINGS.iter().enumerate() {
                let f = Shaping::fract(turn * segs + ctx.time * speed);
                let on = Shaping::smooth(0.08, 0.16, f) * Shaping::smooth(0.82, 0.74, f);
                let lvl = Shaping::glow(r - radius, 0.45) * on;
                let tint = if i == 1 {
                    ctx.secondary(turn)
                } else {
                    ctx.primary(turn)
                };
                color = EffectMath::max(color, rgb_scale(tint, lvl));
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct GlitchEffect {
    rng: Rng,
    row: i32,
    offset: f64,
    until: f64,
    next: f64,
    time: f64,
    last_time: f64,
}
impl Default for GlitchEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0xCCCC_DDDD),
            row: -1,
            offset: 0.0,
            until: 0.0,
            next: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for GlitchEffect {
    fn id(&self) -> &str {
        "sci-glitch"
    }
    fn name(&self) -> &str {
        "Glitch"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.row = -1;
            self.next = 0.0;
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        self.time += clamped_dt(ctx);
        if self.time >= self.next {
            self.row = self.rng.next_usize(KeyGrid::ROWS) as i32;
            let sign = if self.rng.next_usize(2) == 0 {
                -1.0
            } else {
                1.0
            };
            self.offset = sign * (1.0 + self.rng.next_f64() * 4.0);
            self.until = self.time + 0.12 + self.rng.next_f64() * 0.15;
            self.next = self.time + 0.4 + self.rng.next_f64() * 1.4;
        }
        let glitching = self.time < self.until;
        let kw = KeyGeometry::width();
        for &cell in KeyGeometry::cells() {
            let mut x = KeyGeometry::x(cell);
            let slipped = glitching && KeyGrid::row(cell) as i32 == self.row;
            if slipped {
                x += self.offset;
            }
            let u = Shaping::fract(x / kw + self.time * 0.05);
            let c = ctx.blend(Shaping::wave(u * TAU), u);
            frame.set(
                cell,
                if slipped {
                    Shaping::turn(c, 140.0)
                } else {
                    rgb_scale(
                        c,
                        0.9 + 0.1 * EffectMath::noise(cell as f64, self.time * 3.0),
                    )
                },
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct ReactorCoreEffect;
impl Effect for ReactorCoreEffect {
    fn id(&self) -> &str {
        "sci-reactor"
    }
    fn name(&self) -> &str {
        "Reactor core"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const EVERY: f64 = 1.4;
        let cx = KeyGeometry::width() / 2.0;
        let cy = KeyGeometry::height() / 2.0;
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 1.8;
            let r = (dx * dx + dy * dy).sqrt();
            let core = Shaping::glow(r, 1.6) * (0.8 + 0.2 * (ctx.time * 3.0).sin());
            let mut ring = 0.0_f64;
            for k in 0..3 {
                let age = Shaping::fract(ctx.time / EVERY + k as f64 / 3.0) * EVERY * 2.2;
                ring = ring
                    .max(Shaping::glow(r - age * 4.0, 0.6) * (1.0 - age / (EVERY * 2.2)).max(0.0));
            }
            let energy = ctx.primary(0.5);
            frame.set(
                cell,
                EffectMath::max(
                    rgb_scale(rgb_lerp(energy, RGB_WHITE, 0.6), core),
                    rgb_scale(energy, ring * 0.9 + 0.05),
                ),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct DnaHelixEffect;
impl Effect for DnaHelixEffect {
    fn id(&self) -> &str {
        "sci-dna"
    }
    fn name(&self) -> &str {
        "DNA helix"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let cy = KeyGeometry::height() / 2.0;
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let u = KeyGeometry::u(cell);
            let phase = x * 0.65 - ctx.time * 1.6;
            let a = cy + 1.9 * phase.sin();
            let b = cy - 1.9 * phase.sin();
            let front = phase.cos();
            let mut c = rgb_scale(
                ctx.primary(u),
                Shaping::glow(y - a, 0.5) * (0.6 + 0.4 * front),
            );
            c = EffectMath::max(
                c,
                rgb_scale(
                    ctx.secondary(u),
                    Shaping::glow(y - b, 0.5) * (0.6 - 0.4 * front),
                ),
            );
            let rung = if y > a.min(b) && y < a.max(b) {
                Shaping::smooth(0.8, 0.97, Shaping::wave(phase * 3.0))
            } else {
                0.0
            };
            frame.set(cell, EffectMath::max(c, rgb_scale(RGB_WHITE, rung * 0.25)));
        }
    }
}

#[derive(Debug)]
pub struct TerminalEffect {
    rng: Rng,
    typed: usize,
    clock: f64,
    pause: f64,
    clearing: f64,
    time: f64,
    last_time: f64,
}
impl Default for TerminalEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0xDDDD_EEEE),
            typed: 0,
            clock: 0.0,
            pause: 0.0,
            clearing: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for TerminalEffect {
    fn id(&self) -> &str {
        "sci-terminal"
    }
    fn name(&self) -> &str {
        "Terminal"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        static ORDER: OnceLock<Vec<usize>> = OnceLock::new();
        let order = ORDER.get_or_init(|| {
            KeyGeometry::cells()
                .iter()
                .copied()
                .filter(|&c| KeyGrid::row(c) > 0)
                .collect()
        });
        if ctx.time < self.last_time {
            self.typed = 0;
            self.clock = 0.0;
            self.pause = 0.0;
            self.clearing = 0.0;
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.time += dt;
        if self.clearing > 0.0 {
            self.clearing -= dt;
            if self.clearing <= 0.0 {
                self.typed = 0;
            }
        } else if self.pause > 0.0 {
            self.pause -= dt;
        } else {
            self.clock += dt;
            while self.clock >= 1.0 / 15.0 && self.pause <= 0.0 {
                self.clock -= 1.0 / 15.0;
                self.typed += 1;
                if self.typed >= order.len() {
                    self.clearing = 0.8;
                    self.clock = 0.0;
                    break;
                }
                if self.rng.next_f64() < 0.06 {
                    self.pause = 0.3 + self.rng.next_f64() * 0.6;
                }
            }
        }
        let green = if ctx.settings.auto_color {
            rgb_from_hsv(120.0 + self.time * 15.0, 1.0, 1.0)
        } else {
            ctx.settings.color
        };
        let fade = if self.clearing > 0.0 {
            self.clearing / 0.8
        } else {
            1.0
        };
        frame.fill(RGB_BLACK);
        for &c in order.iter().take(self.typed) {
            frame.set(
                c,
                rgb_scale(
                    green,
                    (0.25 + 0.15 * Shaping::hash(c as i32 + (self.typed / 40) as i32)) * fade,
                ),
            );
        }
        if self.clearing <= 0.0 && self.typed < order.len() {
            let blink = self.pause <= 0.0 || Shaping::fract(self.time) < 0.6;
            frame.set(
                order[self.typed],
                if blink {
                    rgb_lerp(green, RGB_WHITE, 0.4)
                } else {
                    rgb_scale(green, 0.15)
                },
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct ChargingEffect;
impl Effect for ChargingEffect {
    fn id(&self) -> &str {
        "sci-charging"
    }
    fn name(&self) -> &str {
        "Charging"
    }
    fn category(&self) -> &str {
        EffectCategory::SCI_FI
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const FILL: f64 = 4.5;
        const FULL: f64 = 1.5;
        const DRAIN: f64 = 2.0;
        let t = ctx.time.rem_euclid(FILL + FULL + DRAIN);
        let lvl = if t < FILL {
            t / FILL
        } else if t < FILL + FULL {
            1.0
        } else {
            1.0 - (t - FILL - FULL) / DRAIN
        };
        let front = lvl * (KeyGeometry::width() + 1.0);
        let glow = if (FILL..FILL + FULL).contains(&t) {
            0.25 * (PI * (t - FILL) / FULL).sin()
        } else {
            0.0
        };
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let inside = Shaping::smooth(front + 0.4, front - 0.4, x);
            let edge = if t < FILL {
                Shaping::glow(x - front, 0.5)
            } else {
                0.0
            };
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(lvl * 120.0, 1.0, 1.0)
            } else {
                ctx.blend(lvl, KeyGeometry::u(cell))
            };
            frame.set(
                cell,
                rgb_lerp(
                    rgb_scale(c, 0.85 * inside),
                    RGB_WHITE,
                    (edge * 0.7 + glow * inside).min(1.0),
                ),
            );
        }
    }
}

// ── Celebrations (6) ──────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct FireworksEffect {
    rng: Rng,
    rockets: Vec<(f64, f64, f64, f64)>,
    sparks: Vec<(f64, f64, f64, f64, f64, f64)>,
    next: f64,
    time: f64,
    last_time: f64,
}
impl Default for FireworksEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0xEEEE_FFFF),
            rockets: Vec::new(),
            sparks: Vec::new(),
            next: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for FireworksEffect {
    fn id(&self) -> &str {
        "cel-fireworks"
    }
    fn name(&self) -> &str {
        "Fireworks"
    }
    fn category(&self) -> &str {
        EffectCategory::CELEBRATIONS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.rockets.clear();
            self.sparks.clear();
            self.next = 0.0;
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.time += dt;
        if self.time >= self.next {
            self.rockets.push((
                1.5 + self.rng.next_f64() * (KeyGeometry::width() - 3.0),
                KeyGeometry::height() + 0.3,
                -(6.0 + self.rng.next_f64() * 2.0),
                self.rng.next_f64() * 360.0,
            ));
            self.next = self.time + 0.7 + self.rng.next_f64() * 0.7;
        }
        let mut i = self.rockets.len();
        while i > 0 {
            i -= 1;
            self.rockets[i].1 += self.rockets[i].2 * dt;
            self.rockets[i].2 += 5.5 * dt;
            let (rx, ry, rvy, rhue) = self.rockets[i];
            if rvy >= -1.0 || ry < 0.8 {
                for k in 0..14 {
                    let a = k as f64 * TAU / 14.0 + self.rng.next_f64() * 0.3;
                    let spd = 3.0 + self.rng.next_f64() * 1.5;
                    self.sparks.push((
                        rx,
                        ry,
                        a.cos() * spd,
                        a.sin() * spd * 0.7,
                        0.0,
                        rhue + self.rng.next_f64() * 30.0,
                    ));
                }
                self.rockets.swap_remove(i);
            }
        }
        let drag = (-dt * 2.0).exp();
        for s in &mut self.sparks {
            s.0 += s.2 * dt;
            s.1 += s.3 * dt;
            s.2 *= drag;
            s.3 = s.3 * drag + 2.5 * dt;
            s.4 += dt;
        }
        self.sparks.retain(|s| s.4 <= 1.5);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = Rgb::new(2, 2, 10);
            for &(rx, ry, _, _) in &self.rockets {
                let lvl = 1.0 - Shaping::to_segment(x, y, rx, ry, rx, ry + 0.9) / 0.45;
                if lvl > 0.0 {
                    color = EffectMath::max(color, rgb_scale(Rgb::new(255, 210, 150), lvl * 0.8));
                }
            }
            for &(sx, sy, _, _, age, hue) in &self.sparks {
                let grow = (age / 0.15).min(1.0);
                let fade = 1.0 - age / 1.5;
                let lvl =
                    (1.0 - ((x - sx).powi(2) + (y - sy).powi(2)).sqrt() / 0.6) * grow * fade * fade;
                if lvl > 0.0 {
                    color = EffectMath::max(color, rgb_scale(rgb_from_hsv(hue, 0.85, 1.0), lvl));
                }
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct FestiveLightsEffect;
impl Effect for FestiveLightsEffect {
    fn id(&self) -> &str {
        "cel-festive-lights"
    }
    fn name(&self) -> &str {
        "Festive lights"
    }
    fn category(&self) -> &str {
        EffectCategory::CELEBRATIONS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const BULBS: &[Rgb] = &[
            Rgb::new(255, 20, 20),
            Rgb::new(20, 220, 40),
            Rgb::new(255, 180, 20),
            Rgb::new(30, 90, 255),
            Rgb::new(255, 60, 200),
        ];
        for &cell in KeyGeometry::cells() {
            let idx = ((KeyGeometry::x(cell) * 1.2).round() as i32 + KeyGrid::row(cell) as i32)
                .rem_euclid(BULBS.len() as i32) as usize;
            let twinkle = 0.45
                + 0.55
                    * Shaping::wave(
                        ctx.time * (1.2 + Shaping::hash(cell as i32) * 1.4)
                            + Shaping::hash(cell as i32 + 3) * 20.0,
                    )
                    .powi(2);
            frame.set(cell, rgb_scale(BULBS[idx], twinkle));
        }
    }
}

#[derive(Debug, Default)]
pub struct DiyasEffect;
impl Effect for DiyasEffect {
    fn id(&self) -> &str {
        "cel-diyas"
    }
    fn name(&self) -> &str {
        "Diyas"
    }
    fn category(&self) -> &str {
        EffectCategory::CELEBRATIONS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let flame = Rgb::new(255, 140, 20);
        for &cell in KeyGeometry::cells() {
            let lamp = (KeyGrid::column(cell) + KeyGrid::row(cell) * 2).is_multiple_of(3)
                && Shaping::hash(cell as i32 + 61) > 0.25;
            if !lamp {
                frame.set(
                    cell,
                    rgb_lerp(
                        Rgb::new(28, 4, 22),
                        flame,
                        0.15 * EffectMath::noise(KeyGeometry::x(cell) * 0.6, ctx.time * 0.5),
                    ),
                );
            } else {
                let flicker = 0.7
                    + 0.2 * EffectMath::noise(cell as f64 * 2.3, ctx.time * 3.0)
                    + 0.1 * EffectMath::noise(cell as f64 * 5.1, ctx.time * 7.0);
                frame.set(
                    cell,
                    rgb_scale(
                        rgb_lerp(flame, Rgb::new(255, 220, 120), flicker - 0.6),
                        flicker,
                    ),
                );
            }
        }
    }
}

#[derive(Debug)]
pub struct ColourFestivalEffect {
    rng: Rng,
    keys: [Rgb; FRAME_CELL_COUNT],
    puffs: Vec<(f64, f64, f64, Rgb)>,
    next: f64,
    time: f64,
    last_time: f64,
}
impl Default for ColourFestivalEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x1234_5678),
            keys: [RGB_BLACK; FRAME_CELL_COUNT],
            puffs: Vec::new(),
            next: 0.0,
            time: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for ColourFestivalEffect {
    fn id(&self) -> &str {
        "cel-colour-festival"
    }
    fn name(&self) -> &str {
        "Colour festival"
    }
    fn category(&self) -> &str {
        EffectCategory::CELEBRATIONS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const POWDERS: &[Rgb] = &[
            Rgb::new(255, 20, 140),
            Rgb::new(40, 220, 60),
            Rgb::new(255, 220, 0),
            Rgb::new(30, 120, 255),
            Rgb::new(255, 100, 0),
            Rgb::new(170, 40, 255),
        ];
        if ctx.time < self.last_time {
            self.keys = [RGB_BLACK; FRAME_CELL_COUNT];
            self.puffs.clear();
            self.next = 0.0;
            self.time = 0.0;
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        self.time += dt;
        if self.time >= self.next {
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(self.rng.next_f64() * 360.0, 1.0, 1.0)
            } else {
                POWDERS[self.rng.next_usize(POWDERS.len())]
            };
            self.puffs.push((
                self.rng.next_f64() * KeyGeometry::width(),
                self.rng.next_f64() * KeyGeometry::height(),
                0.0,
                c,
            ));
            self.next = self.time + 0.45 + self.rng.next_f64() * 0.5;
        }
        for p in &mut self.puffs {
            p.2 += dt;
        }
        self.puffs.retain(|p| p.2 <= 1.2);
        let fade = (-dt * 0.25).exp();
        for &cell in KeyGeometry::cells() {
            let mut color = rgb_scale(self.keys[cell], fade);
            for &(px, py, age, pc) in &self.puffs {
                let radius = 0.6 + 2.6 * (age / 1.2).max(0.0).sqrt();
                let cover =
                    Shaping::smooth(radius, radius * 0.4, KeyGeometry::distance(cell, px, py))
                        * dt
                        * 3.0;
                color = rgb_lerp(color, pc, cover);
            }
            self.keys[cell] = color;
            frame.set(cell, color);
        }
    }
}

#[derive(Debug, Default)]
pub struct CandyCaneEffect;
impl Effect for CandyCaneEffect {
    fn id(&self) -> &str {
        "cel-candy-cane"
    }
    fn name(&self) -> &str {
        "Candy cane"
    }
    fn category(&self) -> &str {
        EffectCategory::CELEBRATIONS
    }
    fn direction_flags(&self) -> u32 {
        crate::effects::DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let dir_sign = if ctx.settings.direction == 0 { -1.0 } else { 1.0 };
        for &cell in KeyGeometry::cells() {
            let s = (KeyGeometry::x(cell) * 0.55 - KeyGeometry::y(cell) * 0.9) * 0.4
                - dir_sign * ctx.time * 0.5;
            let stripe = Shaping::smooth(0.42, 0.58, Shaping::wave(TAU * s));
            let u = KeyGeometry::u(cell);
            frame.set(cell, rgb_lerp(ctx.primary(u), ctx.secondary(u), stripe));
        }
    }
}

#[derive(Debug)]
pub struct HeartsEffect {
    rng: Rng,
    hearts: Vec<(f64, f64, f64, f64, f64)>,
    spawn: f64,
    last_time: f64,
}
impl Default for HeartsEffect {
    fn default() -> Self {
        Self {
            rng: Rng::new(0x2345_6789),
            hearts: Vec::new(),
            spawn: 0.0,
            last_time: 0.0,
        }
    }
}
impl Effect for HeartsEffect {
    fn id(&self) -> &str {
        "cel-hearts"
    }
    fn name(&self) -> &str {
        "Hearts"
    }
    fn category(&self) -> &str {
        EffectCategory::CELEBRATIONS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if ctx.time < self.last_time {
            self.hearts.clear();
        }
        self.last_time = ctx.time;
        let dt = clamped_dt(ctx);
        if self.hearts.is_empty() {
            self.spawn = 1.0;
        }
        self.spawn += dt * 0.9;
        while self.spawn >= 1.0 {
            self.spawn -= 1.0;
            self.hearts.push((
                1.5 + self.rng.next_f64() * (KeyGeometry::width() - 3.0),
                KeyGeometry::height() + 1.5,
                1.2 + self.rng.next_f64() * 0.6,
                0.8 + self.rng.next_f64() * 0.5,
                330.0 + self.rng.next_f64() * 40.0,
            ));
        }
        for h in &mut self.hearts {
            h.1 -= h.3 * dt;
        }
        self.hearts.retain(|h| h.1 >= -2.0);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mut color = if ctx.settings.auto_color {
                Rgb::new(25, 0, 10)
            } else {
                rgb_scale(ctx.settings.color2, 0.1)
            };
            for &(hx0, hy0, size, _, hue) in &self.hearts {
                let hx = (x - hx0) / size;
                let hy = -(y - hy0) / size * 1.25;
                let f = (hx * hx + hy * hy - 1.0).powi(3) - hx * hx * hy * hy * hy;
                let inside = Shaping::smooth(0.25, -0.25, f);
                if inside <= 0.0 {
                    continue;
                }
                let tint = if ctx.settings.auto_color {
                    rgb_from_hsv(hue, 0.85, 1.0)
                } else {
                    rgb_lerp(
                        ctx.settings.color,
                        ctx.settings.color2,
                        (hue - 330.0) / 40.0 * 0.45,
                    )
                };
                color = EffectMath::max(color, rgb_scale(tint, inside));
            }
            frame.set(cell, color);
        }
    }
}

// ── Handy (6) ─────────────────────────────────────────────────────────────────

fn label_cells(labels: &[&str]) -> Vec<usize> {
    labels
        .iter()
        .filter_map(|l| KeyMap::find(l).map(|k| k.cell))
        .collect()
}

#[derive(Debug, Default)]
pub struct ClockEffect;
impl Effect for ClockEffect {
    fn id(&self) -> &str {
        "hnd-clock"
    }
    fn name(&self) -> &str {
        "Clock"
    }
    fn category(&self) -> &str {
        EffectCategory::HANDY
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        type ClockCells = (Vec<usize>, Vec<usize>, Vec<usize>, Option<usize>);
        static DATA: OnceLock<ClockCells> = OnceLock::new();
        let (hours, mins, secs, esc) = DATA.get_or_init(|| {
            (
                label_cells(&[
                    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
                ]),
                label_cells(&["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="]),
                label_cells(&["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]"]),
                KeyMap::find("Esc").map(|k| k.cell),
            )
        });
        let secs_day = ctx.real_time.max(0.0).rem_euclid(86_400.0);
        let h24 = (secs_day / 3600.0) as usize;
        let min = ((secs_day % 3600.0) / 60.0) as usize;
        let sec = secs_day % 60.0;
        let hour = if h24.is_multiple_of(12) { 12 } else { h24 % 12 };
        let bg = rgb_scale(ctx.secondary(0.5), 0.03);
        for &cell in KeyGeometry::cells() {
            frame.set(cell, bg);
        }
        for (i, &c) in hours.iter().take(hour).enumerate() {
            frame.set(
                c,
                rgb_scale(
                    ctx.primary(i as f64 / 12.0),
                    if i == hour - 1 { 1.0 } else { 0.45 },
                ),
            );
        }
        let fives = min as f64 / 5.0 + sec / 300.0;
        for (i, &c) in mins.iter().enumerate() {
            frame.set(
                c,
                rgb_scale(
                    ctx.secondary(i as f64 / 12.0),
                    (fives - i as f64).clamp(0.0, 1.0) * 0.9,
                ),
            );
        }
        let s_pos = sec / 5.0;
        for (i, &c) in secs.iter().enumerate() {
            frame.set(
                c,
                rgb_scale(
                    RGB_WHITE,
                    0.6 * (1.0 - (s_pos - i as f64 - 0.5).abs()).max(0.0),
                ),
            );
        }
        if h24 >= 12
            && let Some(e) = *esc
        {
            frame.set(e, rgb_scale(ctx.secondary(0.0), 0.6));
        }
    }
}

#[derive(Debug, Default)]
pub struct GamingKeysEffect;
impl Effect for GamingKeysEffect {
    fn id(&self) -> &str {
        "hnd-gaming"
    }
    fn name(&self) -> &str {
        "Gaming keys"
    }
    fn category(&self) -> &str {
        EffectCategory::HANDY
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        static SETS: OnceLock<([bool; FRAME_CELL_COUNT], [bool; FRAME_CELL_COUNT])> =
            OnceLock::new();
        let (movement, actions) = SETS.get_or_init(|| {
            let mut m = [false; FRAME_CELL_COUNT];
            let mut a = [false; FRAME_CELL_COUNT];
            for c in label_cells(&["W", "A", "S", "D"]) {
                m[c] = true;
            }
            for c in label_cells(&[
                "Q", "E", "R", "F", "C", "Space", "Shift", "Ctrl", "Tab", "Esc", "Alt", "1", "2",
                "3", "4", "5", "Up", "Down", "Left", "Right", "G", "V", "Z", "X",
            ]) {
                a[c] = true;
            }
            (m, a)
        });
        for &cell in KeyGeometry::cells() {
            let c = if movement[cell] {
                rgb_scale(
                    ctx.secondary(0.5),
                    0.85 + 0.15 * Shaping::wave(ctx.time * 2.0),
                )
            } else if actions[cell] {
                ctx.primary(KeyGeometry::u(cell))
            } else {
                rgb_scale(ctx.primary(KeyGeometry::u(cell)), 0.06)
            };
            frame.set(cell, c);
        }
    }
}

#[derive(Debug, Default)]
pub struct TypingGuideEffect;
impl Effect for TypingGuideEffect {
    fn id(&self) -> &str {
        "hnd-typing-guide"
    }
    fn name(&self) -> &str {
        "Typing guide"
    }
    fn category(&self) -> &str {
        EffectCategory::HANDY
    }
    fn render(&mut self, frame: &mut Frame, _ctx: &mut EffectContext<'_>) {
        const COLOURS: &[Rgb] = &[
            Rgb::new(255, 60, 60),
            Rgb::new(255, 150, 0),
            Rgb::new(240, 220, 0),
            Rgb::new(60, 220, 60),
            Rgb::new(0, 200, 200),
            Rgb::new(40, 120, 255),
            Rgb::new(150, 70, 255),
            Rgb::new(255, 60, 200),
            Rgb::new(200, 200, 200),
        ];
        static DATA: OnceLock<(
            [i8; FRAME_CELL_COUNT],
            [bool; FRAME_CELL_COUNT],
            [bool; FRAME_CELL_COUNT],
        )> = OnceLock::new();
        let (finger_of, home, bumps) = DATA.get_or_init(|| {
            let groups: &[&[&str]] = &[
                &[
                    "`", "1", "Q", "A", "Z", "Tab", "Caps", "Shift", "Ctrl", "Esc",
                ],
                &["2", "W", "S", "X"],
                &["3", "E", "D", "C"],
                &["4", "5", "R", "T", "F", "G", "V", "B"],
                &["6", "7", "Y", "U", "H", "J", "N", "M"],
                &["8", "I", "K", ","],
                &["9", "O", "L", "."],
                &[
                    "0", "-", "=", "P", "[", "]", "\\", ";", "'", "/", "Enter", "RShift", "Bksp",
                ],
                &["Space"],
            ];
            let mut f = [-1i8; FRAME_CELL_COUNT];
            for (idx, g) in groups.iter().enumerate() {
                for c in label_cells(g) {
                    f[c] = idx as i8;
                }
            }
            let mut h = [false; FRAME_CELL_COUNT];
            for c in label_cells(&["A", "S", "D", "F", "J", "K", "L", ";"]) {
                h[c] = true;
            }
            let mut b = [false; FRAME_CELL_COUNT];
            for c in label_cells(&["F", "J"]) {
                b[c] = true;
            }
            (f, h, b)
        });
        for &cell in KeyGeometry::cells() {
            let fi = finger_of[cell];
            if fi < 0 {
                frame.set(cell, RGB_BLACK);
                continue;
            }
            let col = COLOURS[fi as usize];
            frame.set(
                cell,
                if bumps[cell] {
                    rgb_lerp(col, RGB_WHITE, 0.45)
                } else {
                    rgb_scale(col, if home[cell] { 1.0 } else { 0.3 })
                },
            );
        }
    }
}

#[derive(Debug)]
pub struct FocusTimerEffect {
    start: Option<f64>,
    last: f64,
}
impl Default for FocusTimerEffect {
    fn default() -> Self {
        Self {
            start: None,
            last: 0.0,
        }
    }
}
impl Effect for FocusTimerEffect {
    fn id(&self) -> &str {
        "hnd-focus"
    }
    fn name(&self) -> &str {
        "Focus timer"
    }
    fn category(&self) -> &str {
        EffectCategory::HANDY
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        static BAR: OnceLock<Vec<usize>> = OnceLock::new();
        let bar = BAR.get_or_init(|| {
            label_cells(&[
                "`", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "=",
            ])
        });
        if self.start.is_none() || ctx.real_time < self.last {
            self.start = Some(ctx.real_time);
        }
        self.last = ctx.real_time;
        let t = (ctx.real_time - self.start.unwrap_or(0.0)).rem_euclid(30.0 * 60.0);
        let working = t < 25.0 * 60.0;
        let progress = if working {
            t / (25.0 * 60.0)
        } else {
            (t - 25.0 * 60.0) / (5.0 * 60.0)
        };
        let since = if working { t } else { t - 25.0 * 60.0 };
        let color = if working {
            ctx.primary(0.5)
        } else {
            Rgb::new(60, 220, 90)
        };
        let greet = if since < 4.0 {
            (PI * since / 4.0).sin()
        } else {
            0.0
        };
        let bg = rgb_scale(color, 0.05 + 0.35 * greet);
        for &cell in KeyGeometry::cells() {
            frame.set(cell, bg);
        }
        let filled = progress * bar.len() as f64;
        for (i, &c) in bar.iter().enumerate() {
            frame.set(
                c,
                rgb_scale(color, 0.12 + 0.88 * (filled - i as f64).clamp(0.0, 1.0)),
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct ShortcutKeysEffect;
impl Effect for ShortcutKeysEffect {
    fn id(&self) -> &str {
        "hnd-shortcuts"
    }
    fn name(&self) -> &str {
        "Shortcut keys"
    }
    fn category(&self) -> &str {
        EffectCategory::HANDY
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        static SETS: OnceLock<([bool; FRAME_CELL_COUNT], [bool; FRAME_CELL_COUNT])> =
            OnceLock::new();
        let (mods, letters) = SETS.get_or_init(|| {
            let mut m = [false; FRAME_CELL_COUNT];
            let mut l = [false; FRAME_CELL_COUNT];
            for c in label_cells(&[
                "Ctrl", "RCtrl", "Alt", "AltGr", "Shift", "RShift", "Win", "Fn", "Tab", "Esc",
                "Enter", "Bksp", "Del",
            ]) {
                m[c] = true;
            }
            for c in label_cells(&[
                "C", "V", "X", "Z", "Y", "A", "S", "F", "T", "W", "N", "P", "R",
            ]) {
                l[c] = true;
            }
            (m, l)
        });
        for &cell in KeyGeometry::cells() {
            let u = KeyGeometry::u(cell);
            frame.set(
                cell,
                if mods[cell] {
                    ctx.primary(u)
                } else if letters[cell] {
                    ctx.secondary(u)
                } else {
                    rgb_scale(ctx.primary(u), 0.04)
                },
            );
        }
    }
}

#[derive(Debug, Default)]
pub struct NightLightEffect;
impl Effect for NightLightEffect {
    fn id(&self) -> &str {
        "hnd-night-light"
    }
    fn name(&self) -> &str {
        "Night light"
    }
    fn category(&self) -> &str {
        EffectCategory::HANDY
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            frame.set(cell, rgb_scale(ctx.primary(KeyGeometry::u(cell)), 0.28));
        }
    }
}

// ── Music (12) ────────────────────────────────────────────────────────────────

#[inline]
fn band_at(bands: &[f32], pos: f64) -> f64 {
    if bands.len() < 2 {
        return bands.first().copied().unwrap_or(0.0) as f64;
    }
    let f = pos.clamp(0.0, 1.0) * (bands.len() - 1) as f64;
    let i = (f as usize).min(bands.len() - 2);
    let a = bands[i] as f64;
    let b = bands[i + 1] as f64;
    a + (b - a) * (f - i as f64)
}

#[derive(Debug)]
struct MusicState {
    rng: Rng,
    beats: BeatDetector,
    smooth_level: f64,
    smooth_bass: f64,
    bands: Vec<f32>,
    last_time: f64,
}
impl MusicState {
    fn new(seed: u64, band_count: usize) -> Self {
        Self {
            rng: Rng::new(seed),
            beats: BeatDetector::new(),
            smooth_level: 0.0,
            smooth_bass: 0.0,
            bands: vec![0.0; band_count],
            last_time: 0.0,
        }
    }
    fn step(&mut self, ctx: &mut EffectContext<'_>) -> Option<(bool, f64, f64)> {
        let mut reset = false;
        if ctx.time < self.last_time {
            self.beats.reset();
            self.smooth_level = 0.0;
            self.smooth_bass = 0.0;
            reset = true;
        }
        self.last_time = ctx.time;
        let real = ctx.delta_time.clamp(0.0, 0.1);
        let dt = clamped_dt(ctx);
        let audio = ctx.audio.as_deref_mut()?;
        audio.copy_bands(&mut self.bands);
        let lvl = audio.level() as f64;
        let bass = audio.bass() as f64;
        self.smooth_level += (lvl - self.smooth_level) * (1.0 - (-real / 0.35).exp());
        self.smooth_bass += (bass - self.smooth_bass) * (1.0 - (-real / 0.08).exp());
        let beat = self.beats.update(bass, real);
        let _ = reset;
        Some((beat, dt, real))
    }
}

#[derive(Debug)]
pub struct VuMeterEffect {
    ms: MusicState,
    peak: f64,
}
impl Default for VuMeterEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(1, 16),
            peak: 0.0,
        }
    }
}
impl Effect for VuMeterEffect {
    fn id(&self) -> &str {
        "mus-vu"
    }
    fn name(&self) -> &str {
        "VU meter"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        const STOPS: &[Rgb] = &[
            Rgb::new(0, 220, 60),
            Rgb::new(255, 220, 0),
            Rgb::new(255, 30, 0),
        ];
        let Some((_, _, real)) = self.ms.step(ctx) else {
            return;
        };
        let level = (self.ms.smooth_bass * 0.6 + self.ms.smooth_level * 0.6).clamp(0.0, 1.0);
        self.peak = level.max(self.peak - real * 0.4);
        let half = KeyGeometry::width() / 2.0;
        for &cell in KeyGeometry::cells() {
            let from = (KeyGeometry::x(cell) - half).abs() / half;
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(from * 240.0 + ctx.time * 30.0, 1.0, 1.0)
            } else {
                Shaping::palette(from, STOPS)
            };
            let lit = Shaping::smooth(level + 0.03, level - 0.03, from);
            let mark = Shaping::glow(from - self.peak, 0.04);
            frame.set(
                cell,
                EffectMath::max(rgb_scale(c, lit), rgb_scale(RGB_WHITE, mark * 0.8)),
            );
        }
    }
}

#[derive(Debug)]
pub struct MirroredSpectrumEffect {
    ms: MusicState,
}
impl Default for MirroredSpectrumEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(2, 16),
        }
    }
}
impl Effect for MirroredSpectrumEffect {
    fn id(&self) -> &str {
        "mus-mirror"
    }
    fn name(&self) -> &str {
        "Mirrored spectrum"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if self.ms.step(ctx).is_none() {
            return;
        }
        let middle = KeyGeometry::height() / 2.0;
        for &cell in KeyGeometry::cells() {
            let u = KeyGeometry::u(cell);
            let h = band_at(&self.ms.bands, u) * middle * 1.15;
            let from = (KeyGeometry::y(cell) - middle).abs();
            frame.set(
                cell,
                rgb_scale(
                    ctx.blend(from / middle, u),
                    (h - from + 0.5).clamp(0.0, 1.0),
                ),
            );
        }
    }
}

#[derive(Debug)]
pub struct SpectrogramEffect {
    ms: MusicState,
    history: [[f64; KeyGrid::ROWS]; KeyGrid::COLUMNS],
    clock: f64,
}
impl Default for SpectrogramEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(3, KeyGrid::COLUMNS),
            history: [[0.0; KeyGrid::ROWS]; KeyGrid::COLUMNS],
            clock: 0.0,
        }
    }
}
impl Effect for SpectrogramEffect {
    fn id(&self) -> &str {
        "mus-spectrogram"
    }
    fn name(&self) -> &str {
        "Spectrogram"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some((_, _, real)) = self.ms.step(ctx) else {
            return;
        };
        self.clock += real;
        while self.clock >= 0.06 {
            self.clock -= 0.06;
            for c in 0..KeyGrid::COLUMNS {
                for r in (1..KeyGrid::ROWS).rev() {
                    self.history[c][r] = self.history[c][r - 1];
                }
                self.history[c][0] = self.ms.bands[c] as f64;
            }
        }
        for &cell in KeyGeometry::cells() {
            let v = self.history[KeyGrid::column(cell)][KeyGrid::row(cell)];
            frame.set(
                cell,
                if ctx.settings.auto_color {
                    rgb_scale(
                        rgb_from_hsv(240.0 - v * 240.0, 1.0, 1.0),
                        (v * 1.5).min(1.0),
                    )
                } else {
                    EffectMath::fire(v * 1.1)
                },
            );
        }
    }
}

#[derive(Debug)]
pub struct BeatRingsEffect {
    ms: MusicState,
    rings: Vec<(f64, f64)>,
    time: f64,
    hue: f64,
}
impl Default for BeatRingsEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(4, 16),
            rings: Vec::new(),
            time: 0.0,
            hue: 0.0,
        }
    }
}
impl Effect for BeatRingsEffect {
    fn id(&self) -> &str {
        "mus-beat-rings"
    }
    fn name(&self) -> &str {
        "Beat rings"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some((beat, _, real)) = self.ms.step(ctx) else {
            return;
        };
        self.time += real;
        if beat {
            self.rings.push((self.time, self.hue));
            self.hue += 47.0;
        }
        let t = self.time;
        self.rings.retain(|r| t - r.0 <= 1.2);
        let cx = KeyGeometry::width() / 2.0;
        let cy = KeyGeometry::height() / 2.0;
        for &cell in KeyGeometry::cells() {
            let d = ((KeyGeometry::x(cell) - cx).powi(2)
                + ((KeyGeometry::y(cell) - cy) * 1.6).powi(2))
            .sqrt();
            let mut color = rgb_scale(ctx.primary(0.5), 0.05 + 0.1 * self.ms.smooth_level);
            for &(start, h) in &self.rings {
                let age = t - start;
                let ring = Shaping::glow(d - age * 9.0, 0.9) * (1.0 - age / 1.2);
                let tint = if ctx.settings.auto_color {
                    rgb_from_hsv(h, 1.0, 1.0)
                } else if ((h / 47.0) as i32) % 2 == 0 {
                    ctx.settings.color
                } else {
                    ctx.settings.color2
                };
                color = EffectMath::max(color, rgb_scale(tint, ring));
            }
            frame.set(cell, color);
        }
    }
}

#[derive(Debug)]
pub struct MusicFireEffect {
    ms: MusicState,
    time: f64,
}
impl Default for MusicFireEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(5, 16),
            time: 0.0,
        }
    }
}
impl Effect for MusicFireEffect {
    fn id(&self) -> &str {
        "mus-fire"
    }
    fn name(&self) -> &str {
        "Music fire"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some((_, dt, _)) = self.ms.step(ctx) else {
            return;
        };
        self.time += dt;
        for &cell in KeyGeometry::cells() {
            let u = KeyGeometry::u(cell);
            let v = KeyGeometry::v(cell);
            let reach = 0.25
                + 0.75
                    * (band_at(&self.ms.bands, u) * 0.6 + self.ms.smooth_level * 0.5)
                        .clamp(0.0, 1.0);
            let flicker = EffectMath::noise(
                KeyGeometry::x(cell) * 0.7,
                KeyGeometry::y(cell) * 0.9 + self.time * 3.2,
            );
            let heat = ((v - (1.0 - reach)) / reach).clamp(0.0, 1.0) * (0.6 + 0.7 * flicker);
            frame.set(
                cell,
                if ctx.settings.auto_color {
                    rgb_scale(rgb_from_hsv(260.0 + heat * 100.0, 1.0, 1.0), heat.min(1.0))
                } else {
                    EffectMath::fire(heat)
                },
            );
        }
    }
}

#[derive(Debug)]
pub struct BassWaveEffect {
    ms: MusicState,
    time: f64,
}
impl Default for BassWaveEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(6, 16),
            time: 0.0,
        }
    }
}
impl Effect for BassWaveEffect {
    fn id(&self) -> &str {
        "mus-bass-wave"
    }
    fn name(&self) -> &str {
        "Bass wave"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some((_, dt, _)) = self.ms.step(ctx) else {
            return;
        };
        self.time += dt;
        let bass = self.ms.smooth_bass;
        let amp = 0.3 + 2.4 * bass;
        let cy = KeyGeometry::height() / 2.0;
        for &cell in KeyGeometry::cells() {
            let u = KeyGeometry::u(cell);
            let curve = cy + amp * (KeyGeometry::x(cell) * 0.55 - self.time * 3.0).sin();
            let lvl = Shaping::glow(KeyGeometry::y(cell) - curve, 0.55 + 0.3 * bass);
            frame.set(
                cell,
                EffectMath::max(
                    rgb_scale(ctx.secondary(u), 0.04),
                    rgb_scale(ctx.blend(bass, u), lvl),
                ),
            );
        }
    }
}

#[derive(Debug)]
pub struct TrebleSparkleEffect {
    ms: MusicState,
    sparks: Vec<(usize, f64, f64)>,
    time: f64,
    debt: f64,
}
impl Default for TrebleSparkleEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(7, 16),
            sparks: Vec::new(),
            time: 0.0,
            debt: 0.0,
        }
    }
}
impl Effect for TrebleSparkleEffect {
    fn id(&self) -> &str {
        "mus-treble-sparkle"
    }
    fn name(&self) -> &str {
        "Treble sparkle"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some((_, _, real)) = self.ms.step(ctx) else {
            return;
        };
        self.time += real;
        let start = self.ms.bands.len() * 2 / 3;
        let cnt = (self.ms.bands.len() - start).max(1) as f64;
        let treble: f64 = self.ms.bands[start..]
            .iter()
            .map(|&v| v as f64)
            .sum::<f64>()
            / cnt;
        let keys = KeyGeometry::cells();
        self.debt += real * treble * 90.0;
        while self.debt >= 1.0 && !keys.is_empty() {
            self.debt -= 1.0;
            self.sparks.push((
                keys[self.ms.rng.next_usize(keys.len())],
                self.time,
                self.ms.rng.next_f64() * 360.0,
            ));
        }
        let t = self.time;
        self.sparks.retain(|s| t - s.1 <= 0.5);
        if self.sparks.len() > 80 {
            self.sparks.drain(0..self.sparks.len() - 80);
        }
        for &cell in keys {
            frame.set(cell, rgb_scale(ctx.primary(KeyGeometry::u(cell)), 0.07));
        }
        for &(cell, st, hue) in &self.sparks {
            let age = (t - st) / 0.5;
            let lvl = if age < 0.15 {
                age / 0.15
            } else {
                1.0 - (age - 0.15) / 0.85
            };
            let tint = if ctx.settings.auto_color {
                rgb_from_hsv(hue, 1.0, 1.0)
            } else {
                rgb_lerp(ctx.settings.color2, RGB_WHITE, 0.4)
            };
            let cur = frame.get(cell);
            frame.set(cell, EffectMath::max(cur, rgb_scale(tint, lvl)));
        }
    }
}

#[derive(Debug)]
pub struct DiscoFloorEffect {
    ms: MusicState,
    from: [Rgb; 21],
    to: [Rgb; 21],
    blend: f64,
}
impl Default for DiscoFloorEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(8, 16),
            from: [RGB_BLACK; 21],
            to: [RGB_BLACK; 21],
            blend: 1.0,
        }
    }
}
impl Effect for DiscoFloorEffect {
    fn id(&self) -> &str {
        "mus-disco"
    }
    fn name(&self) -> &str {
        "Disco floor"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some((beat, _, real)) = self.ms.step(ctx) else {
            return;
        };
        if beat || self.to[0] == RGB_BLACK {
            for i in 0..21 {
                self.from[i] = rgb_lerp(self.from[i], self.to[i], self.blend);
                self.to[i] = if ctx.settings.auto_color || self.ms.rng.next_f64() < 0.5 {
                    rgb_from_hsv(self.ms.rng.next_f64() * 360.0, 0.9, 1.0)
                } else if self.ms.rng.next_usize(2) == 0 {
                    ctx.settings.color
                } else {
                    ctx.settings.color2
                };
            }
            self.blend = 0.0;
        }
        self.blend = (self.blend + real / 0.25).min(1.0);
        for &cell in KeyGeometry::cells() {
            let tx = ((KeyGeometry::u(cell) * 7.0) as usize).min(6);
            let ty = ((KeyGeometry::v(cell) * 3.0) as usize).min(2);
            let idx = ty * 7 + tx;
            frame.set(
                cell,
                rgb_scale(
                    rgb_lerp(self.from[idx], self.to[idx], self.blend),
                    0.55 + 0.35 * self.ms.smooth_level,
                ),
            );
        }
    }
}

#[derive(Debug)]
pub struct MusicAuroraEffect {
    ms: MusicState,
    phase: f64,
}
impl Default for MusicAuroraEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(9, 16),
            phase: 0.0,
        }
    }
}
impl Effect for MusicAuroraEffect {
    fn id(&self) -> &str {
        "mus-aurora"
    }
    fn name(&self) -> &str {
        "Music aurora"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some((_, dt, _)) = self.ms.step(ctx) else {
            return;
        };
        self.phase += dt * (0.4 + 2.2 * self.ms.smooth_level);
        for &cell in KeyGeometry::cells() {
            let x = KeyGeometry::x(cell);
            let y = KeyGeometry::y(cell);
            let mix = EffectMath::noise(x * 0.22 + self.phase * 0.35, y * 0.3 - self.phase * 0.15);
            let glow = (0.2 + 0.8 * EffectMath::noise(x * 0.4 - self.phase * 0.5, y * 0.5 + 17.0))
                * (0.3 + 0.7 * self.ms.smooth_level);
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(120.0 + mix * 200.0, 1.0, 1.0)
            } else {
                ctx.palette(mix)
            };
            frame.set(cell, rgb_scale(c, (glow * 1.3).min(1.0)));
        }
    }
}

#[derive(Debug)]
pub struct MoodColourEffect {
    ms: MusicState,
    hue: f64,
    time: f64,
}
impl Default for MoodColourEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(10, 16),
            hue: 200.0,
            time: 0.0,
        }
    }
}
impl Effect for MoodColourEffect {
    fn id(&self) -> &str {
        "mus-mood"
    }
    fn name(&self) -> &str {
        "Mood colour"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some((_, _, real)) = self.ms.step(ctx) else {
            return;
        };
        self.time += real;
        let (mut sum, mut weighted) = (0.0_f64, 0.0_f64);
        for (i, &b) in self.ms.bands.iter().enumerate() {
            sum += b as f64;
            weighted += b as f64 * i as f64;
        }
        let centre = if sum > 0.01 {
            weighted / sum / (self.ms.bands.len().saturating_sub(1).max(1)) as f64
        } else {
            0.5
        };
        self.hue += (10.0 + centre * 250.0 - self.hue) * (1.0 - (-real / 0.8).exp());
        for &cell in KeyGeometry::cells() {
            frame.set(
                cell,
                rgb_scale(
                    rgb_from_hsv(
                        self.hue
                            + (KeyGeometry::u(cell) - 0.5) * 40.0
                            + (self.time * 0.5).sin() * 10.0,
                        1.0,
                        1.0,
                    ),
                    0.3 + 0.7 * self.ms.smooth_level,
                ),
            );
        }
    }
}

#[derive(Debug)]
pub struct RowEqualiserEffect {
    ms: MusicState,
}
impl Default for RowEqualiserEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(11, KeyGrid::ROWS),
        }
    }
}
impl Effect for RowEqualiserEffect {
    fn id(&self) -> &str {
        "mus-row-eq"
    }
    fn name(&self) -> &str {
        "Row equaliser"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if self.ms.step(ctx).is_none() {
            return;
        }
        for &cell in KeyGeometry::cells() {
            let lvl = self.ms.bands[KeyGrid::ROWS - 1 - KeyGrid::row(cell)] as f64;
            let u = KeyGeometry::u(cell);
            frame.set(
                cell,
                rgb_scale(ctx.blend(u, u), Shaping::smooth(lvl + 0.04, lvl - 0.04, u)),
            );
        }
    }
}

#[derive(Debug)]
pub struct CircularSpectrumEffect {
    ms: MusicState,
}
impl Default for CircularSpectrumEffect {
    fn default() -> Self {
        Self {
            ms: MusicState::new(12, 16),
        }
    }
}
impl Effect for CircularSpectrumEffect {
    fn id(&self) -> &str {
        "mus-circle"
    }
    fn name(&self) -> &str {
        "Circular spectrum"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if self.ms.step(ctx).is_none() {
            return;
        }
        let cx = KeyGeometry::width() / 2.0;
        let cy = KeyGeometry::height() / 2.0;
        for &cell in KeyGeometry::cells() {
            let dx = KeyGeometry::x(cell) - cx;
            let dy = (KeyGeometry::y(cell) - cy) * 3.0;
            let r = (dx * dx + dy * dy).sqrt();
            let band = dy.atan2(dx.abs()).abs() / (PI / 2.0);
            let lit = (1.0 + band_at(&self.ms.bands, band) * 8.0 - r).clamp(0.0, 1.0);
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(band * 240.0 + ctx.time * 20.0, 1.0, 1.0)
            } else {
                ctx.blend(r / 9.0, band)
            };
            frame.set(cell, rgb_scale(c, lit));
        }
    }
}

// ── Typing Collection (12) ────────────────────────────────────────────────────

struct ColPress<T> {
    rng: Rng,
    active: Vec<(T, f64, f64)>,
    last_time: f64,
    lifetime: f64,
    max_active: usize,
}
impl<T> std::fmt::Debug for ColPress<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ColPress")
            .field("len", &self.active.len())
            .finish()
    }
}
impl<T> ColPress<T> {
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
                let d = spawn(cell, &mut self.rng);
                let h = self.rng.next_f64() * 360.0;
                self.active.push((d, now, h));
            }
        }
        let life = self.lifetime;
        self.active.retain(|(_, st, _)| now - *st <= life);
        if self.active.len() > self.max_active {
            let ex = self.active.len() - self.max_active;
            self.active.drain(0..ex);
        }
    }
}

#[derive(Debug)]
pub struct RainbowKeysEffect {
    p: ColPress<(usize, f64)>,
    hue: f64,
}
impl Default for RainbowKeysEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(101, 1.2, 40),
            hue: 0.0,
        }
    }
}
impl Effect for RainbowKeysEffect {
    fn id(&self) -> &str {
        "typ-rainbow"
    }
    fn name(&self) -> &str {
        "Rainbow keys"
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
        let mut h = self.hue;
        self.p.ingest(ctx, |cell, _| {
            h += 31.0;
            (cell, h)
        });
        self.hue = h;
        for &((cell, hue), start, _) in &self.p.active {
            let lvl = 1.0 - (ctx.time - start) / 1.2;
            light_max(frame, cell, rgb_from_hsv(hue, 1.0, 1.0), lvl * lvl);
        }
    }
}

#[derive(Debug)]
pub struct LightTrailEffect {
    p: ColPress<(f64, f64, f64, f64)>,
    last: Option<(f64, f64)>,
}
impl Default for LightTrailEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(102, 0.9, 24),
            last: None,
        }
    }
}
impl Effect for LightTrailEffect {
    fn id(&self) -> &str {
        "typ-trail"
    }
    fn name(&self) -> &str {
        "Light trail"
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
        let mut last = self.last;
        self.p.ingest(ctx, |cell, _| {
            let (x, y) = (KeyGeometry::x(cell), KeyGeometry::y(cell));
            let seg = match last {
                Some((lx, ly)) => (lx, ly, x, y),
                None => (x, y, x, y),
            };
            last = Some((x, y));
            seg
        });
        self.last = last;
        for &((x0, y0, x1, y1), start, hue) in &self.p.active {
            let fade = 1.0 - (ctx.time - start) / 0.9;
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let d =
                    Shaping::to_segment(KeyGeometry::x(cell), KeyGeometry::y(cell), x0, y0, x1, y1);
                light_max(frame, cell, color, (1.0 - d / 0.55) * fade);
            }
        }
    }
}

#[derive(Debug)]
pub struct ColumnBeamEffect {
    p: ColPress<(f64, f64)>,
}
impl Default for ColumnBeamEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(103, 0.7, 24),
        }
    }
}
impl Effect for ColumnBeamEffect {
    fn id(&self) -> &str {
        "typ-column"
    }
    fn name(&self) -> &str {
        "Column beam"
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
        self.p
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        for &((ax, ay), start, hue) in &self.p.active {
            let age = ctx.time - start;
            let front = ay - age * 16.0;
            let fade = 1.0 - age / 0.7;
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let x = KeyGeometry::x(cell);
                let y = KeyGeometry::y(cell);
                if (x - ax).abs() > 0.75 || y > ay + 0.2 || y < front - 0.3 {
                    continue;
                }
                let head = Shaping::glow(y - front, 0.6);
                light_max(
                    frame,
                    cell,
                    rgb_lerp(color, RGB_WHITE, head * 0.5),
                    (0.45 + 0.55 * head) * fade * (1.0 - (x - ax).abs() / 0.9),
                );
            }
        }
    }
}

#[derive(Debug)]
pub struct RowSweepEffect {
    p: ColPress<(f64, usize)>,
}
impl Default for RowSweepEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(104, 0.9, 24),
        }
    }
}
impl Effect for RowSweepEffect {
    fn id(&self) -> &str {
        "typ-row-sweep"
    }
    fn name(&self) -> &str {
        "Row sweep"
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
        self.p
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGrid::row(cell)));
        for &((ax, row), start, hue) in &self.p.active {
            let age = ctx.time - start;
            let fade = 1.0 - age / 0.9;
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                if KeyGrid::row(cell) != row {
                    continue;
                }
                let d = (KeyGeometry::x(cell) - ax).abs();
                let ring = (1.0 - (d - age * 18.0).abs() / 1.3).max(if d < 0.6 {
                    1.0 - age * 3.0
                } else {
                    0.0
                });
                light_max(frame, cell, color, ring * fade);
            }
        }
    }
}

type FireworkBurst = (f64, f64, [(f64, f64, f64); 9]);
#[derive(Debug)]
pub struct KeyFireworksEffect {
    p: ColPress<FireworkBurst>,
}
impl Default for KeyFireworksEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(105, 1.0, 12),
        }
    }
}
impl Effect for KeyFireworksEffect {
    fn id(&self) -> &str {
        "typ-fireworks"
    }
    fn name(&self) -> &str {
        "Key fireworks"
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
        self.p.ingest(ctx, |cell, rng| {
            let hue = rng.next_f64() * 360.0;
            let mut sparks = [(0.0, 0.0, 0.0); 9];
            for (i, slot) in sparks.iter_mut().enumerate() {
                let a = i as f64 * TAU / 9.0 + rng.next_f64() * 0.4;
                let spd = 3.0 + rng.next_f64() * 2.5;
                *slot = (
                    a.cos() * spd,
                    a.sin() * spd * 0.7 - 1.5,
                    hue + rng.next_f64() * 40.0,
                );
            }
            (KeyGeometry::x(cell), KeyGeometry::y(cell), sparks)
        });
        for ((bx, by, sparks), start, hue) in &self.p.active {
            let age = ctx.time - *start;
            let fade = 1.0 - age / 1.0;
            let color = ctx.accent(*hue);
            for &(vx, vy, sh) in sparks {
                let sx = bx + vx * age;
                let sy = by + vy * age + 4.0 * age * age;
                let tint = if ctx.settings.auto_color {
                    rgb_from_hsv(sh, 1.0, 1.0)
                } else {
                    rgb_lerp(color, rgb_from_hsv(sh, 1.0, 1.0), 0.3)
                };
                for &cell in KeyGeometry::cells() {
                    let lvl = 1.0 - KeyGeometry::distance(cell, sx, sy) / 0.6;
                    if lvl > 0.0 {
                        light_max(frame, cell, tint, lvl * fade * fade);
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
pub struct FrostKeysEffect {
    p: ColPress<(f64, f64)>,
}
impl Default for FrostKeysEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(106, 2.5, 40),
        }
    }
}
impl Effect for FrostKeysEffect {
    fn id(&self) -> &str {
        "typ-frost"
    }
    fn name(&self) -> &str {
        "Frost keys"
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
        let ice_base = Rgb::new(200, 235, 255);
        self.p
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        for &((ax, ay), start, hue) in &self.p.active {
            let thaw = 1.0 - (ctx.time - start) / 2.5;
            let ice = if ctx.settings.auto_color {
                rgb_lerp(ice_base, ctx.accent(hue), 0.5)
            } else {
                ice_base
            };
            for &cell in KeyGeometry::cells() {
                let d = KeyGeometry::distance(cell, ax, ay);
                if d > 1.5 {
                    continue;
                }
                let (tint, f) = if d < 0.5 {
                    (ice, 1.0)
                } else {
                    (rgb_lerp(ice, Rgb::new(40, 120, 220), 0.6), 0.45 * (1.5 - d))
                };
                light_max(frame, cell, tint, f * thaw);
            }
        }
    }
}

#[derive(Debug)]
pub struct PaintAsYouTypeEffect {
    p: ColPress<(usize, f64)>,
    hue: f64,
}
impl Default for PaintAsYouTypeEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(107, 20.0, 300),
            hue: 0.0,
        }
    }
}
impl Effect for PaintAsYouTypeEffect {
    fn id(&self) -> &str {
        "typ-paint"
    }
    fn name(&self) -> &str {
        "Paint as you type"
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
        let mut h = self.hue;
        self.p.ingest(ctx, |cell, _| {
            h += 13.0;
            (cell, h)
        });
        self.hue = h;
        for &((cell, hue), start, _) in &self.p.active {
            let age = ctx.time - start;
            let paint = if ctx.settings.auto_color {
                rgb_from_hsv(hue, 1.0, 1.0)
            } else {
                ctx.palette(Shaping::wave(hue * 0.05))
            };
            light_max(
                frame,
                cell,
                paint,
                (age * 20.0).min(1.0) * (1.0 - age / 20.0),
            );
        }
    }
}

#[derive(Debug)]
pub struct BloomEffect {
    p: ColPress<(f64, f64)>,
}
impl Default for BloomEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(108, 1.6, 24),
        }
    }
}
impl Effect for BloomEffect {
    fn id(&self) -> &str {
        "typ-bloom"
    }
    fn name(&self) -> &str {
        "Bloom"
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
        self.p
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        for &((ax, ay), start, hue) in &self.p.active {
            let age = ctx.time - start;
            let radius = 0.5 + 2.0 * Shaping::smooth(0.0, 0.6, age);
            let fade = if age < 0.6 {
                1.0
            } else {
                1.0 - (age - 0.6) / 1.0
            };
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let d = KeyGeometry::distance(cell, ax, ay);
                if d < radius * 2.0 {
                    light_max(frame, cell, color, Shaping::glow(d, radius) * fade);
                }
            }
        }
    }
}

#[derive(Debug)]
pub struct ElectricArcEffect {
    p: ColPress<[(f64, f64); 7]>,
    last: Option<(f64, f64)>,
}
impl Default for ElectricArcEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(109, 0.45, 10),
            last: None,
        }
    }
}
impl Effect for ElectricArcEffect {
    fn id(&self) -> &str {
        "typ-arc"
    }
    fn name(&self) -> &str {
        "Electric arc"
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
        let mut last = self.last;
        self.p.ingest(ctx, |cell, rng| {
            let (x, y) = (KeyGeometry::x(cell), KeyGeometry::y(cell));
            let (fx, fy) = last.unwrap_or((x - 1.0, y));
            last = Some((x, y));
            let nx = -(y - fy);
            let ny = x - fx;
            let len = (nx * nx + ny * ny).sqrt().max(0.01);
            let mut pts = [(0.0, 0.0); 7];
            for (i, slot) in pts.iter_mut().enumerate() {
                let t = i as f64 / 6.0;
                let jag = if i == 0 || i == 6 {
                    0.0
                } else {
                    (rng.next_f64() - 0.5) * 1.1
                };
                *slot = (
                    fx + (x - fx) * t + nx / len * jag,
                    fy + (y - fy) * t + ny / len * jag,
                );
            }
            pts
        });
        self.last = last;
        let spark = Rgb::new(170, 200, 255);
        for (pts, start, hue) in &self.p.active {
            let fade = 1.0 - (ctx.time - *start) / 0.45;
            let tint = if ctx.settings.auto_color {
                ctx.accent(*hue)
            } else {
                rgb_lerp(spark, ctx.settings.color2, 0.35)
            };
            for &cell in KeyGeometry::cells() {
                let x = KeyGeometry::x(cell);
                let y = KeyGeometry::y(cell);
                let mut d = f64::MAX;
                for i in 1..pts.len() {
                    d = d.min(Shaping::to_segment(
                        x,
                        y,
                        pts[i - 1].0,
                        pts[i - 1].1,
                        pts[i].0,
                        pts[i].1,
                    ));
                }
                light_max(
                    frame,
                    cell,
                    rgb_lerp(tint, RGB_WHITE, 0.3),
                    (1.0 - d / 0.5) * fade,
                );
            }
        }
    }
}

#[derive(Debug)]
pub struct DroppingKeysEffect {
    p: ColPress<(f64, f64)>,
}
impl Default for DroppingKeysEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(110, 1.3, 24),
        }
    }
}
impl Effect for DroppingKeysEffect {
    fn id(&self) -> &str {
        "typ-gravity"
    }
    fn name(&self) -> &str {
        "Dropping keys"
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
        self.p
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        let floor = KeyGeometry::height() - 0.45;
        for &((ax, ay), start, hue) in &self.p.active {
            let age = ctx.time - start;
            let fall_t = ((floor - ay).max(0.0) / 12.0).sqrt();
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let lvl = if age < fall_t {
                    1.0 - KeyGeometry::distance(cell, ax, ay + 12.0 * age * age) / 0.65
                } else if KeyGrid::row(cell) == KeyGrid::ROWS - 1 {
                    let since = age - fall_t;
                    (1.0 - ((KeyGeometry::x(cell) - ax).abs() - since * 7.0).abs() / 0.9)
                        * (1.0 - since / (1.3 - fall_t + 0.01))
                } else {
                    0.0
                };
                light_max(frame, cell, color, lvl);
            }
        }
    }
}

#[derive(Debug)]
pub struct ShadowKeysEffect {
    dark: [f64; FRAME_CELL_COUNT],
}
impl Default for ShadowKeysEffect {
    fn default() -> Self {
        Self {
            dark: [0.0; FRAME_CELL_COUNT],
        }
    }
}
impl Effect for ShadowKeysEffect {
    fn id(&self) -> &str {
        "typ-shadow"
    }
    fn name(&self) -> &str {
        "Shadow keys"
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
                self.dark[cell] = 1.0;
            }
        }
        let recover = clamped_dt(ctx) / 1.5;
        for &cell in KeyGeometry::cells() {
            self.dark[cell] = (self.dark[cell] - recover).max(0.0);
            let u = KeyGeometry::u(cell);
            frame.set(
                cell,
                rgb_lerp(
                    ctx.primary(u),
                    rgb_scale(ctx.secondary(u), 0.15),
                    self.dark[cell].sqrt(),
                ),
            );
        }
    }
}

#[derive(Debug)]
pub struct ChainReactionEffect {
    p: ColPress<(f64, f64)>,
}
impl Default for ChainReactionEffect {
    fn default() -> Self {
        Self {
            p: ColPress::new(112, 1.5, 24),
        }
    }
}
impl Effect for ChainReactionEffect {
    fn id(&self) -> &str {
        "typ-chain"
    }
    fn name(&self) -> &str {
        "Chain reaction"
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
        self.p
            .ingest(ctx, |cell, _| (KeyGeometry::x(cell), KeyGeometry::y(cell)));
        for &((ax, ay), start, hue) in &self.p.active {
            let age = ctx.time - start;
            let color = ctx.accent(hue);
            for &cell in KeyGeometry::cells() {
                let steps = (KeyGeometry::distance(cell, ax, ay) / 1.05).round() as i32;
                let since = age - steps as f64 * 0.07;
                if !(0.0..=0.35).contains(&since) {
                    continue;
                }
                light_max(
                    frame,
                    cell,
                    color,
                    0.72_f64.powi(steps) * (1.0 - since / 0.35),
                );
            }
        }
    }
}

pub(crate) fn create_collection_b(id: &str) -> Option<Box<dyn Effect>> {
    match id {
        // Sci-fi
        "sci-circuit" => Some(Box::new(CircuitBoardEffect)),
        "sci-scan-beam" => Some(Box::new(ScanBeamEffect)),
        "sci-hologram" => Some(Box::new(HologramEffect)),
        "sci-data-stream" => Some(Box::new(DataStreamEffect)),
        "sci-hud" => Some(Box::new(HudRingsEffect)),
        "sci-glitch" => Some(Box::new(GlitchEffect::default())),
        "sci-reactor" => Some(Box::new(ReactorCoreEffect)),
        "sci-dna" => Some(Box::new(DnaHelixEffect)),
        "sci-terminal" => Some(Box::new(TerminalEffect::default())),
        "sci-charging" => Some(Box::new(ChargingEffect)),
        // Celebrations
        "cel-fireworks" => Some(Box::new(FireworksEffect::default())),
        "cel-festive-lights" => Some(Box::new(FestiveLightsEffect)),
        "cel-diyas" => Some(Box::new(DiyasEffect)),
        "cel-colour-festival" => Some(Box::new(ColourFestivalEffect::default())),
        "cel-candy-cane" => Some(Box::new(CandyCaneEffect)),
        "cel-hearts" => Some(Box::new(HeartsEffect::default())),
        // Handy
        "hnd-clock" => Some(Box::new(ClockEffect)),
        "hnd-gaming" => Some(Box::new(GamingKeysEffect)),
        "hnd-typing-guide" => Some(Box::new(TypingGuideEffect)),
        "hnd-focus" => Some(Box::new(FocusTimerEffect::default())),
        "hnd-shortcuts" => Some(Box::new(ShortcutKeysEffect)),
        "hnd-night-light" => Some(Box::new(NightLightEffect)),
        // Music
        "mus-vu" => Some(Box::new(VuMeterEffect::default())),
        "mus-mirror" => Some(Box::new(MirroredSpectrumEffect::default())),
        "mus-spectrogram" => Some(Box::new(SpectrogramEffect::default())),
        "mus-beat-rings" => Some(Box::new(BeatRingsEffect::default())),
        "mus-fire" => Some(Box::new(MusicFireEffect::default())),
        "mus-bass-wave" => Some(Box::new(BassWaveEffect::default())),
        "mus-treble-sparkle" => Some(Box::new(TrebleSparkleEffect::default())),
        "mus-disco" => Some(Box::new(DiscoFloorEffect::default())),
        "mus-aurora" => Some(Box::new(MusicAuroraEffect::default())),
        "mus-mood" => Some(Box::new(MoodColourEffect::default())),
        "mus-row-eq" => Some(Box::new(RowEqualiserEffect::default())),
        "mus-circle" => Some(Box::new(CircularSpectrumEffect::default())),
        // Typing
        "typ-rainbow" => Some(Box::new(RainbowKeysEffect::default())),
        "typ-trail" => Some(Box::new(LightTrailEffect::default())),
        "typ-column" => Some(Box::new(ColumnBeamEffect::default())),
        "typ-row-sweep" => Some(Box::new(RowSweepEffect::default())),
        "typ-fireworks" => Some(Box::new(KeyFireworksEffect::default())),
        "typ-frost" => Some(Box::new(FrostKeysEffect::default())),
        "typ-paint" => Some(Box::new(PaintAsYouTypeEffect::default())),
        "typ-bloom" => Some(Box::new(BloomEffect::default())),
        "typ-arc" => Some(Box::new(ElectricArcEffect::default())),
        "typ-gravity" => Some(Box::new(DroppingKeysEffect::default())),
        "typ-shadow" => Some(Box::new(ShadowKeysEffect::default())),
        "typ-chain" => Some(Box::new(ChainReactionEffect::default())),
        _ => None,
    }
}
