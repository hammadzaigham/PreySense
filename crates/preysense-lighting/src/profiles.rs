// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lighting profiles, animation timelines, bounded Effect-to-Animation capture,
//! custom swatches, favorites, and RaptorSense shared-animation slug validation.
//!
//! Deliberately decoupled from file I/O so `preysense-config::lighting_doc` can
//! persist these structs lazily inside `lighting.json` with `serde`.

use std::collections::HashMap;
use std::sync::Arc;

use crate::effects::{
    AnimationEffect, AnimationFrame, AnimationStarters, CompiledAnimation, EffectRegistry, Frame,
    KeyAnimation, PaintedEffect, RGB_BLACK, RGB_PREDATOR_TEAL, Rgb, rgb_format_hex, rgb_from_hsv,
    rgb_parse_hex,
};
use crate::engine::UnifiedLightingEngine;
use crate::layouts::KeyMap;

/// Maximum imported animation size in bytes (500 full frames are well under 2 MB).
pub const MAX_ANIMATION_IMPORT_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_PROFILE_NAME_LENGTH: usize = 60;

/// Light bar built-in modes preserved for RaptorSense profile round-trips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LightBarMode {
    Breathing = 1,
    Neon = 2,
    Rainbow = 3,
    Wave = 4,
    Ripple = 5,
    Scanner = 6,
    Strobe = 7,
}

/// Optional light-bar section inside a lighting profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightBarRequest {
    pub mode: Option<LightBarMode>,
    pub color: String,
    pub zones: Vec<String>,
    pub brightness: u8,
    pub speed: u8,
}

impl Default for LightBarRequest {
    fn default() -> Self {
        Self {
            mode: None,
            color: rgb_format_hex(RGB_PREDATOR_TEAL),
            zones: Vec::new(),
            brightness: 100,
            speed: 5,
        }
    }
}

/// Saved lighting setup capturing effect, colors, speed, overlay, brightness, painted keys, and animation.
#[derive(Debug, Clone, PartialEq)]
pub struct LightingProfile {
    pub name: String,
    pub effect: String,
    pub color: String,
    pub color2: String,
    pub speed: f64,
    pub auto_color: bool,
    pub overlay: Option<String>,
    /// `0..=100` brightness, or `None` (`-1` in legacy C#) to leave brightness unchanged.
    pub brightness: Option<u8>,
    pub keys: HashMap<String, String>,
    pub animation: Option<String>,
    pub light_bar: Option<LightBarRequest>,
}

impl Default for LightingProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            effect: "static".into(),
            color: rgb_format_hex(RGB_PREDATOR_TEAL),
            color2: "FF0080".into(),
            speed: 1.0,
            auto_color: false,
            overlay: None,
            brightness: None,
            keys: HashMap::new(),
            animation: None,
            light_bar: None,
        }
    }
}

impl LightingProfile {
    /// Captures the active engine state and painted layout into a profile snapshot.
    pub fn capture(
        name: impl Into<String>,
        engine: &UnifiedLightingEngine,
        painted: &PaintedEffect,
        active_animation_name: Option<String>,
        light_bar: Option<LightBarRequest>,
    ) -> Self {
        let settings = engine.settings();
        Self {
            name: name.into(),
            light_bar,
            effect: engine.effect_id().to_string(),
            animation: if engine.effect_id() == "animation" {
                active_animation_name
            } else {
                None
            },
            color: rgb_format_hex(settings.color),
            color2: rgb_format_hex(settings.color2),
            speed: settings.speed,
            auto_color: settings.auto_color,
            overlay: engine.overlay_id().map(str::to_string),
            brightness: Some(engine.brightness_percent()),
            keys: painted.export_map(),
        }
    }

