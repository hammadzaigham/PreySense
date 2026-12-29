// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lossless bidirectional bridge and lazy persistence helpers between
//! `preysense-lighting` domain models and `preysense_config::lighting_doc`.
//!
//! `lighting.json` is never created on disk when the library is empty and the file
//! does not yet exist. Animation imports inherit the 5 MB limit, frame sanitization,
//! and collision-free unique naming enforced by `LightingDocumentStore`.

use std::collections::{BTreeMap, HashMap};

use preysense_config::atomic::AtomicWriteOutcome;
use preysense_config::lighting_doc as doc;

use crate::effects::{AnimationFrame, KeyAnimation, MusicReaction, rgb_format_hex, rgb_parse_hex};
use crate::profiles::{
    CustomSwatches, FavoriteEffects, LightBarMode, LightBarRequest, LightingProfile,
};

/// Lossless aggregate of user lighting library data persisted in `lighting.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightingLibrary {
    pub favorites: FavoriteEffects,
    pub swatches: CustomSwatches,
    pub animations: Vec<KeyAnimation>,
}

impl LightingLibrary {
    /// Returns `true` when there are no favorites, swatches, or animations.
    pub fn is_empty(&self) -> bool {
        self.favorites.items().is_empty()
            && self.swatches.items().is_empty()
            && self.animations.is_empty()
    }

    /// Converts this library into the serializable `preysense_config::lighting_doc::LightingDocument`.
    pub fn to_document(&self) -> doc::LightingDocument {
        doc::LightingDocument {
            favorites: favorites_to_doc(&self.favorites),
            swatches: swatches_to_doc(&self.swatches),
            animations: self
                .animations
                .iter()
                .filter(|a| !a.name.trim().is_empty())
                .map(animation_to_doc)
                .collect(),
        }
    }

    /// Reconstructs a `LightingLibrary` from a persisted `LightingDocument`.
    pub fn from_document(document: &doc::LightingDocument) -> Self {
        Self {
            favorites: favorites_from_doc(&document.favorites),
            swatches: swatches_from_doc(&document.swatches),
            animations: document.animations.iter().map(animation_from_doc).collect(),
        }
    }

    /// Lazily loads `lighting.json` without creating the file or parent directory when absent.
    pub fn load_from_store(
        store: &doc::LightingDocumentStore,
    ) -> Result<Self, doc::LightingDocError> {
        Ok(match store.load()? {
            Some(document) => Self::from_document(&document),
            None => Self::default(),
        })
    }

    /// Saves this library atomically, skipping file creation when empty and `lighting.json` is absent.
    pub fn save_to_store(
        &self,
        store: &doc::LightingDocumentStore,
    ) -> Result<AtomicWriteOutcome, doc::LightingDocError> {
        store.save(&self.to_document())
    }
}

/// Converts a `LightBarMode` to its `preysense_config::lighting_doc` representation.
pub const fn light_bar_mode_to_doc(mode: LightBarMode) -> doc::LightBarMode {
    match mode {
        LightBarMode::Breathing => doc::LightBarMode::Breathing,
        LightBarMode::Neon => doc::LightBarMode::Neon,
        LightBarMode::Rainbow => doc::LightBarMode::Rainbow,
        LightBarMode::Wave => doc::LightBarMode::Wave,
        LightBarMode::Ripple => doc::LightBarMode::Ripple,
        LightBarMode::Scanner => doc::LightBarMode::Scanner,
        LightBarMode::Strobe => doc::LightBarMode::Strobe,
    }
}

/// Converts a `preysense_config::lighting_doc::LightBarMode` back to `LightBarMode`.
pub const fn light_bar_mode_from_doc(mode: doc::LightBarMode) -> LightBarMode {
    match mode {
        doc::LightBarMode::Breathing => LightBarMode::Breathing,
        doc::LightBarMode::Neon => LightBarMode::Neon,
        doc::LightBarMode::Rainbow => LightBarMode::Rainbow,
        doc::LightBarMode::Wave => LightBarMode::Wave,
        doc::LightBarMode::Ripple => LightBarMode::Ripple,
        doc::LightBarMode::Scanner => LightBarMode::Scanner,
        doc::LightBarMode::Strobe => LightBarMode::Strobe,
    }
}

