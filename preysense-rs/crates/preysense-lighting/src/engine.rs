// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transport-agnostic unified lighting engine with reusable frame buffers,
//! zero hot-path allocations, frame change detection, per-sink FPS rate limiting,
//! strict `SubsystemLifecycleState` demand-driven lifecycle, and `FrameProjection`.

use std::fmt;
use std::time::Duration;

use preysense_contracts::lifecycle::SubsystemLifecycleState;
use preysense_contracts::lighting::{
    LightingRgb, LightingSinkConfig, LightingSinkKind, LightingSinkSyncMode,
};
use preysense_contracts::traits::LightingTransportSink;

use crate::audio::AudioSpectrum;
use crate::effects::{
    Effect, EffectContext, EffectMath, EffectSettings, Frame, RGB_BLACK, Rgb, StaticEffect,
};
use crate::layouts::{FRAME_CELL_COUNT, KeyGeometry, ZoneLayout};
use crate::screen_mirror::{ScreenCapture, ScreenGrid};

/// Canonical per-sink frame-rate limits matching `PreySense.Core/Rgb/LightingTransportSinks.cs`.
pub const USB_PER_KEY_MAX_FPS: u32 = 60;
pub const ENE_MAX_FPS: u32 = 60;
pub const EC_WMI_MAX_FPS: u32 = 10;
pub const HID_BAR_LOGO_MAX_FPS: u32 = 60;

/// Zero-allocation projection helpers from 128-cell `Frame` to sink LED buffers.
#[derive(Debug)]
pub struct FrameProjection;

impl FrameProjection {
    pub fn project_to_leds(
        frame_cells: &[LightingRgb],
        kind: LightingSinkKind,
        destination: &mut [LightingRgb],
    ) {
        if destination.is_empty() {
            return;
        }
        match kind {
            LightingSinkKind::PerKeyKeyboard => {
                let copy = frame_cells.len().min(destination.len());
                destination[..copy].copy_from_slice(&frame_cells[..copy]);
                if copy < destination.len() {
                    destination[copy..].fill(LightingRgb::BLACK);
                }
            }
            LightingSinkKind::ZoneKeyboard | LightingSinkKind::LightBar => {
                ZoneLayout::average_into(frame_cells, destination.len(), destination);
            }
            LightingSinkKind::CoverLogo | LightingSinkKind::ModeKey => {
                let single = Self::average_active_color(frame_cells);
                destination.fill(single);
            }
        }
    }

    pub fn average_active_color(frame_cells: &[LightingRgb]) -> LightingRgb {
        let (mut r, mut g, mut b, mut lit) = (0u64, 0u64, 0u64, 0u64);
        for &cell in KeyGeometry::cells() {
            let Some(&c) = frame_cells.get(cell) else {
                continue;
            };
            if c == LightingRgb::BLACK {
                continue;
            }
            r += c.r as u64;
            g += c.g as u64;
            b += c.b as u64;
            lit += 1;
        }
        match (r.checked_div(lit), g.checked_div(lit), b.checked_div(lit)) {
            (Some(rr), Some(gg), Some(bb)) => LightingRgb::new(rr as u8, gg as u8, bb as u8),
            _ => LightingRgb::BLACK,
        }
    }
}

/// Demand-driven reactive key press source (installed only while `needs_keys()` is true).
pub trait KeyPressSource: Send {
    fn drain_presses(&mut self, out: &mut Vec<usize>);
}

/// Per-sink configuration extending the serializable `LightingSinkConfig` with an optional
/// independent software effect instance.
#[derive(Default)]
pub struct EngineSinkConfig {
    pub base: LightingSinkConfig,
    pub software_effect: Option<Box<dyn Effect>>,
    pub software_settings: Option<EffectSettings>,
}

impl fmt::Debug for EngineSinkConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineSinkConfig")
            .field("base", &self.base)
            .field(
                "software_effect",
                &self.software_effect.as_deref().map(|e| e.id()),
            )
            .finish()
    }
}

impl EngineSinkConfig {
    pub fn sync_with_keyboard() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LastHardwareState {
    mode_id: i32,
    is_built_in: bool,
    color: LightingRgb,
    speed: u8,
    brightness: u8,
    direction: i32,
    random_colors: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LastStaticState {
    brightness: u8,
    colors: Vec<LightingRgb>,
}

struct SinkEntry {
    sink: Box<dyn LightingTransportSink>,
    config: EngineSinkConfig,
    last_sent_cells: [LightingRgb; FRAME_CELL_COUNT],
    has_last_frame: bool,
    last_brightness: i32,
    last_send_at: f64,
    next_allowed_at: f64,
    last_hardware: Option<LastHardwareState>,
    last_static: Option<LastStaticState>,
    last_off: bool,
    independent_phase: f64,
    consecutive_failures: u32,
}

impl fmt::Debug for SinkEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SinkEntry")
            .field("device_id", &self.sink.device_id())
            .field("kind", &self.sink.kind())
            .field("max_fps", &self.sink.max_target_fps())
            .field("has_last_frame", &self.has_last_frame)
            .field("consecutive_failures", &self.consecutive_failures)
            .finish()
    }
}

