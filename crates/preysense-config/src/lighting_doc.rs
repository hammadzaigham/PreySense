//! Readable `lighting.json` document store and RaptorSense-compatible profile/animation
//! serialization, matching `PreySense.Lighting/Upstream/Profiles` and
//! `LocalLightingEditorHost.LightingStoreDocument`.
//!
//! Creation invariant: `lighting.json` (and its parent folder) is created lazily ONLY
//! when the user actually saves lighting library content.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::atomic::{self, AtomicWriteError, AtomicWriteOutcome};

/// Maximum number of frames retained in one animation (`KeyAnimation.MaxFrames`).
pub const MAX_ANIMATION_FRAMES: usize = 500;
/// Maximum hold duration per frame in seconds (`AnimationFrame.MaxHold`).
pub const MAX_FRAME_HOLD_SECS: f64 = 60.0;
/// Maximum fade duration per frame in seconds (`AnimationFrame.MaxFade`).
pub const MAX_FRAME_FADE_SECS: f64 = 30.0;
/// Maximum animation import file size in bytes (`AnimationStore.MaxImportBytes` = 5 MB).
pub const MAX_IMPORT_BYTES: u64 = 5 * 1024 * 1024;
/// Maximum cleaned animation name length (`AnimationStore.MaxNameLength`).
pub const MAX_ANIMATION_NAME_LEN: usize = 60;

/// Errors raised while reading, validating, importing, or saving `lighting.json`.
#[derive(Debug, Error)]
pub enum LightingDocError {
    #[error("lighting document JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("lighting document I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("atomic write failed: {0}")]
    Atomic(#[from] AtomicWriteError),
    #[error("animation import file exceeds the 5 MB limit")]
    ImportTooLarge,
    #[error("file is not a valid lighting animation")]
    InvalidAnimation,
    #[error("animation name cannot be empty")]
    EmptyName,
}

/// Canonical `lighting.json` root matching C# `LightingStoreDocument`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LightingDocument {
    #[serde(default)]
    pub favorites: Vec<String>,
    #[serde(default)]
    pub swatches: Vec<String>,
    #[serde(default)]
    pub animations: Vec<LightingAnimation>,
}

impl LightingDocument {
    /// Returns `true` when the user has not saved any favorites, swatches, or animations.
    pub fn is_empty(&self) -> bool {
        self.favorites.is_empty() && self.swatches.is_empty() && self.animations.is_empty()
    }

    /// Returns a normalized copy with cleaned animations and trimmed non-empty IDs/swatches.
    pub fn cleaned(&self) -> Self {
        let mut favorites: Vec<String> = self
            .favorites
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        favorites.sort_by_key(|a| a.to_ascii_lowercase());
        favorites.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

        let swatches = self
            .swatches
            .iter()
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();

        let animations = self
            .animations
            .iter()
            .map(LightingAnimation::cleaned)
            .filter(|a| !a.name.is_empty())
            .collect();

        Self {
            favorites,
            swatches,
            animations,
        }
    }
}

/// Key animation record matching `PreySense.Lighting.KeyAnimation`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LightingAnimation {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub frames: Vec<LightingAnimationFrame>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<String>,
}

impl LightingAnimation {
    /// Cleans frame count, durations, music mode, and key color strings.
    pub fn cleaned(&self) -> Self {
        let music = normalize_music_reaction(self.music.as_deref());
        let frames = self
            .frames
            .iter()
            .take(MAX_ANIMATION_FRAMES)
            .map(LightingAnimationFrame::cleaned)
            .collect();
        Self {
            name: clean_animation_name(&self.name),
            frames,
            music,
        }
    }
}

/// One animation frame matching `PreySense.Lighting.AnimationFrame`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LightingAnimationFrame {
    #[serde(default = "default_hold")]
    pub hold: f64,
    #[serde(default)]
    pub fade: f64,
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
}

fn default_hold() -> f64 {
    0.5
}

impl Default for LightingAnimationFrame {
    fn default() -> Self {
        Self {
            hold: default_hold(),
            fade: 0.0,
            keys: BTreeMap::new(),
        }
    }
}

impl LightingAnimationFrame {
    pub fn cleaned(&self) -> Self {
        let keys = self
            .keys
            .iter()
            .filter_map(|(k, v)| {
                let key = k.trim();
                let hex = clean_bare_hex(v)?;
                if key.is_empty() {
                    None
                } else {
                    Some((key.to_owned(), hex))
                }
            })
            .collect();
        Self {
            hold: clean_seconds(self.hold, MAX_FRAME_HOLD_SECS),
            fade: clean_seconds(self.fade, MAX_FRAME_FADE_SECS),
            keys,
        }
    }
}