/// Converts a `LightBarRequest` to its serializable document form.
pub fn light_bar_request_to_doc(req: &LightBarRequest) -> doc::LightBarRequest {
    let color = normalize_bare_hex(&req.color).unwrap_or_else(|| "00AEC7".to_owned());
    doc::LightBarRequest {
        mode: req.mode.map(light_bar_mode_to_doc),
        color,
        zones: req
            .zones
            .iter()
            .filter_map(|z| normalize_bare_hex(z))
            .collect(),
        brightness: req.brightness.min(100) as i32,
        speed: req.speed as i32,
    }
}

/// Converts a `preysense_config::lighting_doc::LightBarRequest` back to `LightBarRequest`.
pub fn light_bar_request_from_doc(req: &doc::LightBarRequest) -> LightBarRequest {
    let color = normalize_bare_hex(&req.color).unwrap_or_else(|| "00AEC7".to_owned());
    LightBarRequest {
        mode: req.mode.map(light_bar_mode_from_doc),
        color,
        zones: req
            .zones
            .iter()
            .filter_map(|z| normalize_bare_hex(z))
            .collect(),
        brightness: req.brightness.clamp(0, 100) as u8,
        speed: req.speed.clamp(0, u8::MAX as i32) as u8,
    }
}

/// Converts a `LightingProfile` into `preysense_config::lighting_doc::LightingProfile`.
pub fn profile_to_doc(profile: &LightingProfile) -> doc::LightingProfile {
    let keys = profile
        .keys
        .iter()
        .filter_map(|(k, v)| {
            let key = k.trim();
            let hex = normalize_bare_hex(v)?;
            (!key.is_empty()).then(|| (key.to_owned(), hex))
        })
        .collect::<BTreeMap<_, _>>();
    doc::LightingProfile {
        name: profile.name.clone(),
        effect: profile.effect.clone(),
        color: normalize_bare_hex(&profile.color).unwrap_or_else(|| "00AEC7".to_owned()),
        color2: normalize_bare_hex(&profile.color2).unwrap_or_else(|| "FF0080".to_owned()),
        speed: if profile.speed.is_finite() {
            profile.speed
        } else {
            1.0
        },
        auto_color: profile.auto_color,
        overlay: profile.overlay.clone(),
        brightness: profile.brightness.map_or(-1, |b| b.min(100) as i32),
        keys,
        animation: profile.animation.clone(),
        light_bar: profile.light_bar.as_ref().map(light_bar_request_to_doc),
    }
}

/// Converts a `preysense_config::lighting_doc::LightingProfile` back to `LightingProfile`.
pub fn profile_from_doc(profile: &doc::LightingProfile) -> LightingProfile {
    let keys = profile
        .keys
        .iter()
        .filter_map(|(k, v)| {
            let key = k.trim();
            let hex = normalize_bare_hex(v)?;
            (!key.is_empty()).then(|| (key.to_owned(), hex))
        })
        .collect::<HashMap<_, _>>();
    let brightness = if profile.brightness < 0 {
        None
    } else {
        Some(profile.brightness.min(100) as u8)
    };
    LightingProfile {
        name: profile.name.clone(),
        effect: profile.effect.clone(),
        color: normalize_bare_hex(&profile.color).unwrap_or_else(|| "00AEC7".to_owned()),
        color2: normalize_bare_hex(&profile.color2).unwrap_or_else(|| "FF0080".to_owned()),
        speed: if profile.speed.is_finite() {
            profile.speed
        } else {
            1.0
        },
        auto_color: profile.auto_color,
        overlay: profile.overlay.clone(),
        brightness,
        keys,
        animation: profile.animation.clone(),
        light_bar: profile.light_bar.as_ref().map(light_bar_request_from_doc),
    }
}

/// Converts an `AnimationFrame` to its sanitized document representation.
pub fn animation_frame_to_doc(frame: &AnimationFrame) -> doc::LightingAnimationFrame {
    let keys = frame
        .keys
        .iter()
        .filter_map(|(k, v)| {
            let key = k.trim();
            let hex = normalize_bare_hex(v)?;
            (!key.is_empty()).then(|| (key.to_owned(), hex))
        })
        .collect::<BTreeMap<_, _>>();
    doc::LightingAnimationFrame {
        hold: AnimationFrame::clean_seconds(frame.hold, AnimationFrame::MAX_HOLD),
        fade: AnimationFrame::clean_seconds(frame.fade, AnimationFrame::MAX_FADE),
        keys,
    }
}

