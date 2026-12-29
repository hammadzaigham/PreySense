// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Basic effects, custom painted layout, key animations, starters,
//! StartupShow, built-in keyboard wrappers, and hardware preview effects.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::audio::BeatDetector;
use crate::effects::{
    BuiltInEffect, Effect, EffectCategory, EffectContext, EffectMath, EffectRegistry, Frame,
    RGB_BLACK, Rgb, Shaping, preview_hash_mix, rgb_format_hex, rgb_from_hsv, rgb_lerp,
    rgb_parse_hex, rgb_scale,
};
use crate::layouts::{
    FRAME_CELL_COUNT, KeyGeometry, KeyMap, LaptopLayout, PhysicalLayout, ZoneLayout,
};

/// Single colour across all keys (or rainbow across U when `auto_color` is set).
#[derive(Debug, Default)]
pub struct StaticEffect;

impl Effect for StaticEffect {
    fn id(&self) -> &str {
        "static"
    }
    fn name(&self) -> &str {
        "Static colour"
    }
    fn is_continuous(&self) -> bool {
        false
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        for &cell in KeyGeometry::cells() {
            let color = if ctx.settings.auto_color {
                rgb_from_hsv(KeyGeometry::u(cell) * 300.0, 1.0, 1.0)
            } else {
                ctx.settings.color
            };
            frame.set(cell, color);
        }
    }
}

/// A colour per key painted by the user. Black means off.
#[derive(Debug, Clone)]
pub struct PaintedEffect {
    cells: Arc<Mutex<[Rgb; FRAME_CELL_COUNT]>>,
}

impl Default for PaintedEffect {
    fn default() -> Self {
        Self::new()
    }
}

impl PaintedEffect {
    pub fn new() -> Self {
        Self {
            cells: Arc::new(Mutex::new([RGB_BLACK; FRAME_CELL_COUNT])),
        }
    }

    pub fn get(&self, cell: usize) -> Rgb {
        if cell >= FRAME_CELL_COUNT {
            return RGB_BLACK;
        }
        self.cells.lock().map(|c| c[cell]).unwrap_or(RGB_BLACK)
    }

    pub fn set(&self, cell: usize, color: Rgb) {
        if cell < FRAME_CELL_COUNT
            && let Ok(mut c) = self.cells.lock()
        {
            c[cell] = color;
        }
    }

    pub fn fill(&self, color: Rgb) {
        if let Ok(mut c) = self.cells.lock() {
            c.fill(color);
        }
    }

    pub fn snapshot(&self) -> [Rgb; FRAME_CELL_COUNT] {
        self.cells
            .lock()
            .map(|c| *c)
            .unwrap_or([RGB_BLACK; FRAME_CELL_COUNT])
    }

    pub fn load_map(&self, keys: &HashMap<String, String>) {
        if let Ok(mut c) = self.cells.lock() {
            c.fill(RGB_BLACK);
            for (label, hex) in keys {
                if let (Some(key), Some(color)) = (KeyMap::find(label), rgb_parse_hex(hex)) {
                    c[key.cell] = color;
                }
            }
        }
    }

    pub fn export_map(&self) -> HashMap<String, String> {
        let cells = self.snapshot();
        let mut map = HashMap::new();
        for &key in KeyMap::KEYS {
            if cells[key.cell] != RGB_BLACK {
                map.insert(key.label.to_string(), rgb_format_hex(cells[key.cell]));
            }
        }
        map
    }
}

impl Effect for PaintedEffect {
    fn id(&self) -> &str {
        "custom"
    }
    fn name(&self) -> &str {
        "Custom (paint keys)"
    }
    fn is_continuous(&self) -> bool {
        false
    }
    fn render(&mut self, frame: &mut Frame, _ctx: &mut EffectContext<'_>) {
        if let Ok(c) = self.cells.lock() {
            *frame.cells_mut() = *c;
        }
    }
}

/// How a key animation reacts to audio playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MusicReaction {
    #[default]
    None,
    Beat,
    Speed,
    Pulse,
}

impl MusicReaction {
    pub fn parse(text: Option<&str>) -> Self {
        match text.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("beat") => Self::Beat,
            Some("speed") => Self::Speed,
            Some("pulse") => Self::Pulse,
            _ => Self::None,
        }
    }

    pub const fn to_text(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Beat => Some("beat"),
            Self::Speed => Some("speed"),
            Self::Pulse => Some("pulse"),
        }
    }
}

/// One keyframe of a user animation.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationFrame {
    pub hold: f64,
    pub fade: f64,
    pub keys: HashMap<String, String>,
}

impl Default for AnimationFrame {
    fn default() -> Self {
        Self {
            hold: 0.5,
            fade: 0.0,
            keys: HashMap::new(),
        }
    }
}

impl AnimationFrame {
    pub const MAX_HOLD: f64 = 60.0;
    pub const MAX_FADE: f64 = 30.0;

    pub fn clean_seconds(seconds: f64, max: f64) -> f64 {
        if seconds.is_finite() {
            seconds.clamp(0.0, max)
        } else {
            0.0
        }
    }