impl SinkEntry {
    const MAX_RETRY_ATTEMPTS: u32 = 5;
    const MAX_SLOW_RECOVERY_ATTEMPTS: u32 = 12;
    const SLOW_RECOVERY_INTERVAL_SECONDS: f64 = 5.0;

    fn new(sink: Box<dyn LightingTransportSink>, config: EngineSinkConfig) -> Self {
        Self {
            sink,
            config,
            last_sent_cells: [RGB_BLACK; FRAME_CELL_COUNT],
            has_last_frame: false,
            last_brightness: -1,
            last_send_at: f64::NEG_INFINITY,
            next_allowed_at: f64::NEG_INFINITY,
            last_hardware: None,
            last_static: None,
            last_off: false,
            independent_phase: 0.0,
            consecutive_failures: 0,
        }
    }

    fn has_any_last_state(&self) -> bool {
        self.has_last_frame
            || self.last_static.is_some()
            || self.last_hardware.is_some()
            || self.last_off
    }

    fn invalidate(&mut self) {
        self.has_last_frame = false;
        self.last_brightness = -1;
        self.last_hardware = None;
        self.last_static = None;
        self.last_off = false;
        self.consecutive_failures = 0;
    }

    fn should_rate_limit(&self, now: f64, min_interval: f64) -> Option<f64> {
        let retry_pending = self.consecutive_failures > 0
            && self.consecutive_failures
                <= Self::MAX_RETRY_ATTEMPTS + Self::MAX_SLOW_RECOVERY_ATTEMPTS;
        if !(self.has_any_last_state() || retry_pending) {
            return None;
        }
        let jitter = if self.consecutive_failures == 0 {
            0.0025_f64.min(min_interval * 0.15)
        } else {
            0.0
        };
        if now + jitter < self.next_allowed_at {
            Some(self.next_allowed_at)
        } else {
            None
        }
    }

    fn advance_rate_window(&mut self, now: f64, min_interval: f64) {
        let next_grid = self.next_allowed_at + min_interval;
        self.next_allowed_at =
            if next_grid >= now + min_interval * 0.25 && next_grid <= now + min_interval * 1.25 {
                next_grid
            } else {
                now + min_interval
            };
    }

    fn complete_delivery(&mut self, ok: bool, now: f64) {
        if ok {
            self.consecutive_failures = 0;
            return;
        }
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.has_last_frame = false;
        self.last_brightness = -1;
        self.last_hardware = None;
        self.last_static = None;
        self.last_off = false;
        if self.consecutive_failures <= Self::MAX_RETRY_ATTEMPTS {
            let backoff = (0.05 * (1u32 << (self.consecutive_failures - 1)) as f64).min(1.0);
            self.next_allowed_at = self.next_allowed_at.max(now + backoff);
        } else if self.consecutive_failures
            <= Self::MAX_RETRY_ATTEMPTS + Self::MAX_SLOW_RECOVERY_ATTEMPTS
        {
            self.next_allowed_at = self
                .next_allowed_at
                .max(now + Self::SLOW_RECOVERY_INTERVAL_SECONDS);
        }
    }

    fn try_send_frame(
        &mut self,
        cells: &[Rgb; FRAME_CELL_COUNT],
        brightness: u8,
        now: f64,
        keep_alive: Duration,
    ) -> (bool, Option<f64>) {
        let keep_alive_due =
            !keep_alive.is_zero() && (now - self.last_send_at) >= keep_alive.as_secs_f64();
        let changed = !self.has_last_frame
            || self.last_brightness != brightness as i32
            || &self.last_sent_cells != cells;
        if !changed && !keep_alive_due {
            return (false, None);
        }
        let min_interval = 1.0 / self.sink.max_target_fps().max(1) as f64;
        if let Some(retry_at) = self.should_rate_limit(now, min_interval) {
            return (false, Some(retry_at));
        }

        let ok = self.sink.apply_frame(cells, brightness);
        self.last_send_at = now;
        self.advance_rate_window(now, min_interval);
        if ok {
            self.last_sent_cells = *cells;
            self.last_brightness = brightness as i32;
            self.has_last_frame = true;
            self.last_hardware = None;
            self.last_static = None;
            self.last_off = false;
        }
        self.complete_delivery(ok, now);
        (ok, None)
    }

    fn try_send_static(&mut self, colors: &[Rgb], brightness: u8, now: f64) -> (bool, Option<f64>) {
        if let Some(prev) = &self.last_static
            && prev.brightness == brightness
            && prev.colors.as_slice() == colors
        {
            return (false, None);
        }
        let min_interval = 1.0 / self.sink.max_target_fps().max(1) as f64;
        if let Some(retry_at) = self.should_rate_limit(now, min_interval) {
            return (false, Some(retry_at));
        }

        let ok = self.sink.apply_static(colors, brightness);
        self.last_send_at = now;
        self.advance_rate_window(now, min_interval);
        if ok {
            match &mut self.last_static {
                Some(prev) => {
                    prev.brightness = brightness;
                    prev.colors.clear();
                    prev.colors.extend_from_slice(colors);
                }
                None => {
                    self.last_static = Some(LastStaticState {
                        brightness,
                        colors: colors.to_vec(),
                    });
                }
            }
            self.has_last_frame = false;
            self.last_hardware = None;
            self.last_off = false;
        }
        self.complete_delivery(ok, now);
        (ok, None)
    }