/// Converts a `preysense_config::lighting_doc::LightingAnimationFrame` back to `AnimationFrame`.
pub fn animation_frame_from_doc(frame: &doc::LightingAnimationFrame) -> AnimationFrame {
    let keys = frame
        .keys
        .iter()
        .filter_map(|(k, v)| {
            let key = k.trim();
            let hex = normalize_bare_hex(v)?;
            (!key.is_empty()).then(|| (key.to_owned(), hex))
        })
        .collect::<HashMap<_, _>>();
    AnimationFrame {
        hold: AnimationFrame::clean_seconds(frame.hold, AnimationFrame::MAX_HOLD),
        fade: AnimationFrame::clean_seconds(frame.fade, AnimationFrame::MAX_FADE),
        keys,
    }
}

/// Converts a `KeyAnimation` to a sanitized `preysense_config::lighting_doc::LightingAnimation`.
pub fn animation_to_doc(animation: &KeyAnimation) -> doc::LightingAnimation {
    let music = MusicReaction::parse(animation.music.as_deref())
        .to_text()
        .map(str::to_owned);
    let frames = animation
        .frames
        .iter()
        .take(KeyAnimation::MAX_FRAMES)
        .map(animation_frame_to_doc)
        .collect();
    doc::LightingAnimation {
        name: animation.name.clone(),
        frames,
        music,
    }
}

/// Converts a `preysense_config::lighting_doc::LightingAnimation` back to `KeyAnimation`.
pub fn animation_from_doc(animation: &doc::LightingAnimation) -> KeyAnimation {
    let music = MusicReaction::parse(animation.music.as_deref())
        .to_text()
        .map(str::to_owned);
    let frames = animation
        .frames
        .iter()
        .take(KeyAnimation::MAX_FRAMES)
        .map(animation_frame_from_doc)
        .collect();
    KeyAnimation {
        name: animation.name.clone(),
        frames,
        music,
    }
}

/// Exports `FavoriteEffects` into document string IDs.
pub fn favorites_to_doc(favorites: &FavoriteEffects) -> Vec<String> {
    favorites.items().to_vec()
}

/// Imports `FavoriteEffects` from document string IDs (case-insensitive deduplication).
pub fn favorites_from_doc(ids: &[String]) -> FavoriteEffects {
    let mut favorites = FavoriteEffects::default();
    for id in ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && !favorites.contains(trimmed) {
            favorites.toggle(trimmed);
        }
    }
    favorites
}

/// Exports `CustomSwatches` into bare uppercase `RRGGBB` strings.
pub fn swatches_to_doc(swatches: &CustomSwatches) -> Vec<String> {
    swatches.items().to_vec()
}

/// Imports `CustomSwatches` without truncating persisted entries beyond `DEFAULT_MAX`.
pub fn swatches_from_doc(items: &[String]) -> CustomSwatches {
    let mut swatches = CustomSwatches::new(items.len().max(CustomSwatches::DEFAULT_MAX));
    for hex in items {
        swatches.add(hex);
    }
    swatches
}

/// Saves or replaces an animation by case-insensitive name in `store`, returning the sanitized copy.
pub fn save_animation_to_store(
    store: &doc::LightingDocumentStore,
    animation: &KeyAnimation,
) -> Result<KeyAnimation, doc::LightingDocError> {
    let saved = store.save_animation(&animation_to_doc(animation))?;
    Ok(animation_from_doc(&saved))
}

/// Imports an animation JSON payload into `store` with the 5 MB limit, frame sanitization,
/// and unique collision-free naming.
pub fn import_animation_json_to_store(
    store: &doc::LightingDocumentStore,
    json: &str,
    fallback_name: &str,
) -> Result<KeyAnimation, doc::LightingDocError> {
    let imported = store.import_animation_json(json, fallback_name)?;
    Ok(animation_from_doc(&imported))
}

fn normalize_bare_hex(raw: &str) -> Option<String> {
    rgb_parse_hex(raw).map(rgb_format_hex)
}