    pub fn to_cells(&self) -> [Rgb; FRAME_CELL_COUNT] {
        let mut cells = [RGB_BLACK; FRAME_CELL_COUNT];
        for (label, hex) in &self.keys {
            if let (Some(key), Some(color)) = (KeyMap::find(label), rgb_parse_hex(hex)) {
                cells[key.cell] = color;
            }
        }
        cells
    }

    pub fn from_cells(cells: &[Rgb], hold: f64, fade: f64) -> Self {
        let mut keys = HashMap::new();
        for &key in KeyMap::KEYS {
            if key.cell < cells.len() && cells[key.cell] != RGB_BLACK {
                keys.insert(key.label.to_string(), rgb_format_hex(cells[key.cell]));
            }
        }
        Self { hold, fade, keys }
    }
}

/// Data-only key animation (safe to import/export and share).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeyAnimation {
    pub name: String,
    pub frames: Vec<AnimationFrame>,
    pub music: Option<String>,
}

impl KeyAnimation {
    pub const MAX_FRAMES: usize = 500;

    pub fn compile(&self) -> CompiledAnimation {
        let frames: Vec<([Rgb; FRAME_CELL_COUNT], f64, f64)> = self
            .frames
            .iter()
            .take(Self::MAX_FRAMES)
            .map(|f| (f.to_cells(), f.hold, f.fade))
            .collect();
        CompiledAnimation::new(
            &self.name,
            &frames,
            MusicReaction::parse(self.music.as_deref()),
        )
    }

    pub fn cleaned(&self) -> Self {
        let music = MusicReaction::parse(self.music.as_deref())
            .to_text()
            .map(str::to_string);
        let frames = self
            .frames
            .iter()
            .take(Self::MAX_FRAMES)
            .map(|f| {
                AnimationFrame::from_cells(
                    &f.to_cells(),
                    AnimationFrame::clean_seconds(f.hold, AnimationFrame::MAX_HOLD),
                    AnimationFrame::clean_seconds(f.fade, AnimationFrame::MAX_FADE),
                )
            })
            .collect();
        Self {
            name: self.name.clone(),
            frames,
            music,
        }
    }
}

/// Pre-compiled immutable animation ready for zero-allocation playback.
#[derive(Debug, Clone)]
pub struct CompiledAnimation {
    pub name: String,
    pub music: MusicReaction,
    frames: Vec<[Rgb; FRAME_CELL_COUNT]>,
    starts: Vec<f64>,
    holds: Vec<f64>,
    fades: Vec<f64>,
    pub length: f64,
}

impl CompiledAnimation {
    pub const MIN_FRAME_SECONDS: f64 = 1.0 / 60.0;

    pub fn new(
        name: &str,
        raw_frames: &[([Rgb; FRAME_CELL_COUNT], f64, f64)],
        music: MusicReaction,
    ) -> Self {
        let mut frames = Vec::with_capacity(raw_frames.len());
        let mut starts = Vec::with_capacity(raw_frames.len());
        let mut holds = Vec::with_capacity(raw_frames.len());
        let mut fades = Vec::with_capacity(raw_frames.len());
        let mut at = 0.0;
        for &(cells, hold, fade) in raw_frames {
            let clean_fade = AnimationFrame::clean_seconds(fade, AnimationFrame::MAX_FADE);
            let clean_hold = AnimationFrame::clean_seconds(hold, AnimationFrame::MAX_HOLD)
                .max(Self::MIN_FRAME_SECONDS - clean_fade);
            frames.push(cells);
            starts.push(at);
            holds.push(clean_hold);
            fades.push(clean_fade);
            at += clean_hold + clean_fade;
        }
        Self {
            name: name.to_string(),
            music,
            frames,
            starts,
            holds,
            fades,
            length: at,
        }
    }

    pub fn count(&self) -> usize {
        self.frames.len()
    }

    pub fn fade_of(&self, index: usize) -> f64 {
        self.fades.get(index).copied().unwrap_or(0.0)
    }

    pub fn index_at(&self, time: f64) -> Option<usize> {
        if self.frames.is_empty() || self.length <= 0.0 {
            return None;
        }
        let mut t = time % self.length;
        if t < 0.0 {
            t += self.length;
        }
        match self.starts.binary_search_by(|s| s.total_cmp(&t)) {
            Ok(i) => Some(i),
            Err(i) => Some(i.saturating_sub(1).min(self.frames.len() - 1)),
        }
    }

    pub fn render(&self, target: &mut Frame, time: f64) {
        if self.frames.is_empty() || self.length <= 0.0 {
            return;
        }
        let mut t = time % self.length;
        if t < 0.0 {
            t += self.length;
        }
        let Some(i) = self.index_at(t) else {
            return;
        };
        let into = t - self.starts[i];
        let from = &self.frames[i];
        if into <= self.holds[i] || self.fades[i] <= 0.0 {
            *target.cells_mut() = *from;
            return;
        }
        let to = &self.frames[(i + 1) % self.frames.len()];
        let blend = (into - self.holds[i]) / self.fades[i];
        let dst = target.cells_mut();
        for c in 0..FRAME_CELL_COUNT {
            dst[c] = if from[c] == to[c] {
                from[c]
            } else {
                rgb_lerp(from[c], to[c], blend)
            };
        }
    }