    /// Applies this profile to `engine` and `painted`, optionally resolving `animation`.
    pub fn apply_to<F>(
        &self,
        engine: &mut UnifiedLightingEngine,
        painted: &PaintedEffect,
        load_animation: F,
    ) where
        F: FnOnce(&str) -> Option<KeyAnimation>,
    {
        engine.update_settings(|s| {
            if let Some(c1) = rgb_parse_hex(&self.color) {
                s.color = c1;
            }
            if let Some(c2) = rgb_parse_hex(&self.color2) {
                s.color2 = c2;
            }
            s.speed = if self.speed.is_finite() {
                self.speed.clamp(0.1, 4.0)
            } else {
                1.0
            };
            s.auto_color = self.auto_color;
        });

        if let Some(bri) = self.brightness {
            engine.set_brightness_percent(bri.min(100));
        }

        painted.load_map(&self.keys);

        let effect: Box<dyn crate::effects::Effect> =
            if self.effect.eq_ignore_ascii_case("animation") {
                let loaded = self
                    .animation
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .and_then(load_animation);
                if let Some(anim) = loaded {
                    let mut fx = AnimationEffect::new();
                    fx.show(Some(Arc::new(anim.compile())), -1, true);
                    Box::new(fx)
                } else {
                    Box::new(painted.clone())
                }
            } else {
                EffectRegistry::create(&self.effect).unwrap_or_else(|| Box::new(painted.clone()))
            };
        engine.set_effect(effect);

        let overlay = self
            .overlay
            .as_deref()
            .and_then(EffectRegistry::create)
            .filter(|fx| fx.works_as_overlay());
        engine.set_overlay(overlay);
    }
}

/// Bounded animation timeline wrapping a `KeyAnimation` with safe editing helpers.
#[derive(Debug, Clone, Default)]
pub struct AnimationTimeline {
    pub animation: KeyAnimation,
}

impl AnimationTimeline {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            animation: KeyAnimation {
                name: clean_name(&name.into()),
                frames: Vec::new(),
                music: None,
            },
        }
    }

    pub fn push_frame(&mut self, frame: AnimationFrame) -> bool {
        if self.animation.frames.len() >= KeyAnimation::MAX_FRAMES {
            return false;
        }
        self.animation.frames.push(frame);
        true
    }

    pub fn total_duration_seconds(&self) -> f64 {
        self.animation.compile().length
    }

    pub fn compile(&self) -> CompiledAnimation {
        self.animation.compile()
    }
}

/// Bounded Effect-to-Animation capture recorder that coalesces consecutive identical frames.
#[derive(Debug)]
pub struct EffectCaptureRecorder {
    name: String,
    frames: Vec<AnimationFrame>,
    last_cells: Option<[Rgb; Frame::CELL_COUNT]>,
    max_frames: usize,
    frame_hold: f64,
}

impl EffectCaptureRecorder {
    pub fn new(name: impl Into<String>, fps: u32, max_frames: usize) -> Self {
        let clamped_max = max_frames.clamp(1, KeyAnimation::MAX_FRAMES);
        let hold = (1.0 / fps.clamp(1, 60) as f64).max(CompiledAnimation::MIN_FRAME_SECONDS);
        Self {
            name: clean_name(&name.into()),
            frames: Vec::with_capacity(clamped_max.min(64)),
            last_cells: None,
            max_frames: clamped_max,
            frame_hold: hold,
        }
    }

    /// Records a frame; merges hold duration if identical to previous frame.
    /// Returns `false` once the bounded capacity is reached.
    pub fn record(&mut self, frame: &Frame) -> bool {
        let cells = *frame.cells();
        if self.last_cells.as_ref() == Some(&cells)
            && let Some(prev) = self.frames.last_mut()
        {
            prev.hold = (prev.hold + self.frame_hold).min(AnimationFrame::MAX_HOLD);
            return true;
        }
        if self.frames.len() >= self.max_frames {
            return false;
        }
        self.frames
            .push(AnimationFrame::from_cells(&cells, self.frame_hold, 0.0));
        self.last_cells = Some(cells);
        true
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn is_full(&self) -> bool {
        self.frames.len() >= self.max_frames
    }

    pub fn finish(self) -> KeyAnimation {
        KeyAnimation {
            name: if self.name.is_empty() {
                "Captured".into()
            } else {
                self.name
            },
            frames: self.frames,
            music: None,
        }
        .cleaned()
    }
}

/// Bounded custom color swatches (`#RRGGBB` uppercase normalized, deduplicated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomSwatches {
    swatches: Vec<String>,
    max_len: usize,
}