    fn try_send_hardware(&mut self, req: LastHardwareState, now: f64) -> (bool, Option<f64>) {
        if self.last_hardware == Some(req) {
            return (false, None);
        }
        let min_interval = 1.0 / self.sink.max_target_fps().max(1) as f64;
        if let Some(retry_at) = self.should_rate_limit(now, min_interval) {
            return (false, Some(retry_at));
        }
        let ok = self.sink.apply_hardware_effect(
            req.mode_id,
            req.color,
            req.speed,
            req.brightness,
            req.direction,
            req.random_colors,
        );
        self.last_send_at = now;
        self.advance_rate_window(now, min_interval);
        if ok {
            self.last_hardware = Some(req);
            self.has_last_frame = false;
            self.last_static = None;
            self.last_off = false;
        }
        self.complete_delivery(ok, now);
        (ok, None)
    }

    fn try_send_off(&mut self, now: f64) -> (bool, Option<f64>) {
        if self.last_off {
            return (false, None);
        }
        let min_interval = 1.0 / self.sink.max_target_fps().max(1) as f64;
        if let Some(retry_at) = self.should_rate_limit(now, min_interval) {
            return (false, Some(retry_at));
        }
        const BLACK_ONE: [Rgb; 1] = [RGB_BLACK];
        let ok = self.sink.apply_static(&BLACK_ONE, 0);
        self.last_send_at = now;
        self.advance_rate_window(now, min_interval);
        if ok {
            self.last_off = true;
            self.has_last_frame = false;
            self.last_hardware = None;
            self.last_static = None;
        }
        self.complete_delivery(ok, now);
        (ok, None)
    }
}

/// Summary returned by `UnifiedLightingEngine::step_once`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineTickOutcome {
    pub has_continuous_work: bool,
    pub min_next_retry_at: Option<f64>,
    pub frames_sent: usize,
    pub effective_fps: u32,
}

type AudioFactory = Box<dyn FnMut() -> Result<Box<dyn AudioSpectrum>, String> + Send>;
type KeySourceFactory = Box<dyn FnMut() -> Result<Box<dyn KeyPressSource>, String> + Send>;
type ScreenFactory = Box<dyn FnMut() -> Result<Box<dyn ScreenCapture>, String> + Send>;

/// Transport-agnostic multi-target lighting engine.
///
/// Guarantees:
/// - Reusable frame buffers (`latest_frame`, `working_frame`, `overlay_frame`, `sink_working_frame`)
/// - Zero hot-path allocations during steady-state ticks
/// - Frame change detection skips redundant transport writes
/// - Per-sink FPS rate limiting (60 USB per-key / 60 ENE / 10 EC-WMI / 60 HID bars/logos)
/// - Strict demand-driven lifecycle: zero threads, timers, WASAPI, screen capture, or key hooks when idle/Off/Stopped
pub struct UnifiedLightingEngine {
    lifecycle: SubsystemLifecycleState,
    effect: Box<dyn Effect>,
    overlay: Option<Box<dyn Effect>>,
    settings: EffectSettings,
    overlay_settings: EffectSettings,
    brightness_percent: u8,
    target_fps: u32,
    output_enabled: bool,
    is_idle_dimmed: bool,
    display_off: bool,
    idle_timeout_seconds: u32,
    hardware_direction: i32,
    hardware_random_colors: bool,
    keep_alive_interval: Duration,
    live_preview_demand_count: usize,
    hardware_timeout_suppressed: bool,

    // Reusable scratch buffers (zero steady-state allocations).
    latest_frame: Frame,
    working_frame: Frame,
    overlay_frame: Frame,
    sink_working_frame: Frame,
    pending_presses: Vec<usize>,
    presses_scratch: Vec<usize>,
    single_static_scratch: [Rgb; 1],
    static_colors_scratch: Vec<Rgb>,

    sinks: Vec<SinkEntry>,

    // Demand-driven lazy resources.
    override_audio: Option<Box<dyn AudioSpectrum>>,
    owned_audio: Option<Box<dyn AudioSpectrum>>,
    audio_factory: Option<AudioFactory>,
    owned_key_source: Option<Box<dyn KeyPressSource>>,
    key_source_factory: Option<KeySourceFactory>,
    screen: Option<ScreenGrid>,
    dark_screen: ScreenGrid,
    screen_factory: Option<ScreenFactory>,

    // Clock/phase tracking.
    clock_seconds: f64,
    phase_seconds: f64,
    last_error: Option<String>,
}