    pub fn render_frame(&self, target: &mut Frame, index: usize) {
        if let Some(frame) = self.frames.get(index) {
            *target.cells_mut() = *frame;
        }
    }

    pub fn render_blend(&self, target: &mut Frame, from: &[Rgb], index: usize, blend: f64) {
        let Some(to) = self.frames.get(index) else {
            return;
        };
        if blend >= 1.0 || from.len() < FRAME_CELL_COUNT {
            *target.cells_mut() = *to;
            return;
        }
        let blend = blend.max(0.0);
        let dst = target.cells_mut();
        for c in 0..FRAME_CELL_COUNT {
            dst[c] = if from[c] == to[c] {
                to[c]
            } else {
                rgb_lerp(from[c], to[c], blend)
            };
        }
    }
}

/// Playback effect for user-created `CompiledAnimation`s with optional audio reactivity.
#[derive(Debug)]
pub struct AnimationEffect {
    animation: Option<Arc<CompiledAnimation>>,
    pinned: i32,
    active_frame: i32,
    restart: bool,
    beats: BeatDetector,
    shown: [Rgb; FRAME_CELL_COUNT],
    from: [Rgb; FRAME_CELL_COUNT],
    band_scratch: [f32; 16],
    position: f64,
    last_time: f64,
    level: f64,
    since_step: f64,
    step_fade: f64,
    step: usize,
}

impl Default for AnimationEffect {
    fn default() -> Self {
        Self::new()
    }
}

impl AnimationEffect {
    pub const SLOWEST_RATE: f64 = 0.25;
    pub const FASTEST_RATE: f64 = 2.5;
    pub const DIMMEST_PULSE: f64 = 0.2;
    const LEVEL_SECONDS: f64 = 0.15;

    pub fn new() -> Self {
        Self {
            animation: None,
            pinned: -1,
            active_frame: -1,
            restart: true,
            beats: BeatDetector::new(),
            shown: [RGB_BLACK; FRAME_CELL_COUNT],
            from: [RGB_BLACK; FRAME_CELL_COUNT],
            band_scratch: [0.0; 16],
            position: 0.0,
            last_time: 0.0,
            level: 0.0,
            since_step: 0.0,
            step_fade: 0.0,
            step: 0,
        }
    }

    pub fn animation(&self) -> Option<&CompiledAnimation> {
        self.animation.as_deref()
    }

    pub fn pinned_frame(&self) -> i32 {
        self.pinned
    }

    pub fn active_frame_index(&self) -> i32 {
        self.active_frame
    }

    pub fn show(
        &mut self,
        next: Option<Arc<CompiledAnimation>>,
        pinned_frame: i32,
        from_start: bool,
    ) {
        self.active_frame = match &next {
            Some(a) if a.count() > 0 => {
                if pinned_frame >= 0 {
                    pinned_frame.min(a.count() as i32 - 1)
                } else {
                    0
                }
            }
            _ => -1,
        };
        self.animation = next;
        self.pinned = pinned_frame;
        if from_start {
            self.restart = true;
        }
    }
}