impl Default for CustomSwatches {
    fn default() -> Self {
        Self::new(Self::DEFAULT_MAX)
    }
}

impl CustomSwatches {
    pub const DEFAULT_MAX: usize = 32;

    pub fn new(max_len: usize) -> Self {
        Self {
            swatches: Vec::new(),
            max_len: max_len.max(1),
        }
    }

    pub fn items(&self) -> &[String] {
        &self.swatches
    }

    pub fn add(&mut self, hex: &str) -> bool {
        let Some(rgb) = rgb_parse_hex(hex) else {
            return false;
        };
        let norm = rgb_format_hex(rgb);
        if self.swatches.iter().any(|s| s == &norm) {
            return false;
        }
        if self.swatches.len() >= self.max_len {
            self.swatches.remove(0);
        }
        self.swatches.push(norm);
        true
    }

    pub fn remove(&mut self, hex: &str) -> bool {
        let Some(rgb) = rgb_parse_hex(hex) else {
            return false;
        };
        let norm = rgb_format_hex(rgb);
        let before = self.swatches.len();
        self.swatches.retain(|s| s != &norm);
        self.swatches.len() != before
    }
}

/// User favorite effect IDs (case-insensitive deduplication preserving insertion order).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FavoriteEffects {
    ids: Vec<String>,
}

impl FavoriteEffects {
    pub fn items(&self) -> &[String] {
        &self.ids
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|s| s.eq_ignore_ascii_case(id))
    }

    pub fn toggle(&mut self, id: &str) -> bool {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return false;
        }
        if let Some(pos) = self
            .ids
            .iter()
            .position(|s| s.eq_ignore_ascii_case(trimmed))
        {
            self.ids.remove(pos);
            false
        } else {
            self.ids.push(trimmed.to_ascii_lowercase());
            true
        }
    }
}

/// Community shared animation metadata matching RaptorSense `site/animations/index.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedAnimationInfo {
    pub file: String,
    pub name: String,
    pub author: String,
    pub about: String,
    pub frames: usize,
    pub music: Option<String>,
    pub added: String,
}

impl SharedAnimationInfo {
    pub fn slug(&self) -> &str {
        self.file.strip_suffix(".json").unwrap_or(&self.file)
    }
}