impl fmt::Debug for UnifiedLightingEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnifiedLightingEngine")
            .field("lifecycle", &self.lifecycle)
            .field("effect", &self.effect.id())
            .field("overlay", &self.overlay.as_deref().map(|e| e.id()))
            .field("brightness_percent", &self.brightness_percent)
            .field("output_enabled", &self.output_enabled)
            .field("is_idle_dimmed", &self.is_idle_dimmed)
            .field("sinks_len", &self.sinks.len())
            .field("has_audio", &self.has_active_audio_capture())
            .field("has_keys", &self.has_active_key_source())
            .field("has_screen", &self.screen.is_some())
            .finish()
    }
}

impl Default for UnifiedLightingEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl UnifiedLightingEngine {
    pub fn new() -> Self {
        Self {
            lifecycle: SubsystemLifecycleState::Uninitialized,
            effect: Box::new(StaticEffect),
            overlay: None,
            settings: EffectSettings::default(),
            overlay_settings: EffectSettings::default(),
            brightness_percent: 100,
            target_fps: USB_PER_KEY_MAX_FPS,
            output_enabled: true,
            is_idle_dimmed: false,
            display_off: false,
            idle_timeout_seconds: 0,
            hardware_direction: 0,
            hardware_random_colors: false,
            keep_alive_interval: Duration::ZERO,
            live_preview_demand_count: 0,
            hardware_timeout_suppressed: false,
            latest_frame: Frame::new(),
            working_frame: Frame::new(),
            overlay_frame: Frame::new(),
            sink_working_frame: Frame::new(),
            pending_presses: Vec::with_capacity(16),
            presses_scratch: Vec::with_capacity(16),
            single_static_scratch: [RGB_BLACK; 1],
            static_colors_scratch: Vec::with_capacity(16),
            sinks: Vec::new(),
            override_audio: None,
            owned_audio: None,
            audio_factory: None,
            owned_key_source: None,
            key_source_factory: None,
            screen: None,
            dark_screen: ScreenGrid::new(),
            screen_factory: None,
            clock_seconds: 0.0,
            phase_seconds: 0.0,
            last_error: None,
        }
    }

    pub fn lifecycle_state(&self) -> SubsystemLifecycleState {
        self.lifecycle
    }

    pub fn start(&mut self) {
        self.lifecycle = SubsystemLifecycleState::Starting;
        self.lifecycle = SubsystemLifecycleState::Active;
        self.reconcile_lazy_resources();
    }

    pub fn suspend(&mut self) {
        self.lifecycle = SubsystemLifecycleState::Suspended;
        self.release_lazy_resources();
    }

    pub fn stop(&mut self) {
        self.lifecycle = SubsystemLifecycleState::Stopped;
        self.release_lazy_resources();
    }

    pub fn set_audio_factory<F>(&mut self, factory: F)
    where
        F: FnMut() -> Result<Box<dyn AudioSpectrum>, String> + Send + 'static,
    {
        self.audio_factory = Some(Box::new(factory));
        self.reconcile_lazy_resources();
    }

    pub fn set_key_source_factory<F>(&mut self, factory: F)
    where
        F: FnMut() -> Result<Box<dyn KeyPressSource>, String> + Send + 'static,
    {
        self.key_source_factory = Some(Box::new(factory));
        self.reconcile_lazy_resources();
    }

    pub fn set_screen_capture_factory<F>(&mut self, factory: F)
    where
        F: FnMut() -> Result<Box<dyn ScreenCapture>, String> + Send + 'static,
    {
        self.screen_factory = Some(Box::new(factory));
    }

    pub fn clear_screen_capture_factory(&mut self) {
        self.screen_factory = None;
        self.release_screen();
    }

    pub fn set_override_audio(&mut self, audio: Option<Box<dyn AudioSpectrum>>) {
        self.override_audio = audio;
        self.reconcile_lazy_resources();
    }

    pub fn effect_id(&self) -> &str {
        self.effect.id()
    }

    pub fn set_effect(&mut self, effect: Box<dyn Effect>) {
        self.effect = effect;
        self.invalidate_all_sinks();
        self.reconcile_lazy_resources();
    }

    pub fn overlay_id(&self) -> Option<&str> {
        self.overlay.as_deref().map(|e| e.id())
    }

    pub fn set_overlay(&mut self, overlay: Option<Box<dyn Effect>>) {
        self.overlay = overlay;
        self.reconcile_lazy_resources();
    }

    pub fn settings(&self) -> &EffectSettings {
        &self.settings
    }

    pub fn settings_mut(&mut self) -> &mut EffectSettings {
        &mut self.settings
    }

    pub fn update_settings(&mut self, f: impl FnOnce(&mut EffectSettings)) {
        f(&mut self.settings);
        self.settings.speed = if self.settings.speed.is_finite() {
            self.settings.speed.clamp(0.1, 10.0)
        } else {
            1.0
        };
        self.settings.zone_count = self.settings.zone_count.clamp(1, 16);
    }

    pub fn overlay_settings(&self) -> &EffectSettings {
        &self.overlay_settings
    }

