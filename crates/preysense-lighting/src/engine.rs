// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transport-agnostic unified lighting engine with reusable frame buffers,
//! zero hot-path allocations, frame change detection, per-sink FPS rate limiting,
//! strict `SubsystemLifecycleState` demand-driven lifecycle, and `FrameProjection`.

use std::fmt;
use std::time::{Duration, Instant};

mod delivery;
use delivery::{Delivery, Output};
use preysense_contracts::transport_health::{TransportHealthState, TransportLaneSnapshot};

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

struct SinkEntry {
    delivery: Delivery,
    config: EngineSinkConfig,
    last: Option<Output>,
    last_send_at: f64,
    next_allowed_at: f64,
    independent_phase: f64,
    consecutive_failures: u32,
    invalidated: bool,
    submitted: bool,
}

impl SinkEntry {
    const MAX_RETRY_ATTEMPTS: u32 = 5;
    const MAX_SLOW_RECOVERY_ATTEMPTS: u32 = 12;
    const SLOW_RECOVERY_INTERVAL_SECONDS: f64 = 5.0;

    fn new(sink: Box<dyn LightingTransportSink>, config: EngineSinkConfig) -> Self {
        Self {
            delivery: Delivery::new(sink),
            config,
            last: None,
            last_send_at: f64::NEG_INFINITY,
            next_allowed_at: f64::NEG_INFINITY,
            independent_phase: 0.0,
            consecutive_failures: 0,
            invalidated: false,
            submitted: false,
        }
    }

    fn streaming(&self, keyboard_streaming: bool, idle: bool) -> bool {
        !idle
            && match self.config.base.sync_mode {
                LightingSinkSyncMode::SyncWithKeyboard => keyboard_streaming,
                LightingSinkSyncMode::IndependentSoftwareEffect => self
                    .config
                    .software_effect
                    .as_deref()
                    .is_some_and(|fx| fx.is_continuous()),
                _ => false,
            }
    }

    fn invalidate(&mut self) {
        self.last = None;
        self.invalidated = self.delivery.pending();
        self.consecutive_failures = 0;
        self.next_allowed_at = f64::NEG_INFINITY;
    }

    fn failed(&mut self, now: f64) -> Option<f64> {
        self.last = None;
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let backoff = if self.consecutive_failures <= Self::MAX_RETRY_ATTEMPTS {
            0.05 * (1u32 << (self.consecutive_failures - 1)) as f64
        } else if self.consecutive_failures
            <= Self::MAX_RETRY_ATTEMPTS + Self::MAX_SLOW_RECOVERY_ATTEMPTS
        {
            Self::SLOW_RECOVERY_INTERVAL_SECONDS
        } else {
            // Exhausted sinks stay parked until explicit invalidation or re-registration.
            return None;
        };
        self.next_allowed_at = self.next_allowed_at.max(now + backoff);
        Some(self.next_allowed_at)
    }

    fn collect(&mut self, wait: Duration, now: f64) -> (usize, Option<f64>) {
        let Some(result) = self.delivery.collect(wait) else {
            let health = self.delivery.health();
            let delay = match health.state {
                TransportHealthState::Stalled => 1.0,
                TransportHealthState::Slow => 0.1,
                _ => 1.0 / self.delivery.max_fps as f64,
            };
            return (0, Some(now + delay));
        };
        if self.invalidated {
            // An older config finished after a reset, suspend or mode switch.
            self.invalidated = false;
            return (0, None);
        }
        match result {
            Ok((output, elapsed, completed_at)) => {
                self.last = Some(output);
                self.consecutive_failures = 0;
                // Measure the MCU recovery gap from actual completion time rather than
                // late tick collection time so 8.3–16 ms USB writes keep 60 FPS cadence.
                let min_interval = 1.0 / self.delivery.max_fps as f64;
                if elapsed.as_secs_f64() >= min_interval * 0.5 {
                    let recovery_gap = (min_interval * 0.25).max(0.004);
                    let remaining = recovery_gap - completed_at.elapsed().as_secs_f64();
                    if remaining > 0.0 {
                        self.next_allowed_at = self.next_allowed_at.max(now + remaining);
                    }
                }
                (1, None)
            }
            Err(()) => (0, self.failed(now)),
        }
    }

