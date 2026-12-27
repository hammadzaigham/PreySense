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
    AnimationEffect, AnimationFrame, CompiledAnimation, EffectRegistry, Frame, KeyAnimation,
    PaintedEffect, RGB_BLACK, RGB_PREDATOR_TEAL, Rgb, rgb_format_hex, rgb_parse_hex,
};
use crate::engine::UnifiedLightingEngine;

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
    if trimmed.len() <= prefix.len() || !trimmed[..prefix.len()].eq_ignore_ascii_case(prefix) {
        return None;
    }
    let mut slug = trimmed[prefix.len()..].trim_end_matches('/');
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

/// Unused helper guard verifying `RGB_BLACK` is referenced cleanly.
#[allow(dead_code)]
fn _black() -> Rgb {
    RGB_BLACK
}