impl Effect for AnimationEffect {
    fn id(&self) -> &str {
        "animation"
    }
    fn name(&self) -> &str {
        "Your animation"
    }
    fn uses_audio(&self) -> bool {
        self.pinned < 0
            && self
                .animation
                .as_ref()
                .is_some_and(|a| a.music != MusicReaction::None)
    }
    fn is_continuous(&self) -> bool {
        self.pinned < 0 && self.animation.as_ref().is_some_and(|a| a.count() > 0)
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let Some(current) = self.animation.clone() else {
            self.active_frame = -1;
            return;
        };
        if self.restart {
            self.restart = false;
            self.position = 0.0;
            self.step = 0;
            self.step_fade = 0.0;
            self.last_time = ctx.time;
            self.beats.reset();
        }
        let elapsed = (ctx.time - self.last_time).max(0.0);
        self.last_time = ctx.time;

        if self.pinned >= 0 {
            let clamped = (self.pinned as usize).min(current.count().saturating_sub(1));
            self.active_frame = if current.count() == 0 {
                -1
            } else {
                clamped as i32
            };
            current.render_frame(frame, self.pinned as usize);
            return;
        }
        if current.count() == 0 {
            self.active_frame = -1;
            return;
        }

        let mode = if ctx.audio.is_some() {
            current.music
        } else {
            MusicReaction::None
        };

        match mode {
            MusicReaction::Beat => {
                let audio = ctx.audio.as_deref_mut().expect("checked");
                audio.copy_bands(&mut self.band_scratch);
                let bass = audio.bass() as f64;
                self.step %= current.count();
                if self.beats.update(bass, ctx.delta_time) {
                    self.step_fade = current.fade_of(self.step);
                    self.from = self.shown;
                    self.step = (self.step + 1) % current.count();
                    self.since_step = 0.0;
                } else {
                    self.since_step += elapsed;
                }
                self.active_frame = self.step as i32;
                let blend = if self.step_fade <= 0.0 {
                    1.0
                } else {
                    self.since_step / self.step_fade
                };
                current.render_blend(frame, &self.from, self.step, blend);
                self.shown = *frame.cells();
            }
            MusicReaction::Speed => {
                let audio = ctx.audio.as_deref_mut().expect("checked");
                audio.copy_bands(&mut self.band_scratch);
                let lvl = audio.level() as f64;
                self.level +=
                    (lvl - self.level) * (1.0 - (-ctx.delta_time / Self::LEVEL_SECONDS).exp());
                let rate = Self::SLOWEST_RATE
                    + (Self::FASTEST_RATE - Self::SLOWEST_RATE) * self.level.clamp(0.0, 1.0);
                self.position += elapsed * rate;
                self.active_frame = current.index_at(self.position).map_or(-1, |i| i as i32);
                current.render(frame, self.position);
            }
            MusicReaction::Pulse => {
                let audio = ctx.audio.as_deref_mut().expect("checked");
                audio.copy_bands(&mut self.band_scratch);
                let bass = audio.bass() as f64;
                self.position += elapsed;
                self.active_frame = current.index_at(self.position).map_or(-1, |i| i as i32);
                current.render(frame, self.position);
                let brightness =
                    Self::DIMMEST_PULSE + (1.0 - Self::DIMMEST_PULSE) * bass.clamp(0.0, 1.0);
                for slot in frame.cells_mut().iter_mut() {
                    if *slot != RGB_BLACK {
                        *slot = rgb_scale(*slot, brightness);
                    }
                }
            }
            MusicReaction::None => {
                self.position += elapsed;
                self.active_frame = current.index_at(self.position).map_or(-1, |i| i as i32);
                current.render(frame, self.position);
            }
        }
    }
}

/// Direction for shifting a painted keyframe across physical key positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShiftDirection {
    Left,
    Right,
    Up,
    Down,
}

/// Shifts a painted 128-cell frame one key in a direction using physical geometry.
#[derive(Debug)]
pub struct KeyShift;

impl KeyShift {
    fn tables() -> &'static [[i32; FRAME_CELL_COUNT]; 4] {
        static TABLES: std::sync::OnceLock<[[i32; FRAME_CELL_COUNT]; 4]> =
            std::sync::OnceLock::new();
        TABLES.get_or_init(|| {
            [
                Self::build(ShiftDirection::Left),
                Self::build(ShiftDirection::Right),
                Self::build(ShiftDirection::Up),
                Self::build(ShiftDirection::Down),
            ]
        })
    }

    pub fn target(cell: usize, direction: ShiftDirection) -> i32 {
        if cell >= FRAME_CELL_COUNT {
            return -1;
        }
        Self::tables()[direction as usize][cell]
    }

    pub fn shift(cells: &[Rgb], direction: ShiftDirection) -> [Rgb; FRAME_CELL_COUNT] {
        let targets = &Self::tables()[direction as usize];
        let mut moved = [RGB_BLACK; FRAME_CELL_COUNT];
        let len = cells.len().min(FRAME_CELL_COUNT);
        for (cell, &c) in cells.iter().enumerate().take(len) {
            let to = targets[cell];
            if to >= 0 && c != RGB_BLACK {
                let idx = to as usize;
                moved[idx] = EffectMath::max(moved[idx], c);
            }
        }
        moved
    }

    fn build(direction: ShiftDirection) -> [i32; FRAME_CELL_COUNT] {
        let (dx, dy) = match direction {
            ShiftDirection::Left => (-1.0, 0.0),
            ShiftDirection::Right => (1.0, 0.0),
            ShiftDirection::Up => (0.0, -1.0),
            ShiftDirection::Down => (0.0, 1.0),
        };
        let mut targets = [-1i32; FRAME_CELL_COUNT];
        for &key in KeyMap::KEYS {
            let Some(from) = PhysicalLayout::for_label(key.label) else {
                continue;
            };
            let half = if dx != 0.0 { from.width } else { from.height } / 2.0;
            let reach = PhysicalLayout::PITCH.max(half + PhysicalLayout::PITCH / 2.0);
            let x = from.center_x() + dx * reach;
            let y = from.center_y() + dy * reach;

            let mut best = -1i32;
            let mut best_gap = PhysicalLayout::PITCH / 2.0;
            let mut best_centre = f64::MAX;
            for &other in KeyMap::KEYS {
                if other.cell == key.cell {
                    continue;
                }
                let Some(r) = PhysicalLayout::for_label(other.label) else {
                    continue;
                };
                let gap_x = (r.x - x).max(x - (r.x + r.width)).max(0.0);
                let gap_y = (r.y - y).max(y - (r.y + r.height)).max(0.0);
                let gap = (gap_x * gap_x + gap_y * gap_y).sqrt();
                let centre = (r.center_x() - x).abs() + (r.center_y() - y).abs();
                if gap < best_gap || ((gap - best_gap).abs() < f64::EPSILON && centre < best_centre)
                {
                    best = other.cell as i32;
                    best_gap = gap;
                    best_centre = centre;
                }
            }
            targets[key.cell] = best;
        }
        targets
    }
}

