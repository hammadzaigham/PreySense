// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Zone-adapted effects (`NitroEffects` + `MoreZoneEffects`) for 3-zone, 4-zone,
//! and N-zone keyboards and lightbars.

use std::collections::VecDeque;
use std::f64::consts::PI;

use crate::audio::BeatDetector;
use crate::effects::{
    DIRECTION_LEFT_RIGHT, Effect, EffectCategory, EffectContext, EffectMath, Frame, RGB_BLACK,
    Rgb, Rng, Shaping, rgb_from_hsv, rgb_lerp, rgb_scale,
};
use crate::layouts::ZoneLayout;

const MAX_ZONES: usize = ZoneLayout::MAX_CACHED_ZONES;

#[inline]
fn zone_u(zone: usize, count: usize) -> f64 {
    (zone as f64 + 0.5) / count.max(1) as f64
}

fn render_zones(
    frame: &mut Frame,
    ctx: &mut EffectContext<'_>,
    f: impl FnOnce(&mut [Rgb], &mut EffectContext<'_>),
) {
    let count = ctx.settings.zone_count.clamp(1, MAX_ZONES);
    let mut zones = [RGB_BLACK; MAX_ZONES];
    f(&mut zones[..count], ctx);
    ZoneLayout::spread(&zones[..count], frame.cells_mut(), count);
}

#[inline]
fn zone_dir_index(z: usize, count: usize, direction: u8) -> usize {
    if direction == 0 {
        count.saturating_sub(1).saturating_sub(z)
    } else {
        z
    }
}

#[derive(Debug, Default)]
pub struct ColourDriftEffect;
impl Effect for ColourDriftEffect {
    fn id(&self) -> &str {
        "nitro-drift"
    }
    fn name(&self) -> &str {
        "Colour drift"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let dir = ctx.settings.direction;
            for (z, slot) in zones.iter_mut().enumerate() {
                let zd = zone_dir_index(z, count, dir);
                *slot = rgb_from_hsv(ctx.time * 24.0 - zd as f64 * 35.0, 1.0, 1.0);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct TwoToneSweepEffect;
impl Effect for TwoToneSweepEffect {
    fn id(&self) -> &str {
        "nitro-sweep"
    }
    fn name(&self) -> &str {
        "Two-tone sweep"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let dir = ctx.settings.direction;
            let edge = ((ctx.time * 0.9).sin() + 1.0) / 2.0 * (count as f64 + 1.0) - 0.5;
            for (z, slot) in zones.iter_mut().enumerate() {
                let zd = zone_dir_index(z, count, dir);
                let s = Shaping::smooth01(edge - zd as f64);
                *slot = if !ctx.settings.auto_color {
                    ctx.palette(1.0 - s)
                } else {
                    rgb_lerp(ctx.settings.color2, ctx.primary(zone_u(z, count)), s)
                };
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct ScannerEffect;
impl Effect for ScannerEffect {
    fn id(&self) -> &str {
        "nitro-scanner"
    }
    fn name(&self) -> &str {
        "Scanner"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let dir = ctx.settings.direction;
            let phase = (ctx.time / 2.4).rem_euclid(1.0);
            let pos = if phase < 0.5 {
                phase * 2.0
            } else {
                2.0 - phase * 2.0
            } * count.saturating_sub(1).max(1) as f64;
            let right = phase < 0.5;
            for (z, slot) in zones.iter_mut().enumerate() {
                let zd = zone_dir_index(z, count, dir) as f64;
                let behind = if right { pos - zd } else { zd - pos };
                let lvl = if behind >= 0.0 {
                    (-behind * 1.6).exp()
                } else {
                    (1.0 + behind * 2.5).max(0.0)
                };
                *slot = rgb_scale(ctx.primary(zone_u(z, count)), lvl.max(0.04));
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct FillEffect;
impl Effect for FillEffect {
    fn id(&self) -> &str {
        "nitro-fill"
    }
    fn name(&self) -> &str {
        "Fill and empty"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let dir = ctx.settings.direction;
            let count_f = count as f64;
            let step = ctx.time * 1.6;
            let cycle = (step / (2.0 * count_f)).floor() as i32;
            let phase = step - cycle as f64 * 2.0 * count_f;
            let color = ctx.palette((cycle.rem_euclid(4)) as f64 / 3.0);
            for (z, slot) in zones.iter_mut().enumerate() {
                let zd = zone_dir_index(z, count, dir);
                let lvl = if phase < count_f {
                    Shaping::smooth01(phase - zd as f64)
                } else {
                    1.0 - Shaping::smooth01(phase - count_f - zd as f64)
                };
                let c = if ctx.settings.auto_color {
                    rgb_from_hsv((cycle * 70 + zd as i32 * 20) as f64, 1.0, 1.0)
                } else {
                    color
                };
                *slot = rgb_scale(c, lvl);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct OceanEffect;
impl Effect for OceanEffect {
    fn id(&self) -> &str {
        "nitro-ocean"
    }
    fn name(&self) -> &str {
        "Ocean swell"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            for (z, slot) in zones.iter_mut().enumerate() {
                let swell = EffectMath::noise(z as f64 * 0.55, ctx.time * 0.35);
                let crest = (EffectMath::noise(z as f64 * 0.9 + 20.0, ctx.time * 0.7) - 0.72)
                    .max(0.0)
                    / 0.28;
                *slot = rgb_lerp(
                    rgb_lerp(Rgb::new(0, 20, 110), Rgb::new(0, 170, 190), swell),
                    Rgb::new(190, 255, 255),
                    crest * 0.7,
                );
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct EmbersEffect;
impl Effect for EmbersEffect {
    fn id(&self) -> &str {
        "nitro-embers"
    }
    fn name(&self) -> &str {
        "Embers"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            for (z, slot) in zones.iter_mut().enumerate() {
                let heat = 0.42
                    + 0.38 * EffectMath::noise(z as f64 * 1.3, ctx.time * 1.1)
                    + 0.18 * EffectMath::noise(z as f64 * 2.7 + 9.0, ctx.time * 4.5);
                *slot = EffectMath::fire(heat);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct LavaLampEffect;
impl Effect for LavaLampEffect {
    fn id(&self) -> &str {
        "nitro-lava"
    }
    fn name(&self) -> &str {
        "Lava lamp"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            for (z, slot) in zones.iter_mut().enumerate() {
                let mix = Shaping::smooth01(
                    (EffectMath::noise(z as f64 * 0.6 + 4.0, ctx.time * 0.22) - 0.2) / 0.6,
                );
                let glow = 0.55 + 0.45 * EffectMath::noise(z as f64 * 0.8 + 30.0, ctx.time * 0.3);
                let base = if !ctx.settings.auto_color {
                    ctx.palette(mix)
                } else {
                    rgb_lerp(ctx.primary(zone_u(z, count)), ctx.settings.color2, mix)
                };
                *slot = rgb_scale(base, glow);
            }
        });
    }
}

#[derive(Debug)]
pub struct PartyEffect {
    colors: [Rgb; MAX_ZONES],
    lit_at: [f64; MAX_ZONES],
    rng: Rng,
    last_step: i64,
    last_time: f64,
}
impl Default for PartyEffect {
    fn default() -> Self {
        Self {
            colors: [RGB_BLACK; MAX_ZONES],
            lit_at: [0.0; MAX_ZONES],
            rng: Rng::new(0xCAFE_BABE),
            last_step: -1,
            last_time: 0.0,
        }
    }
}
impl Effect for PartyEffect {
    fn id(&self) -> &str {
        "nitro-party"
    }
    fn name(&self) -> &str {
        "Party"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            if ctx.time < self.last_time {
                self.last_step = -1;
                self.lit_at.fill(0.0);
            }
            self.last_time = ctx.time;
            let step = (ctx.time / 0.45).floor() as i64;
            if step != self.last_step {
                self.last_step = step;
                let z = self.rng.next_usize(count);
                self.colors[z] = if ctx.settings.auto_color {
                    rgb_from_hsv(self.rng.next_f64() * 360.0, 1.0, 1.0)
                } else {
                    ctx.palette(self.rng.next_f64())
                };
                self.lit_at[z] = ctx.time;
            }
            for (z, slot) in zones.iter_mut().enumerate() {
                let age = ctx.time - self.lit_at[z];
                *slot = rgb_scale(self.colors[z], 0.18 + 0.82 * (-age * 2.2).exp());
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct DayAndNightEffect;
impl DayAndNightEffect {
    pub fn sky_at(t: f64) -> Rgb {
        const SKY: &[(f64, Rgb)] = &[
            (0.00, Rgb::new(8, 8, 50)),
            (0.20, Rgb::new(40, 10, 90)),
            (0.30, Rgb::new(255, 80, 20)),
            (0.40, Rgb::new(255, 190, 90)),
            (0.55, Rgb::new(120, 200, 255)),
            (0.70, Rgb::new(255, 150, 60)),
            (0.80, Rgb::new(200, 30, 110)),
            (0.90, Rgb::new(30, 10, 80)),
            (1.00, Rgb::new(8, 8, 50)),
        ];
        for i in 1..SKY.len() {
            if t > SKY[i].0 {
                continue;
            }
            let (from_at, from) = SKY[i - 1];
            return rgb_lerp(from, SKY[i].1, (t - from_at) / (SKY[i].0 - from_at));
        }
        SKY[SKY.len() - 1].1
    }
}
impl Effect for DayAndNightEffect {
    fn id(&self) -> &str {
        "nitro-day"
    }
    fn name(&self) -> &str {
        "Day and night"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            for (z, slot) in zones.iter_mut().enumerate() {
                let t = (ctx.time / 60.0 - z as f64 * 0.03).rem_euclid(1.0);
                *slot = Self::sky_at(t);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct SirenEffect;
impl Effect for SirenEffect {
    fn id(&self) -> &str {
        "nitro-siren"
    }
    fn name(&self) -> &str {
        "Siren"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        fn flashes(p: f64) -> f64 {
            if p < 0.5 && (p % 0.25) < 0.14 {
                1.0
            } else {
                0.06
            }
        }
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let phase = ctx.time.rem_euclid(1.0);
            let left = flashes(phase);
            let right = flashes((phase + 0.5) % 1.0);
            let mid_l = count / 2;
            let mid_r = count.div_ceil(2);
            for (z, slot) in zones.iter_mut().enumerate() {
                let u = zone_u(z, count);
                *slot = if z < mid_l {
                    rgb_scale(ctx.primary(u), left)
                } else if z >= mid_r {
                    rgb_scale(ctx.secondary(u), right)
                } else {
                    EffectMath::max(
                        rgb_scale(ctx.primary(u), left * 0.45),
                        rgb_scale(ctx.secondary(u), right * 0.45),
                    )
                };
            }
        });
    }
}

#[derive(Debug)]
pub struct ZoneBreathingWaveEffect;
impl Effect for ZoneBreathingWaveEffect {
    fn id(&self) -> &str {
        "nitro-breathe-wave"
    }
    fn name(&self) -> &str {
        "Breathing wave"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let dir = ctx.settings.direction;
            for (z, slot) in zones.iter_mut().enumerate() {
                let zd = zone_dir_index(z, count, dir);
                let breath =
                    Shaping::smooth01((1.0 + (ctx.time * 1.6 - zd as f64 * 0.9).sin()) / 2.0);
                *slot = rgb_scale(ctx.primary(zone_u(z, count)), 0.12 + 0.88 * breath);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct ColourChaseEffect;
impl Effect for ColourChaseEffect {
    fn id(&self) -> &str {
        "nitro-chase"
    }
    fn name(&self) -> &str {
        "Colour chase"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let dir = ctx.settings.direction;
            for (z, slot) in zones.iter_mut().enumerate() {
                let zd = zone_dir_index(z, count, dir);
                let mix = (1.0 + ((ctx.time * 0.8 - zd as f64) * PI).cos()) / 2.0;
                *slot = ctx.blend(Shaping::smooth01(mix), zone_u(z, count));
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct PastelDreamEffect;
impl Effect for PastelDreamEffect {
    fn id(&self) -> &str {
        "nitro-pastel"
    }
    fn name(&self) -> &str {
        "Pastel dream"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            for (z, slot) in zones.iter_mut().enumerate() {
                *slot = rgb_from_hsv(
                    720.0 * EffectMath::noise(z as f64 * 0.4, ctx.time * 0.08),
                    0.35,
                    1.0,
                );
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct ZoneCometEffect;
impl Effect for ZoneCometEffect {
    fn id(&self) -> &str {
        "nitro-comet"
    }
    fn name(&self) -> &str {
        "Comet"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let dir = ctx.settings.direction;
            let phase = (ctx.time / 2.6).rem_euclid(1.0);
            let head = phase * (count as f64 + 3.0) - 1.0;
            for (z, slot) in zones.iter_mut().enumerate() {
                let zd = zone_dir_index(z, count, dir);
                let behind = head - zd as f64;
                let lvl = if behind >= 0.0 {
                    (-behind * 1.1).exp()
                } else {
                    (1.0 + behind * 3.0).max(0.0)
                };
                let u = zone_u(z, count);
                *slot = rgb_lerp(rgb_scale(ctx.secondary(u), 0.12), ctx.primary(u), lvl);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct NorthernLightsEffect;
impl Effect for NorthernLightsEffect {
    fn id(&self) -> &str {
        "nitro-aurora"
    }
    fn name(&self) -> &str {
        "Northern lights"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            for (z, slot) in zones.iter_mut().enumerate() {
                let mut c = rgb_lerp(
                    Rgb::new(20, 255, 120),
                    Rgb::new(0, 190, 200),
                    EffectMath::noise(z as f64 * 0.5, ctx.time * 0.25),
                );
                c = rgb_lerp(
                    c,
                    Rgb::new(140, 40, 255),
                    Shaping::smooth01(
                        (EffectMath::noise(z as f64 * 0.7 + 11.0, ctx.time * 0.18) - 0.55) / 0.35,
                    ),
                );
                *slot = rgb_scale(
                    c,
                    0.35 + 0.65 * EffectMath::noise(z as f64 * 0.9 + 5.0, ctx.time * 0.4),
                );
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct ForestLightEffect;
impl Effect for ForestLightEffect {
    fn id(&self) -> &str {
        "nitro-forest"
    }
    fn name(&self) -> &str {
        "Forest light"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            for (z, slot) in zones.iter_mut().enumerate() {
                let sun = Shaping::smooth01(
                    (EffectMath::noise(z as f64 * 0.8, ctx.time * 0.3) - 0.5) / 0.35,
                );
                *slot = rgb_lerp(Rgb::new(10, 90, 20), Rgb::new(190, 230, 60), sun * 0.8);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct StarryNightEffect;
impl Effect for StarryNightEffect {
    fn id(&self) -> &str {
        "nitro-stars"
    }
    fn name(&self) -> &str {
        "Starry night"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            for (z, slot) in zones.iter_mut().enumerate() {
                let twinkle =
                    (EffectMath::noise(z as f64 * 3.1 + 2.0, ctx.time * 0.6) - 0.6).max(0.0) / 0.4;
                *slot = rgb_lerp(
                    Rgb::new(5, 10, 60),
                    Rgb::new(200, 210, 255),
                    Shaping::smooth01(twinkle),
                );
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct ZoneCandlelightEffect;
impl Effect for ZoneCandlelightEffect {
    fn id(&self) -> &str {
        "nitro-candle"
    }
    fn name(&self) -> &str {
        "Candlelight"
    }
    fn category(&self) -> &str {
        EffectCategory::NATURE
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            for (z, slot) in zones.iter_mut().enumerate() {
                let flame = 0.7 * EffectMath::noise(z as f64 * 0.5, ctx.time * 1.4)
                    + 0.3 * EffectMath::noise(z as f64 * 1.7 + 3.0, ctx.time * 3.2);
                *slot = rgb_scale(
                    rgb_lerp(Rgb::new(255, 100, 10), Rgb::new(255, 175, 70), flame),
                    0.6 + 0.35 * flame,
                );
            }
        });
    }
}

#[derive(Debug)]
pub struct MusicZonesEffect {
    shown: [f64; MAX_ZONES],
    bands: [f32; MAX_ZONES],
}
impl Default for MusicZonesEffect {
    fn default() -> Self {
        Self {
            shown: [0.0; MAX_ZONES],
            bands: [0.0; MAX_ZONES],
        }
    }
}
impl Effect for MusicZonesEffect {
    fn id(&self) -> &str {
        "nitro-music-zones"
    }
    fn name(&self) -> &str {
        "Music zones"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let Some(audio) = ctx.audio.as_deref_mut() else {
                return;
            };
            let count = zones.len();
            audio.copy_bands(&mut self.bands[..count]);
            let fall = (ctx.delta_time * 3.0).clamp(0.0, 1.0);
            for (z, slot) in zones.iter_mut().enumerate() {
                let lvl = (self.bands[z] as f64).clamp(0.0, 1.0);
                self.shown[z] = if lvl >= self.shown[z] {
                    lvl
                } else {
                    self.shown[z] + (lvl - self.shown[z]) * fall
                };
                let c = if !ctx.settings.auto_color {
                    ctx.palette(self.shown[z])
                } else {
                    rgb_lerp(
                        ctx.primary(zone_u(z, count)),
                        ctx.settings.color2,
                        self.shown[z],
                    )
                };
                *slot = rgb_scale(c, 0.08 + 0.92 * self.shown[z]);
            }
        });
    }
}

#[derive(Debug)]
pub struct BeatColourEffect {
    beats: BeatDetector,
    bands: [f32; MAX_ZONES],
    hue: f64,
    flash: f64,
}
impl Default for BeatColourEffect {
    fn default() -> Self {
        Self {
            beats: BeatDetector::new(),
            bands: [0.0; MAX_ZONES],
            hue: 0.0,
            flash: 0.0,
        }
    }
}
impl Effect for BeatColourEffect {
    fn id(&self) -> &str {
        "nitro-beat"
    }
    fn name(&self) -> &str {
        "Beat colour"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let Some(audio) = ctx.audio.as_deref_mut() else {
                return;
            };
            let count = zones.len();
            audio.copy_bands(&mut self.bands[..count]);
            if self.beats.update(audio.bass() as f64, ctx.delta_time) {
                self.hue = (self.hue + 67.0) % 360.0;
                self.flash = 1.0;
            }
            self.flash = (self.flash - ctx.delta_time * 2.5).max(0.0);
            let lvl = 0.15 + 0.85 * self.flash;
            for (z, slot) in zones.iter_mut().enumerate() {
                let c = if ctx.settings.auto_color {
                    rgb_from_hsv(self.hue + z as f64 * 12.0, 1.0, 1.0)
                } else {
                    ctx.palette(self.hue / 360.0)
                };
                *slot = rgb_scale(c, lvl);
            }
        });
    }
}

#[derive(Debug)]
pub struct LevelMeterEffect {
    bands: [f32; MAX_ZONES],
    shown: f64,
}
impl Default for LevelMeterEffect {
    fn default() -> Self {
        Self {
            bands: [0.0; MAX_ZONES],
            shown: 0.0,
        }
    }
}
impl Effect for LevelMeterEffect {
    fn id(&self) -> &str {
        "nitro-music-meter"
    }
    fn name(&self) -> &str {
        "Level meter"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let Some(audio) = ctx.audio.as_deref_mut() else {
                return;
            };
            let count = zones.len();
            audio.copy_bands(&mut self.bands[..count]);
            let lvl = (audio.volume() as f64).clamp(0.0, 1.0);
            let dt = ctx.delta_time.clamp(0.0, 0.2);
            self.shown += if lvl > self.shown {
                (lvl - self.shown).min(dt * 4.0)
            } else {
                (lvl - self.shown).max(-dt * 1.2)
            };
            let fill = self.shown * count as f64;
            for (z, slot) in zones.iter_mut().enumerate() {
                let hue = if count <= 1 {
                    120.0 * (1.0 - self.shown)
                } else {
                    120.0 * (count - 1 - z) as f64 / (count - 1) as f64
                };
                *slot = rgb_scale(
                    rgb_from_hsv(hue, 1.0, 1.0),
                    0.06 + 0.94 * (fill - z as f64).clamp(0.0, 1.0),
                );
            }
        });
    }
}

#[derive(Debug)]
pub struct MusicFlowEffect {
    bands: [f32; MAX_ZONES],
    hue: f64,
    shown: f64,
}
impl Default for MusicFlowEffect {
    fn default() -> Self {
        Self {
            bands: [0.0; MAX_ZONES],
            hue: 0.0,
            shown: 0.0,
        }
    }
}
impl Effect for MusicFlowEffect {
    fn id(&self) -> &str {
        "nitro-music-flow"
    }
    fn name(&self) -> &str {
        "Music flow"
    }
    fn category(&self) -> &str {
        EffectCategory::MUSIC
    }
    fn uses_audio(&self) -> bool {
        true
    }
    fn direction_flags(&self) -> u32 {
        DIRECTION_LEFT_RIGHT
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let Some(audio) = ctx.audio.as_deref_mut() else {
                return;
            };
            let count = zones.len();
            let dir = ctx.settings.direction;
            audio.copy_bands(&mut self.bands[..count]);
            let dt = ctx.delta_time.clamp(0.0, 0.2);
            let lvl = (audio.level() as f64 * 1.6).clamp(0.0, 1.0);
            self.shown += (lvl - self.shown) * (dt * 2.0).clamp(0.0, 1.0);
            self.hue = (self.hue + dt * (10.0 + 160.0 * self.shown)) % 360.0;
            for (z, slot) in zones.iter_mut().enumerate() {
                let zd = zone_dir_index(z, count, dir);
                let h = self.hue + zd as f64 * 25.0;
                let c = if ctx.settings.auto_color {
                    rgb_from_hsv(h, 1.0, 1.0)
                } else {
                    ctx.palette((1.0 + (h * PI / 180.0).sin()) / 2.0)
                };
                *slot = rgb_scale(c, 0.55 + 0.45 * self.shown);
            }
        });
    }
}

#[derive(Debug)]
pub struct ZoneFlashEffect {
    level: [f64; MAX_ZONES],
    hues: [f64; MAX_ZONES],
    rng: Rng,
}
impl Default for ZoneFlashEffect {
    fn default() -> Self {
        Self {
            level: [0.0; MAX_ZONES],
            hues: [0.0; MAX_ZONES],
            rng: Rng::new(0xB0B0_C0C0),
        }
    }
}
impl Effect for ZoneFlashEffect {
    fn id(&self) -> &str {
        "nitro-type-flash"
    }
    fn name(&self) -> &str {
        "Zone flash"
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
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            for &cell in ctx.presses {
                if let Some(z) = ZoneLayout::zone_of(cell, count) {
                    self.level[z] = 1.0;
                    self.hues[z] = self.rng.next_f64() * 360.0;
                }
            }
            let fade = ctx.delta_time / 0.6;
            for (z, slot) in zones.iter_mut().enumerate() {
                self.level[z] = (self.level[z] - fade).max(0.0);
                let c = if ctx.settings.auto_color {
                    rgb_from_hsv(self.hues[z], 1.0, 1.0)
                } else {
                    ctx.settings.color
                };
                *slot = rgb_scale(c, self.level[z]);
            }
        });
    }
}

#[derive(Debug)]
pub struct TypingRippleEffect {
    active: Vec<(usize, f64, f64)>,
    rng: Rng,
    last_time: f64,
}
impl Default for TypingRippleEffect {
    fn default() -> Self {
        Self {
            active: Vec::new(),
            rng: Rng::new(0xC0C0_D0D0),
            last_time: 0.0,
        }
    }
}
impl Effect for TypingRippleEffect {
    fn id(&self) -> &str {
        "nitro-type-ripple"
    }
    fn name(&self) -> &str {
        "Ripple across"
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
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            let now = ctx.real_time;
            if now < self.last_time {
                self.active.clear();
            }
            self.last_time = now;
            for &cell in ctx.presses {
                if let Some(z) = ZoneLayout::zone_of(cell, count) {
                    self.active.push((z, now, self.rng.next_f64() * 360.0));
                }
            }
            self.active.retain(|a| now - a.1 <= 1.0);
            if self.active.len() > 16 {
                let excess = self.active.len() - 16;
                self.active.drain(0..excess);
            }
            for &(origin, start, hue) in &self.active {
                let age = now - start;
                let c = if ctx.settings.auto_color {
                    rgb_from_hsv(hue, 1.0, 1.0)
                } else {
                    ctx.settings.color
                };
                for (z, slot) in zones.iter_mut().enumerate() {
                    let arrival = (z as f64 - origin as f64).abs() * 0.12;
                    let d = (age - arrival) / 0.18;
                    let lvl = (-(d * d)).exp() * (1.0 - age);
                    if lvl > 0.0 {
                        *slot = EffectMath::max(*slot, rgb_scale(c, lvl.min(1.0)));
                    }
                }
            }
        });
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct HeatZone {
    heat: f64,
    rising: f64,
    glow: f64,
}

#[derive(Debug)]
pub struct ZoneHeatEffect {
    warmth: [HeatZone; MAX_ZONES],
    last_time: f64,
    last_count: usize,
}
impl Default for ZoneHeatEffect {
    fn default() -> Self {
        Self {
            warmth: [HeatZone::default(); MAX_ZONES],
            last_time: 0.0,
            last_count: 0,
        }
    }
}
impl Effect for ZoneHeatEffect {
    fn id(&self) -> &str {
        "nitro-type-heat"
    }
    fn name(&self) -> &str {
        "Zone heat"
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
        render_zones(frame, ctx, |zones, ctx| {
            let count = zones.len();
            if count != self.last_count || ctx.real_time < self.last_time {
                self.warmth = [HeatZone::default(); MAX_ZONES];
            }
            let elapsed = (ctx.real_time - self.last_time).max(0.0);
            self.last_time = ctx.real_time;
            self.last_count = count;
            let cooling = (-0.24 * elapsed).exp();
            let rise = (-elapsed / 0.08).exp();
            for zone in &mut self.warmth[..count] {
                zone.heat = ((zone.heat + 0.25) * cooling - 0.25).max(0.0);
                zone.rising *= rise;
                zone.glow = (zone.glow - elapsed / 0.8).max(0.0);
            }
            for &cell in ctx.presses {
                if let Some(idx) = ZoneLayout::zone_of(cell, count) {
                    let zone = &mut self.warmth[idx];
                    let added = (1.0 - zone.heat).min(0.09 * (1.0 - 0.7 * zone.heat));
                    zone.heat += added;
                    zone.rising += added * 0.75;
                    zone.glow = 1.0;
                }
            }
            for (z, slot) in zones.iter_mut().enumerate() {
                let zone = self.warmth[z];
                if zone.heat <= 0.0 {
                    continue;
                }
                let shown = (zone.heat - zone.rising).max(0.0);
                let lvl = 0.87 * shown + (0.17 - 0.11 * shown) * Shaping::smooth01(zone.glow);
                *slot = if ctx.settings.auto_color {
                    rgb_from_hsv(240.0 * (1.0 - shown), 1.0, (lvl * 2.0).min(1.0))
                } else {
                    EffectMath::fire(lvl)
                };
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct TypingSpeedEffect {
    presses: VecDeque<f64>,
    shown: f64,
}
impl Effect for TypingSpeedEffect {
    fn id(&self) -> &str {
        "nitro-type-speed"
    }
    fn name(&self) -> &str {
        "Typing speed"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            let now = ctx.real_time;
            for _ in ctx.presses {
                self.presses.push_back(now);
            }
            while let Some(&front) = self.presses.front() {
                if now - front > 2.5 {
                    self.presses.pop_front();
                } else {
                    break;
                }
            }
            let target = (self.presses.len() as f64 / 2.5 / 8.0).min(1.0);
            self.shown += (target - self.shown) * (ctx.delta_time * 3.0).clamp(0.0, 1.0);
            let c = if ctx.settings.auto_color {
                rgb_from_hsv(200.0 - 200.0 * self.shown, 1.0, 1.0)
            } else {
                ctx.palette(self.shown)
            };
            let lvl = 0.3 + 0.7 * self.shown;
            zones.fill(rgb_scale(c, lvl));
        });
    }
}

#[derive(Debug, Default)]
pub struct TypingRainbowEffect {
    target: f64,
    shown: f64,
}
impl Effect for TypingRainbowEffect {
    fn id(&self) -> &str {
        "nitro-type-rainbow"
    }
    fn name(&self) -> &str {
        "Typing rainbow"
    }
    fn category(&self) -> &str {
        EffectCategory::TYPING
    }
    fn uses_keys(&self) -> bool {
        true
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zones(frame, ctx, |zones, ctx| {
            self.target += ctx.presses.len() as f64 * 18.0;
            self.shown += (self.target - self.shown) * (ctx.delta_time * 4.0).clamp(0.0, 1.0);
            for (z, slot) in zones.iter_mut().enumerate() {
                *slot = rgb_scale(rgb_from_hsv(self.shown + z as f64 * 12.0, 1.0, 1.0), 0.85);
            }
        });
    }
}

pub(crate) fn create_zone(id: &str) -> Option<Box<dyn Effect>> {
    match id {
        "nitro-drift" => Some(Box::new(ColourDriftEffect)),
        "nitro-sweep" => Some(Box::new(TwoToneSweepEffect)),
        "nitro-scanner" => Some(Box::new(ScannerEffect)),
        "nitro-fill" => Some(Box::new(FillEffect)),
        "nitro-ocean" => Some(Box::new(OceanEffect)),
        "nitro-embers" => Some(Box::new(EmbersEffect)),
        "nitro-lava" => Some(Box::new(LavaLampEffect)),
        "nitro-party" => Some(Box::new(PartyEffect::default())),
        "nitro-day" => Some(Box::new(DayAndNightEffect)),
        "nitro-siren" => Some(Box::new(SirenEffect)),
        "nitro-breathe-wave" => Some(Box::new(ZoneBreathingWaveEffect)),
        "nitro-chase" => Some(Box::new(ColourChaseEffect)),
        "nitro-pastel" => Some(Box::new(PastelDreamEffect)),
        "nitro-comet" => Some(Box::new(ZoneCometEffect)),
        "nitro-aurora" => Some(Box::new(NorthernLightsEffect)),
        "nitro-forest" => Some(Box::new(ForestLightEffect)),
        "nitro-stars" => Some(Box::new(StarryNightEffect)),
        "nitro-candle" => Some(Box::new(ZoneCandlelightEffect)),
        "nitro-music-zones" => Some(Box::new(MusicZonesEffect::default())),
        "nitro-beat" => Some(Box::new(BeatColourEffect::default())),
        "nitro-music-meter" => Some(Box::new(LevelMeterEffect::default())),
        "nitro-music-flow" => Some(Box::new(MusicFlowEffect::default())),
        "nitro-type-flash" => Some(Box::new(ZoneFlashEffect::default())),
        "nitro-type-ripple" => Some(Box::new(TypingRippleEffect::default())),
        "nitro-type-heat" => Some(Box::new(ZoneHeatEffect::default())),
        "nitro-type-speed" => Some(Box::new(TypingSpeedEffect::default())),
        "nitro-type-rainbow" => Some(Box::new(TypingRainbowEffect::default())),
        _ => None,
    }
}