/// Validates a RaptorSense community animation slug (`^[a-z0-9][a-z0-9-]{0,79}$`).
pub fn is_valid_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    if bytes.is_empty() || bytes.len() > 80 {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Parses a `raptorsense://add-animation/<slug>` link into its normalized slug.
pub fn slug_from_link(link: &str) -> Option<String> {
    let trimmed = link.trim();
    let prefix = "raptorsense://add-animation/";
    let head = trimmed.get(..prefix.len())?;
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let mut slug = trimmed[prefix.len()..].trim_end_matches('/');
    if slug.is_empty() {
        return None;
    }
    if let Some(cut) = slug.find(['?', '#']) {
        slug = &slug[..cut];
    }
    let mut lower = slug.to_ascii_lowercase();
    if let Some(stripped) = lower.strip_suffix(".json") {
        lower = stripped.to_string();
    }
    is_valid_slug(&lower).then_some(lower)
}

/// Strips control characters and enforces `MAX_PROFILE_NAME_LENGTH`.
pub fn clean_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    clean
        .trim()
        .chars()
        .take(MAX_PROFILE_NAME_LENGTH)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Sanitizes a profile or animation name into a Windows-safe `<name>.json` filename.
pub fn safe_json_filename(name: &str) -> String {
    let mut safe: String = name
        .trim()
        .chars()
        .map(|ch| {
            if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control()
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    if safe.is_empty() || safe == "." || safe == ".." || is_reserved_windows_name(&safe) {
        safe.insert(0, '_');
    }
    safe.push_str(".json");
    safe
}

fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

/// Picks `stem` if unused, or `"stem 2"`, `"stem 3"`, ...
pub fn unique_name(stem: &str, mut exists: impl FnMut(&str) -> bool) -> String {
    let trimmed = stem.trim();
    if !exists(trimmed) {
        return trimmed.to_string();
    }
    let mut i = 2u32;
    loop {
        let candidate = format!("{trimmed} {i}");
        if !exists(&candidate) {
            return candidate;
        }
        i += 1;
    }
}

/// Normalizes lighting effect and UI labels into consistent US English Title Case.
pub fn normalize_lighting_display_name(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "your animation" | "custom animation" => return "Custom Animation".to_string(),
        "rainbow wave" | "rainbow-wave" => return "Rainbow Wave".to_string(),
        "static color" | "static colour" => return "Static Color".to_string(),
        "color wave" | "colour wave" | "color-wave" | "colour-wave" => {
            return "Color Wave".to_string();
        }
        "edit as animation" => return "Edit as Animation".to_string(),
        "rainbow drift" | "rainbow-drift" => return "Rainbow Drift".to_string(),
        "radialrainbow" | "radial rainbow" | "radial-rainbow" => {
            return "Radial Rainbow".to_string();
        }
        "spiral galaxy" | "spiral-galaxy" => return "Spiral Galaxy".to_string(),
        "ping pong" | "ping-pong" => return "Ping Pong".to_string(),
        "start-up show" | "startup show" => return "Startup Show".to_string(),
        "rain drop" | "raindrop" => return "Raindrop".to_string(),
        _ => {}
    }

    // Split into alternating word and delimiter segments so punctuation like hyphens
    // and parentheses is preserved while normalizing UK spellings, acronyms, and casing.
    let mut parts: Vec<(bool, String)> = Vec::new();
    let mut cur = String::new();
    let mut cur_is_word = false;
    for ch in trimmed.chars() {
        let is_word = ch.is_alphanumeric() || ch == '\'';
        if !cur.is_empty() && is_word != cur_is_word {
            parts.push((cur_is_word, std::mem::take(&mut cur)));
        }
        cur_is_word = is_word;
        cur.push(ch);
    }
    if !cur.is_empty() {
        parts.push((cur_is_word, cur));
    }

    let word_indices: Vec<usize> = parts
        .iter()
        .enumerate()
        .filter_map(|(i, (is_word, _))| is_word.then_some(i))
        .collect();
    let first_word_idx = word_indices.first().copied();
    let last_word_idx = word_indices.last().copied();

    let mut out = String::with_capacity(trimmed.len() + 2);
    for (i, (is_word, seg)) in parts.into_iter().enumerate() {
        if !is_word {
            out.push_str(&seg);
            continue;
        }
        let lower = seg.to_ascii_lowercase();
        let us = match lower.as_str() {
            "colour" => "color".to_string(),
            "colours" => "colors".to_string(),
            "equaliser" => "equalizer".to_string(),
            "equalisers" => "equalizers".to_string(),
            _ => lower,
        };
        if matches!(
            us.as_str(),
            "dna" | "hud" | "vu" | "rgb" | "led" | "usb" | "cpu" | "gpu" | "fps" | "hdr"
        ) {
            out.push_str(&us.to_ascii_uppercase());
            continue;
        }
        let after_open_paren = i > 0 && out.ends_with('(');
        let is_minor = matches!(
            us.as_str(),
            "and" | "as" | "at" | "by" | "for" | "in" | "of" | "on" | "or" | "the" | "to"
        );
        if is_minor && Some(i) != first_word_idx && Some(i) != last_word_idx && !after_open_paren {
            out.push_str(&us);
        } else {
            let mut chars = us.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    out
}

/// Canonical display names of all 8 bundled RaptorSense starter animations (US English Title Case).
pub const BUNDLED_ANIMATION_NAMES: &[&str] = &[
    "Sweep",
    "Pulse",
    "Ripple",
    "Waterfall",
    "Rainbow Drift",
    "Ping Pong",
    "Spiral Galaxy",
    "Radial Rainbow",
];

/// Returns metadata for all 8 bundled RaptorSense animations (zero runtime file dependencies).
pub fn bundled_animation_catalog() -> Vec<SharedAnimationInfo> {
    vec![
        SharedAnimationInfo {
            file: "sweep.json".into(),
            name: "Sweep".into(),
            author: "RaptorSense".into(),
            about: "A soft column of light crossing the keyboard from left to right.".into(),
            frames: 21,
            music: None,
            added: "2026-11-20".into(),
        },
        SharedAnimationInfo {
            file: "pulse.json".into(),
            name: "Pulse".into(),
            author: "RaptorSense".into(),
            about: "The whole keyboard slowly breathing between bright and dim.".into(),
            frames: 2,
            music: None,
            added: "2026-11-20".into(),
        },
        SharedAnimationInfo {
            file: "ripple.json".into(),
            name: "Ripple".into(),
            author: "RaptorSense".into(),
            about: "A ring spreading out from the middle of the keyboard.".into(),
            frames: 16,
            music: None,
            added: "2026-11-20".into(),
        },
        SharedAnimationInfo {
            file: "waterfall.json".into(),
            name: "Waterfall".into(),
            author: "RaptorSense".into(),
            about: "A band of light falling from the F keys to the space bar.".into(),
            frames: 14,
            music: None,
            added: "2026-11-20".into(),
        },
        SharedAnimationInfo {
            file: "rainbow-drift.json".into(),
            name: "Rainbow Drift".into(),
            author: "RaptorSense".into(),
            about: "A rainbow across the keyboard, sliding sideways.".into(),
            frames: 12,
            music: None,
            added: "2026-11-20".into(),
        },
        SharedAnimationInfo {
            file: "ping-pong.json".into(),
            name: "Ping Pong".into(),
            author: "Anon".into(),
            about: "Tried to make an animation like ping pong.".into(),
            frames: 13,
            music: None,
            added: "2026-12-02".into(),
        },
        SharedAnimationInfo {
            file: "spiral-galaxy.json".into(),
            name: "Spiral Galaxy".into(),
            author: "ThePanther".into(),
            about: "Spiral with Rainbow.".into(),
            frames: 12,
            music: None,
            added: "2026-12-15".into(),
        },
        SharedAnimationInfo {
            file: "radialrainbow.json".into(),
            name: "Radial Rainbow".into(),
            author: "ThePanther".into(),
            about: "A smooth radial rainbow rotating across the keyboard.".into(),
            frames: 180,
            music: None,
            added: "2026-12-15".into(),
        },
    ]
}

/// Builds any of the 8 bundled RaptorSense animations by name or slug without external files.
pub fn create_bundled_animation(name_or_slug: &str, color: Rgb) -> Option<KeyAnimation> {
    let key = name_or_slug
        .trim()
        .strip_suffix(".json")
        .unwrap_or(name_or_slug.trim())
        .to_ascii_lowercase();
    match key.as_str() {
        "sweep" => AnimationStarters::create("Sweep", color),
        "pulse" => AnimationStarters::create("Pulse", color),
        "ripple" => AnimationStarters::create("Ripple", color),
        "rainbow drift" | "rainbow-drift" => {
            let mut anim = AnimationStarters::create("Rainbow Drift", color)?;
            anim.name = "Rainbow Drift".into();
            Some(anim)
        }
        "waterfall" => Some(build_waterfall_animation()),
        "ping pong" | "ping-pong" => Some(build_ping_pong_animation()),
        "spiral galaxy" | "spiral-galaxy" => Some(build_spiral_galaxy_animation()),
        "radial rainbow" | "radialrainbow" | "radial-rainbow" => {
            Some(build_radial_rainbow_animation())
        }
        _ => None,
    }
}

fn rgb_from_u32(rgb: u32) -> Rgb {
    Rgb::new((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn build_waterfall_animation() -> KeyAnimation {
    const FRAME_COUNT: usize = 14;
    let max_row = (KeyMap::ROWS.saturating_sub(1)) as f64;
    let mut frames = Vec::with_capacity(FRAME_COUNT);
    for fi in 0..FRAME_COUNT {
        // Sweep a bright emerald band top-to-bottom across physical rows (5 -> 0).
        let head = max_row - (fi as f64) * 0.5;
        let mut keys = HashMap::new();
        for key in KeyMap::KEYS {
            let delta = key.row() as f64 - head;
            let level = if (-0.5..=0.5).contains(&delta) {
                1.0
            } else if delta > 0.5 && delta <= 1.25 {
                0.36
            } else if (-1.25..-0.5).contains(&delta) {
                0.48
            } else {
                0.0
            };
            if level > 0.0 {
                let rgb = Rgb::new(
                    (0x2D as f64 * level).round() as u8,
                    (0xB6 as f64 * level).round() as u8,
                    (0x84 as f64 * level).round() as u8,
                );
                keys.insert(key.label.to_string(), rgb_format_hex(rgb));
            }
        }
        frames.push(AnimationFrame {
            hold: 0.04,
            fade: 0.06,
            keys,
        });
    }
    KeyAnimation {
        name: "Waterfall".into(),
        frames,
        music: None,
    }
}

fn build_ping_pong_animation() -> KeyAnimation {
    let frames = PING_PONG_FRAMES
        .iter()
        .map(|items| {
            let mut keys = HashMap::with_capacity(items.len());
            for &(idx, rgb) in *items {
                if let Some(k) = KeyMap::KEYS.get(usize::from(idx)) {
                    keys.insert(k.label.to_string(), rgb_format_hex(rgb_from_u32(rgb)));
                }
            }
            AnimationFrame {
                hold: 0.5,
                fade: 0.0,
                keys,
            }
        })
        .collect();
    KeyAnimation {
        name: "Ping Pong".into(),
        frames,
        music: None,
    }
}

fn build_spiral_galaxy_animation() -> KeyAnimation {
    const FRAME_COUNT: usize = 12;
    let cx = (KeyMap::COLUMNS.saturating_sub(1)) as f64 * 0.5;
    let cy = (KeyMap::ROWS.saturating_sub(1)) as f64 * 0.5;
    let mut frames = Vec::with_capacity(FRAME_COUNT);
    for fi in 0..FRAME_COUNT {
        let phase = fi as f64 * std::f64::consts::TAU / FRAME_COUNT as f64;
        let mut keys = HashMap::with_capacity(KeyMap::KEYS.len());
        for key in KeyMap::KEYS {
            let dx = key.column() as f64 - cx;
            let dy = (key.row() as f64 - cy) * 1.3;
            let dist = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx);
            let arm = (2.0 * (angle + dist * 0.42 - phase)).cos();
            let val = (0.08 + 0.92 * (arm * 0.5 + 0.5).powf(2.4)).clamp(0.0, 1.0);
            let hue = (angle.to_degrees() + dist * 24.0 - fi as f64 * 30.0).rem_euclid(360.0);
            let rgb = rgb_from_hsv(hue, 1.0, val);
            if rgb != RGB_BLACK {
                keys.insert(key.label.to_string(), rgb_format_hex(rgb));
            }
        }
        frames.push(AnimationFrame {
            hold: 0.0,
            fade: 0.3333,
            keys,
        });
    }
    KeyAnimation {
        name: "Spiral Galaxy".into(),
        frames,
        music: None,
    }
}

fn build_radial_rainbow_animation() -> KeyAnimation {
    const FRAME_COUNT: usize = 180;
    let cx = (KeyMap::COLUMNS.saturating_sub(1)) as f64 * 0.5;
    let cy = (KeyMap::ROWS.saturating_sub(1)) as f64 * 0.5;
    let base_hues: Vec<(&'static str, f64)> = KeyMap::KEYS
        .iter()
        .map(|key| {
            let dx = key.column() as f64 - cx;
            let dy = (key.row() as f64 - cy) * 1.2;
            (key.label, dy.atan2(dx).to_degrees().rem_euclid(360.0))
        })
        .collect();
    let mut frames = Vec::with_capacity(FRAME_COUNT);
    for fi in 0..FRAME_COUNT {
        let shift = fi as f64 * 2.0;
        let mut keys = HashMap::with_capacity(base_hues.len());
        for &(label, base_hue) in &base_hues {
            let hue = (base_hue - shift).rem_euclid(360.0);
            keys.insert(
                label.to_string(),
                rgb_format_hex(rgb_from_hsv(hue, 1.0, 1.0)),
            );
        }
        frames.push(AnimationFrame {
            hold: 0.01667,
            fade: 0.0,
            keys,
        });
    }
    KeyAnimation {
        name: "Radial Rainbow".into(),
        frames,
        music: None,
    }
}

const PING_PONG_FRAMES: &[&[(u8, u32)]] = &[
    &[(0, 0x0300C7), (6, 0x0300C7), (9, 0x005AFF), (15, 0xFFFFFF)],
    &[(6, 0x005AFF), (9, 0x005AFF), (14, 0x005AFF), (22, 0xFFFFFF)],
    &[(20, 0x005AFF), (23, 0xFFFFFF)],
    &[(20, 0x005AFF), (24, 0xFFFFFF)],
    &[(20, 0x005AFF), (30, 0xFFFFFF)],
    &[
        (34, 0xFFFFFF),
        (51, 0x005AFF),
        (62, 0x005AFF),
        (68, 0x005AFF),
    ],
    &[
        (51, 0x005AFF),
        (53, 0xFFFFFF),
        (62, 0x005AFF),
        (68, 0x005AFF),
    ],
    &[
        (51, 0x005AFF),
        (57, 0xFFFFFF),
        (62, 0x005AFF),
        (68, 0x005AFF),
    ],
    &[
        (62, 0x005AFF),
        (68, 0x005AFF),
        (69, 0xFFFFFF),
        (73, 0x005AFF),
    ],
    &[
        (68, 0x005AFF),
        (70, 0xFFFFFF),
        (73, 0x005AFF),
        (79, 0x005AFF),
    ],
    &[
        (71, 0xFFFFFF),
        (73, 0x005AFF),
        (79, 0x005AFF),
        (83, 0x005AFF),
    ],
    &[
        (79, 0x005AFF),
        (83, 0x005AFF),
        (85, 0xFFFFFF),
        (89, 0x005AFF),
    ],
    &[
        (83, 0x005AFF),
        (89, 0x005AFF),
        (94, 0x005AFF),
        (97, 0xFFFFFF),
    ],
];

/// Unused helper guard verifying `RGB_BLACK` is referenced cleanly.
#[allow(dead_code)]
fn _black() -> Rgb {
    RGB_BLACK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_eight_raptorsense_starters_load_and_compile_cleanly() {
        let catalog = bundled_animation_catalog();
        assert_eq!(catalog.len(), 8);
        assert_eq!(BUNDLED_ANIMATION_NAMES.len(), 8);

        for info in &catalog {
            let by_name = create_bundled_animation(&info.name, RGB_PREDATOR_TEAL)
                .unwrap_or_else(|| panic!("missing starter by name: {}", info.name));
            let by_slug = create_bundled_animation(info.slug(), RGB_PREDATOR_TEAL)
                .unwrap_or_else(|| panic!("missing starter by slug: {}", info.slug()));
            assert_eq!(
                by_name.frames.len(),
                info.frames,
                "frame count for {}",
                info.name
            );
            assert_eq!(
                by_slug.frames.len(),
                info.frames,
                "slug frame count for {}",
                info.slug()
            );

            let compiled = by_name.compile();
            assert_eq!(compiled.count(), info.frames);
            assert!(compiled.length > 0.0, "non-zero duration for {}", info.name);

            let mut frame = Frame::new();
            compiled.render(&mut frame, 0.0);
            assert!(
                frame.cells().iter().any(|&c| c != RGB_BLACK),
                "expected lit cells in frame 0 of {}",
                info.name
            );
        }

        // Alias normalization for RadialRainbow & Rainbow drift.
        assert_eq!(
            create_bundled_animation("RadialRainbow", RGB_PREDATOR_TEAL)
                .unwrap()
                .frames
                .len(),
            180
        );
        assert_eq!(
            create_bundled_animation("Rainbow drift", RGB_PREDATOR_TEAL)
                .unwrap()
                .name,
            "Rainbow Drift"
        );
    }

    #[test]
    fn normalizes_us_english_title_case_lighting_nouns() {
        assert_eq!(
            normalize_lighting_display_name("Your animation"),
            "Custom Animation"
        );
        assert_eq!(
            normalize_lighting_display_name("Rainbow wave"),
            "Rainbow Wave"
        );
        assert_eq!(
            normalize_lighting_display_name("Static colour"),
            "Static Color"
        );
        assert_eq!(normalize_lighting_display_name("Colour wave"), "Color Wave");
        assert_eq!(
            normalize_lighting_display_name("Edit as animation"),
            "Edit as Animation"
        );
        assert_eq!(
            normalize_lighting_display_name("Rainbow drift"),
            "Rainbow Drift"
        );
        assert_eq!(
            normalize_lighting_display_name("RadialRainbow"),
            "Radial Rainbow"
        );
        assert_eq!(
            normalize_lighting_display_name("Two-tone sweep"),
            "Two-Tone Sweep"
        );
        assert_eq!(
            normalize_lighting_display_name("Fill and empty"),
            "Fill and Empty"
        );
        assert_eq!(normalize_lighting_display_name("Lava lamp"), "Lava Lamp");
        assert_eq!(
            normalize_lighting_display_name("Breathing wave"),
            "Breathing Wave"
        );
        assert_eq!(
            normalize_lighting_display_name("Colour chase"),
            "Color Chase"
        );
        assert_eq!(
            normalize_lighting_display_name("Colour drift"),
            "Color Drift"
        );
        assert_eq!(
            normalize_lighting_display_name("Row equaliser"),
            "Row Equalizer"
        );
        assert_eq!(
            normalize_lighting_display_name("8-bit rainbow"),
            "8-Bit Rainbow"
        );
        assert_eq!(normalize_lighting_display_name("DNA helix"), "DNA Helix");
        assert_eq!(normalize_lighting_display_name("HUD rings"), "HUD Rings");
        assert_eq!(normalize_lighting_display_name("VU meter"), "VU Meter");
        assert_eq!(
            normalize_lighting_display_name("Paint as you type"),
            "Paint as You Type"
        );
        assert_eq!(
            normalize_lighting_display_name("Game of Life"),
            "Game of Life"
        );
        assert_eq!(
            normalize_lighting_display_name("Start-up show"),
            "Startup Show"
        );
        assert_eq!(
            normalize_lighting_display_name("Custom (paint keys)"),
            "Custom (Paint Keys)"
        );
        assert_eq!(normalize_lighting_display_name("Moiré"), "Moiré");
    }

    #[test]
    fn slug_from_link_handles_multibyte_utf8_prefix_boundary() {
        assert_eq!(slug_from_link("raptorsense://add-animationé"), None);
        assert_eq!(slug_from_link("raptorsense://add-animation/"), None);
        assert_eq!(
            slug_from_link("raptorsense://add-animation/aurora-wave.json"),
            Some("aurora-wave".to_string())
        );
    }
}