/// Light-bar built-in animation modes matching `PreySense.Lighting.Profiles.LightBarMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightBarMode {
    Breathing,
    Neon,
    Rainbow,
    Wave,
    Ripple,
    Scanner,
    Strobe,
}

/// Optional rear light-bar section inside a RaptorSense-compatible `LightingProfile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LightBarRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<LightBarMode>,
    #[serde(default = "default_predator_bare_hex")]
    pub color: String,
    #[serde(default)]
    pub zones: Vec<String>,
    #[serde(default = "default_brightness")]
    pub brightness: i32,
    #[serde(default = "default_bar_speed")]
    pub speed: i32,
}

/// Saved lighting profile matching `PreySense.Lighting.Profiles.Profile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LightingProfile {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_effect")]
    pub effect: String,
    #[serde(default = "default_predator_bare_hex")]
    pub color: String,
    #[serde(default = "default_secondary_bare_hex")]
    pub color2: String,
    #[serde(default = "default_speed")]
    pub speed: f64,
    #[serde(default)]
    pub auto_color: bool,
    #[serde(default)]
    pub overlay: Option<String>,
    #[serde(default = "default_unset_brightness")]
    pub brightness: i32,
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
    #[serde(default)]
    pub animation: Option<String>,
    #[serde(default)]
    pub light_bar: Option<LightBarRequest>,
}

impl Default for LightingProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            effect: default_effect(),
            color: default_predator_bare_hex(),
            color2: default_secondary_bare_hex(),
            speed: default_speed(),
            auto_color: false,
            overlay: None,
            brightness: default_unset_brightness(),
            keys: BTreeMap::new(),
            animation: None,
            light_bar: None,
        }
    }
}

fn default_effect() -> String {
    "static".to_owned()
}
fn default_predator_bare_hex() -> String {
    "00AEC7".to_owned()
}
fn default_secondary_bare_hex() -> String {
    "FF0080".to_owned()
}
fn default_speed() -> f64 {
    1.0
}
fn default_brightness() -> i32 {
    100
}
fn default_unset_brightness() -> i32 {
    -1
}
fn default_bar_speed() -> i32 {
    5
}

/// Lazy persistent store for a single `lighting.json` document beside `preysense.json`.
#[derive(Debug, Clone)]
pub struct LightingDocumentStore {
    path: PathBuf,
}

impl LightingDocumentStore {
    /// Opens a handle to `path` without touching the filesystem or creating `lighting.json`.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Resolves `lighting.json` in the same directory as `config_path`.
    pub fn beside_config(config_path: &Path) -> Self {
        let path = config_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(
                || PathBuf::from("lighting.json"),
                |dir| dir.join("lighting.json"),
            );
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// Loads `lighting.json` if present; returns `Ok(None)` when absent without creating any file.
    pub fn load(&self) -> Result<Option<LightingDocument>, LightingDocError> {
        if !self.path.is_file() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&self.path)?;
        let text = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
        let doc: LightingDocument = serde_json::from_str(text)?;
        Ok(Some(doc.cleaned()))
    }

    /// Saves `doc` atomically as readable indented JSON.
    ///
    /// Lazily skips creation when `doc` is empty and `lighting.json` does not yet exist.
    pub fn save(&self, doc: &LightingDocument) -> Result<AtomicWriteOutcome, LightingDocError> {
        let cleaned = doc.cleaned();
        if cleaned.is_empty() && !self.path.exists() {
            return Ok(AtomicWriteOutcome::SkippedUnchanged);
        }
        let mut json = serde_json::to_string_pretty(&cleaned)?;
        json.push('\n');
        let prefix = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("lighting.json");
        Ok(atomic::write_atomic(&self.path, json.as_bytes(), prefix)?)
    }

    /// Saves a single animation (case-insensitive replace by name) and persists lazily.
    pub fn save_animation(
        &self,
        animation: &LightingAnimation,
    ) -> Result<LightingAnimation, LightingDocError> {
        let cleaned = animation.cleaned();
        if cleaned.name.is_empty() {
            return Err(LightingDocError::EmptyName);
        }
        let mut doc = self.load()?.unwrap_or_default();
        if let Some(slot) = doc
            .animations
            .iter_mut()
            .find(|a| a.name.eq_ignore_ascii_case(&cleaned.name))
        {
            *slot = cleaned.clone();
        } else {
            doc.animations.push(cleaned.clone());
        }
        self.save(&doc)?;
        Ok(cleaned)
    }