    pub fn update_overlay_settings(&mut self, f: impl FnOnce(&mut EffectSettings)) {
        f(&mut self.overlay_settings);
        self.overlay_settings.speed = self.settings.speed;
        self.overlay_settings.zone_count = self.settings.zone_count;
    }

    pub fn brightness_percent(&self) -> u8 {
        self.brightness_percent
    }

    pub fn set_brightness_percent(&mut self, percent: u8) {
        self.brightness_percent = percent.min(100);
    }

    pub fn target_fps(&self) -> u32 {
        self.target_fps
    }

    pub fn set_target_fps(&mut self, fps: u32) {
        self.target_fps = fps.clamp(1, 240);
    }

    pub fn output_enabled(&self) -> bool {
        self.output_enabled
    }

    pub fn set_output_enabled(&mut self, enabled: bool) {
        if self.output_enabled == enabled {
            return;
        }
        self.output_enabled = enabled;
        if enabled {
            self.invalidate_all_sinks();
        } else {
            self.release_screen();
        }
    }

    pub fn is_idle_dimmed(&self) -> bool {
        self.is_idle_dimmed
    }

    pub fn set_idle_dimmed(&mut self, dimmed: bool) {
        if self.is_idle_dimmed == dimmed {
            return;
        }
        self.is_idle_dimmed = dimmed;
        self.invalidate_all_sinks();
        self.reconcile_lazy_resources();
    }

    pub fn set_display_off(&mut self, off: bool) {
        self.display_off = off;
        if off {
            self.release_screen();
        }
    }

    pub fn set_idle_timeout_seconds(&mut self, seconds: u32) {
        self.idle_timeout_seconds = seconds;
        if seconds == 0 && self.is_idle_dimmed {
            self.is_idle_dimmed = false;
            self.invalidate_all_sinks();
        }
        self.reconcile_hardware_timeout_suppression();
    }

    pub fn set_hardware_direction(&mut self, dir: i32) {
        self.hardware_direction = dir;
    }

    pub fn set_hardware_random_colors(&mut self, random: bool) {
        self.hardware_random_colors = random;
    }

    pub fn set_keep_alive_interval(&mut self, interval: Duration) {
        self.keep_alive_interval = interval;
    }

    pub fn set_live_preview_demand(&mut self, count: usize) {
        self.live_preview_demand_count = count;
    }