/// Ready-made starter animations matching RaptorSense `AnimationStarters`.
#[derive(Debug)]
pub struct AnimationStarters;

impl AnimationStarters {
    pub const NAMES: &'static [&'static str] = &["Sweep", "Pulse", "Ripple", "Rainbow Drift"];

    pub fn create(name: &str, color: Rgb) -> Option<KeyAnimation> {
        let frames = match name {
            "Sweep" => Self::sweep(color),
            "Pulse" => Self::pulse(color),
            "Ripple" => Self::ripple(color),
            "Rainbow Drift" | "Rainbow drift" => Self::rainbow_drift(),
            _ => return None,
        };
        Some(KeyAnimation {
            name: name.to_string(),
            frames,
            music: None,
        })
    }

    fn glow(distance: f64, width: f64) -> f64 {
        (1.0 - distance.abs() / width).max(0.0)
    }

    fn paint(color_of: impl Fn(usize) -> Rgb, hold: f64, fade: f64) -> AnimationFrame {
        let mut cells = [RGB_BLACK; FRAME_CELL_COUNT];
        for &cell in KeyGeometry::cells() {
            cells[cell] = color_of(cell);
        }
        AnimationFrame::from_cells(&cells, hold, fade)
    }

    fn sweep(color: Rgb) -> Vec<AnimationFrame> {
        let mut frames = Vec::new();
        let max_at = KeyGeometry::width() + 1.0;
        let mut at = -1.0;
        while at <= max_at {
            frames.push(Self::paint(
                |cell| rgb_scale(color, Self::glow(KeyGeometry::x(cell) - at, 1.6)),
                0.03,
                0.05,
            ));
            at += 1.0;
        }
        frames
    }

    fn pulse(color: Rgb) -> Vec<AnimationFrame> {
        vec![
            Self::paint(|_| color, 0.15, 1.2),
            Self::paint(|_| rgb_scale(color, 0.12), 0.15, 1.2),
        ]
    }

    fn ripple(color: Rgb) -> Vec<AnimationFrame> {
        let cx = KeyGeometry::width() / 2.0;
        let cy = KeyGeometry::height() / 2.0;
        let reach = (cx * cx + cy * cy).sqrt() + 1.0;
        let mut frames = Vec::new();
        let mut radius = 0.0;
        while radius <= reach {
            let strength = 1.0 - 0.6 * radius / reach;
            frames.push(Self::paint(
                |cell| {
                    rgb_scale(
                        color,
                        strength * Self::glow(KeyGeometry::distance(cell, cx, cy) - radius, 1.3),
                    )
                },
                0.03,
                0.06,
            ));
            radius += 0.75;
        }
        frames.push(Self::paint(|_| RGB_BLACK, 0.5, 0.0));
        frames
    }

    fn rainbow_drift() -> Vec<AnimationFrame> {
        const STEPS: usize = 12;
        (0..STEPS)
            .map(|i| {
                let shift = i as f64 * 360.0 / STEPS as f64;
                Self::paint(
                    |cell| rgb_from_hsv(KeyGeometry::u(cell) * 360.0 - shift, 1.0, 1.0),
                    0.0,
                    0.25,
                )
            })
            .collect()
    }
}

/// Wrapper for a built-in hardware effect that previews using the closest software effect.
pub struct KeyboardEffect {
    effect: BuiltInEffect,
    preview: Option<Box<dyn Effect>>,
}

impl std::fmt::Debug for KeyboardEffect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyboardEffect")
            .field("effect", &self.effect)
            .finish_non_exhaustive()
    }
}

impl KeyboardEffect {
    pub fn new(effect: BuiltInEffect) -> Self {
        Self {
            effect,
            preview: None,
        }
    }

    pub fn effect(&self) -> BuiltInEffect {
        self.effect
    }
}

impl Effect for KeyboardEffect {
    fn id(&self) -> &str {
        self.effect.id()
    }
    fn name(&self) -> &str {
        self.effect.name()
    }
    fn category(&self) -> &str {
        EffectCategory::KEYBOARD
    }
    fn is_continuous(&self) -> bool {
        false
    }
    fn built_in_effect(&self) -> Option<(BuiltInEffect, bool)> {
        Some((self.effect, self.effect.uses_color()))
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if self.preview.is_none() {
            self.preview = EffectRegistry::create(self.effect.preview_id());
        }
        if let Some(preview) = self.preview.as_mut() {
            preview.render(frame, ctx);
        }
    }
}