    /// Removes an animation by case-insensitive name. Returns `true` if removed.
    pub fn delete_animation(&self, name: &str) -> Result<bool, LightingDocError> {
        let target = name.trim();
        if target.is_empty() {
            return Ok(false);
        }
        let Some(mut doc) = self.load()? else {
            return Ok(false);
        };
        let before = doc.animations.len();
        doc.animations
            .retain(|a| !a.name.eq_ignore_ascii_case(target));
        if doc.animations.len() == before {
            return Ok(false);
        }
        self.save(&doc)?;
        Ok(true)
    }

    /// Renames an existing animation (case-insensitive match), removing the old key.
    pub fn rename_animation(
        &self,
        old_name: &str,
        new_name: &str,
    ) -> Result<Option<LightingAnimation>, LightingDocError> {
        let old = old_name.trim();
        let next = clean_animation_name(new_name);
        if old.is_empty() || next.is_empty() {
            return Err(LightingDocError::EmptyName);
        }
        let Some(mut doc) = self.load()? else {
            return Ok(None);
        };
        let Some(idx) = doc
            .animations
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(old))
        else {
            return Ok(None);
        };
        if doc
            .animations
            .iter()
            .enumerate()
            .any(|(i, a)| i != idx && a.name.eq_ignore_ascii_case(&next))
        {
            return Ok(None);
        }
        doc.animations[idx].name = next;
        let updated = doc.animations[idx].clone();
        self.save(&doc)?;
        Ok(Some(updated))
    }

    /// Imports an animation JSON text, assigning a unique name without overwriting existing entries.
    pub fn import_animation_json(
        &self,
        json: &str,
        fallback_name: &str,
    ) -> Result<LightingAnimation, LightingDocError> {
        if json.len() as u64 > MAX_IMPORT_BYTES {
            return Err(LightingDocError::ImportTooLarge);
        }
        let text = json.strip_prefix('\u{FEFF}').unwrap_or(json);
        let parsed: LightingAnimation =
            serde_json::from_str(text).map_err(|_| LightingDocError::InvalidAnimation)?;
        if parsed.frames.is_empty() {
            return Err(LightingDocError::InvalidAnimation);
        }

        let mut base = clean_animation_name(&parsed.name);
        if base.is_empty() {
            base = clean_animation_name(fallback_name);
        }
        if base.is_empty() {
            base = "Animation".to_owned();
        }

        let mut doc = self.load()?.unwrap_or_default();
        let unique = unique_animation_name(&doc.animations, &base);
        let mut cleaned = parsed.cleaned();
        cleaned.name = unique;
        doc.animations.push(cleaned.clone());
        self.save(&doc)?;
        Ok(cleaned)
    }
}

/// Computes a safe `.json` path inside `folder`, neutralizing invalid Windows filename chars
/// and reserved DOS device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`).
pub fn safe_json_path(name: &str, folder: &Path) -> PathBuf {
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
    if safe.is_empty() || safe == "." || safe == ".." || is_reserved_windows_device_name(&safe) {
        safe.insert(0, '_');
    }
    folder.join(format!("{safe}.json"))
}

fn is_reserved_windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (bytes.starts_with(b"COM") || bytes.starts_with(b"LPT"))
        && matches!(bytes[3], b'1'..=b'9')
}

fn normalize_music_reaction(raw: Option<&str>) -> Option<String> {
    let normalized = raw?.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "beat" | "speed" | "pulse" => Some(normalized),
        _ => None,
    }
}

fn clean_seconds(seconds: f64, max: f64) -> f64 {
    if seconds.is_finite() {
        seconds.clamp(0.0, max)
    } else {
        0.0
    }
}

fn clean_bare_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if stripped.len() == 6 && stripped.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(stripped.to_ascii_uppercase())
    } else {
        None
    }
}

fn clean_animation_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    trimmed
        .chars()
        .take(MAX_ANIMATION_NAME_LEN)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn unique_animation_name(existing: &[LightingAnimation], stem: &str) -> String {
    if !existing.iter().any(|a| a.name.eq_ignore_ascii_case(stem)) {
        return stem.to_owned();
    }
    for i in 2.. {
        let suffix = format!(" {i}");
        let max_stem_chars = MAX_ANIMATION_NAME_LEN.saturating_sub(suffix.chars().count());
        let prefix: String = stem.chars().take(max_stem_chars).collect();
        let candidate = format!("{}{suffix}", prefix.trim_end());
        if !existing
            .iter()
            .any(|a| a.name.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
    }
    unreachable!()
}