    fn submit(&mut self, output: Output, now: f64) -> Option<f64> {
        let interval = 1.0 / self.delivery.max_fps as f64;
        let jitter = if self.consecutive_failures == 0 {
            0.0025_f64.min(interval * 0.15)
        } else {
            0.0
        };
        if now + jitter < self.next_allowed_at {
            return Some(self.next_allowed_at);
        }
        if !self.delivery.submit(output) {
            // A previous registration can still own this device. Follow transport
            // health backoff instead of freezing healthy effect switches for 1 s.
            let health = self.delivery.health();
            if health.in_flight {
                let delay = match health.state {
                    TransportHealthState::Stalled => 1.0,
                    TransportHealthState::Slow => 0.1,
                    _ => interval,
                };
                self.next_allowed_at = now + delay;
                return Some(self.next_allowed_at);
            }
            return self.failed(now);
        }
        self.submitted = true;
        self.last_send_at = now;
        let next_grid = self.next_allowed_at + interval;
        self.next_allowed_at =
            if next_grid >= now + interval * 0.25 && next_grid <= now + interval * 1.25 {
                next_grid
            } else {
                now + interval
            };
        None
    }

    fn try_send_frame(
        &mut self,
        cells: &[Rgb; FRAME_CELL_COUNT],
        brightness: u8,
        now: f64,
        keep_alive: Duration,
    ) -> Option<f64> {
        let keep_alive_due =
            !keep_alive.is_zero() && (now - self.last_send_at) >= keep_alive.as_secs_f64();
        if !keep_alive_due
            && let Some(Output::Frame(previous, level)) = &self.last
            && previous == cells
            && *level == brightness
        {
            return None;
        }
        self.submit(Output::Frame(*cells, brightness), now)
    }

    fn try_send_static(&mut self, brightness: u8, now: f64) -> Option<f64> {
        let base = &self.config.base;
        let colors = if base.sync_mode == LightingSinkSyncMode::IndependentHardwareEffect {
            std::slice::from_ref(&base.hardware_color)
        } else {
            base.static_led_colors
                .as_deref()
                .unwrap_or_else(|| std::slice::from_ref(&base.static_color))
        };
        if let Some(Output::Static(previous, level)) = &self.last
            && previous == colors
            && *level == brightness
        {
            return None;
        }
        self.submit(Output::Static(colors.to_vec(), brightness), now)
    }

    fn try_send_hardware(&mut self, req: LastHardwareState, now: f64) -> Option<f64> {
        if self.last == Some(Output::Hardware(req)) {
            return None;
        }
        self.submit(Output::Hardware(req), now)
    }

    fn try_send_off(&mut self, now: f64) -> Option<f64> {
        if self.last == Some(Output::Off) {
            return None;
        }
        self.submit(Output::Off, now)
    }
}