    pub fn is_hardware_timeout_suppressed(&self) -> bool {
        self.hardware_timeout_suppressed
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn add_sink(&mut self, sink: Box<dyn LightingTransportSink>, config: EngineSinkConfig) {
        let id = sink.device_id().to_string();
        self.sinks.retain(|s| s.sink.device_id() != id);
        self.sinks.push(SinkEntry::new(sink, config));
        self.reconcile_lazy_resources();
    }

    pub fn remove_sink(&mut self, device_id: &str) -> bool {
        let before = self.sinks.len();
        self.sinks.retain(|s| s.sink.device_id() != device_id);
        let removed = self.sinks.len() != before;
        if removed {
            self.reconcile_lazy_resources();
        }
        removed
    }

    pub fn sink_count(&self) -> usize {
        self.sinks.len()
    }

    pub fn set_sink_config(&mut self, device_id: &str, config: EngineSinkConfig) {
        if let Some(entry) = self
            .sinks
            .iter_mut()
            .find(|s| s.sink.device_id() == device_id)
        {
            entry.config = config;
            entry.invalidate();
            self.reconcile_lazy_resources();
        }
    }

    pub fn invalidate_all_sinks(&mut self) {
        for entry in &mut self.sinks {
            entry.invalidate();
        }
    }

    pub fn notify_key_press(&mut self, cell: usize) {
        if cell < FRAME_CELL_COUNT {
            self.pending_presses.push(cell);
            if self.is_idle_dimmed {
                self.is_idle_dimmed = false;
                self.invalidate_all_sinks();
                self.reconcile_lazy_resources();
            }
        }
    }

    pub fn copy_latest_frame(&self, target: &mut Frame) {
        self.latest_frame.copy_to(target);
    }

    pub fn latest_frame(&self) -> &Frame {
        &self.latest_frame
    }

    pub fn has_active_audio_capture(&self) -> bool {
        self.owned_audio.is_some()
    }

    pub fn has_active_key_source(&self) -> bool {
        self.owned_key_source.is_some()
    }

    pub fn has_active_screen_capture(&self) -> bool {
        self.screen.is_some()
    }

    pub fn is_loop_active(&self) -> bool {
        self.has_any_continuous_work(self.is_idle_dimmed)
            && self.lifecycle == SubsystemLifecycleState::Active
    }

    pub fn needs_audio(&self) -> bool {
        if self.is_idle_dimmed {
            return false;
        }
        if self.has_keyboard_sink_driving_effect() {
            let hw = self.effect.built_in_effect().is_some();
            if !hw
                && (self.effect.uses_audio()
                    || self.overlay.as_deref().is_some_and(|o| o.uses_audio()))
            {
                return true;
            }
        }
        self.sinks.iter().any(|s| {
            s.config.base.sync_mode == LightingSinkSyncMode::IndependentSoftwareEffect
                && s.config
                    .software_effect
                    .as_deref()
                    .is_some_and(|fx| fx.uses_audio() && fx.built_in_effect().is_none())
        })
    }

    pub fn needs_keys(&self) -> bool {
        if self.is_idle_dimmed {
            return false;
        }
        if self.has_keyboard_sink_driving_effect() {
            let hw = self.effect.built_in_effect().is_some();
            if !hw
                && (self.effect.uses_keys()
                    || self.overlay.as_deref().is_some_and(|o| o.uses_keys()))
            {
                return true;
            }
        }
        self.sinks.iter().any(|s| {
            s.config.base.sync_mode == LightingSinkSyncMode::IndependentSoftwareEffect
                && s.config
                    .software_effect
                    .as_deref()
                    .is_some_and(|fx| fx.uses_keys() && fx.built_in_effect().is_none())
        })
    }

    pub fn effective_render_fps(&self) -> u32 {
        let fps = self.target_fps;
        if self.effect.uses_screen()
            && self.overlay.is_none()
            && !self.has_independent_software_effect(false)
        {
            let screen_fps = self.screen_fps();
            if screen_fps == 0 {
                return fps.min(ScreenGrid::MAX_FPS);
            }
            return if self.screen.as_ref().is_some_and(|s| s.is_still()) {
                ScreenGrid::STILL_FPS.min(screen_fps)
            } else {
                screen_fps
            };
        }
        if self.live_preview_demand_count > 0 || !self.output_enabled {
            return fps;
        }
        let kb_streaming = self.has_keyboard_continuous_work() && !self.is_idle_dimmed;
        let mut max_sink_fps = 0u32;
        for entry in &self.sinks {
            let streaming = match entry.config.base.sync_mode {
                LightingSinkSyncMode::SyncWithKeyboard => kb_streaming,
                LightingSinkSyncMode::IndependentSoftwareEffect => {
                    !self.is_idle_dimmed
                        && entry
                            .config
                            .software_effect
                            .as_deref()
                            .is_some_and(|fx| fx.is_continuous())
                }
                _ => false,
            };
            if streaming && entry.sink.max_target_fps() > max_sink_fps {
                max_sink_fps = entry.sink.max_target_fps();
            }
        }
        if max_sink_fps > 0 {
            fps.min(max_sink_fps)
        } else {
            fps
        }
    }

    /// Renders one frame synchronously and dispatches to any rate-limit-ready sinks.
    /// Zero allocations in steady state.
    pub fn step_once(&mut self, delta_seconds: f64) -> EngineTickOutcome {
        let delta = delta_seconds.max(0.0);
        self.clock_seconds += delta;
        let now = self.clock_seconds;
        self.reconcile_lazy_resources();

        self.phase_seconds += delta * self.settings.speed;
        if let Some(src) = self.owned_key_source.as_mut() {
            src.drain_presses(&mut self.pending_presses);
        }
        self.presses_scratch.clear();
        self.presses_scratch.append(&mut self.pending_presses);

        // Advance active audio source.
        if let Some(audio) = self.override_audio.as_deref_mut() {
            audio.advance_time(delta);
        } else if let Some(audio) = self.owned_audio.as_deref_mut() {
            audio.advance_time(delta);
        }

        // Update or release demand-driven Screen Mirror.
        let screen_fps = self.screen_fps();
        if screen_fps > 0 {
            if let Some(factory) = self.screen_factory.as_mut() {
                let grid = self.screen.get_or_insert_with(ScreenGrid::new);
                if let Err(err) = grid.update(now, screen_fps, factory) {
                    self.last_error = Some(format!("Screen Mirror: {err}"));
                }
            }
        } else if self.screen.is_some() {
            self.release_screen();
        }

        let screen_ref: Option<&ScreenGrid> = self
            .screen
            .as_ref()
            .or_else(|| self.screen_factory.as_ref().map(|_| &self.dark_screen));

        if self.is_idle_dimmed {
            self.working_frame.fill(RGB_BLACK);
        } else {
            self.working_frame.fill(RGB_BLACK);
            let audio_ref: Option<&mut (dyn AudioSpectrum + '_)> =
                pick_audio(&mut self.override_audio, &mut self.owned_audio);
            let mut ctx = EffectContext {
                time: self.phase_seconds,
                real_time: now,
                delta_time: delta,
                settings: &self.settings,
                audio: audio_ref,
                presses: &self.presses_scratch,
                screen: screen_ref,
            };
            self.effect.render(&mut self.working_frame, &mut ctx);

            if let Some(overlay) = self.overlay.as_mut()
                && self.effect.built_in_effect().is_none()
                && overlay.id() != self.effect.id()
            {
                self.overlay_frame.fill(RGB_BLACK);
                let overlay_audio: Option<&mut (dyn AudioSpectrum + '_)> =
                    pick_audio(&mut self.override_audio, &mut self.owned_audio);
                let mut octx = EffectContext {
                    time: self.phase_seconds,
                    real_time: now,
                    delta_time: delta,
                    settings: &self.overlay_settings,
                    audio: overlay_audio,
                    presses: &self.presses_scratch,
                    screen: screen_ref,
                };
                overlay.render(&mut self.overlay_frame, &mut octx);
                let w = self.working_frame.cells_mut();
                let o = self.overlay_frame.cells();
                for c in 0..FRAME_CELL_COUNT {
                    w[c] = EffectMath::max(w[c], o[c]);
                }
            }
        }

        self.working_frame.copy_to(&mut self.latest_frame);

        let mut frames_sent = 0usize;
        let mut min_retry_at: Option<f64> = None;
        if self.output_enabled {
            let built_in = self.effect.built_in_effect();
            let kb_speed_pct = (((self.settings.speed - 0.1) / 3.9) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u8;
            let global_bri = self.brightness_percent;
            let idle = self.is_idle_dimmed;
            let hw_dir = self.hardware_direction;
            let hw_rand = self.hardware_random_colors;
            let keep_alive = self.keep_alive_interval;
            let primary_color = self.settings.color;

            for entry in &mut self.sinks {
                if entry.config.base.sync_mode == LightingSinkSyncMode::External {
                    continue;
                }
                let eff_bri = entry
                    .config
                    .base
                    .brightness_percent
                    .unwrap_or(global_bri)
                    .min(100);

                let (sent, retry) = match entry.config.base.sync_mode {
                    LightingSinkSyncMode::External => (false, None),
                    LightingSinkSyncMode::Off => entry.try_send_off(now),
                    LightingSinkSyncMode::IndependentStatic => {
                        if let Some(list) = entry.config.base.static_led_colors.as_deref() {
                            self.static_colors_scratch.clear();
                            self.static_colors_scratch.extend_from_slice(list);
                            entry.try_send_static(&self.static_colors_scratch, eff_bri, now)
                        } else {
                            self.single_static_scratch[0] = entry.config.base.static_color;
                            entry.try_send_static(&self.single_static_scratch, eff_bri, now)
                        }
                    }
                    LightingSinkSyncMode::IndependentHardwareEffect => {
                        if entry.sink.supports_hardware_effects() {
                            entry.try_send_hardware(
                                LastHardwareState {
                                    mode_id: entry.config.base.hardware_mode_id,
                                    is_built_in: false,
                                    color: entry.config.base.hardware_color,
                                    speed: entry.config.base.hardware_speed_percent.min(100),
                                    brightness: eff_bri,
                                    direction: entry.config.base.hardware_direction,
                                    random_colors: entry.config.base.hardware_random_colors,
                                },
                                now,
                            )
                        } else {
                            self.single_static_scratch[0] = entry.config.base.hardware_color;
                            entry.try_send_static(&self.single_static_scratch, eff_bri, now)
                        }
                    }
                    LightingSinkSyncMode::IndependentSoftwareEffect => {
                        if idle {
                            entry.try_send_off(now)
                        } else if let Some(sink_fx) = entry.config.software_effect.as_mut() {
                            let sink_settings = entry
                                .config
                                .software_settings
                                .clone()
                                .unwrap_or_else(|| self.settings.clone());
                            let spd = if sink_settings.speed.is_finite() {
                                sink_settings.speed.clamp(0.1, 4.0)
                            } else {
                                1.0
                            };
                            entry.independent_phase += delta * spd;
                            self.sink_working_frame.fill(RGB_BLACK);
                            let audio_ref: Option<&mut (dyn AudioSpectrum + '_)> =
                                pick_audio(&mut self.override_audio, &mut self.owned_audio);
                            let mut sctx = EffectContext {
                                time: entry.independent_phase,
                                real_time: now,
                                delta_time: delta,
                                settings: &sink_settings,
                                audio: audio_ref,
                                presses: &self.presses_scratch,
                                screen: screen_ref,
                            };
                            sink_fx.render(&mut self.sink_working_frame, &mut sctx);
                            entry.try_send_frame(
                                self.sink_working_frame.cells(),
                                eff_bri,
                                now,
                                keep_alive,
                            )
                        } else {
                            (false, None)
                        }
                    }
                    LightingSinkSyncMode::SyncWithKeyboard => {
                        if idle {
                            entry.try_send_frame(self.working_frame.cells(), 0, now, keep_alive)
                        } else if let Some((bi, uses_color)) = built_in
                            && entry.sink.supports_hardware_effects()
                        {
                            entry.try_send_hardware(
                                LastHardwareState {
                                    mode_id: bi as i32,
                                    is_built_in: true,
                                    color: if uses_color { primary_color } else { RGB_BLACK },
                                    speed: kb_speed_pct,
                                    brightness: eff_bri,
                                    direction: hw_dir,
                                    random_colors: hw_rand,
                                },
                                now,
                            )
                        } else {
                            entry.try_send_frame(
                                self.working_frame.cells(),
                                eff_bri,
                                now,
                                keep_alive,
                            )
                        }
                    }
                };
                if sent {
                    frames_sent += 1;
                }
                if let Some(r) = retry {
                    min_retry_at = Some(min_retry_at.map_or(r, |cur| cur.min(r)));
                }
            }
        }

        let has_continuous = self.has_any_continuous_work(self.is_idle_dimmed)
            && !(self.screen_factory.is_some()
                && self.effect.uses_screen()
                && self.overlay.is_none()
                && !self.has_independent_software_effect(false)
                && self.screen_fps() == 0);

        EngineTickOutcome {
            has_continuous_work: has_continuous,
            min_next_retry_at: min_retry_at,
            frames_sent,
            effective_fps: self.effective_render_fps(),
        }
    }

    fn has_keyboard_sink_driving_effect(&self) -> bool {
        self.sinks.is_empty()
            || self
                .sinks
                .iter()
                .any(|s| s.config.base.sync_mode == LightingSinkSyncMode::SyncWithKeyboard)
    }

    fn has_independent_software_effect(&self, include_static: bool) -> bool {
        self.sinks.iter().any(|s| {
            s.config.base.sync_mode == LightingSinkSyncMode::IndependentSoftwareEffect
                && s.config
                    .software_effect
                    .as_deref()
                    .is_some_and(|fx| include_static || fx.is_continuous())
        })
    }

    fn has_keyboard_continuous_work(&self) -> bool {
        if !self.has_keyboard_sink_driving_effect() {
            return false;
        }
        if self.overlay.is_some() && self.effect.built_in_effect().is_none() {
            return true;
        }
        self.effect.is_continuous()
    }

    fn has_any_continuous_work(&self, idle_dimmed: bool) -> bool {
        if idle_dimmed {
            return false;
        }
        self.has_keyboard_continuous_work() || self.has_independent_software_effect(false)
    }

    fn screen_fps(&self) -> u32 {
        if self.screen_factory.is_none()
            || self.display_off
            || !self.output_enabled
            || self.is_idle_dimmed
        {
            return 0;
        }
        let mut fps = 0u32;
        for entry in &self.sinks {
            let eff_bri = entry
                .config
                .base
                .brightness_percent
                .unwrap_or(self.brightness_percent);
            if eff_bri == 0 {
                continue;
            }
            let uses_screen = match entry.config.base.sync_mode {
                LightingSinkSyncMode::SyncWithKeyboard => self.effect.uses_screen(),
                LightingSinkSyncMode::IndependentSoftwareEffect => entry
                    .config
                    .software_effect
                    .as_deref()
                    .is_some_and(|fx| fx.uses_screen()),
                _ => false,
            };
            if uses_screen {
                fps = fps.max(entry.sink.max_target_fps());
            }
        }
        fps.min(ScreenGrid::MAX_FPS).min(self.target_fps)
    }

    fn reconcile_lazy_resources(&mut self) {
        self.reconcile_hardware_timeout_suppression();
        let active = self.lifecycle != SubsystemLifecycleState::Stopped
            && self.lifecycle != SubsystemLifecycleState::Suspended;
        let need_audio = active && self.override_audio.is_none() && self.needs_audio();
        let need_keys = active && self.needs_keys();

        if need_audio && self.owned_audio.is_none() {
            if let Some(factory) = self.audio_factory.as_mut() {
                match factory() {
                    Ok(a) => self.owned_audio = Some(a),
                    Err(e) => self.last_error = Some(e),
                }
            }
        } else if !need_audio && self.owned_audio.is_some() {
            self.owned_audio = None;
        }

        if need_keys && self.owned_key_source.is_none() {
            if let Some(factory) = self.key_source_factory.as_mut() {
                match factory() {
                    Ok(k) => self.owned_key_source = Some(k),
                    Err(e) => self.last_error = Some(e),
                }
            }
        } else if !need_keys && self.owned_key_source.is_some() {
            self.owned_key_source = None;
        }
    }

    fn release_screen(&mut self) {
        if let Some(mut screen) = self.screen.take() {
            screen.release();
        }
    }

    fn release_lazy_resources(&mut self) {
        self.release_screen();
        self.owned_audio = None;
        self.owned_key_source = None;
        self.reconcile_hardware_timeout_suppression();
    }

    fn reconcile_hardware_timeout_suppression(&mut self) {
        self.hardware_timeout_suppressed = self.lifecycle == SubsystemLifecycleState::Active
            && self.idle_timeout_seconds > 0
            && self.has_keyboard_continuous_work();
    }
}

impl Drop for UnifiedLightingEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn pick_audio<'a>(
    override_audio: &'a mut Option<Box<dyn AudioSpectrum>>,
    owned_audio: &'a mut Option<Box<dyn AudioSpectrum>>,
) -> Option<&'a mut (dyn AudioSpectrum + 'a)> {
    if let Some(a) = override_audio.as_mut() {
        Some(a.as_mut())
    } else if let Some(a) = owned_audio.as_mut() {
        Some(a.as_mut())
    } else {
        None
    }
}