/// 6.6-second startup light show for per-key, 4-zone, and 3-zone keyboards.
#[derive(Debug)]
pub struct StartupShow {
    layout: LaptopLayout,
    start: Option<f64>,
    elapsed: f64,
}

impl StartupShow {
    pub const DURATION: f64 = 6.6;
    const STROBE: f64 = 1.5;
    const SCANNER: f64 = 2.7;
    const POPS: f64 = 4.2;
    const FINALE: f64 = 5.4;

    pub const fn new(layout: LaptopLayout) -> Self {
        Self {
            layout,
            start: None,
            elapsed: 0.0,
        }
    }

    pub fn restart(&mut self) {
        self.start = None;
        self.elapsed = 0.0;
    }

    pub fn elapsed(&self) -> f64 {
        self.elapsed
    }

    pub fn finished(&self) -> bool {
        self.elapsed >= Self::DURATION
    }

    pub fn color_at(u: f64, slot: i32, t: f64) -> Rgb {
        if t < 0.0 || t >= Self::DURATION {
            return RGB_BLACK;
        }
        if t < Self::STROBE {
            let spin = t * 300.0 + t * t * 160.0;
            return rgb_scale(rgb_from_hsv(u * 360.0 - spin, 1.0, 1.0), (t / 0.5).min(1.0));
        }
        if t < Self::SCANNER {
            let step = ((t - Self::STROBE) / 0.15).floor() as i32;
            let left = u < 0.5;
            let lit = if step % 2 == 0 { left } else { !left };
            return if lit {
                rgb_from_hsv((step * 53) as f64, 1.0, 1.0)
            } else {
                RGB_BLACK
            };
        }
        if t < Self::POPS {
            let phase = ((t - Self::SCANNER) / 0.75) % 1.0;
            let pos = if phase < 0.5 {
                phase * 2.0
            } else {
                2.0 - phase * 2.0
            };
            let level = (-(u - pos).abs() * 5.0).exp().max(0.05);
            return rgb_scale(rgb_from_hsv(t * 320.0 + u * 90.0, 1.0, 1.0), level);
        }
        if t < Self::FINALE {
            let step = ((t - Self::POPS) / 0.12).floor() as i32;
            let h = Self::hash(step, slot);
            return if (h & 3) == 0 {
                RGB_BLACK
            } else {
                rgb_from_hsv((h % 360) as f64, 1.0, 1.0)
            };
        }
        let f = t - Self::FINALE;
        if f < 0.12 || (0.3..0.42).contains(&f) {
            return Rgb::new(255, 255, 255);
        }
        if f < 0.6 {
            return RGB_BLACK;
        }
        let fade = 1.0 - (f - 0.6) / (Self::DURATION - Self::FINALE - 0.6);
        rgb_scale(
            rgb_from_hsv(u * 360.0 + f * 200.0, 1.0, 1.0),
            fade.clamp(0.0, 1.0),
        )
    }

    fn hash(a: i32, b: i32) -> u32 {
        let mut h = a
            .wrapping_mul(374_761_393)
            .wrapping_add(b.wrapping_mul(668_265_263))
            .wrapping_add(1_442_695_041) as u32;
        h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
        h ^ (h >> 16)
    }
}

impl Effect for StartupShow {
    fn id(&self) -> &str {
        "startup-show"
    }
    fn name(&self) -> &str {
        "Start-up show"
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let start = *self.start.get_or_insert(ctx.real_time);
        self.elapsed = ctx.real_time - start;
        let t = self.elapsed;
        if self.layout.has_zones() {
            let zone_count = self.layout.zone_count().max(1);
            for &cell in KeyGeometry::cells() {
                if let Some(zone) = ZoneLayout::zone_of(cell, zone_count) {
                    frame.set(
                        cell,
                        Self::color_at((zone as f64 + 0.5) / zone_count as f64, zone as i32, t),
                    );
                }
            }
            return;
        }
        for &cell in KeyGeometry::cells() {
            let u = KeyGeometry::u(cell);
            frame.set(cell, Self::color_at(u, (u * 22.0).floor() as i32, t));
        }
    }
}

/// Dazzling per-key random rainbow crossfade.
#[derive(Debug, Default)]
pub struct DazzlingEffect;

impl Effect for DazzlingEffect {
    fn id(&self) -> &str {
        "dazzling"
    }
    fn name(&self) -> &str {
        "Dazzling"
    }
    fn category(&self) -> &str {
        EffectCategory::CELEBRATIONS
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let phase = (ctx.time / 2.4).max(0.0);
        let cycle = phase as u32;
        let fade = 0.5 - 0.5 * (std::f64::consts::PI * (phase - cycle as f64)).cos();
        for &cell in KeyGeometry::cells() {
            let from = rgb_from_hsv(
                (preview_hash_mix(cell as u32, cycle) % 360) as f64,
                1.0,
                1.0,
            );
            let to = rgb_from_hsv(
                (preview_hash_mix(cell as u32, cycle.wrapping_add(1)) % 360) as f64,
                1.0,
                1.0,
            );
            frame.set(cell, rgb_lerp(from, to, fade));
        }
    }
}