/// Summary returned by `UnifiedLightingEngine::step_once`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineTickOutcome {
    pub has_continuous_work: bool,
    /// Engine clock deadline for the next delivery attempt or outstanding reply.
    pub min_next_retry_at: Option<f64>,
    /// Successful acknowledgements received this tick, including late replies.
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
/// - Workers retire when streaming stops. A blocked native call retains only
///   its original worker and device until the operating system returns.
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

    sinks: Vec<SinkEntry>,

    // Demand-driven lazy resources.
    override_audio: Option<Box<dyn AudioSpectrum>>,
    owned_audio: Option<Box<dyn AudioSpectrum>>,
    audio_factory: Option<AudioFactory>,
    retry_audio_at: f64,
    owned_key_source: Option<Box<dyn KeyPressSource>>,
    key_source_factory: Option<KeySourceFactory>,
    retry_keys_at: f64,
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
            sinks: Vec::new(),
            override_audio: None,
            owned_audio: None,
            audio_factory: None,
            retry_audio_at: 0.0,
            owned_key_source: None,
            key_source_factory: None,
            retry_keys_at: 0.0,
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
        self.owned_audio = None;
        self.retry_audio_at = 0.0;
        self.reconcile_lazy_resources();
    }

    pub fn set_key_source_factory<F>(&mut self, factory: F)
    where
        F: FnMut() -> Result<Box<dyn KeyPressSource>, String> + Send + 'static,
    {
        self.key_source_factory = Some(Box::new(factory));
        self.retry_keys_at = 0.0;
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
        let changed = self.overlay.as_deref().map(|e| e.id()) != overlay.as_deref().map(|e| e.id());
        self.overlay = overlay;
        if changed {
            self.invalidate_all_sinks();
        }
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
        self.overlay_settings.speed = self.settings.speed;
        self.overlay_settings.zone_count = self.settings.zone_count;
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
        if self.screen_fps() == 0 {
            self.release_screen();
        }
        self.reconcile_lazy_resources();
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
            for entry in &mut self.sinks {
                entry.delivery.retire();
            }
        }
    }

    pub fn is_idle_dimmed(&self) -> bool {
        self.is_idle_dimmed
    }

    /// Engine clock used by [`EngineTickOutcome::min_next_retry_at`].
    pub fn clock_seconds(&self) -> f64 {
        self.clock_seconds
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
        self.reconcile_lazy_resources();
    }

    pub fn is_hardware_timeout_suppressed(&self) -> bool {
        self.hardware_timeout_suppressed
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn take_last_error(&mut self) -> Option<String> {
        self.last_error.take()
    }

    pub fn add_sink(&mut self, sink: Box<dyn LightingTransportSink>, config: EngineSinkConfig) {
        let id = sink.device_id();
        self.sinks.retain(|s| s.delivery.id != id);
        self.sinks.push(SinkEntry::new(sink, config));
        self.reconcile_lazy_resources();
    }

    pub fn remove_sink(&mut self, device_id: &str) -> bool {
        let before = self.sinks.len();
        self.sinks.retain(|s| s.delivery.id != device_id);
        let removed = self.sinks.len() != before;
        if removed {
            self.reconcile_lazy_resources();
        }
        removed
    }

    /// Per-device health remains readable even while the native call is stalled.
    pub fn sink_health(&self, device_id: &str) -> Option<TransportLaneSnapshot> {
        self.sinks
            .iter()
            .find(|s| s.delivery.id == device_id)
            .map(|s| s.delivery.health())
    }

    /// Last frame accepted by this device, excluding queued, failed and invalidated writes.
    pub fn delivered_frame(&self, device_id: &str) -> Option<(&[Rgb; FRAME_CELL_COUNT], u8)> {
        let sink = self.sinks.iter().find(|s| s.delivery.id == device_id)?;
        match sink.last.as_ref()? {
            Output::Frame(cells, brightness) => Some((cells, *brightness)),
            _ => None,
        }
    }

    pub fn sink_count(&self) -> usize {
        self.sinks.len()
    }

    pub fn set_sink_config(&mut self, device_id: &str, config: EngineSinkConfig) {
        if let Some(entry) = self.sinks.iter_mut().find(|s| s.delivery.id == device_id) {
            entry.config = config;
            entry.invalidate();
            self.reconcile_lazy_resources();
        }
    }

    /// Removes a sink's independent effect so a reconfiguration can keep its instance
    /// and phase. Follow with `set_sink_config`.
    pub fn take_sink_software_effect(&mut self, device_id: &str) -> Option<Box<dyn Effect>> {
        self.sinks
            .iter_mut()
            .find(|s| s.delivery.id == device_id)?
            .config
            .software_effect
            .take()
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
        self.needs_input(|fx| fx.uses_audio())
    }

    pub fn needs_keys(&self) -> bool {
        self.needs_input(|fx| fx.uses_keys())
    }

    fn needs_input(&self, uses: impl Fn(&dyn Effect) -> bool) -> bool {
        if self.is_idle_dimmed {
            return false;
        }
        // Preview-only engines have no sinks. A dark keyboard can still drive a
        // synchronized accessory with its own brightness override.
        let lit = |s: &SinkEntry| {
            s.config.base.brightness_percent.unwrap_or(self.brightness_percent) > 0
        };
        let keyboard_visible = self.sinks.is_empty()
            || self.live_preview_demand_count > 0
            || self.sinks.iter().any(|s| {
                s.config.base.sync_mode == LightingSinkSyncMode::SyncWithKeyboard && lit(s)
            });
        if keyboard_visible
            && self.effect.built_in_effect().is_none()
            && (uses(self.effect.as_ref()) || self.overlay.as_deref().is_some_and(&uses))
        {
            return true;
        }
        self.sinks.iter().any(|s| {
            s.config.base.sync_mode == LightingSinkSyncMode::IndependentSoftwareEffect
                && lit(s)
                && s.config
                    .software_effect
                    .as_deref()
                    .is_some_and(|fx| uses(fx) && fx.built_in_effect().is_none())
        })
    }

    pub fn effective_render_fps(&self) -> u32 {
        let fps = self.target_fps;
        if self.only_screen_work() {
            let screen_fps = self.screen_fps();
            if screen_fps == 0 {
                return 1;
            }
            if let Some(screen) = self.screen.as_ref() {
                if screen.is_in_cooldown() {
                    return 1;
                }
                if screen.is_still() {
                    return ScreenGrid::STILL_FPS.min(screen_fps);
                }
            }
            return screen_fps;
        }
        if self.live_preview_demand_count > 0 || !self.output_enabled {
            return fps;
        }
        let kb_streaming = self.has_keyboard_continuous_work();
        let mut max_sink_fps = 0u32;
        for entry in &self.sinks {
            if entry.streaming(kb_streaming, self.is_idle_dimmed)
                && entry.delivery.max_fps > max_sink_fps
            {
                max_sink_fps = entry.delivery.max_fps;
            }
        }
        if max_sink_fps > 0 {
            fps.min(max_sink_fps)
        } else {
            fps
        }
    }

    /// Dispatch all ready sinks before waiting a single bounded interval for
    /// acknowledgements. A slow device cannot hold up submission to its peers.
    pub fn step_once(&mut self, delta_seconds: f64) -> EngineTickOutcome {
        let delta = if delta_seconds.is_finite() {
            delta_seconds.max(0.0)
        } else {
            0.0
        };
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

        // Keep overlay speed and zone_count synchronized even if callers mutated settings_mut().
        self.overlay_settings.speed = if self.settings.speed.is_finite() {
            self.settings.speed.clamp(0.1, 10.0)
        } else {
            1.0
        };
        self.overlay_settings.zone_count = self.settings.zone_count.clamp(1, 16);

        self.working_frame.fill(RGB_BLACK);
        if !self.is_idle_dimmed {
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
        if self.output_enabled
            && !matches!(
                self.lifecycle,
                SubsystemLifecycleState::Stopped | SubsystemLifecycleState::Suspended
            )
        {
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

            let streaming = self.has_keyboard_continuous_work();
            let mut note_retry = |retry: Option<f64>| {
                if let Some(r) = retry {
                    min_retry_at = Some(min_retry_at.map_or(r, |cur| cur.min(r)));
                }
            };
            for entry in &mut self.sinks {
                if entry.delivery.pending() {
                    let (sent, retry) = entry.collect(Duration::ZERO, now);
                    frames_sent += sent;
                    note_retry(retry);
                    if entry.delivery.pending() {
                        continue;
                    }
                }
                if entry.config.base.sync_mode == LightingSinkSyncMode::External {
                    entry.delivery.retire();
                    continue;
                }
                if entry.consecutive_failures > 0 {
                    if entry.consecutive_failures
                        > SinkEntry::MAX_RETRY_ATTEMPTS + SinkEntry::MAX_SLOW_RECOVERY_ATTEMPTS
                    {
                        entry.delivery.retire();
                        continue;
                    }
                    if now < entry.next_allowed_at {
                        note_retry(Some(entry.next_allowed_at));
                        continue;
                    }
                }
                let eff_bri = entry
                    .config
                    .base
                    .brightness_percent
                    .unwrap_or(global_bri)
                    .min(100);

                let retry = match entry.config.base.sync_mode {
                    LightingSinkSyncMode::External => None,
                    LightingSinkSyncMode::Off => entry.try_send_off(now),
                    LightingSinkSyncMode::IndependentStatic => entry.try_send_static(eff_bri, now),
                    LightingSinkSyncMode::IndependentHardwareEffect => {
                        if entry.delivery.supports_hardware {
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
                            entry.try_send_static(eff_bri, now)
                        }
                    }
                    LightingSinkSyncMode::IndependentSoftwareEffect => {
                        if idle {
                            entry.try_send_off(now)
                        } else if let Some(sink_fx) = entry.config.software_effect.as_mut() {
                            let sink_settings = entry
                                .config
                                .software_settings
                                .as_ref()
                                .unwrap_or(&self.settings);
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
                                settings: sink_settings,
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
                            None
                        }
                    }
                    LightingSinkSyncMode::SyncWithKeyboard => {
                        if idle {
                            entry.try_send_frame(self.working_frame.cells(), 0, now, keep_alive)
                        } else if let Some((bi, uses_color)) = built_in
                            && entry.delivery.supports_hardware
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
                note_retry(retry);
                if !entry.streaming(streaming, idle) {
                    entry.delivery.retire();
                }
            }
            // Only new submissions may spend this budget. Already outstanding
            // calls are checked without waiting, even on a much later tick.
            let deadline = Instant::now() + Duration::from_millis(5);
            for entry in &mut self.sinks {
                if std::mem::take(&mut entry.submitted) {
                    let (sent, retry) =
                        entry.collect(deadline.saturating_duration_since(Instant::now()), now);
                    frames_sent += sent;
                    note_retry(retry);
                }
            }
        }

        let has_continuous = self.has_any_continuous_work(self.is_idle_dimmed);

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

    fn independent_streams(&self) -> impl Iterator<Item = &dyn Effect> {
        self.sinks
            .iter()
            .filter(|s| s.config.base.sync_mode == LightingSinkSyncMode::IndependentSoftwareEffect)
            .filter_map(|s| s.config.software_effect.as_deref())
            .filter(|fx| fx.is_continuous())
    }

    // The shared capture grid sets the pace only when every animation uses it.
    // A static keyboard can have a bar running Screen Mirror independently.
    fn only_screen_work(&self) -> bool {
        let mut mirror = self.effect.uses_screen();
        if self.overlay.is_some() || (!mirror && self.has_keyboard_continuous_work()) {
            return false;
        }
        for fx in self.independent_streams() {
            if !fx.uses_screen() {
                return false;
            }
            mirror = true;
        }
        mirror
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
        self.has_keyboard_continuous_work() || self.independent_streams().next().is_some()
    }

    fn screen_fps(&self) -> u32 {
        if self.screen_factory.is_none()
            || matches!(
                self.lifecycle,
                SubsystemLifecycleState::Stopped | SubsystemLifecycleState::Suspended
            )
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
                fps = fps.max(entry.delivery.max_fps);
            }
        }
        fps.min(ScreenGrid::MAX_FPS).min(self.target_fps)
    }

    fn reconcile_lazy_resources(&mut self) {
        self.reconcile_hardware_timeout_suppression();
        let active = self.lifecycle == SubsystemLifecycleState::Active;
        let need_audio = active && self.override_audio.is_none() && self.needs_audio();
        let need_keys = active && self.needs_keys();

        if need_audio && self.owned_audio.is_none() {
            if self.clock_seconds >= self.retry_audio_at
                && let Some(factory) = self.audio_factory.as_mut()
            {
                match factory() {
                    Ok(a) => self.owned_audio = Some(a),
                    Err(e) => {
                        self.last_error = Some(e);
                        self.retry_audio_at = self.clock_seconds + 5.0;
                    }
                }
            }
        } else if !need_audio && self.owned_audio.is_some() {
            self.owned_audio = None;
        }

        if need_keys && self.owned_key_source.is_none() {
            if self.clock_seconds >= self.retry_keys_at
                && let Some(factory) = self.key_source_factory.as_mut()
            {
                match factory() {
                    Ok(k) => self.owned_key_source = Some(k),
                    Err(e) => {
                        self.last_error = Some(e);
                        self.retry_keys_at = self.clock_seconds + 5.0;
                    }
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
        for entry in &mut self.sinks {
            entry.delivery.retire();
            entry.invalidate();
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::EffectRegistry;

    #[test]
    fn input_capture_follows_visible_sinks_and_preview_demand() {
        use crate::audio::DemoAudio;
        use crate::transports::RecordingLightingSink;

        let mut engine = UnifiedLightingEngine::new();
        engine.add_sink(
            Box::new(RecordingLightingSink::new("kb", LightingSinkKind::PerKeyKeyboard, 128, 60)),
            EngineSinkConfig::sync_with_keyboard(),
        );
        engine.set_audio_factory(|| Ok(Box::new(DemoAudio::new())));
        engine.set_effect(EffectRegistry::create("spectrum").unwrap());
        engine.set_overlay(EffectRegistry::create("reactive"));
        assert!(!engine.has_active_audio_capture());
        engine.start();
        assert!(engine.has_active_audio_capture() && engine.needs_keys());
        engine.set_brightness_percent(0);
        assert!(!engine.has_active_audio_capture() && !engine.needs_keys());
        engine.set_live_preview_demand(1);
        assert!(engine.has_active_audio_capture() && engine.needs_keys());
        engine.set_live_preview_demand(0);
        let mut bar = EngineSinkConfig::default();
        bar.base.sync_mode = LightingSinkSyncMode::IndependentSoftwareEffect;
        bar.base.brightness_percent = Some(50);
        bar.software_effect = EffectRegistry::create("spectrum");
        engine.add_sink(
            Box::new(RecordingLightingSink::new("bar", LightingSinkKind::LightBar, 4, 10)),
            bar,
        );
        assert!(engine.has_active_audio_capture() && !engine.needs_keys());
        engine.set_idle_dimmed(true);
        assert!(!engine.has_active_audio_capture());
    }

    #[test]
    fn overlay_syncs_zone_count_keeps_static_continuous_and_take_last_error_clears() {
        let mut engine = UnifiedLightingEngine::new();
        engine.update_overlay_settings(|s| {
            s.color = Rgb::new(255, 0, 128);
            s.zone_count = 4;
        });
        engine.settings_mut().zone_count = 3;
        engine.set_effect(Box::new(StaticEffect));
        engine.set_overlay(EffectRegistry::create("nitro-type-flash"));
        engine.set_key_source_factory(|| Err("hook blocked".into()));
        engine.start();

        assert!(engine.needs_keys());
        assert_eq!(engine.take_last_error().as_deref(), Some("hook blocked"));
        assert_eq!(engine.last_error(), None);

        let outcome = engine.step_once(0.016);
        assert!(outcome.has_continuous_work);
        assert_eq!(engine.overlay_settings().zone_count, 3);
        assert_eq!(engine.overlay_settings().color, Rgb::new(255, 0, 128));
    }
}