/// Five staggered blue pulses across random keys.
#[derive(Debug, Default)]
pub struct BlueMatrixEffect;

impl Effect for BlueMatrixEffect {
    fn id(&self) -> &str {
        "blue-matrix"
    }
    fn name(&self) -> &str {
        "Matrix"
    }
    fn category(&self) -> &str {
        EffectCategory::ANIMATED
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        let keys = KeyGeometry::cells();
        if keys.is_empty() {
            return;
        }
        let base = Rgb::new(0, 90, 255);
        for i in 0..5u32 {
            let phase = (ctx.time / 5.0 + i as f64 / 5.0).max(0.0);
            let hash = preview_hash_mix(i, phase as u32);
            let cell = keys[(hash as usize) % keys.len()];
            let level = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * phase).cos();
            let cur = frame.get(cell);
            frame.set(cell, EffectMath::max(cur, rgb_scale(base, level)));
        }
    }
}

// ── Hardware Preview Effects (zone keyboards) ─────────────────────────────────

fn render_zone_preview(
    frame: &mut Frame,
    ctx: &EffectContext<'_>,
    f: impl Fn(&mut [Rgb], &EffectContext<'_>),
) {
    let count = ctx
        .settings
        .zone_count
        .clamp(1, ZoneLayout::MAX_CACHED_ZONES);
    let mut zones = [RGB_BLACK; ZoneLayout::MAX_CACHED_ZONES];
    f(&mut zones[..count], ctx);
    ZoneLayout::spread(&zones[..count], frame.cells_mut(), count);
}

#[derive(Debug, Default)]
pub struct HardwareBreathingPreviewEffect;
impl Effect for HardwareBreathingPreviewEffect {
    fn id(&self) -> &str {
        "hw-preview-breathing"
    }
    fn name(&self) -> &str {
        "Breathing (Hardware)"
    }
    fn category(&self) -> &str {
        EffectCategory::KEYBOARD
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zone_preview(frame, ctx, |zones, ctx| {
            let t = ctx.time.max(0.0);
            let cycle = (t / 3.0).floor() as i32;
            let phase = t / 3.0 - cycle as f64;
            let level = 0.5 - 0.5 * (phase * std::f64::consts::TAU).cos();
            let color = rgb_scale(
                rgb_from_hsv((185.0 + cycle as f64 * 137.508) % 360.0, 1.0, 1.0),
                level,
            );
            zones.fill(color);
        });
    }
}

#[derive(Debug, Default)]
pub struct HardwareRipplePreviewEffect;
impl Effect for HardwareRipplePreviewEffect {
    fn id(&self) -> &str {
        "hw-preview-ripple"
    }
    fn name(&self) -> &str {
        "Ripple (Hardware)"
    }
    fn category(&self) -> &str {
        EffectCategory::KEYBOARD
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zone_preview(frame, ctx, |zones, ctx| {
            let count = zones.len();
            if count == 0 {
                return;
            }
            let t = ctx.time.max(0.0);
            let cycle = (t / 1.65).floor() as u32;
            let phase = t / 1.65 - cycle as f64;
            let mut origin = (preview_hash_mix(cycle, 29) as usize) % count;
            if cycle > 0 && count >= 2 {
                let prev = (preview_hash_mix(cycle - 1, 29) as usize) % count;
                if origin == prev {
                    origin =
                        (origin + 1 + (preview_hash_mix(cycle, 53) as usize) % (count - 1)) % count;
                }
            }
            let base_hue =
                (185.0 + cycle as f64 * 137.508 + (preview_hash_mix(cycle, 73) % 60) as f64)
                    % 360.0;
            let max_dist = (origin.max(count - 1 - origin) as f64).max(1.0);
            let front = (phase / 0.68) * (max_dist + 0.6);
            let cycle_fade = if phase > 0.72 {
                Shaping::smooth01(1.0 - (phase - 0.72) / 0.28)
            } else {
                1.0
            };
            for (z, slot) in zones.iter_mut().enumerate() {
                let dist = (z as f64 - origin as f64).abs();
                let behind = front - dist;
                if behind <= 0.0 {
                    continue;
                }
                let attack = if behind < 0.45 {
                    Shaping::smooth01(behind / 0.45)
                } else {
                    1.0
                };
                let x = (behind - 0.45).max(0.0) / 2.1;
                let decay = (-(x * x)).exp();
                let level = attack * decay * cycle_fade;
                if level <= 0.01 {
                    continue;
                }
                let hue = (base_hue + dist * 48.0 + phase * 60.0) % 360.0;
                *slot = rgb_scale(rgb_from_hsv(hue, 1.0, 1.0), level);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct HardwareZoomPreviewEffect;
impl Effect for HardwareZoomPreviewEffect {
    fn id(&self) -> &str {
        "hw-preview-zoom"
    }
    fn name(&self) -> &str {
        "Zoom (Hardware)"
    }
    fn category(&self) -> &str {
        EffectCategory::KEYBOARD
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zone_preview(frame, ctx, |zones, ctx| {
            let t = ctx.time.max(0.0);
            let cycle = (t / 2.0).floor() as i32;
            let phase = t / 2.0 - cycle as f64;
            let envelope = if phase < 0.5 {
                phase * 2.0
            } else {
                (1.0 - phase) * 2.0
            };
            let reach = envelope * 1.25;
            let color = rgb_from_hsv((cycle as f64 * 137.508 + 185.0) % 360.0, 1.0, 1.0);
            let mid = (zones.len().saturating_sub(1)) as f64 * 0.5;
            for (z, slot) in zones.iter_mut().enumerate() {
                let dist = if mid <= 0.0 {
                    0.0
                } else {
                    (z as f64 - mid).abs() / mid
                };
                *slot = rgb_scale(color, Shaping::smooth01((reach - dist * 0.72) / 0.42));
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct HardwareSnakePreviewEffect;
impl Effect for HardwareSnakePreviewEffect {
    fn id(&self) -> &str {
        "hw-preview-snake"
    }
    fn name(&self) -> &str {
        "Snake (Hardware)"
    }
    fn category(&self) -> &str {
        EffectCategory::KEYBOARD
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zone_preview(frame, ctx, |zones, ctx| {
            let count = zones.len();
            if count == 0 {
                return;
            }
            const TAIL: f64 = 1.65;
            let t = ctx.time.max(0.0);
            let leg = (t / 1.05).floor() as i32;
            let phase = t / 1.05 - leg as f64;
            let reverse = (leg & 1) == 1;
            let span = (count.saturating_sub(1) as f64).max(1.0) + TAIL * 0.6;
            let head = if reverse {
                count.saturating_sub(1) as f64 - phase * span + TAIL * 0.3
            } else {
                phase * span - TAIL * 0.3
            };
            let color = rgb_from_hsv((185.0 + (leg / 2) as f64 * 137.508) % 360.0, 1.0, 1.0);
            for (z, slot) in zones.iter_mut().enumerate() {
                let behind = if reverse {
                    z as f64 - head
                } else {
                    head - z as f64
                };
                if !(-0.55..=TAIL).contains(&behind) {
                    continue;
                }
                let level = if behind < 0.0 {
                    Shaping::smooth01(1.0 + behind / 0.55)
                } else {
                    (1.0 - behind / TAIL).max(0.0).powf(1.6)
                };
                *slot = rgb_scale(color, level);
            }
        });
    }
}

#[derive(Debug, Default)]
pub struct HardwareDiscoPreviewEffect;
impl Effect for HardwareDiscoPreviewEffect {
    fn id(&self) -> &str {
        "hw-preview-disco"
    }
    fn name(&self) -> &str {
        "Disco (Hardware)"
    }
    fn category(&self) -> &str {
        EffectCategory::KEYBOARD
    }
    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        render_zone_preview(frame, ctx, |zones, ctx| {
            let count = zones.len();
            if count == 0 {
                return;
            }
            let step_pos = ctx.time.max(0.0) / 0.34;
            let tick = step_pos.floor() as u32;
            let pulse = 1.0 - 0.16 * (step_pos - tick as f64);
            let z0 = (preview_hash_mix(tick, 11) as usize) % count;
            let hue0 = (preview_hash_mix(tick, 73) as f64 / u32::MAX as f64) * 360.0;
            zones[z0] = rgb_scale(rgb_from_hsv(hue0, 1.0, 1.0), pulse);
            if count >= 2 {
                let z1 = (z0 + 1 + (preview_hash_mix(tick, 37) as usize) % (count - 1)) % count;
                let hue1 =
                    (hue0 + 70.0 + (preview_hash_mix(tick, 139) as f64 / u32::MAX as f64) * 220.0)
                        % 360.0;
                zones[z1] = rgb_scale(rgb_from_hsv(hue1, 1.0, 1.0), pulse);
            }
        });
    }
}

pub(crate) fn create_basic(id: &str) -> Option<Box<dyn Effect>> {
    match id {
        "static" => Some(Box::new(StaticEffect)),
        "custom" => Some(Box::new(PaintedEffect::new())),
        "animation" => Some(Box::new(AnimationEffect::new())),
        "dazzling" => Some(Box::new(DazzlingEffect)),
        "blue-matrix" => Some(Box::new(BlueMatrixEffect)),
        "hw-preview-breathing" => Some(Box::new(HardwareBreathingPreviewEffect)),
        "hw-preview-ripple" => Some(Box::new(HardwareRipplePreviewEffect)),
        "hw-preview-zoom" => Some(Box::new(HardwareZoomPreviewEffect)),
        "hw-preview-snake" => Some(Box::new(HardwareSnakePreviewEffect)),
        "hw-preview-disco" => Some(Box::new(HardwareDiscoPreviewEffect)),
        other => BuiltInEffect::ALL
            .iter()
            .copied()
            .find(|e| e.id() == other)
            .map(|e| Box::new(KeyboardEffect::new(e)) as Box<dyn Effect>),
    }
}
